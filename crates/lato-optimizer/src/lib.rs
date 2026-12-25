//! Auditable, safety-first prompt optimization and token estimation for LATO.
//!
//! Guarantees:
//! - Local token counts are ALWAYS explicitly labeled `is_estimate = true`.
//! - Never silently removes code blocks, identifiers, constraints, or instructions.
//! - Every optimization emits an auditable before/after [`OptimizationReport`].

pub mod compression;
pub mod deduplication;
pub mod prompt;
pub mod token_counter;

pub use compression::{CompressionOptions, CompressionResult, compress_safely};
pub use deduplication::{
    ContextBlock, DeduplicationResult, DroppedDuplicate, RedundantInstruction, deduplicate_blocks,
    detect_redundant_instructions,
};
pub use prompt::{
    OptimizationOptions, OptimizationReport, OptimizedPrompt, PromptComparison, compare_prompts,
    optimize_context_bundle,
};
pub use token_counter::{TokenEstimate, estimate_tokens};
