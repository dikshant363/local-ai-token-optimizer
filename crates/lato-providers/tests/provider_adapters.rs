use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use futures_util::StreamExt;
use lato_core::{
    MessageRole, NormalizedMessage, NormalizedRequest, StructuredOutputSpec, ToolDefinition,
};
use lato_providers::{
    AiProvider, AnthropicProvider, ApiKey, GeminiProvider, OpenAiCompatibleProvider,
    OpenAiProvider, ProviderConfig, ProviderError, ProviderKind, RetryPolicy,
};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use tokio::net::TcpListener;

#[derive(Clone, Default)]
struct MockState {
    openai_calls: Arc<AtomicUsize>,
    anthropic_calls: Arc<AtomicUsize>,
    gemini_calls: Arc<AtomicUsize>,
    fail_first_429: bool,
}

async fn start_mock_upstream(state: MockState) -> String {
    let app = Router::new()
        .route("/v1/chat/completions", post(mock_openai))
        .route("/v1/messages", post(mock_anthropic))
        .route("/v1beta/models/{model_action}", post(mock_gemini))
        .with_state(state);
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind mock");
    let addr = listener.local_addr().expect("local addr");
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    format!("http://{addr}")
}

async fn mock_openai(
    State(st): State<MockState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let n = st.openai_calls.fetch_add(1, Ordering::SeqCst);
    let auth = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");

    if auth == "Bearer bad-key" {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "invalid key sk-proj-secret1234567890abcdefghij" })),
        )
            .into_response();
    }

    if st.fail_first_429 && n == 0 {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            [(header::RETRY_AFTER, "0")],
            Json(json!({ "error": "rate limited" })),
        )
            .into_response();
    }

    if body.get("stream").and_then(Value::as_bool) == Some(true) {
        let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"hi\"}}]}\n\ndata: [DONE]\n\n";
        return (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "text/event-stream")],
            sse,
        )
            .into_response();
    }

    if body
        .get("messages")
        .and_then(Value::as_array)
        .is_some_and(|m| {
            m.iter()
                .any(|x| x.get("content").and_then(Value::as_str) == Some("call-tool"))
        })
    {
        return (
            StatusCode::OK,
            Json(json!({
                "choices": [{
                    "finish_reason": "tool_calls",
                    "message": { "role": "assistant", "tool_calls": [{ "id": "call_1" }] }
                }],
                "usage": { "prompt_tokens": 50, "completion_tokens": 10 }
            })),
        )
            .into_response();
    }

    // Verify structured output & tools were forwarded when present.
    let has_schema = body.get("response_format").is_some();
    let has_tools = body.get("tools").is_some();
    (
        StatusCode::OK,
        Json(json!({
            "id": "chatcmpl-mock",
            "choices": [{
                "finish_reason": "stop",
                "message": {
                    "role": "assistant",
                    "content": format!("ok schema={has_schema} tools={has_tools}")
                }
            }],
            "usage": {
                "prompt_tokens": 100,
                "completion_tokens": 25,
                "prompt_tokens_details": { "cached_tokens": 40 }
            }
        })),
    )
        .into_response()
}

async fn mock_anthropic(
    State(st): State<MockState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    st.anthropic_calls.fetch_add(1, Ordering::SeqCst);
    let has_key = headers.get("x-api-key").is_some();
    let version = headers
        .get("anthropic-version")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let has_system = body.get("system").is_some();
    if !has_key || version != "2023-06-01" || !has_system {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "bad headers/system" })),
        )
            .into_response();
    }

    (
        StatusCode::OK,
        Json(json!({
            "id": "msg-mock",
            "content": [{ "type": "text", "text": "anthropic ok" }],
            "stop_reason": "end_turn",
            "usage": {
                "input_tokens": 80,
                "output_tokens": 20,
                "cache_read_input_tokens": 30
            }
        })),
    )
        .into_response()
}

async fn mock_gemini(
    State(st): State<MockState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    Json(body): Json<Value>,
) -> Response {
    st.gemini_calls.fetch_add(1, Ordering::SeqCst);
    // Security invariant: API key MUST be in header, NEVER in URL query string!
    assert!(
        !query.contains_key("key"),
        "Gemini API key leaked into URL query!"
    );
    assert!(headers.get("x-goog-api-key").is_some());
    assert!(body.get("systemInstruction").is_some());

    (
        StatusCode::OK,
        Json(json!({
            "candidates": [{
                "content": { "parts": [{ "text": "gemini ok" }] }
            }],
            "usageMetadata": {
                "promptTokenCount": 90,
                "candidatesTokenCount": 15,
                "cachedContentTokenCount": 25
            }
        })),
    )
        .into_response()
}

#[tokio::test]
async fn openai_retry_streaming_tools_and_error_redaction() {
    let st = MockState {
        fail_first_429: true,
        ..Default::default()
    };
    let base = start_mock_upstream(st.clone()).await;

    let mut cfg = ProviderConfig::new(ProviderKind::OpenAi, &base, Some(ApiKey::new("test-key")));
    cfg.retry_policy = RetryPolicy {
        max_retries: 2,
        base_delay_ms: 10,
        max_delay_ms: 50,
    };
    let provider = OpenAiProvider::new(cfg).expect("provider");

    let mut req = NormalizedRequest::simple("openai", "gpt-4o", "hello");
    req.response_format = Some(StructuredOutputSpec {
        format_type: "json_object".into(),
        schema_name: None,
        schema: None,
        strict: None,
    });
    req.tools.push(ToolDefinition {
        name: "read_file".into(),
        description: Some("Read file".into()),
        parameters: json!({"type":"object"}),
    });

    // First call hits 429 (Retry-After: 0) and succeeds on retry.
    let resp = provider.complete(&req).await.expect("retry succeeds");
    assert_eq!(st.openai_calls.load(Ordering::SeqCst), 2);
    assert_eq!(resp.usage.input_tokens, Some(100));
    assert_eq!(resp.usage.output_tokens, Some(25));
    assert_eq!(resp.usage.provider_cached_tokens, Some(40));
    assert!(!resp.has_tool_calls);
    let body_text = String::from_utf8(resp.payload).unwrap();
    assert!(body_text.contains("schema=true tools=true"));

    // Tool-call response must be flagged `has_tool_calls = true`.
    let tool_req = NormalizedRequest::simple("openai", "gpt-4o", "call-tool");
    let tool_resp = provider.complete(&tool_req).await.expect("tool call resp");
    assert!(tool_resp.has_tool_calls);

    // Streaming SSE works end-to-end.
    let mut stream = provider.complete_stream(&req).await.expect("stream");
    let mut collected = String::new();
    while let Some(chunk) = stream.next().await {
        collected.push_str(&String::from_utf8_lossy(&chunk.expect("chunk ok")));
    }
    assert!(collected.contains("data: [DONE]"));

    // 401 auth error must NOT be retried and must redact embedded secrets.
    let bad_cfg = ProviderConfig::new(ProviderKind::OpenAi, &base, Some(ApiKey::new("bad-key")));
    let bad_provider = OpenAiProvider::new(bad_cfg).expect("bad provider");
    let before = st.openai_calls.load(Ordering::SeqCst);
    let err = bad_provider
        .complete(&req)
        .await
        .expect_err("401 must fail");
    assert_eq!(
        st.openai_calls.load(Ordering::SeqCst),
        before + 1,
        "401 must not retry"
    );
    match err {
        ProviderError::Auth {
            status: 401,
            message,
        } => {
            assert!(
                !message.contains("sk-proj-secret"),
                "secret must be redacted"
            );
            assert!(message.contains("[REDACTED:openai_api_key]"));
        }
        other => panic!("expected Auth(401), got {other:?}"),
    }

    // OpenAI-compatible provider works without an API key (e.g., local Ollama/vLLM).
    let compat_cfg = ProviderConfig::new(ProviderKind::Compatible, &base, None);
    let compat = OpenAiCompatibleProvider::new(compat_cfg).expect("compat");
    let compat_resp = compat.complete(&req).await.expect("compat ok");
    assert_eq!(compat_resp.usage.input_tokens, Some(100));
}

#[tokio::test]
async fn anthropic_and_gemini_adapters_preserve_headers_and_usage() {
    let st = MockState::default();
    let base = start_mock_upstream(st.clone()).await;

    let mut req = NormalizedRequest::simple("anthropic", "claude-sonnet", "hi");
    req.system_instructions = Some("Be precise.".into());
    req.extra_config
        .insert("anthropic_cache_system".into(), json!(true));
    req.messages
        .push(NormalizedMessage::text(MessageRole::Assistant, "ok"));
    req.messages
        .push(NormalizedMessage::text(MessageRole::User, "next"));

    let mut ant_cfg = ProviderConfig::new(
        ProviderKind::Anthropic,
        &base,
        Some(ApiKey::new("ant-secret-key")),
    );
    ant_cfg.timeout = Duration::from_secs(5);
    assert!(format!("{ant_cfg:?}").contains("[REDACTED]"));
    assert!(!format!("{ant_cfg:?}").contains("ant-secret-key"));

    let ant = AnthropicProvider::new(ant_cfg).expect("anthropic");
    let ant_resp = ant.complete(&req).await.expect("anthropic ok");
    assert_eq!(ant_resp.usage.input_tokens, Some(80));
    assert_eq!(ant_resp.usage.output_tokens, Some(20));
    assert_eq!(ant_resp.usage.provider_cached_tokens, Some(30));

    let gem_cfg = ProviderConfig::new(
        ProviderKind::Gemini,
        &base,
        Some(ApiKey::new("gem-secret-key")),
    );
    let gem = GeminiProvider::new(gem_cfg).expect("gemini");
    req.provider = "gemini".into();
    req.model = "gemini-2.5-flash".into();
    let gem_resp = gem.complete(&req).await.expect("gemini ok");
    assert_eq!(gem_resp.usage.input_tokens, Some(90));
    assert_eq!(gem_resp.usage.output_tokens, Some(15));
    assert_eq!(gem_resp.usage.provider_cached_tokens, Some(25));
}
