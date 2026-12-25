//! Automatic TTL expiration and LRU quota eviction reporting.

use serde::{Deserialize, Serialize};

/// Summary returned after running expiration or LRU eviction.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvictionReport {
    /// Expired entries removed.
    pub expired_removed: usize,
    /// Entries evicted due to LRU disk quota enforcement.
    pub lru_removed: usize,
    /// Unreferenced blob files deleted from disk.
    pub blobs_deleted: usize,
    /// Total on-disk bytes reclaimed.
    pub bytes_reclaimed: u64,
}
