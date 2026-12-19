//! SPEC-004 — migrations, pragmas and expected schema.

mod common;

use common::temp_store;

/// Every table and every index of the spec's schema exist after
/// `Store::open` (embedded migrations applied).
#[tokio::test]
async fn migrations_create_all_tables_and_indexes() {
    let db = temp_store().await;
    let expected = [
        "projects",
        "snapshots",
        "commits",
        "file_index",
        "scan_runs",
        "settings",
    ];
    for table in expected {
        let count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
        )
        .bind(table)
        .fetch_one(db.store.pool())
        .await
        .expect("sqlite_master query");
        assert_eq!(count, 1, "table {table} should exist");
    }
    for index in [
        "idx_commits_project_date",
        "idx_commits_project_snapshot_day",
        "idx_scan_runs_project",
    ] {
        let count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND name = ?1",
        )
        .bind(index)
        .fetch_one(db.store.pool())
        .await
        .expect("sqlite_master query");
        assert_eq!(count, 1, "index {index} should exist");
    }
}

/// SPEC-004: SQLite in WAL, foreign_keys ON on each connection.
#[tokio::test]
async fn wal_and_foreign_keys_are_enabled() {
    let db = temp_store().await;
    assert_eq!(db.store.journal_mode().await.unwrap(), "wal");
    let fk: i64 = sqlx::query_scalar("PRAGMA foreign_keys")
        .fetch_one(db.store.pool())
        .await
        .unwrap();
    assert_eq!(fk, 1, "foreign_keys must be ON");

    // A second connection of the pool sees the same pragmas (a
    // per-connection setting of SqliteConnectOptions, not a one-shot).
    let mut conn = db.store.pool().acquire().await.unwrap();
    let fk: i64 = sqlx::query_scalar("PRAGMA foreign_keys")
        .fetch_one(&mut *conn)
        .await
        .unwrap();
    assert_eq!(fk, 1);
}

/// Reopening an already migrated base is a no-op (a single migration
/// known to sqlx, stable checksum — cf. .gitattributes eol=lf).
#[tokio::test]
async fn reopening_applies_migrations_once() {
    let db = temp_store().await;
    db.store.close().await;

    let reopened = nexus_store::Store::open(db.dir.path().join("test.db"))
        .await
        .expect("reopen");
    let applied: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM _sqlx_migrations")
        .fetch_one(reopened.pool())
        .await
        .expect("migrations table");
    // 0001_init.sql (SPEC-004) + 0002_commit_line_stats.sql (additive
    // addition SPEC-005) + 0003_commit_snapshot_day.sql (legacy
    // duplicates kept, mission SPEC-004) + 0004_scan_run_head_sha.sql
    // (scanned sha logged, SPEC-008) + 0005_project_keep_offline.sql
    // (SPEC-014) + 0006_status_running_and_cancelled.sql (`running`/
    // `cancelled` statuses and prev_project_status, SPEC-023 — rebuild
    // of the two tables).
    // The test's intent does not change: every migration is known
    // exactly once, no re-application on reopening.
    assert_eq!(
        applied, 6,
        "0001..0005 + 0006_status_running_and_cancelled recorded"
    );
    let integrity: String = sqlx::query_scalar("PRAGMA integrity_check")
        .fetch_one(reopened.pool())
        .await
        .unwrap();
    assert_eq!(integrity, "ok");
}

/// Migration 0003 (mission SPEC-004): the primary key of `commits`
/// covers `snapshot_day` — the same hash can exist under two snapshot
/// days (legacy duplicates kept, 1:1 parity).
#[tokio::test]
async fn commits_primary_key_covers_snapshot_day() {
    let db = temp_store().await;
    let columns: Vec<(String, i64)> = sqlx::query_as(
        "SELECT name, pk FROM pragma_table_info('commits') WHERE pk > 0 ORDER BY pk",
    )
    .fetch_all(db.store.pool())
    .await
    .expect("pragma_table_info");
    let names: Vec<&str> = columns.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(
        names,
        ["project_id", "hash", "snapshot_day"],
        "PK (project_id, hash, snapshot_day) expected"
    );

    // The same hash under two snapshot days: both rows hold.
    let id = db
        .store
        .upsert_project(
            &nexus_store::models::NewProject {
                legacy_id: None,
                name: "alpha".to_string(),
                path: "/fixtures/alpha".to_string(),
                source_kind: nexus_store::models::SourceKind::Local,
                github_owner: None,
                github_repo: None,
                github_ref: None,
                tests_globs: vec!["tests/**".to_string()],
                blacklist: Vec::new(),
                roadmap_globs: Vec::new(),
                color: None,
                timezone: nexus_store::DEFAULT_TIMEZONE.to_string(),
                status: nexus_store::models::ProjectStatus::Ok,
                error: None,
                imported_until: None,
                keep_offline: false,
            },
            common::NOW,
        )
        .await
        .unwrap();
    let row = nexus_store::models::CommitRow {
        project_id: id,
        hash: "duplicated".to_string(),
        snapshot_day: "2026-01-01".to_string(),
        date: "2026-01-01T10:00:00+01:00".to_string(),
        message: "shared".to_string(),
        author: Some("Ada".to_string()),
        additions: 2,
        deletions: 1,
        files_changed: 1,
    };
    let mut shifted = row.clone();
    shifted.snapshot_day = "2026-01-05".to_string();
    let inserted = db
        .store
        .insert_commits_if_absent(&[row, shifted])
        .await
        .unwrap();
    assert_eq!(inserted, 2, "both snapshot days are stored");

    // The commit_line_stats FK follows the full key: a stats row
    // carrying a snapshot_day without a commits row is refused.
    let orphan = sqlx::query(
        "INSERT INTO commit_line_stats (project_id, hash, snapshot_day, insertions, \
         deletions, files_changed) VALUES (?1, 'duplicated', '2026-02-01', 1, 0, 1)",
    )
    .bind(id)
    .execute(db.store.pool())
    .await;
    assert!(
        orphan.is_err(),
        "commit_line_stats.snapshot_day references the commits row"
    );
}
