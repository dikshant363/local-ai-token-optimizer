//! Prompt optimization pipeline, comparison helper, and auditable before/after report.

use crate::compression::{CompressionOptions, compress_safely};
use crate::deduplication::{
    ContextBlock, DroppedDuplicate, RedundantInstruction, deduplicate_blocks,
    detect_redundant_instructions, filter_incremental_blocks,
};
use crate::token_counter::estimate_tokens;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// Controls for [`optimize_context_bundle`].
#[derive(Debug, Clone, Default)]
pub struct OptimizationOptions {
    /// Safe whitespace compression settings.
    pub compression: CompressionOptions,
    /// Optional BLAKE3 hashes of context blocks already sent in an earlier turn.
    pub previously_sent_hashes: HashSet<String>,
    /// Optional relevance query keywords; if `min_relevance_hits > 0`, unpinned blocks
    /// with fewer keyword matches are excluded and recorded in the report.
    pub relevance_query: Option<String>,
    /// Minimum keyword matches required for unpinned blocks (0 disables filtering).
    pub min_relevance_hits: usize,
}

/// Auditable optimization report showing exact changes and estimated token savings.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OptimizationReport {
    /// Always `true`: savings are local estimates, never provider-reported billing numbers.
    pub is_estimate: bool,
    /// Estimated tokens before optimization.
    pub before_tokens: usize,
    /// Estimated tokens after optimization.
    pub after_tokens: usize,
    /// Estimated tokens saved (`before - after`).
    pub estimated_tokens_saved: usize,
    /// Estimated input reduction percentage.
    pub reduction_percent: f64,
    /// Exact duplicate blocks removed.
    pub dropped_duplicates: Vec<DroppedDuplicate>,
    /// Block IDs skipped because they were already sent verbatim in an earlier turn.
    pub incremental_skipped_ids: Vec<String>,
    /// Block IDs excluded by explicit relevance filtering (never pinned blocks).
    pub relevance_filtered_ids: Vec<String>,
    /// Advisory findings for repeated instructions (NOT silently deleted).
    pub redundant_instructions: Vec<RedundantInstruction>,
    /// Lossless compression rules applied.
    pub compression_rules_applied: Vec<String>,
}

/// Result of running [`optimize_context_bundle`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OptimizedPrompt {
    /// Retained, safely compressed context blocks.
    pub blocks: Vec<ContextBlock>,
    /// Full auditable report.
    pub report: OptimizationReport,
}

/// Run the full M6 auditable optimization pipeline over `instructions` and `blocks`.
pub fn optimize_context_bundle(
    instructions: &[&str],
    blocks: &[ContextBlock],
    opts: &OptimizationOptions,
) -> OptimizedPrompt {
    let before_tokens: usize = instructions
        .iter()
        .map(|s| estimate_tokens(s).tokens)
        .sum::<usize>()
        + blocks
            .iter()
            .map(|b| estimate_tokens(&b.content).tokens)
            .sum::<usize>();

    // 1. Advisory redundant-instruction detection (never deletes instructions!).
    let redundant_instructions = detect_redundant_instructions(instructions);

    // 2. Exact duplicate context block removal.
    let dedup = deduplicate_blocks(blocks);

    // 3. Incremental context filtering (skip blocks already delivered in prior turns).
    let (after_inc, incremental_skipped_ids, _) =
        filter_incremental_blocks(&dedup.kept, &opts.previously_sent_hashes);

    // 4. Optional conservative relevance filtering (never drops pinned blocks).
    let mut after_rel = Vec::new();
    let mut relevance_filtered_ids = Vec::new();
    if let Some(query) = &opts.relevance_query
        && opts.min_relevance_hits > 0
    {
        let terms: Vec<String> = query
            .split(|c: char| !c.is_alphanumeric() && c != '_')
            .map(|s| s.to_ascii_lowercase())
            .filter(|s| s.len() >= 2)
            .collect();
        for b in after_inc {
            if b.pinned || terms.is_empty() {
                after_rel.push(b);
                continue;
            }
            let lower = format!("{} {}", b.id, b.content).to_ascii_lowercase();
            let hits = terms.iter().filter(|t| lower.contains(t.as_str())).count();
            if hits >= opts.min_relevance_hits {
                after_rel.push(b);
            } else {
                relevance_filtered_ids.push(b.id);
            }
        }
    } else {
        after_rel = after_inc;
    }

    // 5. Lossless code-fence-aware compression.
    let mut rules_set = Vec::new();
    let mut compressed_blocks = Vec::with_capacity(after_rel.len());
    for mut b in after_rel {
        let cr = compress_safely(&b.content, &opts.compression);
        for rule in cr.rules_applied {
            if !rules_set.contains(&rule) {
                rules_set.push(rule);
            }
        }
        b.content = cr.text;
        compressed_blocks.push(b);
    }

    let after_tokens: usize = instructions
        .iter()
        .map(|s| estimate_tokens(s).tokens)
        .sum::<usize>()
        + compressed_blocks
            .iter()
            .map(|b| estimate_tokens(&b.content).tokens)
            .sum::<usize>();
    let saved = before_tokens.saturating_sub(after_tokens);
    let reduction_percent = if before_tokens == 0 {
        0.0
    } else {
        (saved as f64 / before_tokens as f64) * 100.0
    };

    OptimizedPrompt {
        blocks: compressed_blocks,
        report: OptimizationReport {
            is_estimate: true,
            before_tokens,
            after_tokens,
            estimated_tokens_saved: saved,
            reduction_percent,
            dropped_duplicates: dedup.dropped,
            incremental_skipped_ids,
            relevance_filtered_ids,
            redundant_instructions,
            compression_rules_applied: rules_set,
        },
    }
}

/// Side-by-side comparison between two prompt versions.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PromptComparison {
    /// BLAKE3 hash of original prompt.
    pub before_hash: String,
    /// BLAKE3 hash of optimized prompt.
    pub after_hash: String,
    /// Byte length before.
    pub before_bytes: usize,
    /// Byte length after.
    pub after_bytes: usize,
    /// Estimated tokens before.
    pub before_tokens: usize,
    /// Estimated tokens after.
    pub after_tokens: usize,
    /// Always `true` (local estimate).
    pub is_estimate: bool,
    /// Signed token delta (`after - before`).
    pub token_delta: isize,
}

/// Compare two prompts using BLAKE3 digests, byte counts, and local token estimates.
pub fn compare_prompts(before: &str, after: &str) -> PromptComparison {
    let bt = estimate_tokens(before).tokens;
    let at = estimate_tokens(after).tokens;
    PromptComparison {
        before_hash: blake3::hash(before.as_bytes()).to_hex().to_string(),
        after_hash: blake3::hash(after.as_bytes()).to_hex().to_string(),
        before_bytes: before.len(),
        after_bytes: after.len(),
        before_tokens: bt,
        after_tokens: at,
        is_estimate: true,
        token_delta: at as isize - bt as isize,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_pipeline_dedups_skips_incremental_filters_and_reports_honestly() {
        let already = ContextBlock {
            id: "prev.rs".into(),
            content: "pub struct AlreadySent;\n".into(),
            pinned: false,
        };
        let pinned = ContextBlock {
            id: "constraints.md".into(),
            content: "NEVER drop safety checks.\n".into(),
            pinned: true,
        };
        let relevant = ContextBlock {
            id: "cache.rs".into(),
            content: "pub fn exact_lookup() { /* sqlite */ }\n\n\n\n// end   \n".into(),
            pinned: false,
        };
        let relevant_dup = ContextBlock {
            id: "cache_copy.rs".into(),
            content: relevant.content.clone(),
            pinned: false,
        };
        let unrelated = ContextBlock {
            id: "colors.css".into(),
            content: "body { color: black; }\n".into(),
            pinned: false,
        };

        let mut opts = OptimizationOptions::default();
        opts.previously_sent_hashes.insert(already.content_hash());
        opts.relevance_query = Some("exact sqlite cache".into());
        opts.min_relevance_hits = 1;

        let res = optimize_context_bundle(
            &["Be concise.", "be concise."],
            &[already, pinned, relevant, relevant_dup, unrelated],
            &opts,
        );

        let kept_ids: Vec<&str> = res.blocks.iter().map(|b| b.id.as_str()).collect();
        assert_eq!(kept_ids, vec!["constraints.md", "cache.rs"]);
        assert!(res.report.is_estimate);
        assert_eq!(res.report.dropped_duplicates.len(), 1);
        assert_eq!(res.report.incremental_skipped_ids, vec!["prev.rs"]);
        assert_eq!(res.report.relevance_filtered_ids, vec!["colors.css"]);
        assert_eq!(res.report.redundant_instructions.len(), 1);
        assert!(res.report.estimated_tokens_saved > 0);

        let cmp = compare_prompts("hello world    \n\n\n\nbye", "hello world\n\nbye");
        assert!(cmp.token_delta <= 0);
        assert_ne!(cmp.before_hash, cmp.after_hash);
    }
}
