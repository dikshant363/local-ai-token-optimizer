//! OpenAI-compatible provider adapter (e.g., Ollama, vLLM, LM Studio, local inference).

use crate::openai::OpenAiProvider;
use crate::traits::{
    AiProvider, ProviderConfig, ProviderFuture, ProviderKind, ProviderResult, ProviderStreamFuture,
};
use lato_core::NormalizedRequest;

/// Reuses [`OpenAiProvider`] with optional API key and configurable base URL/label.
#[derive(Debug, Clone)]
pub struct OpenAiCompatibleProvider {
    inner: OpenAiProvider,
}

impl OpenAiCompatibleProvider {
    /// Construct a new OpenAI-compatible adapter.
    pub fn new(mut config: ProviderConfig) -> ProviderResult<Self> {
        config.kind = ProviderKind::Compatible;
        let inner = OpenAiProvider::new_compatible(config)?;
        Ok(Self { inner })
    }
}

impl AiProvider for OpenAiCompatibleProvider {
    fn kind(&self) -> ProviderKind {
        ProviderKind::Compatible
    }

    fn name(&self) -> &str {
        self.inner.name()
    }

    fn supports_streaming(&self) -> bool {
        true
    }

    fn supports_prompt_caching(&self) -> bool {
        false
    }

    fn complete<'a>(&'a self, request: &'a NormalizedRequest) -> ProviderFuture<'a> {
        self.inner.complete(request)
    }

    fn complete_stream<'a>(&'a self, request: &'a NormalizedRequest) -> ProviderStreamFuture<'a> {
        self.inner.complete_stream(request)
    }
}
