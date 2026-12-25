//! Security primitives for LATO: secret detection, log redaction, and safe filesystem permissions.

pub mod credentials;
pub mod permissions;
pub mod redaction;

pub use permissions::{
    PermissionError, create_secure_dir_all, ensure_file_mode_0600, is_owner_only_dir,
    is_owner_only_file, set_dir_mode_0700, set_file_mode_0600,
};
pub use redaction::{SecretFinding, SecretKind, contains_secrets, detect_secrets, redact_secrets};
