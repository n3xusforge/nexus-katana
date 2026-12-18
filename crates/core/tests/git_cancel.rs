//! SPEC-029 proofs (contract 6): `git` children are launched in THEIR
//! group (`process_group(0)`) and cancellation — like the timeout — kills
//! the WHOLE GROUP (`killpg`), not the pid alone.
//!
//! Proof mechanics: a STUB `git` (shell script, first in the test
//! process's `PATH`) writes its pids to a file then sleeps for a long time:
//!
//! ```sh
//! echo $$  > "$GIT_STUB_PIDS"   # the `git` process (group leader)
//! sleep 30 &                    # a descendant IN the same group
//! echo $! >> "$GIT_STUB_PIDS"
//! exec sleep 60                 # the `git` itself sleeps
//! ```
//!
//! The `sleep` descendant is exactly the "subprocess of a clone/fetch"
//! from the contract: the old `child.kill()` (pid alone) let it survive
//! orphaned for ~30 s; the SPEC-029 `killpg` takes it down with its group —
//! verified by the ABSENCE of `/proc/<pid>` after the call returns.
//! Deterministic, network-free, GUI-free.
//!
//! The PATH that puts the stub first cannot be mutated IN PROCESS
//! (`env::set_var` is `unsafe` and the workspace lints forbid it):
//! the parent test RE-EXECUTES the same target as a CHILD process with the
//! desired env (`Command::env` — safe): it is the PARENT's PATH that
//! `Command::new("git")` consults, the child's has the stub first. The
//! test repo is created by the parent (clean PATH, real git) and passed
//! through the env.

// `killpg`/`process_group` are Unix (contract 6: `#[cfg(unix)]`, nix as
// a direct dependency); the test pids are read from `/proc`.
#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use nexus_core::git::{self, GitError};

/// The minimal real git repo (the stub's `-C` argument — never touched),
/// created by the parent (its PATH is clean).
fn make_repo(dir: &Path) -> PathBuf {
    let root = dir.join("repo");
    std::fs::create_dir_all(&root).expect("mkdir");
    for args in [
        &["init", "-q"][..],
        &[
            "-c",
            "user.email=t@t",
            "-c",
            "user.name=t",
            "commit",
            "--allow-empty",
            "-q",
            "-m",
            "t",
        ][..],
    ] {
        let status = Command::new("git")
            .arg("-C")
            .arg(&root)
            .args(args)
            .status()
            .expect("git init");
        assert!(status.success(), "git {args:?} failed");
    }
    root
}

/// The stub script: the `git` process records its pids (itself + its
/// `sleep` descendant) into `$GIT_STUB_PIDS`, then sleeps (`exec sleep 60`
/// — the group leader itself).
fn write_stub(bin_dir: &Path) {
    std::fs::create_dir_all(bin_dir).expect("mkdir stub");
    std::fs::write(
        bin_dir.join("git"),
        "#!/bin/sh\necho $$ > \"$GIT_STUB_PIDS\"\nsleep 30 &\necho $! >> \"$GIT_STUB_PIDS\"\nexec sleep 60\n",
    )
    .expect("write stub");
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(bin_dir.join("git"), std::fs::Permissions::from_mode(0o755))
        .expect("chmod stub");
}

/// Is the `pid` process still alive? A ZOMBIE (already SIGKILLed, not
/// yet reaped — the PID 1 of a container does not reap orphans, SPEC-033)
/// counts as dead: it will never do any more work.
fn alive(pid: u32) -> bool {
    let Ok(status) =
        std::fs::read_to_string(Path::new("/proc").join(pid.to_string()).join("status"))
    else {
        return false; // gone from /proc: dead
    };
    match status.lines().find(|line| line.starts_with("State:")) {
        Some(state) => !state.contains('Z'),
        None => false,
    }
}

/// The pids recorded by the stub (the `git` and its `sleep` descendant).
/// Empty if the stub was killed BEFORE its first write (cancellation on
/// the first poll) — nothing to verify on the group side then.
fn read_pids(pids_file: &Path) -> Vec<u32> {
    let Ok(text) = std::fs::read_to_string(pids_file) else {
        return Vec::new();
    };
    text.lines()
        .filter_map(|line| line.trim().parse::<u32>().ok())
        .collect()
}

/// Waits (bounded) for ALL the pids recorded by the stub to have
/// disappeared from `/proc`: the whole group was indeed taken down — no
/// orphaned descendant left (the old behavior let the `sleep` live for
/// ~30 s). An ABSENT pids file means the stub was killed before writing
/// anything (cancellation on the first poll) — proof too.
fn assert_group_dead(pids_file: &Path, cap: Duration) {
    if !pids_file.exists() {
        return;
    }
    let started = Instant::now();
    loop {
        let pids = read_pids(pids_file);
        let alive_count = pids.iter().filter(|&&pid| alive(pid)).count();
        if alive_count == 0 {
            return;
        }
        assert!(
            started.elapsed() < cap,
            "the stub's group was not killed: {alive_count} processes still alive out of {} (pids {pids:?})",
            pids.len()
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Waits (bounded) for the stub to have written its pids — the call is
/// in flight.
fn wait_stub_started(pids_file: &Path) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !pids_file.exists() {
        assert!(Instant::now() < deadline, "the stub never started");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// The three scenarios, in the CHILD process (PATH = stub first).
fn run_scenarios(repo: &Path, work: &Path) {
    // --- Case 1: cancellation kills the GROUP and returns `Cancelled` ---
    let flag = git::CancelFlag::new();
    let pids = work.join("pids1");
    let pids_for_thread = pids.clone();
    let flag_for_thread = flag.clone();
    let repo_for_thread = repo.to_path_buf();
    let call = std::thread::spawn(move || {
        // The scope lives ON the calling THREAD (thread-local) — the
        // flag travels by clone, as a server hands it to its scan
        // layer; the trigger fires from ANOTHER thread (the setter).
        git::scoped_cancel(&flag_for_thread, || {
            git::run_with_env(
                &repo_for_thread,
                &["log", "--oneline"],
                Duration::from_secs(10),
                &[(
                    "GIT_STUB_PIDS",
                    pids_for_thread.to_str().expect("utf8 pids path"),
                )],
            )
        })
    });
    wait_stub_started(&pids);
    flag.request();
    let started = Instant::now();
    let outcome = call.join().expect("call thread");
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "the call should have been killed by the flag, not finished its timeout"
    );
    assert!(
        matches!(outcome, Err(GitError::Cancelled)),
        "cancellation must return GitError::Cancelled — got: {outcome:?}"
    );
    assert_eq!(git::cancelled_children(), 1, "one group killed");
    assert_group_dead(&pids, Duration::from_secs(5));

    // --- Case 2: cancellation BEFORE the spawn — cut at the first poll ---
    let fresh = git::CancelFlag::new();
    fresh.request();
    let pids = work.join("pids2");
    let started = Instant::now();
    let outcome = git::scoped_cancel(&fresh, || {
        git::run_with_env(
            repo,
            &["log", "--oneline"],
            Duration::from_secs(10),
            &[("GIT_STUB_PIDS", pids.to_str().expect("utf8 pids path"))],
        )
    });
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "the first poll must cut immediately"
    );
    assert!(
        matches!(outcome, Err(GitError::Cancelled)),
        "cancellation must return GitError::Cancelled — got: {outcome:?}"
    );
    assert_group_dead(&pids, Duration::from_secs(5));

    // --- Case 3: the TIMEOUT path also kills the GROUP ---
    //
    // NO cancellation scope (outside the server — direct tests, like the
    // CLI tools outside `serve`): no canceller, only the time bound
    // acts. The historical `Timeout` error
    // stays exactly the same; the `sleep` descendant disappears all the
    // same (the old pid-only `kill()` let it live). The global counter
    // already carries the kills of cases 1-2: it is ITS DELTA that
    // proves a timeout is not counted as a cancellation.
    let kills_before_timeout = git::cancelled_children();
    let pids = work.join("pids3");
    let started = Instant::now();
    let outcome = git::run_with_env(
        repo,
        &["log", "--oneline"],
        Duration::from_secs(1),
        &[("GIT_STUB_PIDS", pids.to_str().expect("utf8 pids path"))],
    );
    assert!(
        matches!(outcome, Err(GitError::Timeout { .. })),
        "the timeout must return GitError::Timeout — got: {outcome:?}"
    );
    assert!(
        started.elapsed() >= Duration::from_millis(900),
        "the timeout must wait for ITS bound"
    );
    assert_eq!(
        git::cancelled_children(),
        kills_before_timeout,
        "a timeout is not counted as a cancellation"
    );
    assert_group_dead(&pids, Duration::from_secs(5));
}

const TEST_NAME: &str = "git_children_run_in_their_own_group_and_are_killed_with_it";

#[test]
fn git_children_run_in_their_own_group_and_are_killed_with_it() {
    let child = std::env::var_os("NEXUS_GIT_CANCEL_CHILD").is_some();
    if child {
        // CHILD process: the PATH already has the stub first, the repo
        // and the work directory arrive through the env.
        let repo = PathBuf::from(std::env::var_os("NEXUS_GIT_CANCEL_REPO").expect("repo env"));
        let work = PathBuf::from(std::env::var_os("NEXUS_GIT_CANCEL_WORK").expect("work env"));
        run_scenarios(&repo, &work);
        return;
    }

    // Parent process: prepares the stub (child's PATH), the repo (real
    // git) and the work directory, then re-runs THIS target with the
    // desired env.
    let env_dir = tempfile::tempdir().expect("tempdir env");
    write_stub(&env_dir.path().join("bin"));
    let repo = make_repo(env_dir.path());
    let work = env_dir.path().join("work");
    std::fs::create_dir_all(&work).expect("mkdir work");

    let exe = std::env::current_exe().expect("current exe");
    let status = Command::new(exe)
        .args([TEST_NAME, "--exact", "--nocapture", "--test-threads=1"])
        .env("NEXUS_GIT_CANCEL_CHILD", "1")
        .env("NEXUS_GIT_CANCEL_REPO", &repo)
        .env("NEXUS_GIT_CANCEL_WORK", &work)
        .env(
            "PATH",
            format!(
                "{}:{}",
                env_dir.path().join("bin").display(),
                std::env::var("PATH").unwrap_or_default()
            ),
        )
        .status()
        .expect("re-run the test binary");
    assert!(
        status.success(),
        "the child process scenarios failed ({status})"
    );
}
