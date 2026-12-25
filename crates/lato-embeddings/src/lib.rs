//! Local embedding engine, vector math, Metal/CPU backend selection, and exact similarity search.
//!
//! Design principles:
//! - Model-version identity (`EmbeddingModelId`) is stored alongside every vector so
//!   embeddings from different models or versions are never compared.
//! - Metal acceleration is selected only when compiled with `--features metal` and
//!   supported at runtime; CPU fallback is always available.
//! - Lazy model loading and explicit `unload()` release memory/GPU resources when idle.
//! - This crate never fabricates fake semantic embeddings. Real BERT/safetensors weights
//!   must be supplied locally via `ModelFiles` (see `inference::CandleBertStatus`).

pub mod inference;
pub mod metal;
pub mod model;
pub mod similarity;

pub use inference::{EmbeddingService, LoadedModelInfo, ModelFiles};
pub use metal::{BackendStatus, ComputeBackend, select_backend};
pub use model::{Embedder, EmbeddingModelId, ModelLoadState};
pub use similarity::{
    SimilarityHit, cosine_similarity, decode_f32_le, encode_f32_le, l2_normalize, search_top_k,
};

use thiserror::Error;

/// Unified error type for embedding operations.
#[derive(Debug, Error)]
pub enum EmbeddingError {
    /// Vector dimensions do not match or are zero.
    #[error("embedding dimension mismatch: expected {expected}, got {actual}")]
    DimensionMismatch {
        /// Expected vector dimension.
        expected: usize,
        /// Actual vector dimension.
        actual: usize,
    },

    /// Vector contains NaN/Infinity or zero norm where normalization is required.
    #[error("invalid embedding vector: {0}")]
    InvalidVector(String),

    /// Embedding model weights or tokenizer file missing or not loaded.
    #[error("embedding model unavailable: {0}")]
    ModelUnavailable(String),

    /// Requested backend feature is not enabled in this build.
    #[error("embedding backend not enabled: {0}")]
    BackendUnavailable(String),

    /// Corrupt or truncated binary embedding blob.
    #[error("corrupt embedding blob: {0}")]
    CorruptBlob(String),

    /// Inference error.
    #[error("embedding inference error: {0}")]
    Inference(String),
}

/// Result alias for embedding operations.
pub type EmbeddingResult<T> = Result<T, EmbeddingError>;
