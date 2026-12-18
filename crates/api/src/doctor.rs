//! `nexus doctor` (SPEC-013): table diagnostic — the 9 checks
//! of the spec + reading the budgets (`last scan`). Each line
//! carries its remedy; exit 0 if all green, 1 otherwise (the CLI infers).
//!
//! The LOGIC lives here (testable without a binary, in-memory/TempDir
//! database); the CLI only prints [`format_report`] and computes the exit.
//! The GitHub token boolean is displayed, NEVER its value (SPEC-009).

use std::path::{Path, PathBuf};

use nexus_core::MirrorManager;
use nexus_store::Store;

/// A line of the report: green (`ok`) or red (with a remedy).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DoctorLine {
    /// Green = `ok: true`.
    pub ok: bool,
    /// The text after the label (`ok (2.56.1)`, `MISSING`, `FAIL — …`).
    pub text: String,
    /// The remedy, printed indented under a red line.
    pub remedy: Option<String>,
}

/// A check: its label (`git`, `db`…) and its lines (the project
/// taxonomy may produce one line PER failing project).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DoctorCheck {
    pub label: &'static str,
    pub lines: Vec<DoctorLine>,
}

impl DoctorCheck {
    fn single(label: &'static str, ok: bool, text: String, remedy: Option<String>) -> Self {
        Self {
            label,
            lines: vec![DoctorLine { ok, text, remedy }],
        }
    }
}

/// The full report: `[label, lines…]`, to print and reduce to an
/// exit (`report_ok`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DoctorReport {
    pub checks: Vec<DoctorCheck>,
}

impl DoctorReport {
    /// `true` when every line is green — exit 0.
    #[must_use]
    pub fn ok(&self) -> bool {
        self.checks
            .iter()
            .all(|check| check.lines.iter().all(|line| line.ok))
    }

    /// The text to print (one line per output, remedies indented).
    #[must_use]
    pub fn format(&self) -> String {
        let mut out = String::new();
        for check in &self.checks {
            for (index, line) in check.lines.iter().enumerate() {
                // The follow-up lines (projects with multiple errors)
                // keep the alignment: label padded with spaces.
                let label = if index == 0 {
                    check.label.to_string()
                } else {
                    " ".repeat(check.label.len())
                };
                out.push_str(&format!("{label}: {}\n", line.text));
                if let Some(remedy) = &line.remedy {
                    out.push_str(&format!("  remedy: {remedy}\n"));
                }
            }
        }
        out
    }
}

/// Doctor context: the database (already opened or not), the keyring, the
/// cache, the binary version — injected for testability.
pub struct DoctorContext<'a> {
    /// Data directory (`<dir>/nexus.db`).
    pub data_dir: &'a Path,
    /// The token store (real keyring in the binaries, memory in tests).
    pub tokens: &'a dyn nexus_core::TokenStore,
    /// GitHub cache directory (mirrors).
    pub cache_dir: PathBuf,
    /// Binary version (env!("CARGO_PKG_VERSION") on the CLI side).
    pub version: &'a str,
    /// The semantic revision (SPEC-003).
    pub semantics_revision: u32,
}

/// The 9 table checks + reading the last run (budgets).
/// NO panic: every failure becomes a red line with a remedy.
pub async fn run_checks(context: DoctorContext<'_>) -> DoctorReport {
    let mut checks = Vec::new();

    // [1] git binary present + version.
    checks.push(check_git());

    // [2] data directory exists and is writable.
    checks.push(check_data_dir(context.data_dir));

    // [3]/[4] SQLite database opens + integrity_check; schema version.
    let db_path = context.data_dir.join("nexus.db");
    let opened = match Store::open(&db_path).await {
        Ok(store) => Some(store),
        Err(error) => {
            checks.push(DoctorCheck::single(
                "db",
                false,
                format!(
                    "FAIL — cannot open ({error}) — schema v{} expected by this binary",
                    nexus_store::expected_schema_version()
                ),
                Some(
                    "close every running instance then retry; corrupted database = restore \
                     a backup of nexus.db* (no tool repairs it automatically)"
                        .to_string(),
                ),
            ));
            checks.push(DoctorCheck::single(
                "schema",
                false,
                "n/a — database unavailable".to_string(),
                Some("the db line above carries the remedy".to_string()),
            ));
            None
        }
    };
    if let Some(store) = &opened {
        checks.push(check_db_integrity(&db_path, store).await);
        checks.push(check_schema(store).await);
    }
    // [5] keyring reachable + token present (boolean, NEVER the value).
    checks.push(check_token(context.tokens));
    if let Some(store) = &opened {
        // [6] mirrors (needs the settings KV, hence the database).
        checks.push(check_mirrors(store, &context.cache_dir).await);
        // [7] failing projects — taxonomy + remedy (one line per project).
        checks.push(check_projects(store).await);
        // [8] project timezones — validated IANA.
        checks.push(check_timezones(store).await);
    } else {
        for label in ["mirrors", "projects", "tz"] {
            checks.push(DoctorCheck::single(
                label,
                false,
                "n/a — database unavailable".to_string(),
                Some("the db line above carries the remedy".to_string()),
            ));
        }
    }
    // Budgets: last logged run (SPEC-004 reread by the doctor).
    if let Some(store) = &opened {
        checks.push(check_last_scan_run(store).await);
    } else {
        checks.push(DoctorCheck::single(
            "last scan",
            false,
            "n/a — database unavailable".to_string(),
            Some("the db line above carries the remedy".to_string()),
        ));
    }
    // [9] binary version + semantic revision.
    checks.push(DoctorCheck::single(
        "version",
        true,
        format!(
            "nexus {} (semantics r{})",
            context.version, context.semantics_revision
        ),
        None,
    ));

    DoctorReport { checks }
}

/// [1] `git --version` → `ok (2.56.1)` / `MISSING` + install remedy.
fn check_git() -> DoctorCheck {
    let output = std::process::Command::new("git").arg("--version").output();
    match output {
        Ok(output) if output.status.success() => {
            let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
            let version = text.split_whitespace().nth(2).unwrap_or("?").to_string();
            DoctorCheck::single("git", true, format!("ok ({version})"), None)
        }
        _ => DoctorCheck::single(
            "git",
            false,
            "MISSING".to_string(),
            Some(
                "install git — Debian/Ubuntu: `apt install git` · macOS: \
                  `brew install git` · Windows: `winget install Git.Git`"
                    .to_string(),
            ),
        ),
    }
}

/// [2] the directory exists AND is writable (real write test).
/// "First run" mission choice: an ABSENT directory IS CREATED
/// (0700 on Unix, recursive — exactly the rules of `nexus serve`,
/// [`nexus_core::dirs::ensure_data_dir`]): doctor is the first-contact
/// diagnostic, it leaves a fresh machine READY (database, lock and
/// logs may follow) instead of sending the user back to `mkdir`;
/// the `data dir` line turns green and the db/schema checks
/// run against a fresh database rather than "n/a". Only an
/// IMPOSSIBLE creation (non-writable parent, path occupied by a
/// file) stays red — naming the path AND the cause. An already existing
/// directory is NEVER re-chmodded (inherited permissions respected).
fn check_data_dir(data_dir: &Path) -> DoctorCheck {
    if let Err(error) = nexus_core::dirs::ensure_data_dir(data_dir) {
        return DoctorCheck::single(
            "data dir",
            false,
            format!("FAIL — cannot create ({}): {error}", data_dir.display()),
            Some(format!(
                "give the current user write access to the parent directory of {} \
                 (mkdir -p && chown -R $USER && chmod u+rwx on the parent)",
                data_dir.display()
            )),
        );
    }
    let probe = data_dir.join(".doctor-write-probe");
    match std::fs::write(&probe, b"probe") {
        Ok(()) => {
            let _ = std::fs::remove_file(&probe);
            DoctorCheck::single(
                "data dir",
                true,
                format!("ok ({})", data_dir.display()),
                None,
            )
        }
        Err(error) => DoctorCheck::single(
            "data dir",
            false,
            format!("FAIL — not writable ({error})"),
            Some(format!(
                "give the directory to the current user: chown -R $USER {} && chmod u+rwX {}",
                data_dir.display(),
                data_dir.display()
            )),
        ),
    }
}

/// [3] `PRAGMA integrity_check` on the opened database.
async fn check_db_integrity(db_path: &Path, store: &Store) -> DoctorCheck {
    match store.integrity_check().await {
        Ok(status) if status == "ok" => DoctorCheck::single(
            "db",
            true,
            format!("ok ({} — integrity_check: ok)", db_path.display()),
            None,
        ),
        Ok(status) => DoctorCheck::single(
            "db",
            false,
            format!("FAIL — integrity_check: {status}"),
            Some(format!(
                "database {} is corrupted — close every instance, restore a backup \
                 (nexus.db + nexus.db-wal); otherwise move the files away and let it be \
                 recreated (data lost)",
                db_path.display()
            )),
        ),
        Err(error) => DoctorCheck::single(
            "db",
            false,
            format!("FAIL — integrity_check failed ({error})"),
            Some("see the db line remedy (corruption) — restore a backup".to_string()),
        ),
    }
}

/// [4] schema version vs the one expected by the binary → `ok` / "run migrate".
async fn check_schema(store: &Store) -> DoctorCheck {
    let expected = nexus_store::expected_schema_version();
    match store.applied_schema_version().await {
        Ok(version) if version == expected => {
            DoctorCheck::single("schema", true, format!("ok (v{version})"), None)
        }
        Ok(version) => DoctorCheck::single(
            "schema",
            false,
            format!("FAIL — database v{version}, binary expects v{expected} — run migrate"),
            Some(
                "let an up-to-date binary reopen the database (`nexus serve` or `nexus scan`): \
                 forward-only migrations apply on their own at startup"
                    .to_string(),
            ),
        ),
        Err(error) => DoctorCheck::single(
            "schema",
            false,
            format!("FAIL — cannot read ({error})"),
            Some("the db line carries the remedy (corruption or lock)".to_string()),
        ),
    }
}

/// [6] mirrors: count + usage vs quota (`mirrors: 4 repos, 312 MB / 2048 MB`).
async fn check_mirrors(store: &Store, cache_dir: &Path) -> DoctorCheck {
    let mirrors = MirrorManager::new(cache_dir.to_path_buf());
    let count = mirrors.list_mirrors().len();
    let used_mb = mirrors.usage_bytes() / 1_048_576;
    let settings = crate::settings::GithubSettings::load(store)
        .await
        .map(|settings| settings.quota_mb)
        .unwrap_or(crate::settings::DEFAULT_MIRROR_QUOTA_MB);
    let quota_mb = settings;
    let over = used_mb > quota_mb;
    DoctorCheck::single(
        "mirrors",
        !over,
        format!("{count} repos, {used_mb} MB / {quota_mb} MB"),
        over.then(|| {
            "mirror quota exceeded — raise `mirror_quota_mb` (/api/settings) or              purge: Storage view, DELETE /api/storage/mirrors/…".to_string()
        }),
    )
}

/// [7] failing projects: taxonomy + remedy, one line per project.
async fn check_projects(store: &Store) -> DoctorCheck {
    let projects = match store.list_projects().await {
        Ok(rows) => rows,
        Err(error) => {
            return DoctorCheck::single(
                "projects",
                false,
                format!("FAIL — cannot read ({error})"),
                Some("the db line carries the remedy".to_string()),
            );
        }
    };
    let mut lines = Vec::new();
    for project in &projects {
        if project.status == "ok" {
            continue;
        }
        let (case, remedy) = match project.error.as_deref() {
            Some(error) => (classify_project_error(error), remedy_for(error)),
            None => (
                "unknown",
                "re-run a project scan (POST /api/projects/:id/scan)",
            ),
        };
        lines.push(DoctorLine {
            ok: false,
            text: format!(
                "FAIL — project {} ({}): {}",
                project.id,
                project.name,
                project.error.as_deref().unwrap_or("(no message)")
            ),
            remedy: Some(format!("[{case}] {remedy}")),
        });
    }
    if lines.is_empty() {
        lines.push(DoctorLine {
            ok: true,
            text: format!("ok ({} project(s) checked)", projects.len()),
            remedy: None,
        });
    }
    DoctorCheck {
        label: "projects",
        lines,
    }
}

/// [8] project timezones: validated IANA, default `Europe/Paris`.
async fn check_timezones(store: &Store) -> DoctorCheck {
    let projects = match store.list_projects().await {
        Ok(rows) => rows,
        Err(error) => {
            return DoctorCheck::single(
                "tz",
                false,
                format!("FAIL — cannot read ({error})"),
                Some("the db line carries the remedy".to_string()),
            );
        }
    };
    let mut lines = Vec::new();
    let mut distinct: Vec<String> = Vec::new();
    for project in &projects {
        let value = project.timezone.as_str();
        let parsed = value.parse::<chrono_tz::Tz>().is_ok();
        if !distinct.contains(&value.to_string()) {
            distinct.push(value.to_string());
        }
        if !parsed {
            lines.push(DoctorLine {
                ok: false,
                text: format!(
                    "invalid: {value} (project {} \"{}\")",
                    project.id, project.name
                ),
                remedy: Some(format!(
                    "fix the project timezone {}: PATCH /api/projects/{} \
                     {{\"timezone\": \"Europe/Paris\"}} (valid IANA)",
                    project.id, project.id
                )),
            });
        }
    }
    if lines.is_empty() {
        let text = if distinct.is_empty() {
            "ok (no project — default Europe/Paris)".to_string()
        } else if distinct.len() == 1 {
            format!("ok ({})", distinct[0])
        } else {
            format!("ok ({}, +{} others)", distinct[0], distinct.len() - 1)
        };
        lines.push(DoctorLine {
            ok: true,
            text,
            remedy: None,
        });
    }
    DoctorCheck { label: "tz", lines }
}

/// Budgets: the last logged run (`scan_runs`, SPEC-004) reread by the
/// doctor. A WARM scan beyond the 200 ms/repo budget turns red
/// (SPEC-013: "last scan: X ms (budget Y)").
async fn check_last_scan_run(store: &Store) -> DoctorCheck {
    match store.latest_scan_run().await {
        Ok(Some(run)) => {
            let kind = run.kind.as_str();
            let duration = run.duration_ms.unwrap_or(-1);
            let project = store.get_project(run.project_id).await.ok().flatten();
            let name = project.map_or_else(
                || run.project_id.to_string(),
                |row| format!("{} \"{}\"", row.id, row.name),
            );
            let is_warm = run.kind().ok() == Some(nexus_store::ScanKind::Warm);
            let (ok, remedy) = if is_warm && duration > WARM_SCAN_BUDGET_MS {
                (
                    false,
                    Some(
                        "warm scan > 200 ms/repo — the fast path (unchanged sha) only \
                         applies to GitHub sources; for a slow local source: a perf spec \
                         (incremental cache) before any new feature"
                            .to_string(),
                    ),
                )
            } else {
                (true, None)
            };
            let budget_note = if is_warm {
                format!(" (budget {WARM_SCAN_BUDGET_MS} ms)")
            } else {
                String::new()
            };
            DoctorCheck::single(
                "last scan",
                ok,
                format!(
                    "project {name} — {status}, {kind}, {duration} ms{budget_note}",
                    status = run.status.as_str(),
                ),
                remedy,
            )
        }
        Ok(None) => DoctorCheck::single(
            "last scan",
            true,
            "no run in database (never scanned)".to_string(),
            None,
        ),
        Err(error) => DoctorCheck::single(
            "last scan",
            false,
            format!("FAIL — cannot read ({error})"),
            Some("the db line carries the remedy".to_string()),
        ),
    }
}

/// WARM scan budget per repo (SPEC-013: `< 200 ms per repo`).
pub const WARM_SCAN_BUDGET_MS: i64 = 200;

/// [5] keyring reachable + token present (boolean, NEVER the value).
fn check_token(tokens: &dyn nexus_core::TokenStore) -> DoctorCheck {
    match tokens.present() {
        Ok(true) => DoctorCheck::single("github token", true, "present".to_string(), None),
        Ok(false) => DoctorCheck::single(
            "github token",
            true,
            "absent".to_string(),
            Some(
                "for PRIVATE repos: `nexus login` (device flow, SPEC-009); \
             public repos stay scannable without a token"
                    .to_string(),
            ),
        ),
        Err(error) => DoctorCheck::single(
            "github token",
            false,
            format!("FAIL — {error}"),
            Some(
                "the OS keyring does not respond — check the service (gnome-keyring / \
                 kwallet / Windows Credential Manager); no file fallback (SPEC-009)"
                    .to_string(),
            ),
        ),
    }
}

// ---------------------------------------------------------------------------
// Taxonomy of unavailable projects (SPEC-013): the 9 named cases +
// doctor remedies. The classification is pure: it works on the TEXT of
// the message (`projects.error`), the same one the injection
// tests check.
// ---------------------------------------------------------------------------

/// The taxonomy case identified in a project error message
/// (`Some(&'static str)` = the exact spec label, `None` = unclassified
/// case — generic remedy).
#[must_use]
pub fn classify_project_error(error: &str) -> &'static str {
    let error = error.trim();
    if error.starts_with("repo missing") {
        "repo missing"
    } else if error.starts_with("not a repo") {
        "not a repo"
    } else if error.starts_with("git binary missing") || error.starts_with("git: cannot spawn") {
        "git binary missing"
    } else if error.starts_with("permission denied") {
        "permission denied"
    } else if error.starts_with("github network") {
        "github network"
    } else if error.starts_with("github rate limited") {
        "github rate limited"
    } else if error.starts_with("github private — authenticate") {
        "github private — authenticate"
    } else if error.starts_with("ref not found:") {
        "ref not found"
    } else if error.contains("quota exceeded") {
        "quota exceeded"
    } else {
        "unclassified"
    }
}

/// The doctor remedy of a project error message — one per
/// taxonomy case (9 named cases) + a generic remedy for the rest.
#[must_use]
pub fn remedy_for(error: &str) -> &'static str {
    match classify_project_error(error) {
        "repo missing" => {
            "restore the repository directory (or recreate the project at the right path); \
             if the repo is really gone: DELETE /api/projects/:id"
        }
        "not a repo" => {
            "the path is not a git repository — `git init` if it should be one, \
             or fix the path (PATCH /api/projects/:id {\"path\": …})"
        }
        "git binary missing" => {
            "install git — Debian/Ubuntu: `apt install git` · macOS: `brew install git` · \
             Windows: `winget install Git.Git`, then re-run the scan"
        }
        "permission denied" => {
            "grant the current user access to the directory again: chown -R $USER <path> && chmod -R u+rwX <path>"
        }
        "github network" => {
            "GitHub is unreachable — check the connection / proxy; \
             the next scan retries (no invented numbers in the meantime)"
        }
        "github rate limited" => {
            "GitHub quota exhausted — wait for the displayed `retry after` deadline; \
             nexus sends NO request until then, then re-run the scan"
        }
        "github private — authenticate" => {
            "private repo: authenticate — `nexus login` (device flow SPEC-009) \
             or /settings → \"Connect GitHub\""
        }
        "ref not found" => {
            "the ref does not exist (any more) on the repository side — fix the ref \
             (PATCH /api/projects/:id {\"source\": …}); a force-push may have deleted it"
        }
        "quota exceeded" => {
            "mirror quota exceeded — raise `mirror_max_per_repo_mb` or `mirror_quota_mb` \
             (/api/settings), or purge the mirrors (Storage view)"
        }
        _ => {
            "re-run the project scan (POST /api/projects/:id/scan) after fixing \
              the cause; the project message carries the detail"
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// SPEC-013: the 9 taxonomy cases, EACH with its doctor remedy
    /// — the message injected by the scan is classified under the EXACT label.
    #[test]
    fn every_taxonomy_case_has_its_remedy() {
        let cases = [
            "repo missing",
            "not a repo",
            "git binary missing",
            "permission denied",
            "github network: connection refused",
            "github rate limited (retry after 3600s)",
            "github private — authenticate",
            "ref not found: refs/heads/main",
            "mirror quota exceeded: 4096 KiB estimated is above mirror_max_per_repo_mb (1 MiB)",
        ];
        for message in cases {
            let case = classify_project_error(message);
            assert_ne!(case, "unclassified", "unclassified case: {message}");
            let remedy = remedy_for(message);
            assert!(!remedy.is_empty(), "empty remedy for {message}");
            assert!(
                !remedy.contains("nexus login") || case == "github private — authenticate",
                "auth remedy on the wrong case ({case})"
            );
        }
    }

    #[test]
    fn unclassified_messages_get_the_generic_remedy() {
        assert_eq!(
            classify_project_error("unknown IANA timezone"),
            "unclassified"
        );
        assert!(!remedy_for("unknown IANA timezone").is_empty());
    }

    #[test]
    fn quota_exceeded_matches_both_quota_messages() {
        assert_eq!(
            classify_project_error("mirror quota exceeded: 1 MiB"),
            "quota exceeded"
        );
        assert_eq!(
            classify_project_error("mirror evicted (quota exceeded): owner/repo"),
            "quota exceeded"
        );
    }
}
