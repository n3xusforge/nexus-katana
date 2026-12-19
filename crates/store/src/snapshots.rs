//! Operations on the `snapshots` table.
//!
//! Two distinct writes:
//! - [`Store::upsert_snapshot`] — `ON CONFLICT(project_id, date) DO UPDATE`
//!   : scan path, the last known scan is authoritative for the day;
//! - [`Store::insert_snapshot_if_absent`] — `ON CONFLICT … DO NOTHING`
//!   : import path (SPEC-004), never overwrites an existing datum
//!   (notably later than `imported_until`), idempotent.
//!
//! Aggregate semantics (SPEC-003): the **stock** is the last snapshot
//! ([`Store::latest_snapshot`]), the **flows** are the sum of the columns
//! over the window ([`Store::window_flow`]).

use sqlx::query::Query;
use sqlx::sqlite::{Sqlite, SqliteArguments};

use crate::error::StoreResult;
use crate::models::{SnapshotRow, WindowFlow};
use crate::{Store, validate_day, validate_timestamp, validate_timezone};

// NOTE sqlx 0.9 API: `query*()` requires a `&'static str` (`SqlSafeStr`) —
// each SELECT is a complete literal (never `format!`), and
// `SqliteArguments` no longer has a lifetime parameter (bound values not
// borrowed).

/// `INSERT … ON CONFLICT(project_id, date) DO NOTHING` — idempotent import.
pub(crate) const SNAPSHOT_INSERT_DO_NOTHING: &str = "INSERT INTO snapshots (
  project_id, date, tz, total_lines, code, tests, added, deleted,
  test_added, test_deleted, test_commits, commits, head_hash, created_at
) VALUES (
  ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14
) ON CONFLICT(project_id, date) DO NOTHING";

/// `INSERT … ON CONFLICT(project_id, date) DO UPDATE` — scan path: the
/// last known scan is authoritative for the day (same columns as the
/// import insert, identical conflict target).
const SNAPSHOT_INSERT_UPSERT: &str = "INSERT INTO snapshots (
  project_id, date, tz, total_lines, code, tests, added, deleted,
  test_added, test_deleted, test_commits, commits, head_hash, created_at
) VALUES (
  ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14
) ON CONFLICT(project_id, date) DO UPDATE SET
  tz = excluded.tz,
  total_lines = excluded.total_lines,
  code = excluded.code,
  tests = excluded.tests,
  added = excluded.added,
  deleted = excluded.deleted,
  test_added = excluded.test_added,
  test_deleted = excluded.test_deleted,
  test_commits = excluded.test_commits,
  commits = excluded.commits,
  head_hash = excluded.head_hash,
  created_at = excluded.created_at";

/// Attaches the 14 columns of a snapshot to an already built query
/// (0.9: bound values are copied, `row` does not borrow `'q`).
pub(crate) fn bind_snapshot<'q>(
    query: Query<'q, Sqlite, SqliteArguments>,
    row: &SnapshotRow,
) -> Query<'q, Sqlite, SqliteArguments> {
    query
        .bind(row.project_id)
        .bind(&row.date)
        .bind(&row.tz)
        .bind(row.total_lines)
        .bind(row.code)
        .bind(row.tests)
        .bind(row.added)
        .bind(row.deleted)
        .bind(row.test_added)
        .bind(row.test_deleted)
        .bind(row.test_commits)
        .bind(row.commits)
        .bind(row.head_hash.as_deref())
        .bind(&row.created_at)
}

/// Validations common to all snapshot writes.
pub(crate) fn validate_snapshot(row: &SnapshotRow) -> StoreResult<()> {
    validate_day(&row.date)?;
    validate_timezone(&row.tz)?;
    validate_timestamp(&row.created_at)?;
    Ok(())
}

impl Store {
    /// Writes the day (scan): `ON CONFLICT(project_id, date) DO UPDATE`.
    /// Validates `date` (`YYYY-MM-DD`), `tz` (IANA) and `created_at` (RFC 3339).
    pub async fn upsert_snapshot(&self, row: &SnapshotRow) -> StoreResult<()> {
        validate_snapshot(row)?;
        bind_snapshot(sqlx::query(SNAPSHOT_INSERT_UPSERT), row)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Inserts the day when it does not exist yet (idempotent — the resume
    /// scan never rewrites an already written day). Returns `true` when the
    /// row was inserted, `false` when it already existed (no data
    /// overwritten — rule "no overwrite later than `imported_until`",
    /// SPEC-004).
    pub async fn insert_snapshot_if_absent(&self, row: &SnapshotRow) -> StoreResult<bool> {
        validate_snapshot(row)?;
        let result = bind_snapshot(sqlx::query(SNAPSHOT_INSERT_DO_NOTHING), row)
            .execute(&self.pool)
            .await?;
        Ok(result.rows_affected() == 1)
    }

    /// The snapshot of a specific day.
    pub async fn snapshot_on(
        &self,
        project_id: i64,
        date: &str,
    ) -> StoreResult<Option<SnapshotRow>> {
        let row = sqlx::query_as::<_, SnapshotRow>(
            "SELECT project_id, date, tz, total_lines, code, tests, added, deleted, \
             test_added, test_deleted, test_commits, commits, head_hash, created_at \
             FROM snapshots WHERE project_id = ?1 AND date = ?2",
        )
        .bind(project_id)
        .bind(date)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row)
    }

    /// Removes a snapshot (SPEC-014 evidence #21: the day's row is
    /// removed to simulate an uncovered day, then rewritten by the fast
    /// path from the database).
    pub async fn delete_snapshot(&self, project_id: i64, date: &str) -> StoreResult<u64> {
        let result = sqlx::query("DELETE FROM snapshots WHERE project_id = ?1 AND date = ?2")
            .bind(project_id)
            .bind(date)
            .execute(&self.pool)
            .await?;
        Ok(result.rows_affected())
    }

    /// The **last** snapshot of the project (LOC stock = last known state,
    /// SPEC-003) — `ORDER BY date DESC LIMIT 1`.
    pub async fn latest_snapshot(&self, project_id: i64) -> StoreResult<Option<SnapshotRow>> {
        let row = sqlx::query_as::<_, SnapshotRow>(
            "SELECT project_id, date, tz, total_lines, code, tests, added, deleted, \
             test_added, test_deleted, test_commits, commits, head_hash, created_at \
             FROM snapshots WHERE project_id = ?1 ORDER BY date DESC LIMIT 1",
        )
        .bind(project_id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row)
    }

    /// The complete history of the project, chronological.
    pub async fn snapshots_history(&self, project_id: i64) -> StoreResult<Vec<SnapshotRow>> {
        let rows = sqlx::query_as::<_, SnapshotRow>(
            "SELECT project_id, date, tz, total_lines, code, tests, added, deleted, \
             test_added, test_deleted, test_commits, commits, head_hash, created_at \
             FROM snapshots WHERE project_id = ?1 ORDER BY date ASC",
        )
        .bind(project_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows)
    }

    /// Sum of the flows over the `[from_date, to_date]` window (bounds
    /// included, `YYYY-MM-DD` days in the project timezone). Empty window →
    /// all counters at 0 (`days = 0`), never `NULL` (`COALESCE`).
    pub async fn window_flow(
        &self,
        project_id: i64,
        from_date: &str,
        to_date: &str,
    ) -> StoreResult<WindowFlow> {
        let flow = sqlx::query_as::<_, WindowFlow>(
            "SELECT COALESCE(SUM(added), 0)        AS added,
                    COALESCE(SUM(deleted), 0)      AS deleted,
                    COALESCE(SUM(test_added), 0)   AS test_added,
                    COALESCE(SUM(test_deleted), 0) AS test_deleted,
                    COALESCE(SUM(commits), 0)      AS commits,
                    COALESCE(SUM(test_commits), 0) AS test_commits,
                    COUNT(*)                       AS days
             FROM snapshots
             WHERE project_id = ?1 AND date >= ?2 AND date <= ?3",
        )
        .bind(project_id)
        .bind(from_date)
        .bind(to_date)
        .fetch_one(&self.pool)
        .await?;
        Ok(flow)
    }
}
