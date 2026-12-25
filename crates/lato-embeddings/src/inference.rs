//! Local model asset validation and lazy lifecycle wrapper.
//!
//! No model weights are bundled in the repository and no fake embeddings are produced.
//! When local safetensors weights + tokenizer JSON are configured and the `candle` feature
//! is wired to Candle runtime crates, `EmbeddingService` manages lazy load & idle unload.

use crate::metal::{BackendStatus, select_backend};
use crate::model::{EmbeddingModelId, ModelLoadState};
use crate::{EmbeddingError, EmbeddingResult};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

/// Paths to validated local embedding model assets on disk.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelFiles {
    /// Model identity and revision tag.
    pub model_id: EmbeddingModelId,
    /// Path to `config.json`.
    pub config_path: PathBuf,
    /// Path to `tokenizer.json`.
    pub tokenizer_path: PathBuf,
    /// Path to `model.safetensors`.
    pub weights_path: PathBuf,
}

impl ModelFiles {
    /// Verify that all required local model files exist on disk without downloading anything.
    pub fn validate_local_files(&self) -> EmbeddingResult<()> {
        for (label, path) in [
            ("config.json", &self.config_path),
            ("tokenizer.json", &self.tokenizer_path),
            ("model.safetensors", &self.weights_path),
        ] {
            if !path.is_file() {
                return Err(EmbeddingError::ModelUnavailable(format!(
                    "missing local {label} at {}",
                    path.display()
                )));
            }
        }
        Ok(())
    }
}

/// Read-only status snapshot of the local embedding subsystem.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LoadedModelInfo {
    /// Configured model identity (if any).
    pub model_id: Option<EmbeddingModelId>,
    /// Current resident memory state.
    pub state: ModelLoadState,
    /// Selected compute backend & fallback details.
    pub backend: BackendStatus,
}

/// Lazy lifecycle coordinator for local embedding models.
#[derive(Debug, Clone)]
pub struct EmbeddingService {
    inner: Arc<Mutex<ServiceState>>,
    prefer_metal: bool,
}

#[derive(Debug)]
struct ServiceState {
    files: Option<ModelFiles>,
    state: ModelLoadState,
}

impl EmbeddingService {
    /// Create an unloaded embedding service with zero memory/GPU footprint at startup.
    pub fn new(prefer_metal: bool) -> Self {
        Self {
            inner: Arc::new(Mutex::new(ServiceState {
                files: None,
                state: ModelLoadState::Unloaded,
            })),
            prefer_metal,
        }
    }

    /// Register local model files after validating their presence on disk.
    pub fn configure_model(&self, files: ModelFiles) -> EmbeddingResult<()> {
        files.validate_local_files()?;
        let mut st = self
            .inner
            .lock()
            .map_err(|_| EmbeddingError::Inference("embedding state lock poisoned".into()))?;
        st.files = Some(files);
        st.state = ModelLoadState::Unloaded;
        Ok(())
    }

    /// Release any resident model resources and return to `ModelLoadState::Unloaded`.
    pub fn unload(&self) {
        if let Ok(mut st) = self.inner.lock() {
            st.state = ModelLoadState::Unloaded;
        }
    }

    /// Return honest current backend and model-loading state.
    pub fn status(&self) -> LoadedModelInfo {
        let backend = select_backend(self.prefer_metal);
        match self.inner.lock() {
            Ok(st) => LoadedModelInfo {
                model_id: st.files.as_ref().map(|f| f.model_id.clone()),
                state: st.state,
                backend,
            },
            Err(_) => LoadedModelInfo {
                model_id: None,
                state: ModelLoadState::Unloaded,
                backend,
            },
        }
    }
}
