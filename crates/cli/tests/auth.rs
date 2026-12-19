//! CLI tests for GitHub auth (SPEC-009, amended by SPEC-022) — `nexus
//! doctor`, `nexus login`, `nexus logout` against a local simulated HTTP
//! server (no real network, ephemeral port `:0`).
//!
//! - `nexus doctor` prints `github token: present|absent` — NEVER a
//!   value;
//! - `nexus login` prints the verification LINK and the user code
//!   (browser opening never automatic), reads the login (`GET /user`)
//!   then stores the `ghu_`/`ghr_` BUNDLE in the keyring (MEMORY store
//!   via the `NEXUS_KEYRING=memory` test hook) and never prints a
//!   value;
//! - `nexus logout` purges the entry (idempotent).

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Command, Output};
use std::sync::{Arc, Mutex};

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_nexus")
}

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

// ---------------------------------------------------------------------------
// The OAuth stub (OS thread, same design as the core/api tests)
// ---------------------------------------------------------------------------

struct OAuthStub {
    base: String,
    script: Arc<Mutex<Vec<String>>>,
}

impl OAuthStub {
    fn spawn() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("stub bind");
        let base = format!("http://{}", listener.local_addr().expect("stub addr"));
        let script = Arc::new(Mutex::new(Vec::new()));
        let script_thread = Arc::clone(&script);
        let start = r#"{"device_code":"dc_cli00000000000000000000000000a","user_code":"WDJB-MJHT","verification_uri":"https://github.com/login/device","expires_in":900,"interval":1}"#.to_string();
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
                                // Simulated GitHub REST (github_api_base):
                                // the login of the bundle (SPEC-022).
                                r#"{"login":"n3xusforge","id":1}"#.to_string()
                            } else if path.starts_with("/user/installations") {
                                r#"{"total_count":1,"installations":[{"id":42}]}"#.to_string()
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
                let _ = stream.write_all(http.as_bytes());
                let _ = stream.flush();
            }
        });
        OAuthStub { base, script }
    }

    fn script(&self, responses: &[&str]) {
        *self.script.lock().expect("stub script") = responses
            .iter()
            .map(|response| (*response).to_string())
            .collect();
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

/// The test pair (GitHub App form: `ghu_`/`ghr_`).
const FAKE_ACCESS: &str = "ghu_clitoken00000000000000000000000a";
const FAKE_REFRESH: &str = "ghr_clitoken00000000000000000000000a";

fn memory_env() -> Vec<(&'static str, &'static str)> {
    vec![("NEXUS_KEYRING", "memory")]
}

// ---------------------------------------------------------------------------
// Doctor — the boolean line, never a value
// ---------------------------------------------------------------------------

#[test]
fn doctor_reports_absent_with_memory_store() {
    // SPEC-013: the full doctor runs on a HEALTHY installation
    // (data dir + database initialized by the test) — exit 0 and the
    // boolean token line. The token value, never.
    let data_dir = tempfile::tempdir().expect("tempdir");
    let db = data_dir.path().join("nexus.db");
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    runtime.block_on(async {
        let store = nexus_store::Store::open(&db).await.expect("store");
        store.close().await;
    });
    let arg = format!("--data-dir={}", data_dir.path().display());
    let output = run_with_env(&["doctor", &arg], &memory_env());
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    assert!(
        output.status.success(),
        "exit {:?}: {stdout}",
        output.status.code()
    );
    assert!(
        stdout.contains("github token: absent"),
        "expected \"github token: absent\", got: {stdout:?}"
    );
    assert!(!stdout.contains(FAKE_ACCESS));
}

#[test]
fn doctor_line_format_holds_even_without_a_keyring() {
    // Without the memory hook: the real OS keyring (probably missing
    // on a CI box). The contract holds in every case: the line
    // starts with "github token: " and carries only a state
    // (present|absent|explicit error) — never a value.
    let output = run_with_env(&["doctor"], &[]);
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let line = stdout
        .lines()
        .find(|line| line.starts_with("github token: "))
        .expect("the \"github token: \" line is always printed");
    let state = line.trim_start_matches("github token: ");
    assert!(
        state == "present"
            || state == "absent"
            // Explicit keyring failure (SPEC-013): two shapes depending
            // on the doctor generation, never a token value.
            || state.starts_with("FAIL — github keyring:")
            || state.starts_with("github keyring:"),
        "unexpected state: {line:?}"
    );
    assert!(
        !stdout.contains("ghu_") && !stdout.contains("ghr_") && !stdout.contains("gho_"),
        "never a token value: {stdout:?}"
    );
}

// ---------------------------------------------------------------------------
// Login — full device flow against the local stub
// ---------------------------------------------------------------------------

#[tokio::test]
async fn login_runs_the_device_flow_and_stores_the_token() {
    let data_dir = tempfile::tempdir().expect("tempdir");
    let db = data_dir.path().join("nexus.db");
    let store = nexus_store::Store::open(&db).await.expect("store");
    let stub = OAuthStub::spawn();
    store
        .set_setting(
            "github_oauth_base",
            &serde_json::json!(stub.base).to_string(),
        )
        .await
        .expect("setting");
    // SPEC-022: the login's `GET /user` goes to the API base (the stub).
    store
        .set_setting("github_api_base", &serde_json::json!(stub.base).to_string())
        .await
        .expect("setting");
    // pending then authorized (1 s interval imposed by the stub) — the
    // ENTIRE pair of the GitHub App response.
    stub.script(&[
        r#"{"error":"authorization_pending"}"#,
        &format!(
            r#"{{"access_token":"{FAKE_ACCESS}","expires_in":28800,"refresh_token":"{FAKE_REFRESH}","refresh_token_expires_in":15897600,"scope":"","token_type":"bearer"}}"#
        ),
    ]);

    let db_arg = format!("--db={}", db.display());
    let output = run_with_env(&["login", &db_arg], &memory_env());
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    assert!(
        output.status.success(),
        "exit {:?} — stdout: {stdout} — stderr: {stderr}",
        output.status.code()
    );
    // The link AND the code printed; browser opening never
    // automatic (no spawn: the output says so).
    assert!(
        stdout.contains("https://github.com/login/device"),
        "{stdout}"
    );
    assert!(stdout.contains("WDJB-MJHT"), "{stdout}");
    assert!(stdout.contains("offline_access"), "{stdout}");
    // The token value appears NOWHERE in the output (neither ghu_,
    // nor ghr_).
    assert!(!stdout.contains(FAKE_ACCESS), "the token is never printed");
    assert!(!stderr.contains(FAKE_ACCESS));
    assert!(!stdout.contains(FAKE_REFRESH));
    assert!(!stderr.contains(FAKE_REFRESH));
    // The success message carries the LOGIN of the bundle (never a value).
    assert!(stdout.contains("n3xusforge"), "{stdout}");

    // NB: the memory store is PER PROCESS (test hook) — a
    // `nexus doctor` in ANOTHER process cannot see the token of the
    // login; cross-call persistence is covered by the API tests (same
    // server process, GET /api/auth/github endpoint) and by the real
    // OS keyring in production.

    // Logout would purge the entry in the same process; here we only
    // check idempotence and the manual revocation message.
    let output = run_with_env(&["logout"], &memory_env());
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    assert!(output.status.success(), "{stdout}");
    assert!(
        stdout.contains("github.com/settings/applications"),
        "{stdout}"
    );
    let output = run_with_env(&["doctor"], &memory_env());
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    assert!(stdout.contains("github token: absent"), "{stdout}");
}

#[test]
fn logout_is_idempotent_without_any_entry() {
    let output = run_with_env(&["logout"], &memory_env());
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    assert!(output.status.success(), "{stdout}");
    let output = run_with_env(&["doctor"], &memory_env());
    assert!(String::from_utf8_lossy(&output.stdout).contains("github token: absent"));
}
