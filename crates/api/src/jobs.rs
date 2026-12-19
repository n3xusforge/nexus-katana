//! Scan jobs DETACHED from the request (SPEC-023): a `tokio::spawn` per
//! scan, whose future lives beyond the HTTP connection — a
//! client disconnect no longer cancels the job, the run ends in all
//! cases and the SSE stream alone tells the progression.
//!
//! Mechanics:
//! - the scan lock (`AppState::scan_lock`) is TAKEN BY THE REQUEST
//!   (synchronous 409 `scan_in_progress` decision) then MOVED into the
//!   task: a second trigger during the job is refused without
//!   waiting;
//! - the task carries the scan (`crate::scan::scan_project_to_store`) and
//!   the emission of the events (`scan.started/progress/done/failed`);
//! - it listens to the shared stop signal (SPEC-019): a shutdown during
//!   the job closes the run `cancelled`, purges the tmp and RESTORES the
//!   project status captured at the opening — never degrade a previous
//!   `ok`;
//! - SPEC-024: the run is opened BEFORE the `running` switch of the
//!   project ([`RunOpening`]) — inside the job, after the pool permit
//!   acquisition for the global scan; a creation writes project + first
//!   run in ONE store transaction before the job. A failure of the run
//!   opening stops the job without a switch nor a scan: the hydration
//!   channel (any page loaded in the middle of a scan sees the "in
//!   progress" row without SSE replay) stays true a few milliseconds
//!   later, and the ghost "project `running` without run" becomes
//!   impossible by construction;
//! - the pool of the global scan (`SCAN_PARALLELISM`, SPEC-023 §5) is a
//!   [`Semaphore`] whose permit is acquired WITHIN the task and held its
//!   whole duration: at most 4 jobs scan at the same time, and the 202
//!   stays immediate (the request never waits for a permit).

use std::sync::Arc;

use tokio::sync::{OwnedMutexGuard, Semaphore};
use tracing::Instrument;

use nexus_store::models::{ProjectRow, ProjectStatus, ScanStatus};

use crate::server::AppState;

/// The error carried by a run closed `cancelled` (server shutdown during
/// the job) — visible in `scan_runs.error` if the run never finished.
const CANCEL_ERROR: &str = "scan cancelled (server stopped)";

/// The run opening of a job (SPEC-024 §1):
/// - [`RunOpening::InJob`] — the job writes ITSELF "run first, switch
///   then" ([`nexus_store::runs`] `open_scan_run_then_set_running`,
///   after the pool permit acquisition for the global scan): a
///   failure of the run opening (project deleted in between — FK)
///   stops the job WITHOUT switch NOR scan;
/// - [`RunOpening::PreOpened`] — the run was already written before the
///   job (creation: the INSERT of the project and the opening of its first
///   run in ONE store transaction, [`Store::create_project_with_opening_run`])
///   ; the project was born `running`, nothing to switch.
#[derive(Debug, Clone, Copy)]
pub enum RunOpening {
    /// The run is opened WITHIN the job (refresh of a project, global scan).
    InJob,
    /// The run was pre-opened (creation) — its id travels here.
    PreOpened(i64),
}

/// The launcher of the scan jobs (carried by [`AppState`], SPEC-023). No
/// own state: the "how many are running" accounting lives in the database
/// (`scan_runs.status = 'running'`, read by `activeScans`) and the scan
/// lock lives in [`AppState::scan_lock`] — this type only DETACHES
/// the future correctly.
#[derive(Debug, Clone, Default)]
pub struct ScanJobs;

impl ScanJobs {
    /// Opens the job of a project: `tokio::spawn` of the owner task.
    /// `guard` is the lock taken by the request: it lives in the task
    /// until the end of the job (synchronous 409 for any second
    /// trigger). `previous` is the project state captured before the
    /// `running` switch (`None` for a creation) — the state restored by
    /// a cancellation. `pool` is the permit pool of the GLOBAL scan
    /// (`SCAN_PARALLELISM`, SPEC-023 §5) — `None` for a scan that has
    /// no pool (creation, refresh of a single project).
    ///
    /// # The permit is acquired WITHIN the detached task, for its WHOLE duration
    ///
    /// Acquiring the permit in the LAUNCH TASK would be wrong twice
    /// : (a) the launch tasks are joined BEFORE the 202 — the
    /// request would wait for a free permit and the 202 would no longer be
    /// immediate; (b) control returned at the end of `start`, the permit
    /// would only cover the launch, not the job — N projects would trigger
    /// N simultaneous scans (the defect fixed here). Acquired in the
    /// detached task and carried until its end, the permit BOUNDS the
    /// number of jobs scanning at the same time: the 5th project and the
    /// following wait their turn HERE, without consuming either a request
    /// worker or a lock.
    ///
    /// Specifically NOT a returned `JoinHandle`: the future is detached
    /// (contract §4 — "disconnect ≠ cancellation"); the server that
    /// shuts down triggers the shared signal and the task closes itself
    /// its run as `cancelled`.
    ///
    /// PRECONDITION (set by the caller, under the lock): the project state
    /// is captured (`previous`) BEFORE the job; the `running` WRITE is
    /// done WITHIN the job, AFTER the run opening (SPEC-024 — the
    /// structural order [`Store::open_scan_run_then_set_running`]):
    /// - global scan (pool): after the permit acquisition — a project
    ///   waiting for the pool stays in its known state (never a
    ///   ghost `running` if the shutdown falls during the queue);
    /// - refresh of a project (no pool): right away in the job;
    /// - creation: [`RunOpening::PreOpened`] — the run was born with the
    ///   project in ONE transaction, the switch is already its own.
    pub async fn start(
        &self,
        state: &AppState,
        project: ProjectRow,
        previous: Option<ProjectStatus>,
        guard: OwnedMutexGuard<()>,
        pool: Option<Arc<Semaphore>>,
        opening: RunOpening,
    ) {
        let state = state.clone();
        let jobs_span = tracing::info_span!(
            target: "nexus_api",
            "scan_job",
            project_id = project.id,
        );
        tokio::spawn(
            async move {
                // The permit of the global pool: acquired HERE (detached
                // task), held until the END of the job — at most
                // SCAN_PARALLELISM jobs scan at the same time.
                // `acquire_owned` can only fail if the semaphore is closed
                // (never here).
                let mut _pool_permit = None;
                if let Some(pool) = pool {
                    // `acquire_owned` can only fail if the semaphore
                    // is closed (never here).
                    _pool_permit = pool.acquire_owned().await.ok();
                }
                let _guard = guard;
                // SPEC-024 — the run opening BEFORE the switch, within the
                // job (creation: run pre-opened by the birth
                // transaction, nothing to do here). A failure of the opening
                // (project deleted in between — FK) stops the job:
                // NO `running` switch, NO scan — never a scan
                // without an opened run (the run is the audit trail AND the
                // `activeScans` counter).
                let run_id = match opening {
                    RunOpening::PreOpened(run_id) => Some(run_id),
                    RunOpening::InJob => {
                        match state
                            .store
                            .open_scan_run_then_set_running(
                                project.id,
                                nexus_store::models::ScanKind::Cold,
                                &crate::scan::rfc3339_now(),
                                previous.map(nexus_store::models::ProjectStatus::as_str),
                            )
                            .await
                        {
                            Ok(opened) => {
                                if !opened.running_written {
                                    tracing::warn!(
                                        target: "nexus_api",
                                        project_id = project.id,
                                        "cannot set the project to running — the job continues"
                                    );
                                }
                                Some(opened.run_id)
                            }
                            Err(error) => {
                                tracing::warn!(
                                    target: "nexus_api",
                                    project_id = project.id,
                                    error = %error,
                                    "cannot open the run — NO running switch, NO scan (job stopped)"
                                );
                                return;
                            }
                        }
                    }
                };
                run_job(state, project, previous, run_id).await;
            }
            .instrument(jobs_span),
        );
    }
}

/// The body of the detached job: NATURAL outcome of the scan or
/// cancellation at the stop signal — the run is closed IN ALL CASES
/// (`ok`/`error`/`cancelled`), the tmp purged, the status restored as
/// needed (§4). `run_id` (SPEC-024): the id of the run opened before
/// entering the scan (the job only executes here if the opening
/// succeeded).
async fn run_job(
    state: AppState,
    project: ProjectRow,
    previous: Option<ProjectStatus>,
    run_id: Option<i64>,
) {
    // The detached job no longer depends on the connection: the select!
    // decides between the NATURAL outcome of the scan and the server
    // shutdown. The loser of the select is dropped cleanly (the scan
    // interrupts at its next await; the process exits anyway at the drain).
    let outcome = tokio::select! {
        report = scan_and_notify(&state, &project, previous, run_id) => Ok(report),
        _ = state.shutdown.wait() => Err(()),
    };
    let Err(()) = outcome else { return };
    // Shutdown during the job: run closed `cancelled`, tmp purged,
    // project status restored — in ALL cases (§4).
    let now = crate::scan::rfc3339_now();
    match state
        .store
        .cancel_running_scan_run_for_project(project.id, &now, CANCEL_ERROR)
        .await
    {
        Ok(true) => {
            if let Err(error) = state
                .store
                .restore_project_after_cancel(project.id, previous, CANCEL_ERROR, &now)
                .await
            {
                tracing::warn!(
                    target: "nexus_api",
                    project_id = project.id,
                    error = %error,
                    "cannot restore the status after cancellation"
                );
            }
            // The tmp is purged IN ALL cases: at the moment of
            // the cancellation, ALL jobs receive the signal — a
            // full sweep of tmp/scan-* is exact (idempotent, the
            // deletion races are silent). BLOCKING DISK
            // call (remove_dir_all of a tmp possibly worth GiB) →
            // blocking pool (SPEC-023): the job worker hands back control.
            let sweep_mirrors = state.mirrors.clone();
            let _ = tokio::task::spawn_blocking(move || sweep_mirrors.sweep_tmp()).await;
            tracing::info!(
                target: "nexus_api",
                project_id = project.id,
                "scan job cancelled (server stopped) — run closed, tmp swept, status restored"
            );
        }
        // The run no longer exists (already closed naturally between the
        // two awaits of the select): nothing to do — the normal closing
        // has already written everything.
        Ok(false) => {}
        Err(error) => {
            tracing::warn!(
                target: "nexus_api",
                project_id = project.id,
                error = %error,
                "cannot close the run as cancelled"
            );
        }
    }
}

/// The body of the job: `scan.started`, full scan, `scan.done` /
/// `scan.failed` (+ `duration_ms`, SPEC-023). The `clone`/`write` steps
/// go through the progress callback wired onto `scan.progress`.
/// Extracted from the old `scan_and_notify` (handlers.rs): the only caller
/// is now a detached job. `run_id` (SPEC-024): the run opened by
/// the job (or pre-opened by the creation) — journaled WITHIN that run;
/// the `scan.started` only leaves with an opened run (never an event for
/// a scan that will not run).
async fn scan_and_notify(
    state: &AppState,
    project: &ProjectRow,
    previous: Option<ProjectStatus>,
    run_id: Option<i64>,
) -> crate::scan::ScanReport {
    let events = state.events.clone();
    if run_id.is_some() {
        events.send(crate::events::ScanEvent::started(project.id, "cold"));
    }
    let reporter_events = events.clone();
    let reporter = move |step: nexus_core::scan::ScanStep| {
        let event = match step {
            nexus_core::scan::ScanStep::Clone => {
                crate::events::ScanEvent::progress(project.id, "clone", 0, None)
            }
            nexus_core::scan::ScanStep::Files { done, total } => {
                crate::events::ScanEvent::progress(project.id, "files", done, Some(total))
            }
            nexus_core::scan::ScanStep::Log => {
                crate::events::ScanEvent::progress(project.id, "log", 0, None)
            }
            nexus_core::scan::ScanStep::Roadmap => {
                crate::events::ScanEvent::progress(project.id, "roadmap", 0, None)
            }
            nexus_core::scan::ScanStep::Write => {
                crate::events::ScanEvent::progress(project.id, "write", 0, None)
            }
        };
        reporter_events.send(event);
    };
    let journal = match run_id {
        Some(run_id) => crate::scan::RunJournal::Opened {
            run_id,
            previous_status: previous,
        },
        // Unreachable in practice (the job only enters here with a run
        // opened): the opening alone, never a second switch.
        None => crate::scan::RunJournal::OpenNow {
            previous_status: previous,
        },
    };
    let report = crate::scan::scan_project_to_store(
        &state.store,
        &state.mirrors,
        &state.github,
        project,
        crate::scan::now_fixed(),
        journal,
        Some(&reporter),
    )
    .await;
    if report.status == ScanStatus::Ok {
        events.send(crate::events::ScanEvent::done(
            project.id,
            report.duration_ms,
            report.snapshots_written,
        ));
    } else if let Some(error) = report.error.as_deref() {
        events.send(crate::events::ScanEvent::failed(
            project.id,
            error,
            report.duration_ms,
        ));
    } else {
        // Failed status without message: `scan.failed` with the raw
        // status (never a silence for the UI).
        events.send(crate::events::ScanEvent::failed(
            project.id,
            report.status.as_str(),
            report.duration_ms,
        ));
    }
    report
}
