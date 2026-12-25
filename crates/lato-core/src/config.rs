//! TOML configuration loading, validation, defaults, and macOS-native path discovery.

use lato_cache::{DEFAULT_EXACT_TTL_SECS, DEFAULT_MAX_CACHE_BYTES, ExactCacheConfig};
use lato_security::create_secure_dir_all;
use lato_storage::{DatabaseConfig, JournalSyncMode, atomic_write_file};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use thiserror::Error;

/// Default maximum semantic cache age (7 days, reserved for M4).
pub const DEFAULT_SEMANTIC_TTL_SECS: u64 = 7 * 24 * 60 * 60;

/// Default maximum single cached response size (16 MiB).
pub const DEFAULT_MAX_ENTRY_BYTES: usize = 16 * 1024 * 1024;

/// Errors raised while loading, validating, or saving configuration.
#[derive(Debug, Error)]
pub enum ConfigError {
    /// Filesystem IO error.
    #[error("config IO error: {0}")]
    Io(#[from] std::io::Error),
    /// TOML parse error.
    #[error("invalid TOML config: {0}")]
    TomlParse(#[from] toml::de::Error),
    /// TOML serialization error.
    #[error("failed to serialize config: {0}")]
    TomlSerialize(#[from] toml::ser::Error),
    /// Storage error while writing config atomically.
    #[error("storage error: {0}")]
    Storage(#[from] lato_storage::StorageError),
    /// Permission error creating parent directories.
    #[error("permission error: {0}")]
    Permission(#[from] lato_security::PermissionError),
    /// Semantic validation failed.
    #[error("invalid configuration: {0}")]
    Validation(String),
}

/// Top-level LATO configuration.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct LatoConfig {
    /// Storage directory, database durability, and compression settings.
    pub storage: StorageConfig,
    /// Cache TTL and disk quota settings.
    pub cache: CacheConfig,
    /// Deterministic safety and bypass policies.
    pub policy: PolicyConfig,
    /// Background service and Unix Domain Socket IPC settings (M2+).
    pub service: ServiceConfig,
}

/// Background daemon and Unix Domain Socket IPC configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ServiceConfig {
    /// Unix Domain Socket path (must be owner-only, <= 103 bytes on macOS).
    pub socket_path: PathBuf,
    /// Maximum concurrent IPC client connections.
    pub max_concurrent_clients: usize,
    /// Per-request IPC read/write timeout in seconds.
    pub request_timeout_secs: u64,
}

impl Default for ServiceConfig {
    fn default() -> Self {
        Self {
            socket_path: default_socket_path(),
            max_concurrent_clients: 32,
            request_timeout_secs: 30,
        }
    }
}

/// Local storage configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct StorageConfig {
    /// Root directory for `lato.db` and `blobs/`.
    pub data_dir: PathBuf,
    /// Enable zstd compression for stored response blobs.
    pub compression_enabled: bool,
    /// zstd compression level (1..=19; default 3 for fast M4 throughput).
    pub zstd_level: i32,
    /// Maximum size of a single cached payload in bytes.
    pub max_entry_bytes: usize,
    /// SQLite synchronous durability mode.
    pub sync_mode: JournalSyncMode,
}

impl Default for StorageConfig {
    fn default() -> Self {
        Self {
            data_dir: default_data_dir(),
            compression_enabled: true,
            zstd_level: 3,
            max_entry_bytes: DEFAULT_MAX_ENTRY_BYTES,
            sync_mode: JournalSyncMode::Normal,
        }
    }
}

/// Cache sizing, TTL, and maintenance defaults.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct CacheConfig {
    /// Maximum total stored cache size in bytes (default: 10 GiB).
    pub max_cache_bytes: u64,
    /// Default exact cache entry age in seconds (default: 30 days).
    pub exact_ttl_secs: Option<u64>,
    /// Default semantic cache entry age in seconds (default: 7 days; M4+).
    pub semantic_ttl_secs: Option<u64>,
    /// Automatic cleanup interval in seconds (default: daily = 86400).
    pub cleanup_interval_secs: u64,
    /// Default logical namespace when none is specified.
    pub default_namespace: String,
}

impl Default for CacheConfig {
    fn default() -> Self {
        Self {
            max_cache_bytes: DEFAULT_MAX_CACHE_BYTES,
            exact_ttl_secs: Some(DEFAULT_EXACT_TTL_SECS),
            semantic_ttl_secs: Some(DEFAULT_SEMANTIC_TTL_SECS),
            cleanup_interval_secs: 24 * 60 * 60,
            default_namespace: "default".into(),
        }
    }
}

/// Safety and caching eligibility policies.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct PolicyConfig {
    /// Never persist requests or responses containing detected secrets (default: true).
    pub block_secrets: bool,
    /// Refuse to cache responses that execute or request tool calls by default (default: true).
    pub block_tool_execution: bool,
    /// Never cache personal/confidential flagged requests (default: true).
    pub block_sensitive_data: bool,
    /// Optional upper bound on `temperature` allowed for exact caching (`None` = allow any
    /// temperature as long as temperature is part of the cache key).
    pub max_cacheable_temperature: Option<f64>,
    /// Telemetry is strictly disabled by default.
    pub telemetry_enabled: bool,
}

impl Default for PolicyConfig {
    fn default() -> Self {
        Self {
            block_secrets: true,
            block_tool_execution: true,
            block_sensitive_data: true,
            max_cacheable_temperature: None,
            telemetry_enabled: false,
        }
    }
}

impl LatoConfig {
    /// Load configuration from `path`, returning defaults if the file does not exist.
    pub fn load_or_default(path: &Path) -> Result<Self, ConfigError> {
        if !path.exists() {
            let cfg = Self::default();
            cfg.validate()?;
            return Ok(cfg);
        }
        let raw = fs::read_to_string(path)?;
        let cfg: Self = toml::from_str(&raw)?;
        cfg.validate()?;
        Ok(cfg)
    }

    /// Persist configuration atomically with owner-only `0600` permissions.
    pub fn save(&self, path: &Path) -> Result<(), ConfigError> {
        self.validate()?;
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            create_secure_dir_all(parent)?;
        }
        let serialized = toml::to_string_pretty(self)?;
        atomic_write_file(path, serialized.as_bytes())?;
        Ok(())
    }

    /// Validate invariants across storage, cache, and policy settings.
    pub fn validate(&self) -> Result<(), ConfigError> {
        if self.storage.data_dir.as_os_str().is_empty() {
            return Err(ConfigError::Validation(
                "storage.data_dir cannot be empty".into(),
            ));
        }
        if !(1..=19).contains(&self.storage.zstd_level) {
            return Err(ConfigError::Validation(
                "storage.zstd_level must be between 1 and 19".into(),
            ));
        }
        if self.storage.max_entry_bytes == 0 {
            return Err(ConfigError::Validation(
                "storage.max_entry_bytes must be > 0".into(),
            ));
        }
        if self.cache.max_cache_bytes == 0 {
            return Err(ConfigError::Validation(
                "cache.max_cache_bytes must be > 0".into(),
            ));
        }
        if self.cache.default_namespace.trim().is_empty() {
            return Err(ConfigError::Validation(
                "cache.default_namespace cannot be empty".into(),
            ));
        }
        if let Some(t) = self.policy.max_cacheable_temperature
            && (!t.is_finite() || !(0.0..=2.0).contains(&t))
        {
            return Err(ConfigError::Validation(
                "policy.max_cacheable_temperature must be finite and in 0.0..=2.0".into(),
            ));
        }
        if self.service.socket_path.as_os_str().is_empty() {
            return Err(ConfigError::Validation(
                "service.socket_path cannot be empty".into(),
            ));
        }
        if self.service.max_concurrent_clients == 0 {
            return Err(ConfigError::Validation(
                "service.max_concurrent_clients must be > 0".into(),
            ));
        }
        if self.service.request_timeout_secs == 0 {
            return Err(ConfigError::Validation(
                "service.request_timeout_secs must be > 0".into(),
            ));
        }
        Ok(())
    }

    /// Path to the SQLite database file inside `data_dir`.
    pub fn db_path(&self) -> PathBuf {
        self.storage.data_dir.join("lato.db")
    }

    /// Path to the content-addressed blob storage root inside `data_dir`.
    pub fn blobs_dir(&self) -> PathBuf {
        self.storage.data_dir.join("blobs")
    }

    /// Convert to `DatabaseConfig`.
    pub fn database_config(&self) -> DatabaseConfig {
        let mut db_cfg = DatabaseConfig::new(self.db_path());
        db_cfg.sync_mode = self.storage.sync_mode;
        db_cfg
    }

    /// Convert to `ExactCacheConfig`.
    pub fn exact_cache_config(&self) -> ExactCacheConfig {
        ExactCacheConfig {
            default_ttl_secs: self.cache.exact_ttl_secs,
            max_cache_bytes: self.cache.max_cache_bytes,
        }
    }

    /// Override `data_dir` (useful for tests and CLI `--data-dir`).
    pub fn with_data_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.storage.data_dir = dir.into();
        self
    }
}

/// Platform-native default data directory.
/// On macOS: `~/Library/Application Support/LATO`.
pub fn default_data_dir() -> PathBuf {
    if let Some(dir) = dirs::data_local_dir() {
        dir.join("LATO")
    } else {
        PathBuf::from(".lato-data")
    }
}

/// Platform-native default configuration file path.
/// On macOS: `~/Library/Application Support/LATO/config.toml`.
pub fn default_config_path() -> PathBuf {
    if let Some(dir) = dirs::config_dir() {
        dir.join("LATO").join("config.toml")
    } else {
        PathBuf::from("lato.toml")
    }
}

/// Platform-native default Unix Domain Socket path for `lato-service`.
/// On macOS: `~/Library/Application Support/LATO/run/lato.sock`.
pub fn default_socket_path() -> PathBuf {
    default_data_dir().join("run").join("lato.sock")
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn roundtrips_config_toml_and_validates() {
        let dir = TempDir::new().expect("tempdir");
        let path = dir.path().join("config.toml");
        let cfg = LatoConfig::default().with_data_dir(dir.path().join("data"));
        assert!(!cfg.policy.telemetry_enabled);
        assert!(cfg.policy.block_secrets);
        assert_eq!(cfg.cache.max_cache_bytes, DEFAULT_MAX_CACHE_BYTES);

        cfg.save(&path).expect("save");
        let loaded = LatoConfig::load_or_default(&path).expect("load");
        assert_eq!(loaded.storage.data_dir, cfg.storage.data_dir);
        assert_eq!(loaded.cache.exact_ttl_secs, cfg.cache.exact_ttl_secs);
    }

    #[test]
    fn rejects_invalid_zstd_level() {
        let mut cfg = LatoConfig::default();
        cfg.storage.zstd_level = 99;
        assert!(cfg.validate().is_err());
    }
}
