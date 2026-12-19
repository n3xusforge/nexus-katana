//! Proofs of the "first run" mission: `nexus serve` (and `nexus doctor`)
//! on an ABSENT data dir must start without a manual `mkdir` — directory
//! created recursively with 0700, database and lock written,
//! `/api/summary` answering — and a creation failure (unwritable parent)
//! must name THE PATH and the cause, exit 1, no panic.
//!
//! Documented default (same root as the cache, SPEC-014): without
//! `--data-dir`, the server lives in the platform root derived from
//! `HOME`/`XDG_DATA_HOME` — NOTHING appears in the current directory.
//! An explicit value stays sovereign (absolute per the Docker contract,
//! relative understood from the cwd).
//!
//! No network: everything goes through the loopback.

mod support;

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use nexus_api::lock::{self, LockKind};

fn nexus_bin() -> &'static str {
    env!("CARGO_BIN_EXE_nexus")
}

/// A free port (ephemeral bind then release: acceptable for a
/// test, same pattern as cli.rs).
fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .expect("bind ephemeral")
        .local_addr()
        .expect("addr")
        .port()
}

/// Spawns `nexus serve` in the background with the given cwd.
fn spawn_serve(data_dir: Option<&Path>, port: u16, cwd: &Path) -> Child {
    let mut command = Command::new(nexus_bin());
    support::stop::spawn_with_platform_flags(&mut command);
    command
        .arg("serve")
        .arg("--port")
        .arg(port.to_string())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .env("RUST_LOG", "error")
        .current_dir(cwd);
    if let Some(data_dir) = data_dir {
        command.arg("--data-dir").arg(data_dir);
    }
    command.spawn().expect("spawn nexus serve")
}

/// Waits (max 30s — SPEC-063 hygiene, run 50452323437: the serve
/// processes start right after http_contract's 85 tests hammered the
/// 2-vCPU runner; the spawn + store migrations outlasted the old 15s)
/// for the lock to appear and returns it — the proof that the
/// directory was indeed created by the server. On timeout the panic
/// carries the serve's OWN words (the captured stdout/stderr) and the
/// process state: a crash names itself, a live-but-lockless serve
/// names the deadline.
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

/// Kills the test server (the temporary directories clean themselves
/// up afterwards).
fn kill(mut child: Child) {
    let _ = child.kill();
    let _ = child.wait();
}

#[cfg(unix)]
fn dir_mode(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path)
        .unwrap_or_else(|error| panic!("metadata {}: {error}", path.display()))
        .permissions()
        .mode()
        & 0o777
}

/// Makes the creation of a child directory impossible and returns
/// (parent, child) — `child` is the path to pass to `--data-dir`.
/// Real chmod path (`0555`) when it blocks (normal accounts, the
/// requested proof); under root the chmod is ignored → universal
/// deterministic variant: the parent is a FILE (the creation failure is
/// the same, the message must name the path).
fn make_child_creation_impossible(root: &Path, name: &str) -> (PathBuf, PathBuf) {
    let parent = root.join(name);
    std::fs::create_dir_all(&parent).expect("mkdir");
    // Windows: this binding is consumed ONLY by the unix branch below
    // (the final return rebuilds its own path) — the cfg follows the
    // usage (SPEC-063).
    #[cfg(unix)]
    let child = parent.join("child");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o555))
            .expect("chmod 0555");
        if std::fs::create_dir(&child).is_err() {
            // chmod actually blocking (non-root account). The caller
            // MUST restore (0o755) before the tempdir purge.
            return (parent, child);
        }
        // Root: chmod ignored, the child may even have been created —
        // restore, then the "parent is a file" variant.
        std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o755))
            .expect("restore chmod");
        std::fs::remove_dir_all(&parent).expect("cleanup root case");
    }
    #[cfg(not(unix))]
    {
        std::fs::remove_dir_all(&parent).expect("cleanup");
    }
    let file_parent = root.join(format!("{name}-file"));
    std::fs::write(&file_parent, b"not a directory").expect("write occupant");
    (file_parent.clone(), file_parent.join("child"))
}

/// Restores the parent (only useful for the chmod variant; no effect
/// on the file variant).
fn restore_parent(parent: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if parent.is_dir() {
            let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o755));
        }
    }
    #[cfg(not(unix))]
    {
        let _ = parent;
    }
}

#[test]
fn serve_on_a_missing_data_dir_creates_it_and_serves() {
    // End-to-end proof: ABSENT directory (no intermediate parent)
    // → `nexus serve` starts, the directory and `nexus.db` exist, the
    // lock is written, `/api/summary` answers 200, permissions 0700.
    let root = tempfile::tempdir().expect("tempdir");
    let data_dir = root.path().join("first-run/nested");
    assert!(!data_dir.exists(), "test precondition: directory absent");
    let mut child = spawn_serve(Some(&data_dir), 0, root.path());
    let entry = wait_for_lock(&data_dir, &mut child);

    assert_eq!(entry.kind, LockKind::Serve);
    assert_eq!(entry.pid, child.id());
    assert!(
        lock::nexus_answers(entry.port),
        "the lock port must answer like nexus (GET /api/summary 200)"
    );
    assert!(data_dir.join("nexus.db").exists(), "database created");
    #[cfg(unix)]
    assert_eq!(
        dir_mode(&data_dir),
        0o700,
        "data dir created with 0700 (SPEC-014 consistency)"
    );

    // Clean shutdown (SIGTERM): the lock is removed, exit 0.
    support::stop::stop_nexus(child.id(), "TERM");
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match child.try_wait().expect("try_wait") {
            Some(status) => {
                assert_eq!(status.code(), Some(0), "clean shutdown = exit 0");
                break;
            }
            None if Instant::now() > deadline => panic!("serve did not exit in time"),
            None => std::thread::sleep(Duration::from_millis(50)),
        }
    }
    assert!(
        !lock::lock_path(&data_dir).exists(),
        "clean shutdown: lock removed"
    );
}

#[test]
fn serve_with_an_explicit_relative_data_dir_stays_relative() {
    // Sovereignty of the explicit option: `--data-dir ./x` lives in the
    // current directory — never in the platform root.
    let cwd = tempfile::tempdir().expect("tempdir");
    let data_dir = cwd.path().join("explicit-relative");
    let mut child = spawn_serve(Some(Path::new("./explicit-relative")), 0, cwd.path());
    let entry = wait_for_lock(&data_dir, &mut child);
    assert!(
        lock::nexus_answers(entry.port),
        "the explicit server answers like nexus"
    );
    assert!(data_dir.join("nexus.db").exists());
    kill(child);
}

#[cfg(target_os = "linux")]
#[test]
fn serve_without_data_dir_uses_the_platform_root_and_leaves_the_cwd_untouched() {
    // The documented default: without `--data-dir`, the server lives in
    // the platform root (temporary HOME/XDG_DATA_HOME) and the current
    // directory stays EMPTY — no `nexus-data/` nor `nexus.db` in the cwd.
    let home = tempfile::tempdir().expect("tempdir home");
    let cwd = tempfile::tempdir().expect("tempdir cwd");
    let xdg = home.path().join(".local/share");
    let expected_root = xdg.join("nexus-katana");
    let port = free_port();
    let mut command = Command::new(nexus_bin());
    support::stop::spawn_with_platform_flags(&mut command);
    let mut child = command
        .arg("serve")
        .arg("--port")
        .arg(port.to_string())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .env("RUST_LOG", "error")
        .env("HOME", home.path())
        .env("XDG_DATA_HOME", &xdg)
        .current_dir(cwd.path())
        .spawn()
        .expect("spawn nexus serve (default data dir)");

    // The server answers like nexus on the chosen port (200 + totals).
    let deadline = Instant::now() + Duration::from_secs(15);
    let answered = loop {
        if lock::nexus_answers(port) {
            break true;
        }
        if Instant::now() > deadline {
            break false;
        }
        match child.try_wait().expect("try_wait") {
            Some(code) => panic!("nexus serve exited early with {code}"),
            None => std::thread::sleep(Duration::from_millis(100)),
        }
    };
    assert!(answered, "the default server must answer on :{port}");
    // SPEC-063: the ANSWERS marker precedes the lock write — the server
    // task accepts while run_serve writes the lock, concurrently. A
    // SIGKILL on the answers marker alone could land before the lock
    // (CI-observed on the slower MSRV toolchain: db present, lock
    // missing). The lock IS the asserted artifact: wait for it, then
    // stop the process.
    let lock_deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if expected_root.join("nexus.lock").exists() {
            break;
        }
        if Instant::now() > lock_deadline {
            panic!("nexus.lock never appeared in the platform root");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    kill(child);

    // The platform root carries database + lock, with 0700.
    assert!(
        expected_root.join("nexus.db").exists(),
        "database in the platform root {}",
        expected_root.display()
    );
    assert!(
        expected_root.join("nexus.lock").exists(),
        "lock in the platform root"
    );
    #[cfg(unix)]
    assert_eq!(
        dir_mode(&expected_root),
        0o700,
        "platform root created with 0700"
    );

    // NOTHING in the current directory.
    let leftovers: Vec<String> = std::fs::read_dir(cwd.path())
        .expect("read cwd")
        .filter_map(Result::ok)
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    assert!(
        leftovers.is_empty(),
        "the cwd must stay untouched, found: {leftovers:?}"
    );
}

#[test]
fn serve_on_an_unwritable_parent_fails_naming_the_path_and_exits_1() {
    // Negative test: unwritable parent (real chmod 0555, file variant
    // under root) → exit 1, message naming THE PATH and the cause,
    // no panic.
    let root = tempfile::tempdir().expect("tempdir");
    let (parent, data_dir) = make_child_creation_impossible(root.path(), "blocked");
    let output = Command::new(nexus_bin())
        .args([
            "serve",
            "--port",
            &free_port().to_string(),
            "--data-dir",
            &data_dir.to_string_lossy(),
        ])
        .env("RUST_LOG", "error")
        .output()
        .expect("spawn nexus serve");
    restore_parent(&parent);

    assert_eq!(output.status.code(), Some(1), "fatal failure = exit 1");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("cannot create data directory"),
        "the named intent: {stderr}"
    );
    assert!(
        stderr.contains(data_dir.parent().expect("parent").to_str().expect("utf8")),
        "THE PATH named: {stderr}"
    );
    assert!(
        !stderr.contains("unable to open database file"),
        "never the bare sqlite message: {stderr}"
    );
    assert!(!stderr.contains("panicked"), "no panic: {stderr}");
    assert!(
        !data_dir.exists() && !lock::lock_path(&data_dir).exists(),
        "nothing written when creation fails"
    );
}

#[test]
fn doctor_creates_a_missing_data_dir_and_reports_it_ok() {
    // Mission choice: the doctor CREATES the directory (same rules as
    // serve) instead of pointing back to mkdir — proof: green `data dir`
    // line carrying the path, 0700 directory, fresh database written by
    // the db/schema checks that follow.
    let root = tempfile::tempdir().expect("tempdir");
    let data_dir = root.path().join("doctor-first-run");
    assert!(!data_dir.exists(), "test precondition: directory absent");
    let output = Command::new(nexus_bin())
        .arg("doctor")
        .arg(format!("--data-dir={}", data_dir.display()))
        .env("RUST_LOG", "error")
        .output()
        .expect("spawn nexus doctor");
    let stdout = String::from_utf8_lossy(&output.stdout);

    assert!(
        stdout.contains("data dir: ok (") && stdout.contains(data_dir.to_str().expect("utf8")),
        "green data dir line carrying the path: {stdout}"
    );
    assert!(data_dir.is_dir(), "directory created by doctor");
    assert!(
        data_dir.join("nexus.db").exists(),
        "fresh database opened/migrated by the db checks"
    );
    #[cfg(unix)]
    assert_eq!(dir_mode(&data_dir), 0o700, "doctor directory with 0700");
    assert!(
        !String::from_utf8_lossy(&output.stderr).contains("panicked"),
        "no panic"
    );
}

#[test]
fn doctor_on_an_unwritable_parent_names_the_path_and_exits_1() {
    // Only an IMPOSSIBLE creation stays red — naming the path and the
    // cause, exit 1, no panic.
    let root = tempfile::tempdir().expect("tempdir");
    let (parent, data_dir) = make_child_creation_impossible(root.path(), "blocked-doctor");
    let output = Command::new(nexus_bin())
        .arg("doctor")
        .arg(format!("--data-dir={}", data_dir.display()))
        .env("RUST_LOG", "error")
        .output()
        .expect("spawn nexus doctor");
    restore_parent(&parent);

    assert_eq!(output.status.code(), Some(1), "doctor failure = exit 1");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("FAIL — cannot create"), "{stdout}");
    assert!(
        stdout.contains(data_dir.parent().expect("parent").to_str().expect("utf8")),
        "THE PATH named: {stdout}"
    );
    assert!(
        stdout.contains("remedy"),
        "every red line carries its remedy: {stdout}"
    );
    assert!(
        !String::from_utf8_lossy(&output.stderr).contains("panicked"),
        "no panic"
    );
}
