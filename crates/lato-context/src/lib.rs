//! Local repository context intelligence for LATO.
//!
//! Provides Git discovery, safe diff inspection, `.gitignore`-aware scanning,
//! secret/credential exclusion, deterministic code chunking, symbol/import extraction,
//! incremental SQLite indexing (0 unchanged files re-indexed), snapshots, and retrieval.

pub mod chunker;
pub mod git;
pub mod indexer;
pub mod retriever;
pub mod scanner;

pub use chunker::{CodeChunk, chunk_file, detect_language, extract_symbols_and_imports};
pub use git::{ChangedFile, RepoInfo, discover_repo, git_diff_files, git_diff_text};
pub use indexer::{ContextIndexer, ContextSnapshot, IndexReport};
pub use retriever::{RepoSummary, RetrievedChunk, retrieve_context, summarize_repo};
pub use scanner::{ScanConfig, ScannedFile, is_binary_bytes, is_secret_filename, scan_repository};

use thiserror::Error;

/// Unified context intelligence error type.
#[derive(Debug, Error)]
pub enum ContextError {
    /// Filesystem IO error.
    #[error("context IO error: {0}")]
    Io(#[from] std::io::Error),

    /// Storage error.
    #[error("storage error: {0}")]
    Storage(#[from] lato_storage::StorageError),

    /// SQLite error.
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),

    /// JSON serialization error.
    #[error("serialization error: {0}")]
    Serialization(#[from] serde_json::Error),

    /// Git command failed or returned invalid data.
    #[error("git error: {0}")]
    Git(String),

    /// Invalid input argument (e.g., unsafe git ref beginning with `-`).
    #[error("invalid context argument: {0}")]
    InvalidArgument(String),
}

/// Result alias for context operations.
pub type ContextResult<T> = Result<T, ContextError>;
