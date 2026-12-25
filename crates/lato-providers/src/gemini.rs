//! Google Gemini `generateContent` adapter.
//!
//! Authenticates strictly via the `x-goog-api-key` HTTP header (never query strings)
//! so credentials cannot leak into URLs, proxies, or logs.

use crate::traits::{
    AiProvider, ProviderByteStream, ProviderConfig, ProviderError, ProviderFuture, ProviderKind,
    ProviderResult, ProviderStreamFuture, send_with_retry,
};
use futures_util::StreamExt;
use lato_cache::CacheTokenUsage;
use lato_core::{MessageRole, NormalizedRequest, ProviderResponse};
use lato_security::redact_secrets;
use serde_json::{Map, Value, json};

/// Google Gemini HTTP adapter.
#[derive(Debug, Clone)]
pub struct GeminiProvider {
    config: ProviderConfig,
    client: reqwest::Client,
    label: String,
}

impl GeminiProvider {
    /// Construct a Gemini adapter (requires an API key).
    pub fn new(config: ProviderConfig) -> ProviderResult<Self> {
        if config.api_key.is_none() {
            return Err(ProviderError::Config(
                "Gemini provider requires api_key".into(),
            ));
        }
        let client = config.build_http_client()?;
        let label = config
            .provider_label
            .clone()
            .unwrap_or_else(|| "gemini".into());
        Ok(Self {
            config,
            client,
            label,
        })
    }

    fn endpoint(&self, model: &str, stream: bool) -> String {
        let base = self.config.base_url.trim_end_matches('/');
        let action = if stream {
            "streamGenerateContent?alt=sse"
        } else {
            "generateContent"
        };
        format!("{base}/v1beta/models/{model}:{action}")
    }

    fn build_request(
        &self,
        model: &str,
        body: &Value,
        stream: bool,
    ) -> ProviderResult<reqwest::RequestBuilder> {
        let key = self
            .config
            .api_key
            .as_ref()
            .ok_or_else(|| ProviderError::Config("missing API key".into()))?;
        let mut req = self
            .client
            .post(self.endpoint(model, stream))
            .header("x-goog-api-key", key.expose_secret())
            .json(body);
        for (k, v) in &self.config.extra_headers {
            req = req.header(k, v);
        }
        Ok(req)
    }
}

/// Convert a [`NormalizedRequest`] into a Gemini `generateContent` JSON body.
pub fn build_gemini_body(request: &NormalizedRequest) -> Value {
    let mut system_parts = Vec::new();
    if let Some(sys) = &request.system_instructions {
        system_parts.push(json!({ "text": sys }));
    }

    let mut contents = Vec::new();
    for msg in &request.messages {
        match msg.role {
            MessageRole::System | MessageRole::Developer => {
                system_parts.push(json!({ "text": msg.content }));
            }
            MessageRole::User => {
                contents.push(json!({
                    "role": "user",
                    "parts": [{ "text": msg.content }]
                }));
            }
            MessageRole::Assistant => {
                contents.push(json!({
                    "role": "model",
                    "parts": [{ "text": msg.content }]
                }));
            }
            MessageRole::Tool => {
                contents.push(json!({
                    "role": "user",
                    "parts": [{
                        "functionResponse": {
                            "name": msg.name.as_deref().unwrap_or("tool"),
                            "response": { "content": msg.content }
                        }
                    }]
                }));
            }
        }
    }

    let mut body = Map::new();
    body.insert("contents".into(), Value::Array(contents));
    if !system_parts.is_empty() {
        body.insert("systemInstruction".into(), json!({ "parts": system_parts }));
    }

    if !request.tools.is_empty() {
        let decls: Vec<Value> = request
            .tools
            .iter()
            .map(|t| {
                json!({
                    "name": t.name,
                    "description": t.description,
                    "parameters": t.parameters,
                })
            })
            .collect();
        body.insert("tools".into(), json!([{ "functionDeclarations": decls }]));
    }

    let mut gen_cfg = Map::new();
    let s = &request.sampling;
    if let Some(v) = s.temperature {
        gen_cfg.insert("temperature".into(), json!(v));
    }
    if let Some(v) = s.top_p {
        gen_cfg.insert("topP".into(), json!(v));
    }
    if let Some(v) = s.top_k {
        gen_cfg.insert("topK".into(), json!(v));
    }
    if let Some(v) = s.max_tokens {
        gen_cfg.insert("maxOutputTokens".into(), json!(v));
    }
    if !s.stop_sequences.is_empty() {
        gen_cfg.insert("stopSequences".into(), json!(s.stop_sequences));
    }
    if let Some(rf) = &request.response_format
        && rf.format_type != "text"
    {
        gen_cfg.insert("responseMimeType".into(), json!("application/json"));
        if let Some(schema) = &rf.schema {
            gen_cfg.insert("responseSchema".into(), schema.clone());
        }
    }
    if !gen_cfg.is_empty() {
        body.insert("generationConfig".into(), Value::Object(gen_cfg));
    }

    Value::Object(body)
}

/// Extract honest token usage and `functionCall` presence from a Gemini response JSON payload.
pub fn parse_gemini_metadata(payload: &[u8]) -> (CacheTokenUsage, bool) {
    let Ok(val) = serde_json::from_slice::<Value>(payload) else {
        return (CacheTokenUsage::default(), false);
    };
    let usage = val.get("usageMetadata");
    let input_tokens = usage
        .and_then(|u| u.get("promptTokenCount"))
        .and_then(Value::as_u64);
    let output_tokens = usage
        .and_then(|u| u.get("candidatesTokenCount"))
        .and_then(Value::as_u64);
    let provider_cached_tokens = usage
        .and_then(|u| u.get("cachedContentTokenCount"))
        .and_then(Value::as_u64);

    let has_tool_calls = val
        .get("candidates")
        .and_then(Value::as_array)
        .is_some_and(|cands| {
            cands.iter().any(|c| {
                c.get("content")
                    .and_then(|ct| ct.get("parts"))
                    .and_then(Value::as_array)
                    .is_some_and(|parts| parts.iter().any(|p| p.get("functionCall").is_some()))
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

impl AiProvider for GeminiProvider {
    fn kind(&self) -> ProviderKind {
        ProviderKind::Gemini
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
            let body = build_gemini_body(request);
            let resp = send_with_retry(self.config.retry_policy, || async {
                let req = self
                    .build_request(&request.model, &body, false)
                    .expect("validated Gemini request builder");
                req.send().await
            })
            .await?;

            let bytes = resp
                .bytes()
                .await
                .map_err(|e| ProviderError::Network(redact_secrets(&e.to_string())))?;
            let (usage, has_tool_calls) = parse_gemini_metadata(&bytes);
            Ok(ProviderResponse {
                payload: bytes.to_vec(),
                usage,
                has_tool_calls,
            })
        })
    }

    fn complete_stream<'a>(&'a self, request: &'a NormalizedRequest) -> ProviderStreamFuture<'a> {
        Box::pin(async move {
            let body = build_gemini_body(request);
            let resp = send_with_retry(self.config.retry_policy, || async {
                let req = self
                    .build_request(&request.model, &body, true)
                    .expect("validated Gemini request builder");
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
