//! Peer authentication and Unix Domain Socket path validation helpers.

use crate::{IpcError, IpcResult};
use std::path::Path;
use tokio::net::UnixStream;

/// Conservative `sockaddr_un.sun_path` limit (104 bytes on macOS including NUL terminator).
#[cfg(target_os = "macos")]
pub const MAX_UNIX_SOCKET_PATH_BYTES: usize = 103;

/// Conservative `sockaddr_un.sun_path` limit on non-macOS Unix platforms.
#[cfg(not(target_os = "macos"))]
pub const MAX_UNIX_SOCKET_PATH_BYTES: usize = 107;

/// Verify that `socket_path` fits inside the OS `sun_path` buffer.
pub fn verify_socket_path_length(socket_path: &Path) -> IpcResult<()> {
    let len = socket_path.as_os_str().as_encoded_bytes().len();
    if len == 0 || len > MAX_UNIX_SOCKET_PATH_BYTES {
        return Err(IpcError::SocketPathTooLong {
            len,
            max: MAX_UNIX_SOCKET_PATH_BYTES,
            path: socket_path.display().to_string(),
        });
    }
    Ok(())
}

/// Return the owner UID of a bound socket file (safe Rust, zero `unsafe`).
#[cfg(unix)]
pub fn path_owner_uid(path: &Path) -> IpcResult<u32> {
    use std::os::unix::fs::MetadataExt;
    let meta = std::fs::symlink_metadata(path)?;
    Ok(meta.uid())
}

/// Verify that the connected Unix socket peer runs as `expected_uid`.
/// Fails closed if peer credentials cannot be obtained.
#[cfg(unix)]
pub fn verify_peer_uid(stream: &UnixStream, expected_uid: u32) -> IpcResult<()> {
    let cred = stream.peer_cred()?;
    let peer_uid = cred.uid();
    if peer_uid != expected_uid {
        return Err(IpcError::UnauthorizedPeer {
            peer_uid,
            expected_uid,
        });
    }
    Ok(())
}

/// Return `true` if `path` exists and is specifically a Unix domain socket (never follows symlinks).
#[cfg(unix)]
pub fn is_unix_socket(path: &Path) -> IpcResult<bool> {
    use std::os::unix::fs::FileTypeExt;
    match std::fs::symlink_metadata(path) {
        Ok(meta) => Ok(meta.file_type().is_socket()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn rejects_overlong_socket_path() {
        let too_long = PathBuf::from(format!("/tmp/{}.sock", "a".repeat(120)));
        assert!(matches!(
            verify_socket_path_length(&too_long),
            Err(IpcError::SocketPathTooLong { .. })
        ));
    }

    #[test]
    fn rejects_regular_file_as_socket() {
        let dir = tempfile::TempDir::new().expect("tempdir");
        let file = dir.path().join("not-a-socket");
        std::fs::write(&file, b"hello").expect("write");
        assert!(!is_unix_socket(&file).expect("check"));
    }
}
