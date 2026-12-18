//! The **nexus-katana** desktop app — Tauri v2 (SPEC-010).
//!
//! Startup architecture (SPEC-010 pipeline, no business code here):
//!
//! ```text
//! nexus-desktop (single process)
//! ├── [1] lock <data_dir>/nexus.lock → server/desktop cohabitation
//! │       (shared nexus_api::lock implementation, decision in
//! │       crates/desktop/src/startup.rs — tested without GUI)
//! ├── [2] nexus-api (axum) started IN-PROCESS on 127.0.0.1:0 (ephemeral)
//! ├── [3] WebView navigates to http://127.0.0.1:<port> — the SAME SPA
//! │       as the web, served by the SAME server (no desktop CSS)
//! └── [4] invoke handlers: pick_directory, reveal_data_dir,
//!         open_export_csv (SPEC-041), export_csv_save (SPEC-043),
//!         update_channel + open_releases_page (SPEC-054),
//!         open_github_page (SPEC-064)
//! ```
//!
//! Plugins: `single-instance` (SPEC-010, registered FIRST, the
//! second instance exits before `run` even runs), `dialog` (native
//! folder picker + native error panels) and `updater` (SPEC-053) —
//! REGISTERED but PASSIVE: no check route is called, no
//! update network at startup; the user flow will live in
//! SPEC-054 (order 053 → 054 → 055).
//!
//! Linux (WebKitGTK) — packages already installed on the build machine,
//! to reproduce in CI (SPEC-012):
//!
//! - runtime: `libwebkit2gtk-4.1`, `libgtk-3`;
//! - build: `libwebkit2gtk-4.1-dev libgtk-3-dev libayatana-appindicator3-dev`.

pub mod commands;
pub mod server;
pub mod startup;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use tauri::{AppHandle, Manager, RunEvent, WebviewUrl, WebviewWindowBuilder};
use tauri_plugin_dialog::DialogExt;
// SPEC-053: `tauri-plugin-updater` is REGISTERED in the builder (see
// `run`) but stays PASSIVE — no check call anywhere in this
// crate (contract 6, mechanically checked): the registration only mounts
// the configuration set in `tauri.conf.json` (committed pubkey,
// releases/latest endpoint, passive installMode). The in-place import
// stays, per contract 4.
use tauri_plugin_updater as _;

/// The desktop shutdown grace (SPEC-029, contract 1.5): the API grace is
/// 3 s (`SHUTDOWN_GRACE`, SPEC-019) — it must be covered PLUS the margin
/// for `cancelled` jobs closing (database writes + tmp purge in
/// `spawn_blocking`). Nominal: a few hundred milliseconds; the
/// bound only plays for a pathological client or a scan closing late.
const DESKTOP_SHUTDOWN_GRACE: Duration = Duration::from_secs(5);

/// Runtime state shared between the startup task and the event
/// loop (run): who owns the lock, and where the data lives.
#[derive(Debug)]
struct DesktopRuntime {
    /// The data directory (SQLite database + `nexus.lock`).
    data_dir: PathBuf,
    /// This process wrote the lock and started the in-process server: the
    /// lock is removed at exit. `false` if an existing server was
    /// reused (no lock written, nothing to release).
    owns_lock: std::sync::Mutex<bool>,
    /// The in-process server's shared shutdown signal (SPEC-019), returned
    /// by `start_in_process` (`Delegate` policy, contract 4) — the
    /// single path triggers it. `None` until the server has
    /// started, or if an existing server was reused.
    shutdown: std::sync::Mutex<Option<nexus_api::server::Shutdown>>,
    /// The in-process server task — awaited during the bounded drain
    /// (contract 1.5: "wait for the server task to finish").
    server_task: std::sync::Mutex<Option<tokio::task::JoinHandle<()>>>,
    /// The single path has started (only one trigger continues the
    /// sequence; later ones do nothing — the SECOND signal exits with
    /// 130 via the signal task, contract 3).
    shutdown_started: AtomicBool,
}

/// The app's entry point (called by `main.rs`).
///
/// # Panics
/// A failure of the Tauri context itself (invalid config, plugin) —
/// build exception, not an app startup failure.
pub fn run() {
    // Structured logging (SPEC-013): init shared with the CLI — stdout
    // PLUS the `<data_dir>/logs/nexus.log` file (rotation 5 files × 5 MB,
    // logging::rotating). The keyring token (when readable) is banned
    // from all outputs by the anti-secret filter. A file
    // failure degrades to stdout only (warning), never a crash.
    let data_dir_for_logs = server::data_dir();
    // First run: create the data directory (0700, recursive,
    // mission) BEFORE the logging init — otherwise the log file's
    // `create_dir_all` would create it without the private mode. Failure
    // ignored HERE: logs degrade to stdout only (next block) and `bring_up`
    // will show the nominative error if creation stays impossible.
    let _ = nexus_core::dirs::ensure_data_dir(&data_dir_for_logs);
    let token = nexus_core::auth::default_token_store().get().ok().flatten();
    let file = Some(data_dir_for_logs.join("logs").join("nexus.log"));
    if nexus_api::logging::init(nexus_api::logging::LogInit {
        file: file.clone(),
        token: token.clone(),
    })
    .is_err()
    {
        // The data directory may still be missing — degrade to
        // stdout only (same anti-secret filter), never a crash.
        let fallback = nexus_api::logging::LogInit { file: None, token };
        let _ = nexus_api::logging::init(fallback);
        eprintln!("nexus desktop: file logs disabled — stdout only");
    }
    let mut builder = tauri::Builder::default();
    // SPEC-010: single-instance FIRST (plugin doc) — the second
    // instance hands its arguments to the first then exits BEFORE
    // `run`; the callback only does the focus asked by the cohabitation
    // table ("another live desktop → window focus").
    builder = builder.plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
        if let Some(window) = app.get_webview_window("main") {
            let _ = window.set_focus();
        } else {
            tracing::warn!(
                target: "nexus_desktop",
                "second instance signalled but the main window is not created yet"
            );
        }
    }));

    builder
        // The native dialog (pick_directory + fatal error panels).
        .plugin(tauri_plugin_dialog::init())
        // SPEC-053 — updater REGISTERED but PASSIVE (invisible by
        // contract): the `Builder::new().build()` construction only
        // mounts the plugin with its `tauri.conf.json` configuration
        // (committed pubkey, GitHub releases/latest endpoint, passive
        // installMode). NO check call in this crate — pre-flip, the
        // endpoint answers 404 and the plugin is neutral: no network at
        // startup. The user flow (check + install) is SPEC-054. (The
        // contract's `init()` pseudo-code does not exist in 2.14.1:
        // the real registration API is `Builder::new().build()`.)
        .plugin(tauri_plugin_updater::Builder::new().build())
        .invoke_handler(tauri::generate_handler![
            commands::pick_directory,
            commands::reveal_data_dir,
            commands::open_export_csv,
            commands::export_csv_save,
            commands::update_channel,
            commands::open_releases_page,
            commands::open_github_page,
        ])
        .setup(|app| {
            let handle = app.handle().clone();
            let data_dir = server::data_dir();
            app.manage(commands::AppPaths {
                data_dir: data_dir.clone(),
            });
            app.manage(DesktopRuntime {
                data_dir: data_dir.clone(),
                owns_lock: std::sync::Mutex::new(false),
                shutdown: std::sync::Mutex::new(None),
                server_task: std::sync::Mutex::new(None),
                shutdown_started: AtomicBool::new(false),
            });
            // SPEC-029: signals are armed AS EARLY AS setup — a `^C`
            // during startup (before the server) exits cleanly
            // too, the single path assumes nothing about what got
            // the time to mount.
            arm_signal_handlers(app.handle().clone());
            // Pipeline [1][2][3] off the main thread (the lock and the
            // bind must not freeze GTK startup); the window is
            // created on the main thread once the server is ready.
            tauri::async_runtime::spawn(async move {
                bring_up(handle, data_dir).await;
            });
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("nexus desktop: tauri context failed to build")
        .run(|app, event| match event {
            // SPEC-029 (contract 1): window close takes
            // THE SAME path as SIGINT/SIGTERM — the GTK close is
            // held here, the shutdown sequence will make the
            // window disappear at exit (no zombie window, contract 2).
            RunEvent::WindowEvent {
                label,
                event: tauri::WindowEvent::CloseRequested { api, .. },
                ..
            } if label == "main" => {
                api.prevent_close();
                start_shutdown(app.clone(), "window closed".to_string());
            }
            RunEvent::Exit => {
                // Clean exit: the lock is removed only if we
                // hold it (another process's lock, or an unreadable one,
                // is never touched — SPEC-010). Last safety net: the
                // shutdown sequence (SPEC-029) already removed it —
                // `release_lock` is idempotent and guarded by `owns_lock` + PID.
                let runtime = app.state::<DesktopRuntime>();
                let owns = *runtime.owns_lock.lock().expect("owns_lock mutex poisoned");
                if owns {
                    nexus_api::lock::release_lock(
                        &nexus_api::lock::lock_path(&runtime.data_dir),
                        std::process::id(),
                    );
                }
            }
            _ => {}
        });
}

/// The pipeline [1] lock → [2] in-process server → [3] window.
///
/// Every fatal failure (unreadable lock, lock write impossible,
/// server start impossible) shows the native panel (message +
/// data directory path, SPEC-010) then exits with 1 — no data
/// overwritten in any case.
async fn bring_up(handle: AppHandle, data_dir: PathBuf) {
    let runtime = handle.state::<DesktopRuntime>();
    let plan = startup::plan(&data_dir);
    match plan {
        // Unreadable lock: native panel, no data overwritten, exit 1.
        startup::StartupPlan::CorruptLock { path, reason } => {
            fatal(
                &handle,
                format!(
                    "The lock file is unreadable — no data has been modified.\n\n\
                     File: {}\nDetail: {reason}\n\n\
                     Delete this file to restart the application.",
                    path.display()
                ),
            );
        }
        // Another live desktop: single-instance already handed over the
        // focus; this instance exits (0). This safety net only fires if
        // the plugin (DBus) did not see the existing instance.
        startup::StartupPlan::AnotherDesktop => {
            tracing::info!(
                target: "nexus_desktop",
                "another nexus desktop is running: exiting (focus already handed over)"
            );
            std::process::exit(0);
        }
        // A live nexus server already answers: NO second server, the
        // window opens its port directly (a single core, zero SQLite
        // conflict).
        startup::StartupPlan::ReuseServer { port } => {
            tracing::info!(
                target: "nexus_desktop",
                port,
                "reusing the running nexus server: no second server started"
            );
            open_window(handle, port);
        }
        // Lock missing or stale: lock created (placeholder before the
        // bind, real port rewritten next) then in-process server on :0.
        startup::StartupPlan::OwnServer => {
            let started_at = nexus_api::scan::rfc3339_now();
            let pid = std::process::id();
            if let Err(error) = startup::write_placeholder(&data_dir, pid, &started_at) {
                fatal(
                    &handle,
                    format!(
                        "Cannot write the lock file.\n\n\
                         Data directory: {}\nError: {error}",
                        data_dir.display()
                    ),
                );
                // `fatal` exits at panel close: no server,
                // no data, nothing else starts after that.
                return;
            }
            match server::start_in_process(&data_dir).await {
                Ok((addr, server_task, shutdown)) => {
                    let port = addr.port();
                    // Rewrites the lock with the real port observed after
                    // the :0 bind (the placeholder carried 0).
                    if let Err(error) = startup::write_with_port(&data_dir, pid, port, &started_at)
                    {
                        tracing::error!(
                            target: "nexus_desktop",
                            %error,
                            "server is listening but the lock could not be updated"
                        );
                    }
                    *runtime.owns_lock.lock().expect("owns_lock mutex poisoned") = true;
                    // SPEC-029: the shared signal handle (Delegate) and
                    // the server task live in the shared state — the
                    // single path will await them during the bounded drain.
                    *runtime.shutdown.lock().expect("shutdown mutex poisoned") = Some(shutdown);
                    *runtime
                        .server_task
                        .lock()
                        .expect("server_task mutex poisoned") = Some(server_task);
                    tracing::info!(
                        target: "nexus_desktop",
                        %addr,
                        data_dir = %data_dir.display(),
                        "in-process nexus server started on an ephemeral port"
                    );
                    open_window(handle, port);
                }
                Err(error) => {
                    // Fatal server startup error: we release the
                    // placeholder (our PID) then native panel with the
                    // message and the data directory path.
                    nexus_api::lock::release_lock(&nexus_api::lock::lock_path(&data_dir), pid);
                    fatal(
                        &handle,
                        format!(
                            "The local server failed to start.\n\n\
                             Data directory: {}\nError: {error}",
                            data_dir.display()
                        ),
                    );
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// The single shutdown path (SPEC-029, contract 1): SIGINT (ctrl-c), SIGTERM
// and window close (`CloseRequested`) ALL converge there. A
// single sequence: log of the trigger (name) → SPEC-019 shared signal
// (stop accepting, SSE finished, in-flight scans closed `cancelled` by the
// existing SPEC-023/024 semantics, git children killed with their group by
// the flag set in `serve_with_shutdown`'s shutdown branch) →
// BOUNDED wait for the server task + zero `running` run (5 s) → lock
// released → `app.exit(0)` — the process exits, the window disappears.
// ---------------------------------------------------------------------------

/// Arms the desktop's signal handlers (contracts 1 and 3):
/// SIGINT (`ctrl_c`, tokio supports it under Windows too) and SIGTERM
/// (`#[cfg(unix)]` — the Tauri desktop now owns them, the API is on
/// `Delegate`) follow THE SAME path as window close. The
/// handler stays armed during the WHOLE sequence: on the second signal
/// received, IMMEDIATE exit without waiting for the drain — safety
/// net (code 130 = 128+SIGINT; SIGTERM: 143, same convention).
fn arm_signal_handlers(handle: AppHandle) {
    tauri::async_runtime::spawn(async move {
        #[cfg(unix)]
        let mut sigterm =
            match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
                Ok(signal) => signal,
                Err(error) => {
                    // Without SIGTERM armed, SIGINT and the window suffice:
                    // the single path stays whole for the other triggers.
                    tracing::warn!(
                        target: "nexus_desktop",
                        %error,
                        "SIGTERM handler unavailable — SIGINT and window close still armed"
                    );
                    return;
                }
            };
        let mut armed = false;
        loop {
            #[cfg(unix)]
            let received: &'static str = tokio::select! {
                _ = tokio::signal::ctrl_c() => "SIGINT",
                _ = sigterm.recv() => "SIGTERM",
            };
            #[cfg(not(unix))]
            let received: &'static str = {
                // Same discard as the unix twin's `_ =` select arm:
                // the Result is consumed, never silently dropped.
                let _ = tokio::signal::ctrl_c().await;
                "SIGINT"
            };
            if armed {
                // Contract 3: second signal during shutdown = immediate
                // exit (128+signal, Unix convention — distinguishes the
                // forced from the graceful exit 0 and an error 1).
                tracing::warn!(
                    target: "nexus_desktop",
                    signal = received,
                    code = 128 + signal_code(received),
                    "second signal during shutdown — immediate exit without draining"
                );
                std::process::exit(128 + signal_code(received));
            }
            armed = true;
            tracing::info!(
                target: "nexus_desktop",
                signal = received,
                "shutdown signal received — starting the single shutdown path"
            );
            start_shutdown(handle.clone(), received.to_string());
        }
    });
}

/// The Unix exit code of a forced signal (`128 + number`): SIGINT →
/// 130, SIGTERM → 143, the bash convention (`$?` after a forced `^C`).
/// (SIGTERM does not exist under Windows — the branch is dead there.)
fn signal_code(signal: &str) -> i32 {
    match signal {
        "SIGINT" => 2,
        "SIGTERM" => 15,
        _ => 0,
    }
}

/// Starts THE single path if none has already started. Later
/// triggers (window close during shutdown, etc.) do nothing:
/// the running sequence ALWAYS ends in exit (contract 2), and the
/// second SIGNAL exits with 130 via [`arm_signal_handlers`] (contract 3).
fn start_shutdown(handle: AppHandle, trigger: String) {
    let runtime = handle.state::<DesktopRuntime>();
    let already = runtime.shutdown_started.swap(true, Ordering::SeqCst);
    if already {
        tracing::info!(
            target: "nexus_desktop",
            trigger = %trigger,
            "shutdown already in progress — ignoring extra trigger"
        );
        return;
    }
    tauri::async_runtime::spawn(shutdown_sequence(handle, trigger));
}

/// The shutdown sequence (contract 1, the 7 phases in order). The journal
/// carries one line per phase, target `nexus_desktop` (contract 5).
async fn shutdown_sequence(handle: AppHandle, trigger: String) {
    let started_at = Instant::now();
    // [1] log the trigger with its name.
    tracing::info!(
        target: "nexus_desktop",
        trigger = %trigger,
        "shutdown: stopping the in-process server"
    );
    let runtime = handle.state::<DesktopRuntime>();
    // [2] trigger the shared shutdown signal (SPEC-019): stop
    //     accepting, SSE streams end; [3] in-flight scans are closed
    //     `cancelled` by the existing SPEC-023/024 semantics (the jobs
    //     listen to the SAME signal — nothing is reinvented here); [4] the
    //     git children are killed with their group by the flag set in
    //     `serve_with_shutdown`'s shutdown branch (single point).
    let shutdown = runtime
        .shutdown
        .lock()
        .expect("shutdown mutex poisoned")
        .clone();
    if let Some(signal) = &shutdown {
        signal.trigger();
    }
    // [5] wait for the server task to finish then for the absence of
    //     `running` runs in the database — all BOUNDED to
    //     `DESKTOP_SHUTDOWN_GRACE`. The database is closed by the task's
    //     end (the pool lives in the router's state, dropped with it).
    let task = runtime
        .server_task
        .lock()
        .expect("server_task mutex poisoned")
        .take();
    let has_server_task = task.is_some();
    let bounded = async {
        if let Some(task) = task {
            let _ = task.await;
            tracing::info!(
                target: "nexus_desktop",
                "server task finished — connections stopped, database closed"
            );
            // Zero `running` runs left: the `cancelled` jobs (closing +
            // tmp purge in `spawn_blocking`) may finish AFTER the drain.
            let db_path = runtime.data_dir.join("nexus.db");
            match nexus_api::nexus_store::Store::open(&db_path).await {
                Ok(store) => loop {
                    match store.count_running_scan_runs().await {
                        Ok(0) => break,
                        Ok(left) => {
                            if started_at.elapsed() >= DESKTOP_SHUTDOWN_GRACE {
                                tracing::warn!(
                                    target: "nexus_desktop",
                                    left,
                                    "grace elapsed with runs still closing — proceeding to exit"
                                );
                                break;
                            }
                            tokio::time::sleep(Duration::from_millis(20)).await;
                        }
                        Err(error) => {
                            tracing::warn!(
                                target: "nexus_desktop",
                                %error,
                                "cannot count running scan runs — proceeding to exit"
                            );
                            break;
                        }
                    }
                },
                Err(error) => {
                    tracing::warn!(
                        target: "nexus_desktop",
                        %error,
                        "cannot reopen the database to check scan runs — proceeding to exit"
                    );
                }
            }
        }
    };
    if has_server_task
        && tokio::time::timeout(DESKTOP_SHUTDOWN_GRACE, bounded)
            .await
            .is_err()
    {
        // The bound cuts (contract 2: no prolonged intermediate
        // state) — a residual tmp is swept at the next boot
        // (SPEC-014 I7), no `running` ghost survives the process.
        tracing::warn!(
            target: "nexus_desktop",
            grace_secs = DESKTOP_SHUTDOWN_GRACE.as_secs(),
            "shutdown grace exceeded — exiting anyway"
        );
    }
    // Log "git children killed (count, if > 0)" (contract 5).
    let killed = nexus_core::git::cancelled_children();
    if killed > 0 {
        tracing::info!(
            target: "nexus_desktop",
            killed,
            "git children killed with their process groups"
        );
    }
    // [6] lock released (the `RunEvent::Exit` stays the last net —
    //     `release_lock` is idempotent and guarded by `owns_lock` + PID).
    let owns = *runtime.owns_lock.lock().expect("owns_lock mutex poisoned");
    if owns {
        nexus_api::lock::release_lock(
            &nexus_api::lock::lock_path(&runtime.data_dir),
            std::process::id(),
        );
        *runtime.owns_lock.lock().expect("owns_lock mutex poisoned") = false;
        tracing::info!(target: "nexus_desktop", "data lock released");
    }
    // [7] exit 0: the process exits, the window disappears (contract 2 —
    //     never a live window with a dead server).
    tracing::info!(
        target: "nexus_desktop",
        code = 0,
        elapsed_ms = started_at.elapsed().as_millis() as u64,
        "shutdown complete — exiting"
    );
    handle.exit(0);
}

/// Creates the main window (1440×900, title "Nexus // Katana") on the
/// main thread (GTK requires it) and navigates it to
/// `http://127.0.0.1:<port>` — the same SPA as the web.
fn open_window(handle: AppHandle, port: u16) {
    let url =
        tauri::Url::parse(&format!("http://127.0.0.1:{port}")).expect("loopback URL always parses");
    let window_handle = handle.clone();
    let outcome = handle.run_on_main_thread(move || {
        // The WebView talks to 127.0.0.1: the SPEC-005 Host guard
        // stays satisfied, no extra HTTP configuration.
        let builder = WebviewWindowBuilder::new(&window_handle, "main", WebviewUrl::External(url))
            .title("Nexus // Katana")
            .inner_size(1440.0, 900.0)
            .min_inner_size(960.0, 600.0)
            // SPEC-064 (D1a) — arms the webview clipboard: wry leaves
            // `clipboard: false` on Linux/Windows, so `navigator.clipboard`
            // is unavailable in the desktop webview until this call. The
            // window is served from `http://127.0.0.1` (a secure context):
            // the device flow's "Copy" button writes the code with
            // `navigator.clipboard.writeText`, zero new dependency. The
            // official clipboard-manager plugin stays the documented
            // fallback if a manual OS proof fails (SPEC-064 contract 6).
            .enable_clipboard_access();
        // SPEC-028 — the visible title bar is the SPA's topbar
        // (dark tokens, 0 px of extra height). Linux/Windows:
        // native decorations removed — the three buttons and the 8
        // resize areas are on the SPA side (without these areas, a
        // decoration-less window cannot resize at all under GTK,
        // tauri#16266). macOS: decorations kept, native bar rendered
        // transparent with the floating traffic lights over the content
        // (TitleBarStyle::Overlay) — no custom buttons there.
        #[cfg(any(target_os = "linux", target_os = "windows"))]
        let builder = builder.decorations(false);
        #[cfg(target_os = "macos")]
        let builder = builder.title_bar_style(tauri::TitleBarStyle::Overlay);
        if let Err(error) = builder.build() {
            fatal(
                &window_handle,
                format!("The window could not be created.\n\nError: {error}"),
            );
        }
    });
    if let Err(error) = outcome {
        fatal(
            &handle,
            format!("The window could not be scheduled.\n\nError: {error}"),
        );
    }
}

/// The native error panel (dialog plugin): message + data
/// directory, then exit 1 at close. Non-blocking `show()` —
/// callable from the main thread as well as from a task.
fn fatal(handle: &AppHandle, message: String) {
    tracing::error!(target: "nexus_desktop", "{message}");
    handle
        .dialog()
        .message(message)
        .title("Nexus // Katana — startup failed")
        .kind(tauri_plugin_dialog::MessageDialogKind::Error)
        .show(|_confirmed| std::process::exit(1));
}
