//! OpenAI Chat Completions adapter (`/v1/chat/completions`).

use crate::traits::{
    AiProvider, ProviderByteStream, ProviderConfig, ProviderError, ProviderFuture, ProviderKind,
    ProviderResult, ProviderStreamFuture, send_with_retry,
};
use futures_util::StreamExt;
use lato_cache::CacheTokenUsage;
use lato_core::{MessageRole, NormalizedRequest, ProviderResponse};
use lato_security::redact_secrets;
use serde_json::{Map, Value, json};

/// OpenAI Chat Completions HTTP adapter.
#[derive(Debug, Clone)]
pub struct OpenAiProvider {
    config: ProviderConfig,
    client: reqwest::Client,
    label: String,
    require_api_key: bool,
}

impl OpenAiProvider {
    /// Construct an OpenAI adapter (requires an API key).
    pub fn new(config: ProviderConfig) -> ProviderResult<Self> {
        if config.api_key.is_none() {
            return Err(ProviderError::Config(
                "OpenAI provider requires api_key".into(),
            ));
        }
        Self::new_inner(config, true)
    }

    /// Construct an OpenAI-compatible adapter where `api_key` may be omitted (e.g. Ollama/vLLM).
    pub(crate) fn new_compatible(config: ProviderConfig) -> ProviderResult<Self> {
        Self::new_inner(config, false)
    }

    fn new_inner(config: ProviderConfig, require_api_key: bool) -> ProviderResult<Self> {
        let client = config.build_http_client()?;
        let label = config
            .provider_label
            .clone()
            .unwrap_or_else(|| config.kind.as_str().to_owned());
        Ok(Self {
            config,
            client,
            label,
            require_api_key,
        })
    }

    fn endpoint(&self) -> String {
        let base = self.config.base_url.trim_end_matches('/');
        if base.ends_with("/v1") {
            format!("{base}/chat/completions")
        } else {
            format!("{base}/v1/chat/completions")
        }
    }

    fn build_request(&self, body: &Value) -> ProviderResult<reqwest::RequestBuilder> {
        let mut req = self.client.post(self.endpoint()).json(body);
        if let Some(key) = &self.config.api_key {
            req = req.bearer_auth(key.expose_secret());
        } else if self.require_api_key {
            return Err(ProviderError::Config("missing API key".into()));
        }
        for (k, v) in &self.config.extra_headers {
            req = req.header(k, v);
        }
        Ok(req)
    }
}

/// Convert a [`NormalizedRequest`] into an OpenAI Chat Completions JSON body.
pub fn build_openai_body(request: &NormalizedRequest, stream: bool) -> Value {
    let mut messages = Vec::new();
    if let Some(sys) = &request.system_instructions {
        messages.push(json!({ "role": "system", "content": sys }));
    }
    for msg in &request.messages {
        let role = match msg.role {
            MessageRole::System => "system",
            MessageRole::Developer => "developer",
            MessageRole::User => "user",
            MessageRole::Assistant => "assistant",
            MessageRole::Tool => "tool",
        };
        let mut m = Map::new();
        m.insert("role".into(), json!(role));
        m.insert("content".into(), json!(msg.content));
        if let Some(name) = &msg.name {
            m.insert("name".into(), json!(name));
        }
        if let Some(id) = &msg.tool_call_id {
            m.insert("tool_call_id".into(), json!(id));
        }
        if !msg.tool_calls.is_empty() {
            m.insert("tool_calls".into(), json!(msg.tool_calls));
        }
        messages.push(Value::Object(m));
    }

    let mut body = Map::new();
    body.insert("model".into(), json!(request.model));
    body.insert("messages".into(), Value::Array(messages));
    body.insert("stream".into(), json!(stream));
    if stream {
        body.insert("stream_options".into(), json!({ "include_usage": true }));
    }

    if !request.tools.is_empty() {
        let tools: Vec<Value> = request
            .tools
            .iter()
            .map(|t| {
                json!({
                    "type": "function",
                    "function": {
                        "name": t.name,
                        "description": t.description,
                        "parameters": t.parameters,
                    }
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
    if let Some(v) = s.max_tokens {
        body.insert("max_tokens".into(), json!(v));
    }
    if let Some(v) = s.seed {
        body.insert("seed".into(), json!(v));
    }
    if !s.stop_sequences.is_empty() {
        body.insert("stop".into(), json!(s.stop_sequences));
    }
    if let Some(v) = s.presence_penalty {
        body.insert("presence_penalty".into(), json!(v));
    }
    if let Some(v) = s.frequency_penalty {
        body.insert("frequency_penalty".into(), json!(v));
    }

    if let Some(rf) = &request.response_format {
        let rf_val = match rf.format_type.as_str() {
            "json_schema" => json!({
                "type": "json_schema",
                "json_schema": {
                    "name": rf.schema_name.as_deref().unwrap_or("response"),
                    "schema": rf.schema.clone().unwrap_or_else(|| json!({})),
                    "strict": rf.strict.unwrap_or(false),
                }
            }),
            other => json!({ "type": other }),
        };
        body.insert("response_format".into(), rf_val);
    }

    for (k, v) in &request.extra_config {
        body.entry(k.clone()).or_insert_with(|| v.clone());
    }

    Value::Object(body)
}

/// Extract honest token usage and tool-call presence from an OpenAI response JSON payload.
pub fn parse_openai_metadata(payload: &[u8]) -> (CacheTokenUsage, bool) {
    let Ok(val) = serde_json::from_slice::<Value>(payload) else {
        return (CacheTokenUsage::default(), false);
    };
    let usage = val.get("usage");
    let input_tokens = usage
        .and_then(|u| u.get("prompt_tokens"))
        .and_then(Value::as_u64);
    let output_tokens = usage
        .and_then(|u| u.get("completion_tokens"))
        .and_then(Value::as_u64);
    let provider_cached_tokens = usage
        .and_then(|u| u.get("prompt_tokens_details"))
        .and_then(|d| d.get("cached_tokens"))
        .and_then(Value::as_u64);

    let has_tool_calls = val
        .get("choices")
        .and_then(Value::as_array)
        .is_some_and(|choices| {
            choices.iter().any(|c| {
                c.get("message")
                    .and_then(|m| m.get("tool_calls"))
                    .and_then(Value::as_array)
                    .is_some_and(|tc| !tc.is_empty())
                    || c.get("finish_reason").and_then(Value::as_str) == Some("tool_calls")
            })
        });

    (
        CacheTokenUsage {
            input_tokens,
            output_tokens,
            provider_cached_tokens,
        },
        has_tool_calls,
    )
}

impl AiProvider for OpenAiProvider {
    fn kind(&self) -> ProviderKind {
        self.config.kind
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
            let body = build_openai_body(request, false);
            let resp = send_with_retry(self.config.retry_policy, || async {
                let req = self
                    .build_request(&body)
                    .expect("validated OpenAI request builder");
                req.send().await
            })
            .await?;

            let bytes = resp
                .bytes()
                .await
                .map_err(|e| ProviderError::Network(redact_secrets(&e.to_string())))?;
            let (usage, has_tool_calls) = parse_openai_metadata(&bytes);
            Ok(ProviderResponse {
                payload: bytes.to_vec(),
                usage,
                has_tool_calls,
            })
        })
    }

    fn complete_stream<'a>(&'a self, request: &'a NormalizedRequest) -> ProviderStreamFuture<'a> {
        Box::pin(async move {
            let body = build_openai_body(request, true);
            let resp = send_with_retry(self.config.retry_policy, || async {
                let req = self
                    .build_request(&body)
                    .expect("validated OpenAI request builder");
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
