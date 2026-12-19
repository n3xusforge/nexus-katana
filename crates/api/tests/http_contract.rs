//! HTTP contract on a **real server** (ephemeral port, temporary SQLite
//! database, disposable git repos — SPEC-005 mission "Required tests"):
//!
//! - **exact** shape of the responses compared to versioned goldens
//!   (`tests/parity/golden/basic.30.json`: same keys, same types);
//! - `days=Infinity` (full history, legacy labels);
//! - pagination, 400/404, error envelope;
//! - `Host` guard (anti DNS-rebinding) and `Content-Type` guard;
//! - `POST /api/projects` which **scans synchronously** and refuses a
//!   non-git path with a 422 `invalid_project` (SPEC-007: "not a git
//!   repository", an empty repo staying accepted — `empty-repo` fixture);
//! - 409 `scan_in_progress`, SSE `/api/events`, activity CSV (SPEC-052:
//!   one line per project, trailing newline, empty query only).
//!
//! No external network: everything goes through `127.0.0.1` on an
//! ephemeral port.

use std::path::Path;
use std::time::Duration;

// SPEC-063 (wave 19): the SHIM-SLOWED fixture of the disconnect test
// needs the server as a SUBPROCESS (the github_sources pattern) — the
// shim env block goes on the server process (Command::env), never on
// the test process (set_var is unsafe, forbidden by the workspace).
mod support;
use support::nexus_bin::nexus_bin;
use support::serve_log::dump_serve_log;
use support::shim_fixture::GitShim;

use nexus_api::server::{AppState, UiSource, create_router};
use nexus_core::TokenStore;
use nexus_store::Store;

// ---------------------------------------------------------------------------
// Helper: raw mini HTTP/1.1 client (no network dependency)
// ---------------------------------------------------------------------------

/// An HTTP/1.1 request to `127.0.0.1:port`, response read until close
/// (returns `(status, body)`).
async fn http_request(
    port: u16,
    method: &str,
    path_and_query: &str,
    host: Option<&str>,
    content_type: Option<&str>,
    body: Option<&str>,
) -> (u16, String) {
    let stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .expect("server listening");
    let mut request = format!("{method} {path_and_query} HTTP/1.1\r\n");
    request.push_str(&format!("Host: {}\r\n", host.unwrap_or("127.0.0.1")));
    request.push_str("Connection: close\r\n");
    if let Some(content_type) = content_type {
        request.push_str(&format!("Content-Type: {content_type}\r\n"));
    }
    if let Some(body) = body {
        request.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    request.push_str("\r\n");
    if let Some(body) = body {
        request.push_str(body);
    }
    let mut writer = stream;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    writer.write_all(request.as_bytes()).await.expect("write");
    // The responses here are FINITE (Connection: close — no SSE goes
    // through this helper, the events reader has its own raw stream):
    // read_to_end completes as soon as the server answers. The deadline
    // only caps a SLOW server — the MSRV runner runs 73 tests in
    // parallel and a creation POST waits for its spawn_blocking git
    // validation — and must be GENEROUS: at 3 seconds a slow-but-alive
    // server surfaced as status 0 (the wave-11 flake, SPEC-063).
    let mut buffer = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(120), writer.read_to_end(&mut buffer)).await;
    let text = String::from_utf8_lossy(&buffer).to_string();
    let status: u16 = text
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse().ok())
        .unwrap_or(0);
    let body = text
        .split_once("\r\n\r\n")
        .map(|(_, body)| body.to_string())
        .unwrap_or_default();
    (status, body)
}

async fn get(port: u16, path_and_query: &str) -> (u16, String) {
    http_request(port, "GET", path_and_query, None, None, None).await
}

async fn post_json(port: u16, path: &str, body: &str) -> (u16, String) {
    http_request(
        port,
        "POST",
        path,
        None,
        Some("application/json"),
        Some(body),
    )
    .await
}

/// PUT with a JSON body (settings write, SPEC-005).
async fn put_json(port: u16, path: &str, body: &str) -> (u16, String) {
    http_request(
        port,
        "PUT",
        path,
        None,
        Some("application/json"),
        Some(body),
    )
    .await
}

// ---------------------------------------------------------------------------
// Helper: ephemeral server + disposable git repos
// ---------------------------------------------------------------------------

/// Opens a temporary database and a real axum server on `127.0.0.1:0`.
/// Returns (port, database path).
async fn spawn_server() -> (u16, std::path::PathBuf) {
    spawn_server_with_ui(UiSource::Absent).await
}

/// The same with an injected UI source (SPEC-016: Disk for the disk
/// service proofs, Absent for the message — never deduced from the
/// machine's disk nor from the table's compilation state).
async fn spawn_server_with_ui(ui: UiSource) -> (u16, std::path::PathBuf) {
    let dir = tempfile::tempdir().expect("tempdir");
    let db_path = dir.path().join("nexus.db");
    let store = Store::open(&db_path).await.expect("store");
    let state = AppState::new(store, ui);
    let app = create_router(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let port = listener.local_addr().expect("addr").port();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
        // `dir` lives until here: the server holds the temporary database.
        drop(dir);
    });
    (port, db_path)
}

/// A fixture commit: (message, relative day, time, files).
type CommitSpec<'a> = (&'a str, i64, &'a str, Vec<(&'a str, &'a str)>);

/// A disposable git repo with dated commits (author AND committer),
/// modeled on the SPEC-002 `basic` fixture.
struct FixtureRepo {
    #[allow(dead_code)]
    dir: tempfile::TempDir,
    path: std::path::PathBuf,
}

fn create_repo(name: &str, commits: &[CommitSpec]) -> FixtureRepo {
    create_repo_for("Ada Lovelace", "ada@example.com", name, commits)
}

/// Like [`create_repo`], but with a different git author — needed
/// by the `author` filter tests (case-insensitive substring).
fn create_repo_for(author: &str, email: &str, name: &str, commits: &[CommitSpec]) -> FixtureRepo {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join(name);
    std::fs::create_dir_all(&path).expect("mkdir");
    git(&path, &["init", "-b", "main"]);
    git(&path, &["config", "user.name", author]);
    git(&path, &["config", "user.email", email]);
    for (message, day_offset, time, files) in commits {
        for (file_path, content) in files {
            let full = path.join(file_path);
            if let Some(parent) = full.parent() {
                std::fs::create_dir_all(parent).expect("mkdir -p");
            }
            std::fs::write(full, content).expect("write file");
        }
        git(&path, &["add", "-A"]);
        // Pinned dates (day relative to today, Europe/Paris).
        let today = chrono::Utc::now()
            .with_timezone(&chrono_tz::Europe::Paris)
            .date_naive();
        let day = today + chrono::Duration::days(*day_offset);
        let iso = format!("{day}T{time}:00+01:00");
        let output = std::process::Command::new("git")
            .arg("-c")
            .arg("commit.gpgsign=false")
            .arg("commit")
            .arg("-m")
            .arg(message)
            // Pinned identity (SPEC-036): the machine environment
            // exports GIT_AUTHOR_*/GIT_COMMITTER_* (anti-placeholder layer),
            // which would otherwise override the repo-local config laid
            // down above and change the fixture commits' author.
            .env("GIT_AUTHOR_NAME", author)
            .env("GIT_AUTHOR_EMAIL", email)
            .env("GIT_COMMITTER_NAME", author)
            .env("GIT_COMMITTER_EMAIL", email)
            .env("GIT_AUTHOR_DATE", &iso)
            .env("GIT_COMMITTER_DATE", &iso)
            .current_dir(&path)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .expect("git commit");
        assert!(
            output.status.success(),
            "git commit failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    FixtureRepo { dir, path }
}

fn git(path: &Path, args: &[&str]) {
    let output = std::process::Command::new("git")
        .args(args)
        .current_dir(path)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "Ada Lovelace")
        .env("GIT_AUTHOR_EMAIL", "ada@example.com")
        .env("GIT_COMMITTER_NAME", "Ada Lovelace")
        .env("GIT_COMMITTER_EMAIL", "ada@example.com")
        .output()
        .expect("git");
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// Like [`git`], returning the trimmed stdout (blob shas, paths).
fn git_stdout(path: &Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git")
        .args(args)
        .current_dir(path)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "Ada Lovelace")
        .env("GIT_AUTHOR_EMAIL", "ada@example.com")
        .env("GIT_COMMITTER_NAME", "Ada Lovelace")
        .env("GIT_COMMITTER_EMAIL", "ada@example.com")
        .output()
        .expect("git");
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

/// Seeds a symlink ENTRY (index mode 120000) without an OS symlink
/// (SPEC-065): the blob content is the target path. Portable to Windows.
fn seed_index_symlink(path: &Path, rel: &str, target: &str) {
    let source = path.join(".git").join("spec065-link-target");
    std::fs::write(&source, target).expect("blob source");
    let blob = git_stdout(path, &["hash-object", "-w", ".git/spec065-link-target"]);
    std::fs::remove_file(&source).expect("remove the blob source");
    git(
        path,
        &[
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("120000,{blob},{rel}"),
        ],
    );
}

/// A "now" commit (real author/committer dates): to add work to a repo
/// AFTER a project's creation.
fn commit_now(path: &Path, message: &str) {
    let output = std::process::Command::new("git")
        .args(["-c", "commit.gpgsign=false", "commit", "-m", message])
        .current_dir(path)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "Ada Lovelace")
        .env("GIT_AUTHOR_EMAIL", "ada@example.com")
        .env("GIT_COMMITTER_NAME", "Ada Lovelace")
        .env("GIT_COMMITTER_EMAIL", "ada@example.com")
        .output()
        .expect("git commit");
    assert!(
        output.status.success(),
        "git commit failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn parse_json(body: &str) -> serde_json::Value {
    serde_json::from_str(body).expect("valid JSON body")
}

/// SPEC-023: creation / rescan answer BEFORE the scan (201/202,
/// detached job). The CONTENT tests read the job's result — active
/// wait until `running` is exited (`ok`/`error`) — and, SPEC-024
/// (the flip is written BY THE JOB, a few ms after the 202), until
/// no run is still in flight: a settled status no longer proves
/// that the EXPECTED scan ran.
async fn wait_project_settled(port: u16, id: &str) {
    // SPEC-063 (wave 19): the deadline is GENEROUS (60s) — the
    // disconnect test's server is SHIM-SLOWED (the clone sleeps 10s
    // before running): the creation job's settled state arrives past
    // the old 20s. The settled check itself is UNCHANGED.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        let (_, raw) = get(port, &format!("/api/projects/{id}")).await;
        let status = parse_json(&raw)["data"]["status"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        let (_, raw) = get(port, "/api/storage").await;
        let active = parse_json(&raw)["data"]["activeScans"]
            .as_i64()
            .unwrap_or(1);
        if (status == "ok" || status == "error") && active == 0 {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the scan of project {id} never finished: {raw}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// The global wait: NO project is still `running` (jobs of a global scan
/// finished) AND no run is still `running` in the database
/// (truthful `activeScans`), then a grace delay — the run close
/// precedes the scan lock release by a few micro-cycles.
/// SPEC-033: a single settled observation doesn't prove the end of a
/// WAVE — between two job starts (permits taken back from the queue),
/// the "no running + activeScans 0" window also exists under load.
/// The settled state must hold on a second observation, 300 ms later.
async fn wait_all_settled(port: u16) {
    // SPEC-063 (wave 18): the deadline is GENEROUS (120s) — the wave-15
    // 20s assumed a settled scan in seconds; the windows runner's first
    // rounds (the git steps under a 2-vCPU budget shared with 73
    // parallel tests) can outlast it. The settled check itself is
    // UNCHANGED (no project running + truthful activeScans 0, grace,
    // re-check).
    // Run 50431725026 (windows): the pool test's wave was still
    // legitimately in flight at 120s (a heavy repo's scan crawling
    // while a sibling wave test shared the two cores) — the deadline
    // is 240s, and the failure carries BOTH views (the projects list
    // AND storage): the old message printed storage under a
    // `projects=` label (shadowed binding), which read like
    // "nothing running" while the very probe pair sat inside a job's
    // close window (projects fetched before the close, storage after).
    let deadline = tokio::time::Instant::now() + Duration::from_secs(240);
    let mut settled_at: Option<tokio::time::Instant> = None;
    loop {
        let (_, projects_raw) = get(port, "/api/projects").await;
        let any_running = parse_json(&projects_raw)["data"]
            .as_array()
            .unwrap_or(&Vec::new())
            .iter()
            .any(|project| project["status"] == "running");
        let (_, storage_raw) = get(port, "/api/storage").await;
        let active = parse_json(&storage_raw)["data"]["activeScans"]
            .as_i64()
            .unwrap_or(-1);
        if !any_running && active == 0 {
            match settled_at {
                Some(t) if t.elapsed() >= Duration::from_millis(300) => {
                    // Grace: the scan lock is released just after the
                    // run close — the re-check covers it.
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    let (_, raw) = get(port, "/api/projects").await;
                    let still = !parse_json(&raw)["data"]
                        .as_array()
                        .unwrap_or(&Vec::new())
                        .iter()
                        .any(|project| project["status"] == "running");
                    let (_, raw) = get(port, "/api/storage").await;
                    let active = parse_json(&raw)["data"]["activeScans"]
                        .as_i64()
                        .unwrap_or(-1);
                    if still && active == 0 {
                        return;
                    }
                    settled_at = None;
                }
                Some(_) => {}
                None => settled_at = Some(tokio::time::Instant::now()),
            }
        } else {
            settled_at = None;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "some scans never finished: projects={projects_raw} — storage={storage_raw}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Triggers a project's scan while tolerating the END-OF-RACE 409s:
/// the previous job writes its `ok` a few micro-cycles BEFORE releasing
/// the lock — an immediate 409 after a settle is a job tail, not a
/// concurrent scan (the retry is bounded). Returns the acceptance response.
async fn scan_accepted(port: u16, id: &str) -> serde_json::Value {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let (status, raw) = post_json(port, &format!("/api/projects/{id}/scan"), "").await;
        if status == 202 {
            let accepted = parse_json(&raw);
            assert_eq!(accepted["ok"], true, "{raw}");
            return accepted;
        }
        assert_eq!(status, 409, "scan refused without concurrency: {raw}");
        assert!(
            tokio::time::Instant::now() < deadline,
            "lock never released after the settle: {raw}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// `POST /api/scan` with the expected count: a project whose previous
/// job was still finishing is SKIPPED (contract) — we wait then
/// re-trigger (idempotent: skipped projects haven't scanned).
async fn scan_all_triggered(port: u16, expected: u64) -> (u16, String) {
    // SPEC-063 (wave 18): the retry deadline is GENEROUS (60s) — under
    // the windows runner's load a job (or the tail of its mirror work)
    // can hold its scan lock long past the settled DB state; the global
    // scan SKIPS the locked projects (contract) and the retry re-fires
    // until every expected project is free. The failure carries the
    // state.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        let (status, raw) = post_json(port, "/api/scan", "").await;
        assert_eq!(status, 202, "{raw}");
        let got = parse_json(&raw)["data"]["triggered"].as_u64().unwrap_or(0);
        if got == expected {
            return (status, raw);
        }
        if tokio::time::Instant::now() >= deadline {
            // SPEC-063: the failure CARRIES THE STATE — the projects'
            // statuses and the activeScans: a `triggered 0` means the
            // creation jobs still hold their scan locks (their tasks
            // alive past the settled DB) — the next run names it.
            let (_, projects) = get(port, "/api/projects").await;
            let (_, storage) = get(port, "/api/storage").await;
            panic!(
                "triggered {got} != expected {expected}: {raw} — projects: {projects} — storage: {storage}"
            );
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[allow(unused_imports)]
use serde_json::json;

// ---------------------------------------------------------------------------
// SHAPE comparison against a versioned golden (keys + types)
// ---------------------------------------------------------------------------

/// Recursively compares a response's **keys and types** to the golden:
/// - object: same keys (no more, no less), same shapes per key;
/// - array: same lengths not required (the golden's dates differ from
///   the test day), element shapes compared;
/// - leaf: same JSON type (`string`/`number`/`bool`/`null`).
fn assert_same_shape(golden: &serde_json::Value, actual: &serde_json::Value, path: &str) {
    match (golden, actual) {
        (serde_json::Value::Object(g), serde_json::Value::Object(a)) => {
            let mut g_keys: Vec<_> = g.keys().collect();
            let mut a_keys: Vec<_> = a.keys().collect();
            g_keys.sort();
            a_keys.sort();
            assert_eq!(g_keys, a_keys, "{path}: keys must be exactly the golden's");
            for key in g_keys {
                assert_same_shape(&g[key], &a[key], &format!("{path}.{key}"));
            }
        }
        (serde_json::Value::Array(g), serde_json::Value::Array(a)) => {
            if let (Some(first_g), Some(first_a)) = (g.first(), a.first()) {
                assert_same_shape(first_g, first_a, &format!("{path}[0]"));
            }
            if g.len() > 1
                && let (Some(last_g), Some(last_a)) = (g.last(), a.last())
            {
                assert_same_shape(last_g, last_a, &format!("{path}[last]"));
            }
        }
        (g, a) => {
            let kind = |value: &serde_json::Value| match value {
                serde_json::Value::Null => "null",
                serde_json::Value::Bool(_) => "bool",
                serde_json::Value::Number(n) => {
                    if n.is_i64() || n.is_u64() {
                        "int"
                    } else {
                        "float"
                    }
                }
                serde_json::Value::String(_) => "string",
                serde_json::Value::Array(_) => "array",
                serde_json::Value::Object(_) => "object",
            };
            // The goldens are NORMALIZED (SPEC-002 harness): a snapshot
            // date `YYYY-MM-DD` there is already an integer "days before
            // the base". The harness would do the same conversion on the
            // nexus response → `YYYY-MM-DD` string on the API side =
            // number on the golden side.
            let normalized_date = |value: &serde_json::Value| {
                value.as_str().is_some_and(|s| {
                    s.len() == 10
                        && s.as_bytes()[4] == b'-'
                        && s.as_bytes()[7] == b'-'
                        && s.chars().all(|c| c.is_ascii_digit() || c == '-')
                })
            };
            let compatible = match (kind(g), kind(a)) {
                ("int", "string") => normalized_date(a),
                (a_kind, b_kind) => a_kind == b_kind,
            };
            assert!(compatible, "{path}: golden type = {g}, nexus type = {a}");
        }
    }
}

// ---------------------------------------------------------------------------
// The tests
// ---------------------------------------------------------------------------

#[tokio::test]
async fn post_answers_before_the_scan_and_summary_matches_golden_shape() {
    let (port, _db) = spawn_server().await;
    // A repo modeled on the `basic` fixture (3 commits at -3/-2/-1).
    let _repo = create_repo(
        "basic",
        &[
            (
                "init app",
                -3,
                "10:00",
                vec![(
                    "src/app.ts",
                    "export const app = 1;\nexport const beta = 2;\nexport const gamma = 3;\n",
                )],
            ),
            (
                "add util",
                -2,
                "11:00",
                vec![
                    ("src/util.ts", "export function u() {\n  return 1;\n}\n"),
                    (
                        "src/app.ts",
                        "export const app = 1;\nexport const beta = 2;\nexport const gamma = 3;\nexport const delta = 4;\n",
                    ),
                ],
            ),
            (
                "fix beta",
                -1,
                "14:00",
                vec![(
                    "src/app.ts",
                    "export const app = 1;\nexport const beta = 20;\nexport const gamma = 3;\nexport const delta = 4;\n",
                )],
            ),
        ],
    );
    let repo_path = _repo.path.to_string_lossy().to_string();

    // SSE reader connected BEFORE creation (SPEC-023: SSE is the
    // only progress channel). A shared flag is set as soon as a
    // `scan.done` is parsed — readable DURING collection.
    let (ready, seen_done, _events) =
        collect_events_shared(port, |name, _| name == "scan.done").await;
    ready.await.expect("SSE ready");

    // POST /api/projects: shape validation then IMMEDIATE 201
    // (SPEC-023) — {ok, data:{id}} envelope unchanged.
    let body = format!(
        r#"{{"path":{repo_path:?}, "name":"basic", "blacklist":[], "tests":[], "roadmapPath":null}}"#
    );
    let (status, raw) = post_json(port, "/api/projects", &body).await;
    assert_eq!(status, 201, "POST /api/projects → {raw}");
    let created = parse_json(&raw);
    assert_eq!(created["ok"], true);
    assert!(created["data"]["id"].is_string(), "id = string: {raw}");
    let id = created["data"]["id"]
        .as_str()
        .expect("id string")
        .to_string();

    // SPEC-023: the response goes out BEFORE the scan — `scan.done`
    // (which requires the full scan, well after the INSERT) cannot have
    // been seen when the response arrives.
    assert!(
        !seen_done.load(std::sync::atomic::Ordering::Relaxed),
        "scan.done already emitted before the 201 response — the scan no longer lives in the request"
    );
    // The project EXISTS from the response on (creation doesn't wait for
    // the scan); at that instant the run is `running` or just finished —
    // never absent.
    let (_, raw) = get(port, &format!("/api/projects/{id}")).await;
    let visible = parse_json(&raw);
    assert_eq!(visible["ok"], true, "project visible immediately: {raw}");
    assert_eq!(visible["data"]["name"], "basic");
    assert!(
        visible["data"]["status"] == "running" || visible["data"]["status"] == "ok",
        "status at the response: {}",
        visible["data"]["status"]
    );

    // The scan finishes through the SSE (the only channel) — the test
    // waits for the run close before reading the numbers.
    wait_project_settled(port, &id).await;

    // /api/summary: the scan's numbers are there (end of the detached
    // job) — same content as in the synchronous era, SPEC-002 parity
    // intact.
    let (status, raw) = get(port, "/api/summary?days=30").await;
    assert_eq!(status, 200);
    let summary = parse_json(&raw);
    assert_eq!(summary["ok"], true);
    assert_eq!(summary["data"]["days"], 30);
    assert_eq!(summary["data"]["projects"][0]["id"], id.as_str());
    assert_eq!(summary["data"]["projects"][0]["available"], true);
    assert_eq!(summary["data"]["projects"][0]["commits"], 3);
    assert_eq!(summary["data"]["projects"][0]["totalLines"], 7);
    assert_eq!(summary["data"]["totals"]["added"], 8);
    assert_eq!(summary["data"]["totals"]["deleted"], 1);
    assert_eq!(summary["data"]["totals"]["commits"], 3);

    // EXACT shape vs versioned golden (keys + types, endpoint by endpoint).
    let golden_path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/parity/golden/basic.30.json");
    let golden_text = std::fs::read_to_string(&golden_path).expect("golden basic.30.json");
    let golden: serde_json::Value = serde_json::from_str(&golden_text).expect("golden JSON");
    let golden_responses = &golden["responses"];

    let (status, raw) = get(port, "/api/dashboard/activity?days=30").await;
    assert_eq!(status, 200);
    assert_same_shape(&golden_responses["activity"], &parse_json(&raw), "activity");

    let (status, raw) = get(port, &format!("/api/projects/{id}/loc?days=30")).await;
    assert_eq!(status, 200);
    let loc = parse_json(&raw);
    assert_same_shape(&golden_responses["loc:basic"], &loc, "loc:basic");
    // Number semantics (basic.30 golden): 4 snapshot days,
    // backfill reconstruction 0 → 3 → 7, real stock today.
    let history = loc["data"]["history"].as_array().expect("history");
    let stocks: Vec<i64> = history
        .iter()
        .map(|point| point["total_lines"].as_i64().expect("int"))
        .collect();
    assert_eq!(stocks, [0, 3, 7, 7], "legacy backfill reproduced");
    assert_eq!(history[2]["code_lines"], 7);
    assert_eq!(history[2]["test_lines"], 0);
    let days: Vec<&str> = history
        .iter()
        .map(|point| point["date"].as_str().expect("date str"))
        .collect();
    assert!(days.windows(2).all(|pair| pair[0] < pair[1]), "history ASC");

    let (status, raw) = get(
        port,
        &format!("/api/projects/{id}/commits?days=30&limit=200"),
    )
    .await;
    assert_eq!(status, 200);
    let commits = parse_json(&raw);
    assert_same_shape(
        &golden_responses["commits:basic"],
        &commits,
        "commits:basic",
    );
    // hash on 7 characters (display parity), date = verbatim author date.
    for line in commits["data"]["commits"]
        .as_array()
        .expect("commits")
        .iter()
    {
        let hash = line["hash"].as_str().expect("hash str");
        assert_eq!(hash.chars().count(), 7, "short hash: {hash}");
        let date = line["date"].as_str().expect("date str");
        assert!(
            date.contains('T') && date.contains('+'),
            "ISO with offset: {date}"
        );
    }
    assert_eq!(commits["data"]["pagination"]["limit"], 200);
    assert_eq!(commits["data"]["pagination"]["total"], 3);
    assert_eq!(commits["data"]["pagination"]["pages"], 1);
    assert_eq!(commits["data"]["authors"], json!(["Ada Lovelace"]));
    let counts: Vec<i64> = commits["data"]["daily_counts"]
        .as_array()
        .expect("daily_counts")
        .iter()
        .map(|entry| entry["count"].as_i64().expect("count"))
        .collect();
    assert_eq!(
        counts,
        [0, 1, 1, 1],
        "daily_counts from the most recent day to the oldest"
    );

    let (status, raw) = get(port, "/api/commits?days=30&limit=200").await;
    assert_eq!(status, 200);
    let global = parse_json(&raw);
    assert_same_shape(&golden_responses["globalCommits"], &global, "globalCommits");
    assert_eq!(global["data"]["commits"][0]["project_id"], id.as_str());
    assert_eq!(global["data"]["commits"][0]["project_name"], "basic");

    // Activity CSV (SPEC-052): ONE export only, one line per project —
    // EXACT header, known fluxes of the `basic` fixture (3 commits at
    // -3/-2/-1: 1 day outside the 3d window, none today; +3, +4,
    // +1/-1), current state of the day (HEAD = 7 code lines, 0 tests:
    // 7/(7+0) = 100%), FINAL newline present, query WITHOUT parameter.
    let (status, raw) = get(port, "/api/export/csv").await;
    assert_eq!(status, 200);
    let header = nexus_api::handlers::CSV_PROJECTS_HEADER;
    assert!(
        raw.starts_with(header),
        "the EXACT nineteen-column header: {raw}"
    );
    assert!(raw.ends_with('\n'), "trailing newline present (SPEC-046)");
    let lines: Vec<&str> = raw.trim_end_matches('\n').split('\n').collect();
    assert_eq!(lines.len(), 2, "header + ONE line per project: {raw}");
    let expected = "basic,0,2,3,3,3,0,5,8,8,8,0,1,1,1,1,7,0,100%";
    assert_eq!(
        lines[1], expected,
        "one line per project, flux per window: {raw}"
    );
}

#[tokio::test]
async fn days_infinity_returns_full_history_with_legacy_labels() {
    let (port, _db) = spawn_server().await;
    // Old commits (outside 30 days): the full history must come out.
    let _repo = create_repo(
        "ancient",
        &[
            (
                "old commit",
                -60,
                "09:00",
                vec![("src/a.ts", "line one\nline two\nline three\n")],
            ),
            ("new commit", 0, "12:00", vec![("src/b.ts", "quatre\n")]),
        ],
    );
    let repo_path = _repo.path.to_string_lossy().to_string();
    let body = format!(r#"{{"path":{repo_path:?}, "name":"ancient"}}"#);
    let (_, raw) = post_json(port, "/api/projects", &body).await;
    let id = parse_json(&raw)["data"]["id"]
        .as_str()
        .expect("id")
        .to_string();
    wait_project_settled(port, &id).await;

    // summary/activity: days = null (serialized Infinity) and TRUE all
    // (accepted gap 2 not reproduced): both commits are counted.
    let summary = parse_json(&get(port, "/api/summary?days=Infinity").await.1);
    assert_eq!(summary["data"]["days"], serde_json::Value::Null);
    assert_eq!(summary["data"]["totals"]["commits"], 2);
    let activity = parse_json(&get(port, "/api/dashboard/activity?days=Infinity").await.1);
    assert_eq!(activity["data"]["days"], serde_json::Value::Null);
    assert_eq!(
        activity["data"]["daily"].as_array().expect("daily").len(),
        2
    );

    // loc: legacy label 30 but DATA = full history (the 2
    // snapshot days, including the -60 day).
    let loc = parse_json(
        &get(port, &format!("/api/projects/{id}/loc?days=Infinity"))
            .await
            .1,
    );
    assert_eq!(loc["data"]["days"], 30, "legacy label (gap 2)");
    assert_eq!(
        loc["data"]["history"].as_array().expect("history").len(),
        2,
        "full history, not a fall back to 30 days"
    );

    // commits: same (label 30, total = 2).
    let commits = parse_json(
        &get(
            port,
            &format!("/api/projects/{id}/commits?days=Infinity&limit=200"),
        )
        .await
        .1,
    );
    assert_eq!(commits["data"]["days"], 30);
    assert_eq!(commits["data"]["pagination"]["total"], 2);
}

#[tokio::test]
async fn pagination_slices_and_counts() {
    let (port, _db) = spawn_server().await;
    let _repo = create_repo(
        "paged",
        &[
            ("c1", -3, "10:00", vec![("f.ts", "a\n")]),
            ("c2", -2, "10:00", vec![("f.ts", "a\nb\n")]),
            ("c3", -1, "10:00", vec![("f.ts", "a\nb\nc\n")]),
            ("c4", -1, "11:00", vec![("f.ts", "a\nb\nc\nd\n")]),
        ],
    );
    let repo_path = _repo.path.to_string_lossy().to_string();
    let body = format!(r#"{{"path":{repo_path:?}, "name":"paged"}}"#);
    let (_, raw) = post_json(port, "/api/projects", &body).await;
    let id = parse_json(&raw)["data"]["id"]
        .as_str()
        .expect("id")
        .to_string();
    wait_project_settled(port, &id).await;

    let commits = parse_json(
        &get(
            port,
            &format!("/api/projects/{id}/commits?days=7&limit=2&page=1"),
        )
        .await
        .1,
    );
    assert_eq!(commits["data"]["pagination"]["total"], 4);
    assert_eq!(commits["data"]["pagination"]["pages"], 2);
    assert_eq!(
        commits["data"]["commits"].as_array().expect("page").len(),
        2
    );
    assert_eq!(commits["data"]["commits"][0]["message"], "c4");

    let page2 = parse_json(
        &get(
            port,
            &format!("/api/projects/{id}/commits?days=7&limit=2&page=2"),
        )
        .await
        .1,
    );
    let page2 = page2["data"]["commits"].as_array().expect("page 2");
    assert_eq!(page2.len(), 2);
    assert_eq!(page2[1]["message"], "c1");
}

/// SPEC-047 — `q` extended to the HASH PREFIX (7+ hex, case-insensitive),
/// assumed shared consequence: the same semantics serves `/api/commits`
/// (dedicated Search view) AND `/api/projects/:id/commits` (text filter
/// of the project page, same code path `matches_commit_filters`). A
/// short prefix (6 hex) is refused as a hash; non-hex never a hash; the
/// message alone keeps the legacy semantics.
#[tokio::test]
async fn hash_prefix_search_is_shared_by_both_endpoints() {
    let (port, _db) = spawn_server().await;
    let _repo = create_repo(
        "hashable",
        &[
            ("init the ledger", -2, "10:00", vec![("f.ts", "a\n")]),
            ("fix the ledger", -1, "11:00", vec![("f.ts", "a\nb\n")]),
        ],
    );
    let repo_path = _repo.path.to_string_lossy().to_string();
    let body = format!(r#"{{"path":{repo_path:?}, "name":"hashable"}}"#);
    let (_, raw) = post_json(port, "/api/projects", &body).await;
    let id = parse_json(&raw)["data"]["id"]
        .as_str()
        .expect("id")
        .to_string();
    wait_project_settled(port, &id).await;

    // The displayed hashes (7 hex, display parity) serve as
    // queries: that is exactly the user's gesture (copy the
    // hash from the table, paste it back into the search).
    let listed = parse_json(
        &get(
            port,
            &format!("/api/projects/{id}/commits?days=30&limit=200"),
        )
        .await
        .1,
    );
    let lines = listed["data"]["commits"].as_array().expect("commits");
    assert_eq!(lines.len(), 2);
    let short_hash = lines[0]["hash"].as_str().expect("hash str").to_string();
    assert_eq!(short_hash.chars().count(), 7);
    assert!(
        short_hash.chars().all(|c| c.is_ascii_hexdigit()),
        "the fixture must produce a hexadecimal hash: {short_hash}"
    );

    // 7 hex exactly (the displayed hash) → THE commit, on BOTH
    // endpoints, lowercase as well as UPPERCASE (case-insensitive).
    for query in [short_hash.clone(), short_hash.to_uppercase()] {
        let (_, raw) = get(port, &format!("/api/commits?days=all&q={query}&limit=50")).await;
        let global = parse_json(&raw);
        let found = global["data"]["commits"].as_array().expect("global");
        assert_eq!(found.len(), 1, "q={query} : {raw}");
        assert_eq!(found[0]["hash"], short_hash);
        assert_eq!(found[0]["project_id"], id.as_str());

        let project = parse_json(
            &get(
                port,
                &format!("/api/projects/{id}/commits?days=30&q={query}"),
            )
            .await
            .1,
        );
        assert_eq!(project["data"]["pagination"]["total"], 1, "q={query}");
        assert_eq!(project["data"]["commits"][0]["hash"], short_hash);
    }

    // 6 hex: refused as a hash — the message ("init the ledger") doesn't
    // contain it → NO result, on both endpoints.
    let short_prefix = &short_hash[..6];
    let global = parse_json(
        &get(
            port,
            &format!("/api/commits?days=all&q={short_prefix}&limit=50"),
        )
        .await
        .1,
    );
    assert_eq!(
        global["data"]["pagination"]["total"], 0,
        "6 hex refused as hash"
    );
    let project = parse_json(
        &get(
            port,
            &format!("/api/projects/{id}/commits?days=30&q={short_prefix}"),
        )
        .await
        .1,
    );
    assert_eq!(project["data"]["pagination"]["total"], 0);

    // 7+ non-hexadecimal characters: never a hash. "ledger" is
    // a message common to both commits → BOTH by message alone.
    let global = parse_json(&get(port, "/api/commits?days=all&q=ledger&limit=50").await.1);
    assert_eq!(
        global["data"]["pagination"]["total"], 2,
        "message alone unchanged"
    );
}

#[tokio::test]
async fn errors_use_the_legacy_envelope() {
    let (port, _db) = spawn_server().await;

    // 400: invalid days.
    let (status, raw) = get(port, "/api/summary?days=weekend").await;
    assert_eq!(status, 400);
    let error = parse_json(&raw);
    assert_eq!(error["ok"], false);
    assert_eq!(error["error"]["code"], "bad_request");
    assert!(error["error"]["message"].is_string());

    // 404: unknown project.
    let (status, raw) = get(port, "/api/projects/999/loc?days=7").await;
    assert_eq!(status, 404);
    let error = parse_json(&raw);
    assert_eq!(error["ok"], false);
    assert_eq!(error["error"]["code"], "not_found");

    // 422: non-git path — SPEC-007, SPEC-005 alignment (the old
    // implementation answered 400; the mission fixes it) — no ghost
    // project.
    let junk = tempfile::tempdir().expect("tempdir");
    let junk_path = junk.path().to_string_lossy().to_string();
    let body = format!(r#"{{"path":{junk_path:?}, "name":"not-a-repo"}}"#);
    let (status, raw) = post_json(port, "/api/projects", &body).await;
    assert_eq!(status, 422, "{raw}");
    let error = parse_json(&raw);
    assert_eq!(error["ok"], false);
    assert_eq!(error["error"]["code"], "invalid_project");
    assert!(
        error["error"]["message"]
            .as_str()
            .expect("message")
            .contains("not a git repository"),
        "precise message: {raw}"
    );
    let summary = parse_json(&get(port, "/api/summary?days=7").await.1);
    assert_eq!(
        summary["data"]["projects"]
            .as_array()
            .expect("projects")
            .len(),
        0,
        "no ghost project"
    );
}

#[tokio::test]
async fn host_guard_refuses_outside_loopback_names() {
    let (port, _db) = spawn_server().await;
    let (status, raw) = http_request(
        port,
        "GET",
        "/api/summary?days=1",
        Some("evil.example"),
        None,
        None,
    )
    .await;
    assert_eq!(status, 403, "Host outside the allowlist → 403");
    let error = parse_json(&raw);
    assert_eq!(error["ok"], false);
    // Local loop names accepted.
    let (status, _) = http_request(
        port,
        "GET",
        "/api/summary?days=1",
        Some("localhost:1"),
        None,
        None,
    )
    .await;
    assert_eq!(status, 200);
    let (status, _) = http_request(
        port,
        "GET",
        "/api/summary?days=1",
        Some("[::1]"),
        None,
        None,
    )
    .await;
    assert_eq!(status, 200);
}

#[tokio::test]
async fn mutating_requests_require_json_content_type() {
    let (port, _db) = spawn_server().await;
    // POST without Content-Type → 415.
    let (status, raw) = http_request(
        port,
        "POST",
        "/api/projects",
        None,
        None,
        Some(r#"{"path":"/x"}"#),
    )
    .await;
    assert_eq!(status, 415, "{raw}");
    assert_eq!(parse_json(&raw)["error"]["code"], "unsupported_media_type");
    // With the explicit charset, it passes the guard (expected business
    // error next: missing path → 422 invalid_project, SPEC-007).
    let (status, _) = http_request(
        port,
        "POST",
        "/api/projects",
        None,
        Some("application/json; charset=utf-8"),
        Some(r#"{"path":"/definitely/absent"}"#),
    )
    .await;
    assert_eq!(status, 422);
}

#[tokio::test]
async fn scan_in_progress_returns_409() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db_path = dir.path().join("nexus.db");
    let store = Store::open(&db_path).await.expect("store");
    let state = AppState::new(store, UiSource::Absent);
    // A lock held on the test side: the scan POST must answer 409.
    let repo = create_repo("slow", &[("init", 0, "09:00", vec![("a.ts", "x\n")])]);
    let repo_path = repo.path.to_string_lossy().to_string();

    let app = create_router(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let port = listener.local_addr().expect("addr").port();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let body = format!(r#"{{"path":{repo_path:?}, "name":"slow"}}"#);
    let (_, raw) = post_json(port, "/api/projects", &body).await;
    let id = parse_json(&raw)["data"]["id"]
        .as_str()
        .expect("id")
        .to_string();
    // SPEC-023: the creation job holds the lock — wait for its end
    // so the test can take it in turn.
    wait_project_settled(port, &id).await;

    let lock = state.scan_lock(id.parse().expect("numeric id"));
    let guard = lock.try_lock();
    assert!(guard.is_ok(), "lock free between scans");
    let (status, raw) = post_json(port, &format!("/api/projects/{id}/scan"), "").await;
    // The lock is held by this test (like an in-progress scan) → 409.
    if guard.is_ok() {
        // guard still held by the test: the scan must refuse.
        assert_eq!(status, 409, "{raw}");
        assert_eq!(parse_json(&raw)["error"]["code"], "scan_in_progress");
    }
    drop(guard);
    // Released: the scan goes through — SPEC-023: 202, the issue lives
    // in the job. SPEC-033: the settle read here would be the CREATION
    // scan's (`ok`, `activeScans` 0) until the new job opens its run —
    // the msrv red of run 50434595696: the wait exited stale and the
    // assert below read the fresh scan's `running`. The run's creation
    // is the deterministic start signal; the settle after it is this
    // job's close.
    let runs_before = run_count(&db_path, &id).await;
    let (status, raw) = post_json(port, &format!("/api/projects/{id}/scan"), "").await;
    assert_eq!(status, 202, "{raw}");
    wait_run_created(&db_path, &id, runs_before).await;
    wait_project_settled(port, &id).await;
    let (_, raw) = get(port, &format!("/api/projects/{id}")).await;
    assert_eq!(parse_json(&raw)["data"]["status"], "ok", "{raw}");
}

#[tokio::test]
async fn empty_repository_is_a_project_in_error_not_a_400() {
    let (port, _db) = spawn_server().await;
    let repo = create_repo("empty", &[]);
    let repo_path = repo.path.to_string_lossy().to_string();
    let body = format!(r#"{{"path":{repo_path:?}, "name":"empty-repo"}}"#);
    let (status, raw) = post_json(port, "/api/projects", &body).await;
    assert_eq!(status, 201, "an empty repo is a valid project: {raw}");
    let id = parse_json(&raw)["data"]["id"]
        .as_str()
        .expect("id")
        .to_string();
    wait_project_settled(port, &id).await;

    let summary = parse_json(&get(port, "/api/summary?days=30").await.1);
    let project = &summary["data"]["projects"][0];
    assert_eq!(project["available"], false, "clean state, project in error");
    assert_eq!(project["totalLines"], 0);

    let loc = parse_json(
        &get(port, &format!("/api/projects/{id}/loc?days=30"))
            .await
            .1,
    );
    assert_eq!(loc["data"]["history"].as_array().expect("history").len(), 0);

    let commits = parse_json(
        &get(port, &format!("/api/projects/{id}/commits?days=30"))
            .await
            .1,
    );
    assert_eq!(commits["data"]["pagination"]["total"], 0);
    assert_eq!(commits["data"]["pagination"]["pages"], 0);
    assert_eq!(
        commits["data"]["authors"]
            .as_array()
            .expect("authors")
            .len(),
        0
    );
}

#[tokio::test]
async fn hash_full_is_exposed_outside_the_golden_compared_routes() {
    let (port, _db) = spawn_server().await;
    let repo = create_repo(
        "full",
        &[("init", -1, "09:00", vec![("a.ts", "x\ny\nz\n")])],
    );
    let repo_path = repo.path.to_string_lossy().to_string();
    let body = format!(r#"{{"path":{repo_path:?}, "name":"full"}}"#);
    let (_, raw) = post_json(port, "/api/projects", &body).await;
    let id = parse_json(&raw)["data"]["id"]
        .as_str()
        .expect("id")
        .to_string();
    wait_project_settled(port, &id).await;

    let list = parse_json(&get(port, "/api/projects").await.1);
    let head = &list["data"][0];
    let short = head["headHash"].as_str().expect("short").to_string();
    let full = head["hashFull"].as_str().expect("full").to_string();
    assert_eq!(short.chars().count(), 7);
    assert!(full.chars().count() >= 40, "sha complet : {full}");
    assert_eq!(short, full.chars().take(7).collect::<String>());

    let snapshot = parse_json(&get(port, &format!("/api/snapshot/{id}")).await.1);
    assert_eq!(snapshot["data"]["hashFull"], json!(full));
    let snapshot = parse_json(
        &get(
            port,
            &format!(
                "/api/snapshot?project={id}&date={}",
                snapshot["data"]["date"].as_str().expect("date")
            ),
        )
        .await
        .1,
    );
    assert_eq!(snapshot["data"]["totalLines"], 3);
}

#[tokio::test]
async fn doc_and_asset_serve_project_files_with_traversal_guard() {
    let (port, _db) = spawn_server().await;
    let repo = create_repo(
        "docs",
        &[(
            "init",
            -1,
            "09:00",
            vec![
                ("README.md", "# Titre\n\nTexte.\n"),
                ("assets/logo.svg", "<svg/>\n"),
            ],
        )],
    );
    let repo_path = repo.path.to_string_lossy().to_string();
    let body = format!(r#"{{"path":{repo_path:?}, "name":"docs"}}"#);
    let (_, raw) = post_json(port, "/api/projects", &body).await;
    let id = parse_json(&raw)["data"]["id"]
        .as_str()
        .expect("id")
        .to_string();
    wait_project_settled(port, &id).await;

    let (status, raw) = get(port, &format!("/api/projects/{id}/doc?path=README.md")).await;
    assert_eq!(status, 200);
    assert_eq!(parse_json(&raw)["data"]["content"], "# Titre\n\nTexte.\n");

    let (status, body) = get(
        port,
        &format!("/api/projects/{id}/asset?path=assets/logo.svg"),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(body, "<svg/>\n");

    // Traversal refused.
    let (status, _) = get(port, &format!("/api/projects/{id}/doc?path=../secret.txt")).await;
    assert_eq!(status, 400);
    let (status, _) = get(port, &format!("/api/projects/{id}/doc?path=/etc/passwd")).await;
    assert_eq!(status, 400);
    let (status, _) = get(port, &format!("/api/projects/{id}/doc?path=absent.md")).await;
    assert_eq!(status, 404);
}

#[tokio::test]
async fn roadmap_summary_follows_the_legacy_shapes() {
    let (port, _db) = spawn_server().await;
    // Sectioned (3 done / 4 total → 75%): ROADMAP.md auto-detection.
    let roadmap = "# Title\n\n- [x] orphan\n\n## Alpha\n- [x] alpha-one\n- [ ] alpha-two\n\n## Beta\n- [x] beta-three\n- [x] beta-four\n- [X] beta-five\n";
    let repo = create_repo(
        "roadmap",
        &[("init", -1, "09:00", vec![("ROADMAP.md", roadmap)])],
    );
    let repo_path = repo.path.to_string_lossy().to_string();
    let body = format!(r#"{{"path":{repo_path:?}, "name":"roadmap"}}"#);
    let _ = post_json(port, "/api/projects", &body).await;
    wait_all_settled(port).await;
    let summary = parse_json(&get(port, "/api/summary?days=7").await.1);
    let roadmap_field = &summary["data"]["projects"][0]["roadmap"];
    assert_eq!(
        roadmap_field,
        &json!({
            "completionPercent": 75,
            "doneTasks": 3,
            "rawContent": false,
            "totalTasks": 4,
        }),
        "roadmap aggregate of the roadmap-shapes golden"
    );

    // Without checkbox → raw mode (rawContent true), custom path.
    let repo2 = create_repo(
        "roadmap-raw",
        &[(
            "init",
            -1,
            "09:00",
            vec![("docs/ROADMAP-RAW.md", "- item one\n")],
        )],
    );
    let repo_path2 = repo2.path.to_string_lossy().to_string();
    let body2 = format!(
        r#"{{"path":{repo_path2:?}, "name":"roadmap-brut", "roadmapPath":"docs/ROADMAP-RAW.md"}}"#
    );
    let (_, raw2) = post_json(port, "/api/projects", &body2).await;
    wait_all_settled(port).await;
    assert_eq!(parse_json(&raw2)["ok"], true);
    let summary2 = parse_json(&get(port, "/api/summary?days=7").await.1);
    assert_eq!(
        summary2["data"]["projects"][1]["roadmap"],
        json!({"completionPercent": 0, "doneTasks": 0, "rawContent": true, "totalTasks": 0}),
    );
}

#[tokio::test]
async fn roadmap_symlink_is_null_and_its_target_is_never_read() {
    let (port, db_path) = spawn_server().await;
    let outside = tempfile::tempdir().expect("outside tempdir");
    let canary = outside.path().join("outside-roadmap.md");
    std::fs::write(&canary, "- [x] CANARY-1\n- [ ] CANARY-2\n- [x] CANARY-3\n").expect("canary");

    let repo = create_repo(
        "roadmap-link",
        &[(
            "init",
            -1,
            "09:00",
            vec![
                ("src/app.ts", "export const app = 1;\n"),
                ("ROADMAP.md", "- [x] real\n- [ ] real\n"),
            ],
        )],
    );
    // SPEC-065: the roadmap ENTRY becomes a symlink (mode 120000) — the
    // index oracle no longer lists it as a readable roadmap.
    seed_index_symlink(
        &repo.path,
        "ROADMAP.md",
        canary.to_str().expect("utf8 canary path"),
    );
    git(
        &repo.path,
        &["-c", "commit.gpgsign=false", "commit", "-m", "roadmap link"],
    );
    #[cfg(unix)]
    {
        // The worktree file is a real OS link to the external target: a
        // legacy read would have followed it.
        std::fs::remove_file(repo.path.join("ROADMAP.md")).expect("rm ROADMAP.md");
        std::os::unix::fs::symlink(&canary, repo.path.join("ROADMAP.md")).expect("symlink");
    }

    let repo_path = repo.path.to_string_lossy().to_string();
    let (id, _) = create_project_ok(port, &repo_path, "roadmap-link").await;

    let summary = parse_json(&get(port, "/api/summary?days=7").await.1);
    assert_eq!(
        summary["data"]["projects"][0]["roadmap"],
        serde_json::Value::Null,
        "SPEC-065: a symlinked roadmap is no roadmap (existing empty state)"
    );
    assert_eq!(
        summary["data"]["projects"][0]["totalLines"],
        json!(1),
        "the 120000 entry is not counted"
    );

    // The external target appears NOWHERE: not in the database, not in a
    // `/doc` body.
    let db_bytes = std::fs::read(&db_path).expect("read db");
    assert!(
        !String::from_utf8_lossy(&db_bytes).contains("CANARY-1"),
        "the canary was never read"
    );
    let (doc_status, doc_body) =
        get(port, &format!("/api/projects/{id}/doc?path=ROADMAP.md")).await;
    assert!(
        doc_status == 400 || doc_status == 404 || doc_status == 200,
        "no server failure: {doc_status}"
    );
    assert!(!doc_body.contains("CANARY-1"), "no external content served");
}

/// SPEC-065 proof 8: the scan of the day rewrites ONE row; the previous
/// day is untouched, and the dashboard serves the corrected total.
#[tokio::test]
async fn rescan_rewrites_only_the_day_and_the_dashboard_follows() {
    let (port, db_path) = spawn_server().await;
    let repo = create_repo(
        "dash-link",
        &[("init", -2, "09:00", vec![("real.txt", "1\n2\n3\n")])],
    );
    // Two 120000 entries on the same blob: the pre-SPEC-065 local scan
    // counted them (9 lines). They are now ignored (3 lines).
    seed_index_symlink(&repo.path, "a.txt", "real.txt");
    seed_index_symlink(&repo.path, "b.txt", "real.txt");
    git(
        &repo.path,
        &["-c", "commit.gpgsign=false", "commit", "-m", "links"],
    );

    let repo_path = repo.path.to_string_lossy().to_string();
    let (id, _) = create_project_ok(port, &repo_path, "dash-link").await;

    // Yesterday's row: the inflated pre-fix value (9), inserted like an
    // imported day (the scan only rewrites the days it derives).
    let paris = chrono_tz::Europe::Paris;
    let today = chrono::Utc::now().with_timezone(&paris).date_naive();
    let yesterday = (today - chrono::Duration::days(1))
        .format("%Y-%m-%d")
        .to_string();
    {
        let store = Store::open(&db_path).await.expect("second store");
        let inserted = store
            .insert_snapshot_if_absent(&nexus_store::SnapshotRow {
                project_id: id.parse().expect("numeric id"),
                date: yesterday.clone(),
                tz: "Europe/Paris".to_string(),
                total_lines: 9,
                code: 9,
                tests: 0,
                added: 0,
                deleted: 0,
                test_added: 0,
                test_deleted: 0,
                test_commits: 0,
                commits: 0,
                head_hash: None,
                created_at: format!("{yesterday}T09:00:00+01:00"),
            })
            .await
            .expect("seed yesterday");
        assert!(inserted, "the previous day is inserted, never overwritten");
    }

    let summary = parse_json(&get(port, "/api/summary?days=7").await.1);
    assert_eq!(
        summary["data"]["projects"][0]["totalLines"],
        json!(3),
        "the day of the scan carries the corrected total"
    );

    // New work + rescan: the day's row is rewritten, yesterday stays.
    std::fs::write(repo.path.join("real.txt"), "1\n2\n3\n4\n").expect("write real.txt");
    git(&repo.path, &["add", "real.txt"]);
    commit_now(&repo.path, "one more line");
    // SPEC-033 (the v0.3.1 Windows red): the rescan's run is opened BY
    // THE JOB, a few ms after the 202 (SPEC-024) — until then the FIRST
    // scan's settled state (`ok`, `activeScans` 0) satisfies the settle
    // check, and under the runner's load the wait below could exit
    // WITHOUT scan #2 ever running (the dashboard still served scan #1).
    // The run's creation is the deterministic start signal (the line is
    // written at the job's start); a settle observed AFTER it is
    // necessarily this job's close (the per-project lock forbids
    // another run in between).
    let runs_before = run_count(&db_path, &id).await;
    let (status, raw) = post_json(port, &format!("/api/projects/{id}/scan"), "").await;
    assert_eq!(status, 202, "{raw}");
    wait_run_created(&db_path, &id, runs_before).await;
    wait_project_settled(port, &id).await;

    let summary = parse_json(&get(port, "/api/summary?days=7").await.1);
    // The failure carries its own diagnosis (a red here names its
    // mechanism): the project's state — an `error` rescan serves the
    // OLD snapshot (product defect) — and the day's row as the loc
    // endpoint serves it right now.
    let (_, project_raw) = get(port, &format!("/api/projects/{id}")).await;
    let loc_now = parse_json(&get(port, &format!("/api/projects/{id}/loc?days=7")).await.1);
    let today_row = loc_now["data"]["history"]
        .as_array()
        .and_then(|history| history.last())
        .cloned()
        .unwrap_or(serde_json::Value::Null);
    assert_eq!(
        summary["data"]["projects"][0]["totalLines"],
        json!(4),
        "the dashboard follows the second scan — project: {project_raw} — today's row: {today_row}"
    );

    let loc = parse_json(&get(port, &format!("/api/projects/{id}/loc?days=7")).await.1);
    let history = loc["data"]["history"].as_array().expect("history");
    assert_eq!(history.len(), 3, "day-2 + yesterday + today: {history:?}");
    assert_eq!(history[1]["date"], json!(yesterday));
    assert_eq!(
        history[1]["total_lines"],
        json!(9),
        "the previous day keeps its value (no backfill)"
    );
    assert_eq!(
        history[2]["total_lines"],
        json!(4),
        "one row rewritten: the day of the scan"
    );
}

#[tokio::test]
async fn settings_serve_defaults_merged_with_the_database() {
    let (port, _db) = spawn_server().await;
    let settings = parse_json(&get(port, "/api/settings").await.1);
    assert_eq!(settings["ok"], true);
    // SPEC-008: default `mirror_quota_mb` = 2048 (the old 512, laid down
    // before the spec, is aligned), plus the per-repo max.
    assert_eq!(settings["data"]["values"]["mirror_quota_mb"], json!(2048));
    assert_eq!(
        settings["data"]["values"]["mirror_max_per_repo_mb"],
        json!(512)
    );
    assert_eq!(
        settings["data"]["values"]["github_api_base"],
        json!("https://api.github.com")
    );
    assert_eq!(
        settings["data"]["values"]["github_git_base"],
        json!("https://github.com")
    );
    // SPEC-009: the OAuth base (device flow) is a distinct setting —
    // the login/* endpoints live on github.com, not on the REST API.
    assert_eq!(
        settings["data"]["values"]["github_oauth_base"],
        json!("https://github.com")
    );

    // A setting written via PUT (per-key validation, SPEC-005) replaces
    // the default; an unknown key is a 400 citing the key.
    let (status, raw) = put_json(
        port,
        "/api/settings",
        r#"{"values":{"mirror_quota_mb":4096}}"#,
    )
    .await;
    assert_eq!(status, 200, "{raw}");
    let settings = parse_json(&raw);
    assert_eq!(settings["data"]["values"]["mirror_quota_mb"], json!(4096));
    let (status, raw) = put_json(port, "/api/settings", r#"{"values":{"snake_oil":1}}"#).await;
    assert_eq!(status, 400, "{raw}");
    assert!(
        parse_json(&raw)["error"]["message"]
            .as_str()
            .unwrap()
            .contains("snake_oil")
    );
    let settings = parse_json(&get(port, "/api/settings").await.1);
    assert_eq!(
        settings["data"]["values"]["mirror_max_per_repo_mb"],
        json!(512),
        "the other keys stay at the default"
    );
}

#[tokio::test]
async fn root_answers_a_clear_message_without_ui_dist() {
    let (port, _db) = spawn_server().await;
    let (status, body) = get(port, "/").await;
    assert_eq!(status, 200);
    // SPEC-016 — the Contract's EXACT string ("Exact messages"):
    assert_eq!(
        body,
        "nexus — HTTP API on 127.0.0.1 (SPEC-005).\nThe dashboard is not in this binary: no ui/dist on disk and none embedded (SPEC-016 — built without ui/dist).\nUntil then: GET /api/summary?days=30, /api/projects, /api/events …\n",
        "exact absence message (2nd line = neither disk nor embedded case)"
    );
}

// ---------------------------------------------------------------------------
// SPEC-016 — UI service from an injected DISK source: same routes
// as the distributed binary will serve from its table (SPA fallback
// included).
// ---------------------------------------------------------------------------

/// A minimal but representative disk dist: index.html + a nested
/// asset (the real Vite layout: `assets/<hash>.js|css`). Both
/// tempdirs (database + dist) live in the server's task — same
/// pattern as `spawn_server`.
async fn spawn_with_disk_dist() -> (u16, std::path::PathBuf) {
    let dir = tempfile::tempdir().expect("tempdir");
    let db_path = dir.path().join("nexus.db");
    let store = Store::open(&db_path).await.expect("store");
    let dist = tempfile::tempdir().expect("tempdist");
    std::fs::create_dir_all(dist.path().join("assets")).expect("mkdir");
    std::fs::write(
        dist.path().join("index.html"),
        "<html><title>dashboard disk</title></html>",
    )
    .expect("write index");
    std::fs::write(dist.path().join("assets/app.js"), "console.log('disk');").expect("write js");
    std::fs::write(dist.path().join("assets/app.css"), "body{}").expect("write css");
    let state = AppState::new(store, UiSource::Disk(dist.path().to_path_buf()));
    let app = create_router(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let port = listener.local_addr().expect("addr").port();
    let dist_path = dist.path().to_path_buf();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
        // Base AND remote live until here: the server keeps them.
        let _ = &dir;
        let _ = &dist;
    });
    (port, dist_path)
}

#[tokio::test]
async fn disk_source_serves_index_assets_and_spa_fallback() {
    let (port, _dist) = spawn_with_disk_dist().await;
    // GET /: the HTML from disk.
    let (status, body) = get(port, "/").await;
    assert_eq!(status, 200);
    assert!(body.contains("dashboard disk"), "{body}");
    // A nested asset: 200 with its MIME (mime_for).
    let (status, raw) = http_request_raw(port, "/assets/app.js").await;
    assert_eq!(status, 200, "{raw}");
    assert!(
        raw.to_lowercase().contains("content-type: text/javascript"),
        "expected js MIME: {raw}"
    );
    let (status, raw) = http_request_raw(port, "/assets/app.css").await;
    assert_eq!(status, 200, "{raw}");
    assert!(
        raw.to_lowercase().contains("content-type: text/css"),
        "expected css MIME: {raw}"
    );
    // SPA: a non-API route without a file falls back to index.html.
    let (status, body) = get(port, "/projects/quelconque").await;
    assert_eq!(status, 200);
    assert!(body.contains("dashboard disk"), "SPA fallback: {body}");
    // The anti-traversal guard stays in place.
    let (status, _) = get(port, "/../etc/passwd").await;
    assert_eq!(
        status, 200,
        "falls back to the fallback, never a file outside the dist"
    );
}

// ---------------------------------------------------------------------------
// SPEC-018 — UI cache headers: the defect observed at the
// user's (no Cache-Control nor ETag → the old index and the
// old bundles survive an update) is locked here on a
// real server, injected DISK source; the same route goes through
// `ui_file_response` for the embedded source (handlers unit tests).
// ---------------------------------------------------------------------------

#[tokio::test]
async fn cache_headers_are_exact_on_index_and_assets() {
    let (port, _dist) = spawn_with_disk_dist().await;

    // GET / (HTML document): revalidated at every opening.
    let (status, raw) = http_request_raw(port, "/").await;
    assert_eq!(status, 200);
    assert_eq!(
        header_value(&raw, "cache-control").as_deref(),
        Some("no-cache"),
        "index.html → no-cache: {raw}"
    );
    let index_etag = header_value(&raw, "etag").expect("ETag on /");
    assert!(
        index_etag.starts_with('"') && index_etag.ends_with('"') && index_etag.len() == 34,
        "STRONG ETag (quotes, 128 hex bits, no W/): {index_etag}"
    );
    assert!(
        !raw.to_lowercase().contains("last-modified"),
        "no Last-Modified: the content ETag is the only validator"
    );

    // GET /assets/app.js (Vite fingerprint): one year, immutable.
    let (status, raw) = http_request_raw(port, "/assets/app.js").await;
    assert_eq!(status, 200);
    assert_eq!(
        header_value(&raw, "cache-control").as_deref(),
        Some("public, max-age=31536000, immutable"),
        "asset → immutable: {raw}"
    );
    assert!(header_value(&raw, "etag").is_some(), "ETag on the asset");

    // Same headers served by the embedded table: the source changes,
    // the contract doesn't (here the compilation's real table — if it
    // is empty, / stays the absence message and the case is already
    // covered).
    let (embedded, _db) = spawn_server_with_ui(UiSource::Embedded).await;
    let (status, raw) = http_request_raw(embedded, "/").await;
    assert_eq!(status, 200);
    if header_value(&raw, "content-type").as_deref() == Some("text/html; charset=utf-8") {
        assert_eq!(
            header_value(&raw, "cache-control").as_deref(),
            Some("no-cache"),
            "EMBEDDED index → no-cache: {raw}"
        );
        assert!(
            header_value(&raw, "etag").is_some(),
            "ETag on the embedded index"
        );
    } else {
        assert!(
            raw.contains("none embedded"),
            "empty table → absence message (SPEC-016): {raw}"
        );
    }
}

#[tokio::test]
async fn conditional_get_revalidates_with_a_304() {
    let (port, _dist) = spawn_with_disk_dist().await;
    let (_, raw) = http_request_raw(port, "/").await;
    let index_etag = header_value(&raw, "etag").expect("ETag on /");

    // The returned ETag, replayed as If-None-Match: 304 without a body,
    // cache policy repeated.
    let (status, raw304) =
        http_request_raw_with(port, "/", &[("If-None-Match", &index_etag)]).await;
    assert_eq!(status, 304, "{raw304}");
    assert!(
        !raw304.contains("dashboard"),
        "304 without a body: {raw304}"
    );
    assert_eq!(
        header_value(&raw304, "cache-control").as_deref(),
        Some("no-cache")
    );
    assert_eq!(
        header_value(&raw304, "etag").as_deref(),
        Some(index_etag.as_str())
    );

    // The same set on an asset.
    let (_, raw) = http_request_raw(port, "/assets/app.js").await;
    let asset_etag = header_value(&raw, "etag").expect("ETag on the asset");
    let (status, _) =
        http_request_raw_with(port, "/assets/app.js", &[("If-None-Match", &asset_etag)]).await;
    assert_eq!(status, 304);

    // A validator that no longer matches (changed content): full 200.
    let (status, raw200) =
        http_request_raw_with(port, "/", &[("If-None-Match", "\"previous-etag\"")]).await;
    assert_eq!(status, 200);
    assert!(raw200.contains("dashboard disk"), "{raw200}");
}

#[tokio::test]
async fn missing_hashed_asset_answers_404_never_the_index() {
    let (port, _dist) = spawn_with_disk_dist().await;
    // The user's exact scenario: an old index references a
    // bundle that no longer exists after the update.
    let (status, raw) = http_request_raw(port, "/assets/old-bundle-5f2c9a.js").await;
    assert_eq!(
        status, 404,
        "a missing asset never falls back to the index: {raw}"
    );
    assert!(
        !raw.to_lowercase().contains("<!doctype"),
        "no HTML served as JS: {raw}"
    );
    assert_eq!(
        header_value(&raw, "cache-control").as_deref(),
        Some("no-store"),
        "the negative response is not reusable: {raw}"
    );
    // The SPA fallback keeps answering on a route WITHOUT extension
    // even after this hardening.
    let (status, raw) = http_request_raw(port, "/project/old-project").await;
    assert_eq!(status, 200);
    assert!(raw.contains("dashboard disk"), "deep-link intact: {raw}");
}

#[tokio::test]
async fn spa_fallback_keeps_deep_routes_and_caches_them_as_documents() {
    let (port, _dist) = spawn_with_disk_dist().await;
    for route in ["/", "/project/42", "/settings"] {
        let (status, raw) = http_request_raw(port, route).await;
        assert_eq!(status, 200, "{route} : {raw}");
        assert!(
            raw.contains("dashboard disk"),
            "{route} serves the index: {raw}"
        );
        assert_eq!(
            header_value(&raw, "cache-control").as_deref(),
            Some("no-cache"),
            "{route}: the fallen-back document is revalidated like the index"
        );
    }
}

#[tokio::test]
async fn etag_tracks_rebuilds_and_a_gone_asset_never_serves_html() {
    // Full simulation of the update: the index changes (new
    // asset fingerprint in the HTML), the old asset disappears.
    let (port, dist) = spawn_with_disk_dist().await;
    let (_, raw) = http_request_raw(port, "/").await;
    let old_etag = header_value(&raw, "etag").expect("initial ETag");

    // "rebuild": the rebuilt index references a new asset.
    std::fs::write(
        dist.join("index.html"),
        "<html><title>dashboard rebuilt</title></html>",
    )
    .expect("rewrite index");
    let (status, raw) = http_request_raw_with(port, "/", &[("If-None-Match", &old_etag)]).await;
    assert_eq!(
        status, 200,
        "changed content → revalidation refuses the 304: {raw}"
    );
    let new_etag = header_value(&raw, "etag").expect("new ETag");
    assert_ne!(old_etag, new_etag, "the ETag follows the content");
    assert!(raw.contains("dashboard rebuilt"), "{raw}");

    // The old bundle disappears (Vite fingerprints change): 404,
    // not the rebuilt index served as JavaScript.
    std::fs::remove_file(dist.join("assets/app.js")).expect("remove old asset");
    let (status, raw) = http_request_raw(port, "/assets/app.js").await;
    assert_eq!(status, 404, "{raw}");
    assert!(!raw.contains("dashboard rebuilt"), "never HTML here: {raw}");
}

#[tokio::test]
async fn embedded_source_falls_back_to_the_absence_message_without_table_entries() {
    // Injected Embedded source: the service goes through the compilation's
    // REAL table. The test does NOT assume its content (the CI's `rust`
    // job compiles without ui/dist → empty table): what is deterministic
    // in BOTH states is the index — either it comes from the table, or
    // the absence message (the lookup table is unit-tested by injection
    // in handlers::ui_tests).
    let (port, _db) = spawn_server_with_ui(UiSource::Embedded).await;
    let (status, body) = get(port, "/").await;
    assert_eq!(status, 200);
    let from_table = body.contains("dashboard") || body.contains("<!doctype html>");
    let from_absence = body.contains("SPEC-016") && body.contains("none embedded");
    assert!(
        from_table || from_absence,
        "index = embedded table OR absence message: {body}"
    );
    // The Embedded selection itself is covered by the resolver's pure
    // tests (server::tests) — this test fixes the case's HTTP contract.
}

/// Raw request returning (status, whole HTTP response with headers).
async fn http_request_raw(port: u16, path: &str) -> (u16, String) {
    http_request_raw_with(port, path, &[]).await
}

/// The same, with extra headers (If-None-Match revalidation
/// of the SPEC-018 contract).
async fn http_request_raw_with(port: u16, path: &str, extra: &[(&str, &str)]) -> (u16, String) {
    let stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .expect("server listening");
    let mut request = format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n");
    for (name, value) in extra {
        request.push_str(&format!("{name}: {value}\r\n"));
    }
    request.push('\r');
    request.push('\n');
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut writer = stream;
    writer.write_all(request.as_bytes()).await.expect("write");
    let mut buffer = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(3), writer.read_to_end(&mut buffer)).await;
    let text = String::from_utf8_lossy(&buffer).to_string();
    let status: u16 = text
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse().ok())
        .unwrap_or(0);
    (status, text)
}

/// The value of a header of the raw response (case-insensitive
/// names, first occurrence).
fn header_value(raw: &str, name: &str) -> Option<String> {
    raw.lines()
        .skip(1)
        .take_while(|line| !line.is_empty())
        .find_map(|line| {
            let (key, value) = line.split_once(':')?;
            key.trim()
                .eq_ignore_ascii_case(name)
                .then(|| value.trim().to_string())
        })
}

#[tokio::test]
async fn commit_window_filters_on_snapshot_day_not_author_date() {
    let (port, db_path) = spawn_server().await;
    // An old commit (-40 days): outside any short window by
    // author date.
    let repo = create_repo(
        "shifted",
        &[("old commit", -40, "09:00", vec![("a.ts", "x\n")])],
    );
    let repo_path = repo.path.to_string_lossy().to_string();
    let body = format!(r#"{{"path":{repo_path:?}, "name":"shifted"}}"#);
    let (_, raw) = post_json(port, "/api/projects", &body).await;
    assert_eq!(parse_json(&raw)["ok"], true);
    let id = parse_json(&raw)["data"]["id"]
        .as_str()
        .expect("id")
        .to_string();
    wait_project_settled(port, &id).await;

    // Legacy semantics (SPEC-004 mission): the window filters on the
    // SNAPSHOT day (membership in the carrying snapshot), not on the
    // author date. We reproduce the real case of the 189 duplicates: the
    // same commit (same hash, same author date) is carried a second time
    // by today's snapshot — the `(project_id, hash, snapshot_day)` key
    // keeps both rows.
    let today = chrono::Utc::now()
        .with_timezone(&chrono_tz::Europe::Paris)
        .date_naive();
    let store = Store::open(&db_path).await.expect("store");
    let project_id: i64 = id.parse().expect("numeric id");
    let author_day = (today - chrono::Duration::days(40)).to_string();
    let scanned = store
        .commits_for_day(project_id, &author_day)
        .await
        .expect("commits of the author day");
    assert_eq!(scanned.len(), 1, "a single commit, at its author date");
    let mut duplicate = scanned[0].clone();
    duplicate.snapshot_day = today.to_string();
    let inserted = store
        .insert_commits_if_absent(&[duplicate])
        .await
        .expect("duplicate commit inserted");
    assert_eq!(inserted, 1, "the current day's duplicate is inserted");

    // days=1: the [today, today] window contains the commit —
    // although its (displayed) author date is still 40 days old.
    let commits = parse_json(
        &get(
            port,
            &format!("/api/projects/{id}/commits?days=1&limit=200"),
        )
        .await
        .1,
    );
    assert_eq!(
        commits["data"]["pagination"]["total"],
        1,
        "the commit comes out by its snapshot day: {}",
        serde_json::to_string(&commits).unwrap()
    );
    let line = &commits["data"]["commits"][0];
    assert_eq!(line["message"], "old commit");
    let author_date = line["date"].as_str().expect("author date verbatim");
    assert!(
        !author_date.starts_with(&today.to_string()),
        "the display stays on the author date, not the snapshot day: {author_date}"
    );

    // The global endpoint follows the same semantics.
    let global = parse_json(&get(port, "/api/commits?days=1&limit=200").await.1);
    assert_eq!(global["data"]["pagination"]["total"], 1);
    assert_eq!(global["data"]["commits"][0]["project_id"], id.as_str());

    store.close().await;
}

#[tokio::test]
async fn two_projects_are_isolated_and_global_endpoints_merge() {
    let (port, _db) = spawn_server().await;
    let repo1 = create_repo(
        "alpha",
        &[("a1", -2, "10:00", vec![("x.ts", "one\ntwo\n")])],
    );
    let repo2 = create_repo("beta", &[("b1", -1, "10:00", vec![("y.ts", "trois\n")])]);
    for (name, path) in [("alpha", &repo1.path), ("beta", &repo2.path)] {
        let body = format!(
            r#"{{"path":{:?}, "name":{name:?}}}"#,
            path.to_string_lossy()
        );
        let (_, raw) = post_json(port, "/api/projects", &body).await;
        assert_eq!(parse_json(&raw)["ok"], true);
    }
    // SPEC-023: the creation jobs finish before the read.
    wait_all_settled(port).await;
    let summary = parse_json(&get(port, "/api/summary?days=7").await.1);
    let projects = summary["data"]["projects"].as_array().expect("projects");
    assert_eq!(projects.len(), 2);
    assert_eq!(summary["data"]["totals"]["commits"], 2);

    // Union of snapshot days: {-2 (alpha), -1 (beta), 0 (both)}.
    let activity = parse_json(&get(port, "/api/dashboard/activity?days=7").await.1);
    assert_eq!(
        activity["data"]["daily"].as_array().expect("daily").len(),
        3
    );

    let global = parse_json(&get(port, "/api/commits?days=7&limit=200").await.1);
    assert_eq!(global["data"]["pagination"]["total"], 2);
    // The activity CSV (SPEC-052): one line per PROJECT, in id
    // order (alpha created before beta). Each has a commit at -2/-1 and a
    // today snapshot without commits: 1d = zeros, 3d+ = the commit's
    // activity; the current state comes from the day (2 and 1 code lines).
    let csv = get(port, "/api/export/csv").await.1;
    let lines: Vec<&str> = csv.trim_end_matches('\n').split('\n').collect();
    assert_eq!(lines.len(), 3, "header + one line per project: {csv}");
    assert_eq!(lines[1], "alpha,0,1,1,1,1,0,2,2,2,2,0,0,0,0,0,2,0,100%");
    assert_eq!(lines[2], "beta,0,1,1,1,1,0,1,1,1,1,0,0,0,0,0,1,0,100%");
}

#[tokio::test]
async fn sse_endpoint_streams_scan_events() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db_path = dir.path().join("nexus.db");
    let store = Store::open(&db_path).await.expect("store");
    let state = AppState::new(store, UiSource::Absent);
    let app = create_router(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let port = listener.local_addr().expect("addr").port();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let repo = create_repo("sse", &[("init", 0, "09:00", vec![("a.ts", "x\n")])]);
    let repo_path = repo.path.to_string_lossy().to_string();
    let body = format!(r#"{{"path":{repo_path:?}, "name":"sse"}}"#);
    let (status, raw) = post_json(port, "/api/projects", &body).await;
    assert_eq!(status, 201, "{raw}");
    let id = parse_json(&raw)["data"]["id"]
        .as_str()
        .expect("id")
        .to_string();

    // An SSE client connected THEN a scan triggered must see the events.
    let reader = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .expect("connect");
    let mut reader = reader;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    reader
        .write_all(
            "GET /api/events HTTP/1.1\r\nHost: 127.0.0.1\r\nAccept: text/event-stream\r\n\r\n"
                .as_bytes(),
        )
        .await
        .expect("write sse request");
    // SPEC-023: the scan is 202 (detached job) — wait for its end so
    // that all events have gone by before the read. SPEC-033: the
    // CREATION scan's settled state satisfies the check until the new
    // run exists — the run's creation is waited first (the same guard
    // as the rescan test, the v0.3.1 Windows red).
    let runs_before = run_count(&db_path, &id).await;
    let _accepted = scan_accepted(port, &id).await;
    wait_run_created(&db_path, &id, runs_before).await;
    wait_project_settled(port, &id).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    let mut buffer = Vec::new();
    let _ = tokio::time::timeout(Duration::from_millis(300), reader.read_to_end(&mut buffer)).await;
    let text = String::from_utf8_lossy(&buffer);
    assert!(
        text.contains("text/event-stream"),
        "SSE content-type: {text}"
    );
    // SPEC-013: the 4 events, each with its incremental `id:`.
    assert!(
        text.contains("event: scan.started"),
        "scan.started streamed: {text}"
    );
    assert!(
        text.contains("event: scan.progress"),
        "scan.progress streamed: {text}"
    );
    assert!(
        text.contains("event: scan.done"),
        "scan.done streamed: {text}"
    );
    // `scan.started` payload: { project_id, kind }.
    assert!(
        text.contains("\"kind\":\"cold\""),
        "scan.started carries project_id + kind: {text}"
    );
    // `scan.done` payload: { project_id, duration_ms, snapshots_written }.
    assert!(
        text.contains("\"snapshots_written\":"),
        "scan.done carries duration_ms + snapshots_written: {text}"
    );
    // The progress steps (SPEC-013: files/log/roadmap; SPEC-023
    // adds `write` — additive, the write loop is signaled).
    assert!(
        text.contains("\"step\":\"files\""),
        "scan.progress carries the files step: {text}"
    );
    assert!(
        text.contains("\"step\":\"log\""),
        "scan.progress carries the log step: {text}"
    );
    assert!(
        text.contains("\"step\":\"write\""),
        "scan.progress carries the write step (SPEC-023): {text}"
    );
    // Each event carries an `id:` (Last-Event-ID resume possible) and
    // the ids are strictly increasing.
    let ids: Vec<u64> = text
        .lines()
        .filter_map(|line| line.strip_prefix("id: "))
        .filter_map(|value| value.trim().parse::<u64>().ok())
        .collect();
    assert!(ids.len() >= 4, "the scan's 4 events carry an id: {text}");
    assert!(
        ids.windows(2).all(|pair| pair[0] < pair[1]),
        "incremental ids: {ids:?}"
    );
}

/// SPEC-013: a client reconnecting with `Last-Event-ID` replays the
/// missing events from the memory ring (never the whole
/// history for a first client).
#[tokio::test]
async fn sse_resumes_from_last_event_id() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db_path = dir.path().join("nexus.db");
    let store = Store::open(&db_path).await.expect("store");
    let state = AppState::new(store, UiSource::Absent);
    let app = create_router(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let port = listener.local_addr().expect("addr").port();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let repo = create_repo("resume", &[("init", 0, "09:00", vec![("a.ts", "x\n")])]);
    let repo_path = repo.path.to_string_lossy().to_string();
    let body = format!(r#"{{"path":{repo_path:?}, "name":"resume"}}"#);
    let (_, raw) = post_json(port, "/api/projects", &body).await;
    let parsed = parse_json(&raw);
    let id = parsed["data"]["id"].as_str().expect("id").to_string();
    // Two full scans (SPEC-023: 202 + wait for the job close):
    // the ring contains both scans' events. SPEC-033: each round's
    // settle is guarded by its run's creation — a stale settle (the
    // previous scan's state, still served before the new job opened its
    // run) would end the round without ITS events in the ring.
    for _ in 0..2 {
        let runs_before = run_count(&db_path, &id).await;
        let _accepted = scan_accepted(port, &id).await;
        wait_run_created(&db_path, &id, runs_before).await;
        wait_project_settled(port, &id).await;
    }

    // Resume: the client missed the end of the first round — it asks
    // from id 2 and must receive events 3..N, never 1-2.
    let reader = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .expect("connect");
    let mut reader = reader;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    reader
        .write_all(
            "GET /api/events HTTP/1.1\r\nHost: 127.0.0.1\r\nAccept: text/event-stream\r\nLast-Event-ID: 2\r\n\r\n"
                .as_bytes(),
        )
        .await
        .expect("write sse resume request");
    tokio::time::sleep(Duration::from_millis(300)).await;
    let mut buffer = Vec::new();
    let _ = tokio::time::timeout(Duration::from_millis(300), reader.read_to_end(&mut buffer)).await;
    let text = String::from_utf8_lossy(&buffer);
    assert!(
        text.contains("event: scan.done"),
        "the missing done is replayed: {text}"
    );
    assert!(
        !text.contains("\nid: 1\n") && !text.contains("\nid: 2\n"),
        "no replay of the already-seen ids (1-2): {text}"
    );
    assert!(
        text.contains("\nid: 3\n"),
        "the missing ids resume at 3: {text}"
    );
}

// ---------------------------------------------------------------------------
// POST /api/scan — global scan (legacy dashboard Refresh)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn scan_all_triggers_every_project_and_counts_outcomes() {
    let (port, _db) = spawn_server().await;
    let repo1 = create_repo(
        "alpha",
        &[("a1", -2, "10:00", vec![("x.ts", "one\ntwo\n")])],
    );
    let repo2 = create_repo("beta", &[("b1", -1, "10:00", vec![("y.ts", "trois\n")])]);
    for (name, path) in [("alpha", &repo1.path), ("beta", &repo2.path)] {
        let body = format!(
            r#"{{"path":{:?}, "name":{name:?}}}"#,
            path.to_string_lossy()
        );
        let (_, raw) = post_json(port, "/api/projects", &body).await;
        assert_eq!(parse_json(&raw)["ok"], true);
    }
    // SPEC-023: the creation jobs must be finished (locks
    // free) before the global scan — otherwise a project would be
    // skipped.
    wait_all_settled(port).await;
    let alpha_id = parse_json(&get(port, "/api/projects").await.1)["data"][0]["id"]
        .as_str()
        .expect("id")
        .to_string();

    // 2 projects → triggered=2, exact keys (SPEC-023: `failed` is
    // gone — the response goes out before the issue, which arrives
    // through SSE).
    let (status, raw) = scan_all_triggered(port, 2).await;
    assert_eq!(status, 202, "{raw}");
    let outcome = parse_json(&raw);
    assert_eq!(outcome["ok"], true);
    assert_eq!(outcome["data"], json!({"triggered": 2}));
    // SPEC-063 (wave 18): the first round's JOBS are detached — the 202
    // precedes them. Under the windows runner's load a job (alpha's)
    // still holds its scan lock when the second round fires: the global
    // scan SKIPS it (contract) and `triggered` is 1 — the dump's alpha
    // `running` with updatedAt > lastScannedAt is that in-flight job (the
    // running switch written at the run opening, lastScannedAt still the
    // creation's). The second round waits for the FIRST round's
    // quiescence (no project running, activeScans 0, grace + re-check).
    wait_all_settled(port).await;

    // The scan is real: a commit added since creation is integrated
    // after the round (forceAllSnapshots heritage, which made the
    // Refresh a real re-scan of all projects) — the jobs finish
    // through the SSE.
    std::fs::write(repo1.path.join("x.ts"), "one\ntwo\nthree\nfour\n").expect("write");
    git(&repo1.path, &["add", "-A"]);
    commit_now(&repo1.path, "a2");
    let (status, raw) = scan_all_triggered(port, 2).await;
    assert_eq!(status, 202, "{raw}");
    assert_eq!(parse_json(&raw)["data"], json!({"triggered": 2}));
    wait_all_settled(port).await;
    let snapshot = parse_json(&get(port, &format!("/api/snapshot/{alpha_id}")).await.1);
    assert_eq!(
        snapshot["data"]["commitCount"], 1,
        "the day's commit counted"
    );
    assert_eq!(snapshot["data"]["totalLines"], 4, "stock updated");
}

#[tokio::test]
async fn scan_all_counts_a_broken_repo_as_failed_without_failing() {
    let (port, _db) = spawn_server().await;
    let repo = create_repo("broken", &[("c1", -1, "10:00", vec![("z.ts", "neuf\n")])]);
    let repo_path = repo.path.to_string_lossy().to_string();
    let body = format!(r#"{{"path":{repo_path:?}, "name":"broken"}}"#);
    let (_, raw) = post_json(port, "/api/projects", &body).await;
    assert_eq!(parse_json(&raw)["ok"], true);
    // SPEC-023: the creation job finishes BEFORE the repo deletion
    // (and before the global scan — free lock).
    wait_all_settled(port).await;

    // The repo disappears: the project stays in the database, its scan fails.
    let gone = repo.path.clone();
    drop(repo);
    assert!(!gone.exists(), "repo deleted");

    // An invalid repo → triggered=1 (SPEC-023: `failed` no longer
    // exists, the failure arrives through `scan.failed`), request
    // still 202.
    let (status, raw) = scan_all_triggered(port, 1).await;
    assert_eq!(
        status, 202,
        "a project's failure doesn't fail the request: {raw}"
    );
    assert_eq!(parse_json(&raw)["data"], json!({"triggered": 1}));
    wait_all_settled(port).await;

    // The project's status reflects the scan error.
    let projects = parse_json(&get(port, "/api/projects").await.1);
    assert_eq!(projects["data"][0]["status"], "error");
}

#[tokio::test]
async fn scan_all_counts_a_project_without_valid_snapshot_as_failed() {
    let (port, _db) = spawn_server().await;
    // Valid git repo but without a commit: no readable HEAD → no
    // valid snapshot → failed (like at creation, error status).
    let repo = create_repo("empty", &[]);
    let repo_path = repo.path.to_string_lossy().to_string();
    let body = format!(r#"{{"path":{repo_path:?}, "name":"empty-repo"}}"#);
    let (status, raw) = post_json(port, "/api/projects", &body).await;
    assert_eq!(status, 201, "{raw}");

    let (status, raw) = scan_all_triggered(port, 1).await;
    assert_eq!(status, 202, "{raw}");
    assert_eq!(parse_json(&raw)["data"], json!({"triggered": 1}));
    wait_all_settled(port).await;
    // The first scan's failure (no valid snapshot) is a project state.
    let projects = parse_json(&get(port, "/api/projects").await.1);
    assert_eq!(projects["data"][0]["status"], "error");
}

#[tokio::test]
async fn scan_all_on_an_empty_base_answers_zero_triggered() {
    let (port, _db) = spawn_server().await;
    let (status, raw) = post_json(port, "/api/scan", "").await;
    assert_eq!(status, 202, "{raw}");
    let outcome = parse_json(&raw);
    assert_eq!(outcome["ok"], true);
    assert_eq!(outcome["data"], json!({"triggered": 0}));
}

#[tokio::test]
async fn scan_all_requires_json_content_type() {
    let (port, _db) = spawn_server().await;
    // Content-Type guard: every mutating route, /api/scan included → 415.
    let (status, raw) = http_request(port, "POST", "/api/scan", None, None, None).await;
    assert_eq!(status, 415, "{raw}");
    assert_eq!(parse_json(&raw)["error"]["code"], "unsupported_media_type");
    // With the explicit charset, the guard passes (202 business response —
    // SPEC-023: {triggered} alone, `failed` is gone).
    let (status, raw) = http_request(
        port,
        "POST",
        "/api/scan",
        None,
        Some("application/json; charset=utf-8"),
        None,
    )
    .await;
    assert_eq!(status, 202, "{raw}");
    assert_eq!(parse_json(&raw)["data"], json!({"triggered": 0}));
}

// ---------------------------------------------------------------------------
// PARALLEL global scan (bounded pool): semantics under concurrency
// ---------------------------------------------------------------------------

/// SSE reader with SHARED state (SPEC-023): like [`read_events_until`],
/// but an atomic flag is set as soon as a `scan.done` is parsed — the
/// test can consult the flag DURING collection (proof "the response
/// goes out before the scan's end"). Collection stops at the predicate.
async fn collect_events_shared(
    port: u16,
    stop: impl Fn(&str, &serde_json::Value) -> bool + Send + Sync + 'static,
) -> (
    tokio::sync::oneshot::Receiver<()>,
    std::sync::Arc<std::sync::atomic::AtomicBool>,
    tokio::sync::oneshot::Receiver<(Vec<(String, serde_json::Value)>, String)>,
) {
    use std::sync::atomic::{AtomicBool, Ordering};
    let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
    let (done_tx, done_rx) = tokio::sync::oneshot::channel();
    let seen_done = std::sync::Arc::new(AtomicBool::new(false));
    let flag = std::sync::Arc::clone(&seen_done);
    tokio::spawn(async move {
        use tokio::io::{AsyncBufReadExt, BufReader};
        let stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .expect("connect events");
        let request =
            "GET /api/events HTTP/1.1\r\nHost: 127.0.0.1\r\nAccept: text/event-stream\r\n\r\n";
        let mut writer = stream;
        use tokio::io::AsyncWriteExt;
        writer.write_all(request.as_bytes()).await.expect("write");
        let mut reader = BufReader::new(writer);
        let mut line = String::new();
        loop {
            reader.read_line(&mut line).await.expect("headers");
            if line == "\r\n" {
                break;
            }
            line.clear();
        }
        let _ = ready_tx.send(());
        let mut events = Vec::new();
        let mut name = String::new();
        let mut data = String::new();
        // SPEC-063 (wave 18): the capture CARRIES ITS END REASON — the
        // caller's failure message names the fate of the connection
        // (eof / read error / the capture cap / the stop predicate)
        // instead of an empty list that concluded from nothing.
        let mut how = String::new();
        let read = async {
            loop {
                let mut line = String::new();
                // SPEC-063: the EOF and the read ERROR are distinguished
                // and reported — a silent unwrap_or(0) would end the
                // capture with no clue (the wave-16 windows failure
                // "scan.done emitted: []").
                match reader.read_line(&mut line).await {
                    Ok(0) => {
                        how = format!("eof after {} event(s)", events.len());
                        eprintln!("collect_events: the SSE stream closed ({how})");
                        break;
                    }
                    Ok(_) => {}
                    Err(error) => {
                        how = format!("read error after {} event(s): {error}", events.len());
                        eprintln!("collect_events: the SSE read FAILED ({how})");
                        break;
                    }
                }
                let line = line.trim_end();
                if let Some(rest) = line.strip_prefix("event: ") {
                    name = rest.to_string();
                } else if let Some(rest) = line.strip_prefix("data: ") {
                    data = rest.to_string();
                } else if line.is_empty() && !name.is_empty() {
                    let parsed: serde_json::Value =
                        serde_json::from_str(&data).unwrap_or(serde_json::Value::Null);
                    if name == "scan.done" {
                        flag.store(true, Ordering::Relaxed);
                    }
                    let stop_now = stop(&name, &parsed);
                    events.push((std::mem::take(&mut name), parsed));
                    if stop_now {
                        how = format!("stop (predicate) after {} event(s)", events.len());
                        break;
                    }
                }
            }
        };
        // SPEC-063 (wave 11 discipline): a timeout carries the partial
        // capture. WAVE 18: the cap was the ONLY SILENT end — it now
        // reports itself (a capture that ends on the cap with 0 events
        // while the job broadcasts scan.started in ms means the job
        // never opened its run — e.g. the POST hit 409 on a lock the
        // settle believed free — or the connection died before any
        // byte: the reason, returned to the caller, names which).
        // Run 50436768941: the cap is 60s — a witness watching a job's
        // END needs the job's whole life AFTER the (now deterministic)
        // start: the disconnect fixture's clone-sleep alone is 10s, the
        // 900-file numstat pass follows, and under the 2-vCPU
        // contention single tests ran past 60s — 20s left less than 2x
        // the sleep. Healthy runs are unaffected: the predicate stops
        // the capture at the event.
        let _ = tokio::time::timeout(Duration::from_secs(60), read).await;
        if how.is_empty() {
            how = format!("the 60s capture cap fired after {} event(s)", events.len());
            eprintln!("collect_events: {how}");
        }
        let _ = done_tx.send((events, how));
    });
    (ready_rx, seen_done, done_rx)
}

/// Raw SSE reader: connects to `/api/events`, signals that
/// the subscription is alive (headers received), then collects the events
/// (`event:` + `data:`) until the predicate (or timeout exceeded).
async fn read_events_until(
    port: u16,
    stop: impl Fn(&str, &serde_json::Value) -> bool + Send + Sync + 'static,
) -> (
    tokio::sync::oneshot::Receiver<()>,
    tokio::sync::oneshot::Receiver<Vec<(String, serde_json::Value)>>,
) {
    let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
    let (done_tx, done_rx) = tokio::sync::oneshot::channel();
    tokio::spawn(async move {
        use tokio::io::{AsyncBufReadExt, BufReader};
        let stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .expect("connect events");
        let request =
            "GET /api/events HTTP/1.1\r\nHost: 127.0.0.1\r\nAccept: text/event-stream\r\n\r\n";
        let mut writer = stream;
        use tokio::io::AsyncWriteExt;
        writer.write_all(request.as_bytes()).await.expect("write");
        let mut reader = BufReader::new(writer);
        // Headers: an SSE stream answers right away (live subscription).
        let mut line = String::new();
        loop {
            reader.read_line(&mut line).await.expect("headers");
            if line == "\r\n" {
                break;
            }
            line.clear();
        }
        let _ = ready_tx.send(());
        // Events: `event:` / `id:` / `data:` triplets separated by an
        // empty line; we stop at the predicate or after 10 s (guard).
        let mut events = Vec::new();
        let mut name = String::new();
        let mut data = String::new();
        let read = async {
            loop {
                let mut line = String::new();
                // SPEC-063: the EOF and the read ERROR are distinguished
                // and reported — a silent unwrap_or(0) would end the
                // capture with no clue (the wave-16 windows failure
                // "scan.done emitted: []").
                match reader.read_line(&mut line).await {
                    Ok(0) => {
                        eprintln!(
                            "collect_events: the SSE stream closed (EOF) after {} event(s)",
                            events.len()
                        );
                        break;
                    }
                    Ok(_) => {}
                    Err(error) => {
                        eprintln!(
                            "collect_events: the SSE read FAILED after {} event(s): {error}",
                            events.len()
                        );
                        break;
                    }
                }
                let line = line.trim_end();
                if let Some(rest) = line.strip_prefix("event: ") {
                    name = rest.to_string();
                } else if let Some(rest) = line.strip_prefix("data: ") {
                    data = rest.to_string();
                } else if line.is_empty() && !name.is_empty() {
                    let parsed: serde_json::Value =
                        serde_json::from_str(&data).unwrap_or(serde_json::Value::Null);
                    let stop_now = stop(&name, &parsed);
                    events.push((std::mem::take(&mut name), parsed));
                    if stop_now {
                        break;
                    }
                }
            }
        };
        // SPEC-063: the cap is GENEROUS (120s — the wave-11
        // discipline): the windows runner scans a 900-file repo in
        // minutes; a timeout carries the partial capture.
        let _ = tokio::time::timeout(Duration::from_secs(120), read).await;
        let _ = done_tx.send(events);
    });
    (ready_rx, done_rx)
}

/// Two simultaneous scans of the SAME project: the global scan holds
/// the project's lock (spotted by its `scan.started` event), the
/// concurrent per-project scan gets `409 scan_in_progress` — only one
/// passes, and the global ends `triggered=3, failed=0` (the pool lost
/// nothing).
#[tokio::test]
async fn scan_global_pool_same_project_two_concurrent_scans_one_wins() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db_path = dir.path().join("nexus.db");
    let store = Store::open(&db_path).await.expect("store");
    let state = AppState::new(store, UiSource::Absent);
    let app = create_router(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let port = listener.local_addr().expect("addr").port();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    // beta is VOLUNTARILY heavy: its scan must stay in flight for the
    // duration of the 409 (51 commits × 8 modified files, real loc
    // read). The names/contents are frozen as `&'static str` (Box::leak
    // — disposable, test lifetime).
    let mut heavy: Vec<CommitSpec<'static>> = Vec::new();
    for day in -50_i64..=0 {
        let files: Vec<(&'static str, &'static str)> = (0..8)
            .map(|file| {
                let name: &'static str = Box::leak(format!("f{file}.ts").into_boxed_str());
                let body: &'static str =
                    Box::leak(format!("one\ntwo\nthree\n{day}-{file}\n").into_boxed_str());
                (name, body)
            })
            .collect();
        heavy.push(("h", day, "10:00", files));
    }
    let alpha = create_repo("alpha", &[("a1", -1, "10:00", vec![("x.ts", "one\n")])]);
    let beta = create_repo("beta", &heavy);
    let gamma = create_repo("gamma", &[("g1", -1, "10:00", vec![("y.ts", "deux\n")])]);
    for (name, path) in [
        ("alpha", &alpha.path),
        ("beta", &beta.path),
        ("gamma", &gamma.path),
    ] {
        let body = format!(
            r#"{{"path":{:?}, "name":{name:?}}}"#,
            path.to_string_lossy()
        );
        let (status, raw) = post_json(port, "/api/projects", &body).await;
        assert_eq!(status, 201, "{raw}");
    }
    // SPEC-023: the creation jobs finish before the global scan
    // (free locks, exact triggered).
    wait_all_settled(port).await;
    let projects = parse_json(&get(port, "/api/projects").await.1);
    let ids: Vec<String> = projects["data"]
        .as_array()
        .expect("projects")
        .iter()
        .map(|project| project["id"].as_str().expect("id").to_string())
        .collect();
    assert_eq!(ids.len(), 3);
    let beta_id = ids[1].clone();

    // SSE reader first (subscription alive BEFORE the trigger).
    let (ready, events) = read_events_until(port, {
        let beta_id = beta_id.clone();
        move |name, data| name == "scan.started" && data["project_id"] == beta_id.as_str()
    })
    .await;
    ready.await.expect("SSE ready");

    // The global scan goes out (SPEC-023: immediate 202 — the jobs live
    // detached); beta's `scan.started` event witnesses that its job
    // holds the lock.
    let global = tokio::spawn(async move { scan_all_triggered(port, 3).await });
    let seen = events.await.expect("events");
    assert!(
        seen.iter()
            .any(|(name, data)| name == "scan.started" && data["project_id"] == beta_id.as_str()),
        "beta's scan.started missing: {seen:?}"
    );

    // Meanwhile, the SECOND scan of the same project → 409.
    let (status, raw) = post_json(port, &format!("/api/projects/{beta_id}/scan"), "").await;
    assert_eq!(status, 409, "{raw}");
    assert_eq!(parse_json(&raw)["error"]["code"], "scan_in_progress");

    // The global trigger counted the three projects (the jobs
    // run detached) — SPEC-023: {triggered} alone.
    let (status, raw) = global.await.expect("global task");
    assert_eq!(status, 202, "{raw}");
    assert_eq!(parse_json(&raw)["data"], json!({"triggered": 3}));

    // The race over (all jobs closed), the lock released: a
    // scan becomes possible again — 202 + issue through the project state.
    // The END-OF-RACE 409 (the wave job's lock tail) is tolerated, and
    // the settle is guarded by the run's creation: a stale settle would
    // read the wave's `ok` while the fresh scan is `running` (the msrv
    // red of run 50434595696 is this exact shape).
    wait_all_settled(port).await;
    let runs_before = run_count(&db_path, &beta_id).await;
    scan_accepted(port, &beta_id).await;
    wait_run_created(&db_path, &beta_id, runs_before).await;
    wait_project_settled(port, &beta_id).await;
    let (_, raw) = get(port, &format!("/api/projects/{beta_id}")).await;
    assert_eq!(parse_json(&raw)["data"]["status"], "ok", "{raw}");
}

/// A failing project (`repo missing`) in the middle of a global scan
/// doesn't block the others: `triggered=3` (SPEC-023: `failed` is no
/// longer in the response), 202 request, and the SSE events carry the
/// RIGHT `project_id` — exactly one `scan.failed` for the broken
/// project (`repo missing` message), one `scan.done` for each of the
/// two others, no `scan.done` for the broken one.
#[tokio::test]
async fn scan_global_pool_failed_project_does_not_stop_others_and_sse_ids_are_correct() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db_path = dir.path().join("nexus.db");
    let store = Store::open(&db_path).await.expect("store");
    let state = AppState::new(store, UiSource::Absent);
    let app = create_router(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let port = listener.local_addr().expect("addr").port();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let alpha = create_repo("alpha", &[("a1", -1, "10:00", vec![("x.ts", "one\n")])]);
    let beta = create_repo("beta", &[("b1", -1, "10:00", vec![("y.ts", "deux\n")])]);
    let gamma = create_repo("gamma", &[("g1", -1, "10:00", vec![("z.ts", "trois\n")])]);
    for (name, path) in [
        ("alpha", &alpha.path),
        ("beta", &beta.path),
        ("gamma", &gamma.path),
    ] {
        let body = format!(
            r#"{{"path":{:?}, "name":{name:?}}}"#,
            path.to_string_lossy()
        );
        let (status, raw) = post_json(port, "/api/projects", &body).await;
        assert_eq!(status, 201, "{raw}");
    }
    // SPEC-023: the creation jobs finish before the global scan
    // (free locks, exact triggered).
    wait_all_settled(port).await;
    let projects = parse_json(&get(port, "/api/projects").await.1);
    let ids: Vec<String> = projects["data"]
        .as_array()
        .expect("projects")
        .iter()
        .map(|project| project["id"].as_str().expect("id").to_string())
        .collect();
    let beta_id = ids[1].clone();

    // The beta repo disappears: its scan must fail alone.
    let beta_path = beta.path.clone();
    drop(beta);
    assert!(!beta_path.exists(), "beta repo deleted");

    // SSE reader: stops when all THREE projects have finished
    // (done or failed) — full capture of the parallel round.
    let terminations = std::sync::atomic::AtomicUsize::new(0);
    let (ready, events) = read_events_until(port, move |name, data| {
        let is_end =
            (name == "scan.done" || name == "scan.failed") && data["project_id"].is_string();
        if is_end {
            terminations.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        terminations.load(std::sync::atomic::Ordering::Relaxed) >= 3
    })
    .await;
    ready.await.expect("SSE ready");
    let global = tokio::spawn(async move { scan_all_triggered(port, 3).await });
    let seen = events.await.expect("events");
    let done_or_failed = seen
        .iter()
        .filter(|(name, _)| name == "scan.done" || name == "scan.failed")
        .count();
    assert!(
        done_or_failed >= 3,
        "3 scan ends expected (done/failed), got: {done_or_failed} — {seen:?}"
    );

    let (status, raw) = global.await.expect("global task");
    // SPEC-023: the 202 response doesn't know the issues — `failed` is
    // gone, beta's failure arrives through `scan.failed` (below).
    assert_eq!(
        status, 202,
        "a project's failure doesn't fail the request: {raw}"
    );
    assert_eq!(parse_json(&raw)["data"], json!({"triggered": 3}));

    // The SSE `project_id`s are correct: exactly one failed for beta
    // (`repo missing`), one done per live project, no done for beta, and
    // NO scan event outside the three known ids.
    let failures: Vec<_> = seen
        .iter()
        .filter(|(name, _)| name == "scan.failed")
        .collect();
    assert_eq!(failures.len(), 1, "a single scan.failed: {seen:?}");
    assert_eq!(failures[0].1["project_id"], beta_id.as_str());
    assert!(
        failures[0].1["error"]
            .as_str()
            .expect("error")
            .contains("repo missing"),
        "expected taxonomy message: {:?}",
        failures[0].1["error"]
    );
    for (name, data) in &seen {
        let id = data["project_id"].as_str().expect("project_id");
        assert!(
            ids.contains(&id.to_string()),
            "unknown SSE project_id {id} ({name}): {seen:?}"
        );
    }
    let dones: usize = seen
        .iter()
        .filter(|(name, data)| name == "scan.done" && data["project_id"] == beta_id.as_str())
        .count();
    assert_eq!(dones, 0, "no scan.done for the broken project: {seen:?}");
    for other in [ids[0].as_str(), ids[2].as_str()] {
        let count = seen
            .iter()
            .filter(|(name, data)| name == "scan.done" && data["project_id"] == other)
            .count();
        assert_eq!(count, 1, "exactly one scan.done for {other}: {seen:?}");
    }
    // The broken project carries the error status, the others stay ok.
    let projects = parse_json(&get(port, "/api/projects").await.1);
    for project in projects["data"].as_array().expect("projects") {
        let expected = if project["id"] == beta_id.as_str() {
            "error"
        } else {
            "ok"
        };
        assert_eq!(project["status"], expected, "{project}");
    }
}

/// Two global passes in a row: no duplicated snapshot — the
/// business responses (per-project snapshot + global summary) are
/// STRICTLY identical between pass 1 and pass 2, `triggered=2`
/// exact on both rounds (SPEC-023: detached jobs, issues through SSE).
#[tokio::test]
async fn scan_global_pool_two_passes_do_not_duplicate_snapshots() {
    let (port, _db) = spawn_server().await;
    let alpha = create_repo(
        "alpha",
        &[
            ("a1", -2, "10:00", vec![("x.ts", "one\ntwo\n")]),
            ("a2", -1, "11:00", vec![("x.ts", "one\ntwo\nthree\n")]),
        ],
    );
    let beta = create_repo("beta", &[("b1", -1, "10:00", vec![("y.ts", "quatre\n")])]);
    for (name, path) in [("alpha", &alpha.path), ("beta", &beta.path)] {
        let body = format!(
            r#"{{"path":{:?}, "name":{name:?}}}"#,
            path.to_string_lossy()
        );
        let (status, raw) = post_json(port, "/api/projects", &body).await;
        assert_eq!(status, 201, "{raw}");
    }
    // SPEC-023: the creation jobs finish before the passes.
    wait_all_settled(port).await;
    let projects = parse_json(&get(port, "/api/projects").await.1);
    let ids: Vec<String> = projects["data"]
        .as_array()
        .expect("projects")
        .iter()
        .map(|project| project["id"].as_str().expect("id").to_string())
        .collect();

    let mut passes = Vec::new();
    for pass in 0..2 {
        let (status, raw) = scan_all_triggered(port, 2).await;
        assert_eq!(status, 202, "pass {pass}: {raw}");
        assert_eq!(
            parse_json(&raw)["data"],
            json!({"triggered": 2}),
            "pass {pass} (SPEC-023: triggered alone)"
        );
        // SPEC-023: the jobs run detached — the business views are
        // read at the END of the pass.
        wait_all_settled(port).await;
        let mut views = Vec::new();
        for id in &ids {
            let (_, raw) = get(port, &format!("/api/snapshot/{id}")).await;
            views.push(raw);
        }
        let (_, raw) = get(port, "/api/summary?days=30").await;
        views.push(raw);
        passes.push(views);
    }
    // The business views are STRICTLY identical between the two passes —
    // EXCEPT `createdAt`: it is the timestamp of the day row's REWRITE
    // (each pass rewrites), not a business datum. Two passes overlapping
    // a second change carry distinct `createdAt`s for identical views —
    // the raw comparison failed by ±1 s under load (observed flake,
    // normalized comparison here).
    let normalize = |views: &[String]| -> Vec<serde_json::Value> {
        views
            .iter()
            .map(|raw| {
                let mut value = parse_json(raw);
                if let Some(data) = value["data"].as_object_mut() {
                    data.remove("createdAt");
                }
                value
            })
            .collect()
    };
    assert_eq!(
        normalize(&passes[0]),
        normalize(&passes[1]),
        "the business views are identical after two passes (no duplication)"
    );
    // And the stock is indeed the repos', not a sum of passes:
    // alpha (no commit today, last stock "one two three");
    // each pass doesn't REWRITE, it reconciles.
    let snapshot = parse_json(&passes[1][0]);
    assert_eq!(snapshot["data"]["commitCount"], 0, "no commit today");
    assert_eq!(
        snapshot["data"]["totalLines"], 3,
        "alpha stock = last snapshot"
    );
    let snapshot = parse_json(&passes[1][1]);
    assert_eq!(
        snapshot["data"]["totalLines"], 1,
        "beta stock = last snapshot"
    );
}

/// The global scan pool BOUNDS the jobs (SPEC-023 §5, fixed defect:
/// the permit must never be limited to the launch). Twelve heavy
/// projects, an SSE reader subscribed BEFORE the trigger: on the ORDER
/// of the events — each `scan.started` opens a job, each
/// `scan.done`/`scan.failed` closes it — the number of IN-FLIGHT jobs
/// never exceeds the pool width (`SCAN_PARALLELISM`, 4 — frozen HERE:
/// changing the constant server-side must go through this test), and
/// the bound is really reached (the test has teeth: the historical
/// defect went up to 12). The request itself stays immediate (202 from
/// the launch burst on).
#[tokio::test]
async fn scan_global_pool_bounds_concurrent_jobs_to_scan_parallelism() {
    /// The server-side pool width (`SCAN_PARALLELISM` in
    /// `crates/api/src/handlers.rs`, not exported) — frozen here so
    /// that any change of the constant goes back through this test.
    const POOL_LIMIT: usize = 4;
    let dir = tempfile::tempdir().expect("tempdir");
    let db_path = dir.path().join("nexus.db");
    let store = Store::open(&db_path).await.expect("store");
    let state = AppState::new(store, UiSource::Absent);
    let app = create_router(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let port = listener.local_addr().expect("addr").port();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    // Twelve repos: enough tracked files for a scan to cost at
    // least one second (git log + wc per file) — the window where
    // the ORDER of the events decides must survive the scheduling
    // shifts of the container (73 tests in parallel, SPEC-033):
    // four `started` always precede the first `done`. Also
    // names/contents frozen (`Box::leak`, test lifetime).
    const POOL_PROJECTS: usize = 12;
    let mut repos = Vec::new();
    for index in 0..POOL_PROJECTS {
        let name: &'static str = Box::leak(format!("pool-{index:02}").into_boxed_str());
        let mut files: Vec<(&'static str, &'static str)> = Vec::new();
        for file in 0..600 {
            let file_name: &'static str = Box::leak(format!("f{file:02}.ts").into_boxed_str());
            let body: &'static str =
                Box::leak(format!("one\ntwo\nthree\n{index}-{file}\n").into_boxed_str());
            files.push((file_name, body));
        }
        let files: Vec<(&'static str, &'static str)> =
            files.into_iter().chain([("z.ts", "fin\n")]).collect();
        repos.push(create_repo(name, &[("init", -1, "10:00", files)]));
    }
    for repo in &repos {
        let body = format!(
            r#"{{"path":{:?}, "name":{:?}}}"#,
            repo.path.to_string_lossy(),
            repo.path
                .file_name()
                .and_then(|n| n.to_str())
                .expect("repo name")
        );
        let (status, raw) = post_json(port, "/api/projects", &body).await;
        assert_eq!(status, 201, "{raw}");
    }
    // The CREATION jobs (outside the pool: one job per project) finish
    // before the global scan — free locks, exact triggered.
    wait_all_settled(port).await;
    let projects = parse_json(&get(port, "/api/projects").await.1);
    let ids: Vec<String> = projects["data"]
        .as_array()
        .expect("projects")
        .iter()
        .map(|project| project["id"].as_str().expect("id").to_string())
        .collect();
    assert_eq!(ids.len(), POOL_PROJECTS);
    // SPEC-063 (wave 15): the SETTLED state is re-checked PER PROJECT
    // before the trigger — the windows runner's creation scans ran
    // past the aggregate settle in the CI capture (the projects were
    // still `running` at the trigger: triggered 0, honestly answered).
    for id in &ids {
        wait_project_settled(port, id).await;
    }

    // SSE reader subscribed BEFORE the trigger: it notes EVERY event
    // and stops when the twelve jobs are closed (done or failed).
    let settled = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let stop = {
        let settled = settled.clone();
        move |name: &str, _data: &serde_json::Value| -> bool {
            if name == "scan.done" || name == "scan.failed" {
                settled.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            settled.load(std::sync::atomic::Ordering::Relaxed) >= POOL_PROJECTS
        }
    };
    let (ready, events) = read_events_until(port, stop).await;
    ready.await.expect("SSE ready");

    // ONE request, twelve lockable projects: immediate 202 and
    // exact triggered (no project skipped).
    let started = std::time::Instant::now();
    let (status, raw) = scan_all_triggered(port, POOL_PROJECTS as u64).await;
    assert_eq!(status, 202, "{raw}");
    assert_eq!(
        parse_json(&raw)["data"],
        json!({"triggered": POOL_PROJECTS})
    );
    // The response goes out before the jobs end: the launch burst is
    // milliseconds, three batches of four scans take longer.
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "the 202 must stay immediate (received in {:?})",
        started.elapsed()
    );

    let seen = events.await.expect("events");
    let done_count = seen
        .iter()
        .filter(|(name, _)| name == "scan.done" || name == "scan.failed")
        .count();
    assert_eq!(
        done_count, POOL_PROJECTS,
        "each job closed its run: {seen:?}"
    );
    let started_events = seen
        .iter()
        .filter(|(name, _)| name == "scan.started")
        .count();
    assert_eq!(started_events, POOL_PROJECTS, "each job started: {seen:?}");

    // THE INVARIANT: on any prefix of the SSE order, in flight =
    // started − closed ≤ SCAN_PARALLELISM. The permit lives the whole
    // job: the 5th `scan.started` cannot precede any
    // `scan.done`/`scan.failed`. (Fixed defect: the permit released at
    // launch — the 12 `started` preceded the first `done`.)
    let mut in_flight = 0_usize;
    let mut max_in_flight = 0_usize;
    for (name, _) in &seen {
        match name.as_str() {
            "scan.started" => in_flight += 1,
            "scan.done" | "scan.failed" => in_flight = in_flight.saturating_sub(1),
            _ => {}
        }
        max_in_flight = max_in_flight.max(in_flight);
    }
    assert!(
        max_in_flight <= POOL_LIMIT,
        "at most {POOL_LIMIT} simultaneous scans (SSE ordering): {max_in_flight}"
    );
    assert_eq!(
        max_in_flight, POOL_LIMIT,
        "the pool is really filled (the test would detect a too-small pool)"
    );

    // The twelve projects finish ok (natural issues through the SSE).
    wait_all_settled(port).await;
    let projects = parse_json(&get(port, "/api/projects").await.1);
    for project in projects["data"].as_array().expect("projects") {
        assert_eq!(
            project["status"], "ok",
            "project {}: {project}",
            project["id"]
        );
    }
}

// ---------------------------------------------------------------------------
// Legacy filters of the commits endpoints: q / author / project (SPEC-005)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn commit_endpoints_honor_legacy_q_author_project_filters() {
    let (port, db) = spawn_server().await;

    // Two repos, two authors: `q` filters the message, `author` the author,
    // both as case-insensitive substring (legacy semantics).
    let _alpha = create_repo_for(
        "Ada Lovelace",
        "ada@example.com",
        "alpha",
        &[
            (
                "Add parser module",
                -2,
                "10:00",
                vec![("src/parser.ts", "export const p = 1;\n")],
            ),
            (
                "Fix boundary bug",
                -1,
                "11:00",
                vec![("src/bug.ts", "export const b = 2;\n")],
            ),
            (
                "chore: cleanup",
                0,
                "12:00",
                vec![("src/cleanup.ts", "export const c = 3;\n")],
            ),
        ],
    );
    let _beta = create_repo_for(
        "Grace Hopper",
        "grace@example.com",
        "beta",
        &[
            (
                "Add parser tests",
                -1,
                "10:00",
                vec![("tests/parser.ts", "export const t = 1;\n")],
            ),
            ("Update readme", 0, "11:00", vec![("README.md", "# beta\n")]),
        ],
    );

    // The imported projects carry a `legacy_id` (`project_N`) that
    // `POST /api/projects` never sets: direct insertion via a
    // second handle on the same SQLite database, then SYNCHRONOUS scan
    // through the API (`POST /api/projects/:id/scan`).
    let store = Store::open(&db)
        .await
        .expect("second handle on the database");
    let new_project = |legacy_id: &str, name: &str, path: &Path| nexus_store::models::NewProject {
        legacy_id: Some(legacy_id.to_string()),
        name: name.to_string(),
        path: path.to_string_lossy().to_string(),
        source_kind: nexus_store::models::SourceKind::Local,
        github_owner: None,
        github_repo: None,
        github_ref: None,
        tests_globs: vec!["tests/**".to_string()],
        blacklist: Vec::new(),
        roadmap_globs: vec!["ROADMAP.md".to_string()],
        color: None,
        timezone: "Europe/Paris".to_string(),
        status: nexus_store::models::ProjectStatus::Ok,
        error: None,
        imported_until: None,
        keep_offline: false,
    };
    let alpha_id = store
        .upsert_project(
            &new_project("project_1", "alpha", &_alpha.path),
            "2026-01-01T00:00:00+01:00",
        )
        .await
        .expect("upsert alpha");
    let beta_id = store
        .upsert_project(
            &new_project("project_2", "beta", &_beta.path),
            "2026-01-01T00:00:00+01:00",
        )
        .await
        .expect("upsert beta");
    for id in [alpha_id, beta_id] {
        // SPEC-023: 202 + wait for the detached job's close.
        // SPEC-033: the projects are SEEDED in the store with the
        // `ok` status — wait_project_settled would return before the
        // job even starts. First wait for the run's creation (it is
        // written at job start), then the usual settling.
        let runs_before = store
            .scan_runs_for_project(id)
            .await
            .expect("runs before scan")
            .len();
        let (status, _) = post_json(port, &format!("/api/projects/{id}/scan"), "").await;
        assert_eq!(status, 202, "scan {id}");
        let run_deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        loop {
            let grew = store.scan_runs_for_project(id).await.expect("runs").len() > runs_before;
            if grew {
                break;
            }
            assert!(
                tokio::time::Instant::now() < run_deadline,
                "the scan {id} run was never created"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        wait_project_settled(port, &id.to_string()).await;
    }
    let alpha = alpha_id.to_string();

    // --- Without filter: unchanged responses (golden keys/types) ---
    let golden_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/parity/golden");
    let golden = |name: &str| -> serde_json::Value {
        serde_json::from_str(&std::fs::read_to_string(golden_dir.join(name)).expect("golden file"))
            .expect("golden JSON")
    };
    let (_, raw) = get(
        port,
        &format!("/api/projects/{alpha}/commits?days=30&limit=200"),
    )
    .await;
    let baseline_project = parse_json(&raw);
    assert_same_shape(
        &golden("basic.30.json")["responses"]["commits:basic"],
        &baseline_project,
        "commits (unfiltered)",
    );
    assert_eq!(baseline_project["data"]["pagination"]["total"], 3);
    let (_, raw) = get(port, "/api/commits?days=30&limit=200").await;
    let baseline_global = parse_json(&raw);
    assert_same_shape(
        &golden("all-projects.30.json")["responses"]["globalCommits"],
        &baseline_global,
        "globalCommits (unfiltered)",
    );
    assert_eq!(baseline_global["data"]["pagination"]["total"], 5);

    // --- q: message substring, case ignored on both sides ---
    let (_, raw) = get(port, "/api/commits?days=30&limit=200&q=parser").await;
    let filtered = parse_json(&raw);
    let messages: Vec<&str> = filtered["data"]["commits"]
        .as_array()
        .expect("commits")
        .iter()
        .map(|line| line["message"].as_str().expect("message"))
        .collect();
    assert_eq!(messages, ["Add parser tests", "Add parser module"]);
    assert_eq!(filtered["data"]["pagination"]["total"], 2);
    assert_eq!(filtered["data"]["pagination"]["pages"], 1);
    let (_, raw) = get(port, "/api/commits?days=30&limit=200&q=ADD").await;
    let filtered = parse_json(&raw);
    assert_eq!(
        filtered["data"]["pagination"]["total"], 2,
        "case ignored (q=ADD vs \"Add …\")"
    );

    // total and pages carry the FILTERED set: pagination after filter.
    let (_, raw) = get(port, "/api/commits?days=30&limit=1&page=2&q=add").await;
    let filtered = parse_json(&raw);
    assert_eq!(
        filtered["data"]["pagination"],
        json!({"page": 2, "limit": 1, "total": 2, "pages": 2})
    );
    assert_eq!(
        filtered["data"]["commits"][0]["message"],
        "Add parser module"
    );

    // --- authors: the list stays UNfiltered, all times together ---
    assert_eq!(
        filtered["data"]["authors"],
        json!(["Ada Lovelace", "Grace Hopper"])
    );
    let (_, raw) = get(port, "/api/commits?days=30&limit=200&q=zzz-no-match").await;
    let filtered = parse_json(&raw);
    assert_eq!(filtered["data"]["pagination"]["total"], 0);
    assert_eq!(filtered["data"]["pagination"]["pages"], 0);
    assert_eq!(
        filtered["data"]["authors"],
        json!(["Ada Lovelace", "Grace Hopper"]),
        "authors unfiltered even when the search returns nothing"
    );

    // --- author: author substring, case ignored ---
    let (_, raw) = get(port, "/api/commits?days=30&limit=200&author=grace").await;
    let filtered = parse_json(&raw);
    assert_eq!(filtered["data"]["pagination"]["total"], 2);
    let (_, raw) = get(port, "/api/commits?days=30&limit=200&author=LOVELACE").await;
    let filtered = parse_json(&raw);
    assert_eq!(filtered["data"]["pagination"]["total"], 3, "case ignored");
    assert_eq!(
        filtered["data"]["authors"],
        json!(["Ada Lovelace", "Grace Hopper"])
    );

    // --- q + author combination (logical AND) ---
    let (_, raw) = get(port, "/api/commits?days=30&limit=200&q=add&author=hopper").await;
    let filtered = parse_json(&raw);
    assert_eq!(filtered["data"]["pagination"]["total"], 1);
    assert_eq!(
        filtered["data"]["commits"][0]["message"],
        "Add parser tests"
    );
    let (_, raw) = get(port, "/api/commits?days=30&limit=200&q=parser&author=ada").await;
    let filtered = parse_json(&raw);
    assert_eq!(filtered["data"]["pagination"]["total"], 1);
    assert_eq!(
        filtered["data"]["commits"][0]["message"],
        "Add parser module"
    );

    // --- global endpoint: project= by internal id AND by legacy_id ---
    for project in [alpha.as_str(), "project_1"] {
        let (_, raw) = get(
            port,
            &format!("/api/commits?days=30&limit=200&project={project}"),
        )
        .await;
        let filtered = parse_json(&raw);
        assert_eq!(
            filtered["data"]["pagination"]["total"], 3,
            "project={project}"
        );
        assert!(
            filtered["data"]["commits"]
                .as_array()
                .expect("commits")
                .iter()
                .all(|line| line["project_id"] == alpha),
            "project={project}: alpha's commits only"
        );
    }
    // project + q combination.
    let (_, raw) = get(
        port,
        "/api/commits?days=30&limit=200&project=project_1&q=cleanup",
    )
    .await;
    let filtered = parse_json(&raw);
    assert_eq!(filtered["data"]["pagination"]["total"], 1);
    assert_eq!(filtered["data"]["commits"][0]["message"], "chore: cleanup");
    // No-match id: empty list (no error), authors intact.
    let (_, raw) = get(port, "/api/commits?days=30&limit=200&project=project_999").await;
    let filtered = parse_json(&raw);
    assert_eq!(filtered["data"]["pagination"]["total"], 0);
    assert_eq!(filtered["data"]["pagination"]["pages"], 0);
    assert_eq!(
        filtered["data"]["commits"]
            .as_array()
            .expect("commits")
            .len(),
        0
    );
    assert_eq!(
        filtered["data"]["authors"],
        json!(["Ada Lovelace", "Grace Hopper"])
    );

    // --- project endpoint: same filters, daily_counts UNfiltered ---
    let (_, raw) = get(
        port,
        &format!("/api/projects/{alpha}/commits?days=30&limit=200&q=ADD"),
    )
    .await;
    let filtered = parse_json(&raw);
    assert_eq!(filtered["data"]["pagination"]["total"], 1);
    assert_eq!(
        filtered["data"]["commits"][0]["message"],
        "Add parser module"
    );
    assert_eq!(
        filtered["data"]["daily_counts"], baseline_project["data"]["daily_counts"],
        "daily_counts stays unfiltered (separate getDailyCommitCounts, legacy)"
    );
    let (_, raw) = get(
        port,
        &format!("/api/projects/{alpha}/commits?days=30&limit=200&author=ada"),
    )
    .await;
    let filtered = parse_json(&raw);
    assert_eq!(filtered["data"]["pagination"]["total"], 3);
    let (_, raw) = get(
        port,
        &format!("/api/projects/{alpha}/commits?days=30&limit=200&q=cleanup&author=hopper"),
    )
    .await;
    let filtered = parse_json(&raw);
    assert_eq!(filtered["data"]["pagination"]["total"], 0, "logical AND");
    assert_eq!(
        filtered["data"]["authors"],
        json!(["Ada Lovelace"]),
        "project authors: the project's distinct list, unfiltered"
    );
}

// ---------------------------------------------------------------------------
// SPEC-007 — project management: creation/edition/deletion, legacy import
// ---------------------------------------------------------------------------

/// Creates a project through the API and returns (id, raw response).
async fn create_project_ok(port: u16, path: &str, name: &str) -> (String, String) {
    let body = format!(r#"{{"path":{path:?}, "name":{name:?}}}"#);
    let (status, raw) = post_json(port, "/api/projects", &body).await;
    assert_eq!(status, 201, "creation expected 201: {raw}");
    let id = parse_json(&raw)["data"]["id"]
        .as_str()
        .expect("string id")
        .to_string();
    wait_project_settled(port, &id).await;
    (id, raw)
}

/// An INCREASING dated repo with a real checkout (SPEC-024): unlike
/// [`create_big_repo`] (inverted dates — accepted artifact, its tests
/// only look at the events), this one produces non-empty METRICS
/// — git's `--since/--until` traversal works, and `reset --hard`
/// populates the index and the disk (the day's wc counts lines).
fn create_dated_repo(name: &str, commits: usize) -> FixtureRepo {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join(name);
    std::fs::create_dir_all(&path).expect("mkdir");
    git(&path, &["init", "-b", "main"]);
    let paris = chrono_tz::Europe::Paris;
    let today = chrono::Utc::now().with_timezone(&paris).date_naive();
    let mut stream = String::new();
    for i in 0..commits {
        // INCREASING dates: the first commit is the oldest (today −
        // 29 d), the last is today's tip — a real repo.
        let day = today
            - chrono::Duration::days(
                i64::try_from(commits.saturating_sub(1).saturating_sub(i) % 30).unwrap_or(0),
            );
        let noon = day
            .and_hms_opt(12, 0, 0)
            .expect("noon")
            .and_local_timezone(paris)
            .single()
            .expect("paris noon")
            .timestamp();
        let message = format!("commit {i}\n");
        let content = format!("line {i} one\ntwo\nthree\n");
        stream.push_str("commit refs/heads/main\n");
        stream.push_str(&format!("mark :{i}\n"));
        stream.push_str(&format!(
            "committer Ada Lovelace <ada@example.com> {noon} +0100\n"
        ));
        stream.push_str(&format!("data {}\n{message}", message.len()));
        stream.push_str("M 644 inline src/f.ts\n");
        stream.push_str(&format!("data {}\n{content}", content.len()));
    }
    let output = std::process::Command::new("git")
        .args(["fast-import", "--quiet"])
        .current_dir(&path)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .and_then(|mut child| {
            use std::io::Write;
            child
                .stdin
                .as_mut()
                .expect("stdin")
                .write_all(stream.as_bytes())
                .expect("fast-import input");
            child.wait()
        })
        .expect("git fast-import");
    assert!(output.success(), "fast-import failed");
    // Populates the INDEX and the disk: fast-import only writes objects
    // and refs — the day's wc reads the index (`ls-files`) and the disk.
    git(&path, &["reset", "--hard", "--quiet"]);
    FixtureRepo { dir, path }
}

/// A repo whose scan lasts LONG enough to observe the
/// `running` state after the response: many commits (fast-import, dated
/// over the last 30 days) — the numstat window covers the whole
/// history, the `log` pass then takes tens of milliseconds
/// instead of the ~5 ms of a 3-commit repo.
fn create_big_repo(name: &str, commits: usize) -> FixtureRepo {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join(name);
    std::fs::create_dir_all(&path).expect("mkdir");
    git(&path, &["init", "-b", "main"]);
    // Raw dates (epoch): Paris noon over the last 30 days — the
    // numstat window covers a whole month of work.
    let paris = chrono_tz::Europe::Paris;
    let mut stream = String::new();
    for i in 0..commits {
        let day = chrono::Utc::now().with_timezone(&paris).date_naive()
            - chrono::Duration::days(i64::try_from(i % 30).unwrap_or(0));
        let noon = day
            .and_hms_opt(12, 0, 0)
            .expect("noon")
            .and_local_timezone(paris)
            .single()
            .expect("paris noon")
            .timestamp();
        let message = format!("commit {i}\n");
        let content = format!("line {i} one\ntwo\nthree\n");
        stream.push_str("commit refs/heads/main\n");
        stream.push_str(&format!("mark :{i}\n"));
        stream.push_str(&format!(
            "committer Ada Lovelace <ada@example.com> {noon} +0100\n"
        ));
        stream.push_str(&format!("data {}\n{message}", message.len()));
        stream.push_str("M 644 inline src/f.ts\n");
        stream.push_str(&format!("data {}\n{content}", content.len()));
    }
    let input = stream;
    let output = std::process::Command::new("git")
        .args(["fast-import", "--quiet"])
        .current_dir(&path)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .and_then(|mut child| {
            use std::io::Write;
            child
                .stdin
                .as_mut()
                .expect("stdin")
                .write_all(input.as_bytes())
                .expect("fast-import input");
            child.wait()
        })
        .expect("git fast-import");
    assert!(output.success(), "fast-import failed");
    FixtureRepo { dir, path }
}

/// Adds ONE commit at the current tip (incremental fast-import: `from
/// <tip>^0` attaches to the existing parent) — used to make a rescan
/// COLD (changed sha) for the firing-window tests.
fn append_commit(work: &Path, message: &str, content: &str) {
    let noon = chrono::Utc::now().timestamp();
    let message_line = format!("{message}\n");
    let mut stream = String::new();
    stream.push_str("commit refs/heads/main\n");
    stream.push_str(&format!(
        "committer Ada Lovelace <ada@example.com> {noon} +0100\n"
    ));
    stream.push_str(&format!("data {}\n{message_line}", message_line.len()));
    stream.push_str("from refs/heads/main^0\n");
    stream.push_str("M 644 inline src/f.ts\n");
    stream.push_str(&format!("data {}\n{content}", content.len()));
    run_fast_import(work, &stream);
}

/// Pushes the working repo's main branch to the bare upstream (the
/// sha seen by ls-remote changes → the rescan does NOT take the hot path).
fn push_bare(work: &Path, upstream: &Path) {
    let out = std::process::Command::new("git")
        .args(["push", "-q", &upstream.to_string_lossy(), "main"])
        .current_dir(work)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .expect("git push");
    assert!(
        out.status.success(),
        "push to the upstream: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn run_fast_import(work: &Path, input: &str) {
    let output = std::process::Command::new("git")
        .args(["fast-import", "--quiet"])
        .current_dir(work)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .and_then(|mut child| {
            use std::io::Write;
            child
                .stdin
                .as_mut()
                .expect("stdin")
                .write_all(input.as_bytes())
                .expect("fast-import input");
            child.wait()
        })
        .expect("git fast-import");
    assert!(output.success(), "fast-import failed");
}

#[tokio::test]
async fn create_project_is_visible_immediately_and_scan_completes_via_sse() {
    let (port, _db) = spawn_server().await;
    // A repo big enough that the "running" firing window is
    // really observable after the response.
    let repo = create_big_repo("visible", 900);

    // SSE reader connected BEFORE creation: the scan's issue arrives
    // through it (SPEC-023: SSE is the only channel). No
    // stop predicate: the first round finishes sooner or later (900-commit
    // repo), the seen_done flag serves the order proof.
    let (ready, seen_done, events) =
        collect_events_shared(port, |name, _| name == "scan.done").await;
    ready.await.expect("SSE ready");

    let repo_path = repo.path.to_string_lossy().to_string();
    let body = format!(r#"{{"path":{repo_path:?}, "name":"visible"}}"#);
    let (status, raw) = post_json(port, "/api/projects", &body).await;
    // Exact shape: {ok:true, data:{id}} — 201, IMMEDIATE response.
    assert_eq!(status, 201, "{raw}");
    let created = parse_json(&raw);
    assert_eq!(created["ok"], true);
    assert!(created["data"]["id"].is_string(), "id = string: {raw}");
    let id = created["data"]["id"].as_str().expect("id").to_string();
    assert!(
        !seen_done.load(std::sync::atomic::Ordering::Relaxed),
        "the 201 response arrived while the run was still running"
    );

    // The list shows `running` from the POST on (INSERT as `running` —
    // the hydration channel: no page depends on an SSE replay).
    let (_, raw) = get(port, "/api/projects").await;
    let response = parse_json(&raw);
    let projects = response["data"].as_array().expect("projects");
    assert_eq!(projects.len(), 1);
    assert_eq!(projects[0]["id"], id.as_str());
    assert_eq!(
        projects[0]["status"],
        "running",
        "{}",
        serde_json::to_string(&response).unwrap_or_default()
    );

    // The scan's issue arrives through the SSE (scan.done), the project
    // flips to `ok` — without reload, without polling.
    let seen = tokio::time::timeout(Duration::from_secs(20), events).await;
    let (seen, how) = seen.expect("the scan never finished").expect("events");
    assert!(
        seen.iter()
            .any(|(name, data)| name == "scan.done" && data["project_id"] == id.as_str()),
        "scan.done missing: {seen:?} — the capture ended: {how}"
    );
    let (_, raw) = get(port, "/api/projects").await;
    let response = parse_json(&raw);
    let projects = response["data"].as_array().expect("projects");
    assert_eq!(
        projects[0]["status"],
        "ok",
        "{}",
        serde_json::to_string(&response).unwrap_or_default()
    );
    assert_eq!(projects[0]["error"], serde_json::Value::Null);
    assert_eq!(projects[0]["available"], true);

    // Today's snapshot exists: the job wrote before the flip.
    let (status, raw) = get(port, &format!("/api/snapshot/{id}")).await;
    assert_eq!(status, 200, "{raw}");
    assert_eq!(parse_json(&raw)["data"]["projectId"], id.as_str());
    // And the response did go out BEFORE the end: scan.done is seen
    // only after the 201 (the only issue channel is the SSE).
    assert!(
        seen_done.load(std::sync::atomic::Ordering::Relaxed),
        "consistency: scan.done seen after the response"
    );
}

#[tokio::test]
async fn create_project_name_defaults_to_basename() {
    let (port, _db) = spawn_server().await;
    let repo = create_repo(
        "basename-default",
        &[("init", 0, "09:00", vec![("a.ts", "x\n")])],
    );
    let repo_path = repo.path.to_string_lossy().to_string();

    // No `name` (SPEC-007: default = basename) — the harness,
    // for its part, always sends a name.
    let body = format!(r#"{{"path":{repo_path:?}}}"#);
    let (status, raw) = post_json(port, "/api/projects", &body).await;
    wait_all_settled(port).await;
    assert_eq!(status, 201, "{raw}");
    let response = parse_json(&raw);
    let id = response["data"]["id"].as_str().expect("id");

    let (_, raw) = get(port, &format!("/api/projects/{id}")).await;
    let project = &parse_json(&raw)["data"];
    assert_eq!(project["name"], "basename-default");
    assert_eq!(project["path"], repo_path);
}

#[tokio::test]
async fn several_projects_can_share_the_same_path() {
    // SPEC-007 amendment: NO `duplicate_path` rejection — the legacy
    // allows several projects on the same repo (parity fixtures
    // `blacklist-patterns`: 2 projects, `roadmap-shapes`: 3 projects on
    // the SAME directory; the harness chains POSTs on the same path).
    let (port, _db) = spawn_server().await;
    let repo = create_repo(
        "shared",
        &[
            ("init", -1, "09:00", vec![("a.ts", "x\ny\n")]),
            ("second", 0, "10:00", vec![("b.ts", "z\n")]),
        ],
    );
    let repo_path = repo.path.to_string_lossy().to_string();

    // Two successive creations on the SAME path → two 201s, distinct
    // ids, both scanned (ok status), no error.
    let (first_id, _) = create_project_ok(port, &repo_path, "first").await;
    let (second_id, _) = create_project_ok(port, &repo_path, "second").await;
    assert_ne!(first_id, second_id, "two distinct projects");

    let (_, raw) = get(port, "/api/projects").await;
    let response = parse_json(&raw);
    let projects = response["data"].as_array().expect("projects");
    assert_eq!(projects.len(), 2, "two rows in the database");
    for project in projects {
        assert_eq!(project["path"], repo_path);
        assert_eq!(project["status"], "ok", "both scanned: {project}");
        assert_eq!(project["error"], serde_json::Value::Null);
        assert_eq!(project["available"], true);
    }

    // The same path with a trailing slash isn't refused either.
    let slash_path = format!("{repo_path}/");
    let body = format!(r#"{{"path":{slash_path:?}, "name":"third"}}"#);
    let (status, raw) = post_json(port, "/api/projects", &body).await;
    wait_all_settled(port).await;
    assert_eq!(status, 201, "trailing slash accepted too: {raw}");

    // The summary aggregates the two projects without error.
    let (_, raw) = get(port, "/api/summary?days=30").await;
    let summary = parse_json(&raw);
    assert_eq!(
        summary["data"]["projects"]
            .as_array()
            .expect("projects")
            .len(),
        3
    );
}

#[tokio::test]
async fn invalid_globs_are_rejected_with_422_citing_the_pattern() {
    let (port, _db) = spawn_server().await;
    let repo = create_repo("globs", &[("init", 0, "09:00", vec![("a.ts", "x\n")])]);
    let repo_path = repo.path.to_string_lossy().to_string();

    // Creation: `[` is not compilable (unsupported character
    // class) → 422 citing the pattern, no insertion.
    let body = format!(r#"{{"path":{repo_path:?}, "name":"globs", "tests":["["]}}"#);
    let (status, raw) = post_json(port, "/api/projects", &body).await;
    assert_eq!(status, 422, "{raw}");
    let error = parse_json(&raw);
    assert_eq!(error["error"]["code"], "invalid_project");
    let message = error["error"]["message"].as_str().expect("message");
    assert!(
        message.contains("["),
        "the faulty pattern is cited: {message}"
    );
    assert!(message.contains("invalid glob"), "{message}");

    // Non-compilable blacklist, same effects.
    let body = format!(r#"{{"path":{repo_path:?}, "name":"globs", "blacklist":["{{a,b}}"]}}"#);
    let (status, raw) = post_json(port, "/api/projects", &body).await;
    assert_eq!(status, 422, "{raw}");
    assert!(
        parse_json(&raw)["error"]["message"]
            .as_str()
            .expect("message")
            .contains("{a,b}"),
    );

    let (_, raw) = get(port, "/api/summary?days=7").await;
    assert_eq!(
        parse_json(&raw)["data"]["projects"]
            .as_array()
            .expect("projects")
            .len(),
        0,
        "no ghost project after invalid glob"
    );
}

/// SPEC-025 — the `**/` normalization is internal to COMPILATION: a
/// project created with the imported unanchored list is served (`GET
/// /api/projects` and detail) with EXACTLY the entered patterns — no
/// `**/` added, no rewrite in the database nor in the DTO. Catches a
/// normalization that would leak outward.
#[tokio::test]
async fn project_globs_are_served_exactly_as_stored() {
    let (port, _db) = spawn_server().await;
    let repo = create_repo(
        "stored-globs",
        &[("init", 0, "09:00", vec![("src/main.ts", "x\n")])],
    );
    let repo_path = repo.path.to_string_lossy().to_string();
    let body = format!(
        r#"{{"path":{repo_path:?}, "name":"stored-globs", "tests":["*.test.*","*.spec.*","*_test.*","**/test_*","**/__tests__/**","__tests__/**"]}}"#
    );
    let (status, raw) = post_json(port, "/api/projects", &body).await;
    assert_eq!(status, 201, "{raw}");
    let id = parse_json(&raw)["data"]["id"]
        .as_str()
        .expect("string id")
        .to_string();
    wait_project_settled(port, &id).await;

    let stored = json!([
        "*.test.*",
        "*.spec.*",
        "*_test.*",
        "**/test_*",
        "**/__tests__/**",
        "__tests__/**",
    ]);
    // List: the patterns come out AS ENTERED.
    let (_, raw) = get(port, "/api/projects").await;
    let projects = parse_json(&raw)["data"].clone();
    let project = projects
        .as_array()
        .expect("projects")
        .iter()
        .find(|p| p["id"] == json!(id))
        .expect("created project");
    assert_eq!(
        project["testsGlobs"], stored,
        "patterns served as entered, no **/ added"
    );
    // A project's detail: same contract.
    let (_, raw) = get(port, &format!("/api/projects/{id}")).await;
    let detail = parse_json(&raw)["data"].clone();
    assert_eq!(
        detail["testsGlobs"], stored,
        "the detail serves the pattern as stored"
    );
}

#[tokio::test]
async fn patch_project_edits_fields_and_validates_globs() {
    let (port, _db) = spawn_server().await;
    let repo = create_repo("edited", &[("init", 0, "09:00", vec![("a.ts", "x\n")])]);
    let repo_path = repo.path.to_string_lossy().to_string();
    let (id, _) = create_project_ok(port, &repo_path, "edited").await;

    // Nominal PATCH: name, color, globs — 200 with the up-to-date ProjectInfo.
    let body = r##"{"name":"renamed","color":"#8be9fd","testsGlobs":["src/**/*.test.ts"],"blacklist":["dist/**"],"roadmapGlobs":["docs/ROADMAP.md"]}"##;
    let (status, raw) = http_request(
        port,
        "PATCH",
        &format!("/api/projects/{id}"),
        None,
        Some("application/json"),
        Some(body),
    )
    .await;
    assert_eq!(status, 200, "{raw}");
    let project = &parse_json(&raw)["data"];
    assert_eq!(project["name"], "renamed");
    assert_eq!(project["color"], "#8be9fd");
    assert_eq!(project["testsGlobs"], json!(["src/**/*.test.ts"]));
    assert_eq!(project["blacklist"], json!(["dist/**"]));
    assert_eq!(project["roadmapGlobs"], json!(["docs/ROADMAP.md"]));

    // PATCH with a non-compilable glob → 422 citing the pattern, the
    // existing row stays intact.
    let (status, raw) = http_request(
        port,
        "PATCH",
        &format!("/api/projects/{id}"),
        None,
        Some("application/json"),
        Some(r#"{"blacklist":["["]}"#),
    )
    .await;
    assert_eq!(status, 422, "{raw}");
    let error = parse_json(&raw);
    assert_eq!(error["error"]["code"], "invalid_project");
    let message = error["error"]["message"].as_str().expect("message");
    assert!(message.contains("["), "faulty pattern cited: {message}");

    let (_, raw) = get(port, &format!("/api/projects/{id}")).await;
    let project = &parse_json(&raw)["data"];
    assert_eq!(
        project["blacklist"],
        json!(["dist/**"]),
        "the refused PATCH overwrote nothing"
    );
    assert_eq!(project["name"], "renamed");

    // Unknown project → 404.
    let (status, _) = http_request(
        port,
        "PATCH",
        "/api/projects/999",
        None,
        Some("application/json"),
        Some(r#"{"name":"x"}"#),
    )
    .await;
    assert_eq!(status, 404);
}

#[tokio::test]
async fn delete_project_returns_204_and_cascades_all_tables() {
    let (port, db_path) = spawn_server().await;
    let repo = create_repo(
        "doomed",
        &[
            ("init", -1, "09:00", vec![("a.ts", "x\ny\nz\n")]),
            ("second", 0, "10:00", vec![("b.ts", "x\n")]),
        ],
    );
    let repo_path = repo.path.to_string_lossy().to_string();
    let (id, _) = create_project_ok(port, &repo_path, "doomed").await;
    let numeric_id: i64 = id.parse().expect("numeric id");

    // Pre-state: the scan wrote snapshots/commits/scan_runs; we add a
    // file_index row to prove the cascade over the 4 tables.
    {
        let store = Store::open(&db_path).await.expect("second store");
        store
            .upsert_file_index(&[nexus_store::FileIndexRow {
                project_id: numeric_id,
                path: "a.ts".to_string(),
                size: 6,
                mtime: 0,
                lines: 3,
                is_test: false,
            }])
            .await
            .expect("seed file_index");
        let snapshots = store
            .snapshots_history(numeric_id)
            .await
            .expect("snapshots");
        assert!(
            !snapshots.is_empty(),
            "the synchronous scan wrote snapshots"
        );
        let commits = store
            .count_commits(&nexus_store::commits::CommitFilter {
                project_id: numeric_id,
                author: None,
                search: None,
                limit: 100,
                offset: 0,
            })
            .await
            .expect("commits");
        assert!(commits > 0);
        assert!(
            !store
                .scan_runs_for_project(numeric_id)
                .await
                .expect("runs")
                .is_empty()
        );
    }

    // DELETE → 204 without a body.
    let (status, raw) = http_request(
        port,
        "DELETE",
        &format!("/api/projects/{id}"),
        None,
        Some("application/json"),
        None,
    )
    .await;
    assert_eq!(status, 204, "{raw}");
    assert!(raw.is_empty(), "204 without a body: {raw:?}");

    // A second DELETE → 404 (the project no longer exists).
    let (status, _) = http_request(
        port,
        "DELETE",
        &format!("/api/projects/{id}"),
        None,
        Some("application/json"),
        None,
    )
    .await;
    assert_eq!(status, 404);

    // Cascade verified in the database: 0 rows in the 4 tables.
    let store = Store::open(&db_path).await.expect("store after delete");
    assert!(
        store
            .snapshots_history(numeric_id)
            .await
            .expect("snapshots")
            .is_empty(),
        "snapshots purged"
    );
    assert_eq!(
        store
            .count_commits(&nexus_store::commits::CommitFilter {
                project_id: numeric_id,
                author: None,
                search: None,
                limit: 100,
                offset: 0,
            })
            .await
            .expect("commits"),
        0,
        "commits purged"
    );
    assert!(
        store
            .load_file_index(numeric_id)
            .await
            .expect("file_index")
            .is_empty(),
        "file_index purged"
    );
    assert!(
        store
            .scan_runs_for_project(numeric_id)
            .await
            .expect("scan_runs")
            .is_empty(),
        "scan_runs purged"
    );
}

// --- legacy import REMOVED (SPEC-049): the endpoint answers 404 -------------

/// SPEC-049 — the legacy import path is removed WHOLE: the route
/// no longer exists (404, unknown-route behavior) and a POST on
/// that old path writes NOTHING — no project, no snapshot, no commit.
/// The imported past's data stays readable as is (contract:
/// `legacy_id`, schema and data intact; read-only, never recomputed).
#[tokio::test]
async fn import_legacy_endpoint_is_gone_and_writes_nothing() {
    let (port, db_path) = spawn_server().await;

    let (status, raw) = post_json(
        port,
        "/api/settings/import-legacy",
        r#"{"legacyEnv":"/whatever/anything.env","legacyJson":"/whatever/anything.json"}"#,
    )
    .await;
    assert_eq!(status, 404, "removed route → 404: {raw}");

    // No write: no project created (the import wrote projects,
    // snapshots and commits in one transaction attached to a project —
    // without a project row, nothing else can exist).
    let store = Store::open(&db_path).await.expect("store");
    let projects = store.list_projects().await.expect("projects");
    assert!(projects.is_empty(), "no project created: {projects:?}");
    let legacy = store
        .find_project_by_legacy_id("project_1")
        .await
        .expect("lookup");
    assert!(legacy.is_none(), "no legacy project created: {legacy:?}");
    store.close().await;
}

// ---------------------------------------------------------------------------
// SPEC-021 — lastScannedAt, GET /api/github/repos, GET /api/fs/list
// ---------------------------------------------------------------------------

/// The in-process server with the injected MEMORY token store (the OS
/// keyring doesn't exist everywhere: the SPEC-021 tests on the GitHub
/// account must be deterministic). Returns (port, memory keyring handle).
async fn spawn_server_with_memory_tokens()
-> (u16, std::sync::Arc<nexus_core::auth::MemoryTokenStore>) {
    let dir = tempfile::tempdir().expect("tempdir");
    let db_path = dir.path().join("nexus.db");
    let store = Store::open(&db_path).await.expect("store");
    let memory = std::sync::Arc::new(nexus_core::auth::MemoryTokenStore::new());
    let state = AppState::with_token_store(
        store,
        UiSource::Absent,
        dir.path().join("cache"),
        memory.clone(),
    );
    let app = create_router(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let port = listener.local_addr().expect("addr").port();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
        // `dir` lives until here: the server holds the temporary database.
        drop(dir);
    });
    (port, memory)
}

// ---------------------------------------------------------------------------
// SPEC-022 — the contract's local GitHub stub: logs EVERY request
// AND refuses any non-GET method on the REST side. A single listener
// serves BOTH bases (oauth_base and api_base point here): the only
// tolerated POSTs are the two OAuth PROTOCOL endpoints on `/login/*`
// (the device flow and its refresh — GitHub doc, exempt from
// client_secret), everything else is GET-only, any GitHub write is
// a 405.
// ---------------------------------------------------------------------------

/// A REST request seen by the stub: method, path+query, Authorization.
#[derive(Debug, Clone)]
struct RestRequest {
    method: String,
    path: String,
    authorization: String,
}

/// A scripted stub response: (status, body, extra headers).
type StubbedResponse = (u16, String, Vec<(String, String)>);
/// The repo pages by (installation_id, page).
type ReposPages = std::collections::HashMap<(u64, u32), StubbedResponse>;

struct GithubStubState {
    /// Response of the POST /login/device/code.
    start_response: String,
    /// Queue of responses of the POST /login/oauth/access_token (device
    /// flow AND refresh — the same protocol endpoint; empty =
    /// authorization_pending).
    token_script: Vec<String>,
    /// (status, body, headers) of GET /user.
    user: StubbedResponse,
    /// (status, body, headers) of GET /user/installations.
    installations: StubbedResponse,
    /// Target of a 302 on GET /user/installations (redirect test
    /// — the Authorization must NOT follow).
    redirect_to: Option<String>,
    /// (status, body, headers) per (installation_id, page) for
    /// GET /user/installations/{id}/repositories. Absent = 404.
    repos_pages: ReposPages,
    /// REST log (everything outside /login): ALL methods, refused
    /// ones included — it is what proves "GET only".
    rest: Vec<RestRequest>,
    /// OAuth log (/login/*): (method, path, body).
    oauth: Vec<(String, String, String)>,
}

struct GithubStub {
    /// The base to give to BOTH settings (`github_oauth_base` AND
    /// `github_api_base`).
    base: String,
    shared: std::sync::Arc<std::sync::Mutex<GithubStubState>>,
    /// Keeps the listener alive (Drop of the thread handle).
    _keep: std::sync::Arc<()>,
}

impl GithubStub {
    fn spawn() -> Self {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("stub bind");
        let base = format!("http://{}", listener.local_addr().expect("stub addr"));
        let shared = std::sync::Arc::new(std::sync::Mutex::new(GithubStubState {
            start_response: r#"{"device_code":"dc_ctr00000000000000000000000000a","user_code":"WDJB-MJHT","verification_uri":"https://github.com/login/device","expires_in":900,"interval":1}"#.to_string(),
            token_script: Vec::new(),
            user: (
                200,
                r#"{"login":"n3xusforge","id":1}"#.to_string(),
                Vec::new(),
            ),
            installations: (
                200,
                installations_payload(&[42]),
                Vec::new(),
            ),
            redirect_to: None,
            repos_pages: std::collections::HashMap::new(),
            rest: Vec::new(),
            oauth: Vec::new(),
        }));
        let shared_thread = std::sync::Arc::clone(&shared);
        let keep = std::sync::Arc::new(());
        let keep_thread = std::sync::Arc::clone(&keep);
        std::thread::spawn(move || {
            let _keep_alive = keep_thread;
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else {
                    continue;
                };
                let response = {
                    let mut state = shared_thread.lock().expect("stub state");
                    let Some((method, path, authorization, body)) =
                        read_github_request(&mut stream)
                    else {
                        continue;
                    };
                    // --- OAuth PROTOCOL endpoints (/login/*): POST
                    // required by the device flow, separate log.
                    if path.starts_with("/login/") {
                        state.oauth.push((method.clone(), path.clone(), body));
                        if path == "/login/device/code" {
                            (200, state.start_response.clone(), Vec::new())
                        } else if state.token_script.is_empty() {
                            (
                                200,
                                r#"{"error":"authorization_pending"}"#.to_string(),
                                Vec::new(),
                            )
                        } else {
                            (200, state.token_script.remove(0), Vec::new())
                        }
                    } else {
                        // --- GitHub REST: EVERY method is
                        // logged, every NON-GET is refused 405
                        // (read-only, contract property).
                        state.rest.push(RestRequest {
                            method: method.clone(),
                            path: path.clone(),
                            authorization: authorization.clone(),
                        });
                        if method != "GET" {
                            (405, String::new(), Vec::new())
                        } else if path == "/user" {
                            state.user.clone()
                        } else if path.starts_with("/user/installations")
                            && !path.contains("/repositories")
                        {
                            if let Some(target) = &state.redirect_to {
                                let http = format!(
                                    "HTTP/1.1 302 Found\r\nLocation: {target}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                                );
                                use std::io::Write;
                                let _ = stream.write_all(http.as_bytes());
                                let _ = stream.flush();
                                continue;
                            }
                            state.installations.clone()
                        } else if let Some(rest) = path
                            .strip_prefix("/user/installations/")
                            .and_then(|rest| rest.split("/repositories").next())
                            .and_then(|id| id.parse::<u64>().ok())
                        {
                            let page = path
                                .split(&['?', '&'])
                                .find_map(|segment| segment.strip_prefix("page="))
                                .and_then(|raw| raw.parse::<u32>().ok())
                                .unwrap_or(1);
                            match state.repos_pages.get(&(rest, page)) {
                                Some((status, body, headers)) => {
                                    (*status, body.clone(), headers.clone())
                                }
                                None => (404, String::new(), Vec::new()),
                            }
                        } else if path.starts_with("/repos/") {
                            // Minimal repository object (SPEC-008
                            // creation: default_branch + size required).
                            (
                                200,
                                r#"{"id":1,"name":"katana","size":42,"default_branch":"main"}"#
                                    .to_string(),
                                Vec::new(),
                            )
                        } else {
                            (404, String::new(), Vec::new())
                        }
                    }
                };
                let (status, body, extra) = response;
                let mut http = format!(
                    "HTTP/1.1 {status} S\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n",
                    body.len()
                );
                for (name, value) in extra {
                    http.push_str(&format!("{name}: {value}\r\n"));
                }
                http.push_str("\r\n");
                http.push_str(&body);
                use std::io::Write;
                let _ = stream.write_all(http.as_bytes());
                let _ = stream.flush();
            }
        });
        GithubStub {
            base,
            shared,
            _keep: keep,
        }
    }

    /// The queue of responses of the POST /login/oauth/access_token.
    fn token_script(&self, responses: &[String]) {
        self.shared.lock().expect("stub state").token_script = responses.to_vec();
    }

    fn set_installations(&self, status: u16, body: &str, headers: &[(&str, &str)]) {
        let mut state = self.shared.lock().expect("stub state");
        state.installations = (
            status,
            body.to_string(),
            headers
                .iter()
                .map(|(name, value)| ((*name).to_string(), (*value).to_string()))
                .collect(),
        );
    }

    fn set_repos_page(&self, installation: u64, page: u32, body: &str) {
        self.shared
            .lock()
            .expect("stub state")
            .repos_pages
            .insert((installation, page), (200, body.to_string(), Vec::new()));
    }

    fn set_redirect(&self, target: &str) {
        self.shared.lock().expect("stub state").redirect_to = Some(target.to_string());
    }

    fn rest(&self) -> Vec<RestRequest> {
        self.shared.lock().expect("stub state").rest.clone()
    }

    fn clear_rest(&self) {
        self.shared.lock().expect("stub state").rest.clear();
    }

    fn oauth_posts(&self) -> Vec<String> {
        self.shared
            .lock()
            .expect("stub state")
            .oauth
            .iter()
            .filter(|(method, path, _)| method == "POST" && path == "/login/oauth/access_token")
            .map(|(_, _, body)| body.clone())
            .collect()
    }
}

/// The payload of `GET /user/installations` (page 1, REST docs).
fn installations_payload(ids: &[u64]) -> String {
    let items: Vec<String> = ids
        .iter()
        .map(|id| format!(r#"{{"id":{id},"account":{{"login":"n3xusforge"}}}}"#))
        .collect();
    format!(
        r#"{{"total_count":{},"installations":[{}]}}"#,
        ids.len(),
        items.join(",")
    )
}

/// The payload of a page of `GET /user/installations/{id}/repositories`.
fn install_repos_payload(total: u64, repos: &[String]) -> String {
    format!(
        r#"{{"total_count":{total},"repositories":[{}]}}"#,
        repos.join(",")
    )
}

/// Reads ONE HTTP/1.1 request of the stub: (method, path, Authorization, body).
fn read_github_request(
    stream: &mut std::net::TcpStream,
) -> Option<(String, String, String, String)> {
    use std::io::Read;
    let mut buffer = Vec::new();
    let mut chunk = [0_u8; 1024];
    let header_end = loop {
        let read = stream.read(&mut chunk).ok()?;
        if read == 0 {
            return None;
        }
        buffer.extend_from_slice(&chunk[..read]);
        if let Some(position) = find_sub(&buffer, b"\r\n\r\n") {
            break position + 4;
        }
        if buffer.len() > 64 * 1024 {
            return None;
        }
    };
    let text = String::from_utf8_lossy(&buffer[..header_end]);
    let mut lines = text.lines();
    let request_line = lines.next()?.to_string();
    let mut parts = request_line.split_whitespace();
    let method = parts.next()?.to_string();
    let path = parts.next()?.to_string();
    let mut authorization = String::new();
    let mut content_length = 0_usize;
    for line in lines {
        if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
            content_length = value.trim().parse().ok()?;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.trim().eq_ignore_ascii_case("authorization")
        {
            authorization = value.trim().to_string();
        }
    }
    while buffer.len() < header_end + content_length {
        let read = stream.read(&mut chunk).ok()?;
        if read == 0 {
            break;
        }
        buffer.extend_from_slice(&chunk[..read]);
    }
    let body = String::from_utf8_lossy(&buffer[header_end..]).to_string();
    Some((method, path, authorization, body))
}

fn find_sub(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

/// A stub repo: the minimal repository object consumed by the parser
/// (SPEC-021 mapping kept).
fn stub_repo(owner: &str, name: &str, private: bool) -> String {
    format!(
        r#"{{"owner":{{"login":"{owner}"}},"name":"{name}","private":{private},
            "default_branch":"main","updated_at":"2026-12-01T10:00:00Z","archived":false}}"#
    )
}

/// A page of 100 `octocat/repo-NNN` repos (every other one private).
fn full_page(installation_total: u64) -> String {
    let mut page_one = Vec::new();
    for index in 0..100 {
        page_one.push(stub_repo(
            "octocat",
            &format!("repo-{index:03}"),
            index % 2 == 0,
        ));
    }
    install_repos_payload(installation_total, &page_one)
}

/// A test bundle in the memory keyring (v1, expiring in `hours` hours —
/// `0` = already in the proactive refresh window).
fn inject_bundle(
    tokens: &std::sync::Arc<nexus_core::auth::MemoryTokenStore>,
    access: &str,
    refresh: &str,
    login: &str,
    hours_ahead: i64,
) {
    let bundle = nexus_core::auth::TokenBundle {
        v: 1,
        access: access.to_string(),
        refresh: refresh.to_string(),
        expires_at: (chrono::Utc::now() + chrono::Duration::hours(hours_ahead))
            .to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        login: login.to_string(),
    };
    tokens.set(&bundle.serialize()).expect("memory bundle");
}

/// The token endpoint success response (GitHub App: the ENTIRE pair,
/// `scope: ""`).
fn app_grant(access: &str, refresh: &str) -> String {
    format!(
        r#"{{"access_token":"{access}","expires_in":28800,"refresh_token":"{refresh}","refresh_token_expires_in":15897600,"scope":"","token_type":"bearer"}}"#
    )
}

/// Raw request returning the WHOLE HTTP response (status + headers +
/// body) — the anti-echo scan of `token_never_echoed_by_any_route`.
async fn http_full(
    port: u16,
    method: &str,
    path_and_query: &str,
    content_type: Option<&str>,
    body: Option<&str>,
) -> String {
    let stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .expect("server listening");
    let mut request =
        format!("{method} {path_and_query} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n");
    if let Some(content_type) = content_type {
        request.push_str(&format!("Content-Type: {content_type}\r\n"));
    }
    if let Some(body) = body {
        request.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    request.push_str("\r\n");
    if let Some(body) = body {
        request.push_str(body);
    }
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut writer = stream;
    writer.write_all(request.as_bytes()).await.expect("write");
    let mut buffer = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(3), writer.read_to_end(&mut buffer)).await;
    String::from_utf8_lossy(&buffer).to_string()
}

async fn put_settings(port: u16, key: &str, value: &str) {
    let body = serde_json::json!({ "values": { key: value } }).to_string();
    let (status, raw) = put_json(port, "/api/settings", &body).await;
    assert_eq!(status, 200, "setting {key}: {raw}");
}

// ---------------------------------------------------------------------------
// SPEC-021 amended by SPEC-022 — the selector: 401 without a bundle,
// listing by installations, aggregated total, no token anywhere
// ---------------------------------------------------------------------------

#[tokio::test]
async fn github_repos_without_bundle_is_401_not_authorized() {
    let (port, _tokens) = spawn_server_with_memory_tokens().await;
    let (status, raw) = get(port, "/api/github/repos").await;
    assert_eq!(status, 401, "{raw}");
    let error = &parse_json(&raw)["error"];
    // SPEC-022: the code is RENAMED (`not_connected` → `not_authorized`,
    // accepted and noted in the CHANGELOG).
    assert_eq!(error["code"], "not_authorized");
    assert!(!error["message"].as_str().expect("message").is_empty());
    // No GitHub call goes out without a bundle: the `installed` probe
    // and the listing are mute.
}

#[tokio::test]
async fn github_repos_lists_by_installations_without_leaking_the_token() {
    const SENTINEL: &str = "ghu_select00000000000000000000000a";
    const REFRESH: &str = "ghr_select00000000000000000000000a";
    let (port, tokens) = spawn_server_with_memory_tokens().await;
    let stub = GithubStub::spawn();
    put_settings(port, "github_api_base", &stub.base).await;
    put_settings(port, "github_oauth_base", &stub.base).await;
    inject_bundle(&tokens, SENTINEL, REFRESH, "n3xusforge", 8);
    // Installation 42: 102 repos — page 1 FULL (100, has_more true),
    // page 2 short (2, has_more false).
    stub.set_repos_page(42, 1, &full_page(102));
    stub.set_repos_page(
        42,
        2,
        &install_repos_payload(
            102,
            &[
                stub_repo("octocat", "beta", true),
                stub_repo("octocat", "alpha", false),
            ],
        ),
    );

    // Page 1: 100 repos mapped, hasMore true, aggregated total 102.
    let (status, raw) = get(port, "/api/github/repos").await;
    assert_eq!(status, 200, "{raw}");
    let data = &parse_json(&raw)["data"];
    let repos = data["repos"].as_array().expect("repos");
    assert_eq!(repos.len(), 100);
    assert_eq!(data["page"], 1);
    assert_eq!(data["hasMore"], true);
    assert_eq!(data["total"], 102, "sum of the total_count");
    let first = &repos[0];
    assert_eq!(first["owner"], "octocat");
    assert_eq!(first["name"], "repo-000");
    assert_eq!(first["private"], true);
    assert_eq!(first["defaultBranch"], "main");
    assert_eq!(first["updatedAt"], "2026-12-01T10:00:00Z");
    assert_eq!(first["archived"], false);

    // Page 2 requested: hasMore false, total unchanged.
    let (status, raw) = get(port, "/api/github/repos?page=2").await;
    assert_eq!(status, 200, "{raw}");
    let data = &parse_json(&raw)["data"];
    assert_eq!(data["page"], 2);
    assert_eq!(data["hasMore"], false);
    assert_eq!(data["total"], 102);
    assert_eq!(data["repos"].as_array().expect("repos").len(), 2);

    // The requests to the stub: GET /user/installations then
    // GET /user/installations/{id}/repositories — NEVER /user/repos.
    let rest = stub.rest();
    assert!(
        rest.len() >= 3,
        "at least installations + 2 pages: {rest:?}"
    );
    for request in &rest {
        assert_eq!(
            request.method, "GET",
            "GET only on the REST side: {request:?}"
        );
        assert!(
            !request.path.contains("/user/repos"),
            "/user/repos is banned (SPEC-022): {}",
            request.path
        );
        assert!(
            !request.path.contains(SENTINEL),
            "the token NEVER appears in the URL: {}",
            request.path
        );
        assert_eq!(
            request.authorization,
            format!("Bearer {SENTINEL}"),
            "the token travels in the Authorization header only"
        );
    }
    let page_one_paths: Vec<&RestRequest> = rest
        .iter()
        .filter(|request| request.path.contains("/user/installations"))
        .collect();
    assert!(
        page_one_paths
            .iter()
            .any(|request| request.path.starts_with("/user/installations?")
                && request.path.contains("per_page=100")),
        "the installations list carries per_page=100: {:?}",
        page_one_paths
    );
    assert!(
        page_one_paths.iter().any(|request| request
            .path
            .contains("/user/installations/42/repositories")
            && request.path.contains("per_page=100")
            && request.path.contains("page=1")),
        "the repos come from /user/installations/{{id}}/repositories: {:?}",
        page_one_paths
    );

    // NO token in the response served to the UI (neither the ghu_, nor the ghr_).
    assert!(
        !raw.contains(SENTINEL) && !raw.contains(REFRESH),
        "the token never leaks into the response: {raw}"
    );

    // Taxonomy: GitHub quota exhausted → 422 invalid_project quoting
    // the expectation (the SPEC-005 envelope, never a raw GitHub body).
    stub.set_installations(
        403,
        "{}",
        &[
            ("x-ratelimit-remaining", "0"),
            ("x-ratelimit-reset", "4102444800"),
        ],
    );
    let (status, raw) = get(port, "/api/github/repos").await;
    assert_eq!(status, 422, "{raw}");
    let error = &parse_json(&raw)["error"];
    assert_eq!(error["code"], "invalid_project");
    assert!(
        error["message"]
            .as_str()
            .expect("message")
            .to_lowercase()
            .contains("rate"),
        "the message quotes the rate limit: {raw}"
    );
    assert!(!raw.contains(SENTINEL), "no token in the error");
}

#[tokio::test]
async fn github_repos_without_installation_is_409() {
    let (port, tokens) = spawn_server_with_memory_tokens().await;
    let stub = GithubStub::spawn();
    put_settings(port, "github_api_base", &stub.base).await;
    put_settings(port, "github_oauth_base", &stub.base).await;
    inject_bundle(
        &tokens,
        "ghu_inst0000000000000000000000000a",
        "ghr_inst000000000000000000000000a",
        "n3xusforge",
        8,
    );
    // Authorized but NO installation (empty page): dedicated 409 —
    // the distinct "installation pending" state, never a silent empty
    // list.
    stub.set_installations(200, &installations_payload(&[]), &[]);
    let (status, raw) = get(port, "/api/github/repos").await;
    assert_eq!(status, 409, "{raw}");
    let error = &parse_json(&raw)["error"];
    assert_eq!(error["code"], "github_not_installed");
    assert!(!raw.contains("ghu_inst"), "no token in the error: {raw}");
}

#[tokio::test]
async fn auth_status_carries_installed_from_installations() {
    let (port, tokens) = spawn_server_with_memory_tokens().await;
    let stub = GithubStub::spawn();
    put_settings(port, "github_api_base", &stub.base).await;
    put_settings(port, "github_oauth_base", &stub.base).await;
    inject_bundle(
        &tokens,
        "ghu_status00000000000000000000000a",
        "ghr_status000000000000000000000a",
        "n3xusforge",
        8,
    );

    // Connected AND installed: {present, login, installed:true}.
    let (status, raw) = get(port, "/api/auth/github").await;
    assert_eq!(status, 200, "{raw}");
    let data = &parse_json(&raw)["data"];
    assert_eq!(data["present"], true);
    assert_eq!(data["login"], "n3xusforge");
    assert_eq!(data["installed"], true);
    assert!(!raw.contains("ghu_status"), "no value exposed: {raw}");

    // The installation disappears: {present:true, installed:false} —
    // the distinct state, not a silent empty list.
    stub.set_installations(200, &installations_payload(&[]), &[]);
    let (status, raw) = get(port, "/api/auth/github").await;
    assert_eq!(status, 200, "{raw}");
    let data = &parse_json(&raw)["data"];
    assert_eq!(data["present"], true);
    assert_eq!(data["installed"], false, "{raw}");

    // Revocation on GitHub's side (401 on the probe, still-fresh pair):
    // the retry CONFIRMS the revocation → purge + present:false ("Session
    // ended" card) — without a useless re-rotation nor a loop.
    stub.set_installations(401, "{}", &[]);
    let (status, raw) = get(port, "/api/auth/github").await;
    assert_eq!(status, 200, "{raw}");
    let data = &parse_json(&raw)["data"];
    assert_eq!(
        data["present"], false,
        "revocation confirmed → purge: {raw}"
    );
    assert!(
        !tokens.present().expect("memory store"),
        "the store is purged"
    );
    assert_eq!(
        stub.oauth_posts().len(),
        0,
        "a FRESH pair is not re-rotated: the retry confirms the revocation"
    );
    assert_eq!(
        stub.rest()
            .iter()
            .filter(|request| request.path.contains("/user/installations"))
            .count(),
        4,
        "probe (connected) + probe (not installed) + probe/retry of the revocation"
    );
}

// ---------------------------------------------------------------------------
// SPEC-022 — the eleven invariants, each with its named test
// ---------------------------------------------------------------------------

/// **Invariant 3** — no GitHub write: the stub REFUSES any
/// non-GET method (direct proof) and the full journey contains
/// only GETs on the REST side (proof by the journal).
#[tokio::test]
async fn no_write_requests_ever() {
    let (port, tokens) = spawn_server_with_memory_tokens().await;
    let stub = GithubStub::spawn();
    put_settings(port, "github_api_base", &stub.base).await;
    put_settings(port, "github_oauth_base", &stub.base).await;

    // DIRECT PROOF of the refusal: a PUT sent AT THE STUB is a 405.
    let raw = http_full(
        stub.base
            .rsplit(':')
            .next()
            .expect("port")
            .parse::<u16>()
            .expect("numeric port"),
        "PUT",
        "/user/installations/42/repositories/1234",
        Some("application/json"),
        Some("{}"),
    )
    .await;
    assert!(
        raw.starts_with("HTTP/1.1 405"),
        "the stub refuses non-GETs: {raw}"
    );
    stub.clear_rest();

    // The FULL JOURNEY: bundle → status → start → poll (authorization)
    // → status → listing → logout. All GitHub goes through the stub.
    inject_bundle(
        &tokens,
        "ghu_nowrite00000000000000000000000a",
        "ghr_nowrite00000000000000000000000a",
        "n3xusforge",
        8,
    );
    stub.set_repos_page(
        42,
        1,
        &install_repos_payload(1, &[stub_repo("octocat", "solo", false)]),
    );
    stub.token_script(&[app_grant(
        "ghu_nowrite00000000000000000000000a",
        "ghr_nowrite00000000000000000000000a",
    )]);
    for (method, path, body, content_type) in [
        ("GET", "/api/auth/github", None, None),
        (
            "POST",
            "/api/auth/github/start",
            Some(""),
            Some("application/json"),
        ),
        (
            "POST",
            "/api/auth/github/poll",
            Some(""),
            Some("application/json"),
        ),
        ("GET", "/api/auth/github", None, None),
        ("GET", "/api/github/repos", None, None),
        (
            "DELETE",
            "/api/auth/github",
            Some(""),
            Some("application/json"),
        ),
        ("GET", "/api/auth/github", None, None),
    ] {
        let raw = http_full(port, method, path, content_type, body).await;
        let status: u16 = raw
            .lines()
            .next()
            .and_then(|line| line.split_whitespace().nth(1))
            .and_then(|code| code.parse().ok())
            .unwrap_or(0);
        assert!(
            (200..300).contains(&status) || status == 400,
            "{method} {path} → {status} : {raw}"
        );
    }

    // The REST journal contains ONLY GETs; the OAuth journal contains
    // only the TWO protocol endpoints (/login/*) — never
    // a GitHub-writing PUT/DELETE/PATCH.
    let rest = stub.rest();
    assert!(!rest.is_empty(), "the journey talked to the stub");
    for request in &rest {
        assert_eq!(request.method, "GET", "no GitHub write, ever: {request:?}");
    }
    let oauth = &stub.shared.lock().expect("stub state").oauth;
    for (method, path, _body) in oauth {
        assert_eq!(method, "POST", "OAuth = protocol POST: {method} {path}");
        assert!(
            path == "/login/device/code" || path == "/login/oauth/access_token",
            "only the OAuth protocol endpoints: {path}"
        );
    }
}

/// **Invariant 1** — the token appears in NO response (body +
/// headers of ALL routes), never in a request's URL.
#[tokio::test]
async fn token_never_echoed_by_any_route() {
    const SENTINEL: &str = "ghu_echo0000000000000000000000000a";
    const REFRESH: &str = "ghr_echo0000000000000000000000000a";
    let (port, tokens) = spawn_server_with_memory_tokens().await;
    let stub = GithubStub::spawn();
    put_settings(port, "github_api_base", &stub.base).await;
    put_settings(port, "github_oauth_base", &stub.base).await;
    inject_bundle(&tokens, SENTINEL, REFRESH, "n3xusforge", 8);
    stub.set_repos_page(
        42,
        1,
        &install_repos_payload(1, &[stub_repo("octocat", "solo", false)]),
    );

    // ALL routes, including errors and guards.
    let routes: Vec<(&str, &str, Option<&str>, Option<&str>)> = vec![
        ("GET", "/api/auth/github", None, None),
        (
            "POST",
            "/api/auth/github/start",
            Some(""),
            Some("application/json"),
        ),
        (
            "POST",
            "/api/auth/github/poll",
            Some(""),
            Some("application/json"),
        ),
        ("GET", "/api/auth/github", None, None),
        ("GET", "/api/github/repos", None, None),
        ("GET", "/api/github/repos?page=1", None, None),
        ("GET", "/api/github/repos?page=99", None, None),
        ("GET", "/api/settings", None, None),
        ("GET", "/api/storage", None, None),
        ("GET", "/api/summary?days=1", None, None),
        ("GET", "/api/projects", None, None),
        ("GET", "/api/events", None, None),
        ("GET", "/api/summary?days=invalide", None, None),
        (
            "DELETE",
            "/api/auth/github",
            Some(""),
            Some("application/json"),
        ),
        ("GET", "/api/auth/github", None, None),
    ];
    for (method, path, body, content_type) in &routes {
        let raw = http_full(port, method, path, *content_type, *body).await;
        assert!(
            !raw.contains(SENTINEL),
            "the sentinel leaks in {method} {path}: {raw}"
        );
        assert!(
            !raw.contains(REFRESH),
            "the refresh token leaks in {method} {path}: {raw}"
        );
    }
    // The LOGS all go through the redaction (SecretWriter): the
    // injected sentinel is banned by exact value AND by ghu_ pattern (full
    // proof: log_redaction_covers_ghu_ghr).
    let filter = nexus_api::logging::secrets::SecretFilter::from_token(Some(SENTINEL));
    for line in [
        format!("scan with {SENTINEL}"),
        format!(
            "Authorization: Basic {}",
            nexus_core::auth::basic_auth_value(SENTINEL)
        ),
    ] {
        let redacted = filter.redact(&line);
        assert!(
            !redacted.contains(SENTINEL),
            "no log line carries the value: {redacted}"
        );
    }
}

/// **Invariant 4** — a redirect to ANOTHER host never forwards
/// the `Authorization` header (ureq:
/// `RedirectAuthHeaders::Never`, the default).
#[tokio::test]
async fn redirect_to_other_host_does_not_forward_authorization() {
    // The target: a raw listener that logs the received Authorization.
    let target = std::net::TcpListener::bind("127.0.0.1:0").expect("bind target");
    let target_addr = target.local_addr().expect("addr target");
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let seen_thread = std::sync::Arc::clone(&seen);
    std::thread::spawn(move || {
        for stream in target.incoming() {
            let Ok(mut stream) = stream else {
                continue;
            };
            let Some((_, _, authorization, _)) = read_github_request(&mut stream) else {
                continue;
            };
            seen_thread.lock().expect("seen").push(authorization);
            // A VALID `installations` payload (the probe must succeed
            // — it is the redirect follow we observe, not the
            // content).
            let body = r#"{"total_count":1,"installations":[{"id":7,"account":{"login":"x"}}]}"#;
            let http = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            use std::io::Write;
            let _ = stream.write_all(http.as_bytes());
            let _ = stream.flush();
        }
    });

    let (port, tokens) = spawn_server_with_memory_tokens().await;
    let stub = GithubStub::spawn();
    put_settings(port, "github_api_base", &stub.base).await;
    put_settings(port, "github_oauth_base", &stub.base).await;
    inject_bundle(
        &tokens,
        "ghu_redir000000000000000000000000a",
        "ghr_redir00000000000000000000000a",
        "n3xusforge",
        8,
    );
    // GET /user/installations answers 302 to the OTHER host (different
    // port — same loopback, other recipient).
    stub.set_redirect(&format!("http://{target_addr}/elsewhere"));

    // The server follows (ureq) — the `installed` probe succeeds on the app side.
    let (status, raw) = get(port, "/api/auth/github").await;
    assert_eq!(status, 200, "{raw}");
    let data = &parse_json(&raw)["data"];
    assert_eq!(data["present"], true);
    assert_eq!(data["installed"], true, "the redirect was indeed followed");

    // The FOLLOW request (on the other host) does NOT carry
    // the Authorization.
    let seen = seen.lock().expect("seen").clone();
    assert_eq!(seen.len(), 1, "the follow reached the other host: {seen:?}");
    assert_eq!(
        seen[0], "",
        "the Authorization NEVER follows a cross-host redirect"
    );
}

/// **Invariant 8** — the list = the INSTALLED repositories only: the
/// journal shows `/user/installations` then
/// `/user/installations/{{id}}/repositories`, never `/user/repos`.
#[tokio::test]
async fn listing_uses_installations_not_user_repos() {
    let (port, tokens) = spawn_server_with_memory_tokens().await;
    let stub = GithubStub::spawn();
    put_settings(port, "github_api_base", &stub.base).await;
    put_settings(port, "github_oauth_base", &stub.base).await;
    inject_bundle(
        &tokens,
        "ghu_list0000000000000000000000000a",
        "ghr_list000000000000000000000000a",
        "n3xusforge",
        8,
    );
    stub.set_repos_page(
        42,
        1,
        &install_repos_payload(1, &[stub_repo("octocat", "solo", false)]),
    );

    let (status, raw) = get(port, "/api/github/repos").await;
    assert_eq!(status, 200, "{raw}");
    let rest = stub.rest();
    let paths: Vec<&str> = rest.iter().map(|request| request.path.as_str()).collect();
    assert!(
        paths
            .iter()
            .any(|path| path.starts_with("/user/installations?")),
        "GET /user/installations first: {paths:?}"
    );
    assert!(
        paths
            .iter()
            .any(|path| path.starts_with("/user/installations/42/repositories?")),
        "then GET /user/installations/{{id}}/repositories: {paths:?}"
    );
    assert!(
        paths.iter().all(|path| !path.contains("/user/repos")),
        "NEVER /user/repos (removed from the code): {paths:?}"
    );
}

/// **Invariant 7a** — revocation mid-route: the `ghu_`'s 401
/// triggers ONE refresh, `bad_refresh_token` purges the store and the route
/// answers 401 `not_authorized` — `present: false` afterwards, NO loop.
#[tokio::test]
async fn revoked_token_is_401_and_clears_state() {
    let (port, tokens) = spawn_server_with_memory_tokens().await;
    let stub = GithubStub::spawn();
    put_settings(port, "github_api_base", &stub.base).await;
    put_settings(port, "github_oauth_base", &stub.base).await;
    inject_bundle(
        &tokens,
        "ghu_revoked00000000000000000000000a",
        "ghr_revoked0000000000000000000000a",
        "n3xusforge",
        8,
    );
    // The `ghu_` is revoked (401) AND the `ghr_` is dead (session
    // revoked on GitHub's side → bad_refresh_token).
    stub.set_installations(401, "{}", &[]);
    stub.token_script(&[r#"{"error":"bad_refresh_token"}"#.to_string()]);

    let (status, raw) = get(port, "/api/github/repos").await;
    assert_eq!(status, 401, "{raw}");
    assert_eq!(parse_json(&raw)["error"]["code"], "not_authorized");

    // The store is PURGED (the credentials vanished from the keyring).
    assert!(
        !tokens.present().expect("memory store"),
        "the revocation purges the store"
    );
    // present: false afterwards — the "Session ended" card.
    let (status, raw) = get(port, "/api/auth/github").await;
    assert_eq!(status, 200);
    assert_eq!(
        parse_json(&raw)["data"]["present"],
        false,
        "purge → absent, reconnexion"
    );
    // STILL-FRESH pair but revoked: the retry confirms WITHOUT
    // a useless re-rotation (the proactive refresh has nothing to do), then
    // purge — NO loop.
    assert_eq!(
        stub.oauth_posts().len(),
        0,
        "a fresh pair is not re-rotated for an isolated 401"
    );
    assert_eq!(
        stub.rest()
            .iter()
            .filter(|request| request.path.contains("/user/installations"))
            .count(),
        2,
        "probe + retry (same token), then purge — never a loop"
    );
}

/// **Invariant 6/7b** — refresh at expiry: a bundle ALREADY inside the
/// refresh window (`expiresAt − 5 min` passed) refreshes before
/// any use; `bad_refresh_token` purges + reconnect, no loop.
#[tokio::test]
async fn refresh_expired_prompts_reconnect() {
    let (port, tokens) = spawn_server_with_memory_tokens().await;
    let stub = GithubStub::spawn();
    put_settings(port, "github_api_base", &stub.base).await;
    put_settings(port, "github_oauth_base", &stub.base).await;
    // Expired an hour ago: the PROACTIVE refresh fires before any use.
    inject_bundle(
        &tokens,
        "ghu_stale0000000000000000000000000a",
        "ghr_stale000000000000000000000000a",
        "n3xusforge",
        0,
    );
    stub.token_script(&[r#"{"error":"bad_refresh_token"}"#.to_string()]);

    let (status, raw) = get(port, "/api/github/repos").await;
    assert_eq!(status, 401, "{raw}");
    assert_eq!(parse_json(&raw)["error"]["code"], "not_authorized");
    assert!(
        !tokens.present().expect("memory store"),
        "purge after bad_refresh_token"
    );
    // NO REST call went out (the listing never had a token),
    // and ONE SINGLE refresh POST — no loop.
    assert!(
        stub.rest()
            .iter()
            .all(|request| !request.path.contains("/repositories")),
        "no listing after a purge: {:?}",
        stub.rest()
    );
    assert_eq!(stub.oauth_posts().len(), 1);
    let (status, raw) = get(port, "/api/auth/github").await;
    assert_eq!(
        parse_json(&raw)["data"]["present"],
        false,
        "statut {status}"
    );
}

// ---------------------------------------------------------------------------
// SPEC-064 — the refresh tells the truth: a bundle issued by the PREVIOUS
// App registration is a reauthorization, not a device-flow failure.
// ---------------------------------------------------------------------------

/// Contract 7: `incorrect_client_credentials` and `invalid_client` on the
/// refresh are handled EXACTLY like `bad_refresh_token` — the keyring is
/// purged, `GET /api/auth/github` answers `present:false`, and a SECOND
/// call stays `present:false` (no loop, no "device flow" wording).
#[tokio::test]
async fn a_refresh_rejected_for_a_previous_app_registration_purges_and_reauthorizes() {
    for code in ["incorrect_client_credentials", "invalid_client"] {
        let (port, tokens) = spawn_server_with_memory_tokens().await;
        let stub = GithubStub::spawn();
        put_settings(port, "github_api_base", &stub.base).await;
        put_settings(port, "github_oauth_base", &stub.base).await;
        // Inside the proactive refresh window: the status route refreshes
        // BEFORE any use.
        inject_bundle(
            &tokens,
            "ghu_oldapp00000000000000000000000a",
            "ghr_oldapp00000000000000000000000a",
            "n3xusforge",
            0,
        );
        stub.token_script(&[format!(r#"{{"error":"{code}"}}"#)]);

        let (status, raw) = get(port, "/api/auth/github").await;
        assert_eq!(status, 200, "{code}: {raw}");
        assert_eq!(
            parse_json(&raw)["data"]["present"],
            false,
            "{code}: purge → absent, reauthorization"
        );
        assert!(
            !tokens.present().expect("memory store"),
            "{code}: the keyring is purged"
        );
        assert!(
            !raw.contains("device flow"),
            "{code}: never the device-flow wording: {raw}"
        );

        // A SECOND call stays absent — no loop, no new refresh POST.
        let (status, raw) = get(port, "/api/auth/github").await;
        assert_eq!(status, 200, "{code}: {raw}");
        assert_eq!(
            parse_json(&raw)["data"]["present"],
            false,
            "{code}: still absent"
        );
        assert_eq!(
            stub.oauth_posts().len(),
            1,
            "{code}: ONE refresh POST, no loop"
        );
    }
}

/// Contract 7: any other refresh code is a 400 whose message names the
/// refresh and NEVER the device flow; the bundle is kept.
#[tokio::test]
async fn a_refresh_rejected_for_another_reason_is_a_refresh_400() {
    let (port, tokens) = spawn_server_with_memory_tokens().await;
    let stub = GithubStub::spawn();
    put_settings(port, "github_api_base", &stub.base).await;
    put_settings(port, "github_oauth_base", &stub.base).await;
    inject_bundle(
        &tokens,
        "ghu_broken00000000000000000000000a",
        "ghr_broken00000000000000000000000a",
        "n3xusforge",
        0,
    );
    stub.token_script(&[r#"{"error":"server_error"}"#.to_string()]);

    let (status, raw) = get(port, "/api/auth/github").await;
    assert_eq!(status, 400, "{raw}");
    let message = parse_json(&raw)["error"]["message"]
        .as_str()
        .expect("an error message")
        .to_string();
    assert!(
        message.contains("refresh"),
        "the message names the refresh: {message}"
    );
    assert!(
        !message.contains("device flow"),
        "never the device-flow wording: {message}"
    );
    assert!(
        tokens.present().expect("memory store"),
        "a non-purged refresh code keeps the bundle"
    );
}

/// **Invariant 9a** — `Host` guard (anti DNS-rebinding): a Host outside
/// the allowlist is a 403, on the API routes as on the rest.
#[tokio::test]
async fn host_guard_blocks_dns_rebinding() {
    let (port, _db) = spawn_server().await;
    let (status, raw) = http_request(
        port,
        "GET",
        "/api/auth/github",
        Some("evil.example"),
        None,
        None,
    )
    .await;
    assert_eq!(status, 403, "{raw}");
    assert_eq!(parse_json(&raw)["error"]["code"], "forbidden");
    // The loopback stays accepted. SPEC-033: the proof goes through a
    // route WITHOUT a keyring — `/api/auth/github` reads the OS keyring, absent
    // from the act container (503 `keyring_unavailable` legitimate there).
    let (status, _) =
        http_request(port, "GET", "/api/projects", Some("localhost"), None, None).await;
    assert_eq!(status, 200);
}

/// **Invariant 9b** — every mutation without `Content-Type: application/json`
/// is refused 415 (no route accepts a secret coming from the
/// browser: the guard covers `/api/auth/*` like the rest).
#[tokio::test]
async fn mutation_without_json_is_415() {
    let (port, _db) = spawn_server().await;
    for (method, path) in [
        ("POST", "/api/projects"),
        ("POST", "/api/auth/github/start"),
        ("POST", "/api/auth/github/poll"),
        ("PUT", "/api/settings"),
    ] {
        let (status, raw) = http_request(port, method, path, None, None, Some("{}")).await;
        assert_eq!(status, 415, "{method} {path} : {raw}");
        assert_eq!(parse_json(&raw)["error"]["code"], "unsupported_media_type");
    }
}

/// **Invariant 9c** — no CORS header on ANY response (the UI is
/// served same-origin; the API is not a cross-origin resource).
#[tokio::test]
async fn no_cors_headers_on_responses() {
    let (port, _db) = spawn_server().await;
    for path in [
        "/api/auth/github",
        "/api/summary?days=1",
        "/api/projects",
        "/api/inexistant",
    ] {
        let raw = http_full(port, "GET", path, None, None).await;
        for header in [
            "access-control-allow-origin",
            "access-control-allow-headers",
            "access-control-allow-methods",
            "access-control-allow-credentials",
        ] {
            assert!(
                !raw.to_lowercase().contains(header),
                "{header} missing from {path}: {raw}"
            );
        }
    }
    // Even a Host-guard 403: no CORS header.
    let raw = http_full(port, "GET", "/api/summary?days=1", None, None).await;
    assert!(
        !raw.to_lowercase().contains("access-control-allow-origin"),
        "no CORS header on the API"
    );
    let raw = http_full(port, "GET", "/", None, None).await;
    assert!(
        !raw.to_lowercase().contains("access-control-allow-origin"),
        "the guard/root does not open CORS: {}",
        raw.chars().take(80).collect::<String>()
    );
}

/// **Invariant 10** — no GitHub repository content served by the API: a
/// GitHub-source project's `project_doc` route is an explicit 404
/// (nothing is stored on disk, SPEC-014).
#[tokio::test]
async fn github_project_doc_is_404() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db_path = dir.path().join("nexus.db");
    let store = Store::open(&db_path).await.expect("store");
    let memory = std::sync::Arc::new(nexus_core::auth::MemoryTokenStore::new());
    let state =
        AppState::with_token_store(store, UiSource::Absent, dir.path().join("cache"), memory);
    let app = create_router(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let port = listener.local_addr().expect("addr").port();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    // A local bare upstream (file://): the creation scan is 100%
    // local, the GitHub API is the stub (GET /repos/{owner}/{repo}).
    let stub = GithubStub::spawn();
    let upstream = fixtures_upstream(dir.path().join("fixtures")).await;
    put_settings(port, "github_api_base", &stub.base).await;
    put_settings(
        port,
        "github_git_base",
        &format!(
            "file://{}",
            upstream
                .parent()
                .and_then(|parent| parent.parent())
                .expect("base")
                .display()
        ),
    )
    .await;

    let body = serde_json::json!({
        "source": { "kind": "github", "owner": "ada", "repo": "katana", "ref": "main" },
    })
    .to_string();
    let (status, raw) = post_json(port, "/api/projects", &body).await;
    assert_eq!(status, 201, "local creation of the GitHub project: {raw}");
    let id = parse_json(&raw)["data"]["id"]
        .as_str()
        .expect("id")
        .to_string();
    wait_project_settled(port, &id).await;

    // A GitHub project's DOC is an explicit 404 — NEVER repository
    // content served by the API (SPEC-014: nothing on disk).
    let (status, raw) = get(port, &format!("/api/projects/{id}/doc?path=README.md")).await;
    assert_eq!(status, 404, "{raw}");
    let error = &parse_json(&raw)["error"];
    assert_eq!(error["code"], "not_found");
    assert!(
        error["message"]
            .as_str()
            .expect("message")
            .contains("nothing is stored on disk"),
        "message explicite : {raw}"
    );
    // The asset too.
    let (status, _) = get(port, &format!("/api/projects/{id}/asset?path=assets/x.svg")).await;
    assert_eq!(status, 404);
}

/// A local bare repository `fixtures/upstream/ada/katana.git` (two commits),
/// the URL `{git_base}/ada/katana.git` resolves with git_base = …/fixtures.
async fn fixtures_upstream(fixtures: std::path::PathBuf) -> std::path::PathBuf {
    let work = fixtures.join("katana-work");
    std::fs::create_dir_all(&work).expect("mkdir");
    let run = |args: &[&str], cwd: &std::path::Path| {
        let output = std::process::Command::new("git")
            .args(args)
            .current_dir(cwd)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_NAME", "Ada")
            .env("GIT_AUTHOR_EMAIL", "ada@example.com")
            .env("GIT_COMMITTER_NAME", "Ada")
            .env("GIT_COMMITTER_EMAIL", "ada@example.com")
            .output()
            .expect("git");
        assert!(
            output.status.success(),
            "git {args:?} : {}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    run(&["init", "-q", "-b", "main"], &work);
    std::fs::write(work.join("README.md"), "# Titre\n\nTexte.\n").expect("write");
    std::fs::write(work.join("src.ts"), "export const a = 1;\n").expect("write");
    run(&["add", "-A"], &work);
    run(&["commit", "-q", "-m", "init"], &work);
    let bare = fixtures.join("upstream").join("ada").join("katana.git");
    std::fs::create_dir_all(bare.parent().expect("parent")).expect("mkdir");
    run(
        &[
            "clone",
            "-q",
            "--mirror",
            &work.to_string_lossy(),
            &bare.to_string_lossy(),
        ],
        &fixtures,
    );
    bare
}

/// **Invariant 1 (logs)** — the `ghu_`/`ghr_` shapes redacted from the
/// logs: the anti-secret filter bans the GitHub patterns (independent of
/// any recorded secret) AND the dynamic values (the exact bundle +
/// its computed Basic shape).
#[tokio::test]
async fn log_redaction_covers_ghu_ghr() {
    let filter = nexus_api::logging::secrets::SecretFilter::patterns_only();
    // The PATTERNS: any long-enough ghu_/ghr_ shape is redacted,
    // anywhere in the line (a real token's random suffix is
    // rebuilt at runtime — never a test literal).
    let suffix = "Ab1_de2Xy3".repeat(4);
    for prefix in ["ghu_", "ghr_", "ghp_", "gho_", "ghs_"] {
        let token = format!("{prefix}{suffix}");
        let line = format!("leaked {token} end");
        let out = filter.redact(&line);
        assert!(!out.contains(&token), "{prefix} must be redacted: {out}");
        assert!(out.contains("[redacted]"), "{out}");
    }
    // The dynamic VALUES: a test's bundle (v1 JSON) is
    // built at runtime, its computed shapes (Basic) too — the
    // redaction removes them all.
    let access = format!("ghu_dyn{}", "x9Y_2zWq5".repeat(5));
    let refresh = format!("ghr_dyn{}", "k3Rm_7Tb1".repeat(5));
    let bundle = nexus_core::auth::TokenBundle {
        v: 1,
        access: access.clone(),
        refresh: refresh.clone(),
        expires_at: "2026-12-08T20:12:34Z".to_string(),
        login: "n3xusforge".to_string(),
    };
    let filter = nexus_api::logging::secrets::SecretFilter::from_token(Some(&access));
    let basic = nexus_core::auth::basic_auth_value(&access);
    for line in [
        bundle.serialize(),
        format!("token {access} refresh {refresh}"),
        format!("header {basic}"),
        format!("Basic {}", nexus_core::auth::basic_auth_value(&refresh)),
    ] {
        let out = filter.redact(&line);
        assert!(!out.contains(&access), "banned access: {out}");
        assert!(!out.contains(&refresh), "banned refresh: {out}");
        assert!(!out.contains(&basic), "banned Basic shape: {out}");
    }
}

/// **Invariant 2 + 11** — EGRESS allowlist: github.com and
/// api.github.com (and their protocol endpoints) are the ONLY
/// recipients.
///
/// Proof in three parts:
/// 1. **full journey** over both stubs (oauth_base AND api_base point
///    there): ALL outgoing calls go through the stub's journal
///    — REST = GET /user* only, OAuth = the two /login/* endpoints
///    only;
/// 2. **static check** of the code: no http(s) URL of the code outside
///    github.com / api.github.com (outside comments and loopback test
///    bases);
/// 3. **no telemetry crate** in the workspace.
#[tokio::test]
async fn egress_allowlist_is_github_only() {
    // [1] Full journey: all GitHub goes through THE STUB, which sees
    // every byte leaving the HTTP layer.
    let (port, tokens) = spawn_server_with_memory_tokens().await;
    let stub = GithubStub::spawn();
    put_settings(port, "github_api_base", &stub.base).await;
    put_settings(port, "github_oauth_base", &stub.base).await;
    inject_bundle(
        &tokens,
        "ghu_egress000000000000000000000000a",
        "ghr_egress00000000000000000000000a",
        "n3xusforge",
        8,
    );
    stub.set_repos_page(
        42,
        1,
        &install_repos_payload(1, &[stub_repo("octocat", "solo", false)]),
    );
    stub.token_script(&[app_grant(
        "ghu_egress000000000000000000000000a",
        "ghr_egress00000000000000000000000a",
    )]);
    let _ = get(port, "/api/auth/github").await;
    let _ = post_json(port, "/api/auth/github/start", "").await;
    let _ = post_json(port, "/api/auth/github/poll", "").await;
    let _ = get(port, "/api/auth/github").await;
    let _ = get(port, "/api/github/repos").await;
    let _ = get(port, "/api/github/repos?page=2").await;
    let rest = stub.rest();
    assert!(!rest.is_empty(), "the journey talked to the REST stub");
    for request in &rest {
        assert!(
            request.path.starts_with("/user") || request.path.starts_with("/repos/"),
            "GitHub REST = /user* (+ /repos/* for the SPEC-008 creation): {}",
            request.path
        );
    }
    let oauth = &stub.shared.lock().expect("stub state").oauth;
    for (method, path, _) in oauth {
        assert!(
            path == "/login/device/code" || path == "/login/oauth/access_token",
            "OAuth = the two protocol endpoints: {path}"
        );
        assert_eq!(method, "POST");
    }

    // [2] STATIC check: no http(s) URL of the CODE (the crates'
    // sources, comments excluded) targets another host than
    // github.com / api.github.com — the loopback test bases
    // (127.0.0.1, localhost) are stubs, not egress.
    let workspace = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("workspace");
    let mut sources = Vec::new();
    collect_rs_files(&workspace.join("crates"), &mut sources);
    assert!(sources.len() > 10, "the workspace sources are there");
    for file in &sources {
        let Ok(text) = std::fs::read_to_string(file) else {
            continue;
        };
        for (index, line) in text.lines().enumerate() {
            let trimmed = line.trim_start();
            // Outside comments (doc included) — the Contract says
            // "outside docs/comments".
            if trimmed.starts_with("//") {
                continue;
            }
            for occurrence in occurrences_of(line, "http://")
                .into_iter()
                .chain(occurrences_of(line, "https://"))
            {
                let Some(authority) = authority_at(line, occurrence) else {
                    continue;
                };
                let allowed = matches!(
                    authority.as_str(),
                    "github.com" | "api.github.com" | "127.0.0.1" | "localhost"
                ) || authority.ends_with(".github.com");
                assert!(
                    allowed,
                    "URL outside the allowlist in {}:{} — \"{}\"",
                    file.display(),
                    index + 1,
                    authority
                );
            }
        }
    }

    // [3] Zero telemetry: no known data-export crate in
    // the workspace's Cargo.tomls.
    let mut manifests = Vec::new();
    collect_files(&workspace, "Cargo.toml", &mut manifests);
    let telemetry = [
        "sentry",
        "opentelemetry",
        "datadog",
        "posthog",
        "mixpanel",
        "amplitude",
        "segment",
        "newrelic",
        "bugsnag",
        "prometheus",
        "otel",
        "analytics",
        "telemetry",
    ];
    for manifest in &manifests {
        let text = std::fs::read_to_string(manifest).unwrap_or_default();
        let mut in_deps = false;
        for line in text.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with('[') {
                in_deps = trimmed.starts_with("[dependencies]")
                    || trimmed.starts_with("[dev-dependencies]")
                    || trimmed.starts_with("[build-dependencies]");
                continue;
            }
            // A dependency NAME (a declaration's key), not a
            // comment word — "segment" is not Segment.
            let Some((key, _)) = trimmed.split_once('=') else {
                continue;
            };
            if !in_deps {
                continue;
            }
            let key = key.trim().to_lowercase();
            for needle in telemetry {
                if key == needle {
                    panic!(
                        "telemetry crate detected in {}: {trimmed}",
                        manifest.display()
                    );
                }
            }
        }
    }
}

/// Every `.rs` file under `root` (recursive, sorted for the
/// determinism of the failure messages).
fn collect_rs_files(root: &std::path::Path, into: &mut Vec<std::path::PathBuf>) {
    collect_files(root, ".rs", into);
}

fn collect_files(root: &std::path::Path, suffix: &str, into: &mut Vec<std::path::PathBuf>) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_files(&path, suffix, into);
        } else if path.to_string_lossy().ends_with(suffix) {
            into.push(path);
        }
    }
    into.sort();
}

/// The positions of ALL occurrences of `needle` in `text`.
fn occurrences_of(text: &str, needle: &str) -> Vec<usize> {
    let mut positions = Vec::new();
    let mut search_from = 0;
    while let Some(at) = text[search_from..].find(needle) {
        let absolute = search_from + at;
        positions.push(absolute);
        search_from = absolute + needle.len();
        if search_from >= text.len() {
            break;
        }
    }
    positions
}

/// The authority (host) of a literal URL starting at `at` in `line`
/// (scheme included) — `None` for a format placeholder
/// (`http://{addr}`: the base is an injected stub, not a fixed URL).
fn authority_at(line: &str, at: usize) -> Option<String> {
    let rest = &line[at..];
    let scheme_len = if rest.starts_with("https://") {
        "https://".len()
    } else if rest.starts_with("http://") {
        "http://".len()
    } else {
        return None;
    };
    // A URL with userinfo (`scheme://user:…@host`) is not an egress
    // base — it is an anti-leak test fixture: skipped.
    let upto_path = rest[scheme_len..]
        .find('/')
        .unwrap_or(rest.len() - scheme_len);
    if rest[scheme_len..scheme_len + upto_path].contains('@') {
        return None;
    }
    let authority: String = rest[scheme_len..]
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '[' | ']'))
        .collect();
    if authority.is_empty() || authority.contains('{') {
        return None;
    }
    Some(authority)
}

#[tokio::test]
async fn fs_list_serves_one_level_of_directories_with_the_home_default() {
    let (port, _db) = spawn_server().await;
    let root = tempfile::tempdir().expect("tempdir");
    // Two folders (case-insensitive sort: alpha < Beta), one file
    // (NEVER listed) and a subfolder (one level listed here).
    std::fs::create_dir(root.path().join("Beta")).expect("mkdir");
    std::fs::create_dir(root.path().join("alpha")).expect("mkdir");
    std::fs::create_dir(root.path().join("alpha").join("inner")).expect("mkdir");
    std::fs::write(root.path().join("secret.txt"), b"never listed").expect("write");

    let path = root.path().to_string_lossy().to_string();
    let (status, raw) = get(port, &format!("/api/fs/list?path={}", urlencode(&path))).await;
    assert_eq!(status, 200, "{raw}");
    let data = &parse_json(&raw)["data"];
    // The server canonicalizes the paths it serves (established
    // behavior; on macOS the temp folders live under /var, a symlink
    // to /private/var): the expectation built from std::env::temp_dir()
    // is canonicalized too — SAME helper as every path contract.
    let root_canonical = canonical_path(root.path());
    assert_eq!(data["path"], root_canonical.to_string_lossy().to_string());
    // parent = the folder above (tempfile's tmpdir, existing).
    assert_eq!(
        data["parent"].as_str().expect("parent"),
        root_canonical.parent().expect("parent").to_string_lossy()
    );
    let dirs = data["dirs"].as_array().expect("dirs");
    let names: Vec<&str> = dirs
        .iter()
        .map(|dir| dir["name"].as_str().expect("name"))
        .collect();
    assert_eq!(
        names,
        vec!["alpha", "Beta"],
        "case-insensitive alphabetical sort"
    );
    assert!(dirs.iter().all(|dir| dir["path"].as_str().is_some()));
    // No file: `secret.txt` and `alpha`'s content are absent.
    assert!(!names.contains(&"secret.txt"));
    assert!(!names.contains(&"inner"));

    // Default: the serve process's home folder (env HOME here —
    // same process as the tests).
    let (status, raw) = get(port, "/api/fs/list").await;
    assert_eq!(status, 200, "{raw}");
    let data = &parse_json(&raw)["data"];
    let home = std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .expect("the platform home (HOME / USERPROFILE)");
    assert_eq!(
        data["path"].as_str().expect("path"),
        canonical_path(std::path::Path::new(&home)).to_string_lossy()
    );

    // Racine : parent null — UNIX: the filesystem root `/` (not
    // absolute under Windows: the drive-root parent handling is the
    // app's unit contract, covered elsewhere). SPEC-063: the call is
    // OMITTED on Windows (the lead's option: the path-less default is
    // covered by the first assert above).
    #[cfg(unix)]
    {
        let (status, raw) = get(port, "/api/fs/list?path=/").await;
        assert_eq!(status, 200, "{raw}");
        assert_eq!(parse_json(&raw)["data"]["parent"], serde_json::Value::Null);
    }
}

/// The canonical form of a test root — the expectation side of every
/// path contract. The server canonicalizes the paths it serves (on
/// macOS the temp folders live under `/var`, a symlink to
/// `/private/var`): any expectation built from `std::env::temp_dir()`
/// or `$HOME` goes through THIS helper — never a hand-rolled
/// canonicalize again (SPEC-063).
fn canonical_path(path: &std::path::Path) -> std::path::PathBuf {
    std::fs::canonicalize(path).expect("canonical path (contract expectation)")
}

/// Encoding of a query parameter (the test paths have no
/// characters to escape, but the function keeps the call honest).
fn urlencode(raw: &str) -> String {
    raw.bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b'.' | b'_' | b'-' => {
                (byte as char).to_string()
            }
            other => format!("%{other:02X}"),
        })
        .collect()
}

#[tokio::test]
async fn fs_list_rejects_relative_missing_paths_and_enforces_host_guard() {
    let (port, _db) = spawn_server().await;

    // Relative path → 422 invalid_input, clear message.
    let (status, raw) = get(port, "/api/fs/list?path=relative/dir").await;
    assert_eq!(status, 422, "{raw}");
    let error = &parse_json(&raw)["error"];
    assert_eq!(error["code"], "invalid_input");
    assert!(
        error["message"]
            .as_str()
            .expect("message")
            .contains("absolute"),
        "message clair : {raw}"
    );

    // Missing path → 422 invalid_input, never the raw system error
    // (no "No such file or directory (os error 2)" in the message).
    let missing = format!("{}/does-not-exist", std::env::temp_dir().display());
    let (status, raw) = get(port, &format!("/api/fs/list?path={}", urlencode(&missing))).await;
    assert_eq!(status, 422, "{raw}");
    let error = &parse_json(&raw)["error"];
    assert_eq!(error["code"], "invalid_input");
    let message = error["message"].as_str().expect("message");
    assert!(message.contains("readable directory"), "{raw}");
    assert!(!message.contains("os error"), "neutral message: {raw}");

    // Host guard (anti DNS-rebinding): the API route goes through the
    // same layer as the rest — a Host outside the allowlist is a 403.
    let (status, raw) = http_request(
        port,
        "GET",
        "/api/fs/list",
        Some("evil.example"),
        None,
        None,
    )
    .await;
    assert_eq!(status, 403, "{raw}");
    assert_eq!(parse_json(&raw)["error"]["code"], "forbidden");
}

// ---------------------------------------------------------------------------
// SPEC-023 — the async contract: the spec's named tests
// ---------------------------------------------------------------------------

/// An ephemeral server whose GitHub CACHE is ISOLATED (tmp/ and mirrors/
/// inside a tempdir — never the machine's real cache, which the
/// "tmp purged" proof would read). Returns (port, cache, db_path).
async fn spawn_server_isolated() -> (u16, std::path::PathBuf, std::path::PathBuf) {
    let dir = tempfile::tempdir().expect("tempdir");
    let cache_dir = tempfile::tempdir().expect("tempdir cache");
    let db_path = dir.path().join("nexus.db");
    let store = Store::open(&db_path).await.expect("store");
    let state = AppState::with_cache_dir(store, UiSource::Absent, cache_dir.path().to_path_buf());
    let app = create_router(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let port = listener.local_addr().expect("addr").port();
    let keep = (dir, cache_dir);
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
        drop(keep);
    });
    (port, std::path::PathBuf::new(), db_path)
}

/// A minimal stub of the GitHub REST API (`GET /repos/{owner}/{repo}`) —
/// creating a GitHub source requires it (default_branch + size, REST
/// docs "Repositories"). Returns the base (`http://127.0.0.1:port`).
async fn spawn_repo_info_stub(default_branch: &str) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("stub bind");
    let addr = listener.local_addr().expect("stub addr");
    let body = serde_json::json!({ "default_branch": default_branch, "size": 1 }).to_string();
    tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            let body = body.clone();
            tokio::spawn(async move {
                use tokio::io::{AsyncReadExt, AsyncWriteExt};
                let mut buf = vec![0_u8; 4096];
                let _ = stream.read(&mut buf).await;
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(head.as_bytes()).await;
                let _ = stream.write_all(body.as_bytes()).await;
            });
        }
    });
    format!("http://{addr}")
}

/// A bare upstream `<fixtures>/upstream/<owner>/<repo>.git` from a
/// working repository (the test clones' `file://` target).
fn make_bare(work: &Path, target: &Path) {
    let out = std::process::Command::new("git")
        .args([
            "clone",
            "-q",
            "--mirror",
            &work.to_string_lossy(),
            &target.to_string_lossy(),
        ])
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .expect("bare clone");
    assert!(
        out.status.success(),
        "miroir bare : {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// Sets up a GitHub project ready to scan (API stub + file:// upstream) —
/// the ephemeral clone goes through tmp/scan-*, the scan settles through the database.
async fn setup_github_project(
    port: u16,
    work: &Path,
    fixtures: &Path,
    owner: &str,
    repo: &str,
) -> String {
    make_bare(
        work,
        &fixtures
            .join("upstream")
            .join(owner)
            .join(format!("{repo}.git")),
    );
    let stub = spawn_repo_info_stub("main").await;
    put_settings(port, "github_api_base", &stub).await;
    put_settings(
        port,
        "github_git_base",
        &format!("file://{}/upstream", fixtures.display()),
    )
    .await;
    let body = format!(
        r#"{{"source":{{"kind":"github","owner":"{owner}","repo":"{repo}","ref":"main"}},"name":"{repo}"}}"#
    );
    let (status, raw) = post_json(port, "/api/projects", &body).await;
    assert_eq!(status, 201, "{raw}");
    let id = parse_json(&raw)["data"]["id"]
        .as_str()
        .expect("id")
        .to_string();
    wait_project_settled(port, &id).await;
    id
}

/// 202 `ScanAccepted`, outcome through SSE, 409 kept on double
/// trigger (lock taken at the request).
#[tokio::test]
async fn scan_refresh_is_202_and_progresses_via_sse() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db_path = dir.path().join("nexus.db");
    let store = Store::open(&db_path).await.expect("store");
    let cache = tempfile::tempdir().expect("tempdir cache");
    let state = AppState::with_cache_dir(store, UiSource::Absent, cache.path().to_path_buf());
    let app = create_router(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let port = listener.local_addr().expect("addr").port();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    // A repository big enough for the "in progress" window to be observable
    // (a cold rescan's numstat pass takes hundreds of ms there).
    let big = create_big_repo("refreshed", 2000);
    let repo_path = big.path.to_string_lossy().to_string();
    let body = format!(r#"{{"path":{repo_path:?}, "name":"refreshed"}}"#);
    let (_, raw) = post_json(port, "/api/projects", &body).await;
    let id = parse_json(&raw)["data"]["id"]
        .as_str()
        .expect("id")
        .to_string();
    wait_project_settled(port, &id).await;

    // NEW work: the rescan must not take the warm path
    // (unchanged sha = instant rewrite) — the "in progress" window must
    // be real.
    append_commit(&big.path, "more work", "four\nfive\n");

    // SSE reader wired BEFORE the trigger.
    let project_id = id.clone();
    let (ready, _flag, events) = collect_events_shared(port, move |name, data| {
        name == "scan.done" && data["project_id"].as_str() == Some(project_id.as_str())
    })
    .await;
    ready.await.expect("SSE ready");

    // 202 ScanAccepted — the outcome no longer lives in the response.
    // SPEC-033: the settle witnesses are deterministic from the run's
    // creation (the running switch and the 409's window both follow it).
    let runs_before = run_count(&db_path, &id).await;
    let accepted = scan_accepted(port, &id).await;
    wait_run_created(&db_path, &id, runs_before).await;
    assert_eq!(
        accepted["data"]["projectId"],
        id.as_str(),
        "ScanAccepted carries the id: {accepted}"
    );

    // A second trigger WHILE the job runs → 409 scan_in_progress
    // (immediately after the 202: the job just opened, it cannot
    // have finished — a cold 2000-commit repository's numstat window does
    // not fit in one HTTP round trip).
    let (status, raw) = post_json(port, &format!("/api/projects/{id}/scan"), "").await;
    assert_eq!(status, 409, "{raw}");
    assert_eq!(parse_json(&raw)["error"]["code"], "scan_in_progress");

    // The project switches to `running` — written BY THE JOB, right after
    // the run's opening (SPEC-024: "the run first, the switch
    // next"; a `running` project without a run can no longer be born). The
    // switch lands a few ms after the 202: hydration stays true
    // (any page loaded during the job sees "in progress"), the wait
    // is bounded.
    wait_project_running(port, &id).await;
    let (_, raw) = get(port, &format!("/api/projects/{id}")).await;
    assert_eq!(parse_json(&raw)["data"]["status"], "running", "{raw}");

    // The outcome arrives over SSE: started + done for THIS project.
    let seen = tokio::time::timeout(Duration::from_secs(20), events).await;
    let (seen, how) = seen.expect("the scan never finished").expect("events");
    assert!(
        seen.iter()
            .any(|(name, data)| name == "scan.started" && data["project_id"] == id.as_str()),
        "scan.started missing: {seen:?} — the capture ended: {how}"
    );
    assert!(
        seen.iter()
            .any(|(name, data)| name == "scan.done" && data["project_id"] == id.as_str()),
        "scan.done missing: {seen:?}"
    );
    wait_project_settled(port, &id).await;
    let (_, raw) = get(port, &format!("/api/projects/{id}")).await;
    assert_eq!(parse_json(&raw)["data"]["status"], "ok", "{raw}");
}

/// `scan.failed` carries `duration_ms` (total run duration, same definition
/// as `scan.done`).
#[tokio::test]
async fn scan_failed_event_carries_duration_ms() {
    let (port, _cache_unused, _db) = spawn_server_isolated().await;
    let repo = create_repo(
        "doomed-later",
        &[("init", 0, "09:00", vec![("a.ts", "x\n")])],
    );
    let repo_path = repo.path.to_string_lossy().to_string();
    let body = format!(r#"{{"path":{repo_path:?}, "name":"doomed-later"}}"#);
    let (_, raw) = post_json(port, "/api/projects", &body).await;
    let id = parse_json(&raw)["data"]["id"]
        .as_str()
        .expect("id")
        .to_string();
    wait_project_settled(port, &id).await;

    // The repository disappears: the job's scan fails (`repo missing`).
    drop(repo);

    let project_id = id.clone();
    let (ready, _flag, events) = collect_events_shared(port, move |name, data| {
        (name == "scan.failed" || name == "scan.done")
            && data["project_id"].as_str() == Some(project_id.as_str())
    })
    .await;
    ready.await.expect("SSE ready");
    let _accepted = scan_accepted(port, &id).await;
    let seen = tokio::time::timeout(Duration::from_secs(20), events).await;
    let (seen, how) = seen.expect("the scan never finished").expect("events");
    let failure = seen
        .iter()
        .find(|(name, data)| name == "scan.failed" && data["project_id"] == id.as_str())
        .unwrap_or_else(|| panic!("scan.failed expected — the capture ended: {how}"));
    assert_eq!(failure.1["error"], "repo missing");
    let duration = failure.1["duration_ms"]
        .as_i64()
        .expect("duration_ms carried by scan.failed");
    assert!(duration >= 0, "total run duration: {duration}");
    wait_project_settled(port, &id).await;
    let (_, raw) = get(port, &format!("/api/projects/{id}")).await;
    assert_eq!(parse_json(&raw)["data"]["status"], "error", "{raw}");
}

/// A long message is stored and served WHOLE (`/api/projects`,
/// `/api/projects/:id`) — no server truncation: the list truncates
/// the DISPLAY in CSS (24ch + tooltip), the data stays complete.
#[tokio::test]
async fn error_message_never_truncated_by_the_server() {
    let (port, _cache_unused, db_path) = spawn_server_isolated().await;
    let repo = create_repo("chatty", &[("init", 0, "09:00", vec![("a.ts", "x\n")])]);
    let repo_path = repo.path.to_string_lossy().to_string();
    let body = format!(r#"{{"path":{repo_path:?}, "name":"chatty"}}"#);
    let (_, raw) = post_json(port, "/api/projects", &body).await;
    let id = parse_json(&raw)["data"]["id"]
        .as_str()
        .expect("id")
        .to_string();
    wait_project_settled(port, &id).await;

    // A LONG failure message (a timeout's canonical shape, step + real
    // delay + remedy) written through the same path as the scan (`set_scan_status`
    // copies the message as is — no truncation anywhere).
    let long = "Reading history took longer than the 300 s scan limit. Raise the limit in \
                Settings → Advanced, or keep a local copy to scan faster next time. \
                This continuation exists to prove the API layer never truncates the \
                stored message: the list will cut the DISPLAY to 24 characters with \
                a full tooltip, the dialog and the detail page show the whole text.";
    assert!(
        long.chars().count() > 300,
        "the message exceeds any truncation"
    );
    {
        let store = Store::open(&db_path).await.expect("store");
        store
            .set_scan_status(
                id.parse().expect("numeric id"),
                nexus_store::models::ProjectStatus::Error,
                Some(long),
                "2026-01-05T12:00:00+01:00",
            )
            .await
            .expect("set_scan_status");
        store.close().await;
    }

    // Served WHOLE at both endpoints.
    let (_, raw) = get(port, "/api/projects").await;
    let response = parse_json(&raw);
    let served = response["data"][0]["error"].as_str().expect("error");
    assert_eq!(served, long, "the list's message is whole: {}", response);
    let (_, raw) = get(port, &format!("/api/projects/{id}")).await;
    let response = parse_json(&raw);
    let served = response["data"]["error"].as_str().expect("error");
    assert_eq!(
        served, long,
        "the detail page's message is whole: {}",
        response
    );
}

/// The connection is closed mid-scan: the job finishes DETACHED —
/// `scan.done` emitted, status written, `activeScans` back to 0, tmp purged
/// (disconnection no longer cancels the job, SPEC-023 §4).
#[tokio::test]
async fn client_disconnect_mid_scan_job_still_completes() {
    // SPEC-063 (wave 19): the server is a SUBPROCESS (the github_sources
    // pattern: nexus_bin + the serve log). The SHIM-SLOWED fixture needs
    // the shim env block on the SERVER process (Command::env — the
    // in-process server would need the PROCESS environment, untouchable:
    // set_var is unsafe and the workspace forbids unsafe). The
    // clone-sleep makes the job's running window DETERMINISTIC: the
    // wave-18 race was INVERTED — the fixture's scan finished BEFORE the
    // first poll (the break gestures only ever saw `ok`, the capture
    // branched after the fact).
    let dir = tempfile::tempdir().expect("tempdir");
    let cache = tempfile::tempdir().expect("tempdir cache");
    let fixtures = tempfile::tempdir().expect("tempdir fixtures");
    let shim_dir = tempfile::tempdir().expect("tempdir shim");
    // The clone-sleep 10s: enough for the break to land inside it, short
    // enough for the file's budget (the creation AND the refresh each
    // pay one).
    let shim = GitShim::install(shim_dir.path(), 10);

    let port = {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("bind");
        listener.local_addr().expect("addr").port()
    };
    let log_path = dir.path().join(format!("nexus-serve-{port}.log"));
    let mut command = std::process::Command::new(nexus_bin());
    command
        .arg("serve")
        .arg("--port")
        .arg(port.to_string())
        .arg("--data-dir")
        .arg(dir.path())
        .arg("--cache-dir")
        .arg(cache.path())
        .stdout(std::process::Stdio::null())
        .stderr(std::fs::File::create(&log_path).expect("serve log"));
    shim.apply_to(&mut command, true);
    // The child is killed on drop — the test's end AND its panics: no
    // orphan serve process survives the harness.
    let _server = {
        struct ServeChild(std::process::Child);
        impl Drop for ServeChild {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
        ServeChild(command.spawn().expect("spawn nexus serve"))
    };

    // Readiness: the API answers on /api/summary (the loopback EXPLICIT
    // — Windows resolves `localhost` to ::1 first; the raw connect probe
    // tolerates the pre-bind refusals — http_request panics on them).
    let ready_deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
        if tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .is_ok()
        {
            let (status, _) = get(port, "/api/summary?days=1").await;
            if status == 200 {
                break;
            }
        }
        assert!(
            tokio::time::Instant::now() < ready_deadline,
            "nexus subprocess never ready on port {port} — {}:\n{}",
            log_path.display(),
            dump_serve_log(&log_path)
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    }

    // A GitHub repository big enough to keep the job going through the break.
    let big = create_big_repo("disconnect", 900);
    let id = setup_github_project(port, &big.path, fixtures.path(), "ada", "disconnect").await;

    // NEW work (pushed to the upstream): the rescan must not
    // take the warm path — the job REALLY lives through the break.
    append_commit(&big.path, "more work", "four\nfive\n");
    push_bare(
        &big.path,
        &fixtures
            .path()
            .join("upstream")
            .join("ada")
            .join("disconnect.git"),
    );

    // Grace after the settle: the creation job's lock is released
    // a few micro-cycles after the `ok` status — the POST below must
    // find the lock FREE (otherwise 409, no job, no done).
    wait_all_settled(port).await;

    // Grace after the settle: the creation job's lock is released
    // a few micro-cycles after the `ok` status — the POST below must
    // find the lock FREE (otherwise 409, no job, no done).
    wait_all_settled(port).await;

    // The database of the SUBPROCESS, read in place (WAL tolerates the
    // concurrent reader — the github_sources pattern): the run rows are
    // the honest RECEIPT of the break gestures below.
    let db_path = dir.path().join("nexus.db");
    let store = Store::open(&db_path)
        .await
        .expect("store (gesture receipts)");
    let numeric_id: i64 = id.parse().expect("numeric id");
    let runs_before = store
        .scan_runs_for_project(numeric_id)
        .await
        .expect("runs before the breaks")
        .len();

    // POST sent then connection BROKEN even before reading the
    // response: hyper abandons the HANDLER's future — the job, on its side, was
    // already spawned and no longer depends on the connection.
    // SPEC-063 (wave 18): ONE attempt can land on a lock the settle
    // believed free (a job tail outlasting the settled DB state under
    // the windows load — the dispatcher answers 409 to the dead socket
    // and NO job exists: the capture stayed empty for 4 waves). The
    // break is REPEATED until the job actually starts.
    // Run 50436768941 (windows, suite under contention): a gesture can
    // also be swallowed BEFORE the dispatch — the client's RST (the
    // deliberate break) beats hyper's request parse, no handler runs,
    // NO job exists, and the status stayed `ok` for the whole deadline
    // (the capture logged "the cap fired after 0 event(s)"). The
    // gesture's receipt is now the RUN ROW: the dispatcher spawns the
    // job whatever the socket's fate, and the job writes its run at
    // start (SPEC-024). Each gesture is retried until ITS run exists —
    // the receipt, not a guess, ends the loop.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        {
            use tokio::io::AsyncWriteExt;
            let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
                .await
                .expect("connect");
            let request = format!(
                "POST /api/projects/{id}/scan HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: 0\r\n\r\n"
            );
            stream.write_all(request.as_bytes()).await.expect("write");
            // Hold the connection ~200ms before the break: run
            // 50438711602 (windows, suite under contention) proved the
            // gesture swallowed BEFORE the dispatch — the RST of an
            // immediate drop discards the request bytes before the
            // descheduled serve process parses them ("no run written
            // past 1" across the whole deadline: systematic, not a
            // lottery). The hold lets the parse + dispatch land; the
            // break STILL happens before any byte of the response is
            // read, and MID-JOB (the clone-sleep runs ≥10s) — the
            // SPEC-023 §4 property is intact. The run receipt below
            // stays the arbiter: a gesture still swallowed is retried.
            tokio::time::sleep(Duration::from_millis(200)).await;
            drop(stream);
        }
        // The gesture's receipt: the run row of THIS gesture (bounded —
        // the dispatch and the run's opening are milliseconds away; past
        // it, the gesture was swallowed by the RST race and the break is
        // repeated).
        let receipt_deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        let mut received = 0_usize;
        while tokio::time::Instant::now() < receipt_deadline {
            let runs = store
                .scan_runs_for_project(numeric_id)
                .await
                .expect("runs after the break")
                .len();
            if runs > runs_before {
                received = runs;
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        if received > 0 {
            break;
        }
        let (_, raw) = get(port, &format!("/api/projects/{id}")).await;
        assert!(
            tokio::time::Instant::now() < deadline,
            "the scan job never started despite the repeated breaks (no run written past {runs_before}): {raw}"
        );
    }

    // SSE reader AFTER the run's creation (the receipt above): the LIVE
    // witness of the job's end — its 60s cap now measures a job really
    // in flight, not a start that never happened.
    // SPEC-063 (wave 18): the capture no longer GATES the test — under
    // the windows runner its death (or a 409 storm on a lock the settle
    // believed free) produced an empty capture that concluded from
    // nothing; the PROPERTY is proven by the PERSISTENT layer below
    // (the ring replay) and by the database truth. The capture still
    // runs and LOGS its end reason (eof / read error / cap / stop) for
    // the windows-socket investigation.
    let project_id = id.clone();
    let (_ready, _flag, _events) = collect_events_shared(port, move |name, data| {
        name == "scan.done" && data["project_id"].as_str() == Some(project_id.as_str())
    })
    .await;
    _ready.await.expect("SSE ready");

    // The job finishes anyway — the DATABASE truth gates the test now:
    // status leaves `running`, activeScans 0. SPEC-063: the deadline is
    // GENEROUS (300s — the windows runner scans a 900-file repo in
    // minutes: the clone + the numstat pass, the 2-vCPU budget shared
    // with 73 parallel tests; the wave-11 discipline). On timeout the
    // panic carries the project state (the app-side verdict evidence).
    let settle_deadline = tokio::time::Instant::now() + Duration::from_secs(300);
    loop {
        let (_, raw) = get(port, &format!("/api/projects/{id}")).await;
        let status = parse_json(&raw)["data"]["status"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        let (_, raw) = get(port, "/api/storage").await;
        let active = parse_json(&raw)["data"]["activeScans"]
            .as_i64()
            .unwrap_or(1);
        if status != "running" && active == 0 {
            break;
        }
        assert!(
            tokio::time::Instant::now() < settle_deadline,
            "the job never finished despite the disconnection (status {status}, activeScans {active}): {raw}"
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    }

    // scan.done is EMITTED and PERSISTENT: the replay ring (the
    // Last-Event-ID mechanism, proven green under Windows by
    // sse_resumes_from_last_event_id) carries the job's end to a client
    // that reconnects from the beginning — whatever happened to the
    // live capture above.
    {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut reader = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .expect("connect replay");
        reader
            .write_all(
                "GET /api/events HTTP/1.1\r\nHost: 127.0.0.1\r\nAccept: text/event-stream\r\nLast-Event-ID: 0\r\n\r\n"
                    .as_bytes(),
            )
            .await
            .expect("write replay request");
        tokio::time::sleep(Duration::from_millis(300)).await;
        let mut buffer = Vec::new();
        let _ = tokio::time::timeout(Duration::from_secs(5), reader.read_to_end(&mut buffer)).await;
        let text = String::from_utf8_lossy(&buffer);
        assert!(
            text.contains("event: scan.done"),
            "scan.done persisted in the replay ring despite the disconnection: {text}"
        );
        assert!(
            text.contains(id.as_str()),
            "the persisted scan.done carries the project id {id}: {text}"
        );
    }

    let (_, raw) = get(port, &format!("/api/projects/{id}")).await;
    assert_eq!(parse_json(&raw)["data"]["status"], "ok", "{raw}");
    let (_, raw) = get(port, "/api/storage").await;
    let storage = parse_json(&raw)["data"].clone();
    assert_eq!(storage["activeScans"], 0, "truthful activeScans: {storage}");
    assert_eq!(storage["tmpEntries"], 0, "tmp purged: {storage}");
}

/// `DELETE /api/projects/:id` answers 409 `scan_in_progress` during a
/// scan (the lock is taken at the request by the job), then 204 after.
#[tokio::test]
async fn delete_project_during_scan_is_409() {
    let (port, _cache_unused, db_path) = spawn_server_isolated().await;
    let repo = create_big_repo("deletable", 900);
    let repo_path = repo.path.to_string_lossy().to_string();
    let body = format!(r#"{{"path":{repo_path:?}, "name":"deletable"}}"#);
    let (_, raw) = post_json(port, "/api/projects", &body).await;
    let id = parse_json(&raw)["data"]["id"]
        .as_str()
        .expect("id")
        .to_string();
    wait_project_settled(port, &id).await;

    // NEW work: the in-flight job is a real scan (not the warm
    // path) — the 409's firing window is wide.
    append_commit(&repo.path, "more work", "four\nfive\n");
    // In-flight job (big repository): the delete is refused. SPEC-033:
    // the start signal is the RUN'S CREATION (written at the job's
    // start) — the `running` switch follows it and lasts the whole
    // 900-file numstat pass; observing it from a deterministic point
    // makes the DELETE's firing window airtight (otherwise the DELETE
    // could leave before the job's registration and pass (204), or the
    // running observation could race a fast close).
    let runs_before = run_count(&db_path, &id).await;
    let _accepted = scan_accepted(port, &id).await;
    wait_run_created(&db_path, &id, runs_before).await;
    wait_project_running(port, &id).await;
    let (status, raw) = http_request(
        port,
        "DELETE",
        &format!("/api/projects/{id}"),
        None,
        Some("application/json"),
        None,
    )
    .await;
    assert_eq!(status, 409, "{raw}");
    assert_eq!(
        parse_json(&raw)["error"]["code"],
        "scan_in_progress",
        "DELETE during a scan: {raw}"
    );

    // Job finished: the delete goes through again.
    wait_project_settled(port, &id).await;
    let (status, raw) = http_request(
        port,
        "DELETE",
        &format!("/api/projects/{id}"),
        None,
        Some("application/json"),
        None,
    )
    .await;
    assert_eq!(status, 204, "{raw}");
}

/// The SSE's `clone` and `write` steps (SPEC-023, additive): a GitHub
/// source emits `clone` (before the acquisition) and every source emits
/// `write` (before the write loop).
#[tokio::test]
async fn scan_progress_emits_clone_and_write_steps() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db_path = dir.path().join("nexus.db");
    let store = Store::open(&db_path).await.expect("store");
    let cache = tempfile::tempdir().expect("tempdir cache");
    let fixtures = tempfile::tempdir().expect("tempdir fixtures");
    let state = AppState::with_cache_dir(store, UiSource::Absent, cache.path().to_path_buf());
    let app = create_router(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let port = listener.local_addr().expect("addr").port();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let big = create_big_repo("steps", 300);
    let id = setup_github_project(port, &big.path, fixtures.path(), "ada", "steps").await;

    // NEW work (pushed to the upstream): the rescan is COLD —
    // clone, files, log, write really run.
    append_commit(&big.path, "more work", "four\nfive\n");
    push_bare(
        &big.path,
        &fixtures
            .path()
            .join("upstream")
            .join("ada")
            .join("steps.git"),
    );

    let project_id = id.clone();
    let (ready, _flag, events) = collect_events_shared(port, move |name, data| {
        name == "scan.done" && data["project_id"].as_str() == Some(project_id.as_str())
    })
    .await;
    ready.await.expect("SSE ready");
    let _accepted = scan_accepted(port, &id).await;
    let seen = tokio::time::timeout(Duration::from_secs(20), events).await;
    let (seen, how) = seen.expect("the scan never finished").expect("events");
    let steps: Vec<&str> = seen
        .iter()
        .filter(|(name, data)| name == "scan.progress" && data["project_id"] == id.as_str())
        .map(|(_, data)| data["step"].as_str().expect("step"))
        .collect();
    assert!(
        steps.contains(&"clone"),
        "the clone step is emitted before the acquisition: {steps:?} — the capture ended: {how}"
    );
    assert!(
        steps.contains(&"files") && steps.contains(&"log"),
        "the SPEC-013 steps remain: {steps:?}"
    );
    assert!(
        steps.contains(&"write"),
        "the write step is emitted before the write loop: {steps:?}"
    );
    // Order: clone precedes files (the clone OPENS the job).
    let clone_pos = steps.iter().position(|s| *s == "clone").expect("clone");
    let files_pos = steps.iter().position(|s| *s == "files").expect("files");
    assert!(clone_pos < files_pos, "clone avant files : {steps:?}");
}

/// Orphan `running` runs (crash, SIGKILL) are closed `cancelled` at
/// boot, the project status is restored from the captured state (`ok` stays
/// `ok`, no known state → dedicated `error`) and `activeScans` restarts from zero.
#[tokio::test]
async fn orphan_running_runs_are_closed_at_startup() {
    let dir = tempfile::tempdir().expect("tempdir");
    let cache_dir = tempfile::tempdir().expect("tempdir cache");
    let db_path = dir.path().join("nexus.db");
    // A residual database: two projects, a `running` run EACH —
    // one with a previous `ok` state, the other with no known state
    // (first creation interrupted).
    {
        let store = Store::open(&db_path).await.expect("store");
        let ok_project = nexus_store::models::NewProject {
            legacy_id: None,
            name: "was-ok".to_string(),
            path: "/unused".to_string(),
            source_kind: nexus_store::models::SourceKind::Local,
            github_owner: None,
            github_repo: None,
            github_ref: None,
            tests_globs: vec![],
            blacklist: vec![],
            roadmap_globs: vec![],
            color: None,
            timezone: "Europe/Paris".to_string(),
            status: nexus_store::models::ProjectStatus::Ok,
            error: None,
            imported_until: None,
            keep_offline: false,
        };
        let ok_id = store
            .upsert_project(&ok_project, "2026-01-05T12:00:00+01:00")
            .await
            .unwrap();
        let fresh_project = nexus_store::models::NewProject {
            status: nexus_store::models::ProjectStatus::Running,
            name: "was-fresh".to_string(),
            ..ok_project
        };
        let fresh_id = store
            .upsert_project(&fresh_project, "2026-01-05T12:00:00+01:00")
            .await
            .unwrap();
        store
            .start_scan_run(
                ok_id,
                nexus_store::models::ScanKind::Cold,
                "2026-01-05T12:00:01+01:00",
                Some("ok"),
            )
            .await
            .unwrap();
        store
            .start_scan_run(
                fresh_id,
                nexus_store::models::ScanKind::Cold,
                "2026-01-05T12:00:01+01:00",
                None,
            )
            .await
            .unwrap();
        assert_eq!(store.count_running_scan_runs().await.unwrap(), 2);
        store.close().await;
    }

    // The boot (injected signal): the startup sweep closes the runs.
    let shutdown = nexus_api::server::Shutdown::new();
    let config = nexus_api::server::ServerConfig {
        bind: std::net::IpAddr::from([127, 0, 0, 1]),
        port: 0,
        data_dir: dir.path().to_path_buf(),
        ui: UiSource::Absent,
        mirrors_dir: Some(cache_dir.path().to_path_buf()),
        // SPEC-029: Intercept — the historical behavior (the API installs the ctrl-c).
        signal_policy: nexus_api::server::SignalPolicy::Intercept,
    };
    let (_addr, _handle) = nexus_api::server::serve_with_shutdown(config, shutdown)
        .await
        .expect("serve");
    let port = _addr.port();

    // activeScans restarts from zero (Storage view, isolated from the real cache).
    let (_, raw) = get(port, "/api/storage").await;
    assert_eq!(parse_json(&raw)["data"]["activeScans"], 0, "{raw}");

    // The runs are `cancelled`, timestamped at boot, dedicated error.
    let store = Store::open(&db_path).await.expect("store (reopen)");
    let ok_id = store.find_project_by_legacy_id("none").await.ok().flatten();
    let _ = ok_id; // (the projects created here have no legacy_id)
    let projects = store.list_projects().await.unwrap();
    let was_ok = projects
        .iter()
        .find(|p| p.name == "was-ok")
        .expect("was-ok");
    let was_fresh = projects
        .iter()
        .find(|p| p.name == "was-fresh")
        .expect("was-fresh");
    // A previous `ok` is NEVER degraded.
    assert_eq!(was_ok.status, "ok", "the ok state is restored");
    assert_eq!(was_ok.error, None);
    // No known state: dedicated error, never a `running` ghost.
    assert_eq!(was_fresh.status, "error", "first creation interrupted");
    assert_eq!(
        was_fresh.error.as_deref(),
        Some("server restarted mid-scan")
    );
    for project in [was_ok, was_fresh] {
        let runs = store.scan_runs_for_project(project.id).await.unwrap();
        let run = runs.first().expect("run");
        assert!(
            matches!(run.status(), Ok(nexus_store::models::ScanStatus::Cancelled)),
            "{run:?}"
        );
        assert!(run.finished_at.is_some(), "timestamped at boot");
        assert_eq!(run.error.as_deref(), Some("server restarted mid-scan"));
    }
    assert_eq!(store.count_running_scan_runs().await.unwrap(), 0);
}

/// Server shutdown (SPEC-019 signal) during a job: run closed
/// `cancelled`, tmp purged, project status restored to the previous state
/// (`ok` is never degraded).
#[tokio::test]
async fn shutdown_mid_scan_closes_run_as_cancelled_and_restores_status() {
    let dir = tempfile::tempdir().expect("tempdir");
    let cache_dir = tempfile::tempdir().expect("tempdir cache");
    let db_path = dir.path().join("nexus.db");
    let shutdown = nexus_api::server::Shutdown::new();
    let config = nexus_api::server::ServerConfig {
        bind: std::net::IpAddr::from([127, 0, 0, 1]),
        port: 0,
        data_dir: dir.path().to_path_buf(),
        ui: UiSource::Absent,
        mirrors_dir: Some(cache_dir.path().to_path_buf()),
        // SPEC-029: Intercept — the historical behavior (the API installs the ctrl-c).
        signal_policy: nexus_api::server::SignalPolicy::Intercept,
    };
    let (addr, _handle) = nexus_api::server::serve_with_shutdown(config, shutdown.clone())
        .await
        .expect("serve");
    let port = addr.port();

    // An OK project (first scan finished), then an IN-FLIGHT refresh.
    let big = create_big_repo("interrupted", 900);
    let repo_path = big.path.to_string_lossy().to_string();
    let body = format!(r#"{{"path":{repo_path:?}, "name":"interrupted"}}"#);
    let (_, raw) = post_json(port, "/api/projects", &body).await;
    let id = parse_json(&raw)["data"]["id"]
        .as_str()
        .expect("id")
        .to_string();
    wait_project_settled(port, &id).await;
    // NEW work: the in-flight job when the signal fires is a real
    // scan (not the warm path, which would finish before the trigger).
    append_commit(&big.path, "more work", "four\nfive\n");
    let _accepted = scan_accepted(port, &id).await;

    // SYNCHRONIZATION point: the refresh's run exists in the database (the
    // job is really in flight) BEFORE triggering the shutdown — without it,
    // a too-early trigger cancels the job BEFORE the run's creation (the job
    // is then closed without a run, a case the boot sweep covers) and the
    // contract tested here (`cancelled` run) does not apply.
    let numeric_id: i64 = id.parse().expect("numeric id");
    {
        let store = Store::open(&db_path).await.expect("store (probe)");
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            let exists = store
                .scan_runs_for_project(numeric_id)
                .await
                .unwrap()
                .iter()
                .any(|run| run.id > 1);
            if exists {
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "the refresh's run was never created"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        store.close().await;
    }

    // A fake RESIDUAL tmp: the cancel purge must win
    // (the cancelled job does not know the in-progress clone's path).
    let leftover = cache_dir.path().join("tmp").join("scan-leftover");
    std::fs::create_dir_all(&leftover).expect("mkdir leftover");
    std::fs::write(leftover.join("blob"), b"residual").expect("write");

    // Shutdown WHILE the job runs.
    shutdown.trigger();

    // The run is closed `cancelled` (poll on the database, the drain may finish
    // before the cancel task).
    let store = Store::open(&db_path).await.expect("store (reopen)");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let closed = loop {
        let runs = store.scan_runs_for_project(numeric_id).await.unwrap();
        let latest = runs
            .iter()
            .find(|run| run.id > 1)
            .expect("the refresh's run");
        match latest.status() {
            Ok(nexus_store::models::ScanStatus::Cancelled) => break latest.clone(),
            Ok(nexus_store::models::ScanStatus::Running) => {}
            other => panic!("unexpected status after the shutdown: {other:?} — {latest:?}"),
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the run was never closed cancelled: {runs:?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    assert_eq!(
        closed.error.as_deref(),
        Some("scan cancelled (server stopped)")
    );
    assert!(closed.finished_at.is_some(), "timestamped at cancellation");

    // The project status is RESTORED (the captured `ok` state is not
    // degraded). SPEC-033: the restoration follows the run's closure
    // by a few cycles — bounded read rather than immediate.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let project = loop {
        let project = store
            .get_project(numeric_id)
            .await
            .unwrap()
            .expect("project");
        if project.status == "ok" {
            break project;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "project status never restored: {} / {:?}",
            project.status,
            project.error
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    assert_eq!(project.error, None);

    // The tmp is purged IN EVERY CASE (including the fake residual).
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let left = std::fs::read_dir(cache_dir.path().join("tmp"))
            .map(|entries| entries.flatten().count())
            .unwrap_or(0);
        if left == 0 {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the tmp was not purged at cancellation"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(store.count_running_scan_runs().await.unwrap(), 0);
}

// ---------------------------------------------------------------------------
// SPEC-024 — scans without ghosts: I1/I2/I3, `available`, job without a run
// ---------------------------------------------------------------------------

/// The project's run count, re-read through a dedicated store connection —
/// SPEC-033: the run line is created at the JOB'S START, it is the
/// only deterministic signal that "the accepted (202) rescan started".
async fn run_count(db_path: &std::path::Path, id: &str) -> usize {
    let store = Store::open(db_path).await.expect("store (run count)");
    let runs = store
        .scan_runs_for_project(id.parse().unwrap())
        .await
        .expect("runs");
    let count = runs.len();
    store.close().await;
    count
}

/// Waits for the accepted scan's run to be created (SPEC-033:
/// deterministic signal of the detached job's start).
async fn wait_run_created(db_path: &std::path::Path, id: &str, runs_before: usize) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        if run_count(db_path, id).await > runs_before {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "project {id}'s new run was never created"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Waits to OBSERVE the project `running` (the job's window: the run
/// opens, the switch follows — a few ms after the 202).
async fn wait_project_running(port: u16, id: &str) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let (_, raw) = get(port, &format!("/api/projects/{id}")).await;
        if parse_json(&raw)["data"]["status"] == "running" {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "project {id} was never seen `running`: {raw}"
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

/// **Catches any post-wave ghost**: after a global scan whose jobs
/// are all settled, NO project stayed `running` (I2) and the
/// `activeScans` counter is back to zero (I3 set) — the dashboard refresh
/// can no longer block forever.
#[tokio::test]
async fn scan_all_leaves_no_project_running_when_every_job_is_settled() {
    let (port, _db) = spawn_server().await;
    let mut ids = Vec::new();
    let mut repos = Vec::new();
    for index in 0..3 {
        // Repositories BIG enough for the `running` window to be really
        // observable in flight. The FixtureRepo (the TempDir) lives
        // until the test's end: the in-flight scan reads the disk.
        let repo = create_dated_repo(Box::leak(format!("settle-{index}").into_boxed_str()), 600);
        let (id, _) = create_project_ok(
            port,
            repo.path.to_string_lossy().as_ref(),
            Box::leak(format!("settle-{index}").into_boxed_str()),
        )
        .await;
        ids.push(id);
        repos.push(repo);
    }

    // The wave is observed DURING the trigger: the POST leaves as
    // a task and the sampler probes /api/projects at the same time — the
    // wave survives the 202 (detached jobs), sampling continues
    // a second after the response.
    let post = tokio::spawn(post_json(port, "/api/scan", ""));
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let mut saw_running = false;
    let mut post_done_at: Option<tokio::time::Instant> = None;
    while tokio::time::Instant::now() < deadline {
        let (_, raw) = get(port, "/api/projects").await;
        if parse_json(&raw)["data"]
            .as_array()
            .unwrap_or(&Vec::new())
            .iter()
            .any(|project| project["status"] == "running")
        {
            saw_running = true;
            break;
        }
        if post.is_finished() {
            if post_done_at.is_none() {
                post_done_at = Some(tokio::time::Instant::now());
            }
            if post_done_at.is_some_and(|t| t.elapsed() > Duration::from_secs(1)) {
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let (status, raw) = post.await.expect("scan_all post");
    assert_eq!(status, 202, "{raw}");
    assert_eq!(parse_json(&raw)["data"]["triggered"], 3, "{raw}");
    assert!(saw_running, "the wave must have been observed in flight");

    wait_all_settled(port).await;
    // I2 — outside the wave: no `running` project.
    let (_, raw) = get(port, "/api/projects").await;
    let running = parse_json(&raw)["data"]
        .as_array()
        .expect("projects")
        .iter()
        .filter(|project| project["status"] == "running")
        .count();
    assert_eq!(running, 0, "no post-wave ghost: {raw}");
    // I3 set — `activeScans` = `running` runs = `running` projects = 0.
    let (_, raw) = get(port, "/api/storage").await;
    assert_eq!(parse_json(&raw)["data"]["activeScans"], 0, "{raw}");
    // Every project has a NATURAL outcome (ok here — valid repositories).
    let (_, raw) = get(port, "/api/projects").await;
    for project in parse_json(&raw)["data"].as_array().expect("projects") {
        assert_eq!(project["status"], "ok", "{}", project["id"]);
    }
}

/// **Catches a divergence between the exposed `activeScans` and the table**
/// (I3 invariant): in a wave, the counter lives (between 1 and the pool's
/// width, never negative nor beyond `SCAN_PARALLELISM`); settled outside
/// a wave, the equality `activeScans` = `running` runs = `running` projects
/// holds exactly (0 = 0 = 0).
#[tokio::test]
async fn storage_active_scans_equals_running_runs() {
    let (port, db_path) = spawn_server().await;
    let mut ids = Vec::new();
    let mut repos = Vec::new();
    for index in 0..6 {
        let repo = create_dated_repo(Box::leak(format!("i3-{index}").into_boxed_str()), 400);
        let (id, _) = create_project_ok(
            port,
            repo.path.to_string_lossy().as_ref(),
            Box::leak(format!("i3-{index}").into_boxed_str()),
        )
        .await;
        ids.push(id);
        repos.push(repo);
    }
    let _ = ids;
    // The counter is sampled DURING the flight — the flight is
    // WITNESSED BY THE STORE. Run 50431725026 (windows, 2 vCPU, a
    // sibling wave test on the other core): every HTTP probe landed
    // BLIND — `activeScans` read 0 through a whole wave of six full
    // local scans (each round-trip competes with the server, the jobs
    // and the git children for the same starved threads) — and the
    // wave was declared unseen. `count_running_scan_runs` is the very
    // query behind `activeScans`, read directly in the database
    // (microseconds, no HTTP scheduling): phase 1 waits until the runs
    // EXIST (the wave cannot cheat it — the rows are written at job
    // start, SPEC-024), phase 2 samples the exposed counter while the
    // store still carries runs in flight. The sampled window is the
    // wave itself, not a scheduling lottery. The failure tells the two
    // stories apart: runs never seen in the store = the scans did not
    // open runs (a real defect); runs seen but no alive sample = the
    // exposed counter lied (the I3 defect, for real).
    let post = tokio::spawn(post_json(port, "/api/scan", ""));
    let store = Store::open(&db_path).await.expect("store (wave witness)");
    let mut samples = 0_usize;

    // Phase 1 — the wave comes into existence (runs open).
    let mut post_done_at: Option<tokio::time::Instant> = None;
    let phase_deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    let wave_started = loop {
        if store.count_running_scan_runs().await.expect("running runs") > 0 {
            break true;
        }
        if post.is_finished() {
            if post_done_at.is_none() {
                post_done_at = Some(tokio::time::Instant::now());
            }
            if post_done_at.is_some_and(|t| t.elapsed() > Duration::from_secs(1)) {
                break false;
            }
        }
        assert!(
            tokio::time::Instant::now() < phase_deadline,
            "the wave never opened a single run"
        );
        tokio::time::sleep(Duration::from_millis(2)).await;
    };

    // Phase 2 — the exposed counter while the store still shows the
    // wave in flight, then one last read after the close (the exact
    // settled I3 equality is asserted below). Same deadline hygiene as
    // wait_all_settled (240s): a heavy wave on a loaded runner is
    // still legitimate work.
    if wave_started {
        let phase_deadline = tokio::time::Instant::now() + Duration::from_secs(240);
        loop {
            let running_runs = store.count_running_scan_runs().await.expect("running runs");
            let (_, raw) = get(port, "/api/storage").await;
            let active = parse_json(&raw)["data"]["activeScans"]
                .as_i64()
                .unwrap_or(-1);
            assert!(active >= 0, "never negative: {raw}");
            assert!(
                active <= 4,
                "at most SCAN_PARALLELISM scans in flight: {active} ({raw})"
            );
            if active > 0 {
                samples += 1;
            }
            if running_runs == 0 {
                break;
            }
            assert!(
                tokio::time::Instant::now() < phase_deadline,
                "the wave never settled: storage={raw}"
            );
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    }

    let (status, raw) = post.await.expect("scan_all post");
    assert_eq!(status, 202, "{raw}");
    assert_eq!(parse_json(&raw)["data"]["triggered"], 6, "{raw}");
    assert!(
        samples > 0,
        "the counter was seen alive in a wave — runs running in the store: {wave_started}"
    );
    store.close().await;

    wait_all_settled(port).await;
    // Settled outside the wave: exact I3 — the same query on both sides.
    let (_, raw) = get(port, "/api/storage").await;
    let active = parse_json(&raw)["data"]["activeScans"]
        .as_i64()
        .expect("activeScans");
    let store = Store::open(&db_path).await.expect("store (relecture)");
    let runs_running = store.count_running_scan_runs().await.unwrap();
    let projects = store.list_projects().await.unwrap();
    let projects_running = projects
        .iter()
        .filter(|project| project.status == "running")
        .count();
    assert_eq!(active, 0);
    assert_eq!(runs_running, 0);
    assert_eq!(
        projects_running, 0,
        "I2: outside the wave, no running project"
    );
    assert_eq!(active, runs_running, "I3: activeScans = the table");
}

/// **Catches the injected case-A regression**: at the store level,
/// a run opening forced into failure switches NOTHING (the project stays
/// at its known state, no ghost run); at the API level, the wave settles
/// to zero (`activeScans` = 0, no `running` project) — no permanent
/// `running` project, no unbounded wait.
#[tokio::test]
async fn a_job_dying_before_its_run_does_not_wedge_the_project() {
    let (port, db_path) = spawn_server().await;

    // --- STORE level: the run's opening is forced into failure ---
    {
        let store = Store::open(&db_path).await.expect("store");
        let id = store
            .upsert_project(
                &nexus_store::models::NewProject {
                    legacy_id: None,
                    name: "dies-before-run".to_string(),
                    path: "/unused".to_string(),
                    source_kind: nexus_store::models::SourceKind::Local,
                    github_owner: None,
                    github_repo: None,
                    github_ref: None,
                    tests_globs: vec![],
                    blacklist: vec![],
                    roadmap_globs: vec![],
                    color: None,
                    timezone: "Europe/Paris".to_string(),
                    status: nexus_store::models::ProjectStatus::Ok,
                    error: None,
                    imported_until: None,
                    keep_offline: false,
                },
                "2026-12-09T12:00:00+01:00",
            )
            .await
            .unwrap();
        // INJECTION: CHECK `prev_project_status` violated — the run's
        // opening fails while the project lives.
        let failed = store
            .open_scan_run_then_set_running(
                id,
                nexus_store::models::ScanKind::Cold,
                "2026-12-09T12:00:01+01:00",
                Some("bogus"),
            )
            .await;
        assert!(
            failed.is_err(),
            "the opening forced into failure must come out as Err"
        );
        let project = store.get_project(id).await.unwrap().expect("project");
        assert_eq!(
            project.status, "ok",
            "NO running switch: the project stays at its known state"
        );
        let runs = store.scan_runs_for_project(id).await.unwrap();
        assert!(runs.is_empty(), "no ghost run either: {runs:?}");
        store.close().await;
    }

    // --- API level: the whole wave settles to zero ---
    for index in 0..2 {
        let repo = create_repo(
            Box::leak(format!("wedge-{index}").into_boxed_str()),
            &[("init", -1, "10:00", vec![("a.ts", "one\ntwo\n")])],
        );
        create_project_ok(
            port,
            repo.path.to_string_lossy().as_ref(),
            Box::leak(format!("wedge-{index}").into_boxed_str()),
        )
        .await;
    }
    scan_all_triggered(port, 3).await; // the store-seeded project + the two wedged
    // wait_all_settled is BOUNDED (20 s deadline): the wait cannot
    // stay perpetual — the test would fail rather than hang.
    wait_all_settled(port).await;
    let (_, raw) = get(port, "/api/storage").await;
    assert_eq!(parse_json(&raw)["data"]["activeScans"], 0, "{raw}");
    let (_, raw) = get(port, "/api/projects").await;
    for project in parse_json(&raw)["data"].as_array().expect("projects") {
        assert!(
            project["status"] != "running",
            "no permanent running project: {project}"
        );
    }
}

/// **Catches defect B** (N/A + "—" during a scan) and the unjustified
/// N/A after a failure with data: `available` is `true` during
/// `running` (from a creation's birth, as during a refresh)
/// and stays `true` for a failure WITH an old snapshot — the
/// last successful scan's figures are served.
#[tokio::test]
async fn available_is_true_while_running_and_for_a_failure_with_a_previous_snapshot() {
    let (port, db_path) = spawn_server().await;
    let repo = create_dated_repo("available", 600);

    // (1) FROM BIRTH — the `running` project with no snapshot yet
    // is servable (the incident: "successful add then Refresh" left
    // the N/A row for the whole wave).
    let repo_path = repo.path.to_string_lossy().to_string();
    let body = format!(r#"{{"path":{repo_path:?}, "name":"available"}}"#);
    let (status, raw) = post_json(port, "/api/projects", &body).await;
    assert_eq!(status, 201, "{raw}");
    let id = parse_json(&raw)["data"]["id"]
        .as_str()
        .expect("id")
        .to_string();
    wait_project_running(port, &id).await;
    let (_, raw) = get(port, "/api/projects").await;
    assert_eq!(
        parse_json(&raw)["data"][0]["available"],
        true,
        "running ⇒ available (defect B): {raw}"
    );
    let (_, raw) = get(port, "/api/summary?days=30").await;
    assert_eq!(
        parse_json(&raw)["data"]["projects"][0]["available"],
        true,
        "the summary follows the same rule: {raw}"
    );
    wait_project_settled(port, &id).await;

    // (2) IN-FLIGHT REFRESH — the last scan's figures stay served.
    let runs_before = run_count(&db_path, &id).await;
    scan_accepted(port, &id).await;
    wait_run_created(&db_path, &id, runs_before).await;
    wait_project_running(port, &id).await;
    let (_, raw) = get(port, "/api/projects").await;
    let project = &parse_json(&raw)["data"][0];
    assert_eq!(project["available"], true, "running ⇒ available: {raw}");
    assert!(
        project["headHash"].is_string(),
        "the last scan's snapshot is still served: {project}"
    );
    let (_, raw) = get(port, "/api/summary?days=30").await;
    let project = &parse_json(&raw)["data"]["projects"][0];
    assert_eq!(project["available"], true, "running ⇒ available: {raw}");
    assert!(
        project["totalLines"].as_i64().unwrap_or(0) > 0,
        "the last scan's figures stay served: {project}"
    );
    wait_project_settled(port, &id).await;

    // (3) FAILURE WITH AN OLD SNAPSHOT — the repository stops being a
    // git repository, the next scan fails: `available` stays `true` (the
    // "N/A reserved for no data" arbitration).
    std::fs::rename(
        repo.path.join(".git"),
        repo.path.join(".git.moved-for-test"),
    )
    .expect("rename .git");
    // SPEC-033: a fast failing scan may NEVER be observed
    // `running` — the deterministic start signal is the run's
    // creation (line written at the job's start, SPEC-024).
    let runs_before = run_count(&db_path, &id).await;
    scan_accepted(port, &id).await;
    wait_run_created(&db_path, &id, runs_before).await;
    wait_project_settled(port, &id).await;
    let (_, raw) = get(port, &format!("/api/projects/{id}")).await;
    let project = &parse_json(&raw)["data"];
    assert_eq!(
        project["status"], "error",
        "the failure is really there: {raw}"
    );
    assert_eq!(
        project["available"], true,
        "failure WITH snapshot ⇒ available: {raw}"
    );
    let (_, raw) = get(port, "/api/summary?days=30").await;
    let project = &parse_json(&raw)["data"]["projects"][0];
    assert_eq!(
        project["available"], true,
        "the summary serves the last successful scan's figures: {raw}"
    );
    assert!(
        project["totalLines"].as_i64().unwrap_or(0) > 0,
        "the last successful scan's figures are there: {project}"
    );
}

/// **Catches the too-wide widening**: `available` stays `false` without
/// ANY data — failure without a snapshot (empty repository, failed first
/// creation) and a never-scanned project. The arbitration in BOTH directions.
#[tokio::test]
async fn available_stays_false_without_any_snapshot() {
    let (port, db_path) = spawn_server().await;

    // (1) Empty repository: the first creation fails, no snapshot.
    let repo = create_repo("still-empty", &[]);
    let repo_path = repo.path.to_string_lossy().to_string();
    let body = format!(r#"{{"path":{repo_path:?}, "name":"still-empty"}}"#);
    let (status, raw) = post_json(port, "/api/projects", &body).await;
    assert_eq!(status, 201, "{raw}");
    let id = parse_json(&raw)["data"]["id"]
        .as_str()
        .expect("id")
        .to_string();
    wait_project_settled(port, &id).await;
    let (_, raw) = get(port, &format!("/api/projects/{id}")).await;
    let project = &parse_json(&raw)["data"];
    assert_eq!(project["status"], "error", "{raw}");
    assert_eq!(
        project["available"], false,
        "failure without a snapshot ⇒ NOT available: {raw}"
    );
    let (_, raw) = get(port, "/api/summary?days=30").await;
    assert_eq!(
        parse_json(&raw)["data"]["projects"][0]["available"],
        false,
        "the summary follows: {raw}"
    );

    // (2) Never scanned: a project in error laid down at the store, no run
    // successful, no snapshot — the widened rule does not open it.
    {
        let store = Store::open(&db_path).await.expect("store");
        store
            .upsert_project(
                &nexus_store::models::NewProject {
                    legacy_id: None,
                    name: "never-scanned".to_string(),
                    path: "/unused".to_string(),
                    source_kind: nexus_store::models::SourceKind::Local,
                    github_owner: None,
                    github_repo: None,
                    github_ref: None,
                    tests_globs: vec![],
                    blacklist: vec![],
                    roadmap_globs: vec![],
                    color: None,
                    timezone: "Europe/Paris".to_string(),
                    status: nexus_store::models::ProjectStatus::Error,
                    error: Some("never scanned".to_string()),
                    imported_until: None,
                    keep_offline: false,
                },
                "2026-12-09T12:00:00+01:00",
            )
            .await
            .unwrap();
        store.close().await;
    }
    let (_, raw) = get(port, "/api/projects").await;
    let never = parse_json(&raw)["data"]
        .as_array()
        .expect("projects")
        .iter()
        .find(|project| project["name"] == "never-scanned")
        .expect("never-scanned")
        .clone();
    assert_eq!(
        never["available"], false,
        "never scanned ⇒ NOT available: {never}"
    );
}

// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// SPEC-052 — the activity CSV (one line per project): exact nineteen-column
// header, per-window flows (Σ commits/added/deleted, growing nested sums),
// "0" is data / the empty reserved for projects with NO snapshot at all,
// current state read once, RFC 4180 quoting, nominal 400 on any non-empty
// query, unchanged HTTP headers — and THE SPEC-043 parity guard (shared
// desktop function = HTTP path).
// (Replaces SPEC-046's per-window stock: the spec's frozen examples are
// reproduced to the character by `export_csv_reproduces_the_frozen
// _examples_of_the_spec`.)
// ---------------------------------------------------------------------------

/// Creates a project WITHOUT triggering a scan and writes a controlled
/// HISTORY (hand-dated snapshots): the POST scans in a detached job and would
/// always lay down a today snapshot — impossible to reproduce "last scan
/// older than the window" there. Same pattern as the desktop fixture
/// (`commands.rs::seed_fixture_db`): direct insertion over a second
/// connection to the SAME database (benign concurrent read).
///
/// SPEC-052: each snapshot also carries its day's FLOWS (`commits`,
/// `added`, `deleted`) — the CSV's activity columns are their sums.
async fn seed_project_with_history(
    db_path: &Path,
    name: &str,
    snapshots: &[SeedSnapshot],
) -> String {
    use nexus_store::models::{NewProject, ProjectStatus, SnapshotRow, SourceKind};
    let store = Store::open(db_path).await.expect("store");
    let (id, _run) = store
        .create_project_with_opening_run(
            &NewProject {
                legacy_id: None,
                name: name.to_owned(),
                path: db_path.join(name).display().to_string(),
                source_kind: SourceKind::Local,
                github_owner: None,
                github_repo: None,
                github_ref: None,
                tests_globs: Vec::new(),
                blacklist: Vec::new(),
                roadmap_globs: Vec::new(),
                color: None,
                timezone: "Europe/Paris".to_owned(),
                status: ProjectStatus::Ok,
                error: None,
                imported_until: None,
                keep_offline: false,
            },
            &nexus_api::scan::rfc3339_now(),
        )
        .await
        .expect("project");
    let today = chrono::Utc::now()
        .with_timezone(&chrono_tz::Europe::Paris)
        .date_naive();
    let now_rfc = nexus_api::scan::rfc3339_now();
    for seed in snapshots {
        let day = (today + chrono::Duration::days(seed.offset)).to_string();
        store
            .upsert_snapshot(&SnapshotRow {
                project_id: id,
                date: day,
                tz: "UTC".to_owned(),
                total_lines: seed.total,
                code: seed.code,
                tests: seed.tests,
                added: seed.added,
                deleted: seed.deleted,
                test_added: 0,
                test_deleted: 0,
                test_commits: 0,
                commits: seed.commits,
                head_hash: None,
                created_at: now_rfc.clone(),
            })
            .await
            .expect("snapshot");
    }
    store.close().await;
    id.to_string()
}

/// A hand-seeded snapshot: relative day (`offset` in days from
/// today), stock (`total`/`code`/`tests`) and the day's flows
/// (`commits`/`added`/`deleted`) — the CSV's per-window sums
/// (SPEC-052) are taken over these flows.
struct SeedSnapshot {
    offset: i64,
    total: i64,
    code: i64,
    tests: i64,
    commits: i64,
    added: i64,
    deleted: i64,
}

#[tokio::test]
async fn export_csv_window_flux_sums_are_nested_and_growing() {
    let (port, db_path) = spawn_server().await;
    // SPEC-052: the window columns carry FLOWS (Σ
    // commits/added/deleted of the window's snapshots), growing
    // NESTED sums (1d ⊆ 3d ⊆ 7d ⊆ 30d ⊆ all) — the stock
    // is only read once (loc/tests/code_share).
    // - "windows": -40 d (5/120/18) and -15 d (3/30/10) — 1d/3d/7d
    //   without a snapshot → ZEROS, 30d = -15 d alone, all = both;
    //   current state = the LAST snapshot (-15 d: 16/10, share
    //   6/(6+10) = 37.5% → 38% half-up);
    // - "recents": -3 d (2/20/5) and -1 d (4/12/3) — 1d without a snapshot
    //   → zeros, 3d = -1 d alone (window [-2 d, today]), 7d/30d/
    //   all = both; current state = -1 d (30/0, share 100%).
    seed_project_with_history(
        &db_path,
        "windows",
        &[
            SeedSnapshot {
                offset: -40,
                total: 10,
                code: 6,
                tests: 4,
                commits: 5,
                added: 120,
                deleted: 18,
            },
            SeedSnapshot {
                offset: -15,
                total: 16,
                code: 6,
                tests: 10,
                commits: 3,
                added: 30,
                deleted: 10,
            },
        ],
    )
    .await;
    seed_project_with_history(
        &db_path,
        "recents",
        &[
            SeedSnapshot {
                offset: -3,
                total: 20,
                code: 20,
                tests: 0,
                commits: 2,
                added: 20,
                deleted: 5,
            },
            SeedSnapshot {
                offset: -1,
                total: 30,
                code: 30,
                tests: 0,
                commits: 4,
                added: 12,
                deleted: 3,
            },
        ],
    )
    .await;
    let (status, raw) = get(port, "/api/export/csv").await;
    assert_eq!(status, 200);
    let lines: Vec<&str> = raw.trim_end_matches('\n').split('\n').collect();
    assert_eq!(lines.len(), 3, "header + one line per project: {raw}");
    let windows = lines[1];
    assert_eq!(
        windows, "windows,0,0,0,3,8,0,0,0,30,150,0,0,0,10,28,16,10,38%",
        "windows without a snapshot → ZEROS, all = the total sum: {raw}"
    );
    let recents = lines[2];
    assert_eq!(
        recents, "recents,0,4,6,6,6,0,12,32,32,32,0,3,8,8,8,30,0,100%",
        "the 3d flow only takes -1 d (window [-2 d, today]): {raw}"
    );
    // Readability property (contract 2): the sums grow with the
    // window, for each of the three measures.
    let cells: Vec<Vec<u64>> = [windows, recents]
        .iter()
        .map(|line| {
            line.split(',')
                .skip(1)
                .take(15)
                .map(|c| c.trim_end_matches('%').parse().expect("entier"))
                .collect()
        })
        .collect();
    for row in &cells {
        for start in [0, 5, 10] {
            let (c1, c3, c7, c30, call) = (
                row[start],
                row[start + 1],
                row[start + 2],
                row[start + 3],
                row[start + 4],
            );
            assert!(
                c1 <= c3 && c3 <= c7 && c7 <= c30 && c30 <= call,
                "growing sums of the measure at column {start}: {row:?}"
            );
        }
    }
}

#[tokio::test]
async fn export_csv_zero_is_data_and_the_empty_is_reserved_for_projects_without_snapshot() {
    let (port, db_path) = spawn_server().await;
    // (a) A project scanned today (POST → job): a snapshot in
    //     every window, the day's activity on every window.
    let repo = create_repo(
        "scanned",
        &[("init", 0, "09:00", vec![("a.ts", "one\ntwo\n")])],
    );
    let repo_path = repo.path.to_string_lossy().to_string();
    let body = format!(r#"{{"path":{repo_path:?}, "name":"scanned"}}"#);
    let (_, raw) = post_json(port, "/api/projects", &body).await;
    let id_scanned = parse_json(&raw)["data"]["id"]
        .as_str()
        .expect("id")
        .to_string();
    wait_project_settled(port, &id_scanned).await;
    // (b) A project whose last scan dates back 40 days: ZEROS
    //     on 1d/3d/7d/30d (those windows' activity IS null — the
    //     snapshots are absent there), its `all` carries its total activity,
    //     its current state stays read from its last snapshot.
    seed_project_with_history(
        &db_path,
        "old-scan",
        &[SeedSnapshot {
            offset: -40,
            total: 42,
            code: 36,
            tests: 6,
            commits: 0,
            added: 0,
            deleted: 0,
        }],
    )
    .await;
    // (c) A never-scanned project: the line exists, name only, all
    //     the other cells empty (settled decision: the empty is
    //     reserved for the absent, a zero is data).
    seed_project_with_history(&db_path, "never-scanned", &[]).await;

    let (status, raw) = get(port, "/api/export/csv").await;
    assert_eq!(status, 200);
    assert!(raw.ends_with('\n'), "final newline present: {raw}");
    let lines: Vec<&str> = raw.trim_end_matches('\n').split('\n').collect();
    assert_eq!(lines.len(), 4, "header + ONE line for EVERY project: {raw}");
    assert_eq!(
        lines[1], "scanned,1,1,1,1,1,2,2,2,2,2,0,0,0,0,0,2,0,100%",
        "the day's activity (1 commit, +2) on every window: {raw}"
    );
    assert_eq!(
        lines[2], "old-scan,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,42,6,86%",
        "null activity = ZEROS, current state from ITS last snapshot (36/(36+6) = 86%): {raw}"
    );
    assert_eq!(
        lines[3], "never-scanned,,,,,,,,,,,,,,,,,,",
        "never scanned: the name alone, EIGHTEEN empty cells: {raw}"
    );
    // Ascending id order (the same as /api/summary): the POSTed
    // project was created before the two seeded ones.
    assert_eq!(lines[1].split(',').next(), Some("scanned"));
}

#[tokio::test]
async fn export_csv_reproduces_the_frozen_examples_of_the_spec() {
    // The THREE examples frozen by SPEC-052 (contract 6), reproduced to
    // the character by hand-seeded histories — growing nested
    // sums, a project at 0 activity (`roadmap-shapes`: zeros
    // on 1d..30d, its `all` and its state filled). The expected code
    // shares (78%, 81%, 74%) come from the SAME last snapshot's `code`
    // field — independent of `total` (legacy data: the
    // stock is not the code+tests sum).
    // Accepted gap vs the spec: the 2nd example's NAME is neutralized
    // (SPEC-038 pii guard — a real name does not go into a versioned file);
    // the EIGHTEEN cells stay EXACTLY the spec's (l.105).
    let (port, db_path) = spawn_server().await;
    seed_project_with_history(
        &db_path,
        "nexus-katana",
        &[
            SeedSnapshot {
                offset: -40,
                total: 11710,
                code: 11382,
                tests: 3228,
                commits: 1131,
                added: 63908,
                deleted: 27126,
            },
            SeedSnapshot {
                offset: -25,
                total: 13211,
                code: 12855,
                tests: 3563,
                commits: 57,
                added: 2983,
                deleted: 1225,
            },
            SeedSnapshot {
                offset: -5,
                total: 16177,
                code: 15719,
                tests: 4494,
                commits: 19,
                added: 1816,
                deleted: 806,
            },
            SeedSnapshot {
                offset: -2,
                total: 17468,
                code: 16921,
                tests: 4931,
                commits: 9,
                added: 1091,
                deleted: 596,
            },
            SeedSnapshot {
                offset: 0,
                total: 18432,
                code: 18041,
                tests: 5213,
                commits: 3,
                added: 412,
                deleted: 118,
            },
        ],
    )
    .await;
    seed_project_with_history(
        &db_path,
        "example-activity-2",
        &[
            SeedSnapshot {
                offset: -40,
                total: 6321,
                code: 6134,
                tests: 1416,
                commits: 513,
                added: 7222,
                deleted: 2465,
            },
            SeedSnapshot {
                offset: -25,
                total: 6758,
                code: 6561,
                tests: 1521,
                commits: 18,
                added: 1310,
                deleted: 456,
            },
            SeedSnapshot {
                offset: -5,
                total: 7099,
                code: 6902,
                tests: 1613,
                commits: 7,
                added: 416,
                deleted: 168,
            },
            SeedSnapshot {
                offset: -2,
                total: 7310,
                code: 7310,
                tests: 1688,
                commits: 2,
                added: 96,
                deleted: 31,
            },
        ],
    )
    .await;
    seed_project_with_history(
        &db_path,
        "roadmap-shapes",
        &[SeedSnapshot {
            offset: -40,
            total: 2611,
            code: 2112,
            tests: 742,
            commits: 14,
            added: 230,
            deleted: 64,
        }],
    )
    .await;
    let (status, raw) = get(port, "/api/export/csv").await;
    assert_eq!(status, 200);
    let lines: Vec<&str> = raw.trim_end_matches('\n').split('\n').collect();
    assert_eq!(lines.len(), 4, "header + three projects: {raw}");
    // The spec's three EXACT lines (l.103-107).
    assert_eq!(
        lines[1],
        "nexus-katana,3,12,31,88,1219,412,1503,3319,6302,70210,118,714,1520,2745,29871,18432,5213,78%",
        "the spec's frozen example 1: {raw}"
    );
    assert_eq!(
        lines[2],
        "example-activity-2,0,2,9,27,540,0,96,512,1822,9044,0,31,199,655,3120,7310,1688,81%",
        "the spec's frozen example 2 (1d without a today snapshot → zeros): {raw}"
    );
    assert_eq!(
        lines[3], "roadmap-shapes,0,0,0,0,14,0,0,0,0,230,0,0,0,0,64,2611,742,74%",
        "the spec's frozen example 3 (0 activity = data): {raw}"
    );
}

#[tokio::test]
async fn export_csv_quotes_project_names_per_rfc4180() {
    let (port, db_path) = spawn_server().await;
    // Project names are free-form: comma and quote are QUOTED at the
    // minimal RFC 4180 (inner quote doubled). The old format did not
    // quote — accepted legacy default, fixed by SPEC-046.
    seed_project_with_history(
        &db_path,
        "comma, project",
        &[SeedSnapshot {
            offset: 0,
            total: 4,
            code: 4,
            tests: 0,
            commits: 0,
            added: 0,
            deleted: 0,
        }],
    )
    .await;
    seed_project_with_history(
        &db_path,
        "guil\"lemet",
        &[SeedSnapshot {
            offset: 0,
            total: 4,
            code: 4,
            tests: 0,
            commits: 0,
            added: 0,
            deleted: 0,
        }],
    )
    .await;
    let (status, raw) = get(port, "/api/export/csv").await;
    assert_eq!(status, 200);
    assert!(
        raw.contains("\"comma, project\",0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,4,0,100%\n"),
        "the comma name is QUOTED: {raw}"
    );
    assert!(
        raw.contains("\"guil\"\"lemet\",0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,4,0,100%\n"),
        "the inner quote is DOUBLED: {raw}"
    );
}

#[tokio::test]
async fn export_csv_rejects_any_query_parameter_with_a_nominative_400() {
    let (port, _db) = spawn_server().await;
    let (status, raw) = get(port, "/api/export/csv").await;
    assert_eq!(status, 200, "only the empty query is accepted: {raw}");
    for (query, keys) in [
        ("/api/export/csv?type=stats", vec!["\"type\""]),
        ("/api/export/csv?days=30", vec!["\"days\""]),
        (
            "/api/export/csv?days=30&project=1",
            vec!["\"days\"", "\"project\""],
        ),
    ] {
        let (status, raw) = get(port, query).await;
        assert_eq!(status, 400, "{query} : {raw}");
        let body = parse_json(&raw);
        let message = body["error"]["message"].as_str().expect("error message");
        assert!(
            message.contains("unknown parameter"),
            "{query} : refus nominative : {message}"
        );
        for key in keys {
            assert!(
                message.contains(key),
                "{query}: THE refused key {key} is quoted: {message}"
            );
        }
    }
}

#[tokio::test]
async fn export_csv_response_headers_unchanged() {
    let (port, _db) = spawn_server().await;
    let (status, raw) = http_request_raw(port, "/api/export/csv").await;
    assert_eq!(status, 200);
    assert_eq!(
        header_value(&raw, "content-type").as_deref(),
        Some("text/csv; charset=utf-8"),
        "Content-Type unchanged (SPEC-005)"
    );
    assert_eq!(
        header_value(&raw, "content-disposition"),
        None,
        "NO Content-Disposition: the browser tab stays THE web path"
    );
}

// ---------------------------------------------------------------------------
// SPEC-043 (guard over the SPEC-052 activity format) — THE shared
// desktop function = THE HTTP path (byte parity). The desktop command builds
// the bytes with `export_csv_bytes`: this test locks that it produces
// EXACTLY the HTTP response — shared parsing included, nominal
// errors of non-empty queries included.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn export_csv_shared_function_matches_http_response_bytes() {
    use nexus_api::handlers::{export_csv_bytes, parse_export_csv_query};
    use std::collections::BTreeMap;

    let (port, db_path) = spawn_server().await;
    // The same `basic` fixture as the guard above (3 commits at
    // -3/-2/-1 → 4 snapshot days).
    let _repo = create_repo(
        "basic",
        &[
            (
                "init app",
                -3,
                "10:00",
                vec![(
                    "src/app.ts",
                    "export const app = 1;\nexport const beta = 2;\nexport const gamma = 3;\n",
                )],
            ),
            (
                "add util",
                -2,
                "11:00",
                vec![
                    ("src/util.ts", "export function u() {\n  return 1;\n}\n"),
                    (
                        "src/app.ts",
                        "export const app = 1;\nexport const beta = 2;\nexport const gamma = 3;\nexport const delta = 4;\n",
                    ),
                ],
            ),
            (
                "fix beta",
                -1,
                "14:00",
                vec![(
                    "src/app.ts",
                    "export const app = 1;\nexport const beta = 20;\nexport const gamma = 3;\nexport const delta = 4;\n",
                )],
            ),
        ],
    );
    let repo_path = _repo.path.to_string_lossy().to_string();
    let body = format!(r#"{{"path":{repo_path:?}, "name":"basic"}}"#);
    let (_, raw) = post_json(port, "/api/projects", &body).await;
    let id = parse_json(&raw)["data"]["id"]
        .as_str()
        .expect("id")
        .to_string();
    wait_project_settled(port, &id).await;

    // Today's HTTP response (ONE export, no parameter).
    let (_, http_csv) = get(port, "/api/export/csv").await;
    assert!(http_csv.starts_with(nexus_api::handlers::CSV_PROJECTS_HEADER));
    assert!(http_csv.ends_with('\n'));

    // The shared function, over a SECOND connection to the SAME database (the
    // desktop shutdown path's pattern — benign concurrent read, the
    // server's pool stays the owner).
    let store = Store::open(&db_path).await.expect("store");
    let fn_csv = export_csv_bytes(&store, &BTreeMap::new())
        .await
        .expect("shared bytes");
    assert_eq!(
        fn_csv, http_csv,
        "desktop = HTTP, byte for byte (SPEC-043, SPEC-052 format)"
    );

    // The shared parsing returns the windows' clock — the source of the
    // desktop default file name (no parsing duplicated on the desktop side).
    let parsed = parse_export_csv_query(&BTreeMap::new()).expect("parse");
    let name = parsed.default_file_name();
    assert!(
        name.starts_with("nexus-katana-projects-") && name.ends_with(".csv"),
        "SPEC-046 default name: {name}"
    );

    // Non-empty query: the SAME nominal error on both sides — on the
    // desktop side it is an Err without opening any dialog, on the HTTP side a
    // 400 quoting the refused key(s).
    for (query, bad_params) in [
        (
            "/api/export/csv?type=nope&days=30",
            BTreeMap::from([
                ("type".to_owned(), "nope".to_owned()),
                ("days".to_owned(), "30".to_owned()),
            ]),
        ),
        (
            "/api/export/csv?days=future",
            BTreeMap::from([("days".to_owned(), "future".to_owned())]),
        ),
    ] {
        let (status, raw) = get(port, query).await;
        assert_eq!(status, 400, "{query}");
        let http_message = parse_json(&raw)["error"]["message"]
            .as_str()
            .expect("error message")
            .to_string();
        let fn_error = export_csv_bytes(&store, &bad_params)
            .await
            .expect_err("the shared function refuses the same query");
        assert_eq!(
            fn_error.to_string(),
            format!("bad_request: {http_message}"),
            "the SAME error message on both sides: {query}"
        );
    }
}
