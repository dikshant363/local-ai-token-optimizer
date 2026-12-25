# LATO Providers (`lato-providers`)

## Implemented Adapters (M3)

| Adapter | Endpoint | Auth Mechanism | Prompt Caching | Streaming | Tool Detection |
|---|---|---|---|---|---|
| `OpenAiProvider` | `/v1/chat/completions` | `Authorization: Bearer <key>` | `prompt_tokens_details.cached_tokens` | SSE | `tool_calls` / `finish_reason` |
| `OpenAiCompatibleProvider` | Configurable `/v1/chat/completions` | Optional Bearer token | Disabled by default | SSE | `tool_calls` / `finish_reason` |
| `AnthropicProvider` | `/v1/messages` | `x-api-key` + `anthropic-version: 2023-06-01` | `cache_control: ephemeral` (opt-in via `extra_config.anthropic_cache_system = true`) & `cache_read_input_tokens` | SSE | `tool_use` blocks / `stop_reason` |
| `GeminiProvider` | `/v1beta/models/{model}:generateContent` | `x-goog-api-key` header (never query string) | `cachedContentTokenCount` | SSE (`?alt=sse`) | `functionCall` parts |

## Security Guarantees

- `ApiKey` redacts `Debug` output to `ApiKey([REDACTED])` and supports fixed-size BLAKE3 constant-time comparison (`matches_constant_time`).
- All upstream error bodies and network error strings pass through `lato_security::redact_secrets()`.
- Uses `rustls-tls` (no OpenSSL dependency).
- Retry policy retries only transient statuses (`429`, `502`, `503`, `504`) and honors `Retry-After`. Auth errors (`401`/`403`) and client errors (`400`/`404`) are never retried.
