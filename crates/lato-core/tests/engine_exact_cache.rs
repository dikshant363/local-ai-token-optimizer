use lato_cache::CacheTokenUsage;
use lato_core::{
    BypassReason, EngineOutcome, LatoConfig, LatoEngine, NormalizedRequest, ProviderCaller,
    ProviderFuture, ProviderResponse,
};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use tempfile::TempDir;

/// Explicit test mock provider that counts invocations.
#[derive(Clone, Default)]
struct MockProvider {
    calls: Arc<AtomicUsize>,
    delay_ms: u64,
    has_tool_calls: bool,
    response_prefix: &'static str,
}

impl MockProvider {
    fn new(prefix: &'static str) -> Self {
        Self {
            calls: Arc::new(AtomicUsize::new(0)),
            delay_ms: 0,
            has_tool_calls: false,
            response_prefix: prefix,
        }
    }

    fn call_count(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

impl ProviderCaller for MockProvider {
    fn call<'a>(&'a self, request: &'a NormalizedRequest) -> ProviderFuture<'a> {
        let calls = self.calls.clone();
        let delay = self.delay_ms;
        let has_tool_calls = self.has_tool_calls;
        let prefix = self.response_prefix;
        Box::pin(async move {
            if delay > 0 {
                tokio::time::sleep(Duration::from_millis(delay)).await;
            }
            let n = calls.fetch_add(1, Ordering::SeqCst) + 1;
            let body = serde_json::json!({
                "mock": true,
                "call_number": n,
                "prefix": prefix,
                "model": request.model,
                "system": request.system_instructions,
            })
            .to_string()
            .into_bytes();
            Ok(ProviderResponse {
                payload: body,
                usage: CacheTokenUsage {
                    input_tokens: Some(120),
                    output_tokens: Some(40),
                    provider_cached_tokens: None,
                },
                has_tool_calls,
            })
        })
    }
}

#[tokio::test]
async fn m1_end_to_end_exact_cache_contract() {
    let dir = TempDir::new().expect("tempdir");
    let cfg = LatoConfig::default().with_data_dir(dir.path().join("lato-data"));
    let provider = MockProvider::new("primary");

    let mut req = NormalizedRequest::simple(
        "openai",
        "gpt-4o",
        "Explain how SQLite WAL mode improves concurrency.",
    );
    req.system_instructions = Some("Respond concisely in Rust engineering style.".into());

    // 1–5: First request misses, calls provider once, stores response; second hits without calling provider.
    let first_payload;
    {
        let engine = LatoEngine::open(cfg.clone()).expect("open engine");
        let r1 = engine
            .execute(&req, &provider)
            .await
            .expect("first execute");
        assert_eq!(r1.outcome, EngineOutcome::CacheMissStored);
        assert_eq!(provider.call_count(), 1);
        first_payload = r1.payload.clone();

        let r2 = engine
            .execute(&req, &provider)
            .await
            .expect("second execute");
        assert_eq!(r2.outcome, EngineOutcome::ExactCacheHit);
        assert_eq!(r2.payload, first_payload);
        assert_eq!(
            provider.call_count(),
            1,
            "provider must NOT be called on hit"
        );
    }

    // 6: Simulate full application restart — cache must survive.
    let engine_restarted = LatoEngine::open(cfg).expect("reopen engine");
    let r3 = engine_restarted
        .execute(&req, &provider)
        .await
        .expect("after restart");
    assert_eq!(r3.outcome, EngineOutcome::ExactCacheHit);
    assert_eq!(r3.payload, first_payload);
    assert_eq!(
        provider.call_count(),
        1,
        "provider must NOT be called after restart"
    );

    // 7: Different model cannot share cached response.
    let mut diff_model = req.clone();
    diff_model.model = "gpt-4o-mini".into();
    let r_model = engine_restarted
        .execute(&diff_model, &provider)
        .await
        .expect("diff model");
    assert_eq!(r_model.outcome, EngineOutcome::CacheMissStored);
    assert_ne!(r_model.payload, first_payload);
    assert_eq!(provider.call_count(), 2);

    // 8: Different system instructions cannot share cached response.
    let mut diff_sys = req.clone();
    diff_sys.system_instructions = Some("Respond as a formal technical specification.".into());
    let r_sys = engine_restarted
        .execute(&diff_sys, &provider)
        .await
        .expect("diff system");
    assert_eq!(r_sys.outcome, EngineOutcome::CacheMissStored);
    assert_ne!(r_sys.payload, first_payload);
    assert_eq!(provider.call_count(), 3);

    // 9: Unsafe requests bypass caching and never persist.
    let mut secret_req = NormalizedRequest::simple(
        "openai",
        "gpt-4o",
        "Check sk-proj-9999999999abcdefghijklmnop for errors",
    );
    let r_secret = engine_restarted
        .execute(&secret_req, &provider)
        .await
        .expect("secret request");
    assert!(matches!(r_secret.outcome, EngineOutcome::Bypassed { .. }));
    if let EngineOutcome::Bypassed { reasons } = r_secret.outcome {
        assert!(
            reasons
                .iter()
                .any(|r| matches!(r, BypassReason::ContainsSecret { .. }))
        );
    }
    assert_eq!(provider.call_count(), 4);

    // Repeating secret request must still bypass and call provider again.
    let r_secret2 = engine_restarted
        .execute(&secret_req, &provider)
        .await
        .expect("secret request 2");
    assert!(matches!(r_secret2.outcome, EngineOutcome::Bypassed { .. }));
    assert_eq!(provider.call_count(), 5);

    // Financial, tool execution, live data, explicit bypass must also bypass.
    secret_req.messages[0].content = "Transfer $500".into();
    secret_req.safety.is_financial_transaction = true;
    let r_fin = engine_restarted
        .execute(&secret_req, &provider)
        .await
        .expect("financial");
    assert!(matches!(r_fin.outcome, EngineOutcome::Bypassed { .. }));
    assert_eq!(provider.call_count(), 6);

    // Tool-call response must NOT be persisted.
    let mut tool_provider = MockProvider::new("tool-resp");
    tool_provider.has_tool_calls = true;
    let tool_req = NormalizedRequest::simple("openai", "gpt-4o", "Run formatter");
    let r_tool = engine_restarted
        .execute(&tool_req, &tool_provider)
        .await
        .expect("tool response");
    assert!(matches!(
        r_tool.outcome,
        EngineOutcome::CacheMissResponseBypassed { .. }
    ));
    assert_eq!(tool_provider.call_count(), 1);

    // Verify full DB + blob consistency.
    let consistency = engine_restarted
        .cache()
        .verify_consistency()
        .expect("verify consistency");
    assert!(consistency.ok, "consistency failed: {consistency:?}");

    let stats = engine_restarted.cache().stats().expect("stats");
    assert_eq!(stats.entry_count, 3); // base, diff_model, diff_sys
    assert_eq!(stats.hits, 2);
    assert_eq!(stats.misses, 4); // base, diff_model, diff_sys, tool_req
    assert_eq!(stats.actual_input_tokens, 480); // 4 × 120
    assert_eq!(stats.actual_output_tokens, 160); // 4 × 40
    assert_eq!(stats.avoided_input_tokens, 240); // 2 × 120
    assert!((stats.hit_rate_percent - (2.0 / 6.0) * 100.0).abs() < 0.01);
    assert_eq!(stats.bypasses, 4); // 2 secret + 1 financial + 1 tool response
}

#[tokio::test]
async fn coalesces_concurrent_identical_misses_into_single_provider_call() {
    let dir = TempDir::new().expect("tempdir");
    let cfg = LatoConfig::default().with_data_dir(dir.path().join("lato-data"));
    let engine = LatoEngine::open(cfg).expect("open engine");
    let mut provider = MockProvider::new("coalesced");
    provider.delay_ms = 50;

    let req = NormalizedRequest::simple("openai", "gpt-4o", "Explain Send + Sync in Rust");

    let mut handles = Vec::new();
    for _ in 0..6 {
        let eng = engine.clone();
        let prov = provider.clone();
        let r = req.clone();
        handles.push(tokio::spawn(async move {
            eng.execute(&r, &prov).await.expect("exec")
        }));
    }

    let mut hits = 0usize;
    let mut stores = 0usize;
    for h in handles {
        let resp = h.await.expect("join");
        match resp.outcome {
            EngineOutcome::ExactCacheHit => hits += 1,
            EngineOutcome::CacheMissStored => stores += 1,
            other => panic!("unexpected outcome: {other:?}"),
        }
    }

    assert_eq!(
        provider.call_count(),
        1,
        "only 1 upstream call should occur"
    );
    assert_eq!(stores, 1);
    assert_eq!(hits, 5);
}
