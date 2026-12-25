# Security Policy

## Local-First Privacy Guarantees (M1)

- No default telemetry or outbound network calls.
- All local cache files and SQLite databases are created with owner-only permissions (`0600` files, `0700` directories on Unix).
- Deterministic secret scanning detects common API keys, bearer tokens, and private key blocks and bypasses caching by default.
- Secrets, authorization headers, and raw prompt contents are redacted from logs and error messages.
- Atomic filesystem writes (temporary file + `sync_all` + rename) and SQLite WAL transactions protect cache durability across crashes.

## Reporting Vulnerabilities

Please report security issues privately through GitHub Security Advisories or directly to the repository maintainer before public disclosure.

## Secure Deletion Note

On APFS (macOS SSDs), unlinking files does not guarantee immediate physical erasure due to wear-leveling and copy-on-write semantics. For sensitive data, rely on FileVault full-disk encryption and LATO's default policy of refusing to persist secrets or confidential requests.
