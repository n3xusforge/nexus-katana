//! Operations on the `projects` table.
//!
//! The "upsert" is keyed on `legacy_id` (import): a project without
//! `legacy_id` always inserts, a project with `legacy_id` updates its
//! configuration. `imported_until` never regresses on a
//! conflict: owned by the import, merged at the max of both values.

use sqlx::types::Json;

use crate::error::StoreResult;
use crate::models::{NewProject, ProjectRow, ProjectStatus, SourceKind};
use crate::{Store, validate_day, validate_timezone};

// NOTE sqlx 0.9 API: `query*()` requires a `&'static str` (`SqlSafeStr`)
// — each SELECT is a complete literal, never a `format!`.

impl Store {
    /// Inserts or updates a project, returns its `id`.
    ///
    /// - without `legacy_id`: plain insert (`ON CONFLICT(legacy_id)` cannot
    ///   trigger — SQLite allows several `NULL`s in a `UNIQUE` index);
    /// - with `legacy_id`: the configuration (name, path, globs, color,
    ///   timezone, status) is updated, `created_at` kept,
    ///   `updated_at = now`, and `imported_until` merged at the **max** of
    ///   both (re-importing an older dump does not regress).
    ///
    /// Validates `timezone` (IANA) and `imported_until` (`YYYY-MM-DD`).
    pub async fn upsert_project(&self, project: &NewProject, now: &str) -> StoreResult<i64> {
        upsert_project_on(&self.pool, project, now).await
    }

    /// Reads a project by `id`.
    pub async fn get_project(&self, id: i64) -> StoreResult<Option<ProjectRow>> {
        let row = sqlx::query_as::<_, ProjectRow>(
            "SELECT id, legacy_id, name, path, source_kind, github_owner, github_repo, \
             github_ref, tests_globs, blacklist, roadmap_globs, color, timezone, status, \
             error, imported_until, keep_offline, created_at, updated_at \
             FROM projects WHERE id = ?1",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row)
    }

    /// Reads a project by `legacy_id` (`project_N`).
    pub async fn find_project_by_legacy_id(
        &self,
        legacy_id: &str,
    ) -> StoreResult<Option<ProjectRow>> {
        let row = sqlx::query_as::<_, ProjectRow>(
            "SELECT id, legacy_id, name, path, source_kind, github_owner, github_repo, \
             github_ref, tests_globs, blacklist, roadmap_globs, color, timezone, status, \
             error, imported_until, keep_offline, created_at, updated_at \
             FROM projects WHERE legacy_id = ?1",
        )
        .bind(legacy_id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row)
    }

    /// Lists all projects, by name.
    pub async fn list_projects(&self) -> StoreResult<Vec<ProjectRow>> {
        let rows = sqlx::query_as::<_, ProjectRow>(
            "SELECT id, legacy_id, name, path, source_kind, github_owner, github_repo, \
             github_ref, tests_globs, blacklist, roadmap_globs, color, timezone, status, \
             error, imported_until, keep_offline, created_at, updated_at \
             FROM projects ORDER BY name",
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows)
    }

    /// Updates an existing project **by `id`** (PATCH `/api/projects/:id`,
    /// SPEC-007). The upsert keyed on `legacy_id` cannot be used here:
    /// a project created from the UI has no `legacy_id`, it would be inserted
    /// **as a duplicate** rather than updated. `created_at` and `id` intact,
    /// `updated_at = now`. Returns `false` when the id no longer exists.
    ///
    /// Validates `timezone` (IANA) and `imported_until` (`YYYY-MM-DD`).
    pub async fn update_project(
        &self,
        id: i64,
        project: &NewProject,
        now: &str,
    ) -> StoreResult<bool> {
        validate_timezone(&project.timezone)?;
        if let Some(day) = &project.imported_until {
            validate_day(day)?;
        }
        let status = ProjectStatus::as_str(project.status);
        let source_kind = SourceKind::as_str(project.source_kind);
        let result = sqlx::query(
            r#"
            UPDATE projects SET
              legacy_id = ?2, name = ?3, path = ?4, source_kind = ?5,
              github_owner = ?6, github_repo = ?7, github_ref = ?8,
              tests_globs = ?9, blacklist = ?10, roadmap_globs = ?11,
              color = ?12, timezone = ?13, status = ?14, error = ?15,
              imported_until = ?16, keep_offline = ?17, updated_at = ?18
            WHERE id = ?1
            "#,
        )
        .bind(id)
        .bind(project.legacy_id.as_deref())
        .bind(&project.name)
        .bind(&project.path)
        .bind(source_kind)
        .bind(project.github_owner.as_deref())
        .bind(project.github_repo.as_deref())
        .bind(project.github_ref.as_deref())
        .bind(Json(&project.tests_globs))
        .bind(Json(&project.blacklist))
        .bind(Json(&project.roadmap_globs))
        .bind(project.color.as_deref())
        .bind(&project.timezone)
        .bind(status)
        .bind(project.error.as_deref())
        .bind(project.imported_until.as_deref())
        .bind(project.keep_offline)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(result.rows_affected() > 0)
    }

    /// Deletes a project — snapshots, commits, `file_index` and
    /// `scan_runs` go away by cascade (`ON DELETE CASCADE`, `foreign_keys`
    /// active on every connection). Returns the number of deleted projects.
    pub async fn delete_project(&self, id: i64) -> StoreResult<u64> {
        let result = sqlx::query("DELETE FROM projects WHERE id = ?1")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(result.rows_affected())
    }

    /// Updates the scan status of the project (`ok`/`error` + message) —
    /// additive SPEC-005 addition, used by the scan of `nexus-api` after
    /// each run. `updated_at` is refreshed, the rest of the row intact.
    pub async fn set_scan_status(
        &self,
        id: i64,
        status: ProjectStatus,
        error: Option<&str>,
        now: &str,
    ) -> StoreResult<()> {
        sqlx::query("UPDATE projects SET status = ?2, error = ?3, updated_at = ?4 WHERE id = ?1")
            .bind(id)
            .bind(status.as_str())
            .bind(error)
            .bind(now)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Switches the project to `running` (SPEC-023 §1): the opening of a
    /// refresh job. `projects.error` is NOT cleared — the old message
    /// remains the data during a retry (it is rewritten on failure, cleared
    /// on success). `updated_at` is refreshed (the scan start date is
    /// visible on the row).
    pub async fn set_project_running(&self, id: i64, now: &str) -> StoreResult<()> {
        sqlx::query("UPDATE projects SET status = 'running', updated_at = ?2 WHERE id = ?1")
            .bind(id)
            .bind(now)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Restoration after a CANCELLED scan (SPEC-023 §4): the project
    /// gets back the state captured at job opening. `Some(Ok)` → `ok`,
    /// `error` cleared (the previous state had none); `Some(Error)` →
    /// `error`, the old message is left in place; `None` (first
    /// indexation, no known state) → `error` with the dedicated message.
    /// **A cancelled scan never degrades a previous ok state.**
    pub async fn restore_project_after_cancel(
        &self,
        id: i64,
        previous: Option<ProjectStatus>,
        fallback_error: &str,
        now: &str,
    ) -> StoreResult<()> {
        match previous {
            Some(ProjectStatus::Ok) => {
                sqlx::query(
                    "UPDATE projects SET status = 'ok', error = NULL, updated_at = ?2 WHERE id = ?1",
                )
                .bind(id)
                .bind(now)
                .execute(&self.pool)
                .await?;
            }
            Some(ProjectStatus::Error) => {
                sqlx::query("UPDATE projects SET status = 'error', updated_at = ?2 WHERE id = ?1")
                    .bind(id)
                    .bind(now)
                    .execute(&self.pool)
                    .await?;
            }
            // `running` is not a restorable state (the scan lock
            // guarantees a refresh never opens on a running
            // project); `None` = no known state.
            Some(ProjectStatus::Running) | None => {
                sqlx::query(
                    "UPDATE projects SET status = 'error', error = ?2, updated_at = ?3 WHERE id = ?1",
                )
                .bind(id)
                .bind(fallback_error)
                .bind(now)
                .execute(&self.pool)
                .await?;
            }
        }
        Ok(())
    }
}

/// Generic insert/update over any sqlx executor
/// (pool or transaction) — shared by project creation (UI/API) and
/// the opening of a scan run (SPEC-023).
/// 0.9 API: bound values are no longer borrowed (`SqliteArguments`
/// without a lifetime), `project` and `now` need not outlive `'q`.
pub(crate) async fn upsert_project_on<'q, E>(
    executor: E,
    project: &NewProject,
    now: &str,
) -> StoreResult<i64>
where
    E: sqlx::Executor<'q, Database = sqlx::Sqlite>,
{
    validate_timezone(&project.timezone)?;
    if let Some(day) = &project.imported_until {
        validate_day(day)?;
    }
    let status = ProjectStatus::as_str(project.status);
    let source_kind = SourceKind::as_str(project.source_kind);
    let id: i64 = sqlx::query_scalar(
        r#"
        INSERT INTO projects (
          legacy_id, name, path, source_kind, github_owner, github_repo, github_ref,
          tests_globs, blacklist, roadmap_globs, color, timezone, status, error,
          imported_until, keep_offline, created_at, updated_at
        ) VALUES (
          ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18
        )
        ON CONFLICT(legacy_id) DO UPDATE SET
          name           = excluded.name,
          path           = excluded.path,
          github_owner   = excluded.github_owner,
          github_repo    = excluded.github_repo,
          github_ref     = excluded.github_ref,
          tests_globs    = excluded.tests_globs,
          blacklist      = excluded.blacklist,
          roadmap_globs  = excluded.roadmap_globs,
          color          = excluded.color,
          timezone       = excluded.timezone,
          status         = excluded.status,
          error          = excluded.error,
          keep_offline   = excluded.keep_offline,
          updated_at     = excluded.updated_at,
          imported_until = CASE
            WHEN projects.imported_until IS NULL THEN excluded.imported_until
            WHEN excluded.imported_until IS NULL THEN projects.imported_until
            WHEN excluded.imported_until > projects.imported_until THEN excluded.imported_until
            ELSE projects.imported_until
          END
        RETURNING id
        "#,
    )
    .bind(project.legacy_id.as_deref())
    .bind(&project.name)
    .bind(&project.path)
    .bind(source_kind)
    .bind(project.github_owner.as_deref())
    .bind(project.github_repo.as_deref())
    .bind(project.github_ref.as_deref())
    .bind(Json(&project.tests_globs))
    .bind(Json(&project.blacklist))
    .bind(Json(&project.roadmap_globs))
    .bind(project.color.as_deref())
    .bind(&project.timezone)
    .bind(status)
    .bind(project.error.as_deref())
    .bind(project.imported_until.as_deref())
    .bind(project.keep_offline)
    .bind(now) // created_at (ignored on update)
    .bind(now) // updated_at
    .fetch_one(executor)
    .await?;
    Ok(id)
}
