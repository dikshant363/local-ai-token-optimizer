# Contributing to LATO

LATO is built strictly in Rust (backend/core engine) and Swift 6 / SwiftUI (native macOS app in M7).

## Prohibited Runtime/UI Stack

Do not introduce Python, Node.js, TypeScript, React, Tailwind, Tauri, Electron, or mandatory cloud databases.

## Verification Before Submitting Changes

```bash
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

## Milestone Workflow

Work sequentially by milestone (`M1` through `M10`). Never mark placeholder modules as implemented or fabricate benchmarks/analytics.
