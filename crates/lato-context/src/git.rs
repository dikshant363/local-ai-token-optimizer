//! Safe Git repository discovery and diff helpers using explicit argv (no shell).

use crate::{ContextError, ContextResult};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Discovered Git repository metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoInfo {
    /// Canonical repository root path.
    pub root: PathBuf,
    /// Current `HEAD` commit hash, if any commits exist.
    pub head_commit: Option<String>,
    /// Current branch name, if not detached.
    pub branch: Option<String>,
}

/// A file modified relative to a Git reference.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangedFile {
    /// Git status code (`A`, `M`, `D`, `R`, etc.).
    pub status: String,
    /// Repository-relative path.
    pub rel_path: String,
}

/// Validate a Git revision argument against flag injection (rejects leading `-` or NUL).
fn validate_git_ref(git_ref: &str) -> ContextResult<()> {
    let trimmed = git_ref.trim();
    if trimmed.is_empty() || trimmed.starts_with('-') || trimmed.contains('\0') {
        return Err(ContextError::InvalidArgument(format!(
            "unsafe git reference: {git_ref}"
        )));
    }
    Ok(())
}

/// Discover the Git repository containing `path`, returning `Ok(None)` if not inside a repo.
pub fn discover_repo(path: &Path) -> ContextResult<Option<RepoInfo>> {
    let output = Command::new("git")
        .arg("-C")
        .arg(path)
        .args(["rev-parse", "--show-toplevel"])
        .output();
    let Ok(out) = output else {
        return Ok(None);
    };
    if !out.status.success() {
        return Ok(None);
    }
    let root_str = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    if root_str.is_empty() {
        return Ok(None);
    }
    let root = PathBuf::from(root_str);
    let head_commit = run_git_trimmed(&root, &["rev-parse", "HEAD"]);
    let branch =
        run_git_trimmed(&root, &["rev-parse", "--abbrev-ref", "HEAD"]).filter(|b| b != "HEAD");

    Ok(Some(RepoInfo {
        root,
        head_commit,
        branch,
    }))
}

/// List tracked and untracked non-ignored files in a Git repository using `.gitignore`.
pub(crate) fn list_git_files(repo_root: &Path) -> ContextResult<Vec<PathBuf>> {
    let out = Command::new("git")
        .arg("-C")
        .arg(repo_root)
        .args([
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
        ])
        .output()?;
    if !out.status.success() {
        return Err(ContextError::Git(
            String::from_utf8_lossy(&out.stderr).trim().to_owned(),
        ));
    }
    let mut files = Vec::new();
    for entry in out.stdout.split(|&b| b == 0) {
        if entry.is_empty() {
            continue;
        }
        let rel = String::from_utf8_lossy(entry).into_owned();
        files.push(PathBuf::from(rel));
    }
    Ok(files)
}

/// Return files changed relative to `base_ref` (e.g. `"HEAD"` or `"main"`).
pub fn git_diff_files(repo_root: &Path, base_ref: &str) -> ContextResult<Vec<ChangedFile>> {
    validate_git_ref(base_ref)?;
    let out = Command::new("git")
        .arg("-C")
        .arg(repo_root)
        .args(["diff", "--name-status", base_ref, "--"])
        .output()?;
    if !out.status.success() {
        return Err(ContextError::Git(
            String::from_utf8_lossy(&out.stderr).trim().to_owned(),
        ));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut changed = Vec::new();
    for line in text.lines() {
        let mut parts = line.split('\t');
        let Some(status) = parts.next() else {
            continue;
        };
        let Some(path) = parts.next_back() else {
            continue;
        };
        changed.push(ChangedFile {
            status: status.to_owned(),
            rel_path: path.to_owned(),
        });
    }
    Ok(changed)
}

/// Return a bounded, secret-redacted unified diff relative to `base_ref`.
pub fn git_diff_text(repo_root: &Path, base_ref: &str, max_bytes: usize) -> ContextResult<String> {
    validate_git_ref(base_ref)?;
    let out = Command::new("git")
        .arg("-C")
        .arg(repo_root)
        .args(["diff", "--no-color", base_ref, "--"])
        .output()?;
    if !out.status.success() {
        return Err(ContextError::Git(
            String::from_utf8_lossy(&out.stderr).trim().to_owned(),
        ));
    }
    let slice = if out.stdout.len() > max_bytes {
        &out.stdout[..max_bytes]
    } else {
        &out.stdout
    };
    let text = String::from_utf8_lossy(slice);
    Ok(lato_security::redact_secrets(&text))
}

fn run_git_trimmed(repo_root: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(repo_root)
        .args(args)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let val = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    if val.is_empty() { None } else { Some(val) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_flag_injection_git_refs() {
        assert!(validate_git_ref("--exec=rm").is_err());
        assert!(validate_git_ref("-p").is_err());
        assert!(validate_git_ref("").is_err());
        assert!(validate_git_ref("HEAD").is_ok());
        assert!(validate_git_ref("main").is_ok());
    }
}
