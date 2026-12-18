//! SPEC-029 proofs — clean desktop shutdown: a single path for SIGINT,
//! SIGTERM and window closing (exit 0, lock removed, SSE streams ended,
//! zero zombie windows).
//!
//! Two proof levels, stated as such:
//!
//! **Level 1 — always green, WITHOUT a window** ([`delegate_shutdown_...`]):
//! `start_in_process` (the desktop's REAL in-process server, `Delegate`
//! policy, injected signal) + raw SSE client: the trigger ends the SSE
//! stream and the server task under the desktop grace — this is the
//! SHARED path the window takes, testable without GUI.
//!
//! **Level 2 — the cases on the REAL BINARY** ([`desktop_shutdown_...`],
//! case 1 `SIGINT`, case 2 `SIGTERM`, case 3 mid-scan): exit < 10 s,
//! code 0, lock removed, mute port. They run ONLY on explicit opt-in
//! (`NEXUS_DESKTOP_TEST_ALLOW_WINDOW=1`, machine with a display):
//!
//! - **headless** (neither `DISPLAY` nor `WAYLAND_DISPLAY`): the binary
//!   panics at the Tauri context AFTER the log init, BEFORE any signal
//!   handler (empirical proof SPEC-026) — no variant, SIGTERM included,
//!   can run without a display: a limit of the platform, not of the
//!   tested path;
//! - **display present without opt-in**: launching the binary would
//!   open a window on the user's session — FORBIDDEN during
//!   `cargo test` (SPEC-029 constraint: never a window, no capture, no
//!   launch that displays anything). The opt-in is the manual gesture
//!   described in the PR.
//!
//! Every skip carries its named reason. What stays proven elsewhere is
//! listed in the module and the PR: SPEC-019 (`shutdown.rs`),
//! SPEC-023/024 (`http_contract.rs::shutdown_mid_scan_...`) — green
//! WITHOUT modification — and level 1 above for the desktop composition.
//!
//! [`startup_logs.rs`] pattern: `nice -n 19`, TEMPORARY envs
//! (`NEXUS_DATA_DIR`/`NEXUS_CACHE_DIR` — never the real database),
//! EPHEMERAL port `:0` (never 8311, real one read in the lock), bounded
//! wait in a `try_wait` loop (cap), kill by PID at the cap — never
//! `pkill`.

use std::io::{Read, Write};
use std::net::SocketAddr;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use nexus_api::lock;
use nexus_desktop::server::start_in_process;
use nexus_store::models::{NewProject, ProjectStatus, SourceKind};

// ---------------------------------------------------------------------------
// Level 1 — the shared path, WITHOUT a window (always green)
// ---------------------------------------------------------------------------

/// `start_in_process` (`Delegate` policy, SPEC-029 contract 4): the
/// INJECTED shutdown signal ends the `/api/events` SSE stream then the
/// server task, under the desktop grace (5 s). This is exactly the path
/// the binary's shutdown sequence takes (it triggers THAT signal),
/// proven here without GUI.
#[tokio::test(flavor = "multi_thread")]
async fn delegate_shutdown_ends_the_sse_and_the_server_task_under_the_desktop_grace() {
    let data = tempfile::tempdir().expect("tempdir");
    let (addr, task, shutdown) = start_in_process(data.path())
        .await
        .expect("in-process server");
    let port = addr.port();
    assert_ne!(port, 0, "ephemeral port observed");
    assert_ne!(port, 8311, "desktop must never take the fixed web port");

    // A RAW SSE client (shutdown.rs pattern): the stream is open when
    // the shutdown fires — it must end AT the shared signal (SPEC-019).
    let mut stream = tokio::net::TcpStream::connect(SocketAddr::from(([127, 0, 0, 1], port)))
        .await
        .expect("connect");
    let request = format!(
        "GET /api/events HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAccept: text/event-stream\r\n\r\n"
    );
    use tokio::io::AsyncWriteExt;
    stream.write_all(request.as_bytes()).await.expect("write");
    // Headers read: the stream is alive on the server side.
    let mut header = [0_u8; 1];
    let mut seen = Vec::new();
    while !seen.ends_with(b"\r\n\r\n") {
        use tokio::io::AsyncReadExt;
        let n = stream.read(&mut header).await.expect("read headers");
        assert!(n > 0, "the SSE stream closed before its headers");
        seen.push(header[0]);
    }

    // The INJECTED trigger (what the desktop sequence triggers):
    shutdown.trigger();
    let started = Instant::now();
    // The SSE stream ends (EOF) — well before the 5 s grace.
    use tokio::io::AsyncReadExt;
    tokio::time::timeout(Duration::from_secs(3), async {
        let mut buffer = Vec::new();
        let _ = stream.read_to_end(&mut buffer).await;
    })
    .await
    .expect("the SSE stream must end at the injected shutdown");
    // The server task hands control back (drain bounded by the API, 3 s)
    // — therefore under the 5 s desktop grace.
    tokio::time::timeout(DESKTOP_GRACE_TEST, task)
        .await
        .expect("the server task must finish under the desktop grace")
        .expect("server task");
    assert!(
        started.elapsed() < DESKTOP_GRACE_TEST,
        "the shutdown must take a few hundred ms, not the whole grace"
    );
}

/// The desktop grace (5 s) mirrored for the test (contract 1.5
/// constant; the literal lives in the binary, this test bounds ITS own
/// waits).
const DESKTOP_GRACE_TEST: Duration = Duration::from_secs(5);

// ---------------------------------------------------------------------------
// Level 2 — the REAL binary: SIGINT / SIGTERM / mid-scan (opt-in)
// ---------------------------------------------------------------------------

/// The MANUAL opt-in (never set by `cargo test`): "I accept that a
/// window appears for a few seconds" — the manual check of the spec,
/// on a machine with a display, temporary envs.
const ALLOW_WINDOW_ENV: &str = "NEXUS_DESKTOP_TEST_ALLOW_WINDOW";

/// Reads a pipe until it closes (startup_logs.rs pattern: the process
/// under test must never fill a pipe without a reader).
fn read_all(mut reader: impl Read) -> String {
    let mut buffer = Vec::new();
    let _ = reader.read_to_end(&mut buffer);
    String::from_utf8_lossy(&buffer).into_owned()
}

/// Spawns the REAL binary (`nice -n 19`, temporary envs, stdout/stderr
/// drained by threads — never a real database nor port 8311).
fn spawn_desktop(
    data_dir: &std::path::Path,
    cache_dir: &std::path::Path,
) -> (
    std::process::Child,
    std::thread::JoinHandle<String>,
    std::thread::JoinHandle<String>,
) {
    let bin = env!("CARGO_BIN_EXE_nexus-desktop");
    let mut child = Command::new("nice")
        .args(["-n", "19", bin])
        .env("NEXUS_DATA_DIR", data_dir)
        .env("NEXUS_CACHE_DIR", cache_dir)
        .env_remove("RUST_LOG")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn nexus-desktop");
    let stdout_pipe = child.stdout.take().expect("stdout piped");
    let stderr_pipe = child.stderr.take().expect("stderr piped");
    let stdout_reader = std::thread::spawn(move || read_all(stdout_pipe));
    let stderr_reader = std::thread::spawn(move || read_all(stderr_pipe));
    (child, stdout_reader, stderr_reader)
}

/// Waits (bounded, 20 s cap) for the in-process server to listen: the
/// lock goes from the placeholder (port 0) to the REAL port, and that
/// port accepts a TCP connection. `None` = early exit of the process
/// before any signal (single-instance: a REAL desktop was running on
/// the session) — the named reason is returned for an HONEST skip.
fn wait_for_live_port(
    child: &mut std::process::Child,
    data_dir: &std::path::Path,
) -> Result<u16, String> {
    let lock_file = lock::lock_path(data_dir);
    let started = Instant::now();
    loop {
        if let Some(status) = child.try_wait().expect("try_wait") {
            // Exited BEFORE our signal: the single-instance plugin saw a
            // live desktop on the session and transferred the focus
            // (exit 0, never our fault); any other code is a boot
            // failure — a real regression, not a skip.
            if status.code() == Some(0) {
                return Err("another nexus desktop lives on the session: the \
                            single-instance plugin transferred the focus and this test \
                            instance exited early (exit 0 before any signal)"
                    .to_string());
            }
            panic!("the desktop binary exited before the signal: {status:?}");
        }
        if let Ok(Some(entry)) = lock::read_lock(&lock_file)
            && entry.port != 0
        {
            let address = SocketAddr::from(([127, 0, 0, 1], entry.port));
            if std::net::TcpStream::connect_timeout(&address, Duration::from_secs(1)).is_ok() {
                return Ok(entry.port);
            }
        }
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "the in-process server never opened its port (lock: {:?})",
            lock::read_lock(&lock_file)
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The signal is sent by the PATH's `kill` process — THE SAME gesture
/// as the user (never `pkill`: only the child's pid is targeted).
fn send_signal(child: &std::process::Child, signal: &str) {
    let status = Command::new("kill")
        .arg(format!("-{signal}"))
        .arg(child.id().to_string())
        .status()
        .expect("kill binary");
    assert!(status.success(), "kill {signal} {} failed", child.id());
}

/// A raw SSE client, in a thread: connects, reads the headers (the
/// stream is alive), then reads to EOF — the EOF instant is the proof
/// that "the SSE stream ends BEFORE the process exits".
fn open_sse_and_read_to_eof(
    port: u16,
    opened: Arc<AtomicBool>,
) -> std::thread::JoinHandle<Option<Instant>> {
    std::thread::spawn(move || {
        let address = SocketAddr::from(([127, 0, 0, 1], port));
        let mut stream = std::net::TcpStream::connect_timeout(&address, Duration::from_secs(2))
            .expect("SSE connect");
        stream
            .set_read_timeout(Some(Duration::from_secs(15)))
            .expect("read timeout");
        let request = format!(
            "GET /api/events HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAccept: text/event-stream\r\n\r\n"
        );
        stream.write_all(request.as_bytes()).expect("SSE write");
        let mut byte = [0_u8; 1];
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            match stream.read(&mut byte) {
                Ok(0) => return None, // closed before its headers
                Ok(_) => head.push(byte[0]),
                Err(error) => panic!("SSE headers: {error}"),
            }
        }
        opened.store(true, Ordering::SeqCst);
        // EOF: the stream ends at the shared signal (or at the death of
        // the process — the ordering assertion tells the two apart).
        let mut sink = Vec::new();
        match stream.read_to_end(&mut sink) {
            Ok(_) => Some(Instant::now()),
            Err(_) => Some(Instant::now()),
        }
    })
}

/// Waits (bounded, 10 s cap — 5 s bound + boot margin) for the process
/// to exit. At the cap: kill by PID (never `pkill`) THEN fail — the
/// red of the contract ("the process does not exit").
fn wait_exit_under_cap(
    child: &mut std::process::Child,
    cap: Duration,
) -> (std::process::ExitStatus, Instant) {
    let started = Instant::now();
    loop {
        if let Some(status) = child.try_wait().expect("try_wait") {
            return (status, Instant::now());
        }
        if started.elapsed() >= cap {
            let _ = child.kill();
            let _ = child.wait();
            panic!(
                "the process does not exit {} s after the signal (cap reached, kill by PID) — \
                 the SPEC-029 defect is back",
                cap.as_secs()
            );
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// The lock is REMOVED (file absent — never a stale lock).
fn assert_lock_gone(data_dir: &std::path::Path) {
    let lock_file = lock::lock_path(data_dir);
    assert!(
        !lock_file.exists(),
        "the lock must be removed at shutdown: {}",
        lock_file.display()
    );
    assert!(
        matches!(lock::read_lock(&lock_file), Ok(None)),
        "read_lock must return None after shutdown"
    );
}

/// The port no longer accepts a TCP connection.
fn assert_port_closed(port: u16) {
    let address = SocketAddr::from(([127, 0, 0, 1], port));
    let refused = std::net::TcpStream::connect_timeout(&address, Duration::from_secs(1)).is_err()
        && std::net::TcpStream::connect_timeout(&address, Duration::from_secs(1)).is_err();
    assert!(refused, "port {port} still accepts connections");
}

/// The three cases on the REAL binary, in SEQUENCE (a single test: the
/// single-instance plugin is global to the session — two simultaneous
/// test instances would transfer the focus to each other). Motivated
/// skip if headless or display without opt-in (see the module header);
/// motivated skip if a REAL desktop already lives on the session.
#[tokio::test(flavor = "multi_thread")]
async fn desktop_shutdown_is_clean_on_sigint_sigterm_and_mid_scan() {
    let has_display =
        std::env::var_os("DISPLAY").is_some() || std::env::var_os("WAYLAND_DISPLAY").is_some();
    if !has_display {
        // Named reason (SPEC-026): a limit of the platform, not of the
        // path — the binary panics at the Tauri context before any
        // signal handler, no case can run headless.
        eprintln!(
            "skip shutdown_clean (real binary): headless — GTK panics at the Tauri context \
             before any signal handler (proof SPEC-026); the path is proven \
             elsewhere (in-process test above, proofs SPEC-019/023/024, manual opt-in \
             {ALLOW_WINDOW_ENV}=1 on a machine with a display)"
        );
        return;
    }
    if std::env::var_os(ALLOW_WINDOW_ENV).as_deref() != Some(std::ffi::OsStr::new("1")) {
        // Hard SPEC-029 constraint: NEVER a window during cargo test.
        eprintln!(
            "skip shutdown_clean (real binary): a display is present and launching \
             nexus-desktop would open a window on the user's session — \
             forbidden during cargo test; manual opt-in: {ALLOW_WINDOW_ENV}=1"
        );
        return;
    }

    // --- Case 1: SIGINT — the observed defect (^C), the full path ---
    run_signal_case("SIGINT").await;
    // --- Case 2: SIGTERM — the SAME single path ---
    run_signal_case("SIGTERM").await;
    // --- Case 3: pre-written mid-scan run → `cancelled` over the boot→^C cycle ---
    run_mid_scan_case().await;
}

/// A full signal case: real boot → SSE open → signal → assertions
/// (SSE ended before exit · exit < 10 s · code 0 · lock removed ·
/// mute port).
async fn run_signal_case(signal: &str) {
    let data = tempfile::tempdir().expect("tempdir data");
    let cache = tempfile::tempdir().expect("tempdir cache");
    let (mut child, stdout_reader, stderr_reader) = spawn_desktop(data.path(), cache.path());
    let port = match wait_for_live_port(&mut child, data.path()) {
        Ok(port) => port,
        Err(reason) => {
            let _ = child.kill();
            let _ = child.wait();
            eprintln!("skip case {signal}: {reason}");
            return;
        }
    };

    let opened = Arc::new(AtomicBool::new(false));
    let sse = open_sse_and_read_to_eof(port, Arc::clone(&opened));
    let opened_at = Instant::now();
    while !opened.load(Ordering::SeqCst) {
        assert!(
            opened_at.elapsed() < Duration::from_secs(5),
            "the SSE stream never opened its headers"
        );
        std::thread::sleep(Duration::from_millis(10));
    }

    send_signal(&child, signal);
    let (status, exited_at) = wait_exit_under_cap(&mut child, Duration::from_secs(10));
    assert_eq!(
        status.code(),
        Some(0),
        "the graceful shutdown must exit 0 (got: {status:?})"
    );
    let _ = child.wait();

    // The SSE stream ends BEFORE the process exits: the desktop takes
    // the SPEC-019 SHARED signal — not an abandonment of the process.
    let sse_eof_at = sse.join().expect("SSE thread");
    assert!(
        sse_eof_at.is_some_and(|eof| eof < exited_at),
        "the SSE stream must end before the process exits"
    );

    assert_lock_gone(data.path());
    assert_port_closed(port);

    // Log: one line per phase is visible in the output (the name of the
    // signal, the released lock, the exit 0).
    let output = format!(
        "{}{}",
        stdout_reader.join().unwrap_or_default(),
        stderr_reader.join().unwrap_or_default()
    );
    assert!(
        output.contains(signal),
        "the log must name the received signal ({signal}) — output:\n{output}"
    );
    assert!(
        output.contains("data lock released") && output.contains("code=0"),
        "the log must carry the shutdown phases — output:\n{output}"
    );
}

/// Case 3: a `running` run written to the TEMPORARY database BEFORE the
/// launch comes back `cancelled` after the boot → SIGINT cycle, and the
/// database no longer contains any `running` run.
///
/// Exact scope (stated as such in the spec): THIS run is closed by the
/// boot sweep (SPEC-023 §4); a LIVE scan during shutdown is already
/// proven on the API side by
/// `http_contract.rs::shutdown_mid_scan_closes_run_as_cancelled_...`,
/// which stays green without modification — the desktop shares that
/// exact code.
async fn run_mid_scan_case() {
    let data = tempfile::tempdir().expect("tempdir data");
    let cache = tempfile::tempdir().expect("tempdir cache");
    let db_path = data.path().join("nexus.db");
    {
        let store = nexus_store::Store::open(&db_path)
            .await
            .expect("store (pre-write)");
        let (project_id, _run_id) = store
            .create_project_with_opening_run(
                &NewProject {
                    legacy_id: None,
                    name: "spec-029-mid-scan".to_string(),
                    path: data.path().join("repo").display().to_string(),
                    source_kind: SourceKind::Local,
                    github_owner: None,
                    github_repo: None,
                    github_ref: None,
                    tests_globs: Vec::new(),
                    blacklist: Vec::new(),
                    roadmap_globs: Vec::new(),
                    color: None,
                    timezone: "UTC".to_string(),
                    status: ProjectStatus::Running,
                    error: None,
                    imported_until: None,
                    keep_offline: false,
                },
                &nexus_api::scan::rfc3339_now(),
            )
            .await
            .expect("project + running run");
        let runs = store.scan_runs_for_project(project_id).await.expect("runs");
        assert_eq!(runs.len(), 1, "the pre-opened run exists");
        assert_eq!(store.count_running_scan_runs().await.expect("count"), 1);
        store.close().await;
    }

    let (mut child, _stdout, _stderr) = spawn_desktop(data.path(), cache.path());
    if let Err(reason) = wait_for_live_port(&mut child, data.path()) {
        let _ = child.kill();
        let _ = child.wait();
        eprintln!("skip mid-scan case: {reason}");
        return;
    }
    send_signal(&child, "INT");
    let (status, _exited_at) = wait_exit_under_cap(&mut child, Duration::from_secs(10));
    assert_eq!(status.code(), Some(0), "graceful exit expected");
    let _ = child.wait();

    // The run is `cancelled`, timestamped, with the boot sweep error;
    // NO `running` run left — no ghost left for the user.
    let store = nexus_store::Store::open(&db_path)
        .await
        .expect("store (re-open)");
    let deadline = Instant::now() + Duration::from_secs(10);
    let (runs, running) = loop {
        let running = store.count_running_scan_runs().await.expect("count");
        if running == 0 {
            let projects = store.list_projects().await.expect("projects");
            let project = projects
                .iter()
                .find(|project| project.name == "spec-029-mid-scan")
                .expect("project");
            let runs = store.scan_runs_for_project(project.id).await.expect("runs");
            break (runs, running);
        }
        assert!(
            Instant::now() < deadline,
            "`running` runs survived the shutdown ({running})"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    assert_eq!(running, 0, "no `running` run survives");
    let run = runs.last().expect("run");
    assert!(
        matches!(run.status(), Ok(nexus_store::models::ScanStatus::Cancelled)),
        "the pre-written run must come back `cancelled` — {run:?}"
    );
    assert!(run.finished_at.is_some(), "timestamped at closing");
    assert_eq!(run.error.as_deref(), Some("server restarted mid-scan"));
    assert_lock_gone(data.path());
}
