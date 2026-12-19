//! GitHub OAuth device flow against a local HTTP server (SPEC-009,
//! amended by SPEC-022: the identity is that of a GitHub App — public
//! client ID of the org App `Iv23li712L4VZgTwRns0`, scope `offline_access`, NO client
//! secret at either the token exchange or the refresh).
//!
//! The stub listens on an ephemeral port (`127.0.0.1:0`), logs the
//! requests (path, body, timestamp) and serves a queue of scripted
//! responses for `POST /login/oauth/access_token`. NO real network:
//! the base is `http://127.0.0.1:<port>`, injected via
//! [`nexus_core::DeviceFlowClient::new`] (in production: the
//! `github_oauth_base` setting, default `https://github.com`).
//!
//! Fields verified against the GitHub "Authorizing OAuth apps" doc
//! (read before implementation): `client_id` + `scope`
//! (`offline_access`) at start; `client_id` + `device_code` +
//! `grant_type` at poll; JSON responses (`error` =
//! `authorization_pending` / `slow_down` / `expired_token` /
//! `access_denied`); **no OAuth client secret** in any body.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use nexus_core::auth::{
    DeviceFlowClient, DeviceFlowSession, NEXUS_CLIENT_ID, SessionPoll, TokenPoll,
};

/// A request seen by the stub.
#[derive(Debug, Clone)]
struct StubRequest {
    path: String,
    body: serde_json::Value,
    #[allow(dead_code)]
    at: Instant,
}

/// The OAuth stub: queue of responses for the poll + request counter.
struct Stub {
    addr: SocketAddr,
    requests: Arc<Mutex<Vec<StubRequest>>>,
    /// Scripted `access_token` responses (pop front; empty queue =
    /// `authorization_pending`).
    script: Arc<Mutex<Vec<String>>>,
    /// Start response (JSON of `/login/device/code`).
    start_response: Arc<Mutex<String>>,
}

impl Stub {
    fn spawn() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("stub bind");
        let addr = listener.local_addr().expect("stub addr");
        let requests = Arc::new(Mutex::new(Vec::new()));
        let script = Arc::new(Mutex::new(Vec::new()));
        let start_response = Arc::new(Mutex::new(
            r#"{"device_code":"dc40chars0000000000000000000000000000a","user_code":"WDJB-MJHT","verification_uri":"https://github.com/login/device","expires_in":900,"interval":5}"#
                .to_string(),
        ));
        let requests_thread = Arc::clone(&requests);
        let script_thread = Arc::clone(&script);
        let start_thread = Arc::clone(&start_response);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else {
                    continue;
                };
                let request = read_request(&mut stream);
                let (path, body) = match request {
                    Some(parsed) => parsed,
                    None => continue,
                };
                requests_thread
                    .lock()
                    .expect("stub requests")
                    .push(StubRequest {
                        path: path.clone(),
                        body: serde_json::from_str(&body).unwrap_or(serde_json::Value::Null),
                        at: Instant::now(),
                    });
                let response = if path == "/login/device/code" {
                    start_thread.lock().expect("stub start").clone()
                } else {
                    let mut queue = script_thread.lock().expect("stub script");
                    if queue.is_empty() {
                        r#"{"error":"authorization_pending"}"#.to_string()
                    } else {
                        queue.remove(0)
                    }
                };
                let http = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}",
                    response.len()
                );
                let _ = stream.write_all(http.as_bytes());
                let _ = stream.flush();
            }
        });
        Stub {
            addr,
            requests,
            script,
            start_response,
        }
    }

    fn base(&self) -> String {
        format!("http://{}", self.addr)
    }

    fn requests(&self) -> Vec<StubRequest> {
        self.requests.lock().expect("stub requests").clone()
    }

    /// The timestamps of the poll requests (for interval assertions
    /// without bursts).
    fn poll_timestamps(&self) -> Vec<Instant> {
        self.requests()
            .iter()
            .filter(|request| request.path == "/login/oauth/access_token")
            .map(|request| request.at)
            .collect()
    }

    fn set_start(&self, response: &str) {
        *self.start_response.lock().expect("stub start") = response.to_string();
    }

    fn push_poll_responses(&self, responses: &[&str]) {
        let mut queue = self.script.lock().expect("stub script");
        for response in responses {
            queue.push((*response).to_string());
        }
    }
}

/// Reads ONE HTTP/1.1 request (request line + headers + body per
/// Content-Length).
fn read_request(stream: &mut std::net::TcpStream) -> Option<(String, String)> {
    let mut buffer = Vec::new();
    let mut chunk = [0_u8; 1024];
    let header_end = loop {
        let read = stream.read(&mut chunk).ok()?;
        if read == 0 {
            return None;
        }
        buffer.extend_from_slice(&chunk[..read]);
        if let Some(position) = find_subslice(&buffer, b"\r\n\r\n") {
            break position + 4;
        }
        if buffer.len() > 64 * 1024 {
            return None;
        }
    };
    let text = String::from_utf8_lossy(&buffer[..header_end]).to_string();
    let mut lines = text.lines();
    let request_line = lines.next()?.to_string();
    let path = request_line.split_whitespace().nth(1)?.to_string();
    let mut content_length = 0_usize;
    for line in lines {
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

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

const FAKE_TOKEN: &str = "gho_stubtoken1234567890ABCDEFGHIJ";

// ---------------------------------------------------------------------------
// Start
// ---------------------------------------------------------------------------

#[test]
fn start_requests_client_id_and_scope_only() {
    let stub = Stub::spawn();
    let client = DeviceFlowClient::new(stub.base());
    let start = client.start().expect("start ok");

    assert_eq!(start.user_code, "WDJB-MJHT");
    assert_eq!(start.verification_uri, "https://github.com/login/device");
    assert_eq!(start.expires_in, 900);
    assert_eq!(start.interval, 5);
    assert!(start.device_code.starts_with("dc40chars"));

    let requests = stub.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].path, "/login/device/code");
    assert_eq!(
        requests[0]
            .body
            .get("client_id")
            .and_then(serde_json::Value::as_str),
        Some(NEXUS_CLIENT_ID)
    );
    assert_eq!(
        requests[0]
            .body
            .get("scope")
            .and_then(serde_json::Value::as_str),
        Some("offline_access"),
        "SPEC-022: the only scope supported by a GitHub App"
    );
    // No client secret — nowhere, ever (SPEC-009); the needle is
    // rebuilt at runtime (the literal grep must stay at 0 on crates/
    // and ui/).
    let secret_needle = concat!("client_", "secret");
    assert!(
        requests[0].body.get(secret_needle).is_none(),
        "the device flow carries NO OAuth client secret"
    );
}

#[test]
fn start_defaults_per_docs_when_fields_are_absent() {
    let stub = Stub::spawn();
    stub.set_start(
        r#"{"device_code":"d","user_code":"ABCD-EFGH","verification_uri":"https://github.com/login/device"}"#,
    );
    let client = DeviceFlowClient::new(stub.base());
    let start = client.start().expect("start ok");
    // GitHub docs: defaults are expires_in = 900 s, interval = 5 s.
    assert_eq!(start.expires_in, 900);
    assert_eq!(start.interval, 5);
}

// ---------------------------------------------------------------------------
// Poll: pending → slow_down → authorized (state machine + timestamps)
// ---------------------------------------------------------------------------

#[test]
fn full_flow_pending_slow_down_authorized_no_burst() {
    let stub = Stub::spawn();
    // The stub enforces interval=1 s (fast test) then a slow_down.
    stub.set_start(
        r#"{"device_code":"dc0","user_code":"WDJB-MJHT","verification_uri":"https://github.com/login/device","expires_in":900,"interval":1}"#,
    );
    stub.push_poll_responses(&[
        r#"{"error":"authorization_pending"}"#,
        r#"{"error":"slow_down","interval":6}"#,
        r#"{"access_token":"gho_stubtoken1234567890ABCDEFGHIJ","token_type":"bearer","scope":"repo"}"#,
    ]);
    let client = DeviceFlowClient::new(stub.base());
    let mut session = DeviceFlowSession::new(client.start().expect("start ok"), 0);
    assert_eq!(session.interval, 1);

    // Poll 1: pending, interval respected (expected of the caller).
    std::thread::sleep(std::time::Duration::from_secs(session.interval));
    match client.poll(&session.device_code).expect("poll 1") {
        TokenPoll::Pending => {}
        other => panic!("expected Pending, got {other:?}"),
    }
    assert_eq!(
        session.apply(TokenPoll::Pending),
        SessionPoll::Pending { interval: 1 }
    );

    // Poll 2: slow_down → +5 s CUMULATED (1 → 6); the suggestion (6)
    // cannot shorten the interval.
    std::thread::sleep(std::time::Duration::from_secs(session.interval));
    let poll = client.poll(&session.device_code).expect("poll 2");
    assert!(matches!(poll, TokenPoll::SlowDown { .. }), "{poll:?}");
    assert_eq!(
        session.apply(poll),
        SessionPoll::Pending { interval: 6 },
        "slow_down: +5 s cumulated onto the session interval"
    );

    // Poll 3: poll 3 is only fired after the NEW interval (6 s) — the
    // gap measured by the stub between the last two requests must be
    // ≥ 6 s minus clock tolerance.
    std::thread::sleep(std::time::Duration::from_secs(session.interval));
    let poll = client.poll(&session.device_code).expect("poll 3");
    let scope = match session.apply(poll) {
        SessionPoll::Authorized { grant } => grant.scope,
        other => panic!("expected Authorized, got {other:?}"),
    };
    assert_eq!(scope.as_deref(), Some("repo"));

    // Stub timestamps: gap 1→2 ≥ 1 s (initial interval), gap 2→3 ≥ 6 s
    // (raised interval) — no burst.
    let stamps = stub.poll_timestamps();
    assert_eq!(stamps.len(), 3, "exactly three polls");
    let gap1 = stamps[1].duration_since(stamps[0]);
    let gap2 = stamps[2].duration_since(stamps[1]);
    assert!(
        gap1 >= std::time::Duration::from_millis(900),
        "gap poll 1→2 = {gap1:?} (< interval 1 s)"
    );
    assert!(
        gap2 >= std::time::Duration::from_secs(5),
        "gap poll 2→3 = {gap2:?} (< slow_down interval 6 s)"
    );

    // The poll carries exactly the documented fields (device_code +
    // grant_type).
    let polls: Vec<_> = stub
        .requests()
        .into_iter()
        .filter(|request| request.path == "/login/oauth/access_token")
        .collect();
    for request in &polls {
        assert_eq!(
            request
                .body
                .get("client_id")
                .and_then(serde_json::Value::as_str),
            Some(NEXUS_CLIENT_ID)
        );
        assert_eq!(
            request
                .body
                .get("grant_type")
                .and_then(serde_json::Value::as_str),
            Some("urn:ietf:params:oauth:grant-type:device_code")
        );
        assert!(request.body.get(concat!("client_", "secret")).is_none());
    }
    assert_eq!(
        polls[0]
            .body
            .get("device_code")
            .and_then(serde_json::Value::as_str),
        Some("dc0")
    );
    // The test's fake token never appears in ANY request sent (it only
    // arrives in a response) — anti-echo.
    let all_text = format!("{:?}", stub.requests());
    assert!(
        !all_text.contains(FAKE_TOKEN),
        "the token is never sent to the authorization server"
    );
}

// ---------------------------------------------------------------------------
// Poll: protocol errors
// ---------------------------------------------------------------------------

#[test]
fn expired_token_and_access_denied_are_terminal() {
    let stub = Stub::spawn();
    stub.push_poll_responses(&[
        r#"{"error":"expired_token","error_description":"device code expired"}"#,
        r#"{"error":"access_denied","error_description":"user cancelled"}"#,
    ]);
    let client = DeviceFlowClient::new(stub.base());
    assert_eq!(client.poll("dc").expect("poll"), TokenPoll::Expired);
    assert_eq!(client.poll("dc").expect("poll"), TokenPoll::Denied);
}

#[test]
fn unknown_protocol_error_is_cited_verbatim() {
    let stub = Stub::spawn();
    stub.push_poll_responses(&[r#"{"error":"device_flow_disabled"}"#]);
    let client = DeviceFlowClient::new(stub.base());
    assert_eq!(
        client.poll("dc").expect("poll"),
        TokenPoll::Other("device_flow_disabled".to_string())
    );
}

#[test]
fn session_expiry_closes_the_flow_without_partial_entry() {
    // expires_in = 2 s: past the deadline, the session is "expired" —
    // the flow ends cleanly (the caller stops polling).
    let stub = Stub::spawn();
    stub.set_start(
        r#"{"device_code":"dc0","user_code":"WDJB-MJHT","verification_uri":"https://github.com/login/device","expires_in":2,"interval":1}"#,
    );
    let client = DeviceFlowClient::new(stub.base());
    let session = DeviceFlowSession::new(client.start().expect("start ok"), 0);
    assert!(!session.expired_at(1), "alive right after the start");
    assert!(session.expired_at(2), "expired at the deadline");
}

// ---------------------------------------------------------------------------
// Transport: unreachable server → explicit AuthError::Network
// ---------------------------------------------------------------------------

#[test]
fn unreachable_endpoint_is_an_explicit_network_error() {
    // A certainly-closed TCP port: bind then drop the listener.
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let addr = listener.local_addr().expect("addr");
    drop(listener);
    let client = DeviceFlowClient::new(format!("http://{addr}"));
    let error = client.start().expect_err("network refused");
    assert!(
        matches!(error, nexus_core::AuthError::Network(_)),
        "transport → AuthError::Network, got {error:?}"
    );
}
