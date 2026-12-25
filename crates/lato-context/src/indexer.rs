//! Incremental SQLite-backed repository indexer and immutable context snapshots.
//!
//! Guarantees 0 unchanged files are re-indexed across repeated runs by comparing
//! content BLAKE3 digests before chunking or writing.

use crate::ContextResult;
use crate::chunker::{chunk_file, detect_language};
use crate::git::discover_repo;
use crate::scanner::{ScanConfig, scan_repository};
use chrono::Utc;
use lato_storage::Database;
use rusqlite::params;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::Path;

/// Report returned after indexing a repository.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct IndexReport {
    /// Repository root path indexed.
    pub repo_root: String,
    /// Number of newly added files indexed.
    pub files_added: usize,
    /// Number of modified files re-indexed.
    pub files_updated: usize,
    /// Number of unchanged files skipped (0 re-indexing work).
    pub files_unchanged: usize,
    /// Number of deleted files removed from the index.
    pub files_removed: usize,
    /// Files skipped because filename or content looked like secrets/credentials.
    pub skipped_secrets: usize,
    /// Binary or non-UTF8 files skipped.
    pub skipped_binary: usize,
    /// Oversized files skipped.
    pub skipped_oversized: usize,
    /// Total chunks written during this run.
    pub chunks_written: usize,
}

/// Immutable snapshot capturing a repository's indexed file manifest at a point in time.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContextSnapshot {
    /// BLAKE3 snapshot ID.
    pub snapshot_id: String,
    /// Repository root.
    pub repo_root: String,
    /// User-facing label.
    pub label: String,
    /// Git HEAD commit at snapshot time (if Git repo).
    pub head_commit: Option<String>,
    /// Total indexed files.
    pub file_count: u64,
    /// Total indexed chunks.
    pub chunk_count: u64,
    /// Total indexed bytes.
    pub total_bytes: u64,
    /// BLAKE3 manifest hash of sorted `(rel_path, blake3_hash)` pairs.
    pub manifest_hash: String,
    /// Creation timestamp (Unix ms).
    pub created_at_ms: i64,
}

/// Incremental repository context indexer backed by LATO's SQLite database.
#[derive(Debug, Clone)]
pub struct ContextIndexer {
    db: Database,
    scan_config: ScanConfig,
    max_chunk_chars: usize,
    chunk_overlap_lines: usize,
}

impl ContextIndexer {
    /// Create a new indexer using an open LATO [`Database`].
    pub fn new(db: Database, scan_config: ScanConfig) -> Self {
        Self {
            db,
            scan_config,
            max_chunk_chars: 2_400,
            chunk_overlap_lines: 4,
        }
    }

    /// Borrow the underlying database handle.
    pub fn database(&self) -> &Database {
        &self.db
    }

    /// Incrementally index `repo_root`, skipping unchanged files (`blake3_hash` match)
    /// and removing deleted files.
    pub fn index_repository(&self, repo_root: &Path) -> ContextResult<IndexReport> {
        let canonical_root = repo_root
            .canonicalize()
            .unwrap_or_else(|_| repo_root.to_path_buf());
        let root_str = canonical_root.to_string_lossy().into_owned();
        let repo_info = discover_repo(&canonical_root)?;
        let (head_commit, branch) = match repo_info {
            Some(info) => (info.head_commit, info.branch),
            None => (None, None),
        };

        let (scanned, scan_summary) = scan_repository(&canonical_root, &self.scan_config)?;
        let now = Utc::now().timestamp_millis();

        let existing: HashMap<String, String> = self.db.with_conn(|conn| {
            let mut stmt = conn
                .prepare("SELECT rel_path, blake3_hash FROM indexed_files WHERE repo_root = ?1")?;
            let rows = stmt.query_map(params![root_str], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })?;
            let mut map = HashMap::new();
            for r in rows {
                let (p, h) = r?;
                map.insert(p, h);
            }
            Ok(map)
        })?;

        let mut seen_paths = HashSet::with_capacity(scanned.len());
        let mut report = IndexReport {
            repo_root: root_str.clone(),
            skipped_secrets: scan_summary.skipped_secrets,
            skipped_binary: scan_summary.skipped_binary,
            skipped_oversized: scan_summary.skipped_oversized,
            ..Default::default()
        };

        self.db.with_transaction(|tx| {
            tx.execute(
                "INSERT INTO indexed_repos (repo_root, head_commit, branch, last_indexed_at)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(repo_root) DO UPDATE SET
                    head_commit = excluded.head_commit,
                    branch = excluded.branch,
                    last_indexed_at = excluded.last_indexed_at",
                params![root_str, head_commit, branch, now],
            )?;

            for file in &scanned {
                seen_paths.insert(file.rel_path.clone());
                if let Some(prev_hash) = existing.get(&file.rel_path)
                    && prev_hash == &file.blake3_hash
                {
                    report.files_unchanged += 1;
                    continue;
                }

                let is_update = existing.contains_key(&file.rel_path);
                let language = detect_language(&file.rel_path);
                let chunks = chunk_file(
                    &file.rel_path,
                    &file.content,
                    self.max_chunk_chars,
                    self.chunk_overlap_lines,
                );

                // Delete stale chunks for this file before inserting updated chunks.
                tx.execute(
                    "DELETE FROM indexed_chunks WHERE repo_root = ?1 AND rel_path = ?2",
                    params![root_str, file.rel_path],
                )?;

                tx.execute(
                    "INSERT INTO indexed_files (
                        repo_root, rel_path, blake3_hash, size_bytes, mtime_ms, language, chunk_count, updated_at
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                     ON CONFLICT(repo_root, rel_path) DO UPDATE SET
                        blake3_hash = excluded.blake3_hash,
                        size_bytes = excluded.size_bytes,
                        mtime_ms = excluded.mtime_ms,
                        language = excluded.language,
                        chunk_count = excluded.chunk_count,
                        updated_at = excluded.updated_at",
                    params![
                        root_str,
                        file.rel_path,
                        file.blake3_hash,
                        file.size_bytes as i64,
                        file.mtime_ms,
                        language,
                        chunks.len() as i64,
                        now,
                    ],
                )?;

                for chunk in &chunks {
                    let sym_json = serde_json::to_string(&chunk.symbols).unwrap_or_else(|_| "[]".into());
                    let imp_json = serde_json::to_string(&chunk.imports).unwrap_or_else(|_| "[]".into());
                    tx.execute(
                        "INSERT INTO indexed_chunks (
                            chunk_id, repo_root, rel_path, start_line, end_line,
                            blake3_hash, content, symbols_json, imports_json
                         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                        params![
                            chunk.chunk_id,
                            root_str,
                            chunk.rel_path,
                            chunk.start_line as i64,
                            chunk.end_line as i64,
                            chunk.blake3_hash,
                            chunk.content,
                            sym_json,
                            imp_json,
                        ],
                    )?;
                    report.chunks_written += 1;
                }

                if is_update {
                    report.files_updated += 1;
                } else {
                    report.files_added += 1;
                }
            }

            // Remove deleted or newly-excluded files (chunks cascade-delete via FK).
            for old_path in existing.keys() {
                if !seen_paths.contains(old_path) {
                    tx.execute(
                        "DELETE FROM indexed_files WHERE repo_root = ?1 AND rel_path = ?2",
                        params![root_str, old_path],
                    )?;
                    report.files_removed += 1;
                }
            }

            Ok(())
        })?;

        Ok(report)
    }

    /// Record an immutable manifest snapshot of the currently indexed repository state.
    pub fn create_snapshot(&self, repo_root: &Path, label: &str) -> ContextResult<ContextSnapshot> {
        let canonical_root = repo_root
            .canonicalize()
            .unwrap_or_else(|_| repo_root.to_path_buf());
        let root_str = canonical_root.to_string_lossy().into_owned();
        let now = Utc::now().timestamp_millis();

        let (head_commit, entries, chunk_count, total_bytes) = self.db.with_conn(|conn| {
            let head: Option<String> = conn
                .query_row(
                    "SELECT head_commit FROM indexed_repos WHERE repo_root = ?1",
                    params![root_str],
                    |r| r.get(0),
                )
                .ok()
                .flatten();

            let mut stmt = conn.prepare(
                "SELECT rel_path, blake3_hash, size_bytes FROM indexed_files WHERE repo_root = ?1 ORDER BY rel_path ASC",
            )?;
            let rows = stmt.query_map(params![root_str], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                ))
            })?;
            let mut list = Vec::new();
            let mut bytes = 0u64;
            for r in rows {
                let (p, h, s) = r?;
                bytes += s.max(0) as u64;
                list.push((p, h));
            }
            let cc: i64 = conn.query_row(
                "SELECT COUNT(*) FROM indexed_chunks WHERE repo_root = ?1",
                params![root_str],
                |r| r.get(0),
            )?;
            Ok((head, list, cc.max(0) as u64, bytes))
        })?;

        let mut hasher = blake3::Hasher::new();
        for (p, h) in &entries {
            hasher.update(p.as_bytes());
            hasher.update(b"\0");
            hasher.update(h.as_bytes());
            hasher.update(b"\n");
        }
        let manifest_hash = hasher.finalize().to_hex().to_string();
        let snap_id = blake3::hash(format!("{root_str}:{manifest_hash}:{now}").as_bytes())
            .to_hex()
            .to_string();

        let snap = ContextSnapshot {
            snapshot_id: snap_id,
            repo_root: root_str.clone(),
            label: label.to_owned(),
            head_commit,
            file_count: entries.len() as u64,
            chunk_count,
            total_bytes,
            manifest_hash,
            created_at_ms: now,
        };

        self.db.with_conn(|conn| {
            conn.execute(
                "INSERT INTO context_snapshots (
                    snapshot_id, repo_root, label, head_commit,
                    file_count, chunk_count, total_bytes, manifest_hash, created_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    snap.snapshot_id,
                    snap.repo_root,
                    snap.label,
                    snap.head_commit,
                    snap.file_count as i64,
                    snap.chunk_count as i64,
                    snap.total_bytes as i64,
                    snap.manifest_hash,
                    snap.created_at_ms,
                ],
            )?;
            Ok(())
        })?;

        Ok(snap)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lato_storage::DatabaseConfig;
    use tempfile::TempDir;

    #[test]
    fn incremental_indexing_reindexes_zero_unchanged_and_skips_secrets() {
        let work = TempDir::new().expect("work dir");
        let repo = work.path().join("repo");
        std::fs::create_dir_all(repo.join("src")).expect("mkdir");
        std::fs::write(
            repo.join("src/lib.rs"),
            "pub fn alpha() -> i32 { 1 }\npub struct Engine;\n",
        )
        .expect("write lib");
        std::fs::write(repo.join(".env"), "API_KEY=secret-123456789012345\n").expect("write env");
        std::fs::write(
            repo.join("src/leaked.rs"),
            "const KEY: &str = \"sk-proj-1234567890abcdefghijklmnop\";\n",
        )
        .expect("write leaked");

        let db = Database::open(&DatabaseConfig::new(work.path().join("lato.db"))).expect("db");
        let indexer = ContextIndexer::new(db.clone(), ScanConfig::default());

        // First run: indexes only src/lib.rs, skips .env and src/leaked.rs.
        let r1 = indexer.index_repository(&repo).expect("index 1");
        assert_eq!(r1.files_added, 1);
        assert_eq!(r1.files_unchanged, 0);
        assert_eq!(r1.skipped_secrets, 2);

        // Second run with zero changes: 0 files re-indexed!
        let r2 = indexer.index_repository(&repo).expect("index 2");
        assert_eq!(r2.files_added, 0);
        assert_eq!(r2.files_updated, 0);
        assert_eq!(r2.files_unchanged, 1);
        assert_eq!(r2.chunks_written, 0);

        // Snapshot records manifest cleanly.
        let snap = indexer.create_snapshot(&repo, "initial").expect("snapshot");
        assert_eq!(snap.file_count, 1);

        // Retrieval locates symbol accurately.
        let hits = crate::retriever::retrieve_context(&db, &repo, "Engine", 5).expect("retrieve");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].rel_path, "src/lib.rs");

        // Modify src/lib.rs -> only that file updates.
        std::fs::write(
            repo.join("src/lib.rs"),
            "pub fn alpha() -> i32 { 2 }\npub fn beta() -> i32 { 3 }\n",
        )
        .expect("modify");
        let r3 = indexer.index_repository(&repo).expect("index 3");
        assert_eq!(r3.files_updated, 1);
        assert_eq!(r3.files_unchanged, 0);

        // Delete src/lib.rs -> removed cleanly from index.
        std::fs::remove_file(repo.join("src/lib.rs")).expect("remove");
        let r4 = indexer.index_repository(&repo).expect("index 4");
        assert_eq!(r4.files_removed, 1);
    }
}
