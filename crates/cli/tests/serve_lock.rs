//! SPEC-010 proofs on the CLI side: `nexus serve` writes the lock
//! `<data_dir>/nexus.lock` (kind=serve) **after its bind, with the real
//! port** — whatever `--port` (default 8311, `--port 0`, `--port N`) —
//! and removes it on clean shutdown (SIGTERM as well as SIGINT).
//!
//! The full cohabitation chain is proven BY COMPOSITION (SPEC-001
//! dependency arrows: cli → api, desktop → api, never cli → desktop):
//!
//! - this file proves what the `nexus` BINARY writes: kind=serve lock,
//!   process PID, real bound port, nexus answer on that port, removal
//!   on clean shutdown;
//! - `crates/desktop` (startup.rs and tests/cohabitation.rs) proves that
//!   `startup::plan` reads THAT SAME format (shared module
//!   `nexus_api::lock`) and returns `ReuseServer` on the lock port,
//!   even ≠ 8311.
//!
//! No external network: everything goes through the loopback. The 8311
//! default is covered only if the port is free (otherwise the case is
//! skipped with an explicit message — a busy port on the machine is not
//! a defect of the repo).

mod support;

use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use nexus_api::lock::{self, LockKind};

/// The `nexus` binary compiled for the tests (CARGO_BIN_EXE, provided
/// by cargo for the cli crate bin).
fn nexus_bin() -> &'static str {
    env!("CARGO_BIN_EXE_nexus")
}

/// Spawns `nexus serve --data-dir <dir> [--port N]` in the background.
fn spawn_serve(data_dir: &Path, port: Option<u16>) -> Child {
    let mut command = Command::new(nexus_bin());
    support::stop::spawn_with_platform_flags(&mut command);
    command
        .arg("serve")
        .arg("--data-dir")
        .arg(data_dir)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(port) = port {
        command.arg("--port").arg(port.to_string());
    }
    command.spawn().expect("spawn nexus serve")
}

/// Waits (max 10 s) for the lock to appear and returns it.
fn wait_for_lock(data_dir: &Path) -> nexus_api::lock::LockEntry {
    let path = lock::lock_path(data_dir);
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match lock::read_lock(&path) {
            Ok(Some(entry)) => return entry,
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(50));
            }
            Ok(None) => panic!("nexus.lock never appeared under {}", data_dir.display()),
            Err(error) => panic!("nexus.lock unreadable while serve runs: {error}"),
        }
    }
}

/// Sends a Unix signal via the `kill` tool (no `unsafe`, no new
/// dependency; consistent with `pid_alive` of the shared module).
fn signal(child: &Child, signal_name: &str) {
    support::stop::stop_nexus(child.id(), signal_name);
}

/// Waits for the process to end and returns its exit code.
fn wait_exit(child: Child) -> i32 {
    let mut child = child;
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match child.try_wait().expect("try_wait") {
            Some(status) => return status.code().unwrap_or(-1),
            None if Instant::now() > deadline => panic!("nexus serve did not exit in time"),
            None => std::thread::sleep(Duration::from_millis(50)),
        }
    }
}

/// A free port outside the kernel ephemeral range (no `:0` bind of the
/// parallel tests can take it back between the probe and the serve).
fn free_fixed_port(mut range: std::ops::Range<u16>) -> u16 {
    range
        .find(|&port| std::net::TcpListener::bind(("127.0.0.1", port)).is_ok())
        .expect("a free non-ephemeral port must exist")
}

#[test]
fn serve_custom_port_writes_serve_lock_with_the_real_port_and_removes_it_on_sigterm() {
    // `--port 0`: EPHEMERAL port chosen by the kernel. The requested
    // invariant is that the lock carries the REAL port — never a
    // constant, never 0.
    let data = tempfile::tempdir().expect("tempdir");
    std::fs::create_dir_all(data.path()).expect("mkdir");
    let child = spawn_serve(data.path(), Some(0));
    let entry = wait_for_lock(data.path());

    assert_eq!(entry.kind, LockKind::Serve, "kind=serve required");
    assert_eq!(
        entry.pid,
        child.id(),
        "the lock must carry the serve process PID"
    );
    assert_ne!(entry.port, 0, "the lock must carry the REAL bound port");
    assert_ne!(
        entry.port, 8311,
        "--port 0 must not fall back to the documented default"
    );
    // The lock port is indeed that of a live nexus server: it is this
    // port the desktop will reuse (startup::plan → ReuseServer).
    assert!(
        lock::nexus_answers(entry.port),
        "the lock port must answer like nexus (GET /api/summary 200)"
    );

    // Clean shutdown by SIGTERM: the lock is removed.
    signal(&child, "TERM");
    let code = wait_exit(child);
    assert_eq!(code, 0, "clean SIGTERM stop must exit 0");
    assert!(
        !lock::lock_path(data.path()).exists(),
        "a clean stop must remove the lock"
    );
}

#[test]
fn serve_default_port_writes_lock_8311_and_removes_it_on_sigint() {
    // Documented default (SPEC-005): without --port, the lock carries
    // 8311. The shutdown is tested by SIGINT, which takes the server's
    // internal graceful shutdown (the ctrl-c of
    // nexus_api::server::serve).
    if lock::port_accepts_tcp(8311) {
        eprintln!("8311 already busy on this machine: default case skipped");
        return;
    }
    let data = tempfile::tempdir().expect("tempdir");
    std::fs::create_dir_all(data.path()).expect("mkdir");
    let child = spawn_serve(data.path(), None);
    let entry = wait_for_lock(data.path());
    assert_eq!(entry.kind, LockKind::Serve);
    assert_eq!(entry.pid, child.id());
    assert_eq!(entry.port, 8311, "default --port must yield lock port 8311");

    signal(&child, "INT");
    let code = wait_exit(child);
    assert_eq!(code, 0, "clean SIGINT stop must exit 0");
    assert!(
        !lock::lock_path(data.path()).exists(),
        "a clean stop must remove the lock"
    );
}

#[test]
fn serve_fixed_port_writes_that_port_in_the_lock() {
    // The `nexus serve --port 9000` scenario of the cohabitation table:
    // the chosen FIXED port appears as-is in the lock — this is the
    // port the desktop will reuse (proven on the desktop side in
    // crates/desktop: startup::plan → ReuseServer on the lock port).
    let chosen = free_fixed_port(23_000..24_000);
    let data = tempfile::tempdir().expect("tempdir");
    std::fs::create_dir_all(data.path()).expect("mkdir");
    let child = spawn_serve(data.path(), Some(chosen));
    let entry = wait_for_lock(data.path());
    assert_eq!(entry.kind, LockKind::Serve);
    assert_eq!(
        entry.port, chosen,
        "--port N must yield exactly N in the lock (never a constant)"
    );
    assert!(
        lock::nexus_answers(entry.port),
        "the served port must answer like nexus"
    );
    signal(&child, "TERM");
    let code = wait_exit(child);
    assert_eq!(code, 0);
    assert!(
        !lock::lock_path(data.path()).exists(),
        "a clean stop must remove the lock"
    );
}
