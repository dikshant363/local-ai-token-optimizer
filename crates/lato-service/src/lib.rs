//! LATO native background service (`lato-service`) library core.
//!
//! Manages engine lifecycle, startup crash recovery, periodic cache maintenance,
//! PID file tracking, and typed IPC command dispatch over Unix Domain Sockets.

use lato_cache::{CacheLookup, CacheWriteRequest, ListFilter};
use lato_core::pipeline::fingerprint_request;
use lato_core::{BypassReason, CacheEligibility, LatoConfig, LatoEngine};
use lato_ipc::server::HandlerFuture;
use lato_ipc::{
    CommandHandler, FingerprintData, HealthData, IPC_PROTOCOL_VERSION, IpcCommand, IpcErrorCode,
    IpcResponseBody, IpcResponseEnvelope, IpcServer, IpcServerConfig, PongData, StatusData,
};
use lato_storage::atomic_write_file;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::watch;

/// Summary of startup crash-recovery actions executed before accepting IPC traffic.
#[derive(Debug, Clone)]
pub struct RecoveryReport {
    /// Whether SQLite `PRAGMA integrity_check` passed.
    pub integrity_ok: bool,
    /// Expired cache entries removed during startup recovery.
    pub expired_removed: usize,
    /// Stale temp files or orphan blobs removed during startup recovery.
    pub gc_files_removed: usize,
    /// Disk bytes reclaimed during startup recovery.
    pub gc_bytes_reclaimed: u64,
}

/// RAII guard removing the service PID file on graceful shutdown/drop.
struct PidFileGuard {
    path: PathBuf,
}

impl Drop for PidFileGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Dispatches authenticated IPC commands to `LatoEngine`.
#[derive(Debug)]
pub struct ServiceHandler {
    engine: LatoEngine,
    socket_path: PathBuf,
    started_at: Instant,
    shutdown_tx: watch::Sender<bool>,
}

impl ServiceHandler {
    /// Create a new command handler bound to `engine`.
    pub fn new(engine: LatoEngine, socket_path: PathBuf, shutdown_tx: watch::Sender<bool>) -> Self {
        Self {
            engine,
            socket_path,
            started_at: Instant::now(),
            shutdown_tx,
        }
    }

    fn uptime_secs(&self) -> u64 {
        self.started_at.elapsed().as_secs()
    }

    fn dispatch(
        &self,
        request_id: u64,
        command: IpcCommand,
        active_connections: usize,
    ) -> IpcResponseEnvelope {
        let cache = self.engine.cache();
        let cfg = self.engine.config();

        match command {
            IpcCommand::Ping => IpcResponseEnvelope::ok(
                request_id,
                IpcResponseBody::Pong(PongData {
                    pid: std::process::id(),
                    protocol_version: IPC_PROTOCOL_VERSION,
                    uptime_secs: self.uptime_secs(),
                }),
            ),
            IpcCommand::Health => match cache.database().integrity_check() {
                Ok(db) => IpcResponseEnvelope::ok(
                    request_id,
                    IpcResponseBody::Health(HealthData {
                        healthy: db.ok,
                        pid: std::process::id(),
                        uptime_secs: self.uptime_secs(),
                        active_connections,
                        database: db,
                    }),
                ),
                Err(err) => IpcResponseEnvelope::err(
                    request_id,
                    IpcErrorCode::InternalError,
                    err.to_string(),
                ),
            },
            IpcCommand::Status => {
                let db = match cache.database().integrity_check() {
                    Ok(r) => r,
                    Err(err) => {
                        return IpcResponseEnvelope::err(
                            request_id,
                            IpcErrorCode::InternalError,
                            err.to_string(),
                        );
                    }
                };
                let stats = match cache.stats() {
                    Ok(s) => s,
                    Err(err) => {
                        return IpcResponseEnvelope::err(
                            request_id,
                            IpcErrorCode::InternalError,
                            err.to_string(),
                        );
                    }
                };
                IpcResponseEnvelope::ok(
                    request_id,
                    IpcResponseBody::Status(StatusData {
                        milestone: "M2".into(),
                        pid: std::process::id(),
                        uptime_secs: self.uptime_secs(),
                        data_dir: cfg.storage.data_dir.clone(),
                        socket_path: self.socket_path.clone(),
                        telemetry_enabled: cfg.policy.telemetry_enabled,
                        compression_enabled: cfg.storage.compression_enabled,
                        max_cache_bytes: cfg.cache.max_cache_bytes,
                        database: db,
                        cache_stats: stats,
                    }),
                )
            }
            IpcCommand::Fingerprint { request } => match fingerprint_request(&request) {
                Ok(fp) => IpcResponseEnvelope::ok(
                    request_id,
                    IpcResponseBody::Fingerprint(FingerprintData {
                        blake3: fp.cache_key.blake3_hex,
                        sha256: fp.cache_key.sha256_hex,
                        namespace_key: fp.cache_key.namespace_key,
                        provider: fp.cache_key.provider,
                        model: fp.cache_key.model,
                        namespace: fp.cache_key.namespace,
                        schema_version: fp.cache_key.schema_version,
                        canonical_json: fp.canonical_json,
                    }),
                ),
                Err(err) => IpcResponseEnvelope::err(
                    request_id,
                    IpcErrorCode::InvalidRequest,
                    err.to_string(),
                ),
            },
            IpcCommand::CacheStats => match cache.stats() {
                Ok(stats) => {
                    IpcResponseEnvelope::ok(request_id, IpcResponseBody::CacheStats(stats))
                }
                Err(err) => IpcResponseEnvelope::err(
                    request_id,
                    IpcErrorCode::InternalError,
                    err.to_string(),
                ),
            },
            IpcCommand::CacheList {
                namespace,
                provider,
                model,
                limit,
            } => match cache.list(&ListFilter {
                namespace,
                provider,
                model,
                limit,
            }) {
                Ok(list) => IpcResponseEnvelope::ok(request_id, IpcResponseBody::CacheList(list)),
                Err(err) => IpcResponseEnvelope::err(
                    request_id,
                    IpcErrorCode::InternalError,
                    err.to_string(),
                ),
            },
            IpcCommand::CacheInspect { key } => match cache.inspect(&key) {
                Ok(summary) => {
                    IpcResponseEnvelope::ok(request_id, IpcResponseBody::CacheInspect(summary))
                }
                Err(err) => IpcResponseEnvelope::err(
                    request_id,
                    IpcErrorCode::InternalError,
                    err.to_string(),
                ),
            },
            IpcCommand::CacheGet { request } => {
                if let CacheEligibility::Bypass(reasons) =
                    self.engine.policy().evaluate_request(&request)
                {
                    let codes = reasons
                        .iter()
                        .map(BypassReason::as_code)
                        .collect::<Vec<_>>()
                        .join(", ");
                    return IpcResponseEnvelope::err(
                        request_id,
                        IpcErrorCode::PolicyBypassed,
                        format!("request bypassed by policy: {codes}"),
                    );
                }
                let fp = match fingerprint_request(&request) {
                    Ok(fp) => fp,
                    Err(err) => {
                        return IpcResponseEnvelope::err(
                            request_id,
                            IpcErrorCode::InvalidRequest,
                            err.to_string(),
                        );
                    }
                };
                match cache.get(&fp.cache_key) {
                    Ok(CacheLookup::Hit(entry)) => IpcResponseEnvelope::ok(
                        request_id,
                        IpcResponseBody::CacheHit {
                            cache_key: entry.cache_key,
                            payload: entry.payload,
                            usage: entry.usage,
                            hit_count: entry.hit_count,
                        },
                    ),
                    Ok(CacheLookup::Miss) => {
                        IpcResponseEnvelope::ok(request_id, IpcResponseBody::CacheMiss)
                    }
                    Ok(CacheLookup::Expired) => {
                        IpcResponseEnvelope::ok(request_id, IpcResponseBody::CacheExpired)
                    }
                    Ok(CacheLookup::Corrupted { reason }) => {
                        IpcResponseEnvelope::err(request_id, IpcErrorCode::Corrupted, reason)
                    }
                    Err(err) => IpcResponseEnvelope::err(
                        request_id,
                        IpcErrorCode::InternalError,
                        err.to_string(),
                    ),
                }
            }
            IpcCommand::CachePut {
                request,
                payload,
                usage,
                ttl_secs_override,
                tags,
            } => {
                if let CacheEligibility::Bypass(reasons) =
                    self.engine.policy().evaluate_request(&request)
                {
                    let codes = reasons
                        .iter()
                        .map(BypassReason::as_code)
                        .collect::<Vec<_>>()
                        .join(", ");
                    return IpcResponseEnvelope::err(
                        request_id,
                        IpcErrorCode::PolicyBypassed,
                        format!("refusing to cache request by policy: {codes}"),
                    );
                }
                if let CacheEligibility::Bypass(reasons) =
                    self.engine.policy().evaluate_response(&payload, false)
                {
                    let codes = reasons
                        .iter()
                        .map(BypassReason::as_code)
                        .collect::<Vec<_>>()
                        .join(", ");
                    return IpcResponseEnvelope::err(
                        request_id,
                        IpcErrorCode::PolicyBypassed,
                        format!("refusing to cache response by policy: {codes}"),
                    );
                }
                let fp = match fingerprint_request(&request) {
                    Ok(fp) => fp,
                    Err(err) => {
                        return IpcResponseEnvelope::err(
                            request_id,
                            IpcErrorCode::InvalidRequest,
                            err.to_string(),
                        );
                    }
                };
                match cache.put(CacheWriteRequest {
                    key: fp.cache_key.clone(),
                    payload,
                    usage,
                    ttl_secs_override,
                    tags,
                }) {
                    Ok(()) => IpcResponseEnvelope::ok(
                        request_id,
                        IpcResponseBody::CacheStored {
                            cache_key: fp.cache_key.blake3_hex,
                        },
                    ),
                    Err(err) => IpcResponseEnvelope::err(
                        request_id,
                        IpcErrorCode::InternalError,
                        err.to_string(),
                    ),
                }
            }
            IpcCommand::CacheInvalidate { filter } => match cache.invalidate(&filter) {
                Ok(report) => {
                    IpcResponseEnvelope::ok(request_id, IpcResponseBody::Invalidation(report))
                }
                Err(err) => IpcResponseEnvelope::err(
                    request_id,
                    IpcErrorCode::InternalError,
                    err.to_string(),
                ),
            },
            IpcCommand::CachePurge => {
                match cache.invalidate(&lato_cache::InvalidationFilter::All) {
                    Ok(report) => {
                        IpcResponseEnvelope::ok(request_id, IpcResponseBody::Invalidation(report))
                    }
                    Err(err) => IpcResponseEnvelope::err(
                        request_id,
                        IpcErrorCode::InternalError,
                        err.to_string(),
                    ),
                }
            }
            IpcCommand::CacheEvict => match cache.evict_expired_and_quota() {
                Ok(report) => {
                    IpcResponseEnvelope::ok(request_id, IpcResponseBody::Eviction(report))
                }
                Err(err) => IpcResponseEnvelope::err(
                    request_id,
                    IpcErrorCode::InternalError,
                    err.to_string(),
                ),
            },
            IpcCommand::CacheGc => match cache.gc() {
                Ok((files_removed, bytes_reclaimed)) => IpcResponseEnvelope::ok(
                    request_id,
                    IpcResponseBody::Gc {
                        files_removed,
                        bytes_reclaimed,
                    },
                ),
                Err(err) => IpcResponseEnvelope::err(
                    request_id,
                    IpcErrorCode::InternalError,
                    err.to_string(),
                ),
            },
            IpcCommand::CacheVerify => match cache.verify_consistency() {
                Ok(report) => IpcResponseEnvelope::ok(request_id, IpcResponseBody::Verify(report)),
                Err(err) => IpcResponseEnvelope::err(
                    request_id,
                    IpcErrorCode::InternalError,
                    err.to_string(),
                ),
            },
            IpcCommand::Shutdown => {
                let _ = self.shutdown_tx.send(true);
                IpcResponseEnvelope::ok(request_id, IpcResponseBody::ShuttingDown)
            }
        }
    }
}

impl CommandHandler for ServiceHandler {
    fn handle<'a>(
        &'a self,
        request_id: u64,
        command: IpcCommand,
        active_connections: usize,
    ) -> HandlerFuture<'a> {
        Box::pin(async move { self.dispatch(request_id, command, active_connections) })
    }
}

/// Run startup crash recovery: integrity check, WAL checkpoint, expired eviction, and stale GC.
pub fn run_startup_recovery(engine: &LatoEngine) -> Result<RecoveryReport, anyhow::Error> {
    let cache = engine.cache();
    let integrity = cache.database().integrity_check()?;
    if !integrity.ok {
        anyhow::bail!(
            "SQLite integrity_check failed: {}",
            integrity.messages.join("; ")
        );
    }
    cache.database().checkpoint_wal()?;
    let evict = cache.evict_expired_and_quota()?;
    let (gc_files_removed, gc_bytes_reclaimed) = cache.gc()?;

    Ok(RecoveryReport {
        integrity_ok: integrity.ok,
        expired_removed: evict.expired_removed,
        gc_files_removed,
        gc_bytes_reclaimed,
    })
}

/// Derive the PID file path adjacent to `socket_path`.
pub fn pid_file_path(socket_path: &Path) -> PathBuf {
    socket_path.with_extension("pid")
}

/// Run the full `lato-service` lifecycle until `shutdown_rx` receives `true`.
///
/// Steps:
/// 1. Validate & bind Unix Domain Socket (recovering dead stale sockets, refusing duplicates).
/// 2. Open `LatoEngine` and run startup crash recovery.
/// 3. Write owner-only `service.pid` file.
/// 4. Spawn low-overhead maintenance task sleeping for `cleanup_interval_secs`.
/// 5. Serve IPC until shutdown, drain active clients, checkpoint WAL, and clean up socket/PID.
pub async fn run_service(
    cfg: LatoConfig,
    shutdown_tx: watch::Sender<bool>,
    shutdown_rx: watch::Receiver<bool>,
    ready_tx: Option<tokio::sync::oneshot::Sender<RecoveryReport>>,
) -> Result<(), anyhow::Error> {
    let socket_path = cfg.service.socket_path.clone();
    let server = IpcServer::bind(IpcServerConfig {
        socket_path: socket_path.clone(),
        max_concurrent_clients: cfg.service.max_concurrent_clients,
        request_timeout: Duration::from_secs(cfg.service.request_timeout_secs),
    })
    .await?;

    let engine = LatoEngine::open(cfg.clone())?;
    let recovery = run_startup_recovery(&engine)?;
    tracing::info!(
        socket = %socket_path.display(),
        integrity_ok = recovery.integrity_ok,
        expired_removed = recovery.expired_removed,
        gc_files_removed = recovery.gc_files_removed,
        "lato-service startup recovery complete"
    );

    let pid_path = pid_file_path(&socket_path);
    atomic_write_file(&pid_path, format!("{}\n", std::process::id()).as_bytes())?;
    let _pid_guard = PidFileGuard { path: pid_path };

    if let Some(tx) = ready_tx {
        let _ = tx.send(recovery);
    }

    // Periodic low-overhead maintenance task (near-zero idle CPU).
    let maint_engine = engine.clone();
    let mut maint_shutdown = shutdown_rx.clone();
    let cleanup_interval = Duration::from_secs(cfg.cache.cleanup_interval_secs.max(60));
    let maint_task = tokio::spawn(async move {
        let mut ticker = tokio::time::interval(cleanup_interval);
        ticker.tick().await; // Skip immediate tick (recovery just ran).
        loop {
            tokio::select! {
                _ = ticker.tick() => {
                    if let Err(err) = maint_engine.cache().evict_expired_and_quota() {
                        tracing::warn!(error = %err, "scheduled eviction failed");
                    }
                    if let Err(err) = maint_engine.cache().gc() {
                        tracing::warn!(error = %err, "scheduled GC failed");
                    }
                }
                changed = maint_shutdown.changed() => {
                    if changed.is_err() || *maint_shutdown.borrow() {
                        break;
                    }
                }
            }
        }
    });

    let handler = Arc::new(ServiceHandler::new(
        engine.clone(),
        socket_path,
        shutdown_tx,
    ));
    let serve_res = server
        .serve(handler, shutdown_rx, Duration::from_secs(5))
        .await;

    let _ = maint_task.await;
    if let Err(err) = engine.cache().database().checkpoint_wal() {
        tracing::warn!(error = %err, "final WAL checkpoint failed");
    }

    serve_res.map_err(Into::into)
}
