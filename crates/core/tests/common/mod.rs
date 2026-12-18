//! Helpers for the integration tests: throwaway git repos, injected dates.

use std::io::Write as _;
use std::path::Path;
use std::process::{Command, Stdio};

use chrono::{DateTime, NaiveDate};
use chrono_tz::Tz;

use nexus_core::{ProjectConfig, ScanResult, ScanWindow};

/// Runs `git -C <repo> <args>` with an injected environment (dates,
/// identity) and fails the test on any non-zero exit code.
pub fn git(repo: &Path, args: &[&str], env: &[(&str, &str)]) -> String {
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(repo).arg("--no-pager").args(args);
    for (key, value) in env {
        cmd.env(key, value);
    }
    let output = cmd.output().expect("git spawn");
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// Initializes a deterministic repo (main branch, fixed identity, no
/// gpg signing).
pub fn init_repo(repo: &Path) {
    std::fs::create_dir_all(repo).expect("repo dir");
    git(repo, &["init", "-q", "-b", "main"], &[]);
    git(repo, &["config", "user.name", "Test"], &[]);
    git(repo, &["config", "user.email", "test@example.test"], &[]);
    git(repo, &["config", "commit.gpgsign", "false"], &[]);
}

/// Writes a relative file (creates the parent directories).
pub fn write(repo: &Path, rel: &str, content: &[u8]) {
    let path = repo.join(rel);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("parent dir");
    }
    std::fs::write(path, content).expect("write file");
}

/// Commits everything (`git add -A` + commit) with injected
/// author/committer dates — no test depends on the real clock.
pub fn commit_all(repo: &Path, message: &str, date: &str) -> String {
    git(repo, &["add", "-A"], &[]);
    git(
        repo,
        &[
            "commit",
            "-q",
            "-m",
            message,
            "--no-gpg-sign",
            "--allow-empty",
        ],
        &[
            ("GIT_AUTHOR_DATE", date),
            ("GIT_COMMITTER_DATE", date),
            ("GIT_AUTHOR_NAME", "Test"),
            ("GIT_AUTHOR_EMAIL", "test@example.test"),
            ("GIT_COMMITTER_NAME", "Test"),
            ("GIT_COMMITTER_EMAIL", "test@example.test"),
        ],
    );
    head_hash(repo)
}

pub fn head_hash(repo: &Path) -> String {
    git(repo, &["rev-parse", "HEAD"], &[]).trim().to_string()
}

/// Stages a symlink ENTRY in the index (mode 120000) WITHOUT requiring an
/// OS symlink (SPEC-065): the blob content is the target path, exactly
/// what git stores for a link. Portable to Windows
/// (`core.symlinks=false`).
pub fn add_index_symlink(repo: &Path, rel: &str, target: &str) {
    let mut child = Command::new("git")
        .arg("-C")
        .arg(repo)
        .arg("--no-pager")
        .args(["hash-object", "-w", "--stdin"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("git hash-object spawn");
    child
        .stdin
        .as_mut()
        .expect("hash-object stdin")
        .write_all(target.as_bytes())
        .expect("write the link target");
    let output = child.wait_with_output().expect("git hash-object");
    assert!(
        output.status.success(),
        "git hash-object failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let blob = String::from_utf8_lossy(&output.stdout).trim().to_string();
    git(
        repo,
        &[
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("120000,{blob},{rel}"),
        ],
        &[],
    );
}

/// Commits the index AS IS (no `git add -A`): an index-only 120000 entry
/// survives on Windows, where the work tree holds no OS symlink
/// (SPEC-065).
pub fn commit_index(repo: &Path, message: &str, date: &str) -> String {
    git(
        repo,
        &[
            "commit",
            "-q",
            "-m",
            message,
            "--no-gpg-sign",
            "--allow-empty",
        ],
        &[
            ("GIT_AUTHOR_DATE", date),
            ("GIT_COMMITTER_DATE", date),
            ("GIT_AUTHOR_NAME", "Test"),
            ("GIT_AUTHOR_EMAIL", "test@example.test"),
            ("GIT_COMMITTER_NAME", "Test"),
            ("GIT_COMMITTER_EMAIL", "test@example.test"),
        ],
    );
    head_hash(repo)
}

/// A rebased/cherry-picked commit: author date and committer date
/// distinct, both injected.
pub fn commit_rebased(
    repo: &Path,
    message: &str,
    author_date: &str,
    committer_date: &str,
) -> String {
    git(repo, &["add", "-A"], &[]);
    git(
        repo,
        &[
            "commit",
            "-q",
            "-m",
            message,
            "--no-gpg-sign",
            "--allow-empty",
        ],
        &[
            ("GIT_AUTHOR_DATE", author_date),
            ("GIT_COMMITTER_DATE", committer_date),
            ("GIT_AUTHOR_NAME", "Test"),
            ("GIT_AUTHOR_EMAIL", "test@example.test"),
            ("GIT_COMMITTER_NAME", "Test"),
            ("GIT_COMMITTER_EMAIL", "test@example.test"),
        ],
    );
    head_hash(repo)
}

/// Scan with a fixed timestamp: 2026-01-20T12:00:00+01:00.
pub fn scan(root: &Path, config: &ProjectConfig, window: &ScanWindow) -> ScanResult {
    let now = DateTime::parse_from_rfc3339("2026-01-20T12:00:00+01:00").expect("fixed now");
    nexus_core::scan_project(root, config, window, now).expect("scan succeeds")
}

pub fn scan_expect_err(
    root: &Path,
    config: &ProjectConfig,
    window: &ScanWindow,
) -> nexus_core::ScanError {
    let now = DateTime::parse_from_rfc3339("2026-01-20T12:00:00+01:00").expect("fixed now");
    nexus_core::scan_project(root, config, window, now).expect_err("scan must fail")
}

pub fn day(year: i32, month: u32, d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(year, month, d).expect("valid date")
}

pub fn window(first: NaiveDate, last: NaiveDate) -> ScanWindow {
    ScanWindow {
        first_day: first,
        last_day: last,
    }
}

pub fn paris() -> Tz {
    ProjectConfig::timezone_from_str("Europe/Paris").expect("valid tz")
}

pub fn utc() -> Tz {
    ProjectConfig::timezone_from_str("UTC").expect("valid tz")
}
