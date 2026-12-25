//! Async Unix Domain Socket IPC server with `0700`/`0600` permissions,
//! `peer_cred()` UID verification, bounded concurrency, and graceful shutdown.

use crate::auth::{is_unix_socket, path_owner_uid, verify_peer_uid, verify_socket_path_length};
use crate::client::IpcClient;
use crate::protocol::{
    IPC_PROTOCOL_VERSION, IpcCommand, IpcErrorCode, IpcRequestEnvelope, IpcResponseEnvelope,
    read_frame, write_frame,
};
use crate::{IpcError, IpcResult};
use lato_security::{create_secure_dir_all, set_file_mode_0600};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{Semaphore, watch};

/// Boxed future returned by a [`CommandHandler`].
pub type HandlerFuture<'a> = Pin<Box<dyn Future<Output = IpcResponseEnvelope> + Send + 'a>>;

/// Service handler invoked for each authenticated, version-verified IPC request.
pub trait CommandHandler: Send + Sync + 'static {
    /// Handle a single IPC request and return its response envelope.
    fn handle<'a>(
        &'a self,
        request_id: u64,
        command: IpcCommand,
        active_connections: usize,
    ) -> HandlerFuture<'a>;
}

/// Configuration for [`IpcServer`].
#[derive(Debug, Clone)]
pub struct IpcServerConfig {
    /// Unix Domain Socket path.
    pub socket_path: PathBuf,
    /// Maximum concurrent client connections.
    pub max_concurrent_clients: usize,
    /// Per-request read/write timeout.
    pub request_timeout: Duration,
}

/// Guard that removes the Unix socket file on drop so crashes/shutdowns leave no stray socket.
#[derive(Debug)]
struct SocketCleanupGuard {
    path: PathBuf,
}

impl Drop for SocketCleanupGuard {
    fn drop(&mut self) {
        if matches!(is_unix_socket(&self.path), Ok(true)) {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// Check if an existing socket path belongs to a live `lato-service`.
/// - Returns `Err(IpcError::AlreadyRunning)` if a live daemon answers `ping()`.
/// - Returns `Err(IpcError::NotASocket)` if the path is a regular file or symlink.
/// - Safely removes a dead/stale socket file and returns `Ok(())`.
pub async fn remove_stale_socket_if_dead(socket_path: &Path) -> IpcResult<()> {
    verify_socket_path_length(socket_path)?;
    if !socket_path.exists() && std::fs::symlink_metadata(socket_path).is_err() {
        return Ok(());
    }
    if !is_unix_socket(socket_path)? {
        return Err(IpcError::NotASocket(socket_path.display().to_string()));
    }

    let probe = IpcClient::new(socket_path, Duration::from_millis(500));
    match probe.ping().await {
        Ok(_) => Err(IpcError::AlreadyRunning(socket_path.display().to_string())),
        Err(_) => {
            tracing::warn!(
                socket = %socket_path.display(),
                "removing stale dead Unix domain socket"
            );
            let _ = std::fs::remove_file(socket_path);
            Ok(())
        }
    }
}

/// Bound Unix Domain Socket IPC server.
#[derive(Debug)]
pub struct IpcServer {
    listener: UnixListener,
    config: IpcServerConfig,
    owner_uid: u32,
    active_connections: Arc<AtomicUsize>,
    _cleanup: SocketCleanupGuard,
}

impl IpcServer {
    /// Safely reclaim any dead stale socket, create `0700` parent dir, bind socket,
    /// enforce `0600` permissions, and record owner UID for `peer_cred()` authentication.
    pub async fn bind(config: IpcServerConfig) -> IpcResult<Self> {
        verify_socket_path_length(&config.socket_path)?;
        remove_stale_socket_if_dead(&config.socket_path).await?;

        if let Some(parent) = config.socket_path.parent()
            && !parent.as_os_str().is_empty()
        {
            create_secure_dir_all(parent)?;
        }

        let listener = UnixListener::bind(&config.socket_path)?;
        set_file_mode_0600(&config.socket_path)?;

        #[cfg(unix)]
        let owner_uid = path_owner_uid(&config.socket_path)?;
        #[cfg(not(unix))]
        let owner_uid = 0;

        Ok(Self {
            listener,
            config,
            owner_uid,
            active_connections: Arc::new(AtomicUsize::new(0)),
            _cleanup: SocketCleanupGuard {
                path: PathBuf::new(),
            },
        })
        .map(|mut s| {
            s._cleanup.path = s.config.socket_path.clone();
            s
        })
    }

    /// Socket path this server is bound to.
    pub fn socket_path(&self) -> &Path {
        &self.config.socket_path
    }

    /// Current active connection count.
    pub fn active_connections(&self) -> usize {
        self.active_connections.load(Ordering::SeqCst)
    }

    /// Run the accept loop until `shutdown_rx` becomes `true`, then drain active clients
    /// for up to `drain_timeout`.
    pub async fn serve<H: CommandHandler>(
        self,
        handler: Arc<H>,
        mut shutdown_rx: watch::Receiver<bool>,
        drain_timeout: Duration,
    ) -> IpcResult<()> {
        let semaphore = Arc::new(Semaphore::new(self.config.max_concurrent_clients.max(1)));
        let active = self.active_connections.clone();
        let owner_uid = self.owner_uid;
        let req_timeout = self.config.request_timeout;

        loop {
            tokio::select! {
                changed = shutdown_rx.changed() => {
                    if changed.is_err() || *shutdown_rx.borrow() {
                        tracing::info!("IPC server received shutdown signal; stopping accept loop");
                        break;
                    }
                }
                accept_res = self.listener.accept() => {
                    let (stream, _) = match accept_res {
                        Ok(pair) => pair,
                        Err(err) => {
                            tracing::warn!(error = %err, "IPC accept error");
                            continue;
                        }
                    };

                    let permit = match semaphore.clone().try_acquire_owned() {
                        Ok(p) => p,
                        Err(_) => {
                            tracing::warn!("IPC max concurrent clients reached; dropping connection");
                            drop(stream);
                            continue;
                        }
                    };

                    let h = handler.clone();
                    let active_c = active.clone();
                    active_c.fetch_add(1, Ordering::SeqCst);

                    tokio::spawn(async move {
                        let _permit = permit;
                        let current = active_c.load(Ordering::SeqCst);
                        if let Err(err) = handle_connection(stream, owner_uid, req_timeout, h, current).await {
                            tracing::debug!(error = %err, "IPC connection closed with error");
                        }
                        active_c.fetch_sub(1, Ordering::SeqCst);
                    });
                }
            }
        }

        // Wait briefly for in-flight requests to drain cleanly.
        let deadline = tokio::time::Instant::now() + drain_timeout;
        while active.load(Ordering::SeqCst) > 0 && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        Ok(())
    }
}

async fn handle_connection<H: CommandHandler>(
    mut stream: UnixStream,
    expected_uid: u32,
    timeout: Duration,
    handler: Arc<H>,
    active_connections: usize,
) -> IpcResult<()> {
    // Authenticate peer UID strictly before reading any bytes.
    #[cfg(unix)]
    verify_peer_uid(&stream, expected_uid)?;

    let timeout_secs = timeout.as_secs().max(1);
    let envelope: IpcRequestEnvelope = tokio::time::timeout(timeout, read_frame(&mut stream))
        .await
        .map_err(|_| IpcError::Timeout { timeout_secs })??;

    let response = if envelope.version != IPC_PROTOCOL_VERSION {
        IpcResponseEnvelope::err(
            envelope.request_id,
            IpcErrorCode::IncompatibleVersion,
            format!(
                "unsupported protocol version {} (expected {})",
                envelope.version, IPC_PROTOCOL_VERSION
            ),
        )
    } else {
        handler
            .handle(envelope.request_id, envelope.command, active_connections)
            .await
    };

    tokio::time::timeout(timeout, write_frame(&mut stream, &response))
        .await
        .map_err(|_| IpcError::Timeout { timeout_secs })??;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{IpcResponseBody, PongData};
    use tempfile::TempDir;

    struct TestHandler;

    impl CommandHandler for TestHandler {
        fn handle<'a>(
            &'a self,
            request_id: u64,
            command: IpcCommand,
            _active: usize,
        ) -> HandlerFuture<'a> {
            Box::pin(async move {
                match command {
                    IpcCommand::Ping => IpcResponseEnvelope::ok(
                        request_id,
                        IpcResponseBody::Pong(PongData {
                            pid: std::process::id(),
                            protocol_version: IPC_PROTOCOL_VERSION,
                            uptime_secs: 1,
                        }),
                    ),
                    _ => IpcResponseEnvelope::err(
                        request_id,
                        IpcErrorCode::InvalidRequest,
                        "unsupported in test handler",
                    ),
                }
            })
        }
    }

    #[tokio::test]
    async fn binds_owner_only_socket_authenticates_and_shuts_down() {
        let dir = TempDir::new().expect("tempdir");
        let run_dir = dir.path().join("run");
        let sock = run_dir.join("lato.sock");

        let server = IpcServer::bind(IpcServerConfig {
            socket_path: sock.clone(),
            max_concurrent_clients: 8,
            request_timeout: Duration::from_secs(5),
        })
        .await
        .expect("bind");

        #[cfg(unix)]
        {
            assert!(lato_security::is_owner_only_dir(&run_dir).expect("dir mode"));
            assert!(lato_security::is_owner_only_file(&sock).expect("sock mode"));
        }

        let (tx, rx) = watch::channel(false);
        let task = tokio::spawn(async move {
            server
                .serve(Arc::new(TestHandler), rx, Duration::from_secs(2))
                .await
        });

        let client = IpcClient::new(&sock, Duration::from_secs(2));
        let pong = client.ping().await.expect("ping");
        assert_eq!(pong.protocol_version, IPC_PROTOCOL_VERSION);

        // Sending a second bind on the same live socket must fail cleanly.
        let dup = IpcServer::bind(IpcServerConfig {
            socket_path: sock.clone(),
            max_concurrent_clients: 8,
            request_timeout: Duration::from_secs(5),
        })
        .await;
        assert!(matches!(dup, Err(IpcError::AlreadyRunning(_))));

        tx.send(true).expect("shutdown signal");
        task.await.expect("join").expect("serve ok");
        assert!(!sock.exists(), "socket must be removed on shutdown");
    }

    #[tokio::test]
    async fn refuses_to_unlink_regular_file_at_socket_path() {
        let dir = TempDir::new().expect("tempdir");
        let regular = dir.path().join("not-a-socket");
        std::fs::write(&regular, b"do not delete").expect("write");

        let err = IpcServer::bind(IpcServerConfig {
            socket_path: regular.clone(),
            max_concurrent_clients: 4,
            request_timeout: Duration::from_secs(2),
        })
        .await
        .expect_err("must refuse regular file");
        assert!(matches!(err, IpcError::NotASocket(_)));
        assert!(regular.exists());
    }
}
