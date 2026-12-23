//! Optional Git-based workspace sync using the system `git` executable.
//!
//! Every operation is explicit and runs `git -C <workspace>` with
//! `GIT_TERMINAL_PROMPT=0`; the app never prompts for authentication, never
//! stores credentials, and never invokes a shell. When a remote requires
//! authentication, the system Git credential helper or SSH agent handles it.
//! History-rewriting or destructive operations (force-push, hard reset) are
//! never issued; a conflicting rebase is aborted so local commits and files
//! stay intact.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread::JoinHandle;

use crate::error::{CoreError, Result};

/// Maximum characters retained in a user-facing Git failure message.
pub const MAX_GIT_ERROR_CHARS: usize = 500;

/// Maximum bytes retained per output stream from a Git command.
const MAX_GIT_OUTPUT_BYTES: usize = 64 * 1024;

const COMMIT_NAME: &str = "user.name=Notes";
const COMMIT_EMAIL: &str = "user.email=notes@localhost";

/// Status of a workspace's Git repository for optional sync.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncStatus {
    pub is_repo: bool,
    pub branch: Option<String>,
    pub remote: Option<String>,
    pub dirty: bool,
    pub ahead: usize,
    pub behind: usize,
}

/// Result flags for one explicit sync run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SyncOutcome {
    pub committed: bool,
    pub pulled: bool,
    pub pushed: bool,
}

/// Git-backed sync helper rooted at a workspace directory.
#[derive(Debug, Clone)]
pub struct GitSync {
    root: PathBuf,
    git: String,
}

struct GitOutput {
    success: bool,
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

impl GitSync {
    /// Creates a sync helper using the `git` executable found on `PATH`.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            git: "git".to_string(),
        }
    }

    /// Creates a sync helper with an explicit Git executable (for tests).
    pub fn with_git(root: impl Into<PathBuf>, executable: impl Into<String>) -> Self {
        Self {
            root: root.into(),
            git: executable.into(),
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn run_git(&self, args: &[&str]) -> Result<GitOutput> {
        let mut child = Command::new(&self.git)
            .arg("-C")
            .arg(&self.root)
            .args(args)
            .env("GIT_TERMINAL_PROMPT", "0")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|err| self.spawn_error(err))?;

        let stdout_reader = match spawn_limited_reader(child.stdout.take()) {
            Ok(reader) => reader,
            Err(err) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(CoreError::Sync(format!("could not read Git output: {err}")));
            }
        };
        let stderr_reader = match spawn_limited_reader(child.stderr.take()) {
            Ok(reader) => reader,
            Err(err) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(CoreError::Sync(format!("could not read Git output: {err}")));
            }
        };

        let status = child
            .wait()
            .map_err(|err| CoreError::Sync(format!("could not wait for Git: {err}")))?;
        let stdout = join_reader(stdout_reader);
        let stderr = join_reader(stderr_reader);
        Ok(GitOutput {
            success: status.success(),
            code: status.code(),
            stdout,
            stderr,
        })
    }

    fn spawn_error(&self, err: std::io::Error) -> CoreError {
        match err.kind() {
            std::io::ErrorKind::NotFound => CoreError::GitToolMissing(self.git.clone()),
            _ => CoreError::Sync(format!(
                "could not run Git ({}): {err}",
                truncate_stderr(&sanitize_remote(&self.git), 80)
            )),
        }
    }

    fn failure(&self, context: &str, output: &GitOutput) -> CoreError {
        CoreError::Sync(format!("{context}: {}", failure_detail(output)))
    }

    fn is_repo(&self) -> Result<bool> {
        let out = self.run_git(&["rev-parse", "--is-inside-work-tree"])?;
        Ok(out.success && out.stdout.trim() == "true")
    }

    fn has_head(&self) -> Result<bool> {
        let out = self.run_git(&["rev-parse", "--verify", "--quiet", "HEAD"])?;
        Ok(out.success)
    }

    fn head_sha(&self) -> Result<Option<String>> {
        let out = self.run_git(&["rev-parse", "--verify", "HEAD"])?;
        if !out.success {
            return Ok(None);
        }
        let sha = out.stdout.trim();
        if sha.is_empty() {
            Ok(None)
        } else {
            Ok(Some(sha.to_string()))
        }
    }

    fn current_branch(&self) -> Result<Option<String>> {
        let out = self.run_git(&["rev-parse", "--abbrev-ref", "HEAD"])?;
        if out.success
            && let Some(branch) = parse_branch(&out.stdout)
        {
            return Ok(Some(branch));
        }
        let symbolic = self.run_git(&["symbolic-ref", "--short", "HEAD"])?;
        if symbolic.success
            && let Some(branch) = parse_branch(&symbolic.stdout)
        {
            return Ok(Some(branch));
        }
        Ok(None)
    }

    fn has_staged_changes(&self) -> Result<bool> {
        let out = self.run_git(&["diff", "--cached", "--quiet"])?;
        if out.success {
            return Ok(false);
        }
        if out.code == Some(1) {
            return Ok(true);
        }
        // Unborn HEAD or another unusual index state: fall back to porcelain.
        let status = self.run_git(&["status", "--porcelain"])?;
        if !status.success {
            return Err(self.failure("could not inspect Git changes", &out));
        }
        Ok(!status.stdout.trim().is_empty())
    }

    /// Ensures `branch` is the checked-out branch (or the unborn HEAD branch).
    fn ensure_branch(&self, branch: &str, has_head: bool) -> Result<()> {
        if !has_head {
            let check = self.run_git(&["check-ref-format", "--branch", branch])?;
            if !check.success {
                return Err(self.failure("invalid sync branch", &check));
            }
            let target = format!("refs/heads/{branch}");
            let symbolic = self.run_git(&["symbolic-ref", "HEAD", &target])?;
            if !symbolic.success {
                return Err(self.failure("could not set sync branch", &symbolic));
            }
            return Ok(());
        }
        if self.current_branch()?.as_deref() == Some(branch) {
            return Ok(());
        }
        let reference = format!("refs/heads/{branch}");
        let exists = self.run_git(&["show-ref", "--verify", "--quiet", &reference])?;
        let checkout = if exists.success {
            self.run_git(&["checkout", "--quiet", branch])?
        } else {
            self.run_git(&["checkout", "--quiet", "-b", branch])?
        };
        if !checkout.success {
            return Err(self.failure("could not switch sync branch", &checkout));
        }
        Ok(())
    }

    /// Reads the repository status. A directory that is not a Git work tree
    /// returns `is_repo: false` instead of an error.
    pub fn status(&self) -> Result<SyncStatus> {
        if !self.is_repo()? {
            return Ok(SyncStatus {
                is_repo: false,
                branch: None,
                remote: None,
                dirty: false,
                ahead: 0,
                behind: 0,
            });
        }
        let branch = self.current_branch()?;
        let remote_out = self.run_git(&["remote", "get-url", "origin"])?;
        let remote = if remote_out.success {
            let trimmed = remote_out.stdout.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(sanitize_remote(trimmed))
            }
        } else {
            None
        };
        let status_out = self.run_git(&["status", "--porcelain"])?;
        let dirty = status_out.success && !status_out.stdout.trim().is_empty();

        let mut ahead = 0usize;
        let mut behind = 0usize;
        let upstream = self.run_git(&[
            "rev-parse",
            "--abbrev-ref",
            "--symbolic-full-name",
            "@{upstream}",
        ])?;
        if upstream.success && !upstream.stdout.trim().is_empty() {
            let counts =
                self.run_git(&["rev-list", "--left-right", "--count", "@{upstream}...HEAD"])?;
            if counts.success {
                let (parsed_ahead, parsed_behind) = parse_ahead_behind(&counts.stdout);
                ahead = parsed_ahead;
                behind = parsed_behind;
            }
        }
        Ok(SyncStatus {
            is_repo: true,
            branch,
            remote,
            dirty,
            ahead,
            behind,
        })
    }

    /// Initializes the repository when needed, renames the initial unborn
    /// branch when `branch` is given, and points `origin` at `remote_url`.
    /// Does not contact the remote or create commits.
    pub fn configure_remote(&self, remote_url: &str, branch: Option<&str>) -> Result<()> {
        let remote = validate_remote(remote_url)?;
        let branch = branch.map(str::trim).filter(|value| !value.is_empty());

        if !self.is_repo()? {
            let init = self.run_git(&["init"])?;
            if !init.success {
                return Err(self.failure("could not initialize Git repository", &init));
            }
        }
        if let Some(branch) = branch
            && !self.has_head()?
        {
            self.ensure_branch(branch, false)?;
        }

        let current = self.run_git(&["remote", "get-url", "origin"])?;
        if current.success {
            if current.stdout.trim() != remote {
                let updated = self.run_git(&["remote", "set-url", "origin", remote])?;
                if !updated.success {
                    return Err(self.failure("could not update sync remote", &updated));
                }
            }
        } else {
            let added = self.run_git(&["remote", "add", "origin", remote])?;
            if !added.success {
                return Err(self.failure("could not add sync remote", &added));
            }
        }
        Ok(())
    }

    /// Commits local changes, integrates remote changes with rebase, and
    /// pushes the current branch. Safe to repeat: a clean up-to-date
    /// workspace returns all flags false.
    pub fn sync_now(
        &self,
        remote_url: &str,
        branch: Option<&str>,
        message: &str,
    ) -> Result<SyncOutcome> {
        let configured_branch = branch.map(str::trim).filter(|value| !value.is_empty());
        self.configure_remote(remote_url, configured_branch)?;

        let has_head = self.has_head()?;
        let branch = if let Some(branch) = configured_branch {
            self.ensure_branch(branch, has_head)?;
            branch.to_string()
        } else if has_head {
            match self.current_branch()? {
                Some(branch) => branch,
                None => {
                    self.ensure_branch("main", true)?;
                    "main".to_string()
                }
            }
        } else {
            self.ensure_branch("main", false)?;
            "main".to_string()
        };

        let add = self.run_git(&["add", "-A"])?;
        if !add.success {
            return Err(self.failure("could not stage changes", &add));
        }

        let mut committed = false;
        if self.has_staged_changes()? {
            let message = message.trim();
            let message = if message.is_empty() {
                "Notes sync"
            } else {
                message
            };
            let commit = self.run_git(&[
                "-c",
                COMMIT_NAME,
                "-c",
                COMMIT_EMAIL,
                "commit",
                "-m",
                message,
            ])?;
            if !commit.success {
                return Err(self.failure("could not commit changes", &commit));
            }
            committed = true;
        }

        let listed = self.run_git(&["ls-remote", "--heads", "origin", &branch])?;
        if !listed.success {
            let detail = failure_detail(&listed);
            return Err(CoreError::Sync(format!(
                "could not contact the sync remote: {detail}. If authentication is required, configure it with your system Git credential helper or SSH agent."
            )));
        }
        let remote_exists = !listed.stdout.trim().is_empty();

        let mut pulled = false;
        let mut needs_push = false;
        if remote_exists {
            let before = self.head_sha()?;
            let pull = self.run_git(&[
                "-c",
                COMMIT_NAME,
                "-c",
                COMMIT_EMAIL,
                "pull",
                "--rebase",
                "origin",
                &branch,
            ])?;
            if !pull.success {
                let abort = self.run_git(&["rebase", "--abort"])?;
                let detail = failure_detail(&pull);
                if abort.success {
                    return Err(CoreError::Sync(format!(
                        "sync conflict: local changes were kept and the rebase was aborted; resolve conflicts with git and try again: {detail}"
                    )));
                }
                return Err(CoreError::Sync(format!(
                    "could not pull from the sync remote: {detail}"
                )));
            }
            let after = self.head_sha()?;
            pulled = before != after;

            let ahead_out = self.run_git(&["rev-list", "--count", "FETCH_HEAD..HEAD"])?;
            if ahead_out.success {
                let ahead = ahead_out.stdout.trim().parse::<usize>().unwrap_or(0);
                needs_push = ahead > 0;
            } else {
                needs_push = true;
            }
        } else if self.has_head()? {
            needs_push = true;
        }

        let mut pushed = false;
        if needs_push && self.has_head()? {
            let push = self.run_git(&["push", "-u", "origin", &branch])?;
            if !push.success {
                let detail = failure_detail(&push);
                return Err(CoreError::Sync(format!(
                    "could not push to the sync remote: {detail}. Authentication is optional and can be configured with your system Git credential helper or SSH agent."
                )));
            }
            pushed = true;
        }

        Ok(SyncOutcome {
            committed,
            pulled,
            pushed,
        })
    }
}

fn spawn_limited_reader<R: Read + Send + 'static>(
    pipe: Option<R>,
) -> std::io::Result<Option<JoinHandle<String>>> {
    match pipe {
        Some(reader) => std::thread::Builder::new()
            .spawn(move || read_limited(reader, MAX_GIT_OUTPUT_BYTES))
            .map(Some),
        None => Ok(None),
    }
}

fn join_reader(handle: Option<JoinHandle<String>>) -> String {
    match handle {
        Some(handle) => handle.join().unwrap_or_default(),
        None => String::new(),
    }
}

fn read_limited<R: Read>(mut reader: R, limit: usize) -> String {
    let mut kept = Vec::new();
    let mut buffer = [0u8; 8192];
    loop {
        match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => {
                if kept.len() < limit {
                    let remaining = limit - kept.len();
                    let take = remaining.min(read);
                    kept.extend_from_slice(&buffer[..take]);
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    String::from_utf8_lossy(&kept).into_owned()
}

fn failure_detail(output: &GitOutput) -> String {
    let mut combined = String::new();
    let stderr = output.stderr.trim();
    let stdout = output.stdout.trim();
    if !stderr.is_empty() {
        combined.push_str(stderr);
    }
    if !stdout.is_empty() {
        if !combined.is_empty() {
            combined.push('\n');
        }
        combined.push_str(stdout);
    }
    if combined.is_empty() {
        return match output.code {
            Some(code) => format!("git exited with status {code}"),
            None => "git command failed".to_string(),
        };
    }
    let sanitized = sanitize_remote(&combined);
    truncate_stderr(&sanitized, MAX_GIT_ERROR_CHARS)
}

fn validate_remote(remote_url: &str) -> Result<&str> {
    let remote = remote_url.trim();
    if remote.is_empty() {
        return Err(CoreError::Sync("sync remote cannot be empty".to_string()));
    }
    if remote.chars().any(char::is_control) {
        let printable: String = remote
            .chars()
            .map(|ch| if ch.is_control() { ' ' } else { ch })
            .collect();
        let sanitized = truncate_stderr(&sanitize_remote(&printable), 120);
        return Err(CoreError::Sync(format!("invalid sync remote: {sanitized}")));
    }
    if has_embedded_credentials(remote) {
        let sanitized = truncate_stderr(&sanitize_remote(remote), 120);
        return Err(CoreError::Sync(format!(
            "sync remote must not contain embedded credentials; use the system Git credential helper or SSH agent: {sanitized}"
        )));
    }
    Ok(remote)
}

/// Returns whether a remote URL embeds credentials in its userinfo, such as
/// `https://user:token@host/repo.git` or `https://token@host/repo.git`.
/// SCP-style remotes like `git@host:org/repo.git` and plain usernames in
/// `ssh://git@host/repo.git` are not treated as secrets.
pub fn has_embedded_credentials(remote: &str) -> bool {
    let mut rest = remote;
    while let Some(marker) = rest.find("://") {
        let before = &rest[..marker];
        let mut scheme_start = 0usize;
        for (position, ch) in before.char_indices() {
            if ch.is_whitespace() || is_url_boundary(ch) {
                scheme_start = position + ch.len_utf8();
            }
        }
        let scheme = before[scheme_start..].to_ascii_lowercase();
        let after = &rest[marker + 3..];
        let authority_end = after.find(is_authority_end).unwrap_or(after.len());
        let authority = &after[..authority_end];
        if let Some(at) = authority.rfind('@') {
            let userinfo = &authority[..at];
            if userinfo.contains(':') || matches!(scheme.as_str(), "http" | "https") {
                return true;
            }
        }
        rest = &after[authority_end..];
    }
    false
}

/// Removes URL userinfo (`user:password@` / `token@`) from URLs and URL-like
/// tokens embedded in `text`. Non-URL text is left unchanged.
pub fn sanitize_remote(text: &str) -> String {
    let mut stripped = String::with_capacity(text.len());
    let mut rest = text;
    while !rest.is_empty() {
        let Some(marker) = rest.find("://") else {
            stripped.push_str(rest);
            break;
        };
        let before = &rest[..marker];
        let mut token_start = 0usize;
        for (position, ch) in before.char_indices() {
            if is_url_boundary(ch) {
                token_start = position + ch.len_utf8();
            }
        }
        let scheme = &before[token_start..];
        if scheme.is_empty()
            || !scheme
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '+' | '-' | '.'))
        {
            if let Some(ch) = rest.chars().next() {
                stripped.push(ch);
                rest = &rest[ch.len_utf8()..];
                continue;
            }
            break;
        }

        stripped.push_str(&rest[..token_start]);
        let authority_start = marker + 3;
        let after_scheme = &rest[authority_start..];
        let authority_end = after_scheme
            .find(is_authority_end)
            .unwrap_or(after_scheme.len());
        let authority = &after_scheme[..authority_end];
        stripped.push_str(&rest[token_start..authority_start]);
        match authority.rfind('@') {
            Some(at) => stripped.push_str(&authority[at + 1..]),
            None => stripped.push_str(authority),
        }
        rest = &after_scheme[authority_end..];
    }
    strip_scp_userinfo(&stripped)
}

fn is_url_boundary(ch: char) -> bool {
    ch.is_whitespace()
        || matches!(
            ch,
            '"' | '\'' | '(' | ')' | '[' | ']' | '{' | '}' | '<' | '>' | ',' | ';'
        )
}

fn is_authority_end(ch: char) -> bool {
    ch.is_whitespace()
        || matches!(
            ch,
            '/' | '?' | '#' | '"' | '\'' | '(' | ')' | '<' | '>' | ',' | ';' | '|'
        )
}

fn strip_scp_userinfo(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    for segment in text.split_inclusive(char::is_whitespace) {
        let word_len = segment.trim_end().len();
        let (word, suffix) = segment.split_at(word_len);
        output.push_str(&strip_scp_word(word));
        output.push_str(suffix);
    }
    output
}

fn strip_scp_word(word: &str) -> String {
    if word.contains("://") {
        return word.to_string();
    }
    let Some(at) = word.find('@') else {
        return word.to_string();
    };
    let before = &word[..at];
    let Some(token_start) = before
        .char_indices()
        .find(|(_, ch)| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '-' | '~'))
        .map(|(position, _)| position)
    else {
        return word.to_string();
    };
    if !before[..token_start]
        .chars()
        .all(|ch| matches!(ch, '"' | '\'' | '(' | '[' | '{' | '<'))
    {
        return word.to_string();
    }
    let userinfo = &before[token_start..];
    if userinfo.is_empty() || userinfo.contains(['/', ':']) {
        return word.to_string();
    }
    let after = &word[at + 1..];
    let host_end = after.find(['/', '?', '#']).unwrap_or(after.len());
    let host = &after[..host_end];
    match host.find(':') {
        Some(colon) if colon > 0 => format!("{}{}", &word[..token_start], after),
        _ => word.to_string(),
    }
}

/// Truncates Git diagnostics to at most `limit` characters (including the
/// ellipsis), trimming surrounding whitespace.
pub fn truncate_stderr(text: &str, limit: usize) -> String {
    let trimmed = text.trim();
    if limit == 0 {
        return String::new();
    }
    if trimmed.chars().count() <= limit {
        return trimmed.to_string();
    }
    let mut output: String = trimmed.chars().take(limit.saturating_sub(1)).collect();
    output.push('…');
    output
}

/// Parses a branch name from `rev-parse --abbrev-ref HEAD` or
/// `symbolic-ref --short HEAD` output. Detached `HEAD` and empty values yield
/// `None`.
pub fn parse_branch(output: &str) -> Option<String> {
    let trimmed = output.trim();
    if trimmed.is_empty() || trimmed == "HEAD" || trimmed.chars().any(char::is_whitespace) {
        return None;
    }
    Some(trimmed.to_string())
}

/// Parses `git rev-list --left-right --count <upstream>...HEAD` output
/// (`behind<TAB>ahead`) into `(ahead, behind)`. Malformed output yields zeros.
pub fn parse_ahead_behind(output: &str) -> (usize, usize) {
    let mut parts = output.split_whitespace();
    let (Some(behind), Some(ahead), None) = (parts.next(), parts.next(), parts.next()) else {
        return (0, 0);
    };
    match (ahead.parse::<usize>(), behind.parse::<usize>()) {
        (Ok(ahead), Ok(behind)) => (ahead, behind),
        _ => (0, 0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_remote_strips_userinfo_and_keeps_host_path() {
        assert_eq!(
            sanitize_remote("https://user:token@host/x"),
            "https://host/x"
        );
        assert_eq!(
            sanitize_remote("https://token@host.com/org/repo.git"),
            "https://host.com/org/repo.git"
        );
        assert_eq!(
            sanitize_remote("ssh://git:secret@host.com:2222/repo.git"),
            "ssh://host.com:2222/repo.git"
        );
        assert_eq!(
            sanitize_remote("unable to access 'https://user:secret@example.com/repo.git/': 403"),
            "unable to access 'https://example.com/repo.git/': 403"
        );
        assert_eq!(
            sanitize_remote("git@github.com:org/repo.git"),
            "github.com:org/repo.git"
        );
        assert_eq!(sanitize_remote("https://host/path"), "https://host/path");
        assert_eq!(sanitize_remote("plain text"), "plain text");
        assert_eq!(
            sanitize_remote("https://a:b@one/x https://c@two/y"),
            "https://one/x https://two/y"
        );
    }

    #[test]
    fn truncate_stderr_bounds_and_trims() {
        assert_eq!(truncate_stderr("  hello  ", 20), "hello");
        assert_eq!(truncate_stderr("abcdef", 4), "abc…");
        assert_eq!(truncate_stderr("abc", 0), "");
        assert_eq!(truncate_stderr("abcdef", 6), "abcdef");
        let long = "x".repeat(1000);
        let truncated = truncate_stderr(&long, 50);
        assert_eq!(truncated.chars().count(), 50);
    }

    #[test]
    fn parse_ahead_behind_maps_upstream_left_and_head_right() {
        assert_eq!(parse_ahead_behind("0\t0\n"), (0, 0));
        assert_eq!(parse_ahead_behind("3\t2\n"), (2, 3));
        assert_eq!(parse_ahead_behind("bad"), (0, 0));
        assert_eq!(parse_ahead_behind("1\t2\textra"), (0, 0));
    }

    #[test]
    fn parse_branch_rejects_detached_and_empty() {
        assert_eq!(parse_branch("main\n"), Some("main".to_string()));
        assert_eq!(
            parse_branch("feature/sync\n"),
            Some("feature/sync".to_string())
        );
        assert_eq!(parse_branch("HEAD\n"), None);
        assert_eq!(parse_branch("  "), None);
        assert_eq!(parse_branch("bad name"), None);
    }

    #[test]
    fn embedded_credentials_are_detected_but_ssh_usernames_are_allowed() {
        assert!(has_embedded_credentials("https://user:token@host/x"));
        assert!(has_embedded_credentials("https://token@host/x"));
        assert!(has_embedded_credentials("ssh://user:pass@host/x"));
        assert!(!has_embedded_credentials("https://host/x"));
        assert!(!has_embedded_credentials("git@github.com:org/repo.git"));
        assert!(!has_embedded_credentials("ssh://git@host/repo.git"));
        assert!(!has_embedded_credentials("/local/path/repo.git"));
    }
}
