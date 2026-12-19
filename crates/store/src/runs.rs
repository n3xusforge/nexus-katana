//! Operations on the `scan_runs` table — start / finish / warnings.
//!
//! Timestamps and duration are injected by the caller (no hidden
//! clock): `started_at` at [`Store::start_scan_run`], `finished_at` +
//! `duration_ms` at [`Store::finish_scan_run`], warnings as JSON.

use sqlx::types::Json;

use crate::ProjectScanOverview;
use crate::Store;
use crate::error::StoreResult;
use crate::models::{ProjectStatus, ScanKind, ScanRunRow, ScanStatus};

/// Closure of a run — the fields written by [`Store::finish_scan_run`]
/// (the run id is the method's first argument; a struct keeps the
/// call readable and extensible, SPEC-008 added `head_sha`).
#[derive(Debug, Clone)]
pub struct FinishScanRun<'a> {
    /// RFC 3339 timestamp of the closure (injected by the caller).
    pub finished_at: &'a str,
    /// `ok`/`error` — `running` stays legal (crash recovery).
    pub status: ScanStatus,
    /// Optional error message (never a credential nor a sensitive path).
    pub error: Option<&'a str>,
    /// Warnings of the scan.
    pub warnings: &'a [String],
    /// Total duration measured by the caller.
    pub duration_ms: Option<i64>,
    /// SPEC-008: the scanned sha (local HEAD, resolved ref of the GitHub mirror).
    pub head_sha: Option<&'a str>,
    /// SPEC-013: the actual nature of the run, adjusted at closure — the
    /// "unchanged sha" fast path (SPEC-014 I4) rewrites the snapshot
    /// without a clone: it is a HOT scan, whatever `kind` was set at
    /// opening (`cold`, for lack of knowing in advance). `None` = keep the
    /// opening kind. The doctor reads this kind to compare the duration
    /// against the matching budget.
    pub kind: Option<ScanKind>,
}

/// The result of the startup sweep (SPEC-024: both phases).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SweepOutcome {
    /// Phase 1: orphan `running` runs closed `cancelled`.
    pub runs_closed: usize,
    /// Phase 2: `running` projects with no live run repaired.
    pub projects_repaired: usize,
}

/// The phase 2 message when a `running` project has NO finished run:
/// the project tells the truth — nothing was ever written.
pub const NO_RESULT_MESSAGE: &str = "scan interrupted — no result was written";

/// The opening of a scan job (SPEC-024 §1): the run is open, and the
/// project's `running` switch was attempted right after. `running_written`
/// tells whether the switch held (`false` = SQL failure of the switch: the
/// job CONTINUES — the run tells the scan story, and the boot sweep would
/// repair a status left behind).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScanRunOpening {
    /// The id of the open `running` run (the API's `ScanHandle`, SPEC-007).
    pub run_id: i64,
    /// `true` when the project did switch to `running` after the opening.
    pub running_written: bool,
}

impl Store {
    /// The STRUCTURAL sequence of a scan job (SPEC-024 §1): the run
    /// `running` FIRST ([`Store::start_scan_run`]), the project's
    /// `running` switch NEXT ([`Store::set_project_running`]).
    ///
    /// Why this order: the crash window between the two writes
    /// leaves "run `running` + project at its known state" — the EXACT
    /// case [`Store::sweep_orphan_scan_runs`] already repairs at boot. The
    /// reverse order (switch written first, then run) would leave "project
    /// `running` with NO run", for which no repairer exists (the Dev
    /// Reporter incident of 2026-12-09). The defect becomes impossible by
    /// construction: a failure of the run opening (project deleted
    /// in the meantime — FK) exits BEFORE any switch, a failure of the
    /// switch AFTER an open run leaves the run open (the job continues, warn).
    pub async fn open_scan_run_then_set_running(
        &self,
        project_id: i64,
        kind: ScanKind,
        started_at: &str,
        prev_project_status: Option<&str>,
    ) -> StoreResult<ScanRunOpening> {
        // 1. THE RUN FIRST — a failure here (FK: project deleted) must
        //    not write anything else: neither switch, nor scan.
        let run_id = self
            .start_scan_run(project_id, kind, started_at, prev_project_status)
            .await?;
        // 2. THE SWITCH NEXT — its failure does not cancel the run: the
        //    job continues (the caller warns; the boot sweep would repair
        //    a status left behind). The caller reads it via
        //    `running_written`.
        let running_written = match self.set_project_running(project_id, started_at).await {
            Ok(()) => true,
            Err(_) => false,
        };
        Ok(ScanRunOpening {
            run_id,
            running_written,
        })
    }

    /// Opens a scan: inserts the row with `status = 'running'`, returns its
    /// `id` (the API's `ScanHandle`, SPEC-007). `prev_project_status`
    /// (SPEC-023): the project state captured at job opening —
    /// `None` for a first indexation (INSERT of a creation); it is
    /// the state a CANCEL will restore (never degrade an `ok`).
    pub async fn start_scan_run(
        &self,
        project_id: i64,
        kind: ScanKind,
        started_at: &str,
        prev_project_status: Option<&str>,
    ) -> StoreResult<i64> {
        let id: i64 = sqlx::query_scalar(
            "INSERT INTO scan_runs (project_id, kind, started_at, status, prev_project_status)
             VALUES (?1, ?2, ?3, 'running', ?4)
             RETURNING id",
        )
        .bind(project_id)
        .bind(ScanKind::as_str(kind))
        .bind(started_at)
        .bind(prev_project_status)
        .fetch_one(&self.pool)
        .await?;
        Ok(id)
    }

    /// Closes a scan: `finished_at`, `status`, optional `error`, warnings
    /// serialized as JSON, total duration and scanned sha (SPEC-008: the sha
    /// resolved at scan time is logged). The `running` status stays
    /// legal (crash recovery) but normal usage is `Ok`/`Error`.
    pub async fn finish_scan_run(&self, id: i64, run: FinishScanRun<'_>) -> StoreResult<()> {
        // `kind`: COALESCE — `None` keeps the opening kind (`cold`),
        // `Some(Warm)` corrects to a hot scan (SPEC-014 I4 fast path).
        sqlx::query(
            "UPDATE scan_runs SET finished_at = ?2, status = ?3, error = ?4,
                    warnings = ?5, duration_ms = ?6, head_sha = ?7,
                    kind = COALESCE(?8, kind)
             WHERE id = ?1",
        )
        .bind(id)
        .bind(run.finished_at)
        .bind(ScanStatus::as_str(run.status))
        .bind(run.error)
        .bind(Json(run.warnings.to_vec()))
        .bind(run.duration_ms)
        .bind(run.head_sha)
        .bind(run.kind.map(ScanKind::as_str))
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// The runs of a project, most recent first.
    pub async fn scan_runs_for_project(&self, project_id: i64) -> StoreResult<Vec<ScanRunRow>> {
        let rows = sqlx::query_as::<_, ScanRunRow>(
            "SELECT id, project_id, kind, started_at, finished_at, status, error,
                    warnings, duration_ms, head_sha, prev_project_status
             FROM scan_runs WHERE project_id = ?1 ORDER BY started_at DESC",
        )
        .bind(project_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows)
    }

    /// The sha of the project's last SUCCESSFUL scan (SPEC-014, I4): the
    /// basis of the "unchanged sha → snapshot rewritten from the database,
    /// no clone" fast path. `None` when no successful run has a sha (never
    /// scanned, failures only, legacy import).
    pub async fn last_ok_head_sha(&self, project_id: i64) -> StoreResult<Option<String>> {
        let sha: Option<String> = sqlx::query_scalar(
            "SELECT head_sha FROM scan_runs
             WHERE project_id = ?1 AND status = 'ok' AND head_sha IS NOT NULL
             ORDER BY started_at DESC LIMIT 1",
        )
        .bind(project_id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(sha)
    }

    /// The date of the project's last SUCCESSFUL scan (SPEC-021):
    /// `MAX(finished_at)` over runs with status `ok` — `None` when never
    /// successfully scanned (failures alone ignored, legacy import included).
    pub async fn last_scanned_at(&self, project_id: i64) -> StoreResult<Option<String>> {
        let scanned_at: Option<String> = sqlx::query_scalar(
            "SELECT MAX(finished_at) FROM scan_runs
             WHERE project_id = ?1 AND status = 'ok'",
        )
        .bind(project_id)
        .fetch_one(&self.pool)
        .await?;
        Ok(scanned_at)
    }

    /// One row per project having a snapshot or a successful scan (SPEC-021):
    /// the `head_hash` of the last snapshot and the date of the last
    /// successful scan, in ONE `GROUP BY` query — the project list gains
    /// neither a query per project nor a second N+1 next to `latest_snapshot`.
    pub async fn projects_scan_overview(&self) -> StoreResult<Vec<ProjectScanOverview>> {
        let rows = sqlx::query_as::<_, ProjectScanOverview>(
            "SELECT s.project_id,
                    s.head_hash,
                    r.last_scanned_at
             FROM snapshots s
             JOIN (
                 SELECT project_id, MAX(date) AS max_date
                 FROM snapshots GROUP BY project_id
             ) m ON m.project_id = s.project_id AND m.max_date = s.date
             LEFT JOIN (
                 SELECT project_id, MAX(finished_at) AS last_scanned_at
                 FROM scan_runs WHERE status = 'ok' GROUP BY project_id
             ) r ON r.project_id = s.project_id
             UNION
             SELECT sr.project_id, NULL, sr.last_scanned_at
             FROM (
                 SELECT project_id, MAX(finished_at) AS last_scanned_at
                 FROM scan_runs WHERE status = 'ok' GROUP BY project_id
             ) sr
             WHERE sr.project_id NOT IN (
                 SELECT DISTINCT project_id FROM snapshots
             )",
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows)
    }

    /// The number of scans IN PROGRESS (`status = 'running'`, all projects) —
    /// the Storage view exposes the "active scan missions" (SPEC-014).
    pub async fn count_running_scan_runs(&self) -> StoreResult<i64> {
        let count: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM scan_runs WHERE status = 'running'")
                .fetch_one(&self.pool)
                .await?;
        Ok(count)
    }

    /// The most recent run, all projects combined (`ORDER BY id DESC`:
    /// the id is the insertion order — `started_at` is an RFC 3339 string,
    /// not reliably comparable across offsets). SPEC-013: the row
    /// "last scan" of `nexus doctor`.
    pub async fn latest_scan_run(&self) -> StoreResult<Option<ScanRunRow>> {
        let row = sqlx::query_as::<_, ScanRunRow>(
            "SELECT id, project_id, kind, started_at, finished_at, status, error,
                    warnings, duration_ms, head_sha, prev_project_status
             FROM scan_runs ORDER BY id DESC LIMIT 1",
        )
        .fetch_optional(&self.pool)
        .await?;
        Ok(row)
    }

    /// Closes a project's `running` run AS CANCELLED (SPEC-023 §4):
    /// the server shuts down during the job — the run can no longer finish
    /// naturally. Returns `true` when a `running` run was indeed closed.
    pub async fn cancel_running_scan_run_for_project(
        &self,
        project_id: i64,
        finished_at: &str,
        error: &str,
    ) -> StoreResult<bool> {
        let result = sqlx::query(
            "UPDATE scan_runs SET finished_at = ?2, status = 'cancelled', error = ?3
             WHERE project_id = ?1 AND status = 'running'",
        )
        .bind(project_id)
        .bind(finished_at)
        .bind(error)
        .execute(&self.pool)
        .await?;
        Ok(result.rows_affected() > 0)
    }

    /// The BIRTH of a project added from the UI (SPEC-024 §1): the INSERT
    /// of the project (the row is born `running`, SPEC-023) and the
    /// opening of its first run are written in ONE store transaction — no
    /// observable "project `running` without a run" state from birth (the
    /// 2026-12-09 incident: job dead between the two writes, refresh stuck
    /// forever). The FK requires the project before the run: the transaction is the
    /// only way to make them indivisible. Returns `(project_id, run_id)`.
    ///
    /// `project.status` must be `Running` (set by the caller —
    /// `finish_create`): the run is born with the project's state.
    pub async fn create_project_with_opening_run(
        &self,
        project: &crate::NewProject,
        now: &str,
    ) -> StoreResult<(i64, i64)> {
        let mut tx = self.pool.begin().await?;
        let project_id = crate::projects::upsert_project_on(&mut *tx, project, now).await?;
        let run_id: i64 = sqlx::query_scalar(
            "INSERT INTO scan_runs (project_id, kind, started_at, status, prev_project_status)
             VALUES (?1, ?2, ?3, 'running', NULL)
             RETURNING id",
        )
        .bind(project_id)
        .bind(ScanKind::as_str(ScanKind::Cold))
        .bind(now)
        .fetch_one(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok((project_id, run_id))
    }

    /// Startup sweep (SPEC-023 §4, extended by SPEC-024: two phases,
    /// crash recovery):
    ///
    /// - **Phase 1**: any residual `running` run left in the database is
    ///   closed `cancelled` (`finished_at` = boot instant, error "server
    ///   restarted mid-scan") and the project status is RESTORED from
    ///   `prev_project_status` — `ok` stays `ok`, `error` stays `error`
    ///   (with its message), and a project with no known state (first
    ///   addition interrupted) goes to a dedicated error.
    /// - **Phase 2** (SPEC-024 — the 2026-12-09 incident: project left
    ///   `running` with no run, repaired by hand before the fix):
    ///   any project STILL `status = 'running'` with NO `running` run
    ///   (after phase 1, there are none left) is repaired from its
    ///   last finished run: `ok` ⇒ back to `ok` (`error` cleared — an `ok`
    ///   is never degraded); failure ⇒ `error`, the message in place is
    ///   kept; no finished run at all ⇒ `error` + dedicated message
    ///   ([`NO_RESULT_MESSAGE`]). A `cancelled` last run follows the
    ///   restoration semantics of phase 1 (from its
    ///   `prev_project_status`).
    ///
    /// **Idempotent**: a second pass over a repaired database closes
    /// nothing and rewrites no status (no more `running` on either
    /// side). `activeScans` starts from zero.
    pub async fn sweep_orphan_scan_runs(
        &self,
        finished_at: &str,
        orphan_error: &str,
    ) -> StoreResult<SweepOutcome> {
        // --- phase 1: the orphan runs ---
        let orphans = sqlx::query_as::<_, (i64, Option<String>)>(
            "SELECT project_id, prev_project_status FROM scan_runs WHERE status = 'running'",
        )
        .fetch_all(&self.pool)
        .await?;
        let mut runs_closed = 0_usize;
        for (project_id, prev) in orphans {
            sqlx::query(
                "UPDATE scan_runs SET finished_at = ?2, status = 'cancelled', error = ?3
                 WHERE project_id = ?1 AND status = 'running'",
            )
            .bind(project_id)
            .bind(finished_at)
            .bind(orphan_error)
            .execute(&self.pool)
            .await?;
            match prev.as_deref().and_then(ProjectStatus::parse) {
                // Known state: restored as is — an `ok` is NEVER
                // degraded. The error message follows the state (NULL for ok,
                // the old message is already in place for error).
                Some(ProjectStatus::Ok) => {
                    sqlx::query("UPDATE projects SET status = 'ok', error = NULL WHERE id = ?1")
                        .bind(project_id)
                        .execute(&self.pool)
                        .await?;
                }
                Some(ProjectStatus::Error) => {
                    sqlx::query("UPDATE projects SET status = 'error' WHERE id = ?1")
                        .bind(project_id)
                        .execute(&self.pool)
                        .await?;
                }
                // No known state (first addition interrupted):
                // dedicated error — never a ghost `running` at boot.
                _ => {
                    sqlx::query("UPDATE projects SET status = 'error', error = ?2 WHERE id = ?1")
                        .bind(project_id)
                        .bind(orphan_error)
                        .execute(&self.pool)
                        .await?;
                }
            }
            runs_closed += 1;
        }

        // --- phase 2 (SPEC-024): the `running` projects with no live run ---
        // There is no `running` run left here: any project still
        // `running` is the ghost of defect A (job dead between the switch
        // and the run opening — old database). The restoration reads the
        // LAST finished run (`ORDER BY id DESC`: the id is the
        // insertion order — same convention as `latest_scan_run`).
        let ghosts = sqlx::query_as::<_, (i64, Option<String>, Option<String>, Option<String>)>(
            "SELECT p.id,
                    (SELECT r.status FROM scan_runs r
                     WHERE r.project_id = p.id AND r.status != 'running'
                     ORDER BY r.id DESC LIMIT 1),
                    (SELECT r.error FROM scan_runs r
                     WHERE r.project_id = p.id AND r.status != 'running'
                     ORDER BY r.id DESC LIMIT 1),
                    (SELECT r.prev_project_status FROM scan_runs r
                     WHERE r.project_id = p.id AND r.status != 'running'
                     ORDER BY r.id DESC LIMIT 1)
             FROM projects p WHERE p.status = 'running'",
        )
        .fetch_all(&self.pool)
        .await?;
        let mut projects_repaired = 0_usize;
        for (project_id, last_status, last_error, last_prev) in ghosts {
            let last_error = last_error.as_deref();
            match last_status.as_deref().and_then(ScanStatus::parse) {
                // Last finished run `ok`: the state that should be its own —
                // an `ok` is NEVER degraded, the message goes away.
                Some(ScanStatus::Ok) => {
                    sqlx::query(
                        "UPDATE projects SET status = 'ok', error = NULL, updated_at = ?2
                         WHERE id = ?1",
                    )
                    .bind(project_id)
                    .bind(finished_at)
                    .execute(&self.pool)
                    .await?;
                }
                // Last finished run in failure: back to `error`, the
                // message in place is kept (the old message remains the data
                // — same semantics as phase 1); with no message anywhere,
                // the run's one is used (never a silent `error`).
                Some(ScanStatus::Error) => {
                    sqlx::query(
                        "UPDATE projects SET status = 'error', updated_at = ?2,
                                error = COALESCE(error, ?3)
                         WHERE id = ?1",
                    )
                    .bind(project_id)
                    .bind(finished_at)
                    .bind(last_error)
                    .execute(&self.pool)
                    .await?;
                }
                // Last run `cancelled`: restoration semantics of
                // phase 1 — the state captured at opening comes back;
                // no known state ⇒ dedicated error (the run's message,
                // otherwise the sweep's message).
                Some(ScanStatus::Cancelled) => {
                    match last_prev.as_deref().and_then(ProjectStatus::parse) {
                        Some(ProjectStatus::Ok) => {
                            sqlx::query(
                                "UPDATE projects SET status = 'ok', error = NULL, updated_at = ?2
                                 WHERE id = ?1",
                            )
                            .bind(project_id)
                            .bind(finished_at)
                            .execute(&self.pool)
                            .await?;
                        }
                        Some(ProjectStatus::Error) => {
                            sqlx::query(
                                "UPDATE projects SET status = 'error', updated_at = ?2,
                                        error = COALESCE(error, ?3)
                                 WHERE id = ?1",
                            )
                            .bind(project_id)
                            .bind(finished_at)
                            .bind(last_error)
                            .execute(&self.pool)
                            .await?;
                        }
                        // No known state — the run's message (the
                        // sweep covers one) tells of the interruption.
                        _ => {
                            sqlx::query(
                                "UPDATE projects SET status = 'error', updated_at = ?2,
                                        error = ?3
                                 WHERE id = ?1",
                            )
                            .bind(project_id)
                            .bind(finished_at)
                            .bind(last_error.unwrap_or(orphan_error))
                            .execute(&self.pool)
                            .await?;
                        }
                    }
                }
                // NO finished run at all (the incident case: zero
                // `scan_runs` row): error with a DEDICATED message — the
                // project tells the truth, it has nothing to show.
                //
                // (`Some(ScanStatus::Running)` is covered by phase 1,
                // which closes every `running` run before this pass — never
                // observed here.)
                None | Some(ScanStatus::Running) => {
                    sqlx::query(
                        "UPDATE projects SET status = 'error', updated_at = ?2, error = ?3
                         WHERE id = ?1",
                    )
                    .bind(project_id)
                    .bind(finished_at)
                    .bind(NO_RESULT_MESSAGE)
                    .execute(&self.pool)
                    .await?;
                }
            }
            projects_repaired += 1;
        }
        Ok(SweepOutcome {
            runs_closed,
            projects_repaired,
        })
    }
}
