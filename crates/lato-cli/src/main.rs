//! LATO command-line interface (`lato`) — Milestone 1.

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use lato_cache::{CacheLookup, CacheTokenUsage, CacheWriteRequest, InvalidationFilter, ListFilter};
use lato_core::pipeline::fingerprint_request;
use lato_core::{
    BypassReason, CacheEligibility, EngineOutcome, LatoConfig, LatoEngine, NormalizedRequest,
    ProviderCaller, ProviderFuture, ProviderResponse, default_config_path,
};
use lato_ipc::{IpcClient, IpcCommand, IpcResponseBody};
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

#[derive(Debug, Parser)]
#[command(
    name = "lato",
    version,
    about = "LATO — Local AI Token Optimizer (M2: Exact Cache + IPC Service)"
)]
struct Cli {
    /// Override config file path.
    #[arg(long, global = true)]
    config: Option<PathBuf>,

    /// Override data directory (contains lato.db and blobs/).
    #[arg(long, global = true)]
    data_dir: Option<PathBuf>,

    /// Output JSON where supported.
    #[arg(long, global = true)]
    json: bool,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Initialize LATO configuration, SQLite database, migrations, and blob storage.
    Init,
    /// Show database, storage, integrity, and cache status.
    Status,
    /// Inspect or validate configuration.
    Config {
        #[command(subcommand)]
        action: ConfigAction,
    },
    /// Compute canonical JSON, BLAKE3, and SHA-256 fingerprint for a request JSON file or stdin.
    Fingerprint {
        /// Path to NormalizedRequest JSON file (omit or pass '-' to read stdin).
        #[arg(value_name = "FILE")]
        file: Option<PathBuf>,
    },
    /// Manage the persistent exact cache.
    Cache {
        #[command(subcommand)]
        action: CacheAction,
    },
    /// Interact with the local `lato-service` background daemon over Unix Domain Socket IPC.
    Service {
        /// Override Unix Domain Socket path.
        #[arg(long)]
        socket: Option<PathBuf>,
        #[command(subcommand)]
        action: ServiceAction,
    },
    /// Run the explicit stdio JSON-RPC 2.0 MCP server (`2024-11-05`).
    Mcp {
        #[command(subcommand)]
        action: McpAction,
    },
    /// Generate explicit MCP integration JSON snippets for supported coding agents.
    Integrations {
        #[command(subcommand)]
        agent: IntegrationAgent,
    },
    /// Run an explicit local [MOCK PROVIDER] verification flow inside a temporary directory.
    Demo,
}

#[derive(Debug, Subcommand)]
enum McpAction {
    /// Serve newline-delimited JSON-RPC 2.0 MCP tools on stdin/stdout.
    Serve,
    /// List advertised MCP tools.
    Tools,
}

#[derive(Debug, Subcommand)]
enum IntegrationAgent {
    /// Generate `.mcp.json` / `~/.claude.json` snippet for Claude Code.
    ClaudeCode,
    /// Generate `~/.gemini/settings.json` snippet for Gemini CLI.
    GeminiCli,
    /// Generate Antigravity MCP config snippet.
    Antigravity,
}

#[derive(Debug, Subcommand)]
enum ServiceAction {
    /// Print the configured Unix Domain Socket path.
    SocketPath,
    /// Send a lightweight liveness ping to `lato-service`.
    Ping,
    /// Query SQLite integrity and active connection health from `lato-service`.
    Health,
    /// Query full status and exact cache metrics from `lato-service`.
    Status,
    /// Request graceful shutdown of `lato-service`.
    Stop,
}

#[derive(Debug, Subcommand)]
enum ConfigAction {
    /// Print resolved config path.
    Path,
    /// Show active configuration.
    Show,
    /// Validate active configuration.
    Validate,
}

#[derive(Debug, Subcommand)]
enum CacheAction {
    /// Show honest exact cache statistics.
    Stats,
    /// List cached entries (metadata only).
    List {
        #[arg(long)]
        namespace: Option<String>,
        #[arg(long)]
        provider: Option<String>,
        #[arg(long)]
        model: Option<String>,
        #[arg(long, default_value_t = 25)]
        limit: usize,
    },
    /// Inspect metadata for a specific cache key.
    Inspect { key: String },
    /// Look up a cached payload using a NormalizedRequest JSON file or stdin.
    Get {
        #[arg(value_name = "REQUEST_JSON")]
        file: Option<PathBuf>,
    },
    /// Store a response payload for a NormalizedRequest JSON file.
    Put {
        #[arg(long)]
        request: PathBuf,
        #[arg(long)]
        response: PathBuf,
        #[arg(long)]
        input_tokens: Option<u64>,
        #[arg(long)]
        output_tokens: Option<u64>,
        #[arg(long)]
        tag: Vec<String>,
    },
    /// Invalidate matching cache entries.
    Invalidate {
        #[arg(long, conflicts_with_all = ["namespace", "provider", "tag", "expired"])]
        key: Option<String>,
        #[arg(long, conflicts_with_all = ["key", "provider", "tag", "expired"])]
        namespace: Option<String>,
        #[arg(long, conflicts_with_all = ["key", "namespace", "tag", "expired"])]
        provider: Option<String>,
        #[arg(long, requires = "provider")]
        model: Option<String>,
        #[arg(long, conflicts_with_all = ["key", "namespace", "provider", "expired"])]
        tag: Option<String>,
        #[arg(long)]
        expired: bool,
    },
    /// Purge ALL entries from the exact cache.
    Purge {
        /// Required confirmation flag for full purge.
        #[arg(long)]
        yes: bool,
    },
    /// Evict expired entries and enforce configured LRU disk quota.
    Evict,
    /// Garbage-collect unreferenced blobs and stale temp files.
    Gc,
    /// Verify SQLite integrity and blob cryptographic digests.
    Verify,
}

#[derive(Clone, Default)]
struct DemoMockProvider {
    calls: Arc<AtomicUsize>,
}

impl ProviderCaller for DemoMockProvider {
    fn call<'a>(&'a self, request: &'a NormalizedRequest) -> ProviderFuture<'a> {
        let calls = self.calls.clone();
        Box::pin(async move {
            let n = calls.fetch_add(1, Ordering::SeqCst) + 1;
            let payload = serde_json::json!({
                "source": "MOCK_PROVIDER",
                "call_number": n,
                "model": request.model,
                "answer": "SQLite WAL mode allows concurrent readers alongside a single writer."
            })
            .to_string()
            .into_bytes();
            Ok(ProviderResponse {
                payload,
                usage: CacheTokenUsage {
                    input_tokens: Some(64),
                    output_tokens: Some(18),
                    provider_cached_tokens: None,
                },
                has_tool_calls: false,
            })
        })
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn")),
        )
        .without_time()
        .init();

    let cli = Cli::parse();
    let cfg_path = cli.config.unwrap_or_else(default_config_path);
    let mut cfg = LatoConfig::load_or_default(&cfg_path)
        .with_context(|| format!("failed to load config from {}", cfg_path.display()))?;
    if let Some(dir) = cli.data_dir {
        cfg = cfg.with_data_dir(dir);
    }

    match cli.command {
        Commands::Init => cmd_init(&cfg, &cfg_path, cli.json)?,
        Commands::Status => cmd_status(&cfg, &cfg_path, cli.json)?,
        Commands::Config { action } => cmd_config(&cfg, &cfg_path, action, cli.json)?,
        Commands::Fingerprint { file } => cmd_fingerprint(file.as_deref(), cli.json)?,
        Commands::Cache { action } => cmd_cache(&cfg, action, cli.json)?,
        Commands::Service { socket, action } => {
            cmd_service(&cfg, socket.as_deref(), action, cli.json).await?
        }
        Commands::Mcp { action } => match action {
            McpAction::Serve => {
                let engine = LatoEngine::open(cfg.clone())?;
                let server = lato_mcp::McpServer::new(engine);
                let stdin = io::stdin();
                let stdout = io::stdout();
                server.serve_stdio(stdin.lock(), stdout.lock())?;
            }
            McpAction::Tools => {
                println!("{}", serde_json::to_string_pretty(&lato_mcp::list_tools())?);
            }
        },
        Commands::Integrations { agent } => {
            let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("lato"));
            let snippet = match agent {
                IntegrationAgent::ClaudeCode => {
                    lato_integrations::claude_code::claude_code_mcp_snippet(&exe)
                }
                IntegrationAgent::GeminiCli => {
                    lato_integrations::gemini_cli::gemini_cli_mcp_snippet(&exe)
                }
                IntegrationAgent::Antigravity => {
                    lato_integrations::antigravity::antigravity_mcp_snippet(&exe)
                }
            };
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&snippet)?);
            } else {
                println!(
                    "# {} ({}) — add to {}",
                    snippet.agent, snippet.mechanism, snippet.config_path_hint
                );
                println!("{}", snippet.json_snippet);
            }
        }
        Commands::Demo => cmd_demo(cli.json).await?,
    }

    Ok(())
}

fn cmd_init(cfg: &LatoConfig, cfg_path: &Path, json: bool) -> Result<()> {
    if !cfg_path.exists() {
        cfg.save(cfg_path)?;
    }
    let engine = LatoEngine::open(cfg.clone())?;
    let report = engine.cache().database().integrity_check()?;
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "status": "initialized",
                "config_path": cfg_path,
                "data_dir": cfg.storage.data_dir,
                "db_path": cfg.db_path(),
                "blobs_dir": cfg.blobs_dir(),
                "schema_version": report.schema_version,
                "integrity_ok": report.ok,
            }))?
        );
    } else {
        println!("LATO initialized.");
        println!("  config : {}", cfg_path.display());
        println!("  db     : {}", cfg.db_path().display());
        println!("  blobs  : {}", cfg.blobs_dir().display());
        println!("  schema : v{}", report.schema_version);
        println!("  check  : {}", if report.ok { "ok" } else { "FAILED" });
    }
    Ok(())
}

fn cmd_status(cfg: &LatoConfig, cfg_path: &Path, json: bool) -> Result<()> {
    let engine = LatoEngine::open(cfg.clone())?;
    let db_report = engine.cache().database().integrity_check()?;
    let stats = engine.cache().stats()?;
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "milestone": "M1",
                "config_path": cfg_path,
                "data_dir": cfg.storage.data_dir,
                "telemetry_enabled": cfg.policy.telemetry_enabled,
                "compression_enabled": cfg.storage.compression_enabled,
                "max_cache_bytes": cfg.cache.max_cache_bytes,
                "database": db_report,
                "cache_stats": stats,
            }))?
        );
    } else {
        println!("LATO Status (Milestone 1 — Exact Cache)");
        println!("  data_dir   : {}", cfg.storage.data_dir.display());
        println!(
            "  db         : {} (v{}, integrity={})",
            cfg.db_path().display(),
            db_report.schema_version,
            if db_report.ok { "ok" } else { "FAILED" }
        );
        println!(
            "  entries    : {} ({} blobs, {} bytes on disk)",
            stats.entry_count, stats.blob_count, stats.disk_blob_bytes
        );
        println!(
            "  hits/miss  : {} / {} ({:.1}% hit rate)",
            stats.hits, stats.misses, stats.hit_rate_percent
        );
        println!("  bypasses   : {}", stats.bypasses);
        println!(
            "  tokens     : {} actual in, {} avoided in (provider-reported only)",
            stats.actual_input_tokens, stats.avoided_input_tokens
        );
        println!(
            "  telemetry  : {}",
            if cfg.policy.telemetry_enabled {
                "enabled"
            } else {
                "disabled"
            }
        );
    }
    Ok(())
}

fn cmd_config(cfg: &LatoConfig, cfg_path: &Path, action: ConfigAction, json: bool) -> Result<()> {
    match action {
        ConfigAction::Path => println!("{}", cfg_path.display()),
        ConfigAction::Validate => {
            cfg.validate()?;
            if json {
                println!(r#"{{"valid":true}}"#);
            } else {
                println!("Config is valid.");
            }
        }
        ConfigAction::Show => {
            let _ = json;
            println!("{}", serde_json::to_string_pretty(cfg)?);
        }
    }
    Ok(())
}

fn cmd_fingerprint(file: Option<&Path>, json: bool) -> Result<()> {
    let req = read_request_json(file)?;
    let fp = fingerprint_request(&req)?;
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "blake3": fp.cache_key.blake3_hex,
                "sha256": fp.cache_key.sha256_hex,
                "namespace_key": fp.cache_key.namespace_key,
                "provider": fp.cache_key.provider,
                "model": fp.cache_key.model,
                "namespace": fp.cache_key.namespace,
                "schema_version": fp.cache_key.schema_version,
                "canonical_json": fp.canonical_json,
            }))?
        );
    } else {
        println!("blake3        : {}", fp.cache_key.blake3_hex);
        println!("sha256        : {}", fp.cache_key.sha256_hex);
        println!("namespace_key : {}", fp.cache_key.namespace_key);
        println!("provider      : {}", fp.cache_key.provider);
        println!("model         : {}", fp.cache_key.model);
        println!("namespace     : {}", fp.cache_key.namespace);
    }
    Ok(())
}

fn cmd_cache(cfg: &LatoConfig, action: CacheAction, json: bool) -> Result<()> {
    let engine = LatoEngine::open(cfg.clone())?;
    let cache = engine.cache();

    match action {
        CacheAction::Stats => {
            let stats = cache.stats()?;
            println!("{}", serde_json::to_string_pretty(&stats)?);
        }
        CacheAction::List {
            namespace,
            provider,
            model,
            limit,
        } => {
            let entries = cache.list(&ListFilter {
                namespace,
                provider,
                model,
                limit,
            })?;
            if json {
                println!("{}", serde_json::to_string_pretty(&entries)?);
            } else if entries.is_empty() {
                println!("No cache entries found.");
            } else {
                for e in entries {
                    println!(
                        "{}  {}/{}  ns={}  hits={}  bytes={}/{}  in={:?}",
                        &e.cache_key[..12],
                        e.provider,
                        e.model,
                        e.namespace,
                        e.hit_count,
                        e.stored_bytes,
                        e.original_bytes,
                        e.input_tokens
                    );
                }
            }
        }
        CacheAction::Inspect { key } => match cache.inspect(&key)? {
            Some(summary) => println!("{}", serde_json::to_string_pretty(&summary)?),
            None => anyhow::bail!("cache entry not found: {key}"),
        },
        CacheAction::Get { file } => {
            let req = read_request_json(file.as_deref())?;
            if let CacheEligibility::Bypass(reasons) = engine.policy().evaluate_request(&req) {
                let codes: Vec<_> = reasons.iter().map(BypassReason::as_code).collect();
                anyhow::bail!("request bypassed by policy: {}", codes.join(", "));
            }
            let fp = fingerprint_request(&req)?;
            match cache.get(&fp.cache_key)? {
                CacheLookup::Hit(entry) => {
                    let text = String::from_utf8_lossy(&entry.payload);
                    if json {
                        println!(
                            "{}",
                            serde_json::to_string_pretty(&serde_json::json!({
                                "status": "hit",
                                "cache_key": entry.cache_key,
                                "hit_count": entry.hit_count,
                                "usage": entry.usage,
                                "payload": text,
                            }))?
                        );
                    } else {
                        println!("{text}");
                    }
                }
                CacheLookup::Miss => {
                    if json {
                        println!(r#"{{"status":"miss"}}"#);
                    } else {
                        println!("MISS");
                    }
                    std::process::exit(2);
                }
                CacheLookup::Expired => {
                    if json {
                        println!(r#"{{"status":"expired"}}"#);
                    } else {
                        println!("EXPIRED");
                    }
                    std::process::exit(2);
                }
                CacheLookup::Corrupted { reason } => {
                    if json {
                        println!(
                            "{}",
                            serde_json::to_string_pretty(&serde_json::json!({
                                "status": "corrupted",
                                "reason": reason,
                            }))?
                        );
                    } else {
                        eprintln!("CORRUPTED: {reason}");
                    }
                    std::process::exit(3);
                }
            }
        }
        CacheAction::Put {
            request,
            response,
            input_tokens,
            output_tokens,
            tag,
        } => {
            let req = read_request_json(Some(&request))?;
            if let CacheEligibility::Bypass(reasons) = engine.policy().evaluate_request(&req) {
                let codes: Vec<_> = reasons.iter().map(BypassReason::as_code).collect();
                anyhow::bail!("refusing to cache request by policy: {}", codes.join(", "));
            }
            let payload = fs::read(&response)
                .with_context(|| format!("failed to read response file {}", response.display()))?;
            if let CacheEligibility::Bypass(reasons) =
                engine.policy().evaluate_response(&payload, false)
            {
                let codes: Vec<_> = reasons.iter().map(BypassReason::as_code).collect();
                anyhow::bail!("refusing to cache response by policy: {}", codes.join(", "));
            }
            let fp = fingerprint_request(&req)?;
            cache.put(CacheWriteRequest {
                key: fp.cache_key.clone(),
                payload,
                usage: CacheTokenUsage {
                    input_tokens,
                    output_tokens,
                    provider_cached_tokens: None,
                },
                ttl_secs_override: None,
                tags: tag,
            })?;
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "status": "stored",
                        "cache_key": fp.cache_key.blake3_hex,
                    }))?
                );
            } else {
                println!("Stored {}", fp.cache_key.blake3_hex);
            }
        }
        CacheAction::Invalidate {
            key,
            namespace,
            provider,
            model,
            tag,
            expired,
        } => {
            let filter = if let Some(k) = key {
                InvalidationFilter::Key(k)
            } else if let Some(ns) = namespace {
                InvalidationFilter::Namespace(ns)
            } else if let Some(p) = provider {
                if let Some(m) = model {
                    InvalidationFilter::ProviderModel {
                        provider: p,
                        model: m,
                    }
                } else {
                    InvalidationFilter::Provider(p)
                }
            } else if let Some(t) = tag {
                InvalidationFilter::Tag(t)
            } else if expired {
                InvalidationFilter::Expired
            } else {
                anyhow::bail!(
                    "specify one filter: --key, --namespace, --provider [--model], --tag, or --expired"
                );
            };
            let report = cache.invalidate(&filter)?;
            println!("{}", serde_json::to_string_pretty(&report)?);
        }
        CacheAction::Purge { yes } => {
            if !yes {
                anyhow::bail!("full cache purge requires --yes");
            }
            let report = cache.invalidate(&InvalidationFilter::All)?;
            println!("{}", serde_json::to_string_pretty(&report)?);
        }
        CacheAction::Evict => {
            let report = cache.evict_expired_and_quota()?;
            println!("{}", serde_json::to_string_pretty(&report)?);
        }
        CacheAction::Gc => {
            let (files, bytes) = cache.gc()?;
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "files_removed": files,
                    "bytes_reclaimed": bytes,
                }))?
            );
        }
        CacheAction::Verify => {
            let report = cache.verify_consistency()?;
            println!("{}", serde_json::to_string_pretty(&report)?);
            if !report.ok {
                std::process::exit(1);
            }
        }
    }
    Ok(())
}

async fn cmd_demo(json: bool) -> Result<()> {
    let dir = tempfile::tempdir().context("failed to create temp dir for demo")?;
    let cfg = LatoConfig::default().with_data_dir(dir.path().join("lato-demo"));
    let provider = DemoMockProvider::default();

    let mut req = NormalizedRequest::simple("openai", "gpt-4o", "Explain SQLite WAL mode.");
    req.system_instructions = Some("Answer in one sentence.".into());

    let t0 = Instant::now();
    let engine = LatoEngine::open(cfg.clone())?;
    let r1 = engine.execute(&req, &provider).await?;
    let r2 = engine.execute(&req, &provider).await?;
    drop(engine);

    // Restart simulation
    let engine2 = LatoEngine::open(cfg)?;
    let r3 = engine2.execute(&req, &provider).await?;

    // Different model must miss
    let mut diff_model = req.clone();
    diff_model.model = "gpt-4o-mini".into();
    let r_model = engine2.execute(&diff_model, &provider).await?;

    // Unsafe secret request must bypass
    let secret_req = NormalizedRequest::simple(
        "openai",
        "gpt-4o",
        "Use key sk-proj-1234567890abcdefghijklmnop",
    );
    let r_secret = engine2.execute(&secret_req, &provider).await?;

    let stats = engine2.cache().stats()?;
    let verify = engine2.cache().verify_consistency()?;
    let total_ms = t0.elapsed().as_secs_f64() * 1000.0;

    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "note": "Runs against an explicit in-process MOCK PROVIDER in a temporary directory.",
                "first_outcome": r1.outcome,
                "second_outcome": r2.outcome,
                "after_restart_outcome": r3.outcome,
                "different_model_outcome": r_model.outcome,
                "secret_request_outcome": r_secret.outcome,
                "mock_provider_calls": provider.calls.load(Ordering::SeqCst),
                "hit_latency_us": r2.latency_us,
                "restart_hit_latency_us": r3.latency_us,
                "total_ms": total_ms,
                "consistency_ok": verify.ok,
                "stats": stats,
            }))?
        );
    } else {
        println!("[MOCK PROVIDER DEMO — isolated temporary directory]");
        println!(
            "  1. Initial request       : {:?} ({} µs)",
            r1.outcome, r1.latency_us
        );
        println!(
            "  2. Identical repeat      : {:?} ({} µs)",
            r2.outcome, r2.latency_us
        );
        println!(
            "  3. After engine restart  : {:?} ({} µs)",
            r3.outcome, r3.latency_us
        );
        println!(
            "  4. Different model       : {:?} ({} µs)",
            r_model.outcome, r_model.latency_us
        );
        println!(
            "  5. Secret-bearing prompt : {:?}",
            matches!(r_secret.outcome, EngineOutcome::Bypassed { .. })
        );
        println!(
            "  Mock provider calls      : {} (expected 3)",
            provider.calls.load(Ordering::SeqCst)
        );
        println!(
            "  Consistency check        : {}",
            if verify.ok { "PASS" } else { "FAIL" }
        );
        println!("  Total demo elapsed       : {:.2} ms", total_ms);
    }
    Ok(())
}

async fn cmd_service(
    cfg: &LatoConfig,
    socket_override: Option<&Path>,
    action: ServiceAction,
    json: bool,
) -> Result<()> {
    let socket = socket_override.unwrap_or(&cfg.service.socket_path);
    if matches!(action, ServiceAction::SocketPath) {
        if json {
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({ "socket_path": socket }))?
            );
        } else {
            println!("{}", socket.display());
        }
        return Ok(());
    }

    let client = IpcClient::new(
        socket,
        Duration::from_secs(cfg.service.request_timeout_secs),
    );
    match action {
        ServiceAction::SocketPath => unreachable!(),
        ServiceAction::Ping => {
            let pong = client.ping().await?;
            if json {
                println!("{}", serde_json::to_string_pretty(&pong)?);
            } else {
                println!(
                    "PONG pid={} protocol=v{} uptime={}s",
                    pong.pid, pong.protocol_version, pong.uptime_secs
                );
            }
        }
        ServiceAction::Health => match client.request(IpcCommand::Health).await? {
            IpcResponseBody::Health(h) => {
                if json {
                    println!("{}", serde_json::to_string_pretty(&h)?);
                } else {
                    println!(
                        "Service health: {} (pid={}, active={}, db_ok={}, uptime={}s)",
                        if h.healthy { "OK" } else { "UNHEALTHY" },
                        h.pid,
                        h.active_connections,
                        h.database.ok,
                        h.uptime_secs
                    );
                }
                if !h.healthy {
                    std::process::exit(1);
                }
            }
            other => anyhow::bail!("unexpected response from service: {other:?}"),
        },
        ServiceAction::Status => match client.request(IpcCommand::Status).await? {
            IpcResponseBody::Status(st) => {
                if json {
                    println!("{}", serde_json::to_string_pretty(&st)?);
                } else {
                    println!("LATO Service Status ({})", st.milestone);
                    println!("  pid       : {}", st.pid);
                    println!("  uptime    : {}s", st.uptime_secs);
                    println!("  socket    : {}", st.socket_path.display());
                    println!("  data_dir  : {}", st.data_dir.display());
                    println!(
                        "  db        : v{} (integrity={})",
                        st.database.schema_version,
                        if st.database.ok { "ok" } else { "FAILED" }
                    );
                    println!(
                        "  entries   : {} ({} bytes on disk)",
                        st.cache_stats.entry_count, st.cache_stats.disk_blob_bytes
                    );
                    println!(
                        "  hits/miss : {} / {} ({:.1}% hit rate)",
                        st.cache_stats.hits, st.cache_stats.misses, st.cache_stats.hit_rate_percent
                    );
                }
            }
            other => anyhow::bail!("unexpected response from service: {other:?}"),
        },
        ServiceAction::Stop => match client.request(IpcCommand::Shutdown).await? {
            IpcResponseBody::ShuttingDown => {
                if json {
                    println!(r#"{{"status":"shutting_down"}}"#);
                } else {
                    println!("Shutdown signal sent to lato-service.");
                }
            }
            other => anyhow::bail!("unexpected response from service: {other:?}"),
        },
    }
    Ok(())
}

fn read_request_json(file: Option<&Path>) -> Result<NormalizedRequest> {
    let raw = match file {
        Some(p) if p.as_os_str() != "-" => {
            fs::read_to_string(p).with_context(|| format!("failed to read {}", p.display()))?
        }
        _ => {
            let mut buf = String::new();
            io::stdin()
                .read_to_string(&mut buf)
                .context("failed to read request JSON from stdin")?;
            buf
        }
    };
    let req: NormalizedRequest =
        serde_json::from_str(&raw).context("invalid NormalizedRequest JSON")?;
    Ok(req)
}
