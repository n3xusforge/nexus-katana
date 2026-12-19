//! GitHub auth HTTP contract (SPEC-009) — in-process server (injected
//! MEMORY token store, [`nexus_api::server::AppState::with_token_store`])
//! + local mocked HTTP server in place of GitHub (ephemeral port `:0`).
//!
//! Covered here: full flow (`authorization_pending` then token →
//! memory keyring filled, state "connected (scope repo)" without the
//! value), `slow_down` checked on the TIMESTAMPS of the stub's
//! requests, expiration ("expired" message, no partial entry),
//! `access_denied`, idempotent logout, poll without start (400),
//! explicit keyring failure (503). NO response carries the token value.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use nexus_core::TokenStore;
use nexus_core::auth::{MemoryTokenStore, TokenBundle};
use nexus_store::Store;

use nexus_api::server::{AppState, UiSource, create_router};

/// The test pair (GitHub App shape: `ghu_`/`ghr_`).
const FAKE_ACCESS: &str = "ghu_apitest0000000000000000000000000a";
const FAKE_REFRESH: &str = "ghr_apitest000000000000000000000000a";
const FAKE_LOGIN: &str = "n3xusforge";

/// The test JSON bundle (v1, expiring in 8 h).
fn test_bundle() -> String {
    TokenBundle {
        v: 1,
        access: FAKE_ACCESS.to_string(),
        refresh: FAKE_REFRESH.to_string(),
        expires_at: (chrono::Utc::now() + chrono::Duration::hours(8))
            .to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        login: FAKE_LOGIN.to_string(),
    }
    .serialize()
}

/// The device flow success response (GitHub App: the ENTIRE pair —
/// `expires_in`, `refresh_token`, `refresh_token_expires_in`, `scope:
/// ""`).
fn grant_response(access: &str, refresh: &str) -> String {
    format!(
        r#"{{"access_token":"{access}","expires_in":28800,"refresh_token":"{refresh}","refresh_token_expires_in":15897600,"scope":"","token_type":"bearer"}}"#
    )
}

// ---------------------------------------------------------------------------
// The local OAuth stub (routes /login/device/code and /login/oauth/access_token)
// — an OS THREAD (the server's client is the BLOCKING ureq of nexus-core:
// on the tests' single-thread tokio runtime, a tokio stub would deadlock itself).
// ---------------------------------------------------------------------------

struct StubConfig {
    /// Start response (raw JSON).
    start_response: String,
    /// Queue of poll responses (pop front; empty = authorization_pending).
    script: Vec<String>,
    /// Timestamp of each poll request.
    poll_times: Vec<Instant>,
}

struct OAuthStub {
    base: String,
    shared: Arc<Mutex<StubConfig>>,
    /// The listener is dropped at the end (Drop of the thread handle).
    _keep: Arc<()>,
}

impl OAuthStub {
    fn spawn() -> Self {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("stub bind");
        let base = format!("http://{}", listener.local_addr().expect("stub addr"));
        let shared = Arc::new(Mutex::new(StubConfig {
            start_response: r#"{"device_code":"dc_stub0000000000000000000000000a","user_code":"WDJB-MJHT","verification_uri":"https://github.com/login/device","expires_in":900,"interval":5}"#.to_string(),
            script: Vec::new(),
            poll_times: Vec::new(),
        }));
        let shared_thread = Arc::clone(&shared);
        let keep = Arc::new(());
        let keep_thread = Arc::clone(&keep);
        std::thread::spawn(move || {
            let _keep_alive = keep_thread;
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else {
                    continue;
                };
                // The std lock is taken WITHOUT a long wait: one request
                // = one response, the connection is closed after.
                let response = {
                    let mut config = shared_thread.lock().expect("stub config");
                    match read_request(&mut stream) {
                        Some((path, _body)) => {
                            if path == "/login/device/code" {
                                config.start_response.clone()
                            } else if path == "/user" {
                                // Mocked GitHub REST (github_api_base):
                                // the bundle login (SPEC-022).
                                format!(r#"{{"login":"{FAKE_LOGIN}","id":1}}"#)
                            } else if path.starts_with("/user/installations") {
                                // The App is installed (the tests'
                                // "connected" state; the dedicated
                                // screens are covered in http_contract.rs).
                                r#"{"total_count":1,"installations":[{"id":42,"account":{"login":"n3xusforge"}}]}"#.to_string()
                            } else {
                                config.poll_times.push(Instant::now());
                                if config.script.is_empty() {
                                    r#"{"error":"authorization_pending"}"#.to_string()
                                } else {
                                    config.script.remove(0)
                                }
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
        OAuthStub {
            base,
            shared,
            _keep: keep,
        }
    }

    fn set_start(&self, response: &str) {
        self.shared.lock().expect("stub config").start_response = response.to_string();
    }

    fn script(&self, responses: &[&str]) {
        self.shared.lock().expect("stub config").script = responses
            .iter()
            .map(|response| (*response).to_string())
            .collect();
    }

    fn poll_times(&self) -> Vec<Instant> {
        self.shared.lock().expect("stub config").poll_times.clone()
    }
}

/// Reads ONE HTTP/1.1 request (request line + headers + body per
/// Content-Length).
fn read_request(stream: &mut std::net::TcpStream) -> Option<(String, String)> {
    use std::io::Read;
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
    let body = String::from_utf8_lossy(&buffer[header_end..]).to_string();
    Some((path, body))
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

// ---------------------------------------------------------------------------
// The in-process server, MEMORY token store
// ---------------------------------------------------------------------------

struct TestEnv {
    port: u16,
    tokens: Arc<MemoryTokenStore>,
    _dir: tempfile::TempDir,
}

/// The in-process server with the injected MEMORY store; the returned
/// handle allows inspecting the memory keyring directly (never through
/// the API, which only exposes the boolean). The TempDir lives in TestEnv.
async fn spawn_server_with_handle() -> (TestEnv, ()) {
    let dir = tempfile::tempdir().expect("tempdir");
    let db_path = dir.path().join("nexus.db");
    let store = Store::open(&db_path).await.expect("store");
    let memory = Arc::new(MemoryTokenStore::new());
    let state = AppState::with_token_store(
        store,
        UiSource::Absent,
        dir.path().join("cache"),
        memory.clone(),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let port = listener.local_addr().expect("addr").port();
    tokio::spawn(async move {
        let _ = axum::serve(listener, create_router(state)).await;
    });
    (
        TestEnv {
            port,
            tokens: memory,
            _dir: dir,
        },
        (),
    )
}

async fn get(port: u16, path: &str) -> (u16, String) {
    http_request(port, "GET", path, None).await
}

async fn post(port: u16, path: &str) -> (u16, String) {
    http_request(port, "POST", path, Some("")).await
}

async fn delete(port: u16, path: &str) -> (u16, String) {
    http_request(port, "DELETE", path, Some("")).await
}

async fn http_request(port: u16, method: &str, path: &str, body: Option<&str>) -> (u16, String) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .expect("connect");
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
    stream.write_all(request.as_bytes()).await.expect("write");
    let mut buffer = Vec::new();
    let _ = stream.read_to_end(&mut buffer).await;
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

// ---------------------------------------------------------------------------
// Full flow: pending → authorized, memory keyring filled, UI state
// "connected (scope repo)" without the value
// ---------------------------------------------------------------------------

#[tokio::test]
async fn full_flow_authorizes_and_stores_token_without_exposing_it() {
    let (env, ()) = spawn_server_with_handle().await;
    let stub = OAuthStub::spawn();
    env_write_setting(&env, "github_oauth_base", serde_json::json!(stub.base)).await;
    // SPEC-022: at authorization, the `GET /user` (bundle login) goes
    // to the API base — here the SAME stub.
    env_write_setting(&env, "github_api_base", serde_json::json!(stub.base)).await;
    stub.set_start(
        r#"{"device_code":"dc_full0000000000000000000000000a","user_code":"WDJB-MJHT","verification_uri":"https://github.com/login/device","expires_in":900,"interval":1}"#,
    );
    stub.script(&[
        r#"{"error":"authorization_pending"}"#,
        &grant_response(FAKE_ACCESS, FAKE_REFRESH),
    ]);

    // Step 1: start — the display carries the link + the code, NEVER
    // the token nor the device_code.
    let (status, body) = post(env.port, "/api/auth/github/start").await;
    assert_eq!(status, 200, "{body}");
    let start = data_of(&body);
    assert_eq!(
        start.get("userCode").and_then(serde_json::Value::as_str),
        Some("WDJB-MJHT")
    );
    assert_eq!(
        start
            .get("verificationUri")
            .and_then(serde_json::Value::as_str),
        Some("https://github.com/login/device")
    );
    assert_eq!(
        start
            .get("intervalSeconds")
            .and_then(serde_json::Value::as_u64),
        Some(1)
    );
    assert!(!body.contains(FAKE_ACCESS), "the start exposes no token");
    assert!(
        !body.contains("device_code"),
        "the device_code never leaves the server"
    );

    // Initial state: absent, login null, installed null.
    let (status, body) = get(env.port, "/api/auth/github").await;
    assert_eq!(status, 200);
    let status_dto = data_of(&body);
    assert_eq!(
        status_dto
            .get("present")
            .and_then(serde_json::Value::as_bool),
        Some(false)
    );
    assert_eq!(
        status_dto.get("login").cloned(),
        Some(serde_json::Value::Null),
        "without bundle: login null"
    );
    assert_eq!(
        status_dto.get("installed").cloned(),
        Some(serde_json::Value::Null),
        "without bundle: the installations probe NEVER fires"
    );

    // Step 2: first poll → pending (the server waits the interval
    // itself).
    let (status, body) = post(env.port, "/api/auth/github/poll").await;
    assert_eq!(status, 200, "{body}");
    let poll = data_of(&body);
    assert_eq!(
        poll.get("status").and_then(serde_json::Value::as_str),
        Some("pending")
    );
    assert!(!body.contains(FAKE_ACCESS), "no poll exposes the token");

    // Step 3: second poll → authorized, full bundle (login read via
    // GET /user), without the value.
    let (status, body) = post(env.port, "/api/auth/github/poll").await;
    assert_eq!(status, 200, "{body}");
    let poll = data_of(&body);
    assert_eq!(
        poll.get("status").and_then(serde_json::Value::as_str),
        Some("authorized")
    );
    assert_eq!(
        poll.get("scope").cloned(),
        Some(serde_json::Value::Null),
        "GitHub App scope \"\" → absent from the display"
    );
    assert!(
        !body.contains(FAKE_ACCESS),
        "the authorized response NEVER carries the token"
    );

    // The memory keyring carries the BUNDLE (versioned JSON, login included).
    let stored = env.tokens.get().expect("memory store").expect("bundle");
    let bundle = TokenBundle::parse(&stored).expect("valid bundle");
    assert_eq!(bundle.access, FAKE_ACCESS);
    assert_eq!(bundle.refresh, FAKE_REFRESH);
    assert_eq!(bundle.login, FAKE_LOGIN);
    assert!(bundle.expires_epoch().is_some(), "expiresAt readable");

    // The exposed state: present + login + installed (installations probe).
    let (status, body) = get(env.port, "/api/auth/github").await;
    assert_eq!(status, 200);
    let status_dto = data_of(&body);
    assert_eq!(
        status_dto
            .get("present")
            .and_then(serde_json::Value::as_bool),
        Some(true)
    );
    assert_eq!(
        status_dto.get("login").and_then(serde_json::Value::as_str),
        Some(FAKE_LOGIN)
    );
    assert_eq!(
        status_dto
            .get("installed")
            .and_then(serde_json::Value::as_bool),
        Some(true),
        "the stub announces an installation: {body}"
    );
    assert!(!body.contains(FAKE_ACCESS));
    // The session is purged: one more poll → 400 (no flow).
    let (status, _body) = post(env.port, "/api/auth/github/poll").await;
    assert_eq!(status, 400, "session purged after authorized");
}

async fn env_write_setting(env: &TestEnv, key: &str, value: serde_json::Value) {
    // Body of `PUT /api/settings`: `{ "values": { key: value } }`.
    let body = serde_json::json!({ "values": { key: value } }).to_string();
    let (status, raw) = http_request(env.port, "PUT", "/api/settings", Some(&body)).await;
    assert_eq!(status, 200, "setting {key}: {raw}");
}

// ---------------------------------------------------------------------------
// slow_down: +5 s cumulative, checked on the stub's timestamps
// ---------------------------------------------------------------------------

#[tokio::test]
async fn slow_down_increases_interval_cumulatively_seen_by_the_stub() {
    let (env, ()) = spawn_server_with_handle().await;
    let stub = OAuthStub::spawn();
    env_write_setting(&env, "github_oauth_base", serde_json::json!(stub.base)).await;
    // The authorization's GET /user goes to the API base (the stub).
    env_write_setting(&env, "github_api_base", serde_json::json!(stub.base)).await;
    stub.set_start(
        r#"{"device_code":"dc_slow0000000000000000000000000a","user_code":"WDJB-MJHT","verification_uri":"https://github.com/login/device","expires_in":900,"interval":1}"#,
    );
    stub.script(&[
        r#"{"error":"authorization_pending"}"#,
        r#"{"error":"slow_down","interval":6}"#,
        &grant_response(FAKE_ACCESS, FAKE_REFRESH),
    ]);
    let (_, _) = post(env.port, "/api/auth/github/start").await;

    // Poll 1: interval 1 s; Poll 2: slow_down → 6 s; Poll 3: the
    // request fires only after ≥ 6 s (the server waits the current
    // interval BEFORE its request) — the stub's timestamps witness it.
    for expected in ["pending", "pending"] {
        let (status, body) = post(env.port, "/api/auth/github/poll").await;
        assert_eq!(status, 200, "{body}");
        assert_eq!(
            data_of(&body)
                .get("status")
                .and_then(serde_json::Value::as_str),
            Some(expected)
        );
    }
    // Poll 2 returns the NEW interval (6): the UI displays it.
    // Poll 3: authorized.
    let (status, body) = post(env.port, "/api/auth/github/poll").await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        data_of(&body)
            .get("status")
            .and_then(serde_json::Value::as_str),
        Some("authorized")
    );

    let times = stub.poll_times();
    assert_eq!(times.len(), 3, "exactly three poll requests");
    let gap1 = times[1].duration_since(times[0]);
    let gap2 = times[2].duration_since(times[1]);
    assert!(
        gap1 >= Duration::from_millis(900),
        "gap 1→2 = {gap1:?}: initial 1 s interval respected"
    );
    assert!(
        gap2 >= Duration::from_secs(5),
        "gap 2→3 = {gap2:?}: slow_down interval (6 s) respected — never a burst"
    );
}

// ---------------------------------------------------------------------------
// Expiration: "expired" message, no partial keyring entry
// ---------------------------------------------------------------------------

#[tokio::test]
async fn expired_flow_reports_expired_and_writes_nothing() {
    let (env, ()) = spawn_server_with_handle().await;
    let stub = OAuthStub::spawn();
    env_write_setting(&env, "github_oauth_base", serde_json::json!(stub.base)).await;
    stub.set_start(
        r#"{"device_code":"dc_exp00000000000000000000000000a","user_code":"WDJB-MJHT","verification_uri":"https://github.com/login/device","expires_in":1,"interval":1}"#,
    );
    // The stub NEVER grants the token (empty queue → pending).
    let (_, _) = post(env.port, "/api/auth/github/start").await;
    // Poll: the server waits 1 s, the deadline (start + 1 s) is reached
    // → "expired" without one more request.
    let (status, body) = post(env.port, "/api/auth/github/poll").await;
    assert_eq!(status, 200, "{body}");
    let poll = data_of(&body);
    assert_eq!(
        poll.get("status").and_then(serde_json::Value::as_str),
        Some("expired")
    );
    assert_eq!(
        poll.get("message").and_then(serde_json::Value::as_str),
        Some("expired")
    );

    // NO partial keyring entry; the session is purged.
    assert!(
        !env.tokens.present().expect("memory store"),
        "no partial entry"
    );
    let (status, _body) = post(env.port, "/api/auth/github/poll").await;
    assert_eq!(status, 400, "session purged after expiration");
}

// ---------------------------------------------------------------------------
// access_denied: flow closed, nothing stored
// ---------------------------------------------------------------------------

#[tokio::test]
async fn access_denied_closes_the_flow_with_nothing_stored() {
    let (env, ()) = spawn_server_with_handle().await;
    let stub = OAuthStub::spawn();
    env_write_setting(&env, "github_oauth_base", serde_json::json!(stub.base)).await;
    stub.script(&[r#"{"error":"access_denied"}"#]);
    stub.set_start(
        r#"{"device_code":"dc_deny0000000000000000000000000a","user_code":"WDJB-MJHT","verification_uri":"https://github.com/login/device","expires_in":900,"interval":1}"#,
    );
    let (_, _) = post(env.port, "/api/auth/github/start").await;
    let (status, body) = post(env.port, "/api/auth/github/poll").await;
    assert_eq!(status, 200, "{body}");
    let poll = data_of(&body);
    assert_eq!(
        poll.get("status").and_then(serde_json::Value::as_str),
        Some("denied")
    );
    assert!(
        !env.tokens.present().expect("memory store"),
        "nothing stored after a denial"
    );
    let (status, _body) = post(env.port, "/api/auth/github/poll").await;
    assert_eq!(status, 400, "session purged after access_denied");
}

// ---------------------------------------------------------------------------
// Logout: idempotent 204, entry absent, state absent
// ---------------------------------------------------------------------------

#[tokio::test]
async fn logout_removes_the_entry_and_is_idempotent() {
    let (env, ()) = spawn_server_with_handle().await;
    // The bases are local STUBS: no real call to GitHub — the
    // `installed` probe and (hypothetically) the refresh never leave
    // the local loop.
    let stub = OAuthStub::spawn();
    env_write_setting(&env, "github_oauth_base", serde_json::json!(stub.base)).await;
    env_write_setting(&env, "github_api_base", serde_json::json!(stub.base)).await;
    // A present bundle (directly in the memory store).
    env.tokens.set(&test_bundle()).expect("set");
    let (status, body) = get(env.port, "/api/auth/github").await;
    assert_eq!(
        data_of(&body)
            .get("present")
            .and_then(serde_json::Value::as_bool),
        Some(true),
        "status {status}"
    );
    assert_eq!(
        data_of(&body)
            .get("login")
            .and_then(serde_json::Value::as_str),
        Some(FAKE_LOGIN)
    );

    let (status, body) = delete(env.port, "/api/auth/github").await;
    assert_eq!(status, 204, "{body}");
    assert!(
        !env.tokens.present().expect("memory store"),
        "keyring entry deleted"
    );
    let (status, body) = get(env.port, "/api/auth/github").await;
    assert_eq!(
        data_of(&body)
            .get("present")
            .and_then(serde_json::Value::as_bool),
        Some(false),
        "status {status}"
    );
    assert!(!body.contains(FAKE_ACCESS), "no response carries the value");

    // Idempotent logout: an already-absent entry stays a 204.
    let (status, _) = delete(env.port, "/api/auth/github").await;
    assert_eq!(status, 204);
}

// ---------------------------------------------------------------------------
// Poll without start → 400; keyring failure → explicit 503
// ---------------------------------------------------------------------------

#[tokio::test]
async fn poll_without_start_is_a_bad_request() {
    let (env, ()) = spawn_server_with_handle().await;
    let (status, body) = post(env.port, "/api/auth/github/poll").await;
    assert_eq!(status, 400, "{body}");
    let error = parse_json(&body)
        .get("error")
        .cloned()
        .unwrap_or(serde_json::Value::Null);
    assert_eq!(
        error.get("code").and_then(serde_json::Value::as_str),
        Some("bad_request")
    );
}

/// A [`TokenStore`] that ALWAYS fails on write (broken keyring) —
/// the error must be explicit, no fallback, no partial entry.
struct BrokenTokenStore;

impl TokenStore for BrokenTokenStore {
    fn get(&self) -> Result<Option<String>, nexus_core::AuthError> {
        Ok(None)
    }

    fn set(&self, _token: &str) -> Result<(), nexus_core::AuthError> {
        Err(nexus_core::AuthError::Keyring(
            "The name org.freedesktop.secrets was not provided by any .service files".to_string(),
        ))
    }

    fn delete(&self) -> Result<(), nexus_core::AuthError> {
        Err(nexus_core::AuthError::Keyring(
            "bus unavailable".to_string(),
        ))
    }
}

#[tokio::test]
async fn keyring_failure_is_an_explicit_error_with_no_partial_entry() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db_path = dir.path().join("nexus.db");
    let store = Store::open(&db_path).await.expect("store");
    let state = AppState::with_token_store(
        store,
        UiSource::Absent,
        dir.path().join("cache"),
        Arc::new(BrokenTokenStore),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let port = listener.local_addr().expect("addr").port();
    tokio::spawn(async move {
        let _ = axum::serve(listener, create_router(state)).await;
    });

    let stub = OAuthStub::spawn();
    let body = serde_json::json!({ "values": { "github_oauth_base": stub.base } }).to_string();
    let (status, _) = http_request(port, "PUT", "/api/settings", Some(&body)).await;
    assert_eq!(status, 200);
    let body = serde_json::json!({ "values": { "github_api_base": stub.base } }).to_string();
    let (status, _) = http_request(port, "PUT", "/api/settings", Some(&body)).await;
    assert_eq!(status, 200);
    stub.set_start(
        r#"{"device_code":"dc_key00000000000000000000000000a","user_code":"WDJB-MJHT","verification_uri":"https://github.com/login/device","expires_in":900,"interval":1}"#,
    );
    stub.script(&[&grant_response(FAKE_ACCESS, FAKE_REFRESH)]);
    let (_, _) = post(port, "/api/auth/github/start").await;

    // The poll receives the pair from GitHub and reads the login (the
    // stub serves /user), BUT the keyring refuses the write: explicit
    // 503 (code `keyring_unavailable`), detailed message, never a
    // disk fallback nor a partial entry.
    let (status, body) = post(port, "/api/auth/github/poll").await;
    assert_eq!(status, 503, "{body}");
    let error = parse_json(&body)
        .get("error")
        .cloned()
        .unwrap_or(serde_json::Value::Null);
    assert_eq!(
        error.get("code").and_then(serde_json::Value::as_str),
        Some("keyring_unavailable")
    );
    assert!(
        error
            .get("message")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|message| message.contains("org.freedesktop.secrets")),
        "the message carries the platform detail"
    );
    assert!(
        !body.contains(FAKE_ACCESS),
        "the error doesn't carry the token value"
    );
}
