//! Operations on the `commits` table.
//!
//! `date` carries the ISO 8601 **author date** with the original offset
//! (raw `%aI`, SPEC-003); `snapshot_day` carries the day of the **original
//! snapshot** (`YYYY-MM-DD`, migration 0003). The "per-day"
//! operations (`replace_commits_for_day`, `commits_for_day`) speak in
//! `snapshot_day` — semantics inherited from the old reporter: a commit
//! belongs to the day of the snapshot carrying it, even if its author
//! date is older. The queries filtered by author/subject/
//! pagination, on their side, stay pure SQL ([`sqlx::QueryBuilder`],
//! `push_bind`: no SQL built by `format!`).

use sqlx::query::Query;
use sqlx::query_builder::QueryBuilder;
use sqlx::sqlite::{Sqlite, SqliteArguments};

use crate::error::{StoreError, StoreResult};
use crate::models::CommitRow;
use crate::{Store, validate_day, validate_timestamp};

// NOTE sqlx 0.9 API: `query*()` requires a `&'static str` (`SqlSafeStr`) —
// the SELECTs are complete literals; `SqliteArguments` and
// `QueryBuilder` no longer have a lifetime parameter (0.9 #3957).

/// `INSERT … ON CONFLICT(project_id, hash, snapshot_day) DO NOTHING` —
/// idempotent import. The same hash carried by two snapshots of different
/// days forms two distinct rows (SPEC-004 mission: keep them), never a
/// conflict.
pub(crate) const COMMIT_INSERT_DO_NOTHING: &str = "INSERT INTO commits (
  project_id, hash, snapshot_day, date, message, author, additions, deletions, files_changed
) VALUES (
  ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9
) ON CONFLICT(project_id, hash, snapshot_day) DO NOTHING";

/// `INSERT … ON CONFLICT(project_id, hash, snapshot_day) DO UPDATE` —
/// replacement of a day: the truth of the day replaces the existing
/// row (amended commit, date moved within the same day). Rows
/// of the same hash carried by ANOTHER day are not touched.
const COMMIT_INSERT_UPSERT: &str = "INSERT INTO commits (
  project_id, hash, snapshot_day, date, message, author, additions, deletions, files_changed
) VALUES (
  ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9
) ON CONFLICT(project_id, hash, snapshot_day) DO UPDATE SET
  date = excluded.date,
  message = excluded.message,
  author = excluded.author,
  additions = excluded.additions,
  deletions = excluded.deletions,
  files_changed = excluded.files_changed";

/// Attaches the 9 columns of a commit to an already built query
/// (0.9: bound values are copied).
pub(crate) fn bind_commit<'q>(
    query: Query<'q, Sqlite, SqliteArguments>,
    row: &CommitRow,
) -> Query<'q, Sqlite, SqliteArguments> {
    query
        .bind(row.project_id)
        .bind(&row.hash)
        .bind(&row.snapshot_day)
        .bind(&row.date)
        .bind(&row.message)
        .bind(row.author.as_deref())
        .bind(row.additions)
        .bind(row.deletions)
        .bind(row.files_changed)
}

/// Validations common to commit writes.
fn validate_commit(row: &CommitRow) -> StoreResult<()> {
    if row.hash.is_empty() {
        return Err(StoreError::EmptyCommitHash(row.date.clone()));
    }
    validate_day(&row.snapshot_day)?;
    validate_timestamp(&row.date)?;
    Ok(())
}

/// Commit listing filter — the SQL is assembled by
/// [`sqlx::QueryBuilder`] with `push_bind` (never `format!`).
#[derive(Debug, Clone)]
pub struct CommitFilter<'a> {
    pub project_id: i64,
    /// Exact author (`%an`), `None` = all.
    pub author: Option<&'a str>,
    /// Substring of the subject (`message LIKE '%…%'`), `None` = all.
    /// `%`, `_` and `\` of the term are escaped (`ESCAPE '\'`).
    pub search: Option<&'a str>,
    /// 0 = no result (no implicit "return everything").
    pub limit: i64,
    pub offset: i64,
}

impl Store {
    /// Inserts commits when they do not exist yet (idempotent), in
    /// **one transaction**. Returns the number of rows
    /// actually inserted: `(project_id, hash, snapshot_day)` tuples already
    /// present are ignored, never overwritten — and the same hash carried
    /// by two different snapshot days does insert **two** rows.
    pub async fn insert_commits_if_absent(&self, commits: &[CommitRow]) -> StoreResult<u64> {
        let mut inserted = 0_u64;
        let mut tx = self.pool.begin().await?;
        for row in commits {
            validate_commit(row)?;
            let result = bind_commit(sqlx::query(COMMIT_INSERT_DO_NOTHING), row)
                .execute(&mut *tx)
                .await?;
            inserted += result.rows_affected();
        }
        tx.commit().await?;
        Ok(inserted)
    }

    /// **Transactionally** replaces the commits of a snapshot
    /// day: rows whose `snapshot_day` equals `day` are deleted
    /// then the provided set is inserted (each row receives
    /// `snapshot_day = day`). Used by the scan when it recomputes a
    /// day (SPEC-003 step 6).
    ///
    /// The scope is the **snapshot day** (column `snapshot_day`),
    /// not the author date: a row imported from the legacy — for example
    /// the duplicate of an old commit attached to another day — carrying a
    /// different `snapshot_day` is never touched.
    pub async fn replace_commits_for_day(
        &self,
        project_id: i64,
        day: &str,
        commits: &[CommitRow],
    ) -> StoreResult<()> {
        crate::validate_day(day)?;
        let mut tx = self.pool.begin().await?;

        sqlx::query("DELETE FROM commits WHERE project_id = ?1 AND snapshot_day = ?2")
            .bind(project_id)
            .bind(day)
            .execute(&mut *tx)
            .await?;

        for row in commits {
            validate_commit(row)?;
            if row.project_id != project_id {
                return Err(StoreError::ProjectMismatch {
                    hash: row.hash.clone(),
                    got: row.project_id,
                    expected: project_id,
                });
            }
            bind_commit(sqlx::query(COMMIT_INSERT_UPSERT), row)
                .execute(&mut *tx)
                .await?;
        }

        tx.commit().await?;
        Ok(())
    }

    /// The commits carried by the snapshot day `day`
    /// (`snapshot_day`), most recent first (author date).
    pub async fn commits_for_day(&self, project_id: i64, day: &str) -> StoreResult<Vec<CommitRow>> {
        crate::validate_day(day)?;
        let rows: Vec<CommitRow> = sqlx::query_as::<_, CommitRow>(
            "SELECT project_id, hash, snapshot_day, date, message, author, additions, \
             deletions, files_changed FROM commits \
             WHERE project_id = ?1 AND snapshot_day = ?2 ORDER BY date DESC",
        )
        .bind(project_id)
        .bind(day)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows)
    }

    /// Filtered + paginated commits (exact author, subject search),
    /// most recent first.
    pub async fn list_commits(&self, filter: &CommitFilter<'_>) -> StoreResult<Vec<CommitRow>> {
        let mut builder = QueryBuilder::new(
            "SELECT project_id, hash, snapshot_day, date, message, author, additions, \
             deletions, files_changed FROM commits WHERE project_id = ",
        );
        push_filter(&mut builder, filter);
        builder.push(" ORDER BY date DESC, hash LIMIT ");
        builder.push_bind(filter.limit);
        builder.push(" OFFSET ");
        builder.push_bind(filter.offset);
        let rows = builder
            .build_query_as::<CommitRow>()
            .fetch_all(&self.pool)
            .await?;
        Ok(rows)
    }

    /// Total commit count for the same filter (API-side pagination).
    pub async fn count_commits(&self, filter: &CommitFilter<'_>) -> StoreResult<i64> {
        let mut builder =
            QueryBuilder::<Sqlite>::new("SELECT COUNT(*) FROM commits WHERE project_id = ");
        push_filter(&mut builder, filter);
        let count: i64 = builder.build_query_scalar().fetch_one(&self.pool).await?;
        Ok(count)
    }

    /// Distinct authors (`%an`), all projects or a single one, sorted.
    pub async fn distinct_authors(&self, project_id: Option<i64>) -> StoreResult<Vec<String>> {
        let rows: Vec<(String,)> = match project_id {
            Some(id) => {
                sqlx::query_as(
                    "SELECT DISTINCT author FROM commits \
                 WHERE author IS NOT NULL AND project_id = ?1 ORDER BY author",
                )
                .bind(id)
                .fetch_all(&self.pool)
                .await?
            }
            None => {
                sqlx::query_as(
                    "SELECT DISTINCT author FROM commits \
                 WHERE author IS NOT NULL ORDER BY author",
                )
                .fetch_all(&self.pool)
                .await?
            }
        };
        Ok(rows.into_iter().map(|(author,)| author).collect())
    }
}

/// Pushes the `author`/`search` clauses shared by list/count.
fn push_filter(builder: &mut QueryBuilder<Sqlite>, filter: &CommitFilter<'_>) {
    builder.push_bind(filter.project_id);
    if let Some(author) = filter.author {
        builder.push(" AND author = ");
        builder.push_bind(author);
    }
    if let Some(term) = filter.search {
        builder.push(" AND message LIKE ");
        builder.push_bind(format!("%{}%", escape_like(term)));
        builder.push(" ESCAPE '\\'");
    }
}

/// Escapes `%`, `_` and `\` for a literal `LIKE … ESCAPE '\'`.
fn escape_like(term: &str) -> String {
    let mut out = String::with_capacity(term.len());
    for c in term.chars() {
        if c == '%' || c == '_' || c == '\\' {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::escape_like;

    #[test]
    fn like_escapes_wildcards_and_backslash() {
        assert_eq!(escape_like("fix bug"), "fix bug");
        assert_eq!(escape_like("50%"), "50\\%");
        assert_eq!(escape_like("a_b"), "a\\_b");
        assert_eq!(escape_like("a\\b"), "a\\\\b");
    }
}
