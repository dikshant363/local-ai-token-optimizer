//! Editable per-token pricing table for cost estimation.
//!
//! All built-in entries are clearly labeled as reference estimates (`is_estimate = true`)
//! and can be overridden or removed by users.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Pricing in USD per 1,000,000 tokens for a specific `(provider, model)`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelPricing {
    /// Cost per 1M uncached input tokens (USD).
    pub input_per_million_usd: f64,
    /// Cost per 1M output tokens (USD).
    pub output_per_million_usd: f64,
    /// Optional cost per 1M provider-cached input tokens (USD).
    pub cached_input_per_million_usd: Option<f64>,
    /// Always `true` for reference defaults; users may mark custom negotiated rates `false`.
    pub is_estimate: bool,
}

impl ModelPricing {
    /// Compute cost in USD for the given token counts.
    pub fn cost_usd(&self, uncached_input: u64, cached_input: u64, output: u64) -> f64 {
        let cached_rate = self
            .cached_input_per_million_usd
            .unwrap_or(self.input_per_million_usd);
        (uncached_input as f64 / 1_000_000.0) * self.input_per_million_usd
            + (cached_input as f64 / 1_000_000.0) * cached_rate
            + (output as f64 / 1_000_000.0) * self.output_per_million_usd
    }
}

/// Lookup table mapping normalized `(provider, model)` keys to [`ModelPricing`].
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PricingTable {
    entries: BTreeMap<String, ModelPricing>,
}

impl PricingTable {
    /// Empty pricing table (no assumed rates).
    pub fn empty() -> Self {
        Self::default()
    }

    /// Insert or override pricing for `(provider, model)`.
    pub fn set(&mut self, provider: &str, model: &str, pricing: ModelPricing) {
        self.entries.insert(table_key(provider, model), pricing);
    }

    /// Look up pricing for `(provider, model)`. Returns `None` if unpriced (never fabricates rates).
    pub fn get(&self, provider: &str, model: &str) -> Option<&ModelPricing> {
        self.entries.get(&table_key(provider, model))
    }

    /// Convenience table containing common local/zero-cost entries clearly labeled as estimates.
    /// Remote cloud rates should be supplied explicitly or kept updated by the user.
    pub fn with_local_defaults() -> Self {
        let mut table = Self::empty();
        for model in ["ollama", "local"] {
            table.set(
                model,
                "*",
                ModelPricing {
                    input_per_million_usd: 0.0,
                    output_per_million_usd: 0.0,
                    cached_input_per_million_usd: Some(0.0),
                    is_estimate: true,
                },
            );
        }
        table
    }
}

fn table_key(provider: &str, model: &str) -> String {
    format!("{}:{}", provider.trim().to_ascii_lowercase(), model.trim())
}
