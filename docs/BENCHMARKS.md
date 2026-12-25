# LATO M1 Benchmarks (Apple Silicon)

Measured on:
- Hardware: MacBook Air, Apple M4 (`arm64`), 16 GB RAM
- OS: macOS 27.3 (`26C62`)
- Toolchain: `rustc 1.97.1` / `cargo 1.97.1` (`stable-aarch64-apple-darwin`)

## Criterion Exact Cache Benchmarks (`cargo bench -p lato-cache --offline`)

500 seeded entries in SQLite WAL mode with zstd-compressed, BLAKE3 + SHA-256 verified blobs:

| Benchmark | Lower | Mean / Point | Upper | Notes |
|---|---:|---:|---:|---|
| `exact_cache_hit_zstd_verified` | 68.46 µs | **68.72 µs** | 69.06 µs | Index lookup + disk read + zstd decompress + BLAKE3/SHA-256 verify + hit update + event insert |
| `exact_cache_miss` | 31.33 µs | **31.43 µs** | 31.55 µs | Index lookup miss + event insert |
| `exact_cache_put_dedup_blob` | 140.66 µs | **142.90 µs** | 145.99 µs | BLAKE3 + SHA-256 + zstd compress + dedup check + SQLite IMMEDIATE tx + eviction check |

## End-to-End Release CLI (`lato demo --json`)

| Metric | Measured | Target |
|---|---:|---:|
| Exact cache hit latency (`LatoEngine`) | **155 µs** (0.155 ms) | < 20 ms |
| After-restart cache hit latency | **300 µs** (0.300 ms) | < 20 ms |
| Total demo elapsed (2 opens, 5 requests, verify) | **32.07 ms** | < 2 s startup |
| Peak memory footprint (`/usr/bin/time -l`) | **5.33 MB** (5,325,232 bytes) | 30–60 MB idle |
| Max RSS (`/usr/bin/time -l`) | **10.83 MB** (10,829,824 bytes) | — |
| ARM64 release binary size (`lato`) | **5.5 MB** | — |

## M4 Exact Cosine Vector Search Benchmarks (`cargo bench -p lato-embeddings --offline`)

384-dimensional L2-normalized unit vectors on Apple M4 (no approximation error, no HNSW overhead):

| Benchmark | Lower | Mean / Point | Upper |
|---|---:|---:|---:|
| `exact_cosine_top1_384d/1000` | 127.54 µs | **129.05 µs** | 130.91 µs |
| `exact_cosine_top1_384d/10000` | 1.3126 ms | **1.3161 ms** | 1.3197 ms |

Decision: keep exact flat cosine search as default for `<= 10,000` vectors (1.32 ms latency with zero recall loss); revisit `hnsw_rs` only if benchmarks exceed latency budget at larger scales.
