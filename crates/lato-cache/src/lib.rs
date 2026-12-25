//! Persistent exact cache engine for LATO.
//!
//! M1 implements exact caching backed by SQLite metadata indexes and content-addressed
//! filesystem blobs with TTL expiration, LRU eviction, invalidation, consistency verification,
//! honest analytics event logging, and concurrent in-flight request deduplication.

pub mod dedup;
pub mod eviction;
pub mod exact;
pub mod invalidation;
pub mod response;
pub mod semantic;

pub use dedup::{FlightRole, InFlightDeduplicator, LeaderGuard};
pub use eviction::EvictionReport;
pub use exact::{
    CacheEntrySummary, CacheKey, CacheLookup, CacheStats, CacheWriteRequest, ConsistencyReport,
    DEFAULT_EXACT_TTL_SECS, DEFAULT_MAX_CACHE_BYTES, ExactCache, ExactCacheConfig, ListFilter,
    test_cache_key,
};
pub use invalidation::{InvalidationFilter, InvalidationReport};
pub use response::{CacheTokenUsage, CachedEntry};
pub use semantic::{
    DEFAULT_SEMANTIC_THRESHOLD, DEFAULT_SEMANTIC_TTL_SECS, SemanticCache, SemanticCacheConfig,
    SemanticEligibilityContext, SemanticIndexRequest, SemanticLookup, SemanticStats,
    check_semantic_eligibility,
};

use thiserror::Error;

/// Unified cache error type.
#[derive(Debug, Error)]
pub enum CacheError {
    /// Underlying storage error.
    #[error("storage error: {0}")]
    Storage(#[from] lato_storage::StorageError),

    /// SQLite error.
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),

    /// JSON serialization error.
    #[error("serialization error: {0}")]
    Serialization(#[from] serde_json::Error),

    /// Invalidation or query parameter error.
    #[error("invalid cache request: {0}")]
    InvalidRequest(String),
}

/// Result alias for cache operations.
pub type CacheResult<T> = Result<T, CacheError>;

/// Current Unix timestamp in milliseconds.
pub(crate) fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}
