//! Tests of the `nexus` binary (mission SPEC-005 "Required tests"):
//!
//! - `serve` starts and answers `/api/summary?days=1` (real server on
//!   a free port, database in a temporary directory);
//! - `--bind 0.0.0.0` is refused at startup (exit ≠ 0, SPEC-005);
//! - exit codes: 0 ok, 1 runtime error, 2 usage.
//!
//! No network: `127.0.0.1` only.

use std::path::Path;
use std::process::{Command, Output};
use std::time::{Duration, Instant};

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_nexus")
}

fn run(args: &[&str]) -> Output {
    Command::new(bin())
        .args(args)
        .env("RUST_LOG", "error")
        .output()
        .expect("spawn nexus")
}

/// Variant with environment variables (SPEC-033: `NEXUS_KEYRING=memory`
/// for tests that require a WORKING keyring — the OS keyring does not
/// exist in a headless CI container).
fn run_with_env(args: &[&str], envs: &[(&str, &str)]) -> Output {
    let mut command = Command::new(bin());
    command
        .args(args)
        .env("RUST_LOG", "error")
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    for (key, value) in envs {
        command.env(key, value);
    }
    command.output().expect("spawn nexus")
}

/// A free port (ephemeral bind then release: acceptable for a test).
fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .expect("bind ephemeral")
        .local_addr()
        .expect("addr")
        .port()
}

fn http_get(port: u16, path_and_query: &str, host: Option<&str>) -> Result<u16, String> {
    use std::io::{Read, Write};
    let mut stream = std::net::TcpStream::connect(("127.0.0.1", port))
        .map_err(|error| format!("connect: {error}"))?;
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .expect("read timeout");
    let mut request = format!("GET {path_and_query} HTTP/1.1\r\n");
    request.push_str(&format!("Host: {}\r\n", host.unwrap_or("127.0.0.1")));
    request.push_str("Connection: close\r\n\r\n");
    stream
        .write_all(request.as_bytes())
        .map_err(|e| e.to_string())?;
    let mut buffer = String::new();
    stream
        .read_to_string(&mut buffer)
        .map_err(|e| e.to_string())?;
    buffer
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .ok_or_else(|| format!("no status line in {buffer:?}"))
}

#[test]
fn serve_answers_summary_days_1() {
    let data_dir = tempfile::tempdir().expect("tempdir");
    let port = free_port();
    let mut child = Command::new(bin())
        .args([
            "serve",
            "--port",
            &port.to_string(),
            "--bind",
            "127.0.0.1",
            "--data-dir",
            &data_dir.path().to_string_lossy(),
        ])
        .env("RUST_LOG", "error")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("spawn nexus serve");

    // The server must answer 200 on /api/summary?days=1 within 10 s
    // (migrations applied at startup).
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut status = None;
    while Instant::now() < deadline {
        match child.try_wait() {
            Ok(Some(code)) => panic!("nexus serve exited early with {code}"),
            Ok(None) => {}
            Err(error) => panic!("try_wait: {error}"),
        }
        match http_get(port, "/api/summary?days=1", None) {
            Ok(code) => {
                status = Some(code);
                break;
            }
            Err(_) => std::thread::sleep(Duration::from_millis(150)),
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    assert_eq!(status, Some(200), "/api/summary?days=1 must answer 200");
}

#[test]
fn serve_refuses_non_loopback_bind() {
    let data_dir = tempfile::tempdir().expect("tempdir");
    let output = run(&[
        "serve",
        "--port",
        &free_port().to_string(),
        "--bind",
        "0.0.0.0",
        "--data-dir",
        &data_dir.path().to_string_lossy(),
    ]);
    // SPEC-005: "--bind 0.0.0.0 is rejected at startup, exit != 0".
    assert_ne!(output.status.code(), Some(0));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("loopback"), "explicit message: {stderr}");
}

#[test]
fn usage_error_exits_2() {
    // Neither --project nor --all: usage error.
    let output = run(&["scan"]);
    assert_eq!(output.status.code(), Some(2), "usage → exit 2");

    // Unknown subcommand: clap → exit 2.
    let output = run(&["astray"]);
    assert_eq!(output.status.code(), Some(2));
}

#[test]
fn scan_requires_project_or_all_flag() {
    let db = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/scan-test-absent.db");
    let output = run(&["scan", "--db", &db.to_string_lossy()]);
    assert_eq!(output.status.code(), Some(2));
}

// ---------------------------------------------------------------------------
// SPEC-013 — `nexus doctor`: the 9 lines, exit 0 healthy / 1 corrupted.
// ---------------------------------------------------------------------------

/// A healthy installation: data dir + initialized database (the test
/// store applies the migrations) → the doctor prints its 9 lines and
/// exits 0.
fn healthy_data_dir() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    let db = dir.path().join("nexus.db");
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    runtime.block_on(async {
        let store = nexus_store::Store::open(&db).await.expect("store");
        store.close().await;
    });
    dir
}

#[test]
fn doctor_all_green_on_a_healthy_installation_exits_zero() {
    let dir = healthy_data_dir();
    let arg = format!("--data-dir={}", dir.path().display());
    // SPEC-033: a "healthy installation" includes a keyring that
    // answers — NEXUS_KEYRING=memory provides it everywhere (the OS
    // keyring is missing from a headless CI container, where the
    // doctor would exit 1 rightly). The tested contract stays: the 9
    // lines, exit 0.
    let output = run_with_env(&["doctor", &arg], &[("NEXUS_KEYRING", "memory")]);
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    assert_eq!(output.status.code(), Some(0), "output: {stdout}");
    // The 9 checks of the SPEC-013 table, in order.
    let expected = [
        "git: ok (",
        "data dir: ok (",
        "db: ok (",
        "schema: ok (",
        "github token: ",
        "mirrors: ",
        "projects: ok (",
        "tz: ok (",
        "version: nexus ",
    ];
    for line in expected {
        assert!(
            stdout.contains(line),
            "expected line {line:?} — output: {stdout}"
        );
    }
    // The last-scan reading is there too (no run → neutral line).
    assert!(stdout.contains("last scan:"), "budget line: {stdout}");
    assert!(!stdout.contains("FAIL"), "all green expected: {stdout}");
}

#[test]
fn doctor_flags_a_corrupted_database_with_remedy_and_exits_one() {
    let dir = tempfile::tempdir().expect("tempdir");
    // INJECTION: the database is garbage (not a SQLite file).
    std::fs::write(dir.path().join("nexus.db"), b"definitely not a database")
        .expect("write garbage db");
    let arg = format!("--data-dir={}", dir.path().display());
    let output = run(&["doctor", &arg]);
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    assert_eq!(
        output.status.code(),
        Some(1),
        "corrupted database → exit 1: {stdout}"
    );
    assert!(stdout.contains("db: FAIL"), "red db line: {stdout}");
    assert!(
        stdout.contains("remedy:"),
        "remedy under the red line: {stdout}"
    );
}

/// A logged run is read back by the doctor ("last scan" line) with its
/// duration — SPEC-004 read back by SPEC-013.
#[test]
fn doctor_reads_the_last_scan_duration_from_the_base() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db = dir.path().join("nexus.db");
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    runtime.block_on(async {
        let store = nexus_store::Store::open(&db).await.expect("store");
        let project = nexus_store::NewProject {
            legacy_id: None,
            name: "scanned".to_string(),
            path: "/nowhere/scanned".to_string(),
            source_kind: nexus_store::SourceKind::Local,
            github_owner: None,
            github_repo: None,
            github_ref: None,
            tests_globs: Vec::new(),
            blacklist: Vec::new(),
            roadmap_globs: Vec::new(),
            color: None,
            timezone: nexus_store::DEFAULT_TIMEZONE.to_string(),
            status: nexus_store::ProjectStatus::Ok,
            error: None,
            imported_until: None,
            keep_offline: false,
        };
        store
            .upsert_project(&project, "2026-01-05T12:00:00+01:00")
            .await
            .expect("project");
        let run = store
            .start_scan_run(
                1,
                nexus_store::ScanKind::Cold,
                "2026-01-05T12:01:00+01:00",
                None,
            )
            .await
            .expect("run");
        store
            .finish_scan_run(
                run,
                nexus_store::runs::FinishScanRun {
                    finished_at: "2026-01-05T12:02:00+01:00",
                    status: nexus_store::ScanStatus::Ok,
                    error: None,
                    warnings: &[],
                    duration_ms: Some(1234),
                    head_sha: None,
                    kind: None,
                },
            )
            .await
            .expect("finish");
        store.close().await;
    });
    let arg = format!("--data-dir={}", dir.path().display());
    let output = run(&["doctor", &arg]);
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    assert!(
        stdout.contains("1234 ms"),
        "the last run's duration is read back: {stdout}"
    );
    assert!(
        stdout.contains("scanned"),
        "the run's project is named: {stdout}"
    );
}

// ---------------------------------------------------------------------------
// SPEC-013 — taxonomy: `git binary missing` injected end to end.
// ---------------------------------------------------------------------------

/// The CHILD process PATH is emptied: `git` cannot be found, the scan
/// names the exact case (`git binary missing`) and the doctor offers
/// the install remedy. (`Command::new` resolves via the child process
/// PATH — the `nexus` binary itself is invoked by absolute path.)
#[test]
fn scan_with_git_absent_names_the_taxonomy_case() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db = dir.path().join("nexus.db");
    // A real repository, created BY the test (git is available here):
    // the "not a repo" guard passes, it is the git process that will
    // be missing from the scan.
    let repo_path = dir.path().join("repo");
    std::fs::create_dir_all(&repo_path).expect("mkdir");
    for args in [
        &["init", "-q", "-b", "main"][..],
        &["add", "-A"][..],
        &["commit", "-q", "-m", "init", "--allow-empty"][..],
    ] {
        let output = Command::new("git")
            .args(args)
            .current_dir(&repo_path)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_NAME", "Ada")
            .env("GIT_AUTHOR_EMAIL", "ada@example.com")
            .env("GIT_COMMITTER_NAME", "Ada")
            .env("GIT_COMMITTER_EMAIL", "ada@example.com")
            .output()
            .expect("git");
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    runtime.block_on(async {
        let store = nexus_store::Store::open(&db).await.expect("store");
        let project = nexus_store::NewProject {
            legacy_id: None,
            name: "nogit".to_string(),
            // A REAL git repository (the `.git` exists → the `not a
            // repo` guard passes): it is the git PROCESS that will be
            // missing from the child scan. The repository is created BY
            // THE TEST (git is available there).
            path: repo_path.display().to_string(),
            source_kind: nexus_store::SourceKind::Local,
            github_owner: None,
            github_repo: None,
            github_ref: None,
            tests_globs: Vec::new(),
            blacklist: Vec::new(),
            roadmap_globs: Vec::new(),
            color: None,
            timezone: nexus_store::DEFAULT_TIMEZONE.to_string(),
            status: nexus_store::ProjectStatus::Ok,
            error: None,
            imported_until: None,
            keep_offline: false,
        };
        store
            .upsert_project(&project, "2026-01-05T12:00:00+01:00")
            .await
            .expect("project");
        store.close().await;
    });

    let empty_path = dir.path().join("empty-path");
    std::fs::create_dir_all(&empty_path).expect("mkdir");
    let db_arg = db.display().to_string();
    let output = Command::new(bin())
        .args(["scan", "--project", "1", "--db", &db_arg])
        .env("RUST_LOG", "error")
        .env("PATH", &empty_path)
        .output()
        .expect("spawn nexus scan");
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    assert_eq!(
        output.status.code(),
        Some(1),
        "a scan failure → exit 1: {stdout}"
    );
    assert!(
        stdout.contains("git binary missing"),
        "EXACT taxonomy message expected: {stdout}"
    );

    // The matching doctor remedy, on the same message.
    let output = run(&["doctor", &format!("--data-dir={}", dir.path().display())]);
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    assert!(
        stdout.contains("git binary missing") && stdout.contains("install git"),
        "doctor remedy for the case: {stdout}"
    );
    assert_eq!(output.status.code(), Some(1));
}
