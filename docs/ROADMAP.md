# LATO Roadmap

| Milestone | Scope | Status |
|---|---|---|
| M1 | Rust workspace foundation, config, SQLite, blob storage, normalization, fingerprinting, exact cache, CLI, tests, Criterion benchmarks | **Complete** (audited & verified, 29/29 tests passing) |
| M2 | Tokio background service, Unix Domain Socket IPC, peer auth, lifecycle, crash recovery | **Complete** (verified, 38/38 tests passing) |
| M3 | Multi-provider gateway (OpenAI, Anthropic, Gemini, compatible), streaming, retries, analytics pricing foundation | **Complete** (verified, 43/43 tests passing) |
| M4 | Local embeddings (`lato-embeddings`), model-version tracking, Metal/CPU selection, exact vector search, safe semantic cache (`lato-cache::semantic` + V2 migration) | **Complete** (foundation + vector engine verified, 49/49 tests passing; Candle safetensors weights pending local model validation) |
| M5 | Git integration, incremental repository indexing (`0` unchanged files re-indexed), chunking, symbol/import extraction, snapshots, retrieval (`lato-context` + V3 migration) | **Complete** (verified, 55/55 tests passing) |
| M6 | Honest token estimation, exact duplicate removal, redundant instruction detection, code-fence-safe compression, incremental context delta, prompt comparison, auditable reports (`lato-optimizer`) | **Complete** (verified, 60/60 tests passing) |
| M7 | Native SwiftUI macOS application (`macos/`, `project.yml`, `LATO.xcodeproj`, 11 screens, menu bar, Keychain, Unix socket IPC, Swift 6 tests) | **Authored & core verified** (`xcodegen` installed, `LATO.xcodeproj` generated, `LATOCore` + `LATOTests` compiled clean on Swift 6.4.4 CLT; SwiftUI GUI build awaits full Xcode for `SwiftUIMacros`) |
| M8 | Stdio JSON-RPC 2.0 MCP server (`lato-mcp`, 8 explicit tools), agent config generators (`lato-integrations`: Claude Code, Gemini CLI, Antigravity, GitHub diff helper), CLI `lato mcp` / `lato integrations` | **Complete** (verified, 62/62 Rust tests + 4/4 Swift tests passing) |
| M9 | Release engineering: GitHub Actions CI (`rust-ci.yml`, `macos-ci.yml`, `release.yml`), `deny.toml`, ARM64 release tarball/checksum & DMG packaging scripts, full verification | **Complete** (CI/scripts verified; Developer ID signing/notarization awaits Apple cert + full Xcode) |
| M10 | Autonomous reversible optimization (`lato-core::autonomy`): bounded safe tuning, hotspot analysis, regression detection, automatic rollback, immutable audit log | **Complete** (verified, 64/64 Rust tests + 4/4 Swift tests passing) |
