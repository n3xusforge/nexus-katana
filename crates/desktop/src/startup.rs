//! The desktop app's startup decision — the 4 cohabitation cases of
//! the SPEC-010 table.
//!
//! | Situation at desktop launch | Plan |
//! |---|---|
//! | lock missing or dead PID | [`StartupPlan::OwnServer`]: lock created, in-process server started |
//! | live `nexus serve` (kind=serve, lock written by the CLI after its bind) | [`StartupPlan::ReuseServer`]: direct open of the **lock's port** (even ≠ 8311), **no second server** |
//! | another live desktop | [`StartupPlan::AnotherDesktop`]: single-instance already focused the existing window, we exit |
//! | locked-but-unreadable lock | [`StartupPlan::CorruptLock`]: native error panel, no data overwritten |
//!
//! Implementation details:
//!
//! - **the port comes from the lock**, written by `nexus serve` after its
//!   bind (shared [`nexus_api::lock`] implementation, used on both
//!   sides) — whatever the `--port` value;
//! - a live kind=serve lock is VALIDATED by the probe
//!   [`nexus_api::lock::nexus_answers`] before being trusted: a recycled
//!   PID or a port taken over by another service does not hijack the
//!   window; the probe is never a port source;
//! - stale lock (silent port) → the lock is taken over and ours starts;
//! - defense in depth stays the spec: SQLite WAL +
//!   `busy_timeout=5000` (SPEC-004) should two processes still access
//!   the database.
//!
//! This whole module is testable without GUI.

use std::path::{Path, PathBuf};

use nexus_api::lock::{self, LockEntry, LockKind};

/// What the startup must do, decided BEFORE any write or listen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartupPlan {
    /// Lock created/taken over then in-process server bound to `127.0.0.1:0`.
    OwnServer,
    /// A live nexus server already answers on the port written in its
    /// lock: the window opens that port directly, no second
    /// server is started.
    ReuseServer { port: u16 },
    /// Another live desktop holds the lock: single-instance already
    /// handed over the focus; this instance exits (0).
    AnotherDesktop,
    /// The lock exists but is unreadable: native error panel and
    /// exit (1) — no data overwritten.
    CorruptLock { path: PathBuf, reason: String },
}

/// Decides the startup plan from the data directory. Reads, probes and
/// writes NOTHING more: the effects (lock write, server
/// bind) are laid down by the caller once the plan is chosen.
#[must_use]
pub fn plan(data_dir: &Path) -> StartupPlan {
    let path = lock::lock_path(data_dir);
    match lock::read_lock(&path) {
        // The lock exists but does not parse: we do not explore it
        // further, we never overwrite it — native panel on the caller side.
        Err(error) => StartupPlan::CorruptLock {
            path,
            reason: error.to_string(),
        },
        Ok(Some(entry)) if entry.kind == LockKind::Desktop && lock::pid_alive(entry.pid) => {
            StartupPlan::AnotherDesktop
        }
        Ok(Some(entry)) if entry.kind == LockKind::Serve && lock::pid_alive(entry.pid) => {
            // Live kind=serve: only the LOCK's port is believed if it
            // ANSWERS like nexus — otherwise (recycled PID, port taken
            // over) the lock is stale and we take it over.
            if lock::nexus_answers(entry.port) {
                StartupPlan::ReuseServer { port: entry.port }
            } else {
                StartupPlan::OwnServer
            }
        }
        // Lock missing, dead PID, or dead desktop: no live server
        // designated by the lock → we start ours. (The CLI writes its
        // lock after the bind: a live `nexus serve` is ALWAYS
        // represented by a lock — no discovery probe.)
        Ok(_) => StartupPlan::OwnServer,
    }
}

/// The placeholder lock written BEFORE the server bind (SPEC-010 pipeline
/// order: [1] lock → [2] server): a desktop started during
/// the interval sees a live owner and exits. The real port is
/// rewritten right after the bind ([`write_with_port`]).
///
/// # Errors
/// I/O error: the caller shows the native panel and exits without
/// starting a server.
pub fn write_placeholder(data_dir: &Path, pid: u32, started_at: &str) -> std::io::Result<()> {
    lock::write_lock(
        &lock::lock_path(data_dir),
        &LockEntry {
            pid,
            port: 0,
            kind: LockKind::Desktop,
            started_at: started_at.to_string(),
        },
    )
}

/// Rewrites the lock with the real port observed after the `:0` bind.
///
/// # Errors
/// I/O error: the caller decides (the server already runs — we log
/// and continue, the PID check taking the lock back at the next
/// startup).
pub fn write_with_port(
    data_dir: &Path,
    pid: u32,
    port: u16,
    started_at: &str,
) -> std::io::Result<()> {
    lock::write_lock(
        &lock::lock_path(data_dir),
        &LockEntry {
            pid,
            port,
            kind: LockKind::Desktop,
            started_at: started_at.to_string(),
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use nexus_api::server::UiSource;

    fn write_entry(dir: &Path, entry: LockEntry) {
        lock::write_lock(&lock::lock_path(dir), &entry).expect("write lock");
    }

    fn entry(pid: u32, port: u16, kind: LockKind) -> LockEntry {
        LockEntry {
            pid,
            port,
            kind,
            started_at: "2026-12-06T12:00:00+00:00".to_string(),
        }
    }

    #[test]
    fn case_1_absent_lock_means_own_server() {
        // "absent lock or dead PID → lock created, in-process server started"
        let dir = tempfile::tempdir().expect("tempdir");
        assert_eq!(plan(dir.path()), StartupPlan::OwnServer);
    }

    #[test]
    fn case_1_dead_pid_means_own_server() {
        let dir = tempfile::tempdir().expect("tempdir");
        // PID that cannot be alive (never handed out as a PID ≠ 0).
        write_entry(dir.path(), entry(u32::MAX - 1, 1, LockKind::Serve));
        assert_eq!(plan(dir.path()), StartupPlan::OwnServer);
    }

    #[test]
    fn case_2_live_serve_lock_is_reused_without_second_server() {
        // "live nexus serve (kind=serve) → NO second server: the window
        // opens http://127.0.0.1:<lock port> directly".
        // Proof with a REAL nexus-api server on an ephemeral port, left
        // alive while `plan` (synchronous) decides: multi-thread
        // runtime → the server is polled on the workers while the test
        // queries the lock and probes the port.
        let dir = tempfile::tempdir().expect("tempdir");
        let db = tempfile::tempdir().expect("tempdir");
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("runtime");
        let db_dir = db.path().to_path_buf();
        let (server_port, handle) = runtime.block_on(async move {
            let config = nexus_api::server::ServerConfig {
                bind: std::net::IpAddr::from([127, 0, 0, 1]),
                port: 0,
                data_dir: db_dir,
                ui: UiSource::Absent,
                mirrors_dir: None,
                // SPEC-029: Intercept — the historical behavior (the API installs the ctrl-c).
                signal_policy: nexus_api::server::SignalPolicy::Intercept,
            };
            let (addr, handle) = nexus_api::server::serve(config).await.expect("serve");
            (addr.port(), handle)
        });
        assert_ne!(server_port, 8311, "ephemeral port, never the fixed one");
        // The kind=serve lock points at this server, on behalf of OUR process.
        write_entry(
            dir.path(),
            entry(std::process::id(), server_port, LockKind::Serve),
        );
        assert_eq!(
            plan(dir.path()),
            StartupPlan::ReuseServer { port: server_port },
            "a live serve lock must be reused, no second server started"
        );
        handle.abort();
    }

    #[test]
    fn reuse_follows_the_lock_port_not_a_constant() {
        // The reused port is EXACTLY the lock's — even if it has nothing
        // to do with 8311: this is the `nexus serve --port <N>` scenario
        // (here a port outside the ephemeral range to avoid any race
        // with the `:0` binds of the parallel tests).
        let chosen = (22_000..23_000)
            .find(|&port| std::net::TcpListener::bind(("127.0.0.1", port)).is_ok())
            .expect("a free non-ephemeral port must exist");
        let dir = tempfile::tempdir().expect("tempdir");
        let db = tempfile::tempdir().expect("tempdir");
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("runtime");
        let db_dir = db.path().to_path_buf();
        let started = runtime.block_on(async move {
            let config = nexus_api::server::ServerConfig {
                bind: std::net::IpAddr::from([127, 0, 0, 1]),
                port: chosen,
                data_dir: db_dir,
                ui: UiSource::Absent,
                mirrors_dir: None,
                // SPEC-029: Intercept — the historical behavior (the API installs the ctrl-c).
                signal_policy: nexus_api::server::SignalPolicy::Intercept,
            };
            nexus_api::server::serve(config).await
        });
        let Ok((addr, handle)) = started else {
            eprintln!("port {chosen} taken meanwhile: case skipped (covered by the other runs)");
            return;
        };
        assert_eq!(
            addr.port(),
            chosen,
            "the server must listen on the chosen port"
        );
        write_entry(
            dir.path(),
            entry(std::process::id(), addr.port(), LockKind::Serve),
        );
        assert_eq!(
            plan(dir.path()),
            StartupPlan::ReuseServer { port: chosen },
            "ReuseServer must follow the lock port, never a constant"
        );
        handle.abort();
    }

    #[test]
    fn no_lock_means_own_server_even_if_a_nexus_lives_elsewhere() {
        // New contract: the CLI ALWAYS writes its lock after the bind,
        // so a live server without a lock is not a designated server
        // — the desktop starts its own. No discovery probe: a nexus
        // answering somewhere WITHOUT a lock is ignored.
        let dir = tempfile::tempdir().expect("tempdir");
        let db = tempfile::tempdir().expect("tempdir");
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("runtime");
        let db_dir = db.path().to_path_buf();
        let (_port, handle) = runtime.block_on(async move {
            let config = nexus_api::server::ServerConfig {
                bind: std::net::IpAddr::from([127, 0, 0, 1]),
                port: 0,
                data_dir: db_dir,
                ui: UiSource::Absent,
                mirrors_dir: None,
                // SPEC-029: Intercept — the historical behavior (the API installs the ctrl-c).
                signal_policy: nexus_api::server::SignalPolicy::Intercept,
            };
            nexus_api::server::serve(config).await.expect("serve")
        });
        assert_eq!(
            plan(dir.path()),
            StartupPlan::OwnServer,
            "a live nexus WITHOUT its lock must not be reused (the lock is the only source of truth)"
        );
        handle.abort();
    }

    #[test]
    fn case_2_stale_serve_port_means_own_server() {
        // kind=serve lock on behalf of a live process (us) whose port
        // does NOT answer like nexus: stale lock → takeover.
        // Deterministic BY CONSTRUCTION: the port stays OURS during the
        // whole decision (listener owned by a thread that accepts and
        // closes right away — alive TCP, mute nexus), so the probe
        // cannot see a nexus there now or later: no assertion depends
        // on a port left free after closing (race observed in a gate,
        // independent of the ephemeral ranges).
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let dir = tempfile::tempdir().expect("tempdir");
        write_entry(dir.path(), entry(std::process::id(), port, LockKind::Serve));
        let acceptor = std::thread::spawn(move || {
            let _ = listener.accept();
        });
        assert_eq!(plan(dir.path()), StartupPlan::OwnServer);
        acceptor.join().expect("acceptor thread");
    }

    #[test]
    fn case_3_live_desktop_lock_means_another_desktop() {
        let dir = tempfile::tempdir().expect("tempdir");
        write_entry(
            dir.path(),
            entry(std::process::id(), 1234, LockKind::Desktop),
        );
        assert_eq!(plan(dir.path()), StartupPlan::AnotherDesktop);
    }

    #[test]
    fn case_4_unreadable_lock_means_corrupt_and_nothing_written() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = lock::lock_path(dir.path());
        std::fs::write(&path, "{\"pid\":1,\"port\":").expect("write");
        let StartupPlan::CorruptLock {
            path: reported,
            reason,
        } = plan(dir.path())
        else {
            panic!("expected CorruptLock");
        };
        assert_eq!(reported, path);
        assert!(!reason.is_empty());
        // No data clobbered: the content stayed as-is.
        assert_eq!(
            std::fs::read_to_string(&path).expect("read"),
            "{\"pid\":1,\"port\":"
        );
    }

    #[test]
    fn dead_desktop_lock_means_own_server() {
        let dir = tempfile::tempdir().expect("tempdir");
        write_entry(dir.path(), entry(u32::MAX - 1, 1, LockKind::Desktop));
        assert_eq!(plan(dir.path()), StartupPlan::OwnServer);
    }

    #[test]
    fn placeholder_then_port_rewrites_the_same_owner() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = lock::lock_path(dir.path());
        let pid = std::process::id();
        write_placeholder(dir.path(), pid, "t0").expect("placeholder");
        let first = lock::read_lock(&path).expect("read").expect("entry");
        assert_eq!(first.pid, pid);
        assert_eq!(first.port, 0);
        assert_eq!(first.kind, LockKind::Desktop);
        write_with_port(dir.path(), pid, 42424, "t1").expect("rewrite");
        let second = lock::read_lock(&path).expect("read").expect("entry");
        assert_eq!(second.port, 42424);
        assert_eq!(second.pid, pid);
    }
}
