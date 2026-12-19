//! SQLite persistence of **nexus-katana** — `nexus-store`.
//!
//! Owns the SQLite database (sqlx), the embedded migrations and the query
//! layer used by the API/CLI.
//!
//! # sqlx 0.9 — references and API choices
//!
//! Documentation consulted (version **0.9.1**, docs.rs/sqlx/0.9.1):
//!
//! - [`sqlx::migrate!`](https://docs.rs/sqlx/0.9.1/sqlx/macro.migrate.html)
//!   — required features `macros` + `migrate` (both in the default
//!   features of 0.9.1: `default = ["any", "macros", "migrate", "json"]`,
//!   checked in the published `Cargo.toml`); the migrations folder path is
//!   resolved from the **manifest dir of the crate invoking the
//!   macro** (crates/store). **Change 0.8 → 0.9**: a path without a
//!   parent component (`"migrations"`) is rejected at compile time
//!   ("paths relative to the current file's directory are not currently
//!   supported", `sqlx-macros-core` 0.9.1 `resolve_path`) —
//!   `sqlx::migrate!("./migrations")` is required; the snippet in the
//!   "crates/store/migrations" spec was read from the workspace root,
//!   the implementation is equivalent, modulo the relative path.
//! - [`SqliteConnectOptions`](https://docs.rs/sqlx/0.9.1/sqlx/sqlite/struct.SqliteConnectOptions.html)
//!   — signatures used: `new()`, `filename(impl AsRef<Path>)`,
//!   `create_if_missing(bool)`, `journal_mode(SqliteJournalMode)`,
//!   `busy_timeout(Duration)`, `foreign_keys(bool)`.
//!   **Change since 0.8**: "SQLx does not set a journal mode by
//!   default" (0.9 doc) — in 0.8 the default was documented as `WAL`; it is
//!   therefore set **explicitly** here, along with `foreign_keys` (sqlx
//!   default: enabled, still set: SPEC-004 requirement "on every
//!   connection") and `busy_timeout(5_000 ms)` (sqlx default: 5 s, set to
//!   be a lock against the spec). `SqliteJournalMode::Wal` is the variant
//!   used.
//! - [`PoolOptions`](https://docs.rs/sqlx/0.9.1/sqlx/pool/struct.PoolOptions.html)
//!   / `SqlitePoolOptions` — `new()`, `max_connections(u32)`,
//!   `connect_with(options)`; type alias [`sqlx::SqlitePool`].
//! - Queries: **runtime API only** (`sqlx::query`,
//!   `sqlx::query_scalar`, `sqlx::query_as`, [`sqlx::QueryBuilder`]) — no
//!   compile-time checked macros: the build succeeds without a database and
//!   without sqlx-cli. Rows are decoded via the `FromRow` derive
//!   (feature `macros`) and JSON columns via `sqlx::types::Json`
//!   (feature `json`).
//! - Enabled features (see crates/store/Cargo.toml): `runtime-tokio`
//!   (required by `SqlitePool`), `sqlite` (implies `sqlite-bundled` in
//!   0.9.1: libsqlite3-sys compiled, no system sqlite required),
//!   `migrate`, `macros`, `json`.
//! - **0.8 → 0.9 changes to know** (CHANGELOG 0.9.0, all
//!   encountered here): the `query*()` functions now take
//!   `impl SqlSafeStr` (implemented for `&'static str` and `AssertSqlSafe`)
//!   — any query passed as a built `String` refuses to
//!   compile ("dynamic SQL strings should be audited"): all our
//!   queries are `&'static str` literals, the dynamic part goes through
//!   [`sqlx::QueryBuilder`] (`push_bind`, never `format!` of values);
//!   `SqliteArguments` loses its lifetime parameter (bound values are
//!   no longer borrowed, #3957) and [`sqlx::QueryBuilder`] too —
//!   `QueryBuilder<Sqlite>`, no more `QueryBuilder<'_, Sqlite>`;
//!   `query_scalar` returns the scalar `O` directly (`fetch_one →
//!   Result<O>`, the internal constraint being `(O,): FromRow`); the
//!   combined runtime+TLS features (`runtime-tokio-native-tls`…) have been
//!   removed; `Migrator::set_ignore_missing`/`set_locking` return
//!   `&mut Self` (unused here); the MSRV of sqlx 0.9.1 is `1.94.0`
//!   (the workspace stable toolchain, 1.100.0, accepts it — see the PR for
//!   the MSRV divergence with SPEC-001).
//!
//! # Layout
//!
//! - [`Store`] — the SQLite pool + migrations; one operation = one method,
//!   grouped by table in `projects`, `snapshots`, `commits`, `files`
//!   (file_index), `runs` (scan_runs), `settings`, `line_stats`
//!   (commit_line_stats, additive SPEC-005 addition).
//!
//! Timestamps (`created_at`, `updated_at`, `started_at`…): always
//! **injected by the caller** (`now: &str`, RFC 3339) — no hidden
//! clock in the store, deterministic tests.
//!
//! No environment value and no secret goes through this crate.

pub mod commits;
pub mod diagnostics;
pub mod error;
pub mod files;
pub mod line_stats;
pub mod models;
pub mod projects;
pub mod runs;
pub mod settings;
pub mod snapshots;

use std::path::{Path, PathBuf};
use std::time::Duration;

use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePool, SqlitePoolOptions};

pub use error::{StoreError, StoreResult};
pub use models::{
    CommitRow, FileIndexRow, NewProject, ProjectRow, ProjectScanOverview, ProjectStatus, ScanKind,
    ScanRunRow, ScanStatus, SnapshotRow, SourceKind, WindowFlow,
};

/// Default timezone of a new project / of a missing legacy value
/// (re-exported from `nexus-core`, SPEC-003).
pub use nexus_core::DEFAULT_TIMEZONE;

/// SQLite `busy_timeout` mandated by SPEC-004 (5000 ms).
const BUSY_TIMEOUT_MS: u64 = 5_000;

/// Pool size: SQLite serializes writes (one writer at a time),
/// a few reader/writer connections are enough for the embedded API.
const MAX_CONNECTIONS: u32 = 5;

/// The MIGRATION pool: a SINGLE dedicated connection, `foreign_keys = OFF`
/// (see `Store::open` — under FK ON, dropping a parent cascades and
/// empties the children). Closed as soon as the migrations are done.
const MIGRATIONS_CONNECTIONS: u32 = 1;

/// The schema version expected by THIS binary (the highest number of the
/// embedded migrations) — SPEC-013: `nexus doctor` compares the database
/// version against this value and says "run migrate" on a gap.
#[must_use]
pub fn expected_schema_version() -> i64 {
    sqlx::migrate!("./migrations")
        .migrations
        .last()
        .map_or(0, |migration| migration.version)
}

/// The project's SQLite database — pool + migrations applied on open.
///
/// Clonable via the sqlx pool (inner `Clone`): [`Store::pool`] exposes the
/// raw [`SqlitePool`] for advanced uses.
#[derive(Debug, Clone)]
pub struct Store {
    pool: SqlitePool,
}

impl Store {
    /// Opens (or creates) the database at `path`, then applies the embedded
    /// migrations (forward-only, checksums verified by sqlx on every
    /// open; reopening an already migrated database is a no-op).
    ///
    /// Every pool connection is configured with: `journal_mode = WAL`,
    /// `busy_timeout = 5000 ms`, `foreign_keys = ON` (SPEC-004).
    ///
    /// # The migrations run OUTSIDE the pool, `foreign_keys = OFF`
    ///
    /// Migration 0006 (SPEC-023) rebuilds `projects` in place:
    /// `CREATE projects_new` → copy → `DROP TABLE projects` → rename. Under
    /// `foreign_keys = ON`, dropping a parent table runs an implicit DELETE
    /// whose `ON DELETE CASCADE` EMPTIES `snapshots`, `commits`,
    /// `file_index`, `scan_runs` and `commit_line_stats` BEFORE their copy —
    /// with no error at all, `integrity_check` ok, migration reported as a
    /// success (blocking defect fixed here: the real database lost all its
    /// data this way). The pool is created with `.foreign_keys(true)`
    /// and sqlx applies no PRAGMA in its `apply()`: the migrations
    /// therefore ran under FK ON.
    ///
    /// The PRAGMA cannot live in the SQL file: `PRAGMA
    /// foreign_keys` is a NO-OP inside a transaction
    /// (canonical SQLite procedure: the pragma is set OUTSIDE a transaction)
    /// and sqlx wraps each migration in a transaction — the file is
    /// therefore INTACT (hard constraint: the real database already carries
    /// the checksum of 0006; one changed byte would make it impossible to
    /// reopen). The pragma is set here, on the DEDICATED connection that
    /// carries all the migrations (a single connection: the pragma is a
    /// per-connection setting), then that connection is closed before the
    /// pool is built (FK ON, the SPEC-004 contract remains fully enforced
    /// at runtime).
    ///
    /// After the migration, `PRAGMA foreign_key_check` MUST be empty —
    /// any violation is a migration bug: opening fails with
    /// [`StoreError::ForeignKeys`] instead of serving an inconsistent
    /// database.
    pub async fn open(path: impl AsRef<Path>) -> StoreResult<Self> {
        let path = path.as_ref().to_path_buf();
        // First run (mission): sqlite `create_if_missing` does
        // NOT create the parent directories — `nexus serve` on a fresh
        // directory used to fail with "(code: 14) unable to open database
        // file". The data directory is therefore created HERE, at the most
        // central point: every path that opens the database (serve, doctor,
        // scan, migrate, login, the desktop in-process server) goes through
        // `Store::open`. Recursive, 0700 on Unix; a pre-existing directory
        // keeps its permissions (`nexus_core::dirs::ensure_data_dir`). A
        // bare file name (`nexus.db` without a directory) has nothing to
        // create. The failing error names the directory AND the cause
        // (`StoreError::DataDir`).
        let parent = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty());
        if let Some(parent) = parent {
            nexus_core::dirs::ensure_data_dir(parent).map_err(|source| StoreError::DataDir {
                dir: parent.to_path_buf(),
                source,
            })?;
        }
        // The open body lives in a CONCRETE function that carries
        // only ONE owned PathBuf (the `impl AsRef<Path>` wrapper
        // holds no await over a borrow): a clean analysis
        // boundary for callers that spawn the future.
        Self::open_migrated(path).await
    }

    /// The concrete body of [`Store::open`] — all the migration
    /// and pool work, documented there.
    async fn open_migrated(path: PathBuf) -> StoreResult<Self> {
        // COMMON options: same settings as the pool (WAL, busy_timeout),
        // only the foreign_keys differ (see the header: OFF for the
        // migration connection, ON for the pool).
        let shared = SqliteConnectOptions::new()
            .filename(&path)
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal)
            .busy_timeout(Duration::from_millis(BUSY_TIMEOUT_MS));
        // [1] A DEDICATED connection, foreign_keys OFF, carries all the
        // migrations — never a regular pool connection. The dedicated
        // connection lives in a pool with MAX_CONNECTIONS_MIGRATIONS=1 (a
        // single physical handle for both the migrations AND the check):
        // the pragma is applied per connection at establishment
        // (`SqliteConnectOptions.foreign_keys(false)`), and the
        // `run(&pool)` form stays identical to the old call — a `&mut
        // SqliteConnection` crossing these awaits triggered the rustc
        // inference bug "Acquire is not general enough" for
        // callers that spawn the future (desktop in-process server).
        let migrator_pool = SqlitePoolOptions::new()
            .max_connections(MIGRATIONS_CONNECTIONS)
            .connect_with(shared.clone().foreign_keys(false))
            .await?;
        // Path relative to the crate manifest dir (crates/store). 0.9 API
        // NOTE: the macro rejects a path without a parent component
        // ("paths relative to the current file's directory are not
        // currently supported", sqlx-macros-core 0.9.1 resolve_path) —
        // "./migrations" is required, bare "migrations" no longer compiles.
        sqlx::migrate!("./migrations").run(&migrator_pool).await?;
        // [2] A migration that leaves foreign key violations
        // is a bug: opening fails, naming the first violations
        // (`PRAGMA foreign_key_check`: table, rowid, parent, fkid; the
        // rowid is CAST to text — it can be the row integer or the
        // key of a WITHOUT ROWID table).
        let violations: Vec<(String, String, String, i64)> = sqlx::query_as(
            "SELECT \"table\", CAST(rowid AS TEXT), parent, fkid \
             FROM pragma_foreign_key_check",
        )
        .fetch_all(&migrator_pool)
        .await?;
        // The migration connection has lived its life: closed BEFORE the
        // regular pool is built.
        migrator_pool.close().await;
        if !violations.is_empty() {
            let violations = violations
                .iter()
                .take(3)
                .map(|(table, rowid, parent, fkid)| {
                    format!("{table} row {rowid} → missing {parent} (fk #{fkid})")
                })
                .collect::<Vec<_>>()
                .join("; ");
            return Err(StoreError::ForeignKeys { violations });
        }
        // [3] The regular pool: foreign_keys ON on EVERY connection
        // (SPEC-004) — runtime stays under contract.
        let pool = SqlitePoolOptions::new()
            .max_connections(MAX_CONNECTIONS)
            .connect_with(shared.foreign_keys(true))
            .await?;
        tracing::debug!(target: "nexus_store", db = %path.display(), "sqlite store opened");
        Ok(Self { pool })
    }

    /// The underlying sqlx pool (advanced uses, pragma tests).
    #[must_use]
    pub fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    /// Cleanly closes every pool connection.
    pub async fn close(&self) {
        self.pool.close().await;
    }

    /// `PRAGMA integrity_check` — required by SPEC-004 after import;
    /// returns `"ok"` on a healthy database. (0.9 API: `query_scalar`
    /// returns the scalar `O` directly, not a tuple.)
    pub async fn integrity_check(&self) -> StoreResult<String> {
        let status: String = sqlx::query_scalar("PRAGMA integrity_check")
            .fetch_one(&self.pool)
            .await?;
        Ok(status)
    }

    /// Current `PRAGMA journal_mode` (WAL evidence for the tests).
    pub async fn journal_mode(&self) -> StoreResult<String> {
        let mode: String = sqlx::query_scalar("PRAGMA journal_mode")
            .fetch_one(&self.pool)
            .await?;
        Ok(mode)
    }

    /// All key/value pairs of the KV store (additive SPEC-005 addition,
    /// used by `GET /api/settings`).
    pub async fn list_settings(&self) -> StoreResult<Vec<(String, String)>> {
        let rows: Vec<(String, String)> =
            sqlx::query_as("SELECT key, value FROM settings ORDER BY key")
                .fetch_all(&self.pool)
                .await?;
        Ok(rows)
    }
}

// ---------------------------------------------------------------------------
// Shared validations (IANA day / RFC 3339) — explicit errors, the database
// must never store an unvalidated form.
// ---------------------------------------------------------------------------

/// Validates `YYYY-MM-DD` (snapshot day, `imported_until`).
pub(crate) fn validate_day(day: &str) -> StoreResult<()> {
    chrono::NaiveDate::parse_from_str(day, "%Y-%m-%d")
        .map_err(|_| StoreError::InvalidDay(day.to_string()))?;
    // parse_from_str tolerates a suffix: the exact canonical form is required.
    if day.len() != 10 {
        return Err(StoreError::InvalidDay(day.to_string()));
    }
    Ok(())
}

/// Validates an RFC 3339 timestamp (commit author date, `created_at`).
pub(crate) fn validate_timestamp(ts: &str) -> StoreResult<()> {
    chrono::DateTime::parse_from_rfc3339(ts)
        .map_err(|_| StoreError::InvalidTimestamp(ts.to_string()))?;
    Ok(())
}

/// Validates an IANA timezone (`Europe/Paris`, …) via `chrono-tz`.
pub(crate) fn validate_timezone(tz: &str) -> StoreResult<()> {
    if tz.parse::<chrono_tz::Tz>().is_err() {
        return Err(StoreError::InvalidTimezone(tz.to_string()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn day_validation_accepts_canonical_form_only() {
        assert!(validate_day("2026-01-05").is_ok());
        assert!(validate_day("2026-1-5").is_err());
        assert!(validate_day("2026-01-05T00:00:00+01:00").is_err());
        assert!(validate_day("not-a-day").is_err());
    }

    #[test]
    fn timestamp_validation_is_rfc3339() {
        assert!(validate_timestamp("2026-01-05T18:00:00+01:00").is_ok());
        assert!(validate_timestamp("2026-01-05 18:00:00").is_err());
    }

    #[test]
    fn timezone_validation_is_iana() {
        assert!(validate_timezone("Europe/Paris").is_ok());
        assert!(validate_timezone("UTC").is_ok());
        assert!(validate_timezone("Mars/Olympus_Mons").is_err());
    }

    // -- First run: the data directory is created by `open` --

    #[tokio::test]
    async fn open_creates_a_missing_data_dir_recursively() {
        let root = tempfile::tempdir().expect("tempdir");
        let db = root.path().join("first-run/nested/nexus.db");
        assert!(!db.parent().expect("parent").exists(), "test precondition");
        Store::open(&db).await.expect("open creates the parent");
        assert!(db.exists(), "base created");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(db.parent().unwrap())
                .expect("metadata")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o700, "data directory created at 0700");
        }
    }

    #[tokio::test]
    async fn open_names_the_dir_and_the_cause_when_creation_fails() {
        // Deterministic on all accounts (root included): the targeted
        // parent is a FILE — creation fails without chmod.
        let root = tempfile::tempdir().expect("tempdir");
        let occupant = root.path().join("occupant");
        std::fs::write(&occupant, b"not a directory").expect("write");
        let db = occupant.join("nexus.db");
        let error = Store::open(&db).await.expect_err("creation must fail");
        let text = error.to_string();
        assert!(
            text.contains(&occupant.display().to_string()),
            "the path is named: {text}"
        );
        assert!(
            text.contains("cannot create data directory"),
            "the intent is named: {text}"
        );
        assert!(
            !text.contains("unable to open database file"),
            "never the bare sqlite message: {text}"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn open_never_touches_an_existing_dir_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().expect("tempdir");
        let dir = root.path().join("legacy");
        std::fs::create_dir_all(&dir).expect("mkdir");
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        Store::open(&dir.join("nexus.db")).await.expect("open");
        let mode = std::fs::metadata(&dir)
            .expect("metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(
            mode, 0o755,
            "permissions inherited from a previous install: unchanged"
        );
    }

    #[tokio::test]
    async fn open_accepts_a_db_whose_parent_already_exists() {
        // Nominal case: the directory exists (current directory, previous
        // install…) — no creation, no permission touch.
        let root = tempfile::tempdir().expect("tempdir");
        let db = root.path().join("nexus.db");
        Store::open(&db).await.expect("open");
        assert!(db.exists());
    }
}
