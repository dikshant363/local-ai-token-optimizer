//! Provider trait, secret-safe API key wrapper, retry policy, and error types.

use bytes::Bytes;
use futures_util::Stream;
use lato_core::{
    NormalizedRequest, ProviderCaller, ProviderFuture as CoreProviderFuture, ProviderResponse,
};
use lato_security::redact_secrets;
use reqwest::Response;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;
use thiserror::Error;

/// Secret-safe API key wrapper. `Debug` always prints `[REDACTED]`.
#[derive(Clone, PartialEq, Eq)]
pub struct ApiKey(Arc<str>);

impl ApiKey {
    /// Wrap a raw API key string.
    pub fn new(value: impl Into<String>) -> Self {
        Self(Arc::from(value.into()))
    }

    /// Verify a candidate token against this secret using fixed-size BLAKE3 constant-time equality.
    pub fn matches_constant_time(&self, candidate: &str) -> bool {
        blake3_eq(self.0.as_bytes(), candidate.as_bytes())
    }

    /// Borrow the raw secret string exclusively when setting HTTP auth headers.
    pub(crate) fn expose_secret(&self) -> &str {
        &self.0
    }
}

fn blake3_eq(a: &[u8], b: &[u8]) -> bool {
    // Compare fixed-length digests via constant-time fold so length and content don't short-circuit.
    let ha = lato_cache_hash_bytes(a);
    let hb = lato_cache_hash_bytes(b);
    let mut diff = 0u8;
    for (x, y) in ha.iter().zip(hb.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn lato_cache_hash_bytes(bytes: &[u8]) -> [u8; 32] {
    blake3::hash(bytes).into()
}

impl fmt::Debug for ApiKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ApiKey([REDACTED])")
    }
}

/// Known AI provider adapter types.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderKind {
    /// OpenAI Chat Completions API.
    OpenAi,
    /// Anthropic Messages API.
    Anthropic,
    /// Google Gemini `generateContent` API.
    Gemini,
    /// Any OpenAI-compatible HTTP endpoint (e.g., Ollama, vLLM, LM Studio, proxies).
    Compatible,
}

impl ProviderKind {
    /// Stable lowercase identifier.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::OpenAi => "openai",
            Self::Anthropic => "anthropic",
            Self::Gemini => "gemini",
            Self::Compatible => "compatible",
        }
    }
}

/// Exponential backoff retry policy for transient upstream errors.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct RetryPolicy {
    /// Maximum retry attempts after the initial request (0 disables retries).
    pub max_retries: u32,
    /// Initial backoff delay before the first retry.
    pub base_delay_ms: u64,
    /// Maximum backoff cap.
    pub max_delay_ms: u64,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            max_retries: 2,
            base_delay_ms: 250,
            max_delay_ms: 5_000,
        }
    }
}

impl RetryPolicy {
    /// Compute delay for retry `attempt` (0-indexed), respecting an optional `Retry-After` header.
    pub fn delay_for(&self, attempt: u32, retry_after_secs: Option<u64>) -> Duration {
        if let Some(secs) = retry_after_secs {
            return Duration::from_secs(secs.min(60));
        }
        let mult = 1u64.checked_shl(attempt.min(16)).unwrap_or(u64::MAX);
        let ms = self
            .base_delay_ms
            .saturating_mul(mult)
            .min(self.max_delay_ms);
        Duration::from_millis(ms)
    }

    /// Return `true` if the HTTP status code is safe and worthwhile to retry.
    pub fn is_retryable_status(status: u16) -> bool {
        matches!(status, 429 | 502 | 503 | 504)
    }
}

/// Configuration for constructing an HTTP provider adapter.
#[derive(Debug, Clone)]
pub struct ProviderConfig {
    /// Provider kind.
    pub kind: ProviderKind,
    /// Base URL without trailing slash (e.g., `https://api.openai.com`).
    pub base_url: String,
    /// Optional API key (required for OpenAI/Anthropic/Gemini; optional for local compatible endpoints).
    pub api_key: Option<ApiKey>,
    /// Request timeout.
    pub timeout: Duration,
    /// Retry policy for transient failures (`429`, `502`, `503`, `504`).
    pub retry_policy: RetryPolicy,
    /// Optional logical provider name override (used by `Compatible` adapters).
    pub provider_label: Option<String>,
    /// Optional non-secret extra headers (never pass API keys here).
    pub extra_headers: BTreeMap<String, String>,
}

impl ProviderConfig {
    /// Create a default config for a given provider kind and base URL.
    pub fn new(kind: ProviderKind, base_url: impl Into<String>, api_key: Option<ApiKey>) -> Self {
        Self {
            kind,
            base_url: base_url.into().trim_end_matches('/').to_owned(),
            api_key,
            timeout: Duration::from_secs(60),
            retry_policy: RetryPolicy::default(),
            provider_label: None,
            extra_headers: BTreeMap::new(),
        }
    }

    /// Build a reusable `reqwest::Client` configured with `rustls` and timeout.
    pub(crate) fn build_http_client(&self) -> ProviderResult<reqwest::Client> {
        reqwest::Client::builder()
            .timeout(self.timeout)
            .build()
            .map_err(|e| ProviderError::Network(redact_secrets(&e.to_string())))
    }
}

/// Structured provider error with secrets guaranteed redacted.
#[derive(Debug, Error)]
pub enum ProviderError {
    /// Authentication or authorization failure (`401`/`403`). Never retried.
    #[error("provider authentication failed (status {status}): {message}")]
    Auth {
        /// HTTP status code.
        status: u16,
        /// Redacted error detail.
        message: String,
    },

    /// Rate limited (`429`).
    #[error("provider rate limited (retry_after={retry_after_secs:?}s): {message}")]
    RateLimited {
        /// Optional server-provided `Retry-After` seconds.
        retry_after_secs: Option<u64>,
        /// Redacted error detail.
        message: String,
    },

    /// Other non-2xx upstream HTTP error.
    #[error("provider HTTP error (status {status}): {message}")]
    Upstream {
        /// HTTP status code.
        status: u16,
        /// Redacted error detail.
        message: String,
    },

    /// Request timed out.
    #[error("provider request timed out")]
    Timeout,

    /// Network or transport error.
    #[error("provider network error: {0}")]
    Network(String),

    /// Upstream response body was malformed or unexpected.
    #[error("invalid provider response: {0}")]
    InvalidResponse(String),

    /// Requested feature is not supported by this adapter.
    #[error("unsupported provider capability: {0}")]
    Unsupported(String),

    /// Invalid local provider configuration (e.g., missing API key).
    #[error("invalid provider configuration: {0}")]
    Config(String),
}

/// Result alias for provider calls.
pub type ProviderResult<T> = Result<T, ProviderError>;

/// Boxed byte stream returned for SSE/streaming completions.
pub type ProviderByteStream = Pin<Box<dyn Stream<Item = ProviderResult<Bytes>> + Send + 'static>>;

/// Boxed future returned by [`AiProvider::complete`].
pub type ProviderFuture<'a> =
    Pin<Box<dyn Future<Output = ProviderResult<ProviderResponse>> + Send + 'a>>;

/// Boxed future returned by [`AiProvider::complete_stream`].
pub type ProviderStreamFuture<'a> =
    Pin<Box<dyn Future<Output = ProviderResult<ProviderByteStream>> + Send + 'a>>;

/// Common interface implemented by all LATO AI provider adapters.
pub trait AiProvider: Send + Sync {
    /// Provider kind.
    fn kind(&self) -> ProviderKind;

    /// Stable provider label used in cache keys and analytics.
    fn name(&self) -> &str;

    /// Whether this adapter supports streaming SSE responses.
    fn supports_streaming(&self) -> bool;

    /// Whether this adapter exposes/preserves provider-side prompt caching hints.
    fn supports_prompt_caching(&self) -> bool;

    /// Execute a non-streaming completion request.
    fn complete<'a>(&'a self, request: &'a NormalizedRequest) -> ProviderFuture<'a>;

    /// Execute a streaming completion request returning raw SSE bytes.
    fn complete_stream<'a>(&'a self, request: &'a NormalizedRequest) -> ProviderStreamFuture<'a>;
}

/// Adapter bridging any [`AiProvider`] into `lato_core::ProviderCaller` for `LatoEngine`.
#[derive(Debug, Clone)]
pub struct ProviderCallerAdapter<P>(pub Arc<P>);

impl<P: AiProvider> ProviderCaller for ProviderCallerAdapter<P> {
    fn call<'a>(&'a self, request: &'a NormalizedRequest) -> CoreProviderFuture<'a> {
        Box::pin(async move { self.0.complete(request).await.map_err(|e| e.to_string()) })
    }
}

/// Convert a non-2xx `reqwest::Response` into a secret-redacted [`ProviderError`].
pub(crate) async fn response_to_error(resp: Response) -> ProviderError {
    let status = resp.status().as_u16();
    let retry_after = resp
        .headers()
        .get("retry-after")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok());
    let raw_body = resp.text().await.unwrap_or_default();
    let snippet: String = raw_body.chars().take(512).collect();
    let message = redact_secrets(&snippet);

    match status {
        401 | 403 => ProviderError::Auth { status, message },
        429 => ProviderError::RateLimited {
            retry_after_secs: retry_after,
            message,
        },
        _ => ProviderError::Upstream { status, message },
    }
}

/// Convert a `reqwest::Error` into a secret-redacted [`ProviderError`].
pub(crate) fn reqwest_to_error(err: reqwest::Error) -> ProviderError {
    if err.is_timeout() {
        ProviderError::Timeout
    } else {
        ProviderError::Network(redact_secrets(&err.to_string()))
    }
}

/// Execute an HTTP send closure with the configured [`RetryPolicy`].
pub(crate) async fn send_with_retry<F, Fut>(
    policy: RetryPolicy,
    mut make_req: F,
) -> ProviderResult<Response>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<Response, reqwest::Error>>,
{
    let mut attempt = 0u32;
    loop {
        match make_req().await {
            Ok(resp) if resp.status().is_success() => return Ok(resp),
            Ok(resp) => {
                let status = resp.status().as_u16();
                let err = response_to_error(resp).await;
                if attempt < policy.max_retries && RetryPolicy::is_retryable_status(status) {
                    let retry_after = match &err {
                        ProviderError::RateLimited {
                            retry_after_secs, ..
                        } => *retry_after_secs,
                        _ => None,
                    };
                    let delay = policy.delay_for(attempt, retry_after);
                    tracing::debug!(attempt, status, ?delay, "retrying transient provider error");
                    tokio::time::sleep(delay).await;
                    attempt += 1;
                    continue;
                }
                return Err(err);
            }
            Err(raw_err) => {
                let retryable = raw_err.is_timeout() || raw_err.is_connect();
                let err = reqwest_to_error(raw_err);
                if attempt < policy.max_retries && retryable {
                    let delay = policy.delay_for(attempt, None);
                    tracing::debug!(attempt, ?delay, "retrying transient provider network error");
                    tokio::time::sleep(delay).await;
                    attempt += 1;
                    continue;
                }
                return Err(err);
            }
        }
    }
}
