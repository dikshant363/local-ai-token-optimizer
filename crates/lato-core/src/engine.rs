//! Core cache-aside orchestration engine with policy enforcement, fingerprinting,
//! exact cache lookup, concurrent in-flight deduplication, and atomic persistence.

use crate::config::LatoConfig;
use crate::pipeline::{NormalizationError, fingerprint_request};
use crate::policies::{BypassReason, CacheEligibility, PolicyEngine};
use crate::request::NormalizedRequest;
use lato_cache::{
    CacheError, CacheKey, CacheLookup, CacheTokenUsage, CacheWriteRequest, ExactCache, FlightRole,
    InFlightDeduplicator,
};
use lato_storage::{BlobStore, Database, StorageError};
use serde::{Deserialize, Serialize};
use std::future::Future;
use std::pin::Pin;
use std::time::Instant;
use thiserror::Error;

/// Boxed future returned by `ProviderCaller` implementations.
pub type ProviderFuture<'a> =
    Pin<Box<dyn Future<Output = Result<ProviderResponse, String>> + Send + 'a>>;

/// Abstraction for calling an upstream AI provider (real adapters land in M3).
pub trait ProviderCaller: Send + Sync {
    /// Execute the normalized request against the upstream provider.
    fn call<'a>(&'a self, request: &'a NormalizedRequest) -> ProviderFuture<'a>;
}

/// Response returned by a `ProviderCaller`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderResponse {
    /// Raw response body bytes.
    pub payload: Vec<u8>,
    /// Provider-reported token usage (never fabricated).
    pub usage: CacheTokenUsage,
    /// `true` if the response contains tool calls (bypasses caching by default).
    #[serde(default)]
    pub has_tool_calls: bool,
}

/// How a request was satisfied by `LatoEngine`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum EngineOutcome {
    /// Served directly from the persistent exact cache.
    ExactCacheHit,
    /// Missed cache, called upstream provider, and persisted response atomically.
    CacheMissStored,
    /// Missed cache, called upstream provider, response bypassed storage due to policy.
    CacheMissResponseBypassed {
        /// Policy reasons preventing persistence.
        reasons: Vec<BypassReason>,
    },
    /// Request bypassed cache lookup and storage due to safety/explicit policy.
    Bypassed {
        /// Policy reasons.
        reasons: Vec<BypassReason>,
    },
}

/// Response envelope returned by `LatoEngine::execute`.
#[derive(Debug, Clone)]
pub struct EngineResponse {
    /// Raw response bytes.
    pub payload: Vec<u8>,
    /// Cache resolution outcome.
    pub outcome: EngineOutcome,
    /// Canonical request cache key (present even on bypassed requests unless normalization failed).
    pub cache_key: CacheKey,
    /// Provider-reported usage from the call (or original cached call on hit).
    pub usage: CacheTokenUsage,
    /// End-to-end execution latency in microseconds.
    pub latency_us: u64,
    /// `true` when served as a follower coalesced onto an in-flight leader.
    pub coalesced: bool,
}

/// Unified engine error type.
#[derive(Debug, Error)]
pub enum EngineError {
    /// Configuration error.
    #[error("config error: {0}")]
    Config(#[from] crate::config::ConfigError),
    /// Storage error.
    #[error("storage error: {0}")]
    Storage(#[from] StorageError),
    /// Cache error.
    #[error("cache error: {0}")]
    Cache(#[from] CacheError),
    /// Request normalization error.
    #[error("normalization error: {0}")]
    Normalization(#[from] NormalizationError),
    /// Upstream provider returned an error.
    #[error("provider error: {0}")]
    Provider(String),
}

/// Result alias for engine operations.
pub type EngineResult<T> = Result<T, EngineError>;

/// Primary M1 orchestration engine combining config, policy, fingerprinting,
/// exact cache, and in-flight deduplication.
#[derive(Debug, Clone)]
pub struct LatoEngine {
    config: LatoConfig,
    cache: ExactCache,
    policy: PolicyEngine,
    dedup: InFlightDeduplicator,
}

impl LatoEngine {
    /// Open or initialize `LatoEngine` using the provided configuration.
    pub fn open(config: LatoConfig) -> EngineResult<Self> {
        config.validate()?;
        let db = Database::open(&config.database_config())?;
        let blobs = BlobStore::open(
            config.blobs_dir(),
            config.storage.compression_enabled,
            config.storage.zstd_level,
            config.storage.max_entry_bytes,
        )?;
        let cache = ExactCache::new(db, blobs, config.exact_cache_config());
        let policy = PolicyEngine::new(config.policy.clone(), config.storage.max_entry_bytes);
        Ok(Self {
            config,
            cache,
            policy,
            dedup: InFlightDeduplicator::new(),
        })
    }

    /// Borrow the active configuration.
    pub fn config(&self) -> &LatoConfig {
        &self.config
    }

    /// Borrow the underlying persistent exact cache.
    pub fn cache(&self) -> &ExactCache {
        &self.cache
    }

    /// Borrow the safety/bypass policy engine.
    pub fn policy(&self) -> &PolicyEngine {
        &self.policy
    }

    /// Execute a normalized request through the full M1 pipeline:
    /// normalize -> fingerprint -> policy -> exact cache lookup -> single-flight dedup -> provider -> atomic store.
    pub async fn execute<P: ProviderCaller>(
        &self,
        request: &NormalizedRequest,
        provider: &P,
    ) -> EngineResult<EngineResponse> {
        let start = Instant::now();
        let fp = fingerprint_request(request)?;
        let key = fp.cache_key;

        // 1. Deterministic safety & bypass policy check BEFORE touching the cache.
        if let CacheEligibility::Bypass(reasons) = self.policy.evaluate_request(request) {
            let reason_codes = reasons
                .iter()
                .map(BypassReason::as_code)
                .collect::<Vec<_>>()
                .join(",");
            let resp = provider
                .call(request)
                .await
                .map_err(EngineError::Provider)?;
            let latency_us = start.elapsed().as_micros() as u64;
            let _ = self.cache.record_event(
                "bypass",
                None,
                &key,
                resp.usage,
                Some(latency_us as i64),
                Some(&reason_codes),
            );
            return Ok(EngineResponse {
                payload: resp.payload,
                outcome: EngineOutcome::Bypassed { reasons },
                cache_key: key,
                usage: resp.usage,
                latency_us,
                coalesced: false,
            });
        }

        // 2. Fast-path exact cache lookup (do not log miss yet; log once after upstream call with real usage).
        if let CacheLookup::Hit(entry) = self.cache.get_no_miss_event(&key)? {
            return Ok(EngineResponse {
                payload: entry.payload,
                outcome: EngineOutcome::ExactCacheHit,
                cache_key: key,
                usage: entry.usage,
                latency_us: start.elapsed().as_micros() as u64,
                coalesced: false,
            });
        }

        // 3. Single-flight deduplication for concurrent identical misses.
        let _leader_guard = match self.dedup.acquire(&key.blake3_hex) {
            FlightRole::Leader(guard) => guard,
            FlightRole::Follower(mut waiter) => {
                waiter.wait().await;
                if let CacheLookup::Hit(entry) = self.cache.get_no_miss_event(&key)? {
                    return Ok(EngineResponse {
                        payload: entry.payload,
                        outcome: EngineOutcome::ExactCacheHit,
                        cache_key: key,
                        usage: entry.usage,
                        latency_us: start.elapsed().as_micros() as u64,
                        coalesced: true,
                    });
                }
                // Leader failed or response bypassed storage: call upstream directly.
                let resp = provider
                    .call(request)
                    .await
                    .map_err(EngineError::Provider)?;
                let latency_us = start.elapsed().as_micros() as u64;
                let _ = self.cache.record_event(
                    "miss",
                    Some(&key.blake3_hex),
                    &key,
                    resp.usage,
                    Some(latency_us as i64),
                    Some("follower_fallback"),
                );
                return Ok(EngineResponse {
                    payload: resp.payload,
                    outcome: EngineOutcome::CacheMissResponseBypassed { reasons: vec![] },
                    cache_key: key,
                    usage: resp.usage,
                    latency_us,
                    coalesced: false,
                });
            }
        };

        // Double-check after acquiring leadership in case another leader just committed.
        if let CacheLookup::Hit(entry) = self.cache.get_no_miss_event(&key)? {
            return Ok(EngineResponse {
                payload: entry.payload,
                outcome: EngineOutcome::ExactCacheHit,
                cache_key: key,
                usage: entry.usage,
                latency_us: start.elapsed().as_micros() as u64,
                coalesced: true,
            });
        }

        // 4. Call upstream provider and record the miss ONCE with provider-reported usage.
        let resp = provider
            .call(request)
            .await
            .map_err(EngineError::Provider)?;
        let upstream_latency_us = start.elapsed().as_micros() as i64;
        let _ = self.cache.record_event(
            "miss",
            Some(&key.blake3_hex),
            &key,
            resp.usage,
            Some(upstream_latency_us),
            None,
        );

        // 5. Evaluate response safety before persisting.
        let outcome = match self
            .policy
            .evaluate_response(&resp.payload, resp.has_tool_calls)
        {
            CacheEligibility::Eligible => {
                self.cache.put(CacheWriteRequest {
                    key: key.clone(),
                    payload: resp.payload.clone(),
                    usage: resp.usage,
                    ttl_secs_override: None,
                    tags: request.tags.clone(),
                })?;
                EngineOutcome::CacheMissStored
            }
            CacheEligibility::Bypass(reasons) => {
                let reason_codes = reasons
                    .iter()
                    .map(BypassReason::as_code)
                    .collect::<Vec<_>>()
                    .join(",");
                let _ = self.cache.record_event(
                    "bypass",
                    Some(&key.blake3_hex),
                    &key,
                    resp.usage,
                    None,
                    Some(&reason_codes),
                );
                EngineOutcome::CacheMissResponseBypassed { reasons }
            }
        };

        Ok(EngineResponse {
            payload: resp.payload,
            outcome,
            cache_key: key,
            usage: resp.usage,
            latency_us: start.elapsed().as_micros() as u64,
            coalesced: false,
        })
    }
}
