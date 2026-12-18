//! Operations on the `settings` table — JSON key/value pairs
//! (e.g. `mirror_quota_mb`, `github_api_base`, SPEC-004 §schema).

use crate::Store;
use crate::error::StoreResult;

impl Store {
    /// The raw (JSON) value of a setting, `None` when absent.
    pub async fn get_setting(&self, key: &str) -> StoreResult<Option<String>> {
        let value = sqlx::query_scalar("SELECT value FROM settings WHERE key = ?1")
            .bind(key)
            .fetch_optional(&self.pool)
            .await?;
        Ok(value)
    }

    /// Writes (or replaces) a setting — `ON CONFLICT(key) DO UPDATE`.
    /// The value is JSON from the schema's point of view; the store keeps it
    /// as is (JSON validation belongs to the caller).
    pub async fn set_setting(&self, key: &str, value: &str) -> StoreResult<()> {
        sqlx::query(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        )
        .bind(key)
        .bind(value)
        .execute(&self.pool)
        .await?;
        Ok(())
    }
}
