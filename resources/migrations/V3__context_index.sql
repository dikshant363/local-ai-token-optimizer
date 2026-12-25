-- LATO M5 repository context intelligence schema.
-- Applied automatically via refinery after V2__semantic_cache.sql.

CREATE TABLE IF NOT EXISTS indexed_repos (
    repo_root TEXT PRIMARY KEY,
    head_commit TEXT,
    branch TEXT,
    last_indexed_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS indexed_files (
    repo_root TEXT NOT NULL,
    rel_path TEXT NOT NULL,
    blake3_hash TEXT NOT NULL,
    size_bytes INTEGER NOT NULL CHECK (size_bytes >= 0),
    mtime_ms INTEGER NOT NULL,
    language TEXT NOT NULL,
    chunk_count INTEGER NOT NULL DEFAULT 0,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (repo_root, rel_path),
    FOREIGN KEY (repo_root) REFERENCES indexed_repos(repo_root) ON DELETE CASCADE
);

CREATE INDEX IF NOT EXISTS idx_indexed_files_hash
    ON indexed_files (blake3_hash);

CREATE TABLE IF NOT EXISTS indexed_chunks (
    chunk_id TEXT PRIMARY KEY,
    repo_root TEXT NOT NULL,
    rel_path TEXT NOT NULL,
    start_line INTEGER NOT NULL,
    end_line INTEGER NOT NULL,
    blake3_hash TEXT NOT NULL,
    content TEXT NOT NULL,
    symbols_json TEXT NOT NULL DEFAULT '[]',
    imports_json TEXT NOT NULL DEFAULT '[]',
    FOREIGN KEY (repo_root, rel_path) REFERENCES indexed_files(repo_root, rel_path) ON DELETE CASCADE
);

CREATE INDEX IF NOT EXISTS idx_indexed_chunks_repo
    ON indexed_chunks (repo_root, rel_path);

CREATE TABLE IF NOT EXISTS context_snapshots (
    snapshot_id TEXT PRIMARY KEY,
    repo_root TEXT NOT NULL,
    label TEXT NOT NULL,
    head_commit TEXT,
    file_count INTEGER NOT NULL,
    chunk_count INTEGER NOT NULL,
    total_bytes INTEGER NOT NULL,
    manifest_hash TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    FOREIGN KEY (repo_root) REFERENCES indexed_repos(repo_root) ON DELETE CASCADE
);

UPDATE metadata
SET value = '3', updated_at = 0
WHERE key = 'schema_version';
