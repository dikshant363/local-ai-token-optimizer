//! Async Unix Domain Socket IPC client.

use crate::auth::verify_socket_path_length;
use crate::protocol::{
    IPC_PROTOCOL_VERSION, IpcCommand, IpcRequestEnvelope, IpcResponseBody, IpcResponseEnvelope,
    PongData, read_frame, write_frame,
};
use crate::{IpcError, IpcResult};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tokio::net::UnixStream;

static NEXT_REQUEST_ID: AtomicU64 = AtomicU64::new(1);

/// Lightweight client for communicating with `lato-service` over a Unix Domain Socket.
#[derive(Debug, Clone)]
pub struct IpcClient {
    socket_path: PathBuf,
    timeout: Duration,
}

impl IpcClient {
    /// Construct a client targeting `socket_path` with a per-request timeout.
    pub fn new(socket_path: impl Into<PathBuf>, timeout: Duration) -> Self {
        Self {
            socket_path: socket_path.into(),
            timeout,
        }
    }

    /// Return the configured Unix Domain Socket path.
    pub fn socket_path(&self) -> &Path {
        &self.socket_path
    }

    /// Send a single typed command and await the typed response.
    pub async fn request(&self, command: IpcCommand) -> IpcResult<IpcResponseBody> {
        verify_socket_path_length(&self.socket_path)?;
        let timeout_secs = self.timeout.as_secs().max(1);
        let request_id = NEXT_REQUEST_ID.fetch_add(1, Ordering::Relaxed);
        let envelope = IpcRequestEnvelope::new(request_id, command);

        let response: IpcResponseEnvelope = tokio::time::timeout(self.timeout, async {
            let mut stream = UnixStream::connect(&self.socket_path).await?;
            write_frame(&mut stream, &envelope).await?;
            read_frame::<_, IpcResponseEnvelope>(&mut stream).await
        })
        .await
        .map_err(|_| IpcError::Timeout { timeout_secs })??;

        if response.version != IPC_PROTOCOL_VERSION {
            return Err(IpcError::IncompatibleVersion {
                got: response.version,
                expected: IPC_PROTOCOL_VERSION,
            });
        }

        match response.result {
            Ok(body) => Ok(body),
            Err(err) => Err(IpcError::Remote {
                code: err.code,
                message: err.message,
            }),
        }
    }

    /// Convenience helper for checking liveness of `lato-service`.
    pub async fn ping(&self) -> IpcResult<PongData> {
        match self.request(IpcCommand::Ping).await? {
            IpcResponseBody::Pong(pong) => Ok(pong),
            other => Err(IpcError::IncompatibleVersion {
                got: IPC_PROTOCOL_VERSION,
                expected: if matches!(other, IpcResponseBody::ShuttingDown) {
                    IPC_PROTOCOL_VERSION
                } else {
                    0
                },
            }),
        }
    }
}
