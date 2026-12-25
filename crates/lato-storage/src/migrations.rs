//! Embedded Refinery SQLite migrations.

use crate::{StorageError, StorageResult};
use rusqlite::Connection;

mod embedded {
    use refinery::embed_migrations;
    embed_migrations!("../../resources/migrations");
}

/// Apply all pending embedded SQLite migrations.
/// Returns the number of migrations applied during this call.
pub fn run_migrations(conn: &mut Connection) -> StorageResult<usize> {
    let report = embedded::migrations::runner()
        .run(conn)
        .map_err(|err| StorageError::Migration(err.to_string()))?;
    let applied = report.applied_migrations().len();
    Ok(applied)
}

/// Read the latest applied schema version from the `metadata` table.
pub fn current_schema_version(conn: &Connection) -> StorageResult<i64> {
    let version: Option<String> = conn
        .query_row(
            "SELECT value FROM metadata WHERE key = 'schema_version'",
            [],
            |row| row.get(0),
        )
        .ok();
    match version.and_then(|v| v.parse::<i64>().ok()) {
        Some(v) => Ok(v),
        None => {
            // Fall back to refinery's history table if present.
            let max_ver: i64 = conn
                .query_row(
                    "SELECT COALESCE(MAX(version), 0) FROM refinery_schema_history",
                    [],
                    |row| row.get(0),
                )
                .unwrap_or(0);
            Ok(max_ver)
        }
    }
}
