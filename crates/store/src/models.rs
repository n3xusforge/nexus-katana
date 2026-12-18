//! Database rows (`*Row`), write drafts (`*New`) and enumerations
//! stored as `TEXT`.
//!
//! The display DTOs stay those of `nexus-core`
//! ([`nexus_core::Snapshot`] and [`nexus_core::Commit`]) — SPEC-004 mandates
//! reusing them instead of duplicating them (and `nexus-types` does not exist
//! yet, SPEC-001). The `*Row` structs carry only what the database has
//! in addition: `project_id`, `tz`, nullable `head_hash` (the legacy DTO
//! requires a `String`) and the JSON columns; [`SnapshotRow::try_into_core`]
//! and [`CommitRow::try_into_core`] bridge to the DTOs.

use sqlx::FromRow;
use sqlx::types::Json;

use crate::error::{StoreError, StoreResult};

// ---------------------------------------------------------------------------
// Enumerations stored as TEXT (CHECK constraints on the SQL side, explicit
// parse on the Rust side: an unknown value is an error, never a silent one).
// ---------------------------------------------------------------------------

/// Source of a project (`projects.source_kind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceKind {
    /// Local repository (absolute path).
    Local,
    /// GitHub repository (SPEC-008).
    Github,
}

impl SourceKind {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Github => "github",
        }
    }

    /// `true` for a GitHub source (SPEC-008 mirrors).
    #[must_use]
    pub const fn is_github(self) -> bool {
        matches!(self, Self::Github)
    }

    /// `None` when the SQL value is outside the CHECK constraint.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "local" => Some(Self::Local),
            "github" => Some(Self::Github),
            _ => None,
        }
    }
}

/// Health of a project (`projects.status`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectStatus {
    /// Last scan successful.
    Ok,
    /// A scan is IN PROGRESS (SPEC-023): hydration channel — any page
    /// loaded during the job sees the "in progress" line without SSE replay.
    /// `projects.error` is NOT cleared by the switch (the old message
    /// remains the data during a retry).
    Running,
    /// Last scan in failure (`error` filled).
    Error,
}

impl ProjectStatus {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Running => "running",
            Self::Error => "error",
        }
    }

    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "ok" => Some(Self::Ok),
            "running" => Some(Self::Running),
            "error" => Some(Self::Error),
            _ => None,
        }
    }
}

/// Nature of a scan (`scan_runs.kind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanKind {
    /// Full scan, cold cache.
    Cold,
    /// Full scan, hot cache.
    Warm,
    /// Incremental scan (log).
    IncrementalLog,
}

impl ScanKind {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Cold => "cold",
            Self::Warm => "warm",
            Self::IncrementalLog => "incremental-log",
        }
    }

    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "cold" => Some(Self::Cold),
            "warm" => Some(Self::Warm),
            "incremental-log" => Some(Self::IncrementalLog),
            _ => None,
        }
    }
}

/// State of a scan (`scan_runs.status`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanStatus {
    /// In progress.
    Running,
    /// Finished successfully.
    Ok,
    /// Finished in failure (`error` filled).
    Error,
    /// Interrupted by the server shutdown or an orphan run at boot
    /// (SPEC-023): the job will never finish — the run is closed, the
    /// project gets back the state captured at opening (`prev_project_status`).
    Cancelled,
}

impl ScanStatus {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Ok => "ok",
            Self::Error => "error",
            Self::Cancelled => "cancelled",
        }
    }

    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "running" => Some(Self::Running),
            "ok" => Some(Self::Ok),
            "error" => Some(Self::Error),
            "cancelled" => Some(Self::Cancelled),
            _ => None,
        }
    }
}

// ---------------------------------------------------------------------------
// Rows and drafts
// ---------------------------------------------------------------------------

/// Row of `projects`.
#[derive(Debug, Clone, PartialEq, FromRow)]
pub struct ProjectRow {
    pub id: i64,
    /// `project_N` for a project imported from the legacy, `None` otherwise.
    pub legacy_id: Option<String>,
    pub name: String,
    /// Absolute local path (local source).
    pub path: String,
    /// `local`/`github` — typed decoding via [`ProjectRow::source_kind`].
    pub source_kind: String,
    pub github_owner: Option<String>,
    pub github_repo: Option<String>,
    pub github_ref: Option<String>,
    /// JSON array (column `tests_globs`).
    pub tests_globs: Json<Vec<String>>,
    /// JSON array (column `blacklist`).
    pub blacklist: Json<Vec<String>>,
    /// JSON array (column `roadmap_globs`).
    pub roadmap_globs: Json<Vec<String>>,
    /// Rail color (legacy import).
    pub color: Option<String>,
    /// IANA.
    pub timezone: String,
    /// `ok`/`error` — typed decoding via [`ProjectRow::status`].
    pub status: String,
    pub error: Option<String>,
    /// Day of the last imported snapshot (`YYYY-MM-DD`), owned by the import.
    pub imported_until: Option<String>,
    /// SPEC-014: keep a local copy (bare mirror) for offline scans —
    /// opt-in, project by project, revocable (the copy is
    /// deleted). Default 0: ephemeral copy, nothing persists.
    pub keep_offline: bool,
    pub created_at: String,
    pub updated_at: String,
}

impl ProjectRow {
    /// Decodes `source_kind` into a typed value (explicit error when the
    /// SQL value bypasses the CHECK constraint).
    pub fn source_kind(&self) -> StoreResult<SourceKind> {
        SourceKind::parse(&self.source_kind).ok_or_else(|| StoreError::InvalidEnum {
            column: "projects.source_kind",
            value: self.source_kind.clone(),
        })
    }

    /// Decodes `status` into a typed value.
    pub fn status(&self) -> StoreResult<ProjectStatus> {
        ProjectStatus::parse(&self.status).ok_or_else(|| StoreError::InvalidEnum {
            column: "projects.status",
            value: self.status.clone(),
        })
    }
}

/// Write draft of a project (timestamps are injected by
/// the caller: deterministic tests, no hidden clock in the store).
#[derive(Debug, Clone, PartialEq)]
pub struct NewProject {
    pub legacy_id: Option<String>,
    pub name: String,
    pub path: String,
    pub source_kind: SourceKind,
    pub github_owner: Option<String>,
    pub github_repo: Option<String>,
    pub github_ref: Option<String>,
    pub tests_globs: Vec<String>,
    pub blacklist: Vec<String>,
    pub roadmap_globs: Vec<String>,
    pub color: Option<String>,
    /// IANA, validated on write ([`crate::Store::upsert_project`]).
    pub timezone: String,
    pub status: ProjectStatus,
    pub error: Option<String>,
    /// Day of the last imported snapshot (`YYYY-MM-DD`), legacy import only.
    pub imported_until: Option<String>,
    /// SPEC-014: opt-in persistent mirror (GitHub source).
    pub keep_offline: bool,
}

/// Row of `snapshots` — the 11 legacy fields + `project_id` + `tz`.
/// `head_hash` stays nullable in the database (the legacy DTO requires a
/// `String`).
#[derive(Debug, Clone, PartialEq, FromRow)]
pub struct SnapshotRow {
    pub project_id: i64,
    /// `YYYY-MM-DD` in the `tz` timezone.
    pub date: String,
    /// IANA — an imported snapshot keeps its original timezone.
    pub tz: String,
    /// Legacy `totalLines`.
    pub total_lines: i64,
    /// Legacy `codeLines`.
    pub code: i64,
    /// Legacy `testLines`.
    pub tests: i64,
    /// Legacy `added` (window flow, tests included).
    pub added: i64,
    /// Legacy `deleted`.
    pub deleted: i64,
    /// Legacy `testAdded`.
    pub test_added: i64,
    /// Legacy `testDeleted`.
    pub test_deleted: i64,
    /// Legacy `testCommits`.
    pub test_commits: i64,
    /// Legacy `commitCount`.
    pub commits: i64,
    /// Legacy `headHash` (nullable).
    pub head_hash: Option<String>,
    /// Legacy `createdAt` (RFC 3339).
    pub created_at: String,
}

impl SnapshotRow {
    /// Conversion to the `nexus-core` DTO (legacy camelCase). Missing
    /// `head_hash` → empty string (the legacy oracle has no `null`
    /// headHash); `tz` does not exist in the DTO and is lost — it is a
    /// storage property, not a display one.
    pub fn try_into_core(&self) -> StoreResult<nexus_core::Snapshot> {
        Ok(nexus_core::Snapshot {
            date: self.date.clone(),
            total_lines: u64::try_from(self.total_lines)?,
            code_lines: u64::try_from(self.code)?,
            test_lines: u64::try_from(self.tests)?,
            added: u64::try_from(self.added)?,
            deleted: u64::try_from(self.deleted)?,
            commit_count: u32::try_from(self.commits)?,
            test_added: u64::try_from(self.test_added)?,
            test_deleted: u64::try_from(self.test_deleted)?,
            test_commits: u32::try_from(self.test_commits)?,
            head_hash: self.head_hash.clone().unwrap_or_default(),
            created_at: self.created_at.clone(),
        })
    }
}

/// Row of `commits` — PK `(project_id, hash, snapshot_day)`; `date` =
/// ISO 8601 author date with the original offset kept. `snapshot_day`
/// carries the day of the **original snapshot**: the old app does not
/// deduplicate and sometimes attaches the same hash to two snapshots of
/// different days — 1:1 parity (SPEC-004 mission) mandates keeping
/// both rows, which therefore do not form a uniqueness conflict.
#[derive(Debug, Clone, PartialEq, FromRow)]
pub struct CommitRow {
    pub project_id: i64,
    /// Full sha.
    pub hash: String,
    /// Day of the original snapshot (`YYYY-MM-DD`): day of the legacy
    /// snapshot the commit is attached to (import), or day rewritten by the scan.
    pub snapshot_day: String,
    /// Author date, RFC 3339 with original offset (raw `%aI`).
    pub date: String,
    /// Subject (`%s`).
    pub message: String,
    /// Author (`%an`), nullable.
    pub author: Option<String>,
    pub additions: i64,
    pub deletions: i64,
    /// Non-blacklisted files of the commit.
    pub files_changed: i64,
}

impl CommitRow {
    /// Conversion to the `nexus-core` DTO. Missing author → empty string
    /// (`%an` can be empty, never absent on the git side).
    pub fn try_into_core(&self) -> StoreResult<nexus_core::Commit> {
        Ok(nexus_core::Commit {
            hash: self.hash.clone(),
            author: self.author.clone().unwrap_or_default(),
            date: self.date.clone(),
            message: self.message.clone(),
            additions: u64::try_from(self.additions)?,
            deletions: u64::try_from(self.deletions)?,
            files_changed: u32::try_from(self.files_changed)?,
        })
    }
}

/// Row of `file_index` — incremental cache of the scan (SPEC-003).
#[derive(Debug, Clone, PartialEq, FromRow)]
pub struct FileIndexRow {
    pub project_id: i64,
    /// POSIX relative path.
    pub path: String,
    pub size: i64,
    pub mtime: i64,
    pub lines: i64,
    /// 0/1 at the time of the last scan.
    pub is_test: bool,
}

/// Row of `scan_runs`.
#[derive(Debug, Clone, PartialEq, FromRow)]
pub struct ScanRunRow {
    pub id: i64,
    pub project_id: i64,
    /// `cold`/`warm`/`incremental-log` — typed via [`ScanRunRow::kind`].
    pub kind: String,
    pub started_at: String,
    pub finished_at: Option<String>,
    /// `running`/`ok`/`error` — typed via [`ScanRunRow::status`].
    pub status: String,
    pub error: Option<String>,
    /// JSON array (column `warnings`), `None` when the column is NULL.
    pub warnings: Option<Json<Vec<String>>>,
    pub duration_ms: Option<i64>,
    /// SPEC-008: the scanned sha — HEAD for a local source, sha resolved
    /// from the mirror `ref` for a GitHub source. `NULL` on a run
    /// failed before resolution and on legacy imports.
    pub head_sha: Option<String>,
    /// SPEC-023: the project state captured at run opening
    /// (`ok`/`error`), `NULL` for a first indexation (no known
    /// state). A cancelled run restores this state — never degrade a
    /// previous `ok`. Runs predating migration 0006 carry `NULL`.
    pub prev_project_status: Option<String>,
}

impl ScanRunRow {
    /// Decodes `kind` into a typed value.
    pub fn kind(&self) -> StoreResult<ScanKind> {
        ScanKind::parse(&self.kind).ok_or_else(|| StoreError::InvalidEnum {
            column: "scan_runs.kind",
            value: self.kind.clone(),
        })
    }

    /// Decodes `status` into a typed value.
    pub fn status(&self) -> StoreResult<ScanStatus> {
        ScanStatus::parse(&self.status).ok_or_else(|| StoreError::InvalidEnum {
            column: "scan_runs.status",
            value: self.status.clone(),
        })
    }

    /// Warnings of the scan (empty list when the column is NULL or `[]`).
    #[must_use]
    pub fn warnings(&self) -> Vec<String> {
        self.warnings.as_deref().cloned().unwrap_or_default()
    }
}

/// Flow aggregate over a window of days ([`crate::Store::window_flow`]).
/// The stock (LOC) is not part of it: it comes from the **last snapshot**
/// ([`crate::Store::latest_snapshot`]), never from a sum.
#[derive(Debug, Clone, Copy, PartialEq, Eq, FromRow)]
pub struct WindowFlow {
    pub added: i64,
    pub deleted: i64,
    pub test_added: i64,
    pub test_deleted: i64,
    pub commits: i64,
    pub test_commits: i64,
    /// Number of snapshots (days) actually present in the window.
    pub days: i64,
}

/// One row of [`crate::Store::projects_scan_overview`] (SPEC-021): per
/// project, the `head_hash` of the last snapshot and the date (RFC 3339) of
/// the last successful scan — the two pieces of information of the project
/// list in a single `GROUP BY` query. Both fields are `None` for a project
/// never successfully scanned.
#[derive(Debug, Clone, PartialEq, Eq, FromRow)]
pub struct ProjectScanOverview {
    pub project_id: i64,
    /// `head_hash` of the last snapshot (`None`: no snapshot, or without
    /// a sha).
    pub head_hash: Option<String>,
    /// `MAX(finished_at)` over `ok` runs (`None`: never successfully
    /// scanned).
    pub last_scanned_at: Option<String>,
}
