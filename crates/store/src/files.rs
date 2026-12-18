//! Operations on the `file_index` table — incremental cache of the scan
//! (SPEC-003 step 3: "hot cache: re-read only changed size/mtime").

use crate::Store;
use crate::error::StoreResult;
use crate::models::FileIndexRow;

impl Store {
    /// The full cache of a project, by path.
    pub async fn load_file_index(&self, project_id: i64) -> StoreResult<Vec<FileIndexRow>> {
        let rows = sqlx::query_as::<_, FileIndexRow>(
            "SELECT project_id, path, size, mtime, lines, is_test \
             FROM file_index WHERE project_id = ?1 ORDER BY path",
        )
        .bind(project_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows)
    }

    /// Incremental write of the cache: each entry is inserted or updated
    /// (`ON CONFLICT(project_id, path) DO UPDATE` — size/mtime/lines/
    /// is_test replaced), all within one transaction.
    pub async fn upsert_file_index(&self, rows: &[FileIndexRow]) -> StoreResult<()> {
        let mut tx = self.pool.begin().await?;
        for row in rows {
            sqlx::query(
                "INSERT INTO file_index (project_id, path, size, mtime, lines, is_test)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(project_id, path) DO UPDATE SET
                   size = excluded.size,
                   mtime = excluded.mtime,
                   lines = excluded.lines,
                   is_test = excluded.is_test",
            )
            .bind(row.project_id)
            .bind(&row.path)
            .bind(row.size)
            .bind(row.mtime)
            .bind(row.lines)
            .bind(row.is_test)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// Purges the entries of files gone since the last scan
    /// (incremental complement of [`Store::upsert_file_index`]).
    pub async fn remove_file_index(&self, project_id: i64, paths: &[String]) -> StoreResult<()> {
        let mut tx = self.pool.begin().await?;
        for path in paths {
            sqlx::query("DELETE FROM file_index WHERE project_id = ?1 AND path = ?2")
                .bind(project_id)
                .bind(path)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        Ok(())
    }
}
