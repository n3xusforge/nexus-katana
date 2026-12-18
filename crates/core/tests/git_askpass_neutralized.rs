//! Durable proof (SPEC-008/009): a git process launched by nexus can
//! NEVER reach an askpass program — neither the workstation's one
//! (`GIT_ASKPASS` / `SSH_ASKPASS` inherited from the shell, e.g. ksshaskpass
//! under KDE: a GUI application outside the process with unbounded time —
//! a dialogue that is never answered — measured cause of the
//! `credential_http_handshake` flake under load: the stub answered 401 in
//! <0.1 ms and git waited for ksshaskpass until the kill by the production
//! timeout), nor the one compiled into git by default. The terminal is
//! already closed (`GIT_TERMINAL_PROMPT=0`); the askpass programs are the
//! remaining workaround, and the production fix (`run_with_env` removes
//! both inherited variables; `GIT_SAFE_ENV` puts a silent askpass at the
//! head of the chain) must stay proven, not assumed.
//!
//! ## Setup
//!
//! The test process cannot mutate its own environment (edition 2024:
//! `env::set_var` is unsafe; workspace: `unsafe_code = forbid`). It
//! therefore RE-EXECUTES itself once — `Command::env` is safe — with the
//! TWO askpass sources armed by a TRAP: an executable script that,
//! IF IT IS INVOKED, writes a witness file. The 401 path ("private repo
//! without token") is then run through the REAL production path
//! ([`MirrorManager::ls_remote`]: env built by `git::run_with_env`
//! + `GIT_SAFE_ENV`), and three things are asserted:
//!
//! 1. the witness files DO NOT EXIST — no askpass was invoked;
//! 2. the failure is classified `GithubError::Private` — the refusal stays
//!    clear (`github private — authenticate` on the user side), never a
//!    `Timeout` nor a technical message;
//! 3. the failure arrived within a short, bounded time (< 15 s; the real
//!    run measures ~15 ms, the production timeout is 30 s — a git waiting
//!    on a GUI would exceed them and fail as `Timeout`, which assertion 2
//!    already detects; the bound makes the regression immediately
//!    readable).
//!
//! Without the production fix, a trap would be invoked (witness written) or
//! the failure would exceed the bound: the test fails. The trap covers the
//! regressions that make an INHERITED askpass reachable (removal of the
//! `env_remove`, deletion of the silent value); git's askpass COMPILED by
//! default is preempted by construction (first link defined wins —
//! verified on Linux: a non-executable `GIT_ASKPASS` causes NO fallback to
//! the next sources). The output of the re-executed process is shown as is:
//! a double libtest header in the suite logs is expected and benign.
//!
//! Portability: unix only (`#!\[cfg(unix)\]`). SPEC-063: Windows imposes
//! NO askpass at all any more (the deliberately nonexistent
//! `nexus-credentials-disabled` value is gone) — the portable guarantee
//! there is GIT_TERMINAL_PROMPT=0 (git refuses terminal prompts).

#![cfg(unix)]

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

use nexus_core::{GithubError, MirrorManager};

/// Marker of the CHILD process (already re-executed with the traps
/// armed): without it the test re-executes once, with it it runs for
/// real — no recursion possible.
const ARMED: &str = "NEXUS_TEST_ASKPASS_TRAP_ARMED";

/// Path of the `GIT_ASKPASS` trap witness (set by the parent for the
/// child via the environment — the child's variables also reach the
/// git process, which ignores them).
const WITNESS_GIT: &str = "NEXUS_TEST_ASKPASS_WITNESS_GIT";

/// Path of the `SSH_ASKPASS` trap witness.
const WITNESS_SSH: &str = "NEXUS_TEST_ASKPASS_WITNESS_SSH";

/// REAL production timeout passed to `ls_remote` (SPEC-008) — unchanged.
const NETWORK_TIMEOUT: Duration = Duration::from_secs(30);

/// Duration bound of the 401 path: the real run measures ~15 ms; 15 s
/// leaves headroom for load (CI, starved machine — the proof under load
/// measures ≤1.1 s per full binary) while staying far from the production
/// timeout (30 s).
const BOUNDED: Duration = Duration::from_secs(15);

#[test]
fn a_git_process_never_reaches_an_askpass_on_the_private_path() {
    if std::env::var_os(ARMED).is_none() {
        arm_and_reexec();
    }
    run_armed();
}

/// The parent: prepares the traps and re-executes THIS binary (same test
/// filter) with `GIT_ASKPASS` AND `SSH_ASKPASS` pointing at the traps.
/// The child's exit code becomes the test's exit code: a child failure
/// fails the test, and the child's panics are shown as is (inherited
/// stdout/stderr).
fn arm_and_reexec() -> ! {
    let dir = tempfile::tempdir().expect("trap dir");
    let witness_git = dir.path().join("git-askpass-invoked");
    let witness_ssh = dir.path().join("ssh-askpass-invoked");
    let trap_git = dir.path().join("trap-git-askpass.sh");
    let trap_ssh = dir.path().join("trap-ssh-askpass.sh");
    write_trap(&trap_git, &witness_git);
    write_trap(&trap_ssh, &witness_ssh);
    let status = Command::new(std::env::current_exe().expect("current exe"))
        .args(std::env::args_os().skip(1))
        .env(ARMED, "1")
        .env(WITNESS_GIT, &witness_git)
        .env(WITNESS_SSH, &witness_ssh)
        .env("GIT_ASKPASS", &trap_git)
        .env("SSH_ASKPASS", &trap_ssh)
        .status()
        .expect("re-exec");
    // Explicit cleanup: `process::exit` does not run the Drops.
    drop(dir);
    std::process::exit(status.code().unwrap_or(1));
}

/// The trap: an askpass that, IF IT IS INVOKED, writes its witness. The
/// production fix must make this program unreachable from the git
/// process; the witness's existence proves otherwise.
fn write_trap(script: &Path, witness: &Path) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(
        script,
        format!("#!/bin/sh\n: > \"{}\"\n", witness.display()),
    )
    .expect("trap script");
    std::fs::set_permissions(script, std::fs::Permissions::from_mode(0o755))
        .expect("trap exec bit");
}

/// The child (traps armed): the REAL 401 path, then the three guarantees.
fn run_armed() {
    let cache = tempfile::tempdir().expect("cache");
    let stub = PrivateStub::spawn();
    let remote = format!("{}/ada/private.git", stub.base);
    let mgr = MirrorManager::new(cache.path().to_path_buf());

    let started = Instant::now();
    let outcome = mgr.ls_remote(&remote, "main", NETWORK_TIMEOUT, 30, None);
    let elapsed = started.elapsed();

    // (2) The refusal stays CLEAR: `github private — authenticate` — never
    // a `Timeout` nor a technical message (mission requirement: "a clear,
    // immediate refusal").
    assert!(
        matches!(outcome, Err(GithubError::Private)),
        "401 path: expected refusal classified `Private`, got {outcome:?}"
    );

    // (1) No trap was invoked: the environment handed to the git process
    // no LONGER contains the inherited askpass programs (`env_remove` in
    // `git::run_with_env`) and the first link is the silent askpass of
    // `GIT_SAFE_ENV` — the child's trap can only be reached if the
    // production fix has regressed.
    let witness_git = std::env::var_os(WITNESS_GIT).expect("witness path (parent)");
    let witness_ssh = std::env::var_os(WITNESS_SSH).expect("witness path (parent)");
    assert!(
        !Path::new(&witness_git).exists(),
        "the GIT_ASKPASS trap was INVOKED: the askpass chain is reachable"
    );
    assert!(
        !Path::new(&witness_ssh).exists(),
        "the SSH_ASKPASS trap was INVOKED: the askpass chain is reachable"
    );

    // (3) The failure arrived within a short, bounded time.
    assert!(
        elapsed < BOUNDED,
        "401 path too slow: {elapsed:?} (bound {BOUNDED:?}) — an external wait has reappeared"
    );
}

/// Minimal local HTTP stub: answers **401** to EVERY request (the
/// "private repo without token" path of SPEC-009). Unlike `AuthStub`
/// (`credential_http_handshake.rs`), no capture: only the 401 response
/// counts here — the server OBSERVES a request and refuses.
struct PrivateStub {
    base: String,
    _keep: Arc<()>,
}

impl PrivateStub {
    fn spawn() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("stub bind");
        let base = format!("http://{}", listener.local_addr().expect("stub addr"));
        let keep = Arc::new(());
        let keep_thread = Arc::clone(&keep);
        std::thread::spawn(move || {
            let _keep_alive = keep_thread;
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else {
                    continue;
                };
                if read_to_header_end(&mut stream).is_none() {
                    continue;
                }
                let response = "HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"x\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.flush();
            }
        });
        PrivateStub { base, _keep: keep }
    }
}

/// Reads up to the end of the headers of ONE HTTP/1.1 request (64 KiB
/// bound), like the reference stub does — git sends only one request.
fn read_to_header_end(stream: &mut TcpStream) -> Option<()> {
    let mut buffer = Vec::new();
    let mut chunk = [0_u8; 1024];
    loop {
        let read = stream.read(&mut chunk).ok()?;
        if read == 0 {
            return None;
        }
        buffer.extend_from_slice(&chunk[..read]);
        if buffer.windows(4).any(|window| window == b"\r\n\r\n") {
            return Some(());
        }
        if buffer.len() > 64 * 1024 {
            return None;
        }
    }
}
