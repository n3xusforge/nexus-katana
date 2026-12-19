//! `git` CLI call layer — the oracle (SPEC-003).
//!
//! - repository path passed as an argument (`git -C <root>`), never a
//!   current-directory change;
//! - `--no-pager` always, timeout, captured stderr;
//! - no git library: `std::process` only (SPEC-001).

use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use thiserror::Error;

/// Default timeout of a git call (legacy inheritance: 10 s).
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(10);

/// Log record format: hash, subject, author, author date,
/// separated by `0x1f` (legacy separator, reused as is).
pub const LOG_FORMAT: &str = "%x1f%H%x1f%s%x1f%an%x1f%aI";

/// Gitlink (submodule) mode in the index: excluded from the file list.
/// Kept as a documentary value (its unit test below); no filter uses it
/// any more — [`is_regular_file`] is the single predicate (SPEC-065).
pub const GITLINK_MODE: u32 = 0o160_000;

/// File-type mask of an index mode (SPEC-003/SPEC-014/SPEC-065).
pub const REGULAR_FILE_MASK: u32 = 0o170_000;

/// Index mode of a regular file — the `100644`/`100755` type bits
/// (SPEC-003/SPEC-014/SPEC-065).
pub const REGULAR_FILE_MODE: u32 = 0o100_000;

/// Single predicate of the tracked-file lists, local AND remote
/// (SPEC-003/SPEC-014/SPEC-065): only regular files (`100644`/`100755`)
/// pass; symlinks (`120000`) and gitlinks (`160000`) are excluded —
/// their content is never read, on either side.
#[must_use]
pub const fn is_regular_file(mode: u32) -> bool {
    mode & REGULAR_FILE_MASK == REGULAR_FILE_MODE
}

/// Failure of the git layer.
#[derive(Debug, Error)]
pub enum GitError {
    /// The `git` process could not be spawned.
    #[error("git: cannot spawn process: {0}")]
    Spawn(#[source] std::io::Error),
    /// The process exceeded the timeout (SIGKILL after the streams are cut).
    #[error("git: timeout, stderr: {stderr}")]
    Timeout {
        /// Stderr captured before the process is put down.
        stderr: String,
    },
    /// The call was CANCELLED by the server stop (SPEC-029): the shared
    /// cancel flag (set in the stop branch of
    /// `serve_with_shutdown`) was seen in the watch loop and the
    /// process was killed WITH ITS GROUP. Never a business error: the
    /// calling job is being cancelled (run closed as `cancelled` by the
    /// SPEC-023/024 semantics).
    #[error("git: cancelled (server stopped)")]
    Cancelled,
    /// Non-zero exit code (captured git error message, without
    /// interpretation: messages are localized).
    #[error("git {command} failed (code {code:?}): {stderr}")]
    Failed {
        /// Command line copied for diagnosis.
        command: String,
        /// Exit code, `None` when killed by a signal.
        code: Option<i32>,
        /// Fully captured stderr.
        stderr: String,
    },
}

/// Raw output of a successful git call.
#[derive(Debug)]
pub struct GitOutput {
    /// Raw stdout (bytes: `ls-files -z` and the log are binary).
    pub stdout: Vec<u8>,
    /// Captured stderr (losslessly decoded as `UTF-8` lossy).
    pub stderr: String,
}

// ---------------------------------------------------------------------------
// Cancel flag of git children (SPEC-029, contract 6) — triggered at the
// shared stop signal, consulted in the `try_wait` watch loop of
// every call (every 5 ms, no new thread): the process is killed
// WITH ITS GROUP (`killpg`) and the call returns [`GitError::Cancelled`]. Nothing
// survives the stop.
//
// The flag is carried PER SERVER (`Shutdown` on the nexus-api side, which
// triggers it in ITS `trigger`; [`MirrorManager`] on the core side) and each
// git call CAPTURES ITS server's flag via [`scoped_cancel`]: in a
// process hosting several successive or concurrent servers
// (integration tests), a stop cuts only the calls born under THE
// server that stops — never another's work.
// ---------------------------------------------------------------------------

/// A server's cancel flag: cloneable, shared between the
/// trigger (`Shutdown::trigger`, stop branch of
/// `serve_with_shutdown`) and the git calls (`try_wait` loop).
#[derive(Debug, Clone)]
pub struct CancelFlag(Arc<AtomicBool>);

impl CancelFlag {
    /// A never-triggered flag.
    #[must_use]
    pub fn new() -> Self {
        Self(Arc::new(AtomicBool::new(false)))
    }

    /// Triggers cancellation (idempotent): live git calls born
    /// under this flag kill their process with its group at the next watch
    /// turn (≤ 5 ms).
    pub fn request(&self) {
        self.0.store(true, Ordering::Release);
    }

    /// Is cancellation already triggered?
    #[must_use]
    pub fn is_requested(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}

impl Default for CancelFlag {
    fn default() -> Self {
        Self::new()
    }
}

// The cancel flag ACTIVE on THIS thread (set by [`scoped_cancel`],
// read at the spawn of every git call) — thread-local: the scope lives on the
// call's thread, blocking-pool threads each carry it.
thread_local! {
    static SCOPED_CANCEL: std::cell::RefCell<Option<CancelFlag>> =
        const { std::cell::RefCell::new(None) };
}

/// Runs `f` with `flag` as the active cancel flag for THE
/// git calls made inside the closure, on THIS thread: every call born
/// in the scope captures THIS flag — the stop of THIS server will kill it
/// with its group, another stop will not touch it. The previous
/// flag is restored after `f` (nested scopes, pool thread
/// reuse).
pub fn scoped_cancel<R>(flag: &CancelFlag, f: impl FnOnce() -> R) -> R {
    let previous = SCOPED_CANCEL.with(|slot| slot.borrow_mut().replace(flag.clone()));
    let out = f();
    SCOPED_CANCEL.with(|slot| *slot.borrow_mut() = previous);
    out
}

/// The flag active at spawn time ([`run_with_env`]) — `None` out of
/// scope (tools outside a server, direct tests): no canceller.
fn active_cancel_flag() -> Option<CancelFlag> {
    SCOPED_CANCEL.with(|slot| slot.borrow().clone())
}

/// Counter of git children killed for cancellation ([`cancelled_children`],
/// desktop journal — "git children killed (count, when > 0)").
static CANCELLED_CHILDREN: AtomicUsize = AtomicUsize::new(0);

/// The number of git children killed by cancellation since process start
/// (desktop stop journal — "git children killed (count, when > 0)").
#[must_use]
pub fn cancelled_children() -> usize {
    CANCELLED_CHILDREN.load(Ordering::Relaxed)
}

/// Kills the CHILD process AND ITS WHOLE GROUP (SPEC-029): at spawn,
/// each `git` leads ITS OWN group (`process_group(0)`, Unix) —
/// `killpg` takes down the process and everything it itself launched (the
/// subprocesses of a clone/fetch), where the old `child.kill()` touched
/// only the single pid and let descendants survive. Falls back to
/// `kill()` when the group is already gone (benign race). `nix` carries
/// the system call (`libc`) SAFELY — the workspace lints forbid
/// any `unsafe` (`unsafe_code = "forbid"`).
fn kill_child_and_group(child: &mut std::process::Child) {
    #[cfg(unix)]
    {
        use nix::sys::signal::{Signal, killpg};
        use nix::unistd::Pid;
        // The child's group: set at spawn by `process_group(0)` — the
        // group leader IS the child (pgid == pid).
        let pgid = Pid::from_raw(child.id().max(1) as i32);
        if killpg(pgid, Signal::SIGKILL).is_err() {
            // The group was already gone (exit race): the historical
            // safety net, the single pid.
            let _ = child.kill();
        }
    }
    #[cfg(not(unix))]
    {
        let _ = child.kill();
    }
}

/// Runs `git -C <root> --no-pager <args…>` with timeout and
/// stdout/stderr capture. The streams are read by threads to avoid any
/// pipe deadlock while waiting out the timeout.
pub fn run(repo: &Path, args: &[&str], timeout: Duration) -> Result<GitOutput, GitError> {
    run_with_env(repo, args, timeout, &[])
}

/// Like [`run`], with environment variables added to the process.
/// Used by the SPEC-008 network operations (`GIT_TERMINAL_PROMPT=0`
/// so an anonymous clone/fetch fails instead of waiting for a credential
/// entry that will never come) and by the SPEC-009 GitHub credential
/// injection (`GIT_CONFIG_*` variables carrying the
/// `Authorization: Basic` header — see [`crate::auth::credential_env`]: never
/// in argv, never in the remote URL, never persisted).
///
/// The machine's askpass variables (`GIT_ASKPASS`, `SSH_ASKPASS`) are
/// REMOVED from the process environment: the terminal prompt is already
/// closed by `GIT_TERMINAL_PROMPT=0`, the askpass programs inherited from the
/// shell (an external GUI application, of unbounded time) are the only
/// remaining bypass — [`crate::sources::github::GIT_SAFE_ENV`] then seats
/// a muted askpass at the head of the chain, which also preempts git's compiled
/// default path.
pub fn run_with_env(
    repo: &Path,
    args: &[&str],
    timeout: Duration,
    envs: &[(&str, &str)],
) -> Result<GitOutput, GitError> {
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(repo)
        .arg("--no-pager")
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // SPEC-029 (Unix): each `git` leads ITS OWN process group —
    // cancellation as well as timeout take down the whole group (`killpg`),
    // never again a surviving orphan descendant. Under Windows: no
    // Unix groups, no new path (`#[cfg]`).
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        command.process_group(0);
    }
    // No credential prompt — NEITHER terminal NOR GUI (SPEC-008/009):
    // `GIT_TERMINAL_PROMPT=0` closes the terminal prompt, but git then consults
    // the MACHINE's askpass programs (`GIT_ASKPASS` then
    // `SSH_ASKPASS`, then a path compiled into git) — measured cause of the
    // `credential_http_handshake` flake under load: the stub answered
    // in <0.1 ms and git was waiting on ksshaskpass (dialog never answered).
    // Both inherited variables are REMOVED (not replaced by an
    // empty value: git would fall back to the next source of its chain);
    // the imposed `envs` stay authoritative (loop below).
    command.env_remove("GIT_ASKPASS").env_remove("SSH_ASKPASS");
    for (key, value) in envs {
        command.env(key, value);
    }
    let mut child = command.spawn().map_err(GitError::Spawn)?;

    // SPEC-029: the cancel flag of the server THIS call
    // belongs to is captured AT SPAWN (set by [`scoped_cancel`] by
    // the caller that knows its server) — the stop of THIS server kills the
    // group; another server of the same process has no effect.
    let cancel = active_cancel_flag();

    let stdout_pipe = child
        .stdout
        .take()
        .ok_or_else(|| GitError::Spawn(std::io::Error::other("stdout pipe unavailable")))?;
    let stderr_pipe = child
        .stderr
        .take()
        .ok_or_else(|| GitError::Spawn(std::io::Error::other("stderr pipe unavailable")))?;

    let stdout_reader = thread::spawn(move || read_all(stdout_pipe));
    let stderr_reader = thread::spawn(move || read_all(stderr_pipe));

    let deadline = Instant::now() + timeout;
    let mut timed_out = false;
    let mut cancelled = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                // SPEC-029: cancellation wins (the server is stopping — the
                // process is killed with its group, the call returns Cancelled).
                if cancel.as_ref().is_some_and(CancelFlag::is_requested) {
                    kill_child_and_group(&mut child);
                    cancelled = true;
                    CANCELLED_CHILDREN.fetch_add(1, Ordering::Relaxed);
                    break child.wait().map_err(GitError::Spawn)?;
                }
                if Instant::now() >= deadline {
                    // The timeout path kills THE GROUP too (SPEC-029 — it
                    // killed the single pid, descendants survived).
                    kill_child_and_group(&mut child);
                    timed_out = true;
                    break child.wait().map_err(GitError::Spawn)?;
                }
                thread::sleep(Duration::from_millis(5));
            }
            Err(e) => return Err(GitError::Spawn(e)),
        }
    };

    let stdout = match stdout_reader.join() {
        Ok(Ok(bytes)) => bytes,
        Ok(Err(e)) => return Err(GitError::Spawn(e)),
        Err(_) => {
            return Err(GitError::Spawn(std::io::Error::other(
                "stdout reader panicked",
            )));
        }
    };
    let stderr = match stderr_reader.join() {
        Ok(Ok(bytes)) => String::from_utf8_lossy(&bytes).into_owned(),
        Ok(Err(e)) => return Err(GitError::Spawn(e)),
        Err(_) => {
            return Err(GitError::Spawn(std::io::Error::other(
                "stderr reader panicked",
            )));
        }
    };

    if timed_out {
        return Err(GitError::Timeout { stderr });
    }
    if cancelled {
        return Err(GitError::Cancelled);
    }
    if !status.success() {
        return Err(GitError::Failed {
            command: format!("git {}", args.join(" ")),
            code: status.code(),
            stderr,
        });
    }
    Ok(GitOutput { stdout, stderr })
}

fn read_all<R: Read>(mut reader: R) -> std::io::Result<Vec<u8>> {
    let mut buf = Vec::new();
    reader.read_to_end(&mut buf)?;
    Ok(buf)
}

/// An entry of the index (`git ls-files --stage`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexEntry {
    /// Octal mode of the entry (`100644`, `160000` for a gitlink…).
    pub mode: u32,
    /// POSIX relative path.
    pub path: String,
}

/// Result of a listing: entries + warnings (non-UTF-8 paths ignored —
/// never a wrong number: an undecodable path would never
/// match the globs correctly, it is dropped and reported).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileList {
    pub entries: Vec<IndexEntry>,
    pub warnings: Vec<String>,
}

/// `git ls-files -z --stage`: set A with modes (`--stage` is
/// the minimal addition enabling the exclusion of mode-160000 gitlinks).
pub fn ls_files_staged(repo: &Path) -> Result<FileList, GitError> {
    let out = run(repo, &["ls-files", "-z", "--stage"], DEFAULT_TIMEOUT)?;
    Ok(parse_ls_files_stage(&out.stdout))
}

/// `git ls-files -z --deleted`: set D (present in the index,
/// vanished from the worktree).
pub fn ls_files_deleted(repo: &Path) -> Result<FileList, GitError> {
    let out = run(repo, &["ls-files", "-z", "--deleted"], DEFAULT_TIMEOUT)?;
    let (paths, warnings) = parse_ls_files_plain(&out.stdout);
    Ok(FileList {
        entries: paths
            .into_iter()
            .map(|path| IndexEntry {
                mode: 0o100_644,
                path,
            })
            .collect(),
        warnings,
    })
}

/// `git rev-parse HEAD`: full sha of HEAD.
pub fn rev_parse_head(repo: &Path) -> Result<String, GitError> {
    let out = run(repo, &["rev-parse", "HEAD"], DEFAULT_TIMEOUT)?;
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// The numstat log, bounded in days of the project timezone (ISO bounds with
/// explicit offset). Exact command (SPEC-003):
///
/// ```text
/// git -C <root> --no-pager log --numstat --no-merges --root \
///     --format=%x1f%H%x1f%s%x1f%an%x1f%aI \
///     --since=<window_start+offset> --until=<window_end+offset>
/// ```
pub fn log_numstat(repo: &Path, since_iso: &str, until_iso: &str) -> Result<Vec<u8>, GitError> {
    log_numstat_at(repo, "HEAD", since_iso, until_iso, DEFAULT_TIMEOUT)
}

/// The same numstat log, at an EXPLICIT revision — required by remote
/// sources (SPEC-014): in a bare clone, HEAD points at the default
/// branch, not the scanned ref; the revision is therefore passed as an argument. With
/// `rev = "HEAD"` the command is byte-for-byte identical to the SPEC-003 oracle
/// (local sources keep that path). `timeout` (SPEC-023):
/// remote passes receive the scan ceiling (`ScanCaps.timeout`,
/// default 300 s) — the 10 s legacy inheritance killed the pass while lying about the
/// delay; local sources stay under [`DEFAULT_TIMEOUT`] (SPEC-003
/// oracle intact, disk operations).
pub fn log_numstat_at(
    repo: &Path,
    rev: &str,
    since_iso: &str,
    until_iso: &str,
    timeout: Duration,
) -> Result<Vec<u8>, GitError> {
    let out = run(
        repo,
        &[
            "log",
            rev,
            "--numstat",
            "--no-merges",
            "--root",
            &format!("--format={LOG_FORMAT}"),
            &format!("--since={since_iso}"),
            &format!("--until={until_iso}"),
        ],
        timeout,
    )?;
    Ok(out.stdout)
}

/// The root commits (parentless) at a revision — legacy shortstat 0/0/0
/// (`git diff hash^..hash` fails on the root commit). Local
/// sources pass `HEAD`. `timeout` (SPEC-023): same rule as
/// [`log_numstat_at`] — scan ceiling for remotes, [`DEFAULT_TIMEOUT`]
/// for locals (the failure stays silent: an empty root set
/// produces the legacy shortstat, never a wrong number).
pub fn rev_list_roots(
    repo: &Path,
    rev: &str,
    timeout: Duration,
) -> std::collections::HashSet<String> {
    let mut roots = std::collections::HashSet::new();
    if let Ok(out) = run(repo, &["rev-list", "--max-parents=0", rev], timeout) {
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            let hash = line.trim();
            if !hash.is_empty() {
                roots.insert(hash.to_string());
            }
        }
    }
    roots
}

/// An entry of `git ls-tree -r -z <revision>` (SPEC-014: a remote source's
/// file list comes from the TREE, never from disk).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeEntry {
    /// Mode octal (`100644`, `100755`, `120000` symlink, `160000` gitlink).
    pub mode: u32,
    /// Object type (`blob`, `tree`, `commit`).
    pub object_type: String,
    /// Sha of the object (the blob for a regular file).
    pub object: String,
    /// POSIX relative path.
    pub path: String,
}

/// `git ls-tree -r -z <revision>`: recursive entries, NUL-separated
/// (`<mode> <type> <sha>\t<path>`). A non-UTF-8 path or a non-conforming entry
/// is ignored with a warning — never a wrong number.
pub fn ls_tree(repo: &Path, rev: &str, timeout: Duration) -> Result<FileList2, GitError> {
    let out = run(repo, &["ls-tree", "-r", "-z", rev], timeout)?;
    Ok(parse_ls_tree(&out.stdout))
}

/// The result of a tree listing: entries + warnings.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileList2 {
    pub entries: Vec<TreeEntry>,
    pub warnings: Vec<String>,
}

/// Parses `git ls-tree -r -z` (same validation discipline as
/// [`parse_ls_files_stage`]: mode as 6 octal digits, hexadecimal sha,
/// UTF-8 path).
#[must_use]
pub fn parse_ls_tree(bytes: &[u8]) -> FileList2 {
    let mut list = FileList2::default();
    for entry in bytes.split(|&b| b == 0) {
        if entry.is_empty() {
            continue;
        }
        let Some(tab) = entry.iter().position(|&b| b == b'\t') else {
            list.warnings.push(format!(
                "ls-tree: malformed entry (no path): {:?}",
                String::from_utf8_lossy(entry)
            ));
            continue;
        };
        let (meta, raw_path) = (&entry[..tab], &entry[tab + 1..]);
        let Ok(meta) = std::str::from_utf8(meta) else {
            list.warnings
                .push("ls-tree: non-UTF-8 meta skipped".to_string());
            continue;
        };
        let mut fields = meta.split(' ');
        let (Some(mode_txt), Some(object_type), Some(sha_txt)) =
            (fields.next(), fields.next(), fields.next())
        else {
            list.warnings.push(format!(
                "ls-tree: malformed meta {meta:?} (expected \"<mode> <type> <sha>\")"
            ));
            continue;
        };
        if fields.next().is_some() {
            list.warnings
                .push(format!("ls-tree: extra meta field {meta:?}"));
            continue;
        }
        let Ok(mode) = u32::from_str_radix(mode_txt, 8) else {
            list.warnings
                .push(format!("ls-tree: bad mode {mode_txt:?}"));
            continue;
        };
        let valid_hex = !sha_txt.is_empty()
            && sha_txt.len() % 2 == 0
            && sha_txt.chars().all(|c| c.is_ascii_hexdigit());
        if !valid_hex {
            list.warnings
                .push(format!("ls-tree: bad object sha {sha_txt:?}"));
            continue;
        }
        let Ok(path) = std::str::from_utf8(raw_path) else {
            list.warnings.push(format!(
                "ls-tree: non-UTF-8 path skipped: {:?}",
                String::from_utf8_lossy(raw_path)
            ));
            continue;
        };
        list.entries.push(TreeEntry {
            mode,
            object_type: object_type.to_string(),
            object: sha_txt.to_string(),
            path: path.to_string(),
        });
    }
    list
}

/// An object delivered by [`cat_file_batch`].
pub struct CatObject {
    /// Requested sha (returned as is by git).
    pub sha: String,
    /// Raw content of the object.
    pub bytes: Vec<u8>,
}

/// The result of a `cat-file --batch` pass: warnings and counters.
#[derive(Debug, Clone, Default)]
pub struct CatFileOutcome {
    /// Missing (`<sha> missing`) or unreadable objects — reported, never
    /// a wrong number.
    pub warnings: Vec<String>,
    /// Served objects (the blobs actually read).
    pub served: usize,
}

/// `git cat-file --batch`: blob contents arrive as a stream, one object at
/// a time (SPEC-014 — remote reading NEVER touches disk).
/// Requests go out through a writer thread (the pipes would otherwise be
/// deadlock-prone: git writes its output while we write our
/// requests). Each object is handed to the callback as it comes — memory
/// stays bounded to ONE blob, even on a multi-gigabyte repository.
pub fn cat_file_batch(
    repo: &Path,
    shas: &[&str],
    timeout: Duration,
    on_object: &mut dyn FnMut(CatObject),
) -> Result<CatFileOutcome, GitError> {
    use std::io::{BufReader, Write};

    let mut child = Command::new("git")
        .arg("-C")
        .arg(repo)
        .arg("cat-file")
        .arg("--batch")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        // Same invariant as `run_with_env`: no machine askpass
        // reaches a git process of this crate (cat-file is purely
        // local; the neutralization is there for uniformity).
        .env_remove("GIT_ASKPASS")
        .env_remove("SSH_ASKPASS")
        .spawn()
        .map_err(GitError::Spawn)?;
    let stdin = child
        .stdin
        .take()
        .ok_or_else(|| GitError::Spawn(std::io::Error::other("stdin pipe unavailable")))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| GitError::Spawn(std::io::Error::other("stdout pipe unavailable")))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| GitError::Spawn(std::io::Error::other("stderr pipe unavailable")));

    // Requests go out as a background task; EOF on stdin triggers git's clean
    // exit after the last response. The shas are cloned (40-character
    // strings): the writer thread is 'static.
    let owned_shas: Vec<String> = shas.iter().map(|sha| (*sha).to_string()).collect();
    let writer = thread::spawn(move || {
        let mut stdin = stdin;
        for sha in &owned_shas {
            if writeln!(stdin, "{sha}").is_err() {
                break; // git died: the main reader will report the failure
            }
        }
    });

    let mut reader = BufReader::new(stdout);
    let mut outcome = CatFileOutcome::default();
    let deadline = Instant::now() + timeout;
    for _ in 0..shas.len() {
        let mut header = String::new();
        let read =
            read_line_deadline(&mut reader, &mut header, deadline).map_err(GitError::Spawn)?;
        if read == 0 {
            break; // stream ended early
        }
        let header = header.trim_end_matches(['\n', '\r']).to_string();
        // Expected response: "<sha> <type> <size>"; missing object:
        // "<input> missing".
        let parts: Vec<&str> = header.split(' ').collect();
        if parts.len() == 2 && parts[1] == "missing" {
            outcome
                .warnings
                .push(format!("cat-file: object missing: {}", parts[0]));
            continue;
        }
        let Some(size) = parts.get(2).and_then(|size| size.parse::<usize>().ok()) else {
            outcome
                .warnings
                .push(format!("cat-file: malformed header: {header:?}"));
            break;
        };
        let mut bytes = vec![0_u8; size];
        reader.read_exact(&mut bytes).map_err(GitError::Spawn)?;
        // The "\n" separator after each object.
        let mut sep = [0_u8; 1];
        reader.read_exact(&mut sep).map_err(GitError::Spawn)?;
        outcome.served += 1;
        on_object(CatObject {
            sha: parts[0].to_string(),
            bytes,
        });
    }
    let _ = writer.join();

    if Instant::now() >= deadline {
        let _ = child.kill();
        let _ = child.wait();
        return Err(GitError::Timeout {
            stderr: String::new(),
        });
    }
    // Clean exit: git must exit with a zero code.
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(GitError::Timeout {
                        stderr: String::new(),
                    });
                }
                thread::sleep(Duration::from_millis(5));
            }
            Err(e) => return Err(GitError::Spawn(e)),
        }
    };
    let stderr_text = stderr
        .map(|pipe| {
            let mut buf = Vec::new();
            let _ = BufReader::new(pipe).read_to_end(&mut buf);
            String::from_utf8_lossy(&buf).into_owned()
        })
        .unwrap_or_default();
    if !status.success() {
        return Err(GitError::Failed {
            command: "git cat-file --batch".to_string(),
            code: status.code(),
            stderr: stderr_text,
        });
    }
    Ok(outcome)
}

/// [`std::io::BufRead::read_line`] with a deadline (the git process can
/// stay mute: the global timeout also applies to reading).
fn read_line_deadline(
    reader: &mut dyn std::io::Read,
    buffer: &mut String,
    deadline: Instant,
) -> std::io::Result<usize> {
    // Byte-by-byte read: cat-file headers are tiny, the
    // cost is negligible and the deadline check is exact.
    let mut count = 0;
    loop {
        if Instant::now() >= deadline {
            return Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "cat-file read deadline exceeded",
            ));
        }
        let mut byte = [0_u8; 1];
        let read = reader.read(&mut byte)?;
        if read == 0 {
            return Ok(count);
        }
        buffer.push(byte[0] as char);
        count += 1;
        if byte[0] == b'\n' {
            return Ok(count);
        }
    }
}

/// Parses `git ls-files -z --stage`: entries `<mode> <sha> <stage>\t<path>`,
/// NUL-separated. The entry is validated (`mode` as 6 octal digits,
/// hexadecimal `sha`, numeric `stage`); a non-conforming entry — or a
/// non-UTF-8 path — is ignored with a warning.
#[must_use]
pub fn parse_ls_files_stage(bytes: &[u8]) -> FileList {
    let mut list = FileList::default();
    for entry in bytes.split(|&b| b == 0) {
        if entry.is_empty() {
            continue;
        }
        let Some(tab) = entry.iter().position(|&b| b == b'\t') else {
            list.warnings.push(format!(
                "ls-files: malformed entry (no path): {:?}",
                String::from_utf8_lossy(entry)
            ));
            continue;
        };
        let (meta, raw_path) = (&entry[..tab], &entry[tab + 1..]);
        let Some(parsed) = parse_stage_meta(meta) else {
            list.warnings.push(format!(
                "ls-files: malformed entry (bad meta): {:?}",
                String::from_utf8_lossy(entry)
            ));
            continue;
        };
        let Ok(path) = std::str::from_utf8(raw_path) else {
            list.warnings.push(format!(
                "ls-files: non-UTF-8 path skipped: {:?}",
                String::from_utf8_lossy(raw_path)
            ));
            continue;
        };
        list.entries.push(IndexEntry {
            mode: parsed.0,
            path: path.to_string(),
        });
    }
    list
}

/// `mode sha stage` → `(mode, stage)`; strict validation of the 3 fields.
fn parse_stage_meta(meta: &[u8]) -> Option<(u32, u32)> {
    let meta = std::str::from_utf8(meta).ok()?;
    let mut fields = meta.split(' ');
    let mode_txt = fields.next()?;
    let sha_txt = fields.next()?;
    let stage_txt = fields.next()?;
    if fields.next().is_some() {
        return None;
    }
    let mode = u32::from_str_radix(mode_txt, 8).ok()?;
    let stage = stage_txt.parse::<u32>().ok()?;
    let valid_hex = !sha_txt.is_empty()
        && sha_txt.len() % 2 == 0
        && sha_txt.chars().all(|c| c.is_ascii_hexdigit());
    if mode_txt.len() != 6 || !valid_hex {
        return None;
    }
    Some((mode, stage))
}

/// Parses a NUL-separated output of raw paths (`ls-files -z`).
#[must_use]
pub fn parse_ls_files_plain(bytes: &[u8]) -> (Vec<String>, Vec<String>) {
    let mut paths = Vec::new();
    let mut warnings = Vec::new();
    for entry in bytes.split(|&b| b == 0) {
        if entry.is_empty() {
            continue;
        }
        match std::str::from_utf8(entry) {
            Ok(path) => paths.push(path.to_string()),
            Err(_) => warnings.push(format!(
                "ls-files: non-UTF-8 path skipped: {:?}",
                String::from_utf8_lossy(entry)
            )),
        }
    }
    (paths, warnings)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_stage_entries_and_detects_gitlinks() {
        let raw = b"100644 1c013f1e4e3f2d47de15fb77241066aa6825f826 0\t.gitmodules\x00\
                    160000 89d10b59b80b73e6fa7a50293a193082b82778ec 0\tchild\x00\
                    100644 1a9cc2b7fbfa834924f4c03780d767ccbecf0c9c 0\tp.txt\x00";
        let list = parse_ls_files_stage(raw);
        assert_eq!(list.warnings, Vec::<String>::new());
        assert_eq!(list.entries.len(), 3);
        assert_eq!(list.entries[0].path, ".gitmodules");
        assert_eq!(list.entries[0].mode, 0o100_644);
        assert_eq!(list.entries[1].mode, GITLINK_MODE);
        assert_eq!(list.entries[1].path, "child");
        assert_eq!(list.entries[2].path, "p.txt");
    }

    #[test]
    fn stage_entry_with_tab_and_spaces_in_path() {
        let raw = b"100644 aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa 0\ta b\tc.ts\x00";
        let list = parse_ls_files_stage(raw);
        assert_eq!(list.entries.len(), 1);
        assert_eq!(list.entries[0].path, "a b\tc.ts");
    }

    #[test]
    fn malformed_stage_entries_are_warned() {
        let raw = b"100644 aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa 0\tp.txt\x00not an entry\x00\
                    xxxx zz 0\tp2\x00";
        let list = parse_ls_files_stage(raw);
        assert_eq!(list.entries.len(), 1);
        assert_eq!(list.warnings.len(), 2);
    }

    #[test]
    fn plain_listing_splits_on_nul_and_warns_on_non_utf8() {
        let raw = b"a.ts\x00b\xFFc.ts\x00";
        let (paths, warnings) = parse_ls_files_plain(raw);
        assert_eq!(paths, vec!["a.ts".to_string()]);
        assert_eq!(warnings.len(), 1);
    }

    #[test]
    fn empty_output_yields_nothing() {
        assert!(parse_ls_files_stage(b"").entries.is_empty());
        assert!(parse_ls_files_plain(b"").0.is_empty());
    }

    /// SPEC-065 contract 1: the truth table of the single mode predicate.
    /// `120000` covers `core.symlinks=false` (Windows materializes the
    /// entry as a plain text file, 0 line, parity with GitHub).
    #[test]
    fn is_regular_file_truth_table() {
        assert!(!is_regular_file(0o120_000), "symlink (120000)");
        assert!(!is_regular_file(GITLINK_MODE), "gitlink (160000)");
        assert!(is_regular_file(0o100_644), "regular file (100644)");
        assert!(is_regular_file(0o100_755), "executable file (100755)");
        assert!(!is_regular_file(0o040_000), "tree (040000)");
    }

    /// SPEC-065 contract 1: no second numeric occurrence of the file-type
    /// masks outside this module — the predicate is the single source.
    #[test]
    fn file_type_masks_live_only_in_git_rs() {
        // Workspace root: <manifest>/../.. — scan the crates tree only
        // (never `target/`).
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(Path::parent)
            .expect("workspace root");
        let mut offenders = Vec::new();
        collect_offenders(
            &root.join("crates"),
            &root.join("crates/core/src/git.rs"),
            &mut offenders,
        );
        assert!(
            offenders.is_empty(),
            "file-type masks written outside git.rs: {offenders:?}"
        );
    }

    const FORBIDDEN: [&str; 8] = [
        "0o170_000",
        "0o170000",
        "0o120_000",
        "0o120000",
        "0o160_000",
        "0o160000",
        "0o100_000",
        "0o100000",
    ];

    fn collect_offenders(dir: &Path, git_rs: &Path, offenders: &mut Vec<String>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path == git_rs {
                continue;
            }
            if path.is_dir() {
                collect_offenders(&path, git_rs, offenders);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                let Ok(text) = std::fs::read_to_string(&path) else {
                    continue;
                };
                for needle in FORBIDDEN {
                    if text.contains(needle) {
                        offenders.push(format!("{}: {needle}", path.display()));
                    }
                }
            }
        }
    }
}
