//! Reversible, auditable autonomous optimization engine (Milestone 10).
//!
//! Safety invariants:
//! - NEVER modifies user instructions, security policies, bypass rules, telemetry,
//!   or provider request semantics.
//! - Tunes ONLY strictly bounded operational parameters (`exact_ttl_secs`,
//!   `max_cache_bytes`, `zstd_level`).
//! - Every applied change records a baseline snapshot and full audit trail, and
//!   automatically rolls back if a measurable regression is detected.

use chrono::Utc;
use lato_cache::{CacheStats, ExactCache};
use serde::{Deserialize, Serialize};

/// Safe lower/upper bounds for autonomous tuning.
pub const MIN_EXACT_TTL_SECS: u64 = 3_600; // 1 hour
pub const MAX_EXACT_TTL_SECS: u64 = 90 * 24 * 3_600; // 90 days
pub const MIN_CACHE_BYTES: u64 = 64 * 1024 * 1024; // 64 MiB
pub const MAX_AUTO_CACHE_BYTES: u64 = 100 * 1024 * 1024 * 1024; // 100 GiB
pub const MIN_ZSTD_LEVEL: i32 = 1;
pub const MAX_AUTO_ZSTD_LEVEL: i32 = 9;

/// Strictly bounded operational parameters eligible for safe tuning.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TunableParameters {
    /// Default exact cache TTL in seconds.
    pub exact_ttl_secs: u64,
    /// Maximum exact cache disk quota in bytes.
    pub max_cache_bytes: u64,
    /// zstd compression level for response blobs.
    pub zstd_level: i32,
}

impl TunableParameters {
    /// Clamp values into safe engineering bounds.
    pub fn clamped(mut self) -> Self {
        self.exact_ttl_secs = self
            .exact_ttl_secs
            .clamp(MIN_EXACT_TTL_SECS, MAX_EXACT_TTL_SECS);
        self.max_cache_bytes = self
            .max_cache_bytes
            .clamp(MIN_CACHE_BYTES, MAX_AUTO_CACHE_BYTES);
        self.zstd_level = self.zstd_level.clamp(MIN_ZSTD_LEVEL, MAX_AUTO_ZSTD_LEVEL);
        self
    }
}

/// Measurable cache performance snapshot recorded before/after a tuning change.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MetricsSnapshot {
    /// Eligible exact cache hit rate percentage (`0.0..=100.0`).
    pub hit_rate_percent: f64,
    /// Ratio of evictions to total stores (`0.0` if no stores).
    pub eviction_ratio: f64,
    /// Disk utilization relative to `max_cache_bytes` (`0.0..=1.0+`).
    pub quota_utilization: f64,
    /// Stored/original byte compression ratio (lower is better).
    pub compression_ratio: Option<f64>,
    /// Cumulative corruption detections.
    pub corruptions: u64,
    /// Total eligible requests (`hits + misses`).
    pub eligible_requests: u64,
}

impl MetricsSnapshot {
    /// Capture a truthful snapshot directly from [`CacheStats`].
    pub fn from_stats(stats: &CacheStats, max_cache_bytes: u64) -> Self {
        let eviction_ratio = if stats.stores == 0 {
            0.0
        } else {
            stats.evictions as f64 / stats.stores as f64
        };
        let quota_utilization = if max_cache_bytes == 0 {
            0.0
        } else {
            stats.disk_blob_bytes as f64 / max_cache_bytes as f64
        };
        Self {
            hit_rate_percent: stats.hit_rate_percent,
            eviction_ratio,
            quota_utilization,
            compression_ratio: stats.compression_ratio,
            corruptions: stats.corruptions,
            eligible_requests: stats.hits.saturating_add(stats.misses),
        }
    }
}

/// Auditable recommendation produced by [`analyze_performance`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OptimizationProposal {
    /// Stable identifier of the proposal rule.
    pub rule_id: String,
    /// Target tunable parameter name.
    pub parameter: String,
    /// Proposed new safe parameter set.
    pub proposed: TunableParameters,
    /// Plain-language rationale backed by observed metrics.
    pub rationale: String,
    /// Whether this change is considered safe for automatic application.
    pub auto_safe: bool,
}

/// Record of an applied parameter adjustment with its rollback target.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TuningRecord {
    /// Rule ID that triggered this adjustment.
    pub rule_id: String,
    /// Parameter values immediately before the change (rollback target).
    pub previous: TunableParameters,
    /// Applied parameter values.
    pub applied: TunableParameters,
    /// Measured metrics before the change.
    pub baseline: MetricsSnapshot,
    /// Timestamp (Unix ms).
    pub applied_at_ms: i64,
    /// Whether this change was subsequently rolled back.
    pub rolled_back: bool,
    /// Rollback reason (if rolled back).
    pub rollback_reason: Option<String>,
}

/// Result of checking a post-change snapshot against the baseline.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RegressionCheck {
    /// `true` if a measurable regression occurred and rollback should trigger.
    pub regressed: bool,
    /// Signed hit-rate delta (`current - baseline`).
    pub hit_rate_delta: f64,
    /// Human-readable reasons explaining regression (empty if healthy).
    pub reasons: Vec<String>,
}

/// Frequently hit or repeated cache hotspot (metadata only — zero prompt plaintext).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CacheHotspot {
    /// Provider identifier.
    pub provider: String,
    /// Model identifier.
    pub model: String,
    /// Total hit count observed across entries for this `(provider, model)`.
    pub total_hits: u64,
    /// Number of stored entries for this `(provider, model)`.
    pub entry_count: u64,
}

/// Analyze observed cache metrics and emit conservative, reversible optimization proposals.
pub fn analyze_performance(
    current: &TunableParameters,
    snapshot: &MetricsSnapshot,
) -> Vec<OptimizationProposal> {
    let mut proposals = Vec::new();
    let safe_cur = current.clone().clamped();

    // Insufficient data: never tune blindly.
    if snapshot.eligible_requests < 20 {
        return proposals;
    }

    // Rule 1: High eviction churn near quota -> suggest expanding quota modestly (or advise user).
    if snapshot.quota_utilization >= 0.90 && snapshot.eviction_ratio >= 0.25 {
        let mut proposed = safe_cur.clone();
        proposed.max_cache_bytes = safe_cur
            .max_cache_bytes
            .saturating_mul(5)
            .saturating_div(4)
            .min(MAX_AUTO_CACHE_BYTES);
        if proposed.max_cache_bytes > safe_cur.max_cache_bytes {
            proposals.push(OptimizationProposal {
                rule_id: "expand_quota_high_eviction".into(),
                parameter: "max_cache_bytes".into(),
                proposed,
                rationale: format!(
                    "Quota utilization is {:.0}% with {:.0}% eviction ratio; increasing quota by 25% reduces premature LRU churn.",
                    snapshot.quota_utilization * 100.0,
                    snapshot.eviction_ratio * 100.0
                ),
                auto_safe: false, // Disk usage changes warrant explicit user approval.
            });
        }
    }

    // Rule 2: Strong hit rate with minimal evictions -> extend TTL gently (capped at 90d).
    if snapshot.hit_rate_percent >= 40.0
        && snapshot.eviction_ratio < 0.05
        && snapshot.quota_utilization < 0.75
        && safe_cur.exact_ttl_secs < MAX_EXACT_TTL_SECS
    {
        let mut proposed = safe_cur.clone();
        proposed.exact_ttl_secs = safe_cur
            .exact_ttl_secs
            .saturating_add(7 * 24 * 3_600)
            .min(MAX_EXACT_TTL_SECS);
        proposals.push(OptimizationProposal {
            rule_id: "extend_ttl_high_hit_rate".into(),
            parameter: "exact_ttl_secs".into(),
            proposed,
            rationale: format!(
                "Hit rate is {:.1}% with low eviction churn ({:.1}%); extending exact cache TTL by 7 days preserves recurring hits.",
                snapshot.hit_rate_percent,
                snapshot.eviction_ratio * 100.0
            ),
            auto_safe: true,
        });
    }

    // Rule 3: Poor compression ratio (> 0.90) -> lower zstd level to save CPU & latency.
    if let Some(ratio) = snapshot.compression_ratio
        && ratio > 0.90
        && safe_cur.zstd_level > MIN_ZSTD_LEVEL
    {
        let mut proposed = safe_cur;
        proposed.zstd_level = (proposed.zstd_level - 1).max(MIN_ZSTD_LEVEL);
        proposals.push(OptimizationProposal {
            rule_id: "lower_zstd_level_low_gain".into(),
            parameter: "zstd_level".into(),
            proposed,
            rationale: format!(
                "Compression ratio is {:.2} (>0.90); lowering zstd level reduces CPU overhead on M4 with negligible disk impact.",
                ratio
            ),
            auto_safe: true,
        });
    }

    proposals
}

/// Compare a post-change metrics snapshot against baseline to detect regressions.
pub fn detect_regression(
    baseline: &MetricsSnapshot,
    current: &MetricsSnapshot,
    max_allowed_hit_rate_drop: f64,
) -> RegressionCheck {
    let mut reasons = Vec::new();
    let hit_rate_delta = current.hit_rate_percent - baseline.hit_rate_percent;

    if current.eligible_requests >= baseline.eligible_requests.saturating_add(10)
        && hit_rate_delta <= -max_allowed_hit_rate_drop.abs()
    {
        reasons.push(format!(
            "hit rate dropped by {:.1} percentage points ({:.1}% -> {:.1}%)",
            -hit_rate_delta, baseline.hit_rate_percent, current.hit_rate_percent
        ));
    }

    if current.corruptions > baseline.corruptions {
        reasons.push(format!(
            "cache corruptions increased ({} -> {})",
            baseline.corruptions, current.corruptions
        ));
    }

    RegressionCheck {
        regressed: !reasons.is_empty(),
        hit_rate_delta,
        reasons,
    }
}

/// Stateful, reversible controller managing safe parameter tuning and audit history.
#[derive(Debug, Clone)]
pub struct AutonomousOptimizer {
    active: TunableParameters,
    history: Vec<TuningRecord>,
    max_allowed_hit_rate_drop: f64,
}

impl AutonomousOptimizer {
    /// Construct a new optimizer starting from `initial` safe parameters.
    pub fn new(initial: TunableParameters) -> Self {
        Self {
            active: initial.clamped(),
            history: Vec::new(),
            max_allowed_hit_rate_drop: 5.0,
        }
    }

    /// Borrow currently active parameters.
    pub fn active(&self) -> &TunableParameters {
        &self.active
    }

    /// Borrow the complete immutable tuning audit history.
    pub fn history(&self) -> &[TuningRecord] {
        &self.history
    }

    /// Apply a proposal, recording its previous state and baseline metrics for rollback.
    pub fn apply(&mut self, proposal: &OptimizationProposal, baseline: MetricsSnapshot) {
        let clamped = proposal.proposed.clone().clamped();
        let record = TuningRecord {
            rule_id: proposal.rule_id.clone(),
            previous: self.active.clone(),
            applied: clamped.clone(),
            baseline,
            applied_at_ms: Utc::now().timestamp_millis(),
            rolled_back: false,
            rollback_reason: None,
        };
        self.active = clamped;
        self.history.push(record);
    }

    /// Explicitly roll back the most recent non-rolled-back tuning change.
    /// Returns `Some(restored_params)` if a rollback occurred.
    pub fn rollback_last(&mut self, reason: impl Into<String>) -> Option<TunableParameters> {
        let reason_str = reason.into();
        for rec in self.history.iter_mut().rev() {
            if !rec.rolled_back {
                self.active = rec.previous.clone();
                rec.rolled_back = true;
                rec.rollback_reason = Some(reason_str);
                return Some(self.active.clone());
            }
        }
        None
    }

    /// Check the latest metrics against the most recent active change's baseline;
    /// automatically roll back if a measurable regression is detected.
    pub fn evaluate_and_maybe_rollback(&mut self, current: &MetricsSnapshot) -> RegressionCheck {
        let Some(latest) = self.history.iter().rev().find(|r| !r.rolled_back) else {
            return RegressionCheck {
                regressed: false,
                hit_rate_delta: 0.0,
                reasons: Vec::new(),
            };
        };
        let check = detect_regression(&latest.baseline, current, self.max_allowed_hit_rate_drop);
        if check.regressed {
            let reason = check.reasons.join("; ");
            let _ = self.rollback_last(reason);
        }
        check
    }
}

/// Summarize cache hit hotspots grouped by `(provider, model)` without exposing prompt text.
pub fn analyze_hotspots(
    cache: &ExactCache,
    limit: usize,
) -> lato_cache::CacheResult<Vec<CacheHotspot>> {
    let lim = limit.max(1) as i64;
    let hotspots = cache.database().with_conn(|conn| {
        let mut stmt = conn.prepare(
            "SELECT provider, model, COALESCE(SUM(hit_count), 0), COUNT(*)
             FROM cache_entries
             GROUP BY provider, model
             ORDER BY SUM(hit_count) DESC
             LIMIT ?1",
        )?;
        let rows = stmt.query_map([lim], |r| {
            Ok(CacheHotspot {
                provider: r.get(0)?,
                model: r.get(1)?,
                total_hits: r.get::<_, i64>(2)?.max(0) as u64,
                entry_count: r.get::<_, i64>(3)?.max(0) as u64,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    })?;
    Ok(hotspots)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proposes_safe_optimizations_and_rolls_back_on_regression() {
        let initial = TunableParameters {
            exact_ttl_secs: 30 * 24 * 3_600,
            max_cache_bytes: 1024 * 1024 * 1024,
            zstd_level: 3,
        };
        let baseline = MetricsSnapshot {
            hit_rate_percent: 55.0,
            eviction_ratio: 0.01,
            quota_utilization: 0.40,
            compression_ratio: Some(0.95),
            corruptions: 0,
            eligible_requests: 100,
        };

        let proposals = analyze_performance(&initial, &baseline);
        assert!(
            proposals
                .iter()
                .any(|p| p.rule_id == "extend_ttl_high_hit_rate")
        );
        assert!(
            proposals
                .iter()
                .any(|p| p.rule_id == "lower_zstd_level_low_gain")
        );

        let mut opt = AutonomousOptimizer::new(initial.clone());
        let ttl_prop = proposals
            .iter()
            .find(|p| p.rule_id == "extend_ttl_high_hit_rate")
            .expect("ttl proposal");
        assert!(ttl_prop.auto_safe);
        opt.apply(ttl_prop, baseline.clone());
        assert!(opt.active().exact_ttl_secs > initial.exact_ttl_secs);

        // Simulate hit rate regression after applying change -> automatic rollback!
        let regressed = MetricsSnapshot {
            hit_rate_percent: 42.0,
            eligible_requests: 150,
            ..baseline
        };
        let check = opt.evaluate_and_maybe_rollback(&regressed);
        assert!(check.regressed);
        assert_eq!(opt.active(), &initial);
        assert!(opt.history()[0].rolled_back);
        assert!(opt.history()[0].rollback_reason.is_some());
    }

    #[test]
    fn clamps_parameters_and_refuses_to_tune_with_insufficient_data() {
        let extreme = TunableParameters {
            exact_ttl_secs: 1,
            max_cache_bytes: u64::MAX,
            zstd_level: 99,
        }
        .clamped();
        assert_eq!(extreme.exact_ttl_secs, MIN_EXACT_TTL_SECS);
        assert_eq!(extreme.max_cache_bytes, MAX_AUTO_CACHE_BYTES);
        assert_eq!(extreme.zstd_level, MAX_AUTO_ZSTD_LEVEL);

        let tiny_sample = MetricsSnapshot {
            hit_rate_percent: 90.0,
            eviction_ratio: 0.0,
            quota_utilization: 0.1,
            compression_ratio: Some(0.99),
            corruptions: 0,
            eligible_requests: 5,
        };
        assert!(analyze_performance(&extreme, &tiny_sample).is_empty());
    }
}
