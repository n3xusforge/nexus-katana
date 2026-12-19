//! "Commit line" figures of the legacy API (`commit_line_stats`,
//! migration 0002 — strictly additive addition to `nexus-store`, SPEC-005).
//!
//! The old app displayed, per commit, the **raw** shortstat
//! (`git diff --shortstat hash^..hash`, no blacklist filter, binaries
//! counted as files) with the special case of the root commit
//! (no parent → `0/0/0`). The `additions`/`deletions`/
//! `files_changed` columns of `commits` carry, on their side, the numstat sum **after
//! blacklist** (SPEC-003 semantics, the one of the dashboard flows and the
//! SPEC-004 integrity checks) — the two series cannot be
//! merged. This table carries the first, written by the scan of
//! `nexus-api`; the read ([`Store::commits_with_line_stats`]) falls back
//! to the commit columns when the row is absent (commits imported
//! from the legacy, whose columns already carry the reporter figures).

use sqlx::FromRow;

use crate::Store;
use crate::error::StoreResult;
use crate::models::CommitRow;

/// Display statistics of a commit (legacy `shortstat` form, root
/// = 0/0/0), written by the scan. A single row per `(project_id, hash)`
/// — same hash = same commit, the display does not distinguish days —
/// attached to the `commits` row of the written day (`snapshot_day`) for
/// the foreign key and its cascade.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineStatRow {
    pub project_id: i64,
    /// Full sha of the commit (reference `commits(project_id, hash)`).
    pub hash: String,
    /// Snapshot day carried by the referenced `commits` row.
    pub snapshot_day: String,
    pub insertions: i64,
    pub deletions: i64,
    pub files_changed: i64,
}

/// A commit joined with its display figures: the SPEC-003 semantic columns
/// (`additions`, `deletions`, `files_changed` — after blacklist)
/// **and** the legacy figures (`raw_insertions`, `raw_deletions`,
/// `raw_files_changed` — raw shortstat, root = 0/0/0). For a commit
/// without a stats row (legacy import), the `raw_*` equal the commit
/// columns, which then carry the legacy reporter figures.
#[derive(Debug, Clone, PartialEq, FromRow)]
pub struct CommitLineRow {
    // --- `commits` columns (SPEC-003/004 semantics) ---
    pub project_id: i64,
    pub hash: String,
    /// Day of the original snapshot (`YYYY-MM-DD`) — the API `days` window
    /// filters on it (legacy semantics: membership in the snapshot).
    pub snapshot_day: String,
    /// ISO 8601 author date, original offset kept (raw `%aI`).
    pub date: String,
    pub message: String,
    pub author: Option<String>,
    pub additions: i64,
    pub deletions: i64,
    pub files_changed: i64,
    // --- legacy figures (`commit_line_stats`, fallback = columns) ---
    pub raw_insertions: i64,
    pub raw_deletions: i64,
    pub raw_files_changed: i64,
}

impl CommitLineRow {
    /// Conversion to the base `commits` row (useful to reuse
    /// the existing helpers — calendar day, core DTO…).
    #[must_use]
    pub fn as_commit_row(&self) -> CommitRow {
        CommitRow {
            project_id: self.project_id,
            hash: self.hash.clone(),
            snapshot_day: self.snapshot_day.clone(),
            date: self.date.clone(),
            message: self.message.clone(),
            author: self.author.clone(),
            additions: self.additions,
            deletions: self.deletions,
            files_changed: self.files_changed,
        }
    }
}

impl Store {
    /// **Transactionally** replaces the display stats of a
    /// day: mirror of [`crate::Store::replace_commits_for_day`] — rows
    /// whose `snapshot_day` equals `day` are deleted, then each provided
    /// stat is written for `day` (foreign key to the matching `commits`
    /// row). Called by the scan right after replacing the day's commits.
    pub async fn replace_line_stats_for_day(
        &self,
        project_id: i64,
        day: &str,
        rows: &[LineStatRow],
    ) -> StoreResult<()> {
        crate::validate_day(day)?;

        let mut tx = self.pool.begin().await?;

        sqlx::query("DELETE FROM commit_line_stats WHERE project_id = ?1 AND snapshot_day = ?2")
            .bind(project_id)
            .bind(day)
            .execute(&mut *tx)
            .await?;

        for row in rows {
            if row.project_id != project_id {
                return Err(crate::StoreError::ProjectMismatch {
                    hash: row.hash.clone(),
                    got: row.project_id,
                    expected: project_id,
                });
            }
            sqlx::query(
                "INSERT INTO commit_line_stats (project_id, hash, snapshot_day, insertions, \
                 deletions, files_changed) VALUES (?1, ?2, ?3, ?4, ?5, ?6) \
                 ON CONFLICT(project_id, hash) DO UPDATE SET \
                 snapshot_day = excluded.snapshot_day, \
                 insertions = excluded.insertions, deletions = excluded.deletions, \
                 files_changed = excluded.files_changed",
            )
            .bind(row.project_id)
            .bind(&row.hash)
            .bind(&row.snapshot_day)
            .bind(row.insertions)
            .bind(row.deletions)
            .bind(row.files_changed)
            .execute(&mut *tx)
            .await?;
        }

        tx.commit().await?;
        Ok(())
    }

    /// All commits of a project with their display figures,
    /// most recent first. The volume is that of the repository: window
    /// filtering and pagination are done API-side (v1
    /// scale: a single-user repository; the SQL optimization will follow in
    /// SPEC-006 if the UI requires it). The join stays on
    /// `(project_id, hash)`: a single stats row per commit, shared
    /// by its across-day duplicates (same hash = same commit).
    pub async fn commits_with_line_stats(
        &self,
        project_id: i64,
    ) -> StoreResult<Vec<CommitLineRow>> {
        let rows = sqlx::query_as::<_, CommitLineRow>(
            "SELECT c.project_id, c.hash, c.snapshot_day, c.date, c.message, c.author, \
             c.additions, c.deletions, c.files_changed, \
             COALESCE(s.insertions, c.additions)        AS raw_insertions, \
             COALESCE(s.deletions, c.deletions)         AS raw_deletions, \
             COALESCE(s.files_changed, c.files_changed) AS raw_files_changed \
             FROM commits c \
             LEFT JOIN commit_line_stats s ON s.project_id = c.project_id AND s.hash = c.hash \
             WHERE c.project_id = ?1 ORDER BY c.date DESC",
        )
        .bind(project_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows)
    }

    /// All commits of **all** projects with their display
    /// figures (global `/api/commits` endpoint, SPEC-005).
    pub async fn all_commits_with_line_stats(&self) -> StoreResult<Vec<CommitLineRow>> {
        let rows = sqlx::query_as::<_, CommitLineRow>(
            "SELECT c.project_id, c.hash, c.snapshot_day, c.date, c.message, c.author, \
             c.additions, c.deletions, c.files_changed, \
             COALESCE(s.insertions, c.additions)        AS raw_insertions, \
             COALESCE(s.deletions, c.deletions)         AS raw_deletions, \
             COALESCE(s.files_changed, c.files_changed) AS raw_files_changed \
             FROM commits c \
             LEFT JOIN commit_line_stats s ON s.project_id = c.project_id AND s.hash = c.hash \
             ORDER BY c.date DESC",
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows)
    }
}
