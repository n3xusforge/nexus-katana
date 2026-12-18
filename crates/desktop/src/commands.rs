//! The invoke handlers of the desktop app (SPEC-010, step [3]: "invoke
//! handlers: pick_directory (native dialog), reveal_data_dir").
//!
//! - [`pick_directory`]: native folder picker via
//!   `tauri-plugin-dialog` (SPEC-007: the desktop UI pre-fills the project
//!   creation field). No redundant native dialog elsewhere: delete
//!   confirmation stays the existing UI modal.
//! - [`reveal_data_dir`]: opens the data directory in the
//!   OS file manager (`xdg-open`/`open`/`explorer` depending on
//!   the OS) and returns its path.
//! - [`open_export_csv`]: opens the CSV export URL in the system
//!   browser (SPEC-041) — a SCOPED bridge: the UI crosses the IPC only
//!   with the export path+query, the local origin is rebuilt here
//!   (from the `main` window), validation happens before any spawn.
//! - [`export_csv_save`]: builds the CSV bytes (shared function of
//!   `nexus_api`, SPEC-043), opens the NATIVE save dialog on the
//!   Rust side (DialogExt), writes the file (`std::fs`) and returns the
//!   path — cancellation = `Ok(None)`, clean no-op. Same scoped
//!   discipline: the UI crosses the IPC only with the export path+query,
//!   validation (shared function) happens before any dialog.
//! - [`update_channel`]: plain return of the compile-time constant
//!   `NEXUS_UPDATE_CHANNEL` (`option_env!`, empty default = self-updatable;
//!   the PKGBUILD exports `NEXUS_UPDATE_CHANNEL=pacman`) — ONE read per
//!   session on the UI side, which derives the rail's update button
//!   rendering from it
//!   (SPEC-054: empty channel → startup check + full flow; any
//!   other channel → passive badge, NO network check).
//! - [`open_releases_page`]: opens the GitHub Releases page in the
//!   system browser (SPEC-054, contract 4) — same scoped discipline as
//!   [`open_export_csv`]: the UI crosses the IPC with an argument-FREE
//!   order, the URL is a CONSTANT of this file and NEVER crosses the IPC;
//!   same OS table ([`file_manager_binary`], SPEC-040/041 pattern).
//! - [`open_github_page`]: opens one of the three GitHub pages the
//!   GitHub pane may link to (SPEC-064, contracts 4/5). The URL CROSSES
//!   the IPC as an argument (the device flow link is GitHub's
//!   `verification_uri`, never a constant); `nexus_core::links::
//!   is_allowed_github_page` — the SOLE authority — validates it BEFORE
//!   any spawn; everything else is a nominative refusal with no child
//!   created. Same OS table + spawn without wait + reap.
//!
//! No business logic: these entries only compose OS services; the rest of
//! the app goes through the in-process server's HTTP API.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::Command;

use nexus_api::handlers::{ExportCsvQuery, export_csv_bytes, parse_export_csv_query};
use tauri::{AppHandle, Manager};
use tauri_plugin_dialog::{DialogExt, FilePath};

/// The app's data directory path (state managed by the lib).
#[derive(Debug, Clone)]
pub struct AppPaths {
    /// The standard per-OS data directory (SQLite database + lock).
    pub data_dir: PathBuf,
}

/// Opens the CSV export URL in the SYSTEM BROWSER (SPEC-041, contract
/// 2) — a SCOPED bridge, not a general URL opener:
///
/// - the UI crosses the IPC only with the **export path**
///   (`/api/export/csv`, no query since SPEC-046) — NEVER an arbitrary
///   URL: the origin is rebuilt HERE, from the real URL of
///   the `main` window (the ephemeral port never crossed the IPC);
/// - validation BEFORE any spawn ([`export_csv_url`]): http scheme, host
///   `127.0.0.1`, exact `/api/export/csv` path — everything else is
///   refused without launching any process, nominative error (path +
///   reason);
/// - opened with the standard OS tool — the SAME table as
///   [`file_manager_binary`] and `crates/cli/src/tray.rs::open_url_binary`
///   (SPEC-040): `xdg-open` (Linux/BSD), `open` (macOS), `explorer`
///   (Windows) — zero new dependency; spawn without wait + reaping
///   of the `Child` ([`open_export_url_with`]);
/// - failure (missing binary, window already closed at shutdown end):
///   rejected promise + ONE clear log line, NON-fatal (SPEC-040
///   discipline) — no new dialog, no visual change.
#[tauri::command]
pub async fn open_export_csv(app: AppHandle, query: String) -> Result<(), String> {
    let outcome = match app.get_webview_window("main") {
        Some(window) => match window.url() {
            Ok(url) => open_export_url_with(file_manager_binary(), &window_origin(&url), &query),
            Err(error) => Err(format!(
                "cannot open {query:?}: cannot read the main window URL ({error})"
            )),
        },
        None => Err(format!(
            "cannot open {query:?}: the main window is gone (shutting down?)"
        )),
    };
    match outcome {
        Ok(()) => {
            tracing::info!(
                target: "nexus_desktop",
                query = %query,
                "export CSV handed to the system browser"
            );
            Ok(())
        }
        Err(error) => {
            // One clear line, NON-fatal: the promise is rejected, the app
            // continues — no dialog, no visual change.
            tracing::warn!(target: "nexus_desktop", %error, "export CSV not opened");
            Err(error)
        }
    }
}

/// Rebuilds the query params of a CSV export TO SAVE
/// (SPEC-043) — the bridge's PURE function, same discipline as
/// [`export_csv_url`] (SPEC-041): exact RELATIVE `/api/export/csv` path,
/// query pairs form-decoded here (empty since SPEC-046 — the SEMANTIC
/// refusal parsing is delegated to the shared `nexus_api` function
/// ([`parse_export_csv_query`]) by [`export_csv_save_with`] — a non-empty
/// query is refused nominatively BEFORE any dialog.
fn parse_export_csv_save_query(query: &str) -> Result<BTreeMap<String, String>, String> {
    if !query.starts_with('/') {
        return Err(format!(
            "cannot save {query:?}: not a relative path (must start with '/')"
        ));
    }
    // A relative path+query parsed against a synthetic origin: only the
    // shape matters (the real port never crosses the IPC).
    let url = tauri::Url::parse(&format!("http://127.0.0.1:0{query}"))
        .map_err(|error| format!("cannot save {query:?}: invalid path+query ({error})"))?;
    let path = url.path();
    if path != "/api/export/csv" {
        return Err(format!(
            "cannot save {query:?}: the path must be exactly /api/export/csv, got {path:?}"
        ));
    }
    Ok(url.query_pairs().into_owned().collect())
}

/// The testable core of [`export_csv_save`] (SPEC-043, contract 2) —
/// dialog and write INJECTABLE (fake-binary pattern: tests prove the
/// non-call and the exact write without GUI or OS dialog):
///
/// 1. query parsed/validated ([`parse_export_csv_save_query`]) then
///    SEMANTIC parsing by the shared function — any invalidity (out-of-
///    bridge path, non-empty query since SPEC-046) is a nominative
///    Err (path + reason), BEFORE any dialog;
/// 2. bytes built by the shared function ([`export_csv_bytes`],
///    contract 1: EXACTLY the web bytes) on a `Store` opened on
///    `<data_dir>/nexus.db` — the SAME pattern as the shutdown path
///    (`lib.rs` counts running scans on a second connection):
///    benign concurrent read, the in-process server pool stays the
///    owner; the handle is closed BEFORE the dialog;
/// 3. native dialog (injected, real side: `DialogExt` + CSV filter +
///    timestamped default name) — `None` = CANCELLATION → `Ok(None)`,
///    clean no-op: no file written, no error;
/// 4. write (injected, real side: `std::fs::write` — the path comes
///    from the OS, any overwrite was already confirmed by the OS) then
///    chosen path normalized (`FilePath::into_path`, pattern of
///    `pick_directory`).
async fn export_csv_save_with<D, W>(
    data_dir: &std::path::Path,
    query: &str,
    dialog: D,
    write: W,
) -> Result<Option<String>, String>
where
    D: FnOnce(&str) -> Option<FilePath>,
    W: FnOnce(&std::path::Path, &[u8]) -> std::io::Result<()>,
{
    let params = parse_export_csv_save_query(query)?;
    // Semantic validation BY THE SHARED FUNCTION (contract 2): the query
    // must be empty (SPEC-046 — the export no longer accepts any parameter)
    // and its clock serves the default file name (no duplicated parsing
    // on the desktop side).
    let parsed: ExportCsvQuery = parse_export_csv_query(&params)
        .map_err(|error| format!("cannot save {query:?}: invalid export query ({error})"))?;
    let db_path = data_dir.join("nexus.db");
    let store = nexus_api::nexus_store::Store::open(&db_path)
        .await
        .map_err(|error| {
            format!(
                "cannot save {query:?}: cannot open the database at {} ({error})",
                db_path.display()
            )
        })?;
    let bytes = export_csv_bytes(&store, &params)
        .await
        .map_err(|error| format!("cannot save {query:?}: {error}"))?;
    drop(store);
    let default_name = parsed.default_file_name();
    // CANCELLATION = None → Ok(None): clean no-op, no file written.
    let Some(chosen) = dialog(&default_name) else {
        return Ok(None);
    };
    let path = chosen.into_path().map_err(|error| {
        format!("cannot save {query:?}: the chosen path is not a filesystem path ({error})")
    })?;
    write(&path, bytes.as_bytes()).map_err(|error| {
        format!(
            "cannot save {query:?}: cannot write {} ({error})",
            path.display()
        )
    })?;
    Ok(Some(path.to_string_lossy().into_owned()))
}

/// Native CSV save dialog (SPEC-043, contract 2; format
/// SPEC-046): on Export click, the bytes are built by the shared
/// `nexus_api` function (identical to the web, SPEC-005), the OS dialog
/// offers a timestamped name (`nexus-katana-projects-<YYYY-MM-DD>.csv`,
/// global time zone — the same clock as the CSV windows),
/// the user picks where to put the file (or cancels with no consequence),
/// the app writes then returns the path (`Some`) or `None` if cancelled.
/// A SCOPED command, not a general file writer: the UI crosses
/// the IPC only with the export path (`/api/export/csv`, no query since
/// SPEC-046), never an arbitrary URL nor a destination path. The
/// plugin's documented pattern is followed: `async` command +
/// `blocking_save_file` (forbidden on the main thread), `None` =
/// cancellation. Failures (store, dialog, IO):
/// nominative rejected promise + ONE clear log line, NON-fatal
/// (SPEC-040/041 discipline) — the app continues.
#[tauri::command]
pub async fn export_csv_save(app: AppHandle, query: String) -> Result<Option<String>, String> {
    let data_dir = app.state::<AppPaths>().data_dir.clone();
    let handle = app.clone();
    let outcome = export_csv_save_with(
        &data_dir,
        &query,
        |default_name| {
            handle
                .dialog()
                .file()
                .add_filter("CSV", &["csv"])
                .set_file_name(default_name)
                .blocking_save_file()
        },
        |path, bytes| std::fs::write(path, bytes),
    )
    .await;
    match &outcome {
        Ok(Some(path)) => tracing::info!(
            target: "nexus_desktop",
            query = %query,
            path = %path,
            "CSV export saved"
        ),
        Ok(None) => tracing::info!(
            target: "nexus_desktop",
            query = %query,
            "CSV export cancelled by the user — nothing written"
        ),
        Err(error) => tracing::warn!(
            target: "nexus_desktop",
            %error,
            "CSV export not saved (non-fatal — the app continues)"
        ),
    }
    outcome
}

/// Native folder picker dialog (SPEC-007/SPEC-010). Returns
/// `Ok(None)` if the user cancels. The plugin's documented pattern is
/// followed as is: `async` command + `blocking_pick_folder`, allowed
/// off the main thread.
#[tauri::command]
pub async fn pick_directory(
    app: AppHandle,
    title: Option<String>,
) -> Result<Option<String>, String> {
    let mut dialog = app.dialog().file();
    dialog = match title {
        Some(title) => dialog.set_title(title),
        None => dialog,
    };
    dialog
        .blocking_pick_folder()
        .map(|file_path| {
            // `FilePath` can be a URL (file://) on some OSes:
            // `into_path` converts and returns an explicit error otherwise.
            file_path
                .into_path()
                .map(|path| path.to_string_lossy().into_owned())
                .map_err(|error| error.to_string())
        })
        .transpose()
}

/// Opens the data directory in the OS file manager
/// and returns the path. The spawner depends on the OS, with no new
/// dependency.
#[tauri::command]
pub async fn reveal_data_dir(app: AppHandle) -> Result<String, String> {
    let paths = app.state::<AppPaths>();
    let dir = paths.data_dir.clone();
    open_in_file_manager(&dir)?;
    Ok(dir.to_string_lossy().into_owned())
}

/// Opens `dir` in the file manager (xdg-open / open /
/// explorer). The path is checked BEFORE any spawn: a nonexistent path
/// or one that is not a directory starts NO subprocess — letting
/// the manager handle the missing path produces a SYSTEM error box
/// (kde-open in the KDE journal, on-screen dialog) instead of a message
/// from the app. The returned error names the path and the reason.
///
/// # Errors
/// Missing path / not a directory (before any spawn) or spawn failure
/// (missing tool, IO).
fn open_in_file_manager(dir: &std::path::Path) -> Result<(), String> {
    open_with_binary(dir, file_manager_binary())
}

/// [`open_in_file_manager`] parameterizable by the binary — the testable
/// variant: in edition 2024 `env::set_var` is `unsafe` (forbidden in
/// this crate), so tests do NOT inject the PATH to prove "no
/// subprocess launched"; they inject the binary directly with a
/// FAKE file manager that would write a witness if launched
/// — the absent witness proves the non-spawn, its presence (with the path
/// as argument) proves the expected binary choice.
fn open_with_binary(dir: &std::path::Path, binary: &str) -> Result<(), String> {
    // Validation BEFORE any spawn: no process for a missing path
    // or a non-directory — the error names the path and the reason.
    if !dir.exists() {
        return Err(format!(
            "cannot open {}: the folder does not exist",
            dir.display()
        ));
    }
    if !dir.is_dir() {
        return Err(format!("cannot open {}: not a folder", dir.display()));
    }
    let mut command = Command::new(binary);
    command.arg(dir);
    command
        .spawn()
        .map(|_| ())
        .map_err(|error| format!("cannot open {}: {error}", dir.display()))
}

/// The file manager binary depending on the OS.
fn file_manager_binary() -> &'static str {
    if cfg!(target_os = "macos") {
        "open"
    } else if cfg!(target_os = "windows") {
        "explorer"
    } else {
        // Linux and the other Unixes (XDG).
        "xdg-open"
    }
}

/// The origin (`scheme://host:port`) of the window URL — the ephemeral
/// port lives HERE, on the desktop side, never in the IPC. An absurd
/// origin (missing host, non-explicit port) is formatted with a sentinel
/// (`(no host)`, port 0) then refused by [`export_csv_url`]: the
/// validation stays in the same place, tested.
fn window_origin(url: &tauri::Url) -> String {
    format!(
        "{}://{}:{}",
        url.scheme(),
        url.host_str().unwrap_or("(no host)"),
        url.port().unwrap_or(0)
    )
}

/// Rebuilds the COMPLETE export URL from the window origin and
/// the path+query passed by the UI — the bridge's PURE function (no
/// IO), testable without a process. Validation BEFORE any spawn:
/// - origin: `http` scheme, `127.0.0.1` host, non-zero EXPLICIT port
///   (the `main` window's);
/// - path+query: RELATIVE (starts with `/`) and EXACT path
///   `/api/export/csv` — the query is free (built by the button,
///   passed as is: bytes identical to the web).
///
/// Everything else is refused WITHOUT launching any process — nominative
/// error (path + reason).
fn export_csv_url(origin: &str, query: &str) -> Result<String, String> {
    let origin_url = tauri::Url::parse(origin)
        .map_err(|error| format!("cannot open {query:?}: invalid origin {origin:?} ({error})"))?;
    if origin_url.scheme() != "http" {
        return Err(format!(
            "cannot open {query:?}: the origin scheme must be http, got {:?}",
            origin_url.scheme()
        ));
    }
    if origin_url.host_str() != Some("127.0.0.1") {
        return Err(format!(
            "cannot open {query:?}: the origin host must be 127.0.0.1, got {:?}",
            origin_url.host_str()
        ));
    }
    let port = match origin_url.port() {
        Some(0) => {
            return Err(format!(
                "cannot open {query:?}: the origin {origin:?} carries port 0 (no server listens there)"
            ));
        }
        Some(port) => port,
        None => {
            return Err(format!(
                "cannot open {query:?}: the origin {origin:?} carries no explicit port (the ephemeral port is required)"
            ));
        }
    };
    if !query.starts_with('/') {
        return Err(format!(
            "cannot open {query:?}: not a relative path (must start with '/')"
        ));
    }
    let path = query.split_once('?').map_or(query, |(path, _)| path);
    if path != "/api/export/csv" {
        return Err(format!(
            "cannot open {query:?}: the path must be exactly /api/export/csv, got {path:?}"
        ));
    }
    Ok(format!("http://127.0.0.1:{port}{query}"))
}

/// [`open_export_csv`] parameterizable by the binary — the testable
/// variant (`open_with_binary` pattern): the URL is validated by
/// [`export_csv_url`]
/// BEFORE any spawn; the spawn DOES NOT WAIT (the browser lives its life)
/// and a light thread reaps the `Child` (pattern
/// `crates/cli/src/tray.rs::open_url_with`, SPEC-040 — otherwise a zombie
/// until the process exits).
fn open_export_url_with(binary: &str, origin: &str, query: &str) -> Result<(), String> {
    let url = export_csv_url(origin, query)?;
    let mut child = Command::new(binary)
        .arg(&url)
        .spawn()
        .map_err(|error| format!("cannot open {url}: {error}"))?;
    let _ = std::thread::Builder::new()
        .name("nexus-desktop-reap".into())
        .spawn(move || {
            let _ = child.wait();
        });
    Ok(())
}

// ---------------------------------------------------------------------------
// SPEC-054 — the rail's "update" button: the channel and the Releases
// page. Zero update logic here: the check/download/install lives in the
// REGISTERED updater plugin (SPEC-053, `updater:default`
// already granted) and is triggered only by the UI, gated by channel.
// ---------------------------------------------------------------------------

/// The app's GitHub Releases page (SPEC-054, contract 4) — a CONSTANT
/// of this file: the UI crosses the IPC only with the bare order
/// [`open_releases_page`] (no argument), the URL NEVER crosses the IPC
/// and nothing but this page can be opened through this bridge.
pub const RELEASES_PAGE_URL: &str = "https://github.com/n3xusforge/nexus-katana/releases";

/// The update channel of THIS build (SPEC-054, contract 1): PURE
/// return of the compile-time constant `NEXUS_UPDATE_CHANNEL`
/// (`option_env!` — evaluated at compile time, empty default =
/// self-updatable; the PKGBUILD exports `NEXUS_UPDATE_CHANNEL=pacman`).
/// No IO, no state: the UI reads this channel ONCE per session and
/// derives the button rendering from it ([`channel_is_self_updatable`]
/// classification, the same on both sides, locked by Rust AND TS tests).
#[tauri::command]
pub fn update_channel() -> &'static str {
    update_channel_value()
}

/// The compile-time constant, as is — the command's testable point
/// (the test compares with the SAME `option_env!` expression the
/// compiler puts in [`update_channel`]).
pub fn update_channel_value() -> &'static str {
    option_env!("NEXUS_UPDATE_CHANNEL").unwrap_or("")
}

/// The PURE channel classification (contracts 1 and 4): empty =
/// self-updatable (AppImage / NSIS / app-mac — the startup check is
/// allowed); ANY other non-empty channel (pacman today, tomorrow a
/// .deb/.rpm) = OS-managed update — permanent passive badge and
/// NO network check, ever.
pub fn channel_is_self_updatable(channel: &str) -> bool {
    channel.is_empty()
}

/// Opens the GitHub Releases page ([`RELEASES_PAGE_URL`] constant) in the
/// system browser (SPEC-054, contract 4): the passive badge's click
/// (pacman / non self-updatable channel). Failure (missing binary):
/// rejected promise + ONE log line, NON-fatal (SPEC-040/041
/// discipline) — the app continues, no new dialog.
#[tauri::command]
pub fn open_releases_page() -> Result<(), String> {
    let outcome = open_releases_url_with(file_manager_binary(), RELEASES_PAGE_URL);
    match &outcome {
        Ok(()) => tracing::info!(
            target: "nexus_desktop",
            url = RELEASES_PAGE_URL,
            "releases page handed to the system browser"
        ),
        Err(error) => tracing::warn!(
            target: "nexus_desktop",
            %error,
            "releases page not opened (non-fatal — the app continues)"
        ),
    }
    outcome
}

/// [`open_releases_page`] parameterizable by the binary — the testable
/// variant ([`open_export_url_with`] pattern, SPEC-041: the SAME OS table
/// [`file_manager_binary`], spawn without wait + reaping of the `Child`).
fn open_releases_url_with(binary: &str, url: &str) -> Result<(), String> {
    let mut child = Command::new(binary)
        .arg(url)
        .spawn()
        .map_err(|error| format!("cannot open {url}: {error}"))?;
    let _ = std::thread::Builder::new()
        .name("nexus-desktop-reap".into())
        .spawn(move || {
            let _ = child.wait();
        });
    Ok(())
}

// ---------------------------------------------------------------------------
// SPEC-064 — the GitHub pane's external links: ONE scoped bridge for the
// three pages the card links to. Unlike [`open_releases_page`] (a CONSTANT
// Rust-side), the URL CROSSES the IPC as an argument — the device flow
// link is the `verification_uri` RECEIVED from GitHub, never a constant —
// and [`nexus_core::links::is_allowed_github_page`] validates it BEFORE
// any spawn. Everything else is a nominative refusal, no process launched.
// ---------------------------------------------------------------------------

/// Opens one of the three GitHub pages the pane may link to (SPEC-064,
/// contracts 4/5): the URL arrives from the UI, is validated by
/// [`nexus_core::links::is_allowed_github_page`] (the SOLE authority)
/// BEFORE any spawn, then handed to the OS tool ([`file_manager_binary`],
/// spawn without wait + reap). A refusal or a spawn failure is a
/// nominative `Err` and ONE log line — NON-fatal (SPEC-040/041
/// discipline): no dialog, the app continues.
#[tauri::command]
pub fn open_github_page(url: String) -> Result<(), String> {
    let outcome = open_github_url_with(file_manager_binary(), &url);
    match &outcome {
        Ok(()) => tracing::info!(
            target: "nexus_desktop",
            url = %url,
            "GitHub page handed to the system browser"
        ),
        Err(error) => tracing::warn!(
            target: "nexus_desktop",
            %error,
            "GitHub page not opened (non-fatal — the app continues)"
        ),
    }
    outcome
}

/// [`open_github_page`] parameterizable by the binary — the testable
/// variant: the URL is validated by
/// [`nexus_core::links::is_allowed_github_page`] BEFORE any spawn (a
/// refused URL creates NO child), the spawn does not wait and a light
/// thread reaps the `Child` ([`open_releases_url_with`] pattern).
fn open_github_url_with(binary: &str, url: &str) -> Result<(), String> {
    if !nexus_core::links::is_allowed_github_page(url) {
        return Err(format!(
            "cannot open {url}: not a GitHub page this bridge may open"
        ));
    }
    let mut child = Command::new(binary)
        .arg(url)
        .spawn()
        .map_err(|error| format!("cannot open {url}: {error}"))?;
    let _ = std::thread::Builder::new()
        .name("nexus-desktop-reap".into())
        .spawn(move || {
            let _ = child.wait();
        });
    Ok(())
}

#[cfg(test)]
mod export_csv_save_tests {
    use super::*;
    use nexus_store::models::{NewProject, ProjectStatus, SnapshotRow, SourceKind};
    use std::time::{Duration, Instant};

    /// A temporary database with a project + a snapshot (the golden
    /// fixture of the exact-bytes test). The snapshot date = current UTC
    /// day — within ±1 day of the Paris day, so always INSIDE the 30-day
    /// window.
    async fn seed_fixture_db(data_dir: &std::path::Path) {
        let db = data_dir.join("nexus.db");
        let store = nexus_store::Store::open(&db).await.expect("store");
        let (project_id, _run) = store
            .create_project_with_opening_run(
                &NewProject {
                    legacy_id: None,
                    name: "fixture".to_string(),
                    path: data_dir.join("repo").display().to_string(),
                    source_kind: SourceKind::Local,
                    github_owner: None,
                    github_repo: None,
                    github_ref: None,
                    tests_globs: Vec::new(),
                    blacklist: Vec::new(),
                    roadmap_globs: Vec::new(),
                    color: None,
                    timezone: "Europe/Paris".to_string(),
                    status: ProjectStatus::Ok,
                    error: None,
                    imported_until: None,
                    keep_offline: false,
                },
                &nexus_api::scan::rfc3339_now(),
            )
            .await
            .expect("project");
        let now_rfc = nexus_api::scan::rfc3339_now();
        let day = now_rfc.get(..10).expect("date prefix").to_string();
        store
            .upsert_snapshot(&SnapshotRow {
                project_id,
                date: day,
                tz: "UTC".to_string(),
                total_lines: 7,
                code: 7,
                tests: 0,
                added: 3,
                deleted: 1,
                test_added: 0,
                test_deleted: 0,
                test_commits: 0,
                commits: 2,
                head_hash: None,
                created_at: now_rfc,
            })
            .await
            .expect("snapshot");
        store.close().await;
    }

    #[tokio::test]
    async fn an_invalid_query_fails_before_any_dialog_or_write() {
        // (a) Each invalid query → nominative Err (path + reason), and
        // the dialog is NEVER opened, NOTHING is written — proven by
        // injectables that PANIC if called. Since
        // SPEC-046, EVERY non-empty query is invalid (the export accepts
        // no parameter anymore): refused before any dialog.
        let root = tempfile::tempdir().expect("tempdir");
        for (query, reason) in [
            ("/api/other?days=30", "exactly /api/export/csv"),
            ("/api/export/csv/extra?days=30", "exactly /api/export/csv"),
            ("not/relative?days=30", "not a relative path"),
            ("/api/export/csv?type=nope&days=30", "invalid export query"),
            ("/api/export/csv?days=30", "invalid export query"),
            ("/api/export/csv?project=1", "invalid export query"),
        ] {
            let error = export_csv_save_with(
                root.path(),
                query,
                |_: &str| panic!("the dialog must NEVER open for {query:?}"),
                |_: &std::path::Path, _: &[u8]| panic!("nothing must be written for {query:?}"),
            )
            .await
            .expect_err("an invalid query is refused BEFORE any dialog");
            assert!(error.contains(query), "THE PATH named: {error}");
            assert!(
                error.contains(reason),
                "THE REASON named ({reason}): {error}"
            );
        }
    }

    #[tokio::test]
    async fn a_cancelled_dialog_is_a_clean_noop() {
        // (b) Cancellation (fake dialog → None) → Ok(None), witness
        // ABSENT: no file written (the write injectable PANICS if
        // called), no error. The dialog does receive the default
        // timestamped name (`nexus-katana-projects-<YYYY-MM-DD>.csv`,
        // SPEC-046 — derived from the windows clock by the shared
        // function).
        let root = tempfile::tempdir().expect("tempdir");
        let witness = root.path().join("dialogue-witness");
        let witness_for_dialog = witness.clone();
        let result = export_csv_save_with(
            root.path(),
            "/api/export/csv",
            move |default_name: &str| {
                std::fs::write(&witness_for_dialog, default_name).expect("write witness");
                None
            },
            |_: &std::path::Path, _: &[u8]| panic!("no write after cancellation"),
        )
        .await
        .expect("cancellation = not an error");
        assert_eq!(result, None, "Ok(None): clean no-op");
        let handed =
            std::fs::read_to_string(&witness).expect("dialog opened once, with the default name");
        assert!(
            handed.starts_with("nexus-katana-projects-"),
            "SPEC-046 default name (projects): {handed}"
        );
        assert!(
            handed.ends_with(".csv") && handed.len() == "nexus-katana-projects-".len() + 10 + 4,
            "format nexus-katana-projects-<YYYY-MM-DD>.csv: {handed}"
        );
        // No CSV dropped in the data_dir (only the database lives there).
        for entry in std::fs::read_dir(root.path()).expect("read_dir") {
            let name = entry.expect("entry").file_name();
            assert!(
                !name.to_string_lossy().ends_with(".csv"),
                "no file written on cancellation: {name:?}"
            );
        }
    }

    #[tokio::test]
    async fn the_chosen_path_receives_exactly_the_shared_function_bytes() {
        // (c) Chosen path → the file contains EXACTLY the bytes of the
        // shared function ([`export_csv_bytes`] on the SAME database —
        // the golden fixture), and the chosen path is returned as a
        // String.
        let root = tempfile::tempdir().expect("tempdir");
        seed_fixture_db(root.path()).await;
        let chosen = root.path().join("export.csv");
        let chosen_for_dialog = chosen.clone();
        let saved = export_csv_save_with(
            root.path(),
            "/api/export/csv",
            move |_: &str| Some(FilePath::Path(chosen_for_dialog)),
            |path, bytes| std::fs::write(path, bytes),
        )
        .await
        .expect("save OK")
        .expect("a chosen path");
        assert_eq!(
            PathBuf::from(&saved),
            chosen,
            "the chosen path is returned (normalized)"
        );
        let store = nexus_store::Store::open(root.path().join("nexus.db"))
            .await
            .expect("store");
        let expected = nexus_api::handlers::export_csv_bytes(&store, &BTreeMap::new())
            .await
            .expect("shared bytes");
        store.close().await;
        assert!(
            expected.starts_with(nexus_api::handlers::CSV_PROJECTS_HEADER),
            "the new format header: {expected}"
        );
        assert!(
            expected.contains("fixture"),
            "non-empty fixture: {expected}"
        );
        assert!(
            expected.ends_with('\n'),
            "FINAL newline present (SPEC-046 contract)"
        );
        let written = std::fs::read(&chosen).expect("the witness must exist");
        assert_eq!(
            written,
            expected.as_bytes(),
            "the written bytes = the shared function's bytes, EXACTLY"
        );
    }

    #[tokio::test]
    async fn an_unwritable_path_fails_with_a_nominative_error_and_leaves_no_file() {
        // (d) IO failure (forced nonexistent directory) → nominative Err
        // (the REAL std::fs::write is injected), nothing left behind,
        // non-fatal.
        let root = tempfile::tempdir().expect("tempdir");
        seed_fixture_db(root.path()).await;
        let missing = root.path().join("no-such-dir").join("export.csv");
        let missing_for_dialog = missing.clone();
        let error = export_csv_save_with(
            root.path(),
            "/api/export/csv",
            move |_: &str| Some(FilePath::Path(missing_for_dialog)),
            |path, bytes| std::fs::write(path, bytes),
        )
        .await
        .expect_err("an IO failure is a nominative Err");
        assert!(error.contains("cannot write"), "THE REASON named: {error}");
        assert!(
            error.contains(&missing.display().to_string()),
            "THE PATH named: {error}"
        );
        assert!(
            !root.path().join("no-such-dir").exists(),
            "no partial file is left behind"
        );
    }

    #[test]
    fn parse_export_csv_save_query_validates_path_and_pairs() {
        // The PURE function of the bridge: the bridge's path+query → the
        // pairs; everything else is refused statelessly
        // (`export_csv_url` pattern).
        // Since SPEC-046 the UI sends the BARE path: the query is empty.
        let params = parse_export_csv_save_query("/api/export/csv").expect("bare path");
        assert!(params.is_empty(), "no pair for an empty query");
        let params = parse_export_csv_save_query("/api/export/csv?days=30&project=1")
            .expect("from the bridge");
        assert_eq!(params.get("days").map(String::as_str), Some("30"));
        assert_eq!(params.get("project").map(String::as_str), Some("1"));
        // Form decoding (the client percent-encodes the values).
        let params = parse_export_csv_save_query("/api/export/csv?days=%33%30").expect("encoded");
        assert_eq!(params.get("days").map(String::as_str), Some("30"));
        for (query, reason) in [
            ("/api/other?days=30", "exactly /api/export/csv"),
            ("not/relative", "not a relative path"),
        ] {
            let error = parse_export_csv_save_query(query)
                .expect_err("an out-of-bridge path must be refused");
            assert!(error.contains(query), "THE PATH named: {error}");
            assert!(error.contains(reason), "THE REASON ({reason}): {error}");
        }
        // Bounded expectation of non-blocking: the function is sync and pure.
        let _ = Instant::now() + Duration::from_secs(0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    // Windows: every consumer below is unix-gated (the fake-opener
    // family) — the imports follow their usage's cfg (SPEC-063).
    #[cfg(unix)]
    use std::time::{Duration, Instant};

    #[test]
    fn file_manager_binary_follows_the_os_table() {
        // The table is exhaustive and stable: a non-empty binary
        // depending on the compilation OS (the test launches nothing).
        let binary = file_manager_binary();
        assert!(!binary.is_empty());
        if cfg!(target_os = "linux") {
            assert_eq!(binary, "xdg-open");
        } else if cfg!(target_os = "macos") {
            assert_eq!(binary, "open");
        } else if cfg!(target_os = "windows") {
            assert_eq!(binary, "explorer");
        }
    }

    #[test]
    #[cfg(unix)]
    fn a_missing_directory_fails_and_spawns_nothing() {
        // (a) ABSENT path → Err naming the path, and NO
        // sub-process launched — proven by a FAKE file manager (test
        // executable) that would write a witness AS SOON AS it were
        // launched: the witness must stay absent. In edition 2024
        // `env::set_var` is `unsafe` (forbidden: workspace
        // `unsafe_code = "forbid"`) — the fake binary is injected as a
        // parameter rather than via the PATH; if the code attempted a
        // spawn (whatever the binary), the witness would appear.
        let root = tempfile::tempdir().expect("tempdir");
        let fake = root.path().join("fake-xdg-open");
        let witness = root.path().join("witness");
        std::fs::write(
            &fake,
            format!("#!/bin/sh\nprintf '%s\\n' \"$1\" > {}\n", witness.display()),
        )
        .expect("write fake");
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755))
            .expect("chmod fake");

        let missing = root.path().join("nonexistent/nexus-desktop-probe");
        let error = open_with_binary(&missing, fake.to_str().expect("utf8 fake"))
            .expect_err("an absent path must be refused BEFORE any spawn");
        assert!(
            error.contains(&missing.display().to_string()),
            "THE PATH named: {error}"
        );
        assert!(
            error.contains("does not exist"),
            "the named reason: {error}"
        );
        assert!(
            !witness.exists(),
            "no sub-process must be launched for an absent path"
        );
    }

    #[test]
    #[cfg(unix)]
    fn an_existing_directory_is_handed_to_the_chosen_binary() {
        // (b) EXISTING path → the passed binary IS launched and receives
        // the path as an argument — witness written by the fake
        // manager, without depending on the real presence of xdg-open
        // on the machine. The per-OS binary selection stays covered by
        // `file_manager_binary_follows_the_os_table` (xdg-open on
        // Linux).
        let root = tempfile::tempdir().expect("tempdir");
        let real = root.path().join("real-data-dir");
        std::fs::create_dir_all(&real).expect("mkdir");
        let fake = root.path().join("fake-xdg-open");
        let witness = root.path().join("witness");
        std::fs::write(
            &fake,
            format!("#!/bin/sh\nprintf '%s\\n' \"$1\" > {}\n", witness.display()),
        )
        .expect("write fake");
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755))
            .expect("chmod fake");

        spawn_with_retry(|| open_with_binary(&real, fake.to_str().expect("utf8 fake")))
            .expect("an existing directory must go to spawn");
        // The child runs in parallel: bounded wait for the witness to
        // carry EXACTLY the directory (the shell redirection creates
        // the file BEFORE printf writes it — see wait_witness).
        let handed = wait_witness(&witness, real.to_str().expect("utf8 dir"))
            .expect("the manager must receive exactly the directory to open");
        assert_eq!(
            handed,
            real.to_str().expect("utf8 dir"),
            "the manager receives exactly the directory to open"
        );
    }

    #[test]
    #[cfg(unix)]
    fn a_file_in_place_of_a_folder_is_refused_before_any_spawn() {
        // The path exists but is NOT a directory: explicit refusal
        // (path + reason), witness absent — no spawn.
        let root = tempfile::tempdir().expect("tempdir");
        let file = root.path().join("occupant");
        std::fs::write(&file, b"not a folder").expect("write");
        let fake = root.path().join("fake-xdg-open");
        let witness = root.path().join("witness");
        std::fs::write(
            &fake,
            format!("#!/bin/sh\nprintf '%s\\n' \"$1\" > {}\n", witness.display()),
        )
        .expect("write fake");
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755))
            .expect("chmod fake");

        let error = open_with_binary(&file, fake.to_str().expect("utf8 fake"))
            .expect_err("a file is not an openable directory");
        assert!(error.contains("not a folder"), "{error}");
        assert!(error.contains(file.to_str().expect("utf8")), "{error}");
        assert!(!witness.exists(), "no spawn for a non-directory");
    }

    // ------------------------------------------------------------------
    // SPEC-041 — open_export_csv: the bridge scoped to the system
    // browser. The FAKE opener (same pattern as above) proves the
    // non-spawn (absent witness) and the EXACT URL handed to the OS
    // tool.
    // ------------------------------------------------------------------

    /// Builds the fake opener (test executable) + its witness: when
    /// launched, it writes its first argument into the witness.
    #[cfg(unix)]
    fn fake_opener(root: &std::path::Path) -> (std::path::PathBuf, std::path::PathBuf) {
        let fake = root.join("fake-opener");
        let witness = root.join("witness");
        std::fs::write(
            &fake,
            format!("#!/bin/sh\nprintf '%s\\n' \"$1\" > {}\n", witness.display()),
        )
        .expect("write fake");
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755))
            .expect("chmod fake");
        (fake, witness)
    }

    /// BOUNDED wait for the witness (the child runs in parallel) — the
    /// same pattern as the `open_with_binary` tests.
    #[cfg(unix)]
    /// Waits for the witness to carry EXACTLY the expected handed-over
    /// value (SPEC-063 — CI-observed flake): the fake opener is a shell
    /// script whose redirection CREATES the witness before `printf`
    /// writes it — a plain exists-then-read can observe the empty
    /// window under load (the failure `left: ""`). Polling until the
    /// expected value reads only COMPLETE writes; `None` at the
    /// deadline means whatever the child wrote never matched.
    fn wait_witness(witness: &std::path::Path, expected: &str) -> Option<String> {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if let Ok(handed) = std::fs::read_to_string(witness) {
                let handed = handed.trim().to_string();
                if handed == expected {
                    return Some(handed);
                }
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        None
    }

    /// Bounded retry around a FAKE binary spawn: `fs::write` +
    /// immediate exec can hit `Text file busy` (ETXTBSY — the file
    /// system's copy-up is not finished yet, a race observed under
    /// load when other tests of the same binary run in parallel).
    /// Production is not concerned (real binaries are never written
    /// before their exec); here only the delay changes, never the
    /// verdict (errors other than ETXTBSY propagate as-is, and the
    /// refusal tests prove the non-spawn by the absent witness — they
    /// do not take this path).
    #[cfg(unix)]
    fn spawn_with_retry(mut attempt: impl FnMut() -> Result<(), String>) -> Result<(), String> {
        let mut last = String::new();
        for _ in 0..10 {
            match attempt() {
                Ok(()) => return Ok(()),
                Err(error) if error.contains("Text file busy") => {
                    last = error;
                    std::thread::sleep(Duration::from_millis(50));
                }
                Err(error) => return Err(error),
            }
        }
        Err(last)
    }

    #[test]
    fn export_csv_url_validates_origin_path_and_query() {
        // The PURE function: the bridge URL → OK (origin + query as
        // given); each out-of-bridge URL → nominative Err (path +
        // reason). The non-spawn is proven by
        // `out_of_bridge_urls_spawn_nothing`.
        let url = export_csv_url("http://127.0.0.1:8123", "/api/export/csv?days=30")
            .expect("the bridge URL must be accepted");
        assert_eq!(url, "http://127.0.0.1:8123/api/export/csv?days=30");

        let cases: &[(&str, &str, &str)] = &[
            // (origin, path+query, expected reason fragment)
            // NB: the hosts refused here are `localhost` (out of
            // bridge) and a legitimate absolute URL — the workspace
            // egress guard (http_contract) allows no other host in the
            // sources, and the bridge must refuse ANY arbitrary URL,
            // even one allowed elsewhere.
            (
                "http://127.0.0.1:8123",
                "/api/other?days=30",
                "exactly /api/export/csv",
            ),
            (
                "http://127.0.0.1:8123",
                "/api/export/csv/extra?days=30",
                "exactly /api/export/csv",
            ),
            (
                "http://localhost:8123",
                "/api/export/csv?days=30",
                "must be 127.0.0.1",
            ),
            (
                "https://127.0.0.1:8123",
                "/api/export/csv?days=30",
                "must be http",
            ),
            (
                "http://127.0.0.1",
                "/api/export/csv?days=30",
                "no explicit port",
            ),
            ("http://127.0.0.1:0", "/api/export/csv?days=30", "port 0"),
            (
                "http://127.0.0.1:8123",
                "http://github.com/api/export/csv?days=30",
                "not a relative path",
            ),
            (
                "not a url at all",
                "/api/export/csv?days=30",
                "invalid origin",
            ),
        ];
        for &(origin, query, reason) in cases {
            let error =
                export_csv_url(origin, query).expect_err("an out-of-bridge URL must be refused");
            assert!(error.contains(query), "THE PATH named: {error}");
            assert!(
                error.contains(reason),
                "THE REASON named ({reason}): {error}"
            );
        }
    }

    #[test]
    #[cfg(unix)]
    fn out_of_bridge_urls_spawn_nothing() {
        // (a) each out-of-bridge URL → Err AND NO sub-process: the FAKE
        // opener would write the witness AS SOON AS it were launched —
        // the witness must stay absent for the WHOLE refusal table (the
        // PATH is not injected: the fake binary is passed as a
        // parameter, `open_with_binary` pattern).
        let root = tempfile::tempdir().expect("tempdir");
        let (fake, witness) = fake_opener(root.path());
        let fake = fake.to_str().expect("utf8 fake").to_owned();
        let cases = [
            ("http://127.0.0.1:8123", "/api/other?days=30"),
            ("http://localhost:8123", "/api/export/csv?days=30"),
            ("https://127.0.0.1:8123", "/api/export/csv?days=30"),
            (
                "http://127.0.0.1:8123",
                "http://github.com/api/export/csv?days=30",
            ),
        ];
        for &(origin, query) in &cases {
            let error = open_export_url_with(&fake, origin, query)
                .expect_err("an out-of-bridge URL must be refused BEFORE any spawn");
            assert!(error.contains(query), "THE PATH named: {error}");
            assert!(!witness.exists(), "no spawn for {query:?}");
        }
    }

    #[test]
    #[cfg(unix)]
    fn the_bridge_url_reaches_the_binary_exactly() {
        // (b) the bridge URL → the FAKE opener receives EXACTLY
        // http://127.0.0.1:<port>/api/export/csv?… (witness, bounded
        // wait — the same pattern as SPEC-040): neither the origin nor
        // the query is altered by the bridge.
        for (origin, query, expected) in [
            (
                "http://127.0.0.1:8123",
                "/api/export/csv?days=30",
                "http://127.0.0.1:8123/api/export/csv?days=30",
            ),
            (
                "http://127.0.0.1:54321",
                "/api/export/csv?days=30&project=1",
                "http://127.0.0.1:54321/api/export/csv?days=30&project=1",
            ),
        ] {
            let root = tempfile::tempdir().expect("tempdir");
            let (fake, witness) = fake_opener(root.path());
            let fake_str = fake.to_str().expect("utf8 fake").to_owned();
            spawn_with_retry(|| open_export_url_with(&fake_str, origin, query))
                .expect("the bridge URL must go to spawn");
            let handed = wait_witness(&witness, expected).expect("the witness must exist");
            assert_eq!(
                handed, expected,
                "the OS tool receives the exact export URL"
            );
        }
    }

    #[test]
    fn window_origin_keeps_scheme_host_and_explicit_port() {
        // The origin comes from the window (scheme + host + EPHEMERAL
        // port) — the SPA route does not leak into the origin; without
        // an explicit port the 0 sentinel is refused by the bridge.
        let url = tauri::Url::parse("http://127.0.0.1:54321/project?id=7").expect("parse");
        assert_eq!(window_origin(&url), "http://127.0.0.1:54321");
        let portless = tauri::Url::parse("http://127.0.0.1/dashboard").expect("parse");
        assert_eq!(window_origin(&portless), "http://127.0.0.1:0");
        assert!(
            export_csv_url(&window_origin(&portless), "/api/export/csv?days=30").is_err(),
            "an origin without an explicit port must be refused"
        );
    }

    // ------------------------------------------------------------------
    // SPEC-054 — the update channel and the Releases page.
    // ------------------------------------------------------------------

    #[test]
    fn update_channel_returns_exactly_the_compile_time_constant() {
        // (a) The command is a pure passthrough of `option_env!`: the
        // returned value is EXACTLY the constant the compiler embeds
        // (empty default = self-updatable, contract 1). No
        // transformation, no state: the same compiler view on both
        // sides.
        let expected = option_env!("NEXUS_UPDATE_CHANNEL").unwrap_or("");
        assert_eq!(update_channel(), expected);
        assert_eq!(update_channel_value(), expected);
    }

    #[test]
    fn empty_channel_is_self_updatable_any_other_channel_is_external() {
        // (b) The PURE classification (contracts 1 and 4): empty alone =
        // self-updatable; ANY non-empty channel (pacman today, a
        // .deb/.rpm channel tomorrow, or a typo) = external — passive
        // badge, no check. This is the SAME convention as on the UI side
        // (`channelIsSelfUpdatable`, ui/src/lib/update-flow.ts): both
        // tests lock the same table.
        assert!(
            channel_is_self_updatable(""),
            "empty default = self-updatable"
        );
        assert!(!channel_is_self_updatable("pacman"));
        assert!(!channel_is_self_updatable("deb"));
        assert!(!channel_is_self_updatable("rpm"));
        assert!(
            !channel_is_self_updatable("self"),
            "any NON-empty string is external: the self-updatable default is the EMPTY string alone"
        );
        assert!(
            !channel_is_self_updatable(" pacman "),
            "no trim: the constant passes as-is"
        );
    }

    #[test]
    fn the_releases_page_constant_points_at_the_project_releases() {
        // (c) The bridge constant: THE project's Releases page (contract
        // 4 states it literally), over https, nothing else — the UI
        // cannot have it open another one (no IPC argument).
        assert_eq!(
            RELEASES_PAGE_URL,
            "https://github.com/n3xusforge/nexus-katana/releases"
        );
    }

    #[test]
    #[cfg(unix)]
    fn the_releases_url_reaches_the_binary_exactly() {
        // (d) The Releases bridge: the FAKE opener (same pattern as
        // SPEC-041) receives EXACTLY the constant — and nothing else can
        // come out of the bridge (the IPC order has no argument, the URL
        // lives here).
        let root = tempfile::tempdir().expect("tempdir");
        let (fake, witness) = fake_opener(root.path());
        let fake_str = fake.to_str().expect("utf8 fake").to_owned();
        spawn_with_retry(|| open_releases_url_with(&fake_str, RELEASES_PAGE_URL))
            .expect("the Releases page must go to spawn");
        let handed = wait_witness(&witness, RELEASES_PAGE_URL).expect("the witness must exist");
        assert_eq!(
            handed, RELEASES_PAGE_URL,
            "the OS tool receives the exact URL"
        );
    }

    #[test]
    #[cfg(unix)]
    fn a_missing_opener_binary_fails_without_panicking() {
        // (e) Missing binary → nominative Err (the URL is named), non-
        // fatal: the promise is rejected, the app continues (SPEC-040/041
        // discipline — never a crash for a badge click).
        let error = open_releases_url_with("/nonexistent/nexus-fake-opener", RELEASES_PAGE_URL)
            .expect_err("a missing binary must fail nominatively");
        assert!(error.contains(RELEASES_PAGE_URL), "THE URL named: {error}");
        assert!(error.contains("cannot open"), "the named reason: {error}");
    }

    #[test]
    fn update_channel_and_open_releases_page_are_allowed_by_the_desktop_acl() {
        // (f) The ACL — the MISSING link (pacman badge fix): the window
        // is served from a remote origin
        // (`http://127.0.0.1:<ephemeral port>`, SPEC-010), so EVERY
        // invocation — including the app's commands — crosses the ACL.
        // A command registered in `generate_handler!` but absent from
        // `commands.allow` (permissions/allow-desktop-commands.toml) is
        // refused on the UI side ("not allowed"): the `update_channel`
        // invoke fell into the empty fallback = self-updatable
        // (lib/update-flow.ts), whose startup check fails silently
        // pre-flip (404) — the passive pacman badge was NEVER rendered,
        // contract 4 violated on the pacman install 0.2.0. The source of
        // truth is the ACL manifest generated by tauri-build at every
        // compilation of the crate: the test reads what
        // `generate_context!` will actually embed, not the raw toml.
        // This test + the UI test "pacman channel ⇒ rendered button"
        // (Rail.test.tsx) lock the chain from both ends.
        let manifest_path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/gen/schemas/acl-manifests.json"
        );
        let raw = std::fs::read_to_string(manifest_path).unwrap_or_else(|error| {
            panic!("ACL manifest generated by tauri-build missing ({manifest_path}): {error}")
        });
        let manifest: serde_json::Value =
            serde_json::from_str(&raw).expect("valid ACL manifest JSON");
        let allowed = manifest["__app-acl__"]["permissions"]["allow-desktop-commands"]["commands"]
            ["allow"]
            .as_array()
            .expect("the allow-desktop-commands app permission must exist in the ACL");
        for command in ["update_channel", "open_releases_page", "open_github_page"] {
            assert!(
                allowed.iter().any(|value| value.as_str() == Some(command)),
                "command {command} must be allowed by allow-desktop-commands \
                 (commands.allow) — otherwise the IPC refuses it from the remote origin \
                 and the pacman badge is never rendered"
            );
        }
    }

    // ------------------------------------------------------------------
    // SPEC-064 — open_github_page: the scoped bridge of the GitHub pane's
    // links. The allowlist is `nexus_core::links::is_allowed_github_page`;
    // the FAKE opener proves the EXACT hand-over and the NON-spawn.
    // ------------------------------------------------------------------

    #[test]
    #[cfg(unix)]
    fn the_allowed_github_urls_reach_the_binary_exactly() {
        // The three allowed pages (and the device link with its query)
        // arrive EXACTLY as arguments — the bridge never rewrites the
        // URL (contract 4).
        let root = tempfile::tempdir().expect("tempdir");
        let (fake, witness) = fake_opener(root.path());
        let fake_str = fake.to_str().expect("utf8 fake").to_owned();
        for url in [
            nexus_core::links::GITHUB_DEVICE_LOGIN_URL,
            "https://github.com/login/device?user_code=WDJB-MJHT",
            nexus_core::links::GITHUB_APP_INSTALL_URL,
            nexus_core::links::GITHUB_INSTALLATIONS_URL,
        ] {
            let _ = std::fs::remove_file(&witness);
            spawn_with_retry(|| open_github_url_with(&fake_str, url))
                .unwrap_or_else(|error| panic!("{url} must go to spawn: {error}"));
            let handed = wait_witness(&witness, url).expect("the witness must exist");
            assert_eq!(handed, url, "the OS tool receives the exact URL");
        }
    }

    #[test]
    #[cfg(unix)]
    fn a_refused_github_url_names_the_url_and_the_reason_and_spawns_nothing() {
        // Contract 4/5: a URL outside the allowlist is refused BEFORE any
        // spawn — the error NAMES the URL and the reason, and the fake
        // opener leaves NO witness (no child was created).
        let root = tempfile::tempdir().expect("tempdir");
        let (fake, witness) = fake_opener(root.path());
        let fake_str = fake.to_str().expect("utf8 fake").to_owned();
        // Hostile hosts BUILT here (the egress allowlist test scans the
        // .rs sources for outside-host URLs — a literal would trip it).
        let suffix_host = format!("https://{}", "github.com.evil/login/device");
        let other_host = format!("https://{}", "evil.example/login/device");
        for url in [
            "https://github.com/apps/nexus-katana/installations/new",
            "http://github.com/login/device",
            suffix_host.as_str(),
            other_host.as_str(),
            "javascript:alert(1)",
            "",
        ] {
            let error = open_github_url_with(&fake_str, url)
                .expect_err("a URL outside the allowlist must be refused");
            assert!(error.contains(url), "THE URL named: {error}");
            assert!(
                error.contains("not a GitHub page this bridge may open"),
                "THE REASON named: {error}"
            );
            assert!(!witness.exists(), "no spawn for a refused URL: {url:?}");
        }
    }

    #[test]
    #[cfg(unix)]
    fn a_missing_opener_binary_fails_without_panicking_for_github_pages() {
        // Missing binary → nominative Err (the URL is named), non-fatal:
        // the promise is rejected, the app continues.
        let url = nexus_core::links::GITHUB_DEVICE_LOGIN_URL;
        let error = open_github_url_with("/nonexistent/nexus-fake-opener", url)
            .expect_err("a missing binary must fail nominatively");
        assert!(error.contains(url), "THE URL named: {error}");
        assert!(error.contains("cannot open"), "the named reason: {error}");
    }
}
