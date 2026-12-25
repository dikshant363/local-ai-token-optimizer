//! Extensible AI provider adapters for LATO.
//!
//! Supports OpenAI, Anthropic, Google Gemini, and OpenAI-compatible endpoints
//! with streaming, tool-call detection, structured outputs, retry policies,
//! usage extraction, and secret-redacted errors.

pub mod anthropic;
pub mod compatible;
pub mod gemini;
pub mod openai;
pub mod traits;

pub use anthropic::AnthropicProvider;
pub use compatible::OpenAiCompatibleProvider;
pub use gemini::GeminiProvider;
pub use openai::OpenAiProvider;
pub use traits::{
    AiProvider, ApiKey, ProviderByteStream, ProviderCallerAdapter, ProviderConfig, ProviderError,
    ProviderFuture, ProviderKind, ProviderResult, ProviderStreamFuture, RetryPolicy,
};
