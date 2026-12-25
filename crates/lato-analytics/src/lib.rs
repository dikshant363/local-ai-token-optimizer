//! Token usage accounting, transparent model pricing, and honest savings calculations.
//!
//! Strictly distinguishes:
//! 1. Actual input tokens sent to the provider.
//! 2. Actual output tokens generated.
//! 3. Provider-reported cached tokens.
//! 4. Locally avoided upstream input tokens (exact cache hits).
//!
//! Unknown models are never given fabricated prices.

pub mod pricing;
pub mod savings;
pub mod usage;

pub use pricing::{ModelPricing, PricingTable};
pub use savings::SavingsReport;
pub use usage::UsageSummary;
