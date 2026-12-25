//! Localhost-only Axum HTTP gateway for LATO (OpenAI-compatible proxy).
//!
//! Binds strictly to loopback addresses (`127.0.0.1` / `::1`) unless explicitly overridden.
//! Routes non-streaming requests through `LatoEngine` (exact cache + policy + single-flight dedup)
//! and streams SSE responses directly without fake buffering.

pub mod routes;
pub mod server;
pub mod streaming;

pub use routes::{GatewayState, build_router};
pub use server::{GatewayConfig, GatewayServer};

use thiserror::Error;

/// Unified gateway error type.
#[derive(Debug, Error)]
pub enum GatewayError {
    /// Refused to bind to a non-loopback address without explicit opt-in.
    #[error("refusing to bind gateway to non-loopback address {0} without allow_remote=true")]
    NonLoopbackBindRefused(String),

    /// Network bind or serve error.
    #[error("gateway IO error: {0}")]
    Io(#[from] std::io::Error),
}

/// Result alias for gateway operations.
pub type GatewayResult<T> = Result<T, GatewayError>;
