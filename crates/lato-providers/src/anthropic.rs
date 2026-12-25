//! Anthropic Messages API adapter (`/v1/messages`).

use crate::traits::{
    AiProvider, ProviderByteStream, ProviderConfig, ProviderError, ProviderFuture, ProviderKind,
    ProviderResult, ProviderStreamFuture, send_with_retry,
};
use futures_util::StreamExt;
use lato_cache::CacheTokenUsage;
use lato_core::{MessageRole, NormalizedRequest, ProviderResponse};
use lato_security::redact_secrets;
use serde_json::{Map, Value, json};

/// Anthropic API version header sent on all requests.
pub const ANTHROPIC_VERSION: &str = "2023-06-01";

/// Default `max_tokens` required by Anthropic when omitted from a normalized request.
const DEFAULT_ANTHROPIC_MAX_TOKENS: u32 = 4096;

/// Anthropic Messages HTTP adapter.
#[derive(Debug, Clone)]
pub struct AnthropicProvider {
    config: ProviderConfig,
    client: reqwest::Client,
    label: String,
}

impl AnthropicProvider {
    /// Construct an Anthropic adapter (requires an API key).
    pub fn new(config: ProviderConfig) -> ProviderResult<Self> {
        if config.api_key.is_none() {
            return Err(ProviderError::Config(
                "Anthropic provider requires api_key".into(),
            ));
        }
        let client = config.build_http_client()?;
        let label = config
            .provider_label
            .clone()
            .unwrap_or_else(|| "anthropic".into());
        Ok(Self {
            config,
            client,
            label,
        })
    }

    fn endpoint(&self) -> String {
        let base = self.config.base_url.trim_end_matches('/');
        if base.ends_with("/v1") {
            format!("{base}/messages")
        } else {
            format!("{base}/v1/messages")
        }
    }

    fn build_request(&self, body: &Value) -> ProviderResult<reqwest::RequestBuilder> {
        let key = self
            .config
            .api_key
            .as_ref()
            .ok_or_else(|| ProviderError::Config("missing API key".into()))?;
        let mut req = self
            .client
            .post(self.endpoint())
            .header("x-api-key", key.expose_secret())
            .header("anthropic-version", ANTHROPIC_VERSION)
            .json(body);
        for (k, v) in &self.config.extra_headers {
            req = req.header(k, v);
        }
        Ok(req)
    }
}

/// Convert a [`NormalizedRequest`] into an Anthropic Messages JSON body.
pub fn build_anthropic_body(request: &NormalizedRequest, stream: bool) -> Value {
    let mut system_parts = Vec::new();
    if let Some(sys) = &request.system_instructions {
        system_parts.push(sys.clone());
    }

    let mut messages = Vec::new();
    for msg in &request.messages {
        match msg.role {
            MessageRole::System | MessageRole::Developer => {
                system_parts.push(msg.content.clone());
            }
            MessageRole::User => {
                messages.push(json!({ "role": "user", "content": msg.content }));
            }
            MessageRole::Assistant => {
                messages.push(json!({ "role": "assistant", "content": msg.content }));
            }
            MessageRole::Tool => {
                messages.push(json!({
                    "role": "user",
                    "content": [{
                        "type": "tool_result",
                        "tool_use_id": msg.tool_call_id.as_deref().unwrap_or(""),
                        "content": msg.content,
                    }]
                }));
            }
        }
    }

    let mut body = Map::new();
    body.insert("model".into(), json!(request.model));
    body.insert(
        "max_tokens".into(),
        json!(
            request
                .sampling
                .max_tokens
                .unwrap_or(DEFAULT_ANTHROPIC_MAX_TOKENS)
        ),
    );
    body.insert("messages".into(), Value::Array(messages));
    body.insert("stream".into(), json!(stream));

    if !system_parts.is_empty() {
        let joined = system_parts.join("\n\n");
        let enable_ephemeral_cache = request
            .extra_config
            .get("anthropic_cache_system")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if enable_ephemeral_cache {
            body.insert(
                "system".into(),
                json!([{
                    "type": "text",
                    "text": joined,
                    "cache_control": { "type": "ephemeral" }
                }]),
            );
        } else {
            body.insert("system".into(), json!(joined));
        }
    }

    if !request.tools.is_empty() {
        let tools: Vec<Value> = request
            .tools
            .iter()
            .map(|t| {
                json!({
                    "name": t.name,
                    "description": t.description,
                    "input_schema": t.parameters,
                })
            })
            .collect();
        body.insert("tools".into(), Value::Array(tools));
    }
    if let Some(tc) = &request.tool_choice {
        body.insert("tool_choice".into(), tc.clone());
    }

    let s = &request.sampling;
    if let Some(v) = s.temperature {
        body.insert("temperature".into(), json!(v));
    }
    if let Some(v) = s.top_p {
        body.insert("top_p".into(), json!(v));
    }
    if let Some(v) = s.top_k {
        body.insert("top_k".into(), json!(v));
    }
    if !s.stop_sequences.is_empty() {
        body.insert("stop_sequences".into(), json!(s.stop_sequences));
    }

    Value::Object(body)
}

/// Extract honest token usage and `tool_use` presence from an Anthropic response JSON payload.
pub fn parse_anthropic_metadata(payload: &[u8]) -> (CacheTokenUsage, bool) {
    let Ok(val) = serde_json::from_slice::<Value>(payload) else {
        return (CacheTokenUsage::default(), false);
    };
    let usage = val.get("usage");
    let input_tokens = usage
        .and_then(|u| u.get("input_tokens"))
        .and_then(Value::as_u64);
    let output_tokens = usage
        .and_then(|u| u.get("output_tokens"))
        .and_then(Value::as_u64);
    let provider_cached_tokens = usage
        .and_then(|u| u.get("cache_read_input_tokens"))
        .and_then(Value::as_u64);

    let has_tool_calls = val
        .get("content")
        .and_then(Value::as_array)
        .is_some_and(|blocks| {
            blocks
                .iter()
                .any(|b| b.get("type").and_then(Value::as_str) == Some("tool_use"))
        })
        || val.get("stop_reason").and_then(Value::as_str) == Some("tool_use");

    (
        CacheTokenUsage {
            input_tokens,
            output_tokens,
            provider_cached_tokens,
        },
        has_tool_calls,
    )
}

impl AiProvider for AnthropicProvider {
    fn kind(&self) -> ProviderKind {
        ProviderKind::Anthropic
    }

    fn name(&self) -> &str {
        &self.label
    }

    fn supports_streaming(&self) -> bool {
        true
    }

    fn supports_prompt_caching(&self) -> bool {
        true
    }

    fn complete<'a>(&'a self, request: &'a NormalizedRequest) -> ProviderFuture<'a> {
        Box::pin(async move {
            let body = build_anthropic_body(request, false);
            let resp = send_with_retry(self.config.retry_policy, || async {
                let req = self
                    .build_request(&body)
                    .expect("validated Anthropic request builder");
                req.send().await
            })
            .await?;

            let bytes = resp
                .bytes()
                .await
                .map_err(|e| ProviderError::Network(redact_secrets(&e.to_string())))?;
            let (usage, has_tool_calls) = parse_anthropic_metadata(&bytes);
            Ok(ProviderResponse {
                payload: bytes.to_vec(),
                usage,
                has_tool_calls,
            })
        })
    }

    fn complete_stream<'a>(&'a self, request: &'a NormalizedRequest) -> ProviderStreamFuture<'a> {
        Box::pin(async move {
            let body = build_anthropic_body(request, true);
            let resp = send_with_retry(self.config.retry_policy, || async {
                let req = self
                    .build_request(&body)
                    .expect("validated Anthropic request builder");
                req.send().await
            })
            .await?;

            let stream: ProviderByteStream = Box::pin(resp.bytes_stream().map(|item| {
                item.map_err(|e| ProviderError::Network(redact_secrets(&e.to_string())))
            }));
            Ok(stream)
        })
    }
}
