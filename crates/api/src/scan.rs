//! Scan orchestration: `nexus-core` (git oracle, SPEC-003) → `nexus-store`
//! (SPEC-004), with the golden master parity rules (SPEC-002):
//!
//! - **one snapshot day = one day with commits** (author date in the
//!   project timezone) **plus today** — never a zero-fill of the whole
//!   window;
//! - **stock of historical days = legacy backfill reconstruction**:
//!   first day at 0 then cumulation `total_n = Σ_{k<n} (added_k − deleted_k)`
//!   (bounded to 0), `code = total`, `tests = 0` (accepted gap 3: reproduced at
//!   write time so the 1/7/30 windows — not covered by the gap
//!   zone — stay identical to the golden);
//! - **stock of today = real counting** (wc by globs, code/tests
//!   broken down by `tests_globs`);
//! - **legacy commit line = raw shortstat** (no blacklist filter,
//!   binaries counted as files, root = 0/0/0) stored in
//!   `commit_line_stats` (migration 0002, `nexus_store::line_stats`) while
//!   the `added`/`deleted` flows stay the numstat sums **after**
//!   blacklist (SPEC-003);
//! - an imported project (`imported_until` set) never sees its days
//!   `≤ imported_until` rewritten (SPEC-004): snapshots through
//!   `insert_if_absent`, commits and display stats untouched.
//!
//! No network call for a **local** source. A **GitHub** source
//! (SPEC-008 amended by SPEC-014) follows the pipeline:
//!
//! ```text
//! [1] ls-remote → sha ; [2] sha unchanged → snapshot rewritten from the
//! database, STOP ; [3] full --bare clone into tmp/scan-XXXX (0700) —
//! or incremental fetch of the persistent mirror (keep_offline, migration
//! of a partial mirror at the first fetch, SPEC-023) ;
//! [4] read through OBJECTS (ls-tree + cat-file, never the disk) ;
//! [5] purge of tmp (or move into mirrors/ if keep_offline).
//! ```
//!
//! The database writes (backfill, today's snapshot, commits, shortstat)
//! are SHARED between the two sources — the mirror ⇆ local parity at the
//! same sha stays structural. Since SPEC-023, the scan lives in a JOB
//! DETACHED from the request (`crate::jobs::ScanJobs`, `tokio::spawn`):
//! `POST /api/projects` answers 201 before the end, the progression lives
//! in the SSE events — only shape validation stays synchronous.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use chrono::{DateTime, FixedOffset, NaiveDate};
use chrono_tz::Tz;
use tracing::Instrument;

use nexus_core::config::ProjectConfig;
use nexus_core::git;
use nexus_core::metrics::{day_bounds, day_of_commit, rfc3339};
use nexus_core::numstat;
use nexus_core::scan::ScanCaps;
use nexus_core::sources::github::GithubError;
use nexus_core::{GithubSource, MirrorManager};
use nexus_store::Store;
use nexus_store::line_stats::LineStatRow;
use nexus_store::models::{CommitRow, ProjectRow, ScanKind, ScanStatus, SnapshotRow};

use crate::query::{day_of, iso_day};
use crate::settings::GithubSettings;

/// The current version of the metrics semantics (SPEC-003), as
/// reported by `nexus doctor`.
#[must_use]
pub fn semantics_revision() -> u32 {
    nexus_core::semantics_revision()
}

/// **Built-in** blacklist of the old app (`BLACKLIST_EXTENSIONS`,
/// documented by the harness legacy model, `check-manifests.mjs`):
/// these extensions leave the LOC/code/tests computation and the numstat
/// sums WITHOUT appearing in the project blacklist. The list is applied here
/// (API layer) as a prefix of `ProjectConfig::blacklist_globs` —
/// `nexus-core` only applies the project globs, and is not modifiable
/// in the SPEC-005 scope. Proof: `binary-files` goldens (LOC without
/// png/woff), `roadmap-shapes` (LOC 0, everything is .md), `quoted-path`
/// (README.md out of added).
const BUILTIN_BLACKLIST_GLOBS: &[&str] = &[
    "**/*.md",
    "**/*.markdown",
    "**/*.json",
    "**/*.lock",
    "**/*.map",
    "**/*.svg",
    "**/*.png",
    "**/*.jpg",
    "**/*.jpeg",
    "**/*.gif",
    "**/*.ico",
    "**/*.webp",
    "**/*.woff2",
    "**/*.woff",
    "**/*.ttf",
    "**/*.eot",
    "**/*.otf",
    "**/*.mp3",
    "**/*.mp4",
    "**/*.wav",
    "**/*.avi",
    "**/*.zip",
    "**/*.tar",
    "**/*.gz",
    "**/*.rar",
    "**/*.pdf",
    "**/*.db",
    "**/*.sqlite",
    "**/*.min.js",
    "**/*.min.css",
    "**/*.html",
    "**/*.htm",
];

/// Current timestamp (RFC 3339, server offset) — the real clock lives
/// HERE and nowhere else in the crate.
#[must_use]
pub fn now_fixed() -> DateTime<FixedOffset> {
    chrono::Utc::now().fixed_offset()
}

/// The same instant, formatted RFC 3339 (seconds, like the legacy).
#[must_use]
pub fn rfc3339_now() -> String {
    rfc3339(&now_fixed())
}

/// The clock of a scan (SPEC-013): the typed instant AND its RFC 3339
/// shape always travel together — a single parameter instead of two.
#[derive(Debug, Clone)]
pub struct ScanClock {
    /// The instant of the scan (injected, never a hidden clock).
    pub now: DateTime<FixedOffset>,
    /// The same instant, formatted RFC 3339.
    pub rfc: String,
}

impl ScanClock {
    #[must_use]
    pub fn new(now: DateTime<FixedOffset>) -> Self {
        Self {
            rfc: rfc3339(&now),
            now,
        }
    }

    /// The RFC 3339 shape, borrowed.
    #[must_use]
    pub fn rfc(&self) -> &str {
        &self.rfc
    }
}

/// Result of a project scan.
#[derive(Debug, Clone)]
pub struct ScanReport {
    /// `ok` | `error` (status written into `projects.status`).
    pub status: ScanStatus,
    /// Full error message when the scan failed.
    pub error: Option<String>,
    /// Warnings of the scan (missing files, ignored lines…).
    pub warnings: Vec<String>,
    /// Total duration measured by this function.
    pub duration_ms: i64,
    /// `true` if the project is scannable (snapshots exist or not).
    pub available: bool,
    /// SPEC-008: the scanned sha (local HEAD, mirror-resolved ref for
    /// GitHub) — journaled into `scan_runs.head_sha`.
    pub head_sha: Option<String>,
    /// SPEC-013: `true` when the run used the fast path "unchanged
    /// sha" (SPEC-014 I4) — snapshot rewritten from the database, no
    /// clone nor network: a WARM scan, journaled as such in
    /// `scan_runs.kind` for the doctor budget reading.
    pub warm: bool,
    /// SPEC-013: number of snapshots written by this run (for the
    /// `scan.done` event).
    pub snapshots_written: u64,
}

/// The journal of the run: who opens the `scan_runs` run (SPEC-024).
#[derive(Debug, Clone, Copy)]
pub enum RunJournal {
    /// The job ALREADY opened the run (the structural order "run first,
    /// switch then" — [`crate::jobs`] through the store method): the scan
    /// journals into THAT run, it does not open a second one.
    Opened {
        /// The id of the `running` run opened by the job (or born with the creation).
        run_id: i64,
        /// The project state captured at the job opening (already journaled
        /// into `prev_project_status` by the run opening).
        previous_status: Option<nexus_store::models::ProjectStatus>,
    },
    /// The run opens HERE (synchronous CLI, tests — behavior before
    /// SPEC-024: the opening alone, never a switch).
    OpenNow {
        /// The project state captured by the caller (journaled at the opening).
        previous_status: Option<nexus_store::models::ProjectStatus>,
    },
}

/// The full scan of a project: core → store, parity rules above.
/// The run (`scan_runs`) is opened ([`RunJournal`]) and closed here; the
/// project status is updated according to the scan outcome.
///
/// `progress` (SPEC-013): optional callback invoked at the steps of the
/// job (`Clone` on the GitHub side by the orchestrator, `Files` in batches,
/// `Log`, `Roadmap`, `Write` before the write loop — SPEC-023) —
/// `scan_and_notify` maps it onto the `scan.progress` events of
/// `/api/events`, the CLI passes `None`.
///
/// `run` ([`RunJournal`], SPEC-024): the run into which the scan
/// journals — already opened by the job (`Opened`), or opened here
/// (`OpenNow`, CLI and tests: the opening alone, without a switch).
///
/// `previous_status` lives WITHIN the `RunJournal` (SPEC-023): the state
/// of the project captured at the job opening — `None` for a first
/// indexing (INSERT of a creation, the row is born `running`).
/// Journaled into `scan_runs.prev_project_status`: it is the state a
/// cancellation will restore (never degrade a previous `ok`).
///
/// A **GitHub** source (SPEC-014) follows the ephemeral-copy pipeline:
/// ls-remote → fast path if the sha is unchanged → full clone into
/// `tmp/scan-XXXX` (or persistent mirror if `keep_offline`) → read through
/// objects → purge/installation. The database writes are identical to
/// a local source (parity at the same sha); the quota only concerns
/// persistent mirrors (SPEC-014).
///
/// The run lives under the `scan` span (target `nexus_scan`, debug level,
/// fields `project_id` + `kind`, SPEC-013): `RUST_LOG=debug` shows its
/// duration at closing (`FmtSpan::CLOSE` + final event).
pub async fn scan_project_to_store(
    store: &Store,
    mirrors: &MirrorManager,
    github: &std::sync::Arc<nexus_core::GithubAuth>,
    project: &ProjectRow,
    now: DateTime<FixedOffset>,
    run: RunJournal,
    progress: Option<nexus_core::scan::ScanProgress<'_>>,
) -> ScanReport {
    let span = tracing::debug_span!(
        target: "nexus_scan",
        "scan",
        project_id = project.id,
        kind = "cold"
    );
    async {
        let started = Instant::now();
        let clock = ScanClock::new(now);
        // SPEC-024: either the run is already opened by the job (the
        // structural order "run first, switch then"), or the scan
        // opens it here (CLI/tests — the opening alone, without a switch).
        // The `prev_project_status` is journaled at the OPENING — here, only
        // the run id matters.
        let run_id = match run {
            RunJournal::Opened { run_id, .. } => Some(run_id),
            RunJournal::OpenNow { previous_status } => store
                .start_scan_run(
                    project.id,
                    ScanKind::Cold,
                    clock.rfc(),
                    previous_status.map(nexus_store::models::ProjectStatus::as_str),
                )
                .await
                .ok(),
        };

        let is_github = project.source_kind().is_ok_and(|kind| kind.is_github());
        let mut report = if is_github {
            scan_github(store, mirrors, github, project, &clock, progress).await
        } else {
            scan_inner(
                store,
                project,
                Path::new(&project.path),
                None,
                &clock,
                progress,
                mirrors.git_cancel(),
            )
            .await
        };
        let duration_ms = i64::try_from(started.elapsed().as_millis()).unwrap_or(i64::MAX);
        report.duration_ms = duration_ms;
        // The "unchanged sha" fast path (no clone) is a WARM scan
        // : the journaled kind follows reality, not the opening default.
        let kind = if report.warm {
            ScanKind::Warm
        } else {
            ScanKind::Cold
        };
        if let Some(run_id) = run_id {
            let _ = store
                .finish_scan_run(
                    run_id,
                    nexus_store::runs::FinishScanRun {
                        finished_at: clock.rfc(),
                        status: report.status,
                        error: report.error.as_deref(),
                        warnings: &report.warnings,
                        duration_ms: Some(duration_ms),
                        head_sha: report.head_sha.as_deref(),
                        kind: Some(kind),
                    },
                )
                .await;
        }
        tracing::debug!(
            target: "nexus_scan",
            status = report.status.as_str(),
            duration_ms,
            warnings = report.warnings.len(),
            snapshots_written = report.snapshots_written,
            "scan completed"
        );
        report
    }
    .instrument(span)
    .await
}

/// The GitHub pipeline of a scan (SPEC-014): ls-remote → fast path →
/// copy (ephemeral or mirror) → object read → purge/installation.
/// The bundle token (SPEC-022, proactive single-flight refresh before
/// any use), if it exists, is injected into the git processes THROUGH
/// THE ENVIRONMENT (`GIT_CONFIG_*`, SPEC-008) — never in argv, never
/// in the remote URL, never in `.git/config`. A private repo WITHOUT
/// a token fails with `github private — authenticate` (SPEC-008 taxonomy);
/// WITH a token it clones. A purge (`bad_refresh_token`, legacy)
/// during the resolution does NOT prevent the scan: the public repo stays
/// scannable, the private one will fail with the message pointing to
/// the reconnection.
async fn scan_github(
    store: &Store,
    mirrors: &MirrorManager,
    github: &std::sync::Arc<nexus_core::GithubAuth>,
    project: &ProjectRow,
    clock: &ScanClock,
    progress: Option<nexus_core::scan::ScanProgress<'_>>,
) -> ScanReport {
    let settings = match GithubSettings::load(store).await {
        Ok(settings) => settings,
        Err(error) => return failed(store, project, clock, error.to_string()).await,
    };
    // The token is resolved AT EVERY scan (a revocation/logout applies
    // to the next cycle): bundle read + PROACTIVE refresh if
    // `expiresAt − 5 min` is reached (single-flight, off thread — the
    // ureq client is blocking). A keyring failure does not block a
    // public repo: warning journaled, the call stays anonymous —
    // a private repo will then fail with `github private — authenticate`
    // (message pointing to SPEC-009), the keyring error stays
    // visible in the logs and in `nexus doctor`.
    let now_epoch = chrono::Utc::now().timestamp();
    let access = {
        let github = std::sync::Arc::clone(github);
        let oauth_base = settings.oauth_base.clone();
        tokio::task::spawn_blocking(move || github.access_token(&oauth_base, now_epoch))
            .await
            .unwrap_or_else(|error| {
                Err(nexus_core::AuthError::Network(format!(
                    "api task failed: {error}"
                )))
            })
    };
    let token: Option<String> = match access {
        Ok(nexus_core::auth::AccessToken::Token { access, .. }) => Some(access),
        Ok(_) => None,
        Err(error) => {
            tracing::warn!(
                target: "nexus_api",
                error = %error,
                "github keyring read failed — scanning anonymously"
            );
            None
        }
    };
    match github_scan_inner(
        store,
        mirrors,
        project,
        &settings,
        token.as_deref(),
        clock,
        progress,
    )
    .await
    {
        Ok(report) => {
            // Quotas (SPEC-014): they only concern the persistent
            // MIRRORS — the ephemeral copy persists nothing to evict.
            if project.keep_offline {
                crate::scan::enforce_quota(store, mirrors, &settings, clock.rfc()).await;
            }
            report
        }
        Err(report) => report,
    }
}

/// The user message of a PANICKED blocking task: the run is
/// closed `error` (contract §4), the remedy is a retry, the technical
/// truth stays in the logs (`scan` span).
fn panic_message() -> &'static str {
    "The scan was interrupted by an internal error — the run was closed \
     cleanly. Retry the scan; if it keeps failing, check the server log."
}

/// Runs a **blocking** function (the git calls of the scan) on the tokio
/// blocking pool, pumping the progress emitted by the core callback
/// toward the reporter (SPEC-023): a runtime worker is no longer held
/// 50 s by `git log` — the SSE bridge task is polled continuously and the
/// progression arrives LIVE in the UI (before, the job held ITS
/// worker and the bridge task, woken in its LIFO slot, was no longer
/// polled before the end of the scan — progression frozen on screen).
///
/// `progress` is borrowed on the async side (the reporter lives in the job
/// task); the callback built WITHIN the blocking thread sends the steps
/// through a bounded channel (64: a few steps per scan, never saturated).
async fn run_blocking_with_progress<T, F>(
    progress: Option<nexus_core::scan::ScanProgress<'_>>,
    blocking: F,
) -> Result<T, tokio::task::JoinError>
where
    T: Send + 'static,
    // The reference to the callback lives for the duration of the call
    // (created WITHIN the blocking thread) — HRTB, never a Box::leak (which
    // would keep the progress channel open forever: scan deadlock).
    F: for<'a> FnOnce(Option<&'a (dyn Fn(nexus_core::scan::ScanStep) + Send + Sync)>) -> T
        + Send
        + 'static,
{
    // ASYNC channel: `blocking_send` is meant for the blocking thread, the
    // reception is async (no blocking recv on a runtime worker —
    // it is IT that froze the SSE stream diffusion, SPEC-023).
    let (progress_tx, mut progress_rx) =
        tokio::sync::mpsc::channel::<nexus_core::scan::ScanStep>(64);
    let handle = tokio::task::spawn_blocking(move || {
        // The callback lives WITHIN the blocking thread: the reference goes
        // through the HRTB of `blocking` — it dies WITH the thread, and the
        // progress channel (in the capture) is dropped with it.
        let callback = move |step: nexus_core::scan::ScanStep| {
            let _ = progress_tx.blocking_send(step);
        };
        blocking(Some(&callback))
    });
    // The pump dies when the blocking thread ends (tx dropped); the
    // reporter (borrowed async) receives each step AS IT COMES and
    // each `send` wakes the SSE bridge task.
    let pump = async {
        while let Some(step) = progress_rx.recv().await {
            if let Some(report) = progress {
                report(step);
            }
        }
    };
    let (result, ()) = tokio::join!(handle, pump);
    // A PANIC of the core (or of the blocking bridge) is a NAMED failure,
    // never a panic of the job task: the "closed in ALL cases" contract
    // (§4) requires the run to be written `error` and the project status
    // rewritten — an `.expect` here would kill the task WITHOUT closing the
    // run (ghost `running` run, `activeScans` false). The caller translates
    // the error into a scan failure via [`failed`].
    result.map_err(|error| {
        tracing::error!(
            target: "nexus_api",
            error = %error,
            "scan blocking task panicked — the run will be closed as an error"
        );
        error
    })
}

/// The context of a REMOTE scan: the sha is already resolved (ls-remote or
/// local mirror), the read goes through the git objects with the SPEC-014
/// caps (`github_max_blob_mb`, `github_max_files`,
/// `github_scan_timeout_s`).
struct RemoteScan {
    /// The scanned commit sha (annotated-tag peel already done).
    sha: String,
    caps: ScanCaps,
    timeout_s: u64,
}

/// Resolution + copy acquisition + read, with purge/installation
/// guaranteed in ALL cases (success, failure — the startup sweep
/// covers panic/SIGKILL, SPEC-014 I7).
async fn github_scan_inner(
    store: &Store,
    mirrors: &MirrorManager,
    project: &ProjectRow,
    settings: &GithubSettings,
    token: Option<&str>,
    clock: &ScanClock,
    progress: Option<nexus_core::scan::ScanProgress<'_>>,
) -> Result<ScanReport, ScanReport> {
    let Some(owner) = project.github_owner.as_deref() else {
        return Err(failed(store, project, clock, "github owner is missing".into()).await);
    };
    let Some(repo) = project.github_repo.as_deref() else {
        return Err(failed(store, project, clock, "github repo is missing".into()).await);
    };
    let Some(source_ref) = project.github_ref.as_deref().filter(|r| !r.is_empty()) else {
        return Err(failed(store, project, clock, "github ref is missing".into()).await);
    };
    let source = match GithubSource::parse(owner, repo, source_ref) {
        Ok(source) => source,
        Err(error) => return Err(failed(store, project, clock, error.to_string()).await),
    };
    let keep_offline = project.keep_offline;
    let timeout = Duration::from_secs(settings.scan_timeout_s);
    let timeout_s = settings.scan_timeout_s;

    // Rate-limit buffer: no request (git as well as API) before
    // the `retry-after` deadline (SPEC-008). No background loop: the
    // next attempt = the next scan.
    let now_epoch = clock.now.timestamp();
    if let Some(until) = mirrors.rate_limited_until() {
        if until > now_epoch {
            return Err(failed(
                store,
                project,
                clock,
                GithubError::RateLimited(until - now_epoch).to_string(),
            )
            .await);
        }
        mirrors.clear_rate_limit();
    }

    let remote = MirrorManager::remote_url(&settings.git_base, &source.owner, &source.repo);

    // [1] ls-remote → sha (no object downloaded, I4). A full-sha ref
    // never changes: zero network, fast path guaranteed at the second scan.
    let mirror = mirrors.mirror_path(&source.owner, &source.repo);
    let (mut target_sha, mut warnings): (String, Vec<String>) = if source.ref_is_sha() {
        (source.ref_.clone(), Vec::new())
    } else {
        // BLOCKING → blocking pool (SPEC-023: the job worker hands back
        // control — see [`run_blocking_with_progress`]).
        let ls_mirrors = mirrors.clone();
        let ls_remote_url = remote.clone();
        let ls_ref = source.ref_.clone();
        let ls_token = token.map(str::to_string);
        // PANIC of the core: named failure (GithubError::Git with the
        // user message) following the normal error path — the run is
        // written `error`, never a ghost run (contract §4).
        let ls = tokio::task::spawn_blocking(move || {
            ls_mirrors.ls_remote(
                &ls_remote_url,
                &ls_ref,
                timeout,
                timeout_s,
                ls_token.as_deref(),
            )
        })
        .await
        .unwrap_or_else(|_| Err(GithubError::Git(panic_message().to_string())));
        match ls {
            Ok(sha) => (sha, Vec::new()),
            // SPEC-014, "offline scans" use: with a persistent
            // mirror, an unreachable network falls back to the ref known
            // LOCALLY (warning, never an invented number).
            Err(error) if keep_offline && mirror.is_dir() => {
                let rl_mirrors = mirrors.clone();
                let rl_mirror = mirror.clone();
                let rl_ref = source.ref_.clone();
                let resolved = tokio::task::spawn_blocking(move || {
                    rl_mirrors.resolve_local(&rl_mirror, &rl_ref, timeout)
                })
                .await
                .unwrap_or_else(|_| Err(GithubError::Git(panic_message().to_string())));
                match resolved {
                    Ok(local_sha) => (
                        local_sha.clone(),
                        vec![format!(
                            "github: ls-remote unreachable ({error}) — scanned from the local mirror at {local_sha}"
                        )],
                    ),
                    Err(_) => return Err(failed(store, project, clock, error.to_string()).await),
                }
            }
            Err(error) => return Err(failed(store, project, clock, error.to_string()).await),
        }
    };

    // [2] Fast path (I4): sha unchanged since the last OK scan →
    // today's snapshot rewritten from the database — NO clone, NO network.
    let last_ok = store.last_ok_head_sha(project.id).await.ok().flatten();
    let has_snapshot = store
        .latest_snapshot(project.id)
        .await
        .ok()
        .flatten()
        .is_some();
    if last_ok.as_deref() == Some(target_sha.as_str()) && has_snapshot {
        let mut report = rewrite_snapshot_from_db(store, project, &target_sha, clock).await;
        warnings.push(
            "github: sha unchanged since the last scan — snapshot rewritten from the database (no clone, no network)".to_string(),
        );
        warnings.extend(std::mem::take(&mut report.warnings));
        report.warnings = warnings;
        // Fast path: NO clone, no network — a warm scan
        // (SPEC-013: journaled `warm` for the budget reading).
        report.warm = true;
        return Ok(report);
    }

    // [3] Copy acquisition: persistent mirror (incremental fetch
    // as needed, migration of a partial mirror at the first fetch —
    // SPEC-023) or FULL ephemeral clone into tmp/scan-XXXX. The
    // `clone` step (SPEC-023) is emitted BEFORE the acquisition — the SSE
    // stream carries the progression, the modal displays "Download repository".
    if let Some(report) = progress {
        report(nexus_core::scan::ScanStep::Clone);
    }
    // The whole acquisition is BLOCKING (fetch/clone network) → blocking
    // pool: the job worker hands back control as soon as the `clone` step
    // is emitted (the SSE stream diffuses live during a 50 s clone).
    enum Acquired {
        Ephemeral(PathBuf),
        Mirror,
    }
    let mirrors = mirrors.clone();
    let source_ref = source.ref_.clone();
    let token = token.map(str::to_string);
    let acquired = if keep_offline && mirror.is_dir() {
        let probe_mirrors = mirrors.clone();
        let probe_owner = source.owner.clone();
        let probe_repo = source.repo.clone();
        let probe_target = target_sha.clone();
        // PANIC of the core: the probe returns "not cached" — the path
        // that follows (fetch + re-check) is entirely mapped into
        // failures, the run is closed in all cases (never a ghost
        // run: contract §4 holds without `.expect`).
        let has = tokio::task::spawn_blocking(move || {
            probe_mirrors.mirror_has(&probe_owner, &probe_repo, &probe_target, timeout)
        })
        .await
        .unwrap_or(false);
        if has {
            Acquired::Mirror // objects already local: zero network (offline OK)
        } else {
            let outcome = {
                let fm_mirrors = mirrors.clone();
                let fm_owner = source.owner.clone();
                let fm_repo = source.repo.clone();
                let fm_remote = remote.clone();
                let fm_token = token.clone();
                tokio::task::spawn_blocking(move || {
                    fm_mirrors.fetch_mirror(
                        &fm_owner,
                        &fm_repo,
                        &fm_remote,
                        timeout,
                        timeout_s,
                        fm_token.as_deref(),
                    )
                })
                .await
                // PANIC of the core: named failure, normal error path
                // (the offline fallback and the final failure write the run).
                .unwrap_or_else(|_| Err(GithubError::Git(panic_message().to_string())))
            };
            match outcome {
                Ok(()) => {
                    let re_mirrors = mirrors.clone();
                    let re_owner = source.owner.clone();
                    let re_repo = source.repo.clone();
                    let re_target = target_sha.clone();
                    let has = tokio::task::spawn_blocking(move || {
                        re_mirrors.mirror_has(&re_owner, &re_repo, &re_target, timeout)
                    })
                    .await
                    .unwrap_or(false);
                    if has {
                        Acquired::Mirror
                    } else {
                        // The sha announced by ls-remote never arrived:
                        // ref unknown to the repo (or force-push past).
                        return Err(failed(
                            store,
                            project,
                            clock,
                            GithubError::RefNotFound(source_ref.clone()).to_string(),
                        )
                        .await);
                    }
                }
                Err(error) => {
                    // Fetch failed (network down): offline fallback onto the
                    // ref known by the mirror, with a warning (never a silence).
                    if matches!(error, GithubError::Network(_)) {
                        let of_mirrors = mirrors.clone();
                        let of_mirror = mirror.clone();
                        let of_ref = source_ref.clone();
                        let resolved = tokio::task::spawn_blocking(move || {
                            of_mirrors.resolve_local(&of_mirror, &of_ref, timeout)
                        })
                        .await
                        .unwrap_or_else(|_| Err(GithubError::Git(panic_message().to_string())));
                        match resolved {
                            Ok(local_sha) => {
                                warnings.push(format!(
                                    "github: fetch unreachable ({error}) — scanned from the local mirror at {local_sha}"
                                ));
                                target_sha = local_sha;
                                Acquired::Mirror
                            }
                            Err(_) => {
                                return Err(failed(store, project, clock, error.to_string()).await);
                            }
                        }
                    } else {
                        return Err(failed(store, project, clock, error.to_string()).await);
                    }
                }
            }
        }
    } else {
        let ce_mirrors = mirrors.clone();
        let ce_remote = remote.clone();
        let ce_token = token.clone();
        match tokio::task::spawn_blocking(move || {
            ce_mirrors.clone_ephemeral(&ce_remote, timeout, timeout_s, ce_token.as_deref())
        })
        .await
        // PANIC of the core: named failure, normal path (run written in error).
        .unwrap_or_else(|_| Err(GithubError::Git(panic_message().to_string())))
        {
            Ok(tmp) => Acquired::Ephemeral(tmp),
            Err(error) => return Err(failed(store, project, clock, error.to_string()).await),
        }
    };
    let root: PathBuf = match &acquired {
        Acquired::Ephemeral(path) => path.clone(),
        Acquired::Mirror => mirror.clone(),
    };

    // Peel of an annotated tag: ls-remote of a tag ref returns the TAG
    // object, the numstat window wants a COMMIT (rev-parse <sha>^{commit}
    // peels). BLOCKING git call → blocking pool (SPEC-023); a failure keeps
    // the raw sha (behavior kept — the object pass that follows fails
    // nominatively if the sha is unreadable).
    let peel_mirrors = mirrors.clone();
    let peel_root = root.clone();
    let peel_target = target_sha.clone();
    let commit_sha = tokio::task::spawn_blocking(move || {
        peel_mirrors.resolve_local(&peel_root, &peel_target, timeout)
    })
    .await
    .unwrap_or_else(|_| Err(GithubError::Git(panic_message().to_string())))
    .unwrap_or_else(|_| target_sha.clone());

    // [4] Read through OBJECTS (ls-tree + cat-file) + write pipeline
    // shared with the local source.
    let caps = ScanCaps {
        max_blob_bytes: Some(settings.max_blob_mb.saturating_mul(1_048_576)),
        max_files: usize::try_from(settings.max_files).unwrap_or(usize::MAX),
        timeout,
    };
    let report = scan_inner(
        store,
        project,
        &root,
        Some(RemoteScan {
            sha: commit_sha.clone(),
            caps,
            timeout_s,
        }),
        clock,
        progress,
        mirrors.git_cancel(),
    )
    .await;

    // [5] Purge / installation — ALWAYS (I1):
    // - ephemeral: the tmp goes away, success as failure;
    // - keep_offline: the freshly cloned tmp becomes the mirror
    //   (opt-in persistence), only on a successful scan.
    // The potentially long DISK operations go through the blocking pool
    // (SPEC-023: the "call class eradicated" announcement):
    // `install_mirror` = dir_size of the clone + rename of a folder possibly
    // worth GiB; `purge_tmp` = remove_dir_all of the whole tmp.
    // `touch_last_fetch`, itself, stays on the worker: writing a
    // ~20-byte buffer into an open folder — measured duration < 1 ms, bounded
    // (moving it would only add one more spawn).
    match (&acquired, report.status) {
        (Acquired::Ephemeral(tmp), ScanStatus::Ok) if keep_offline => {
            let in_tmp = tmp.clone();
            let in_mirrors = mirrors.clone();
            let in_owner = source.owner.clone();
            let in_repo = source.repo.clone();
            let in_max = settings.max_per_repo_mb;
            let installed = tokio::task::spawn_blocking(move || {
                in_mirrors.install_mirror(&in_tmp, &in_owner, &in_repo, in_max, now_epoch)
            })
            .await
            .unwrap_or_else(|_| Err(GithubError::Git(panic_message().to_string())));
            if let Err(error) = installed {
                return Err(failed(store, project, clock, error.to_string()).await);
            }
            mirrors.touch_last_fetch(&source.owner, &source.repo, now_epoch);
        }
        (Acquired::Ephemeral(tmp), _) => {
            let out_tmp = tmp.clone();
            let out_mirrors = mirrors.clone();
            // purge_tmp is itself best-effort (the deletion races
            // are silent, I7): the JoinHandle is consumed, a
            // deletion panic cannot leave anything a later
            // write or the boot sweep would not delete.
            let _ = tokio::task::spawn_blocking(move || out_mirrors.purge_tmp(&out_tmp)).await;
        }
        (Acquired::Mirror, _) => {
            mirrors.touch_last_fetch(&source.owner, &source.repo, now_epoch);
        }
    }

    let mut report = report;
    report.warnings.extend(warnings);
    report.head_sha = Some(commit_sha);
    Ok(report)
}

/// The fast path (SPEC-014 I4): the sha has not changed since the
/// last successful scan — the numstat window is already in the database,
/// nothing to re-download. The only thing that "moves" over time is the
/// current day: its snapshot is written from the known state (stock of the
/// last snapshot; zero flows — an identical sha brings no new commit).
async fn rewrite_snapshot_from_db(
    store: &Store,
    project: &ProjectRow,
    sha: &str,
    clock: &ScanClock,
) -> ScanReport {
    let Ok(tz) = project.timezone.parse::<Tz>() else {
        return failed(store, project, clock, "unknown IANA timezone".to_string()).await;
    };
    let today = clock.now.with_timezone(&tz).date_naive();
    let today_iso = iso_day(today);
    let row = match store.snapshot_on(project.id, &today_iso).await {
        Ok(Some(existing)) => SnapshotRow {
            created_at: clock.rfc().to_string(),
            ..existing
        },
        _ => match store.latest_snapshot(project.id).await {
            Ok(Some(latest)) => SnapshotRow {
                project_id: project.id,
                date: today_iso,
                tz: project.timezone.clone(),
                total_lines: latest.total_lines,
                code: latest.code,
                tests: latest.tests,
                added: 0,
                deleted: 0,
                test_added: 0,
                test_deleted: 0,
                test_commits: 0,
                commits: 0,
                head_hash: Some(sha.to_string()),
                created_at: clock.rfc().to_string(),
            },
            _ => {
                return failed(
                    store,
                    project,
                    clock,
                    "no snapshot to rewrite from".to_string(),
                )
                .await;
            }
        },
    };
    if let Err(error) = store.upsert_snapshot(&row).await {
        return failed(store, project, clock, error.to_string()).await;
    }
    if let Err(error) = store
        .set_scan_status(
            project.id,
            nexus_store::models::ProjectStatus::Ok,
            None,
            clock.rfc(),
        )
        .await
    {
        return failed(store, project, clock, error.to_string()).await;
    }
    ScanReport {
        status: ScanStatus::Ok,
        error: None,
        warnings: Vec::new(),
        duration_ms: 0,
        available: true,
        head_sha: Some(sha.to_string()),
        // Fast path: a snapshot rewritten from the database, no
        // read work — the very definition of a warm scan.
        warm: true,
        snapshots_written: 1,
    }
}

/// Applies the total quota of the cache: LRU eviction then switch to error
/// of the projects whose mirror was evicted (clear message, SPEC-008).
/// Used at scan AND at creation (the clone of a new mirror can
/// evict the old ones).
pub(crate) async fn enforce_quota(
    store: &Store,
    mirrors: &MirrorManager,
    settings: &GithubSettings,
    now_rfc: &str,
) {
    let quota_bytes = settings.quota_mb.saturating_mul(1_048_576);
    // The eviction measures the DISK (`dir_size` over the whole mirrors/,
    // possibly worth GiB) and deletes whole folders (`remove_dir_all`)
    // — BLOCKING call → blocking pool (SPEC-023); a panic here
    // leaves the mirrors as they are (conservative avoidance).
    let evict_mirrors = mirrors.clone();
    let evicted = tokio::task::spawn_blocking(move || evict_mirrors.evict_lru(quota_bytes))
        .await
        .unwrap_or_default();
    for (owner, repo) in evicted {
        let Ok(projects) = store.list_projects().await else {
            continue;
        };
        for project in projects {
            let affected = project.github_owner.as_deref() == Some(owner.as_str())
                && project.github_repo.as_deref() == Some(repo.as_str());
            if !affected {
                continue;
            }
            let message = GithubError::Evicted(format!("{owner}/{repo}")).to_string();
            let _ = store
                .set_scan_status(
                    project.id,
                    nexus_store::models::ProjectStatus::Error,
                    Some(&message),
                    now_rfc,
                )
                .await;
            tracing::warn!(target: "nexus_api", project_id = project.id, mirror = %format!("{owner}/{repo}"), "mirror evicted (quota)");
        }
    }
}

/// The heart of the scan (local source OR objects of the mirror/clone).
/// SPEC-013: `progress` feeds the `scan.progress` events (Files/Log/
/// Roadmap steps), local failures follow the taxonomy (`repo missing`,
/// `not a repo`, `git binary missing`, `permission denied`) and the number
/// of written snapshots goes up in the report (`scan.done`).
async fn scan_inner(
    store: &Store,
    project: &ProjectRow,
    root: &Path,
    remote: Option<RemoteScan>,
    clock: &ScanClock,
    progress: Option<nexus_core::scan::ScanProgress<'_>>,
    cancel: &git::CancelFlag,
) -> ScanReport {
    let tz: Tz = match project.timezone.parse() {
        Ok(tz) => tz,
        Err(_) => {
            return failed(store, project, clock, "unknown IANA timezone".to_string()).await;
        }
    };
    let today = clock.now.with_timezone(&tz).date_naive();

    // Days ≤ imported_until (legacy import) are never rewritten.
    let imported_until: Option<NaiveDate> = project
        .imported_until
        .as_deref()
        .and_then(|day| NaiveDate::parse_from_str(day, "%Y-%m-%d").ok());

    // [1] A readable HEAD is mandatory for a LOCAL source (empty
    // repo → project in error, never a wrong number). A remote source
    // already knows its sha (ls-remote / mirror): no HEAD to read.
    // SPEC-013 taxonomy: the failure case is named (missing path,
    // non-git repo, missing git, permissions) — it is the project
    // message AND the doctor remedy key.
    if remote.is_none() {
        if !root.exists() {
            return failed(store, project, clock, "repo missing".to_string()).await;
        }
        if std::fs::read_dir(root).is_err() {
            return failed(store, project, clock, "permission denied".to_string()).await;
        }
        if !root.join(".git").exists() {
            return failed(store, project, clock, "not a repo".to_string()).await;
        }
        // SPEC-063: the HEAD check spawns git (bounded 10 s) — it runs
        // on the blocking pool, never on the job's async worker.
        let root_head = root.to_path_buf();
        let head = tokio::task::spawn_blocking(move || git::rev_parse_head(&root_head))
            .await
            .unwrap_or_else(|_| {
                Err(git::GitError::Spawn(std::io::Error::other(
                    "HEAD check interrupted",
                )))
            });
        if let Err(error) = head {
            return failed(
                store,
                project,
                clock,
                classify_local_git_failure(&error).to_string(),
            )
            .await;
        }
    }
    let rev = remote.as_ref().map_or("HEAD", |remote| remote.sha.as_str());

    // [2] Scan window: from the oldest commit (author date) to today
    // (the git call is blocking → blocking pool, see
    // [`run_blocking_with_progress`]: the SSE stream stays alive during the scan).
    let earliest_root = root.to_path_buf();
    let earliest_rev = rev.to_string();
    let earliest_timeout = remote
        .as_ref()
        .map_or(git::DEFAULT_TIMEOUT, |r| r.caps.timeout);
    // SPEC-029: the git call of the block is born inside the cancellation
    // scope of the server carried by the flag passed by the caller (the SAME
    // as the mirror operations of the scan).
    let earliest_cancel = cancel.clone();
    let first_day = run_blocking_with_progress(None, move |_| {
        earliest_day(
            &earliest_root,
            &earliest_rev,
            tz,
            earliest_timeout,
            &earliest_cancel,
        )
    })
    .await;
    // PANIC of the core: run failure (closed `error` with user
    // message), never a silent scan nor a ghost run (contract §4).
    let Ok(first_day) = first_day else {
        return failed(store, project, clock, panic_message().to_string()).await;
    };
    let first_day = first_day.unwrap_or(today).min(today);
    let window = nexus_core::config::ScanWindow {
        first_day,
        last_day: today,
    };

    // [3] Core scan (git oracle, blacklist/tests globs, roadmaps). The
    // effective blacklist = built-in (above, legacy inheritance) + project
    // globs; the roadmap files stay parsed despite the blacklist
    // (core reads the list of tracked files).
    let mut blacklist_globs = BUILTIN_BLACKLIST_GLOBS
        .iter()
        .map(|glob| glob.to_string())
        .collect::<Vec<_>>();
    blacklist_globs.extend(project.blacklist.0.iter().cloned());
    let config = ProjectConfig {
        blacklist_globs,
        tests_globs: project.tests_globs.0.clone(),
        roadmap_globs: project.roadmap_globs.0.clone(),
        timezone: tz,
    };
    // SPEC-023: the heart of the scan is a suite of BLOCKING git calls —
    // they go to the blocking pool with the progress pumped toward
    // the reporter (see [`run_blocking_with_progress`]): the SSE stream
    // diffuses the steps LIVE while the runtime workers stay
    // free. Local sources keep the SPEC-003 oracle
    // unchanged (same functions, same arguments).
    let core_root = root.to_path_buf();
    let core_config = config.clone();
    let core_window = window;
    let core_now = clock.now;
    let core_remote = remote
        .as_ref()
        .map(|remote| (remote.sha.clone(), remote.caps));
    let result = run_blocking_with_progress(progress, move |core_progress| match &core_remote {
        // Local source: disk read, unchanged SPEC-003 oracle.
        None => nexus_core::scan::scan_project_progress(
            &core_root,
            &core_config,
            &core_window,
            core_now,
            core_progress,
        ),
        // Remote source: read through OBJECTS (ls-tree + cat-file), SPEC-014
        // caps applied (max_files, max_blob_mb, timeout — the timeout
        // lives in ScanCaps since SPEC-013).
        Some((sha, caps)) => nexus_core::scan::scan_objects_progress(
            &core_root,
            sha,
            &core_config,
            &core_window,
            core_now,
            caps,
            core_progress,
        ),
    })
    .await;
    let result = match result {
        // PANIC of the core: run closed `error` (never a ghost run).
        Err(_) => return failed(store, project, clock, panic_message().to_string()).await,
        Ok(Ok(result)) => result,
        Ok(Err(error)) => {
            // SPEC-014 taxonomy amended by SPEC-023: a timeout is the
            // scan cap (the git process was killed) and carries
            // the STEP that was running (ls-tree/cat-file = "Reading files",
            // numstat pass = "Reading history") — the user
            // message tells the truth (actual step, actually applied
            // cap).
            let message = match (&remote, &error) {
                (Some(remote), nexus_core::error::ScanError::GitTimeout { step }) => {
                    GithubError::Timeout(remote.timeout_s, step).to_string()
                }
                _ => error.to_string(),
            };
            return failed(store, project, clock, message).await;
        }
    };
    let mut warnings = result.warnings.clone();

    // [4] Legacy "commit line" numbers (raw shortstat): same log,
    // sums WITHOUT blacklist filter, root → 0/0/0. SPEC-023: the
    // remote pass runs under the SCAN CAP (no more the legacy 10 s, which
    // killed it while announcing 300 s); the local source keeps
    // DEFAULT_TIMEOUT (SPEC-003 oracle intact). A timeout there is carried
    // by the "Reading history" step. The git calls are blocking →
    // blocking pool (the SSE stream stays alive during the 40 s of the log).
    let (since_iso, _) = day_bounds(first_day, tz);
    let (_, until_iso) = day_bounds(today, tz);
    let numstat_timeout = remote
        .as_ref()
        .map_or(git::DEFAULT_TIMEOUT, |r| r.caps.timeout);
    let numstat_root = root.to_path_buf();
    let numstat_rev = rev.to_string();
    let raw_stats: BTreeMap<String, (i64, i64, i64)> =
        match run_blocking_with_progress(None, move |_| {
            git::log_numstat_at(
                &numstat_root,
                &numstat_rev,
                &since_iso,
                &until_iso,
                numstat_timeout,
            )
        })
        .await
        {
            // PANIC of the core: run closed `error` (never a ghost run).
            Err(_) => return failed(store, project, clock, panic_message().to_string()).await,
            Ok(Ok(bytes)) => {
                let parsed = numstat::parse_log(&bytes);
                warnings.extend(parsed.warnings);
                // The roots of the history (the git call is BLOCKING →
                // blocking pool, SPEC-023: no runtime
                // worker held by a subprocess). A possible panic
                // is treated like the other passes: written failure, run
                // closed — never a silence (empty roots would change
                // the shortstats of the root commits).
                let roots_root = root.to_path_buf();
                let roots_rev = rev.to_string();
                let Ok(roots) = tokio::task::spawn_blocking(move || {
                    git::rev_list_roots(&roots_root, &roots_rev, numstat_timeout)
                })
                .await
                else {
                    return failed(store, project, clock, panic_message().to_string()).await;
                };
                parsed
                    .commits
                    .iter()
                    .map(|record| {
                        let mut insertions = 0_i64;
                        let mut deletions = 0_i64;
                        let mut files = 0_i64;
                        for entry in &record.changes {
                            // Raw shortstat: binaries (0/0) count
                            // as changed files.
                            insertions +=
                                i64::try_from(entry.added.unwrap_or(0)).unwrap_or(i64::MAX);
                            deletions +=
                                i64::try_from(entry.deleted.unwrap_or(0)).unwrap_or(i64::MAX);
                            files += 1;
                        }
                        if roots.contains(&record.hash) {
                            // `git diff hash^..hash` fails on the root
                            // commit: the legacy oracle writes 0/0/0.
                            insertions = 0;
                            deletions = 0;
                            files = 0;
                        }
                        (record.hash.clone(), (insertions, deletions, files))
                    })
                    .collect()
            }
            Ok(Err(error)) => {
                let message = match (&remote, &error) {
                    (Some(remote), git::GitError::Timeout { .. }) => GithubError::Timeout(
                        remote.timeout_s,
                        nexus_core::scan::ScanStep::Log.label(),
                    )
                    .to_string(),
                    _ => error.to_string(),
                };
                return failed(store, project, clock, message).await;
            }
        };

    // [5] Commits grouped by day (author date in the project timezone).
    let mut commits_by_day: BTreeMap<NaiveDate, Vec<CommitRow>> = BTreeMap::new();
    for commit in &result.commits {
        let Some(day) = day_of(&commit.date, tz) else {
            warnings.push(format!(
                "scan: unreadable commit date skipped: {}",
                commit.hash
            ));
            continue;
        };
        commits_by_day.entry(day).or_default().push(CommitRow {
            project_id: project.id,
            hash: commit.hash.clone(),
            snapshot_day: iso_day(day),
            date: commit.date.clone(),
            message: commit.message.clone(),
            author: Some(commit.author.clone()),
            additions: i64::try_from(commit.additions).unwrap_or(i64::MAX),
            deletions: i64::try_from(commit.deletions).unwrap_or(i64::MAX),
            files_changed: i64::from(commit.files_changed),
        });
    }

    // Flows per day from the scan result (indexed by ISO day).
    let flows: BTreeMap<String, (u64, u64, u64, u64, u32)> = result
        .days
        .iter()
        .map(|day| {
            (
                day.date.clone(),
                (
                    day.added,
                    day.deleted,
                    day.test_added,
                    day.test_deleted,
                    day.test_commits,
                ),
            )
        })
        .collect();

    // All the days to snapshot: days with commits + today.
    let mut days: BTreeSet<NaiveDate> = commits_by_day.keys().copied().collect();
    days.insert(today);

    // [6] Writes: commits + display stats per day, snapshots
    // (historical backfill + real stock today). SPEC-013: the number
    // of written snapshots feeds the `scan.done` event. SPEC-023:
    // the `write` step is emitted BEFORE the loop — the modal displays
    // "Writing snapshots".
    if let Some(report) = progress {
        report(nexus_core::scan::ScanStep::Write);
    }
    let mut running: i64 = 0;
    let mut snapshots_written: u64 = 0;
    for day in days {
        let day_iso = iso_day(day);
        let is_imported_day = imported_until.is_some_and(|until| day <= until);
        let commit_rows = commits_by_day.get(&day).map(Vec::as_slice).unwrap_or(&[]);
        let (added, deleted, test_added, test_deleted, test_commits) =
            flows.get(&day_iso).copied().unwrap_or((0, 0, 0, 0, 0));

        if day < today {
            // Historical day: legacy backfill reconstruction (gap 3).
            let stock = running;
            let row = SnapshotRow {
                project_id: project.id,
                date: day_iso.clone(),
                tz: project.timezone.clone(),
                total_lines: stock,
                code: stock,
                tests: 0,
                added: i64::try_from(added).unwrap_or(i64::MAX),
                deleted: i64::try_from(deleted).unwrap_or(i64::MAX),
                test_added: 0,
                test_deleted: 0,
                test_commits: i64::from(test_commits),
                commits: i64::try_from(commit_rows.len()).unwrap_or(i64::MAX),
                head_hash: Some(result.head_hash.clone()),
                created_at: clock.rfc().to_string(),
            };
            let written = if is_imported_day {
                store.insert_snapshot_if_absent(&row).await.is_ok()
            } else {
                store.upsert_snapshot(&row).await.is_ok()
            };
            if written {
                snapshots_written += 1;
            }
            // The cumulation never goes below 0 (legacy reconstruction).
            running = (running + i64::try_from(added).unwrap_or(i64::MAX)
                - i64::try_from(deleted).unwrap_or(i64::MAX))
            .max(0);
        } else {
            // Today: real stock (wc by globs, code/tests broken down).
            let row = SnapshotRow {
                project_id: project.id,
                date: day_iso.clone(),
                tz: project.timezone.clone(),
                total_lines: i64::try_from(result.total_lines).unwrap_or(i64::MAX),
                code: i64::try_from(result.code_lines).unwrap_or(i64::MAX),
                tests: i64::try_from(result.test_lines).unwrap_or(i64::MAX),
                added: i64::try_from(added).unwrap_or(i64::MAX),
                deleted: i64::try_from(deleted).unwrap_or(i64::MAX),
                test_added: i64::try_from(test_added).unwrap_or(i64::MAX),
                test_deleted: i64::try_from(test_deleted).unwrap_or(i64::MAX),
                test_commits: i64::from(test_commits),
                commits: i64::try_from(commit_rows.len()).unwrap_or(i64::MAX),
                head_hash: Some(result.head_hash.clone()),
                created_at: clock.rfc().to_string(),
            };
            let written = if is_imported_day {
                store.insert_snapshot_if_absent(&row).await.is_ok()
            } else {
                store.upsert_snapshot(&row).await.is_ok()
            };
            if written {
                snapshots_written += 1;
            }
        }

        // Commits + display stats of the day (never in the imported
        // scope: imported commits stay verbatim, SPEC-004).
        if !is_imported_day && !commit_rows.is_empty() {
            let stats: Vec<LineStatRow> = commit_rows
                .iter()
                .filter_map(|row| {
                    raw_stats
                        .get(&row.hash)
                        .map(|(insertions, deletions, files)| LineStatRow {
                            project_id: project.id,
                            hash: row.hash.clone(),
                            snapshot_day: day_iso.clone(),
                            insertions: *insertions,
                            deletions: *deletions,
                            files_changed: *files,
                        })
                })
                .collect();
            if let Err(error) = store
                .replace_commits_for_day(project.id, &day_iso, commit_rows)
                .await
            {
                return failed(store, project, clock, error.to_string()).await;
            }
            if let Err(error) = store
                .replace_line_stats_for_day(project.id, &day_iso, &stats)
                .await
            {
                return failed(store, project, clock, error.to_string()).await;
            }
        }
    }

    // [7] Project status: ok. The scanned sha (HEAD) is journaled
    // (scan_runs.head_sha, SPEC-008).
    if let Err(error) = store
        .set_scan_status(
            project.id,
            nexus_store::models::ProjectStatus::Ok,
            None,
            clock.rfc(),
        )
        .await
    {
        return failed(store, project, clock, error.to_string()).await;
    }
    ScanReport {
        status: ScanStatus::Ok,
        error: None,
        warnings,
        duration_ms: 0,
        available: true,
        head_sha: Some(result.head_hash),
        warm: false,
        snapshots_written,
    }
}

/// Local taxonomy (SPEC-013) of a git failure BEFORE any read: a
/// missing git process is a named case (`git binary missing` — doctor
/// remedy: install git), a permission refusal too (`permission
/// denied`); the rest keeps the historical message (empty repo or
/// broken checkout). The returned message IS `projects.error` and the
/// doctor remedy key.
#[must_use]
pub fn classify_local_git_failure(error: &git::GitError) -> &'static str {
    match error {
        git::GitError::Spawn(io_error) if io_error.kind() == std::io::ErrorKind::NotFound => {
            "git binary missing"
        }
        git::GitError::Failed { stderr, .. }
            if stderr.to_lowercase().contains("permission denied") =>
        {
            "permission denied"
        }
        _ => "no readable HEAD (empty repository or broken checkout)",
    }
}

/// The oldest day of the repo (author date, project timezone) — lower
/// bound of the scan window. `git log --reverse` outputs from the oldest to
/// the newest: the **first** line is the oldest non-merge record
/// (without `--max-count`, which bounds BEFORE the inversion). The call
/// is born inside the server's cancellation scope (`cancel`, SPEC-029): a
/// stop during the blocking kills the process with its group.
fn earliest_day(
    root: &Path,
    rev: &str,
    tz: Tz,
    timeout: Duration,
    cancel: &git::CancelFlag,
) -> Option<NaiveDate> {
    let out = git::scoped_cancel(cancel, || {
        git::run(
            root,
            &[
                "log",
                rev,
                "--format=%aI",
                "--reverse",
                "--no-merges",
                "--root",
            ],
            timeout,
        )
    })
    .ok()?;
    let first_line = String::from_utf8_lossy(&out.stdout)
        .lines()
        .next()?
        .trim()
        .to_string();
    day_of_commit("earliest", &first_line, tz).ok()
}

/// Scan failure: project status in error + `error` report.
async fn failed(
    store: &Store,
    project: &ProjectRow,
    clock: &ScanClock,
    message: String,
) -> ScanReport {
    tracing::warn!(target: "nexus_api", project_id = project.id, error = %message, "scan failed");
    let _ = store
        .set_scan_status(
            project.id,
            nexus_store::models::ProjectStatus::Error,
            Some(&message),
            clock.rfc(),
        )
        .await;
    ScanReport {
        status: ScanStatus::Error,
        error: Some(message),
        warnings: Vec::new(),
        duration_ms: 0,
        available: false,
        head_sha: None,
        warm: false,
        snapshots_written: 0,
    }
}
