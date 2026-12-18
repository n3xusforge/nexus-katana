//! SPEC-026 anti-regression guard: the `nexus-desktop` binary starts
//! without ever installing a SECOND global subscriber, and the unique
//! init (SPEC-013, in `nexus_desktop::run()`) runs well before any
//! graphical interface.
//!
//! Why LAUNCH the binary: the targeted regression (SPEC-013) lived in
//! `main` — panic "a global default trace dispatcher has already been
//! set" at startup, window never opened, and no test launched `main`,
//! so every gate stayed green for weeks. This test executes the real
//! binary (`env!` + `CARGO_BIN_EXE_nexus-desktop`):
//!
//! - `NEXUS_DATA_DIR` and `NEXUS_CACHE_DIR` point at tempdirs — never
//!   the real database; the in-process server binds `127.0.0.1:0`
//!   (ephemeral), never the web port 8311;
//! - bounded wait: `try_wait` loop (20 s cap); as soon as
//!   `logs/nexus.log` exists, a 3 s grace delay lets the pre-GUI phase
//!   finish, then `kill()` by pid (std API, never `pkill`);
//! - assertions:
//!   1. the combined output contains NEITHER `SetGlobalDefaultError`
//!      NOR "a global default trace dispatcher has already been set" —
//!      the exact signature of the double subscriber;
//!   2. `<data_dir>/logs/nexus.log` EXISTS: the unique init ran — it
//!      can only have run if `main` did not die before it (red before
//!      the fix on both criteria, green after).
//!
//! A panic AFTER the log init (GTK/display failure in a headless
//! environment: the `.expect` of the Tauri context) is out of contract
//! — it is a display failure, not a double subscriber; a global ban on
//! "panicked at" would make this test environment-dependent (green on
//! a machine with a display, red in headless CI).

use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Reads a pipe until it closes (called from a thread: the process
/// under test can produce enough output to fill a pipe and block
/// itself if nobody reads).
fn read_all(mut reader: impl Read) -> String {
    let mut buffer = Vec::new();
    let _ = reader.read_to_end(&mut buffer);
    String::from_utf8_lossy(&buffer).into_owned()
}

#[test]
fn desktop_startup_installs_the_log_file_without_a_second_subscriber() {
    let data = tempfile::tempdir().expect("tempdir data");
    let cache = tempfile::tempdir().expect("tempdir cache");
    let log_file = data.path().join("logs").join("nexus.log");

    let mut child = Command::new(env!("CARGO_BIN_EXE_nexus-desktop"))
        .env("NEXUS_DATA_DIR", data.path())
        .env("NEXUS_CACHE_DIR", cache.path())
        // Deterministic filter (the default `info,nexus_scan=debug`),
        // without depending on the host session's possible `RUST_LOG`.
        .env_remove("RUST_LOG")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn nexus-desktop");
    // PID kept for the traceability of the bounded kill below (the
    // std API's `kill()` kills that exact pid — never a command-line
    // pattern).
    let _pid = child.id();

    let stdout_pipe = child.stdout.take().expect("stdout piped");
    let stderr_pipe = child.stderr.take().expect("stderr piped");
    let stdout_reader = std::thread::spawn(move || read_all(stdout_pipe));
    let stderr_reader = std::thread::spawn(move || read_all(stderr_pipe));

    // Bounded wait: out as soon as the process dies, or as soon as the
    // guarded phase is proven (log present + 3 s grace), or at the hard
    // 20 s cap (kill by pid in that case).
    let started = Instant::now();
    let mut log_seen_at: Option<Instant> = None;
    let mut exited = false;
    while started.elapsed() < Duration::from_secs(20) {
        if child.try_wait().expect("try_wait").is_some() {
            exited = true;
            break;
        }
        if log_seen_at.is_none() && log_file.exists() {
            log_seen_at = Some(Instant::now());
        }
        if log_seen_at.is_some_and(|seen| seen.elapsed() > Duration::from_secs(3)) {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    if !exited {
        // Window opened (machine with a display) or suspended process:
        // the proof is done, we kill the process under test by its pid.
        let _ = child.kill();
    }
    // Reaps the pid in ALL paths (hard cap included) — no zombie.
    let _ = child.wait();
    let stdout = stdout_reader.join().expect("stdout reader thread");
    let stderr = stderr_reader.join().expect("stderr reader thread");
    let output = format!("{stdout}{stderr}");

    // (1) The double-subscriber signature never appears.
    assert!(
        !output.contains("SetGlobalDefaultError"),
        "a second global subscriber was installed at startup \
         (SPEC-013 regression) — combined output:\n{output}"
    );
    assert!(
        !output.contains("a global default trace dispatcher has already been set"),
        "the global dispatcher was set twice — combined output:\n{output}"
    );
    // (2) The unique init (SPEC-013, in `run()`) ran: `main` cannot
    // have died before it, and the desktop keeps its log file.
    assert!(
        log_file.is_file(),
        "logs/nexus.log must exist from startup (the log init \
         lives in run()) — combined output:\n{output}"
    );
}
