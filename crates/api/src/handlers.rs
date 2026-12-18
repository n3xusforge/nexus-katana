//! HTTP handlers — the response shapes are those of the goldens
//! (`tests/parity/golden/*.json`, SPEC-002): see [`crate::dto`] for the
//! key details.
//!
//! Aggregate semantics (SPEC-003, inherited from the goldens):
//!
//! - **stock** (`totalLines`, `codeLines`, `testLines`) = last snapshot
//!   of the window, never a sum;
//! - **flows** (`added`, `deleted`, `testAdded`, `testDeleted`, `commits`) =
//!   sum of the snapshots of the window;
//! - `activity` and `history` list only the days **with a snapshot**
//!   (no zero-fill);
//! - `days=Infinity`: data = the whole history (accepted gap 2 not
//!   reproduced), `days` label = `null` (summary/activity) or `30`
//!   (loc/commits — legacy label);
//! - commit filters `q`/`author` (substrings **case-insensitive**
//!   over the message / author) and `project` (global endpoint, internal id
//!   or `legacy_id`): AFTER the `days` window, BEFORE pagination — `total`
//!   and `pagination.pages` carry the filtered set, `authors` and
//!   `daily_counts` stay unfiltered.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response, Sse};
use chrono::{DateTime, FixedOffset, NaiveDate};
use chrono_tz::Tz;
use sha2::Digest;
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

use nexus_core::sources::github::{GithubApi, GithubError, GithubSource};
use nexus_store::Store;
use nexus_store::line_stats::CommitLineRow;
use nexus_store::models::{NewProject, ProjectRow, ProjectStatus, SnapshotRow, SourceKind};

use crate::dto::{
    ActivityData, ActivityDay, CommitLine, CommitPageData, CreatedProject, DailyCount, DirEntryDto,
    DirListing, GithubRepoInfo, GithubRepoPage, GithubRepoSummary, GlobalCommitLine,
    GlobalCommitsData, LocData, LocPoint, Pagination, ProjectDoc, ProjectInfo, ProjectSource,
    ProjectSummary, RoadmapSummary, ScanAccepted, ScanAllOutcome, Settings, SnapshotDetail,
    StorageMirror, StoragePurge, StorageView, SummaryData, Totals,
};
use crate::error::{ApiError, ApiOk, ApiResult};
use crate::jobs::RunOpening;
use crate::query::{Window, iso_day, today_in};
use crate::scan::{now_fixed, rfc3339_now};
use crate::server::{AppState, UiSource};
use crate::settings::{self, GithubSettings};

/// Reference timezone of the global endpoints (legacy `SNAPSHOT_TIMEZONE`
/// inheritance; each project carries its own for per-project endpoints).
const GLOBAL_TZ: &str = "Europe/Paris";

fn global_tz() -> Tz {
    GLOBAL_TZ.parse().expect("Europe/Paris is valid IANA")
}

fn now() -> DateTime<FixedOffset> {
    now_fixed()
}

fn query_str<'a>(params: &'a Query<BTreeMap<String, String>>, key: &str) -> Option<&'a str> {
    params.get(key).map(String::as_str)
}

fn project_id(raw: &str) -> Result<i64, ApiError> {
    raw.parse::<i64>()
        .map_err(|_| ApiError::not_found(format!("project {raw:?} not found")))
}

async fn project_or_404(store: &Store, id: i64) -> Result<ProjectRow, ApiError> {
    store
        .get_project(id)
        .await
        .map_err(ApiError::from_store)?
        .ok_or_else(|| ApiError::not_found(format!("project {id} not found")))
}

/// Project ids are **strings** across the whole API (the harness
/// tokenizes them on the JSON side, each side resolves with its own mapping).
fn id_string(project: &ProjectRow) -> String {
    project.id.to_string()
}

fn short_hash(full: &str) -> String {
    full.chars().take(7).collect()
}

fn has_readme(project: &ProjectRow) -> bool {
    // SPEC-014: a GitHub source keeps no tree on disk (ephemeral copy) —
    // the README is judged at the next scan via the project view, not
    // here; never a disk read on an empty path.
    if project.source_kind().is_ok_and(|kind| kind.is_github()) {
        return false;
    }
    std::path::Path::new(&project.path)
        .join("README.md")
        .is_file()
}

/// "Scan numbers are usable" (SPEC-024 §3 — the rule of the
/// `available` field, same boolean shape, widened rule): `ok`, or
/// `running` (THE change — no more N/A during a scan), or an
/// existing snapshot (failure with an old snapshot: the numbers of the
/// last successful scan are served and displayed). `false` stays reserved for
/// the absence of ANY data: never scanned, failure without a snapshot.
/// `has_snapshot` comes from the caller (the last snapshot is already read
/// on these paths — no new request).
fn available(project: &ProjectRow, has_snapshot: bool) -> bool {
    matches!(
        project.status(),
        Ok(ProjectStatus::Ok) | Ok(ProjectStatus::Running)
    ) || has_snapshot
}

/// A readable roadmap file: effective globs = the project's
/// `roadmap_globs`, else `ROADMAP.md` at the root (legacy auto-detection,
/// visible in the golden `roadmap-shapes.30.json` for a project without
/// `roadmapPath`).
pub(crate) fn roadmap_files(
    project: &ProjectRow,
    cancel: &nexus_core::git::CancelFlag,
) -> Vec<String> {
    // GitHub source: no tree on disk to list (SPEC-014) — the
    // roadmap aggregates of the summary stay a local-source affair.
    if project.source_kind().is_ok_and(|kind| kind.is_github()) {
        return Vec::new();
    }
    let globs = if project.roadmap_globs.0.is_empty() {
        vec!["ROADMAP.md".to_string()]
    } else {
        project.roadmap_globs.0.clone()
    };
    let globset = nexus_core::glob::GlobSet::new(&globs);
    // SPEC-029: the call is born inside the server's cancellation scope —
    // a stop during the blocking kills the process with its group.
    // SPEC-065: `--stage` + the single mode predicate — a 120000
    // (symlink) roadmap entry is not a readable roadmap file, exactly
    // like the scan's own file list.
    let listed = nexus_core::git::scoped_cancel(cancel, || {
        nexus_core::git::run(
            std::path::Path::new(&project.path),
            &["ls-files", "-z", "--stage"],
            nexus_core::git::DEFAULT_TIMEOUT,
        )
    });
    let paths: Vec<String> = listed.map_or_else(
        |_| Vec::new(),
        |out| {
            nexus_core::git::parse_ls_files_stage(&out.stdout)
                .entries
                .into_iter()
                .filter(|entry| nexus_core::git::is_regular_file(entry.mode))
                .map(|entry| entry.path)
                .collect()
        },
    );
    let mut files: Vec<String> = paths
        .into_iter()
        .filter(|path| globset.is_match(path))
        .collect();
    files.sort();
    files
}

/// Roadmap aggregate of the golden (`roadmap-shapes.30.json`):
/// `{completionPercent, doneTasks, rawContent, totalTasks}` — `rawContent`
/// is true when no roadmap file has a literal checkbox.
/// `files` comes from the index-git cache ([`crate::server::AppState::
/// roadmap_files_cached`], SPEC-013) — same `git ls-files` oracle, zero
/// redundant subprocesses.
fn roadmap_summary(project: &ProjectRow, files: &[String]) -> Option<RoadmapSummary> {
    if files.is_empty() {
        return None;
    }
    let mut done_tasks = 0_u32;
    let mut total_tasks = 0_u32;
    let mut has_checkboxes = false;
    let root = std::path::Path::new(&project.path);
    let mut guard = nexus_core::loc::AncestorGuard::new();
    for file in files {
        // SPEC-065: the same regular-file + ancestor + ceiling guard as
        // the scan (a roadmap replaced on disk by a symlink, or under a
        // symlinked directory, is never read).
        let Ok(content) = guard.check(root, file).and_then(|()| {
            nexus_core::loc::read_regular_text(
                &root.join(file),
                nexus_core::scan::DEFAULT_MAX_BLOB_BYTES,
            )
        }) else {
            continue;
        };
        let doc = nexus_core::roadmap::parse(&content);
        if doc.raw.is_none() {
            has_checkboxes = true;
        }
        for section in &doc.sections {
            done_tasks += section.done;
            total_tasks += section.done + section.todo;
        }
    }
    let percent = if total_tasks == 0 {
        0
    } else {
        // Legacy Math.round (half toward +∞; positive values only).
        ((f64::from(done_tasks) * 100.0) / f64::from(total_tasks)).round() as u8
    };
    Some(RoadmapSummary {
        completion_percent: percent,
        done_tasks,
        raw_content: !has_checkboxes,
        total_tasks,
    })
}

/// Window of a per-project endpoint (in the project's timezone).
fn project_window(
    project: &ProjectRow,
    at: DateTime<FixedOffset>,
    days: Option<&str>,
) -> Result<Window, ApiError> {
    let tz: Tz = project
        .timezone
        .parse()
        .map_err(|_| ApiError::internal("project timezone"))?;
    Window::parse_days(days, today_in(tz, at))
}

/// Aggregates of a list of snapshots (sorted ASC): stock = last day of
/// the window, flows = sum.
fn totals_of(rows: &[&SnapshotRow]) -> Totals {
    let mut totals = Totals {
        total_lines: 0,
        code_lines: 0,
        test_lines: 0,
        added: 0,
        deleted: 0,
        test_added: 0,
        test_deleted: 0,
        commits: 0,
    };
    if let Some(last) = rows.last() {
        totals.total_lines = last.total_lines.max(0) as u64;
        totals.code_lines = last.code.max(0) as u64;
        totals.test_lines = last.tests.max(0) as u64;
    }
    for row in rows {
        totals.added += row.added.max(0) as u64;
        totals.deleted += row.deleted.max(0) as u64;
        totals.test_added += row.test_added.max(0) as u64;
        totals.test_deleted += row.test_deleted.max(0) as u64;
        totals.commits += row.commits.max(0) as u64;
    }
    totals
}

async fn project_history(store: &Store, project_id: i64) -> Result<Vec<SnapshotRow>, ApiError> {
    store
        .snapshots_history(project_id)
        .await
        .map_err(ApiError::from_store)
}

// ---------------------------------------------------------------------------
// GET /api/summary
// ---------------------------------------------------------------------------

pub async fn summary(
    State(state): State<AppState>,
    params: Query<BTreeMap<String, String>>,
) -> ApiResult<SummaryData> {
    let tz = global_tz();
    let window = Window::parse_days(query_str(&params, "days"), today_in(tz, now()))?;
    let mut projects = state
        .store
        .list_projects()
        .await
        .map_err(ApiError::from_store)?;
    projects.sort_by_key(|project| project.id);

    let mut totals = Totals {
        total_lines: 0,
        code_lines: 0,
        test_lines: 0,
        added: 0,
        deleted: 0,
        test_added: 0,
        test_deleted: 0,
        commits: 0,
    };
    let mut summaries = Vec::with_capacity(projects.len());
    for project in &projects {
        let history = project_history(&state.store, project.id).await?;
        let in_window: Vec<&SnapshotRow> = history
            .iter()
            .filter(|row| window.contains(&row.date))
            .collect();
        let project_totals = totals_of(&in_window);
        totals.total_lines += project_totals.total_lines;
        totals.code_lines += project_totals.code_lines;
        totals.test_lines += project_totals.test_lines;
        totals.added += project_totals.added;
        totals.deleted += project_totals.deleted;
        totals.test_added += project_totals.test_added;
        totals.test_deleted += project_totals.test_deleted;
        totals.commits += project_totals.commits;
        // SPEC-013: the roadmap file list goes through the index-git
        // cache (a single `git ls-files` per index change) —
        // the aggregate stays identical (golden roadmap-shapes).
        let roadmap_files = state.roadmap_files_cached(project);
        summaries.push(ProjectSummary {
            id: id_string(project),
            name: project.name.clone(),
            path: project.path.clone(),
            // SPEC-024: `ok || running || a snapshot exists` —
            // the history read just above already tells whether one exists.
            available: available(project, !history.is_empty()),
            has_readme: has_readme(project),
            total_lines: project_totals.total_lines,
            code_lines: project_totals.code_lines,
            test_lines: project_totals.test_lines,
            added: project_totals.added,
            deleted: project_totals.deleted,
            test_added: project_totals.test_added,
            test_deleted: project_totals.test_deleted,
            commits: project_totals.commits,
            roadmap: roadmap_summary(project, &roadmap_files),
        });
    }
    Ok(ApiOk::new(SummaryData {
        totals,
        projects: summaries,
        days: window.requested,
    }))
}

// ---------------------------------------------------------------------------
// GET /api/dashboard/activity
// ---------------------------------------------------------------------------

pub async fn activity(
    State(state): State<AppState>,
    params: Query<BTreeMap<String, String>>,
) -> ApiResult<ActivityData> {
    let tz = global_tz();
    let window = Window::parse_days(query_str(&params, "days"), today_in(tz, now()))?;
    let projects = state
        .store
        .list_projects()
        .await
        .map_err(ApiError::from_store)?;
    let mut daily: BTreeMap<String, (u64, u64, u64)> = BTreeMap::new();
    for project in &projects {
        let history = project_history(&state.store, project.id).await?;
        for row in history.iter().filter(|row| window.contains(&row.date)) {
            let entry = daily.entry(row.date.clone()).or_insert((0, 0, 0));
            entry.0 += row.added.max(0) as u64;
            entry.1 += row.deleted.max(0) as u64;
            entry.2 += row.commits.max(0) as u64;
        }
    }
    let daily = daily
        .into_iter()
        .map(|(date, (added, deleted, commits))| ActivityDay {
            date,
            added,
            deleted,
            commits,
        })
        .collect();
    Ok(ApiOk::new(ActivityData {
        days: window.requested,
        daily,
    }))
}

// ---------------------------------------------------------------------------
// GET /api/projects/:id/loc
// ---------------------------------------------------------------------------

pub async fn project_loc(
    State(state): State<AppState>,
    Path(id): Path<String>,
    params: Query<BTreeMap<String, String>>,
) -> ApiResult<LocData> {
    let project = project_or_404(&state.store, project_id(&id)?).await?;
    let window = project_window(&project, now(), query_str(&params, "days"))?;
    let history = project_history(&state.store, project.id).await?;
    let history: Vec<LocPoint> = history
        .iter()
        .filter(|row| window.contains(&row.date))
        .map(|row| LocPoint {
            date: row.date.clone(),
            total_lines: row.total_lines.max(0) as u64,
            code_lines: row.code.max(0) as u64,
            test_lines: row.tests.max(0) as u64,
            added: row.added.max(0) as u64,
            deleted: row.deleted.max(0) as u64,
            test_added: row.test_added.max(0) as u64,
            test_deleted: row.test_deleted.max(0) as u64,
        })
        .collect();
    Ok(ApiOk::new(LocData {
        project_id: id_string(&project),
        days: window.legacy_label(),
        history,
    }))
}

// ---------------------------------------------------------------------------
// GET /api/projects/:id/commits
// ---------------------------------------------------------------------------

fn commit_line(row: &CommitLineRow) -> CommitLine {
    CommitLine {
        hash: short_hash(&row.hash),
        author: row.author.clone().unwrap_or_default(),
        date: row.date.clone(),
        message: row.message.clone(),
        insertions: row.raw_insertions.max(0) as u64,
        deletions: row.raw_deletions.max(0) as u64,
        files_changed: u32::try_from(row.raw_files_changed.max(0)).unwrap_or(u32::MAX),
    }
}

/// Legacy filters of the commits endpoints (`q`, `author`): sub-strings
/// **case-insensitive** over the message (`c.message.toLowerCase().includes(
/// q.toLowerCase())`) and over the author. The old API applies them AFTER the
/// `days` window and BEFORE pagination — so `total` and `pagination.pages`
/// carry the filtered set, while `authors` (distinct list,
/// all times combined) and `daily_counts` (project endpoint, read
/// separately) stay unfiltered.
///
/// SPEC-047 — a single extension, shared by the TWO endpoints (same
/// code path, consequence accepted and documented in the spec): a
/// query of SEVEN hexadecimal characters or more (case-insensitive)
/// ALSO matches the commits whose full hash starts with this
/// prefix — `q` = message OR hash prefix. The text filter of the
/// project page (`CommitFilters`) therefore inherits the hash capability.
/// Below 7 characters, or with a non-hexadecimal character, the
/// query stays a message substring only (legacy behavior
/// unchanged); the explicit `author` parameter keeps its AND semantics.
fn matches_commit_filters(row: &CommitLineRow, q: Option<&str>, author: Option<&str>) -> bool {
    let message_matches = q.is_none_or(|q| {
        let lowered = q.to_lowercase();
        let message = row.message.to_lowercase().contains(&lowered);
        // The hash is stored COMPLETE (`short_hash` only revokes
        // the DTO display): the prefix is tested on the raw column.
        let hash = is_hash_prefix(&lowered) && row.hash.to_lowercase().starts_with(&lowered);
        message || hash
    });
    let author_matches = author.is_none_or(|wanted| {
        row.author
            .as_deref()
            .unwrap_or_default()
            .to_lowercase()
            .contains(&wanted.to_lowercase())
    });
    message_matches && author_matches
}

/// SPEC-047: a query is a "hash prefix" candidate when it
/// carries SEVEN hexadecimal characters or more (the canonical git short
/// hash is 7 — shorter, collision risk makes it plain text).
/// Case has already been lowered by the caller.
fn is_hash_prefix(lowered: &str) -> bool {
    lowered.len() >= 7 && lowered.chars().all(|c| c.is_ascii_hexdigit())
}

/// Legacy pagination over an already-sorted list (date DESC).
fn paginate<'a, T>(items: &'a [T], page: &crate::query::PageParams) -> &'a [T] {
    let start = (u64::from(page.page) - 1) * u64::from(page.limit);
    if start > items.len() as u64 {
        return &[];
    }
    let start = start as usize;
    let end = start.saturating_add(page.limit as usize);
    &items[start..end.min(items.len())]
}

pub async fn project_commits(
    State(state): State<AppState>,
    Path(id): Path<String>,
    params: Query<BTreeMap<String, String>>,
) -> ApiResult<CommitPageData> {
    let project = project_or_404(&state.store, project_id(&id)?).await?;
    let window = project_window(&project, now(), query_str(&params, "days"))?;
    let page =
        crate::query::PageParams::parse(query_str(&params, "page"), query_str(&params, "limit"))?;
    let q = query_str(&params, "q");
    let author = query_str(&params, "author");

    let rows = state
        .store
        .commits_with_line_stats(project.id)
        .await
        .map_err(ApiError::from_store)?;
    // Window = SNAPSHOT day (`snapshot_day`, legacy semantics:
    // membership in the carrying snapshot — an old commit attached to a
    // recent snapshot falls inside the snapshot's window). The display and the
    // sort stay on the author date. The `q`/`author` filters (legacy)
    // apply in the same pass, before pagination.
    let in_window: Vec<&CommitLineRow> = rows
        .iter()
        .filter(|row| window.contains(&row.snapshot_day))
        .filter(|row| matches_commit_filters(row, q, author))
        .collect();

    // daily_counts: one point per day with a snapshot, descending (golden).
    let history = project_history(&state.store, project.id).await?;
    let mut daily_counts: Vec<DailyCount> = history
        .iter()
        .filter(|row| window.contains(&row.date))
        .map(|row| DailyCount {
            date: row.date.clone(),
            count: row.commits.max(0) as u64,
        })
        .collect();
    daily_counts.reverse(); // history ASC → descending

    // Distinct authors of the project, **all times combined** (golden
    // `basic.1`: window without commit but `authors` filled) — the old
    // API does not scope this list to the window.
    let authors = state
        .store
        .distinct_authors(Some(project.id))
        .await
        .map_err(ApiError::from_store)?;

    let total = in_window.len() as u64;
    let commits: Vec<CommitLine> = paginate(&in_window, &page)
        .iter()
        .map(|row| commit_line(row))
        .collect();

    Ok(ApiOk::new(CommitPageData {
        project_id: id_string(&project),
        days: window.legacy_label(),
        commits,
        daily_counts,
        pagination: Pagination {
            page: page.page,
            limit: page.limit,
            total,
            pages: page.pages(total),
        },
        authors,
    }))
}

// ---------------------------------------------------------------------------
// GET /api/commits (all projects)
// ---------------------------------------------------------------------------

pub async fn global_commits(
    State(state): State<AppState>,
    params: Query<BTreeMap<String, String>>,
) -> ApiResult<GlobalCommitsData> {
    let tz = global_tz();
    let window = Window::parse_days(query_str(&params, "days"), today_in(tz, now()))?;
    let page =
        crate::query::PageParams::parse(query_str(&params, "page"), query_str(&params, "limit"))?;
    let q = query_str(&params, "q");
    let author = query_str(&params, "author");

    let rows = state
        .store
        .all_commits_with_line_stats()
        .await
        .map_err(ApiError::from_store)?;
    let projects = state
        .store
        .list_projects()
        .await
        .map_err(ApiError::from_store)?;
    let names: BTreeMap<i64, String> = projects
        .iter()
        .map(|project| (project.id, project.name.clone()))
        .collect();

    // `project=` filter (read by the old API): internal id (digits) or
    // `legacy_id` (`project_N`, contract compatibility). An identifier
    // with no match is NOT an error — the filtered list is
    // simply empty, legacy semantics of a filter with no match; outer
    // `None` = parameter absent, no filtering.
    let project_filter: Option<Option<i64>> = match query_str(&params, "project") {
        None => None,
        Some(raw) => {
            let resolved = match raw.parse::<i64>() {
                Ok(internal) => Some(internal),
                Err(_) => state
                    .store
                    .find_project_by_legacy_id(raw)
                    .await
                    .map_err(ApiError::from_store)?
                    .map(|project| project.id),
            };
            Some(resolved)
        }
    };
    let in_project = |row: &CommitLineRow| match project_filter {
        None => true,
        Some(None) => false,
        Some(Some(id)) => row.project_id == id,
    };

    // Window = snapshot day (`snapshot_day`), like the per-project
    // endpoints; the sort stays on the author date.
    let mut in_window: Vec<&CommitLineRow> = rows
        .iter()
        .filter(|row| window.contains(&row.snapshot_day) && in_project(row))
        .filter(|row| matches_commit_filters(row, q, author))
        .collect();
    // Date DESC, ties broken by project **insertion order** (golden
    // `all-projects.30`: basic(1) before renames(11) at the same hour;
    // golden `roadmap-shapes.30`: sections(1), brut(2), [X](3) at the same
    // hour — the alphabetical order of the names does not fit, the insertion
    // order does).
    in_window.sort_by(|a, b| {
        let a_key = chrono::DateTime::parse_from_rfc3339(&a.date).ok();
        let b_key = chrono::DateTime::parse_from_rfc3339(&b.date).ok();
        b_key
            .cmp(&a_key)
            .then_with(|| a.project_id.cmp(&b.project_id))
    });

    // Distinct authors, all times and all projects combined (golden
    // `merge-commit.1`: the list is not scoped to the window).
    let authors = state
        .store
        .distinct_authors(None)
        .await
        .map_err(ApiError::from_store)?;

    let total = in_window.len() as u64;
    let commits: Vec<GlobalCommitLine> = paginate(&in_window, &page)
        .iter()
        .map(|row| GlobalCommitLine {
            project_id: row.project_id.to_string(),
            project_name: names.get(&row.project_id).cloned().unwrap_or_default(),
            hash: short_hash(&row.hash),
            author: row.author.clone().unwrap_or_default(),
            date: row.date.clone(),
            message: row.message.clone(),
            insertions: row.raw_insertions.max(0) as u64,
            deletions: row.raw_deletions.max(0) as u64,
            files_changed: u32::try_from(row.raw_files_changed.max(0)).unwrap_or(u32::MAX),
        })
        .collect();

    Ok(ApiOk::new(GlobalCommitsData {
        commits,
        pagination: Pagination {
            page: page.page,
            limit: page.limit,
            total,
            pages: page.pages(total),
        },
        authors,
    }))
}

// ---------------------------------------------------------------------------
// GET /api/export/csv — ACTIVITY per window, one row per project
// (SPEC-052 replaces the per-window stock of SPEC-046), and THE
// shared desktop function (SPEC-043: a single byte path)
// ---------------------------------------------------------------------------

/// The EXACT header of the activity CSV (SPEC-052, replaces SPEC-046) —
/// nineteen columns, in this order: the name, then for each of the five
/// `1d/3d/7d/30d/all` windows the FLOWS (`commits_W` = Σ `commits`,
/// `plus_W` = Σ `added`, `minus_W` = Σ `deleted` of the snapshots of the
/// window, values WITHOUT sign — the sign lives in the COLUMN name), then
/// the current state read ONCE (`loc`, `tests`, `code_share`). Machine
/// identifiers, out of i18n.
pub const CSV_PROJECTS_HEADER: &str = "project,commits_1d,commits_3d,commits_7d,commits_30d,commits_all,plus_1d,plus_3d,plus_7d,plus_30d,plus_all,minus_1d,minus_3d,minus_7d,minus_30d,minus_all,loc,tests,code_share";

/// The params of a CSV export query (`/api/export/csv`), parsed and
/// validated — the shared input shape HTTP/desktop (SPEC-043). Since
/// SPEC-046 the export accepts NO parameter at all (`type`, `days`,
/// `project` of the old format gone): all that remains of parsing is the
/// refusal of non-empty queries and the clock of the windows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExportCsvQuery {
    /// "Today" in the global timezone — the SAME clock as the periods
    /// of the dashboard (`/api/summary`): base of the CSV `1d/3d/7d/30d/all`
    /// windows and date of the desktop dialog default file name.
    pub today: NaiveDate,
}

impl ExportCsvQuery {
    /// The file name proposed by the desktop save dialog
    /// (SPEC-046): `nexus-katana-projects-<YYYY-MM-DD>.csv` — the date is
    /// `today` ("today" in the global timezone), the same clock as the
    /// windows of the CSV itself.
    pub fn default_file_name(&self) -> String {
        format!("nexus-katana-projects-{}.csv", iso_day(self.today))
    }
}

/// Parse the query of a CSV export — THE shared parsing (contract 1,
/// SPEC-043): the HTTP handler and the desktop command BOTH go through
/// here. Since SPEC-046 the query must be EMPTY: any non-empty query is
/// refused nominatively, citing the refused key(s) — 400 on the HTTP side
/// (the old `?type=stats&days=30` links/bookmarks fail LOUDLY instead
/// of silently changing meaning), Err without opening any dialog on the
/// desktop side.
pub fn parse_export_csv_query(
    params: &BTreeMap<String, String>,
) -> Result<ExportCsvQuery, ApiError> {
    if !params.is_empty() {
        let keys: Vec<String> = params.keys().map(|key| format!("{key:?}")).collect();
        return Err(ApiError::bad_request(format!(
            "unknown parameter{} {} (the CSV export takes no parameters)",
            if keys.len() == 1 { "" } else { "s" },
            keys.join(", ")
        )));
    }
    Ok(ExportCsvQuery {
        today: today_in(global_tz(), now()),
    })
}

/// The five windows of the activity CSV (`1d/3d/7d/30d/all`), relative to
/// `today` — [`Window::days`], the SAME semantics as the periods of the
/// dashboard; `all` = the whole history (the `parse_days("all")` shape:
/// no lower bound, bounded to today).
fn synthesis_windows(today: NaiveDate) -> [(&'static str, Window); 5] {
    [
        ("1d", Window::days(1, today)),
        ("3d", Window::days(3, today)),
        ("7d", Window::days(7, today)),
        ("30d", Window::days(30, today)),
        (
            "all",
            Window {
                first: None,
                last: today,
                requested: None,
            },
        ),
    ]
}

/// The stock of a window: the LAST snapshot INSIDE the window (the
/// `totals_of` rule of the dashboard: stock = last day of the window, never
/// a sum) over a history sorted ASC. `None` when the window has no
/// snapshot. SPEC-052: only used to read the CURRENT state (the stock
/// of the `all` window = the last snapshot of the whole history) — the
/// window columns of the CSV carry FLOWS, not stocks.
fn window_stock<'a>(window: &Window, history: &'a [SnapshotRow]) -> Option<&'a SnapshotRow> {
    history.iter().rev().find(|row| window.contains(&row.date))
}

/// The flows of a window: Σ `commits`/`added`/`deleted` of the snapshots
/// INSIDE the window (the SAME semantics as the flows of the dashboard:
/// `totals_of`, sum over days — NOT the `commits` table, no
/// counting per author date). Raw values ≥ 0 (`max(0)`, NEVER
/// signed): the sign lives in the `plus_`/`minus_` column name, the
/// cell stays parseable by a spreadsheet as is. A window without
/// a snapshot sums to 0: zero activity is DATA — emptiness is
/// reserved for projects with NO snapshot at all (SPEC-052 rule).
fn window_flux(window: &Window, history: &[SnapshotRow]) -> (u64, u64, u64) {
    let mut flux = (0_u64, 0_u64, 0_u64);
    for row in history {
        if window.contains(&row.date) {
            flux.0 += row.commits.max(0) as u64;
            flux.1 += row.added.max(0) as u64;
            flux.2 += row.deleted.max(0) as u64;
        }
    }
    flux
}

/// The share of code in code+tests, as a percentage rounded HALF UP
/// (0–100, no decimals, the `%` suffix is added by the caller)
/// — `None` (empty cell) when the denominator is zero. Exact integer
/// arithmetic: `(200·code + denom) / (2·denom)` = `⌊100·code/denom +
/// ½⌋`, the result of the `f64::round` rounding (half toward +∞) on this
/// domain, without its floating-point imprecision.
fn code_share_percent(code: u64, tests: u64) -> Option<u32> {
    let denom = code.checked_add(tests)?;
    if denom == 0 {
        return None;
    }
    let pct = (u128::from(code) * 200 + u128::from(denom)) / (u128::from(denom) * 2);
    // code ≤ denom ⇒ pct ≤ 100: the conversion cannot fail.
    Some(u32::try_from(pct).unwrap_or(100))
}

/// A CSV cell quoted at the strict RFC 4180 minimum: quoted ONLY if
/// it contains a comma, a quote or a newline, quotes
/// doubled inside. Numeric cells never go through
/// here; it is the project names (free-form) that may need it —
/// the old format did not quote: legacy default fixed by the SPEC-046
/// contract.
fn csv_field(raw: &str) -> String {
    if raw.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", raw.replace('"', "\"\""))
    } else {
        raw.to_owned()
    }
}

/// The CSV row of ONE project: the name, the flows of the five windows
/// (`commits_W`/`plus_W`/`minus_W`, unsigned), the current state read ONCE
/// (`loc`/`tests`/`code_share` of the last snapshot of the whole history —
/// the stock of the `all` window, nested windows) — the pure function
/// behind [`export_csv_bytes`] (testable without a store, SPEC-052).
///
/// 0/empty rule: a project with NO snapshot at all writes the name alone, all
/// the cells empty (an absent is not a zero, "—" coherence of the
/// dashboard); a scanned project writes ZEROS on any window without
/// a snapshot (zero activity is DATA — a project whose last
/// scan is 40 days old carries zeros on `1d..30d` and its total
/// activity on `all`). `code_share` keeps the SPEC-046 rule: half-up
/// rounding, `%` suffix, empty if the denominator is zero.
fn csv_activity_row(
    name: &str,
    windows: &[(&'static str, Window); 5],
    history: &[SnapshotRow],
) -> String {
    let mut cells: Vec<String> = Vec::with_capacity(19);
    cells.push(csv_field(name));
    if history.is_empty() {
        // With NO snapshot at all: eighteen empty cells behind the name.
        cells.extend(std::iter::repeat_n(String::new(), 18));
        return cells.join(",");
    }
    // The flows of EACH window are summed once: the three measures
    // (commits, plus, minus) share the SAME pass.
    let fluxes: [(u64, u64, u64); 5] = windows
        .each_ref()
        .map(|(_, window)| window_flux(window, history));
    for (commits, _, _) in &fluxes {
        cells.push(commits.to_string());
    }
    for (_, plus, _) in &fluxes {
        cells.push(plus.to_string());
    }
    for (_, _, minus) in &fluxes {
        cells.push(minus.to_string());
    }
    // The current state, read ONCE: the LAST snapshot of the whole
    // history — loc, tests and share share the SAME snapshot.
    match window_stock(&windows[4].1, history) {
        Some(row) => {
            cells.push((row.total_lines.max(0) as u64).to_string());
            cells.push((row.tests.max(0) as u64).to_string());
            let share = code_share_percent(row.code.max(0) as u64, row.tests.max(0) as u64);
            cells.push(share.map_or_else(String::new, |pct| format!("{pct}%")));
        }
        // History present but no snapshot readable as a state (dates
        // outside the window): the three state cells stay empty.
        None => cells.extend(std::iter::repeat_n(String::new(), 3)),
    }
    cells.join(",")
}

/// The CSV bytes of the activity export — THE shared function (contract 1,
/// SPEC-043; format and semantics SPEC-052 which REPLACES the per-window
/// stock of SPEC-046). Same inputs as the HTTP handler (query
/// params and store), same output: shared parsing (empty query only), ONE
/// row per project for ALL projects in ascending id order
/// (the same as `/api/summary`), `1d/3d/7d/30d/all` windows relative to
/// today in the global timezone, `commits_W`/`plus_W`/`minus_W` = Σ
/// `commits`/`added`/`deleted` of the snapshots of the window (the
/// dashboard `totals_of` snapshot_day semantics, NOT the `commits` table),
/// values WITHOUT sign, `loc`/`tests`/`code_share` = current state of the
/// LAST snapshot of the whole history read ONCE, "0" for zero activity,
/// empties reserved for projects with NO snapshot at all, minimal RFC
/// 4180 quoting, FINAL newline present. The HTTP response and the desktop
/// file come out of this single function: same bytes to both carriers.
pub async fn export_csv_bytes(
    store: &Store,
    params: &BTreeMap<String, String>,
) -> Result<String, ApiError> {
    let parsed = parse_export_csv_query(params)?;
    let windows = synthesis_windows(parsed.today);
    let mut projects = store.list_projects().await.map_err(ApiError::from_store)?;
    projects.sort_by_key(|project| project.id);

    let mut lines: Vec<String> = vec![CSV_PROJECTS_HEADER.to_owned()];
    for project in &projects {
        let history = project_history(store, project.id).await?;
        lines.push(csv_activity_row(&project.name, &windows, &history));
    }
    // SPEC-046 contract: FINAL newline present.
    let mut csv = lines.join("\n");
    csv.push('\n');
    Ok(csv)
}

/// The HTTP handler: validate/parse via the shared functions then answer
/// with the bytes — `text/csv; charset=utf-8`, WITHOUT `Content-Disposition`
/// (SPEC-005: the browser tab stays THE web path; same URL → same
/// bytes to both carriers).
pub async fn export_csv(
    State(state): State<AppState>,
    params: Query<BTreeMap<String, String>>,
) -> Result<Response, ApiError> {
    let body = export_csv_bytes(&state.store, &params.0).await?;
    Ok((
        StatusCode::OK,
        [(
            header::CONTENT_TYPE,
            axum::http::HeaderValue::from_static("text/csv; charset=utf-8"),
        )],
        body,
    )
        .into_response())
}

// ---------------------------------------------------------------------------
// GET /api/snapshot and /api/snapshot/:id
// ---------------------------------------------------------------------------

fn snapshot_detail(project: &ProjectRow, row: &SnapshotRow) -> SnapshotDetail {
    SnapshotDetail {
        project_id: id_string(project),
        date: row.date.clone(),
        total_lines: row.total_lines.max(0) as u64,
        code_lines: row.code.max(0) as u64,
        test_lines: row.tests.max(0) as u64,
        added: row.added.max(0) as u64,
        deleted: row.deleted.max(0) as u64,
        commit_count: u32::try_from(row.commits.max(0)).unwrap_or(u32::MAX),
        test_added: row.test_added.max(0) as u64,
        test_deleted: row.test_deleted.max(0) as u64,
        test_commits: u32::try_from(row.test_commits.max(0)).unwrap_or(u32::MAX),
        head_hash: row.head_hash.as_deref().map(short_hash).unwrap_or_default(),
        hash_full: row.head_hash.clone().unwrap_or_default(),
        created_at: row.created_at.clone(),
    }
}

pub async fn snapshot_query(
    State(state): State<AppState>,
    params: Query<BTreeMap<String, String>>,
) -> ApiResult<SnapshotDetail> {
    let project_raw = query_str(&params, "project")
        .ok_or_else(|| ApiError::bad_request("missing ?project=<id> parameter"))?;
    let project = project_or_404(&state.store, project_id(project_raw)?).await?;
    let date = query_str(&params, "date")
        .ok_or_else(|| ApiError::bad_request("missing ?date=YYYY-MM-DD parameter"))?;
    let day = crate::query::parse_day(date)?;
    let row = state
        .store
        .snapshot_on(project.id, &iso_day(day))
        .await
        .map_err(ApiError::from_store)?
        .ok_or_else(|| {
            ApiError::not_found(format!("no snapshot for project {} on {date}", project.id))
        })?;
    Ok(ApiOk::new(snapshot_detail(&project, &row)))
}

pub async fn snapshot_latest(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<SnapshotDetail> {
    let project = project_or_404(&state.store, project_id(&id)?).await?;
    let row = state
        .store
        .latest_snapshot(project.id)
        .await
        .map_err(ApiError::from_store)?
        .ok_or_else(|| {
            ApiError::not_found(format!("project {} has no snapshot yet", project.id))
        })?;
    Ok(ApiOk::new(snapshot_detail(&project, &row)))
}

// ---------------------------------------------------------------------------
// GET /api/projects, POST /api/projects
// ---------------------------------------------------------------------------

/// `project_info` — the DTO of a project. `head` carries the last snapshot
/// (head_hash); `last_scanned_at` the date of the last successful scan
/// (SPEC-021: `MAX(finished_at)` of the `ok` runs, `None` if never scanned).
/// `available` (SPEC-024): `ok || running || head exists`.
fn project_info(
    project: &ProjectRow,
    head: Option<&SnapshotRow>,
    last_scanned_at: Option<&str>,
) -> ProjectInfo {
    let head_hash = head
        .and_then(|row| row.head_hash.clone())
        .unwrap_or_default();
    let source = match project.source_kind() {
        Ok(SourceKind::Github) => ProjectSource::Github {
            owner: project.github_owner.clone().unwrap_or_default(),
            repo: project.github_repo.clone().unwrap_or_default(),
            ref_: project.github_ref.clone().unwrap_or_default(),
        },
        _ => ProjectSource::Local {
            path: project.path.clone(),
        },
    };
    ProjectInfo {
        id: id_string(project),
        name: project.name.clone(),
        path: project.path.clone(),
        source_kind: project.source_kind.clone(),
        source,
        keep_offline: project.keep_offline,
        status: project.status.clone(),
        error: project.error.clone(),
        timezone: project.timezone.clone(),
        blacklist: project.blacklist.0.clone(),
        tests_globs: project.tests_globs.0.clone(),
        roadmap_globs: project.roadmap_globs.0.clone(),
        color: project.color.clone(),
        legacy_id: project.legacy_id.clone(),
        imported_until: project.imported_until.clone(),
        created_at: project.created_at.clone(),
        updated_at: project.updated_at.clone(),
        available: available(project, head.is_some()),
        has_readme: has_readme(project),
        head_hash: (!head_hash.is_empty()).then(|| short_hash(&head_hash)),
        hash_full: (!head_hash.is_empty()).then_some(head_hash),
        last_scanned_at: last_scanned_at.map(str::to_string),
    }
}

pub async fn projects_list(State(state): State<AppState>) -> ApiResult<Vec<ProjectInfo>> {
    let mut projects = state
        .store
        .list_projects()
        .await
        .map_err(ApiError::from_store)?;
    projects.sort_by_key(|project| project.id);
    // SPEC-021: the two pieces of information per project (last snapshot +
    // last successful scan) come from ONE `GROUP BY` query — the list does
    // not gain a second N+1 next to `latest_snapshot`.
    let overviews = state
        .store
        .projects_scan_overview()
        .await
        .map_err(ApiError::from_store)?;
    let mut infos = Vec::with_capacity(projects.len());
    for project in &projects {
        let head = state
            .store
            .latest_snapshot(project.id)
            .await
            .map_err(ApiError::from_store)?;
        let scanned_at = overviews
            .iter()
            .find(|o| o.project_id == project.id)
            .and_then(|o| o.last_scanned_at.clone());
        infos.push(project_info(project, head.as_ref(), scanned_at.as_deref()));
    }
    Ok(ApiOk::new(infos))
}

/// A globs field accepting both contract shapes: a single
/// string (`roadmapPath` legacy/harness SPEC-002) or a list
/// (`tests_globs`, `roadmap_globs` — SPEC-007 jsonc).
#[derive(Debug, Clone, serde::Deserialize)]
#[serde(untagged)]
pub enum GlobsField {
    One(String),
    Many(Vec<String>),
}

impl GlobsField {
    fn into_globs(self) -> Vec<String> {
        match self {
            Self::One(one) => vec![one],
            Self::Many(many) => many,
        }
    }
}

/// SPEC-007: every glob (creation AND edition) is validated by
/// **compilation** of the glob engine — a non-compilable pattern is refused
/// with 422 citing the pattern (`GlobError` displays
/// `invalid glob "<pattern>": <reason>`).
fn validate_globs(globs: &[String]) -> Result<(), ApiError> {
    for pattern in globs {
        nexus_core::glob::Glob::compile(pattern)
            .map_err(|error| ApiError::invalid_project(error.to_string()))?;
    }
    Ok(())
}

/// Local validation of a project path BEFORE insertion (SPEC-007,
/// SPEC-005 alignment — the SPEC-005 implementation answered 400, fixed
/// to 422):
///
/// | Check | Failure |
/// |---|---|
/// | the path exists and is a directory | 422 `invalid_project`: "path … is not a directory" |
/// | it is a git repo (`rev-parse --git-dir`) | 422: "not a git repository" |
///
/// An **empty** repo (unreadable HEAD) is NOT refused here: it is a valid
/// project whose first scan fails with `status = error` (legacy
/// behavior, `empty-repo` parity fixture).
fn validate_local_project(
    path: &str,
    cancel: &nexus_core::git::CancelFlag,
) -> Result<std::path::PathBuf, ApiError> {
    let root = std::path::PathBuf::from(path);
    if !root.is_dir() {
        return Err(ApiError::invalid_project(format!(
            "path {path:?} is not a directory"
        )));
    }
    // SPEC-029: the call is born inside the server's cancellation scope.
    if let Err(error) = nexus_core::git::scoped_cancel(cancel, || {
        nexus_core::git::run(
            &root,
            &["rev-parse", "--git-dir"],
            nexus_core::git::DEFAULT_TIMEOUT,
        )
    }) {
        return Err(ApiError::invalid_project(format!(
            "path {path:?} is not a git repository: {error}"
        )));
    }
    Ok(root)
}

/// Body of `POST /api/projects` — both namings tolerated: the SPEC-002
/// harness contract (`{path, name, blacklist[], tests[], roadmapPath|null}`)
/// and the SPEC-007 jsonc (`{path, name?, tests_globs[], blacklist[],
/// roadmap_globs[]}`); `name` becomes optional (default = basename).
/// SPEC-008 adds the GitHub shape of the SPEC-007 contract:
/// `{source: {kind: "github", owner, repo, ref?}}` — `ref` absent →
/// `default_branch` resolved through the API (anonymous call). SPEC-014
/// adds `keepOffline` (default `false`: ephemeral copy, nothing persists).
#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateProjectBody {
    /// Local shape (absolute path).
    path: Option<String>,
    /// GitHub shape (SPEC-008).
    source: Option<CreateGithubSource>,
    /// Optional SPEC-007: default = basename of the path / repo name.
    name: Option<String>,
    #[serde(default, alias = "tests", alias = "tests_globs")]
    tests_globs: Option<Vec<String>>,
    #[serde(default)]
    blacklist: Option<Vec<String>>,
    #[serde(default, alias = "roadmap_globs")]
    roadmap_globs: Option<Vec<String>>,
    /// Harness SPEC-002: a roadmap = one path (string|null).
    #[serde(default)]
    roadmap_path: Option<String>,
    /// SPEC-014: opt-in persistent mirror (GitHub source), revocable.
    #[serde(default)]
    keep_offline: Option<bool>,
}

/// `{kind: "github", owner, repo, ref?}` (SPEC-008).
#[derive(Debug, serde::Deserialize)]
pub struct CreateGithubSource {
    kind: String,
    owner: String,
    repo: String,
    #[serde(rename = "ref", default)]
    ref_: String,
}

/// Resolution of a GitHub source BEFORE insertion (SPEC-014 "[1] ADD"
/// pipeline):
///
/// 1. strict validation (owner/repo/ref — 422);
/// 2. anonymous `GET /repos/{owner}/{repo}` — `default_branch` (if `ref`
///    absent) AND `size` (estimate displayed before the first clone);
/// 3. keep_offline=true: does the estimated size exceed
///    `mirror_max_per_repo_mb`? → 422, no clone launched.
///
/// SPEC-014: creation NO LONGER CLONES — the scan (ephemeral by
/// default) does it. Any failure of the taxonomy (`github network`, `github rate
/// limited`, `github private — authenticate`, quota) becomes a 422
/// `invalid_project` carrying the EXACT message — NO row inserted.
async fn prepare_github_source(
    state: &AppState,
    source: &CreateGithubSource,
    keep_offline: bool,
) -> Result<GithubSource, ApiError> {
    if source.kind != "github" {
        return Err(ApiError::bad_request(format!(
            "unknown source kind {:?} (expected \"local\" via \"path\" or \"github\")",
            source.kind
        )));
    }
    let source = GithubSource::parse(&source.owner, &source.repo, &source.ref_)
        .map_err(|error| ApiError::invalid_project(error.to_string()))?;
    let settings = GithubSettings::load(&state.store).await?;
    let now_epoch = now().timestamp();

    // Rate-limit buffer: strict respect of retry-after (no
    // request before the deadline).
    if let Some(until) = state.mirrors.rate_limited_until() {
        if until > now_epoch {
            return Err(ApiError::invalid_project(
                GithubError::RateLimited(until - now_epoch).to_string(),
            ));
        }
        state.mirrors.clear_rate_limit();
    }

    // GET /repos/{owner}/{repo}: default_branch + size (KiB). The
    // HTTP call (blocking, in `nexus-core`) runs outside the async workers.
    let api = GithubApi::new(&settings.api_base);
    let owner = source.owner.clone();
    let repo = source.repo.clone();
    let info = tokio::task::spawn_blocking(move || api.repo_info(&owner, &repo, now_epoch))
        .await
        .unwrap_or_else(|error| Err(GithubError::Network(format!("api task failed: {error}"))))
        .map_err(|error| {
            if let GithubError::RateLimited(wait) = &error {
                // The deadline is remembered: the next cycles make
                // NO request before retry-after.
                state.mirrors.mark_rate_limited(now_epoch + wait);
            } else if matches!(error, GithubError::Network(_)) {
                // A healthy response clears a stale buffer.
                state.mirrors.clear_rate_limit();
            }
            ApiError::invalid_project(error.to_string())
        })?;

    // Per-repo quota (SPEC-014: quotas only concern the
    // persistent mode): refused at creation via the `size` estimate — no
    // clone launched for nothing.
    if keep_offline
        && let Some(size_kb) = info.size_kb
        && (size_kb.saturating_mul(1_024)) > settings.max_per_repo_mb.saturating_mul(1_048_576)
    {
        return Err(ApiError::invalid_project(
            GithubError::Quota(format!(
                "{} KiB estimated is above mirror_max_per_repo_mb ({} MiB)",
                size_kb, settings.max_per_repo_mb
            ))
            .to_string(),
        ));
    }

    // default_branch resolution when the ref is absent.
    if source.ref_.is_empty() {
        let branch = info.default_branch.ok_or_else(|| {
            ApiError::invalid_project(
                GithubError::Network("unexpected response (missing default_branch)".to_string())
                    .to_string(),
            )
        })?;
        return GithubSource::parse(&source.owner, &source.repo, &branch)
            .map_err(|error| ApiError::invalid_project(error.to_string()));
    }
    Ok(source)
}

/// The common fields of creation (globs, name) — shared by the two
/// source shapes.
struct CreateFields {
    name: Option<String>,
    tests_globs: Option<Vec<String>>,
    blacklist: Option<Vec<String>>,
    roadmap_globs: Option<Vec<String>>,
    /// SPEC-014: opt-in persistent mirror (GitHub source only).
    keep_offline: bool,
}

// (the scan job body — ex `scan_and_notify` — lives in
// `crate::jobs` since SPEC-023: the scan is detached from the request).

pub async fn projects_create(
    State(state): State<AppState>,
    axum::Json(raw_body): axum::Json<serde_json::Value>,
) -> Result<(StatusCode, ApiOk<CreatedProject>), ApiError> {
    // The body is decoded by hand to answer 400 + legacy envelope
    // (axum would answer 422 on a missing field).
    let body: CreateProjectBody = serde_json::from_value(raw_body)
        .map_err(|error| ApiError::bad_request(format!("invalid body: {error}")))?;
    let fields = CreateFields {
        name: body.name.clone(),
        tests_globs: body.tests_globs.clone(),
        blacklist: body.blacklist.clone(),
        roadmap_globs: body.roadmap_globs.clone(),
        keep_offline: body.keep_offline.unwrap_or(false),
    };
    match (&body.source, &body.path) {
        (Some(_source), Some(_)) => Err(ApiError::bad_request(
            "\"path\" and \"source\" are mutually exclusive",
        )),
        (None, None) => Err(ApiError::bad_request(
            "missing project path (or a github \"source\")",
        )),
        (Some(source), None) => create_github_project(state, source, fields).await,
        (None, Some(path)) => {
            create_local_project(state, path, fields, body.roadmap_path.clone()).await
        }
    }
}

/// GitHub shape (SPEC-008/014): source validated through the API (no clone
/// at creation), project inserted `running` at INSERT (hydration channel),
/// then DETACHED scan as a job (SPEC-023: the 201 answer leaves before the
/// end, the progression lives in the SSE stream) — an unknown ref does not
/// REFUSE the creation: it is a project in error at scan time
/// (`ref not found: <ref>`), like an empty local repo.
async fn create_github_project(
    state: AppState,
    source: &CreateGithubSource,
    fields: CreateFields,
) -> Result<(StatusCode, ApiOk<CreatedProject>), ApiError> {
    let source = prepare_github_source(&state, source, fields.keep_offline).await?;
    let tests_globs = fields.tests_globs.unwrap_or_default();
    let blacklist = fields.blacklist.unwrap_or_default();
    let roadmap_globs = fields.roadmap_globs.unwrap_or_else(|| {
        // Same legacy auto-detection as the local shape: a root
        // ROADMAP.md roadmap is parsed when nothing is given (the read
        // happens through objects at scan time).
        vec!["ROADMAP.md".to_string()]
    });
    let tests_globs = if tests_globs.is_empty() {
        nexus_core::DEFAULT_TESTS_GLOBS
            .iter()
            .map(|glob| glob.to_string())
            .collect()
    } else {
        tests_globs
    };
    validate_globs(&tests_globs)?;
    validate_globs(&blacklist)?;
    validate_globs(&roadmap_globs)?;
    let name = match fields
        .name
        .as_deref()
        .map(str::trim)
        .filter(|n| !n.is_empty())
    {
        Some(name) => name.to_string(),
        None => format!("{}/{}", source.owner, source.repo),
    };
    let project = NewProject {
        legacy_id: None,
        name,
        // SPEC-014: a GitHub source occupies NO stable disk path
        // (ephemeral copy) — the path of the eventual mirror lives in the
        // Storage view, not here.
        path: String::new(),
        source_kind: SourceKind::Github,
        github_owner: Some(source.owner.clone()),
        github_repo: Some(source.repo.clone()),
        github_ref: Some(source.ref_.clone()),
        tests_globs,
        blacklist,
        roadmap_globs,
        color: None,
        timezone: nexus_store::DEFAULT_TIMEZONE.to_string(),
        status: ProjectStatus::Ok,
        error: None,
        imported_until: None,
        keep_offline: fields.keep_offline,
    };
    finish_create(state, project).await
}

/// Local shape (path) — the SPEC-007 flow unchanged.
async fn create_local_project(
    state: AppState,
    path: &str,
    fields: CreateFields,
    roadmap_path: Option<String>,
) -> Result<(StatusCode, ApiOk<CreatedProject>), ApiError> {
    let path = path.trim().to_string();
    if path.is_empty() {
        return Err(ApiError::bad_request("missing project path"));
    }
    // Validation BEFORE insertion (SPEC-007): no ghost project.
    // [1] existing directory, [2] git repo — an empty repo passes (it
    // will stay in error at scan, `empty-repo` parity fixture).
    // SPEC-063: the git check (bounded 10 s) runs on the blocking
    // pool — the request worker is never held by a subprocess.
    let cancel = state.shutdown.git_cancel();
    let path_for_check = path.clone();
    tokio::task::spawn_blocking(move || validate_local_project(&path_for_check, &cancel))
        .await
        .map_err(|_| ApiError::invalid_project("project path validation was interrupted"))??;

    // Several projects on the SAME path are allowed (SPEC-007
    // amendment, faithful to the legacy: the `blacklist-patterns` and
    // `roadmap-shapes` fixtures compare several blacklists/roadmaps on the
    // same repo) — no `duplicate_path` rejection here.

    // [3] optional globs validated by compilation (422 citing the pattern).
    let tests_globs = fields.tests_globs.unwrap_or_default();
    let blacklist = fields.blacklist.unwrap_or_default();
    let roadmap_globs = fields.roadmap_globs.unwrap_or_else(|| {
        // Legacy auto-detection of a root roadmap when nothing is given
        // (golden `roadmap-shapes.30.json`: project without roadmapPath →
        // roadmap parsed from ROADMAP.md).
        roadmap_path
            .as_deref()
            .map(str::trim)
            .filter(|path| !path.is_empty())
            .map(|path| vec![path.to_string()])
            .unwrap_or_else(|| vec!["ROADMAP.md".to_string()])
    });
    // Without provided test globs: SPEC-003 defaults.
    let tests_globs = if tests_globs.is_empty() {
        nexus_core::DEFAULT_TESTS_GLOBS
            .iter()
            .map(|glob| glob.to_string())
            .collect()
    } else {
        tests_globs
    };
    validate_globs(&tests_globs)?;
    validate_globs(&blacklist)?;
    validate_globs(&roadmap_globs)?;

    // [4] name: provided, else basename of the path (SPEC-007).
    let name = match fields
        .name
        .as_deref()
        .map(str::trim)
        .filter(|n| !n.is_empty())
    {
        Some(name) => name.to_string(),
        None => std::path::Path::new(&path)
            .file_name()
            .map(|base| base.to_string_lossy().to_string())
            .ok_or_else(|| ApiError::bad_request("missing project name (path has no basename)"))?,
    };

    let project = NewProject {
        legacy_id: None,
        name,
        path,
        source_kind: SourceKind::Local,
        github_owner: None,
        github_repo: None,
        github_ref: None,
        tests_globs,
        blacklist,
        roadmap_globs,
        color: None,
        timezone: nexus_store::DEFAULT_TIMEZONE.to_string(),
        status: ProjectStatus::Ok,
        error: None,
        imported_until: None,
        // SPEC-014: `keepOffline` only makes sense for a GitHub source.
        keep_offline: false,
    };
    finish_create(state, project).await
}

/// Common end of both shapes: insertion of the project AND opening of its
/// first run in ONE store transaction (SPEC-024 — the row is born
/// `running` WITH its run: no observable "project `running` without
/// run" state from birth), then JOB LAUNCH and IMMEDIATE 201
/// answer: no more scan `await` in the request path —
/// the scan outcome is a project state (`ok`/`error`), never a creation
/// failure (consistent with SPEC-007: an unknown ref does not prevent
/// creation). The scan lock is taken BY THE REQUEST (synchronous 409 if
/// busy) then moved into the detached task; a client disconnect
/// can no longer cancel the future.
async fn finish_create(
    state: AppState,
    mut project: NewProject,
) -> Result<(StatusCode, ApiOk<CreatedProject>), ApiError> {
    let now_rfc = rfc3339_now();
    // SPEC-023: the project is born `running` — any page loaded during the
    // job sees the "in progress" row without SSE replay. SPEC-024: its first
    // run is born with it (a single store transaction).
    project.status = ProjectStatus::Running;
    let (project_id, run_id) = state
        .store
        .create_project_with_opening_run(&project, &now_rfc)
        .await
        .map_err(ApiError::from_store)?;

    // Lock guard taken at request time, moved into the job.
    let lock = state.scan_lock(project_id);
    let guard = lock.try_lock_owned().map_err(|_| {
        ApiError::scan_in_progress(format!(
            "a scan is already running for project {project_id}"
        ))
    })?;
    let row = project_or_404(&state.store, project_id).await?;
    // First addition: NO known state to restore in case of cancellation.
    // The run is already open (birth transaction) — the job only opens
    // the scan WITHIN that run (SPEC-024).
    state
        .jobs
        .start(
            &state,
            row,
            None,
            guard,
            None,
            RunOpening::PreOpened(run_id),
        )
        .await;

    tracing::info!(
        target: "nexus_api",
        project_id = project_id,
        source_kind = project.source_kind.as_str(),
        "project created — scan job started (answer does not wait for it)"
    );

    Ok((
        StatusCode::CREATED,
        ApiOk::new(CreatedProject {
            id: project_id.to_string(),
        }),
    ))
}

// ---------------------------------------------------------------------------
// GET / PATCH / DELETE /api/projects/:id
// ---------------------------------------------------------------------------

pub async fn project_get(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<ProjectInfo> {
    let project = project_or_404(&state.store, project_id(&id)?).await?;
    let head = state
        .store
        .latest_snapshot(project.id)
        .await
        .map_err(ApiError::from_store)?;
    let scanned_at = state
        .store
        .last_scanned_at(project.id)
        .await
        .map_err(ApiError::from_store)?;
    Ok(ApiOk::new(project_info(
        &project,
        head.as_ref(),
        scanned_at.as_deref(),
    )))
}

/// Body of `PATCH /api/projects/:id` — optional fields (SPEC-007:
/// name, color, test/blacklist/roadmap globs; modified globs
/// apply at the next scan, no retroactive recomputation — SPEC-004
/// `--recompute-all` for that). Both namings are tolerated (`tests`
/// harness, `testsGlobs`/`tests_globs` SPEC-007; `roadmapPath` string or
/// `roadmapGlobs` list).
#[derive(Debug, Default, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PatchProjectBody {
    name: Option<String>,
    blacklist: Option<Vec<String>>,
    #[serde(alias = "testsGlobs", alias = "tests_globs")]
    tests: Option<Vec<String>>,
    /// Single string (`roadmapPath`) or list (`roadmapGlobs`); null →
    /// no roadmap (auto-detection disabled).
    #[serde(alias = "roadmapGlobs", alias = "roadmap_globs")]
    roadmap_path: Option<Option<GlobsField>>,
    color: Option<Option<String>>,
    /// SPEC-014: opt-in persistence of the GitHub mirror. `true` → the
    /// next scan installs the mirror; `false` (revocation) → the copy is
    /// deleted immediately if no other project uses it.
    keep_offline: Option<bool>,
}

pub async fn project_patch(
    State(state): State<AppState>,
    Path(id): Path<String>,
    axum::Json(raw_body): axum::Json<serde_json::Value>,
) -> ApiResult<ProjectInfo> {
    let project_id = project_id(&id)?;
    let body: PatchProjectBody = serde_json::from_value(raw_body)
        .map_err(|error| ApiError::bad_request(format!("invalid body: {error}")))?;
    let current = project_or_404(&state.store, project_id).await?;
    let now_rfc = rfc3339_now();
    let updated = NewProject {
        legacy_id: current.legacy_id.clone(),
        name: body
            .name
            .clone()
            .map(|name| name.trim().to_string())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| current.name.clone()),
        path: current.path.clone(),
        source_kind: current.source_kind().map_err(ApiError::from_store)?,
        github_owner: current.github_owner.clone(),
        github_repo: current.github_repo.clone(),
        github_ref: current.github_ref.clone(),
        tests_globs: body
            .tests
            .clone()
            .unwrap_or_else(|| current.tests_globs.0.clone()),
        blacklist: body
            .blacklist
            .clone()
            .unwrap_or_else(|| current.blacklist.0.clone()),
        roadmap_globs: match &body.roadmap_path {
            Some(Some(field)) => field
                .clone()
                .into_globs()
                .into_iter()
                .map(|glob| glob.trim().to_string())
                .filter(|glob| !glob.is_empty())
                .collect(),
            Some(None) => Vec::new(),
            None => current.roadmap_globs.0.clone(),
        },
        color: match &body.color {
            Some(color) => color.clone(),
            None => current.color.clone(),
        },
        timezone: current.timezone.clone(),
        status: current.status().map_err(ApiError::from_store)?,
        error: current.error.clone(),
        imported_until: current.imported_until.clone(),
        keep_offline: body.keep_offline.unwrap_or(current.keep_offline),
    };
    // SPEC-007: globs validated by compilation BEFORE write — 422 citing
    // the faulty pattern, the existing row stays intact.
    validate_globs(&updated.tests_globs)?;
    validate_globs(&updated.blacklist)?;
    validate_globs(&updated.roadmap_globs)?;
    // Update BY ID (the legacy_id upsert would insert a duplicate for a
    // project created without legacy_id); gone in between → 404.
    let updated_rows = state
        .store
        .update_project(project_id, &updated, &now_rfc)
        .await
        .map_err(ApiError::from_store)?;
    if !updated_rows {
        return Err(ApiError::not_found(format!(
            "project {project_id} not found"
        )));
    }
    // SPEC-014 (keep_offline revocation, proof 19): true → false → the
    // persistent mirror leaves the disk (if no other project keeps it)
    // and the Storage view; the next scan goes back to ephemeral.
    if current.source_kind().is_ok_and(|kind| kind.is_github())
        && current.keep_offline
        && !updated.keep_offline
        && let (Some(owner), Some(repo)) = (&current.github_owner, &current.github_repo)
    {
        let still_kept = state
            .store
            .list_projects()
            .await
            .map_err(ApiError::from_store)?
            .into_iter()
            .any(|other| {
                other.id != project_id
                    && other.keep_offline
                    && other.github_owner.as_deref() == Some(owner.as_str())
                    && other.github_repo.as_deref() == Some(repo.as_str())
            });
        if !still_kept {
            state.mirrors.remove_mirror(owner, repo);
            tracing::info!(target: "nexus_api", mirror = %format!("{owner}/{repo}"), "keep_offline revoked: mirror removed");
        }
    }
    let project = project_or_404(&state.store, project_id).await?;
    let head = state
        .store
        .latest_snapshot(project.id)
        .await
        .map_err(ApiError::from_store)?;
    let scanned_at = state
        .store
        .last_scanned_at(project.id)
        .await
        .map_err(ApiError::from_store)?;
    Ok(ApiOk::new(project_info(
        &project,
        head.as_ref(),
        scanned_at.as_deref(),
    )))
}

/// `DELETE /api/projects/:id` — 204 without body (SPEC-007); snapshots,
/// commits, `file_index` and `scan_runs` go away in SQL cascade
/// (`ON DELETE CASCADE`, `foreign_keys` active on every connection).
/// For a GitHub source (SPEC-007 "the cache mirrors are also
/// deleted"): the mirror leaves with the LAST project that referenced it
/// — several projects can share the same owner/repo.
///
/// SPEC-023 §4: **409 `scan_in_progress`** when a job is running for the
/// project — the scan lock exists (it is just taken at the request by
/// the job), the delete/scan-writes race disappears instead of
/// widening with 300 s jobs.
pub async fn project_delete(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let project_id = project_id(&id)?;
    let project = project_or_404(&state.store, project_id).await?;
    // The in-flight job holds the lock: deletion refused as long as the scan
    // can write (409 `scan_in_progress`, existing code).
    let lock = state.scan_lock(project.id);
    let guard = lock.try_lock_owned().map_err(|_| {
        ApiError::scan_in_progress(format!(
            "a scan is already running for project {}",
            project.id
        ))
    })?;
    // The guard is released BEFORE the deletion: the SQL cascade does not
    // need the lock (no job can start in between — a concurrent
    // `POST /:id/scan` would restart from a `project_or_404` that
    // answers 404 or from a freely taken then deleted lock, and a deleted
    // project relaunches nothing: `start_scan_run` fails on the FK).
    drop(guard);
    let was_github = project.source_kind().is_ok_and(|kind| kind.is_github());
    state
        .store
        .delete_project(project_id)
        .await
        .map_err(ApiError::from_store)?;
    if was_github && let (Some(owner), Some(repo)) = (&project.github_owner, &project.github_repo) {
        // The mirror is deleted only if no project uses it anymore.
        let still_used = state
            .store
            .list_projects()
            .await
            .map_err(ApiError::from_store)?
            .into_iter()
            .any(|other| {
                other.github_owner.as_deref() == Some(owner.as_str())
                    && other.github_repo.as_deref() == Some(repo.as_str())
            });
        if !still_used {
            state.mirrors.remove_mirror(owner, repo);
            tracing::info!(target: "nexus_api", mirror = %format!("{owner}/{repo}"), "mirror removed (last project deleted)");
        }
    }
    Ok(StatusCode::NO_CONTENT)
}

// ---------------------------------------------------------------------------
// POST /api/projects/:id/scan
// ---------------------------------------------------------------------------

/// `POST /api/projects/:id/scan` (SPEC-023 §5): **202 Accepted** with
/// `ScanAccepted { projectId }` — the job is detached (same path as
/// the add, same steps, same SSE progression, `running` status written
/// before the answer). The scan outcome arrives through `scan.done`/
/// `scan.failed`; `ScanOutcome` is gone (no consumer left).
/// **409 `scan_in_progress`** unchanged: the lock is taken at the request,
/// so the refusal stays synchronous.
pub async fn project_scan(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<(StatusCode, ApiOk<ScanAccepted>), ApiError> {
    let numeric = project_id(&id)?;
    // SPEC-023 §4: the disconnect no longer cancels the job. hyper ABANDONS
    // the handler future at its first await when the client leaves —
    // the decisions (lock, `running` switch, job spawn) therefore live
    // in a DETACHED task; this future only waits for a oneshot (the
    // verdict, if the client is still there to read it).
    let (tx, rx) = tokio::sync::oneshot::channel();
    let id_label = id.clone();
    tokio::spawn(async move {
        let verdict = launch_refresh(state, numeric, id_label).await;
        let _ = tx.send(verdict);
    });
    match rx.await {
        Ok(verdict) => verdict,
        // Client gone: the launch task continues, the job will run to
        // the end; the answer has no recipient anymore.
        Err(_) => Err(ApiError::internal("scan dispatcher dropped (client gone)")),
    }
}

/// The refresh decisions, detached from the connection (SPEC-023 §4):
/// 404, synchronous 409, capture of the previous state under the lock then
/// opening of the job — in a future whose death never takes down
/// the job's. SPEC-024: the `running` switch IS NO LONGER WRITTEN HERE —
/// the job writes "run first, switch then"
/// ([`RunOpening::InJob`]): a `running` project without a run
/// (defect A, the 2026-12-09 incident) can no longer be born.
async fn launch_refresh(
    state: AppState,
    numeric: i64,
    id: String,
) -> Result<(StatusCode, ApiOk<ScanAccepted>), ApiError> {
    let project = project_or_404(&state.store, numeric).await?;

    // Lock guard taken at request time (synchronous 409),
    // moved into the detached job.
    let lock = state.scan_lock(project.id);
    let guard = lock.try_lock_owned().map_err(|_| {
        ApiError::scan_in_progress(format!(
            "a scan is already running for project {}",
            project.id
        ))
    })?;

    // The state BEFORE the `running` switch is captured here (under the lock):
    // it is the state a cancellation will restore — a previous `ok` is
    // NEVER degraded. The `running` write lives in the job, after
    // the run opening (SPEC-024): the page loaded between the 202 and the
    // switch sees the known state, the one loaded after sees "in progress".
    let previous = project
        .status()
        .ok()
        .filter(|status| *status != ProjectStatus::Running);
    let project_id_str = id_string(&project);
    let _ = id;
    // Refresh of ONE project: no pool (the scan lock already bounds to
    // one job per project) — the job starts right away.
    state
        .jobs
        .start(&state, project, previous, guard, None, RunOpening::InJob)
        .await;

    Ok((
        StatusCode::ACCEPTED,
        ApiOk::new(ScanAccepted {
            project_id: project_id_str,
        }),
    ))
}

// ---------------------------------------------------------------------------
// POST /api/scan — synchronous scan of ALL projects
// ---------------------------------------------------------------------------

/// Width of the global scan pool: at most [`Self`] projects scanned at
/// the same time. The work of a project scan is dominated by git
/// subprocesses and reading the tracked files (blocking call
/// `scan_project_progress` on a multi-thread runtime worker) — 4 in
/// flight overlap these waits without saturating the disk or the SQLite
/// pool (WAL, 5 connections max, short writes at 5 s busy_timeout
/// SPEC-004). Mission cap: `min(4, cpus)` — the CPU of the
/// target machine never goes below 4, the constant stays 4.
const SCAN_PARALLELISM: usize = 4;

/// `POST /api/scan` (without id) — SPEC-023 §5: **202 Accepted** with
/// `{ triggered }` — the equivalent of the Refresh of the legacy dashboard
/// (`GET /api/snapshot` → `forceAllSnapshots`). The request TRIGGERS one
/// detached job per project (the same path as the add and the refresh, via
/// [`crate::jobs::ScanJobs`]) and answers BEFORE any scan has run:
/// the `failed` field of the synchronous shape is gone (no longer knowable
/// at the moment the answer leaves), the outcome of each project
/// arrives through SSE. The `SCAN_PARALLELISM` pool is unchanged: at most
/// [`SCAN_PARALLELISM`] jobs scan AT THE SAME TIME — the permit is
/// acquired inside each detached job and held until its end (a permit
/// released at launch would only have bounded the launch: N projects
/// would have scanned N at once). The jobs beyond the pool wait
/// WITHIN their task, without waiting for any permit in the request: the
/// 202 stays immediate whatever the number of projects.
///
/// A project whose lock is busy (a job already in flight for it) is
/// simply SKIPPED — its in-flight job continues, it is not counted in
/// `triggered` (the immediate refusal remains the 409 of the per-project scan).
pub async fn scan_all(
    State(state): State<AppState>,
) -> Result<(StatusCode, ApiOk<ScanAllOutcome>), ApiError> {
    let mut projects = state
        .store
        .list_projects()
        .await
        .map_err(ApiError::from_store)?;
    projects.sort_by_key(|project| project.id);

    let permits = Arc::new(Semaphore::new(SCAN_PARALLELISM));
    let triggered = Arc::new(AtomicU64::new(0));
    let mut tasks = JoinSet::new();
    for project in projects {
        let state = state.clone();
        let permits = permits.clone();
        let triggered = triggered.clone();
        tasks.spawn(async move {
            // The lock is taken at the request: a project already scanning
            // is skipped (its job continues, it does not count in
            // `triggered`). NO permit acquisition HERE — these tasks
            // are joined BEFORE the 202: waiting for a permit there would make
            // the answer slow. The permit is acquired WITHIN the job (see
            // [`crate::jobs::ScanJobs::start`]) and held for its whole duration:
            // at most [`SCAN_PARALLELISM`] concurrent scans, immediate 202.
            let lock = state.scan_lock(project.id);
            let Ok(guard) = lock.try_lock_owned() else {
                return;
            };
            // The state BEFORE the switch is captured HERE (under the lock):
            // it is the state a cancellation will restore — a previous `ok`
            // is NEVER degraded. The `running` WRITE is
            // done by the JOB after the permit acquisition and AFTER
            // the run opening (SPEC-024): a project queued for the pool
            // stays in its known state (never a `running` without a job
            // behind it).
            let previous = project
                .status()
                .ok()
                .filter(|status| *status != ProjectStatus::Running);
            triggered.fetch_add(1, Ordering::Relaxed);
            state
                .jobs
                .start(
                    &state,
                    project,
                    previous,
                    guard,
                    Some(permits),
                    RunOpening::InJob,
                )
                .await;
        });
    }
    // All decisions have been made: the answer leaves as soon as the
    // LAUNCH tasks have finished (never a scan inside — they live
    // detached in their own tasks).
    while let Some(task) = tasks.join_next().await {
        if let Err(error) = task {
            tracing::warn!(target: "nexus_api", error = %error, "scan dispatch task panicked");
        }
    }
    let triggered = triggered.load(Ordering::Relaxed);
    Ok((
        StatusCode::ACCEPTED,
        ApiOk::new(ScanAllOutcome { triggered }),
    ))
}

// ---------------------------------------------------------------------------
// GET /api/projects/:id/doc et /asset
// ---------------------------------------------------------------------------

/// Guards of a project relative path: POSIX relative, no `..`,
/// no absolute component, never outside the repo (local security,
/// SPEC-005 mission).
fn safe_relative_path(raw: &str) -> Result<std::path::PathBuf, ApiError> {
    let path = std::path::Path::new(raw);
    if path.is_absolute() || raw.is_empty() {
        return Err(ApiError::bad_request(format!("invalid path {raw:?}")));
    }
    for component in path.components() {
        match component {
            std::path::Component::Normal(part) => {
                if part.to_string_lossy().contains('\\') {
                    return Err(ApiError::bad_request(format!("invalid path {raw:?}")));
                }
            }
            _ => return Err(ApiError::bad_request(format!("invalid path {raw:?}"))),
        }
    }
    Ok(path.to_path_buf())
}

fn resolve_inside_project(
    project: &ProjectRow,
    relative: &std::path::Path,
) -> Result<std::path::PathBuf, ApiError> {
    let root = std::path::Path::new(&project.path)
        .canonicalize()
        .map_err(|error| ApiError::bad_request(format!("project path unreadable: {error}")))?;
    let full = root.join(relative);
    let canonical = if full.exists() {
        full.canonicalize()
            .map_err(|error| ApiError::bad_request(format!("path unreadable: {error}")))?
    } else {
        full.clone()
    };
    if !canonical.starts_with(&root) {
        return Err(ApiError::bad_request("path escapes the project directory"));
    }
    Ok(canonical)
}

pub async fn project_doc(
    State(state): State<AppState>,
    Path(id): Path<String>,
    params: Query<BTreeMap<String, String>>,
) -> ApiResult<ProjectDoc> {
    let project = project_or_404(&state.store, project_id(&id)?).await?;
    // SPEC-014: a GitHub source keeps no file on disk —
    // no doc/asset to serve (the contents come from the git objects at
    // scan time, never from a path).
    if project.source_kind().is_ok_and(|kind| kind.is_github()) {
        return Err(ApiError::not_found(format!(
            "doc not available for github project {} (nothing is stored on disk)",
            project.id
        )));
    }
    let raw = query_str(&params, "path").unwrap_or("README.md");
    let relative = safe_relative_path(raw)?;
    let full = resolve_inside_project(&project, &relative)?;
    let content = std::fs::read_to_string(&full).map_err(|_| {
        ApiError::not_found(format!("doc {raw:?} not found in project {}", project.id))
    })?;
    Ok(ApiOk::new(ProjectDoc {
        project_id: id_string(&project),
        path: relative.to_string_lossy().to_string(),
        content,
    }))
}

/// Minimal MIME type by extension (the UI will serve its own assets in
/// SPEC-006; here the harness "asset" contract is enough).
fn mime_for(path: &std::path::Path) -> &'static str {
    match path
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("css") => "text/css; charset=utf-8",
        Some("js") | Some("mjs") => "text/javascript; charset=utf-8",
        Some("json") => "application/json; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("ico") => "image/x-icon",
        Some("woff") => "font/woff",
        Some("woff2") => "font/woff2",
        Some("txt") | Some("md") => "text/plain; charset=utf-8",
        Some("html") => "text/html; charset=utf-8",
        _ => "application/octet-stream",
    }
}

pub async fn project_asset(
    State(state): State<AppState>,
    Path(id): Path<String>,
    params: Query<BTreeMap<String, String>>,
) -> Result<Response, ApiError> {
    let project = project_or_404(&state.store, project_id(&id)?).await?;
    // SPEC-014: same guard as `/doc` — nothing on disk to serve.
    if project.source_kind().is_ok_and(|kind| kind.is_github()) {
        return Err(ApiError::not_found(format!(
            "asset not available for github project {} (nothing is stored on disk)",
            project.id
        )));
    }
    let raw = query_str(&params, "path")
        .ok_or_else(|| ApiError::bad_request("missing ?path= parameter"))?;
    let relative = safe_relative_path(raw)?;
    let full = resolve_inside_project(&project, &relative)?;
    let bytes = std::fs::read(&full).map_err(|_| {
        ApiError::not_found(format!("asset {raw:?} not found in project {}", project.id))
    })?;
    let mime = mime_for(&relative);
    let mut response = (StatusCode::OK, bytes).into_response();
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        axum::http::HeaderValue::from_static(mime),
    );
    Ok(response)
}

// ---------------------------------------------------------------------------
// GET / PUT /api/settings — effective KV (defaults + base), per-key validation
// ---------------------------------------------------------------------------

pub async fn settings(State(state): State<AppState>) -> ApiResult<Settings> {
    Ok(ApiOk::new(Settings {
        values: settings::effective(&state.store).await?,
    }))
}

/// Body of `PUT /api/settings` (SPEC-005 "per-key validation") —
/// the written keys are validated (`400 bad_request` citing the key otherwise),
/// then the answer carries the full effective KV.
#[derive(Debug, serde::Deserialize)]
pub struct PutSettingsBody {
    values: BTreeMap<String, serde_json::Value>,
}

pub async fn settings_put(
    State(state): State<AppState>,
    axum::Json(body): axum::Json<PutSettingsBody>,
) -> ApiResult<Settings> {
    for (key, value) in &body.values {
        settings::validate_setting(key, value)?;
    }
    for (key, value) in &body.values {
        state
            .store
            .set_setting(key, &value.to_string())
            .await
            .map_err(ApiError::from_store)?;
    }
    tracing::info!(target: "nexus_api", keys = body.values.len(), "settings updated");
    Ok(ApiOk::new(Settings {
        values: settings::effective(&state.store).await?,
    }))
}

// ---------------------------------------------------------------------------
// Storage view (SPEC-014) — I8: the user always sees what is
// stored (path, size, date, delete button) and can purge.
// ---------------------------------------------------------------------------

/// The validation of an `owner`/`repo` received in a Storage/GitHub route
/// IS the traversal check (SPEC-014 proof 16): charset identical to
/// creation, never `..`, never `/` — no deletion or
/// read can escape `mirrors/`. 400 `bad_request` otherwise.
fn validated_owner_repo(owner: &str, repo: &str) -> Result<(String, String), ApiError> {
    let source = GithubSource::parse(owner, repo, "")
        .map_err(|error| ApiError::github_bad_source(error.to_string()))?;
    Ok((source.owner, source.repo))
}

/// `GET /api/storage` — the persistent mirrors (path, measured size,
/// last fetch, user projects), the total usage, the state of `tmp/`
/// (zero outside an active scan) and the number of scans in flight.
pub async fn storage(State(state): State<AppState>) -> ApiResult<StorageView> {
    let projects = state
        .store
        .list_projects()
        .await
        .map_err(ApiError::from_store)?;
    let mut mirrors = Vec::new();
    let mut total_bytes = 0_u64;
    for (owner, repo) in state.mirrors.list_mirrors() {
        let project_ids: Vec<String> = projects
            .iter()
            .filter(|project| {
                project.github_owner.as_deref() == Some(owner.as_str())
                    && project.github_repo.as_deref() == Some(repo.as_str())
            })
            .map(|project| project.id.to_string())
            .collect();
        let bytes = state.mirrors.mirror_bytes(&owner, &repo);
        total_bytes += bytes;
        let path = state
            .mirrors
            .mirror_path(&owner, &repo)
            .to_string_lossy()
            .to_string();
        let last_fetch_at = state.mirrors.last_fetch(&owner, &repo);
        mirrors.push(StorageMirror {
            owner,
            repo,
            path,
            bytes,
            last_fetch_at,
            project_ids,
        });
    }
    Ok(ApiOk::new(StorageView {
        mirrors,
        total_bytes,
        tmp_bytes: state.mirrors.tmp_usage(),
        tmp_entries: state.mirrors.tmp_entries(),
        active_scans: state
            .store
            .count_running_scan_runs()
            .await
            .map_err(ApiError::from_store)?,
    }))
}

/// `DELETE /api/storage/mirrors/{owner}/{repo}` — 204; **409** citing the
/// ids if a project uses it (SPEC-014 I8); 404 if absent.
pub async fn delete_storage_mirror(
    State(state): State<AppState>,
    Path((owner, repo)): Path<(String, String)>,
) -> Result<StatusCode, ApiError> {
    let (owner, repo) = validated_owner_repo(&owner, &repo)?;
    let projects = state
        .store
        .list_projects()
        .await
        .map_err(ApiError::from_store)?;
    let users: Vec<String> = projects
        .iter()
        .filter(|project| {
            project.github_owner.as_deref() == Some(owner.as_str())
                && project.github_repo.as_deref() == Some(repo.as_str())
        })
        .map(|project| project.id.to_string())
        .collect();
    if !users.is_empty() {
        return Err(ApiError::mirror_in_use(format!(
            "mirror {owner}/{repo} is used by project(s) {}",
            users.join(", ")
        )));
    }
    if !state.mirrors.remove_mirror(&owner, &repo) {
        return Err(ApiError::not_found(format!(
            "mirror {owner}/{repo} not found"
        )));
    }
    tracing::info!(target: "nexus_api", mirror = %format!("{owner}/{repo}"), "mirror removed from the storage view");
    Ok(StatusCode::NO_CONTENT)
}

/// `DELETE /api/storage/orphans` — purge of the residual `tmp/scan-*` and of the
/// mirrors no project uses anymore. 200 + counters.
pub async fn purge_storage_orphans(State(state): State<AppState>) -> ApiResult<StoragePurge> {
    let projects = state
        .store
        .list_projects()
        .await
        .map_err(ApiError::from_store)?;
    let used = |owner: &str, repo: &str| {
        projects.iter().any(|project| {
            project.github_owner.as_deref() == Some(owner)
                && project.github_repo.as_deref() == Some(repo)
        })
    };
    let (removed_tmp, removed_mirrors, freed_bytes) = state.mirrors.purge_orphans(&used);
    tracing::info!(
        target: "nexus_api",
        tmp = removed_tmp,
        mirrors = removed_mirrors,
        freed = freed_bytes,
        "storage orphans purged"
    );
    Ok(ApiOk::new(StoragePurge {
        removed_tmp,
        removed_mirrors,
        freed_bytes,
    }))
}

/// `GET /api/github/repos/{owner}/{repo}` — the estimate BEFORE the first
/// clone (SPEC-014): `size` (KiB, required field of the repository object)
/// and `default_branch`. Anonymous call, same taxonomy errors as
/// creation (422 `invalid_project` carrying the exact message).
pub async fn github_repo_info(
    State(state): State<AppState>,
    Path((owner, repo)): Path<(String, String)>,
) -> ApiResult<GithubRepoInfo> {
    let (owner, repo) = validated_owner_repo(&owner, &repo)?;
    let settings = GithubSettings::load(&state.store).await?;
    let now_epoch = now().timestamp();
    if let Some(until) = state.mirrors.rate_limited_until() {
        if until > now_epoch {
            return Err(ApiError::invalid_project(
                GithubError::RateLimited(until - now_epoch).to_string(),
            ));
        }
        state.mirrors.clear_rate_limit();
    }
    let api = GithubApi::new(&settings.api_base);
    let info = tokio::task::spawn_blocking(move || api.repo_info(&owner, &repo, now_epoch))
        .await
        .unwrap_or_else(|error| Err(GithubError::Network(format!("api task failed: {error}"))))
        .map_err(|error| {
            if let GithubError::RateLimited(wait) = &error {
                state.mirrors.mark_rate_limited(now_epoch + wait);
            }
            ApiError::invalid_project(error.to_string())
        })?;
    if info.default_branch.is_some() {
        state.mirrors.clear_rate_limit();
    }
    Ok(ApiOk::new(GithubRepoInfo {
        size_kb: info.size_kb,
        default_branch: info.default_branch,
    }))
}

/// `GET /api/github/repos?page=N` (SPEC-022, amending SPEC-021) — the
/// repos VISIBLE BY THE INSTALLATION of the App: listing through
/// `GET /user/installations` + `/user/installations/{id}/repositories`
/// (NEVER `/user/repos`, removed from the client). Without bundle: 401
/// `not_authorized` (renamed, was `not_connected`); bundle without
/// installation: 409 `github_not_installed`; otherwise the aggregated
/// page (window of 100 while crossing the installations sequentially,
/// `total` = sum of the `total_count`). The PROACTIVE refresh leaves before
/// any use of the `ghu_` (`expiresAt − 5 min`, single-flight); a 401 from
/// GitHub triggers the REACTIVE refresh (once — a second 401 purges
/// and returns `not_authorized`, never a loop). The token never leaves
/// the server: it appears neither in the request as the UI sees it
/// (it calls this route, not api.github.com), nor in the
/// answer.
pub async fn github_user_repos(
    State(state): State<AppState>,
    params: Query<BTreeMap<String, String>>,
) -> ApiResult<GithubRepoPage> {
    let page = match query_str(&params, "page") {
        None => 1_u32,
        Some(raw) => {
            let parsed = raw.parse::<u32>().map_err(|_| {
                ApiError::bad_request(format!("invalid ?page={raw:?} — expected an integer >= 1"))
            })?;
            if parsed == 0 {
                return Err(ApiError::bad_request("invalid ?page=0 — pages start at 1"));
            }
            parsed
        }
    };
    let settings = GithubSettings::load(&state.store).await?;
    let now_epoch = now().timestamp();
    if let Some(until) = state.mirrors.rate_limited_until() {
        if until > now_epoch {
            return Err(ApiError::invalid_project(
                GithubError::RateLimited(until - now_epoch).to_string(),
            ));
        }
        state.mirrors.clear_rate_limit();
    }
    // The token ready for use: proactive refresh if `expiresAt − 5 min`
    // is reached (single-flight). Without bundle / purged: 401
    // `not_authorized` — the purge of a `bad_refresh_token` (session
    // ended) goes through the same answer, the UI moves to the
    // "Session ended" card.
    let access = match resolve_access(&state, &settings.oauth_base, now_epoch).await {
        Ok(nexus_core::auth::AccessToken::Token { access, .. }) => access,
        Ok(_) => return Err(ApiError::not_authorized()),
        Err(error) => return Err(auth_unavailable_error(error)),
    };
    let mut listing = spawn_listing(&settings.api_base, &access, page, now_epoch).await;
    if let Err(GithubError::Unauthorized) = &listing {
        // 401 from the `ghu_`: reactive refresh, ONE retry with the fresh pair.
        match refresh_now(&state, &settings.oauth_base, now_epoch).await {
            Ok(nexus_core::RefreshOutcome::Retry(bundle)) => {
                listing = spawn_listing(&settings.api_base, &bundle.access, page, now_epoch).await;
                if matches!(listing, Err(GithubError::Unauthorized)) {
                    // Revocation confirmed on a fresh pair: purge +
                    // reconnection, NO more retry (no loop).
                    let _ = state.tokens.delete();
                    return Err(ApiError::not_authorized());
                }
            }
            Ok(nexus_core::RefreshOutcome::Reauthorize) => {
                return Err(ApiError::not_authorized());
            }
            Err(error) => return Err(auth_unavailable_error(error)),
        }
    }
    let listing = listing.map_err(|error| {
        if let GithubError::RateLimited(wait) = &error {
            state.mirrors.mark_rate_limited(now_epoch + wait);
        }
        // Dedicated 409 (SPEC-022: "connected ≠ installed") — the UI brings up
        // the Install screen; the other errors keep the taxonomy
        // (network, quota → 422 invalid_project).
        match error {
            GithubError::NotInstalled => ApiError::github_not_installed(),
            other => ApiError::invalid_project(other.to_string()),
        }
    })?;
    if !listing.repos.is_empty() {
        state.mirrors.clear_rate_limit();
    }
    Ok(ApiOk::new(GithubRepoPage {
        repos: listing
            .repos
            .into_iter()
            .map(|repo| GithubRepoSummary {
                owner: repo.owner,
                name: repo.name,
                private: repo.private,
                default_branch: repo.default_branch,
                updated_at: repo.updated_at,
                archived: repo.archived,
            })
            .collect(),
        page,
        has_more: listing.has_more,
        total: listing.total,
    }))
}

/// The page aggregated through installations, off the blocking thread.
async fn spawn_listing(
    api_base: &str,
    access: &str,
    page: u32,
    now_epoch: i64,
) -> Result<nexus_core::InstallationsRepoPage, GithubError> {
    let api = GithubApi::new(api_base);
    let access = access.to_string();
    tokio::task::spawn_blocking(move || api.installations_repos_page(&access, page, now_epoch))
        .await
        .unwrap_or_else(|error| Err(GithubError::Network(format!("api task failed: {error}"))))
}

/// The bundle read + proactive refresh (single-flight), off thread.
async fn resolve_access(
    state: &AppState,
    oauth_base: &str,
    now_epoch: i64,
) -> Result<nexus_core::auth::AccessToken, nexus_core::AuthError> {
    let github = Arc::clone(&state.github);
    let oauth_base = oauth_base.to_string();
    tokio::task::spawn_blocking(move || github.access_token(&oauth_base, now_epoch))
        .await
        .unwrap_or_else(|error| {
            Err(nexus_core::AuthError::Network(format!(
                "api task failed: {error}"
            )))
        })
}

/// The reactive refresh (single-flight), off thread.
async fn refresh_now(
    state: &AppState,
    oauth_base: &str,
    now_epoch: i64,
) -> Result<nexus_core::RefreshOutcome, nexus_core::AuthError> {
    let github = Arc::clone(&state.github);
    let oauth_base = oauth_base.to_string();
    tokio::task::spawn_blocking(move || github.refresh_now(&oauth_base, now_epoch))
        .await
        .unwrap_or_else(|error| {
            Err(nexus_core::AuthError::Network(format!(
                "api task failed: {error}"
            )))
        })
}

/// The keyring failure stays an explicit 503 (SPEC-009); the other
/// failures of the auth layer are 502 transports.
fn auth_unavailable_error(error: nexus_core::AuthError) -> ApiError {
    match &error {
        nexus_core::AuthError::Keyring(detail) => ApiError::keyring_unavailable(detail.clone()),
        other => ApiError::bad_gateway(format!(
            "github authorization endpoint unreachable: {other}"
        )),
    }
}

// ---------------------------------------------------------------------------
// GET /api/fs/list (SPEC-021) — choosing the local folder from the browser
// ---------------------------------------------------------------------------

/// The default starting point of the listing (SPEC-021: "`path` absent =
/// personal folder of the server process — it is the one choosing the starting
/// point, not the browser"). env `HOME`, else the current folder;
/// `None` if neither is resolvable.
fn default_list_root() -> Option<std::path::PathBuf> {
    // SPEC-063: the home is PLATFORM-AWARE — HOME on unix, USERPROFILE
    // on Windows (HOME is not set there; the CWD fallback served the
    // server's working directory instead of the user's home).
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(std::path::PathBuf::from)
        .filter(|dir| dir.is_absolute())
        .or_else(|| std::env::current_dir().ok())
}

/// `GET /api/fs/list?path=<absolute>` — ONE directory level (folders and
/// links to a folder, case-insensitive alphabetical sort), through
/// `std::fs::read_dir`: no file in the answer, no file content read,
/// never the raw content of a system error (422
/// `invalid_input` with a neutral message). `path` absent = home folder of
/// the server; `parent` is `null` at the root. Subject to the `host_guard`
/// like the rest of the API (API route, same guard layer).
pub async fn fs_list(params: Query<BTreeMap<String, String>>) -> ApiResult<DirListing> {
    let root = match query_str(&params, "path") {
        Some(path) => {
            let requested = std::path::PathBuf::from(path);
            if !requested.is_absolute() {
                return Err(ApiError::invalid_input(format!(
                    "path {path:?} is not absolute — pass an absolute directory path"
                )));
            }
            // Normalizes (`..`, separators, links) AND checks existence:
            // a nonexistent or unreadable path is refused here, with the
            // same neutral message (the exact reason — ENOENT/EACCES — is
            // a system error, not an API message).
            std::fs::canonicalize(&requested).map_err(|_| {
                ApiError::invalid_input(format!(
                    "path {path:?} is not an existing, readable directory"
                ))
            })?
        }
        None => default_list_root()
            .and_then(|root| std::fs::canonicalize(root).ok())
            .ok_or_else(|| {
                ApiError::invalid_input("no starting directory available — pass an absolute ?path=")
            })?,
    };
    if !root.is_dir() {
        return Err(ApiError::invalid_input(format!(
            "path {:?} is not a directory",
            root.display().to_string()
        )));
    }
    let mut dirs: Vec<DirEntryDto> = Vec::new();
    let entries = std::fs::read_dir(&root).map_err(|_| {
        ApiError::invalid_input(format!(
            "path {:?} is not an existing, readable directory",
            root.display().to_string()
        ))
    })?;
    for entry in entries.flatten() {
        // Real folders AND links pointing to a folder (DirEntry
        // metadata does NOT traverse links: we follow by hand).
        let is_dir = match entry.file_type() {
            Ok(kind) if kind.is_dir() => true,
            Ok(kind) if kind.is_symlink() => std::fs::metadata(entry.path())
                .map(|meta| meta.is_dir())
                .unwrap_or(false),
            _ => false,
        };
        if !is_dir {
            continue;
        }
        dirs.push(DirEntryDto {
            name: entry.file_name().to_string_lossy().into_owned(),
            path: entry.path().to_string_lossy().into_owned(),
        });
    }
    dirs.sort_by_key(|a| a.name.to_lowercase());
    let display = root.to_string_lossy().into_owned();
    let parent = root
        .parent()
        .map(|parent| parent.to_string_lossy().into_owned());
    Ok(ApiOk::new(DirListing {
        path: display,
        parent,
        dirs,
    }))
}

pub async fn events(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
) -> Sse<
    impl futures_core::Stream<Item = Result<axum::response::sse::Event, std::convert::Infallible>>,
> {
    // Resume (SPEC-013): `Last-Event-ID: n` replays the events
    // `id > n` of the in-memory ring. The heartbeat (`: ping` every
    // 15 s) is the keep-alive of `Sse`. SPEC-019: the live stream receives
    // the shared stop signal of the state and ends at shutdown.
    let last_event_id = headers
        .get("last-event-id")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.trim().parse::<u64>().ok());
    Sse::new(
        state
            .events
            .clone()
            .stream(last_event_id, state.shutdown.clone()),
    )
    .keep_alive(
        axum::response::sse::KeepAlive::new()
            .interval(Duration::from_secs(15))
            .text("ping"),
    )
}

// ---------------------------------------------------------------------------
// GET / (static UI — SPEC-016: disk first, embedded table otherwise,
// clear message as a last resort — SPEC-006 for the initial behavior)
// SPEC-018: every served file carries its cache headers — strong ETag
// (SHA-256 of the content), policy per route family, If-None-Match
// revalidation in 304. Without them, the browser keeps the old index and
// the old bundles after an update (observed user defect: the Refresh
// button fix stayed invisible).
// ---------------------------------------------------------------------------

/// Cache policy of a served UI route (SPEC-018):
/// - `assets/*` (Vite fingerprints — the name changes as soon as the content
///   changes): one year, immutable;
/// - everything else, HTML documents included (index.html): `no-cache` —
///   the browser revalidates at each opening and takes a 304 as long
///   as the content has not changed.
fn cache_control_for(route: &str) -> &'static str {
    if route.starts_with("assets/") {
        "public, max-age=31536000, immutable"
    } else {
        "no-cache"
    }
}

/// STRONG ETag (SPEC-018): SHA-256 of the content, first 128 bits in hex,
/// quoted — never a `W/` prefix (a weak validator
/// would not allow the byte-for-byte comparison).
fn strong_etag(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let digest = sha2::Sha256::digest(bytes);
    let mut etag = String::with_capacity(2 + 32);
    etag.push('"');
    for byte in &digest[..16] {
        etag.push(HEX[usize::from(byte >> 4)] as char);
        etag.push(HEX[usize::from(byte & 0x0f)] as char);
    }
    etag.push('"');
    etag
}

/// Does the If-None-Match of a request satisfy our ETag? (RFC 9110 §13.1.2:
/// comma-separated list, `*` = any representation, weak prefix
/// `W/` ignored for the comparison.)
fn etag_matches(if_none_match: &str, etag: &str) -> bool {
    if_none_match.split(',').map(str::trim).any(|candidate| {
        candidate == "*" || candidate == etag || candidate.strip_prefix("W/") == Some(etag)
    })
}

/// The full response of a UI file (SPEC-018): MIME, strong ETag and
/// cache policy; a satisfied `If-None-Match` short-circuits into
/// 304 (the cache headers are repeated — the browser takes the chance
/// to refresh its policy without re-downloading the body).
fn ui_file_response(route: &str, bytes: Bytes, if_none_match: Option<&str>) -> Response {
    let etag = strong_etag(&bytes);
    let cache_control = cache_control_for(route);
    if if_none_match.is_some_and(|header| etag_matches(header, &etag)) {
        return Response::builder()
            .status(StatusCode::NOT_MODIFIED)
            .header(header::ETAG, etag)
            .header(header::CACHE_CONTROL, cache_control)
            .body(axum::body::Body::empty())
            .expect("static 304 response has fixed headers");
    }
    let mime = mime_for(std::path::Path::new(route));
    let mut response = (StatusCode::OK, bytes).into_response();
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        axum::http::HeaderValue::from_static(mime),
    );
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static(cache_control),
    );
    response.headers_mut().insert(
        header::ETAG,
        axum::http::HeaderValue::from_str(&etag).expect("an ETag is a valid header value"),
    );
    response
}

fn serve_ui_file(
    route: &str,
    path: std::path::PathBuf,
    if_none_match: Option<&str>,
) -> Option<Response> {
    let bytes = std::fs::read(&path).ok()?;
    Some(ui_file_response(route, Bytes::from(bytes), if_none_match))
}

/// The embedded table seen as a parameter: tests inject a synthetic table
/// (SPEC-001: injection, never the state of the compilation) —
/// the handler passes the real table of [`crate::ui_embed`].
type EmbeddedTable = &'static [(&'static str, &'static [u8])];

fn ui_embedded_response_from(
    table: EmbeddedTable,
    route: &str,
    if_none_match: Option<&str>,
) -> Option<Response> {
    let bytes = table
        .iter()
        .find(|(key, _)| *key == route)
        .map(|(_, bytes)| *bytes)?;
    Some(ui_file_response(
        route,
        Bytes::from_static(bytes),
        if_none_match,
    ))
}

/// A UI asset from the resolved source: disk (dev loop) then
/// embedded table (distributed binary). `None` = neither for
/// THIS route — the caller falls back to the SPA fallback or the message.
fn ui_asset_response(
    state: &AppState,
    relative: &std::path::Path,
    if_none_match: Option<&str>,
) -> Option<Response> {
    let route = relative.to_string_lossy();
    match state.ui_source() {
        UiSource::Disk(dir) => serve_ui_file(&route, dir.join(relative), if_none_match),
        UiSource::Embedded => {
            ui_embedded_response_from(crate::ui_embed::UI_EMBEDDED_ASSETS, &route, if_none_match)
        }
        UiSource::Absent => None,
    }
}

/// Does the route ask for a FILE rather than a SPA page? (last
/// segment with an extension in the std sense — a `.well-known` dotfile is
/// not one.) Extensions are reserved for assets: a route without
/// a file under an asset name is an honest 404, never the SPA fallback.
fn requests_a_file(path: &str) -> bool {
    std::path::Path::new(path)
        .extension()
        .is_some_and(|extension| !extension.is_empty())
}

/// The 404 of a missing asset (SPEC-018): `no-store` — under this name, a
/// file can REAPPEAR (disk dist rebuilt), the negative
/// answer must never be reused.
fn ui_asset_not_found() -> Response {
    let mut response = (
        StatusCode::NOT_FOUND,
        [(
            header::CONTENT_TYPE,
            axum::http::HeaderValue::from_static("text/plain; charset=utf-8"),
        )],
        "asset not found\n",
    )
        .into_response();
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-store"),
    );
    response
}

/// The raw `If-None-Match` of a request, ready for [`ui_file_response`].
fn if_none_match_of(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(header::IF_NONE_MATCH)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

/// The EXACT message of the "nothing to serve" case (SPEC-016, "Exact
/// messages" — covered by `root_answers_a_clear_message_without_ui_dist`).
fn ui_absent_message() -> &'static str {
    concat!(
        "nexus — HTTP API on 127.0.0.1 (SPEC-005).\n",
        "The dashboard is not in this binary: no ui/dist on disk and none embedded (SPEC-016 — built without ui/dist).\n",
        "Until then: GET /api/summary?days=30, /api/projects, /api/events …\n"
    )
}

fn ui_absent_response() -> Response {
    (
        StatusCode::OK,
        [(
            header::CONTENT_TYPE,
            axum::http::HeaderValue::from_static("text/plain; charset=utf-8"),
        )],
        ui_absent_message(),
    )
        .into_response()
}

pub async fn index(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Some(response) = ui_asset_response(
        &state,
        std::path::Path::new("index.html"),
        if_none_match_of(&headers),
    ) {
        return response;
    }
    ui_absent_response()
}

pub async fn static_fallback(
    State(state): State<AppState>,
    request: axum::extract::Request,
) -> Response {
    let path = request.uri().path().trim_start_matches('/');
    // Any unknown `/api/` route is a 404 of the error envelope —
    // NEVER the SPA fallback: an API call never receives the dashboard
    // or its "UI absent" message (SPEC-049: the removed legacy import
    // endpoint answers 404, like any unknown route).
    if path == "api" || path.starts_with("api/") {
        return ApiError::not_found(format!("unknown API route: /{}", path)).into_response();
    }
    let if_none_match = if_none_match_of(request.headers());
    if !path.is_empty() {
        if let Ok(relative) = safe_relative_path(path)
            && let Some(response) = ui_asset_response(&state, &relative, if_none_match)
        {
            return response;
        }
        // SPEC-018: a path with an extension asks for an ASSET — a failure
        // is a 404, never the index (an old index falling back here
        // would break silently with HTML served as JS).
        if requests_a_file(path) {
            return ui_asset_not_found();
        }
    }
    // SPA: any non-API route without an extension falls back to the
    // index.html of the resolved source (disk OR embedded — same
    // semantics on both sides, same cache headers).
    if let Some(response) =
        ui_asset_response(&state, std::path::Path::new("index.html"), if_none_match)
    {
        return response;
    }
    ui_absent_response()
}

#[cfg(test)]
mod export_csv_tests {
    use super::*;

    // -------------------------------------------------------------------
    // SPEC-046 — the default file name of the desktop dialog: the date
    // comes from the window clock ("today" in the global timezone,
    // the SAME as the CSV itself).
    // -------------------------------------------------------------------

    #[test]
    fn default_file_name_follows_today() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 13).expect("date");
        let query = ExportCsvQuery { today };
        assert_eq!(
            query.default_file_name(),
            "nexus-katana-projects-2026-12-13.csv"
        );
    }

    #[test]
    fn parse_export_csv_query_accepts_the_empty_query_only() {
        // Empty query → OK: the clock is "today" in the global timezone
        // (not frozen — the test locks consistency, not the date).
        let parsed = parse_export_csv_query(&BTreeMap::new()).expect("parse");
        assert_eq!(parsed.today, today_in(global_tz(), now()));
        // Any non-empty query is refused nominatively (400 on the HTTP side,
        // Err with no dialog on the desktop side) while citing THE refused
        // key or KEYS: the old `?type=stats&days=30` links fail loud.
        let single = BTreeMap::from([("days".to_owned(), "30".to_owned())]);
        let error = parse_export_csv_query(&single).expect_err("non-empty query refused");
        let message = error.to_string();
        assert!(
            message.starts_with("bad_request: "),
            "400 bad_request on both sides: {message}"
        );
        assert!(
            message.contains("unknown parameter"),
            "keys cited by name: {message}"
        );
        assert!(
            message.contains("\"days\""),
            "the refused key is cited: {message}"
        );
        let double = BTreeMap::from([
            ("type".to_owned(), "stats".to_owned()),
            ("days".to_owned(), "all".to_owned()),
        ]);
        let error = parse_export_csv_query(&double).expect_err("non-empty query refused");
        let message = error.to_string();
        assert!(
            message.contains("\"days\"") && message.contains("\"type\""),
            "EVERY refused key cited: {message}"
        );
    }

    #[test]
    fn code_share_rounds_half_up_and_stays_empty_without_denominator() {
        // The contract's example line (carto-web, 1d window).
        assert_eq!(code_share_percent(64, 12), Some(84));
        // Half up: 37.5 → 38 (the validated contract example is not
        // monotone: that is the per-window rounding, not a bug).
        assert_eq!(code_share_percent(3, 5), Some(38));
        assert_eq!(code_share_percent(1, 1), Some(50));
        assert_eq!(code_share_percent(0, 7), Some(0));
        assert_eq!(code_share_percent(7, 0), Some(100));
        // Zero denominator → empty cell (never 0%).
        assert_eq!(code_share_percent(0, 0), None);
    }

    #[test]
    fn csv_field_quotes_the_rfc4180_minimum() {
        assert_eq!(csv_field("plain"), "plain");
        assert_eq!(csv_field("comma, project"), "\"comma, project\"");
        assert_eq!(csv_field("a\"b"), "\"a\"\"b\"");
        assert_eq!(csv_field("a\nb"), "\"a\nb\"");
        assert_eq!(csv_field("a\rb"), "\"a\rb\"");
    }

    #[test]
    fn window_stock_is_the_last_snapshot_inside_the_window() {
        // The `totals_of` rule on the STOCK side: the stock of a window is the
        // LAST snapshot INSIDE the window (history sorted ASC, windows
        // NESTED). SPEC-052: the rule now only serves to read the CURRENT
        // state (`all` window = last snapshot of the whole history)
        // — the CSV window columns carry fluxes (`window_flux`).
        let today = NaiveDate::from_ymd_opt(2026, 12, 13).expect("date");
        let row = |date: &str| SnapshotRow {
            project_id: 1,
            date: date.to_owned(),
            tz: "UTC".to_owned(),
            total_lines: 1,
            code: 1,
            tests: 0,
            added: 0,
            deleted: 0,
            test_added: 0,
            test_deleted: 0,
            test_commits: 0,
            commits: 0,
            head_hash: None,
            created_at: String::new(),
        };
        let old = row("2026-11-03"); // -40 days
        let mid = row("2026-12-08"); // -5 days
        let fresh = row("2026-12-13"); // today
        let windows = synthesis_windows(today);
        let stock_of = |history: &[SnapshotRow], label: &str| -> Option<String> {
            let (_, window) = windows
                .iter()
                .find(|(name, _)| *name == label)
                .expect("window");
            window_stock(window, history).map(|row| row.date.to_owned())
        };
        // A snapshot from today is INSIDE every nested window: it
        // is the stock everywhere.
        let history = [old, mid, fresh];
        for label in ["1d", "3d", "7d", "30d", "all"] {
            assert_eq!(
                stock_of(&history, label).as_deref(),
                Some("2026-12-13"),
                "{label}"
            );
        }
        // Without a today snapshot: the windows shorter than 5 days
        // are EMPTY, 7d/30d/all take the last one INSIDE the window.
        let history = [row("2026-11-03"), row("2026-12-08")];
        assert_eq!(stock_of(&history, "1d"), None);
        assert_eq!(stock_of(&history, "3d"), None);
        assert_eq!(stock_of(&history, "7d").as_deref(), Some("2026-12-08"));
        assert_eq!(stock_of(&history, "30d").as_deref(), Some("2026-12-08"));
        assert_eq!(stock_of(&history, "all").as_deref(), Some("2026-12-08"));
        // A history whose last scan is older than the short
        // windows: they become empty, `all` stays filled.
        let history = [row("2026-11-03")];
        for label in ["1d", "3d", "7d", "30d"] {
            assert_eq!(stock_of(&history, label), None, "{label}");
        }
        assert_eq!(stock_of(&history, "all").as_deref(), Some("2026-11-03"));
    }

    // -------------------------------------------------------------------
    // SPEC-052 — the fluxes per window: Σ commits/added/deleted of the
    // snapshots INSIDE the window (`totals_of` semantics of the dashboard),
    // NESTED growing sums (1d ⊆ 3d ⊆ 7d ⊆ 30d ⊆ all), raw
    // values without a sign.
    // -------------------------------------------------------------------

    #[test]
    fn window_flux_sums_the_snapshots_of_the_window_and_grows_with_it() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 13).expect("date");
        let row = |date: &str, commits: i64, added: i64, deleted: i64| SnapshotRow {
            project_id: 1,
            date: date.to_owned(),
            tz: "UTC".to_owned(),
            total_lines: 1,
            code: 1,
            tests: 0,
            added,
            deleted,
            test_added: 0,
            test_deleted: 0,
            test_commits: 0,
            commits,
            head_hash: None,
            created_at: String::new(),
        };
        // Four snapshots: -40 d (outside 30d), -25 d, -5 d, -2 d — none
        // today: the 1d window has NO snapshot and sums to 0.
        let history = [
            row("2026-11-03", 10, 100, 40), // -40 d
            row("2026-11-18", 20, 200, 50), // -25 d
            row("2026-12-08", 30, 300, 60), // -5 d
            row("2026-12-11", 40, 400, 70), // -2 d
        ];
        let windows = synthesis_windows(today);
        let flux_of = |label: &str| -> (u64, u64, u64) {
            let (_, window) = windows
                .iter()
                .find(|(name, _)| *name == label)
                .expect("window");
            window_flux(window, &history)
        };
        assert_eq!(flux_of("1d"), (0, 0, 0), "1d without snapshot: sum 0");
        assert_eq!(flux_of("3d"), (40, 400, 70), "3d = [-2 d, today]");
        assert_eq!(flux_of("7d"), (70, 700, 130), "7d = [-5 d..]");
        assert_eq!(flux_of("30d"), (90, 900, 180), "30d = [-25 d..]");
        assert_eq!(flux_of("all"), (100, 1000, 220), "all = the whole history");
        // Readability property (contract 2): the sums grow
        // with the window.
        let fluxes = windows.each_ref().map(|(_, w)| window_flux(w, &history));
        let [c1, c3, c7, c30, call] = fluxes.map(|f| f.0);
        assert!(
            c1 <= c3 && c3 <= c7 && c7 <= c30 && c30 <= call,
            "nested commits"
        );
        let [p1, p3, p7, p30, pall] = fluxes.map(|f| f.1);
        assert!(
            p1 <= p3 && p3 <= p7 && p7 <= p30 && p30 <= pall,
            "nested plus"
        );
        let [m1, m3, m7, m30, mall] = fluxes.map(|f| f.2);
        assert!(
            m1 <= m3 && m3 <= m7 && m7 <= m30 && m30 <= mall,
            "nested minus"
        );
        // Negative values in the database (never expected, imported data):
        // the cells stay WITHOUT a sign — `max(0)`.
        let negative = [row("2026-12-13", -5, -7, -3)];
        let flux = window_flux(&windows[0].1, &negative);
        assert_eq!(flux, (0, 0, 0), "the fluxes stay raw ≥ 0");
    }

    // -------------------------------------------------------------------
    // SPEC-052 — a project's line: "0" is DATA (null activity of a
    // scanned project), EMPTY is reserved for projects without ANY
    // snapshot; the current state (`loc`/`tests`/`code_share`) is read
    // ONCE from the last snapshot of the whole history.
    // -------------------------------------------------------------------

    #[test]
    fn csv_activity_row_writes_zeros_for_zero_activity_and_keeps_the_empty_for_no_snapshot() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 13).expect("date");
        let windows = synthesis_windows(today);
        let snapshot = |date: &str,
                        total: i64,
                        code: i64,
                        tests: i64,
                        commits: i64,
                        added: i64,
                        deleted: i64| {
            SnapshotRow {
                project_id: 1,
                date: date.to_owned(),
                tz: "UTC".to_owned(),
                total_lines: total,
                code,
                tests,
                added,
                deleted,
                test_added: 0,
                test_deleted: 0,
                test_commits: 0,
                commits,
                head_hash: None,
                created_at: String::new(),
            }
        };
        // A project scanned for the LAST time 40 days ago: ZEROS on
        // 1d/3d/7d/30d (the activity of these windows IS null —
        // the snapshots are absent there), its total activity on `all`,
        // and its current state read from its last snapshot (even an old one).
        let history = [snapshot("2026-11-03", 42, 36, 6, 5, 120, 18)];
        let line = csv_activity_row("old-scan", &windows, &history);
        assert_eq!(
            line, "old-scan,0,0,0,0,5,0,0,0,0,120,0,0,0,0,18,42,6,86%",
            "null activity writes zeros, never empties: {line}"
        );
        // A project with recent activity: the nested sums grow,
        // the state comes from the LAST snapshot (the -2 d one, not the
        // -40 d one).
        let history = [
            snapshot("2026-11-03", 10, 8, 2, 5, 120, 18),
            snapshot("2026-12-11", 16, 9, 7, 3, 24, 6),
        ];
        let line = csv_activity_row("recent-activity", &windows, &history);
        assert_eq!(
            line, "recent-activity,0,3,3,3,8,0,24,24,24,144,0,6,6,6,24,16,7,56%",
            "current state = last snapshot of the whole history: {line}"
        );
        // A project without ANY snapshot: the name alone, EIGHTEEN empty
        // cells — an absent is not a zero ("—" consistency).
        let line = csv_activity_row("never-scanned", &windows, &[]);
        assert_eq!(
            line, "never-scanned,,,,,,,,,,,,,,,,,,",
            "no snapshot: every cell empty: {line}"
        );
        // Quoting stays RFC 4180-minimal at the line level.
        let history = [snapshot("2026-12-13", 4, 4, 0, 0, 0, 0)];
        let line = csv_activity_row("comma, project", &windows, &history);
        assert_eq!(
            line, "\"comma, project\",0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,4,0,100%",
            "the comma name is QUOTED: {line}"
        );
    }
}

#[cfg(test)]
mod ui_tests {
    use super::*;

    // -------------------------------------------------------------------
    // SPEC-016 — serving from the EMBEDDED TABLE, by injecting
    // a synthetic table (the content of the real table depends on
    // the state of ui/dist at compile time — including the CI `rust` job without Node).
    // -------------------------------------------------------------------
    static FAKE_TABLE: &[(&str, &[u8])] = &[
        ("assets/app.js", b"console.log('embedded');\n"),
        ("index.html", b"<html>embedded dashboard</html>"),
    ];

    #[test]
    fn embedded_table_lookup_serves_the_route_with_its_mime() {
        let response =
            ui_embedded_response_from(FAKE_TABLE, "assets/app.js", None).expect("route served");
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response
                .headers()
                .get(header::CONTENT_TYPE)
                .and_then(|value| value.to_str().ok()),
            Some("text/javascript; charset=utf-8"),
            "mime derived from the POSIX key (mime_for reused)"
        );
        let index =
            ui_embedded_response_from(FAKE_TABLE, "index.html", None).expect("index served");
        assert_eq!(
            index.headers().get(header::CONTENT_TYPE),
            Some(&header::HeaderValue::from_static(
                "text/html; charset=utf-8"
            ))
        );
    }

    #[test]
    fn embedded_table_lookup_misses_cleanly_outside_the_table() {
        assert!(ui_embedded_response_from(FAKE_TABLE, "absent.css", None).is_none());
        // A parent route (never produced by safe_relative_path)
        // finds nothing: the table only holds relative POSIX keys.
        assert!(ui_embedded_response_from(FAKE_TABLE, "../index.html", None).is_none());
    }

    // -------------------------------------------------------------------
    // SPEC-016 — the EXACT absence message (Contract, "Exact messages").
    // -------------------------------------------------------------------
    #[test]
    fn absent_message_matches_the_spec_verbatim() {
        assert_eq!(
            ui_absent_message(),
            "nexus — HTTP API on 127.0.0.1 (SPEC-005).\nThe dashboard is not in this binary: no ui/dist on disk and none embedded (SPEC-016 — built without ui/dist).\nUntil then: GET /api/summary?days=30, /api/projects, /api/events …\n"
        );
    }

    // -------------------------------------------------------------------
    // SPEC-018 — cache headers: strong ETag, per-family policy,
    // If-None-Match revalidation into a 304.
    // -------------------------------------------------------------------
    #[test]
    fn embedded_responses_carry_cache_headers() {
        // index.html: no-cache (revalidated on every open) + strong ETag.
        let index = ui_embedded_response_from(FAKE_TABLE, "index.html", None).expect("index");
        assert_eq!(
            index.headers().get(header::CACHE_CONTROL),
            Some(&header::HeaderValue::from_static("no-cache"))
        );
        let etag = index
            .headers()
            .get(header::ETAG)
            .and_then(|value| value.to_str().ok())
            .expect("etag");
        assert!(
            etag.starts_with('"') && etag.ends_with('"') && etag.len() == 34,
            "STRONG ETag: quotes + 128 hex bits — {etag}"
        );
        // An asset: one-year immutable policy.
        let asset = ui_embedded_response_from(FAKE_TABLE, "assets/app.js", None).expect("asset");
        assert_eq!(
            asset.headers().get(header::CACHE_CONTROL),
            Some(&header::HeaderValue::from_static(
                "public, max-age=31536000, immutable"
            ))
        );
    }

    #[test]
    fn conditional_get_short_circuits_in_a_304() {
        let asset = ui_embedded_response_from(FAKE_TABLE, "assets/app.js", None).expect("asset");
        let etag = asset
            .headers()
            .get(header::ETAG)
            .and_then(|value| value.to_str().ok())
            .expect("etag")
            .to_string();
        // The returned ETag, replayed as If-None-Match, yields a 304 without a body.
        let revalidated =
            ui_embedded_response_from(FAKE_TABLE, "assets/app.js", Some(&etag)).expect("asset");
        assert_eq!(revalidated.status(), StatusCode::NOT_MODIFIED);
        assert_eq!(
            revalidated.headers().get(header::CACHE_CONTROL),
            Some(&header::HeaderValue::from_static(
                "public, max-age=31536000, immutable"
            )),
            "the 304 repeats the cache policy"
        );
        // A different validator (content changed in between) stays a 200.
        let changed = ui_embedded_response_from(FAKE_TABLE, "assets/app.js", Some("\"stale\""))
            .expect("asset");
        assert_eq!(changed.status(), StatusCode::OK);
    }

    #[test]
    fn etag_matches_follows_rfc_9110_syntax() {
        let etag = "\"abc123\"";
        assert!(etag_matches("\"abc123\"", etag), "exact match");
        assert!(etag_matches("W/\"abc123\"", etag), "weak prefix ignored");
        assert!(etag_matches("\"x\", \"abc123\"", etag), "list");
        assert!(etag_matches("*", etag), "star = any representation");
        assert!(!etag_matches("\"other\"", etag), "different validator");
        assert!(!etag_matches("", etag), "empty = never");
    }

    #[test]
    fn strong_etag_tracks_the_content_byte_for_byte() {
        let first = strong_etag(b"<html>dashboard</html>");
        let same = strong_etag(b"<html>dashboard</html>");
        let changed = strong_etag(b"<html>dashboard v2</html>");
        assert_eq!(first, same, "deterministic");
        assert_ne!(first, changed, "sensitive to every byte");
        // The same ETag covers disk and embedded (same bytes → same hash):
        // revalidation survives a source switch.
        assert_eq!(first, strong_etag(b"<html>dashboard</html>"));
    }

    #[test]
    fn cache_policy_is_keyed_on_the_assets_family() {
        assert_eq!(cache_control_for("index.html"), "no-cache");
        assert_eq!(cache_control_for("vite.svg"), "no-cache");
        assert_eq!(
            cache_control_for("assets/index-5f2c9a12.js"),
            "public, max-age=31536000, immutable"
        );
        assert_eq!(
            cache_control_for("assets/index-BQx1.css"),
            "public, max-age=31536000, immutable"
        );
    }

    #[test]
    fn requests_a_file_follows_std_extension_semantics() {
        assert!(requests_a_file("assets/index-5f2c9a12.js"));
        assert!(requests_a_file("favicon.ico"));
        assert!(requests_a_file("logo.svg"));
        assert!(!requests_a_file("project/42"), "deep-link SPA");
        assert!(!requests_a_file("settings"));
        assert!(!requests_a_file(".well-known"), "dotfile without extension");
    }
}

#[cfg(test)]
mod commit_filter_tests {
    use super::*;
    use nexus_store::line_stats::CommitLineRow;

    // -------------------------------------------------------------------
    // SPEC-047 — `matches_commit_filters` extended to the hash: a query
    // of 7+ hex chars (case-insensitive) also matches the prefix of the
    // FULL hash; below 7, or non-hex, message only. The
    // shared consequence (the text filter of the PROJECT PAGE becomes
    // hash-capable, same code path) is covered on the HTTP side by
    // http_contract.rs (hash_prefix_search_is_shared_by_both_endpoints).
    // -------------------------------------------------------------------

    /// A test commit line: full 40-hex hash, parametrizable message and
    /// author, the rest is neutral filler.
    fn row(hash: &str, message: &str, author: Option<&str>) -> CommitLineRow {
        CommitLineRow {
            project_id: 1,
            hash: hash.to_owned(),
            snapshot_day: "2026-12-13".to_owned(),
            date: "2026-12-13T10:00:00+00:00".to_owned(),
            message: message.to_owned(),
            author: author.map(|a| a.to_owned()),
            additions: 1,
            deletions: 0,
            files_changed: 1,
            raw_insertions: 1,
            raw_deletions: 0,
            raw_files_changed: 1,
        }
    }

    #[test]
    fn message_substring_stays_case_insensitive() {
        let commit = row(
            "a3f9c12e5d000000000000000000000000000000",
            "Fix Auth: reject a redirect_uri without client",
            Some("Ada Lovelace"),
        );
        // Legacy behavior unchanged for arbitrary text.
        assert!(matches_commit_filters(&commit, Some("redirect_uri"), None));
        assert!(matches_commit_filters(&commit, Some("FIX AUTH"), None));
        assert!(!matches_commit_filters(&commit, Some("absent"), None));
    }

    #[test]
    fn seven_hex_chars_match_the_hash_prefix_case_insensitively() {
        let commit = row(
            "A3F9C12e5d000000000000000000000000000000",
            "an unrelated message",
            Some("Ada Lovelace"),
        );
        // Exactly 7 chars: the hash threshold opens.
        assert!(matches_commit_filters(&commit, Some("a3f9c12"), None));
        assert!(
            matches_commit_filters(&commit, Some("A3F9C12"), None),
            "case-insensitive"
        );
        // A prefix longer than 7: same rule.
        assert!(matches_commit_filters(&commit, Some("a3f9c12e5d"), None));
        // The FULL hash matches too (40 hex).
        assert!(matches_commit_filters(
            &commit,
            Some("a3f9c12e5d000000000000000000000000000000"),
            None
        ));
        // A prefix that does NOT match the hash: refused as hash —
        // and the message does not contain it → no match.
        assert!(!matches_commit_filters(&commit, Some("a3f9c13"), None));
    }

    #[test]
    fn short_prefix_is_refused_as_hash_but_still_matches_as_message() {
        let commit = row(
            "a3f9c12000000000000000000000000000000000",
            "cache a3f9c1 hit path",
            Some("Ada Lovelace"),
        );
        // 6 hex = short prefix: NOT a hash — the commit does NOT match
        // by its hash even if the prefix matches the message.
        assert!(
            !matches_commit_filters(&commit, Some("a3f9c1x"), None),
            "7 non-hex chars"
        );
        assert!(
            matches_commit_filters(&commit, Some("a3f9c1"), None),
            "6 hex refused as hash but still matched as a message substring"
        );
        // Proof of the hash refusal: the same short query on a line
        // whose message does not contain the prefix → no match.
        let silent = row(
            "a3f9c12000000000000000000000000000000000",
            "totally unrelated",
            None,
        );
        assert!(!matches_commit_filters(&silent, Some("a3f9c1"), None));
    }

    #[test]
    fn non_hex_or_mixed_queries_are_never_a_hash() {
        let commit = row(
            "a3f9c12e5d000000000000000000000000000000",
            "fix auth flow",
            None,
        );
        // 7+ chars containing a non-hex ('x', 'z'): never a
        // hash — they remain message text only.
        assert!(!matches_commit_filters(&commit, Some("zzzzzzz"), None));
        // "fix auth" is non-hex but present in the message → match
        // by the message ALONE (the hash path does not open).
        assert!(matches_commit_filters(&commit, Some("fix auth"), None));
    }

    #[test]
    fn author_parameter_keeps_its_and_semantics() {
        let commit = row(
            "a3f9c12e5d000000000000000000000000000000",
            "fix auth flow",
            Some("Ada Lovelace"),
        );
        // Hash OK + author OK → match.
        assert!(matches_commit_filters(
            &commit,
            Some("a3f9c12"),
            Some("lovelace")
        ));
        // Hash OK + author KO → no match (AND unchanged).
        assert!(!matches_commit_filters(
            &commit,
            Some("a3f9c12"),
            Some("grace hopper")
        ));
        // Author only: unchanged.
        assert!(matches_commit_filters(&commit, None, Some("ada")));
        assert!(!matches_commit_filters(&commit, None, Some("grace")));
    }

    #[test]
    fn is_hash_prefix_thresholds() {
        assert!(!is_hash_prefix("a3f9c1"), "6 hex: below the threshold");
        assert!(is_hash_prefix("a3f9c12"), "7 hex: the exact threshold");
        assert!(
            is_hash_prefix("a3f9c12e5d0000000000000000000000000000000"),
            "40 hex"
        );
        assert!(!is_hash_prefix("a3f9c1x"), "non-hex refused even at 7+");
        assert!(!is_hash_prefix(""), "empty: never");
    }
}
