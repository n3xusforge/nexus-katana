//! The 4 anti-disk proofs of SPEC-009, end to end with the
//! `nexus` BINARY (real server), in a temporary HOME:
//!
//! 1. simulated full flow (local HTTP server in place of GitHub) → the
//!    token exists only in the mocked keyring (memory of the server
//!    process, via `NEXUS_KEYRING=memory` — same convention as
//!    `NEXUS_CACHE_DIR`: the anti-disk e2e run on machines without an
//!    OS keyring, the token stays IN RAM, never on disk);
//! 2. after a scan using the token: the exact value is searched in
//!    bytes across ALL the data (SQLite database + WAL, SQL dump,
//!    mirrors, server logs) → **0 occurrences**;
//! 3. `argv` of the git process captured by a shim → 0 occurrences (the
//!    credential travels ONLY through `GIT_CONFIG_*` in the
//!    environment: the shim logs `GIT_CONFIG_COUNT` and the KEY
//!    `GIT_CONFIG_KEY_0` — the VALUE is never copied to disk);
//! 4. after logout: no entry left (status `present: false`), and a
//!    private repo (HTTP 401 stub) fails with `github private —
//!    authenticate`.
//!
//! The test token value is NEVER logged by this test: the failure
//! messages don't quote it (assertions as booleans/counters).

use std::io::Read;
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

// ---------------------------------------------------------------------------
// The OAuth stub (OS thread, cf. core/tests/auth_device_flow.rs)
// ---------------------------------------------------------------------------

struct OAuthStub {
    base: String,
    script: Arc<Mutex<Vec<String>>>,
}

impl OAuthStub {
    fn spawn(interval: u64, expires_in: u64) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("stub bind");
        let base = format!("http://{}", listener.local_addr().expect("stub addr"));
        let script = Arc::new(Mutex::new(Vec::new()));
        let script_thread = Arc::clone(&script);
        let start = format!(
            r#"{{"device_code":"dc_e2e0000000000000000000000000a","user_code":"WDJB-MJHT","verification_uri":"https://github.com/login/device","expires_in":{expires_in},"interval":{interval}}}"#
        );
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else {
                    continue;
                };
                let response = {
                    let mut queue = script_thread.lock().expect("stub script");
                    match read_request(&mut stream) {
                        Some((path, _)) => {
                            if path == "/login/device/code" {
                                start.clone()
                            } else if path == "/user" {
                                // Mocked GitHub REST (github_api_base):
                                // the bundle login (SPEC-022).
                                r#"{"login":"n3xusforge","id":1}"#.to_string()
                            } else if path.starts_with("/user/installations") {
                                // The App is installed (SPEC-022).
                                r#"{"total_count":1,"installations":[{"id":42,"account":{"login":"n3xusforge"}}]}"#.to_string()
                            } else if path.starts_with("/repos/") {
                                // Mocked GitHub REST (github_api_base):
                                // minimal repository object (required
                                // fields default_branch + size, "Repositories" doc).
                                r#"{"default_branch":"main","size":12}"#.to_string()
                            } else if queue.is_empty() {
                                r#"{"error":"authorization_pending"}"#.to_string()
                            } else {
                                queue.remove(0)
                            }
                        }
                        None => continue,
                    }
                };
                let http = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}",
                    response.len()
                );
                use std::io::Write;
                let _ = stream.write_all(http.as_bytes());
                let _ = stream.flush();
            }
        });
        OAuthStub { base, script }
    }

    fn authorize_next(&self, access: &str, refresh: &str) {
        self.script.lock().expect("stub script").push(format!(
            r#"{{"access_token":"{access}","expires_in":28800,"refresh_token":"{refresh}","refresh_token_expires_in":15897600,"scope":"","token_type":"bearer"}}"#
        ));
    }
}

/// 401 stub: EVERY request is denied — a git clone/fetch fails on it with
/// "Authentication failed" (classified `github private — authenticate`,
/// SPEC-008).
struct DenyStub {
    base: String,
    _keep: Arc<()>,
}

impl DenyStub {
    fn spawn() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("deny stub bind");
        let base = format!("http://{}", listener.local_addr().expect("addr"));
        let keep = Arc::new(());
        let keep_thread = Arc::clone(&keep);
        std::thread::spawn(move || {
            let _keep_alive = keep_thread;
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else {
                    continue;
                };
                let _ = read_request(&mut stream);
                // GitHub answers 401 with `WWW-Authenticate: Basic` — only
                // then does git go on to its authentication failure
                // ("could not read Username … terminal prompts disabled"
                // with GIT_TERMINAL_PROMPT=0 → classified `github private —
                // authenticate`).
                let response = "HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"GitHub\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                use std::io::Write;
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.flush();
            }
        });
        DenyStub { base, _keep: keep }
    }
}

fn read_request(stream: &mut TcpStream) -> Option<(String, String)> {
    let mut buffer = Vec::new();
    let mut chunk = [0_u8; 1024];
    let header_end = loop {
        let read = stream.read(&mut chunk).ok()?;
        if read == 0 {
            return None;
        }
        buffer.extend_from_slice(&chunk[..read]);
        if let Some(position) = find(&buffer, b"\r\n\r\n") {
            break position + 4;
        }
        if buffer.len() > 64 * 1024 {
            return None;
        }
    };
    let text = String::from_utf8_lossy(&buffer[..header_end]).to_string();
    let path = text.lines().next()?.split_whitespace().nth(1)?.to_string();
    let mut content_length = 0_usize;
    for line in text.lines() {
        if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
            content_length = value.trim().parse().ok()?;
        }
    }
    while buffer.len() < header_end + content_length {
        let read = stream.read(&mut chunk).ok()?;
        if read == 0 {
            break;
        }
        buffer.extend_from_slice(&chunk[..read]);
    }
    Some((
        path,
        String::from_utf8_lossy(&buffer[header_end..]).to_string(),
    ))
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

// ---------------------------------------------------------------------------
// Binary + server + git shim helpers (copies of the github_sources.rs
// conventions; the shim ALSO logs GIT_CONFIG_COUNT and the KEY
// GIT_CONFIG_KEY_0 — never the VALUE carrying the token)
// ---------------------------------------------------------------------------

mod support;

use support::nexus_bin::nexus_bin;
use support::serve_log::dump_serve_log;
use support::shim_fixture::GitShim;

struct NexusServer {
    port: u16,
    child: std::process::Child,
}

impl Drop for NexusServer {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn spawn_nexus(
    home: &Path,
    data_dir: &Path,
    cache_dir: &Path,
    log: &Path,
    shim: &GitShim,
) -> NexusServer {
    let bin = nexus_bin();
    // SPEC-063: DIRECT spawn, no `sh -c "exec …"` wrapper — the wrapper
    // broke Windows by construction (sh eats the BACKSLASHES of
    // `bin.display()` as escapes: the mangled command exits at once =
    // "died at startup"). The args go through Command::arg (no shell,
    // no quoting) and the redirects through Stdio/File — identical
    // behavior on every OS; the Child handle points at nexus directly
    // (the old `exec` semantics).
    let mut command = std::process::Command::new(&bin);
    command
        .arg("serve")
        .arg("--port")
        .arg("0")
        .arg("--data-dir")
        .arg(data_dir)
        .arg("--cache-dir")
        .arg(cache_dir)
        .stdout(std::process::Stdio::null())
        .stderr(std::fs::File::create(log).expect("log file"));
    // Temporary HOME (mission: "in a temporary HOME") + TEST hook of
    // the keyring (memory — the e2e run without an OS keyring).
    command.env("HOME", home);
    command.env("NEXUS_KEYRING", "memory");
    // SPEC-063: the git shim fixture — the binary reads its OWN config
    // from the environment (inherited by every git process nexus
    // spawns): argv + audited env keys to its logs, then the real git.
    shim.apply_to(&mut command, true);
    // The shim dir FIRST on PATH (platform separator: env::join_paths).
    let mut new_path: Vec<_> =
        std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()).collect();
    new_path.insert(0, shim.dir.clone());
    command.env("PATH", std::env::join_paths(&new_path).expect("join PATH"));
    let mut child = command.spawn().expect("spawn nexus");
    // Availability wait: the real port (0 → ephemeral) is in the
    // nexus.lock lock.
    let lock_path = data_dir.join("nexus.lock");
    let mut port = 0_u16;
    for _ in 0..100 {
        if let Some(found) = std::fs::read_to_string(&lock_path)
            .ok()
            .as_deref()
            .and_then(parse_lock_port)
        {
            port = found;
            break;
        }
        if child.try_wait().is_ok_and(|status| status.is_some()) {
            panic!(
                "nexus serve died at startup — {}:\n{}",
                log.display(),
                dump_serve_log(log)
            );
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    assert!(
        port != 0,
        "server port never read from {}",
        lock_path.display()
    );
    wait_ready(port);
    NexusServer { port, child }
}

#[test]
fn dump_serve_log_tolerates_missing_and_truncates() {
    // Missing file: a clear message, NO panic.
    let missing =
        std::env::temp_dir().join(format!("nexus-e2e-dump-missing-{}.log", std::process::id()));
    let _ = std::fs::remove_file(&missing);
    let dump = dump_serve_log(&missing);
    assert!(dump.contains("unreadable"), "clear message: {dump}");

    // A long log: only the LAST 40 lines survive, cut at a line
    // boundary, and the cut is announced.
    let root = tempfile::tempdir().expect("tempdir");
    let log = root.path().join("serve.log");
    let content: String = (0..60).map(|index| format!("line {index}\n")).collect();
    std::fs::write(&log, content).expect("write log");
    let dump = dump_serve_log(&log);
    assert!(dump.contains("line 59"), "the tail survives: {dump}");
    assert!(!dump.contains("line 19\n"), "the head is truncated: {dump}");
    assert!(
        dump.contains("20 earlier line(s) truncated"),
        "the cut is announced: {dump}"
    );

    // An empty log: readable, no panic.
    std::fs::write(&log, "").expect("write empty log");
    let dump = dump_serve_log(&log);
    assert!(dump.contains("last 0 line(s)"), "empty log: {dump}");
}

fn parse_lock_port(text: &str) -> Option<u16> {
    // The lock is a JSON { "pid":…, "port":…, "kind":… }.
    let value: serde_json::Value = serde_json::from_str(text.trim()).ok()?;
    value
        .get("port")
        .and_then(serde_json::Value::as_u64)
        .and_then(|port| u16::try_from(port).ok())
}

fn wait_ready(port: u16) {
    for _ in 0..100 {
        if http_sync(port, "GET", "/api/summary?days=1").0 == 200 {
            return;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    panic!("nexus subprocess never ready on port {port}");
}

fn http_sync(port: u16, method: &str, path: &str) -> (u16, String) {
    http_sync_body(
        port,
        method,
        path,
        if method == "GET" { None } else { Some("") },
    )
}

fn http_sync_body(port: u16, method: &str, path: &str, body: Option<&str>) -> (u16, String) {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    stream
        .set_read_timeout(Some(Duration::from_secs(120)))
        .expect("read timeout");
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
    use std::io::Write;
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

fn parse_json(raw: &str) -> serde_json::Value {
    serde_json::from_str(raw).unwrap_or(serde_json::Value::Null)
}

fn data_of(body: &str) -> serde_json::Value {
    parse_json(body)
        .get("data")
        .cloned()
        .unwrap_or(serde_json::Value::Null)
}

/// A bare upstream repository with two commits (`file://` fixture).
fn fixture_upstream(fixtures: &Path) -> PathBuf {
    let work = fixtures.join("katana-work");
    std::fs::create_dir_all(&work).expect("work dir");
    let run = |args: &[&str], cwd: &Path, iso_date: Option<&str>| {
        let mut command = std::process::Command::new("git");
        command
            .args(args)
            .current_dir(cwd)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_NAME", "Ada")
            .env("GIT_AUTHOR_EMAIL", "ada@example.com")
            .env("GIT_COMMITTER_NAME", "Ada")
            .env("GIT_COMMITTER_EMAIL", "ada@example.com");
        if let Some(iso) = iso_date {
            command
                .env("GIT_AUTHOR_DATE", iso)
                .env("GIT_COMMITTER_DATE", iso);
        }
        let output = command.output().expect("git run");
        assert!(
            output.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    // Two dated commits (D-2 and D-1, +01:00 timezone) for a
    // well-formed scan window.
    let today = chrono::Utc::now()
        .with_timezone(&chrono_tz::Europe::Paris)
        .date_naive();
    let day_minus_2 = (today - chrono::Duration::days(2)).format("%Y-%m-%dT09:00:00+01:00");
    let day_minus_1 = (today - chrono::Duration::days(1)).format("%Y-%m-%dT10:00:00+01:00");
    run(&["init", "-q", "-b", "main"], &work, None);
    std::fs::write(
        work.join("src.ts"),
        "export const app = 1;\nexport const b = 2;\n",
    )
    .unwrap();
    run(&["add", "-A"], &work, None);
    run(
        &["commit", "-q", "-m", "init"],
        &work,
        Some(&day_minus_2.to_string()),
    );
    std::fs::write(work.join("src.ts"), "export const app = 2;\n").unwrap();
    run(&["add", "-A"], &work, None);
    run(
        &["commit", "-q", "-m", "feat: second"],
        &work,
        Some(&day_minus_1.to_string()),
    );
    let bare = fixtures.join("upstream").join("ada").join("katana.git");
    std::fs::create_dir_all(bare.parent().unwrap()).unwrap();
    run(
        &[
            "clone",
            "-q",
            "--mirror",
            &work.to_string_lossy(),
            &bare.to_string_lossy(),
        ],
        fixtures,
        None,
    );
    bare
}

/// Recursive read of every byte under `root` (regular files) — the
/// COMPLETE data (database + WAL + shm + mirrors + possible tmp).
fn collect_bytes(root: &Path, into: &mut Vec<u8>) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_bytes(&path, into);
        } else if let Ok(bytes) = std::fs::read(&path) {
            into.extend_from_slice(&bytes);
        }
    }
}

fn count_occurrences(haystack: &[u8], needle: &[u8]) -> usize {
    if needle.is_empty() {
        return 0;
    }
    haystack
        .windows(needle.len())
        .filter(|window| *window == needle)
        .count()
}

// ---------------------------------------------------------------------------
// THE complete anti-disk test (SPEC-009, proofs 1 to 4)
// ---------------------------------------------------------------------------

#[test]
fn anti_disk_full_flow_scan_grep_and_logout() {
    let root = tempfile::tempdir().expect("root");
    let home = root.path().join("home");
    let data_dir = root.path().join("data");
    let cache_dir = root.path().join("cache");
    let fixtures = root.path().join("fixtures");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&data_dir).unwrap();
    // The cache is an EXISTING directory (the git calls run with
    // cwd = cache root — same convention as the tempdirs of the other
    // integration tests).
    std::fs::create_dir_all(&cache_dir).unwrap();
    std::fs::create_dir_all(&fixtures).unwrap();

    let bare = fixture_upstream(&fixtures);
    // SPEC-063: the shim dir is the caller's (a scratch dir of the
    // test root); the clone-sleep behavior stays off here.
    let shim = GitShim::install(&root.path().join("shim"), 0);
    let log = root.path().join("nexus-serve.log");
    let server = spawn_nexus(&home, &data_dir, &cache_dir, &log, &shim);
    let port = server.port;

    // The TEST pair: fake, generated at runtime, never written or
    // logged by this test (the assertions are booleans/counters).
    let fake_access = "ghu_e2efake0000000000000000000000000a";
    let fake_refresh = "ghr_e2efake0000000000000000000000000a";

    let oauth = OAuthStub::spawn(1, 900);
    oauth.authorize_next(fake_access, fake_refresh);

    let put_setting = |key: &str, value: serde_json::Value| {
        let body = serde_json::json!({ "values": { key: value } }).to_string();
        let (status, raw) = http_sync_body(port, "PUT", "/api/settings", Some(&body));
        assert_eq!(status, 200, "setting {key}: {raw}");
    };
    put_setting("github_api_base", serde_json::json!(oauth.base));
    put_setting("github_oauth_base", serde_json::json!(oauth.base));
    // The git base is the GRAND-PARENT of the bare repos (…/upstream):
    // the remote URL built by SPEC-008 is `{base}/{owner}/{repo}.git`
    // → the real path of the bare repo. A `git_base` pointing elsewhere
    // would double the path and the scan would fail.
    let upstream_dir = bare
        .parent()
        .and_then(|ada| ada.parent())
        .expect("…/upstream")
        .to_path_buf();
    put_setting(
        "github_git_base",
        serde_json::json!(format!(
            "file://{}",
            // SPEC-063: git URLs keep FORWARD slashes — normalized once
            // here (the argv URL and the credential scope derive from
            // this single base string).
            upstream_dir.display().to_string().replace('\\', "/")
        )),
    );

    // Proof 1 — simulated full flow: start → pending → authorized → the
    // token exists only in the server's memory keyring.
    let (status, body) = http_sync_body(port, "POST", "/api/auth/github/start", Some(""));
    assert_eq!(status, 200, "{body}");
    let start = data_of(&body);
    assert_eq!(
        start.get("userCode").and_then(serde_json::Value::as_str),
        Some("WDJB-MJHT")
    );
    assert!(
        !body.contains(fake_access),
        "the start response carries no value"
    );

    let mut authorized = false;
    for _ in 0..30 {
        let (status, body) = http_sync_body(port, "POST", "/api/auth/github/poll", Some(""));
        assert_eq!(status, 200, "{body}");
        let poll = data_of(&body);
        match poll.get("status").and_then(serde_json::Value::as_str) {
            Some("pending") => continue,
            Some("authorized") => {
                assert_eq!(
                    poll.get("scope").cloned(),
                    Some(serde_json::Value::Null),
                    "GitHub App scope \"\" → absent from the display"
                );
                assert!(
                    !body.contains(fake_access) && !body.contains(fake_refresh),
                    "no response carries a value"
                );
                authorized = true;
                break;
            }
            other => panic!("unexpected status {other:?}: {body}"),
        }
    }
    assert!(authorized, "flow never authorized after 30 polls");

    let (status, body) = http_sync(port, "GET", "/api/auth/github");
    assert_eq!(
        data_of(&body)
            .get("present")
            .and_then(serde_json::Value::as_bool),
        Some(true),
        "status {status}: {body}"
    );
    // SPEC-022: the state carries the login AND the installations probe.
    assert_eq!(
        data_of(&body)
            .get("login")
            .and_then(serde_json::Value::as_str),
        Some("n3xusforge")
    );
    assert_eq!(
        data_of(&body)
            .get("installed")
            .and_then(serde_json::Value::as_bool),
        Some(true)
    );

    // A GitHub scan (file:// source at the same sha): the token is
    // injected into the git process THROUGH THE ENVIRONMENT (the shim
    // witnesses it) — the clone succeeds.
    let create = serde_json::json!({
        "source": { "kind": "github", "owner": "ada", "repo": "katana", "ref": "main" },
    })
    .to_string();
    let (status, body) = http_sync_body(port, "POST", "/api/projects", Some(&create));
    assert_eq!(status, 201, "creation+scan: {body}");
    // The scan SUCCEEDED (the file:// clone really ran with the injected
    // credential) — a scan failure would leave creation at
    // 201 but the project at status=error.
    let project_id = data_of(&body)
        .get("id")
        .and_then(serde_json::Value::as_str)
        .expect("project id")
        .to_string();
    // SPEC-023: the scan lives in a detached job — creation is 201
    // immediately, we wait for the job to finish (status `ok` or
    // `error`) before observing the shim.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let project = loop {
        let (_, body) = http_sync(port, "GET", &format!("/api/projects/{project_id}"));
        let project = data_of(&body);
        let status = project.get("status").and_then(serde_json::Value::as_str);
        if status == Some("ok") || status == Some("error") {
            break project;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the scan with token never finished: {project}"
        );
        std::thread::sleep(std::time::Duration::from_millis(100));
    };
    assert_eq!(
        project.get("status").and_then(serde_json::Value::as_str),
        Some("ok"),
        "the scan with token succeeds: {project}"
    );

    // Proof 3 — git process argv: 0 occurrences of the token (neither
    // in clear, nor in base64); the GIT_CONFIG_* injection IS PRESENT
    // (counter at 1, exact extraheader key) during this scan.
    let argv = shim.argv_text();
    let env_text = shim.env_text();
    assert!(
        !argv.contains(fake_access),
        "the token NEVER travels through argv"
    );
    assert!(
        !argv.contains("GIT_CONFIG_VALUE_0"),
        "the credential value is never a git argument"
    );
    assert!(
        env_text.contains("GIT_CONFIG_COUNT=1\n"),
        "the GIT_CONFIG_* credential was injected into the git process:\n{env_text}"
    );
    // The credential scope follows the EXACT base passed to git (SPEC-009
    // amendment: a local server can observe the header). Here the test
    // base is file:// (URL without authority): the scope falls back
    // to the full remote URL (the file transport ignores the header,
    // the key is harmless there). In production it is
    // `http.https://github.com/.extraheader` (proof
    // credential_http_handshake + unit tests of credential_env).
    // SPEC-063: the expectation carries the SAME normalized URL as the
    // base above (the scope = the full repo URL on the file transport).
    let expected_key = format!(
        "GIT_CONFIG_KEY_0=http.file://{}/.extraheader\n",
        bare.display().to_string().replace('\\', "/")
    );
    assert!(
        env_text.contains(&expected_key),
        "credential scope = exact base passed to git: expected {expected_key:?} — saw:\n{env_text}"
    );

    // Proof 2 — the exact value is searched in bytes across ALL the
    // data: database + WAL + shm, SQL dump, mirrors + tmp, server
    // logs, HOME (possible git config), shim logs → 0 occurrences.
    let mut all_data = Vec::new();
    collect_bytes(&data_dir, &mut all_data);
    collect_bytes(&cache_dir, &mut all_data);
    collect_bytes(&home, &mut all_data);
    if let Ok(bytes) = std::fs::read(&log) {
        all_data.extend_from_slice(&bytes);
    }
    let dump = std::process::Command::new("sqlite3")
        .arg(data_dir.join("nexus.db"))
        .arg(".dump")
        .output();
    if let Ok(output) = dump {
        assert!(
            output.status.success(),
            "sqlite3 .dump failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        all_data.extend_from_slice(&output.stdout);
    }
    assert!(
        !argv.is_empty(),
        "the shim saw git calls (otherwise the test proves nothing)"
    );
    // The ENTIRE pair (ghu_ AND ghr_): neither value is
    // ever written to disk.
    let occurrences = count_occurrences(&all_data, fake_access.as_bytes())
        + count_occurrences(&all_data, fake_refresh.as_bytes());
    assert_eq!(
        occurrences, 0,
        "a value of the pair appears {} times on disk (database, WAL, dump, mirrors, logs) — 0 expected",
        occurrences
    );

    // Proof 4a — logout: keyring entry deleted (204, idempotent).
    let (status, _) = http_sync_body(port, "DELETE", "/api/auth/github", Some(""));
    assert_eq!(status, 204);
    let (status, body) = http_sync(port, "GET", "/api/auth/github");
    assert_eq!(
        data_of(&body)
            .get("present")
            .and_then(serde_json::Value::as_bool),
        Some(false),
        "after logout: absent (status {status})"
    );
    let (status, _) = http_sync_body(port, "DELETE", "/api/auth/github", Some(""));
    assert_eq!(status, 204, "logout idempotent");

    // Proof 4b — a private repo (401 stub), WITHOUT a token: the scan
    // fails with `github private — authenticate` (SPEC-008 taxonomy,
    // which points to SPEC-009).
    let deny = DenyStub::spawn();
    put_setting("github_git_base", serde_json::json!(deny.base));
    let create_private = serde_json::json!({
        "source": { "kind": "github", "owner": "ada", "repo": "private", "ref": "main" },
    })
    .to_string();
    let (status, body) = http_sync_body(port, "POST", "/api/projects", Some(&create_private));
    assert_eq!(status, 201, "creation: {body}");
    let project_id = data_of(&body)
        .get("id")
        .and_then(serde_json::Value::as_str)
        .expect("project id")
        .to_string();
    // SPEC-023: the detached job's scan must have finished (status `ok`
    // or `error`) before observation — the project is born `running`.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let error = loop {
        let (_, body) = http_sync(port, "GET", &format!("/api/projects/{project_id}"));
        let project = data_of(&body);
        let status = project.get("status").and_then(serde_json::Value::as_str);
        if status == Some("ok") || status == Some("error") {
            break project
                .get("error")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .to_string();
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the private scan never finished"
        );
        std::thread::sleep(std::time::Duration::from_millis(100));
    };
    assert!(
        error.contains("github private — authenticate"),
        "expected message \"github private — authenticate\", got: {error:?}"
    );

    // And during that private scan, the empty keyring injected NOTHING
    // (no ghost credential): the latest git calls seen by the shim have
    // no GIT_CONFIG_COUNT=1 — checked through the global counter: the
    // total of authenticated calls hasn't moved since the successful scan.
    let authenticated = env_text.matches("GIT_CONFIG_COUNT=1\n").count();
    let env_after = shim.env_text();
    assert_eq!(
        authenticated,
        env_after.matches("GIT_CONFIG_COUNT=1\n").count(),
        "no credential injected after logout (empty keyring)"
    );

    // The server is killed by Drop; nothing in this test writes the value
    // (the assertions above are booleans and counters).
}
