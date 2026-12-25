# LATO — Local AI Token Optimizer

Native macOS + Rust local-first AI token optimization system.

## Current Status: Milestone 1 (M1) — Rust Foundation & Exact Cache

M1 delivers:
- Modular Cargo workspace matching the target architecture.
- `lato-security`: Linear-time secret detection, log redaction, and owner-only Unix filesystem permissions.
- `lato-storage`: Bundled SQLite (WAL mode, embedded Refinery migrations, atomic transactions, integrity checks) and content-addressed filesystem `BlobStore` (BLAKE3, SHA-256 verification, zstd compression, atomic writes, orphan GC).
- `lato-cache`: Persistent exact cache with namespace isolation, TTL expiration, LRU eviction, disk quota enforcement, targeted invalidation, full purge, consistency verification, honest metrics recording, and concurrent in-flight request deduplication.
- `lato-core`: TOML configuration, canonical request normalization, BLAKE3/SHA-256 fingerprinting, deterministic safety/bypass policy engine, and `LatoEngine` cache-aside orchestrator.
- `lato-cli`: Command-line interface (`lato`) for initialization, configuration, fingerprinting, cache operations, integrity verification, and an explicit mock-provider verification flow.

Crates for M2–M10 (`lato-service`, `lato-ipc`, `lato-providers`, `lato-gateway`, `lato-embeddings`, `lato-context`, `lato-optimizer`, `lato-analytics`, `lato-mcp`, `lato-integrations`) are scaffolded as honest placeholders with `STATUS = "NOT_IMPLEMENTED"`.

## Build & Test

```bash
cargo build --workspace
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo bench -p lato-cache
```

## CLI Quick Start

```bash
cargo run -p lato-cli -- init
cargo run -p lato-cli -- status
cargo run -p lato-cli -- demo
```

## Major Dependencies (M1)

| Crate | Purpose |
|---|---|
| `rusqlite` (bundled) | Embedded SQLite without system dependency |
| `refinery` | Embedded, versioned SQLite schema migrations |
| `blake3` | Fast 256-bit content fingerprinting (cache keys & blob IDs) |
| `sha2` / `hex` | SHA-256 digests for cryptographic interoperability & verification |
| `zstd` | Fast compression for stored response blobs |
| `serde` / `serde_json` / `toml` | Canonical request serialization & configuration |
| `regex` | Linear-time secret detection & log redaction |
| `tokio` | Async runtime & concurrency primitives for in-flight deduplication |
| `clap` | Structured CLI parsing |
| `thiserror` / `anyhow` | Structured library & CLI error handling |
| `tracing` / `tracing-subscriber` | Structured diagnostics |
| `chrono` / `dirs` | Timestamps & platform-native macOS storage directories |
| `tempfile` / `criterion` | Test isolation & statistical cache benchmarks (dev only) |

## License

MIT — see [LICENSE](LICENSE).
