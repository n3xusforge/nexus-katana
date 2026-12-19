//! Orchestration of a project scan (SPEC-003 pipeline).
//!
//! Two READ paths, one aggregation semantics:
//!
//! - [`scan_project`] — **local** source: disk reading (legacy
//!   behavior), from the index file list: only regular files are read
//!   (SPEC-065 — a symlink entry 120000 is ignored exactly like the
//!   remote source, its target is never read);
//! - [`scan_objects`] — **remote** source (SPEC-014): reading through git
//!   objects (`ls-tree` + `cat-file`), never disk — a symlink (120000)
//!   or a gitlink (160000) is silently ignored, the whole class
//!   of the "followed local file read" flaw disappears. The
//!   numstat pass and its day bounds are shared between the two paths:
//!   number equality is structural (SPEC-065 locks it by test).

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use chrono::{DateTime, FixedOffset, NaiveDate};
use chrono_tz::Tz;

use crate::config::{ProjectConfig, ScanWindow};
use crate::error::ScanError;
use crate::git;
use crate::glob::GlobSet;
use crate::loc;
use crate::metrics::{DEFAULT_TIMEZONE, day_bounds, day_of_commit, rfc3339};
use crate::numstat::{self, LogCommit};
use crate::roadmap;
use crate::types::{Commit, DailyActivity, Roadmap, RoadmapSection, ScanResult};

/// Default ceiling of a blob read, local AND remote (SPEC-065 contract 2):
/// the single source of the value (`github_max_blob_mb` = 256,
/// `crates/api/src/settings.rs`). [`ScanCaps::default`] uses it, the
/// local file read reuses it — no second number.
pub const DEFAULT_MAX_BLOB_BYTES: u64 = 256 * 1_048_576;

/// Ceilings of a remote source (SPEC-014, defense in depth). The
/// values come from KV settings (`github_max_blob_mb`,
/// `github_max_files`, `github_scan_timeout_s` — the timeout is a ceiling
/// of object reading just the same; grouped here so the
/// signatures stay under the clippy threshold, SPEC-013).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScanCaps {
    /// Bigger blob → ignored + warning, scan continues.
    pub max_blob_bytes: Option<u64>,
    /// More tracked files → [`ScanError::TooManyFiles`].
    pub max_files: usize,
    /// Every git process of the read is killed past it.
    pub timeout: Duration,
}

impl Default for ScanCaps {
    fn default() -> Self {
        Self {
            max_blob_bytes: Some(DEFAULT_MAX_BLOB_BYTES), // github_max_blob_mb = 256
            max_files: 200_000,                           // github_max_files = 200000
            timeout: Duration::from_secs(300),            // github_scan_timeout_s = 300
        }
    }
}

/// Scan step reported to the progress callback (SPEC-013, extended
/// SPEC-023): the five job steps, in execution order. `Clone`
/// is emitted by the API orchestrator before the copy acquisition
/// (ephemeral clone or mirror fetch, GitHub sources only);
/// `Files` carries the `(done, total)` counter; the log, roadmap and
/// write passes are reported at their start (file counters make no
/// sense there). `key()` is the SSE payload (`scan.progress.step`),
/// `label()` the user-facing label (failure messages, screens) — the
/// vocabulary is the SAME across all screens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanStep {
    /// Acquisition of the remote copy (ephemeral clone / mirror fetch).
    Clone,
    /// LOC pass — file counting (wc equivalent).
    Files {
        /// Files counted so far (≥ 1).
        done: u64,
        /// Total files to count.
        total: u64,
    },
    /// History pass (`git log --numstat`).
    Log,
    /// Roadmaps pass.
    Roadmap,
    /// Database write loop (backfill, snapshots, commits).
    Write,
}

impl ScanStep {
    /// The SSE event key (`scan.progress.step`, SPEC-023) —
    /// `clone` and `write` are ADDITIVE, `files`/`log`/`roadmap` unchanged.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Clone => "clone",
            Self::Files { .. } => "files",
            Self::Log => "log",
            Self::Roadmap => "roadmap",
            Self::Write => "write",
        }
    }

    /// The step's user-facing label (language of screens and
    /// failure messages, SPEC-023 §3) — never a setting identifier
    /// nor a git command name.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Clone => "Download repository",
            Self::Files { .. } => "Reading files",
            Self::Log => "Reading history",
            Self::Roadmap => "Roadmaps",
            Self::Write => "Writing snapshots",
        }
    }
}

/// Scan progress callback (SPEC-013): called from the scan
/// thread, a few times per scan (in file batches, never per file).
pub type ScanProgress<'a> = &'a (dyn Fn(ScanStep) + Send + Sync);

/// Scans a **local** project: file list, LOC, commit
/// history, roadmaps — and returns the complete result.
///
/// * `root`: root of the scanned repository;
/// * `config`: project globs + timezone;
/// * `window`: inclusive days of the project timezone;
/// * `now`: scan timestamp, **injected** (no test depends on
///   the real clock).
///
/// Side effects: none (repository and disk reading only; no
/// network, no write outside temp).
///
/// # Errors
/// [`ScanError::NoHead`] on an empty repository (0 commits), [`ScanError::Git`] on
/// CLI failure, [`ScanError::BadAuthorDate`] when an `%aI` is unreadable.
pub fn scan_project(
    root: &Path,
    config: &ProjectConfig,
    window: &ScanWindow,
    now: DateTime<FixedOffset>,
) -> Result<ScanResult, ScanError> {
    scan_project_progress(root, config, window, now, None)
}

/// [`scan_project`] with a progress callback (SPEC-013): three steps
/// (`Files` in batches of 256 files, then `Log`, then `Roadmap`).
pub fn scan_project_progress(
    root: &Path,
    config: &ProjectConfig,
    window: &ScanWindow,
    now: DateTime<FixedOffset>,
    progress: Option<ScanProgress>,
) -> Result<ScanResult, ScanError> {
    if window.last_day < window.first_day {
        return Err(ScanError::InvalidWindow);
    }

    // [1] HEAD — a repository without a readable HEAD is a project in error.
    let head_hash = git::rev_parse_head(root).map_err(|_| ScanError::NoHead)?;
    scan_disk(root, &head_hash, config, window, now, progress)
}

/// The SPEC-003 core for a LOCAL source, from a known sha:
/// disk reading (A − D, gitlinks excluded, wc per file).
fn scan_disk(
    root: &Path,
    sha: &str,
    config: &ProjectConfig,
    window: &ScanWindow,
    now: DateTime<FixedOffset>,
    progress: Option<ScanProgress>,
) -> Result<ScanResult, ScanError> {
    let tz = config.timezone;

    // [2] File list: A − D, regular files only (SPEC-065: the SAME
    // predicate as the remote source — 120000 symlinks and 160000
    // gitlinks never enter the list), then blacklist.
    let staged = git::ls_files_staged(root)?;
    let deleted = git::ls_files_deleted(root)?;
    let mut warnings: Vec<String> = staged.warnings;
    warnings.extend(deleted.warnings);

    let deleted_paths: std::collections::HashSet<&str> =
        deleted.entries.iter().map(|e| e.path.as_str()).collect();
    let tracked: Vec<String> = staged
        .entries
        .iter()
        .filter(|e| git::is_regular_file(e.mode))
        .map(|e| e.path.clone())
        .filter(|p| !deleted_paths.contains(p.as_str()))
        .collect();

    let blacklist = GlobSet::new(&config.blacklist_globs);
    let tests = GlobSet::new(&config.tests_globs);
    let roadmaps_globs = GlobSet::new(&config.roadmap_globs);

    // [3] LOC counting — after blacklist, a single pass per file.
    // Progress (SPEC-013): one event per file batch.
    let loc_files: Vec<String> = tracked
        .iter()
        .filter(|p| !blacklist.is_match(p))
        .cloned()
        .collect();
    let files_report: Option<Box<dyn Fn(u64, u64) + '_>> =
        progress.map(|report| -> Box<dyn Fn(u64, u64) + '_> {
            Box::new(move |done: u64, total: u64| report(ScanStep::Files { done, total }))
        });
    let counted = loc::count_files_with_progress(
        root,
        &loc_files,
        DEFAULT_MAX_BLOB_BYTES,
        files_report.as_deref(),
    );
    warnings.extend(counted.warnings);

    let mut code_lines = 0u64;
    let mut test_lines = 0u64;
    for (path, lines) in counted.counts {
        if tests.is_match(&path) {
            test_lines += lines;
        } else {
            code_lines += lines;
        }
    }
    let total_lines = code_lines + test_lines;

    // [4] Commit history — the shared aggregate (local source:
    // DEFAULT_TIMEOUT, SPEC-003 oracle intact).
    if let Some(report) = progress {
        report(ScanStep::Log);
    }
    let aggregate = aggregate_log(
        root,
        sha,
        &blacklist,
        &tests,
        window,
        tz,
        git::DEFAULT_TIMEOUT,
    )?;
    warnings.extend(aggregate.warnings);

    // [5] Roadmaps — tracked files (blacklist not applied: a
    // blacklisted .md roadmap stays parsed, like the oracle).
    if let Some(report) = progress {
        report(ScanStep::Roadmap);
    }
    let roadmaps = read_roadmaps(root, &tracked, &roadmaps_globs, &mut warnings);

    Ok(ScanResult {
        head_hash: sha.to_string(),
        created_at: rfc3339(&now),
        total_lines,
        code_lines,
        test_lines,
        days: aggregate.days,
        commits: aggregate.commits,
        roadmaps,
        warnings,
    })
}

/// **Remote** source (SPEC-014): the same scan, but contents come from
/// the git OBJECTS of a bare repository (`root` = ephemeral clone or persistent
/// mirror), NEVER from disk:
///
/// ```text
/// git ls-tree -r <sha>   → (mode, blob sha, path)
/// git cat-file --batch   → streamed contents, ONE blob in memory
/// ```
///
/// - modes `120000` (symlink) and `160000` (gitlink): ignored
///   SILENTLY (no "unreadable" warning — the SPEC-014
///   proof no. 3 demands it): no local file can be read through this path;
/// - blob beyond [`ScanCaps::max_blob_bytes`]: ignored + warning, the
///   scan continues;
/// - more than [`ScanCaps::max_files`] entries: [`ScanError::TooManyFiles`].
///
/// Roadmaps: tracked files are parsed even when blacklisted (same rule
/// as the local source).
pub fn scan_objects(
    root: &Path,
    sha: &str,
    config: &ProjectConfig,
    window: &ScanWindow,
    now: DateTime<FixedOffset>,
    caps: &ScanCaps,
) -> Result<ScanResult, ScanError> {
    scan_objects_progress(root, sha, config, window, now, caps, None)
}

/// [`scan_objects`] with a progress callback (SPEC-013): the
/// cat-file pass reports `Files` in batches of 256 blobs, then `Log` and `Roadmap`.
pub fn scan_objects_progress(
    root: &Path,
    sha: &str,
    config: &ProjectConfig,
    window: &ScanWindow,
    now: DateTime<FixedOffset>,
    caps: &ScanCaps,
    progress: Option<ScanProgress>,
) -> Result<ScanResult, ScanError> {
    let timeout = caps.timeout;
    if window.last_day < window.first_day {
        return Err(ScanError::InvalidWindow);
    }
    let tz = config.timezone;

    // [1] File list from the TREE (never disk).
    let tree = git::ls_tree(root, sha, timeout)?;
    let mut warnings = tree.warnings;
    if tree.entries.len() > caps.max_files {
        return Err(ScanError::TooManyFiles {
            count: tree.entries.len(),
            max: caps.max_files,
        });
    }
    // Regular files only (100644/100755): 120000 (symlink) and
    // 160000 (gitlink) skipped silently (I2) — the SAME predicate as
    // the local source (SPEC-065).
    let tracked: Vec<git::TreeEntry> = tree
        .entries
        .into_iter()
        .filter(|entry| git::is_regular_file(entry.mode))
        .collect();

    let blacklist = GlobSet::new(&config.blacklist_globs);
    let tests = GlobSet::new(&config.tests_globs);
    let roadmaps_globs = GlobSet::new(&config.roadmap_globs);

    // [2] ONE single cat-file pass: LOC (after blacklist) + roadmaps, one
    // blob at a time (memory bounded to the biggest served blob).
    let mut code_lines = 0u64;
    let mut test_lines = 0u64;
    let mut roadmaps: Vec<Roadmap> = Vec::new();
    let blobs: Vec<git::TreeEntry> = tracked
        .into_iter()
        .filter(|entry| !blacklist.is_match(&entry.path) || roadmaps_globs.is_match(&entry.path))
        .collect();
    let blob_total = blobs.len() as u64;
    let requested: Vec<&str> = blobs.iter().map(|entry| entry.object.as_str()).collect();
    // Progress (SPEC-013): the cat-file pass IS the files pass on the
    // objects side — one event per blob batch (never per blob).
    let files_report: Option<Box<dyn Fn(u64, u64) + '_>> =
        progress.map(|report| -> Box<dyn Fn(u64, u64) + '_> {
            Box::new(move |done: u64, total: u64| report(ScanStep::Files { done, total }))
        });
    let mut served: u64 = 0;
    let mut index = 0_usize;
    let mut warnings_blob: Vec<String> = Vec::new();
    let outcome = git::cat_file_batch(root, &requested, timeout, &mut |object| {
        let Some(entry) = blobs.get(index) else {
            return;
        };
        index += 1;
        served += 1;
        if let Some(report) = files_report.as_deref()
            && (served.is_multiple_of(256) || served == blob_total)
        {
            report(served, blob_total);
        }
        // Blob ceiling: ignored + warning, the scan continues (SPEC-014).
        if let Some(max) = caps.max_blob_bytes
            && object.bytes.len() as u64 > max
        {
            warnings_blob.push(format!(
                "blob ignored ({} bytes > github_max_blob_mb): {}",
                object.bytes.len(),
                entry.path
            ));
            return;
        }
        if roadmaps_globs.is_match(&entry.path) {
            match std::str::from_utf8(&object.bytes) {
                Ok(content) => {
                    let doc = roadmap::parse(content);
                    roadmaps.push(Roadmap {
                        file: entry.path.clone(),
                        percent: doc.percent,
                        sections: doc
                            .sections
                            .into_iter()
                            .map(|s| RoadmapSection {
                                title: s.title,
                                done: s.done,
                                todo: s.todo,
                            })
                            .collect(),
                        raw: doc.raw,
                    });
                }
                Err(_) => warnings_blob.push(format!(
                    "roadmap: unreadable file skipped (not UTF-8): {}",
                    entry.path
                )),
            }
        }
        if !blacklist.is_match(&entry.path) {
            // Strict `wc -l` equivalent: 0x0A bytes counted over the
            // BLOB content (identical to the disk content at the same sha).
            let lines = object.bytes.iter().filter(|&&byte| byte == 0x0A).count() as u64;
            if tests.is_match(&entry.path) {
                test_lines += lines;
            } else {
                code_lines += lines;
            }
        }
    })
    .map_err(map_scan_git_error)?;
    warnings.extend(outcome.warnings);
    warnings.extend(warnings_blob);

    // [3] Commit history — the shared aggregate, at the explicit sha
    // (SPEC-023: under the SCAN CEILING, no more 10 s inheritance; a
    // timeout there is carried by the `Reading history` step).
    if let Some(report) = progress {
        report(ScanStep::Log);
    }
    let aggregate =
        aggregate_log(root, sha, &blacklist, &tests, window, tz, timeout).map_err(|error| {
            match error {
                ScanError::Git(git::GitError::Timeout { .. }) => ScanError::GitTimeout {
                    step: ScanStep::Log.label(),
                },
                other => other,
            }
        })?;
    warnings.extend(aggregate.warnings);

    // Roadmaps parsed during the cat-file pass: the step is reported
    // after the fact (at least one tracked roadmap), for an event order
    // identical to the local source (Files → Log → Roadmap).
    if let Some(report) = progress
        && !roadmaps.is_empty()
    {
        report(ScanStep::Roadmap);
    }

    Ok(ScanResult {
        head_hash: sha.to_string(),
        created_at: rfc3339(&now),
        total_lines: code_lines + test_lines,
        code_lines,
        test_lines,
        days: aggregate.days,
        commits: aggregate.commits,
        roadmaps,
        warnings,
    })
}

/// The git errors of the objects pass: a timeout is a clear ceiling
/// failure (the process is killed) carried by the step that was running
/// (`ls-tree`/`cat-file` = files pass), the rest bubbles up as is.
fn map_scan_git_error(error: git::GitError) -> ScanError {
    match error {
        git::GitError::Timeout { .. } => ScanError::GitTimeout {
            step: ScanStep::Files { done: 0, total: 0 }.label(),
        },
        other => ScanError::Git(other),
    }
}

/// The aggregate of a window: commits, per-day activity, warnings.
pub struct LogAggregate {
    pub commits: Vec<Commit>,
    pub days: Vec<DailyActivity>,
    pub warnings: Vec<String>,
}

/// The SHARED numstat aggregate (SPEC-003): the same code serves the local
/// source (`rev = HEAD`) and the remote source (`rev = <sha>` — in a
/// bare clone, HEAD points at the default branch, so the scanned revision is passed
/// explicitly; the command is identical to a detached HEAD).
/// `timeout` (SPEC-023): scan ceiling for a remote source (the
/// blobs are already local, the pass stays LOCAL to the clone — but on a
/// big history it exceeds the 10 s inheritance, which killed it while lying
/// about the delay), [`git::DEFAULT_TIMEOUT`] for a local source (SPEC-003
/// oracle intact).
fn aggregate_log(
    root: &Path,
    rev: &str,
    blacklist: &GlobSet,
    tests: &GlobSet,
    window: &ScanWindow,
    tz: Tz,
    timeout: Duration,
) -> Result<LogAggregate, ScanError> {
    let (since_iso, _) = day_bounds(window.first_day, tz);
    let (_, until_iso) = day_bounds(window.last_day, tz);
    let raw_log = git::log_numstat_at(root, rev, &since_iso, &until_iso, timeout)?;
    let parsed = numstat::parse_log(&raw_log);
    let warnings = parsed.warnings;

    let mut commits = Vec::new();
    let mut days: BTreeMap<NaiveDate, DailyActivity> = BTreeMap::new();
    for record in &parsed.commits {
        let day = day_of_commit(&record.hash, &record.author_date, tz)?;
        if day < window.first_day || day > window.last_day {
            // Day outside the window: never present (author date out of
            // bounds, even if the committer date made git retain the commit).
            continue;
        }
        let commit = commit_from_record(record, blacklist);
        let (test_added, test_deleted, touches_tests) = test_deltas_of(record, blacklist, tests);
        let bucket = days.entry(day).or_insert_with(|| empty_day(day));
        bucket.added += commit.additions;
        bucket.deleted += commit.deletions;
        bucket.commit_count += 1;
        bucket.test_added += test_added;
        bucket.test_deleted += test_deleted;
        if touches_tests {
            bucket.test_commits += 1;
        }
        commits.push(commit);
    }

    // One aggregate per window day, chronological (zeros included).
    let day_list = window.days();
    let activity: Vec<DailyActivity> = day_list
        .iter()
        .map(|day| days.remove(day).unwrap_or_else(|| empty_day(*day)))
        .collect();
    Ok(LogAggregate {
        commits,
        days: activity,
        warnings,
    })
}

/// A commit's numstat filtered by the blacklist: raw
/// additions/deletions (no inverted sign), binary = 0, rename at the new path,
/// `files_changed` = non-blacklisted files (binaries included).
fn commit_from_record(record: &LogCommit, blacklist: &GlobSet) -> Commit {
    let mut additions = 0u64;
    let mut deletions = 0u64;
    let mut files_changed = 0u32;
    for entry in &record.changes {
        if blacklist.is_match(&entry.path) {
            continue; // filtered files do not contribute
        }
        additions += entry.added.unwrap_or(0);
        deletions += entry.deleted.unwrap_or(0);
        files_changed += 1;
    }
    Commit {
        hash: record.hash.clone(),
        author: record.author.clone(),
        date: record.author_date.clone(), // original offset kept
        message: record.subject.clone(),
        additions,
        deletions,
        files_changed,
    }
}

/// A commit's test deltas (after blacklist): one test file flips the
/// commit to "test", binaries included (+0/−0 but presence).
fn test_deltas_of(record: &LogCommit, blacklist: &GlobSet, tests: &GlobSet) -> (u64, u64, bool) {
    let mut added = 0u64;
    let mut deleted = 0u64;
    let mut touches = false;
    for entry in &record.changes {
        if blacklist.is_match(&entry.path) {
            continue;
        }
        let added_entry = entry.added.unwrap_or(0);
        let deleted_entry = entry.deleted.unwrap_or(0);
        if tests.is_match(&entry.path) {
            added += added_entry;
            deleted += deleted_entry;
            touches = true;
        }
    }
    (added, deleted, touches)
}

fn empty_day(day: NaiveDate) -> DailyActivity {
    DailyActivity {
        date: day.format("%Y-%m-%d").to_string(),
        added: 0,
        deleted: 0,
        commit_count: 0,
        test_added: 0,
        test_deleted: 0,
        test_commits: 0,
    }
}

/// Reads and parses every tracked roadmap file; a vanished, non-regular
/// (SPEC-065: symlink on disk, FIFO, device), under a symlinked directory,
/// or non-UTF-8 file pushes a warning (no failure).
fn read_roadmaps(
    root: &Path,
    tracked: &[String],
    globs: &GlobSet,
    warnings: &mut Vec<String>,
) -> Vec<Roadmap> {
    let mut roadmaps = Vec::new();
    let mut guard = loc::AncestorGuard::new();
    for path in tracked.iter().filter(|p| globs.is_match(p)) {
        let absolute = root.join(path);
        // SPEC-065: regular file AND real ancestors — a roadmap under a
        // directory replaced by a symlink is refused before any read.
        let content = match guard
            .check(root, path)
            .and_then(|()| loc::read_regular_text(&absolute, DEFAULT_MAX_BLOB_BYTES))
        {
            Ok(content) => content,
            Err(error) => {
                warnings.push(format!(
                    "roadmap: unreadable file skipped ({error}): {path}"
                ));
                continue;
            }
        };
        let doc = roadmap::parse(&content);
        roadmaps.push(Roadmap {
            file: path.clone(),
            percent: doc.percent,
            sections: doc
                .sections
                .into_iter()
                .map(|s| RoadmapSection {
                    title: s.title,
                    done: s.done,
                    todo: s.todo,
                })
                .collect(),
            raw: doc.raw,
        });
    }
    roadmaps
}

/// The default timezone, exposed for callers that build
/// configs without going through [`ProjectConfig::with_defaults`].
#[must_use]
pub fn default_timezone() -> Tz {
    crate::config::ProjectConfig::timezone_from_str(DEFAULT_TIMEZONE)
        .expect("default timezone is valid IANA")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::ScanWindow;
    use crate::metrics::local_midnight;

    #[test]
    fn midnight_bound_dates_are_window_dates() {
        let tz = default_timezone();
        let first = NaiveDate::from_ymd_opt(2026, 12, 5).unwrap();
        let last = NaiveDate::from_ymd_opt(2026, 12, 6).unwrap();
        let (since, _) = day_bounds(first, tz);
        let (_, until) = day_bounds(last, tz);
        assert_eq!(since, "2026-12-05T00:00:00+01:00");
        assert_eq!(until, "2026-12-07T00:00:00+01:00");
        assert_eq!(
            local_midnight(last, tz).format("%Y-%m-%d").to_string(),
            "2026-12-06"
        );
    }

    #[test]
    fn window_reversed_is_invalid() {
        let config = ProjectConfig::with_defaults();
        let root = std::path::Path::new("/nonexistent");
        let window = ScanWindow {
            first_day: NaiveDate::from_ymd_opt(2026, 1, 5).unwrap(),
            last_day: NaiveDate::from_ymd_opt(2026, 1, 4).unwrap(),
        };
        let now = DateTime::parse_from_rfc3339("2026-01-05T18:00:00+01:00").unwrap();
        match scan_project(root, &config, &window, now) {
            Err(ScanError::InvalidWindow) => {}
            other => panic!("expected InvalidWindow, got {other:?}"),
        }
    }
}
