//! Axum routes translating OpenAI-compatible HTTP requests into `LatoEngine` executions.

use crate::streaming::sse_passthrough_response;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use lato_analytics::{SavingsReport, UsageSummary};
use lato_cache::InvalidationFilter;
use lato_core::{
    EngineOutcome, LatoEngine, MessageRole, NormalizedMessage, NormalizedRequest,
    RequestSafetyFlags, SamplingParams, StructuredOutputSpec, ToolDefinition,
};
use lato_providers::{AiProvider, ApiKey, ProviderCallerAdapter};
use lato_security::redact_secrets;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::Arc;

/// Shared state mounted on the Axum gateway router.
#[derive(Clone)]
pub struct GatewayState {
    /// Core optimization & exact cache engine.
    pub engine: LatoEngine,
    /// Upstream AI provider adapter.
    pub provider: Arc<dyn AiProvider>,
    /// Optional bearer token required for gateway requests (used if optional remote access enabled).
    pub auth_token: Option<ApiKey>,
}

impl std::fmt::Debug for GatewayState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GatewayState")
            .field("provider", &self.provider.name())
            .field("auth_enabled", &self.auth_token.is_some())
            .finish_non_exhaustive()
    }
}

/// Build the Axum router exposing health, stats, cache purge, and `/v1/chat/completions`.
pub fn build_router(state: GatewayState) -> Router {
    Router::new()
        .route("/health", get(handle_health))
        .route("/v1/stats", get(handle_stats))
        .route("/v1/chat/completions", post(handle_chat_completions))
        .route("/v1/cache/purge", post(handle_purge))
        .with_state(state)
}

fn check_auth(headers: &HeaderMap, expected: &Option<ApiKey>) -> Option<Response> {
    let Some(expected_key) = expected else {
        return None;
    };
    let provided = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer "));
    let authorized = provided.is_some_and(|tok| expected_key.matches_constant_time(tok));
    if authorized {
        None
    } else {
        Some(
            (
                StatusCode::UNAUTHORIZED,
                Json(json!({ "error": { "message": "unauthorized", "type": "auth_error" } })),
            )
                .into_response(),
        )
    }
}

async fn handle_health(State(state): State<GatewayState>) -> Response {
    match state.engine.cache().database().integrity_check() {
        Ok(db) => {
            let status = if db.ok {
                StatusCode::OK
            } else {
                StatusCode::SERVICE_UNAVAILABLE
            };
            (
                status,
                Json(json!({
                    "healthy": db.ok,
                    "provider": state.provider.name(),
                    "streaming": state.provider.supports_streaming(),
                    "schema_version": db.schema_version,
                })),
            )
                .into_response()
        }
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "healthy": false, "error": redact_secrets(&err.to_string()) })),
        )
            .into_response(),
    }
}

async fn handle_stats(headers: HeaderMap, State(state): State<GatewayState>) -> Response {
    if let Some(resp) = check_auth(&headers, &state.auth_token) {
        return resp;
    }
    match state.engine.cache().stats() {
        Ok(stats) => {
            let usage = UsageSummary::from(&stats);
            let savings = SavingsReport::from_usage(usage, None);
            (
                StatusCode::OK,
                Json(json!({
                    "cache": stats,
                    "savings": savings,
                })),
            )
                .into_response()
        }
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": redact_secrets(&err.to_string()) })),
        )
            .into_response(),
    }
}

async fn handle_purge(headers: HeaderMap, State(state): State<GatewayState>) -> Response {
    if let Some(resp) = check_auth(&headers, &state.auth_token) {
        return resp;
    }
    match state.engine.cache().invalidate(&InvalidationFilter::All) {
        Ok(report) => (StatusCode::OK, Json(report)).into_response(),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": redact_secrets(&err.to_string()) })),
        )
            .into_response(),
    }
}

async fn handle_chat_completions(
    headers: HeaderMap,
    State(state): State<GatewayState>,
    Json(body): Json<Value>,
) -> Response {
    if let Some(resp) = check_auth(&headers, &state.auth_token) {
        return resp;
    }

    let is_stream = body.get("stream").and_then(Value::as_bool).unwrap_or(false);
    let namespace = headers
        .get("x-lato-namespace")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&state.engine.config().cache.default_namespace);
    let bypass_header = headers
        .get("x-lato-cache-bypass")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("true") || v == "1");

    let req =
        match parse_openai_chat_request(&body, state.provider.name(), namespace, bypass_header) {
            Ok(r) => r,
            Err(msg) => {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({ "error": { "message": msg, "type": "invalid_request_error" } })),
                )
                    .into_response();
            }
        };

    // Streaming requests bypass exact caching to preserve real-time SSE semantics and TTFB.
    if is_stream {
        if !state.provider.supports_streaming() {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": { "message": "provider does not support streaming" } })),
            )
                .into_response();
        }
        return match state.provider.complete_stream(&req).await {
            Ok(stream) => sse_passthrough_response(stream, "BYPASS-STREAM"),
            Err(err) => (
                StatusCode::BAD_GATEWAY,
                Json(json!({ "error": { "message": redact_secrets(&err.to_string()) } })),
            )
                .into_response(),
        };
    }

    struct DynProviderAdapter(Arc<dyn AiProvider>);
    impl lato_core::ProviderCaller for DynProviderAdapter {
        fn call<'a>(&'a self, request: &'a NormalizedRequest) -> lato_core::ProviderFuture<'a> {
            Box::pin(async move { self.0.complete(request).await.map_err(|e| e.to_string()) })
        }
    }
    let _ = std::marker::PhantomData::<ProviderCallerAdapter<lato_providers::OpenAiProvider>>;
    let adapter = DynProviderAdapter(state.provider.clone());

    match state.engine.execute(&req, &adapter).await {
        Ok(engine_resp) => {
            let (cache_label, include_key) = match &engine_resp.outcome {
                EngineOutcome::ExactCacheHit => ("HIT", true),
                EngineOutcome::CacheMissStored => ("MISS", true),
                EngineOutcome::CacheMissResponseBypassed { .. } => ("BYPASS-RESP", false),
                EngineOutcome::Bypassed { .. } => ("BYPASS", false),
            };

            let mut resp = Response::new(axum::body::Body::from(engine_resp.payload));
            *resp.status_mut() = StatusCode::OK;
            let resp_headers = resp.headers_mut();
            resp_headers.insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/json"),
            );
            resp_headers.insert("x-lato-cache", HeaderValue::from_static(cache_label));
            if let Ok(lat) = HeaderValue::from_str(&engine_resp.latency_us.to_string()) {
                resp_headers.insert("x-lato-latency-us", lat);
            }
            if include_key
                && let Some(prefix) = engine_resp.cache_key.blake3_hex.get(..16)
                && let Ok(hv) = HeaderValue::from_str(prefix)
            {
                resp_headers.insert("x-lato-cache-key", hv);
            }
            resp
        }
        Err(err) => (
            StatusCode::BAD_GATEWAY,
            Json(json!({ "error": { "message": redact_secrets(&err.to_string()) } })),
        )
            .into_response(),
    }
}

/// Translate an OpenAI-compatible Chat Completions JSON body into a [`NormalizedRequest`].
pub fn parse_openai_chat_request(
    body: &Value,
    provider: &str,
    namespace: &str,
    bypass_header: bool,
) -> Result<NormalizedRequest, String> {
    let model = body
        .get("model")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "missing required 'model' field".to_owned())?;

    let raw_messages = body
        .get("messages")
        .and_then(Value::as_array)
        .ok_or_else(|| "missing required 'messages' array".to_owned())?;

    let mut system_parts = Vec::new();
    let mut messages = Vec::with_capacity(raw_messages.len());

    for item in raw_messages {
        let role_str = item.get("role").and_then(Value::as_str).unwrap_or("user");
        let content = match item.get("content") {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Null) | None => String::new(),
            Some(other) => other.to_string(),
        };
        let role = match role_str {
            "system" => {
                system_parts.push(content);
                continue;
            }
            "developer" => MessageRole::Developer,
            "user" => MessageRole::User,
            "assistant" => MessageRole::Assistant,
            "tool" => MessageRole::Tool,
            other => return Err(format!("unsupported message role: {other}")),
        };
        let name = item.get("name").and_then(Value::as_str).map(str::to_owned);
        let tool_call_id = item
            .get("tool_call_id")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let tool_calls = item
            .get("tool_calls")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        messages.push(NormalizedMessage {
            role,
            content,
            name,
            tool_call_id,
            tool_calls,
        });
    }

    let system_instructions = if system_parts.is_empty() {
        None
    } else {
        Some(system_parts.join("\n\n"))
    };

    let tools = body
        .get("tools")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|t| {
                    let f = t.get("function").unwrap_or(t);
                    let name = f.get("name").and_then(Value::as_str)?;
                    Some(ToolDefinition {
                        name: name.to_owned(),
                        description: f
                            .get("description")
                            .and_then(Value::as_str)
                            .map(str::to_owned),
                        parameters: f.get("parameters").cloned().unwrap_or(Value::Null),
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    let stop_sequences = match body.get("stop") {
        Some(Value::String(s)) => vec![s.clone()],
        Some(Value::Array(arr)) => arr
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect(),
        _ => Vec::new(),
    };

    let sampling = SamplingParams {
        temperature: body.get("temperature").and_then(Value::as_f64),
        top_p: body.get("top_p").and_then(Value::as_f64),
        top_k: body.get("top_k").and_then(Value::as_u64).map(|v| v as u32),
        max_tokens: body
            .get("max_tokens")
            .or_else(|| body.get("max_completion_tokens"))
            .and_then(Value::as_u64)
            .map(|v| v as u32),
        seed: body.get("seed").and_then(Value::as_i64),
        stop_sequences,
        presence_penalty: body.get("presence_penalty").and_then(Value::as_f64),
        frequency_penalty: body.get("frequency_penalty").and_then(Value::as_f64),
    };

    let response_format = body.get("response_format").and_then(|rf| {
        let format_type = rf.get("type").and_then(Value::as_str)?.to_owned();
        let js = rf.get("json_schema");
        Some(StructuredOutputSpec {
            format_type,
            schema_name: js
                .and_then(|j| j.get("name"))
                .and_then(Value::as_str)
                .map(str::to_owned),
            schema: js.and_then(|j| j.get("schema")).cloned(),
            strict: js.and_then(|j| j.get("strict")).and_then(Value::as_bool),
        })
    });

    let mut extra_config = BTreeMap::new();
    for key in ["reasoning_effort", "parallel_tool_calls", "n"] {
        if let Some(val) = body.get(key) {
            extra_config.insert(key.to_owned(), val.clone());
        }
    }

    Ok(NormalizedRequest {
        namespace: namespace.to_owned(),
        provider: provider.to_owned(),
        model: model.to_owned(),
        system_instructions,
        messages,
        tools,
        tool_choice: body.get("tool_choice").cloned(),
        sampling,
        response_format,
        extra_config,
        conversation_context_hash: None,
        safety: RequestSafetyFlags {
            cache_bypass: bypass_header,
            ..Default::default()
        },
        tags: Vec::new(),
    })
}
