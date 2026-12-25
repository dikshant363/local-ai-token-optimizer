//! Core orchestration, configuration, canonical request normalization,
//! fingerprinting, and deterministic caching safety policies for LATO.

pub mod autonomy;
pub mod config;
pub mod engine;
pub mod pipeline;
pub mod policies;
pub mod request;

pub use autonomy::{
    AutonomousOptimizer, CacheHotspot, MetricsSnapshot, OptimizationProposal, RegressionCheck,
    TunableParameters, TuningRecord, analyze_hotspots, analyze_performance, detect_regression,
};

pub use config::{
    CacheConfig, LatoConfig, PolicyConfig, ServiceConfig, StorageConfig, default_config_path,
    default_data_dir, default_socket_path,
};
pub use engine::{
    EngineError, EngineOutcome, EngineResponse, EngineResult, LatoEngine, ProviderCaller,
    ProviderFuture, ProviderResponse,
};
pub use pipeline::RequestFingerprint;
pub use policies::{BypassReason, CacheEligibility, PolicyEngine};
pub use request::{
    MessageRole, NormalizedMessage, NormalizedRequest, RequestSafetyFlags, SamplingParams,
    StructuredOutputSpec, ToolDefinition,
};

/// Canonicalization schema version embedded in every cache key.
pub const CANONICAL_SCHEMA_VERSION: u32 = 1;
