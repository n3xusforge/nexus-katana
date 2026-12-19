//! SPEC-010 integration proofs, without GUI (headless):
//!
//! - the in-process server started with port `0` listens on an
//!   EPHEMERAL port — never 8311, never 0 — and two successive starts
//!   give different ports;
//! - the SPEC-005 `Host` guard stays intact behind the desktop:
//!   `Host: evil.example` → 403, `Host: 127.0.0.1:<port>` → 200;
//! - end-to-end cohabitation: a `kind=serve` lock pointing at a live
//!   nexus server does yield `ReuseServer` (no second server), and
//!   rings the takeover as soon as the server stops.

use std::net::{IpAddr, SocketAddr};
use std::time::{Duration, Instant};

use nexus_api::lock::{self, LockEntry, LockKind};
use nexus_api::server::UiSource;
use nexus_desktop::startup::{self, StartupPlan};

/// Raw synchronous HTTP/1.1 client (contract identical to the nexus-api
/// `http_contract.rs` test, in std::net because the cohabitation probe
/// is synchronous).
fn http_get(port: u16, host: &str) -> Result<(u16, String), String> {
    use std::io::{Read, Write};
    let address = SocketAddr::from(([127, 0, 0, 1], port));
    let mut stream = std::net::TcpStream::connect_timeout(&address, Duration::from_secs(2))
        .map_err(|error| format!("connect: {error}"))?;
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .map_err(|error| format!("set_read_timeout: {error}"))?;
    let request = format!("GET /api/summary HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n");
    stream
        .write_all(request.as_bytes())
        .map_err(|error| format!("write: {error}"))?;
    let mut response = Vec::new();
    stream
        .read_to_end(&mut response)
        .map_err(|error| format!("read: {error}"))?;
    let text = String::from_utf8_lossy(&response).into_owned();
    let status = text
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .ok_or_else(|| format!("no status line in {text:?}"))?;
    Ok((status, text))
}

/// Starts a real nexus-api server on `127.0.0.1:0` (exactly what
/// `server::start_in_process` does) and returns (address, task).
async fn start_real_server(
    data_dir: &std::path::Path,
) -> (SocketAddr, tokio::task::JoinHandle<()>) {
    let config = nexus_api::server::ServerConfig {
        bind: IpAddr::from([127, 0, 0, 1]),
        port: 0,
        data_dir: data_dir.to_path_buf(),
        ui: UiSource::Absent,
        mirrors_dir: None,
        // SPEC-029: Intercept — the historical behavior (the API installs the ctrl-c).
        signal_policy: nexus_api::server::SignalPolicy::Intercept,
    };
    nexus_api::server::serve(config)
        .await
        .expect("server must start on an ephemeral port")
}

#[tokio::test(flavor = "multi_thread")]
async fn ephemeral_port_is_never_zero_nor_8311_and_differs_across_starts() {
    let data = tempfile::tempdir().expect("tempdir");
    let (addr, handle) = start_real_server(data.path()).await;
    let first = addr.port();
    assert_ne!(first, 0, "bind :0 must observe the real port");
    assert_ne!(first, 8311, "desktop must never take the fixed web port");
    // The server answers on that exact port (legacy envelope, totals field).
    let (status, body) = http_get(first, &format!("127.0.0.1:{first}")).expect("request");
    assert_eq!(status, 200);
    assert!(body.contains("\"totals\""), "Summary payload expected");
    // A second simultaneous start gets ANOTHER ephemeral port.
    let data2 = tempfile::tempdir().expect("tempdir");
    let (addr2, handle2) = start_real_server(data2.path()).await;
    assert_ne!(
        addr2.port(),
        first,
        "two concurrent ephemeral binds must not collide"
    );
    handle.abort();
    handle2.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn host_guard_stays_enforced_behind_the_desktop() {
    let data = tempfile::tempdir().expect("tempdir");
    let (addr, handle) = start_real_server(data.path()).await;
    let port = addr.port();
    // SPEC-005 guards: Host outside the allowlist → 403 even behind the
    // desktop (envelope code "forbidden", cf. nexus-api guards.rs).
    let (bad_status, bad_body) = http_get(port, "evil.example").expect("request");
    assert_eq!(bad_status, 403, "Host evil.example must be refused");
    assert!(bad_body.contains("forbidden"), "error envelope expected");
    // Legitimate Host (the WebView's) → 200.
    let (good_status, _body) = http_get(port, &format!("127.0.0.1:{port}")).expect("request");
    assert_eq!(good_status, 200);
    handle.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn reuse_live_serve_via_lock_then_take_over_when_it_stops() {
    let runtime_data = tempfile::tempdir().expect("tempdir");
    let lock_data = tempfile::tempdir().expect("tempdir");
    let (addr, handle) = start_real_server(runtime_data.path()).await;
    let port = addr.port();
    // The `kind=serve` lock points at the live server (PID: us, alive
    // by construction — this is what `nexus serve` now writes after its
    // bind; the format is that of the shared nexus_api::lock module,
    // the same one the desktop reads).
    lock::write_lock(
        &lock::lock_path(lock_data.path()),
        &LockEntry {
            pid: std::process::id(),
            port,
            kind: LockKind::Serve,
            started_at: "2026-12-06T12:00:00+00:00".to_string(),
        },
    )
    .expect("write lock");
    // Synchronous decision while the server lives: reuse, NO second
    // server.
    assert_eq!(
        startup::plan(lock_data.path()),
        StartupPlan::ReuseServer { port },
        "a live serve lock must be reused"
    );
    // The server stops (simulated crash, without releasing the lock):
    // the same lock becomes stale. Deterministic BY CONSTRUCTION: we
    // RECLAIM the port (bounded wait for the release after abort) then
    // keep it mute (accept-and-close) — the probe can no longer see a
    // nexus there, whatever the machine; no assertion depends on a port
    // left free after closing.
    handle.abort();
    let reclaimed = {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            match std::net::TcpListener::bind(("127.0.0.1", port)) {
                Ok(listener) => break listener,
                Err(_) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(50));
                }
                Err(error) => panic!("the serve lock port never got released: {error}"),
            }
        }
    };
    let acceptor = std::thread::spawn(move || {
        let _ = reclaimed.accept();
    });
    assert_eq!(
        startup::plan(lock_data.path()),
        StartupPlan::OwnServer,
        "a dead serve behind a live-looking lock must be taken over"
    );
    let _ = acceptor.join();
}
