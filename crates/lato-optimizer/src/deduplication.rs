//! Exact duplicate context block removal and redundant instruction detection.

use crate::token_counter::estimate_tokens;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

/// A single identifiable context block (e.g., file chunk, diff, doc excerpt).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextBlock {
    /// Caller-supplied identifier (e.g., `"src/main.rs:1-40"`).
    pub id: String,
    /// Raw block text (code indentation preserved verbatim).
    pub content: String,
    /// Pinned blocks are never removed by relevance filtering.
    #[serde(default)]
    pub pinned: bool,
}

impl ContextBlock {
    /// Compute canonical BLAKE3 hash of the block (ignoring only leading/trailing blank lines).
    pub fn content_hash(&self) -> String {
        let trimmed = self.content.trim_matches(|c| c == '\n' || c == '\r');
        blake3::hash(trimmed.as_bytes()).to_hex().to_string()
    }
}

/// Audit record for a removed duplicate block.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DroppedDuplicate {
    /// ID of the dropped duplicate block.
    pub dropped_id: String,
    /// ID of the retained original block.
    pub kept_id: String,
    /// Matching BLAKE3 hash.
    pub blake3_hash: String,
    /// Estimated tokens avoided by dropping the duplicate.
    pub estimated_tokens_saved: usize,
}

/// Result of deduplicating a sequence of context blocks.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DeduplicationResult {
    /// Retained unique blocks in original order.
    pub kept: Vec<ContextBlock>,
    /// Audit list of removed exact duplicates.
    pub dropped: Vec<DroppedDuplicate>,
    /// Sum of estimated tokens saved.
    pub estimated_tokens_saved: usize,
}

/// Remove exact duplicate context blocks while preserving original order and internal indentation.
pub fn deduplicate_blocks(blocks: &[ContextBlock]) -> DeduplicationResult {
    let mut seen: HashMap<String, String> = HashMap::new();
    let mut kept = Vec::new();
    let mut dropped = Vec::new();
    let mut saved = 0usize;

    for block in blocks {
        let hash = block.content_hash();
        if let Some(kept_id) = seen.get(&hash) {
            let est = estimate_tokens(&block.content).tokens;
            saved += est;
            dropped.push(DroppedDuplicate {
                dropped_id: block.id.clone(),
                kept_id: kept_id.clone(),
                blake3_hash: hash,
                estimated_tokens_saved: est,
            });
        } else {
            seen.insert(hash, block.id.clone());
            kept.push(block.clone());
        }
    }

    DeduplicationResult {
        kept,
        dropped,
        estimated_tokens_saved: saved,
    }
}

/// Advisory finding describing a repeated instruction paragraph (reported, never silently deleted).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RedundantInstruction {
    /// 0-indexed paragraph index of the repeat.
    pub index: usize,
    /// 0-indexed paragraph index of the first occurrence.
    pub first_index: usize,
    /// BLAKE3 hash of the repeated normalized text.
    pub blake3_hash: String,
    /// Estimated tokens in the repeated paragraph.
    pub estimated_tokens: usize,
}

/// Detect exact repeated instruction paragraphs (case-insensitive, trimmed whitespace)
/// without modifying or deleting any user instructions.
pub fn detect_redundant_instructions(instructions: &[&str]) -> Vec<RedundantInstruction> {
    let mut seen: HashMap<String, usize> = HashMap::new();
    let mut findings = Vec::new();

    for (idx, inst) in instructions.iter().enumerate() {
        let normalized = inst
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_ascii_lowercase();
        if normalized.is_empty() {
            continue;
        }
        let hash = blake3::hash(normalized.as_bytes()).to_hex().to_string();
        if let Some(&first_index) = seen.get(&hash) {
            findings.push(RedundantInstruction {
                index: idx,
                first_index,
                blake3_hash: hash,
                estimated_tokens: estimate_tokens(inst).tokens,
            });
        } else {
            seen.insert(hash, idx);
        }
    }

    findings
}

/// Filter out context blocks whose exact content hash was already delivered in an earlier turn.
/// Pinned blocks are always retained.
pub fn filter_incremental_blocks(
    blocks: &[ContextBlock],
    previously_sent_hashes: &HashSet<String>,
) -> (Vec<ContextBlock>, Vec<String>, usize) {
    let mut kept = Vec::new();
    let mut skipped_ids = Vec::new();
    let mut estimated_tokens_saved = 0usize;

    for b in blocks {
        if !b.pinned && previously_sent_hashes.contains(&b.content_hash()) {
            skipped_ids.push(b.id.clone());
            estimated_tokens_saved += estimate_tokens(&b.content).tokens;
        } else {
            kept.push(b.clone());
        }
    }

    (kept, skipped_ids, estimated_tokens_saved)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deduplicates_exact_blocks_preserving_order() {
        let blocks = vec![
            ContextBlock {
                id: "a".into(),
                content: "fn alpha() {\n    1\n}".into(),
                pinned: false,
            },
            ContextBlock {
                id: "b".into(),
                content: "\nfn alpha() {\n    1\n}\n".into(),
                pinned: false,
            },
            ContextBlock {
                id: "c".into(),
                content: "fn beta() { 2 }".into(),
                pinned: false,
            },
        ];
        let res = deduplicate_blocks(&blocks);
        assert_eq!(res.kept.len(), 2);
        assert_eq!(res.kept[0].id, "a");
        assert_eq!(res.kept[1].id, "c");
        assert_eq!(res.dropped.len(), 1);
        assert_eq!(res.dropped[0].kept_id, "a");
        assert!(res.estimated_tokens_saved > 0);
    }

    #[test]
    fn detects_redundant_instructions_without_deleting() {
        let list = [
            "Answer concisely.",
            "Cite exact file paths.",
            "  answer   concisely. ",
        ];
        let findings = detect_redundant_instructions(&list);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].first_index, 0);
        assert_eq!(findings[0].index, 2);
    }
}
