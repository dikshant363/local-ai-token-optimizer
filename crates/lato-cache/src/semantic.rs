//! Persistent, safety-gated semantic cache backed by SQLite vector storage and `ExactCache`.
//!
//! Safety guarantees:
//! - Disabled by default (`SemanticCacheConfig::default().enabled == false`).
//! - Never compares vectors produced by different namespaces, providers, models,
//!   or embedding model names/versions.
//! - Rejects tool execution, transactions, sensitive/PII, live-data, external-state,
//!   structured-output, and multi-turn untracked requests from semantic reuse.
//! - Reuses `ExactCache` blob verification so payloads remain BLAKE3 + SHA-256 verified.

use crate::exact::{CacheKey, CacheLookup, ExactCache};
use crate::response::CachedEntry;
use crate::{CacheError, CacheResult, now_ms};
use lato_embeddings::{EmbeddingModelId, decode_f32_le, encode_f32_le, l2_normalize, search_top_k};
use rusqlite::params;
use serde::{Deserialize, Serialize};

/// Default semantic cache TTL: 7 days.
pub const DEFAULT_SEMANTIC_TTL_SECS: u64 = 7 * 24 * 60 * 60;

/// Conservative default cosine similarity threshold.
pub const DEFAULT_SEMANTIC_THRESHOLD: f32 = 0.95;

/// Configuration for the semantic cache layer.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SemanticCacheConfig {
    /// Opt-in switch (default: `false` for maximum correctness safety).
    pub enabled: bool,
    /// Minimum cosine similarity required to reuse a cached response (default: `0.95`).
    pub similarity_threshold: f32,
    /// Default semantic entry lifetime in seconds (default: 7 days).
    pub default_ttl_secs: Option<u64>,
    /// Maximum candidate vectors scanned per lookup.
    pub max_candidates: usize,
}

impl Default for SemanticCacheConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            similarity_threshold: DEFAULT_SEMANTIC_THRESHOLD,
            default_ttl_secs: Some(DEFAULT_SEMANTIC_TTL_SECS),
            max_candidates: 10_000,
        }
    }
}

impl SemanticCacheConfig {
    /// Validate threshold and candidate bounds.
    pub fn validate(&self) -> CacheResult<()> {
        if !self.similarity_threshold.is_finite()
            || self.similarity_threshold <= 0.5
            || self.similarity_threshold > 1.0
        {
            return Err(CacheError::InvalidRequest(
                "semantic similarity_threshold must be finite and in (0.5, 1.0]".into(),
            ));
        }
        if self.max_candidates == 0 {
            return Err(CacheError::InvalidRequest(
                "semantic max_candidates must be > 0".into(),
            ));
        }
        Ok(())
    }
}

/// Request safety attributes checked strictly BEFORE semantic lookup or indexing.
#[derive(Debug, Clone, Default)]
pub struct SemanticEligibilityContext {
    /// True if request invokes/defines tool execution or includes tool messages.
    pub involves_tools: bool,
    /// True if request is a payment or financial transaction.
    pub is_financial_transaction: bool,
    /// True if request contains personal, confidential, or secret material.
    pub is_sensitive_or_secret: bool,
    /// True if request depends on live/current data (prices, weather, time).
    pub requires_live_data: bool,
    /// True if request correctness depends on mutable external state.
    pub depends_on_external_state: bool,
    /// True if response depends on untracked conversation context or multi-turn state.
    pub has_untracked_or_multiturn_context: bool,
    /// True if caller requested a strict structured output format (`json_schema` / `json_object`).
    pub requires_structured_output: bool,
    /// True if caller explicitly set cache bypass.
    pub explicit_bypass: bool,
}

/// Deterministic gate deciding whether a request is safe for semantic reuse.
/// Returns `Ok(())` when eligible, or `Err(reason_codes)` listing every blocking condition.
pub fn check_semantic_eligibility(
    ctx: &SemanticEligibilityContext,
) -> Result<(), Vec<&'static str>> {
    let mut reasons = Vec::new();
    if ctx.explicit_bypass {
        reasons.push("explicit_bypass");
    }
    if ctx.involves_tools {
        reasons.push("tool_execution");
    }
    if ctx.is_financial_transaction {
        reasons.push("financial_transaction");
    }
    if ctx.is_sensitive_or_secret {
        reasons.push("sensitive_or_secret");
    }
    if ctx.requires_live_data {
        reasons.push("live_information");
    }
    if ctx.depends_on_external_state {
        reasons.push("external_state_dependent");
    }
    if ctx.has_untracked_or_multiturn_context {
        reasons.push("untracked_or_multiturn_context");
    }
    if ctx.requires_structured_output {
        reasons.push("structured_output");
    }
    if reasons.is_empty() {
        Ok(())
    } else {
        Err(reasons)
    }
}

/// Parameters for indexing an already-stored `ExactCache` entry into the semantic vector index.
#[derive(Debug, Clone)]
pub struct SemanticIndexRequest {
    /// Key of the corresponding entry already stored in `ExactCache`.
    pub key: CacheKey,
    /// Embedding model identity and version.
    pub model_id: EmbeddingModelId,
    /// Raw embedding vector (L2-normalized before persisting).
    pub embedding: Vec<f32>,
    /// BLAKE3 hex hash of the normalized prompt text.
    pub prompt_hash: String,
    /// Optional per-entry TTL override in seconds.
    pub ttl_secs_override: Option<Option<u64>>,
}

/// Outcome of a semantic cache lookup.
#[derive(Debug, Clone)]
pub enum SemanticLookup {
    /// Verified cached entry matched above `similarity_threshold`.
    Hit {
        /// Linked exact-cache entry (blob verified).
        entry: Box<CachedEntry>,
        /// Cosine similarity score in `[threshold, 1.0]`.
        similarity: f32,
        /// Model identity that produced the matched embedding.
        embed_model_name: String,
        /// Model version that produced the matched embedding.
        embed_model_version: String,
    },
    /// No eligible entry met the configured similarity threshold.
    Miss {
        /// Highest similarity observed (if any candidates existed).
        best_similarity: Option<f32>,
    },
    /// Semantic cache is disabled in config or blocked by safety policy.
    Bypassed {
        /// Machine-readable reason codes.
        reasons: Vec<&'static str>,
    },
}

/// Summary metrics for the semantic vector index.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SemanticStats {
    /// Total live semantic index entries.
    pub entry_count: u64,
    /// Distinct `(embed_model_name, embed_model_version)` pairs currently stored.
    pub model_versions: Vec<(String, String)>,
}

/// Persistent semantic cache layered cleanly on top of [`ExactCache`].
#[derive(Debug, Clone)]
pub struct SemanticCache {
    exact: ExactCache,
    config: SemanticCacheConfig,
}

impl SemanticCache {
    /// Construct a new semantic cache handle.
    pub fn new(exact: ExactCache, config: SemanticCacheConfig) -> CacheResult<Self> {
        config.validate()?;
        Ok(Self { exact, config })
    }

    /// Borrow active configuration.
    pub fn config(&self) -> &SemanticCacheConfig {
        &self.config
    }

    /// Index an embedding vector for an existing `ExactCache` entry.
    pub fn index(
        &self,
        req: SemanticIndexRequest,
        safety: &SemanticEligibilityContext,
    ) -> CacheResult<bool> {
        if !self.config.enabled {
            return Ok(false);
        }
        if check_semantic_eligibility(safety).is_err() {
            return Ok(false);
        }
        if req.embedding.len() != req.model_id.dimensions {
            return Err(CacheError::InvalidRequest(format!(
                "embedding dims {} do not match model dims {}",
                req.embedding.len(),
                req.model_id.dimensions
            )));
        }
        let unit =
            l2_normalize(&req.embedding).map_err(|e| CacheError::InvalidRequest(e.to_string()))?;
        let blob = encode_f32_le(&unit);
        let now = now_ms();
        let ttl_secs = match req.ttl_secs_override {
            Some(explicit) => explicit,
            None => self.config.default_ttl_secs,
        };
        let expires_at = ttl_secs.map(|s| {
            let secs = i64::try_from(s).unwrap_or(i64::MAX);
            now.saturating_add(secs.saturating_mul(1000))
        });

        self.exact.database().with_conn(|conn| {
            conn.execute(
                "INSERT INTO semantic_entries (
                    cache_key, namespace_key, provider, model,
                    embed_model_name, embed_model_version, dimensions,
                    embedding_blob, prompt_hash, created_at, expires_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
                 ON CONFLICT(cache_key) DO UPDATE SET
                    namespace_key = excluded.namespace_key,
                    provider = excluded.provider,
                    model = excluded.model,
                    embed_model_name = excluded.embed_model_name,
                    embed_model_version = excluded.embed_model_version,
                    dimensions = excluded.dimensions,
                    embedding_blob = excluded.embedding_blob,
                    prompt_hash = excluded.prompt_hash,
                    created_at = excluded.created_at,
                    expires_at = excluded.expires_at",
                params![
                    req.key.blake3_hex,
                    req.key.namespace_key,
                    req.key.provider,
                    req.key.model,
                    req.model_id.name,
                    req.model_id.version,
                    req.model_id.dimensions as i64,
                    blob,
                    req.prompt_hash,
                    now,
                    expires_at,
                ],
            )?;
            Ok(())
        })?;
        Ok(true)
    }

    /// Look up the closest eligible semantically similar entry within the exact same
    /// `(namespace_key, embed_model_name, embed_model_version)` scope.
    pub fn lookup(
        &self,
        namespace_key: &str,
        model_id: &EmbeddingModelId,
        query_embedding: &[f32],
        safety: &SemanticEligibilityContext,
    ) -> CacheResult<SemanticLookup> {
        if !self.config.enabled {
            return Ok(SemanticLookup::Bypassed {
                reasons: vec!["semantic_cache_disabled"],
            });
        }
        if let Err(reasons) = check_semantic_eligibility(safety) {
            return Ok(SemanticLookup::Bypassed { reasons });
        }
        if query_embedding.len() != model_id.dimensions {
            return Err(CacheError::InvalidRequest(format!(
                "query embedding dims {} do not match model dims {}",
                query_embedding.len(),
                model_id.dimensions
            )));
        }

        let now = now_ms();
        let limit = self.config.max_candidates as i64;
        let candidates: Vec<(String, Vec<f32>)> = self.exact.database().with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT cache_key, embedding_blob, dimensions
                 FROM semantic_entries
                 WHERE namespace_key = ?1
                   AND embed_model_name = ?2
                   AND embed_model_version = ?3
                   AND dimensions = ?4
                   AND (expires_at IS NULL OR expires_at > ?5)
                 ORDER BY created_at DESC
                 LIMIT ?6",
            )?;
            let rows = stmt.query_map(
                params![
                    namespace_key,
                    model_id.name,
                    model_id.version,
                    model_id.dimensions as i64,
                    now,
                    limit
                ],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, Vec<u8>>(1)?,
                        r.get::<_, i64>(2)?,
                    ))
                },
            )?;
            let mut list = Vec::new();
            for row in rows {
                let (ck, blob, dims) = row?;
                if dims <= 0 {
                    continue;
                }
                if let Ok(vec) = decode_f32_le(&blob, dims as usize) {
                    list.push((ck, vec));
                }
            }
            Ok(list)
        })?;

        if candidates.is_empty() {
            return Ok(SemanticLookup::Miss {
                best_similarity: None,
            });
        }

        // First compute best overall score for honest observability, then check threshold.
        let top = search_top_k(query_embedding, &candidates, 1, -1.0)
            .map_err(|e| CacheError::InvalidRequest(e.to_string()))?;
        let Some(best) = top.into_iter().next() else {
            return Ok(SemanticLookup::Miss {
                best_similarity: None,
            });
        };

        if best.score < self.config.similarity_threshold {
            return Ok(SemanticLookup::Miss {
                best_similarity: Some(best.score),
            });
        }

        // Retrieve and cryptographically verify the linked ExactCache blob.
        let target_key = self.load_exact_key(&best.id)?;
        let Some(key) = target_key else {
            let _ = self.delete_by_key(&best.id);
            return Ok(SemanticLookup::Miss {
                best_similarity: Some(best.score),
            });
        };

        match self.exact.get_no_miss_event(&key)? {
            CacheLookup::Hit(entry) => Ok(SemanticLookup::Hit {
                entry,
                similarity: best.score,
                embed_model_name: model_id.name.clone(),
                embed_model_version: model_id.version.clone(),
            }),
            _ => {
                let _ = self.delete_by_key(&best.id);
                Ok(SemanticLookup::Miss {
                    best_similarity: Some(best.score),
                })
            }
        }
    }

    /// Delete all semantic vectors belonging to a specific embedding model name + version.
    /// Returns the number of entries removed.
    pub fn invalidate_model(&self, model_name: &str, model_version: &str) -> CacheResult<usize> {
        let removed = self.exact.database().with_conn(|conn| {
            let n = conn.execute(
                "DELETE FROM semantic_entries WHERE embed_model_name = ?1 AND embed_model_version = ?2",
                params![model_name, model_version],
            )?;
            Ok(n)
        })?;
        Ok(removed)
    }

    /// Delete all expired semantic entries.
    pub fn evict_expired(&self) -> CacheResult<usize> {
        let now = now_ms();
        let removed = self.exact.database().with_conn(|conn| {
            let n = conn.execute(
                "DELETE FROM semantic_entries WHERE expires_at IS NOT NULL AND expires_at <= ?1",
                params![now],
            )?;
            Ok(n)
        })?;
        Ok(removed)
    }

    /// Current semantic index count and distinct model versions stored.
    pub fn stats(&self) -> CacheResult<SemanticStats> {
        self.exact
            .database()
            .with_conn(|conn| {
                let entry_count: i64 =
                    conn.query_row("SELECT COUNT(*) FROM semantic_entries", [], |r| r.get(0))?;
                let mut stmt = conn.prepare(
                    "SELECT DISTINCT embed_model_name, embed_model_version
                     FROM semantic_entries
                     ORDER BY embed_model_name, embed_model_version",
                )?;
                let rows =
                    stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
                let mut model_versions = Vec::new();
                for r in rows {
                    model_versions.push(r?);
                }
                Ok(SemanticStats {
                    entry_count: entry_count.max(0) as u64,
                    model_versions,
                })
            })
            .map_err(Into::into)
    }

    fn delete_by_key(&self, cache_key: &str) -> CacheResult<()> {
        self.exact.database().with_conn(|conn| {
            conn.execute(
                "DELETE FROM semantic_entries WHERE cache_key = ?1",
                params![cache_key],
            )?;
            Ok(())
        })?;
        Ok(())
    }

    fn load_exact_key(&self, cache_key: &str) -> CacheResult<Option<CacheKey>> {
        use rusqlite::OptionalExtension;
        self.exact
            .database()
            .with_conn(|conn| {
                conn.query_row(
                    "SELECT cache_key, sha256_digest, namespace, namespace_key, provider, model, schema_version
                     FROM cache_entries
                     WHERE cache_key = ?1",
                    params![cache_key],
                    |r| {
                        Ok(CacheKey {
                            blake3_hex: r.get(0)?,
                            sha256_hex: r.get(1)?,
                            namespace: r.get(2)?,
                            namespace_key: r.get(3)?,
                            provider: r.get(4)?,
                            model: r.get(5)?,
                            schema_version: r.get::<_, i64>(6)?.max(0) as u32,
                        })
                    },
                )
                .optional()
                .map_err(Into::into)
            })
            .map_err(Into::into)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exact::{CacheWriteRequest, ExactCacheConfig, test_cache_key};
    use crate::response::CacheTokenUsage;
    use lato_storage::{BlobStore, Database, DatabaseConfig};
    use tempfile::TempDir;

    fn setup(dir: &TempDir, enabled: bool) -> (ExactCache, SemanticCache) {
        let db = Database::open(&DatabaseConfig::new(dir.path().join("lato.db"))).expect("db");
        let blobs =
            BlobStore::open(dir.path().join("blobs"), true, 3, 16 * 1024 * 1024).expect("blobs");
        let exact = ExactCache::new(db, blobs, ExactCacheConfig::default());
        let sem = SemanticCache::new(
            exact.clone(),
            SemanticCacheConfig {
                enabled,
                similarity_threshold: 0.95,
                default_ttl_secs: Some(DEFAULT_SEMANTIC_TTL_SECS),
                max_candidates: 1000,
            },
        )
        .expect("semantic");
        (exact, sem)
    }

    #[test]
    fn disabled_by_default_and_blocks_unsafe_semantic_reuse() {
        let dir = TempDir::new().expect("tempdir");
        let (_, disabled) = setup(&dir, false);
        let model = EmbeddingModelId::new("test-embed", "v1", 3);
        let res = disabled
            .lookup(
                "ns",
                &model,
                &[1.0, 0.0, 0.0],
                &SemanticEligibilityContext::default(),
            )
            .expect("lookup");
        assert!(matches!(res, SemanticLookup::Bypassed { .. }));

        let (_, enabled) = setup(&dir, true);
        let unsafe_ctx = SemanticEligibilityContext {
            involves_tools: true,
            is_financial_transaction: true,
            is_sensitive_or_secret: true,
            requires_live_data: true,
            depends_on_external_state: true,
            has_untracked_or_multiturn_context: true,
            requires_structured_output: true,
            explicit_bypass: true,
        };
        match enabled
            .lookup("ns", &model, &[1.0, 0.0, 0.0], &unsafe_ctx)
            .expect("unsafe lookup")
        {
            SemanticLookup::Bypassed { reasons } => assert_eq!(reasons.len(), 8),
            other => panic!("expected Bypassed, got {other:?}"),
        }
    }

    #[test]
    fn matches_similar_vector_isolates_model_version_and_cascades_delete() {
        let dir = TempDir::new().expect("tempdir");
        let (exact, sem) = setup(&dir, true);
        let model_v1 = EmbeddingModelId::new("bge-small", "v1.0", 3);
        let model_v2 = EmbeddingModelId::new("bge-small", "v2.0", 3);

        let key = test_cache_key("default", "openai", "gpt-4o", "what is rust ownership");
        exact
            .put(CacheWriteRequest {
                key: key.clone(),
                payload: b"ownership ensures memory safety".to_vec(),
                usage: CacheTokenUsage {
                    input_tokens: Some(20),
                    output_tokens: Some(10),
                    provider_cached_tokens: None,
                },
                ttl_secs_override: None,
                tags: vec![],
            })
            .expect("exact put");

        let safe = SemanticEligibilityContext::default();
        assert!(
            sem.index(
                SemanticIndexRequest {
                    key: key.clone(),
                    model_id: model_v1.clone(),
                    embedding: vec![1.0, 0.0, 0.0],
                    prompt_hash: "ph".into(),
                    ttl_secs_override: None,
                },
                &safe
            )
            .expect("index")
        );

        // Near-identical vector (>= 0.95 cosine) hits!
        match sem
            .lookup(&key.namespace_key, &model_v1, &[0.99, 0.14, 0.0], &safe)
            .expect("near lookup")
        {
            SemanticLookup::Hit {
                entry, similarity, ..
            } => {
                assert_eq!(entry.payload, b"ownership ensures memory safety");
                assert!(similarity >= 0.95);
            }
            other => panic!("expected semantic hit, got {other:?}"),
        }

        // Distant vector misses honestly.
        assert!(matches!(
            sem.lookup(&key.namespace_key, &model_v1, &[0.5, 0.86, 0.0], &safe)
                .expect("far lookup"),
            SemanticLookup::Miss {
                best_similarity: Some(_)
            }
        ));

        // Different embedding model version MUST NOT match!
        assert!(matches!(
            sem.lookup(&key.namespace_key, &model_v2, &[1.0, 0.0, 0.0], &safe)
                .expect("v2 lookup"),
            SemanticLookup::Miss {
                best_similarity: None
            }
        ));

        // Different provider/model namespace key MUST NOT match!
        assert!(matches!(
            sem.lookup("other-namespace-key", &model_v1, &[1.0, 0.0, 0.0], &safe)
                .expect("other ns lookup"),
            SemanticLookup::Miss {
                best_similarity: None
            }
        ));

        // Invalidating exact cache cascades deletion to semantic_entries via FK!
        exact
            .invalidate(&crate::invalidation::InvalidationFilter::Key(
                key.blake3_hex,
            ))
            .expect("invalidate");
        assert_eq!(sem.stats().expect("stats").entry_count, 0);
    }
}
