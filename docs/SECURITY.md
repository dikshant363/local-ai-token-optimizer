# LATO Security Model (M1)

## Implemented Protections

1. **No Default Telemetry**: `policy.telemetry_enabled = false` by default; zero outbound network calls in M1.
2. **Owner-Only Permissions**: Directories created with mode `0700`; config, SQLite DB/WAL/SHM, and blob files enforced at mode `0600` on Unix.
3. **Secret Detection & Redaction (`lato-security`)**: Linear-time regex scanning detects OpenAI, Anthropic, Google AI, GitHub, AWS, and Slack tokens, PEM private key blocks, HTTP Bearer tokens, URL embedded credentials, and generic secret assignments. Findings record categories and counts only — matched plaintext is never retained or logged.
4. **Deterministic Bypass Policy (`lato-core`)**: Requests bypass caching and persistence by default when flagged as explicit bypass, financial/payment transaction, personal/confidential, tool execution (including `role: "tool"` and responses with `tool_calls`), live information, external-state-dependent, untracked context, or containing detected secrets.
5. **Cryptographic Namespace Separation**: Cache lookups require matching both `cache_key` (BLAKE3) and `namespace_key` (BLAKE3 of schema version, namespace, provider, model, and extra config), plus SHA-256 request verification.
6. **Path Traversal Prevention**: Blob store rejects any hash that is not exactly 64 ASCII hex characters.
7. **Atomic Persistence & Recovery**: Blob writes use sibling temp file + `sync_all()` + `rename()`; SQLite uses WAL mode with `IMMEDIATE` transactions and `PRAGMA integrity_check`.
8. **Rust Safety**: Workspace lints enforce `unsafe_code = "forbid"`.

## Deferred Security Work

- macOS Keychain credential storage (`lato-security::credentials`) — M2/M7.
- Unix Domain Socket peer credential verification — M2.
- Code signing, hardened runtime, and notarized DMG — M9.
- Automated `cargo-audit` / `cargo-deny` CI enforcement — M9 (when tools are installed).
