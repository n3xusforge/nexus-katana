//! SPEC-019 proofs in-process: `serve_with_shutdown` with an OPEN
//! `/api/events` SSE stream — the shared stop signal ends the stream, the
//! graceful drain is BOUNDED, the server hands control back.
//!
//! The pre-SPEC-019 defect: the SSE stream had no stop condition,
//! `with_graceful_shutdown` waited for all connections to close — never
//! coming — and the process kept the port and the lock.
//!
//! Style of [`http_contract`](http_contract.rs): real server on the
//! local loop (ephemeral port), raw HTTP/SSE client on a TCP socket —
//! no new network dependency. The PROCESS proof (the `nexus` binary,
//! SIGINT/SIGTERM, `nexus.lock` lock removed) lives in
//! `crates/cli/tests/serve_shutdown.rs`.

use std::io::ErrorKind;
use std::time::Duration;

use nexus_api::server::{ServerConfig, Shutdown, SignalPolicy, UiSource, serve_with_shutdown};

/// The real server (ephemeral port, temporary database) + the INJECTED
/// signal. The tempdir lives until the end of the test (returned).
async fn start_server() -> (
    u16,
    Shutdown,
    tokio::task::JoinHandle<()>,
    tempfile::TempDir,
) {
    let dir = tempfile::tempdir().expect("tempdir");
    let config = ServerConfig {
        bind: std::net::IpAddr::from([127, 0, 0, 1]),
        port: 0,
        data_dir: dir.path().to_path_buf(),
        ui: UiSource::Absent,
        mirrors_dir: None,
        // SPEC-029: Intercept — the historical behavior (the API installs the ctrl-c).
        signal_policy: SignalPolicy::Intercept,
    };
    let shutdown = Shutdown::new();
    let (addr, handle) = serve_with_shutdown(config, shutdown.clone())
        .await
        .expect("serve");
    (addr.port(), shutdown, handle, dir)
}

/// Opens the SSE stream (raw socket, the connection stays open) and
/// returns the stream once the headers are read.
async fn open_sse(port: u16) -> tokio::net::TcpStream {
    use tokio::io::AsyncWriteExt;
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .expect("connect");
    let request = format!(
        "GET /api/events HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAccept: text/event-stream\r\n\r\n"
    );
    stream.write_all(request.as_bytes()).await.expect("write");
    stream.flush().await.expect("flush");
    let mut head = Vec::new();
    let mut byte = [0_u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        let read = tokio::io::AsyncReadExt::read(&mut stream, &mut byte)
            .await
            .expect("read headers");
        assert!(
            read > 0,
            "connection closed before headers: {}",
            String::from_utf8_lossy(&head)
        );
        head.push(byte[0]);
    }
    let head = String::from_utf8_lossy(&head).to_string();
    assert!(
        head.starts_with("HTTP/1.1 200"),
        "SSE must open with 200, got {head}"
    );
    assert!(
        head.to_ascii_lowercase().contains("text/event-stream"),
        "SSE must announce text/event-stream, got {head}"
    );
    stream
}

/// Does the SSE client see the stream CLOSE (EOF)? The server's clean
/// shutdown gives an EOF (`Ok(0)`) — an RST counts too (the stream is
/// over, nothing "stays open"); only a timeout means "still open", the
/// pre-SPEC-019 defect.
async fn stream_closes(mut stream: tokio::net::TcpStream) -> bool {
    let mut byte = [0_u8; 1];
    loop {
        match tokio::io::AsyncReadExt::read(&mut stream, &mut byte).await {
            Ok(0) => return true,
            Ok(_) => continue, // residual bytes (final chunk…)
            Err(error)
                if matches!(
                    error.kind(),
                    ErrorKind::ConnectionReset | ErrorKind::ConnectionAborted
                ) =>
            {
                return true;
            }
            Err(_) => return false,
        }
    }
}

#[tokio::test]
async fn an_open_sse_stream_ends_and_the_server_stops_within_the_bound() {
    let (port, shutdown, handle, _dir) = start_server().await;
    let sse = open_sse(port).await;

    // INJECTED trigger (equivalent of the CLI's ctrl-c/SIGTERM): the
    // stream must CLOSE on the client side — no kill, no hanging
    // connection.
    shutdown.trigger();
    let closed = tokio::time::timeout(Duration::from_secs(3), stream_closes(sse)).await;
    assert_eq!(
        closed,
        Ok(true),
        "the SSE client must see the stream CLOSE at shutdown (SPEC-019)"
    );

    // And the server hands control back WITHIN THE BOUND (3 s of grace
    // max; in practice the drain ends as soon as the stream closes).
    let stopped = tokio::time::timeout(Duration::from_secs(5), handle).await;
    assert!(
        stopped.is_ok(),
        "the server must hand control back within the bound (SPEC-019)"
    );
    stopped
        .expect("bounded")
        .expect("the serve task must finish cleanly");
}

#[tokio::test]
async fn reconnects_during_the_shutdown_window_never_get_a_500() {
    // SPEC-019 contract (contract 3): a reconnect during the shutdown
    // must NEVER yield a 500 — the server refuses the connection or
    // closes it without a response, but never answers an internal error.
    let (port, shutdown, handle, _dir) = start_server().await;
    let _warmed = open_sse(port).await;
    shutdown.trigger();

    use tokio::io::AsyncReadExt as _;
    use tokio::io::AsyncWriteExt as _;
    for _ in 0..8 {
        // The connection can be refused (listener dropped): accepted
        // behavior — only a response that ARRIVED is checked.
        let attempted = tokio::time::timeout(
            Duration::from_millis(200),
            tokio::net::TcpStream::connect(("127.0.0.1", port)),
        )
        .await;
        if let Ok(Ok(mut stream)) = attempted {
            let request = format!(
                "GET /api/events HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAccept: text/event-stream\r\n\r\n"
            );
            let _ = stream.write_all(request.as_bytes()).await;
            let mut buffer = Vec::new();
            // Short read: any response that ARRIVED must not be a 500
            // (no response, refusal or closure = accepted behaviors).
            let _ =
                tokio::time::timeout(Duration::from_millis(300), stream.read_to_end(&mut buffer))
                    .await;
            let head = String::from_utf8_lossy(&buffer).to_string();
            assert!(
                !head.starts_with("HTTP/1.1 500"),
                "a reconnect during the shutdown must never give 500, got {head}"
            );
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    // The server eventually hands control back (bounded) despite these
    // reconnects.
    let stopped = tokio::time::timeout(Duration::from_secs(5), handle).await;
    assert!(
        stopped.is_ok(),
        "the server must hand control back (bounded)"
    );
}
