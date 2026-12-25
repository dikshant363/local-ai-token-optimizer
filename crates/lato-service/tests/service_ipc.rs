use lato_cache::CacheTokenUsage;
use lato_core::{LatoConfig, NormalizedRequest};
use lato_ipc::{IpcClient, IpcCommand, IpcError, IpcErrorCode, IpcResponseBody};
use lato_service::{pid_file_path, run_service};
use std::sync::Arc;
use std::time::{Duration, SystemTime};
use tempfile::TempDir;
use tokio::net::UnixListener;
use tokio::sync::{oneshot, watch};

fn test_config(dir: &TempDir) -> LatoConfig {
    let mut cfg = LatoConfig::default().with_data_dir(dir.path().join("data"));
    cfg.service.socket_path = dir.path().join("run").join("lato.sock");
    cfg.service.max_concurrent_clients = 32;
    cfg.service.request_timeout_secs = 5;
    cfg
}

#[tokio::test]
async fn service_lifecycle_cache_ops_and_secret_rejection() {
    let dir = TempDir::new().expect("tempdir");
    let cfg = test_config(&dir);
    let sock = cfg.service.socket_path.clone();
    let pid_path = pid_file_path(&sock);

    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let (ready_tx, ready_rx) = oneshot::channel();

    let svc_cfg = cfg.clone();
    let svc_task = tokio::spawn(async move {
        run_service(svc_cfg, shutdown_tx, shutdown_rx, Some(ready_tx)).await
    });

    let recovery = ready_rx.await.expect("service ready");
    assert!(recovery.integrity_ok);
    assert!(pid_path.exists());

    #[cfg(unix)]
    assert!(lato_security::is_owner_only_file(&sock).expect("sock mode"));

    let client = IpcClient::new(&sock, Duration::from_secs(5));

    // Ping & Health
    let pong = client.ping().await.expect("ping");
    assert_eq!(pong.pid, std::process::id());
    match client.request(IpcCommand::Health).await.expect("health") {
        IpcResponseBody::Health(h) => assert!(h.healthy),
        other => panic!("unexpected health reply: {other:?}"),
    }

    // CachePut -> CacheGet hit -> CacheInvalidate -> CacheMiss
    let req = NormalizedRequest::simple("openai", "gpt-4o", "Explain Tokio select!");
    let put_res = client
        .request(IpcCommand::CachePut {
            request: Box::new(req.clone()),
            payload: br#"{"answer":"multiplexes futures"}"#.to_vec(),
            usage: CacheTokenUsage {
                input_tokens: Some(30),
                output_tokens: Some(12),
                provider_cached_tokens: None,
            },
            ttl_secs_override: None,
            tags: vec!["m2".into()],
        })
        .await
        .expect("cache put");
    let key = match put_res {
        IpcResponseBody::CacheStored { cache_key } => cache_key,
        other => panic!("unexpected put reply: {other:?}"),
    };

    match client
        .request(IpcCommand::CacheGet {
            request: Box::new(req.clone()),
        })
        .await
        .expect("cache get hit")
    {
        IpcResponseBody::CacheHit {
            cache_key,
            hit_count,
            usage,
            ..
        } => {
            assert_eq!(cache_key, key);
            assert_eq!(hit_count, 1);
            assert_eq!(usage.input_tokens, Some(30));
        }
        other => panic!("expected hit, got {other:?}"),
    }

    // Secret-bearing request must be rejected by policy over IPC.
    let secret_req = NormalizedRequest::simple(
        "openai",
        "gpt-4o",
        "Debug key sk-proj-1234567890abcdefghijklmnop",
    );
    let err = client
        .request(IpcCommand::CachePut {
            request: Box::new(secret_req),
            payload: b"nope".to_vec(),
            usage: CacheTokenUsage::default(),
            ttl_secs_override: None,
            tags: vec![],
        })
        .await
        .expect_err("secret put must be rejected");
    assert!(matches!(
        err,
        IpcError::Remote {
            code: IpcErrorCode::PolicyBypassed,
            ..
        }
    ));

    // Concurrent client stress test (20 simultaneous pings/stats).
    let client = Arc::new(client);
    let mut handles = Vec::new();
    for _ in 0..20 {
        let c = client.clone();
        handles.push(tokio::spawn(async move {
            c.request(IpcCommand::CacheStats).await.expect("stats ok")
        }));
    }
    for h in handles {
        assert!(matches!(
            h.await.expect("join"),
            IpcResponseBody::CacheStats(_)
        ));
    }

    // Verify consistency over IPC.
    match client
        .request(IpcCommand::CacheVerify)
        .await
        .expect("verify")
    {
        IpcResponseBody::Verify(rep) => assert!(rep.ok),
        other => panic!("unexpected verify reply: {other:?}"),
    }

    // Graceful IPC Shutdown cleans up socket and PID file.
    assert!(matches!(
        client
            .request(IpcCommand::Shutdown)
            .await
            .expect("shutdown"),
        IpcResponseBody::ShuttingDown
    ));
    svc_task.await.expect("join").expect("service exit ok");
    assert!(!sock.exists(), "socket must be removed after shutdown");
    assert!(
        !pid_path.exists(),
        "PID file must be removed after shutdown"
    );
}

#[tokio::test]
async fn recovers_from_stale_socket_and_preserves_existing_cache() {
    let dir = TempDir::new().expect("tempdir");
    let cfg = test_config(&dir);
    let sock = cfg.service.socket_path.clone();

    // Seed valid cache entry before simulated crash.
    let req = NormalizedRequest::simple("openai", "gpt-4o", "Survives crash recovery");
    {
        let engine = lato_core::LatoEngine::open(cfg.clone()).expect("open");
        let fp = lato_core::pipeline::fingerprint_request(&req).expect("fp");
        engine
            .cache()
            .put(lato_cache::CacheWriteRequest {
                key: fp.cache_key,
                payload: b"persisted-before-crash".to_vec(),
                usage: CacheTokenUsage {
                    input_tokens: Some(15),
                    output_tokens: Some(5),
                    provider_cached_tokens: None,
                },
                ttl_secs_override: None,
                tags: vec![],
            })
            .expect("seed put");
    }

    // Leave a dead stale socket file (bind and immediately drop listener).
    std::fs::create_dir_all(sock.parent().expect("parent")).expect("mkdir");
    {
        let _listener = UnixListener::bind(&sock).expect("create stale socket");
        // Keep socket path on disk by leaking? No — drop removes nothing in UnixListener!
    }
    assert!(sock.exists(), "stale socket should remain on disk");

    // Leave a backdated stale temp file in blobs/.
    let stale_tmp = cfg.blobs_dir().join(".crashed.tmp-999-111-0");
    std::fs::write(&stale_tmp, b"partial").expect("write stale tmp");
    let old_time = SystemTime::now() - Duration::from_secs(120);
    std::fs::File::options()
        .write(true)
        .open(&stale_tmp)
        .expect("open")
        .set_modified(old_time)
        .expect("backdate mtime");

    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let (ready_tx, ready_rx) = oneshot::channel();
    let svc_cfg = cfg.clone();
    let svc_task = tokio::spawn(async move {
        run_service(svc_cfg, shutdown_tx, shutdown_rx, Some(ready_tx)).await
    });

    let recovery = ready_rx.await.expect("recovered and ready");
    assert!(recovery.integrity_ok);
    assert_eq!(recovery.gc_files_removed, 1);
    assert!(!stale_tmp.exists());

    let client = IpcClient::new(&sock, Duration::from_secs(5));
    match client
        .request(IpcCommand::CacheGet {
            request: Box::new(req),
        })
        .await
        .expect("get after recovery")
    {
        IpcResponseBody::CacheHit { payload, .. } => {
            assert_eq!(payload, b"persisted-before-crash");
        }
        other => panic!("expected hit after recovery, got {other:?}"),
    }

    let _ = client
        .request(IpcCommand::Shutdown)
        .await
        .expect("shutdown");
    svc_task.await.expect("join").expect("ok");
}
