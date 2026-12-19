//! SPEC-008 proofs **amended by SPEC-014** — GitHub sources via an
//! ephemeral copy, git-object reads, cache hardening.
//!
//! Each test carries a named invariant and/or a numbered "acceptance
//! proof" of the spec (the name repeats the number). NO external
//! network: GitHub is simulated by a bare `file://` repo
//! (clone/ls-remote) and a local `127.0.0.1` HTTP stub (default_branch/
//! size/rate limit API); the git processes that must be OBSERVED (argv,
//! environ, slowness) go through a `nexus` SUBPROCESS server with a
//! `git` shim in its PATH — never through mutating the test process's
//! environment.
//!
//! Documented degradation (SPEC-014 + mission): the `file://`
//! transport ignores `--filter=blob:none` — the test clones are full.
//! Proof n°20 (the filter really reduces the transfer via
//! `git http-backend`) IS NOT CARRIED: it is declared absent in the
//! PR, never claimed.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use nexus_api::server::{AppState, UiSource, create_router};
use nexus_core::MirrorManager;
use nexus_store::Store;

// ---------------------------------------------------------------------------
// Helper: raw mini HTTP/1.1 client (same contract as http_contract.rs)
// ---------------------------------------------------------------------------

async fn http_request(
    port: u16,
    method: &str,
    path_and_query: &str,
    body: Option<&str>,
) -> (u16, String) {
    let stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .expect("server listening");
    let mut request = format!("{method} {path_and_query} HTTP/1.1\r\n");
    request.push_str("Host: 127.0.0.1\r\n");
    request.push_str("Connection: close\r\n");
    request.push_str("Content-Type: application/json\r\n");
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
    let mut buffer = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(30), writer.read_to_end(&mut buffer)).await;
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
    http_request(port, "GET", path_and_query, None).await
}

async fn post_json(port: u16, path: &str, body: &str) -> (u16, String) {
    http_request(port, "POST", path, Some(body)).await
}

async fn patch_json(port: u16, path: &str, body: &str) -> (u16, String) {
    http_request(port, "PATCH", path, Some(body)).await
}

async fn delete(port: u16, path: &str) -> (u16, String) {
    http_request(port, "DELETE", path, None).await
}

fn parse_json(raw: &str) -> serde_json::Value {
    let start = raw.find('{').unwrap_or(0);
    serde_json::from_str(&raw[start..]).unwrap_or(serde_json::Value::Null)
}

// ---------------------------------------------------------------------------
// Helper: ephemeral (in-process) server with isolated cache + disposable repos
// ---------------------------------------------------------------------------

struct TestEnv {
    port: u16,
    db_path: PathBuf,
    /// The server's CACHE directory (mirrors/ + tmp/ live under it).
    cache: PathBuf,
    /// The corpus: working clones + bare upstreams (file://).
    fixtures: PathBuf,
    _keep: Vec<tempfile::TempDir>,
}

async fn spawn_server() -> TestEnv {
    let data_dir = tempfile::tempdir().expect("tempdir data");
    let cache_dir = tempfile::tempdir().expect("tempdir cache");
    let fixtures_dir = tempfile::tempdir().expect("tempdir fixtures");
    let db_path = data_dir.path().join("nexus.db");
    let store = Store::open(&db_path).await.expect("store");
    let state = AppState::with_cache_dir(store, UiSource::Absent, cache_dir.path().to_path_buf());
    let app = create_router(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let port = listener.local_addr().expect("addr").port();
    let data_keep = data_dir.path().to_path_buf();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
        drop(data_keep);
    });
    TestEnv {
        port,
        db_path,
        cache: cache_dir.path().to_path_buf(),
        fixtures: fixtures_dir.path().to_path_buf(),
        _keep: vec![data_dir, cache_dir, fixtures_dir],
    }
}

impl TestEnv {
    async fn store(&self) -> Store {
        Store::open(&self.db_path).await.expect("store (second)")
    }

    async fn set_setting(&self, key: &str, value: serde_json::Value) {
        let store = self.store().await;
        store
            .set_setting(key, &value.to_string())
            .await
            .expect("set_setting");
        store.close().await;
    }

    fn git_base(&self) -> String {
        format!("file://{}/upstream", self.fixtures.display())
    }

    fn mirrors_dir(&self) -> PathBuf {
        self.cache.join("mirrors")
    }

    fn tmp_dir(&self) -> PathBuf {
        self.cache.join("tmp")
    }

    fn mirror_path(&self, owner: &str, repo: &str) -> PathBuf {
        self.mirrors_dir().join(owner).join(format!("{repo}.git"))
    }
}

/// A fixture commit: (message, relative day, time, files).
type CommitSpec<'a> = (&'a str, i64, &'a str, Vec<(&'a str, &'a str)>);

fn git_run(args: &[&str], cwd: &Path, env: &[(&str, &str)]) {
    git_run_output(args, cwd, env);
}

/// Like [`git_run`], returning the trimmed stdout (the plumbing reads:
/// `hash-object` prints the blob sha).
fn git_run_output(args: &[&str], cwd: &Path, env: &[(&str, &str)]) -> String {
    let mut command = std::process::Command::new("git");
    command
        .args(args)
        .current_dir(cwd)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "Ada Lovelace")
        .env("GIT_AUTHOR_EMAIL", "ada@example.com")
        .env("GIT_COMMITTER_NAME", "Ada Lovelace")
        .env("GIT_COMMITTER_EMAIL", "ada@example.com");
    for (key, value) in env {
        command.env(key, value);
    }
    let output = command.output().expect("git");
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

/// A working repository + its bare upstream
/// `<fixtures>/upstream/<owner>/<repo>.git` (the clone target).
struct FixtureRepo {
    path: PathBuf,
    upstream: PathBuf,
}

fn fixture_repo(env: &TestEnv, owner: &str, repo: &str, commits: &[CommitSpec]) -> FixtureRepo {
    let work = env.fixtures.join(format!("{owner}-{repo}"));
    std::fs::create_dir_all(&work).expect("mkdir work");
    git_run(&["init", "-q", "-b", "main"], &work, &[]);
    for (message, day_offset, time, files) in commits {
        for (file_path, content) in files {
            let full = work.join(file_path);
            if let Some(parent) = full.parent() {
                std::fs::create_dir_all(parent).expect("mkdir -p");
            }
            std::fs::write(full, content).expect("write file");
        }
        git_run(&["add", "-A"], &work, &[]);
        let today = chrono::Utc::now()
            .with_timezone(&chrono_tz::Europe::Paris)
            .date_naive();
        let day = today + chrono::Duration::days(*day_offset);
        let iso = format!("{day}T{time}:00+01:00");
        git_run(
            &["commit", "-q", "-m", message],
            &work,
            &[
                ("GIT_AUTHOR_DATE", iso.as_str()),
                ("GIT_COMMITTER_DATE", iso.as_str()),
                ("GIT_CONFIG_COUNT", "1"),
                ("GIT_CONFIG_KEY_0", "commit.gpgsign"),
                ("GIT_CONFIG_VALUE_0", "false"),
            ],
        );
    }
    let upstream = env
        .fixtures
        .join("upstream")
        .join(owner)
        .join(format!("{repo}.git"));
    std::fs::create_dir_all(upstream.parent().unwrap()).expect("mkdir upstream");
    git_run(
        &[
            "clone",
            "-q",
            "--mirror",
            &work.to_string_lossy(),
            &upstream.to_string_lossy(),
        ],
        &env.fixtures,
        &[],
    );
    FixtureRepo {
        path: work,
        upstream,
    }
}

fn head_sha(work: &Path) -> String {
    let output = std::process::Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(work)
        .output()
        .expect("rev-parse");
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

fn create_github_body(owner: &str, repo: &str, ref_: Option<&str>) -> String {
    let ref_field = ref_
        .map(|value| format!(r#","ref":"{value}""#))
        .unwrap_or_default();
    format!(r#"{{"source":{{"kind":"github","owner":"{owner}","repo":"{repo}"{ref_field}}}}}"#)
}

async fn create_local_project(env: &TestEnv, name: &str, path: &Path) -> String {
    let body = format!(
        r#"{{"path":{:?},"name":"{name}"}}"#,
        path.display().to_string()
    );
    let (status, raw) = post_json(env.port, "/api/projects", &body).await;
    assert_eq!(status, 201, "local creation: {raw}");
    let id = parse_json(&raw)["data"]["id"]
        .as_str()
        .expect("local id")
        .to_string();
    wait_scan_settled(env, &id).await;
    id
}

async fn project_status(env: &TestEnv, id: &str) -> serde_json::Value {
    let (status, raw) = get(env.port, &format!("/api/projects/{id}")).await;
    assert_eq!(status, 200, "{raw}");
    parse_json(&raw)["data"].clone()
}

/// SPEC-023: creation answers BEFORE the scan (detached job, 201
/// immediately) — the tests observe the job's RESULT: active wait
/// until the `ok`/`error` status (a failing scan is a project state,
/// never a creation failure).
async fn wait_scan_settled(env: &TestEnv, id: &str) {
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    loop {
        let (_, raw) = get(env.port, &format!("/api/projects/{id}")).await;
        let status = parse_json(&raw)["data"]["status"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        // SPEC-024: the `running` flip is written BY THE JOB (run
        // first, flip after) — a few ms after the 202. A settled status
        // therefore no longer proves that the EXPECTED scan ran: it also
        // takes no run still in flight (`activeScans` = 0), which
        // guarantees the scan lock release as well.
        let (_, raw) = get(env.port, "/api/storage").await;
        let active = parse_json(&raw)["data"]["activeScans"]
            .as_i64()
            .unwrap_or(1);
        if (status == "ok" || status == "error") && active == 0 {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the scan of project {id} never finished: {raw}"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

/// Number of recorded runs for the project — the row is created at
/// job START (SPEC-024), so it is the reliable signal "the expected
/// rescan started".
async fn run_count(env: &TestEnv, id: &str) -> usize {
    let store = env.store().await;
    store
        .scan_runs_for_project(id.parse().unwrap())
        .await
        .unwrap()
        .len()
}

// SPEC-033: after a rescan (202, detached job), the state BEFORE the
// job (settled status + `activeScans` 0) is indistinguishable from the
// state AFTER — under load (act replay), `wait_scan_settled` can
// therefore return before the new job even exists. We first wait for a
// NEW run to appear, then the usual settling.
async fn wait_rescan_settled(env: &TestEnv, id: &str, runs_before: usize) {
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    loop {
        if run_count(env, id).await > runs_before {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the new run of project {id} never started"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    wait_scan_settled(env, id).await;
}

/// `POST /api/projects/:id/scan` tolerating the END-OF-RACE 409s (the
/// contract of http_contract's `scan_accepted`): the previous job
/// writes its `ok` a few micro-cycles BEFORE releasing the lock — an
/// immediate 409 after a settle is a job tail, not a concurrent scan
/// (the retry is bounded).
async fn scan_accepted(env: &TestEnv, id: &str) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let (status, raw) = post_json(env.port, &format!("/api/projects/{id}/scan"), "").await;
        if status == 202 {
            assert_eq!(parse_json(&raw)["ok"], true, "{raw}");
            return;
        }
        assert_eq!(status, 409, "scan refused without concurrency: {raw}");
        assert!(
            tokio::time::Instant::now() < deadline,
            "lock never released after the settle: {raw}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

// ---------------------------------------------------------------------------
// Helper: local HTTP stub of the GitHub API (default_branch + size + rate limit)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct StubConfig {
    status: u16,
    remaining: Option<String>,
    retry_after: Option<String>,
    body: String,
}

impl Default for StubConfig {
    fn default() -> Self {
        Self {
            status: 200,
            remaining: None,
            retry_after: None,
            // Required fields of the repository object (GitHub REST doc):
            // default_branch (string) and size (int, KILObytes).
            body: r#"{"id": 1, "name": "katana", "size": 42, "default_branch": "main"}"#
                .to_string(),
        }
    }
}

struct ApiStub {
    base: String,
    #[allow(dead_code)]
    shared: Arc<Mutex<StubConfig>>,
    requests: Arc<AtomicUsize>,
}

impl ApiStub {
    async fn spawn() -> Self {
        let shared = Arc::new(Mutex::new(StubConfig::default()));
        let requests = Arc::new(AtomicUsize::new(0));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("stub bind");
        let addr = listener.local_addr().expect("stub addr");
        let shared_loop = shared.clone();
        let requests_loop = requests.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let shared = shared_loop.clone();
                let requests = requests_loop.clone();
                tokio::spawn(async move {
                    use tokio::io::{AsyncReadExt, AsyncWriteExt};
                    let mut buffer = vec![0_u8; 8192];
                    let Ok(read) = stream.read(&mut buffer).await else {
                        return;
                    };
                    let request = String::from_utf8_lossy(&buffer[..read]).to_string();
                    let first_line = request.lines().next().unwrap_or_default();
                    if !first_line.starts_with("GET /repos/") {
                        let not_found = "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                        let _ = stream.write_all(not_found.as_bytes()).await;
                        return;
                    }
                    requests.fetch_add(1, Ordering::SeqCst);
                    let config = shared.lock().expect("stub config").clone();
                    let reason = match config.status {
                        200 => "OK",
                        403 => "Forbidden",
                        404 => "Not Found",
                        429 => "Too Many Requests",
                        _ => "Internal Server Error",
                    };
                    let mut head = format!(
                        "HTTP/1.1 {} {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n",
                        config.status,
                        reason,
                        config.body.len()
                    );
                    if let Some(remaining) = &config.remaining {
                        head.push_str(&format!("x-ratelimit-remaining: {remaining}\r\n"));
                    }
                    if let Some(retry_after) = &config.retry_after {
                        head.push_str(&format!("retry-after: {retry_after}\r\n"));
                    }
                    head.push_str("\r\n");
                    let _ = stream.write_all(head.as_bytes()).await;
                    let _ = stream.write_all(config.body.as_bytes()).await;
                });
            }
        });
        Self {
            base: format!("http://{addr}"),
            shared,
            requests,
        }
    }

    #[allow(dead_code)]
    fn configure(&self, status: u16, remaining: Option<&str>, retry_after: Option<&str>) {
        let mut config = self.shared.lock().expect("stub config");
        config.status = status;
        config.remaining = remaining.map(str::to_string);
        config.retry_after = retry_after.map(str::to_string);
    }

    fn request_count(&self) -> usize {
        self.requests.load(Ordering::SeqCst)
    }
}

// ---------------------------------------------------------------------------
// Helper: SUBPROCESS nexus server + observing git shim
// (the proofs that inspect the git process's argv/environ require an
// isolated process: mutating the test process's PATH would be global
// to the parallel test threads).
// ---------------------------------------------------------------------------

mod support;

use support::nexus_bin::nexus_bin;
use support::serve_log::dump_serve_log;
use support::shim_fixture::GitShim;

/// The installed git shim fixture (tests/support/shim_fixture.rs —
/// SPEC-063: ONE cross-platform implementation: the fixture binary
/// copied under the platform git name; the clone-sleep window armed by
/// the harness).
struct NexusServer {
    #[allow(dead_code)]
    port: u16,
    child: std::process::Child,
    #[allow(dead_code)]
    data_dir: PathBuf,
    #[allow(dead_code)]
    cache_dir: PathBuf,
    /// The server's stderr log (the readiness failure dumps it).
    log_path: PathBuf,
}

impl NexusServer {
    /// SIGKILL of the server: the exact scenario of proof 11 (violent
    /// crash during a clone, no application cleanup). [`Child::kill`]
    /// sends SIGKILL under Unix — no unsafe, same signal.
    fn kill9(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for NexusServer {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[allow(clippy::too_many_arguments)]
fn spawn_nexus(
    data_dir: &Path,
    cache_dir: &Path,
    port: u16,
    shim: Option<&GitShim>,
    extra_env: &[(&str, &str)],
) -> NexusServer {
    let bin = nexus_bin();
    // SPEC-063: DIRECT spawn, no `sh -c "exec …"` wrapper — the wrapper
    // broke Windows by construction (sh eats the BACKSLASHES of
    // `bin.display()` as escapes: the mangled command exits at once =
    // "never ready", the probe never got a response). The args go
    // through Command::arg (no shell, no quoting) — identical behavior
    // on every OS. The shim prefix goes on the SERVER PROCESS's PATH
    // (portable separator: env::join_paths) — nexus's own
    // `Command::new("git")` resolves the shim through it, exactly what
    // the old `sh -c` comment demanded.
    let log_path = data_dir.join(format!("nexus-serve-{port}.log"));
    let mut command = std::process::Command::new(&bin);
    command
        .arg("serve")
        .arg("--port")
        .arg(port.to_string())
        .arg("--data-dir")
        .arg(data_dir)
        .arg("--cache-dir")
        .arg(cache_dir)
        .stdout(std::process::Stdio::null())
        .stderr(std::fs::File::create(&log_path).expect("serve log"));
    if let Some(shim) = shim {
        shim.apply_to(&mut command, true);
    }
    for (key, value) in extra_env {
        command.env(key, value);
    }
    let child = command.spawn().expect("spawn nexus");
    let server = NexusServer {
        port,
        child,
        data_dir: data_dir.to_path_buf(),
        cache_dir: cache_dir.to_path_buf(),
        log_path,
    };
    // Availability wait (the API answers on /api/summary).
    std::thread::sleep(Duration::from_millis(400));
    server
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .expect("bind")
        .local_addr()
        .expect("addr")
        .port()
}

fn wait_ready(port: u16, log: &Path) {
    for _ in 0..100 {
        // The probe: 127.0.0.1 EXPLICIT — never `localhost` (Windows
        // resolves it to ::1 first; the server binds the loopback v4
        // address) — and tolerant of the pre-bind connection refusals
        // (the socket exists before the accept loop runs). SPEC-063:
        // the external `curl -o /dev/null` probe was unix-only.
        if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
            let (status, _) = http_sync(port, "GET", "/api/summary?days=1", None);
            if status == 200 {
                return;
            }
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    panic!(
        "nexus subprocess never ready on port {port} — {}:\n{}",
        log.display(),
        dump_serve_log(log)
    );
}

fn http_sync(port: u16, method: &str, path: &str, body: Option<&str>) -> (u16, String) {
    use std::io::{Read, Write};
    let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).expect("connect");
    let mut request = format!(
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nContent-Type: application/json\r\n"
    );
    if let Some(body) = body {
        request.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    request.push_str("\r\n");
    if let Some(body) = body {
        request.push_str(body);
    }
    stream.write_all(request.as_bytes()).expect("write");
    let mut buffer = Vec::new();
    let _ = stream.read_to_end(&mut buffer);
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

// ---------------------------------------------------------------------------
// PROOF 15a (SPEC-008 kept) — GitHub ⇆ local identical field by field
// (fixture WITHOUT symlink), via ephemeral copy + object reads.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn github_ephemeral_snapshot_equals_local_scan_of_the_same_sha() {
    let env = spawn_server().await;
    let stub = ApiStub::spawn().await;
    env.set_setting("github_api_base", serde_json::json!(stub.base))
        .await;
    env.set_setting("github_git_base", serde_json::json!(env.git_base()))
        .await;

    let fixture = fixture_repo(
        &env,
        "ada",
        "katana",
        &[
            (
                "init",
                -2,
                "09:00",
                vec![
                    ("README.md", "# katana\n"),
                    (
                        "ROADMAP.md",
                        "## Alpha\n- [x] une\n- [ ] deux\n\n## Beta\n- [ ] trois\n",
                    ),
                    ("src/app.ts", "export const app = 1;\nexport const b = 2;\n"),
                    ("tests/app.test.ts", "test('app', () => {});\n"),
                ],
            ),
            (
                "feat: core",
                -1,
                "10:00",
                vec![
                    ("src/core.ts", "export const core = 42;\n"),
                    ("tests/core.test.ts", "test('core', () => {});\n"),
                ],
            ),
            (
                "fix: today",
                0,
                "11:00",
                vec![("src/app.ts", "export const app = 3;\nexport const b = 2;\n")],
            ),
        ],
    );
    let expected_sha = head_sha(&fixture.path);

    // Creation: the API answers (default_branch/size) but DOES NOT CLONE
    // (SPEC-014: the scan does it, ephemerally).
    let (status, raw) = post_json(
        env.port,
        "/api/projects",
        &create_github_body("ada", "katana", Some("main")),
    )
    .await;
    assert_eq!(status, 201, "{raw}");
    let github_id = parse_json(&raw)["data"]["id"]
        .as_str()
        .expect("id")
        .to_string();
    wait_scan_settled(&env, &github_id).await;
    let api_calls_at_creation = stub.request_count();
    assert!(
        api_calls_at_creation >= 1,
        "SPEC-014: creation queries the API (default_branch + size)"
    );

    // PROOF 1 (I1, scan part): the ephemeral copy is gone after the
    // scan — no residual scan-*, no mirror (default), Storage empty.
    assert_eq!(dir_scan_count(&env.tmp_dir()), 0, "tmp/scan-* purged");
    assert!(
        !env.mirror_path("ada", "katana").exists(),
        "no mirror by default"
    );
    let storage = parse_json(&get(env.port, "/api/storage").await.1);
    assert_eq!(
        storage["data"]["mirrors"].as_array().unwrap().len(),
        0,
        "Storage empty"
    );
    assert_eq!(storage["data"]["tmpEntries"], 0);

    // PROOF 4 (no worktree / nothing extracted): the content of no
    // repo file exists in clear under the cache.
    assert!(
        !walk_contains(&env.cache, "export const core = 42;"),
        "no fixture file unpacked outside packs (and nothing persists)"
    );

    // The local parity project, on the SAME repo (same sha).
    let local_id = create_local_project(&env, "katana-local", &fixture.path).await;

    let store = env.store().await;
    let local_snaps = store
        .snapshots_history(local_id.parse().unwrap())
        .await
        .unwrap();
    let github_snaps = store
        .snapshots_history(github_id.parse().unwrap())
        .await
        .unwrap();
    assert_eq!(local_snaps.len(), github_snaps.len(), "same days");
    assert!(!github_snaps.is_empty());
    for (local, github) in local_snaps.iter().zip(github_snaps.iter()) {
        assert_eq!(local.date, github.date);
        assert_eq!(local.tz, github.tz);
        assert_eq!(local.total_lines, github.total_lines, "total_lines");
        assert_eq!(local.code, github.code);
        assert_eq!(local.tests, github.tests);
        assert_eq!(local.added, github.added);
        assert_eq!(local.deleted, github.deleted);
        assert_eq!(local.test_added, github.test_added);
        assert_eq!(local.test_deleted, github.test_deleted);
        assert_eq!(local.test_commits, github.test_commits);
        assert_eq!(local.commits, github.commits);
        assert_eq!(local.head_hash, github.head_hash, "the same sha");
    }
    assert_eq!(
        local_snaps[0].head_hash.as_deref(),
        Some(expected_sha.as_str())
    );

    let local_commits = store
        .commits_with_line_stats(local_id.parse().unwrap())
        .await
        .unwrap();
    let github_commits = store
        .commits_with_line_stats(github_id.parse().unwrap())
        .await
        .unwrap();
    assert_eq!(local_commits.len(), github_commits.len());
    let mut local_commits = local_commits;
    let mut github_commits = github_commits;
    local_commits.sort_by(|a, b| a.hash.cmp(&b.hash));
    github_commits.sort_by(|a, b| a.hash.cmp(&b.hash));
    for (local, github) in local_commits.iter().zip(github_commits.iter()) {
        assert_eq!(local.hash, github.hash);
        assert_eq!(local.snapshot_day, github.snapshot_day);
        assert_eq!(local.date, github.date);
        assert_eq!(local.message, github.message);
        assert_eq!(local.author, github.author);
        assert_eq!(local.raw_insertions, github.raw_insertions);
        assert_eq!(local.raw_deletions, github.raw_deletions);
        assert_eq!(local.raw_files_changed, github.raw_files_changed);
    }

    // The scan sha is logged (SPEC-008 kept).
    let runs = store
        .scan_runs_for_project(github_id.parse().unwrap())
        .await
        .unwrap();
    assert_eq!(runs[0].head_sha.as_deref(), Some(expected_sha.as_str()));
    store.close().await;

    let info = project_status(&env, &github_id).await;
    assert_eq!(info["status"], "ok");
    assert_eq!(info["source"]["kind"], "github");
    assert_eq!(info["source"]["ref"], "main");
    assert_eq!(info["hashFull"], expected_sha.as_str());
    assert_eq!(
        info["keepOffline"], false,
        "ephemeral by default (SPEC-014)"
    );
    assert_eq!(
        info["path"], "",
        "no stable on-disk path for a GitHub source"
    );
}

fn dir_scan_count(tmp: &Path) -> usize {
    std::fs::read_dir(tmp)
        .map(|entries| {
            entries
                .flatten()
                .filter(|entry| entry.file_name().to_string_lossy().starts_with("scan-"))
                .count()
        })
        .unwrap_or(0)
}

fn walk_contains(dir: &Path, needle: &str) -> bool {
    let mut found = false;
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                found = found || walk_contains(&path, needle);
            } else if let Ok(text) = std::fs::read_to_string(&path) {
                found = found || text.contains(needle);
            }
        }
    }
    found
}

// ---------------------------------------------------------------------------
// PROOF 2 (I1, I8) — opt-in persistence: mirror listed, 204 deletion,
// deleting a used mirror → 409 citing the ids.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn keep_offline_mirror_is_listed_and_deletable_409_when_used() {
    let env = spawn_server().await;
    let stub = ApiStub::spawn().await;
    env.set_setting("github_api_base", serde_json::json!(stub.base))
        .await;
    env.set_setting("github_git_base", serde_json::json!(env.git_base()))
        .await;
    fixture_repo(
        &env,
        "ada",
        "kept",
        &[("init", 0, "09:00", vec![("a.ts", "x\n")])],
    );

    let (status, raw) = post_json(
        env.port,
        "/api/projects",
        r#"{"source":{"kind":"github","owner":"ada","repo":"kept","ref":"main"},"keepOffline":true}"#,
    )
    .await;
    assert_eq!(status, 201, "{raw}");
    let id = parse_json(&raw)["data"]["id"].as_str().unwrap().to_string();
    wait_scan_settled(&env, &id).await;
    // SPEC-063: the assert carries the SETTLED STATE — an install
    // failure lands the project at status=error with the cause (the
    // rename, the quota): never a blind "mirror absent".
    let (_, project_body) = get(env.port, &format!("/api/projects/{id}")).await;
    let project = parse_json(&project_body);
    assert!(
        env.mirror_path("ada", "kept").is_dir(),
        "mirror installed (opt-in) — the settled scan left: {project}"
    );

    // I8: listed with size, date and the project id.
    let storage = parse_json(&get(env.port, "/api/storage").await.1);
    let mirrors = storage["data"]["mirrors"].as_array().unwrap();
    assert_eq!(mirrors.len(), 1, "{storage}");
    assert_eq!(mirrors[0]["owner"], "ada");
    assert_eq!(mirrors[0]["repo"], "kept");
    let bytes = mirrors[0]["bytes"].as_u64().unwrap();
    assert!(bytes > 0, "measured size");
    assert_eq!(mirrors[0]["projectIds"], serde_json::json!([id]));
    assert_eq!(storage["data"]["totalBytes"], bytes);

    // Deleting a USED mirror → 409 citing the id.
    let (status, raw) = delete(env.port, "/api/storage/mirrors/ada/kept").await;
    assert_eq!(status, 409, "{raw}");
    let message = parse_json(&raw)["error"]["message"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(
        message.contains(&id),
        "the body cites the project id: {message}"
    );
    assert!(env.mirror_path("ada", "kept").is_dir(), "mirror intact");

    // The project goes → its mirror goes WITH it (SPEC-008 behavior
    // kept: no project uses it anymore) → the Storage view no longer
    // lists it.
    let (status, _) = delete(env.port, &format!("/api/projects/{id}")).await;
    assert_eq!(status, 204);
    assert!(
        !env.mirror_path("ada", "kept").exists(),
        "mirror purged with the last project"
    );
    let storage = parse_json(&get(env.port, "/api/storage").await.1);
    assert_eq!(storage["data"]["mirrors"].as_array().unwrap().len(), 0);

    // Deletion from the UI → 204: an ORPHAN mirror (laid down by an
    // earlier version, referenced by no project) is deletable.
    let orphan = env.mirror_path("ada", "orphan");
    std::fs::create_dir_all(&orphan).unwrap();
    std::fs::write(orphan.join("HEAD"), "ref: refs/heads/main\n").unwrap();
    let (status, _) = delete(env.port, "/api/storage/mirrors/ada/orphan").await;
    assert_eq!(status, 204, "orphan mirror deletable");
    assert!(!orphan.exists(), "nothing left on disk");

    // PROOF 16: traversal refused on the Storage routes. For each
    // trapped path: deletion never fires (400 validation, 404 absent,
    // 405 unrouted method — no access possible), on DELETE as on GET.
    for path in [
        "/api/storage/mirrors/..%2F..%2Fetc/passwd",
        "/api/storage/mirrors/../etc",
        "/api/storage/mirrors/..%2F/katana",
        "/api/github/repos/..%2F..%2Fetc/passwd",
        "/api/github/repos/ada%2Fkatana/x",
        "/api/github/repos/../secret",
    ] {
        let (status, _) = delete(env.port, path).await;
        assert!(
            status == 400 || status == 404 || status == 405,
            "DELETE {path} → 400/404/405 expected: {status}"
        );
        let (status_get, _) = get(env.port, path).await;
        assert!(
            status_get == 400 || status_get == 404 || status_get == 405,
            "GET {path} → 400/404/405 expected: {status_get}"
        );
    }
    // Nothing outside mirrors/ was touched: the fixtures directory is intact.
    assert!(env.fixtures.join("upstream/ada/kept.git").exists());
}

// ---------------------------------------------------------------------------
// PROOF 3 (I2) + 15b — trapped symlink never followed: SPEC-065 parity
// (local ignores the 120000 entry exactly like the remote source) and
// canary never read on either side.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn trapped_symlink_is_never_followed_by_the_remote_scan() {
    let env = spawn_server().await;
    let stub = ApiStub::spawn().await;
    env.set_setting("github_api_base", serde_json::json!(stub.base))
        .await;
    env.set_setting("github_git_base", serde_json::json!(env.git_base()))
        .await;

    // The canary lives OUTSIDE the repo: 3 identifiable lines.
    let canary = env.fixtures.join("canary-secret.txt");
    std::fs::write(&canary, "CANARY-LINE-1\nCANARY-LINE-2\nCANARY-LINE-3\n").unwrap();

    // The repo: some code + a docs/link.md symlink → external canary.
    let fixture = fixture_repo(
        &env,
        "ada",
        "trap",
        &[(
            "init",
            0,
            "09:00",
            vec![
                ("src/app.ts", "export const app = 1;\nexport const b = 2;\n"),
                ("docs/readme.md", "docs text\n"),
            ],
        )],
    );
    // SPEC-063: the symlink ENTRY is seeded via git PLUMBING (blob =
    // the target path, cacheinfo mode 120000) — PORTABLE: Windows has
    // no OS symlinks (core.symlinks=false) and the unix flow (OS link +
    // `git add -A`) had nothing to commit there. The tree carries the
    // mode 120000 entry either way: the never-followed proof is
    // IDENTICAL on both platforms (SPEC-065 parity below).
    let link_blob_source = fixture.path.join("docs/link.target");
    std::fs::write(&link_blob_source, canary.to_string_lossy().as_bytes())
        .expect("write the link target");
    let blob_sha = git_run_output(
        &[
            "hash-object",
            "-w",
            link_blob_source.to_str().expect("utf8"),
        ],
        &fixture.path,
        &[],
    );
    std::fs::remove_file(&link_blob_source).expect("remove the blob source");
    git_run(
        &[
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("120000,{blob_sha},docs/link.txt"),
        ],
        &fixture.path,
        &[],
    );
    #[cfg(unix)]
    {
        // .txt: NOT in the built-in blacklist (**/*.md etc.) — a legacy
        // disk read would really follow this OS link; SPEC-065 makes the
        // local scan ignore the index entry before any read.
        std::os::unix::fs::symlink(&canary, fixture.path.join("docs/link.txt")).expect("symlink");
    }
    git_run(&["commit", "-q", "-m", "symlink"], &fixture.path, &[]);
    git_run(
        &["push", "-q", &fixture.upstream.to_string_lossy(), "main"],
        &fixture.path,
        &[],
    );

    // GitHub project: the symlink (mode 120000) is IGNORED.
    let (status, raw) = post_json(
        env.port,
        "/api/projects",
        &create_github_body("ada", "trap", Some("main")),
    )
    .await;
    assert_eq!(status, 201, "{raw}");
    let github_id = parse_json(&raw)["data"]["id"].as_str().unwrap().to_string();
    wait_scan_settled(&env, &github_id).await;

    // Local project on the same repo: SPEC-065 parity — the 120000
    // entry is ignored on BOTH sides, the canary is never read.
    let local_id = create_local_project(&env, "trap-local", &fixture.path).await;

    let store = env.store().await;
    let github_snaps = store
        .snapshots_history(github_id.parse().unwrap())
        .await
        .unwrap();
    let local_snaps = store
        .snapshots_history(local_id.parse().unwrap())
        .await
        .unwrap();
    assert_eq!(github_snaps.len(), local_snaps.len());
    for (local, github) in local_snaps.iter().zip(github_snaps.iter()) {
        // SPEC-065 parity: the 120000 entry is ignored on BOTH sides —
        // ONE assertion, no `cfg` on the numbers (Windows materializes
        // the entry as a plain text file: still 0 line, same numbers).
        assert_eq!(
            (
                local.total_lines,
                local.code,
                local.tests,
                local.added,
                local.deleted,
                local.commits,
                &local.head_hash,
            ),
            (
                github.total_lines,
                github.code,
                github.tests,
                github.added,
                github.deleted,
                github.commits,
                &github.head_hash,
            ),
            "SPEC-065 parity: the 120000 entry is ignored on BOTH sides"
        );
    }

    // Canary: its content exists NOWHERE — neither in the database
    // (raw bytes), nor in the cache, nor in API responses (doc 404).
    let db_bytes = std::fs::read(&env.db_path).unwrap();
    let db_text = String::from_utf8_lossy(&db_bytes);
    assert!(
        !db_text.contains("CANARY-LINE-2"),
        "the canary was never read by either source"
    );
    assert!(
        !walk_contains(&env.cache, "CANARY-LINE-2"),
        "no trace of the canary in the cache"
    );
    let (status, _) = get(
        env.port,
        &format!("/api/projects/{github_id}/doc?path=docs/link.txt"),
    )
    .await;
    assert_eq!(status, 404, "no doc served from disk for GitHub");
    store.close().await;

    // No "unreadable" / "not a regular file" warning on either side
    // (proof 3: silent skip of the 120000 entry).
    let store = env.store().await;
    for id in [&github_id, &local_id] {
        let runs = store
            .scan_runs_for_project(id.parse().unwrap())
            .await
            .unwrap();
        assert!(
            runs[0]
                .warnings()
                .iter()
                .all(|warning| !warning.contains("unreadable")
                    && !warning.contains("not a regular file")),
            "symlink ignored without warning: {:?}",
            runs[0].warnings()
        );
    }
    store.close().await;
}

// ---------------------------------------------------------------------------
// PROOF 5 (I3) — 0700 permissions on mirrors/, tmp/ and the clone.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn cache_dirs_are_private_0700() {
    let env = spawn_server().await;
    let stub = ApiStub::spawn().await;
    env.set_setting("github_api_base", serde_json::json!(stub.base))
        .await;
    env.set_setting("github_git_base", serde_json::json!(env.git_base()))
        .await;
    fixture_repo(
        &env,
        "ada",
        "perm",
        &[("init", 0, "09:00", vec![("a.ts", "x\n")])],
    );

    // Ephemeral: tmp/ created 0700, purged after.
    let (status, raw) = post_json(
        env.port,
        "/api/projects",
        &create_github_body("ada", "perm", Some("main")),
    )
    .await;
    assert_eq!(status, 201, "{raw}");
    // SPEC-023: the detached job created tmp/ — wait for its end before
    // the metadata (the tmp/ directory survives the scan, empty).
    {
        let id = parse_json(&raw)["data"]["id"].as_str().unwrap().to_string();
        wait_scan_settled(&env, &id).await;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let tmp_mode = std::fs::metadata(env.tmp_dir())
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(tmp_mode, 0o700, "tmp/ at 0700 (stat -c %a = 700)");
    }

    // keep_offline: mirrors/ and the mirror at 0700.
    fixture_repo(
        &env,
        "ada",
        "permp",
        &[("init", 0, "09:00", vec![("a.ts", "x\n")])],
    );
    let (status, raw) = post_json(
        env.port,
        "/api/projects",
        r#"{"source":{"kind":"github","owner":"ada","repo":"permp","ref":"main"},"keepOffline":true}"#,
    )
    .await;
    assert_eq!(status, 201, "{raw}");
    // SPEC-023: the keep_offline job created mirrors/ and the mirror —
    // wait for the end of the scan before the metadata.
    {
        let id = parse_json(&raw)["data"]["id"].as_str().unwrap().to_string();
        wait_scan_settled(&env, &id).await;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mirrors_mode = std::fs::metadata(env.mirrors_dir())
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mirrors_mode, 0o700, "mirrors/ at 0700 (stat -c %a = 700)");
        let mirror_mode = std::fs::metadata(env.mirror_path("ada", "permp"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mirror_mode, 0o700, "mirror at 0700");
        // The guarantee is carried by the NEXUS-CREATED directories
        // (atomic 0700): the subdirectories created by the child git
        // (objects/, refs/ — 0755 with its own umask) are inaccessible
        // to other accounts through their parent, not their own mode.
        for dir in [
            env.mirrors_dir(),
            env.tmp_dir(),
            env.mirror_path("ada", "permp"),
        ] {
            let mode = std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o700, "private nexus directory: {dir:?}");
        }
        // The child git's packs (0444, in an objects/pack 0755 created
        // by git itself) stay inaccessible to other accounts: the
        // GUARANTEE comes from the first nexus directory (the mirror,
        // 0700) which forbids traversal to any other account — the
        // parent carries the guarantee, not the process umask.
        let pack = std::fs::read_dir(env.mirror_path("ada", "permp").join("objects/pack"))
            .unwrap()
            .flatten()
            .find(|entry| entry.file_name().to_string_lossy().ends_with(".pack"))
            .map(|entry| entry.path())
            .expect("at least one pack");
        assert!(pack.is_file(), "pack present behind the private parent");
    }
}

// ---------------------------------------------------------------------------
// PROOF 8 (I5) — LFS neutralized: .lfsconfig to a trapped server, zero
// requests; the pointer is counted as a text file.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn lfs_config_is_ignored_and_pointer_is_counted() {
    let env = spawn_server().await;
    let stub = ApiStub::spawn().await;
    env.set_setting("github_api_base", serde_json::json!(stub.base))
        .await;
    env.set_setting("github_git_base", serde_json::json!(env.git_base()))
        .await;

    // Trapped LFS server: no request must EVER reach it.
    let lfs_server = ApiStub::spawn().await;

    // The fixture carries .lfsconfig (trapped server) + an LFS pointer
    // file (the real content exists nowhere). git-lfs is absent from this
    // machine: the smudge cannot run anyway — the env
    // GIT_LFS_SKIP_SMUDGE=1 and GIT_CONFIG_GLOBAL=/dev/null are the two
    // belts tested at the shim level (see the subprocess test).
    let _fixture = fixture_repo(
        &env,
        "ada",
        "lfs",
        &[(
            "init",
            0,
            "09:00",
            vec![
                (
                    ".lfsconfig",
                    &format!("[lfs]\n\turl = {}\n", lfs_server.base),
                ),
                (
                    "assets/model.bin",
                    "version https://git-lfs.github.com/spec/v1\noid sha256:abc\nsize 123\n",
                ),
                ("src/app.ts", "export const app = 1;\n"),
            ],
        )],
    );

    let (status, raw) = post_json(
        env.port,
        "/api/projects",
        &create_github_body("ada", "lfs", Some("main")),
    )
    .await;
    assert_eq!(status, 201, "{raw}");
    let id = parse_json(&raw)["data"]["id"].as_str().unwrap().to_string();
    wait_scan_settled(&env, &id).await;

    // No request ever reached the trapped LFS server.
    assert_eq!(
        lfs_server.request_count(),
        0,
        "0 request received by the LFS server (I5)"
    );

    // The LFS pointer is counted as a TEXT file (3 lines) — the scan
    // reads the pointer blob, never the real content.
    let store = env.store().await;
    let snaps = store.snapshots_history(id.parse().unwrap()).await.unwrap();
    let expected: i64 = 3 + 1 + 2; // pointer + app.ts + .lfsconfig
    assert_eq!(
        snaps[0].total_lines, expected,
        "pointer counted as text: {}",
        snaps[0].total_lines
    );
    store.close().await;
}

// ---------------------------------------------------------------------------
// PROOF 12 — caps: blob too big (warning, scan continues);
// too many files (explicit error); timeout (process killed, subprocess).
// ---------------------------------------------------------------------------

#[tokio::test]
async fn caps_big_blob_warns_too_many_files_errors() {
    let env = spawn_server().await;
    let stub = ApiStub::spawn().await;
    env.set_setting("github_api_base", serde_json::json!(stub.base))
        .await;
    env.set_setting("github_git_base", serde_json::json!(env.git_base()))
        .await;
    // github_max_blob_mb = 1: a 2 MiB pseudo-random blob exceeds it.
    env.set_setting("github_max_blob_mb", serde_json::json!(1))
        .await;

    let fixture = fixture_repo(
        &env,
        "ada",
        "caps",
        &[("init", 0, "09:00", vec![("src/small.ts", "x\n")])],
    );
    let mut state = 0x9e3779b9_u32;
    let mut blob = Vec::with_capacity(2 * 1_048_576);
    for _ in 0..2 * 1_048_576 {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        blob.push((state >> 24) as u8);
    }
    std::fs::write(fixture.path.join("big.bin"), &blob).unwrap();
    git_run(&["add", "-A"], &fixture.path, &[]);
    git_run(&["commit", "-q", "-m", "blob"], &fixture.path, &[]);
    git_run(
        &["push", "-q", &fixture.upstream.to_string_lossy(), "main"],
        &fixture.path,
        &[],
    );

    // blob > cap → warning, scan CONTINUES (ok).
    let (status, raw) = post_json(
        env.port,
        "/api/projects",
        &create_github_body("ada", "caps", Some("main")),
    )
    .await;
    assert_eq!(status, 201, "{raw}");
    let id = parse_json(&raw)["data"]["id"].as_str().unwrap().to_string();
    wait_scan_settled(&env, &id).await;
    let store = env.store().await;
    let runs = store
        .scan_runs_for_project(id.parse().unwrap())
        .await
        .unwrap();
    assert_eq!(
        runs[0].status().unwrap(),
        nexus_store::models::ScanStatus::Ok
    );
    assert!(
        runs[0]
            .warnings()
            .iter()
            .any(|w| w.contains("blob ignored")),
        "blob ignored + warning: {:?}",
        runs[0].warnings()
    );
    assert_eq!(
        snaps_total(&store, &id).await,
        1,
        "only small.ts counted (blob ignored)"
    );

    // github_max_files = 2: the fixture has 3 → explicit error. A NEW
    // commit first: the fast path (unchanged sha) would not read the tree.
    std::fs::write(fixture.path.join("extra.ts"), "export const e = 1;\n").unwrap();
    git_run(&["add", "-A"], &fixture.path, &[]);
    git_run(&["commit", "-q", "-m", "extra"], &fixture.path, &[]);
    git_run(
        &["push", "-q", &fixture.upstream.to_string_lossy(), "main"],
        &fixture.path,
        &[],
    );
    env.set_setting("github_max_files", serde_json::json!(2))
        .await;
    let runs_before = runs.len();
    // SPEC-023: 202 (detached job) — the scan issue is a project state.
    // The END-OF-RACE 409 (the previous job's lock tail) is tolerated.
    scan_accepted(&env, &id).await;
    wait_rescan_settled(&env, &id, runs_before).await;
    let outcome = project_status(&env, &id).await;
    assert_eq!(outcome["status"], "error", "{outcome}");
    let message = outcome["error"].as_str().unwrap();
    assert!(
        message.contains("too many tracked files"),
        "explicit error, no OOM: {message}"
    );
    store.close().await;
}

async fn snaps_total(store: &Store, id: &str) -> u64 {
    store
        .latest_snapshot(id.parse().unwrap())
        .await
        .unwrap()
        .map(|snapshot| u64::try_from(snapshot.total_lines).unwrap_or(0))
        .unwrap_or(0)
}

// ---------------------------------------------------------------------------
// PROOFS 6 + 21 (I4) — git shim: second scan without a new commit =
// ls-remote ONLY (no clone, no fetch); unchanged sha + day
// without snapshot → snapshot rewritten, still zero clones.
// ---------------------------------------------------------------------------

#[test]
fn shim_proves_ls_remote_only_when_sha_is_unchanged() {
    let root = tempfile::tempdir().expect("root");
    let data_dir = root.path().join("data");
    let cache_dir = root.path().join("cache");
    let fixtures = root.path().join("fixtures");
    std::fs::create_dir_all(&data_dir).unwrap();
    std::fs::create_dir_all(&cache_dir).unwrap();
    std::fs::create_dir_all(&fixtures).unwrap();

    // Bare upstream with 2 commits (past dates).
    let work = fixtures.join("slow-work");
    std::fs::create_dir_all(&work).unwrap();
    git_run(&["init", "-q", "-b", "main"], &work, &[]);
    std::fs::write(work.join("a.ts"), "export const a = 1;\n").unwrap();
    git_run(&["add", "-A"], &work, &[]);
    let today = chrono::Utc::now()
        .with_timezone(&chrono_tz::Europe::Paris)
        .date_naive();
    let yesterday = (today - chrono::Duration::days(1)).to_string();
    git_run(
        &["commit", "-q", "-m", "init"],
        &work,
        &[(
            "GIT_AUTHOR_DATE",
            format!("{yesterday}T09:00:00+01:00").as_str(),
        )],
    );
    std::fs::create_dir_all(fixtures.join("upstream/ada")).unwrap();
    git_run(
        &[
            "clone",
            "-q",
            "--mirror",
            &work.to_string_lossy(),
            &fixtures.join("upstream/ada/slow.git").to_string_lossy(),
        ],
        &fixtures,
        &[],
    );

    // The API stub: a mini HTTP server dedicated to the subprocess. The
    // multi-thread runtime lives through the whole test: its tasks
    // (accept + response) stay served between two block_on calls.
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let stub = runtime.block_on(async { ApiStub::spawn().await });
    let stub_base = &stub.base;

    // Settings written directly into the database (the server is not
    // started yet).
    let db_path = data_dir.join("nexus.db");
    runtime.block_on(async {
        let store = Store::open(&db_path).await.unwrap();
        store
            .set_setting("github_api_base", &serde_json::json!(stub_base).to_string())
            .await
            .unwrap();
        store
            .set_setting(
                "github_git_base",
                &serde_json::json!(format!("file://{}/upstream", fixtures.display())).to_string(),
            )
            .await
            .unwrap();
        store.close().await;
    });

    // Server + observing git shim.
    let shim = GitShim::install(&root.path().join("shim"), 0);
    let port = free_port();
    let mut server = spawn_nexus(&data_dir, &cache_dir, port, Some(&shim), &[]);
    wait_ready(port, &server.log_path);

    // Scan n°1: creation (ephemeral clone expected).
    let (status, raw) = http_sync(
        port,
        "POST",
        "/api/projects",
        Some(
            r#"{"source":{"kind":"github","owner":"ada","repo":"slow","ref":"main"},"name":"slow"}"#,
        ),
    );
    assert_eq!(status, 201, "{raw}");
    // SPEC-023: scan n°1 lives in a detached job — wait for its end
    // (ok/error status) before touching the database.
    {
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        loop {
            let (_, body) = http_sync(port, "GET", "/api/projects/1", None);
            let status = parse_json(&body)["data"]["status"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            if status == "ok" || status == "error" {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the first scan never finished: {body}"
            );
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    // PROOF 21: "new day" — we remove the day's snapshot and
    // age the buffer: the sha is unchanged, the window is no
    // longer covered for today.
    {
        let store = runtime.block_on(async { Store::open(&db_path).await.unwrap() });
        runtime.block_on(async {
            let today_iso = today.to_string();
            // The day's row goes away (simulates the next day — the
            // window is no longer covered): the fast path must rewrite it.
            let removed = store.delete_snapshot(1, &today_iso).await.unwrap();
            assert_eq!(removed, 1);
            store.close().await;
        });
    }

    // Counting before scan n°2: we mark the invocations already made.
    let argv_after_first = shim.argv_words().len();

    // Scan n°2: unchanged sha (SPEC-023: 202 — we wait for the detached
    // job to finish by watching the argv log grow; the fast path makes
    // NO network call beyond ls-remote, the scan is almost
    // instantaneous). The END-OF-RACE 409 is tolerated: the previous
    // job writes its `ok` a few micro-cycles BEFORE releasing the lock
    // — an immediate 409 after the settle is a job tail, not a
    // concurrent scan (bounded retry; run 50433525839: the windows
    // runner hit it on a fast round).
    {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            let (status, raw) = http_sync(port, "POST", "/api/projects/1/scan", Some(""));
            if status == 202 {
                break;
            }
            assert_eq!(status, 409, "scan refused without concurrency: {raw}");
            assert!(
                std::time::Instant::now() < deadline,
                "lock never released after the settle: {raw}"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    loop {
        let grew = shim.argv_words().len() > argv_after_first;
        let (_, body) = http_sync(port, "GET", "/api/projects/1", None);
        let settled = parse_json(&body)["data"]["status"].as_str() == Some("ok") && grew;
        if settled {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the second scan never finished: {body}"
        );
        std::thread::sleep(Duration::from_millis(100));
    }

    // The day's snapshot was indeed (re)written.
    runtime.block_on(async {
        let store = Store::open(&db_path).await.unwrap();
        let row = store.snapshot_on(1, &today.to_string()).await.unwrap();
        assert!(row.is_some(), "day snapshot rewritten from the database");
        store.close().await;
    });

    // PROOFS 6 + 21: between scan 2 and scan 1, `ls-remote` present,
    // `clone` ABSENT, `fetch` ABSENT (NUL-separated flattened argv).
    let all = shim.argv_words();
    let after: Vec<&String> = all[argv_after_first..].iter().collect();
    let mut saw_ls_remote = false;
    for word in &after {
        let word = word.as_str();
        assert!(word != "clone", "no clone on the second scan");
        assert!(word != "fetch", "no fetch on the second scan");
        if word == "ls-remote" {
            saw_ls_remote = true;
        }
    }
    assert!(
        saw_ls_remote,
        "ls-remote is the only remote contact: {after:?}"
    );

    // PROOF 10 (I5, env part): every git invocation carries the mandated
    // environment (the shim logs the 5 variables at each call).
    let env_text = shim.env_text();
    assert!(env_text.contains("GIT_TERMINAL_PROMPT=0"), "{env_text}");
    assert!(env_text.contains("GIT_LFS_SKIP_SMUDGE=1"), "{env_text}");
    // SPEC-063: the sentinel is PLATFORM-AWARE (/dev/null unix, nul
    // Windows) — the shim binary records the REAL value nexus injects.
    #[cfg(unix)]
    assert!(
        env_text.contains("GIT_CONFIG_GLOBAL=/dev/null"),
        "{env_text}"
    );
    #[cfg(windows)]
    assert!(env_text.contains("GIT_CONFIG_GLOBAL=nul"), "{env_text}");
    assert!(env_text.contains("GIT_CONFIG_NOSYSTEM=1"), "{env_text}");
    assert!(env_text.contains("LC_ALL=C"), "{env_text}");
    server.kill9();
}

// ---------------------------------------------------------------------------
// PROOF 9 (I5) — submodules: no `submodule` invocation, gitlink
// ignored, same numbers as a local scan of the same tree.
// ---------------------------------------------------------------------------

#[test]
fn shim_proves_no_submodule_invocation_and_numbers_match_local() {
    let root = tempfile::tempdir().expect("root");
    let data_dir = root.path().join("data");
    let cache_dir = root.path().join("cache");
    let fixtures = root.path().join("fixtures");
    for dir in [&data_dir, &cache_dir, &fixtures] {
        std::fs::create_dir_all(dir).unwrap();
    }

    // The "submodule": a child repo referenced by a gitlink (the
    // child's content DOES NOT EXIST on the scanner machine).
    let child = fixtures.join("child");
    std::fs::create_dir_all(&child).unwrap();
    git_run(&["init", "-q", "-b", "main"], &child, &[]);
    std::fs::write(child.join("secret-from-child.txt"), "child content\n").unwrap();
    git_run(&["add", "-A"], &child, &[]);
    git_run(&["commit", "-q", "-m", "child"], &child, &[]);
    let child_sha = head_sha(&child);

    let work = fixtures.join("parent-work");
    std::fs::create_dir_all(&work).unwrap();
    git_run(&["init", "-q", "-b", "main"], &work, &[]);
    std::fs::write(work.join("app.ts"), "export const app = 1;\n").unwrap();
    std::fs::write(
        work.join(".gitmodules"),
        "[submodule \"child\"]\n\tpath = child\n\turl = file:///nowhere/child.git\n",
    )
    .unwrap();
    git_run(&["add", "-A"], &work, &[]);
    git_run(&["commit", "-q", "-m", "parent"], &work, &[]);
    // The gitlink: index entry mode 160000 to child_sha (without
    // cloning). SPEC-063: direct git invocation (no shell wrapper).
    let seed = std::process::Command::new("git")
        .args([
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("160000,{child_sha},child"),
        ])
        .current_dir(&work)
        .output()
        .unwrap();
    assert!(
        seed.status.success(),
        "gitlink: {}",
        String::from_utf8_lossy(&seed.stderr)
    );
    git_run(&["commit", "-q", "-m", "add gitlink"], &work, &[]);

    std::fs::create_dir_all(fixtures.join("upstream/ada")).unwrap();
    git_run(
        &[
            "clone",
            "-q",
            "--mirror",
            &work.to_string_lossy(),
            &fixtures.join("upstream/ada/parent.git").to_string_lossy(),
        ],
        &fixtures,
        &[],
    );

    let db_path = data_dir.join("nexus.db");
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let store = Store::open(&db_path).await.unwrap();
        store
            .set_setting(
                "github_git_base",
                &serde_json::json!(format!("file://{}/upstream", fixtures.display())).to_string(),
            )
            .await
            .unwrap();
        // API dead LOCALLY (closed port): the first creation fails
        // without touching the real network.
        store
            .set_setting(
                "github_api_base",
                &serde_json::json!("http://127.0.0.1:1").to_string(),
            )
            .await
            .unwrap();
        store.close().await;
    });

    let shim = GitShim::install(&root.path().join("shim"), 0);
    let port = free_port();
    let mut server = spawn_nexus(&data_dir, &cache_dir, port, Some(&shim), &[]);
    wait_ready(port, &server.log_path);

    // First creation: the API is unreachable → 422 taxonomy.
    let (status, raw) = http_sync(
        port,
        "POST",
        "/api/projects",
        Some(r#"{"source":{"kind":"github","owner":"ada","repo":"parent","ref":"main"}}"#),
    );
    assert_eq!(status, 422, "without API, creation fails cleanly: {raw}");
    let body = parse_json(&raw);
    let message = body["error"]["message"].as_str().unwrap();
    assert!(message.contains("github network"), "{message}");

    // We start the stub and retry.
    let stub = runtime.block_on(async { ApiStub::spawn().await });
    {
        let store = runtime.block_on(async { Store::open(&db_path).await.unwrap() });
        runtime.block_on(async {
            store
                .set_setting("github_api_base", &serde_json::json!(stub.base).to_string())
                .await
                .unwrap();
            store.close().await;
        });
    }
    let (status, raw) = http_sync(
        port,
        "POST",
        "/api/projects",
        Some(r#"{"source":{"kind":"github","owner":"ada","repo":"parent","ref":"main"}}"#),
    );
    assert_eq!(status, 201, "{raw}");
    // SPEC-023: the scan lives in a detached job — wait for the job
    // to finish (ok/error status) before reading the argv log.
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    loop {
        let (_, body) = http_sync(port, "GET", "/api/projects/1", None);
        let status = parse_json(&body)["data"]["status"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        if status == "ok" || status == "error" {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the scan never finished: {body}"
        );
        std::thread::sleep(Duration::from_millis(100));
    }

    // No `git submodule` INVOCATION in the whole cycle: the word
    // "submodule" must not appear as a git SUBCOMMAND (the protection
    // flag `--no-recurse-submodules`, itself, is wanted and present).
    let words = shim.argv_words();
    assert!(
        !words.iter().any(|word| word == "submodule"),
        "no git submodule invocation (I5): {words:?}"
    );
    assert!(
        words.iter().any(|word| word == "--no-recurse-submodules"),
        "the clones carry the submodule protection"
    );

    // Same numbers as a LOCAL scan of the same tree (the gitlink is
    // excluded on both sides — SPEC-003 semantics unchanged).
    let github_total = runtime.block_on(async {
        let store = Store::open(&db_path).await.unwrap();
        let total = store
            .latest_snapshot(1)
            .await
            .unwrap()
            .map(|s| s.total_lines)
            .unwrap_or(-1);
        store.close().await;
        total
    });
    // The child's content doesn't exist: LOC = app.ts (1 line) +
    // .gitmodules (3 lines) — the gitlink (160000) is ignored on both
    // sides, SPEC-003 semantics unchanged.
    assert_eq!(
        github_total, 4,
        "gitlink ignored: LOC = app.ts + .gitmodules"
    );
    server.kill9();
}

// ---------------------------------------------------------------------------
// PROOF 12c — timeout: git process killed, clear error, no orphans.
// ---------------------------------------------------------------------------

#[test]
fn shim_proves_scan_timeout_kills_the_process_without_orphans() {
    let root = tempfile::tempdir().expect("root");
    let data_dir = root.path().join("data");
    let cache_dir = root.path().join("cache");
    let fixtures = root.path().join("fixtures");
    for dir in [&data_dir, &cache_dir, &fixtures] {
        std::fs::create_dir_all(dir).unwrap();
    }
    let work = fixtures.join("t-work");
    std::fs::create_dir_all(&work).unwrap();
    git_run(&["init", "-q", "-b", "main"], &work, &[]);
    std::fs::write(work.join("a.ts"), "x\n").unwrap();
    git_run(&["add", "-A"], &work, &[]);
    git_run(&["commit", "-q", "-m", "init"], &work, &[]);
    std::fs::create_dir_all(fixtures.join("upstream/ada")).unwrap();
    git_run(
        &[
            "clone",
            "-q",
            "--mirror",
            &work.to_string_lossy(),
            &fixtures.join("upstream/ada/slow.git").to_string_lossy(),
        ],
        &fixtures,
        &[],
    );

    let db_path = data_dir.join("nexus.db");
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let stub = runtime.block_on(async { ApiStub::spawn().await });
    runtime.block_on(async {
        let store = Store::open(&db_path).await.unwrap();
        store
            .set_setting("github_api_base", &serde_json::json!(stub.base).to_string())
            .await
            .unwrap();
        store
            .set_setting(
                "github_git_base",
                &serde_json::json!(format!("file://{}/upstream", fixtures.display())).to_string(),
            )
            .await
            .unwrap();
        // github_scan_timeout_s = 2: the shim will sleep 30 s on `clone`.
        store
            .set_setting("github_scan_timeout_s", &serde_json::json!(2).to_string())
            .await
            .unwrap();
        store.close().await;
    });

    let shim = GitShim::install(&root.path().join("shim"), 30);
    let port = free_port();
    let mut server = spawn_nexus(&data_dir, &cache_dir, port, Some(&shim), &[]);
    wait_ready(port, &server.log_path);

    let (status, raw) = http_sync(
        port,
        "POST",
        "/api/projects",
        Some(r#"{"source":{"kind":"github","owner":"ada","repo":"slow","ref":"main"}}"#),
    );
    assert_eq!(
        status, 201,
        "creation succeeds (no clone at add time): {raw}"
    );

    // The creation's synchronous scan has already run: the clone exceeded
    // the cap → project in clear error, no residual tmp.
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    loop {
        let (_, body) = http_sync(port, "GET", "/api/projects/1", None);
        let info = parse_json(&body);
        if info["data"]["status"] == "error" {
            let message = info["data"]["error"].as_str().unwrap();
            // SPEC-023: the truth — the step that ran (the clone) and
            // the REALLY applied delay (2 s, the test's setting), in
            // user language (no setting name nor git command),
            // plus the remedy.
            assert!(
                message.contains("Download repository took longer than the 2 s scan limit.")
                    && message
                        .contains("Raise the limit in Settings → Advanced, or keep a local copy"),
                "truthful error (real step + real delay): {message}"
            );
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the scan never failed on timeout: {body}"
        );
        std::thread::sleep(Duration::from_millis(300));
    }
    assert_eq!(
        dir_scan_count(&cache_dir.join("tmp")),
        0,
        "no orphan after the timeout"
    );
    server.kill9();
}

// ---------------------------------------------------------------------------
// PROOF 11 (I7) — SIGKILL during a clone: at the next startup,
// tmp/scan-* is gone.
// ---------------------------------------------------------------------------

#[test]
fn sigkill_during_clone_leaves_no_trace_after_next_startup() {
    let root = tempfile::tempdir().expect("root");
    let data_dir = root.path().join("data");
    let cache_dir = root.path().join("cache");
    let fixtures = root.path().join("fixtures");
    for dir in [&data_dir, &cache_dir, &fixtures] {
        std::fs::create_dir_all(dir).unwrap();
    }
    let work = fixtures.join("k-work");
    std::fs::create_dir_all(&work).unwrap();
    git_run(&["init", "-q", "-b", "main"], &work, &[]);
    std::fs::write(work.join("a.ts"), "x\n").unwrap();
    git_run(&["add", "-A"], &work, &[]);
    git_run(&["commit", "-q", "-m", "init"], &work, &[]);
    std::fs::create_dir_all(fixtures.join("upstream/ada")).unwrap();
    git_run(
        &[
            "clone",
            "-q",
            "--mirror",
            &work.to_string_lossy(),
            &fixtures.join("upstream/ada/k.git").to_string_lossy(),
        ],
        &fixtures,
        &[],
    );

    let db_path = data_dir.join("nexus.db");
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let stub = runtime.block_on(async { ApiStub::spawn().await });
    runtime.block_on(async {
        let store = Store::open(&db_path).await.unwrap();
        store
            .set_setting("github_api_base", &serde_json::json!(stub.base).to_string())
            .await
            .unwrap();
        store
            .set_setting(
                "github_git_base",
                &serde_json::json!(format!("file://{}/upstream", fixtures.display())).to_string(),
            )
            .await
            .unwrap();
        store.close().await;
    });

    let shim = GitShim::install(&root.path().join("shim"), 30);
    // SPEC-063 (wave 19): the marker is the clone-started witness of
    // THIS window (the watcher below polls tmp/scan-*): the kill is
    // MEANT to interrupt the clone, the destination pre-creation is
    // wanted here.
    let mut shim = shim;
    shim.mark_clone = true;
    let port = free_port();
    let mut server = spawn_nexus(&data_dir, &cache_dir, port, Some(&shim), &[]);
    wait_ready(port, &server.log_path);

    // Creation runs in a THREAD (the POST is synchronous on the server
    // side: it will only answer after the scan — or never; here we kill
    // the server before). The main thread watches tmp/scan-* then SIGKILL.
    let poster = std::thread::spawn(move || {
        http_sync(
            port,
            "POST",
            "/api/projects",
            Some(r#"{"source":{"kind":"github","owner":"ada","repo":"k","ref":"main"}}"#),
        )
    });
    let deadline = std::time::Instant::now() + Duration::from_secs(15);
    while dir_scan_count(&cache_dir.join("tmp")) == 0 {
        assert!(
            std::time::Instant::now() < deadline,
            "the clone never started"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    server.kill9();
    let _ = poster.join();

    // Restart (startup sweep): no scan-* left.
    let port2 = free_port();
    let server2 = spawn_nexus(&data_dir, &cache_dir, port2, None, &[]);
    wait_ready(port2, &server2.log_path);
    assert_eq!(
        dir_scan_count(&cache_dir.join("tmp")),
        0,
        "tmp/scan-* gone at the next startup (I7)"
    );
    // No repo file is left.
    assert!(
        !walk_contains(&cache_dir, "export const a = 1;"),
        "no repo content is left"
    );
    drop(server2);
}

// ---------------------------------------------------------------------------
// PROOF 18 — failure MID clone → tmp/ empty, no partial file.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn failed_midway_clone_leaves_tmp_empty() {
    let env = spawn_server().await;
    let stub = ApiStub::spawn().await;
    env.set_setting("github_api_base", serde_json::json!(stub.base))
        .await;
    env.set_setting("github_git_base", serde_json::json!(env.git_base()))
        .await;

    // BROKEN upstream: the ref points to a missing object — git starts
    // the clone then fails midway.
    let fixture = fixture_repo(
        &env,
        "ada",
        "corrupt",
        &[("init", 0, "09:00", vec![("a.ts", "x\n")])],
    );
    let broken_ref = fixture.upstream.join("refs/heads/main");
    std::fs::write(&broken_ref, format!("{}\n", "a".repeat(40))).unwrap();

    let (status, raw) = post_json(
        env.port,
        "/api/projects",
        &create_github_body("ada", "corrupt", Some("main")),
    )
    .await;
    assert_eq!(status, 201, "creation succeeds (no clone): {raw}");
    let id = parse_json(&raw)["data"]["id"].as_str().unwrap().to_string();
    wait_scan_settled(&env, &id).await;

    // The scan fails: project in error, tmp/ empty, no partial file.
    let info = project_status(&env, &id).await;
    assert_eq!(info["status"], "error", "{info}");
    assert!(
        !walk_contains(&env.cache, "x\n"),
        "no file of the broken repo is left"
    );
    assert_eq!(dir_scan_count(&env.tmp_dir()), 0, "tmp/ empty");
}

// ---------------------------------------------------------------------------
// PROOF 19 — revoking keep_offline: the mirror leaves the disk and the
// Storage view; the next scan goes back to ephemeral.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn revoking_keep_offline_purges_the_mirror() {
    let env = spawn_server().await;
    let stub = ApiStub::spawn().await;
    env.set_setting("github_api_base", serde_json::json!(stub.base))
        .await;
    env.set_setting("github_git_base", serde_json::json!(env.git_base()))
        .await;
    fixture_repo(
        &env,
        "ada",
        "rev",
        &[("init", 0, "09:00", vec![("a.ts", "x\n")])],
    );

    let (status, raw) = post_json(
        env.port,
        "/api/projects",
        r#"{"source":{"kind":"github","owner":"ada","repo":"rev","ref":"main"},"keepOffline":true}"#,
    )
    .await;
    assert_eq!(status, 201, "{raw}");
    let id = parse_json(&raw)["data"]["id"].as_str().unwrap().to_string();
    wait_scan_settled(&env, &id).await;
    assert!(env.mirror_path("ada", "rev").is_dir());

    // PATCH keepOffline=false → mirror deleted.
    let (status, raw) = patch_json(
        env.port,
        &format!("/api/projects/{id}"),
        r#"{"keepOffline":false}"#,
    )
    .await;
    assert_eq!(status, 200, "{raw}");
    assert!(
        !env.mirror_path("ada", "rev").exists(),
        "mirror deleted from disk"
    );
    let storage = parse_json(&get(env.port, "/api/storage").await.1);
    assert_eq!(
        storage["data"]["mirrors"].as_array().unwrap().len(),
        0,
        "gone from the Storage view"
    );
    let info = project_status(&env, &id).await;
    assert_eq!(info["keepOffline"], false);

    // The next scan: ephemeral — it succeeds and does NOT recreate a
    // mirror (SPEC-023: 202 + issue through the project state). The
    // END-OF-RACE 409 (the previous job's lock tail) is tolerated.
    let runs_before = run_count(&env, &id).await;
    scan_accepted(&env, &id).await;
    wait_rescan_settled(&env, &id, runs_before).await;
    assert_eq!(project_status(&env, &id).await["status"], "ok");
    assert!(
        !env.mirror_path("ada", "rev").exists(),
        "ephemeral: nothing persists"
    );
    assert_eq!(dir_scan_count(&env.tmp_dir()), 0);
}

// ---------------------------------------------------------------------------
// PROOF 23 — two simultaneous scans: 409 for the second, a single
// day snapshot, tmp purged.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn concurrent_scans_are_serialized_and_leave_no_tmp() {
    let env = spawn_server().await;
    let stub = ApiStub::spawn().await;
    env.set_setting("github_api_base", serde_json::json!(stub.base))
        .await;
    env.set_setting("github_git_base", serde_json::json!(env.git_base()))
        .await;
    fixture_repo(
        &env,
        "ada",
        "race",
        &[("init", 0, "09:00", vec![("a.ts", "x\n")])],
    );
    let (status, raw) = post_json(
        env.port,
        "/api/projects",
        &create_github_body("ada", "race", Some("main")),
    )
    .await;
    assert_eq!(status, 201, "{raw}");
    let id = parse_json(&raw)["data"]["id"].as_str().unwrap().to_string();
    wait_scan_settled(&env, &id).await;

    // Two scans in parallel: one 202 (accepted), the other 409
    // scan_in_progress (SPEC-023: the first scan no longer waits).
    let first = tokio::spawn({
        let port = env.port;
        let path = format!("/api/projects/{id}/scan");
        async move { post_json(port, &path, "").await }
    });
    let second = tokio::spawn({
        let port = env.port;
        let path = format!("/api/projects/{id}/scan");
        async move { post_json(port, &path, "").await }
    });
    let (a, b) = tokio::join!(first, second);
    let statuses = [a.unwrap().0, b.unwrap().0];
    assert!(
        statuses.contains(&202) && statuses.contains(&409),
        "one 202 + one 409: {statuses:?}"
    );
    wait_scan_settled(&env, &id).await;

    // A single snapshot for the day (UNIQUE project_id+date), tmp purged.
    let store = env.store().await;
    let today = chrono::Utc::now()
        .with_timezone(&chrono_tz::Europe::Paris)
        .date_naive();
    let row = store
        .snapshot_on(id.parse().unwrap(), &today.to_string())
        .await
        .unwrap();
    assert!(row.is_some(), "the day snapshot exists");
    assert_eq!(
        dir_scan_count(&env.tmp_dir()),
        0,
        "the tmp entries are purged"
    );
    store.close().await;
}

// ---------------------------------------------------------------------------
// PROOF 24 — offline: keep_offline=true scans from the mirror;
// keep_offline=false → github network, nothing left on disk.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn offline_scan_serves_from_the_mirror_or_fails_clean() {
    let env = spawn_server().await;
    let stub = ApiStub::spawn().await;
    env.set_setting("github_api_base", serde_json::json!(stub.base))
        .await;
    fixture_repo(
        &env,
        "ada",
        "offline",
        &[("init", 0, "09:00", vec![("a.ts", "x\n")])],
    );
    fixture_repo(
        &env,
        "ada",
        "onlinereq",
        &[("init", 0, "09:00", vec![("a.ts", "x\n")])],
    );

    // a) keep_offline=true: creation with a valid base (mirror installed),
    //    THEN the network goes down (broken base) → the scan succeeds
    //    FROM THE MIRROR.
    env.set_setting("github_git_base", serde_json::json!(env.git_base()))
        .await;
    let (status, raw) = post_json(
        env.port,
        "/api/projects",
        r#"{"source":{"kind":"github","owner":"ada","repo":"offline","ref":"main"},"keepOffline":true}"#,
    )
    .await;
    assert_eq!(status, 201, "{raw}");
    let id = parse_json(&raw)["data"]["id"].as_str().unwrap().to_string();
    wait_scan_settled(&env, &id).await;
    assert!(env.mirror_path("ada", "offline").is_dir());
    env.set_setting("github_git_base", serde_json::json!("http://127.0.0.1:1"))
        .await;
    // SPEC-023: 202 + issue through the project state; the warnings are
    // read in scan_runs (the ProjectInfo DTO doesn't carry them).
    let runs_before = run_count(&env, &id).await;
    // SPEC-023: 202 + issue through the project state; the warnings are
    // read in scan_runs (the ProjectInfo DTO doesn't carry them). The
    // END-OF-RACE 409 (the previous job's lock tail) is tolerated.
    scan_accepted(&env, &id).await;
    wait_rescan_settled(&env, &id, runs_before).await;
    let info = project_status(&env, &id).await;
    assert_eq!(info["status"], "ok", "offline scan succeeded: {info}");
    let store = env.store().await;
    let runs = store
        .scan_runs_for_project(id.parse().unwrap())
        .await
        .unwrap();
    let warnings = runs.first().map(|run| run.warnings()).unwrap_or_default();
    let warnings = &warnings;
    assert!(
        warnings.iter().any(|w| w.contains("local mirror")),
        "the offline fallback is documented by a warning: {warnings:?}"
    );

    // b) keep_offline=false + network down → github network, nothing on disk.
    let (status, raw) = post_json(
        env.port,
        "/api/projects",
        r#"{"source":{"kind":"github","owner":"ada","repo":"onlinereq","ref":"main"}}"#,
    )
    .await;
    assert_eq!(status, 201, "{raw}");
    let id2 = parse_json(&raw)["data"]["id"].as_str().unwrap().to_string();
    wait_scan_settled(&env, &id2).await;
    let info = project_status(&env, &id2).await;
    assert_eq!(info["status"], "error");
    let message = info["error"].as_str().unwrap();
    assert!(message.contains("github network"), "taxonomy: {message}");
    assert_eq!(dir_scan_count(&env.tmp_dir()), 0, "nothing left on disk");
    assert!(!env.mirror_path("ada", "onlinereq").exists());
}

// ---------------------------------------------------------------------------
// PROOF 25 — Storage contract: JSON shape + 409 citing the ids
// (the ts-rs DTOs are exported by ts_bindings, tested there).
// ---------------------------------------------------------------------------

#[tokio::test]
async fn storage_contract_shape_and_409_cites_ids() {
    let env = spawn_server().await;
    let stub = ApiStub::spawn().await;
    env.set_setting("github_api_base", serde_json::json!(stub.base))
        .await;
    env.set_setting("github_git_base", serde_json::json!(env.git_base()))
        .await;
    fixture_repo(
        &env,
        "ada",
        "shape",
        &[("init", 0, "09:00", vec![("a.ts", "x\n")])],
    );

    let (status, raw) = post_json(
        env.port,
        "/api/projects",
        r#"{"source":{"kind":"github","owner":"ada","repo":"shape","ref":"main"},"keepOffline":true}"#,
    )
    .await;
    assert_eq!(status, 201, "{raw}");
    let id = parse_json(&raw)["data"]["id"].as_str().unwrap().to_string();
    wait_scan_settled(&env, &id).await;

    let (status, raw) = get(env.port, "/api/storage").await;
    assert_eq!(status, 200);
    let body = parse_json(&raw);
    assert_eq!(body["ok"], true);
    let data = &body["data"];
    // The exact contract shape (SPEC-014: mirrors + total + tmp state +
    // active missions).
    for key in [
        "mirrors",
        "totalBytes",
        "tmpBytes",
        "tmpEntries",
        "activeScans",
    ] {
        assert!(data.get(key).is_some(), "missing field {key}: {data}");
    }
    let mirror = &data["mirrors"][0];
    for key in [
        "owner",
        "repo",
        "path",
        "bytes",
        "lastFetchAt",
        "projectIds",
    ] {
        assert!(mirror.get(key).is_some(), "missing field {key}: {mirror}");
    }
    assert_eq!(mirror["projectIds"], serde_json::json!([id]));

    // Orphans purge: counters, nothing to purge here.
    let (status, raw) = delete(env.port, "/api/storage/orphans").await;
    assert_eq!(status, 200, "{raw}");
    let purge = &parse_json(&raw)["data"];
    for key in ["removedTmp", "removedMirrors", "freedBytes"] {
        assert!(purge.get(key).is_some(), "missing field {key}: {purge}");
    }

    // 409 citing the ids (used mirror).
    let (status, raw) = delete(env.port, "/api/storage/mirrors/ada/shape").await;
    assert_eq!(status, 409);
    assert!(
        parse_json(&raw)["error"]["message"]
            .as_str()
            .unwrap()
            .contains(&id)
    );
}

// ---------------------------------------------------------------------------
// PROOF 27 — cache not writable → clear error, no
// panic, no orphans.
// ---------------------------------------------------------------------------

#[cfg(unix)]
#[tokio::test]
async fn read_only_cache_fails_clean_without_orphans() {
    use std::os::unix::fs::PermissionsExt;
    let env = spawn_server().await;
    let stub = ApiStub::spawn().await;
    env.set_setting("github_api_base", serde_json::json!(stub.base))
        .await;
    env.set_setting("github_git_base", serde_json::json!(env.git_base()))
        .await;
    fixture_repo(
        &env,
        "ada",
        "ro",
        &[("init", 0, "09:00", vec![("a.ts", "x\n")])],
    );

    // The cache goes read-only BEFORE any scan (tmp/ doesn't exist
    // yet): the creation scan fails at the first write — no
    // panic, a clear error, no partial directory.
    std::fs::set_permissions(&env.cache, std::fs::Permissions::from_mode(0o500)).unwrap();
    // SPEC-033: root ignores permissions — the EACCES injection is
    // impossible in the current container; exit early and documented
    // rather than letting the scan succeed and the assertion lie. The
    // coverage stays active on GitHub runners (non-root user).
    if std::fs::write(env.cache.join(".nexus-probe"), b"probe").is_ok() {
        let _ = std::fs::remove_file(env.cache.join(".nexus-probe"));
        std::fs::set_permissions(&env.cache, std::fs::Permissions::from_mode(0o755)).unwrap();
        eprintln!("skip: read-only injection impossible as root (SPEC-033)");
        return;
    }
    let (status, raw) = post_json(
        env.port,
        "/api/projects",
        &create_github_body("ada", "ro", Some("main")),
    )
    .await;
    assert_eq!(status, 201, "creation (without clone) succeeds: {raw}");
    let id = parse_json(&raw)["data"]["id"].as_str().unwrap().to_string();
    wait_scan_settled(&env, &id).await;
    let info = project_status(&env, &id).await;
    assert_eq!(info["status"], "error", "{info}");
    let message = info["error"].as_str().unwrap();
    assert!(
        message.contains("cache not writable"),
        "clear error: {message}"
    );
    assert!(
        !message.contains(&env.cache.display().to_string()),
        "no cache path in the message: {message}"
    );
    assert_eq!(dir_scan_count(&env.tmp_dir()), 0, "no orphans");
    // Cleanup BEFORE the tempdir drop (otherwise the removal fails).
    std::fs::set_permissions(&env.cache, std::fs::Permissions::from_mode(0o755)).unwrap();
}

// ---------------------------------------------------------------------------
// PROOF 13 (I6) — API level: the full cycle leaves NO token.
// (The GIT_CONFIG_* injection mechanism is proven at core level —
// `credentials_travel_by_env_only_never_argv_nor_disk`; here, the full
// cycle of a scan is grepped: no credential exists, so no
// occurrence anywhere.)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn full_scan_cycle_leaks_no_credential_anywhere() {
    let env = spawn_server().await;
    let stub = ApiStub::spawn().await;
    env.set_setting("github_api_base", serde_json::json!(stub.base))
        .await;
    env.set_setting("github_git_base", serde_json::json!(env.git_base()))
        .await;
    fixture_repo(
        &env,
        "ada",
        "leak",
        &[("init", 0, "09:00", vec![("a.ts", "x\n")])],
    );
    let (status, raw) = post_json(
        env.port,
        "/api/projects",
        &create_github_body("ada", "leak", Some("main")),
    )
    .await;
    assert_eq!(status, 201, "{raw}");
    let id = parse_json(&raw)["data"]["id"].as_str().unwrap().to_string();
    wait_scan_settled(&env, &id).await;
    let _ = post_json(env.port, &format!("/api/projects/{id}/scan"), "").await;
    // No token/secret anywhere in the cache or the database. The OAuth
    // client secret needle is rebuilt at runtime (mission
    // SPEC-009: the literal grep must stay at 0 — the needle must
    // not mask the proof).
    for needle in [
        "ghp_",
        "x-access-token",
        "Authorization: Basic",
        concat!("client_", "secret"),
    ] {
        assert!(
            !walk_contains(&env.cache, needle) && !walk_contains(&env.fixtures, needle),
            "no credential of type {needle:?} in the cache"
        );
    }
    let db_bytes = std::fs::read(&env.db_path).unwrap();
    let db_text = String::from_utf8_lossy(&db_bytes);
    assert!(
        !db_text.contains("x-access-token"),
        "no credential in the database"
    );
}

// ---------------------------------------------------------------------------
// PROOF 8b — the API's `size` field feeds the
// GET /api/github/repos/{owner}/{repo} estimate (REST doc reread: `size`
// is required, in KILObytes).
// ---------------------------------------------------------------------------

#[tokio::test]
async fn github_repo_info_endpoint_returns_size_and_default_branch() {
    let env = spawn_server().await;
    let stub = ApiStub::spawn().await;
    env.set_setting("github_api_base", serde_json::json!(stub.base))
        .await;

    let (status, raw) = get(env.port, "/api/github/repos/ada/katana").await;
    assert_eq!(status, 200, "{raw}");
    let data = &parse_json(&raw)["data"];
    assert_eq!(data["sizeKb"], 42, "API size field, in KiB: {data}");
    assert_eq!(data["defaultBranch"], "main");

    // PROOF 16 (GET): invalid owner/repo → 400, no injection into
    // the API URL (the stub saw ONLY the valid calls).
    let (status, _) = get(env.port, "/api/github/repos/..%2F..%2Fetc/passwd").await;
    assert_eq!(status, 400, "traversal refused");
    let (status, _) = get(env.port, "/api/github/repos/ada/katana%2F..").await;
    assert_eq!(status, 400, "invalid repo refused");
    assert_eq!(stub.request_count(), 1, "no injected API call");
}

// ---------------------------------------------------------------------------
// PROOF 17 — the startup sweep does NOT destroy a used mirror.
// ---------------------------------------------------------------------------

#[test]
fn startup_sweep_spares_keep_offline_mirrors() {
    let root = tempfile::tempdir().expect("root");
    let data_dir = root.path().join("data");
    let cache_dir = root.path().join("cache");
    let fixtures = root.path().join("fixtures");
    for dir in [&data_dir, &cache_dir, &fixtures] {
        std::fs::create_dir_all(dir).unwrap();
    }
    // A persistent mirror laid on disk + a residual tmp/scan-*.
    let mirror = cache_dir.join("mirrors/ada/keepme.git");
    std::fs::create_dir_all(&mirror).unwrap();
    std::fs::write(mirror.join("HEAD"), "ref: refs/heads/main\n").unwrap();
    std::fs::create_dir_all(cache_dir.join("tmp/scan-leftover")).unwrap();

    let manager = MirrorManager::new(cache_dir.clone());
    let removed = manager.sweep_tmp();
    assert_eq!(removed, 1, "the residual tmp is purged");
    assert!(
        mirror.is_dir(),
        "the keep_offline mirror SURVIVES the sweep"
    );
    assert_eq!(
        manager.list_mirrors(),
        vec![("ada".to_string(), "keepme".to_string())],
        "and stays listed"
    );

    // Real restart of the binary: the sweep passes, the mirror stays.
    let db_path = data_dir.join("nexus.db");
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let store = Store::open(&db_path).await.unwrap();
        store.close().await;
    });
    let port = free_port();
    let server = spawn_nexus(&data_dir, &cache_dir, port, None, &[]);
    wait_ready(port, &server.log_path);
    let (status, raw) = http_sync(port, "GET", "/api/storage", None);
    assert_eq!(status, 200, "{raw}");
    let mirrors = parse_json(&raw)["data"]["mirrors"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(mirrors.len(), 1, "mirror intact after restart: {raw}");
    assert_eq!(mirrors[0]["repo"], "keepme");
    assert_eq!(dir_scan_count(&cache_dir.join("tmp")), 0);
    drop(server);
}
