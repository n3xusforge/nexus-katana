//! SPEC-068 — the REAL keyring path, end to end with the `nexus` BINARY,
//! headless, on a machine that HAS the OS keyring (the CI macOS runner).
//!
//! Why this file exists: the workspace keyring pin compiles NO Apple
//! backend (`sync-secret-service` + `crypto-rust` are the Linux Secret
//! Service features only), so on macOS every keyring/auth test runs on
//! the crate's MOCK credential store — green by construction, the real
//! path never executed anywhere (the documented SPEC-011 deferral; the
//! suspected root cause of the 2026-12-23 macOS user bug: `set`
//! "succeeds" on the entry-local mock, the next read says `NoEntry` —
//! "Connect GitHub → nothing after Safari"). This harness is the ONE
//! test that goes through the REAL Security framework:
//!
//! 1. the full device flow (local HTTP stub in place of GitHub) through
//!    the real binary WITHOUT `NEXUS_KEYRING=memory` → `authorized` →
//!    the token bundle written to the OS keyring;
//! 2. a fresh read-back `GET /api/auth/github` → `present: true` — the
//!    exact step that silently fails on the mock;
//! 3. a byte-level leak sweep of EVERYTHING the real process wrote out
//!    (stdout/stderr capture, plus the data-dir log file if this binary
//!    writes one): the stub token values, any `ghu_`/`ghr_` shape, and
//!    any un-redacted `Basic <base64>` credential — 0 occurrences. The
//!    [`nexus_api::logging::secrets::SecretFilter`] redaction is thus
//!    verified AT THE BINARY level, not through the library.
//!
//! `#[ignore]`d (SPEC-068 contract 5 — zero impact on the existing
//! jobs): the harness only means something on a macOS runner with a real
//! keychain; the ci.yml `macos-auth-flow` job is the only launcher
//! (`-- --ignored`). Linux/Windows sweeps never run it. No real secret
//! anywhere: the stub emits fake values generated at runtime, nothing
//! leaves the runner.
//!
//! The spawn/stub/HTTP helpers are copies of the `github_auth_e2e.rs`
//! conventions (SPEC-063) MINUS `NEXUS_KEYRING=memory` (the whole
//! point). The git shim rides along per the same convention (the
//! shared `support/` module must stay fully used in every test binary —
//! clippy `-D warnings` is per-crate): it is harmless here, the auth
//! flow spawns no git child.

use std::io::Read;
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::time::Duration;

// ---------------------------------------------------------------------------
// The OAuth stub (copy of the github_auth_e2e.rs conventions)
// ---------------------------------------------------------------------------

struct OAuthStub {
    base: String,
    script: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
}

impl OAuthStub {
    fn spawn(interval: u64, expires_in: u64) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("stub bind");
        let base = format!("http://{}", listener.local_addr().expect("stub addr"));
        let script = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let script_thread = std::sync::Arc::clone(&script);
        let start = format!(
            r#"{{"device_code":"dc_s068000000000000000000000000000a","user_code":"WDJB-MJHT","verification_uri":"https://github.com/login/device","expires_in":{expires_in},"interval":{interval}}}"#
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

// ---------------------------------------------------------------------------
// HTTP plumbing (copies of the github_auth_e2e.rs conventions)
// ---------------------------------------------------------------------------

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

fn wait_ready(port: u16) {
    for _ in 0..100 {
        if http_sync_body(port, "GET", "/api/summary?days=1", None).0 == 200 {
            return;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    panic!("nexus subprocess never ready on port {port}");
}

fn parse_lock_port(text: &str) -> Option<u16> {
    // The lock is a JSON { "pid":…, "port":…, "kind":… }.
    let value: serde_json::Value = serde_json::from_str(text.trim()).ok()?;
    value
        .get("port")
        .and_then(serde_json::Value::as_u64)
        .and_then(|port| u16::try_from(port).ok())
}

fn data_of(body: &str) -> serde_json::Value {
    serde_json::from_str(body)
        .unwrap_or(serde_json::Value::Null)
        .get("data")
        .cloned()
        .unwrap_or(serde_json::Value::Null)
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

/// Any `Basic <run of ≥ 20 base64-ish chars>` that survived in the
/// output — the redacting writer replaces such a run with
/// `[redacted-basic]`, so a surviving run IS a leak. `Basic realm="…"`
/// (a WWW-Authenticate echo) breaks the run on the quote and stays far
/// below the bound.
fn has_unredacted_basic_credential(bytes: &[u8]) -> bool {
    let needle = b"Basic ";
    let mut index = 0;
    while let Some(position) = find(&bytes[index..], needle) {
        let start = index + position + needle.len();
        let run = bytes[start..]
            .iter()
            .take_while(|byte| {
                byte.is_ascii_alphanumeric() || matches!(*byte, b'+' | b'/' | b'=' | b'-' | b'_')
            })
            .count();
        if run >= 20 {
            return true;
        }
        index = start;
    }
    false
}

// ---------------------------------------------------------------------------
// The binary + the server (e2e conventions, NO shim, NO NEXUS_KEYRING)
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

/// The REAL binary, headless, output captured to ONE file (stdout + the
/// rare stderr — the sweep reads it whole). Temporary HOME (e2e
/// convention); NO `NEXUS_KEYRING`: the store is whatever the PLATFORM
/// gives — on the macOS runner, the REAL Security framework (SPEC-068).
/// The git shim is armed like every api harness (SPEC-063) — harmless:
/// the auth flow spawns no git child, the shim just envs the child git
/// that never comes.
fn spawn_nexus_real_keyring(
    home: &Path,
    data_dir: &Path,
    cache_dir: &Path,
    output: &Path,
    shim: &GitShim,
) -> NexusServer {
    let bin = nexus_bin();
    let stdout_file = std::fs::File::create(output).expect("capture file");
    let stderr_file = std::fs::OpenOptions::new()
        .append(true)
        .open(output)
        .expect("capture file (append)");
    let mut command = std::process::Command::new(&bin);
    command
        .arg("serve")
        .arg("--port")
        .arg("0")
        .arg("--data-dir")
        .arg(data_dir)
        .arg("--cache-dir")
        .arg(cache_dir)
        .stdout(std::process::Stdio::from(stdout_file))
        .stderr(std::process::Stdio::from(stderr_file));
    command.env("HOME", home);
    // SPEC-063 convention: the shim dir FIRST on the child's PATH.
    shim.apply_to(&mut command, true);
    let mut child = command.spawn().expect("spawn nexus");
    // Availability wait: the real port (0 → ephemeral) is in the
    // nexus.lock lock (e2e convention).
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
                "nexus serve died at startup — captured output:\n{}",
                dump_serve_log(output)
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

// ---------------------------------------------------------------------------
// THE test (SPEC-068)
// ---------------------------------------------------------------------------

#[test]
#[ignore = "SPEC-068: launched ONLY by the ci.yml macos-auth-flow job — a real macOS runner with the real keychain; the default sweeps must never run it"]
fn full_auth_flow_writes_and_reads_back_the_real_keyring_without_leaking() {
    let root = tempfile::tempdir().expect("root");
    let home = root.path().join("home");
    let data_dir = root.path().join("data");
    let cache_dir = root.path().join("cache");
    std::fs::create_dir_all(&home).expect("home dir");
    std::fs::create_dir_all(&data_dir).expect("data dir");
    std::fs::create_dir_all(&cache_dir).expect("cache dir");

    // The TEST pair: fake values, generated at runtime, same shape as the
    // github_auth_e2e.rs ones (long enough for every redaction pattern).
    let fake_access = "ghu_s068fake0000000000000000000000000a";
    let fake_refresh = "ghr_s068fake0000000000000000000000000a";

    let output = root.path().join("server-output.log");
    let oauth = OAuthStub::spawn(1, 900);
    oauth.authorize_next(fake_access, fake_refresh);

    // SPEC-063: the shim dir is the caller's (a scratch dir of the test
    // root); the clone-sleep behavior stays off (no git child here).
    let shim = GitShim::install(&root.path().join("shim"), 0);

    let server = spawn_nexus_real_keyring(&home, &data_dir, &cache_dir, &output, &shim);
    let port = server.port;

    let put_setting = |key: &str, value: serde_json::Value| {
        let body = serde_json::json!({ "values": { key: value } }).to_string();
        let (status, raw) = http_sync_body(port, "PUT", "/api/settings", Some(&body));
        assert_eq!(status, 200, "setting {key}: {raw}");
    };
    put_setting("github_api_base", serde_json::json!(oauth.base));
    put_setting("github_oauth_base", serde_json::json!(oauth.base));

    // Step [1]: start — the user code arrives (the device flow is live).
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

    // Steps [2]/[3]: the polls — each one sleeps the announced interval
    // UNDER the server's lock (~1 s here). The stub is armed: the first
    // poll that reaches it comes back `authorized`, and the server writes
    // the bundle to the REAL OS keyring.
    let mut authorized = false;
    for _ in 0..40 {
        let (status, body) = http_sync_body(port, "POST", "/api/auth/github/poll", Some(""));
        assert_eq!(status, 200, "{body}");
        match data_of(&body)
            .get("status")
            .and_then(serde_json::Value::as_str)
        {
            Some("pending") => continue,
            Some("authorized") => {
                assert!(
                    !body.contains(fake_access) && !body.contains(fake_refresh),
                    "no response carries a value"
                );
                authorized = true;
                break;
            }
            Some(other) => panic!("unexpected poll status {other:?}: {body}"),
            None => panic!("poll response without a status: {body}"),
        }
    }
    assert!(
        authorized,
        "the flow never reached `authorized` within 40 polls"
    );

    // THE proof (contract 2): a fresh read-back through a NEW keyring
    // `Entry` — on the mock this reads `NoEntry` (the silent user bug);
    // on the REAL store the bundle written above is found again.
    let (status, body) = http_sync_body(port, "GET", "/api/auth/github", None);
    assert_eq!(status, 200, "{body}");
    let status_dto = data_of(&body);
    assert_eq!(
        status_dto
            .get("present")
            .and_then(serde_json::Value::as_bool),
        Some(true),
        "read-back after write failed — the mock/NoEntry symptom: {body}"
    );
    assert_eq!(
        status_dto.get("login").and_then(serde_json::Value::as_str),
        Some("n3xusforge"),
        "the read-back carries the bundle login: {body}"
    );
    assert!(
        !body.contains(fake_access) && !body.contains(fake_refresh),
        "the status response carries no value"
    );

    // Contract 3: the leak sweep — the server is stopped FIRST so its
    // whole output is on disk (Drop = kill + wait), then every byte it
    // wrote out is scanned. The data-dir log file is scanned too, should
    // this binary ever write one (headless CLI stays stdout-only; the
    // desktop adds `<data_dir>/logs/nexus.log` — same filtered writer).
    drop(server);
    let mut written = std::fs::read(&output).expect("the captured output");
    let data_log = data_dir.join("logs").join("nexus.log");
    if let Ok(bytes) = std::fs::read(&data_log) {
        written.extend_from_slice(&bytes);
    }
    for (needle, label) in [
        (fake_access.as_bytes(), "the access token value"),
        (fake_refresh.as_bytes(), "the refresh token value"),
        (b"ghu_" as &[u8], "an un-redacted `ghu_` shape"),
        (b"ghr_" as &[u8], "an un-redacted `ghr_` shape"),
    ] {
        assert_eq!(
            count_occurrences(&written, needle),
            0,
            "the binary output leaked {label}"
        );
    }
    assert!(
        !has_unredacted_basic_credential(&written),
        "the binary output leaked an un-redacted `Basic` credential"
    );
}
