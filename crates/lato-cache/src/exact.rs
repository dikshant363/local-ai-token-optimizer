//! Persistent exact cache engine backed by SQLite metadata indexes and filesystem blobs.

use crate::eviction::EvictionReport;
use crate::invalidation::{InvalidationFilter, InvalidationReport};
use crate::response::{CacheTokenUsage, CachedEntry};
use crate::{CacheResult, now_ms};
use lato_storage::{BlobCompression, BlobStore, Database, StorageError};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::time::Instant;

/// Default exact cache TTL: 30 days.
pub const DEFAULT_EXACT_TTL_SECS: u64 = 30 * 24 * 60 * 60;

/// Default cache disk quota: 10 GiB.
pub const DEFAULT_MAX_CACHE_BYTES: u64 = 10 * 1024 * 1024 * 1024;

/// Configuration for `ExactCache`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExactCacheConfig {
    /// Default time-to-live in seconds for new entries (`None` = no expiration).
    pub default_ttl_secs: Option<u64>,
    /// Maximum total stored blob bytes before LRU eviction triggers.
    pub max_cache_bytes: u64,
}

impl Default for ExactCacheConfig {
    fn default() -> Self {
        Self {
            default_ttl_secs: Some(DEFAULT_EXACT_TTL_SECS),
            max_cache_bytes: DEFAULT_MAX_CACHE_BYTES,
        }
    }
}

/// Cryptographic identity of a canonical AI request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CacheKey {
    /// Primary BLAKE3 256-bit hex fingerprint.
    pub blake3_hex: String,
    /// Interoperability SHA-256 hex digest.
    pub sha256_hex: String,
    /// Logical cache namespace (e.g. `"default"`).
    pub namespace: String,
    /// BLAKE3 hex digest isolating `(schema_version, namespace, provider, model, config)`.
    pub namespace_key: String,
    /// Provider identifier.
    pub provider: String,
    /// Exact model identifier.
    pub model: String,
    /// Canonicalization schema version.
    pub schema_version: u32,
}

/// Parameters for storing a response in the exact cache.
#[derive(Debug, Clone)]
pub struct CacheWriteRequest {
    /// Computed canonical request key.
    pub key: CacheKey,
    /// Raw response payload bytes to persist.
    pub payload: Vec<u8>,
    /// Provider-reported token usage from the upstream call (never fabricated).
    pub usage: CacheTokenUsage,
    /// Optional per-entry TTL override in seconds (`Some(None)` disables expiry).
    pub ttl_secs_override: Option<Option<u64>>,
    /// Optional tags for grouped invalidation.
    pub tags: Vec<String>,
}

/// Result of looking up a key in the exact cache.
#[derive(Debug, Clone)]
pub enum CacheLookup {
    /// Valid, verified entry found.
    Hit(Box<CachedEntry>),
    /// No matching entry exists.
    Miss,
    /// Matching entry existed but had expired and was removed.
    Expired,
    /// Matching entry existed but failed blob existence or digest verification (removed).
    Corrupted {
        /// Diagnostic reason (no sensitive payload contents).
        reason: String,
    },
}

/// Lightweight metadata view of a cached entry (without loading payload bytes).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CacheEntrySummary {
    /// BLAKE3 hex cache key.
    pub cache_key: String,
    /// Logical namespace.
    pub namespace: String,
    /// Provider identifier.
    pub provider: String,
    /// Model identifier.
    pub model: String,
    /// BLAKE3 blob hash.
    pub blob_hash: String,
    /// Compression codec.
    pub compression: String,
    /// Uncompressed payload bytes.
    pub original_bytes: u64,
    /// Stored on-disk blob bytes.
    pub stored_bytes: u64,
    /// Provider-reported input tokens.
    pub input_tokens: Option<u64>,
    /// Provider-reported output tokens.
    pub output_tokens: Option<u64>,
    /// Number of cache hits served.
    pub hit_count: u64,
    /// Creation timestamp (Unix ms).
    pub created_at_ms: i64,
    /// Last access timestamp (Unix ms).
    pub last_accessed_at_ms: i64,
    /// Optional expiration timestamp (Unix ms).
    pub expires_at_ms: Option<i64>,
    /// Tags attached to the entry.
    pub tags: Vec<String>,
}

/// Filter options for listing cache entries.
#[derive(Debug, Clone, Default)]
pub struct ListFilter {
    /// Optional logical namespace filter.
    pub namespace: Option<String>,
    /// Optional provider filter.
    pub provider: Option<String>,
    /// Optional model filter.
    pub model: Option<String>,
    /// Maximum number of rows returned.
    pub limit: usize,
}

/// Honest exact cache statistics sourced directly from SQLite.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CacheStats {
    /// Currently stored live index entries.
    pub entry_count: u64,
    /// Distinct content-addressed blobs currently referenced.
    pub blob_count: u64,
    /// Sum of uncompressed payload bytes across live entries.
    pub total_original_bytes: u64,
    /// Sum of on-disk blob bytes across referenced blobs.
    pub total_stored_bytes: u64,
    /// Actual blob storage directory size on disk.
    pub disk_blob_bytes: u64,
    /// Cumulative exact cache hits recorded.
    pub hits: u64,
    /// Cumulative cache misses recorded.
    pub misses: u64,
    /// Cumulative policy/explicit bypasses recorded.
    pub bypasses: u64,
    /// Cumulative writes stored.
    pub stores: u64,
    /// Cumulative evictions (TTL + LRU).
    pub evictions: u64,
    /// Cumulative invalidations/purges.
    pub invalidations: u64,
    /// Cumulative corrupted entries detected and removed.
    pub corruptions: u64,
    /// Cumulative actual input tokens sent on misses (provider-reported only).
    pub actual_input_tokens: u64,
    /// Cumulative actual output tokens generated on misses (provider-reported only).
    pub actual_output_tokens: u64,
    /// Cumulative input tokens avoided by exact cache hits (provider-reported only).
    pub avoided_input_tokens: u64,
    /// Cumulative provider-reported cached tokens on misses.
    pub provider_cached_tokens: u64,
    /// Exact cache hit rate percentage: `hits / (hits + misses) * 100`.
    /// `0.0` when there are no eligible requests.
    pub hit_rate_percent: f64,
    /// Compression ratio (`total_stored_bytes / total_original_bytes`). `None` if empty.
    pub compression_ratio: Option<f64>,
}

/// Consistency verification report comparing SQLite index rows against blobs on disk.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ConsistencyReport {
    /// `true` when zero errors, missing blobs, mismatches, or refcount discrepancies exist.
    pub ok: bool,
    /// Number of cache entries checked.
    pub entries_checked: usize,
    /// Entries whose blob file is missing on disk.
    pub missing_blobs: Vec<String>,
    /// Entries whose blob failed BLAKE3 or SHA-256 verification.
    pub corrupted_blobs: Vec<String>,
    /// Blob rows whose stored `ref_count` does not match `cache_entries`.
    pub refcount_mismatches: Vec<String>,
    /// Orphan blob files present on disk with no DB reference.
    pub orphan_files: usize,
}

/// Thread-safe persistent exact cache engine.
#[derive(Debug, Clone)]
pub struct ExactCache {
    db: Database,
    blobs: BlobStore,
    config: ExactCacheConfig,
}

impl ExactCache {
    /// Construct a new exact cache handle from an open `Database` and `BlobStore`.
    pub fn new(db: Database, blobs: BlobStore, config: ExactCacheConfig) -> Self {
        Self { db, blobs, config }
    }

    /// Borrow the underlying database handle.
    pub fn database(&self) -> &Database {
        &self.db
    }

    /// Borrow the underlying blob store handle.
    pub fn blob_store(&self) -> &BlobStore {
        &self.blobs
    }

    /// Look up a canonical request key, enforcing expiration and cryptographic blob verification.
    pub fn get(&self, key: &CacheKey) -> CacheResult<CacheLookup> {
        self.get_with_miss_tracking(key, true)
    }

    /// Look up a canonical request key without recording a `miss` event on cache miss.
    /// Used by `LatoEngine` so a single upstream miss is logged exactly once with
    /// real provider-reported token usage after the provider responds.
    pub fn get_no_miss_event(&self, key: &CacheKey) -> CacheResult<CacheLookup> {
        self.get_with_miss_tracking(key, false)
    }

    fn get_with_miss_tracking(
        &self,
        key: &CacheKey,
        record_miss: bool,
    ) -> CacheResult<CacheLookup> {
        let start = Instant::now();
        let now = now_ms();

        #[allow(clippy::type_complexity)]
        let row: Option<(
            String,
            String,
            String,
            String,
            String,
            String,
            String,
            String,
            String,
            Option<i64>,
            Option<i64>,
            Option<i64>,
            i64,
            i64,
            Option<i64>,
            i64,
            String,
        )> = self.db.with_conn(|conn| {
            conn.query_row(
                "SELECT cache_key, sha256_digest, namespace, namespace_key, provider, model,
                        blob_hash, blob_sha256, compression,
                        input_tokens, output_tokens, provider_cached_tokens,
                        hit_count, created_at, expires_at, schema_version, tags_json
                 FROM cache_entries
                 WHERE cache_key = ?1 AND namespace_key = ?2",
                params![key.blake3_hex, key.namespace_key],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                        r.get(7)?,
                        r.get(8)?,
                        r.get(9)?,
                        r.get(10)?,
                        r.get(11)?,
                        r.get(12)?,
                        r.get(13)?,
                        r.get(14)?,
                        r.get(15)?,
                        r.get(16)?,
                    ))
                },
            )
            .optional()
            .map_err(Into::into)
        })?;

        let Some((
            cache_key,
            sha256_digest,
            namespace,
            namespace_key,
            provider,
            model,
            blob_hash,
            blob_sha256,
            compression_str,
            input_tokens,
            output_tokens,
            provider_cached_tokens,
            hit_count,
            created_at_ms,
            expires_at_ms,
            schema_version,
            tags_json,
        )) = row
        else {
            if record_miss {
                let latency_us = start.elapsed().as_micros() as i64;
                self.record_event(
                    "miss",
                    Some(&key.blake3_hex),
                    key,
                    CacheTokenUsage::default(),
                    Some(latency_us),
                    None,
                )?;
            }
            return Ok(CacheLookup::Miss);
        };

        // Check expiration strictly before returning.
        if let Some(exp) = expires_at_ms
            && now >= exp
        {
            let latency_us = start.elapsed().as_micros() as i64;
            self.remove_entry_with_event(&cache_key, key, "evict", "ttl_expired", latency_us)?;
            if record_miss {
                self.record_event(
                    "miss",
                    Some(&cache_key),
                    key,
                    CacheTokenUsage::default(),
                    Some(latency_us),
                    Some("ttl_expired"),
                )?;
            }
            return Ok(CacheLookup::Expired);
        }

        // Verify exact SHA-256 request digest match (defense in depth against key collision).
        if sha256_digest != key.sha256_hex {
            let latency_us = start.elapsed().as_micros() as i64;
            self.remove_entry_with_event(
                &cache_key,
                key,
                "corrupt",
                "sha256_key_mismatch",
                latency_us,
            )?;
            return Ok(CacheLookup::Corrupted {
                reason: "request sha256 digest mismatch".into(),
            });
        }

        let codec = BlobCompression::parse(&compression_str)?;
        let payload = match self.blobs.get_verified(&blob_hash, codec, &blob_sha256) {
            Ok(bytes) => bytes,
            Err(err) => {
                tracing::warn!(cache_key = %cache_key, error = %err, "cache blob failed verification; removing entry");
                let latency_us = start.elapsed().as_micros() as i64;
                self.remove_entry_with_event(
                    &cache_key,
                    key,
                    "corrupt",
                    "blob_verification_failed",
                    latency_us,
                )?;
                return Ok(CacheLookup::Corrupted {
                    reason: err.to_string(),
                });
            }
        };

        let new_hit_count = hit_count + 1;
        let latency_us = start.elapsed().as_micros() as i64;
        let usage = CacheTokenUsage {
            input_tokens: input_tokens.map(|v| v.max(0) as u64),
            output_tokens: output_tokens.map(|v| v.max(0) as u64),
            provider_cached_tokens: provider_cached_tokens.map(|v| v.max(0) as u64),
        };

        self.db.with_transaction(|tx| {
            tx.execute(
                "UPDATE cache_entries
                 SET hit_count = ?1, last_accessed_at = ?2
                 WHERE cache_key = ?3",
                params![new_hit_count, now, cache_key],
            )?;
            tx.execute(
                "INSERT INTO cache_events (
                    timestamp, event_type, cache_key, namespace, provider, model,
                    input_tokens, output_tokens, provider_cached_tokens, latency_us, reason
                 ) VALUES (?1, 'hit', ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, NULL)",
                params![
                    now,
                    cache_key,
                    namespace,
                    provider,
                    model,
                    usage.input_tokens.map(|v| v as i64),
                    usage.output_tokens.map(|v| v as i64),
                    usage.provider_cached_tokens.map(|v| v as i64),
                    latency_us,
                ],
            )?;
            Ok(())
        })?;

        let tags: Vec<String> = serde_json::from_str(&tags_json).unwrap_or_default();
        Ok(CacheLookup::Hit(Box::new(CachedEntry {
            cache_key,
            sha256_digest,
            namespace,
            namespace_key,
            provider,
            model,
            payload,
            blob_hash,
            blob_sha256,
            usage,
            hit_count: new_hit_count.max(0) as u64,
            created_at_ms,
            last_accessed_at_ms: now,
            expires_at_ms,
            schema_version: schema_version.max(0) as u32,
            tags,
        })))
    }

    /// Persist a response atomically (blob written first, then SQLite index transaction),
    /// and enforce the configured disk quota via LRU eviction.
    pub fn put(&self, req: CacheWriteRequest) -> CacheResult<()> {
        let now = now_ms();
        let ttl_secs = match req.ttl_secs_override {
            Some(explicit) => explicit,
            None => self.config.default_ttl_secs,
        };
        let expires_at = ttl_secs.map(|s| {
            let secs = i64::try_from(s).unwrap_or(i64::MAX);
            now.saturating_add(secs.saturating_mul(1000))
        });
        let tags_json = serde_json::to_string(&req.tags)?;

        // Write blob atomically BEFORE touching SQLite so index never points at a missing file.
        let stored = self.blobs.put(&req.payload)?;
        let meta = stored.metadata;

        self.db.with_transaction(|tx| {
            // Check if replacing an existing entry to keep blob ref_count exact.
            let old_blob: Option<String> = tx
                .query_row(
                    "SELECT blob_hash FROM cache_entries WHERE cache_key = ?1",
                    params![req.key.blake3_hex],
                    |r| r.get(0),
                )
                .optional()?;

            tx.execute(
                "INSERT INTO blobs (blob_hash, blob_sha256, compression, original_bytes, stored_bytes, created_at, ref_count)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0)
                 ON CONFLICT(blob_hash) DO NOTHING",
                params![
                    meta.blob_hash,
                    meta.blob_sha256,
                    meta.compression.as_str(),
                    meta.original_bytes as i64,
                    meta.stored_bytes as i64,
                    now,
                ],
            )?;

            tx.execute(
                "INSERT INTO cache_entries (
                    cache_key, sha256_digest, namespace, namespace_key, provider, model,
                    blob_hash, blob_sha256, compression, original_bytes, stored_bytes,
                    input_tokens, output_tokens, provider_cached_tokens,
                    hit_count, created_at, last_accessed_at, expires_at, schema_version, tags_json
                 ) VALUES (
                    ?1, ?2, ?3, ?4, ?5, ?6,
                    ?7, ?8, ?9, ?10, ?11,
                    ?12, ?13, ?14,
                    0, ?15, ?15, ?16, ?17, ?18
                 )
                 ON CONFLICT(cache_key) DO UPDATE SET
                    sha256_digest = excluded.sha256_digest,
                    namespace = excluded.namespace,
                    namespace_key = excluded.namespace_key,
                    provider = excluded.provider,
                    model = excluded.model,
                    blob_hash = excluded.blob_hash,
                    blob_sha256 = excluded.blob_sha256,
                    compression = excluded.compression,
                    original_bytes = excluded.original_bytes,
                    stored_bytes = excluded.stored_bytes,
                    input_tokens = excluded.input_tokens,
                    output_tokens = excluded.output_tokens,
                    provider_cached_tokens = excluded.provider_cached_tokens,
                    created_at = excluded.created_at,
                    last_accessed_at = excluded.last_accessed_at,
                    expires_at = excluded.expires_at,
                    schema_version = excluded.schema_version,
                    tags_json = excluded.tags_json",
                params![
                    req.key.blake3_hex,
                    req.key.sha256_hex,
                    req.key.namespace,
                    req.key.namespace_key,
                    req.key.provider,
                    req.key.model,
                    meta.blob_hash,
                    meta.blob_sha256,
                    meta.compression.as_str(),
                    meta.original_bytes as i64,
                    meta.stored_bytes as i64,
                    req.usage.input_tokens.map(|v| v as i64),
                    req.usage.output_tokens.map(|v| v as i64),
                    req.usage.provider_cached_tokens.map(|v| v as i64),
                    now,
                    expires_at,
                    req.key.schema_version as i64,
                    tags_json,
                ],
            )?;

            match old_blob {
                Some(ref prev) if prev == &meta.blob_hash => {
                    // Same blob retained — ref_count unchanged.
                }
                Some(prev) => {
                    tx.execute(
                        "UPDATE blobs SET ref_count = MAX(ref_count - 1, 0) WHERE blob_hash = ?1",
                        params![prev],
                    )?;
                    tx.execute(
                        "UPDATE blobs SET ref_count = ref_count + 1 WHERE blob_hash = ?1",
                        params![meta.blob_hash],
                    )?;
                }
                None => {
                    tx.execute(
                        "UPDATE blobs SET ref_count = ref_count + 1 WHERE blob_hash = ?1",
                        params![meta.blob_hash],
                    )?;
                }
            }

            tx.execute(
                "INSERT INTO cache_events (
                    timestamp, event_type, cache_key, namespace, provider, model,
                    input_tokens, output_tokens, provider_cached_tokens, latency_us, reason
                 ) VALUES (?1, 'store', ?2, ?3, ?4, ?5, ?6, ?7, ?8, NULL, NULL)",
                params![
                    now,
                    req.key.blake3_hex,
                    req.key.namespace,
                    req.key.provider,
                    req.key.model,
                    req.usage.input_tokens.map(|v| v as i64),
                    req.usage.output_tokens.map(|v| v as i64),
                    req.usage.provider_cached_tokens.map(|v| v as i64),
                ],
            )?;

            Ok(())
        })?;

        // Enforce quota automatically if total stored bytes exceed max_cache_bytes.
        let _ = self.evict_expired_and_quota()?;
        Ok(())
    }

    /// Record a cache event (e.g., `bypass` or upstream `miss` token usage).
    pub fn record_event(
        &self,
        event_type: &str,
        cache_key: Option<&str>,
        key: &CacheKey,
        usage: CacheTokenUsage,
        latency_us: Option<i64>,
        reason: Option<&str>,
    ) -> CacheResult<()> {
        let now = now_ms();
        self.db.with_conn(|conn| {
            conn.execute(
                "INSERT INTO cache_events (
                    timestamp, event_type, cache_key, namespace, provider, model,
                    input_tokens, output_tokens, provider_cached_tokens, latency_us, reason
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                params![
                    now,
                    event_type,
                    cache_key,
                    key.namespace,
                    key.provider,
                    key.model,
                    usage.input_tokens.map(|v| v as i64),
                    usage.output_tokens.map(|v| v as i64),
                    usage.provider_cached_tokens.map(|v| v as i64),
                    latency_us,
                    reason,
                ],
            )?;
            Ok(())
        })?;
        Ok(())
    }

    /// Remove cache entries matching `filter` and delete any blobs whose ref_count reaches 0.
    pub fn invalidate(&self, filter: &InvalidationFilter) -> CacheResult<InvalidationReport> {
        let now = now_ms();
        let (entries_removed, dead_blobs) = self.db.with_transaction(|tx| {
            let matching: Vec<(String, String, String, String, String)> = match filter {
                InvalidationFilter::Key(k) => {
                    let mut stmt = tx.prepare(
                        "SELECT cache_key, blob_hash, namespace, provider, model FROM cache_entries WHERE cache_key = ?1",
                    )?;
                    collect_rows(stmt.query_map(params![k], row_tuple)?)?
                }
                InvalidationFilter::Namespace(ns) => {
                    let mut stmt = tx.prepare(
                        "SELECT cache_key, blob_hash, namespace, provider, model FROM cache_entries WHERE namespace = ?1",
                    )?;
                    collect_rows(stmt.query_map(params![ns], row_tuple)?)?
                }
                InvalidationFilter::Provider(p) => {
                    let mut stmt = tx.prepare(
                        "SELECT cache_key, blob_hash, namespace, provider, model FROM cache_entries WHERE provider = ?1",
                    )?;
                    collect_rows(stmt.query_map(params![p], row_tuple)?)?
                }
                InvalidationFilter::ProviderModel { provider, model } => {
                    let mut stmt = tx.prepare(
                        "SELECT cache_key, blob_hash, namespace, provider, model FROM cache_entries WHERE provider = ?1 AND model = ?2",
                    )?;
                    collect_rows(stmt.query_map(params![provider, model], row_tuple)?)?
                }
                InvalidationFilter::Tag(tag) => {
                    let mut stmt = tx.prepare(
                        "SELECT cache_key, blob_hash, namespace, provider, model, tags_json FROM cache_entries",
                    )?;
                    let rows = stmt.query_map([], |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, String>(2)?,
                            r.get::<_, String>(3)?,
                            r.get::<_, String>(4)?,
                            r.get::<_, String>(5)?,
                        ))
                    })?;
                    let mut matched = Vec::new();
                    for row in rows {
                        let (ck, bh, ns, p, m, tags_json) = row?;
                        let tags: Vec<String> = serde_json::from_str(&tags_json).unwrap_or_default();
                        if tags.iter().any(|t| t == tag) {
                            matched.push((ck, bh, ns, p, m));
                        }
                    }
                    matched
                }
                InvalidationFilter::Expired => {
                    let mut stmt = tx.prepare(
                        "SELECT cache_key, blob_hash, namespace, provider, model FROM cache_entries WHERE expires_at IS NOT NULL AND expires_at <= ?1",
                    )?;
                    collect_rows(stmt.query_map(params![now], row_tuple)?)?
                }
                InvalidationFilter::All => {
                    let mut stmt = tx.prepare(
                        "SELECT cache_key, blob_hash, namespace, provider, model FROM cache_entries",
                    )?;
                    collect_rows(stmt.query_map([], row_tuple)?)?
                }
            };

            let event_type = if matches!(filter, InvalidationFilter::All) {
                "purge"
            } else {
                "invalidate"
            };

            for (ck, bh, ns, p, m) in &matching {
                tx.execute("DELETE FROM cache_entries WHERE cache_key = ?1", params![ck])?;
                tx.execute(
                    "UPDATE blobs SET ref_count = MAX(ref_count - 1, 0) WHERE blob_hash = ?1",
                    params![bh],
                )?;
                tx.execute(
                    "INSERT INTO cache_events (timestamp, event_type, cache_key, namespace, provider, model, reason)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    params![now, event_type, ck, ns, p, m, filter_label(filter)],
                )?;
            }

            let dead = collect_and_delete_dead_blobs(tx)?;
            Ok((matching.len(), dead))
        })?;

        let (blobs_deleted, bytes_reclaimed) = self.delete_blob_files(&dead_blobs);
        Ok(InvalidationReport {
            entries_removed,
            blobs_deleted,
            bytes_reclaimed,
        })
    }

    /// Remove expired entries and enforce `max_cache_bytes` using LRU (`last_accessed_at ASC`).
    pub fn evict_expired_and_quota(&self) -> CacheResult<EvictionReport> {
        let now = now_ms();
        let max_bytes = self.config.max_cache_bytes as i64;

        let (expired_removed, lru_removed, dead_blobs) = self.db.with_transaction(|tx| {
            // 1. Expired entries first.
            let mut stmt = tx.prepare(
                "SELECT cache_key, blob_hash, namespace, provider, model
                 FROM cache_entries
                 WHERE expires_at IS NOT NULL AND expires_at <= ?1",
            )?;
            let expired = collect_rows(stmt.query_map(params![now], row_tuple)?)?;
            drop(stmt);

            for (ck, bh, ns, p, m) in &expired {
                tx.execute("DELETE FROM cache_entries WHERE cache_key = ?1", params![ck])?;
                tx.execute(
                    "UPDATE blobs SET ref_count = MAX(ref_count - 1, 0) WHERE blob_hash = ?1",
                    params![bh],
                )?;
                tx.execute(
                    "INSERT INTO cache_events (timestamp, event_type, cache_key, namespace, provider, model, reason)
                     VALUES (?1, 'evict', ?2, ?3, ?4, ?5, 'ttl_expired')",
                    params![now, ck, ns, p, m],
                )?;
            }

            // 2. LRU eviction while total stored bytes across active blobs exceed quota.
            let mut total_bytes: i64 = tx.query_row(
                "SELECT COALESCE(SUM(stored_bytes), 0) FROM blobs WHERE ref_count > 0",
                [],
                |r| r.get(0),
            )?;
            let mut lru_count = 0usize;

            while total_bytes > max_bytes {
                let victim: Option<(String, String, String, String, String)> = tx
                    .query_row(
                        "SELECT cache_key, blob_hash, namespace, provider, model
                         FROM cache_entries
                         ORDER BY last_accessed_at ASC, created_at ASC
                         LIMIT 1",
                        [],
                        row_tuple,
                    )
                    .optional()?;
                let Some((ck, bh, ns, p, m)) = victim else {
                    break;
                };

                tx.execute("DELETE FROM cache_entries WHERE cache_key = ?1", params![ck])?;
                tx.execute(
                    "UPDATE blobs SET ref_count = MAX(ref_count - 1, 0) WHERE blob_hash = ?1",
                    params![bh],
                )?;
                tx.execute(
                    "INSERT INTO cache_events (timestamp, event_type, cache_key, namespace, provider, model, reason)
                     VALUES (?1, 'evict', ?2, ?3, ?4, ?5, 'lru_quota')",
                    params![now, ck, ns, p, m],
                )?;
                lru_count += 1;

                total_bytes = tx.query_row(
                    "SELECT COALESCE(SUM(stored_bytes), 0) FROM blobs WHERE ref_count > 0",
                    [],
                    |r| r.get(0),
                )?;
            }

            let dead = collect_and_delete_dead_blobs(tx)?;
            Ok((expired.len(), lru_count, dead))
        })?;

        let (blobs_deleted, bytes_reclaimed) = self.delete_blob_files(&dead_blobs);
        Ok(EvictionReport {
            expired_removed,
            lru_removed,
            blobs_deleted,
            bytes_reclaimed,
        })
    }

    /// Inspect metadata for a single cache entry without modifying access timestamps or hit counts.
    pub fn inspect(&self, cache_key: &str) -> CacheResult<Option<CacheEntrySummary>> {
        self.db
            .with_conn(|conn| {
                conn.query_row(
                    "SELECT cache_key, namespace, provider, model, blob_hash, compression,
                            original_bytes, stored_bytes, input_tokens, output_tokens,
                            hit_count, created_at, last_accessed_at, expires_at, tags_json
                     FROM cache_entries
                     WHERE cache_key = ?1",
                    params![cache_key],
                    row_to_summary,
                )
                .optional()
                .map_err(Into::into)
            })
            .map_err(Into::into)
    }

    /// List cached entry summaries ordered by most recently accessed first.
    pub fn list(&self, filter: &ListFilter) -> CacheResult<Vec<CacheEntrySummary>> {
        let limit = if filter.limit == 0 { 50 } else { filter.limit } as i64;
        self.db
            .with_conn(|conn| {
                let mut stmt = conn.prepare(
                    "SELECT cache_key, namespace, provider, model, blob_hash, compression,
                            original_bytes, stored_bytes, input_tokens, output_tokens,
                            hit_count, created_at, last_accessed_at, expires_at, tags_json
                     FROM cache_entries
                     WHERE (?1 IS NULL OR namespace = ?1)
                       AND (?2 IS NULL OR provider = ?2)
                       AND (?3 IS NULL OR model = ?3)
                     ORDER BY last_accessed_at DESC
                     LIMIT ?4",
                )?;
                let rows = stmt.query_map(
                    params![filter.namespace, filter.provider, filter.model, limit],
                    row_to_summary,
                )?;
                let mut out = Vec::new();
                for r in rows {
                    out.push(r?);
                }
                Ok(out)
            })
            .map_err(Into::into)
    }

    /// Compute honest cache statistics from SQLite and the filesystem blob store.
    pub fn stats(&self) -> CacheResult<CacheStats> {
        let disk_blob_bytes = self.blobs.total_disk_bytes()?;
        let stats = self.db.with_conn(|conn| {
            let (entry_count, total_original_bytes): (i64, i64) = conn.query_row(
                "SELECT COUNT(*), COALESCE(SUM(original_bytes), 0) FROM cache_entries",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            let (blob_count, total_stored_bytes): (i64, i64) = conn.query_row(
                "SELECT COUNT(*), COALESCE(SUM(stored_bytes), 0) FROM blobs WHERE ref_count > 0",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;

            let mut s = CacheStats {
                entry_count: entry_count.max(0) as u64,
                blob_count: blob_count.max(0) as u64,
                total_original_bytes: total_original_bytes.max(0) as u64,
                total_stored_bytes: total_stored_bytes.max(0) as u64,
                disk_blob_bytes,
                ..Default::default()
            };

            let mut stmt = conn.prepare(
                "SELECT event_type, COUNT(*), COALESCE(SUM(input_tokens), 0),
                        COALESCE(SUM(output_tokens), 0), COALESCE(SUM(provider_cached_tokens), 0)
                 FROM cache_events
                 GROUP BY event_type",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, i64>(4)?,
                ))
            })?;
            for row in rows {
                let (et, count, in_tok, out_tok, cached_tok) = row?;
                let c = count.max(0) as u64;
                match et.as_str() {
                    "hit" => {
                        s.hits = c;
                        s.avoided_input_tokens = in_tok.max(0) as u64;
                    }
                    "miss" => {
                        s.misses = c;
                        s.actual_input_tokens = in_tok.max(0) as u64;
                        s.actual_output_tokens = out_tok.max(0) as u64;
                        s.provider_cached_tokens = cached_tok.max(0) as u64;
                    }
                    "bypass" => s.bypasses = c,
                    "store" => s.stores = c,
                    "evict" => s.evictions = c,
                    "invalidate" | "purge" => s.invalidations += c,
                    "corrupt" => s.corruptions = c,
                    _ => {}
                }
            }

            let eligible = s.hits + s.misses;
            s.hit_rate_percent = if eligible == 0 {
                0.0
            } else {
                (s.hits as f64 / eligible as f64) * 100.0
            };
            s.compression_ratio = if s.total_original_bytes == 0 {
                None
            } else {
                Some(s.total_stored_bytes as f64 / s.total_original_bytes as f64)
            };

            Ok(s)
        })?;
        Ok(stats)
    }

    /// Garbage-collect unreferenced blobs from SQLite and disk (including stale `.tmp-*` files).
    pub fn gc(&self) -> CacheResult<(usize, u64)> {
        let dead_blobs = self.db.with_transaction(collect_and_delete_dead_blobs)?;
        let (mut removed, mut reclaimed) = self.delete_blob_files(&dead_blobs);

        let live_hashes: HashSet<String> = self.db.with_conn(|conn| {
            let mut stmt = conn.prepare("SELECT blob_hash FROM blobs WHERE ref_count > 0")?;
            let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
            let mut set = HashSet::new();
            for row in rows {
                set.insert(row?);
            }
            Ok(set)
        })?;

        let (orphan_removed, orphan_bytes) = self.blobs.garbage_collect(&live_hashes)?;
        removed += orphan_removed;
        reclaimed += orphan_bytes;
        Ok((removed, reclaimed))
    }

    /// Verify full consistency between SQLite `cache_entries`, `blobs`, and files on disk.
    pub fn verify_consistency(&self) -> CacheResult<ConsistencyReport> {
        let (entries, ref_mismatches) = self.db.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT cache_key, blob_hash, blob_sha256, compression FROM cache_entries",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                ))
            })?;
            let mut list = Vec::new();
            for r in rows {
                list.push(r?);
            }

            let mut rstmt = conn.prepare(
                "SELECT b.blob_hash, b.ref_count, COUNT(c.cache_key)
                 FROM blobs b
                 LEFT JOIN cache_entries c ON c.blob_hash = b.blob_hash
                 GROUP BY b.blob_hash
                 HAVING b.ref_count != COUNT(c.cache_key)",
            )?;
            let rrows = rstmt.query_map([], |r| r.get::<_, String>(0))?;
            let mut mismatches = Vec::new();
            for r in rrows {
                mismatches.push(r?);
            }
            Ok((list, mismatches))
        })?;

        let mut missing_blobs = Vec::new();
        let mut corrupted_blobs = Vec::new();
        let mut live_hashes = HashSet::new();

        for (cache_key, blob_hash, blob_sha256, compression_str) in &entries {
            live_hashes.insert(blob_hash.clone());
            let codec = match BlobCompression::parse(compression_str) {
                Ok(c) => c,
                Err(_) => {
                    corrupted_blobs.push(cache_key.clone());
                    continue;
                }
            };
            match self.blobs.get_verified(blob_hash, codec, blob_sha256) {
                Ok(_) => {}
                Err(StorageError::BlobNotFound(_)) => missing_blobs.push(cache_key.clone()),
                Err(_) => corrupted_blobs.push(cache_key.clone()),
            }
        }

        // Count orphan files without deleting them.
        let mut orphan_files = 0usize;
        count_orphans(self.blobs.root(), &live_hashes, &mut orphan_files)?;

        let ok = missing_blobs.is_empty()
            && corrupted_blobs.is_empty()
            && ref_mismatches.is_empty()
            && orphan_files == 0;

        Ok(ConsistencyReport {
            ok,
            entries_checked: entries.len(),
            missing_blobs,
            corrupted_blobs,
            refcount_mismatches: ref_mismatches,
            orphan_files,
        })
    }

    fn remove_entry_with_event(
        &self,
        cache_key: &str,
        key: &CacheKey,
        event_type: &str,
        reason: &str,
        latency_us: i64,
    ) -> CacheResult<()> {
        let now = now_ms();
        let dead_blobs = self.db.with_transaction(|tx| {
            let blob_hash: Option<String> = tx
                .query_row(
                    "SELECT blob_hash FROM cache_entries WHERE cache_key = ?1",
                    params![cache_key],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(bh) = blob_hash {
                tx.execute(
                    "DELETE FROM cache_entries WHERE cache_key = ?1",
                    params![cache_key],
                )?;
                tx.execute(
                    "UPDATE blobs SET ref_count = MAX(ref_count - 1, 0) WHERE blob_hash = ?1",
                    params![bh],
                )?;
            }
            tx.execute(
                "INSERT INTO cache_events (
                    timestamp, event_type, cache_key, namespace, provider, model, latency_us, reason
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    now,
                    event_type,
                    cache_key,
                    key.namespace,
                    key.provider,
                    key.model,
                    latency_us,
                    reason
                ],
            )?;
            collect_and_delete_dead_blobs(tx)
        })?;
        let _ = self.delete_blob_files(&dead_blobs);
        Ok(())
    }

    fn delete_blob_files(&self, dead_blobs: &[(String, String)]) -> (usize, u64) {
        let mut deleted = 0usize;
        let mut reclaimed = 0u64;
        for (hash, codec_str) in dead_blobs {
            let Ok(codec) = BlobCompression::parse(codec_str) else {
                continue;
            };
            if let Ok(path) = self.blobs.blob_path(hash, codec) {
                let len = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
                if matches!(self.blobs.delete(hash, codec), Ok(true)) {
                    deleted += 1;
                    reclaimed += len;
                }
            }
        }
        (deleted, reclaimed)
    }
}

type InvalidationRow = (String, String, String, String, String);

fn row_tuple(r: &rusqlite::Row<'_>) -> rusqlite::Result<InvalidationRow> {
    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
}

fn collect_rows<I>(rows: I) -> lato_storage::StorageResult<Vec<InvalidationRow>>
where
    I: Iterator<Item = rusqlite::Result<InvalidationRow>>,
{
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

fn collect_and_delete_dead_blobs(
    tx: &rusqlite::Transaction<'_>,
) -> lato_storage::StorageResult<Vec<(String, String)>> {
    let mut stmt = tx.prepare("SELECT blob_hash, compression FROM blobs WHERE ref_count <= 0")?;
    let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
    let mut dead = Vec::new();
    for r in rows {
        dead.push(r?);
    }
    drop(stmt);
    if !dead.is_empty() {
        tx.execute("DELETE FROM blobs WHERE ref_count <= 0", [])?;
    }
    Ok(dead)
}

fn row_to_summary(r: &rusqlite::Row<'_>) -> rusqlite::Result<CacheEntrySummary> {
    let tags_json: String = r.get(14)?;
    let tags: Vec<String> = serde_json::from_str(&tags_json).unwrap_or_default();
    Ok(CacheEntrySummary {
        cache_key: r.get(0)?,
        namespace: r.get(1)?,
        provider: r.get(2)?,
        model: r.get(3)?,
        blob_hash: r.get(4)?,
        compression: r.get(5)?,
        original_bytes: r.get::<_, i64>(6)?.max(0) as u64,
        stored_bytes: r.get::<_, i64>(7)?.max(0) as u64,
        input_tokens: r.get::<_, Option<i64>>(8)?.map(|v| v.max(0) as u64),
        output_tokens: r.get::<_, Option<i64>>(9)?.map(|v| v.max(0) as u64),
        hit_count: r.get::<_, i64>(10)?.max(0) as u64,
        created_at_ms: r.get(11)?,
        last_accessed_at_ms: r.get(12)?,
        expires_at_ms: r.get(13)?,
        tags,
    })
}

fn filter_label(filter: &InvalidationFilter) -> &'static str {
    match filter {
        InvalidationFilter::Key(_) => "key",
        InvalidationFilter::Namespace(_) => "namespace",
        InvalidationFilter::Provider(_) => "provider",
        InvalidationFilter::ProviderModel { .. } => "provider_model",
        InvalidationFilter::Tag(_) => "tag",
        InvalidationFilter::Expired => "expired",
        InvalidationFilter::All => "all",
    }
}

fn count_orphans(
    dir: &std::path::Path,
    live_hashes: &HashSet<String>,
    count: &mut usize,
) -> CacheResult<()> {
    if !dir.exists() {
        return Ok(());
    }
    for entry in std::fs::read_dir(dir).map_err(StorageError::Io)? {
        let entry = entry.map_err(StorageError::Io)?;
        let path = entry.path();
        if path.is_dir() {
            count_orphans(&path, live_hashes, count)?;
        } else if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
            if name.starts_with('.') && name.contains(".tmp-") {
                *count += 1;
            } else if let Some(stem) = path.file_stem().and_then(|s| s.to_str())
                && stem.len() == 64
                && !live_hashes.contains(stem)
            {
                *count += 1;
            }
        }
    }
    Ok(())
}

/// Helper to build a deterministic `CacheKey` from raw parts (used in tests and benchmarks).
pub fn test_cache_key(namespace: &str, provider: &str, model: &str, content: &str) -> CacheKey {
    let mut b3 = blake3::Hasher::new();
    b3.update(namespace.as_bytes());
    b3.update(b"\0");
    b3.update(provider.as_bytes());
    b3.update(b"\0");
    b3.update(model.as_bytes());
    let ns_key = b3.finalize().to_hex().to_string();

    let mut req_b3 = blake3::Hasher::new();
    req_b3.update(ns_key.as_bytes());
    req_b3.update(b"\0");
    req_b3.update(content.as_bytes());
    let blake3_hex = req_b3.finalize().to_hex().to_string();

    let sha256_hex = lato_storage::sha256_hex(format!("{ns_key}\0{content}").as_bytes());

    CacheKey {
        blake3_hex,
        sha256_hex,
        namespace: namespace.to_owned(),
        namespace_key: ns_key,
        provider: provider.to_owned(),
        model: model.to_owned(),
        schema_version: 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lato_storage::DatabaseConfig;
    use tempfile::TempDir;

    fn make_cache(dir: &TempDir, max_bytes: u64, ttl: Option<u64>) -> ExactCache {
        let db = Database::open(&DatabaseConfig::new(dir.path().join("lato.db"))).expect("db");
        let blobs =
            BlobStore::open(dir.path().join("blobs"), true, 3, 16 * 1024 * 1024).expect("blobs");
        ExactCache::new(
            db,
            blobs,
            ExactCacheConfig {
                default_ttl_secs: ttl,
                max_cache_bytes: max_bytes,
            },
        )
    }

    #[test]
    fn put_get_hit_miss_and_restart_persistence() {
        let dir = TempDir::new().expect("tempdir");
        let key = test_cache_key("default", "openai", "gpt-4o", "hello");
        let payload = br#"{"text":"world"}"#.to_vec();

        {
            let cache = make_cache(&dir, DEFAULT_MAX_CACHE_BYTES, Some(3600));
            assert!(matches!(cache.get(&key).expect("get"), CacheLookup::Miss));

            cache
                .put(CacheWriteRequest {
                    key: key.clone(),
                    payload: payload.clone(),
                    usage: CacheTokenUsage {
                        input_tokens: Some(42),
                        output_tokens: Some(7),
                        provider_cached_tokens: None,
                    },
                    ttl_secs_override: None,
                    tags: vec!["unit".into()],
                })
                .expect("put");

            match cache.get(&key).expect("get hit") {
                CacheLookup::Hit(entry) => {
                    assert_eq!(entry.payload, payload);
                    assert_eq!(entry.hit_count, 1);
                    assert_eq!(entry.usage.input_tokens, Some(42));
                }
                other => panic!("expected hit, got {other:?}"),
            }
        }

        // Simulate full application restart by opening fresh handles.
        let cache2 = make_cache(&dir, DEFAULT_MAX_CACHE_BYTES, Some(3600));
        match cache2.get(&key).expect("get after restart") {
            CacheLookup::Hit(entry) => {
                assert_eq!(entry.payload, payload);
                assert_eq!(entry.hit_count, 2);
            }
            other => panic!("expected hit after restart, got {other:?}"),
        }

        let report = cache2.verify_consistency().expect("verify");
        assert!(report.ok, "report: {report:?}");
    }

    #[test]
    fn ttl_expiration_removes_entry() {
        let dir = TempDir::new().expect("tempdir");
        let cache = make_cache(&dir, DEFAULT_MAX_CACHE_BYTES, Some(3600));
        let key = test_cache_key("default", "openai", "gpt-4o", "ephemeral");

        cache
            .put(CacheWriteRequest {
                key: key.clone(),
                payload: b"expires soon".to_vec(),
                usage: CacheTokenUsage::default(),
                ttl_secs_override: None,
                tags: vec![],
            })
            .expect("put");

        // Force expiration timestamp into the past to verify lazy expiration on get().
        let past = now_ms() - 1000;
        cache
            .database()
            .with_conn(|conn| {
                conn.execute(
                    "UPDATE cache_entries SET expires_at = ?1 WHERE cache_key = ?2",
                    params![past, key.blake3_hex],
                )?;
                Ok(())
            })
            .expect("backdate expires_at");

        assert!(matches!(
            cache.get(&key).expect("get"),
            CacheLookup::Expired
        ));
        assert!(cache.verify_consistency().expect("verify").ok);

        // Zero-TTL entries are eagerly evicted during put() and never served.
        let k_zero = test_cache_key("default", "openai", "gpt-4o", "zero-ttl");
        cache
            .put(CacheWriteRequest {
                key: k_zero.clone(),
                payload: b"immediate expiry".to_vec(),
                usage: CacheTokenUsage::default(),
                ttl_secs_override: Some(Some(0)),
                tags: vec![],
            })
            .expect("put zero ttl");
        assert!(matches!(
            cache.get(&k_zero).expect("get zero"),
            CacheLookup::Miss
        ));
        assert!(cache.verify_consistency().expect("verify zero").ok);
    }

    #[test]
    fn lru_eviction_enforces_disk_quota() {
        let dir = TempDir::new().expect("tempdir");
        let cache = make_cache(&dir, 400, Some(3600));

        let k1 = test_cache_key("default", "openai", "gpt-4o", "one");
        let k2 = test_cache_key("default", "openai", "gpt-4o", "two");
        let k3 = test_cache_key("default", "openai", "gpt-4o", "three");

        let p1 = vec![b'A'; 180];
        let p2 = vec![b'B'; 180];
        let p3 = vec![b'C'; 180];

        cache
            .put(CacheWriteRequest {
                key: k1.clone(),
                payload: p1,
                usage: CacheTokenUsage::default(),
                ttl_secs_override: None,
                tags: vec![],
            })
            .expect("put 1");
        std::thread::sleep(std::time::Duration::from_millis(5));
        cache
            .put(CacheWriteRequest {
                key: k2.clone(),
                payload: p2,
                usage: CacheTokenUsage::default(),
                ttl_secs_override: None,
                tags: vec![],
            })
            .expect("put 2");
        std::thread::sleep(std::time::Duration::from_millis(5));

        // Access k1 so k2 becomes the least recently used entry.
        assert!(matches!(
            cache.get(&k1).expect("touch k1"),
            CacheLookup::Hit(_)
        ));
        std::thread::sleep(std::time::Duration::from_millis(5));

        // Inserting k3 (total 540 > 400) must evict k2 (LRU) while preserving k1 and k3.
        cache
            .put(CacheWriteRequest {
                key: k3.clone(),
                payload: p3,
                usage: CacheTokenUsage::default(),
                ttl_secs_override: None,
                tags: vec![],
            })
            .expect("put 3");

        assert!(matches!(
            cache.get(&k2).expect("k2 evicted"),
            CacheLookup::Miss
        ));
        assert!(matches!(
            cache.get(&k1).expect("k1 kept"),
            CacheLookup::Hit(_)
        ));
        assert!(matches!(
            cache.get(&k3).expect("k3 kept"),
            CacheLookup::Hit(_)
        ));
        assert!(cache.verify_consistency().expect("verify").ok);
    }

    #[test]
    fn targeted_invalidation_and_purge_work() {
        let dir = TempDir::new().expect("tempdir");
        let cache = make_cache(&dir, DEFAULT_MAX_CACHE_BYTES, Some(3600));

        let k_oai = test_cache_key("ns1", "openai", "gpt-4o", "p1");
        let k_ant = test_cache_key("ns1", "anthropic", "claude-sonnet", "p2");

        for (k, tag) in [(&k_oai, "alpha"), (&k_ant, "beta")] {
            cache
                .put(CacheWriteRequest {
                    key: k.clone(),
                    payload: b"response".to_vec(),
                    usage: CacheTokenUsage::default(),
                    ttl_secs_override: None,
                    tags: vec![tag.into()],
                })
                .expect("put");
        }

        let rep = cache
            .invalidate(&InvalidationFilter::Tag("alpha".into()))
            .expect("invalidate tag");
        assert_eq!(rep.entries_removed, 1);
        assert!(matches!(cache.get(&k_oai).expect("get"), CacheLookup::Miss));
        assert!(matches!(
            cache.get(&k_ant).expect("get"),
            CacheLookup::Hit(_)
        ));

        let purge = cache.invalidate(&InvalidationFilter::All).expect("purge");
        assert_eq!(purge.entries_removed, 1);
        assert_eq!(cache.stats().expect("stats").entry_count, 0);
        assert!(cache.verify_consistency().expect("verify").ok);
    }

    #[test]
    fn corrupted_blob_is_detected_and_evicted() {
        let dir = TempDir::new().expect("tempdir");
        let cache = make_cache(&dir, DEFAULT_MAX_CACHE_BYTES, Some(3600));
        let key = test_cache_key("default", "openai", "gpt-4o", "corrupt");

        cache
            .put(CacheWriteRequest {
                key: key.clone(),
                payload: b"immutable response body".to_vec(),
                usage: CacheTokenUsage::default(),
                ttl_secs_override: None,
                tags: vec![],
            })
            .expect("put");

        let info = cache
            .inspect(&key.blake3_hex)
            .expect("inspect")
            .expect("exists");
        let path = cache
            .blob_store()
            .blob_path(
                &info.blob_hash,
                BlobCompression::parse(&info.compression).expect("codec"),
            )
            .expect("path");
        std::fs::write(path, b"tampered!").expect("tamper");

        assert!(matches!(
            cache.get(&key).expect("get"),
            CacheLookup::Corrupted { .. }
        ));
        let stats = cache.stats().expect("stats");
        assert_eq!(stats.corruptions, 1);
        assert_eq!(stats.invalidations, 0);
        assert_eq!(stats.entry_count, 0);
    }

    #[test]
    fn huge_ttl_saturates_instead_of_wrapping_negative() {
        let dir = TempDir::new().expect("tempdir");
        let cache = make_cache(&dir, DEFAULT_MAX_CACHE_BYTES, None);
        let key = test_cache_key("default", "openai", "gpt-4o", "far-future");

        cache
            .put(CacheWriteRequest {
                key: key.clone(),
                payload: b"stays valid".to_vec(),
                usage: CacheTokenUsage::default(),
                ttl_secs_override: Some(Some(u64::MAX)),
                tags: vec![],
            })
            .expect("put huge ttl");

        assert!(matches!(cache.get(&key).expect("get"), CacheLookup::Hit(_)));
    }
}
