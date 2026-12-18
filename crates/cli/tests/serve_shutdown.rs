//! PROCESS proof of SPEC-019: the `nexus` binary hands control back when
//! a tab keeps the `/api/events` SSE stream open.
//!
//! Fixed defect: the SSE stream had NO shutdown condition, the drain of
//! `axum::serve(...).with_graceful_shutdown` waited for the closing of
//! ALL connections — which never came. For the user, `Ctrl-C` on
//! `nexus serve` did not hand control back while a dashboard tab was
//! open: the process stayed alive, kept the port and the `nexus.lock`
//! lock.
//!
//! Exact mission scenario: server launched as a PROCESS
//! (`CARGO_BIN_EXE_nexus`, ephemeral port `--port 0`, temporary
//! `--data-dir`), one open SSE connection, `SIGINT` (then `SIGTERM`,
//! which belongs to the CLI and triggers the SAME shared signal) to the
//! exact pid of the server — never `pkill`/`killall` —, bounded time to
//! exit, lock removed and stream CLOSED on the client side (no kill of
//! the process).
//!
//! The in-process (injected) proof lives in `crates/api/tests/shutdown.rs`;
//! the launch/lock conventions are those of `serve_lock.rs`.

mod support;

use std::io::{Read as _, Write as _};
use std::net::TcpStream;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use nexus_api::lock;

/// The `nexus` binary compiled for the tests (CARGO_BIN_EXE, provided
/// by cargo for the cli crate bin).
fn nexus_bin() -> &'static str {
    env!("CARGO_BIN_EXE_nexus")
}

/// Spawns `nexus serve --port 0 --data-dir <dir>` in the background
/// (ephemeral port: no conflict between parallel tests).
fn spawn_serve(data_dir: &Path) -> Child {
    let mut command = Command::new(nexus_bin());
    support::stop::spawn_with_platform_flags(&mut command);
    command
        .arg("serve")
        .arg("--port")
        .arg("0")
        .arg("--data-dir")
        .arg(data_dir)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn nexus serve")
}

/// Waits (max 10 s) for the lock to appear and returns it (it carries
/// the REAL port of the server — SPEC-010).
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

/// Sends a Unix signal to the EXACT pid of the server (no `unsafe`,
/// never a command-line pattern — SPEC-019 "hygiene").
fn signal(child: &Child, signal_name: &str) {
    support::stop::stop_nexus(child.id(), signal_name);
}

/// Waits for the process to end WITHIN THE BOUND and returns (duration, code).
fn wait_exit_bounded(child: Child, bound: Duration) -> (Duration, i32) {
    let mut child = child;
    let started = Instant::now();
    let deadline = started + bound;
    loop {
        match child.try_wait().expect("try_wait") {
            Some(status) => return (started.elapsed(), status.code().unwrap_or(-1)),
            None if Instant::now() > deadline => {
                panic!("nexus serve did not exit within {bound:?} — SPEC-019 violated")
            }
            None => std::thread::sleep(Duration::from_millis(20)),
        }
    }
}

/// Opens the SSE stream and KEEPS it open: returns the socket once the
/// headers are read (200 + text/event-stream).
fn open_sse(port: u16) -> TcpStream {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .expect("read timeout");
    let request = format!(
        "GET /api/events HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAccept: text/event-stream\r\n\r\n"
    );
    stream.write_all(request.as_bytes()).expect("write request");
    let mut head = Vec::new();
    let mut byte = [0_u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        let read = stream.read(&mut byte).expect("read headers");
        assert!(
            read > 0,
            "connection closed before headers: {}",
            String::from_utf8_lossy(&head)
        );
        head.push(byte[0]);
    }
    let head = String::from_utf8_lossy(&head).to_string();
    assert!(
        head.starts_with("HTTP/1.1 200"),
        "SSE must open with 200, got {head}"
    );
    assert!(
        head.to_ascii_lowercase().contains("text/event-stream"),
        "SSE must announce text/event-stream, got {head}"
    );
    stream
}

/// Does the SSE client see the stream CLOSE (EOF) after shutdown? The
/// pre-SPEC-019 defect: the connection stayed open forever (the read
/// timeout below would be the reverse proof).
fn sse_sees_eof(mut stream: TcpStream) -> bool {
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .expect("read timeout");
    let mut byte = [0_u8; 1];
    loop {
        match stream.read(&mut byte) {
            Ok(0) => return true,   // EOF: clean close by the server
            Ok(_) => continue,      // residual bytes (final chunk…)
            Err(_) => return false, // timeout: the connection is STILL open
        }
    }
}

/// The full scenario: SSE open, signal, bounded exit, lock removed,
/// stream closed on the client side.
fn assert_bounded_stop(signal_name: &str) {
    let data = tempfile::tempdir().expect("tempdir");
    let child = spawn_serve(data.path());
    let entry = wait_for_lock(data.path());
    let sse = open_sse(entry.port);

    signal(&child, signal_name);
    let (elapsed, code) = wait_exit_bounded(child, Duration::from_secs(10));
    assert_eq!(code, 0, "a clean shutdown by {signal_name} must exit 0");
    // Bounded delay: well under the 3 s grace (a few ms in practice) —
    // before SPEC-019, this time was not finite at all (>20 s measured).
    assert!(
        elapsed < Duration::from_secs(3),
        "SIGINT/SIGTERM with an open SSE must hand control back fast (SPEC-019), took {elapsed:?}"
    );
    assert!(
        !lock::lock_path(data.path()).exists(),
        "a bounded shutdown must remove the lock"
    );
    assert!(
        sse_sees_eof(sse),
        "the SSE client must see the stream CLOSE (EOF) — not a process killed under it"
    );
}

#[test]
fn sigint_with_an_open_sse_stream_exits_bounded_and_closes_the_stream() {
    // The user scenario: Ctrl-C (SIGINT), dashboard tab open.
    assert_bounded_stop("INT");
}

#[test]
fn sigterm_with_an_open_sse_stream_exits_bounded_and_closes_the_stream() {
    // SIGTERM belongs to the CLI (the desktop embeds the same serve
    // without SIGTERM capture): it triggers the SAME shared shutdown
    // signal.
    assert_bounded_stop("TERM");
}
