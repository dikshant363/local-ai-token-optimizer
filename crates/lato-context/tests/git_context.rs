use lato_context::{
    ContextIndexer, ScanConfig, discover_repo, git_diff_files, git_diff_text, summarize_repo,
};
use lato_storage::{Database, DatabaseConfig};
use std::process::Command;
use tempfile::TempDir;

fn git(dir: &std::path::Path, args: &[&str]) {
    let status = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .status()
        .expect("run git");
    assert!(status.success(), "git {:?} failed", args);
}

#[test]
fn git_repo_discovery_gitignore_diff_redaction_and_incremental_index() {
    let work = TempDir::new().expect("work dir");
    let repo = work.path().join("myrepo");
    std::fs::create_dir_all(repo.join("src")).expect("mkdir");

    git(&repo, &["init"]);
    git(&repo, &["config", "user.email", "test@example.com"]);
    git(&repo, &["config", "user.name", "LATO Test"]);

    std::fs::write(repo.join(".gitignore"), "ignored_dir/\n*.log\n").expect("gitignore");
    std::fs::create_dir_all(repo.join("ignored_dir")).expect("mkdir ignored");
    std::fs::write(repo.join("ignored_dir/skip.rs"), "pub fn ignored() {}\n").expect("skip");
    std::fs::write(repo.join("debug.log"), "noise").expect("log");
    std::fs::write(
        repo.join("src/app.rs"),
        "pub fn boot() -> &'static str { \"ok\" }\n",
    )
    .expect("app");
    std::fs::write(repo.join("src/stay.rs"), "pub struct StableConfig;\n").expect("stay");

    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-m", "initial"]);

    let info = discover_repo(&repo)
        .expect("discover")
        .expect("is git repo");
    assert!(info.head_commit.is_some());

    let db = Database::open(&DatabaseConfig::new(work.path().join("lato.db"))).expect("db");
    let indexer = ContextIndexer::new(db.clone(), ScanConfig::default());

    let r1 = indexer.index_repository(&repo).expect("index 1");
    assert_eq!(r1.files_added, 3); // .gitignore, src/app.rs, src/stay.rs (ignored_dir & *.log excluded)
    assert_eq!(r1.files_unchanged, 0);

    // Zero unchanged files re-indexed!
    let r2 = indexer.index_repository(&repo).expect("index 2");
    assert_eq!(r2.files_added, 0);
    assert_eq!(r2.files_updated, 0);
    assert_eq!(r2.files_unchanged, 3);
    assert_eq!(r2.chunks_written, 0);

    // Modify one file containing a secret token — diff must redact it, indexer must drop it.
    std::fs::write(
        repo.join("src/app.rs"),
        "pub fn boot() -> &'static str { \"sk-proj-1234567890abcdefghijklmnop\" }\n",
    )
    .expect("modify");

    let changed = git_diff_files(&repo, "HEAD").expect("diff files");
    assert_eq!(changed.len(), 1);
    assert_eq!(changed[0].rel_path, "src/app.rs");

    let diff = git_diff_text(&repo, "HEAD", 8192).expect("diff text");
    assert!(!diff.contains("sk-proj-1234567890abcdefghijklmnop"));
    assert!(diff.contains("[REDACTED:openai_api_key]"));

    let r3 = indexer.index_repository(&repo).expect("index 3");
    assert_eq!(r3.skipped_secrets, 1);
    assert_eq!(r3.files_unchanged, 2); // .gitignore and src/stay.rs untouched
    assert_eq!(r3.files_removed, 1); // src/app.rs removed because it now contains a secret

    let summary = summarize_repo(&db, &repo)
        .expect("summary")
        .expect("exists");
    assert_eq!(summary.total_files, 2);
}
