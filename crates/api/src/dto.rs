//! Response DTOs — the **verbatim** shapes of the legacy API responses,
//! frozen by the SPEC-002 goldens (`tests/parity/golden/*.json`).
//!
//! Each struct carries ONLY the keys of its matching golden: the diff
//! engine compares key sets — one field more or less is a violation.
//! The names are therefore exact, a deliberate mix of camelCase
//! (summary, inherited from the legacy UI) and snake_case (loc,
//! commits, CSV — the legacy API was not more consistent):
//!
//! | Endpoint | Shape (golden keys) |
//! |---|---|
//! | `/api/summary` | [`SummaryData`] — `totals`, `projects[]`, `days` (null if Infinity) |
//! | `/api/dashboard/activity` | [`ActivityData`] — `days`, `daily[]` |
//! | `/api/projects/:id/loc` | [`LocData`] — `project_id`, `days`, `history[]` |
//! | `/api/projects/:id/commits` | [`CommitPageData`] — `project_id`, `days`, `commits[]`, `daily_counts[]`, `pagination`, `authors` |
//! | `/api/commits` | [`GlobalCommitsData`] — `commits[]` (+ project), `pagination`, `authors` (no `days`) |
//!
//! Peculiarities imposed by the goldens:
//!
//! - **project ids are strings** (the harness tokenizes them on the
//!   JSON side: each side resolves id → name with its own mapping);
//! - `hash` is **7 characters** (legacy display parity); the full sha
//!   is exposed elsewhere ([`SnapshotDetail`], [`ProjectInfo`] —
//!   `hashFull` fields) on endpoints not compared to the golden;
//! - `insertions`/`deletions`/`files_changed` of commit lines are the
//!   legacy **raw** shortstat (root = 0/0/0, see
//!   `nexus_store::line_stats`), while `added`/`deleted` of the
//!   aggregates are the numstat sums after blacklist (SPEC-003);
//! - `days` is `30` on `loc`/`commits` even for `days=Infinity`
//!   (legacy label, accepted gap 2: the **data** itself carries
//!   the full history).
//!
//! The DTOs of the newer endpoints (SPEC-005) also carry `hashFull`
//! where a sha is relevant: [`ProjectInfo`], [`SnapshotDetail`],
//! [`ScanOutcome`].

use serde::Serialize;
use ts_rs::TS;

// ---------------------------------------------------------------------------
// /api/summary
// ---------------------------------------------------------------------------

/// `data` of `/api/summary` (exact golden keys).
#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SummaryData {
    pub totals: Totals,
    pub projects: Vec<ProjectSummary>,
    /// Window in days; `null` for `days=Infinity` (legacy JSON
    /// serialization of `Infinity`).
    pub days: Option<u32>,
}

/// The window aggregates — the 8 golden keys (NO
/// `testCommits`: the golden does not expose that field).
#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct Totals {
    pub total_lines: u64,
    pub code_lines: u64,
    pub test_lines: u64,
    pub added: u64,
    pub deleted: u64,
    pub test_added: u64,
    pub test_deleted: u64,
    pub commits: u64,
}

/// A project in `/api/summary` (exact golden keys, order-insensitive).
#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProjectSummary {
    /// **String** id (tokenized by the harness on the JSON side).
    pub id: String,
    pub name: String,
    /// Absolute repository path (tokenized as `{{FIXTURES}}/…` by the harness).
    pub path: String,
    /// `status == ok` (a project in error has no snapshot).
    pub available: bool,
    /// `README.md` present at the repository root.
    pub has_readme: bool,
    pub total_lines: u64,
    pub code_lines: u64,
    pub test_lines: u64,
    pub added: u64,
    pub deleted: u64,
    pub test_added: u64,
    pub test_deleted: u64,
    pub commits: u64,
    pub roadmap: Option<RoadmapSummary>,
}

/// Roadmap aggregate of a project (exact golden keys:
/// `roadmap-shapes.30.json`).
#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct RoadmapSummary {
    pub completion_percent: u8,
    pub done_tasks: u32,
    /// `true`: no roadmap file carries a literal checkbox (raw mode).
    pub raw_content: bool,
    pub total_tasks: u32,
}

// ---------------------------------------------------------------------------
// /api/dashboard/activity
// ---------------------------------------------------------------------------

/// `data` of `/api/dashboard/activity` (exact golden keys).
#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ActivityData {
    /// `null` for `days=Infinity`.
    pub days: Option<u32>,
    /// One point per day **with a snapshot** (never zero-filled), all
    /// projects combined, chronological.
    pub daily: Vec<ActivityDay>,
}

/// One activity day (exact golden keys).
#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ActivityDay {
    /// `YYYY-MM-DD` (normalized to "days before the base" by the harness).
    pub date: String,
    pub added: u64,
    pub deleted: u64,
    pub commits: u64,
}

// ---------------------------------------------------------------------------
// /api/projects/:id/loc
// ---------------------------------------------------------------------------

/// `data` of `/api/projects/:id/loc` (exact golden keys — snake_case).
#[derive(Debug, Clone, Serialize, TS)]
pub struct LocData {
    /// **String** id.
    pub project_id: String,
    /// Legacy label: `30` even for `days=Infinity` (accepted gap 2,
    /// the data carries the full history).
    pub days: u32,
    /// One point per snapshot day within the window, chronological.
    pub history: Vec<LocPoint>,
}

/// One LOC history day (exact golden keys: NO `commits` or
/// `test_commits` — not exposed by the legacy API on this endpoint).
#[derive(Debug, Clone, Serialize, TS)]
pub struct LocPoint {
    pub date: String,
    pub total_lines: u64,
    pub code_lines: u64,
    pub test_lines: u64,
    pub added: u64,
    pub deleted: u64,
    pub test_added: u64,
    pub test_deleted: u64,
}

// ---------------------------------------------------------------------------
// /api/projects/:id/commits and /api/commits
// ---------------------------------------------------------------------------

/// `data` of `/api/projects/:id/commits` (exact golden keys).
#[derive(Debug, Clone, Serialize, TS)]
pub struct CommitPageData {
    pub project_id: String,
    /// Legacy label (`30` for `days=Infinity`, accepted gap 2).
    pub days: u32,
    pub commits: Vec<CommitLine>,
    /// One point per snapshot day, descending (golden `basic.30`).
    pub daily_counts: Vec<DailyCount>,
    pub pagination: Pagination,
    /// Distinct authors of the commits **of the window** (not just the
    /// page), sorted.
    pub authors: Vec<String>,
}

/// `data` of `/api/commits` (exact golden keys — NO `days`).
#[derive(Debug, Clone, Serialize, TS)]
pub struct GlobalCommitsData {
    pub commits: Vec<GlobalCommitLine>,
    pub pagination: Pagination,
    pub authors: Vec<String>,
}

/// One project commit line (exact golden keys: `insertions` /
/// `deletions` / `files_changed` = legacy raw shortstat, `hash` = 7
/// characters).
#[derive(Debug, Clone, Serialize, TS)]
pub struct CommitLine {
    /// Short sha (`%H[..7]`, legacy display parity).
    pub hash: String,
    pub author: String,
    /// Author date ISO 8601, original offset (`%aI` raw, literal).
    pub date: String,
    pub message: String,
    pub insertions: u64,
    pub deletions: u64,
    pub files_changed: u32,
}

/// Global commit line (the same + project identification).
#[derive(Debug, Clone, Serialize, TS)]
pub struct GlobalCommitLine {
    pub hash: String,
    pub author: String,
    pub date: String,
    pub message: String,
    pub insertions: u64,
    pub deletions: u64,
    pub files_changed: u32,
    /// **String** project id.
    pub project_id: String,
    pub project_name: String,
}

/// Count per snapshot day (exact golden keys).
#[derive(Debug, Clone, Serialize, TS)]
pub struct DailyCount {
    pub date: String,
    pub count: u64,
}

/// Legacy pagination (exact golden keys; `pages = ceil(total / limit)`,
/// `pages = 0` when `total = 0`).
#[derive(Debug, Clone, Serialize, TS)]
pub struct Pagination {
    pub page: u32,
    pub limit: u32,
    pub total: u64,
    pub pages: u32,
}

// ---------------------------------------------------------------------------
// Newer endpoints (SPEC-005) — outside the golden, free shape but fixed here
// ---------------------------------------------------------------------------

/// `data` of `POST /api/projects` — the **string** id used everywhere else.
#[derive(Debug, Clone, Serialize, TS)]
pub struct CreatedProject {
    pub id: String,
}

/// A project source, SPEC-007/008 contract shape:
/// `{ kind: "local", path }` or `{ kind: "github", owner, repo, ref }`.
/// The flat `path` field (SPEC-005 legacy, consumed by the UI) stays
/// exposed on [`ProjectInfo`]: for a GitHub source it carries the mirror
/// path in the cache.
#[derive(Debug, Clone, Serialize, TS)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ProjectSource {
    /// Local repository (absolute path).
    Local {
        /// Absolute path of the scanned repository.
        path: String,
    },
    /// Public GitHub repository tracked through a mirror (SPEC-008).
    Github {
        /// Owner.
        owner: String,
        /// Repository name.
        repo: String,
        /// Stored branch/tag/sha (resolved to a sha at every scan, logged
        /// in `scan_runs.head_sha`).
        #[serde(rename = "ref")]
        ref_: String,
    },
}

/// A project of `GET /api/projects` — list + statuses (SPEC-005). Unlike
/// the parity DTOs, this one exposes the full sha (`hash_full`).
#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProjectInfo {
    pub id: String,
    pub name: String,
    pub path: String,
    pub source_kind: String,
    /// The typed source (SPEC-007/008) — `local` or `github`.
    pub source: ProjectSource,
    /// SPEC-014: keep a local copy (bare mirror) for offline scans —
    /// opt-in, revocable (the copy is deleted). Default
    /// `false`: the ephemeral copy leaves nothing on disk.
    pub keep_offline: bool,
    pub status: String,
    pub error: Option<String>,
    pub timezone: String,
    pub blacklist: Vec<String>,
    pub tests_globs: Vec<String>,
    pub roadmap_globs: Vec<String>,
    pub color: Option<String>,
    pub legacy_id: Option<String>,
    pub imported_until: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub available: bool,
    pub has_readme: bool,
    /// HEAD sha at the last successful scan (7 characters).
    pub head_hash: Option<String>,
    /// Full HEAD sha at the last successful scan.
    pub hash_full: Option<String>,
    /// SPEC-021: `MAX(finished_at)` of successful scans (RFC 3339) — `null`
    /// if never scanned successfully (failures only, import included). The
    /// project list carries it with no per-project query
    /// ([`nexus_store::Store::projects_scan_overview`]).
    pub last_scanned_at: Option<String>,
}

/// `data` of `GET /api/snapshot` / `GET /api/snapshot/:id` — the 11 legacy
/// snapshot fields + identification.
#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SnapshotDetail {
    pub project_id: String,
    pub date: String,
    pub total_lines: u64,
    pub code_lines: u64,
    pub test_lines: u64,
    pub added: u64,
    pub deleted: u64,
    pub commit_count: u32,
    pub test_added: u64,
    pub test_deleted: u64,
    pub test_commits: u32,
    /// Short HEAD sha at scan time (7 characters).
    pub head_hash: String,
    /// Full HEAD sha at scan time.
    pub hash_full: String,
    pub created_at: String,
}

/// `data` of `GET /api/projects/:id/doc` — source markdown served as is.
#[derive(Debug, Clone, Serialize, TS)]
pub struct ProjectDoc {
    pub project_id: String,
    /// POSIX relative path actually served.
    pub path: String,
    /// Source content (UTF-8).
    pub content: String,
}

/// `data` of `POST /api/projects/:id/scan` (SPEC-023) — the job
/// acceptance, RETURNED BEFORE THE SCAN (202): the scan outcome no longer
/// lives in the HTTP response but in the SSE events (`scan.done`/`scan.failed`
/// carrying the same `projectId`).
#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ScanAccepted {
    pub project_id: String,
}

/// `data` of `POST /api/scan` (SPEC-023) — the projects for which a
/// job was TRIGGERED (202, immediate response). The `failed` field of the
/// synchronous shape is gone: each project's outcome is no longer
/// knowable when the response leaves — it arrives over SSE
/// (`scan.done`/`scan.failed`).
#[derive(Debug, Clone, Serialize, TS)]
pub struct ScanAllOutcome {
    /// Projects for which a scan was triggered (lock free at
    /// request time; a project already scanning is simply
    /// skipped — its running job continues).
    pub triggered: u64,
}

/// Effective settings (`GET /api/settings`): known values + defaults.
#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    /// Effective KV (defaults merged with the store, sorted keys).
    pub values: std::collections::BTreeMap<String, serde_json::Value>,
}

// ---------------------------------------------------------------------------
// Storage view (SPEC-014) — "the user always sees what is
// stored" (I8): path, size, date, delete button.
// ---------------------------------------------------------------------------

/// A persistent cache mirror (`GET /api/storage`).
#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct StorageMirror {
    pub owner: String,
    pub repo: String,
    /// Full disk path (`<cache>/mirrors/<owner>/<repo>.git`).
    pub path: String,
    /// Measured size (bytes, `du` equivalent).
    pub bytes: u64,
    /// Last fetch date (epoch seconds; 0 = never — mirror laid down
    /// by an earlier version).
    pub last_fetch_at: i64,
    /// The (string) ids of the projects using it.
    pub project_ids: Vec<String>,
}

/// `data` of `GET /api/storage`: the mirrors, the total usage, the state of
/// the ephemeral-copies folder (always empty outside an active scan —
/// SPEC-014 proof n°1) and the number of scans in flight.
#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct StorageView {
    pub mirrors: Vec<StorageMirror>,
    /// Σ of the mirror sizes.
    pub total_bytes: u64,
    /// Residual bytes under `tmp/` (zero outside a running scan; any
    /// remaining `scan-*` is purged at startup).
    pub tmp_bytes: u64,
    /// Number of residual `tmp/scan-*` folders.
    pub tmp_entries: usize,
    /// Scans in flight (`scan_runs.status = 'running'`).
    pub active_scans: i64,
}

/// `data` of `DELETE /api/storage/orphans` — purge of the residual
/// `tmp/scan-*` folders and the mirrors no project uses anymore.
#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct StoragePurge {
    pub removed_tmp: usize,
    pub removed_mirrors: usize,
    /// Freed bytes (before/after measurement).
    pub freed_bytes: u64,
}

/// `data` of `GET /api/github/repos/{owner}/{repo}` — the estimate
/// displayed BEFORE the first clone (SPEC-014): `size` (kilobytes) and
/// `default_branch` of the GitHub API repository object (REST docs,
/// "Repositories", required fields). `None` = the field is missing from
/// the response (partial stub).
#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GithubRepoInfo {
    pub size_kb: Option<u64>,
    pub default_branch: Option<String>,
}

/// A repository of the selector (SPEC-021) — the [`nexus_core::UserRepo`]
/// projection exposed to the UI. NO sensitive field: never a token, never
/// a URL with credentials.
#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GithubRepoSummary {
    /// Owner (`owner.login`).
    pub owner: String,
    /// Repository name.
    pub name: String,
    /// `true` if private (selector badge).
    pub private: bool,
    /// Default branch (ref field placeholder).
    pub default_branch: String,
    /// Last update date RFC 3339 (server sort `sort=updated`).
    pub updated_at: String,
    /// `true` if archived.
    pub archived: bool,
}

/// `data` of `GET /api/github/repos?page=N` (SPEC-022, extends SPEC-021) —
/// a page of 100 repositories visible to the installation, aggregated by
/// walking the installations sequentially. `total` is the sum of the
/// `total_count` of ALL installations (the "N of M
/// repositories" legend and the connected "M repositories" card display it);
/// `has_more` is `true` when the page is full or installations
/// remain — a "Load more" makes sense.
#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GithubRepoPage {
    pub repos: Vec<GithubRepoSummary>,
    /// Requested page number (1-based).
    pub page: u32,
    /// `true` when a next page makes sense (full page or
    /// remaining installations).
    pub has_more: bool,
    /// Sum of the `total_count` of all installations (SPEC-022,
    /// additive DTO).
    pub total: u64,
}

/// A folder of `GET /api/fs/list` (SPEC-021) — name + absolute path, nothing
/// else: never file content.
#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct DirEntryDto {
    pub name: String,
    pub path: String,
}

/// `data` of `GET /api/fs/list?path=` (SPEC-021) — ONE directory level of
/// the requested path (folders and links to a folder, case-insensitive
/// alphabetical order). `parent` is `null` at the root (`/`). A `path`
/// missing from the request = the home folder of the serve process.
#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct DirListing {
    /// The listed folder (normalized absolute path).
    pub path: String,
    /// The parent folder (`null` at the root).
    pub parent: Option<String>,
    /// The subfolders, sorted (alphabetical, case-insensitive).
    pub dirs: Vec<DirEntryDto>,
}

// ---------------------------------------------------------------------------
// GitHub auth (SPEC-009) — boolean state, NEVER the token value
// ---------------------------------------------------------------------------

/// `data` of `POST /api/auth/github/start` (SPEC-009): what the UI/CLI
/// displays — the verification link (clickable, never opened
/// automatically) and the user code. The `device_code` NEVER leaves
/// the server (session memory); no secret is carried here.
#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct DeviceFlowStart {
    /// The code to enter on the verification page (e.g. `WDJB-MJHT`).
    pub user_code: String,
    /// The URL where the code is entered (`https://github.com/login/device`).
    pub verification_uri: String,
    /// Lifetime of the device/user code (seconds, docs default 900).
    pub expires_in_seconds: u64,
    /// Minimal interval between two polls (seconds, docs default 5).
    pub interval_seconds: u64,
}

/// The status of one poll (`POST /api/auth/github/poll`, SPEC-009).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "lowercase")]
pub enum DeviceFlowStatus {
    /// `authorization_pending` — re-poll after `intervalSeconds`.
    Pending,
    /// Token received and stored in the keyring — the UI shows "connected".
    Authorized,
    /// `access_denied` — the user cancelled on the GitHub side.
    Denied,
    /// `expired_token` or `expires_in` deadline reached — the message
    /// carries "expired", start a new flow.
    Expired,
    /// Protocol error (`device_flow_disabled`,
    /// `incorrect_client_credentials`…) quoted in `message`.
    Error,
}

/// `data` of `POST /api/auth/github/poll` (SPEC-009): the outcome of ONE
/// poll step. The token NEVER appears in this response — the
/// server writes it straight to the keyring (failure = explicit error).
#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct DeviceFlowPoll {
    /// The step's outcome.
    pub status: DeviceFlowStatus,
    /// The current interval (seconds) — grows by +5 s cumulated on each
    /// `slow_down`; the UI waits this long before the next poll.
    pub interval_seconds: u64,
    /// The granted scopes (e.g. `repo`) — set on `authorized`
    /// (display "connected (scope repo)" without ever showing the token).
    pub scope: Option<String>,
    /// Human-readable detail on `expired` ("expired") and `error` (GitHub
    /// code); `None` otherwise.
    pub message: Option<String>,
}

/// `data` of `GET /api/auth/github` (SPEC-022, extends SPEC-009):
/// `{present, login, installed}` — connected ≠ installed. `installed` is
/// derived from a `GET /user/installations` (non-empty page 1), done ONLY
/// when a bundle exists (`null` without a bundle). The bundle value never
/// leaves the keyring (`nexus doctor` shows the same information:
/// `github token: present|absent`). `legacyRemoved` carries the
/// announcement line of the "Storage" contract: the legacy non-JSON OAuth
/// token of SPEC-009 was purged at startup — the UI says so under the
/// disconnected card, until reconnecting.
#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GithubAuthStatus {
    /// `true` = a valid bundle exists in the keyring.
    pub present: bool,
    /// The bundle's GitHub login (`GET /user`, read at connection) —
    /// `null` without a bundle.
    pub login: Option<String>,
    /// Is the App installed on at least one account? `null` without
    /// a bundle (the probe never goes out without a token).
    pub installed: Option<bool>,
    /// `true` = the legacy SPEC-009 OAuth token (raw non-JSON value)
    /// was detected and purged — announcement line under the
    /// disconnected card, until reconnecting.
    pub legacy_removed: bool,
}
