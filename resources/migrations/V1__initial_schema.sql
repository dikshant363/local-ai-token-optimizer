-- LATO M1 initial SQLite schema.
-- Applied via refinery embedded migrations.

CREATE TABLE IF NOT EXISTS metadata (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS blobs (
    blob_hash TEXT PRIMARY KEY,
    blob_sha256 TEXT NOT NULL,
    compression TEXT NOT NULL CHECK (compression IN ('none', 'zstd')),
    original_bytes INTEGER NOT NULL CHECK (original_bytes >= 0),
    stored_bytes INTEGER NOT NULL CHECK (stored_bytes >= 0),
    created_at INTEGER NOT NULL,
    ref_count INTEGER NOT NULL DEFAULT 0 CHECK (ref_count >= 0)
);

CREATE TABLE IF NOT EXISTS cache_entries (
    cache_key TEXT PRIMARY KEY,
    sha256_digest TEXT NOT NULL,
    namespace TEXT NOT NULL,
    namespace_key TEXT NOT NULL,
    provider TEXT NOT NULL,
    model TEXT NOT NULL,
    blob_hash TEXT NOT NULL,
    blob_sha256 TEXT NOT NULL,
    compression TEXT NOT NULL CHECK (compression IN ('none', 'zstd')),
    original_bytes INTEGER NOT NULL CHECK (original_bytes >= 0),
    stored_bytes INTEGER NOT NULL CHECK (stored_bytes >= 0),
    input_tokens INTEGER,
    output_tokens INTEGER,
    provider_cached_tokens INTEGER,
    hit_count INTEGER NOT NULL DEFAULT 0 CHECK (hit_count >= 0),
    created_at INTEGER NOT NULL,
    last_accessed_at INTEGER NOT NULL,
    expires_at INTEGER,
    schema_version INTEGER NOT NULL,
    tags_json TEXT NOT NULL DEFAULT '[]',
    FOREIGN KEY (blob_hash) REFERENCES blobs(blob_hash)
);

CREATE INDEX IF NOT EXISTS idx_cache_entries_ns_provider_model
    ON cache_entries (namespace, provider, model);

CREATE INDEX IF NOT EXISTS idx_cache_entries_namespace_key
    ON cache_entries (namespace_key);

CREATE INDEX IF NOT EXISTS idx_cache_entries_lru
    ON cache_entries (last_accessed_at ASC);

CREATE INDEX IF NOT EXISTS idx_cache_entries_expires
    ON cache_entries (expires_at)
    WHERE expires_at IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_cache_entries_blob
    ON cache_entries (blob_hash);

CREATE TABLE IF NOT EXISTS cache_events (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    timestamp INTEGER NOT NULL,
    event_type TEXT NOT NULL CHECK (
        event_type IN ('hit', 'miss', 'bypass', 'store', 'evict', 'invalidate', 'purge', 'corrupt')
    ),
    cache_key TEXT,
    namespace TEXT NOT NULL,
    provider TEXT NOT NULL,
    model TEXT NOT NULL,
    input_tokens INTEGER,
    output_tokens INTEGER,
    provider_cached_tokens INTEGER,
    latency_us INTEGER,
    reason TEXT
);

CREATE INDEX IF NOT EXISTS idx_cache_events_timestamp
    ON cache_events (timestamp DESC);

CREATE INDEX IF NOT EXISTS idx_cache_events_type
    ON cache_events (event_type);

INSERT OR IGNORE INTO metadata (key, value, updated_at)
VALUES ('schema_version', '1', 0);
