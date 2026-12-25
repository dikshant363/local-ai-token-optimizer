//! Honest local token count estimation (never presented as provider-reported usage).

use serde::{Deserialize, Serialize};

/// Estimated token count with explicit provenance metadata.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenEstimate {
    /// Estimated token count.
    pub tokens: usize,
    /// Always `true` for locally computed estimates (provider usage is authoritative).
    pub is_estimate: bool,
    /// Identifier of the heuristic used.
    pub method: &'static str,
}

/// Estimate tokens locally for `text`.
///
/// Accounts conservatively for punctuation/symbol-dense code (~3.0 chars/token)
/// versus natural-language prose (~4.0 chars/token). Always returns `is_estimate = true`.
pub fn estimate_tokens(text: &str) -> TokenEstimate {
    if text.is_empty() {
        return TokenEstimate {
            tokens: 0,
            is_estimate: true,
            method: "heuristic_char_ratio_v1",
        };
    }

    let mut total_chars = 0usize;
    let mut symbol_chars = 0usize;
    for ch in text.chars() {
        total_chars += 1;
        if !ch.is_alphanumeric() && !ch.is_whitespace() {
            symbol_chars += 1;
        }
    }

    let symbol_ratio = symbol_chars as f64 / total_chars as f64;
    let chars_per_token = if symbol_ratio >= 0.12 { 3.0 } else { 4.0 };
    let tokens = ((total_chars as f64 / chars_per_token).ceil() as usize).max(1);

    TokenEstimate {
        tokens,
        is_estimate: true,
        method: "heuristic_char_ratio_v1",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_estimates_honestly_and_weights_code_higher() {
        assert_eq!(estimate_tokens("").tokens, 0);
        let prose = "This is a simple plain sentence about software engineering principles.";
        let code = "fn foo<T: Clone>(x: &[T]) -> Vec<T> { x.iter().cloned().collect() }";
        let ep = estimate_tokens(prose);
        let ec = estimate_tokens(code);
        assert!(ep.is_estimate);
        assert!(ec.is_estimate);
        assert!(ec.tokens > ep.tokens);
    }
}
