//! Safe filesystem permission helpers (owner-only `0700` dirs / `0600` files on Unix).

use std::fs::{self, File};
use std::io;
use std::path::Path;
use thiserror::Error;

#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};

/// Errors returned when enforcing filesystem permissions.
#[derive(Debug, Error)]
pub enum PermissionError {
    /// Underlying filesystem error.
    #[error("filesystem permission error for {path}: {source}")]
    Io {
        /// Path being modified or inspected.
        path: String,
        /// Underlying IO error.
        #[source]
        source: io::Error,
    },
}

/// Create `path` and any missing parent directories with owner-only mode `0700` on Unix.
/// Also tightens the final directory's permissions if it already exists.
pub fn create_secure_dir_all(path: &Path) -> Result<(), PermissionError> {
    #[cfg(unix)]
    {
        if !path.exists() {
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(path)
                .map_err(|source| PermissionError::Io {
                    path: path.display().to_string(),
                    source,
                })?;
        }
        set_dir_mode_0700(path)?;
    }

    #[cfg(not(unix))]
    {
        fs::create_dir_all(path).map_err(|source| PermissionError::Io {
            path: path.display().to_string(),
            source,
        })?;
    }

    Ok(())
}

/// Enforce mode `0700` (owner rwx only) on an existing directory on Unix.
pub fn set_dir_mode_0700(path: &Path) -> Result<(), PermissionError> {
    #[cfg(unix)]
    {
        let perms = fs::Permissions::from_mode(0o700);
        fs::set_permissions(path, perms).map_err(|source| PermissionError::Io {
            path: path.display().to_string(),
            source,
        })?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

/// Enforce mode `0600` (owner rw only) on an existing file on Unix.
pub fn set_file_mode_0600(path: &Path) -> Result<(), PermissionError> {
    #[cfg(unix)]
    {
        let perms = fs::Permissions::from_mode(0o600);
        fs::set_permissions(path, perms).map_err(|source| PermissionError::Io {
            path: path.display().to_string(),
            source,
        })?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

/// Enforce mode `0600` on an existing file if present (no-op if missing).
pub fn ensure_file_mode_0600(path: &Path) -> Result<(), PermissionError> {
    if path.exists() {
        set_file_mode_0600(path)?;
    }
    Ok(())
}

/// Open a new file for writing with mode `0600` on Unix (fails if it already exists).
pub fn create_new_secure_file(path: &Path) -> Result<File, PermissionError> {
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    opts.mode(0o600);
    opts.open(path).map_err(|source| PermissionError::Io {
        path: path.display().to_string(),
        source,
    })
}

/// Return `true` if a file has no group or world permission bits set on Unix.
pub fn is_owner_only_file(path: &Path) -> Result<bool, PermissionError> {
    #[cfg(unix)]
    {
        let meta = fs::metadata(path).map_err(|source| PermissionError::Io {
            path: path.display().to_string(),
            source,
        })?;
        Ok((meta.permissions().mode() & 0o077) == 0)
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        Ok(true)
    }
}

/// Return `true` if a directory has no group or world permission bits set on Unix.
pub fn is_owner_only_dir(path: &Path) -> Result<bool, PermissionError> {
    is_owner_only_file(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[cfg(unix)]
    #[test]
    fn enforces_owner_only_permissions() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("lato-perm-test-{nanos}"));
        create_secure_dir_all(&dir).expect("create secure dir");
        assert!(is_owner_only_dir(&dir).expect("check dir mode"));

        let file = dir.join("secret.bin");
        let mut f = create_new_secure_file(&file).expect("create secure file");
        f.write_all(b"test").expect("write");
        drop(f);
        assert!(is_owner_only_file(&file).expect("check file mode"));

        fs::remove_dir_all(&dir).ok();
    }
}
