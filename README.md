# LATO — Local AI Token Optimizer

A local-first native macOS (SwiftUI) and Rust AI token optimization engine with persistent exact/semantic caching, multi-provider routing (OpenAI, Anthropic, Gemini), incremental Git context indexing, prompt optimization, and an MCP server. Zero cloud database, zero default telemetry, macOS Keychain credentials, and Unix Domain Socket IPC — download the Apple Silicon app from [Releases](https://github.com/dikshant363/local-ai-token-optimizer/releases/tag/v0.1.0).

## Current Status: Milestones M1–M10 Complete

| Crate | Purpose | Status |
|---|---|---|
| `lato-security` | Linear-time secret detection, log redaction, owner-only Unix permissions (`0700`/`0600`) | Implemented (M1, audited) |
| `lato-storage` | Bundled SQLite (WAL, Refinery migrations v1–v3), content-addressed zstd blob store, bounded decompression, atomic writes, GC | Implemented (M1, audited) |
| `lato-cache` | Exact cache (BLAKE3 + SHA-256, TTL, LRU quota, single-flight dedup) + opt-in safety-gated semantic cache (7-day TTL, model-version isolation) | Implemented (M1, M4) |
| `lato-core` | TOML config, canonical normalization, fingerprinting, deterministic policy engine, `LatoEngine`, reversible autonomous optimizer (`autonomy`) | Implemented (M1, M2, M10) |
| `lato-ipc` | Versioned length-prefixed Unix Domain Socket protocol (`v1`), `peer_cred()` UID auth, bounded concurrency | Implemented (M2) |
| `lato-service` | Tokio background daemon, startup crash recovery, WAL checkpoints, PID/socket guards, scheduled cleanup | Implemented (M2) |
| `lato-providers` | OpenAI, Anthropic, Gemini (`x-goog-api-key` header only), OpenAI-compatible adapters, streaming, retries, secret-redacted errors | Implemented (M3) |
| `lato-gateway` | Loopback-only Axum HTTP gateway (`/v1/chat/completions`, SSE passthrough, optional constant-time auth) | Implemented (M3) |
| `lato-analytics` | Separated actual vs avoided token counters, transparent editable pricing table | Implemented (M3) |
| `lato-embeddings` | Model-version tracking, Metal/CPU fallback selection, exact cosine/top-k search, lazy load/unload (Candle weights pending local model validation) | Foundation Complete (M4) |
| `lato-context` | Safe Git discovery/diff, `.gitignore` scanner, secret exclusion, chunker, symbol extraction, incremental SQLite index (0 unchanged re-indexed), snapshots | Implemented (M5) |
| `lato-optimizer` | Honest token estimator (`is_estimate=true`), deduplication, incremental delta, code-fence-safe compression, auditable reports | Implemented (M6) |
| `lato-mcp` | Stdio JSON-RPC 2.0 MCP server (`2024-11-05`) with 8 explicit tools | Implemented (M8) |
| `lato-integrations` | Claude Code, Gemini CLI, Antigravity MCP config generators + GitHub diff helper | Implemented (M8) |
| `lato-cli` | `lato` CLI (`init`, `status`, `config`, `fingerprint`, `cache`, `service`, `mcp`, `integrations`, `demo`) | Implemented (M1–M8) |
| `macos/` | Swift 6 + SwiftUI app (`LATO.xcodeproj` via XcodeGen, 11 screens, menu bar, macOS Keychain, Unix socket IPC, Swift Testing tests) | Built & tested on GitHub Actions (`macos-15`, Xcode 16.4); downloadable at [v0.1.0 Release](https://github.com/dikshant363/local-ai-token-optimizer/releases/tag/v0.1.0) |

## Quick Start

```bash
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo build --release --target aarch64-apple-darwin -p lato-cli -p lato-service

# Run demo or start daemon
./target/aarch64-apple-darwin/release/lato demo
./target/aarch64-apple-darwin/release/lato-service
./target/aarch64-apple-darwin/release/lato service status

# Generate MCP config for Claude Code / Gemini CLI / Antigravity
./target/aarch64-apple-darwin/release/lato integrations claude-code
./target/aarch64-apple-darwin/release/lato integrations gemini-cli
./target/aarch64-apple-darwin/release/lato integrations antigravity

# Package release tarball + SHA-256 checksum
./scripts/build-release.sh
```

## Documentation

- [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md)
- [docs/IPC_PROTOCOL.md](docs/IPC_PROTOCOL.md)
- [docs/PROVIDERS.md](docs/PROVIDERS.md)
- [docs/SECURITY.md](docs/SECURITY.md)
- [docs/BENCHMARKS.md](docs/BENCHMARKS.md)
- [docs/ROADMAP.md](docs/ROADMAP.md)

## License

MIT — see [LICENSE](LICENSE).
