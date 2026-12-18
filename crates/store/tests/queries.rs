//! SPEC-004 — query layer: upserts, aggregates (stock/flow), pagination,
//! cascade, file_index, scan_runs, settings, `nexus-core` DTO conversions.

mod common;

use common::temp_store;
use nexus_store::models::{
    CommitRow, FileIndexRow, NewProject, ProjectStatus, ScanKind, ScanStatus, SnapshotRow,
    SourceKind,
};

const TZ: &str = "Europe/Paris";

fn project(name: &str, legacy_id: Option<&str>) -> NewProject {
    NewProject {
        legacy_id: legacy_id.map(str::to_string),
        name: name.to_string(),
        path: format!("/fixtures/{name}"),
        source_kind: SourceKind::Local,
        github_owner: None,
        github_repo: None,
        github_ref: None,
        tests_globs: vec!["tests/**".to_string()],
        blacklist: Vec::new(),
        roadmap_globs: Vec::new(),
        color: Some("#50fa7b".to_string()),
        timezone: TZ.to_string(),
        status: ProjectStatus::Ok,
        error: None,
        imported_until: None,
        keep_offline: false,
    }
}

fn snapshot(project_id: i64, date: &str, total: i64, added: i64) -> SnapshotRow {
    SnapshotRow {
        project_id,
        date: date.to_string(),
        tz: TZ.to_string(),
        total_lines: total,
        code: total - 10,
        tests: 10,
        added,
        deleted: 1,
        test_added: 2,
        test_deleted: 0,
        test_commits: 1,
        commits: 2,
        head_hash: Some(format!("head-{date}")),
        created_at: format!("{date}T18:00:00+01:00"),
    }
}

/// A test commit: `snapshot_day` = calendar day of the `date` string
/// (the dates of this module carry their day in their first 10
/// characters); the inter-day duplicate cases set the field by hand.
fn commit(project_id: i64, hash: &str, date: &str, author: &str) -> CommitRow {
    CommitRow {
        project_id,
        hash: hash.to_string(),
        snapshot_day: date.chars().take(10).collect(),
        date: date.to_string(),
        message: format!("msg {hash}"),
        author: Some(author.to_string()),
        additions: 10,
        deletions: 2,
        files_changed: 3,
    }
}

/// Insertion without `legacy_id` then update via `legacy_id`: same `id`,
/// replaced config, `created_at` kept, `imported_until` merged at the max.
#[tokio::test]
async fn project_upsert_semantics() {
    let db = temp_store().await;
    let now = common::NOW;

    let plain = project("plain", None);
    let id = db.store.upsert_project(&plain, now).await.unwrap();
    let row = db.store.get_project(id).await.unwrap().unwrap();
    assert_eq!(row.source_kind().unwrap(), SourceKind::Local);
    assert_eq!(row.status().unwrap(), ProjectStatus::Ok);
    assert_eq!(row.tests_globs.0, vec!["tests/**"]);
    assert_eq!(row.created_at, now);
    assert_eq!(row.updated_at, now);

    // Re-import of an older version: imported_until does not regress.
    let mut v1 = project("alpha", Some("project_1"));
    v1.imported_until = Some("2026-01-04".to_string());
    let id1 = db.store.upsert_project(&v1, now).await.unwrap();
    let mut v2 = project("alpha-renamed", Some("project_1"));
    v2.imported_until = Some("2026-01-02".to_string());
    v2.color = Some("#ff79c6".to_string());
    let id2 = db
        .store
        .upsert_project(&v2, "2026-01-06T00:00:00+01:00")
        .await
        .unwrap();
    assert_eq!(id1, id2, "legacy_id conflict must reuse the same row");
    let merged = db.store.get_project(id2).await.unwrap().unwrap();
    assert_eq!(merged.name, "alpha-renamed");
    assert_eq!(merged.color.as_deref(), Some("#ff79c6"));
    assert_eq!(merged.imported_until.as_deref(), Some("2026-01-04"));
    assert_eq!(merged.created_at, now, "created_at preserved on update");
    assert_eq!(merged.updated_at, "2026-01-06T00:00:00+01:00");

    // Invalid timezone → explicit error, write refused.
    let mut bad = project("badtz", None);
    bad.timezone = "Mars/Olympus".to_string();
    let err = db.store.upsert_project(&bad, now).await.unwrap_err();
    assert!(
        matches!(err, nexus_store::StoreError::InvalidTimezone(_)),
        "{err}"
    );
}

/// `UNIQUE(project_id, date)`: DO NOTHING does not overwrite, the upsert
/// replaces.
#[tokio::test]
async fn unique_project_date_upsert_semantics() {
    let db = temp_store().await;
    let id = db
        .store
        .upsert_project(&project("alpha", None), common::NOW)
        .await
        .unwrap();

    let first = snapshot(id, "2026-01-02", 1_000, 12);
    assert!(db.store.insert_snapshot_if_absent(&first).await.unwrap());

    let conflicting = snapshot(id, "2026-01-02", 2_000, 99);
    assert!(
        !db.store
            .insert_snapshot_if_absent(&conflicting)
            .await
            .unwrap()
    );
    let kept = db
        .store
        .snapshot_on(id, "2026-01-02")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(kept.total_lines, 1_000, "DO NOTHING must not overwrite");

    db.store.upsert_snapshot(&conflicting).await.unwrap();
    let replaced = db
        .store
        .snapshot_on(id, "2026-01-02")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(replaced.total_lines, 2_000, "upsert replaces the day");

    // The constraint exists at the SQL level: a raw duplicate INSERT
    // fails.
    let raw = sqlx::query(
        "INSERT INTO snapshots (project_id, date, tz, total_lines, code, tests, added, \
         deleted, test_added, test_deleted, test_commits, commits, head_hash, created_at) \
         VALUES (?1, '2026-01-02', 'Europe/Paris', 0, 0, 0, 0, 0, 0, 0, 0, 0, NULL, 'x')",
    )
    .bind(id)
    .execute(db.store.pool())
    .await;
    assert!(
        raw.is_err(),
        "UNIQUE(project_id, date) must reject duplicates"
    );
}

/// Aggregate semantics: flow = sum over the window, stock = last
/// snapshot, empty window = zeros (never NULL).
#[tokio::test]
async fn window_flow_and_stock_semantics() {
    let db = temp_store().await;
    let id = db
        .store
        .upsert_project(&project("alpha", None), common::NOW)
        .await
        .unwrap();
    for (day, total, added) in [
        ("2026-01-01", 1_000_i64, 10_i64),
        ("2026-01-02", 1_100, 20),
        ("2026-01-03", 1_200, 40),
    ] {
        db.store
            .upsert_snapshot(&snapshot(id, day, total, added))
            .await
            .unwrap();
    }

    let flow = db
        .store
        .window_flow(id, "2026-01-01", "2026-01-02")
        .await
        .unwrap();
    assert_eq!(flow.added, 30, "flow = sum over the window");
    assert_eq!(flow.deleted, 2);
    assert_eq!(flow.test_added, 4);
    assert_eq!(flow.commits, 4, "sum of per-day commitCount");
    assert_eq!(flow.days, 2);

    let stock = db.store.latest_snapshot(id).await.unwrap().unwrap();
    assert_eq!(stock.date, "2026-01-03", "stock = LAST snapshot, not a sum");
    assert_eq!(stock.total_lines, 1_200);

    let history = db.store.snapshots_history(id).await.unwrap();
    let dates: Vec<&str> = history.iter().map(|s| s.date.as_str()).collect();
    assert_eq!(dates, ["2026-01-01", "2026-01-02", "2026-01-03"]);

    let empty = db
        .store
        .window_flow(id, "2026-02-01", "2026-02-28")
        .await
        .unwrap();
    assert_eq!(
        (empty.added, empty.deleted, empty.commits, empty.days),
        (0, 0, 0, 0),
        "empty window = zeros"
    );
    assert!(db.store.latest_snapshot(42).await.unwrap().is_none());
}

/// Deleting a project: snapshots, commits, file_index and scan_runs
/// go in cascade.
#[tokio::test]
async fn delete_project_cascades_everywhere() {
    let db = temp_store().await;
    let id = db
        .store
        .upsert_project(&project("alpha", None), common::NOW)
        .await
        .unwrap();
    db.store
        .upsert_snapshot(&snapshot(id, "2026-01-02", 100, 1))
        .await
        .unwrap();
    db.store
        .insert_commits_if_absent(&[commit(id, "h1", "2026-01-02T10:00:00+01:00", "Ada")])
        .await
        .unwrap();
    db.store
        .upsert_file_index(&[FileIndexRow {
            project_id: id,
            path: "src/main.rs".to_string(),
            size: 10,
            mtime: 1,
            lines: 5,
            is_test: false,
        }])
        .await
        .unwrap();
    let run = db
        .store
        .start_scan_run(id, ScanKind::Cold, common::NOW, None)
        .await
        .unwrap();

    assert_eq!(db.store.delete_project(id).await.unwrap(), 1);

    for (table, label) in [
        ("snapshots", "snapshots"),
        ("commits", "commits"),
        ("file_index", "file_index"),
        ("scan_runs", "scan_runs"),
    ] {
        // Table names from a closed list (no user input):
        // `AssertSqlSafe` is the documented escape hatch of the 0.9 API
        // for a non-literal query — audited, safe here.
        let count: i64 =
            sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT COUNT(*) FROM {table}")))
                .fetch_one(db.store.pool())
                .await
                .unwrap();
        assert_eq!(count, 0, "{label} must cascade on project delete");
    }
    let _ = run;
}

/// Commits: filters (author, search with escaped wildcards), pagination,
/// counter, distinct authors.
#[tokio::test]
async fn commits_filters_pagination_and_authors() {
    let db = temp_store().await;
    let id = db
        .store
        .upsert_project(&project("alpha", None), common::NOW)
        .await
        .unwrap();
    let rows: Vec<CommitRow> = (0..10)
        .map(|i| {
            commit(
                id,
                &format!("h{i:02}"),
                &format!("2026-01-02T10:{i:02}:00+01:00"),
                if i % 2 == 0 { "Ada" } else { "Grace" },
            )
        })
        .collect();
    let inserted = db.store.insert_commits_if_absent(&rows).await.unwrap();
    assert_eq!(inserted, 10);
    // Idempotence of the insert by (project_id, hash, snapshot_day).
    assert_eq!(db.store.insert_commits_if_absent(&rows).await.unwrap(), 0);

    let all = nexus_store::commits::CommitFilter {
        project_id: id,
        author: None,
        search: None,
        limit: 100,
        offset: 0,
    };
    assert_eq!(db.store.count_commits(&all).await.unwrap(), 10);
    let page = db.store.list_commits(&all).await.unwrap();
    assert_eq!(page.len(), 10);
    assert!(page[0].date > page[9].date, "sorted newest first");

    let ada = nexus_store::commits::CommitFilter {
        project_id: id,
        author: Some("Ada"),
        search: None,
        limit: 100,
        offset: 0,
    };
    assert_eq!(db.store.count_commits(&ada).await.unwrap(), 5);

    // Escaped wildcards: the `%` of the term is LITERAL (`ESCAPE '\'`),
    // so no message matches (none contains a real "%") —
    // that is the intended behavior: user input cannot widen the
    // search.
    let literal_percent = nexus_store::commits::CommitFilter {
        project_id: id,
        author: None,
        search: Some("msg h0%"),
        limit: 100,
        offset: 0,
    };
    let found = db.store.list_commits(&literal_percent).await.unwrap();
    assert!(found.is_empty(), "a literal % must not act as a wildcard");

    // Positive control: substring without wildcard → exactly one commit.
    let search = nexus_store::commits::CommitFilter {
        project_id: id,
        author: None,
        search: Some("msg h07"),
        limit: 100,
        offset: 0,
    };
    let found = db.store.list_commits(&search).await.unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].hash, "h07");

    // Stable pagination: page 1 (2 items), page 2 (offset 2).
    let paged = nexus_store::commits::CommitFilter {
        project_id: id,
        author: None,
        search: None,
        limit: 2,
        offset: 2,
    };
    let page2 = db.store.list_commits(&paged).await.unwrap();
    assert_eq!(page2.len(), 2);
    assert_eq!(page2[0].hash, page[2].hash);

    let authors = db.store.distinct_authors(Some(id)).await.unwrap();
    assert_eq!(authors, ["Ada", "Grace"]);
    assert_eq!(
        db.store.distinct_authors(None).await.unwrap(),
        ["Ada", "Grace"]
    );
}

/// Transactional replacement of a day: the commits of other days
/// survive — including the duplicate of a same hash carried by another
/// day (`snapshot_day`); the replaced day takes exactly the new set —
/// with origin offsets mixed (+01:00/+02:00).
#[tokio::test]
async fn replace_commits_for_day_with_mixed_offsets() {
    let db = temp_store().await;
    let id = db
        .store
        .upsert_project(&project("alpha", None), common::NOW)
        .await
        .unwrap();
    // 23:30 +02:00 = 2026-01-02 in Paris (day 2); 10:15 +01:00 = day 2
    // too.
    let day_two = [
        commit(id, "a", "2026-01-02T23:30:00+02:00", "Ada"),
        commit(id, "b", "2026-01-02T10:15:00+01:00", "Grace"),
    ];
    let other_day = commit(id, "c", "2026-01-09T10:00:00+01:00", "Ada");
    db.store
        .insert_commits_if_absent(&[day_two[0].clone(), day_two[1].clone(), other_day.clone()])
        .await
        .unwrap();
    // The hash `b` exists ALSO under another snapshot day (legacy
    // duplicate): replacing day 2 must not touch it.
    let mut duplicate = commit(id, "b", "2026-01-02T10:15:00+01:00", "Grace");
    duplicate.snapshot_day = "2026-01-08".to_string();
    db.store
        .insert_commits_if_absent(&[duplicate])
        .await
        .unwrap();

    let replacement = [
        commit(id, "d", "2026-01-02T12:00:00+01:00", "Grace"),
        commit(id, "b", "2026-01-02T13:00:00+01:00", "Grace"),
    ];
    db.store
        .replace_commits_for_day(id, "2026-01-02", &replacement)
        .await
        .unwrap();

    let day = db.store.commits_for_day(id, "2026-01-02").await.unwrap();
    let mut hashes: Vec<&str> = day.iter().map(|c| c.hash.as_str()).collect();
    hashes.sort_unstable();
    assert_eq!(hashes, ["b", "d"], "day 2 replaced by the new set");

    let still_there = db.store.commits_for_day(id, "2026-01-09").await.unwrap();
    assert_eq!(still_there.len(), 1, "other days untouched");
    assert_eq!(still_there[0].hash, "c");

    // The duplicate of hash `b` carried by day 08 survives the
    // replacement of day 02: only ITS day was rewritten.
    let duplicate_rows = db.store.commits_for_day(id, "2026-01-08").await.unwrap();
    assert_eq!(duplicate_rows.len(), 1, "duplicate line untouched");
    assert_eq!(duplicate_rows[0].hash, "b");
    assert_eq!(duplicate_rows[0].snapshot_day, "2026-01-08");

    // Wrong project → explicit error.
    let err = db
        .store
        .replace_commits_for_day(
            id + 1,
            "2026-01-02",
            &[commit(id, "e", "2026-01-02T12:00:00+01:00", "Ada")],
        )
        .await
        .unwrap_err();
    assert!(
        matches!(err, nexus_store::StoreError::ProjectMismatch { .. }),
        "{err}"
    );
}

/// file_index: incremental writing (insert then update), purge of
/// vanished files, sorted read.
#[tokio::test]
async fn file_index_incremental_updates() {
    let db = temp_store().await;
    let id = db
        .store
        .upsert_project(&project("alpha", None), common::NOW)
        .await
        .unwrap();

    let entries = [
        FileIndexRow {
            project_id: id,
            path: "src/a.rs".to_string(),
            size: 100,
            mtime: 1,
            lines: 10,
            is_test: false,
        },
        FileIndexRow {
            project_id: id,
            path: "tests/a.rs".to_string(),
            size: 50,
            mtime: 2,
            lines: 5,
            is_test: true,
        },
    ];
    db.store.upsert_file_index(&entries).await.unwrap();

    // Increment: src/a.rs changed (size/mtime/lines), a new file.
    let mut updated = entries[0].clone();
    updated.size = 200;
    updated.mtime = 3;
    updated.lines = 20;
    db.store
        .upsert_file_index(&[
            updated,
            FileIndexRow {
                project_id: id,
                path: "src/b.rs".to_string(),
                size: 10,
                mtime: 4,
                lines: 2,
                is_test: false,
            },
        ])
        .await
        .unwrap();

    let index = db.store.load_file_index(id).await.unwrap();
    let paths: Vec<&str> = index.iter().map(|r| r.path.as_str()).collect();
    assert_eq!(
        paths,
        ["src/a.rs", "src/b.rs", "tests/a.rs"],
        "sorted by path"
    );
    let a = &index[0];
    assert_eq!((a.size, a.mtime, a.lines), (200, 3, 20));
    assert!(!a.is_test);
    assert!(index[2].is_test);

    // Incremental purge of the deleted file.
    db.store
        .remove_file_index(id, &["src/b.rs".to_string()])
        .await
        .unwrap();
    let index = db.store.load_file_index(id).await.unwrap();
    assert_eq!(index.len(), 2);
}

/// scan_runs: start (running) → end (ok/error) with JSON warnings.
#[tokio::test]
async fn scan_runs_lifecycle() {
    let db = temp_store().await;
    let id = db
        .store
        .upsert_project(&project("alpha", None), common::NOW)
        .await
        .unwrap();

    let run = db
        .store
        .start_scan_run(id, ScanKind::IncrementalLog, common::NOW, None)
        .await
        .unwrap();
    let rows = db.store.scan_runs_for_project(id).await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].kind().unwrap(), ScanKind::IncrementalLog);
    assert_eq!(rows[0].status().unwrap(), ScanStatus::Running);
    assert!(rows[0].finished_at.is_none());
    assert!(rows[0].warnings().is_empty(), "NULL warnings read as empty");

    db.store
        .finish_scan_run(
            run,
            nexus_store::runs::FinishScanRun {
                finished_at: "2026-01-05T12:01:00+01:00",
                status: ScanStatus::Ok,
                error: None,
                warnings: &["src/gone.rs vanished during scan".to_string()],
                duration_ms: Some(60_000),
                head_sha: Some("3e5c8b8c9d0e1f2a3b4c5d6e7f8a9b0c1d2e3f4a"),
                kind: None,
            },
        )
        .await
        .unwrap();
    let rows = db.store.scan_runs_for_project(id).await.unwrap();
    assert_eq!(rows[0].status().unwrap(), ScanStatus::Ok);
    assert_eq!(
        rows[0].finished_at.as_deref(),
        Some("2026-01-05T12:01:00+01:00")
    );
    assert_eq!(rows[0].duration_ms, Some(60_000));
    assert_eq!(rows[0].warnings(), vec!["src/gone.rs vanished during scan"]);
    assert_eq!(
        rows[0].head_sha.as_deref(),
        Some("3e5c8b8c9d0e1f2a3b4c5d6e7f8a9b0c1d2e3f4a"),
        "SPEC-008: the scanned sha is logged"
    );

    // Ending in error: message kept, sha absent (failure before
    // resolution).
    let run2 = db
        .store
        .start_scan_run(id, ScanKind::Cold, common::NOW, None)
        .await
        .unwrap();
    db.store
        .finish_scan_run(
            run2,
            nexus_store::runs::FinishScanRun {
                finished_at: common::NOW,
                status: ScanStatus::Error,
                error: Some("git missing"),
                warnings: &[],
                duration_ms: None,
                head_sha: None,
                kind: None,
            },
        )
        .await
        .unwrap();
    let rows = db.store.scan_runs_for_project(id).await.unwrap();
    assert_eq!(rows[0].status().unwrap(), ScanStatus::Error);
    assert_eq!(rows[0].error.as_deref(), Some("git missing"));
    assert!(rows[0].head_sha.is_none());
}

/// settings: key/value upsert.
#[tokio::test]
async fn settings_roundtrip() {
    let db = temp_store().await;
    assert_eq!(db.store.get_setting("mirror_quota_mb").await.unwrap(), None);
    db.store
        .set_setting("mirror_quota_mb", "2048")
        .await
        .unwrap();
    assert_eq!(
        db.store
            .get_setting("mirror_quota_mb")
            .await
            .unwrap()
            .as_deref(),
        Some("2048")
    );
    db.store
        .set_setting("mirror_quota_mb", "4096")
        .await
        .unwrap();
    assert_eq!(
        db.store
            .get_setting("mirror_quota_mb")
            .await
            .unwrap()
            .as_deref(),
        Some("4096")
    );
    assert_eq!(db.store.get_setting("missing").await.unwrap(), None);
}

/// The rows convert to `nexus-core` DTOs (legacy camelCase) —
/// reuse of the DTOs, no duplication.
#[tokio::test]
async fn rows_convert_to_core_dtos() {
    let db = temp_store().await;
    let id = db
        .store
        .upsert_project(&project("alpha", None), common::NOW)
        .await
        .unwrap();
    db.store
        .upsert_snapshot(&snapshot(id, "2026-01-02", 1_000, 12))
        .await
        .unwrap();
    db.store
        .insert_commits_if_absent(&[commit(id, "h1", "2026-01-02T10:00:00+01:00", "Ada")])
        .await
        .unwrap();

    let snap = db.store.latest_snapshot(id).await.unwrap().unwrap();
    let dto = snap.try_into_core().unwrap();
    assert_eq!(dto.date, "2026-01-02");
    assert_eq!(dto.total_lines, 1_000);
    assert_eq!(dto.commit_count, 2);
    assert_eq!(dto.head_hash, "head-2026-01-02");
    let json = serde_json::to_string(&dto).unwrap();
    assert!(json.contains(r#""totalLines":1000"#), "{json}");
    assert!(json.contains(r#""commitCount":2"#), "{json}");

    let mut without_head = snap.clone();
    without_head.head_hash = None;
    let dto = without_head.try_into_core().unwrap();
    assert_eq!(
        dto.head_hash, "",
        "NULL head_hash renders as the empty string"
    );

    let row = db
        .store
        .commits_for_day(id, "2026-01-02")
        .await
        .unwrap()
        .remove(0);
    let dto = row.try_into_core().unwrap();
    let json = serde_json::to_string(&dto).unwrap();
    assert!(json.contains(r#""filesChanged":3"#), "{json}");
    assert!(json.contains(r#""author":"Ada""#), "{json}");
}

/// SPEC-013: the latest run across ALL projects (doctor read).
/// The order is the insertion id (started_at is an RFC 3339 string not
/// comparable across offsets).
#[tokio::test]
async fn latest_scan_run_reads_the_most_recent_insertion() {
    let db = common::temp_store().await;
    let id = db
        .store
        .upsert_project(
            &nexus_store::NewProject {
                legacy_id: None,
                name: "last".to_string(),
                path: "/nowhere/last".to_string(),
                source_kind: nexus_store::SourceKind::Local,
                github_owner: None,
                github_repo: None,
                github_ref: None,
                tests_globs: Vec::new(),
                blacklist: Vec::new(),
                roadmap_globs: Vec::new(),
                color: None,
                timezone: nexus_store::DEFAULT_TIMEZONE.to_string(),
                status: nexus_store::ProjectStatus::Ok,
                error: None,
                imported_until: None,
                keep_offline: false,
            },
            common::NOW,
        )
        .await
        .unwrap();

    assert!(
        db.store.latest_scan_run().await.unwrap().is_none(),
        "no run at opening"
    );

    let first = db
        .store
        .start_scan_run(id, nexus_store::ScanKind::Cold, common::NOW, None)
        .await
        .unwrap();
    db.store
        .finish_scan_run(
            first,
            nexus_store::runs::FinishScanRun {
                finished_at: common::NOW,
                status: nexus_store::ScanStatus::Ok,
                error: None,
                warnings: &[],
                duration_ms: Some(100),
                head_sha: None,
                kind: None,
            },
        )
        .await
        .unwrap();
    let second = db
        .store
        .start_scan_run(id, nexus_store::ScanKind::Warm, common::NOW, None)
        .await
        .unwrap();
    db.store
        .finish_scan_run(
            second,
            nexus_store::runs::FinishScanRun {
                finished_at: common::NOW,
                status: nexus_store::ScanStatus::Ok,
                error: None,
                warnings: &[],
                duration_ms: Some(42),
                head_sha: None,
                // The real kind (warm) is adjusted at closing (SPEC-013).
                kind: Some(nexus_store::ScanKind::Warm),
            },
        )
        .await
        .unwrap();

    let latest = db.store.latest_scan_run().await.unwrap().expect("run");
    assert_eq!(latest.id, second, "the most recent by insertion id");
    assert_eq!(latest.duration_ms, Some(42));
    assert_eq!(
        latest.kind().unwrap(),
        nexus_store::ScanKind::Warm,
        "the adjusted kind (fast path) is the logged one"
    );
}
