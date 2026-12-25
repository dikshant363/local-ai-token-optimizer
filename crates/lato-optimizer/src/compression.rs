//! Lossless, code-fence-aware prompt whitespace compression.
//!
//! Strictly preserves:
//! - Everything inside fenced code blocks (`` ``` `` or `~~~`), verbatim.
//! - Leading indentation (significant in Python, YAML, Makefiles, diffs).
//! - All words, identifiers, punctuation, constraints, and comments.

use crate::token_counter::estimate_tokens;
use serde::{Deserialize, Serialize};

/// Safe compression controls.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct CompressionOptions {
    /// Normalize `\r\n` and `\r` line endings to `\n`.
    pub normalize_line_endings: bool,
    /// Trim trailing spaces/tabs outside fenced code blocks.
    pub trim_trailing_whitespace: bool,
    /// Collapse runs of 3+ consecutive blank lines into 2 outside fenced code blocks.
    pub collapse_excess_blank_lines: bool,
}

impl Default for CompressionOptions {
    fn default() -> Self {
        Self {
            normalize_line_endings: true,
            trim_trailing_whitespace: true,
            collapse_excess_blank_lines: true,
        }
    }
}

/// Output and audit trail of safe compression.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CompressionResult {
    /// Compressed text.
    pub text: String,
    /// Original byte length.
    pub before_bytes: usize,
    /// Compressed byte length.
    pub after_bytes: usize,
    /// Estimated tokens before compression.
    pub before_tokens: usize,
    /// Estimated tokens after compression.
    pub after_tokens: usize,
    /// Exact rules that altered at least one byte.
    pub rules_applied: Vec<String>,
}

/// Apply lossless, code-fence-preserving formatting cleanup to `input`.
pub fn compress_safely(input: &str, opts: &CompressionOptions) -> CompressionResult {
    let before_bytes = input.len();
    let before_tokens = estimate_tokens(input).tokens;
    let mut rules_applied = Vec::new();

    let normalized = if opts.normalize_line_endings && input.contains('\r') {
        rules_applied.push("normalize_line_endings".to_owned());
        input.replace("\r\n", "\n").replace('\r', "\n")
    } else {
        input.to_owned()
    };

    let mut out_lines: Vec<String> = Vec::new();
    let mut active_fence: Option<&'static str> = None;
    let mut blank_run = 0usize;
    let mut trimmed_any = false;
    let mut collapsed_any = false;

    for line in normalized.split('\n') {
        let trimmed_start = line.trim_start();
        if let Some(fence) = active_fence {
            out_lines.push(line.to_owned());
            if trimmed_start.starts_with(fence) {
                active_fence = None;
                blank_run = 0;
            }
            continue;
        }

        if trimmed_start.starts_with("```") {
            active_fence = Some("```");
            blank_run = 0;
            out_lines.push(line.to_owned());
            continue;
        }
        if trimmed_start.starts_with("~~~") {
            active_fence = Some("~~~");
            blank_run = 0;
            out_lines.push(line.to_owned());
            continue;
        }

        let processed = if opts.trim_trailing_whitespace {
            let t = line.trim_end_matches([' ', '\t']);
            if t.len() < line.len() {
                trimmed_any = true;
            }
            t
        } else {
            line
        };

        if processed.is_empty() {
            blank_run += 1;
            if opts.collapse_excess_blank_lines && blank_run > 2 {
                collapsed_any = true;
                continue;
            }
        } else {
            blank_run = 0;
        }

        out_lines.push(processed.to_owned());
    }

    if trimmed_any {
        rules_applied.push("trim_trailing_whitespace".to_owned());
    }
    if collapsed_any {
        rules_applied.push("collapse_excess_blank_lines".to_owned());
    }

    let text = out_lines.join("\n");
    let after_bytes = text.len();
    let after_tokens = estimate_tokens(&text).tokens;

    CompressionResult {
        text,
        before_bytes,
        after_bytes,
        before_tokens,
        after_tokens,
        rules_applied,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compresses_prose_while_preserving_code_blocks_and_indentation_verbatim() {
        let input = "Header   \n\n\n\n  indented prose  \n```python\ndef f():   \n    x = 1\n\n\n    return x\n```\n";
        let res = compress_safely(input, &CompressionOptions::default());
        assert!(
            res.text
                .contains("def f():   \n    x = 1\n\n\n    return x")
        );
        assert!(res.text.contains("  indented prose"));
        assert!(!res.text.contains("Header   "));
        assert!(!res.text.contains("\n\n\n\n  indented"));
        assert!(
            res.rules_applied
                .iter()
                .any(|r| r == "trim_trailing_whitespace")
        );
        assert!(
            res.rules_applied
                .iter()
                .any(|r| r == "collapse_excess_blank_lines")
        );
    }
}
