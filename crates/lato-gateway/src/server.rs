//! Localhost-only Axum server binding and graceful shutdown.

use crate::routes::{GatewayState, build_router};
use crate::{GatewayError, GatewayResult};
use std::net::SocketAddr;
use tokio::net::TcpListener;
use tokio::sync::watch;

/// Configuration for the HTTP gateway listener.
#[derive(Debug, Clone)]
pub struct GatewayConfig {
    /// Socket address to bind (defaults to `127.0.0.1:4747`).
    pub bind_addr: SocketAddr,
    /// Must remain `false` by default — refuses non-loopback binds unless explicitly opted in.
    pub allow_remote: bool,
}

impl Default for GatewayConfig {
    fn default() -> Self {
        Self {
            bind_addr: SocketAddr::from(([127, 0, 0, 1], 4747)),
            allow_remote: false,
        }
    }
}

/// Bound localhost HTTP gateway server.
#[derive(Debug)]
pub struct GatewayServer {
    listener: TcpListener,
    local_addr: SocketAddr,
}

impl GatewayServer {
    /// Bind the gateway listener, rejecting non-loopback addresses unless `allow_remote == true`.
    pub async fn bind(config: GatewayConfig) -> GatewayResult<Self> {
        if !config.allow_remote && !config.bind_addr.ip().is_loopback() {
            return Err(GatewayError::NonLoopbackBindRefused(
                config.bind_addr.to_string(),
            ));
        }
        let listener = TcpListener::bind(config.bind_addr).await?;
        let local_addr = listener.local_addr()?;
        Ok(Self {
            listener,
            local_addr,
        })
    }

    /// Return the actual bound socket address (useful when binding port `0` in tests).
    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    /// Serve HTTP requests until `shutdown_rx` becomes `true`.
    pub async fn serve(
        self,
        state: GatewayState,
        mut shutdown_rx: watch::Receiver<bool>,
    ) -> GatewayResult<()> {
        let app = build_router(state);
        axum::serve(self.listener, app)
            .with_graceful_shutdown(async move {
                let _ = shutdown_rx.wait_for(|stop| *stop).await;
            })
            .await?;
        Ok(())
    }
}
