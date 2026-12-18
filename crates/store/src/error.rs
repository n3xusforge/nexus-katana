//! Typed errors of the crate — `thiserror` (SPEC-001 policy: `anyhow`
//! banned in libs). An integrity gap at import is an explicit
//! error ([`StoreError::VerificationFailed`]), never a warning.

use std::path::PathBuf;

/// Every operation of [`crate::Store`] or of the legacy import.
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    /// SQL/SQLite error surfaced by sqlx (constraint, lock, IO…).
    #[error("database: {0}")]
    Database(#[from] sqlx::Error),

    /// Failure applying the embedded migrations (divergent checksum…).
    #[error("migrations: {0}")]
    Migrate(#[from] sqlx::migrate::MigrateError),

    /// Malformed JSON (JSON column, `reporter.json`).
    #[error("json: {0}")]
    Json(#[from] serde_json::Error),

    /// Disk I/O (reading the legacy `.env` or the `reporter.json`).
    #[error("io: {0}")]
    Io(#[from] std::io::Error),

    /// Invalid IANA timezone (project `timezone`, snapshot `tz`,
    /// legacy `SNAPSHOT_TIMEZONE`).
    #[error("invalid IANA timezone {0:?}")]
    InvalidTimezone(String),

    /// Day without the `YYYY-MM-DD` format (snapshots, `imported_until`).
    #[error("invalid snapshot day {0:?} (expected YYYY-MM-DD)")]
    InvalidDay(String),

    /// Timestamp not RFC 3339 (`commits.date`, `created_at`).
    #[error("invalid RFC 3339 timestamp {0:?}")]
    InvalidTimestamp(String),

    /// A commit belongs to another project than the announced one.
    #[error("commit {hash} belongs to project {got}, expected {expected}")]
    ProjectMismatch {
        hash: String,
        got: i64,
        expected: i64,
    },

    /// Empty commit hash (impossible on the git side — import guard).
    #[error("empty commit hash for author date {0:?}")]
    EmptyCommitHash(String),

    /// SQL value outside the CHECK constraint (direct edition of the database).
    #[error("unexpected value {value:?} for column {column}")]
    InvalidEnum { column: &'static str, value: String },

    /// Unexpected structure in the legacy `.env`.
    #[error("legacy .env: {0}")]
    LegacyEnv(String),

    /// Unexpected structure in the legacy `reporter.json` (project without
    /// a match in the `.env`, missing required field…).
    #[error("legacy reporter.json: {0}")]
    LegacyJson(String),

    /// An integrity check is in gap after import — explicit failure.
    /// `mismatch` describes the first failing check, `report` is the
    /// complete table of checks (for the CLI display).
    #[error("legacy import verification failed ({mismatch})\n{report}")]
    VerificationFailed { mismatch: String, report: String },

    /// i64 → u64/u32 overflow toward the `nexus-core` DTOs.
    #[error("value out of range for core DTO")]
    Conversion(#[from] std::num::TryFromIntError),

    /// The directory that must contain the database could not be created
    /// (parent not writable, path occupied by a file…) — "first run"
    /// mission: the error names the directory AND the cause
    /// (never a bare "unable to open database file"); the user
    /// knows what to fix.
    #[error("cannot create data directory {}: {source}", dir.display())]
    DataDir {
        /// The targeted data directory (parent of the database file).
        dir: PathBuf,
        /// The exact I/O cause (permission denied, `Not a directory`…).
        source: std::io::Error,
    },

    /// Unreachable database path (missing parent directory…).
    #[error("invalid database path {}", path.display())]
    InvalidPath { path: PathBuf },

    /// Foreign key violations exist AFTER applying the
    /// migrations (non-empty `PRAGMA foreign_key_check`) — explicit
    /// open failure: a migration that leaves the database inconsistent is
    /// a bug, never an acceptable state (the error cites the first
    /// violations; the following ones follow the same pattern).
    #[error("migrations left foreign key violations: {violations}")]
    ForeignKeys { violations: String },
}

/// Result shortcut of the crate.
pub type StoreResult<T> = Result<T, StoreError>;
