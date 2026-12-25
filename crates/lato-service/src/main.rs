//! LATO background service binary (`lato-service`) — Milestone 2.

use anyhow::{Context, Result};
use clap::Parser;
use lato_core::{LatoConfig, default_config_path};
use lato_service::run_service;
use std::path::PathBuf;
use tokio::sync::watch;

#[derive(Debug, Parser)]
#[command(
    name = "lato-service",
    version,
    about = "LATO native background service (Unix Domain Socket IPC)"
)]
struct Args {
    /// Override config file path.
    #[arg(long)]
    config: Option<PathBuf>,

    /// Override data directory (contains lato.db and blobs/).
    #[arg(long)]
    data_dir: Option<PathBuf>,

    /// Override Unix Domain Socket path.
    #[arg(long)]
    socket: Option<PathBuf>,
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let args = Args::parse();
    let cfg_path = args.config.unwrap_or_else(default_config_path);
    let mut cfg = LatoConfig::load_or_default(&cfg_path)
        .with_context(|| format!("failed to load config from {}", cfg_path.display()))?;
    if let Some(dir) = args.data_dir {
        cfg = cfg.with_data_dir(dir);
    }
    if let Some(sock) = args.socket {
        cfg.service.socket_path = sock;
    }

    let (shutdown_tx, shutdown_rx) = watch::channel(false);

    // Handle SIGINT and SIGTERM gracefully.
    let sig_tx = shutdown_tx.clone();
    tokio::spawn(async move {
        #[cfg(unix)]
        {
            use tokio::signal::unix::{SignalKind, signal};
            let mut sigterm = signal(SignalKind::terminate()).expect("SIGTERM handler");
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {
                    tracing::info!("received SIGINT; shutting down");
                }
                _ = sigterm.recv() => {
                    tracing::info!("received SIGTERM; shutting down");
                }
            }
        }
        #[cfg(not(unix))]
        {
            let _ = tokio::signal::ctrl_c().await;
        }
        let _ = sig_tx.send(true);
    });

    run_service(cfg, shutdown_tx, shutdown_rx, None).await
}
