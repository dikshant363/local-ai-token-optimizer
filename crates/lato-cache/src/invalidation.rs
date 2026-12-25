//! Cache invalidation filters and targeted/full purge operations.

use serde::{Deserialize, Serialize};

/// Filter specifying which cache entries should be invalidated.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum InvalidationFilter {
    /// Remove a single cache entry by its BLAKE3 cache key.
    Key(String),
    /// Remove all entries in a logical namespace.
    Namespace(String),
    /// Remove all entries for a given provider identifier.
    Provider(String),
    /// Remove all entries for a given `(provider, model)` pair.
    ProviderModel {
        /// Provider identifier.
        provider: String,
        /// Exact model identifier.
        model: String,
    },
    /// Remove all entries carrying the specified tag.
    Tag(String),
    /// Remove all entries whose TTL has already expired.
    Expired,
    /// Remove every entry from the exact cache (manual purge).
    All,
}

/// Summary returned after an invalidation or purge operation.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct InvalidationReport {
    /// Number of cache index entries removed.
    pub entries_removed: usize,
    /// Number of unreferenced blob files deleted from disk.
    pub blobs_deleted: usize,
    /// Total on-disk bytes reclaimed from deleted blobs.
    pub bytes_reclaimed: u64,
}
