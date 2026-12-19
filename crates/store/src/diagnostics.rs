//! SQLite diagnostics (SPEC-013): the doctor read that was missing —
//! the applied schema version (`_sqlx_migrations`). The `integrity_check`
//! already existed (SPEC-004, [`Store::integrity_check`]); the doctor
//! reuses that one.

use crate::Store;
use crate::error::StoreResult;

impl Store {
    /// The applied schema version (the highest migration number
    /// of `_sqlx_migrations`), 0 when none — compared by `nexus doctor`
    /// against [`crate::expected_schema_version`].
    pub async fn applied_schema_version(&self) -> StoreResult<i64> {
        let version: Option<i64> = sqlx::query_scalar("SELECT MAX(version) FROM _sqlx_migrations")
            .fetch_one(&self.pool)
            .await?;
        Ok(version.unwrap_or(0))
    }
}
