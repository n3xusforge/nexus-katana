//! SPEC-009 proof (amendment "the token must be SEEN by a server"): the
//! credential injected by [`nexus_core::auth::credential_env`] is actually
//! OBSERVED by a local HTTP server.
//!
//! Setup: a local HTTP server (ephemeral port) responds **200 with a
//! dummy body** when the request carries EXACTLY the expected header
//! (`Authorization: Basic base64(x-access-token:<token>)`, compared to
//! the encoding COMPUTED by [`nexus_core::auth::basic_auth_value`] — itself
//! verified by the RFC 4648 vectors) and **401** otherwise. We then run the
//! REAL production injection path ([`nexus_core::MirrorManager::ls_remote`]
//! with token) against this server.
//!
//! Observed git behavior (verified experimentally and re-verified here):
//! git applies an `http.<url>.extraheader` PROACTIVELY — the FIRST request
//! already carries the header, there is NO 401 round-trip (no request
//! without a header is issued when the scope matches). The required proof —
//! the server SEES the exact value — holds; the "first request without a
//! header" scenario does not exist with this git configuration, and the
//! test asserts that explicitly (zero unauthenticated requests) instead of
//! pretending otherwise.
//!
//! The fact that git then FAILS to parse the dummy body does not matter:
//! the authentication exchange is what is being proven. A second call
//! WITHOUT a token shows the reverse: the server responds 401 and git
//! cannot authenticate (the header comes ONLY from our injection).

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use nexus_core::auth::basic_auth_value;
use nexus_core::{GithubError, MirrorManager};

const TIMEOUT: Duration = Duration::from_secs(30);

/// The requests seen by the server: EXACT value of `Authorization`
/// (`None` = header absent) + path.
#[derive(Debug, Clone)]
struct SeenRequest {
    authorization: Option<String>,
}

struct AuthStub {
    base: String,
    requests: Arc<Mutex<Vec<SeenRequest>>>,
    _keep: Arc<()>,
}

impl AuthStub {
    /// `expected`: the header value that triggers the 200 (everything
    /// else → 401).
    fn spawn(expected: String) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("stub bind");
        let base = format!("http://{}", listener.local_addr().expect("stub addr"));
        let requests = Arc::new(Mutex::new(Vec::new()));
        let requests_thread = Arc::clone(&requests);
        let keep = Arc::new(());
        let keep_thread = Arc::clone(&keep);
        let expected_thread = expected.clone();
        std::thread::spawn(move || {
            let _keep_alive = keep_thread;
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else {
                    continue;
                };
                let seen = read_and_capture_request(&mut stream);
                let Some((_, authorization)) = seen else {
                    continue;
                };
                requests_thread
                    .lock()
                    .expect("stub requests")
                    .push(SeenRequest {
                        authorization: authorization.clone(),
                    });
                let response = if authorization.as_deref() == Some(expected_thread.as_str()) {
                    // 200 + dummy body (NOT a git repository — git will
                    // fail to parse, by design: only the 401/200
                    // authentication exchange is proven here).
                    let body = "dummy body, not a git repository\n";
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                } else {
                    "HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"x\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string()
                };
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.flush();
            }
        });
        AuthStub {
            base,
            requests,
            _keep: keep,
        }
    }

    fn requests(&self) -> Vec<SeenRequest> {
        self.requests.lock().expect("stub requests").clone()
    }
}

/// Reads ONE HTTP/1.1 request and returns (path, exact value of
/// `Authorization` if present).
fn read_and_capture_request(stream: &mut TcpStream) -> Option<(String, Option<String>)> {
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
    let head = String::from_utf8_lossy(&buffer[..header_end]).to_string();
    let mut lines = head.lines();
    let request_line = lines.next()?.to_string();
    let path = request_line.split_whitespace().nth(1)?.to_string();
    let mut authorization = None;
    for line in lines {
        if let Some(value) = line
            .strip_prefix("Authorization:")
            .or_else(|| line.strip_prefix("authorization:"))
        {
            authorization = Some(value.trim().to_string());
        }
    }
    Some((path, authorization))
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

// ---------------------------------------------------------------------------
// The test: the server OBSERVES the exact injected header
// ---------------------------------------------------------------------------

#[test]
fn git_ls_remote_sends_the_exact_injected_header_to_the_server() {
    let cache = tempfile::tempdir().expect("cache");

    // The TEST token, fictional, never logged nor written: the assertions
    // compare against COMPUTED encodings, not literals.
    let token = format!("gho_handshake_{:016x}", 0x059E_C009_u64);
    let expected_header = basic_auth_value(&token);

    let stub = AuthStub::spawn(expected_header.clone());
    let remote = format!("{}/ada/katana.git", stub.base);
    let mgr = MirrorManager::new(cache.path().to_path_buf());

    // REAL production path: ls_remote + token → env injection →
    // git → server. git will fail to parse the dummy body: it does not
    // matter (the authentication exchange is the proof).
    let outcome = mgr.ls_remote(&remote, "main", TIMEOUT, 30, Some(&token));
    assert!(
        outcome.is_err(),
        "the dummy body cannot be parsed: {outcome:?}"
    );

    let requests = stub.requests();
    assert!(!requests.is_empty(), "the server saw at least one request");

    // PROOF: the FIRST request carries EXACTLY the expected header
    // (strict comparison against the computed encoding — not a "starts
    // with Basic"). git applies the extraheader proactively: no 401
    // round-trip when the scope matches.
    assert_eq!(
        requests[0].authorization.as_deref(),
        Some(expected_header.as_str()),
        "request #1 carries exactly Authorization: Basic base64(x-access-token:<token>)"
    );

    // Every request sent carried the right value (the server answered
    // 200 only to it) — and NO request without a header was issued:
    // authentication is proactive, the 401 exchange never happened
    // (git behavior documented in the file header).
    let unauthenticated = requests
        .iter()
        .filter(|request| request.authorization.as_deref() != Some(expected_header.as_str()))
        .count();
    assert_eq!(
        unauthenticated,
        0,
        "no request without the exact header: {} requests seen",
        requests.len()
    );

    // The observed header is NOT an echo: the fake token never appears
    // in clear text in the header value (it is base64).
    for request in &requests {
        if let Some(header) = &request.authorization {
            assert!(
                !header.contains(&token),
                "the header is encoded, not clear text"
            );
        }
    }
}

#[test]
fn without_a_token_the_server_never_sees_any_header() {
    let cache = tempfile::tempdir().expect("cache");

    let token = format!("gho_negative_{:016x}", 0x059E_C009_u64);
    let expected_header = basic_auth_value(&token);

    let stub = AuthStub::spawn(expected_header);
    let remote = format!("{}/ada/private.git", stub.base);
    let mgr = MirrorManager::new(cache.path().to_path_buf());

    // Without a token (None): git has no credential — the server answers
    // 401, git fails immediately with NO prompt whatsoever (silent
    // askpass enforced, terminal closed — see
    // `tests/git_askpass_neutralized.rs`)
    // → classified as `github private — authenticate` (SPEC-008 taxonomy).
    let outcome = mgr.ls_remote(&remote, "main", TIMEOUT, 30, None);
    assert!(
        matches!(outcome, Err(GithubError::Private)),
        "without a token: private repo → {outcome:?}"
    );

    let requests = stub.requests();
    assert!(!requests.is_empty(), "the server saw the anonymous request");
    let authenticated = requests
        .iter()
        .filter(|request| request.authorization.is_some())
        .count();
    assert_eq!(
        authenticated, 0,
        "without injection, NO Authorization header is sent"
    );
}
