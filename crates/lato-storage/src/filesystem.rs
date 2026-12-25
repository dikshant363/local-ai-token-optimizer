//! Low-level atomic filesystem helpers and hashing utilities.

use crate::{StorageError, StorageResult};
use lato_security::{create_secure_dir_all, set_file_mode_0600};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Compute lowercase hex SHA-256 digest of `bytes`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex::encode(hasher.finalize())
}

/// Compute lowercase hex BLAKE3 digest of `bytes`.
pub fn blake3_hex(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

/// Create the LATO data directory and `blobs/` subdirectory with owner-only `0700` permissions.
pub fn ensure_storage_layout(data_dir: &Path) -> StorageResult<PathBuf> {
    create_secure_dir_all(data_dir)?;
    let blobs_dir = data_dir.join("blobs");
    create_secure_dir_all(&blobs_dir)?;
    Ok(blobs_dir)
}

/// Atomically write `data` to `dest` via a sibling temporary file, `sync_all()`, and `rename()`.
/// Sets mode `0600` on Unix before renaming so no world-readable window exists.
pub fn atomic_write_file(dest: &Path, data: &[u8]) -> StorageResult<()> {
    let parent = dest.parent().ok_or_else(|| {
        StorageError::Io(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("destination path has no parent: {}", dest.display()),
        ))
    })?;
    create_secure_dir_all(parent)?;

    let pid = std::process::id();
    let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let file_name = dest.file_name().and_then(|n| n.to_str()).unwrap_or("blob");
    let tmp_path = parent.join(format!(".{file_name}.tmp-{pid}-{nanos}-{seq}"));

    let write_result = (|| -> StorageResult<()> {
        let mut opts = fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut file = opts.open(&tmp_path)?;
        file.write_all(data)?;
        file.sync_all()?;
        drop(file);
        set_file_mode_0600(&tmp_path)?;
        fs::rename(&tmp_path, dest)?;
        // Best-effort directory fsync for durability on POSIX filesystems.
        if let Ok(dir) = File::open(parent) {
            let _ = dir.sync_all();
        }
        Ok(())
    })();

    if write_result.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }

    write_result
}
