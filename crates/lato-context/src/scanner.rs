//! `.gitignore`-aware repository scanner with strict secret-file and binary exclusions.

use crate::ContextResult;
use crate::git::{discover_repo, list_git_files};
use lato_security::contains_secrets;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

/// Configuration controlling repository file discovery and exclusions.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScanConfig {
    /// Maximum single file size to read and index (default: 1 MiB).
    pub max_file_bytes: u64,
    /// Directory names excluded anywhere in the tree.
    pub excluded_dirs: HashSet<String>,
    /// File extensions excluded from indexing (lowercase, without leading dot).
    pub excluded_extensions: HashSet<String>,
    /// Skip files whose content triggers `lato_security::contains_secrets`.
    pub skip_secret_content: bool,
}

impl Default for ScanConfig {
    fn default() -> Self {
        let excluded_dirs = [
            ".git",
            "target",
            "node_modules",
            "DerivedData",
            ".build",
            ".venv",
            "__pycache__",
            ".next",
            "dist",
            "build",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect();

        let excluded_extensions = [
            "png",
            "jpg",
            "jpeg",
            "gif",
            "webp",
            "ico",
            "pdf",
            "zip",
            "tar",
            "gz",
            "zst",
            "dmg",
            "dylib",
            "so",
            "a",
            "o",
            "bin",
            "exe",
            "db",
            "sqlite",
            "wal",
            "shm",
            "pem",
            "key",
            "p12",
            "pfx",
            "jks",
            "keystore",
            "safetensors",
            "gguf",
            "onnx",
            "pt",
            "pth",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect();

        Self {
            max_file_bytes: 1024 * 1024,
            excluded_dirs,
            excluded_extensions,
            skip_secret_content: true,
        }
    }
}

/// Metadata + content of an eligible file discovered during repository scanning.
#[derive(Debug, Clone)]
pub struct ScannedFile {
    /// Repository-relative POSIX-style path.
    pub rel_path: String,
    /// BLAKE3 hex digest of file contents.
    pub blake3_hash: String,
    /// File size in bytes.
    pub size_bytes: u64,
    /// Last modification timestamp (Unix ms).
    pub mtime_ms: i64,
    /// File UTF-8 text content.
    pub content: String,
}

/// Statistics describing files excluded during a scan.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ScanResultSummary {
    /// Files skipped because filename or content looked like secrets/credentials.
    pub skipped_secrets: usize,
    /// Binary or non-UTF8 files skipped.
    pub skipped_binary: usize,
    /// Oversized files skipped.
    pub skipped_oversized: usize,
}

/// Return `true` if `path` matches known credential, key, or secret filenames.
pub fn is_secret_filename(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let lower = name.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        ".env"
            | "id_rsa"
            | "id_dsa"
            | "id_ecdsa"
            | "id_ed25519"
            | "credentials"
            | "credentials.json"
            | ".netrc"
            | ".npmrc"
            | ".pypirc"
            | "secrets.json"
            | "secrets.toml"
            | "secrets.yaml"
            | "secrets.yml"
            | "service-account.json"
    ) {
        return true;
    }
    if lower.starts_with(".env.") && lower != ".env.example" && lower != ".env.template" {
        return true;
    }
    if lower.ends_with(".pem")
        || lower.ends_with(".key")
        || lower.ends_with(".p12")
        || lower.ends_with(".pfx")
    {
        return true;
    }
    false
}

/// Heuristic binary check: returns `true` if the first 8 KiB contain a NUL byte.
pub fn is_binary_bytes(bytes: &[u8]) -> bool {
    let check_len = bytes.len().min(8192);
    bytes[..check_len].contains(&0)
}

/// Scan `root`, honoring `.gitignore` (when inside a Git repository) and strict exclusions.
pub fn scan_repository(
    root: &Path,
    config: &ScanConfig,
) -> ContextResult<(Vec<ScannedFile>, ScanResultSummary)> {
    let rel_paths = if let Some(info) = discover_repo(root)? {
        if info.root == root.canonicalize().unwrap_or_else(|_| root.to_path_buf()) {
            list_git_files(root)?
        } else {
            walk_non_git(root, root, config)?
        }
    } else {
        walk_non_git(root, root, config)?
    };

    let mut files = Vec::new();
    let mut summary = ScanResultSummary::default();

    for rel in rel_paths {
        if is_excluded_path(&rel, config) {
            continue;
        }
        if is_secret_filename(&rel) {
            summary.skipped_secrets += 1;
            continue;
        }
        let abs = root.join(&rel);
        let Ok(meta) = fs::symlink_metadata(&abs) else {
            continue;
        };
        if !meta.file_type().is_file() {
            continue;
        }
        if meta.len() > config.max_file_bytes {
            summary.skipped_oversized += 1;
            continue;
        }

        let Ok(bytes) = fs::read(&abs) else {
            continue;
        };
        if is_binary_bytes(&bytes) {
            summary.skipped_binary += 1;
            continue;
        }
        let Ok(content) = String::from_utf8(bytes) else {
            summary.skipped_binary += 1;
            continue;
        };
        if config.skip_secret_content && contains_secrets(&content) {
            summary.skipped_secrets += 1;
            continue;
        }

        let blake3_hash = blake3::hash(content.as_bytes()).to_hex().to_string();
        let mtime_ms = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        let rel_str = rel.to_string_lossy().replace('\\', "/");

        files.push(ScannedFile {
            rel_path: rel_str,
            blake3_hash,
            size_bytes: meta.len(),
            mtime_ms,
            content,
        });
    }

    Ok((files, summary))
}

fn is_excluded_path(rel: &Path, config: &ScanConfig) -> bool {
    for component in rel.components() {
        if let Some(name) = component.as_os_str().to_str()
            && config.excluded_dirs.contains(name)
        {
            return true;
        }
    }
    if let Some(ext) = rel.extension().and_then(|e| e.to_str())
        && config
            .excluded_extensions
            .contains(&ext.to_ascii_lowercase())
    {
        return true;
    }
    false
}

fn walk_non_git(root: &Path, dir: &Path, config: &ScanConfig) -> ContextResult<Vec<PathBuf>> {
    let mut out = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let Ok(rel) = path.strip_prefix(root) else {
            continue;
        };
        let ft = entry.file_type()?;
        if ft.is_symlink() {
            continue;
        }
        if ft.is_dir() {
            if let Some(name) = entry.file_name().to_str()
                && config.excluded_dirs.contains(name)
            {
                continue;
            }
            out.extend(walk_non_git(root, &path, config)?);
        } else if ft.is_file() {
            out.push(rel.to_path_buf());
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifies_secret_filenames_while_allowing_env_example() {
        assert!(is_secret_filename(Path::new(".env")));
        assert!(is_secret_filename(Path::new(".env.local")));
        assert!(is_secret_filename(Path::new("keys/server.pem")));
        assert!(is_secret_filename(Path::new("id_ed25519")));
        assert!(is_secret_filename(Path::new("secrets.toml")));
        assert!(!is_secret_filename(Path::new(".env.example")));
        assert!(!is_secret_filename(Path::new("src/main.rs")));
    }

    #[test]
    fn detects_binary_bytes() {
        assert!(is_binary_bytes(&[0x89, b'P', b'N', b'G', 0x00, 0x01]));
        assert!(!is_binary_bytes(b"fn main() {}\n"));
    }
}
