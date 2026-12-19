//! The `<data_dir>/nexus.lock` lock file — server / desktop
//! cohabitation (SPEC-010). **Single shared implementation**: the CLI `nexus
//! serve` (which WRITES the lock after its bind, with the real port) and the
//! desktop app (which READS it to decide whether to start) both go
//! through this module — the dependency arrows of SPEC-001 (cli → api,
//! desktop → api) carry the sharing.
//!
//! Exact shape imposed by the spec:
//!
//! ```jsonc
//! { "pid": 1234, "port": 8311, "kind": "serve" | "desktop", "started_at": "…" }
//! ```
//!
//! Rules:
//!
//! - absent read → `Ok(None)` (fresh start);
//! - **unreadable** read (invalid JSON, unknown `kind`) → error: the
//!   data is NEVER overwritten (SPEC-010: "native error panel,
//!   no data overwritten");
//! - **atomic** write: temporary file in the same directory then
//!   `rename` — a concurrent reader never sees a truncated file;
//! - release: only the owner (same PID) removes the file;
//!   a corrupted lock is left untouched;
//! - `nexus serve` writes the lock AFTER the bind (real port, whatever
//!   `--port`/`--bind` says) and removes it on clean shutdown (SIGINT/SIGTERM);
//!   a brutal stop (SIGKILL, crash) leaves it in place — [`pid_alive`]
//!   invalidates it at the next start.
//!
//! This whole module is testable without a GUI (`#[cfg(test)]` below): the
//! tests cover write/read/atomicity, dead-PID detection and the
//! refusal to overwrite a corrupted lock.

use std::io::{Read as _, Write as _};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Name of the lock file, under the data directory.
pub const LOCK_FILE_NAME: &str = "nexus.lock";

/// The entry serialized in `nexus.lock` — exact fields and names of
/// SPEC-010.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LockEntry {
    /// PID of the process holding the lock (`serve` or `desktop`).
    pub pid: u32,
    /// Listen port of this process's server.
    pub port: u16,
    /// Who holds the lock.
    pub kind: LockKind,
    /// RFC 3339 timestamp of the lock acquisition (informative).
    pub started_at: String,
}

/// The lock holder: the CLI `nexus serve` (SPEC-005) or the
/// desktop app (SPEC-010, in-process server).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LockKind {
    /// `nexus serve` (fixed port 8311 by default).
    Serve,
    /// Desktop app, in-process server on an ephemeral port.
    Desktop,
}

/// Lock read error: the file exists but can NOT be
/// understood. In that case no data is overwritten (SPEC-010).
#[derive(Debug, thiserror::Error)]
#[error("nexus.lock unreadable: {0}")]
pub struct LockUnreadable(#[from] serde_json::Error);

/// The full path of the lock under `data_dir`.
#[must_use]
pub fn lock_path(data_dir: &Path) -> PathBuf {
    data_dir.join(LOCK_FILE_NAME)
}

/// An entry ready to write: given PID, port and holder,
/// `started_at` stamped with the current time (RFC 3339, nexus-api clock).
#[must_use]
pub fn entry(pid: u32, port: u16, kind: LockKind) -> LockEntry {
    LockEntry {
        pid,
        port,
        kind,
        started_at: crate::scan::rfc3339_now(),
    }
}

/// Reads the lock. `Ok(None)` = absent (fresh start); `Err` = present
/// but unreadable (invalid JSON or unknown `kind` — the "locked
/// but unreadable" case of SPEC-010, never overwritten).
///
/// # Errors
/// `LockUnreadable` if the content is not a valid `LockEntry`. Actual
/// I/O read errors collapse to `Ok(None)`:
/// a file vanishing under our feet counts as "absent".
pub fn read_lock(path: &Path) -> Result<Option<LockEntry>, LockUnreadable> {
    let content = match std::fs::read_to_string(path) {
        Ok(content) => content,
        // Absent (or ghost file mid-race) → fresh start.
        Err(_) => return Ok(None),
    };
    serde_json::from_str(&content)
        .map(Some)
        .map_err(LockUnreadable)
}

/// Writes the lock ATOMICALLY: unique temporary file in the
/// same directory (to stay on the same filesystem), `sync_all`,
/// then `rename` (atomic on POSIX and Windows). A concurrent reader never
/// sees a partial content.
///
/// # Errors
/// I/O error (directory creation, write, rename) — callers
/// then stop with their fatal error, without touching the database.
pub fn write_lock(path: &Path, entry: &LockEntry) -> std::io::Result<()> {
    // "First run" mission: the data directory may be
    // absent at first launch (the desktop writes its placeholder [1]
    // BEFORE starting the server [2]) — recursive 0700 creation, same
    // rules as the database (`nexus_core::dirs::ensure_data_dir`: an
    // existing directory keeps its permissions). A bare file name has
    // nothing to create. The error names the path AND the cause: callers
    // (CLI, desktop panels) display it as-is.
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        && let Err(source) = nexus_core::dirs::ensure_data_dir(parent)
    {
        return Err(std::io::Error::other(format!(
            "cannot create data directory {}: {source}",
            parent.display()
        )));
    }
    // Unique name per PID: two concurrent processes never overwrite the
    // same temporary; the rename decides the winner, the loser is picked
    // up by the live-PID check at the next start.
    let tmp = path.with_extension(format!("lock.tmp.{}", entry.pid));
    {
        let mut file = std::fs::File::create(&tmp)?;
        let payload = serde_json::to_string(entry).expect("LockEntry serializes");
        file.write_all(payload.as_bytes())?;
        file.write_all(b"\n")?;
        file.sync_all()?;
    }
    std::fs::rename(&tmp, path)
}

/// Releases the lock IF AND ONLY IF the recorded PID is ours: we never
/// remove the lock of another live process, nor an unreadable one
/// (no data overwritten, SPEC-010).
pub fn release_lock(path: &Path, pid: u32) {
    let Ok(Some(entry)) = read_lock(path) else {
        return;
    };
    if entry.pid == pid {
        let _ = std::fs::remove_file(path);
    }
}

/// Is the `pid` process alive? Without `unsafe` and without a new
/// dependency:
///
/// - Linux: presence of `/proc/<pid>`;
/// - other Unix (macOS): `kill -0 <pid>` (exit 0) — a live process
///   from ANOTHER user answers EPERM (exit ≠ 0) and reads as dead:
///   an accepted gap, documented, in a single-user local app;
/// - Windows: `tasklist /FI "PID eq <pid>"` finds the line.
///
/// PID recycling (another process reuses the number) is handled
/// caller-side by the port HTTP probe ([`nexus_answers`]).
#[must_use]
pub fn pid_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    #[cfg(target_os = "linux")]
    {
        Path::new(&format!("/proc/{pid}")).exists()
    }
    #[cfg(all(unix, not(target_os = "linux")))]
    {
        std::process::Command::new("kill")
            .arg("-0")
            .arg(pid.to_string())
            .status()
            .is_ok_and(|status| status.success())
    }
    #[cfg(windows)]
    {
        std::process::Command::new("tasklist")
            .args(["/FI", &format!("PID eq {pid}"), "/NH"])
            .output()
            .map(|output| String::from_utf8_lossy(&output.stdout).contains(&pid.to_string()))
            .unwrap_or(false)
    }
}

/// Is anything listening on `127.0.0.1:port`? Short connect_timeout
/// on loopback: immediate refusal when nothing listens.
#[must_use]
pub fn port_accepts_tcp(port: u16) -> bool {
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    TcpStream::connect_timeout(&address, Duration::from_millis(300)).is_ok()
}

/// Does the port answer like a **nexus** server? Raw HTTP probe (no
/// dependency): `GET /api/summary` with the loopback `Host`
/// header (the SPEC-005 anti DNS-rebinding guard refuses it otherwise);
/// the answer must be `200` and carry the `totals` key of the `Summary` DTO.
/// Used to VALIDATE the port recorded in a live lock (the desktop only
/// navigates to a port that answers like nexus) — never as the source
/// of the port: it comes from the lock file, written by the holder after its
/// bind.
#[must_use]
pub fn nexus_answers(port: u16) -> bool {
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let Ok(mut stream) = TcpStream::connect_timeout(&address, Duration::from_millis(300)) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
    let request =
        format!("GET /api/summary HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n");
    if std::io::Write::write_all(&mut stream, request.as_bytes()).is_err() {
        return false;
    }
    let mut response = Vec::new();
    // Read cap: the probe does not need the full body.
    let _ = std::io::Read::take(&mut stream, 64 * 1024).read_to_end(&mut response);
    let text = String::from_utf8_lossy(&response);
    let Some(status) = text.lines().next() else {
        return false;
    };
    status.contains(" 200 ") && text.contains("\"totals\"")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_entry(pid: u32, port: u16, kind: LockKind) -> LockEntry {
        LockEntry {
            pid,
            port,
            kind,
            started_at: "2026-12-06T12:00:00+00:00".to_string(),
        }
    }

    #[test]
    fn write_then_read_round_trips() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = lock_path(dir.path());
        let expected = test_entry(4242, 8311, LockKind::Serve);
        write_lock(&path, &expected).expect("write");
        assert_eq!(read_lock(&path).expect("read"), Some(expected));
    }

    #[test]
    fn write_lock_creates_a_missing_data_dir_at_0700() {
        // "first run" mission: the desktop writes its placeholder
        // BEFORE any server start — the directory must exist (created
        // recursively at 0700) when the lock write succeeds.
        let root = tempfile::tempdir().expect("tempdir");
        let dir = root.path().join("first-run/nested");
        let path = lock_path(&dir);
        write_lock(&path, &test_entry(1, 1, LockKind::Desktop)).expect("write");
        assert_eq!(read_lock(&path).expect("read").expect("entry").pid, 1);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&dir)
                .expect("metadata")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o700, "directory created by the lock write: 0700");
        }
    }

    #[test]
    fn write_lock_names_the_dir_and_the_cause_when_creation_fails() {
        // Deterministic on every account (root included): the targeted
        // parent is a FILE — the error must name the path AND the cause.
        let root = tempfile::tempdir().expect("tempdir");
        let occupant = root.path().join("occupant");
        std::fs::write(&occupant, b"not a directory").expect("write");
        let error = write_lock(
            &lock_path(&occupant.join("child")),
            &test_entry(1, 1, LockKind::Serve),
        )
        .expect_err("creation must fail");
        let text = error.to_string();
        assert!(text.contains("cannot create data directory"), "{text}");
        assert!(
            text.contains(&occupant.display().to_string()),
            "the path is named: {text}"
        );
    }

    #[test]
    fn written_form_matches_the_spec_shape() {
        // The four exact keys of the spec, in declaration order
        // ({ pid, port, kind, started_at }) — checked on the raw
        // string: going through serde_json::Value would sort the keys
        // (BTreeMap) and hide the real order of the file.
        let dir = tempfile::tempdir().expect("tempdir");
        let path = lock_path(dir.path());
        write_lock(&path, &test_entry(7, 5000, LockKind::Desktop)).expect("write");
        let content = std::fs::read_to_string(&path).expect("read");
        let positions: Vec<usize> = ["\"pid\"", "\"port\"", "\"kind\"", "\"started_at\""]
            .iter()
            .map(|key| {
                content
                    .find(key)
                    .unwrap_or_else(|| panic!("key {key} missing from {content:?}"))
            })
            .collect();
        let mut sorted = positions.clone();
        sorted.sort_unstable();
        assert_eq!(positions, sorted, "declaration order required: {content:?}");
        let value: serde_json::Value = serde_json::from_str(&content).expect("json");
        assert_eq!(value["pid"], 7);
        assert_eq!(value["port"], 5000);
        assert_eq!(value["kind"], "desktop");
    }

    #[test]
    fn entry_helper_stamps_the_current_time() {
        let stamp = crate::scan::rfc3339_now();
        let stamped = entry(1, 1, LockKind::Serve);
        assert_eq!(stamped.pid, 1);
        assert_eq!(stamped.port, 1);
        assert_eq!(stamped.kind, LockKind::Serve);
        assert!(
            !stamped.started_at.is_empty() && stamped.started_at >= stamp,
            "started_at must be stamped by the shared helper, got {:?} (now {stamp:?})",
            stamped.started_at
        );
    }

    #[test]
    fn absent_lock_reads_as_none() {
        let dir = tempfile::tempdir().expect("tempdir");
        assert_eq!(read_lock(&lock_path(dir.path())).expect("read"), None);
    }

    #[test]
    fn atomic_write_leaves_no_temporary_behind() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = lock_path(dir.path());
        write_lock(&path, &test_entry(1, 1, LockKind::Desktop)).expect("write");
        // The complete content (atomic rename) and no .tmp leftover.
        assert!(read_lock(&path).expect("read").is_some());
        let leftovers: Vec<_> = std::fs::read_dir(dir.path())
            .expect("dir")
            .filter_map(Result::ok)
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(leftovers, vec![LOCK_FILE_NAME.to_string()]);
    }

    #[test]
    fn unreadable_lock_is_refused_and_never_overwritten() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = lock_path(dir.path());
        for garbage in ["", "{", "{\"pid\":", "not json at all"] {
            std::fs::write(&path, garbage).expect("write garbage");
            assert!(
                read_lock(&path).is_err(),
                "garbage {garbage:?} must be reported unreadable"
            );
            // Release does NOT touch an unreadable lock.
            release_lock(&path, std::process::id());
            assert!(path.exists(), "unreadable lock must stay untouched");
        }
    }

    #[test]
    fn unknown_kind_is_unreadable_too() {
        // A readable lock with an unknown kind (future version?) must
        // not be understood nor overwritten: the "unreadable" case of SPEC-010.
        let dir = tempfile::tempdir().expect("tempdir");
        let path = lock_path(dir.path());
        std::fs::write(
            &path,
            r#"{"pid":1,"port":1,"kind":"warp","started_at":"x"}"#,
        )
        .expect("write");
        assert!(read_lock(&path).is_err());
    }

    #[test]
    fn release_only_removes_our_own_pid() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = lock_path(dir.path());
        write_lock(&path, &test_entry(999_999, 1, LockKind::Desktop)).expect("write");
        release_lock(&path, std::process::id());
        assert!(path.exists(), "someone else's lock must survive");
        release_lock(&path, 999_999);
        assert!(!path.exists(), "our own lock must be removed");
    }

    #[test]
    fn live_process_is_detected_alive() {
        let mut child = std::process::Command::new("sleep")
            .arg("30")
            .spawn()
            .expect("spawn sleep");
        let pid = child.id();
        assert!(pid_alive(pid), "a live child must be seen alive");
        child.kill().expect("kill");
        child.wait().expect("wait");
        assert!(!pid_alive(pid), "a reaped dead child must be seen dead");
    }

    #[test]
    fn pid_zero_and_garbage_are_not_alive() {
        assert!(!pid_alive(0));
        assert!(!pid_alive(u32::MAX - 1));
    }

    #[test]
    fn port_listening_is_detected() {
        // POSITIVE case only: an open listener → the TCP probe answers.
        // The negation (closed port → no answer) is NOT tested here:
        // between closing a listener and the connect, another process
        // of the machine can take the port back (race observed in gate,
        // independent of the ephemeral ranges) — the negation brings nothing
        // (`port_accepts_tcp` is a `connect_timeout().is_ok()`) and is
        // not deterministic on a shared machine. The refusal of a port that
        // REQUIRES validation (a lock candidate) is covered
        // deterministically by `probe_rejects_a_port_that_does_not_speak_nexus`.
        let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("bind");
        let port = listener.local_addr().expect("addr").port();
        assert!(port_accepts_tcp(port), "open listener must answer TCP");
    }

    #[test]
    fn probe_rejects_a_port_that_does_not_speak_nexus() {
        // Deterministic BY CONSTRUCTION: the port stays OURS during
        // the whole probe — listener owned by a thread that accepts the
        // connection and closes it right away (live TCP, mute nexus → EOF
        // on the probe side). No assumption on the ephemeral ranges nor on
        // the machine; no assertion after closing (the port can be
        // taken over by anyone as soon as we let it go).
        let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let acceptor = std::thread::spawn(move || {
            let _ = listener.accept();
        });
        assert!(
            !nexus_answers(port),
            "a live TCP port that is not nexus must fail the probe"
        );
        acceptor.join().expect("acceptor thread");
    }
}
