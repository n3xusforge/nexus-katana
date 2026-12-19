//! PROCESS proofs of SPEC-040: the tray breaks NOTHING at the `nexus`
//! binary level — it is never fatal, `--no-tray` short-circuits the
//! attempt, and the shutdown path (SIGINT → SPEC-019) stays exact.
//!
//! The tests NEVER require a present SNI host (no host exists in the
//! harness, contract 5):
//!
//! - **missing SNI host — SIMULATED deterministically**:
//!   `DBUS_SESSION_BUS_ADDRESS` points at a nonexistent socket for the
//!   child process only — ksni fails to connect, the server still
//!   starts (ONE log line, non-fatal), answers on the lock port, and
//!   SIGINT hands control back (exit 0, lock removed);
//! - **`--no-tray`**: one line notes the deactivation, NO attempt
//!   (no failure line), the server answers as today;
//! - the proof of the SHUTDOWN THROUGH THE MENU (same handle as SIGINT,
//!   same final state) is IN-PROCESS: `crates/cli/src/tray.rs` (module
//!   tests, internal API without DBus) — this file proves the PROCESS.
//!
//! Conventions of `serve_lock.rs` / `serve_shutdown.rs`: ephemeral port
//! (`--port 0`), disposable data dir, signals to the EXACT pid (never
//! `pkill`/`killall`), bounded exits.

mod support;

use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use nexus_api::lock;

/// The `nexus` binary compiled for the tests (CARGO_BIN_EXE, provided
/// by cargo for the cli crate bin).
fn nexus_bin() -> &'static str {
    env!("CARGO_BIN_EXE_nexus")
}

/// Spawns `nexus serve --port 0 --data-dir <dir>` with the given
/// arguments and environment, captured outputs (the tray lines are
/// checked after shutdown).
fn spawn_serve(data_dir: &Path, args: &[&str], env: &[(&str, &str)]) -> Child {
    let mut command = Command::new(nexus_bin());
    support::stop::spawn_with_platform_flags(&mut command);
    command
        .arg("serve")
        .arg("--port")
        .arg("0")
        .arg("--data-dir")
        .arg(data_dir)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for arg in args {
        command.arg(arg);
    }
    for (key, value) in env {
        command.env(key, value);
    }
    command.spawn().expect("spawn nexus serve")
}

/// Waits (max 30s — SPEC-063 hygiene, run 50452323437: the serve
/// processes start right after http_contract's 85 tests hammered the
/// 2-vCPU runner; the spawn + store migrations outlasted the old 10s)
/// for the lock to appear and returns it (it carries the REAL port of
/// the server — SPEC-010). On timeout the panic carries the serve's
/// OWN words (the captured stdout/stderr) and the process state: a
/// crash names itself, a live-but-lockless serve names the deadline.
fn wait_for_lock(data_dir: &Path, child: &mut Child) -> lock::LockEntry {
    let path = lock::lock_path(data_dir);
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        match lock::read_lock(&path) {
            Ok(Some(entry)) => return entry,
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(50));
            }
            Ok(None) => panic!(
                "nexus.lock never appeared under {} — {}",
                data_dir.display(),
                serve_startup_diagnosis(child)
            ),
            Err(error) => panic!("nexus.lock unreadable while serve runs: {error}"),
        }
    }
}

/// The startup diagnosis carried by the timeout's panic: the serve's
/// captured stdout/stderr and the process state. The drain is BOUNDED
/// (2s per pipe) — a live serve holds its pipes open, a bare
/// `read_to_end` would hang the panic itself.
fn serve_startup_diagnosis(child: &mut Child) -> String {
    let state = match child.try_wait().expect("try_wait the serve") {
        Some(status) => format!("process EXITED: {status}"),
        None => "process still running".to_string(),
    };
    let mut report = format!("serve startup diagnosis: {state}");
    // `ChildStdout` and `ChildStderr` are distinct types: the pipes are
    // unified behind the trait object so one drain serves both.
    use std::io::Read as _;
    let pipes = [
        (
            "stdout",
            child
                .stdout
                .take()
                .map(|p| Box::new(p) as Box<dyn std::io::Read + Send>),
        ),
        (
            "stderr",
            child
                .stderr
                .take()
                .map(|p| Box::new(p) as Box<dyn std::io::Read + Send>),
        ),
    ];
    for (name, pipe) in pipes {
        let Some(mut pipe) = pipe else {
            report.push_str(&format!("\n{name}: not captured"));
            continue;
        };
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut buffer = Vec::new();
            let _ = pipe.read_to_end(&mut buffer);
            let _ = tx.send(buffer);
        });
        match rx.recv_timeout(Duration::from_secs(2)) {
            Ok(bytes) if bytes.is_empty() => report.push_str(&format!("\n{name}: EMPTY")),
            Ok(bytes) => {
                report.push_str(&format!("\n{name}:\n{}", String::from_utf8_lossy(&bytes)))
            }
            Err(_) => report.push_str(&format!(
                "\n{name}: no output within 2s (the live serve holds the pipe open)"
            )),
        }
    }
    report
}

/// Sends a Unix signal to the EXACT pid of the server (never a
/// command-line pattern — SPEC-019 "hygiene").
fn signal(child: &Child, signal_name: &str) {
    support::stop::stop_nexus(child.id(), signal_name);
}

/// Waits for the process to end WITHIN THE BOUND and returns the code.
fn wait_exit(child: &mut Child) -> i32 {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        match child.try_wait().expect("try_wait") {
            Some(status) => return status.code().unwrap_or(-1),
            None if Instant::now() > deadline => panic!("nexus serve did not exit in time"),
            None => std::thread::sleep(Duration::from_millis(50)),
        }
    }
}

/// The captured outputs (stdout + stderr) of the finished process.
fn captured_output(mut child: Child) -> String {
    let mut output = String::new();
    if let Some(mut stdout) = child.stdout.take() {
        use std::io::Read;
        let _ = stdout.read_to_string(&mut output);
    }
    if let Some(mut stderr) = child.stderr.take() {
        use std::io::Read;
        let _ = stderr.read_to_string(&mut output);
    }
    output
}

/// A session DBus socket that does not exist: ksni fails to connect on
/// EVERY machine (even a box with a real tray) — the deterministic
/// simulation of the missing SNI host.
fn no_session_bus() -> (&'static str, &'static str) {
    (
        "DBUS_SESSION_BUS_ADDRESS",
        "unix:path=/nonexistent/nexus-test-no-session-bus",
    )
}

#[test]
fn a_missing_tray_host_is_logged_once_and_never_fatal() {
    // Session with a SIMULATED missing SNI host (invalid DBus address):
    // the server still STARTS (contract 1: never the reverse), ONE
    // single line notes it, and the SIGINT shutdown follows the exact
    // SPEC-019 path (exit 0, lock removed).
    let data = tempfile::tempdir().expect("tempdir");
    let mut child = spawn_serve(data.path(), &[], &[no_session_bus()]);
    let entry = wait_for_lock(data.path(), &mut child);
    assert!(
        lock::nexus_answers(entry.port),
        "the server answers despite the missing SNI host"
    );

    signal(&child, "INT");
    let code = wait_exit(&mut child);
    assert_eq!(code, 0, "the tray failure does not change the exit: exit 0");
    assert!(
        !lock::lock_path(data.path()).exists(),
        "the clean shutdown removes the lock as before SPEC-040"
    );

    let output = captured_output(child);
    let lines: Vec<&str> = output
        .lines()
        .filter(|line| line.contains("tray unavailable"))
        .collect();
    assert_eq!(
        lines.len(),
        1,
        "ONE single log line for the missing tray, got: {output}"
    );
    assert!(
        !output.contains("tray disabled"),
        "--no-tray was not passed: the deactivation line has nothing to do here"
    );
}

#[test]
fn no_tray_flag_skips_the_attempt_entirely() {
    // `--no-tray` (contract 4): NOT EVEN the attempt — no failure line,
    // one deactivation line, the server answers and the SIGINT shutdown
    // stays the SPEC-019 path (headless servers).
    let data = tempfile::tempdir().expect("tempdir");
    let mut child = spawn_serve(data.path(), &["--no-tray"], &[no_session_bus()]);
    let entry = wait_for_lock(data.path(), &mut child);
    assert!(
        lock::nexus_answers(entry.port),
        "the server answers with --no-tray"
    );

    signal(&child, "INT");
    let code = wait_exit(&mut child);
    assert_eq!(code, 0, "clean shutdown: exit 0");
    assert!(
        !lock::lock_path(data.path()).exists(),
        "the lock is removed"
    );

    let output = captured_output(child);
    assert!(
        output.contains("tray disabled"),
        "one line notes the deactivation, got: {output}"
    );
    assert!(
        !output.contains("tray unavailable"),
        "--no-tray short-circuits the attempt: no failure line, got: {output}"
    );
}
