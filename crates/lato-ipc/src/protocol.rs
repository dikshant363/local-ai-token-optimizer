//! Versioned typed IPC message schemas and length-prefixed framing.

use crate::{IpcError, IpcResult};
use lato_cache::{
    CacheEntrySummary, CacheStats, CacheTokenUsage, ConsistencyReport, EvictionReport,
    InvalidationFilter, InvalidationReport,
};
use lato_core::NormalizedRequest;
use lato_storage::IntegrityReport;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

/// Current IPC wire protocol version.
pub const IPC_PROTOCOL_VERSION: u32 = 1;

/// Maximum allowed single IPC frame size (16 MiB).
pub const MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;

/// Versioned request envelope sent from IPC clients to `lato-service`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IpcRequestEnvelope {
    /// Wire protocol version (must match `IPC_PROTOCOL_VERSION`).
    pub version: u32,
    /// Caller-supplied correlation ID echoed in the response envelope.
    pub request_id: u64,
    /// Typed command payload.
    pub command: IpcCommand,
}

impl IpcRequestEnvelope {
    /// Construct a new request envelope using the current protocol version.
    pub fn new(request_id: u64, command: IpcCommand) -> Self {
        Self {
            version: IPC_PROTOCOL_VERSION,
            request_id,
            command,
        }
    }
}

/// Versioned response envelope returned by `lato-service`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IpcResponseEnvelope {
    /// Wire protocol version.
    pub version: u32,
    /// Echoed correlation ID from the request.
    pub request_id: u64,
    /// `Ok(body)` on success or `Err(error)` on structured failure.
    pub result: Result<IpcResponseBody, IpcErrorPayload>,
}

impl IpcResponseEnvelope {
    /// Construct a success response envelope.
    pub fn ok(request_id: u64, body: IpcResponseBody) -> Self {
        Self {
            version: IPC_PROTOCOL_VERSION,
            request_id,
            result: Ok(body),
        }
    }

    /// Construct an error response envelope.
    pub fn err(request_id: u64, code: IpcErrorCode, message: impl Into<String>) -> Self {
        Self {
            version: IPC_PROTOCOL_VERSION,
            request_id,
            result: Err(IpcErrorPayload {
                code,
                message: message.into(),
            }),
        }
    }
}

/// Structured IPC error codes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IpcErrorCode {
    /// Protocol version mismatch.
    IncompatibleVersion,
    /// Request failed policy evaluation (e.g., secret detected or explicit bypass).
    PolicyBypassed,
    /// Invalid request arguments or normalization error.
    InvalidRequest,
    /// Requested cache key or entry was not found.
    NotFound,
    /// Stored entry was corrupted and removed.
    Corrupted,
    /// Internal storage or service failure.
    InternalError,
}

/// Structured error payload returned inside `IpcResponseEnvelope`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IpcErrorPayload {
    /// Stable error code.
    pub code: IpcErrorCode,
    /// Human-readable description (never contains secrets or raw prompt text).
    pub message: String,
}

/// Commands supported by `lato-service` in M2.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum IpcCommand {
    /// Lightweight liveness check.
    Ping,
    /// Detailed health check including SQLite integrity and active connections.
    Health,
    /// Full service status, config summary, and exact cache statistics.
    Status,
    /// Compute canonical fingerprint without touching cache storage.
    Fingerprint {
        /// Normalized request to fingerprint.
        request: Box<NormalizedRequest>,
    },
    /// Return exact cache statistics.
    CacheStats,
    /// List cache entry summaries.
    CacheList {
        /// Optional namespace filter.
        namespace: Option<String>,
        /// Optional provider filter.
        provider: Option<String>,
        /// Optional model filter.
        model: Option<String>,
        /// Maximum number of entries to return.
        limit: usize,
    },
    /// Inspect metadata for a single cache key.
    CacheInspect {
        /// BLAKE3 cache key.
        key: String,
    },
    /// Look up a cached response by normalized request.
    CacheGet {
        /// Normalized request to look up.
        request: Box<NormalizedRequest>,
    },
    /// Store a response payload for a normalized request (subject to safety policy).
    CachePut {
        /// Normalized request.
        request: Box<NormalizedRequest>,
        /// Raw response payload bytes.
        payload: Vec<u8>,
        /// Provider-reported token usage (never fabricated).
        usage: CacheTokenUsage,
        /// Optional per-entry TTL override in seconds.
        ttl_secs_override: Option<Option<u64>>,
        /// Optional tags.
        tags: Vec<String>,
    },
    /// Invalidate matching cache entries.
    CacheInvalidate {
        /// Invalidation filter.
        filter: InvalidationFilter,
    },
    /// Purge all entries from the exact cache.
    CachePurge,
    /// Evict expired entries and enforce disk quota.
    CacheEvict,
    /// Garbage-collect unreferenced blobs and stale temp files.
    CacheGc,
    /// Verify consistency between SQLite and blobs on disk.
    CacheVerify,
    /// Request graceful daemon shutdown.
    Shutdown,
}

/// Typed response payloads returned by `lato-service`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum IpcResponseBody {
    /// Response to `Ping`.
    Pong(PongData),
    /// Response to `Health`.
    Health(HealthData),
    /// Response to `Status`.
    Status(StatusData),
    /// Response to `Fingerprint`.
    Fingerprint(FingerprintData),
    /// Response to `CacheStats`.
    CacheStats(CacheStats),
    /// Response to `CacheList`.
    CacheList(Vec<CacheEntrySummary>),
    /// Response to `CacheInspect`.
    CacheInspect(Option<CacheEntrySummary>),
    /// Response to `CacheGet` on hit.
    CacheHit {
        /// BLAKE3 cache key.
        cache_key: String,
        /// Raw uncompressed payload bytes.
        payload: Vec<u8>,
        /// Provider-reported token usage from the original miss.
        usage: CacheTokenUsage,
        /// Hit count including this lookup.
        hit_count: u64,
    },
    /// Response to `CacheGet` on miss.
    CacheMiss,
    /// Response to `CacheGet` when entry had expired.
    CacheExpired,
    /// Response to `CachePut`.
    CacheStored {
        /// BLAKE3 cache key.
        cache_key: String,
    },
    /// Response to `CacheInvalidate` or `CachePurge`.
    Invalidation(InvalidationReport),
    /// Response to `CacheEvict`.
    Eviction(EvictionReport),
    /// Response to `CacheGc`.
    Gc {
        /// Removed unreferenced or stale files.
        files_removed: usize,
        /// Reclaimed disk bytes.
        bytes_reclaimed: u64,
    },
    /// Response to `CacheVerify`.
    Verify(ConsistencyReport),
    /// Acknowledgement for `Shutdown`.
    ShuttingDown,
}

/// Lightweight ping reply.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PongData {
    /// Service process ID.
    pub pid: u32,
    /// IPC protocol version supported by the service.
    pub protocol_version: u32,
    /// Uptime in seconds.
    pub uptime_secs: u64,
}

/// Health report returned by `lato-service`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HealthData {
    /// `true` if SQLite integrity check passed.
    pub healthy: bool,
    /// Service process ID.
    pub pid: u32,
    /// Uptime in seconds.
    pub uptime_secs: u64,
    /// Currently active IPC client connections.
    pub active_connections: usize,
    /// SQLite integrity check result.
    pub database: IntegrityReport,
}

/// Service status overview.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StatusData {
    /// Milestone label.
    pub milestone: String,
    /// Service PID.
    pub pid: u32,
    /// Uptime in seconds.
    pub uptime_secs: u64,
    /// Active data directory.
    pub data_dir: PathBuf,
    /// Active Unix Domain Socket path.
    pub socket_path: PathBuf,
    /// Whether telemetry is enabled (always `false` by default).
    pub telemetry_enabled: bool,
    /// Whether zstd compression is enabled.
    pub compression_enabled: bool,
    /// Configured disk quota in bytes.
    pub max_cache_bytes: u64,
    /// SQLite integrity status.
    pub database: IntegrityReport,
    /// Honest exact cache statistics.
    pub cache_stats: CacheStats,
}

/// Canonical fingerprint output.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FingerprintData {
    /// Primary BLAKE3 hex key.
    pub blake3: String,
    /// Interoperability SHA-256 hex digest.
    pub sha256: String,
    /// Namespace isolation digest.
    pub namespace_key: String,
    /// Normalized provider identifier.
    pub provider: String,
    /// Normalized model identifier.
    pub model: String,
    /// Logical cache namespace.
    pub namespace: String,
    /// Canonicalization schema version.
    pub schema_version: u32,
    /// Deterministic canonical JSON representation.
    pub canonical_json: String,
}

/// Write a length-prefixed JSON frame (`u32` big-endian length + JSON bytes).
pub async fn write_frame<W, T>(writer: &mut W, msg: &T) -> IpcResult<()>
where
    W: AsyncWrite + Unpin,
    T: Serialize,
{
    let bytes = serde_json::to_vec(msg)?;
    if bytes.is_empty() || bytes.len() > MAX_FRAME_BYTES {
        return Err(IpcError::InvalidFrameLength {
            length: bytes.len(),
            max: MAX_FRAME_BYTES,
        });
    }
    let len_be = (bytes.len() as u32).to_be_bytes();
    writer.write_all(&len_be).await?;
    writer.write_all(&bytes).await?;
    writer.flush().await?;
    Ok(())
}

/// Read a length-prefixed JSON frame, rejecting zero-length or oversized frames before allocating.
pub async fn read_frame<R, T>(reader: &mut R) -> IpcResult<T>
where
    R: AsyncRead + Unpin,
    T: for<'de> Deserialize<'de>,
{
    let mut len_buf = [0u8; 4];
    reader.read_exact(&mut len_buf).await?;
    let len = u32::from_be_bytes(len_buf) as usize;
    if len == 0 || len > MAX_FRAME_BYTES {
        return Err(IpcError::InvalidFrameLength {
            length: len,
            max: MAX_FRAME_BYTES,
        });
    }
    let mut payload = vec![0u8; len];
    reader.read_exact(&mut payload).await?;
    let msg: T = serde_json::from_slice(&payload)?;
    Ok(msg)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[tokio::test]
    async fn roundtrips_request_and_response_frames() {
        let req = IpcRequestEnvelope::new(7, IpcCommand::Ping);
        let mut buf = Vec::new();
        write_frame(&mut buf, &req).await.expect("write");

        let mut reader = Cursor::new(buf);
        let decoded: IpcRequestEnvelope = read_frame(&mut reader).await.expect("read");
        assert_eq!(decoded.version, IPC_PROTOCOL_VERSION);
        assert_eq!(decoded.request_id, 7);
        assert!(matches!(decoded.command, IpcCommand::Ping));
    }

    #[tokio::test]
    async fn rejects_zero_and_oversized_frames_before_allocating() {
        let zero = 0u32.to_be_bytes();
        let err = read_frame::<_, IpcRequestEnvelope>(&mut Cursor::new(zero))
            .await
            .expect_err("zero frame must fail");
        assert!(matches!(
            err,
            IpcError::InvalidFrameLength { length: 0, .. }
        ));

        let huge = ((MAX_FRAME_BYTES + 1) as u32).to_be_bytes();
        let err2 = read_frame::<_, IpcRequestEnvelope>(&mut Cursor::new(huge))
            .await
            .expect_err("huge frame must fail");
        assert!(matches!(err2, IpcError::InvalidFrameLength { .. }));
    }

    #[tokio::test]
    async fn rejects_truncated_frame() {
        let mut buf = Vec::new();
        buf.extend_from_slice(&10u32.to_be_bytes());
        buf.extend_from_slice(b"{}");
        let err = read_frame::<_, IpcRequestEnvelope>(&mut Cursor::new(buf))
            .await
            .expect_err("truncated must fail");
        assert!(matches!(err, IpcError::Io(_)));
    }
}
