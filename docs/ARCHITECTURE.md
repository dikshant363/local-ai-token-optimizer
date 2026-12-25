# LATO Architecture

## Overview

LATO (Local AI Token Optimizer) is a two-application native macOS + Rust system:

1. **LATO Core (Rust)**: Independent optimization engine and background service.
2. **LATO Desktop (Swift 6 + SwiftUI, M7)**: Native macOS UI communicating over Unix Domain Sockets.

## Milestone 1 Crate Graph

```text
lato-cli
  └── lato-core
        ├── lato-cache
        │     └── lato-storage
        │           └── lato-security
        ├── lato-storage
        └── lato-security
```

## Storage Architecture

- **Index & Metadata**: Embedded SQLite (`rusqlite` with `bundled` SQLite), WAL mode, `foreign_keys = ON`, `busy_timeout = 5000ms`, embedded Refinery migrations (`resources/migrations/V1__initial_schema.sql`).
- **Response Blobs**: Content-addressed filesystem store sharded by 2-level BLAKE3 prefix (`blobs/ab/cd/<blake3>.<zst|bin>`). Written atomically via sibling temp file + `sync_all()` + `rename()` with `0600` file permissions and `0700` directory permissions.
- **Integrity**: Every cached entry stores both BLAKE3 and SHA-256 digests of the canonical request and uncompressed response payload. Reads verify both digests and automatically remove corrupted entries.

## Exact Cache Request Pipeline

```text
NormalizedRequest
  → canonical JSON normalization (sorted object keys, -0.0 → 0.0, trimmed IDs)
  → BLAKE3 + SHA-256 fingerprinting + namespace_key isolation
  → deterministic PolicyEngine safety evaluation (bypass unsafe/secret/explicit)
  → ExactCache lookup (SQLite index + TTL check + verified blob read)
  → InFlightDeduplicator (race-free tokio::sync::watch single-flight coalescing)
  → ProviderCaller execution (only on leader miss)
  → response safety evaluation
  → atomic blob write + SQLite transaction + LRU quota enforcement
```

## Reserved Crates (Not Implemented in M1)

| Crate | Target Milestone | Status |
|---|---|---|
| `lato-ipc` | M2 | `NOT_IMPLEMENTED` |
| `lato-service` | M2 | `NOT_IMPLEMENTED` |
| `lato-providers` | M3 | `NOT_IMPLEMENTED` |
| `lato-gateway` | M3 | `NOT_IMPLEMENTED` |
| `lato-analytics` | M3 / M7 | `NOT_IMPLEMENTED` (basic counters in `lato-cache`) |
| `lato-embeddings` | M4 | `NOT_IMPLEMENTED` |
| `lato-context` | M5 | `NOT_IMPLEMENTED` |
| `lato-optimizer` | M6 | `NOT_IMPLEMENTED` |
| `lato-mcp` | M8 | `NOT_IMPLEMENTED` |
| `lato-integrations` | M8 | `NOT_IMPLEMENTED` |
