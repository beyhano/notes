use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use notes_core::{
    CoreError, GitSync, parse_ahead_behind, parse_branch, sanitize_remote, truncate_stderr,
};

static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        let id = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "notes-sync-{}-{}-{}",
            std::process::id(),
            label,
            id
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn git_available() -> bool {
    Command::new("git")
        .arg("--version")
        .output()
        .map(|output| output.status.success())
        .unwrap_or(false)
}

fn git_env(command: &mut Command) -> &mut Command {
    command.env("GIT_TERMINAL_PROMPT", "0")
}

fn test_git(dir: &Path, args: &[&str]) -> std::process::Output {
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "user.name=Notes",
            "-c",
            "user.email=notes@localhost",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args);
    git_env(&mut command).output().unwrap()
}

fn run_git_ok(dir: &Path, args: &[&str]) -> String {
    let output = test_git(dir, args);
    assert!(
        output.status.success(),
        "git {args:?} failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn init_bare_remote(path: &Path) {
    let mut command = Command::new("git");
    command
        .args(["-c", "init.defaultBranch=main", "init", "--bare", "--quiet"])
        .arg(path);
    let status = git_env(&mut command).status().unwrap();
    assert!(status.success(), "git init --bare failed");
}

fn clone_main(remote: &Path, dest: &Path) {
    let mut command = Command::new("git");
    command
        .arg("clone")
        .arg("--quiet")
        .arg("-b")
        .arg("main")
        .arg(remote)
        .arg(dest);
    let status = git_env(&mut command).status().unwrap();
    assert!(status.success(), "git clone failed");
}

fn remote_text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

#[test]
fn helpers_are_pure_and_re_exported() {
    assert_eq!(
        sanitize_remote("https://user:token@host/x"),
        "https://host/x"
    );
    assert_eq!(parse_ahead_behind("4\t7\n"), (7, 4));
    assert_eq!(parse_branch("main\n"), Some("main".to_string()));
    assert_eq!(truncate_stderr("  abcdef  ", 4), "abc…");
}

#[test]
fn configure_and_sync_pushes_then_second_workspace_pulls() {
    if !git_available() {
        eprintln!("skipping: git not available");
        return;
    }
    let base = TempDir::new("push-pull");
    let remote_dir = base.path().join("remote.git");
    init_bare_remote(&remote_dir);
    let remote = remote_text(&remote_dir);

    let a_dir = base.path().join("a");
    fs::create_dir_all(&a_dir).unwrap();
    let a = GitSync::new(&a_dir);
    a.configure_remote(&remote, Some("main")).unwrap();
    let status = a.status().unwrap();
    assert!(status.is_repo);
    assert_eq!(status.branch.as_deref(), Some("main"));
    assert_eq!(status.remote.as_deref(), Some(remote.as_str()));
    assert!(!status.dirty);
    assert_eq!(status.ahead, 0);
    assert_eq!(status.behind, 0);

    fs::write(a_dir.join("note.md"), "hello from a\n").unwrap();
    assert!(a.status().unwrap().dirty);

    let first = a
        .sync_now(&remote, Some("main"), "Notes sync test")
        .unwrap();
    assert_eq!(
        first,
        notes_core::SyncOutcome {
            committed: true,
            pulled: false,
            pushed: true,
        }
    );
    let status = a.status().unwrap();
    assert!(!status.dirty);
    assert_eq!(status.ahead, 0);
    assert_eq!(status.behind, 0);

    // Second workspace starts empty and pulls the remote branch on first sync.
    let b_dir = base.path().join("b");
    fs::create_dir_all(&b_dir).unwrap();
    let b = GitSync::new(&b_dir);
    b.configure_remote(&remote, Some("main")).unwrap();
    let pulled = b
        .sync_now(&remote, Some("main"), "Notes sync test")
        .unwrap();
    assert_eq!(
        pulled,
        notes_core::SyncOutcome {
            committed: false,
            pulled: true,
            pushed: false,
        }
    );
    assert_eq!(
        fs::read_to_string(b_dir.join("note.md")).unwrap(),
        "hello from a\n"
    );

    // B commits and pushes a new file.
    fs::write(b_dir.join("other.md"), "from b\n").unwrap();
    let from_b = b
        .sync_now(&remote, Some("main"), "Notes sync test")
        .unwrap();
    assert_eq!(
        from_b,
        notes_core::SyncOutcome {
            committed: true,
            pulled: false,
            pushed: true,
        }
    );

    // A has a local change while the remote moved; A commits then rebases.
    fs::write(a_dir.join("note.md"), "hello from a, edited\n").unwrap();
    fs::write(a_dir.join("local.md"), "local only\n").unwrap();
    let rebased = a
        .sync_now(&remote, Some("main"), "Notes sync test")
        .unwrap();
    assert_eq!(
        rebased,
        notes_core::SyncOutcome {
            committed: true,
            pulled: true,
            pushed: true,
        }
    );
    assert_eq!(
        fs::read_to_string(a_dir.join("note.md")).unwrap(),
        "hello from a, edited\n"
    );
    assert_eq!(
        fs::read_to_string(a_dir.join("other.md")).unwrap(),
        "from b\n"
    );
    assert_eq!(
        fs::read_to_string(a_dir.join("local.md")).unwrap(),
        "local only\n"
    );
    let log = run_git_ok(&a_dir, &["log", "--format=%s"]);
    assert!(log.lines().any(|line| line == "Notes sync test"));
    assert_eq!(a.status().unwrap().ahead, 0);
    assert_eq!(a.status().unwrap().behind, 0);
}

#[test]
fn dirty_workspace_commits_once_and_clean_sync_is_noop() {
    if !git_available() {
        eprintln!("skipping: git not available");
        return;
    }
    let base = TempDir::new("noop");
    let remote_dir = base.path().join("remote.git");
    init_bare_remote(&remote_dir);
    let remote = remote_text(&remote_dir);

    let work = base.path().join("work");
    fs::create_dir_all(&work).unwrap();
    let sync = GitSync::new(&work);
    sync.configure_remote(&remote, Some("main")).unwrap();

    fs::write(work.join("todo.md"), "- task\n").unwrap();
    let first = sync.sync_now(&remote, Some("main"), "Notes sync").unwrap();
    assert!(first.committed && first.pushed);

    let second = sync.sync_now(&remote, Some("main"), "Notes sync").unwrap();
    assert_eq!(
        second,
        notes_core::SyncOutcome {
            committed: false,
            pulled: false,
            pushed: false,
        }
    );
    let count = run_git_ok(&work, &["rev-list", "--count", "HEAD"]);
    assert_eq!(count.trim(), "1");
    assert!(!sync.status().unwrap().dirty);
}

#[test]
fn unborn_repo_without_configured_branch_uses_main() {
    if !git_available() {
        eprintln!("skipping: git not available");
        return;
    }
    let base = TempDir::new("default-main");
    let remote_dir = base.path().join("remote.git");
    init_bare_remote(&remote_dir);
    let remote = remote_text(&remote_dir);

    let work = base.path().join("work");
    fs::create_dir_all(&work).unwrap();
    let sync = GitSync::new(&work);
    sync.configure_remote(&remote, None).unwrap();
    fs::write(work.join("note.md"), "content\n").unwrap();
    let outcome = sync.sync_now(&remote, None, "Notes sync").unwrap();
    assert_eq!(
        outcome,
        notes_core::SyncOutcome {
            committed: true,
            pulled: false,
            pushed: true,
        }
    );
    assert_eq!(
        run_git_ok(&work, &["rev-parse", "--abbrev-ref", "HEAD"]).trim(),
        "main"
    );
    assert!(
        !run_git_ok(&work, &["ls-remote", "--heads", "origin", "main"])
            .trim()
            .is_empty()
    );
    let status = sync.status().unwrap();
    assert_eq!(status.branch.as_deref(), Some("main"));
}

#[test]
fn conflict_aborts_rebase_and_preserves_local_changes() {
    if !git_available() {
        eprintln!("skipping: git not available");
        return;
    }
    let base = TempDir::new("conflict");
    let remote_dir = base.path().join("remote.git");
    init_bare_remote(&remote_dir);
    let remote = remote_text(&remote_dir);

    let a_dir = base.path().join("a");
    fs::create_dir_all(&a_dir).unwrap();
    let a = GitSync::new(&a_dir);
    a.configure_remote(&remote, Some("main")).unwrap();
    fs::write(a_dir.join("note.md"), "base\n").unwrap();
    a.sync_now(&remote, Some("main"), "base").unwrap();

    let b_dir = base.path().join("b");
    clone_main(&remote_dir, &b_dir);
    let b = GitSync::new(&b_dir);
    fs::write(b_dir.join("note.md"), "from b\n").unwrap();
    b.sync_now(&remote, Some("main"), "from b").unwrap();

    fs::write(a_dir.join("note.md"), "from a local\n").unwrap();
    let err = a.sync_now(&remote, Some("main"), "from a").unwrap_err();
    let message = err.to_string();
    assert!(
        message.contains("conflict") || message.contains("rebase"),
        "unexpected error: {message}"
    );
    assert!(message.len() < 900, "error not bounded: {message}");

    assert_eq!(
        fs::read_to_string(a_dir.join("note.md")).unwrap(),
        "from a local\n"
    );
    assert!(!a_dir.join(".git").join("rebase-merge").exists());
    assert!(!a_dir.join(".git").join("rebase-apply").exists());
    assert_eq!(
        run_git_ok(&a_dir, &["rev-parse", "--abbrev-ref", "HEAD"]).trim(),
        "main"
    );
    let status = run_git_ok(&a_dir, &["status", "--porcelain"]);
    assert_eq!(status.trim(), "");
    let commits = run_git_ok(&a_dir, &["rev-list", "--count", "HEAD"]);
    assert_eq!(commits.trim(), "2");
    assert_eq!(
        run_git_ok(&a_dir, &["show", "HEAD:note.md"]).trim(),
        "from a local"
    );
}

#[test]
fn status_reports_repo_branch_remote_dirty_ahead_and_behind() {
    if !git_available() {
        eprintln!("skipping: git not available");
        return;
    }
    let base = TempDir::new("status");
    let plain = base.path().join("plain");
    fs::create_dir_all(&plain).unwrap();
    let plain_status = GitSync::new(&plain).status().unwrap();
    assert!(!plain_status.is_repo);
    assert_eq!(plain_status.branch, None);
    assert_eq!(plain_status.remote, None);
    assert!(!plain_status.dirty);
    assert_eq!(plain_status.ahead, 0);
    assert_eq!(plain_status.behind, 0);

    let remote_dir = base.path().join("remote.git");
    init_bare_remote(&remote_dir);
    let remote = remote_text(&remote_dir);

    let a_dir = base.path().join("a");
    fs::create_dir_all(&a_dir).unwrap();
    let a = GitSync::new(&a_dir);
    a.configure_remote(&remote, Some("main")).unwrap();
    let status = a.status().unwrap();
    assert!(status.is_repo);
    assert_eq!(status.branch.as_deref(), Some("main"));
    assert_eq!(status.remote.as_deref(), Some(remote.as_str()));
    assert!(!status.dirty);

    fs::write(a_dir.join("first.md"), "one\n").unwrap();
    assert!(a.status().unwrap().dirty);
    a.sync_now(&remote, Some("main"), "first").unwrap();
    assert!(!a.status().unwrap().dirty);

    fs::write(a_dir.join("second.md"), "two\n").unwrap();
    run_git_ok(&a_dir, &["add", "-A"]);
    run_git_ok(&a_dir, &["commit", "-q", "-m", "local only"]);
    let ahead = a.status().unwrap();
    assert_eq!(ahead.ahead, 1);
    assert_eq!(ahead.behind, 0);
    assert!(!ahead.dirty);

    let push = a.sync_now(&remote, Some("main"), "unused").unwrap();
    assert_eq!(
        push,
        notes_core::SyncOutcome {
            committed: false,
            pulled: false,
            pushed: true,
        }
    );
    assert_eq!(a.status().unwrap().ahead, 0);

    let b_dir = base.path().join("b");
    clone_main(&remote_dir, &b_dir);
    fs::write(b_dir.join("third.md"), "three\n").unwrap();
    run_git_ok(&b_dir, &["add", "-A"]);
    run_git_ok(&b_dir, &["commit", "-q", "-m", "remote change"]);
    run_git_ok(&b_dir, &["push", "-q", "origin", "main"]);
    run_git_ok(&a_dir, &["fetch", "-q", "origin"]);

    let behind = a.status().unwrap();
    assert_eq!(behind.ahead, 0);
    assert_eq!(behind.behind, 1);
}

#[test]
fn configure_rejects_empty_url_and_sanitizes_credentials() {
    if !git_available() {
        eprintln!("skipping: git not available");
        return;
    }
    let base = TempDir::new("configure");
    let work = base.path().join("work");
    fs::create_dir_all(&work).unwrap();
    let sync = GitSync::new(&work);

    assert!(sync.configure_remote("", None).is_err());
    assert!(sync.configure_remote("   ", Some("main")).is_err());

    let bad = "https://user:secret@example.invalid/repo.git\nbad";
    let err = sync.configure_remote(bad, None).unwrap_err();
    let message = err.to_string();
    assert!(!message.contains("secret"), "credential leaked: {message}");
    assert!(!message.contains("user:"), "credential leaked: {message}");
    assert!(
        message.contains("example.invalid"),
        "missing host: {message}"
    );

    // Embedded credentials are rejected and never written into `.git/config`.
    let credential_url = "https://user:secret@example.invalid/repo.git";
    let err = sync
        .configure_remote(credential_url, Some("main"))
        .unwrap_err();
    let message = err.to_string();
    assert!(!message.contains("secret"), "credential leaked: {message}");
    assert!(!message.contains("user:"), "credential leaked: {message}");
    assert!(
        message.contains("example.invalid"),
        "missing host: {message}"
    );
    assert!(message.contains("credential"), "missing hint: {message}");
    let token_url = "https://ghp_secret_token@example.invalid/repo.git";
    let token_err = sync.configure_remote(token_url, None).unwrap_err();
    assert!(!token_err.to_string().contains("ghp_secret_token"));
    assert!(!work.join(".git").exists());

    // Configuring a plain HTTPS remote is offline-only: no network contact.
    sync.configure_remote("https://example.invalid/repo.git", Some("main"))
        .unwrap();
    let status = sync.status().unwrap();
    assert!(status.is_repo);
    assert_eq!(
        status.remote.as_deref(),
        Some("https://example.invalid/repo.git")
    );

    // Reconfiguring updates the existing origin URL.
    sync.configure_remote("/tmp/other-remote.git", Some("main"))
        .unwrap();
    assert_eq!(
        sync.status().unwrap().remote.as_deref(),
        Some("/tmp/other-remote.git")
    );
    assert_eq!(sync.status().unwrap().branch.as_deref(), Some("main"));
}

#[test]
fn missing_git_executable_reports_clear_error() {
    let base = TempDir::new("missing-git");
    let work = base.path().join("work");
    fs::create_dir_all(&work).unwrap();
    let sync = GitSync::with_git(&work, "notes-git-missing-binary-xyz");

    let status_err = sync.status().unwrap_err();
    assert!(matches!(status_err, CoreError::GitToolMissing(_)));
    let message = status_err.to_string();
    assert!(message.contains("notes-git-missing-binary-xyz"));
    assert!(message.contains("missing"));

    let configure_err = sync.configure_remote("/tmp/remote.git", None).unwrap_err();
    assert!(matches!(configure_err, CoreError::GitToolMissing(_)));

    let sync_err = sync.sync_now("/tmp/remote.git", None, "msg").unwrap_err();
    assert!(matches!(sync_err, CoreError::GitToolMissing(_)));
}
