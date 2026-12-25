//! Content-addressed filesystem blob storage with atomic writes, zstd compression,
//! BLAKE3 identity, and SHA-256 integrity verification.

use crate::filesystem::{atomic_write_file, blake3_hex, sha256_hex};
use crate::{StorageError, StorageResult};
use lato_security::create_secure_dir_all;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// Minimum age before an orphaned `.tmp-*` file is eligible for garbage collection.
const STALE_TMP_MIN_AGE: Duration = Duration::from_secs(60);

/// Compression codec for stored blob payloads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BlobCompression {
    /// Store uncompressed raw bytes.
    None,
    /// Compress with zstd (default).
    #[default]
    Zstd,
}

impl BlobCompression {
    /// Stable SQL/string representation.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Zstd => "zstd",
        }
    }

    /// Parse codec name from database metadata.
    pub fn parse(value: &str) -> StorageResult<Self> {
        match value {
            "none" => Ok(Self::None),
            "zstd" => Ok(Self::Zstd),
            other => Err(StorageError::Compression(format!(
                "unknown compression codec: {other}"
            ))),
        }
    }
}

/// Metadata describing a persisted blob.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlobMetadata {
    /// BLAKE3 hex digest of the uncompressed payload (content address).
    pub blob_hash: String,
    /// SHA-256 hex digest of the uncompressed payload (interop/verification).
    pub blob_sha256: String,
    /// Applied compression codec.
    pub compression: BlobCompression,
    /// Uncompressed payload size in bytes.
    pub original_bytes: usize,
    /// On-disk size in bytes (after compression).
    pub stored_bytes: usize,
}

/// Handle returned after storing a blob.
#[derive(Debug, Clone)]
pub struct StoredBlob {
    /// Metadata for SQLite indexing.
    pub metadata: BlobMetadata,
    /// Absolute path on disk.
    pub path: PathBuf,
    /// `true` if the blob already existed on disk (content deduplicated).
    pub deduplicated: bool,
}

/// Content-addressed blob store sharded by 2-level BLAKE3 prefix (`ab/cd/<hash>.<ext>`).
#[derive(Debug, Clone)]
pub struct BlobStore {
    root: PathBuf,
    compression_enabled: bool,
    zstd_level: i32,
    max_entry_bytes: usize,
    /// Minimum size before zstd compression is attempted (small payloads stay uncompressed).
    compression_threshold_bytes: usize,
}

impl BlobStore {
    /// Create or open a blob store rooted at `root`.
    pub fn open(
        root: impl Into<PathBuf>,
        compression_enabled: bool,
        zstd_level: i32,
        max_entry_bytes: usize,
    ) -> StorageResult<Self> {
        let root = root.into();
        create_secure_dir_all(&root)?;
        Ok(Self {
            root,
            compression_enabled,
            zstd_level: zstd_level.clamp(1, 19),
            max_entry_bytes,
            compression_threshold_bytes: 256,
        })
    }

    /// Root directory of the blob store.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Store `payload` atomically, deduplicating identical content by BLAKE3 hash.
    pub fn put(&self, payload: &[u8]) -> StorageResult<StoredBlob> {
        if payload.len() > self.max_entry_bytes {
            return Err(StorageError::PayloadTooLarge {
                size: payload.len(),
                max: self.max_entry_bytes,
            });
        }

        let blob_hash = blake3_hex(payload);
        let blob_sha256 = sha256_hex(payload);

        // Decide whether compression is worthwhile.
        let (codec, disk_bytes) =
            if self.compression_enabled && payload.len() >= self.compression_threshold_bytes {
                let compressed = zstd::bulk::compress(payload, self.zstd_level)
                    .map_err(|e| StorageError::Compression(e.to_string()))?;
                if compressed.len() < payload.len() {
                    (BlobCompression::Zstd, compressed)
                } else {
                    (BlobCompression::None, payload.to_vec())
                }
            } else {
                (BlobCompression::None, payload.to_vec())
            };

        let path = self.blob_path(&blob_hash, codec)?;
        let alt_codec = match codec {
            BlobCompression::Zstd => BlobCompression::None,
            BlobCompression::None => BlobCompression::Zstd,
        };
        let alt_path = self.blob_path(&blob_hash, alt_codec)?;

        if path.exists() {
            let stored_bytes = fs::metadata(&path)?.len() as usize;
            return Ok(StoredBlob {
                metadata: BlobMetadata {
                    blob_hash,
                    blob_sha256,
                    compression: codec,
                    original_bytes: payload.len(),
                    stored_bytes,
                },
                path,
                deduplicated: true,
            });
        }

        if alt_path.exists() {
            let stored_bytes = fs::metadata(&alt_path)?.len() as usize;
            return Ok(StoredBlob {
                metadata: BlobMetadata {
                    blob_hash,
                    blob_sha256,
                    compression: alt_codec,
                    original_bytes: payload.len(),
                    stored_bytes,
                },
                path: alt_path,
                deduplicated: true,
            });
        }

        let stored_bytes = disk_bytes.len();
        atomic_write_file(&path, &disk_bytes)?;

        Ok(StoredBlob {
            metadata: BlobMetadata {
                blob_hash,
                blob_sha256,
                compression: codec,
                original_bytes: payload.len(),
                stored_bytes,
            },
            path,
            deduplicated: false,
        })
    }

    /// Read, decompress, and cryptographically verify a blob's BLAKE3 and SHA-256 digests.
    pub fn get_verified(
        &self,
        blob_hash: &str,
        compression: BlobCompression,
        expected_sha256: &str,
    ) -> StorageResult<Vec<u8>> {
        let path = self.blob_path(blob_hash, compression)?;
        if !path.exists() {
            return Err(StorageError::BlobNotFound(blob_hash.to_owned()));
        }

        let disk_bytes = fs::read(&path)?;
        let payload = match compression {
            BlobCompression::None => {
                if disk_bytes.len() > self.max_entry_bytes {
                    return Err(StorageError::PayloadTooLarge {
                        size: disk_bytes.len(),
                        max: self.max_entry_bytes,
                    });
                }
                disk_bytes
            }
            BlobCompression::Zstd => {
                // Bounded streaming decompression prevents zip/zstd bomb OOMs on tampered blobs.
                let decoder = zstd::stream::Decoder::new(disk_bytes.as_slice())
                    .map_err(|e| StorageError::Compression(e.to_string()))?;
                let limit = self.max_entry_bytes as u64 + 1;
                let mut out = Vec::new();
                decoder
                    .take(limit)
                    .read_to_end(&mut out)
                    .map_err(|e| StorageError::Compression(e.to_string()))?;
                if out.len() > self.max_entry_bytes {
                    return Err(StorageError::PayloadTooLarge {
                        size: out.len(),
                        max: self.max_entry_bytes,
                    });
                }
                out
            }
        };

        let actual_blake3 = blake3_hex(&payload);
        if actual_blake3 != blob_hash {
            return Err(StorageError::IntegrityMismatch {
                blob_hash: blob_hash.to_owned(),
                expected: blob_hash.to_owned(),
                actual: actual_blake3,
            });
        }

        let actual_sha256 = sha256_hex(&payload);
        if actual_sha256 != expected_sha256 {
            return Err(StorageError::IntegrityMismatch {
                blob_hash: blob_hash.to_owned(),
                expected: expected_sha256.to_owned(),
                actual: actual_sha256,
            });
        }

        Ok(payload)
    }

    /// Remove a blob file from disk if present. Returns `true` if deleted.
    pub fn delete(&self, blob_hash: &str, compression: BlobCompression) -> StorageResult<bool> {
        let path = self.blob_path(blob_hash, compression)?;
        if path.exists() {
            fs::remove_file(&path)?;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    /// Check whether a blob file exists on disk.
    pub fn exists(&self, blob_hash: &str, compression: BlobCompression) -> StorageResult<bool> {
        Ok(self.blob_path(blob_hash, compression)?.exists())
    }

    /// Return the resolved filesystem path for a validated BLAKE3 hash and codec.
    pub fn blob_path(
        &self,
        blob_hash: &str,
        compression: BlobCompression,
    ) -> StorageResult<PathBuf> {
        validate_hash(blob_hash)?;
        let ext = match compression {
            BlobCompression::None => "bin",
            BlobCompression::Zstd => "zst",
        };
        let shard1 = &blob_hash[0..2];
        let shard2 = &blob_hash[2..4];
        Ok(self
            .root
            .join(shard1)
            .join(shard2)
            .join(format!("{blob_hash}.{ext}")))
    }

    /// Delete any blob files on disk whose hash is not in `live_hashes`.
    /// Also removes stale temporary files (`.tmp-*`) older than this run.
    /// Returns `(files_removed, bytes_reclaimed)`.
    pub fn garbage_collect(&self, live_hashes: &HashSet<String>) -> StorageResult<(usize, u64)> {
        let mut removed = 0usize;
        let mut reclaimed = 0u64;
        self.walk_files(&self.root, &mut |path| {
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                return Ok(());
            };
            if name.starts_with('.') && name.contains(".tmp-") {
                let meta = match fs::metadata(path) {
                    Ok(m) => m,
                    Err(_) => return Ok(()),
                };
                let is_stale = meta
                    .modified()
                    .ok()
                    .and_then(|mtime| SystemTime::now().duration_since(mtime).ok())
                    .is_some_and(|age| age >= STALE_TMP_MIN_AGE);
                if is_stale && fs::remove_file(path).is_ok() {
                    removed += 1;
                    reclaimed += meta.len();
                }
                return Ok(());
            }
            if let Some(stem) = path.file_stem().and_then(|s| s.to_str())
                && stem.len() == 64
                && !live_hashes.contains(stem)
            {
                let len = fs::metadata(path).map(|m| m.len()).unwrap_or(0);
                if fs::remove_file(path).is_ok() {
                    removed += 1;
                    reclaimed += len;
                }
            }
            Ok(())
        })?;
        Ok((removed, reclaimed))
    }

    /// Sum total on-disk bytes across all stored blob files.
    pub fn total_disk_bytes(&self) -> StorageResult<u64> {
        let mut total = 0u64;
        self.walk_files(&self.root, &mut |path| {
            if let Ok(meta) = fs::metadata(path) {
                total += meta.len();
            }
            Ok(())
        })?;
        Ok(total)
    }

    fn walk_files<F>(&self, dir: &Path, cb: &mut F) -> StorageResult<()>
    where
        F: FnMut(&Path) -> StorageResult<()>,
    {
        if !dir.exists() {
            return Ok(());
        }
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let path = entry.path();
            if path.is_dir() {
                self.walk_files(&path, cb)?;
            } else {
                cb(&path)?;
            }
        }
        Ok(())
    }
}

fn validate_hash(hash: &str) -> StorageResult<()> {
    if hash.len() != 64
        || !hash
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(StorageError::InvalidHash(hash.to_owned()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn stores_compresses_deduplicates_and_verifies_blob() {
        let dir = TempDir::new().expect("tempdir");
        let store = BlobStore::open(dir.path().join("blobs"), true, 3, 1024 * 1024).expect("open");

        let payload = "repeated json response payload ".repeat(100);
        let first = store.put(payload.as_bytes()).expect("put first");
        assert!(!first.deduplicated);
        assert_eq!(first.metadata.compression, BlobCompression::Zstd);
        assert!(first.metadata.stored_bytes < first.metadata.original_bytes);

        let second = store.put(payload.as_bytes()).expect("put second");
        assert!(second.deduplicated);
        assert_eq!(first.metadata.blob_hash, second.metadata.blob_hash);

        let read_back = store
            .get_verified(
                &first.metadata.blob_hash,
                first.metadata.compression,
                &first.metadata.blob_sha256,
            )
            .expect("get verified");
        assert_eq!(read_back, payload.as_bytes());
    }

    #[test]
    fn detects_corrupted_blob_on_disk() {
        let dir = TempDir::new().expect("tempdir");
        let store = BlobStore::open(dir.path().join("blobs"), false, 3, 1024 * 1024).expect("open");

        let stored = store.put(b"hello world immutable").expect("put");
        fs::write(&stored.path, b"corrupted payload bytes").expect("tamper");

        let err = store
            .get_verified(
                &stored.metadata.blob_hash,
                stored.metadata.compression,
                &stored.metadata.blob_sha256,
            )
            .expect_err("must detect corruption");
        assert!(matches!(err, StorageError::IntegrityMismatch { .. }));
    }

    #[test]
    fn rejects_path_traversal_hashes() {
        let dir = TempDir::new().expect("tempdir");
        let store = BlobStore::open(dir.path().join("blobs"), false, 3, 1024).expect("open");
        assert!(
            store
                .blob_path("../../etc/passwd", BlobCompression::None)
                .is_err()
        );
        let upper = "A".repeat(64);
        assert!(store.blob_path(&upper, BlobCompression::None).is_err());
    }

    #[test]
    fn rejects_decompression_exceeding_max_entry_bytes() {
        let dir = TempDir::new().expect("tempdir");
        let writer = BlobStore::open(dir.path().join("blobs"), true, 3, 16 * 1024).expect("open");
        let payload = vec![b'Z'; 4096];
        let stored = writer.put(&payload).expect("put");
        assert_eq!(stored.metadata.compression, BlobCompression::Zstd);

        // Re-open with smaller max_entry_bytes and ensure decompression stops cleanly.
        let strict_reader = BlobStore::open(dir.path().join("blobs"), true, 3, 512).expect("open");
        let err = strict_reader
            .get_verified(
                &stored.metadata.blob_hash,
                BlobCompression::Zstd,
                &stored.metadata.blob_sha256,
            )
            .expect_err("must reject oversized decompression");
        assert!(matches!(err, StorageError::PayloadTooLarge { .. }));
    }

    #[test]
    fn gc_skips_fresh_temp_files() {
        let dir = TempDir::new().expect("tempdir");
        let store = BlobStore::open(dir.path().join("blobs"), false, 3, 1024).expect("open");
        let fresh_tmp = dir.path().join("blobs").join(".active.tmp-123-456-0");
        fs::write(&fresh_tmp, b"in-flight write").expect("write tmp");

        let (removed, _) = store.garbage_collect(&HashSet::new()).expect("gc");
        assert_eq!(removed, 0);
        assert!(fresh_tmp.exists());
    }
}
