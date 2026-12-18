//! Application state, router and server startup (SPEC-005).
//!
//! Local security (non-negotiable, SPEC-005 mission):
//!
//! - the server binds **only the loopback**: `--bind` outside
//!   `127.0.0.1` / `::1` / `localhost` is rejected before any listen
//!   (fatal error, exit ≠ 0 on the CLI side);
//! - the [`guards::host_guard`] middleware checks the `Host` header
//!   (anti DNS-rebinding, 403 outside the allowlist) on all routes;
//! - [`guards::content_type_guard`] refuses mutations without
//!   `Content-Type: application/json` (415).
//!
//! No authentication (single local user, scope settled by
//! SPEC-005), no CORS (the UI is served same-origin).

use std::collections::HashMap;
use std::future::IntoFuture;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::Mutex as AsyncMutex;
use tracing::Instrument;

use nexus_core::MirrorManager;
use nexus_core::auth::DeviceFlowSession;
use nexus_store::Store;
use nexus_store::models::ProjectRow;

use crate::events::Events;
pub use crate::shutdown::Shutdown;

/// The GitHub CACHE folder (SPEC-014): `mirrors/` and `tmp/` live
/// below it. The tests/CI override (`NEXUS_CACHE_DIR`, carried by the CLI
/// and the application state) else the OS path of the spec
/// (`~/.local/share/nexus-katana/`…).
#[must_use]
pub fn cache_dir() -> PathBuf {
    std::env::var_os("NEXUS_CACHE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(nexus_core::sources::github::MirrorManager::default_root)
}

/// The default DATA folder (SPEC-010): the SAME OS root as the
/// cache — `~/.local/share/nexus-katana` on Linux,
/// `~/Library/Application Support/nexus-katana` on macOS,
/// `%LOCALAPPDATA%\nexus-katana` on Windows. It is the default of
/// `--data-dir`/`--db` of the CLI ("first run" mission: the
/// actual default must be the one the app announces — docs/github-mode.md,
/// `/settings` text of SPEC-015 — and never pollute the user's
/// repo with a relative `nexus-data/`); an explicit value stays
/// sovereign as is (`--data-dir /data`: Docker contract
/// SPEC-011; `--data-dir ./x`: local folder). The resolution is that
/// of the cache ([`nexus_core::sources::github::MirrorManager::default_root`])
/// — never a second implementation.
#[must_use]
pub fn default_data_dir() -> PathBuf {
    nexus_core::sources::github::MirrorManager::default_root()
}

/// The UI source resolved at startup (SPEC-016): what `GET /` and the
/// non-API routes will serve during the whole life of the server.
///
/// SETTLED priority (decision 2): the disk WINS — the UI dev loop
/// (`npm run build --prefix ui` + relaunch, without recompiling the Rust)
/// requires it, and `NEXUS_UI_DIST` is already the first priority of the
/// desktop (SPEC-010): a single override semantics. The embedded table
/// (build table of [`crate::ui_embed`]) only enters as a last resort,
/// before the absence message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UiSource {
    /// VALIDATED disk folder (contains `index.html`) — override
    /// `NEXUS_UI_DIST`, `<cwd>/ui/dist`, or the candidate already resolved
    /// by the caller (SPEC-010 desktop chain). Served file by file at
    /// each request: the dev loop stays alive without a rebuild.
    Disk(PathBuf),
    /// Embedded table at compile time ([`crate::ui_embed`]) — a
    /// distributed binary serves its dashboard without an extra file.
    Embedded,
    /// Nothing to serve (compiled without `ui/dist`, no valid disk folder)
    /// : clear message on `/` and non-API routes.
    Absent,
}

/// The PURE variant of [`resolve_ui_source`]: the first disk candidate
/// containing an `index.html` wins; else the embedded one if the table is
/// non-empty; else [`UiSource::Absent`]. Tested by INJECTION (tempdirs,
/// flag) — never by depending on the machine disk (SPEC-001).
///
/// `disk_candidates` materializes the caller's priority chain:
/// CLI = `[NEXUS_UI_DIST, <cwd>/ui/dist]` (SPEC-016 §3), desktop = the
/// result of ITS documented chain (SPEC-010: override, cwd, neighbors of
/// the exe) — 0 or 1 candidate, the embedded coming next.
pub fn resolve_ui_source_with<I, T>(disk_candidates: I, embedded_available: bool) -> UiSource
where
    I: IntoIterator<Item = T>,
    T: AsRef<Path>,
{
    for dir in disk_candidates {
        let dir = dir.as_ref();
        if dir.join("index.html").is_file() {
            return UiSource::Disk(dir.to_path_buf());
        }
    }
    if embedded_available {
        UiSource::Embedded
    } else {
        UiSource::Absent
    }
}

/// Disk candidates of the CLI (SPEC-016 §3): the `NEXUS_UI_DIST`
/// override (the SAME variable as the desktop, SPEC-010) then
/// `<cwd>/ui/dist` — the historical behavior of the CLI, preserved and
/// dev loop.
fn cli_disk_candidates() -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(dir) = std::env::var_os("NEXUS_UI_DIST") {
        candidates.push(PathBuf::from(dir));
    }
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd.join("ui/dist"));
    }
    candidates
}

/// The CLI resolution: [`cli_disk_candidates`] then the embedded
/// ([`crate::ui_embed::ui_embedded_available`]) then [`UiSource::Absent`].
/// Pure in its skeleton ([`resolve_ui_source_with`]); env and CWD are
/// only read here, once, at startup.
#[must_use]
pub fn resolve_ui_source() -> UiSource {
    resolve_ui_source_with(
        cli_disk_candidates(),
        crate::ui_embed::ui_embedded_available(),
    )
}

/// Re-export of the embedding flag (SPEC-016): the desktop composes ITS
/// resolution chain with it, without depending on the internal
/// `ui_embed` module.
pub use crate::ui_embed::ui_embedded_available;

/// The EXACT value of the `ui` field of the `nexus serve` startup line
/// (SPEC-016, "Exact messages"): the log always names the retained
/// source — disk path, `embedded`, or the degraded-case string.
#[must_use]
pub fn ui_source_log_value(source: &UiSource) -> String {
    match source {
        UiSource::Disk(dir) => dir.display().to_string(),
        UiSource::Embedded => "embedded".to_string(),
        UiSource::Absent => "absent from the binary — compiled without ui/dist (npm run build --prefix ui then rebuild to embed the dashboard)".to_string(),
    }
}

/// Shared state of the application.
#[derive(Clone)]
pub struct AppState {
    /// The SQLite database (pool + migrations applied at opening).
    pub store: Store,
    /// SSE broadcaster (`/api/events`).
    pub events: Events,
    /// The cache of the GitHub sources (SPEC-008/014) — ls-remote,
    /// ephemeral clones, persistent mirrors, quotas and rate-limit buffer.
    pub mirrors: MirrorManager,
    /// The storage of the GitHub bundle (SPEC-022): OS keyring for
    /// binaries, memory for tests — [`nexus_core::TokenStore`] trait,
    /// never a disk fallback.
    pub tokens: Arc<dyn nexus_core::TokenStore>,
    /// The token resolver (SPEC-022): `ghu_`/`ghr_` bundle +
    /// single-flight refresh (mutex) — the same store as
    /// [`AppState::tokens`], shared by all routes (auth status, repos,
    /// scans).
    pub github: Arc<nexus_core::GithubAuth>,
    /// The OAuth device flow in progress (SPEC-009): `device_code`,
    /// `user_code`, interval — LIVE memory only (neither database nor
    /// disk). The tokio lock SERIALIZES the polls: two simultaneous
    /// calls wait their turn, each re-waits the current
    /// interval before its request — never a burst.
    pub auth_flow: Arc<AsyncMutex<Option<DeviceFlowSession>>>,
    /// One lock per project: a second concurrent scan → 409
    /// `scan_in_progress` (SPEC-005). The guard is TAKEN by the request
    /// and moved into the detached job (`crate::jobs::ScanJobs`) — the
    /// 409 stays synchronously decidable, and `DELETE` benefits from
    /// the same lock during a scan (409, SPEC-023).
    scan_locks: Arc<Mutex<HashMap<i64, Arc<AsyncMutex<()>>>>>,
    /// The launcher of the detached scan jobs (SPEC-023): the scan leaves
    /// the request, the progression lives in the SSE stream, a disconnect
    /// cancels nothing, the server shutdown closes the runs
    /// `cancelled`.
    pub jobs: crate::jobs::ScanJobs,
    /// Git listing cache per project (SPEC-013, p95 summary budget):
    /// the invalidation key is the mtime of `.git/index` — `git
    /// ls-files` reflects the index EXACTLY, the oracle stays the same,
    /// only the redundant subprocesses disappear (one stat per project).
    /// `.git` file (linked worktree) → no cache, subprocess at each
    /// call (behavior from before).
    roadmap_cache: Arc<Mutex<HashMap<i64, RoadmapCacheEntry>>>,
    /// The UI source resolved at startup (SPEC-016): disk first,
    /// embedded table as a last resort, [`UiSource::Absent`] = clear
    /// message. Decided by the caller (`resolve_ui_source*`), stored as
    /// is — the tests inject it, never deduced from the machine's
    /// disk.
    ui: UiSource,
    /// The shared stop signal (SPEC-019): `serve`/`serve_with_shutdown`
    /// trigger it (ctrl-c, SIGTERM of the CLI, injection), the `/api/events`
    /// SSE streams listen to it and END — without it, the graceful
    /// drain of axum waited for the closing of a connection that never
    /// came (ctrl-c without effect as long as a tab kept the stream).
    pub shutdown: Shutdown,
}

/// An entry of the roadmap cache: the git index of the project + the tracked
/// list (shared by Arc — entries are cloned outside the lock).
#[derive(Debug, Clone)]
pub struct RoadmapCacheEntry {
    /// The observed mtime of `<path>/.git/index` at capture time.
    pub index_mtime: Option<std::time::SystemTime>,
    /// The tracked roadmap files (post-glob filter, sorted).
    pub files: Arc<Vec<String>>,
}

impl AppState {
    #[must_use]
    pub fn new(store: Store, ui: UiSource) -> Self {
        Self::with_cache_dir(store, ui, cache_dir())
    }

    /// Like [`AppState::new`], with an explicit cache folder — the
    /// integration tests isolate their cache in a temporary folder.
    /// The GitHub token goes into the real OS keyring (binaries).
    #[must_use]
    pub fn with_cache_dir(store: Store, ui: UiSource, cache_dir: PathBuf) -> Self {
        Self::with_token_store(
            store,
            ui,
            cache_dir,
            nexus_core::auth::default_token_store(),
        )
    }

    /// Like [`AppState::with_cache_dir`], with an explicit
    /// [`nexus_core::TokenStore`] — the integration tests inject the memory
    /// store (SPEC-009: the OS keyring does not exist on a machine without
    /// keyring).
    #[must_use]
    pub fn with_token_store(
        store: Store,
        ui: UiSource,
        cache_dir: PathBuf,
        tokens: Arc<dyn nexus_core::TokenStore>,
    ) -> Self {
        Self::with_shutdown_signal(store, ui, cache_dir, tokens, Shutdown::new())
    }

    /// Like [`AppState::with_token_store`], with the stop signal INJECTED
    /// (SPEC-019): [`serve_with_shutdown`] shares THE SAME signal between
    /// its trigger (ctrl-c, SIGTERM of the CLI, test caller) and the SSE
    /// streams of this state — it is this sharing that ends the streams
    /// and lets the graceful drain finish.
    #[must_use]
    pub fn with_shutdown_signal(
        store: Store,
        ui: UiSource,
        cache_dir: PathBuf,
        tokens: Arc<dyn nexus_core::TokenStore>,
        shutdown: Shutdown,
    ) -> Self {
        Self {
            store,
            events: Events::new(),
            // SPEC-029: the cache manager carries the git cancellation
            // flag of the shared signal — all mirror
            // operations are born within ITS scope.
            mirrors: MirrorManager::new(cache_dir).with_cancel(shutdown.git_cancel()),
            github: Arc::new(nexus_core::GithubAuth::new(Arc::clone(&tokens))),
            tokens,
            auth_flow: Arc::new(AsyncMutex::new(None)),
            scan_locks: Arc::new(Mutex::new(HashMap::new())),
            jobs: crate::jobs::ScanJobs,
            roadmap_cache: Arc::new(Mutex::new(HashMap::new())),
            ui,
            shutdown,
        }
    }

    /// The scan lock of a project (created on first need).
    #[must_use]
    pub fn scan_lock(&self, project_id: i64) -> Arc<AsyncMutex<()>> {
        let mut locks = self.scan_locks.lock().expect("scan lock registry poisoned");
        locks
            .entry(project_id)
            .or_insert_with(|| Arc::new(AsyncMutex::new(())))
            .clone()
    }

    /// The tracked roadmap files of a project, through the index-git
    /// cache (SPEC-013): a `git ls-files` reruns ONLY when the repo's
    /// index changed — same oracle, zero redundant subprocesses.
    /// Unreadable `.git/index` (linked worktree, missing repo) → no cache.
    #[must_use]
    pub fn roadmap_files_cached(&self, project: &ProjectRow) -> Arc<Vec<String>> {
        use std::time::SystemTime;
        if project.source_kind().is_ok_and(|kind| kind.is_github()) {
            return Arc::new(Vec::new());
        }
        let index_mtime: Option<SystemTime> = std::path::Path::new(&project.path)
            .join(".git")
            .join("index")
            .metadata()
            .ok()
            .and_then(|meta| meta.modified().ok());
        let cache = self.roadmap_cache.lock().expect("roadmap cache poisoned");
        if let Some(entry) = cache.get(&project.id)
            && entry.index_mtime.is_some()
            && entry.index_mtime == index_mtime
        {
            return Arc::clone(&entry.files);
        }
        drop(cache);
        // SPEC-063: the git call runs OUTSIDE the cache lock — it is
        // synchronous and bounded (10 s); holding the std mutex across
        // it serialized every caller (the /api/projects polls included)
        // and blocked an async worker for its whole duration. A
        // concurrent miss may run the read-only `git ls-files` twice:
        // same result, same cache entry.
        let files = crate::handlers::roadmap_files(project, &self.shutdown.git_cancel());
        let mut cache = self.roadmap_cache.lock().expect("roadmap cache poisoned");
        // Missing mtime (linked worktree, gone repo) = no reliable key:
        // we do NOT cache — the next call will rerun the git.
        if let Some(mtime) = index_mtime {
            cache.insert(
                project.id,
                RoadmapCacheEntry {
                    index_mtime: Some(mtime),
                    files: Arc::new(files.clone()),
                },
            );
        }
        Arc::new(files)
    }

    /// The resolved UI source ([`UiSource`]): disk, embedded or absent.
    #[must_use]
    pub fn ui_source(&self) -> &UiSource {
        &self.ui
    }
}

/// Listening configuration of the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerConfig {
    /// Listening interface — loopback only.
    pub bind: IpAddr,
    /// Port (default `8311`, SPEC-005 mission).
    pub port: u16,
    /// Folder of the SQLite database (`<data_dir>/nexus.db`).
    pub data_dir: PathBuf,
    /// The UI source to serve, ALREADY RESOLVED by the caller (SPEC-016):
    /// [`UiSource::Disk`] after its priority chain (CLI:
    /// `resolve_ui_source` = `NEXUS_UI_DIST` > `<cwd>/ui/dist`; desktop:
    /// its SPEC-010 chain), [`UiSource::Embedded`]/[`UiSource::Absent`]
    /// otherwise. Decided ONCE at startup — no more `ui/dist` literal
    /// duplicated on the CLI side.
    pub ui: UiSource,
    /// GitHub cache folder (SPEC-014: `mirrors/` + `tmp/` below it) —
    /// `None` = [`cache_dir`] (env `NEXUS_CACHE_DIR`, else the OS
    /// path of the spec).
    pub mirrors_dir: Option<PathBuf>,
    /// Who installs the `ctrl_c()` (SPEC-029, contract 4):
    /// [`SignalPolicy::Intercept`] (CLI and tests — SPEC-019 behavior
    /// unchanged) or [`SignalPolicy::Delegate`] (desktop — the API
    /// installs NOTHING, the trigger is exclusively the injected
    /// `Shutdown`, the desktop owns its life cycle).
    pub signal_policy: SignalPolicy,
}

/// Who installs the `ctrl_c()` (SPEC-029, contract 4) — the signal policy
/// carried by [`ServerConfig::signal_policy`]. The drain logic
/// is NOT duplicated: it stays entirely in
/// [`serve_with_shutdown`]; only the installation of `ctrl_c()` is gated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignalPolicy {
    /// The API installs `tokio::signal::ctrl_c()` in the server task,
    /// as since SPEC-019: SIGINT triggers the shared signal.
    /// Historical behavior of the CLI and the tests — their proofs
    /// stay green without modification.
    Intercept,
    /// The API installs NOTHING: the trigger is exclusively the
    /// `Shutdown` injected into [`serve_with_shutdown`] — desktop mode,
    /// which calls with ITS own handle and owns ITS signals
    /// (SIGINT, SIGTERM and the window closing follow its unique
    /// path, contract 1).
    Delegate,
}

/// Parse a `--bind` value: loopback only (SPEC-005:
/// "fatal error at startup if the bind fails", and "`--bind 0.0.0.0`
/// is rejected").
///
/// CONTAINER exception (SPEC-011, Docker contract): behind a container
/// network, port publishing (`docker run -p 8311:8311`) only reaches
/// the server if it listens on `0.0.0.0` — the process is
/// isolated and the actual exposure stays controlled by the container
/// engine, so the non-loopback bind "only exists behind a container
/// network". This is an explicit opt-in: `NEXUS_CONTAINER=1` (set by
/// the official Dockerfile, never by default). Outside the opt-in, the
/// SPEC-005 behavior is unchanged — every non-loopback bind is refused
/// before any listen.
pub fn parse_bind(raw: &str) -> Result<IpAddr, String> {
    parse_bind_in(raw, container_mode())
}

/// The pure variant of [`parse_bind`]: `container` materializes the
/// `NEXUS_CONTAINER=1` opt-in (testable without touching the environment).
pub fn parse_bind_in(raw: &str, container: bool) -> Result<IpAddr, String> {
    if raw == "0.0.0.0" && container {
        // The only accepted non-loopback bind (SPEC-011): the IPv4
        // unspecified address, the one port publishing requires.
        return Ok(IpAddr::from([0, 0, 0, 0]));
    }
    if let Ok(ip) = raw.parse::<IpAddr>() {
        if ip.is_loopback() {
            return Ok(ip);
        }
        if ip == IpAddr::from([0, 0, 0, 0]) {
            // Dedicated message: the output is the remedy (SPEC-013, doctor).
            return Err(format!(
                "bind {raw} refused: the server listens on loopback only (127.0.0.1, ::1, localhost) \
                 — 0.0.0.0 is the container opt-in (NEXUS_CONTAINER=1, SPEC-011)"
            ));
        }
        return Err(format!(
            "bind {raw} refused: the server listens on loopback only (127.0.0.1, ::1, localhost)"
        ));
    }
    if raw.eq_ignore_ascii_case("localhost") {
        return Ok(IpAddr::from([127, 0, 0, 1]));
    }
    Err(format!(
        "invalid --bind {raw:?}: expected 127.0.0.1, ::1 or localhost"
    ))
}

/// The container opt-in (SPEC-011): `NEXUS_CONTAINER=1` — the only value
/// that unlocks `--bind 0.0.0.0` (see [`parse_bind`]). Read at every
/// CLI startup, never during the life of the server.
#[must_use]
pub fn container_mode() -> bool {
    std::env::var("NEXUS_CONTAINER").is_ok_and(|value| value == "1")
}

/// The `http_request` span (SPEC-013): every request goes through this
/// middleware — span named `http_request` (target `nexus_http`, fields
/// `method` + `path`), status and duration recorded at the answer. At the
/// default (`info`), the span closing prints with its timing
/// (`FmtSpan::CLOSE` of [`logging::init`]); at `RUST_LOG=debug`, a full
/// event (status + duration ms) adds on top.
pub async fn trace_requests(
    request: axum::http::Request<axum::body::Body>,
    next: axum::middleware::Next,
) -> axum::response::Response {
    let method = request.method().clone();
    let path = request.uri().path().to_string();
    let span = tracing::info_span!(
        target: "nexus_http",
        "http_request",
        method = %method,
        path = %path,
    );
    let started = std::time::Instant::now();
    // Never `span.enter()` around an `.await`: the `Entered` guard is not
    // `Send` and, on a multithread runtime, the span is left on a
    // different thread than the one that entered it — debug_assert panics
    // in the registry (tracing-subscriber ≥ 0.3.21, tokio-rs/tracing#3514).
    // `Instrument` attaches the span to the future itself, whatever the
    // thread polling it.
    let response = next.run(request).instrument(span.clone()).await;
    let status = response.status();
    let duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    tracing::debug!(
        target: "nexus_http",
        parent: &span,
        status = status.as_u16(),
        duration_ms,
        "http_request completed"
    );
    response
}

/// The full router: legacy API 1:1 + new endpoints + guards.
pub fn create_router(state: AppState) -> axum::Router {
    use axum::Router;
    use axum::routing::{get, post};

    let api = Router::new()
        .route("/api/summary", get(crate::handlers::summary))
        .route("/api/dashboard/activity", get(crate::handlers::activity))
        .route("/api/commits", get(crate::handlers::global_commits))
        .route("/api/export/csv", get(crate::handlers::export_csv))
        .route("/api/snapshot", get(crate::handlers::snapshot_query))
        .route("/api/snapshot/{id}", get(crate::handlers::snapshot_latest))
        // Global scan (Refresh of the dashboard, `GET /api/snapshot`
        // legacy inheritance → forceAllSnapshots): synchronous, all projects.
        .route("/api/scan", post(crate::handlers::scan_all))
        .route(
            "/api/projects",
            get(crate::handlers::projects_list).post(crate::handlers::projects_create),
        )
        .route(
            "/api/projects/{id}",
            get(crate::handlers::project_get)
                .patch(crate::handlers::project_patch)
                .delete(crate::handlers::project_delete),
        )
        .route(
            "/api/projects/{id}/scan",
            post(crate::handlers::project_scan),
        )
        .route("/api/projects/{id}/loc", get(crate::handlers::project_loc))
        .route(
            "/api/projects/{id}/commits",
            get(crate::handlers::project_commits),
        )
        .route("/api/projects/{id}/doc", get(crate::handlers::project_doc))
        .route(
            "/api/projects/{id}/asset",
            get(crate::handlers::project_asset),
        )
        .route(
            "/api/settings",
            get(crate::handlers::settings).put(crate::handlers::settings_put),
        )
        // Storage view (SPEC-014): what is stored, deletable, purgeable.
        .route("/api/storage", get(crate::handlers::storage))
        .route(
            "/api/storage/mirrors/{owner}/{repo}",
            axum::routing::delete(crate::handlers::delete_storage_mirror),
        )
        .route(
            "/api/storage/orphans",
            axum::routing::delete(crate::handlers::purge_storage_orphans),
        )
        // Estimate before the first clone (SPEC-014): size + default_branch.
        .route(
            "/api/github/repos/{owner}/{repo}",
            get(crate::handlers::github_repo_info),
        )
        // Repo selector (SPEC-021): the repos of the connected account.
        // The declaration order matters: `{owner}/{repo}` only captures
        // two-segment paths, bare `/repos` falls here.
        .route("/api/github/repos", get(crate::handlers::github_user_repos))
        // Choosing the local folder from the browser (SPEC-021): one
        // directory level, never a file content.
        .route("/api/fs/list", get(crate::handlers::fs_list))
        // GitHub auth (SPEC-009): device flow (start/poll) + logout.
        .route(
            "/api/auth/github",
            get(crate::auth::auth_status).delete(crate::auth::auth_logout),
        )
        .route("/api/auth/github/start", post(crate::auth::auth_start))
        .route("/api/auth/github/poll", post(crate::auth::auth_poll))
        .route("/api/events", get(crate::handlers::events))
        .layer(axum::middleware::from_fn(crate::guards::host_guard))
        .layer(axum::middleware::from_fn(crate::guards::content_type_guard));

    // `/` and the files outside `/api`: the UI served from the resolved
    // source (disk then embedded — SPEC-016), else a clear message.
    let root = Router::new()
        .route("/", get(crate::handlers::index))
        .fallback(crate::handlers::static_fallback)
        .layer(axum::middleware::from_fn(crate::guards::host_guard));

    // The `http_request` span (SPEC-013) wraps ALL routes
    // (API + static UI): a single layer, after the merge.
    root.merge(api)
        .layer(axum::middleware::from_fn(crate::server::trace_requests))
        .with_state(state)
}

/// Opens the database, builds the router and listens. Returns the real
/// address (useful to tests, ephemeral port `--port 0`).
///
/// # Errors
/// Database open or listen failure (port taken…) — the CLI
/// displays it and exits 1.
pub async fn serve(
    config: ServerConfig,
) -> std::io::Result<(SocketAddr, tokio::task::JoinHandle<()>)> {
    serve_with_shutdown(config, Shutdown::new()).await
}

/// Drain grace delay (SPEC-019, contract 2): beyond it, the server
/// yields ANYWAY (the listener is dropped, the port is freed, the
/// CLI removes `nexus.lock`) even if a connection refuses to finish. The
/// SSE streams ending at the shared signal, the nominal case yields in
/// a few milliseconds — the grace only plays for a
/// pathological client (that no longer reads).
const SHUTDOWN_GRACE: Duration = Duration::from_secs(3);

/// Like [`serve`], with the stop signal INJECTED (SPEC-019) and the
/// caller's signal policy (SPEC-029): the caller triggers
/// `shutdown` (the CLI anchors it to SIGTERM, the desktop to ITS signals
/// and the window closing, the tests to their scenario) and the SSE
/// streams `/api/events` end, the graceful drain is BOUNDED to
/// [`SHUTDOWN_GRACE`].
///
/// Who installs the `ctrl_c()` depends on [`ServerConfig::signal_policy`]
/// (contract 4):
/// - [`SignalPolicy::Intercept`] (default of [`serve`]) — the API installs
///   `tokio::signal::ctrl_c()` HERE, as since SPEC-019: SIGINT
///   triggers the shared signal. Historical behavior of the CLI and the
///   tests, unchanged;
/// - [`SignalPolicy::Delegate`] — the API installs NOTHING: the trigger
///   is exclusively the injected `Shutdown`. Mode of the Tauri desktop,
///   which embeds this server and owns its life cycle (SIGINT, SIGTERM
///   and `CloseRequested` follow ITS unique path) — before SPEC-029, the
///   comment here claimed that the desktop "keeps SIGTERM by default
///   (process death)" while intercepting SIGINT in this same
///   function: the contradiction is closed, each process owns ITS
///   signals.
///
/// In BOTH cases, the shutdown branch triggers `trigger()`, which sets
/// the git cancellation flag CARRIED BY this signal (the `git` children of
/// in-flight scans are killed with their group — contract 6): a single
/// point, CLI and desktop alike.
///
/// # Errors
/// The same as [`serve`].
///
/// # Errors
/// The same as [`serve`].
pub async fn serve_with_shutdown(
    config: ServerConfig,
    shutdown: Shutdown,
) -> std::io::Result<(SocketAddr, tokio::task::JoinHandle<()>)> {
    // SPEC-029: the injected `Shutdown` carries the git cancellation flag
    // of THIS server — the application state below hands it to the
    // `MirrorManager` and to the scan layer, and the shutdown branch
    // below triggers it (ONE point, CLI and desktop alike).
    let db_path = config.data_dir.join("nexus.db");
    let store = Store::open(&db_path)
        .await
        .map_err(|error| std::io::Error::other(error.to_string()))?;
    let cache = config.mirrors_dir.clone().unwrap_or_else(cache_dir);
    let state = AppState::with_shutdown_signal(
        store,
        config.ui.clone(),
        cache,
        nexus_core::auth::default_token_store(),
        shutdown.clone(),
    ); // SPEC-014 I7 (startup sweep): any residual `tmp/scan-*`
    // (crash, SIGKILL) is deleted — the persistent mirrors are
    // NEVER touched (proof 17). Remaining BLOCKING DISK call ON THE
    // WORKER, accepted and bounded: it runs BEFORE the server starts
    // listening (no concurrent request, no SSE stream to freeze) —
    // moving it would gain nothing at startup.
    let swept = state.mirrors.sweep_tmp();
    if swept > 0 {
        tracing::info!(target: "nexus_api", swept, "startup sweep: leftover tmp scan dirs removed");
    }
    // SPEC-023 §4 (startup sweep, recovery after crash), extended
    // SPEC-024 (two phases): any residual `running` run in the database is
    // closed `cancelled` (boot instant, "server restarted mid-scan")
    // and the project status is restored from the state captured at
    // the job opening; then any project still `running` without a
    // live run (the ghost of defect A — the 2026-12-09 incident, project
    // left `running` without a run, repaired by hand before the fix) is
    // repaired from its last finished run. `activeScans`
    // restarts from zero, no ghost "in progress" row.
    match state
        .store
        .sweep_orphan_scan_runs(&crate::scan::rfc3339_now(), "server restarted mid-scan")
        .await
    {
        Ok(outcome) if outcome.runs_closed > 0 || outcome.projects_repaired > 0 => {
            tracing::info!(
                target: "nexus_api",
                runs_closed = outcome.runs_closed,
                projects_repaired = outcome.projects_repaired,
                "startup sweep: orphan runs closed as cancelled, running projects without a live run repaired"
            );
        }
        Ok(_) => {}
        Err(error) => {
            tracing::warn!(
                target: "nexus_api",
                error = %error,
                "startup sweep of orphan scan runs failed"
            );
        }
    }
    let app = create_router(state);

    let listener = tokio::net::TcpListener::bind(SocketAddr::new(config.bind, config.port)).await?;
    let addr = listener.local_addr()?;
    // SPEC-029 (contract 4): who installs the ctrl-c — copied here, the
    // watcher goes into a `'static` task.
    let signal_policy = config.signal_policy;
    // SPEC-019: the ctrl-c triggers the SHARED signal — the SSE streams
    // listen to it and end, the axum drain can finish (before, the
    // drain waited for the SSE closing: ctrl-c without effect).
    // SPEC-029 (contract 4): the installation of ctrl_c() is GATED by the
    // policy — under `Delegate`, the API installs NOTHING (the future is
    // `pending`, never armed), the trigger is exclusively the
    // injected `Shutdown`: the Tauri desktop owns ITS signals.
    let ctrl_c_watcher = async move {
        match signal_policy {
            SignalPolicy::Intercept => {
                #[cfg(unix)]
                let _ = tokio::signal::ctrl_c().await;
                // SPEC-019, amended SPEC-063 (wave 15, lead decision):
                // WINDOWS delivers the stop via CTRL_BREAK_EVENT to the
                // new process group (the CTRL_C delivery was inert: a
                // group created with CREATE_NEW_PROCESS_GROUP has the
                // ctrl-c DISABLED by default — the event departed, the
                // handler never saw it). The BREAK listener sits BESIDE
                // the ctrl-c: the same shutdown branch, the same clean
                // drain, exit 0 — CTRL_BREAK becomes a clean stop
                // gesture under Windows (a user improvement).
                #[cfg(windows)]
                {
                    // The BREAK listener: the call returns the listener
                    // (a Result — a registration failure is WARNED and
                    // the ctrl-c remains the only windows stop signal;
                    // no `?` here: the graceful block returns ()).
                    match tokio::signal::windows::ctrl_break() {
                        Ok(mut break_signal) => {
                            tokio::select! {
                                _ = tokio::signal::ctrl_c() => {},
                                _ = break_signal.recv() => {},
                            }
                        }
                        Err(error) => {
                            tracing::warn!(
                                target: "nexus_api",
                                %error,
                                "ctrl_break registration failed — CTRL_C remains the only windows stop signal"
                            );
                            let _ = tokio::signal::ctrl_c().await;
                        }
                    }
                }
            }
            SignalPolicy::Delegate => std::future::pending::<()>().await,
        }
    };
    let trigger = shutdown.clone();
    let graceful = async move {
        tokio::select! {
            _ = ctrl_c_watcher => {
                tracing::info!(target: "nexus_api", "shutting down (ctrl-c)");
            }
            _ = trigger.wait() => {
                tracing::info!(target: "nexus_api", "shutting down (shutdown signal)");
            }
        }
        // SPEC-029: `trigger()` triggers the shared channel (the jobs
        // close their runs `cancelled`, SPEC-023/024) THEN sets the
        // git cancellation flag — the `git` children of in-flight scans
        // are killed WITH THEIR GROUP (flag captured within the scope of
        // THIS server, consulted in the try_wait loop of run_with_env).
        // Single point, CLI and desktop alike (contract 6).
        trigger.trigger();
    };
    let handle = tokio::spawn(async move {
        tracing::info!(target: "nexus_api", %addr, "nexus serve listening (loopback only; SPEC-011: 0.0.0.0 if NEXUS_CONTAINER=1)");
        // `WithGracefulShutdown` is only an `IntoFuture` (axum): the
        // conversion into a real future precedes the pinning for the select.
        let server = axum::serve(listener, app)
            .with_graceful_shutdown(graceful)
            .into_future();
        let mut server = std::pin::pin!(server);
        // The drain is BOUNDED (SPEC-019, contract 2): the clock is armed
        // only after the trigger (the gate first waits for the shared
        // signal), then [`SHUTDOWN_GRACE`] of grace — a client that
        // refuses to let go never again prevents the yield. Exceeding
        // the grace drops the listener: the port is freed immediately,
        // the residual connections die with the process (the CLI does
        // nothing after `serve` but remove the lock and exit).
        let bounded = async {
            shutdown.wait().await;
            tokio::time::sleep(SHUTDOWN_GRACE).await;
        };
        tokio::select! {
            _ = &mut server => {},
            _ = bounded => {
                tracing::warn!(
                    target: "nexus_api",
                    grace_secs = SHUTDOWN_GRACE.as_secs(),
                    "shutdown grace exceeded: dropping remaining connections"
                );
            }
        }
    });
    Ok((addr, handle))
}

#[cfg(test)]
mod tests {
    use super::*;

    // -------------------------------------------------------------------
    // SPEC-016, proof 7 — the priority of the PURE resolver, by injection:
    // override (NEXUS_UI_DIST) > <cwd>/ui/dist > embedded > absent. The
    // candidates are tempdirs, the flag a boolean — never the
    // disk or compile state of the machine.
    // -------------------------------------------------------------------

    /// A minimal valid dist: index.html alone is enough for the resolver.
    fn make_dist(root: &Path, name: &str) -> PathBuf {
        let dist = root.join(name);
        std::fs::create_dir_all(&dist).expect("mkdir");
        std::fs::write(dist.join("index.html"), b"<html></html>").expect("write");
        dist
    }

    #[test]
    fn override_wins_over_the_cwd_candidate() {
        let root = tempfile::tempdir().expect("tempdir");
        let override_dist = make_dist(root.path(), "override-dist");
        let cwd_dist = make_dist(root.path(), "cwd/ui/dist");
        let resolved = resolve_ui_source_with([override_dist.clone(), cwd_dist], true);
        assert_eq!(
            resolved,
            UiSource::Disk(override_dist),
            "NEXUS_UI_DIST wins over <cwd>/ui/dist (SPEC-016 §3)"
        );
    }

    #[test]
    fn invalid_override_falls_through_to_the_cwd_candidate() {
        let root = tempfile::tempdir().expect("tempdir");
        // Override WITHOUT index.html: ignored, the next candidate wins.
        let empty = root.path().join("empty");
        std::fs::create_dir_all(&empty).expect("mkdir");
        let cwd_dist = make_dist(root.path(), "ui/dist");
        let resolved = resolve_ui_source_with([empty, cwd_dist.clone()], true);
        assert_eq!(resolved, UiSource::Disk(cwd_dist));
    }

    #[test]
    fn embedded_is_the_last_resort_when_no_disk_candidate_is_valid() {
        let root = tempfile::tempdir().expect("tempdir");
        assert_eq!(
            resolve_ui_source_with([root.path().join("nothing")], true),
            UiSource::Embedded,
            "no valid disk candidate + non-empty table → embedded (decision 2)"
        );
        assert_eq!(
            resolve_ui_source_with(std::iter::empty::<PathBuf>(), true),
            UiSource::Embedded,
            "no candidate at all + non-empty table → embedded"
        );
    }

    #[test]
    fn absent_when_nothing_is_serveable() {
        let root = tempfile::tempdir().expect("tempdir");
        assert_eq!(
            resolve_ui_source_with([root.path().join("nothing")], false),
            UiSource::Absent,
            "neither disk nor embedded → clear message (decision 3)"
        );
        assert_eq!(
            resolve_ui_source_with(std::iter::empty::<PathBuf>(), false),
            UiSource::Absent
        );
    }

    #[test]
    fn a_disk_candidate_always_beats_the_embedded_table() {
        let root = tempfile::tempdir().expect("tempdir");
        let dist = make_dist(root.path(), "ui/dist");
        assert!(matches!(
            resolve_ui_source_with([dist], true),
            UiSource::Disk(_)
        ));
    }

    // -------------------------------------------------------------------
    // SPEC-016 — the EXACT startup log values ("Exact
    // messages" of the Contract): the log always names the chosen source.
    // -------------------------------------------------------------------
    #[test]
    fn log_values_match_the_spec_strings() {
        let root = tempfile::tempdir().expect("tempdir");
        let dist = make_dist(root.path(), "ui/dist");
        // The contract (SPEC-016) names the disk path — NATIVE
        // separators, no constant-slash format: the comparison is
        // separator-agnostic (SPEC-063 — the Windows join produces
        // backslashes; the log shows the real path).
        assert_eq!(
            ui_source_log_value(&UiSource::Disk(dist)).replace('\\', "/"),
            {
                let mut expected = root.path().display().to_string();
                expected.push_str("/ui/dist");
                expected.replace('\\', "/")
            },
            "the log names the retained disk source"
        );
        assert_eq!(ui_source_log_value(&UiSource::Embedded), "embedded");
        assert_eq!(
            ui_source_log_value(&UiSource::Absent),
            "absent from the binary — compiled without ui/dist (npm run build --prefix ui then rebuild to embed the dashboard)"
        );
    }
}
