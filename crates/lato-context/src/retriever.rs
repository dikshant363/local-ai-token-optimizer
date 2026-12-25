//! Symbol-aware lexical retrieval and repository context summaries.

use crate::ContextResult;
use lato_storage::Database;
use rusqlite::params;
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::path::Path;

/// A ranked chunk returned by [`retrieve_context`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RetrievedChunk {
    /// Repository-relative path.
    pub rel_path: String,
    /// 1-indexed inclusive start line.
    pub start_line: usize,
    /// 1-indexed inclusive end line.
    pub end_line: usize,
    /// Deterministic relevance score (higher is better).
    pub score: u32,
    /// Extracted symbols inside this chunk.
    pub symbols: Vec<String>,
    /// Chunk source text.
    pub content: String,
}

/// Concise high-level summary of an indexed repository.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RepoSummary {
    /// Canonical repository root path.
    pub repo_root: String,
    /// Git HEAD commit if available.
    pub head_commit: Option<String>,
    /// Git branch if available.
    pub branch: Option<String>,
    /// Total indexed files.
    pub total_files: u64,
    /// Total indexed chunks.
    pub total_chunks: u64,
    /// Total indexed source bytes.
    pub total_bytes: u64,
    /// File counts grouped by language.
    pub languages: BTreeMap<String, u64>,
}

/// Retrieve top-`limit` chunks matching `query` using deterministic symbol/path/keyword scoring.
pub fn retrieve_context(
    db: &Database,
    repo_root: &Path,
    query: &str,
    limit: usize,
) -> ContextResult<Vec<RetrievedChunk>> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    let root_str = repo_root
        .canonicalize()
        .unwrap_or_else(|_| repo_root.to_path_buf())
        .to_string_lossy()
        .into_owned();

    let terms: Vec<String> = query
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .map(|s| s.to_ascii_lowercase())
        .filter(|s| s.len() >= 2)
        .collect();
    if terms.is_empty() {
        return Ok(Vec::new());
    }

    let rows = db.with_conn(|conn| {
        let mut stmt = conn.prepare(
            "SELECT rel_path, start_line, end_line, content, symbols_json
             FROM indexed_chunks
             WHERE repo_root = ?1",
        )?;
        let iter = stmt.query_map(params![root_str], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
            ))
        })?;
        let mut out = Vec::new();
        for item in iter {
            out.push(item?);
        }
        Ok(out)
    })?;

    let mut ranked = Vec::new();
    for (rel_path, start_line, end_line, content, symbols_json) in rows {
        let symbols: Vec<String> = serde_json::from_str(&symbols_json).unwrap_or_default();
        let path_lower = rel_path.to_ascii_lowercase();
        let content_lower = content.to_ascii_lowercase();

        let mut score = 0u32;
        for term in &terms {
            for sym in &symbols {
                let sym_lower = sym.to_ascii_lowercase();
                if sym_lower == *term {
                    score += 20;
                } else if sym_lower.contains(term.as_str()) {
                    score += 10;
                }
            }
            if path_lower.contains(term.as_str()) {
                score += 6;
            }
            let hits = content_lower.matches(term.as_str()).count().min(10) as u32;
            score += hits;
        }

        if score > 0 {
            ranked.push(RetrievedChunk {
                rel_path,
                start_line: start_line.max(1) as usize,
                end_line: end_line.max(1) as usize,
                score,
                symbols,
                content,
            });
        }
    }

    ranked.sort_by(|a, b| match b.score.cmp(&a.score) {
        Ordering::Equal => a.rel_path.cmp(&b.rel_path),
        other => other,
    });
    ranked.truncate(limit);
    Ok(ranked)
}

/// Build a concise summary for an already-indexed repository.
pub fn summarize_repo(db: &Database, repo_root: &Path) -> ContextResult<Option<RepoSummary>> {
    let root_str = repo_root
        .canonicalize()
        .unwrap_or_else(|_| repo_root.to_path_buf())
        .to_string_lossy()
        .into_owned();

    let summary = db.with_conn(|conn| {
        use rusqlite::OptionalExtension;
        let repo_row: Option<(Option<String>, Option<String>)> = conn
            .query_row(
                "SELECT head_commit, branch FROM indexed_repos WHERE repo_root = ?1",
                params![root_str],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((head_commit, branch)) = repo_row else {
            return Ok(None);
        };

        let (total_files, total_bytes): (i64, i64) = conn.query_row(
            "SELECT COUNT(*), COALESCE(SUM(size_bytes), 0) FROM indexed_files WHERE repo_root = ?1",
            params![root_str],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let total_chunks: i64 = conn.query_row(
            "SELECT COUNT(*) FROM indexed_chunks WHERE repo_root = ?1",
            params![root_str],
            |r| r.get(0),
        )?;

        let mut stmt = conn.prepare(
            "SELECT language, COUNT(*) FROM indexed_files WHERE repo_root = ?1 GROUP BY language",
        )?;
        let rows = stmt.query_map(params![root_str], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
        })?;
        let mut languages = BTreeMap::new();
        for r in rows {
            let (lang, cnt) = r?;
            languages.insert(lang, cnt.max(0) as u64);
        }

        Ok(Some(RepoSummary {
            repo_root: root_str,
            head_commit,
            branch,
            total_files: total_files.max(0) as u64,
            total_chunks: total_chunks.max(0) as u64,
            total_bytes: total_bytes.max(0) as u64,
            languages,
        }))
    })?;

    Ok(summary)
}
