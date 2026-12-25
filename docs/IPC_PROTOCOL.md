# LATO IPC Protocol (Version 1)

## Transport & Security

- **Transport**: Unix Domain Sockets only (no TCP listener in M2).
- **Default Socket Path (macOS)**: `~/Library/Application Support/LATO/run/lato.sock` (validated `<= 103` bytes on macOS).
- **Permissions**: Socket directory `0700`, socket file `0600`, PID file `0600`.
- **Peer Authentication**: Every connection verifies `UnixStream::peer_cred().uid() == owner_uid` before reading any bytes.
- **Concurrency & Timeouts**: Bounded `Semaphore` (`max_concurrent_clients`, default `32`) and per-request read/write timeout (`request_timeout_secs`, default `30`).
- **Stale Socket Recovery**: Before binding, `lato-service` rejects non-socket files (`NotASocket`), probes live sockets with `Ping` (`AlreadyRunning`), and only removes dead Unix socket files.

## Framing

Each message on the stream uses length-prefixed JSON framing:

```text
+-----------------------+-----------------------------------+
| length (u32 BE)       | UTF-8 JSON envelope payload       |
| allowed: 1..=16 MiB   |                                   |
+-----------------------+-----------------------------------+
```

Frames with length `0` or `> 16 MiB` are rejected **before** buffer allocation.

## Envelopes

### Request (`IpcRequestEnvelope`)

```json
{
  "version": 1,
  "request_id": 42,
  "command": { "type": "ping" }
}
```

### Response (`IpcResponseEnvelope`)

```json
{
  "version": 1,
  "request_id": 42,
  "result": {
    "Ok": {
      "type": "pong",
      "pid": 12345,
      "protocol_version": 1,
      "uptime_secs": 8
    }
  }
}
```

### Error Codes (`IpcErrorCode`)

- `incompatible_version` — client/server protocol version mismatch
- `policy_bypassed` — safety policy refused request/response (never logs secret plaintext)
- `invalid_request` — request validation or normalization failure
- `not_found` — entry not found
- `corrupted` — stored entry failed integrity verification and was removed
- `internal_error` — storage or daemon failure

## Commands (M2)

`ping`, `health`, `status`, `fingerprint`, `cache_stats`, `cache_list`, `cache_inspect`, `cache_get`, `cache_put`, `cache_invalidate`, `cache_purge`, `cache_evict`, `cache_gc`, `cache_verify`, `shutdown`.

## Compatibility Note

The protocol version is strictly checked on both sides so future SwiftUI (M7) and CLI clients fail cleanly on version mismatch rather than silently misinterpreting fields.
