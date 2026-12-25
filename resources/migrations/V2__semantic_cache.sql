-- LATO M4 semantic cache vector index schema.
-- Applied automatically via refinery after V1__initial_schema.sql.

CREATE TABLE IF NOT EXISTS semantic_entries (
    cache_key TEXT PRIMARY KEY,
    namespace_key TEXT NOT NULL,
    provider TEXT NOT NULL,
    model TEXT NOT NULL,
    embed_model_name TEXT NOT NULL,
    embed_model_version TEXT NOT NULL,
    dimensions INTEGER NOT NULL CHECK (dimensions > 0),
    embedding_blob BLOB NOT NULL,
    prompt_hash TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    expires_at INTEGER,
    FOREIGN KEY (cache_key) REFERENCES cache_entries(cache_key) ON DELETE CASCADE
);

CREATE INDEX IF NOT EXISTS idx_semantic_entries_scope
    ON semantic_entries (namespace_key, embed_model_name, embed_model_version);

CREATE INDEX IF NOT EXISTS idx_semantic_entries_expires
    ON semantic_entries (expires_at)
    WHERE expires_at IS NOT NULL;

UPDATE metadata
SET value = '2', updated_at = 0
WHERE key = 'schema_version';
