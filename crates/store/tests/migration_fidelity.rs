//! Migration FIDELITY test — SPEC-023, 0005 → 0006.
//!
//! A base populated at the **0005** state (the schema real bases carried
//! before SPEC-023) must go through migration 0006 **intact**: each table
//! keeps each row, `foreign_key_check` is empty. This test reproduces the
//! blocking default fixed in `Store::open`: under `foreign_keys = ON`, the
//! `DROP TABLE projects` of 0006 triggered the `ON DELETE CASCADE` and
//! EMPTIED `snapshots`, `commits`, `file_index`, `scan_runs` and
//! `commit_line_stats` before their copy — with no error, migration marked
//! success. Without this test, the same regression would come back: it
//! fails as soon as a connection under FK ON carries the migration again
//! (verified: with `foreign_keys(true)` on the migration connection, the
//! children counters drop to 0).
//!
//! Method: the 0001..0005 files are applied by hand on a raw connection
//! ([`nexus_store::Store::open`] only knows how to apply ALL the
//! migrations), then the base is populated at the real base's proportions
//! (30 projects, 1361 snapshots, 5880 commits, file_index,
//! commit_line_stats, scan_runs with one residual `running`), then
//! `Store::open` applies 0006 and each table is counted/compared.

use std::path::Path;
use std::time::Duration;

use sqlx::Connection;
use sqlx::sqlite::{SqliteConnectOptions, SqliteConnection, SqliteJournalMode};

/// The migrations BEFORE 0006, in order (0006 is applied by
/// `Store::open`, it is the one the test observes).
const BASE_MIGRATIONS: [&str; 5] = [
    "0001_init.sql",
    "0002_commit_line_stats.sql",
    "0003_commit_snapshot_day.sql",
    "0004_scan_run_head_sha.sql",
    "0005_project_keep_offline.sql",
];

/// A raw connection on `path`, FK OFF (the same setting as the
/// migration connection of `Store::open` — the test base is
/// built outside the pool, as the real base was).
async fn raw_connection(path: &Path) -> SqliteConnection {
    let options = SqliteConnectOptions::new()
        .filename(path)
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Wal)
        .busy_timeout(Duration::from_millis(5_000))
        .foreign_keys(false);
    SqliteConnection::connect_with(&options)
        .await
        .expect("raw sqlite connection")
}

/// Executes a multi-statement SQL script (the migration files and the
/// CTE seeds of this test — all static literals: sqlx API
/// 0.9, a dynamic query would require `AssertSqlSafe`).
async fn exec_script(conn: &mut SqliteConnection, sql: &'static str) {
    sqlx::raw_sql(sql)
        .execute(&mut *conn)
        .await
        .expect("script executes");
}

async fn scalar(conn: &mut SqliteConnection, sql: String) -> i64 {
    // sqlx 0.9 API: a query built at runtime goes through
    // `AssertSqlSafe` (no bound value here — the string is composed of
    // table/column names fixed in this file).
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
        .fetch_one(&mut *conn)
        .await
        .expect("scalar query")
}

/// The content of a base migration file (fixed at compile time —
/// hermetic, no runtime read).
fn base_migration_sql(file: &str) -> &'static str {
    match file {
        "0001_init.sql" => include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/migrations/0001_init.sql"
        )),
        "0002_commit_line_stats.sql" => include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/migrations/0002_commit_line_stats.sql"
        )),
        "0003_commit_snapshot_day.sql" => include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/migrations/0003_commit_snapshot_day.sql"
        )),
        "0004_scan_run_head_sha.sql" => include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/migrations/0004_scan_run_head_sha.sql"
        )),
        "0005_project_keep_offline.sql" => include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/migrations/0005_project_keep_offline.sql"
        )),
        other => panic!("unknown base migration: {other}"),
    }
}

/// Builds the base at the 0005 state, populated like the real base
/// before the default (30 projects, 1361 snapshots, 5880 commits, 300
/// file_index, 45 scan_runs with one residual `running`,
/// commit_line_stats). Returns the fingerprints BEFORE migration:
/// (table, count, checksum).
async fn build_populated_base_0005(path: &Path) -> Vec<(&'static str, i64, i64)> {
    let mut conn = raw_connection(path).await;
    for file in BASE_MIGRATIONS {
        exec_script(&mut conn, base_migration_sql(file)).await;
    }
    // The base migrations are RECORDED (sqlx checksums) without being
    // replayed by the migrator — `Migrator::skip` marks 0001..0005 as
    // applied: `Store::open` has only 0006 left, the exact path of a
    // real base opened by the server at the time of the default.
    sqlx::migrate!("./migrations")
        .skip(&mut conn, Some(5))
        .await
        .expect("record base migrations as applied");

    // Seed at the real base's proportions (30 projects, 1 of them in
    // error, ~46 snapshots per project, ~196 commits per project,
    // file_index, shortstats, scan_runs with one `running` — the
    // residual case of a crash before migration).
    exec_script(
        &mut conn,
        r#"
        WITH RECURSIVE seq(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM seq WHERE i < 30)
        INSERT INTO projects (id, legacy_id, name, path, source_kind, github_owner, github_repo,
                              github_ref, tests_globs, blacklist, roadmap_globs, color, timezone,
                              status, error, imported_until, created_at, updated_at, keep_offline)
        SELECT i,
               CASE WHEN i % 3 = 0 THEN 'legacy-' || i END,
               'project-' || i,
               '/data/project-' || i,
               CASE WHEN i % 2 = 0 THEN 'github' ELSE 'local' END,
               CASE WHEN i % 2 = 0 THEN 'owner' || i END,
               CASE WHEN i % 2 = 0 THEN 'repo' || i END,
               CASE WHEN i % 2 = 0 THEN 'main' END,
               '["tests/**"]', '[]', '[]',
               CASE WHEN i = 7 THEN '#ff0000' END,
               'Europe/Paris',
               CASE WHEN i = 30 THEN 'error' ELSE 'ok' END,
               CASE WHEN i = 30 THEN 'old failure message' END,
               '2026-01-31', '2025-06-01T00:00:00Z', '2026-02-01T00:00:00Z', i % 5 = 0
        FROM seq;
        "#,
    )
    .await;

    // 30 × 46 = 1380 snapshots, minus 19 to land on 1361 — the exact
    // count of the real base at the time of the default.
    exec_script(
        &mut conn,
        r#"
        WITH RECURSIVE p(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM p WHERE i < 30),
               d(j) AS (SELECT 1 UNION ALL SELECT j+1 FROM d WHERE j < 46)
        INSERT INTO snapshots (project_id, date, tz, total_lines, code, tests, added, deleted,
                               test_added, test_deleted, test_commits, commits, head_hash, created_at)
        SELECT i, '2026-' || printf('%02d', 1 + (j-1)/31) || '-' || printf('%02d', 1 + (j-1)%31),
               'Europe/Paris', 1000 + i + j, 900, 100, 5, 2, 1, 1, 3, 7, 'abc' || i || j,
               '2026-02-01T00:00:00Z'
        FROM p, d;
        DELETE FROM snapshots WHERE rowid IN (SELECT rowid FROM snapshots LIMIT 19);
        "#,
    )
    .await;

    // 30 × 196 = 5880 commits (≥ the 5859 of the real base).
    exec_script(
        &mut conn,
        r#"
        WITH RECURSIVE p(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM p WHERE i < 30),
               c(j) AS (SELECT 1 UNION ALL SELECT j+1 FROM c WHERE j < 196)
        INSERT INTO commits (project_id, hash, snapshot_day, date, message, author,
                             additions, deletions, files_changed)
        SELECT i, 'hash' || i || '_' || j, '2026-01-15', '2026-01-15T10:00:00+01:00',
               'commit ' || j, 'Ada', 10 + j, 4, 3
        FROM p, c;
        "#,
    )
    .await;

    exec_script(
        &mut conn,
        r#"
        WITH RECURSIVE p(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM p WHERE i < 30),
               f(j) AS (SELECT 1 UNION ALL SELECT j+1 FROM f WHERE j < 10)
        INSERT INTO file_index (project_id, path, size, mtime, lines, is_test)
        SELECT i, '/data/project-' || i || '/src/f' || j || '.rs', 1000 + j, 1700000000, 50, j % 2
        FROM p, f;

        WITH RECURSIVE seq(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM seq WHERE i < 45)
        INSERT INTO scan_runs (id, project_id, kind, started_at, finished_at, status, error,
                               warnings, duration_ms, head_sha)
        SELECT i, 1 + (i % 30),
               CASE WHEN i % 3 = 0 THEN 'cold' WHEN i % 3 = 1 THEN 'warm' ELSE 'incremental-log' END,
               '2026-02-0' || (1 + i % 8) || 'T10:00:00Z',
               CASE WHEN i = 45 THEN NULL ELSE '2026-02-0' || (1 + i % 8) || 'T10:01:00Z' END,
               CASE WHEN i = 45 THEN 'running' WHEN i % 7 = 0 THEN 'error' ELSE 'ok' END,
               CASE WHEN i % 7 = 0 THEN 'old error' END,
               '[{"code":"w"}]',
               CASE WHEN i = 45 THEN NULL ELSE 60000 + i END,
               CASE WHEN i = 45 THEN NULL ELSE 'deadbeef' || i END
        FROM seq;

        INSERT INTO commit_line_stats (project_id, hash, snapshot_day, insertions, deletions,
                                       files_changed)
        SELECT project_id, hash, snapshot_day, 9, 3, 2
        FROM commits WHERE hash LIKE 'hash1_%1';
        "#,
    )
    .await;

    // Fingerprints BEFORE migration: row count AND sum of a numeric
    // column per table (an equal count with different rows is
    // impossible to match on both axes).
    let mut prints = Vec::new();
    for (table, sum_column) in [
        ("projects", "id"),
        ("snapshots", "total_lines"),
        ("commits", "additions"),
        ("file_index", "lines"),
        ("scan_runs", "duration_ms"),
        ("commit_line_stats", "insertions"),
    ] {
        let count = scalar(&mut conn, format!("SELECT COUNT(*) FROM {table}")).await;
        let sum = scalar(&mut conn, format!("SELECT SUM({sum_column}) FROM {table}")).await;
        prints.push((table, count, sum));
    }
    conn.close().await.expect("close base");
    prints
}

/// The complete fidelity of migration 0005 → 0006 on a populated base:
/// each table keeps EVERY row (count + identical sum), the residual
/// `running` run survives with its values, the values not covered
/// by the sums are read back (color, status, keep_offline), and
/// `foreign_key_check` is empty.
#[tokio::test]
async fn migration_0006_preserves_every_populated_row() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db = dir.path().join("populated.db");
    let before = build_populated_base_0005(&db).await;

    // The expected counts (the real base's proportions) exist
    // BEFORE the migration — otherwise the seed itself is wrong. The
    // commit_line_stats count depends on SQLite's LIKE semantics ('_'
    // is a wildcard there: 'hash1_%1' hits the hashes of projects 1 and
    // 10..19, i.e. 220 rows) — it does not enter the strict equality, it
    // is verified before/after by the fingerprint below.
    let expected = [
        ("projects", 30),
        ("snapshots", 1361),
        ("commits", 5880),
        ("file_index", 300),
        ("scan_runs", 45),
    ];
    for (table, count) in expected {
        let got = before
            .iter()
            .find(|(name, _, _)| *name == table)
            .map_or(0, |(_, count, _)| *count);
        assert_eq!(got, count, "seed: {table} must carry {count} rows");
    }
    let stats = before
        .iter()
        .find(|(name, _, _)| *name == "commit_line_stats")
        .map_or(0, |(_, count, _)| *count);
    assert!(stats > 0, "seed: commit_line_stats must be populated");

    // Opening APPLIES 0006 (the only remaining migration) — the exact
    // path of a real base opened by the server.
    let store = nexus_store::Store::open(&db)
        .await
        .expect("open applies 0006");
    let pool = store.pool();

    // [1] Table by table: count AND sum identical to the 0005 state.
    let queries = [
        (
            "projects",
            "id",
            "SELECT COUNT(*), COALESCE(SUM(id), 0) FROM projects",
        ),
        (
            "snapshots",
            "total_lines",
            "SELECT COUNT(*), COALESCE(SUM(total_lines), 0) FROM snapshots",
        ),
        (
            "commits",
            "additions",
            "SELECT COUNT(*), COALESCE(SUM(additions), 0) FROM commits",
        ),
        (
            "file_index",
            "lines",
            "SELECT COUNT(*), COALESCE(SUM(lines), 0) FROM file_index",
        ),
        (
            "scan_runs",
            "duration_ms",
            "SELECT COUNT(*), COALESCE(SUM(duration_ms), 0) FROM scan_runs",
        ),
        (
            "commit_line_stats",
            "insertions",
            "SELECT COUNT(*), COALESCE(SUM(insertions), 0) FROM commit_line_stats",
        ),
    ];
    for (table, column, query) in queries {
        let (count, sum): (i64, i64) = sqlx::query_as(query)
            .fetch_one(pool)
            .await
            .expect("count query");
        let before = before
            .iter()
            .find(|(name, _, _)| *name == table)
            .expect("table printed before migration");
        assert_eq!(count, before.1, "{table}: every row must survive");
        assert_eq!(sum, before.2, "{table}: the sum over {column} must survive");
    }

    // [2] Values the sums do not cover: read back identical.
    let (color, status, keep_offline): (Option<String>, String, i64) =
        sqlx::query_as("SELECT color, status, keep_offline FROM projects WHERE id = 7")
            .fetch_one(pool)
            .await
            .expect("project 7");
    assert_eq!(
        (color.as_deref(), keep_offline),
        (Some("#ff0000"), 0),
        "project 7: color and keep_offline (7 % 5 ≠ 0 → 0) preserved"
    );
    let keep5: i64 = sqlx::query_scalar("SELECT keep_offline FROM projects WHERE id = 5")
        .fetch_one(pool)
        .await
        .expect("project 5");
    assert_eq!(
        keep5, 1,
        "project 5: keep_offline (5 % 5 = 0 → 1) preserved"
    );
    assert_eq!(status, "ok", "the status of project 7 is preserved");
    let (error_status, error_text): (String, Option<String>) =
        sqlx::query_as("SELECT status, error FROM projects WHERE id = 30")
            .fetch_one(pool)
            .await
            .expect("project 30");
    assert_eq!(
        (error_status.as_str(), error_text.as_deref()),
        ("error", Some("old failure message"))
    );
    let snapshot: (i64, String, i64, i64, i64, String) = sqlx::query_as(
        "SELECT project_id, date, total_lines, code, tests, head_hash \
         FROM snapshots WHERE project_id = 12 AND date = '2026-02-10'",
    )
    .fetch_one(pool)
    .await
    .expect("snapshot row");
    // Seed: total_lines = 1000 + project + day index (j = 41 for
    // 2026-02-10), head_hash = 'abc' || project || j.
    assert_eq!(
        snapshot,
        (12, "2026-02-10".into(), 1053, 900, 100, "abc1241".into()),
        "snapshot row read back identical"
    );

    // [3] The residual `running` run (crash before migration) survives
    // AS IS — the migration does not close it (the startup sweep of the
    // server takes care of that, outside the store's scope).
    let running: (i64, String, Option<String>, Option<String>) = sqlx::query_as(
        "SELECT project_id, status, finished_at, head_sha FROM scan_runs WHERE id = 45",
    )
    .fetch_one(pool)
    .await
    .expect("running scan run");
    assert_eq!(
        running,
        (16, "running".into(), None, None),
        "running run intact"
    );

    // [4] Referential consistency: foreign_key_check EMPTY and
    // integrity_check "ok" — no orphan row was created or left behind
    // by the rebuild of the two tables.
    let violations: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM pragma_foreign_key_check")
        .fetch_one(pool)
        .await
        .expect("foreign_key_check");
    assert_eq!(violations, 0, "foreign_key_check must be empty");
    let integrity: String = sqlx::query_scalar("PRAGMA integrity_check")
        .fetch_one(pool)
        .await
        .expect("integrity");
    assert_eq!(integrity, "ok");

    // [5] The pool stays under SPEC-004 contract: foreign_keys ON on each
    // connection (the OFF connection only lived for the migration).
    let fk: i64 = sqlx::query_scalar("PRAGMA foreign_keys")
        .fetch_one(pool)
        .await
        .expect("pragma");
    assert_eq!(fk, 1, "foreign_keys must be ON in the pool");
    store.close().await;
}

/// Reopening a base ALREADY at the 0006 state is an intact no-op (the
/// path of every subsequent opening: the OFF connection applies zero
/// migrations, the foreign_key_check verification stays empty, the seed
/// data does not move).
#[tokio::test]
async fn reopening_a_migrated_populated_base_changes_nothing() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db = dir.path().join("reopened.db");
    let before = build_populated_base_0005(&db).await;
    let first = nexus_store::Store::open(&db).await.expect("first open");
    first.close().await;

    let reopened = nexus_store::Store::open(&db).await.expect("reopen");
    let (count, sum): (i64, i64) =
        sqlx::query_as("SELECT COUNT(*), COALESCE(SUM(total_lines), 0) FROM snapshots")
            .fetch_one(reopened.pool())
            .await
            .expect("snapshots");
    let before = before
        .iter()
        .find(|(name, _, _)| *name == "snapshots")
        .expect("printed");
    assert_eq!(
        (count, sum),
        (before.1, before.2),
        "nothing moves on reopening"
    );
    let violations: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM pragma_foreign_key_check")
        .fetch_one(reopened.pool())
        .await
        .expect("foreign_key_check");
    assert_eq!(violations, 0);
    reopened.close().await;
}

/// The consistency guard of `Store::open`: PREEXISTING foreign key
/// violations make opening FAIL with the named error
/// (`StoreError::ForeignKeys`) — an incoherent base is never served
/// silently.
#[tokio::test]
async fn open_fails_loudly_when_foreign_keys_are_violated() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db = dir.path().join("broken.db");
    build_populated_base_0005(&db).await;
    // A child row WITHOUT a parent: inserted under FK OFF (that is
    // exactly the state of a base a buggy migration would leave
    // behind).
    let mut conn = raw_connection(&db).await;
    exec_script(
        &mut conn,
        "INSERT INTO snapshots (project_id, date, tz, total_lines, code, tests, added, deleted, \
         test_added, test_deleted, test_commits, commits, head_hash, created_at) \
         VALUES (9999, '2026-02-10', 'Europe/Paris', 10, 9, 1, 0, 0, 0, 0, 0, 0, NULL, \
         '2026-02-01T00:00:00Z');",
    )
    .await;
    conn.close().await.expect("close");

    let error = nexus_store::Store::open(&db)
        .await
        .expect_err("an incoherent base must refuse to open");
    let text = error.to_string();
    assert!(
        text.contains("foreign key violations"),
        "the error names the broken consistency: {text}"
    );
    assert!(
        text.contains("snapshots"),
        "the error quotes the faulty table: {text}"
    );
}

/// The guard's pool: a normal opening does create the parent directory
/// and the base — the fidelity test goes through the SAME path
/// (`Store::open`) as the server (reminder of the "first run"
/// contract).
#[tokio::test]
async fn open_on_a_fresh_path_creates_the_database_and_applies_all_migrations() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db = dir.path().join("fresh/nested/nexus.db");
    let store = nexus_store::Store::open(&db).await.expect("open fresh");
    let applied: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM _sqlx_migrations")
        .fetch_one(store.pool())
        .await
        .expect("migrations table");
    assert_eq!(applied, 6, "0001..0006 applied once each");
    let violations: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM pragma_foreign_key_check")
        .fetch_one(store.pool())
        .await
        .expect("foreign_key_check");
    assert_eq!(violations, 0);
    store.close().await;
}
