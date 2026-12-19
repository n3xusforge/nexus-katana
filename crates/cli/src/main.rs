//! The `nexus` binary (SPEC-005):
//!
//! - `nexus serve [--port 8311] [--bind 127.0.0.1] [--data-dir <dir>]`:
//!   applies migrations at startup ([`nexus_store::Store::open`]),
//!   serves the API on the loopback only, structured `tracing` logging,
//!   UI resolved per SPEC-016: disk first (`NEXUS_UI_DIST` then
//!   `<cwd>/ui/dist` — dev loop, documented override), the EMBEDDED
//!   compile-time table as last resort (`resolve_ui_source`),
//!   otherwise `/` answers with the clear message; the startup log names
//!   the retained source (`ui = …`); as soon as the server runs, an icon
//!   tray (SPEC-040, ksni/StatusNotifierItem, Linux) offers "Open
//!   dashboard" and "Quit" — the same SPEC-019 shutdown path as
//!   ctrl-c; `--no-tray` disables it, a missing SNI host is a
//!   non-fatal log line;
//! - `nexus scan [--project <id> | --all]`: synchronous rescan.
//!
//! Exit codes (SPEC-005 mission): `0` ok, `1` runtime error,
//! `2` usage (clap).
//!
//! The bind is restricted to the loopback: `--bind 0.0.0.0` (or any
//! non-local interface) is refused BEFORE listening (SPEC-005, "fatal
//! error at startup") — exit 1. ONLY exception (SPEC-011, Docker
//! contract): `0.0.0.0` passes if `NEXUS_CONTAINER=1` is set (official
//! Dockerfile) — behind a container network, publishing the port
//! `-p 8311:8311` requires listening on the unspecified address.
//!
//! Data directory ("first run" mission): the default of
//! `--data-dir`/`--db` is the SPEC-010 OS root — the SAME as the
//! GitHub cache ([`nexus_api::server::default_data_dir`], single
//! resolution) — so the real default is the one docs and the UI announce
//! and no relative `nexus-data/` pollutes the user's repository.
//! An explicit value stays sovereign as is (`--data-dir /data`
//! : SPEC-011 Docker contract; `--data-dir ./x`: local directory). The
//! directory is created recursively with 0700 when needed (where it
//! matters most: `nexus_store::Store::open` for the database,
//! `nexus_api::lock::write_lock` for the lock) — a preexisting directory
//! keeps its permissions.

use std::net::IpAddr;
use std::path::PathBuf;

use anyhow::Context;
use clap::{Parser, Subcommand};
use nexus_store::models::ProjectStatus;

/// SPEC-040: the tray icon of `nexus serve` (ksni, D2-A) — module
/// detailed in [`crate::tray`].
mod tray;

/// The `nexus` CLI — the project's single entry point.
#[derive(Debug, Parser)]
#[command(
    name = "nexus",
    about = "nexus-katana: local server and scans",
    version
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Serves the HTTP API on the loopback (migrations applied at
    /// startup).
    Serve {
        /// Listening port (default 8311).
        #[arg(long, default_value_t = 8311)]
        port: u16,
        /// Listening interface — loopback only
        /// (127.0.0.1, ::1 or localhost; anything else is refused).
        #[arg(long, default_value = "127.0.0.1")]
        bind: String,
        /// SQLite database directory (`<data-dir>/nexus.db`, created if
        /// missing, 0700 on Unix). DEFAULT: the platform data
        /// directory — the same root as the GitHub cache (SPEC-014),
        /// the one docs and the UI announce: `~/.local/share/nexus-katana`
        /// on Linux, `~/Library/Application Support/nexus-katana` on
        /// macOS, `%LOCALAPPDATA%\nexus-katana` on Windows. An explicit
        /// value stays sovereign (`--data-dir /data`: Docker
        /// contract SPEC-011; `--data-dir ./x`: local directory).
        #[arg(long)]
        data_dir: Option<PathBuf>,
        /// GitHub cache directory (SPEC-014: `mirrors/` + `tmp/`
        /// live under it; default = NEXUS_CACHE_DIR variable, otherwise the
        /// spec's OS path: ~/.local/share/nexus-katana on Linux).
        #[arg(long)]
        cache_dir: Option<PathBuf>,
        /// Disables the tray icon (SPEC-040) — for headless
        /// servers (SSH session, WM without a notification area): no
        /// registration attempted, a log line notes it, the shutdown
        /// behavior (ctrl-c/SIGTERM) is unchanged.
        #[arg(long)]
        no_tray: bool,
    },
    /// Rescans one project (`--project <id>`) or all (`--all`).
    Scan {
        /// Id of the project to rescan.
        #[arg(long, conflicts_with = "all")]
        project: Option<i64>,
        /// Rescans all projects.
        #[arg(long, conflicts_with = "project")]
        all: bool,
        /// The SQLite database to open. DEFAULT:
        /// `<platform data directory>/nexus.db` — the SAME database as
        /// `nexus serve` (SPEC-010).
        #[arg(long)]
        db: Option<PathBuf>,
    },
    /// Local diagnostics — SPEC-013: the table's 9 checks
    /// (git, data directory, database + integrity_check, schema, keyring,
    /// mirrors/quota, projects in error + remedies, time zones, version)
    /// and the last scan readout. Exit 0 if everything is green, 1
    /// otherwise. The token boolean is displayed, NEVER its value
    /// (SPEC-009).
    Doctor {
        /// SQLite database directory (`<data_dir>/nexus.db`, created if
        /// missing — same rules as `nexus serve`). DEFAULT: the platform
        /// data directory (same root as the cache,
        /// SPEC-014).
        #[arg(long)]
        data_dir: Option<PathBuf>,
    },
    /// GitHub auth via device flow (SPEC-009): displays the
    /// verification URL and the user code (to type BY HAND — nexus
    /// NEVER opens the browser), waits for the authorization by polling at
    /// the exact interval (`slow_down`: +5 s cumulative), then stores the
    /// token in the OS keyring.
    Login {
        /// The SQLite database (reads the `github_oauth_base` setting).
        /// DEFAULT: `<platform data directory>/nexus.db` — the SAME
        /// database as `nexus serve` (SPEC-010).
        #[arg(long)]
        db: Option<PathBuf>,
    },
    /// GitHub logout (SPEC-009): removes the keyring entry.
    /// Revocation on the GitHub SIDE stays manual:
    /// [`nexus_core::links::OAUTH_APPS_URL`] (SPEC-064).
    Logout,
}

fn main() {
    // Structured logging (SPEC-013): init shared with the desktop —
    // RUST_LOG filter (default `info`, scan spans at debug), anti-secret
    // filter (keyring token banned from outputs), stdout only for the CLI.
    // The token is read once here; a keyring failure NEVER blocks
    // startup (the filter will register less, the patterns stay).
    let token = nexus_core::auth::default_token_store().get().ok().flatten();
    if let Err(error) = nexus_api::logging::init(nexus_api::logging::LogInit { file: None, token })
    {
        eprintln!("nexus: cannot initialize logging: {error}");
        std::process::exit(1);
    }

    let cli = Cli::parse();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");

    let code = match cli.command {
        Command::Serve {
            port,
            bind,
            data_dir,
            cache_dir,
            no_tray,
        } => {
            let data_dir = data_dir.unwrap_or_else(nexus_api::server::default_data_dir);
            runtime.block_on(cmd_serve(port, &bind, &data_dir, cache_dir, no_tray))
        }
        Command::Scan { project, all, db } => {
            let db = default_db(db);
            runtime.block_on(cmd_scan(project, all, &db))
        }
        Command::Doctor { data_dir } => {
            let data_dir = data_dir.unwrap_or_else(nexus_api::server::default_data_dir);
            cmd_doctor(&data_dir)
        }
        Command::Login { db } => {
            let db = default_db(db);
            runtime.block_on(cmd_login(&db))
        }
        Command::Logout => cmd_logout(),
    };
    std::process::exit(code);
}

/// The `--db` default: the platform data directory's database — the SAME
/// as `nexus serve` ([`nexus_api::server::default_data_dir`], single
/// resolution inherited from the cache). An explicit value stays sovereign.
fn default_db(db: Option<PathBuf>) -> PathBuf {
    db.unwrap_or_else(|| nexus_api::server::default_data_dir().join("nexus.db"))
}

/// `nexus serve` — 0 ok, 1 runtime error (refused bind, busy port…).
///
/// SPEC-010, cohabitation with the desktop app: the lock
/// `<data_dir>/nexus.lock` (kind=serve) is written AFTER the bind, with the
/// real port (whatever `--port`/`--bind`), then removed at clean
/// shutdown — SIGINT (ctrl-c, internal graceful server shutdown) as
/// well as SIGTERM. A brutal shutdown (SIGKILL, crash) leaves the lock:
/// the live-PID check (`nexus_api::lock::pid_alive`) invalidates it at
/// the next startup.
///
/// SPEC-019: SIGINT as well as SIGTERM hand control back EVEN if a tab
/// keeps the SSE stream `/api/events` open — both signals trigger
/// the shared shutdown signal (the streams finish), the drain is bounded
/// (3 s on the nexus-api side) and the lock is removed here, in every case.
///
/// SPEC-040: as soon as the server runs (bind done, lock written, startup
/// log emitted), a tray icon is registered when the OS exposes
/// a StatusNotifierItem host (ksni, D2-A) — menu "Open dashboard"
/// (real bind URL) and "Quit" (THE SPEC-019 shutdown path).
/// `--no-tray` short-circuits the attempt; a missing SNI host is a
/// NON-fatal log line (the server runs without an icon, never
/// the reverse); the icon is unregistered before exit in every
/// clean path.
async fn cmd_serve(
    port: u16,
    bind: &str,
    data_dir: &std::path::Path,
    cache_dir: Option<PathBuf>,
    no_tray: bool,
) -> i32 {
    // The bind is checked BEFORE any listening: outside the loopback → fatal
    // (SPEC-005: "the server refuses to bind anything but 127.0.0.1").
    let bind_ip: IpAddr = match nexus_api::server::parse_bind(bind) {
        Ok(ip) => ip,
        Err(message) => {
            eprintln!("nexus serve: {message}");
            return 1;
        }
    };
    // SINGLE resolution of the UI source (SPEC-016): NEXUS_UI_DIST >
    // <cwd>/ui/dist > embedded table > message. No more duplicated
    // "ui/dist" literal (config + log): the logged value is exactly
    // the served source.
    let ui = nexus_api::server::resolve_ui_source();
    let config = nexus_api::server::ServerConfig {
        bind: bind_ip,
        port,
        data_dir: data_dir.to_path_buf(),
        ui: ui.clone(),
        mirrors_dir: cache_dir,
        // SPEC-029: the CLI stays on `Intercept` — the API installs the
        // ctrl-c in its task (SPEC-019 behavior exactly
        // unchanged), SIGTERM stays caught here.
        signal_policy: nexus_api::server::SignalPolicy::Intercept,
    };
    // SPEC-019: the shutdown signal is INJECTED so the SIGTERM caught
    // below triggers THE SAME signal as the ctrl-c handled inside the
    // server task — the SSE streams finish in both cases. It is
    // ALSO the handle the tray menu "Quit" triggers (SPEC-040):
    // a single shutdown path.
    let shutdown = nexus_api::server::Shutdown::new();
    run_serve(config, shutdown, no_tray).await
}

/// The core of `nexus serve` (SPEC-040: extracted so the shutdown test
/// through the menu injects ITS OWN shared signal — the same function as
/// the real path): bind + lock + startup log + tray + shutdown
/// (SIGTERM caught here, ctrl-c inside the server task) + lock removed
/// + icon unregistered before exit.
async fn run_serve(
    config: nexus_api::server::ServerConfig,
    shutdown: nexus_api::server::Shutdown,
    no_tray: bool,
) -> i32 {
    use nexus_api::lock::{self, LockKind};

    // SPEC-019, amended by SPEC-063: the SIGTERM listener is ARMED at
    // the entry of serve — BEFORE the bind — so a stop signal arriving
    // during the startup (tray attempt included) is buffered by the
    // signal driver and taken at the select below, instead of killing
    // the process with the default disposition while it already answers
    // requests. (CI flake: MSRV data_dir test saw exit None — killed by
    // signal — because the arming used to happen after the tray start.)
    #[cfg(unix)]
    let mut sigterm = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        .expect("SIGTERM handler");

    // The data directory is picked up BEFORE `config` is consumed
    // by the server (lock, log, tray URL).
    let data_dir = config.data_dir.clone();
    let ui = config.ui.clone();
    let (addr, handle) =
        match nexus_api::server::serve_with_shutdown(config, shutdown.clone()).await {
            Ok(pair) => pair,
            Err(error) => {
                eprintln!("nexus serve: cannot start: {error}");
                return 1;
            }
        };
    // Cohabitation lock: AFTER the bind, with the REAL port observed.
    let lock_file = lock::lock_path(&data_dir);
    let entry = lock::entry(std::process::id(), addr.port(), LockKind::Serve);
    if let Err(error) = lock::write_lock(&lock_file, &entry) {
        // Without a lock, a desktop started later would spawn a second core
        // on the same directory: we refuse to serve without a lock.
        eprintln!("nexus serve: cannot write the lock file: {error}");
        handle.abort();
        return 1;
    }
    // SPEC-016: the `ui` field names the REAL served source — disk
    // path, `embedded`, or the exact degraded-case string.
    tracing::info!(
        target: "nexus_cli",
        address = %addr,
        data_dir = %data_dir.display(),
        lock = %lock_file.display(),
        ui = nexus_api::server::ui_source_log_value(&ui),
        "nexus serve started (ctrl-c to stop)"
    );
    // SPEC-040: the tray exists only if the server REALLY runs —
    // created exactly like the lock, AFTER bind + lock + log, with
    // the observed bind URL (`::1` included). Every issue is a log
    // line, never fatal.
    let tray = tray::start(tray::dashboard_url(&addr), shutdown.clone(), no_tray).await;
    // Shutdown (SPEC-019): ctrl-c is handled INSIDE the server task — it
    // triggers the shared signal, the SSE streams finish, the drain
    // (bounded to 3 s on the nexus-api side) completes and the task ends.
    // SIGTERM is intercepted HERE — the listener was armed at the entry
    // (before the bind, SPEC-063) — the CLI owns its signals: the Tauri
    // desktop embedding the same `serve` must not see its SIGTERM caught —
    // and it triggers THE SAME shared signal, then waits for the drain
    // (bounded) to end rather than aborting the task in flight.
    #[cfg(unix)]
    {
        // `pin!`: the server task stays awaited after the select (the
        // JoinHandle is not cloneable and select! consumes what it listens to).
        let mut server = std::pin::pin!(handle);
        tokio::select! {
            _ = server.as_mut() => {},
            _ = sigterm.recv() => {
                tracing::info!(target: "nexus_cli", "SIGTERM: stopping nexus serve");
                shutdown.trigger();
                let _ = server.as_mut().await;
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = handle.await;
    }
    // SPEC-040 (contract 3): the icon leaves the notification area BEFORE
    // the process exits in EVERY clean path (ctrl-c, SIGTERM, "Quit"
    // from the menu — unregistration is idempotent: already gone at the click).
    tray.shutdown().await;
    // Clean shutdown (SIGINT as well as SIGTERM): the lock is removed.
    lock::release_lock(&lock_file, std::process::id());
    0
}

/// `nexus scan` — 0 ok, 1 runtime error. `--project` and `--all` are
/// mutually exclusive; with neither, a usage error (2).
async fn cmd_scan(project: Option<i64>, all: bool, db: &std::path::Path) -> i32 {
    if !all && project.is_none() {
        eprintln!("nexus scan: specify --project <id> or --all");
        return 2;
    }
    let store = match nexus_store::Store::open(db).await {
        Ok(store) => store,
        Err(error) => {
            eprintln!("nexus scan: cannot open the database: {error}");
            return 1;
        }
    };
    let projects = match project {
        Some(id) => {
            let found = store
                .get_project(id)
                .await
                .context("reading project")
                .inspect_err(|error| eprintln!("nexus scan: {error}"))
                .ok()
                .flatten();
            match found {
                Some(row) => vec![row],
                None => {
                    eprintln!("nexus scan: project {id} not found");
                    return 1;
                }
            }
        }
        None => match store.list_projects().await {
            Ok(rows) => rows,
            Err(error) => {
                eprintln!("nexus scan: {error}");
                return 1;
            }
        },
    };
    if projects.is_empty() {
        println!("no project to scan");
        return 0;
    }
    let mut failures = 0_usize;
    let mirrors = nexus_core::MirrorManager::new(nexus_api::server::cache_dir());
    let github = std::sync::Arc::new(nexus_core::GithubAuth::new(
        nexus_core::auth::default_token_store(),
    ));
    for row in &projects {
        let report = nexus_api::scan::scan_project_to_store(
            &store,
            &mirrors,
            &github,
            row,
            nexus_api::scan::now_fixed(),
            // Synchronous CLI: the project's current state is captured here
            // (the run opening records the state to restore in case
            // of cancellation). The run is opened INSIDE the scan (no
            // detached job on the CLI side — pre-SPEC-024 behavior).
            nexus_api::scan::RunJournal::OpenNow {
                previous_status: row.status().ok().filter(|s| *s != ProjectStatus::Running),
            },
            None,
        )
        .await;
        let status = report.status.as_str();
        match report.error {
            Some(error) => {
                println!("project {} ({}): {status} — {error}", row.id, row.name);
                failures += 1;
            }
            None => {
                println!(
                    "project {} ({}): {status} ({} warning(s), {} ms)",
                    row.id,
                    row.name,
                    report.warnings.len(),
                    report.duration_ms
                );
            }
        }
    }
    i32::from(failures > 0)
}

// ---------------------------------------------------------------------------
// SPEC-009 — auth GitHub : doctor / login (device flow) / logout
// ---------------------------------------------------------------------------

/// `nexus doctor` — SPEC-013: the table's 9 checks + the last scan
/// readout. Each line carries its remedy (`remedy: …` indented). Exit 0
/// if everything is green, 1 otherwise. The token boolean is displayed,
/// NEVER its value (SPEC-009).
fn cmd_doctor(data_dir: &std::path::Path) -> i32 {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");
    let tokens = nexus_core::auth::default_token_store();
    let report = runtime.block_on(nexus_api::doctor::run_checks(
        nexus_api::doctor::DoctorContext {
            data_dir,
            tokens: tokens.as_ref(),
            cache_dir: nexus_api::server::cache_dir(),
            version: env!("CARGO_PKG_VERSION"),
            semantics_revision: nexus_api::scan::semantics_revision(),
        },
    ));
    print!("{}", report.format());
    i32::from(!report.ok())
}

/// `nexus login` — device flow (SPEC-009), CLI version of the `/settings`
/// flow: start → displays the LINK (to open yourself) and the code →
/// polling loop at the exact interval (default 5 s, `slow_down`: +5 s
/// cumulative) → keyring storage. Expires at `expires_in` with the
/// "expired" message. The token is NEVER displayed nor logged; the output
/// carries only GitHub's display fields (`user_code`, `verification_uri`).
async fn cmd_login(db: &std::path::Path) -> i32 {
    let store = match nexus_store::Store::open(db).await {
        Ok(store) => store,
        Err(error) => {
            eprintln!("nexus login: cannot open the database: {error}");
            return 1;
        }
    };
    let settings = match nexus_api::settings::GithubSettings::load(&store).await {
        Ok(settings) => settings,
        Err(error) => {
            eprintln!("nexus login: cannot read the settings: {error}");
            return 1;
        }
    };
    let client = nexus_core::DeviceFlowClient::new(&settings.oauth_base);
    let tokens = nexus_core::auth::default_token_store();

    let start = match client.start() {
        Ok(start) => start,
        Err(error) => {
            eprintln!("nexus login: {error}");
            return 1;
        }
    };
    println!(
        "Open {} in a browser and enter the code: {}",
        start.verification_uri, start.user_code
    );
    println!(
        "(nexus never opens the browser — requested scopes: {}; expires in {} s)",
        nexus_core::auth::GITHUB_SCOPE,
        start.expires_in
    );

    match login_run(&client, &settings, tokens.as_ref(), &start).await {
        Ok(login) => {
            println!(
                "GitHub connected ({login}) — ghu_/ghr_ bundle stored in the OS keyring. \
                 Install the App on your account for private repos: {}",
                nexus_core::links::GITHUB_APP_INSTALL_URL
            );
            0
        }
        Err(message) => {
            eprintln!("nexus login: {message}");
            1
        }
    }
}

/// The CLI polling loop (same semantics as the API handler: wait for
/// the interval BEFORE each request, cumulative `slow_down`, give up at
/// `expires_in` with the "expired" message). On authorization: the
/// `login` is read (`GET /user`, SPEC-022), THEN the `ghu_`/`ghr_`
/// bundle is written to the keyring — keyring failure = explicit error
/// (SPEC-009). Returns the connected login (never a token value).
async fn login_run(
    client: &nexus_core::DeviceFlowClient,
    settings: &nexus_api::settings::GithubSettings,
    tokens: &dyn nexus_core::TokenStore,
    start: &nexus_core::auth::DeviceFlowStart,
) -> Result<String, String> {
    let mut session =
        nexus_core::DeviceFlowSession::new(start.clone(), chrono::Utc::now().timestamp());
    loop {
        std::thread::sleep(std::time::Duration::from_secs(session.interval));
        if session.expired_at(chrono::Utc::now().timestamp()) {
            return Err("expired".to_string());
        }
        let poll = client
            .poll(&session.device_code)
            .map_err(|error| error.to_string())?;
        match session.apply(poll) {
            nexus_core::SessionPoll::Pending { interval: next } => {
                println!("waiting for authorization… (polling every {next} s)");
            }
            nexus_core::SessionPoll::Authorized { grant } => {
                // The login: `GET /user` with the received ghu_ (on
                // api.github.com, setting `github_api_base`).
                let api = nexus_core::GithubApi::new(&settings.api_base);
                let login = api
                    .authenticated_user(&grant.access_token, chrono::Utc::now().timestamp())
                    .map_err(|error| format!("cannot read the GitHub login: {error}"))?;
                let bundle = nexus_core::TokenBundle::from_grant(
                    grant,
                    login,
                    chrono::Utc::now().timestamp(),
                );
                nexus_core::auth::store_bundle(tokens, &bundle)
                    .map_err(|error| error.to_string())?;
                return Ok(bundle.login);
            }
            nexus_core::SessionPoll::Expired => return Err("expired".to_string()),
            nexus_core::SessionPoll::Denied => {
                return Err("github authorization denied".to_string());
            }
            nexus_core::SessionPoll::Error(code) => {
                return Err(format!("github device flow: {code}"));
            }
        }
    }
}

/// `nexus logout` — SPEC-009: purges the keyring entry
/// (service `nexus-katana`, entry `github`). Revocation on GitHub's side
/// stays manual: [`nexus_core::links::OAUTH_APPS_URL`] (SPEC-064: no
/// message writes the URL in hard).
fn cmd_logout() -> i32 {
    let tokens = nexus_core::auth::default_token_store();
    match tokens.delete() {
        Ok(()) => {
            println!(
                "GitHub token removed from the OS keyring. To revoke access on the GitHub side: {}",
                nexus_core::links::OAUTH_APPS_URL
            );
            0
        }
        Err(error) => {
            eprintln!("nexus logout: {error}");
            1
        }
    }
}
