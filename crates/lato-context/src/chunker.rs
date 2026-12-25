//! Deterministic line-aware code chunking and lightweight symbol/import extraction.

use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::Path;
use std::sync::LazyLock;

/// A deterministic, line-bounded slice of a repository source file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CodeChunk {
    /// Stable BLAKE3 chunk ID derived from `(rel_path, start_line, end_line, blake3_hash)`.
    pub chunk_id: String,
    /// Repository-relative path.
    pub rel_path: String,
    /// 1-indexed inclusive starting line.
    pub start_line: usize,
    /// 1-indexed inclusive ending line.
    pub end_line: usize,
    /// BLAKE3 hash of the chunk text.
    pub blake3_hash: String,
    /// Chunk source text.
    pub content: String,
    /// Extracted declared symbol names (functions, types, traits, classes).
    pub symbols: Vec<String>,
    /// Extracted imports / dependency statements.
    pub imports: Vec<String>,
}

/// Map file extension to a canonical lowercase language identifier.
pub fn detect_language(rel_path: &str) -> &'static str {
    let ext = Path::new(rel_path)
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase());
    match ext.as_deref() {
        Some("rs") => "rust",
        Some("swift") => "swift",
        Some("toml") => "toml",
        Some("sql") => "sql",
        Some("md") => "markdown",
        Some("json") => "json",
        Some("yaml" | "yml") => "yaml",
        Some("sh" | "zsh") => "shell",
        Some("c" | "h") => "c",
        Some("cpp" | "cc" | "hpp") => "cpp",
        Some("py") => "python",
        Some("ts" | "tsx") => "typescript",
        Some("js" | "jsx") => "javascript",
        _ => "text",
    }
}

static RE_RUST_SYM: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?m)^\s*(?:pub(?:\([^)]*\))?\s+)?(?:async\s+|const\s+|unsafe\s+)*(?:fn|struct|enum|trait|type|mod)\s+([A-Za-z_][A-Za-z0-9_]*)")
        .expect("rust symbol regex")
});
static RE_RUST_USE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?m)^\s*(?:pub\s+)?use\s+([^;]+);").expect("rust use regex"));

static RE_SWIFT_SYM: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?m)^\s*(?:public\s+|private\s+|internal\s+|fileprivate\s+|open\s+|final\s+)*(?:func|struct|class|enum|protocol|actor)\s+([A-Za-z_][A-Za-z0-9_]*)")
        .expect("swift symbol regex")
});
static RE_SWIFT_IMP: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?m)^\s*import\s+([A-Za-z_][A-Za-z0-9_.]*)").expect("swift imp"));

static RE_GENERIC_SYM: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?m)^\s*(?:export\s+)?(?:async\s+)?(?:def|function|class|interface)\s+([A-Za-z_][A-Za-z0-9_]*)")
        .expect("generic symbol regex")
});

/// Extract declared symbols and import statements from `content` using lightweight regexes.
pub fn extract_symbols_and_imports(language: &str, content: &str) -> (Vec<String>, Vec<String>) {
    let mut symbols = BTreeSet::new();
    let mut imports = BTreeSet::new();

    match language {
        "rust" => {
            for cap in RE_RUST_SYM.captures_iter(content) {
                symbols.insert(cap[1].to_owned());
            }
            for cap in RE_RUST_USE.captures_iter(content) {
                imports.insert(cap[1].trim().to_owned());
            }
        }
        "swift" => {
            for cap in RE_SWIFT_SYM.captures_iter(content) {
                symbols.insert(cap[1].to_owned());
            }
            for cap in RE_SWIFT_IMP.captures_iter(content) {
                imports.insert(cap[1].trim().to_owned());
            }
        }
        "python" | "typescript" | "javascript" => {
            for cap in RE_GENERIC_SYM.captures_iter(content) {
                symbols.insert(cap[1].to_owned());
            }
        }
        _ => {}
    }

    (symbols.into_iter().collect(), imports.into_iter().collect())
}

/// Split `content` deterministically into overlapping line-bounded chunks.
pub fn chunk_file(
    rel_path: &str,
    content: &str,
    max_chars: usize,
    overlap_lines: usize,
) -> Vec<CodeChunk> {
    let lines: Vec<&str> = content.lines().collect();
    if lines.is_empty() {
        return Vec::new();
    }
    let language = detect_language(rel_path);
    let max_chars = max_chars.max(200);
    let mut chunks = Vec::new();
    let mut idx = 0usize;

    while idx < lines.len() {
        let start = idx;
        let mut size = 0usize;
        while idx < lines.len() {
            let line_len = lines[idx].len() + 1;
            if idx > start && size + line_len > max_chars {
                break;
            }
            size += line_len;
            idx += 1;
        }
        let end = idx; // exclusive
        let text = lines[start..end].join("\n");
        let blake3_hash = blake3::hash(text.as_bytes()).to_hex().to_string();
        let id_input = format!("{rel_path}:{}:{}:{}", start + 1, end, blake3_hash);
        let chunk_id = blake3::hash(id_input.as_bytes()).to_hex().to_string();
        let (symbols, imports) = extract_symbols_and_imports(language, &text);

        chunks.push(CodeChunk {
            chunk_id,
            rel_path: rel_path.to_owned(),
            start_line: start + 1,
            end_line: end,
            blake3_hash,
            content: text,
            symbols,
            imports,
        });

        if end == lines.len() {
            break;
        }
        let back = overlap_lines.min(end.saturating_sub(start + 1));
        idx = end - back;
    }

    chunks
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunks_rust_file_and_extracts_symbols_and_imports() {
        let src = "use std::path::Path;\n\npub struct CacheEngine {\n    size: usize,\n}\n\npub fn run_check(p: &Path) -> bool {\n    p.exists()\n}\n";
        let chunks = chunk_file("src/engine.rs", src, 200, 1);
        assert!(!chunks.is_empty());
        let all_syms: Vec<&str> = chunks
            .iter()
            .flat_map(|c| c.symbols.iter().map(String::as_str))
            .collect();
        let all_imps: Vec<&str> = chunks
            .iter()
            .flat_map(|c| c.imports.iter().map(String::as_str))
            .collect();
        assert!(all_syms.contains(&"CacheEngine"));
        assert!(all_syms.contains(&"run_check"));
        assert!(all_imps.contains(&"std::path::Path"));
    }
}
