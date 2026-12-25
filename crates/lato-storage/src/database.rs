//! SQLite connection management with WAL mode, migrations, and integrity checks.

use crate::migrations::{current_schema_version, run_migrations};
use crate::{StorageError, StorageResult};
use lato_security::{create_secure_dir_all, ensure_file_mode_0600};
use rusqlite::{Connection, Transaction};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// SQLite `PRAGMA synchronous` durability mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum JournalSyncMode {
    /// Safe against application crashes in WAL mode with fast SSD writes (default).
    #[default]
    Normal,
    /// Full fsync on every commit (maximum durability, slower writes).
    Full,
}

impl JournalSyncMode {
    fn as_pragma(self) -> &'static str {
        match self {
            Self::Normal => "NORMAL",
            Self::Full => "FULL",
        }
    }
}

/// Configuration for opening a SQLite database.
#[derive(Debug, Clone)]
pub struct DatabaseConfig {
    /// Path to the SQLite database file.
    pub path: PathBuf,
    /// Busy timeout waiting for locked writers.
    pub busy_timeout: Duration,
    /// Synchronous durability mode.
    pub sync_mode: JournalSyncMode,
    /// Memory-mapped IO limit in bytes (default: 64 MiB).
    pub mmap_size_bytes: u64,
}

impl DatabaseConfig {
    /// Build a default database config for `path`.
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            busy_timeout: Duration::from_secs(5),
            sync_mode: JournalSyncMode::Normal,
            mmap_size_bytes: 64 * 1024 * 1024,
        }
    }
}

/// Result of SQLite `PRAGMA integrity_check`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IntegrityReport {
    /// `true` if SQLite reported `"ok"`.
    pub ok: bool,
    /// Diagnostic messages returned by SQLite.
    pub messages: Vec<String>,
    /// Applied schema version.
    pub schema_version: i64,
    /// Database file size in bytes (0 if file does not exist).
    pub db_file_bytes: u64,
    /// WAL file size in bytes (0 if absent).
    pub wal_file_bytes: u64,
}

/// Thread-safe handle to the embedded SQLite database.
///
/// Write concurrency is explicitly serialized via a `Mutex<Connection>` to avoid
/// `SQLITE_BUSY` contention and maintain predictable memory usage.
#[derive(Clone)]
pub struct Database {
    path: PathBuf,
    conn: Arc<Mutex<Connection>>,
}

impl std::fmt::Debug for Database {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Database")
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}

impl Database {
    /// Open (or create) the SQLite database, enforce secure permissions, apply WAL PRAGMAs,
    /// and run pending embedded migrations.
    pub fn open(config: &DatabaseConfig) -> StorageResult<Self> {
        if let Some(parent) = config.path.parent()
            && !parent.as_os_str().is_empty()
        {
            create_secure_dir_all(parent)?;
        }

        let mut conn = Connection::open(&config.path)?;
        conn.busy_timeout(config.busy_timeout)?;
        configure_pragmas(&conn, config)?;

        let applied = run_migrations(&mut conn)?;
        if applied > 0 {
            tracing::info!(applied, path = %config.path.display(), "applied database migrations");
        }

        ensure_file_mode_0600(&config.path)?;
        let wal = PathBuf::from(format!("{}-wal", config.path.display()));
        let shm = PathBuf::from(format!("{}-shm", config.path.display()));
        ensure_file_mode_0600(&wal)?;
        ensure_file_mode_0600(&shm)?;

        Ok(Self {
            path: config.path.clone(),
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    /// Return the database file path.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Execute a closure with exclusive access to the SQLite connection.
    pub fn with_conn<T, F>(&self, f: F) -> StorageResult<T>
    where
        F: FnOnce(&Connection) -> StorageResult<T>,
    {
        let guard = self.conn.lock().map_err(|_| StorageError::LockPoisoned)?;
        f(&guard)
    }

    /// Execute a closure inside an atomic IMMEDIATE SQLite transaction.
    /// Automatically rolls back on error or panic.
    pub fn with_transaction<T, F>(&self, f: F) -> StorageResult<T>
    where
        F: FnOnce(&Transaction<'_>) -> StorageResult<T>,
    {
        let mut guard = self.conn.lock().map_err(|_| StorageError::LockPoisoned)?;
        let tx = guard.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let value = f(&tx)?;
        tx.commit()?;
        Ok(value)
    }

    /// Read the currently applied schema version.
    pub fn schema_version(&self) -> StorageResult<i64> {
        self.with_conn(current_schema_version)
    }

    /// Run `PRAGMA integrity_check` and collect file size metrics.
    pub fn integrity_check(&self) -> StorageResult<IntegrityReport> {
        let (messages, schema_version) = self.with_conn(|conn| {
            let mut stmt = conn.prepare("PRAGMA integrity_check")?;
            let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
            let mut msgs = Vec::new();
            for row in rows {
                msgs.push(row?);
            }
            let version = current_schema_version(conn)?;
            Ok((msgs, version))
        })?;

        let ok = messages.len() == 1 && messages[0].eq_ignore_ascii_case("ok");
        let db_file_bytes = std::fs::metadata(&self.path).map(|m| m.len()).unwrap_or(0);
        let wal_path = PathBuf::from(format!("{}-wal", self.path.display()));
        let wal_file_bytes = std::fs::metadata(&wal_path).map(|m| m.len()).unwrap_or(0);

        Ok(IntegrityReport {
            ok,
            messages,
            schema_version,
            db_file_bytes,
            wal_file_bytes,
        })
    }

    /// Checkpoint WAL file and reclaim unused space safely.
    pub fn checkpoint_wal(&self) -> StorageResult<()> {
        self.with_conn(|conn| {
            conn.execute_batch("PRAGMA wal_checkpoint(PASSIVE);")?;
            Ok(())
        })
    }

    /// Reclaim freed database pages after large purges.
    pub fn vacuum(&self) -> StorageResult<()> {
        self.with_conn(|conn| {
            conn.execute_batch("VACUUM;")?;
            Ok(())
        })
    }
}

fn configure_pragmas(conn: &Connection, config: &DatabaseConfig) -> StorageResult<()> {
    let journal_mode: String =
        conn.query_row("PRAGMA journal_mode = WAL;", [], |row| row.get(0))?;
    if !journal_mode.eq_ignore_ascii_case("wal") {
        tracing::warn!(journal_mode, "SQLite did not switch to WAL mode");
    }
    let sql = format!(
        "PRAGMA synchronous = {};
         PRAGMA foreign_keys = ON;
         PRAGMA temp_store = MEMORY;
         PRAGMA mmap_size = {};",
        config.sync_mode.as_pragma(),
        config.mmap_size_bytes
    );
    conn.execute_batch(&sql)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn opens_runs_migrations_and_passes_integrity_check() {
        let dir = TempDir::new().expect("tempdir");
        let db_path = dir.path().join("lato.db");
        let db = Database::open(&DatabaseConfig::new(&db_path)).expect("open db");

        let report = db.integrity_check().expect("integrity check");
        assert!(report.ok, "unexpected messages: {:?}", report.messages);
        assert_eq!(report.schema_version, 3);

        #[cfg(unix)]
        assert!(lato_security::is_owner_only_file(&db_path).expect("mode check"));

        // Re-opening must be idempotent.
        drop(db);
        let db2 = Database::open(&DatabaseConfig::new(&db_path)).expect("reopen db");
        assert_eq!(db2.schema_version().expect("version"), 3);
    }

    #[test]
    fn rolls_back_failed_transaction() {
        let dir = TempDir::new().expect("tempdir");
        let db = Database::open(&DatabaseConfig::new(dir.path().join("lato.db"))).expect("open");

        let err: StorageResult<()> = db.with_transaction(|tx| {
            tx.execute(
                "INSERT INTO metadata (key, value, updated_at) VALUES ('k', 'v', 1)",
                [],
            )?;
            Err(StorageError::Compression("forced rollback".into()))
        });
        assert!(err.is_err());

        let count: i64 = db
            .with_conn(|conn| {
                conn.query_row("SELECT COUNT(*) FROM metadata WHERE key = 'k'", [], |r| {
                    r.get(0)
                })
                .map_err(Into::into)
            })
            .expect("query");
        assert_eq!(count, 0);
    }
}
