//! Embedding model identity, lifecycle state, and trait boundary.

use crate::EmbeddingResult;
use crate::metal::ComputeBackend;
use serde::{Deserialize, Serialize};

/// Stable identity of an embedding model and its version.
///
/// Stored alongside every persisted vector so embeddings from incompatible
/// models or revisions can never be compared against each other.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct EmbeddingModelId {
    /// Model identifier (e.g. `"BAAI/bge-small-en-v1.5"`).
    pub name: String,
    /// Immutable version/revision tag (e.g. `"v1.5"` or commit SHA).
    pub version: String,
    /// Output embedding dimension (e.g. `384`).
    pub dimensions: usize,
    /// Whether emitted vectors are L2-normalized unit vectors.
    pub normalized: bool,
}

impl EmbeddingModelId {
    /// Construct a validated model ID.
    pub fn new(name: impl Into<String>, version: impl Into<String>, dimensions: usize) -> Self {
        Self {
            name: name.into(),
            version: version.into(),
            dimensions,
            normalized: true,
        }
    }

    /// Return `true` if `other` produces vectors in the exact same embedding space.
    pub fn is_compatible_with(&self, other: &Self) -> bool {
        self.name == other.name
            && self.version == other.version
            && self.dimensions == other.dimensions
            && self.normalized == other.normalized
    }
}

/// Lazy lifecycle state of a local embedding model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelLoadState {
    /// Model metadata configured; weights are not loaded into RAM/GPU.
    Unloaded,
    /// Weights are currently resident in RAM/GPU memory.
    Loaded,
}

/// Trait implemented by real local embedding backends (e.g., Candle Metal/CPU).
pub trait Embedder: Send + Sync {
    /// Model identity and dimension metadata.
    fn model_id(&self) -> &EmbeddingModelId;

    /// Active compute backend (`Metal` or `Cpu`).
    fn backend(&self) -> ComputeBackend;

    /// Current resident memory state.
    fn load_state(&self) -> ModelLoadState;

    /// Compute normalized embeddings for a batch of input texts.
    fn embed_batch(&self, texts: &[&str]) -> EmbeddingResult<Vec<Vec<f32>>>;

    /// Release model weights and GPU buffers when idle.
    fn unload(&self);
}
