use bytes::Bytes;
use lato_cache::CacheTokenUsage;
use lato_core::{LatoConfig, LatoEngine, NormalizedRequest, ProviderResponse};
use lato_gateway::{GatewayConfig, GatewayError, GatewayServer, GatewayState};
use lato_providers::{
    AiProvider, ApiKey, ProviderByteStream, ProviderFuture, ProviderKind, ProviderStreamFuture,
};
use serde_json::{Value, json};
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use tempfile::TempDir;
use tokio::sync::watch;

#[derive(Clone, Default)]
struct MockGatewayProvider {
    calls: Arc<AtomicUsize>,
}

impl AiProvider for MockGatewayProvider {
    fn kind(&self) -> ProviderKind {
        ProviderKind::OpenAi
    }
    fn name(&self) -> &str {
        "openai"
    }
    fn supports_streaming(&self) -> bool {
        true
    }
    fn supports_prompt_caching(&self) -> bool {
        true
    }
    fn complete<'a>(&'a self, request: &'a NormalizedRequest) -> ProviderFuture<'a> {
        let calls = self.calls.clone();
        Box::pin(async move {
            let n = calls.fetch_add(1, Ordering::SeqCst) + 1;
            let body = json!({
                "id": "chatcmpl-gw-mock",
                "model": request.model,
                "call_number": n,
                "choices": [{
                    "finish_reason": "stop",
                    "message": { "role": "assistant", "content": "gateway response" }
                }],
                "usage": { "prompt_tokens": 75, "completion_tokens": 15 }
            })
            .to_string()
            .into_bytes();
            Ok(ProviderResponse {
                payload: body,
                usage: CacheTokenUsage {
                    input_tokens: Some(75),
                    output_tokens: Some(15),
                    provider_cached_tokens: None,
                },
                has_tool_calls: false,
            })
        })
    }
    fn complete_stream<'a>(&'a self, _request: &'a NormalizedRequest) -> ProviderStreamFuture<'a> {
        Box::pin(async move {
            let chunks = vec![
                Ok(Bytes::from_static(b"data: {\"delta\":\"hello \"}\n\n")),
                Ok(Bytes::from_static(b"data: [DONE]\n\n")),
            ];
            let stream: ProviderByteStream = Box::pin(futures_util::stream::iter(chunks));
            Ok(stream)
        })
    }
}

#[tokio::test]
async fn refuses_non_loopback_bind_by_default() {
    let err = GatewayServer::bind(GatewayConfig {
        bind_addr: SocketAddr::from(([0, 0, 0, 0], 0)),
        allow_remote: false,
    })
    .await
    .expect_err("non-loopback bind must be refused");
    assert!(matches!(err, GatewayError::NonLoopbackBindRefused(_)));
}

#[tokio::test]
async fn gateway_caches_exact_hits_bypasses_secrets_and_streams_sse() {
    let dir = TempDir::new().expect("tempdir");
    let cfg = LatoConfig::default().with_data_dir(dir.path().join("data"));
    let engine = LatoEngine::open(cfg).expect("open engine");
    let provider = Arc::new(MockGatewayProvider::default());

    let server = GatewayServer::bind(GatewayConfig {
        bind_addr: SocketAddr::from(([127, 0, 0, 1], 0)),
        allow_remote: false,
    })
    .await
    .expect("bind loopback");
    let addr = server.local_addr();
    let base = format!("http://{addr}");

    let (tx, rx) = watch::channel(false);
    let state = GatewayState {
        engine,
        provider: provider.clone(),
        auth_token: Some(ApiKey::new("gw-local-token")),
    };
    let task = tokio::spawn(async move { server.serve(state, rx).await });

    let client = reqwest::Client::new();

    // Unauthenticated request rejected when auth_token is configured.
    let unauth = client
        .get(format!("{base}/v1/stats"))
        .send()
        .await
        .expect("send");
    assert_eq!(unauth.status(), reqwest::StatusCode::UNAUTHORIZED);

    let req_body = json!({
        "model": "gpt-4o",
        "messages": [
            { "role": "system", "content": "Be concise." },
            { "role": "user", "content": "What is Rust ownership?" }
        ],
        "temperature": 0.0
    });

    // 1. First request -> MISS (upstream called once).
    let r1 = client
        .post(format!("{base}/v1/chat/completions"))
        .bearer_auth("gw-local-token")
        .json(&req_body)
        .send()
        .await
        .expect("r1");
    assert_eq!(r1.status(), reqwest::StatusCode::OK);
    assert_eq!(r1.headers().get("x-lato-cache").unwrap(), "MISS");
    assert_eq!(provider.calls.load(Ordering::SeqCst), 1);

    // 2. Identical request -> HIT (upstream NOT called again).
    let r2 = client
        .post(format!("{base}/v1/chat/completions"))
        .bearer_auth("gw-local-token")
        .json(&req_body)
        .send()
        .await
        .expect("r2");
    assert_eq!(r2.status(), reqwest::StatusCode::OK);
    assert_eq!(r2.headers().get("x-lato-cache").unwrap(), "HIT");
    assert_eq!(provider.calls.load(Ordering::SeqCst), 1);

    // 3. Explicit bypass header -> BYPASS.
    let r3 = client
        .post(format!("{base}/v1/chat/completions"))
        .bearer_auth("gw-local-token")
        .header("x-lato-cache-bypass", "true")
        .json(&req_body)
        .send()
        .await
        .expect("r3");
    assert_eq!(r3.headers().get("x-lato-cache").unwrap(), "BYPASS");
    assert!(r3.headers().get("x-lato-cache-key").is_none());
    assert_eq!(provider.calls.load(Ordering::SeqCst), 2);

    // 4. Secret-bearing prompt -> BYPASS (never stored, no cache-key header).
    let secret_body = json!({
        "model": "gpt-4o",
        "messages": [{ "role": "user", "content": "Check sk-proj-9999999999abcdefghijklmnop" }]
    });
    let r4 = client
        .post(format!("{base}/v1/chat/completions"))
        .bearer_auth("gw-local-token")
        .json(&secret_body)
        .send()
        .await
        .expect("r4");
    assert_eq!(r4.headers().get("x-lato-cache").unwrap(), "BYPASS");
    assert!(r4.headers().get("x-lato-cache-key").is_none());
    assert_eq!(provider.calls.load(Ordering::SeqCst), 3);

    // 5. Streaming request -> SSE passthrough (BYPASS-STREAM).
    let stream_body = json!({
        "model": "gpt-4o",
        "stream": true,
        "messages": [{ "role": "user", "content": "Stream hello" }]
    });
    let r5 = client
        .post(format!("{base}/v1/chat/completions"))
        .bearer_auth("gw-local-token")
        .json(&stream_body)
        .send()
        .await
        .expect("r5");
    assert_eq!(r5.headers().get("x-lato-cache").unwrap(), "BYPASS-STREAM");
    assert!(
        r5.headers()
            .get("content-type")
            .unwrap()
            .to_str()
            .unwrap()
            .contains("text/event-stream")
    );
    let sse_text = r5.text().await.expect("sse body");
    assert!(sse_text.contains("data: [DONE]"));

    // Stats accurately reflect 1 hit, 1 miss, 2 bypasses.
    let stats_json: Value = client
        .get(format!("{base}/v1/stats"))
        .bearer_auth("gw-local-token")
        .send()
        .await
        .expect("stats")
        .json()
        .await
        .expect("stats json");
    assert_eq!(stats_json["cache"]["hits"], 1);
    assert_eq!(stats_json["cache"]["misses"], 1);
    assert_eq!(stats_json["cache"]["bypasses"], 2);
    assert_eq!(stats_json["cache"]["avoided_input_tokens"], 75);

    tx.send(true).expect("shutdown");
    task.await.expect("join").expect("serve ok");
}
