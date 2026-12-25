//! Cached response metadata and token usage types.

use serde::{Deserialize, Serialize};

/// Provider-reported token counts stored with a cache entry.
///
/// Fields remain `None` when not reported by the provider — LATO never fabricates token counts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CacheTokenUsage {
    /// Actual input tokens reported by the provider on the original miss.
    pub input_tokens: Option<u64>,
    /// Actual output tokens reported by the provider on the original miss.
    pub output_tokens: Option<u64>,
    /// Input tokens reported as cached by the provider itself (if supported).
    pub provider_cached_tokens: Option<u64>,
}

/// Full cached entry returned on an exact cache hit.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CachedEntry {
    /// BLAKE3 hex cache key derived from the canonical request.
    pub cache_key: String,
    /// SHA-256 hex digest of the canonical request.
    pub sha256_digest: String,
    /// Logical cache namespace.
    pub namespace: String,
    /// Provider/model/config namespace digest.
    pub namespace_key: String,
    /// Provider identifier.
    pub provider: String,
    /// Model identifier.
    pub model: String,
    /// Raw uncompressed response payload bytes.
    pub payload: Vec<u8>,
    /// BLAKE3 hex hash of the uncompressed response payload.
    pub blob_hash: String,
    /// SHA-256 hex digest of the uncompressed response payload.
    pub blob_sha256: String,
    /// Provider-reported token usage from the original request.
    pub usage: CacheTokenUsage,
    /// Hit count (including this lookup).
    pub hit_count: u64,
    /// Creation timestamp (Unix ms).
    pub created_at_ms: i64,
    /// Last access timestamp (Unix ms).
    pub last_accessed_at_ms: i64,
    /// Optional expiration timestamp (Unix ms).
    pub expires_at_ms: Option<i64>,
    /// Canonicalization schema version.
    pub schema_version: u32,
    /// Optional tags for grouped invalidation.
    pub tags: Vec<String>,
}
