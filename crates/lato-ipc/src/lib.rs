//! Versioned, typed Unix Domain Socket IPC protocol for LATO.
//!
//! Wire format:
//! - 4-byte big-endian unsigned integer payload length (`1..=MAX_FRAME_BYTES`)
//! - UTF-8 JSON-encoded [`IpcRequestEnvelope`] or [`IpcResponseEnvelope`]
//!
//! Security:
//! - Unix Domain Sockets only (no TCP/network binding).
//! - Socket directory mode `0700`, socket file mode `0600`.
//! - Peer UID authentication via `UnixStream::peer_cred()` before reading any bytes.

pub mod auth;
pub mod client;
pub mod protocol;
pub mod server;

pub use auth::{verify_peer_uid, verify_socket_path_length};
pub use client::IpcClient;
pub use protocol::{
    FingerprintData, HealthData, IPC_PROTOCOL_VERSION, IpcCommand, IpcErrorCode, IpcErrorPayload,
    IpcRequestEnvelope, IpcResponseBody, IpcResponseEnvelope, MAX_FRAME_BYTES, PongData,
    StatusData, read_frame, write_frame,
};
pub use server::{CommandHandler, IpcServer, IpcServerConfig, remove_stale_socket_if_dead};

use thiserror::Error;

/// Unified IPC error type.
#[derive(Debug, Error)]
pub enum IpcError {
    /// Filesystem or socket IO error.
    #[error("IPC IO error: {0}")]
    Io(#[from] std::io::Error),

    /// Permission error enforcing socket/directory modes.
    #[error("permission error: {0}")]
    Permission(#[from] lato_security::PermissionError),

    /// Frame length was zero or exceeded `MAX_FRAME_BYTES`.
    #[error("invalid IPC frame length {length} bytes (allowed 1..={max})")]
    InvalidFrameLength {
        /// Received or attempted frame length.
        length: usize,
        /// Configured upper bound.
        max: usize,
    },

    /// JSON serialization or deserialization error.
    #[error("IPC serialization error: {0}")]
    Serialization(#[from] serde_json::Error),

    /// Socket path exceeds platform Unix `sun_path` limit.
    #[error("Unix socket path too long ({len} bytes, max {max}): {path}")]
    SocketPathTooLong {
        /// Path length in bytes.
        len: usize,
        /// Platform maximum bytes.
        max: usize,
        /// Socket path.
        path: String,
    },

    /// Target path exists and is not a Unix domain socket.
    #[error("refusing to overwrite non-socket file: {0}")]
    NotASocket(String),

    /// Peer UID did not match service owner UID.
    #[error("unauthorized IPC peer uid {peer_uid} (expected {expected_uid})")]
    UnauthorizedPeer {
        /// Connecting process effective UID.
        peer_uid: u32,
        /// Service owner UID.
        expected_uid: u32,
    },

    /// Protocol version mismatch.
    #[error("incompatible IPC protocol version {got} (expected {expected})")]
    IncompatibleVersion {
        /// Received version.
        got: u32,
        /// Supported version.
        expected: u32,
    },

    /// Request or connection timed out.
    #[error("IPC operation timed out after {timeout_secs}s")]
    Timeout {
        /// Timeout in seconds.
        timeout_secs: u64,
    },

    /// Server returned a structured error response.
    #[error("service error [{code:?}]: {message}")]
    Remote {
        /// Error code.
        code: IpcErrorCode,
        /// Human-readable message (no secrets).
        message: String,
    },

    /// Service is already running on the configured socket.
    #[error("lato-service is already running at {0}")]
    AlreadyRunning(String),
}

/// Result alias for IPC operations.
pub type IpcResult<T> = Result<T, IpcError>;
