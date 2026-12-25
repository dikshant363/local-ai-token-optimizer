//! Persistent local storage for LATO: SQLite database, embedded migrations,
//! and content-addressed filesystem blob storage with atomic writes and zstd compression.

pub mod blobs;
pub mod database;
pub mod filesystem;
pub mod migrations;

pub use blobs::{BlobCompression, BlobMetadata, BlobStore, StoredBlob};
pub use database::{Database, DatabaseConfig, IntegrityReport, JournalSyncMode};
pub use filesystem::{atomic_write_file, ensure_storage_layout, sha256_hex};
pub use migrations::{current_schema_version, run_migrations};

use thiserror::Error;

/// Unified storage error type.
#[derive(Debug, Error)]
pub enum StorageError {
    /// SQLite error.
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),

    /// Database migration error.
    #[error("migration error: {0}")]
    Migration(String),

    /// Filesystem IO error.
    #[error("filesystem error: {0}")]
    Io(#[from] std::io::Error),

    /// Permission enforcement error.
    #[error("permission error: {0}")]
    Permission(#[from] lato_security::PermissionError),

    /// Integrity verification failed (hash mismatch or corruption).
    #[error("blob integrity mismatch for {blob_hash}: expected {expected}, got {actual}")]
    IntegrityMismatch {
        /// Blob BLAKE3 hash identifier.
        blob_hash: String,
        /// Expected digest.
        expected: String,
        /// Actual computed digest.
        actual: String,
    },

    /// Requested blob was not found on disk.
    #[error("blob not found: {0}")]
    BlobNotFound(String),

    /// Invalid hash string provided.
    #[error("invalid blob hash: {0}")]
    InvalidHash(String),

    /// Compression or decompression failure.
    #[error("compression error: {0}")]
    Compression(String),

    /// Mutex poisoned while accessing SQLite connection.
    #[error("database lock poisoned")]
    LockPoisoned,

    /// Payload exceeds configured maximum size.
    #[error("payload size {size} bytes exceeds maximum allowed {max} bytes")]
    PayloadTooLarge {
        /// Actual payload size in bytes.
        size: usize,
        /// Configured limit in bytes.
        max: usize,
    },
}

/// Result alias for storage operations.
pub type StorageResult<T> = Result<T, StorageError>;
