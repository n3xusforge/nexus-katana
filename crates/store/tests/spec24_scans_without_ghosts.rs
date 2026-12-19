//! SPEC-024 — the `running` status can no longer be orphaned (§1): the
//! structural order "run first, flip afterwards", the project + run birth
//! in ONE transaction, and phase 2 of the startup sweep that repairs
//! `running` projects without a live run (the incident of 2026-12-09:
//! project left `running` with NO `scan_runs` row, repaired by hand
//! before the fix).
//!
//! Each named test states the default it catches. No real clock:
//! timestamps are injected (`common::NOW`).

mod common;

use common::{NOW, temp_store};
use nexus_store::models::{NewProject, ProjectStatus, ScanKind, ScanStatus};
use nexus_store::runs::{NO_RESULT_MESSAGE, SweepOutcome};

/// A test project (status of choice, no real source).
fn project(name: &str, status: ProjectStatus) -> NewProject {
    NewProject {
        legacy_id: None,
        name: name.to_string(),
        path: format!("/fixtures/{name}"),
        source_kind: nexus_store::models::SourceKind::Local,
        github_owner: None,
        github_repo: None,
        github_ref: None,
        tests_globs: vec![],
        blacklist: vec![],
        roadmap_globs: vec![],
        color: None,
        timezone: "Europe/Paris".to_string(),
        status,
        error: None,
        imported_until: None,
        keep_offline: false,
    }
}

/// Opening the run precedes the `running` flip (STRUCTURAL order, in
/// ONE store method). **Catches the default A window**: an implementation
/// that flips the project BEFORE opening the run leaves, when the opening
/// of the run fails, a `running` project with NO run — the ghost of the
/// incident (refresh blocked forever, boot sweep powerless). Here the
/// run opening is forced to fail (CHECK `prev_project_status`:
/// `Some("bogus")` violates the `NULL | ok | error` constraint) with the
/// project ALIVE: the method must exit BEFORE any flip — the project
/// stays at its known state, no run exists.
#[tokio::test]
async fn scan_run_is_created_before_the_project_turns_running() {
    let db = temp_store().await;
    let id = db
        .store
        .upsert_project(&project("lively", ProjectStatus::Ok), NOW)
        .await
        .expect("insert project");

    // INJECTION: the run opening fails (CHECK `prev_project_status`)
    // while the project exists and is `ok`.
    let failed = db
        .store
        .open_scan_run_then_set_running(
            id,
            ScanKind::Cold,
            NOW,
            Some("bogus"), // CHECK violation → the run INSERT fails
        )
        .await;
    assert!(
        failed.is_err(),
        "the opening forced to fail must exit with Err"
    );

    // The project STAYED at its known state: never `running` without a
    // run.
    let project = db
        .store
        .get_project(id)
        .await
        .expect("read")
        .expect("project exists");
    assert_eq!(project.status, "ok", "NO flip when the run could not open");
    assert!(project.error.is_none());

    // No run: never a scan without an audit trail.
    let runs = db.store.scan_runs_for_project(id).await.expect("runs");
    assert!(
        runs.is_empty(),
        "no run must exist after the opening failure"
    );
    assert_eq!(db.store.count_running_scan_runs().await.unwrap(), 0);

    // Nominal path: run opened THEN project flipped — both visible.
    let opened = db
        .store
        .open_scan_run_then_set_running(id, ScanKind::Cold, NOW, Some("ok"))
        .await
        .expect("nominal opening");
    assert!(opened.running_written, "the flip follows the run opening");
    let project = db.store.get_project(id).await.unwrap().expect("project");
    assert_eq!(
        project.status, "running",
        "the project flips AFTER the opening"
    );
    let runs = db.store.scan_runs_for_project(id).await.unwrap();
    assert_eq!(runs.len(), 1, "a single run, the one opened first");
    assert!(matches!(runs[0].status(), Ok(ScanStatus::Running)));
    assert_eq!(runs[0].id, opened.run_id);
    assert_eq!(runs[0].prev_project_status.as_deref(), Some("ok"));
}

/// The birth of a project added from the UI: the INSERT of the project
/// (born `running`) and the opening of its first run are written in ONE
/// store transaction. **Catches the birth window** (project `running`
/// without a run if the two writes are separate): any failure INSIDE
/// the operation leaves NOTHING — neither project, nor run.
#[tokio::test]
async fn create_project_and_its_opening_run_are_written_in_one_transaction() {
    let db = temp_store().await;

    // Nominal birth: project `running` AND run `running` at the same
    // time.
    let (id, run_id) = db
        .store
        .create_project_with_opening_run(&project("newborn", ProjectStatus::Running), NOW)
        .await
        .expect("birth");
    let row = db.store.get_project(id).await.unwrap().expect("project");
    assert_eq!(row.status, "running", "the row is born running (SPEC-023)");
    let runs = db.store.scan_runs_for_project(id).await.expect("runs");
    assert_eq!(runs.len(), 1, "the first run is born WITH the project");
    assert_eq!(runs[0].id, run_id);
    assert!(matches!(runs[0].status(), Ok(ScanStatus::Running)));
    assert!(runs[0].finished_at.is_none(), "the run is open");
    assert_eq!(runs[0].started_at, NOW, "same timestamp as the birth");
    assert!(
        runs[0].prev_project_status.is_none(),
        "first indexing: no known state"
    );
    assert_eq!(db.store.count_running_scan_runs().await.unwrap(), 1);

    // Atomicity: a failure WITHIN the operation leaves neither project
    // nor run.
    // INJECTION: invalid `timezone` — the upsert validation fails
    // inside the transaction.
    let bad = project("cursed", ProjectStatus::Running);
    let bad = NewProject {
        timezone: "Mars/Olympus".to_string(),
        ..bad
    };
    assert!(
        db.store
            .create_project_with_opening_run(&bad, NOW)
            .await
            .is_err(),
        "invalid timezone must reject the birth"
    );
    // Neither an extra project, nor an orphan run: the transaction left
    // nothing behind it.
    let projects = db.store.list_projects().await.unwrap();
    assert_eq!(projects.len(), 1, "only `newborn` exists");
    assert_eq!(projects[0].name, "newborn");
    assert_eq!(db.store.count_running_scan_runs().await.unwrap(), 1);
}

/// The startup sweep repairs default A as it exists in the base:
/// a `running` project with NO run (the incident of 2026-12-09 (project left `running` without a run, repaired by hand), repaired
/// by hand before the fix). Two variants in the same base:
/// - with NO finished run at all ⇒ `error` + dedicated message;
/// - with a last finished run `ok` ⇒ back to `ok`, message emptied.
#[tokio::test]
async fn boot_sweep_repairs_a_project_running_without_a_live_run() {
    let db = temp_store().await;
    // The pure ghost: `running`, ZERO `scan_runs` rows.
    let ghost_id = db
        .store
        .upsert_project(&project("phantom-project", ProjectStatus::Running), NOW)
        .await
        .unwrap();
    // The ghost with a past: last finished run `ok`, project left
    // `running`
    // (job dead between the flip and the opening of a following refresh).
    let ok_ghost_id = db
        .store
        .upsert_project(&project("ok-ghost", ProjectStatus::Running), NOW)
        .await
        .unwrap();
    let finished = db
        .store
        .start_scan_run(ok_ghost_id, ScanKind::Cold, NOW, Some("ok"))
        .await
        .unwrap();
    db.store
        .finish_scan_run(
            finished,
            nexus_store::runs::FinishScanRun {
                finished_at: NOW,
                status: ScanStatus::Ok,
                error: None,
                warnings: &[],
                duration_ms: Some(12),
                head_sha: None,
                kind: None,
            },
        )
        .await
        .unwrap();

    let outcome = db
        .store
        .sweep_orphan_scan_runs(NOW, "server restarted mid-scan")
        .await
        .expect("sweep");
    assert_eq!(outcome.projects_repaired, 2, "both ghosts repaired");
    assert_eq!(outcome.runs_closed, 0, "no orphan run in this base");

    let ghost = db
        .store
        .get_project(ghost_id)
        .await
        .unwrap()
        .expect("ghost");
    assert_eq!(
        ghost.status, "error",
        "the ghost without a run goes to error"
    );
    assert_eq!(
        ghost.error.as_deref(),
        Some(NO_RESULT_MESSAGE),
        "dedicated message: the project has nothing to show"
    );
    let ok_ghost = db
        .store
        .get_project(ok_ghost_id)
        .await
        .unwrap()
        .expect("ok ghost");
    assert_eq!(ok_ghost.status, "ok", "an `ok` is never degraded");
    assert_eq!(ok_ghost.error, None, "the state that must be its own");
    assert_eq!(db.store.count_running_scan_runs().await.unwrap(), 0);
}

/// A restoration that would overwrite an `ok` with `error`/`cancelled` is
/// a default: the sweep restores the state that must be its own. The
/// trickiest case: the last finished run is `cancelled` BUT it had
/// captured `prev_project_status = ok` — phase 1 like phase 2 give the
/// project its `ok` back, never the reverse.
#[tokio::test]
async fn boot_sweep_never_degrades_a_previous_ok() {
    let db = temp_store().await;
    // `running` ghost without a live run, last finished run `cancelled`
    // with a captured state `ok`.
    let id = db
        .store
        .upsert_project(&project("was-ok", ProjectStatus::Running), NOW)
        .await
        .unwrap();
    // An old failure in the distant past must not resurface: the
    // project had indeed been repaired to `ok` since (the message in
    // place is the `ok` one — NULL).
    let old = db
        .store
        .start_scan_run(id, ScanKind::Cold, NOW, Some("error"))
        .await
        .unwrap();
    db.store
        .finish_scan_run(
            old,
            nexus_store::runs::FinishScanRun {
                finished_at: NOW,
                status: ScanStatus::Error,
                error: Some("outdated old failure"),
                warnings: &[],
                duration_ms: Some(3),
                head_sha: None,
                kind: None,
            },
        )
        .await
        .unwrap();
    let last = db
        .store
        .start_scan_run(id, ScanKind::Cold, NOW, Some("ok"))
        .await
        .unwrap();
    db.store
        .finish_scan_run(
            last,
            nexus_store::runs::FinishScanRun {
                finished_at: NOW,
                status: ScanStatus::Cancelled,
                error: Some("scan cancelled (server stopped)"),
                warnings: &[],
                duration_ms: None,
                head_sha: None,
                kind: None,
            },
        )
        .await
        .unwrap();

    let outcome = db
        .store
        .sweep_orphan_scan_runs(NOW, "server restarted mid-scan")
        .await
        .unwrap();
    assert_eq!(outcome.projects_repaired, 1);
    let project = db.store.get_project(id).await.unwrap().expect("project");
    assert_eq!(
        project.status, "ok",
        "the last finished run carries prev=ok: the project gets its `ok` back, NEVER error/cancelled"
    );
    assert_eq!(project.error, None, "a restored `ok` has no message");
}

/// The restoration of a failure keeps the MESSAGE from before: a ghost
/// `running` project whose last finished run failed goes back to `error`
/// with the message in place (never a blind restoration to a generic
/// error, never a mute `error`).
#[tokio::test]
async fn boot_sweep_restores_a_previous_error_with_its_message() {
    let db = temp_store().await;
    let mut p = project("was-error", ProjectStatus::Running);
    // The message in place (the failure from before the lost flip) —
    // `running` never clears `projects.error` (SPEC-023).
    p.error = Some("reading history took longer than the 300 s scan limit".to_string());
    let id = db.store.upsert_project(&p, NOW).await.unwrap();
    let finished = db
        .store
        .start_scan_run(id, ScanKind::Cold, NOW, Some("error"))
        .await
        .unwrap();
    db.store
        .finish_scan_run(
            finished,
            nexus_store::runs::FinishScanRun {
                finished_at: NOW,
                status: ScanStatus::Error,
                error: Some("the finished run's error"),
                warnings: &[],
                duration_ms: Some(300),
                head_sha: None,
                kind: None,
            },
        )
        .await
        .unwrap();

    let outcome = db
        .store
        .sweep_orphan_scan_runs(NOW, "server restarted mid-scan")
        .await
        .unwrap();
    assert_eq!(outcome.projects_repaired, 1);
    let project = db.store.get_project(id).await.unwrap().expect("project");
    assert_eq!(project.status, "error");
    assert_eq!(
        project.error.as_deref(),
        Some("reading history took longer than the 300 s scan limit"),
        "the message IN PLACE is kept (not the run's one, not a generic)"
    );
}

/// The sweep is idempotent: a second pass over a repaired base closes
/// nothing and rewrites no status (no `running` row on either side,
/// messages intact).
#[tokio::test]
async fn sweep_is_idempotent() {
    let db = temp_store().await;
    // A full-incident base: an orphan run (phase 1) + a ghost without
    // any run (phase 2) + a ghost with a last run ok.
    let with_orphan = db
        .store
        .upsert_project(&project("orphan-run", ProjectStatus::Ok), NOW)
        .await
        .unwrap();
    db.store
        .start_scan_run(with_orphan, ScanKind::Cold, NOW, Some("ok"))
        .await
        .unwrap();
    let _ghost_id = db
        .store
        .upsert_project(&project("ghost", ProjectStatus::Running), NOW)
        .await
        .unwrap();
    let ok_ghost = db
        .store
        .upsert_project(&project("ok-ghost", ProjectStatus::Running), NOW)
        .await
        .unwrap();
    let finished = db
        .store
        .start_scan_run(ok_ghost, ScanKind::Cold, NOW, Some("ok"))
        .await
        .unwrap();
    db.store
        .finish_scan_run(
            finished,
            nexus_store::runs::FinishScanRun {
                finished_at: NOW,
                status: ScanStatus::Ok,
                error: None,
                warnings: &[],
                duration_ms: Some(1),
                head_sha: None,
                kind: None,
            },
        )
        .await
        .unwrap();

    let first = db
        .store
        .sweep_orphan_scan_runs(NOW, "server restarted mid-scan")
        .await
        .unwrap();
    assert_eq!(
        first,
        SweepOutcome {
            runs_closed: 1,
            projects_repaired: 2,
        },
        "first pass: phase 1 + phase 2"
    );
    let after_first = db.store.list_projects().await.unwrap();

    // Second pass: NOTHING moves.
    let second = db
        .store
        .sweep_orphan_scan_runs(NOW, "server restarted mid-scan")
        .await
        .unwrap();
    assert_eq!(
        second,
        SweepOutcome {
            runs_closed: 0,
            projects_repaired: 0,
        },
        "a second pass closes nothing and repairs nothing"
    );
    let after_second = db.store.list_projects().await.unwrap();
    let same = after_first
        .iter()
        .zip(after_second.iter())
        .all(|(a, b)| a.id == b.id && a.status == b.status && a.error == b.error);
    assert!(
        same,
        "no status nor message rewritten on the second pass: {after_second:?}"
    );
    assert_eq!(db.store.count_running_scan_runs().await.unwrap(), 0);
}
