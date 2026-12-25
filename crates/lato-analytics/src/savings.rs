//! Estimated financial savings report separating actuals from projections.

use crate::pricing::ModelPricing;
use crate::usage::UsageSummary;
use serde::{Deserialize, Serialize};

/// Savings summary computed from a [`UsageSummary`] and optional [`ModelPricing`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SavingsReport {
    /// Token breakdown.
    pub usage: UsageSummary,
    /// Eligible exact cache hit rate percentage.
    pub cache_hit_rate_percent: f64,
    /// Input token reduction percentage (`avoided / (actual + avoided) * 100`).
    pub input_reduction_percent: f64,
    /// Estimated baseline cost in USD (if pricing provided).
    pub baseline_cost_usd: Option<f64>,
    /// Estimated actual cost in USD (if pricing provided).
    pub actual_cost_usd: Option<f64>,
    /// Estimated USD savings (`baseline - actual`, if pricing provided).
    pub estimated_savings_usd: Option<f64>,
    /// `true` when derived from estimated reference pricing rather than billed invoices.
    pub pricing_is_estimate: Option<bool>,
}

impl SavingsReport {
    /// Build a truthful savings report; cost fields stay `None` when `pricing` is `None`.
    pub fn from_usage(usage: UsageSummary, pricing: Option<&ModelPricing>) -> Self {
        let (baseline_cost_usd, actual_cost_usd, estimated_savings_usd, pricing_is_estimate) =
            match pricing {
                Some(p) => {
                    let uncached_actual = usage
                        .actual_input_tokens
                        .saturating_sub(usage.provider_cached_tokens);
                    let actual = p.cost_usd(
                        uncached_actual,
                        usage.provider_cached_tokens,
                        usage.actual_output_tokens,
                    );
                    let baseline =
                        p.cost_usd(usage.baseline_input_tokens(), 0, usage.actual_output_tokens);
                    (
                        Some(baseline),
                        Some(actual),
                        Some((baseline - actual).max(0.0)),
                        Some(p.is_estimate),
                    )
                }
                None => (None, None, None, None),
            };

        Self {
            cache_hit_rate_percent: usage.cache_hit_rate_percent(),
            input_reduction_percent: usage.input_reduction_percent(),
            usage,
            baseline_cost_usd,
            actual_cost_usd,
            estimated_savings_usd,
            pricing_is_estimate,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computes_savings_honestly_and_omits_cost_when_unpriced() {
        let usage = UsageSummary {
            actual_input_tokens: 1000,
            actual_output_tokens: 500,
            provider_cached_tokens: 200,
            avoided_input_tokens: 1000,
            exact_hits: 5,
            misses: 5,
            bypasses: 1,
        };

        let unpriced = SavingsReport::from_usage(usage, None);
        assert!((unpriced.cache_hit_rate_percent - 50.0).abs() < 0.01);
        assert!((unpriced.input_reduction_percent - 50.0).abs() < 0.01);
        assert!(unpriced.estimated_savings_usd.is_none());

        let pricing = ModelPricing {
            input_per_million_usd: 2.0,
            output_per_million_usd: 10.0,
            cached_input_per_million_usd: Some(1.0),
            is_estimate: true,
        };
        let priced = SavingsReport::from_usage(usage, Some(&pricing));
        assert!(priced.baseline_cost_usd.unwrap() > priced.actual_cost_usd.unwrap());
        assert_eq!(priced.pricing_is_estimate, Some(true));
        // Baseline: (2000*2 + 500*10)/1e6 = 0.009
        // Actual: (800*2 + 200*1 + 500*10)/1e6 = 0.0068
        assert!((priced.estimated_savings_usd.unwrap() - 0.0022).abs() < 1e-9);
    }
}
