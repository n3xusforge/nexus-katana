//! The in-process server as seen by the desktop (SPEC-010, pipeline step
//! [2]): composition of `nexus_api::server::serve` — **no
//! business logic in this crate** — on `127.0.0.1:0` (EPHEMERAL port), the
//! SPEC-005 `Host` guard remaining nexus-api's, unchanged.
//!
//! The path resolutions are parameterized PURE functions (the
//! wrappers read the environment; in edition 2024, `env::set_var` is
//! `unsafe` — forbidden here — so tests never mutate the env).

use std::ffi::OsStr;
use std::net::IpAddr;
use std::path::{Path, PathBuf};

/// The standard per-OS data directory (SPEC-010: "the SQLite database is
/// the same … so web and desktop see the same projects"):
/// `~/.local/share/nexus-katana` on Linux, `~/Library/Application
/// Support/nexus-katana` on macOS, `%LOCALAPPDATA%\nexus-katana` on
/// Windows — the same root as the GitHub cache (SPEC-008/014), i.e.
/// `<data_dir>/nexus.db`, `<data_dir>/nexus.lock`, `<data_dir>/mirrors/`.
/// Explicit override via `NEXUS_DATA_DIR` (tests, profiles).
#[must_use]
pub fn data_dir() -> PathBuf {
    data_dir_with(std::env::var_os("NEXUS_DATA_DIR").as_deref())
}

/// [`data_dir`] pure: `override_dir` = the optional value of
/// `NEXUS_DATA_DIR`, otherwise the OS root `nexus-katana`.
#[must_use]
pub fn data_dir_with(override_dir: Option<&OsStr>) -> PathBuf {
    override_dir
        .map(PathBuf::from)
        .unwrap_or_else(nexus_core::sources::github::MirrorManager::default_root)
}

/// Resolves the `ui/dist` directory to serve by the in-process server. The
/// SPA is NOT served from Tauri's frontendDist: it lives on disk
/// (the web does not change, SPEC-010), served by nexus-api as for
/// `nexus serve`. DISK resolution chain (unchanged, SPEC-010):
///
/// 1. `NEXUS_UI_DIST` (explicit override, documented in the README);
/// 2. `<cwd>/ui/dist` (launch from the repo root);
/// 3. `<cwd>/../../ui/dist` (launch from `crates/desktop`, the UI
///    living at the repo root);
/// 4. binary neighbors (`<exe_dir>/ui/dist`, `<exe_dir>/../ui/dist`,
///    `<exe_dir>/../../ui/dist`) for dev layouts (`target/debug` →
///    repo root) and packaged ones (SPEC-011 will specify `resource_dir`).
///
/// SPEC-016: when THIS chain returns `None` (packaged binary — the
/// AppImage carries no `ui/dist` on disk), nexus-api's EMBEDDED UI takes
/// over as last resort ([`start_in_process`]) — the window never shows an
/// avoidable "UI absent" again.
#[must_use]
pub fn resolve_ui_dist() -> Option<PathBuf> {
    resolve_ui_dist_with(
        std::env::var_os("NEXUS_UI_DIST")
            .map(PathBuf::from)
            .as_deref(),
        std::env::current_dir().ok().as_deref(),
        std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(Path::to_path_buf))
            .as_deref(),
    )
}

/// [`resolve_ui_dist`] pure: first candidates containing an
/// `index.html`, among the override, the current directory and the
/// binary's neighbors (`None` = no known current dir/exe).
#[must_use]
pub fn resolve_ui_dist_with(
    override_dir: Option<&Path>,
    cwd: Option<&Path>,
    exe_dir: Option<&Path>,
) -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(dir) = override_dir {
        candidates.push(dir.to_path_buf());
    }
    if let Some(dir) = cwd {
        candidates.push(dir.join("ui/dist"));
        candidates.push(dir.join("../../ui/dist"));
    }
    if let Some(dir) = exe_dir {
        candidates.push(dir.join("ui/dist"));
        candidates.push(dir.join("../ui/dist"));
        candidates.push(dir.join("../../ui/dist"));
    }
    candidates
        .into_iter()
        .find(|dir| dir.join("index.html").is_file())
}

/// Configures the in-process server: loopback bind, port `0`
/// (ephemeral), database and UI under the data directory, GitHub cache by
/// default (same root — SPEC-008/014). The data directory is created when
/// needed (sqlite `create_if_missing` does not create the parents):
/// recursive, 0700 on Unix, a preexisting directory keeps its permissions
/// ([`nexus_core::dirs::ensure_data_dir`], "first
/// run" mission — `Store::open` would redo it, but the nominative error
/// must exist as early as this entry point).
///
/// # Errors
/// The `Result` is `nexus_api::server::serve_with_shutdown`'s
/// (data directory creation
/// failure — the error names the path and the cause —,
/// database open or listen failure): the caller shows the native
/// panel with the message and the data directory path.
pub async fn start_in_process(
    data_dir: &Path,
) -> std::io::Result<(
    std::net::SocketAddr,
    tokio::task::JoinHandle<()>,
    nexus_api::server::Shutdown,
)> {
    if let Err(source) = nexus_core::dirs::ensure_data_dir(data_dir) {
        return Err(std::io::Error::other(format!(
            "cannot create data directory {}: {source}",
            data_dir.display()
        )));
    }
    // SPEC-029: the desktop's shutdown signal is INJECTED (the handle
    // comes back to `bring_up`, stored in `DesktopRuntime`) — the
    // in-process server installs NO signal ITSELF (`Delegate`, contract 4):
    // SIGINT, SIGTERM and window close follow the desktop's SINGLE path,
    // never the API's.
    let shutdown = nexus_api::server::Shutdown::new();
    let config = nexus_api::server::ServerConfig {
        // SPEC-005: loopback only — never anything else.
        bind: IpAddr::from([127, 0, 0, 1]),
        // SPEC-010: EPHEMERAL port, no conflict, no documented port.
        port: 0,
        data_dir: data_dir.to_path_buf(),
        // SPEC-016: the documented DISK chain above first (the
        // result of `resolve_ui_dist` — 0 or 1 candidate already validated),
        // nexus-api's embedded as ULTIMATE resort, the clear message
        // last. Mechanism shared with the CLI (decision 4).
        ui: nexus_api::server::resolve_ui_source_with(
            resolve_ui_dist(),
            nexus_api::server::ui_embedded_available(),
        ),
        // `None`: `nexus_api::server::cache_dir()` (NEXUS_CACHE_DIR
        // otherwise the OS root) — consistent with `data_dir()` by default.
        mirrors_dir: None,
        // SPEC-029: `Delegate` — the desktop owns its life cycle.
        signal_policy: nexus_api::server::SignalPolicy::Delegate,
    };
    let (addr, task) = nexus_api::server::serve_with_shutdown(config, shutdown.clone()).await?;
    Ok((addr, task, shutdown))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_dir_defaults_to_the_os_standard_root() {
        let dir = data_dir_with(None);
        assert!(
            dir.ends_with("nexus-katana"),
            "unexpected data dir: {}",
            dir.display()
        );
        // The same directory as the default cache: web and desktop see
        // the same data (SPEC-010).
        assert_eq!(
            dir,
            nexus_core::sources::github::MirrorManager::default_root()
        );
    }

    #[test]
    fn data_dir_override_is_honored() {
        let dir = data_dir_with(Some(std::ffi::OsStr::new("/tmp/nexus-test-data")));
        assert_eq!(dir, PathBuf::from("/tmp/nexus-test-data"));
    }

    #[tokio::test]
    async fn start_in_process_creates_a_missing_data_dir_at_0700() {
        // "First run" mission (SPEC-010, desktop side): the in-process
        // server must start on an ABSENT data dir — created recursively
        // with 0700, database written, never an
        // "unable to open database file".
        let root = tempfile::tempdir().expect("tempdir");
        let dir = root.path().join("first-run/nested");
        let (addr, handle, _shutdown) = start_in_process(&dir).await.expect("serve");
        assert_ne!(addr.port(), 0, "ephemeral port observed");
        assert!(
            dir.join("nexus.db").exists(),
            "database created under {dir:?}"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&dir)
                .expect("metadata")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o700, "desktop data dir with 0700");
        }
        handle.abort();
    }

    #[tokio::test]
    async fn start_in_process_names_the_dir_when_creation_fails() {
        // Deterministic on every account (root included): the targeted
        // parent is a FILE — the error names the directory AND the
        // cause (the native panel displays it, SPEC-010).
        let root = tempfile::tempdir().expect("tempdir");
        let occupant = root.path().join("occupant");
        std::fs::write(&occupant, b"not a directory").expect("write");
        let error = start_in_process(&occupant.join("child"))
            .await
            .expect_err("creation must fail");
        let text = error.to_string();
        assert!(text.contains("cannot create data directory"), "{text}");
        assert!(text.contains(&occupant.display().to_string()), "{text}");
    }

    #[test]
    fn ui_dist_override_wins_when_index_html_exists() {
        let root = tempfile::tempdir().expect("tempdir");
        let dist = root.path().join("custom-dist");
        std::fs::create_dir_all(&dist).expect("mkdir");
        std::fs::write(dist.join("index.html"), "<html></html>").expect("write");
        let resolved = resolve_ui_dist_with(Some(&dist), None, None);
        assert_eq!(resolved.as_deref(), Some(dist.as_path()));
    }

    #[test]
    fn ui_dist_override_ignored_without_index_html() {
        let root = tempfile::tempdir().expect("tempdir");
        let empty = root.path().join("empty");
        std::fs::create_dir_all(&empty).expect("mkdir");
        assert_eq!(resolve_ui_dist_with(Some(&empty), None, None), None);
    }

    #[test]
    fn ui_dist_found_next_to_cwd_layout() {
        // Repo layout: cwd = crates/desktop → ../ui/dist.
        let root = tempfile::tempdir().expect("tempdir");
        let ui_dist = root.path().join("ui/dist");
        std::fs::create_dir_all(&ui_dist).expect("mkdir");
        std::fs::write(ui_dist.join("index.html"), "<html></html>").expect("write");
        let cwd = root.path().join("crates/desktop");
        std::fs::create_dir_all(&cwd).expect("mkdir");
        let resolved = resolve_ui_dist_with(None, Some(&cwd), None)
            .expect("ui/dist must be found via the cwd layout");
        assert_eq!(
            std::fs::canonicalize(&resolved).expect("canonicalize"),
            std::fs::canonicalize(&ui_dist).expect("canonicalize"),
            "the resolved path must be the repo's ui/dist"
        );
    }

    #[test]
    fn ui_dist_found_next_to_the_binary() {
        let root = tempfile::tempdir().expect("tempdir");
        let ui_dist = root.path().join("ui/dist");
        std::fs::create_dir_all(&ui_dist).expect("mkdir");
        std::fs::write(ui_dist.join("index.html"), "<html></html>").expect("write");
        let exe_dir = root.path().join("bin");
        std::fs::create_dir_all(&exe_dir).expect("mkdir");
        let resolved = resolve_ui_dist_with(None, None, Some(&exe_dir))
            .expect("ui/dist must be found next to the binary");
        assert_eq!(
            std::fs::canonicalize(&resolved).expect("canonicalize"),
            std::fs::canonicalize(&ui_dist).expect("canonicalize"),
            "the resolved path must be the bundled ui/dist"
        );
    }

    #[test]
    fn ui_dist_none_when_nothing_matches() {
        let root = tempfile::tempdir().expect("tempdir");
        assert_eq!(resolve_ui_dist_with(None, Some(root.path()), None), None);
    }

    // -------------------------------------------------------------------
    // SPEC-016 — the embedded table as the ULTIMATE resort of the
    // desktop resolution: disk (SPEC-010 chain above) > embedded table
    // > message. The composition lives in `resolve_ui_source_with`
    // (nexus-api), the same as the CLI — tested by injection, never
    // against the real table (dependent on the ui/dist state at
    // compilation).
    // -------------------------------------------------------------------
    #[test]
    fn embedded_table_is_the_last_resort_of_the_desktop_chain() {
        use nexus_api::server::{UiSource, resolve_ui_source_with};
        let root = tempfile::tempdir().expect("tempdir");
        // No disk found (packaged AppImage case):
        assert_eq!(resolve_ui_dist_with(None, Some(root.path()), None), None);
        // … the table takes over, else the message.
        assert_eq!(
            resolve_ui_source_with(None::<std::path::PathBuf>, true),
            UiSource::Embedded,
            "no disk + table → embedded (§4 latent default closed)"
        );
        assert_eq!(
            resolve_ui_source_with(None::<std::path::PathBuf>, false),
            UiSource::Absent
        );
        // A disk found by the SPEC-010 chain always wins.
        let dist = root.path().join("ui/dist");
        std::fs::create_dir_all(&dist).expect("mkdir");
        std::fs::write(dist.join("index.html"), b"<html></html>").expect("write");
        let disk = resolve_ui_dist_with(None, Some(root.path()), None);
        assert!(
            matches!(resolve_ui_source_with(disk, true), UiSource::Disk(_)),
            "the disk keeps priority (decision 2)"
        );
    }
}
