//! Taxonomy of unavailable projects (SPEC-013): EVERY case is
//! really INJECTED (deleted path, non-git directory, permission
//! denial, local HTTP 401 server, closed port, rate-limit buffer,
//! unknown ref, repo too big for the quota) and the EXACT MESSAGE
//! (`projects.error` / `scan_runs.error`) is verified — then the
//! matching doctor remedy is verified on the same message.
//!
//! No external network: the GitHub cases go through `file://` (local
//! bare upstreams), a small local HTTP 401/closed server on
//! `127.0.0.1` and the cache's rate-limit buffer.

use std::path::{Path, PathBuf};

use std::sync::Arc;

use nexus_core::auth::MemoryTokenStore;
use nexus_store::Store;

use nexus_api::doctor::{classify_project_error, remedy_for};
use nexus_api::scan::scan_project_to_store;
use nexus_api::server::{AppState, UiSource};

/// An in-memory bundle resolver (SPEC-022: the OS keyring does not
/// exist under tests) — GitHub sources here are public `file://`.
fn memory_github() -> Arc<nexus_core::GithubAuth> {
    Arc::new(nexus_core::GithubAuth::new(Arc::new(
        MemoryTokenStore::default(),
    )))
}

/// A disposable local git repository with a dated commit (author/committer).
fn local_repo(name: &str) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("tempdir");
    let work = dir.path().join(name);
    std::fs::create_dir_all(&work).expect("mkdir");
    git(&work, &["init", "-q", "-b", "main"]);
    std::fs::write(work.join("a.ts"), "un\ndeux\n").expect("write");
    git(&work, &["add", "-A"]);
    git(&work, &["commit", "-q", "-m", "init"]);
    (dir, work)
}

fn git(path: &Path, args: &[&str]) {
    let output = std::process::Command::new("git")
        .args(args)
        .current_dir(path)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "Ada Lovelace")
        .env("GIT_AUTHOR_EMAIL", "ada@example.com")
        .env("GIT_COMMITTER_NAME", "Ada Lovelace")
        .env("GIT_COMMITTER_EMAIL", "ada@example.com")
        .output()
        .expect("git");
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// Inserts a LOCAL project directly (no HTTP: the targeted message is
/// the SCAN's, not creation's).
async fn insert_local_project(store: &Store, name: &str, path: &Path) -> nexus_store::ProjectRow {
    let new = nexus_store::NewProject {
        legacy_id: None,
        name: name.to_string(),
        path: path.display().to_string(),
        source_kind: nexus_store::SourceKind::Local,
        github_owner: None,
        github_repo: None,
        github_ref: None,
        tests_globs: Vec::new(),
        blacklist: Vec::new(),
        roadmap_globs: Vec::new(),
        color: None,
        timezone: nexus_store::DEFAULT_TIMEZONE.to_string(),
        status: nexus_store::ProjectStatus::Ok,
        error: None,
        imported_until: None,
        keep_offline: false,
    };
    store
        .upsert_project(&new, "2026-01-05T12:00:00+01:00")
        .await
        .expect("insert project");
    store
        .list_projects()
        .await
        .expect("list")
        .into_iter()
        .next()
        .expect("project row")
}

/// Inserts a GITHUB project (owner/repo/ref, `file://` via settings).
async fn insert_github_project(
    store: &Store,
    owner: &str,
    repo: &str,
    ref_: &str,
    keep_offline: bool,
) -> nexus_store::ProjectRow {
    let new = nexus_store::NewProject {
        legacy_id: None,
        name: format!("{owner}/{repo}"),
        // SPEC-014: a GitHub source occupies no stable on-disk path.
        path: String::new(),
        source_kind: nexus_store::SourceKind::Github,
        github_owner: Some(owner.to_string()),
        github_repo: Some(repo.to_string()),
        github_ref: Some(ref_.to_string()),
        tests_globs: Vec::new(),
        blacklist: Vec::new(),
        roadmap_globs: Vec::new(),
        color: None,
        timezone: nexus_store::DEFAULT_TIMEZONE.to_string(),
        status: nexus_store::ProjectStatus::Ok,
        error: None,
        imported_until: None,
        keep_offline,
    };
    store
        .upsert_project(&new, "2026-01-05T12:00:00+01:00")
        .await
        .expect("insert project");
    store
        .list_projects()
        .await
        .expect("list")
        .into_iter()
        .next()
        .expect("project row")
}

async fn scan_error(store: &Store, project: &nexus_store::ProjectRow) -> String {
    // Cache isolated per call — the directory MUST exist: git is run
    // there with `-C` (ls-remote runs before any clone, the manager
    // creates nothing itself).
    let cache = std::env::temp_dir().join(format!(
        "nexus-taxonomy-{}-{}",
        std::process::id(),
        project.id
    ));
    std::fs::create_dir_all(&cache).expect("cache dir");
    let mirrors = nexus_core::MirrorManager::new(cache);
    let report = scan_project_to_store(
        store,
        &mirrors,
        &memory_github(),
        project,
        nexus_api::scan::now_fixed(),
        nexus_api::scan::RunJournal::OpenNow {
            previous_status: None,
        },
        None,
    )
    .await;
    report.error.expect("scan must fail for this case")
}

// ---------------------------------------------------------------------------
// LOCAL cases — injected on the real disk.
// ---------------------------------------------------------------------------

/// Case 1 — `repo missing` (vanished path): exact message + remedy.
#[tokio::test]
async fn case_repo_missing() {
    let (_keep, work) = local_repo("gone");
    let dir = tempfile::tempdir().expect("tempdir");
    let store = Store::open(&dir.path().join("nexus.db"))
        .await
        .expect("store");
    let project = insert_local_project(&store, "gone", &work).await;
    // INJECTION: the directory vanishes AFTER project creation.
    std::fs::remove_dir_all(&work).expect("remove");
    let message = scan_error(&store, &project).await;
    assert_eq!(message, "repo missing", "exact message expected: {message}");
    assert_eq!(classify_project_error(&message), "repo missing");
    assert_eq!(
        remedy_for(&message),
        nexus_api::doctor::remedy_for("repo missing")
    );
    assert!(
        remedy_for(&message).contains("restore the repository directory"),
        "doctor remedy of the case: {}",
        remedy_for(&message)
    );
}

/// Case 2 — `not a repo` (directory without `.git`): exact message + remedy.
#[tokio::test]
async fn case_not_a_repo() {
    let dir = tempfile::tempdir().expect("tempdir");
    let plain = dir.path().join("plain");
    std::fs::create_dir_all(&plain).expect("mkdir");
    std::fs::write(plain.join("x.ts"), "un\n").expect("write");
    let store = Store::open(&dir.path().join("nexus.db"))
        .await
        .expect("store");
    let project = insert_local_project(&store, "plain", &plain).await;
    let message = scan_error(&store, &project).await;
    assert_eq!(message, "not a repo", "exact message expected: {message}");
    assert_eq!(classify_project_error(&message), "not a repo");
    assert!(
        remedy_for(&message).contains("git init"),
        "doctor remedy of the case: {}",
        remedy_for(&message)
    );
}

/// Case 3 — `git binary missing`: the git process cannot be spawned.
/// Injection via an empty PATH is not possible IN-PROCESS (edition 2024:
/// unsafe `set_var` forbidden, `unsafe_code = forbid`): the
/// classification is tested on the real error (`Command::spawn` →
/// NotFound), and the CLI test (crates/cli/tests/cli.rs, PATH emptied
/// for the CHILD process) injects the case end to end.
#[test]
fn case_git_binary_missing() {
    let error =
        nexus_core::git::GitError::Spawn(std::io::Error::from(std::io::ErrorKind::NotFound));
    let message = nexus_api::scan::classify_local_git_failure(&error);
    assert_eq!(message, "git binary missing", "exact message expected");
    assert_eq!(classify_project_error(message), "git binary missing");
    assert!(
        remedy_for(message).contains("install git"),
        "doctor remedy of the case: {}",
        remedy_for(message)
    );
}

/// Case 4 — `permission denied`: exact message + remedy. The seeded
/// condition is PLATFORM-AWARE (SPEC-063): chmod 000 is Unix semantics
/// (Windows `set_permissions` only sets a read-only attribute — the
/// folder stays readable and the probe honestly answered "not a repo").
/// Unix keeps its chmod proof (silently skipped under root, where 000
/// blocks nothing); Windows induces a REAL Access Denied by holding the
/// probed directory with a `share_mode(0)` handle — every read
/// (`read_dir` of the classifier included) fails with a sharing
/// violation, the SAME taxonomy case.
#[tokio::test]
async fn case_permission_denied() {
    let dir = tempfile::tempdir().expect("tempdir");
    let locked = dir.path().join("locked");
    std::fs::create_dir_all(&locked).expect("mkdir");
    let store = Store::open(&dir.path().join("nexus.db"))
        .await
        .expect("store");
    let project = insert_local_project(&store, "locked", &locked).await;

    #[cfg(unix)]
    let message = {
        if nix_uid() == 0 {
            return; // root: chmod 000 blocks nothing — no real injection
        }
        // INJECTION: the directory goes 000 (no read possible).
        set_mode_000(&locked);
        let message = scan_error(&store, &project).await;
        set_mode_700(&locked); // so the tempdir removes itself cleanly
        message
    };
    #[cfg(windows)]
    let message = {
        use std::os::windows::fs::OpenOptionsExt;
        // INJECTION: the probed directory is held with NO sharing —
        // every read (`read_dir` of the classifier included) fails
        // with a sharing violation (os error 32 → PermissionDenied).
        // The handle drops at the end of the block, before cleanup.
        let _lock = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .custom_flags(0x0200_0000) // FILE_FLAG_BACKUP_SEMANTICS: open a DIRECTORY
            .open(&locked)
            .expect("hold the probed directory against reads");
        scan_error(&store, &project).await
    };

    assert_eq!(
        message, "permission denied",
        "exact message expected: {message}"
    );
    assert_eq!(classify_project_error(&message), "permission denied");
    assert!(
        remedy_for(&message).contains("chown"),
        "doctor remedy of the case: {}",
        remedy_for(&message)
    );
}

/// The classifier on real git stderr: a denial emitted BY GIT (not by
/// the disk) classifies the same — exact message expected on the project.
#[test]
fn permission_denied_in_stderr_classifies() {
    let error = nexus_core::git::GitError::Failed {
        command: "git rev-parse HEAD".to_string(),
        code: Some(128),
        stderr: "fatal: cannot change to '.': Permission denied".to_string(),
    };
    assert_eq!(
        nexus_api::scan::classify_local_git_failure(&error),
        "permission denied"
    );
}

#[cfg(unix)]
fn nix_uid() -> u32 {
    std::process::Command::new("id")
        .arg("-u")
        .output()
        .map(|out| {
            String::from_utf8_lossy(&out.stdout)
                .trim()
                .parse()
                .unwrap_or(1)
        })
        .unwrap_or(1)
}

#[cfg(unix)]
fn set_mode_000(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o000)).expect("chmod 000");
}

#[cfg(unix)]
fn set_mode_700(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).expect("chmod 700");
}

// ---------------------------------------------------------------------------
// GITHUB cases — bare file:// upstreams + local HTTP server.
// ---------------------------------------------------------------------------

/// A corpus: bare upstreams under `<root>/upstream/<owner>/<repo>.git`.
struct Corpus {
    _keep: tempfile::TempDir,
    root: PathBuf,
}

impl Corpus {
    fn new() -> Self {
        let keep = tempfile::tempdir().expect("tempdir");
        let root = keep.path().to_path_buf();
        Self { _keep: keep, root }
    }

    fn git_base(&self) -> String {
        format!("file://{}/upstream", self.root.display())
    }

    /// A working repository + its bare upstream.
    fn fixture(&self, owner: &str, repo: &str, big_blob: bool) -> PathBuf {
        let work = self.root.join(format!("{owner}-{repo}"));
        std::fs::create_dir_all(&work).expect("mkdir");
        git(&work, &["init", "-q", "-b", "main"]);
        if big_blob {
            // 2 MiB INCOMPRESSIBLE (deterministic PRNG: zlib can win
            // nothing — the COMPRESSED size exceeds the max_per_repo_mb
            // lowered to 1 MiB, that is the size the installation counts).
            let mut state = 0x2545_F491_4F6C_DD1Du64;
            let mut blob = Vec::with_capacity(2 * 1_048_576);
            for _ in 0..2 * 1_048_576 {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                blob.push(state as u8);
            }
            std::fs::write(work.join("big.bin"), blob).expect("write big");
        } else {
            std::fs::write(work.join("a.ts"), "un\ndeux\n").expect("write");
        }
        git(&work, &["add", "-A"]);
        git(&work, &["commit", "-q", "-m", "init"]);
        let upstream = self
            .root
            .join("upstream")
            .join(owner)
            .join(format!("{repo}.git"));
        std::fs::create_dir_all(upstream.parent().unwrap()).expect("mkdir upstream");
        git(
            &self.root,
            &[
                "clone",
                "-q",
                "--mirror",
                &work.display().to_string(),
                &upstream.display().to_string(),
            ],
        );
        upstream
    }
}

async fn store_with_github_settings(
    corpus: &Corpus,
    git_base: &str,
    max_per_repo_mb: u64,
) -> Store {
    // NOTE: the database lives under the corpus (live tempdir), not in a
    // tempdir thrown away before the end of the test.
    let db_path = corpus.root.join(format!("db-{}.sqlite", db_counter()));
    let store = Store::open(&db_path).await.expect("store");
    store
        .set_setting("github_git_base", &serde_json::json!(git_base).to_string())
        .await
        .expect("set git_base");
    if max_per_repo_mb > 0 {
        store
            .set_setting(
                "mirror_max_per_repo_mb",
                &serde_json::json!(max_per_repo_mb).to_string(),
            )
            .await
            .expect("set max_per_repo_mb");
    }
    store
}

fn db_counter() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(1);
    COUNTER.fetch_add(1, Ordering::Relaxed)
}

/// Case 5 — `github network` (closed port, connection refused): exact
/// taxonomy prefix + remedy.
#[tokio::test]
async fn case_github_network() {
    let corpus = Corpus::new();
    // git_base on a local CLOSED port: git fails with connection refused.
    let store = store_with_github_settings(&corpus, "https://127.0.0.1:1", 0).await;
    let project = insert_github_project(&store, "ada", "unreachable", "main", false).await;
    let message = scan_error(&store, &project).await;
    assert!(
        message.starts_with("github network:"),
        "exact message expected (prefix): {message}"
    );
    assert_eq!(classify_project_error(&message), "github network");
    assert!(
        remedy_for(&message).contains("unreachable"),
        "doctor remedy of the case: {}",
        remedy_for(&message)
    );
}

/// Case 6 — `github rate limited`: dated buffer in the cache, NO request
/// before the deadline → exact message + remedy.
#[tokio::test]
async fn case_github_rate_limited() {
    let corpus = Corpus::new();
    corpus.fixture("ada", "ratelimited", false);
    let store = store_with_github_settings(&corpus, &corpus.git_base(), 0).await;
    let project = insert_github_project(&store, "ada", "ratelimited", "main", false).await;
    // INJECTION: the rate-limit buffer (SPEC-008) — the scan consults
    // the cache BEFORE any git call.
    let cache = tempfile::tempdir().expect("tempdir");
    let mirrors = nexus_core::MirrorManager::new(cache.path().to_path_buf());
    mirrors.mark_rate_limited(nexus_api::scan::now_fixed().timestamp() + 3600);
    let report = scan_project_to_store(
        &store,
        &mirrors,
        &memory_github(),
        &project,
        nexus_api::scan::now_fixed(),
        nexus_api::scan::RunJournal::OpenNow {
            previous_status: None,
        },
        None,
    )
    .await;
    let message = report.error.expect("rate limit → failure");
    assert!(
        message.starts_with("github rate limited (retry after "),
        "exact message expected: {message}"
    );
    assert!(
        message.contains("(retry after 3600s)"),
        "exact seconds: {message}"
    );
    assert_eq!(classify_project_error(&message), "github rate limited");
    assert!(
        remedy_for(&message).contains("wait for"),
        "doctor remedy of the case: {}",
        remedy_for(&message)
    );
}

/// Case 7 — `github private — authenticate`: a local HTTP server
/// answering 401 makes ls-remote fail with "Authentication failed" — the
/// EXACT taxonomy message (em dash included).
#[tokio::test]
async fn case_github_private_authenticate() {
    let corpus = Corpus::new();
    // Local HTTP server ON AN OS THREAD: git is a blocking process
    // (std::process) — a tokio task of the current_thread runtime would
    // starve during the call, the request would never get an answer.
    // Answer: 401 on everything → git asks for a credential, the scan
    // runs with GIT_TERMINAL_PROMPT=0 → "terminal prompts disabled" /
    // "Authentication failed" → classified `github private — authenticate`.
    let auth_listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = auth_listener.local_addr().expect("addr").port();
    std::thread::spawn(move || {
        for mut stream in auth_listener.incoming().flatten() {
            let mut buffer = [0u8; 2048];
            let _ = std::io::Read::read(&mut stream, &mut buffer);
            let _ = std::io::Write::write_all(
                &mut stream,
                b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\n\
                  WWW-Authenticate: Basic realm=\"x\"\r\nConnection: close\r\n\r\n",
            );
        }
    });
    let store = store_with_github_settings(&corpus, &format!("http://127.0.0.1:{port}"), 0).await;
    let project = insert_github_project(&store, "ada", "private", "main", false).await;
    let message = scan_error(&store, &project).await;
    assert_eq!(
        message, "github private — authenticate",
        "EXACT message expected: {message}"
    );
    assert_eq!(
        classify_project_error(&message),
        "github private — authenticate"
    );
    assert!(
        remedy_for(&message).contains("nexus login"),
        "doctor remedy of the case: {}",
        remedy_for(&message)
    );
}

/// Case 8 — `ref not found: <ref>`: ls-remote with no match →
/// exact message (the ref echoed in the message) + remedy.
#[tokio::test]
async fn case_ref_not_found() {
    let corpus = Corpus::new();
    corpus.fixture("ada", "exists", false);
    let store = store_with_github_settings(&corpus, &corpus.git_base(), 0).await;
    let project = insert_github_project(&store, "ada", "exists", "nope", false).await;
    let message = scan_error(&store, &project).await;
    assert_eq!(
        message, "ref not found: nope",
        "EXACT message expected (ref echoed): {message}"
    );
    assert_eq!(classify_project_error(&message), "ref not found");
    assert!(
        remedy_for(&message).contains("fix the ref"),
        "doctor remedy of the case: {}",
        remedy_for(&message)
    );
}

/// Case 9 — `quota exceeded`: keep_offline + repo bigger than
/// `mirror_max_per_repo_mb` → the mirror installation refuses, exact
/// message + remedy.
#[tokio::test]
async fn case_quota_exceeded() {
    let corpus = Corpus::new();
    corpus.fixture("ada", "heavy", true);
    let store = store_with_github_settings(&corpus, &corpus.git_base(), 1).await;
    let project = insert_github_project(&store, "ada", "heavy", "main", true).await;
    let message = scan_error(&store, &project).await;
    assert!(
        message.starts_with("mirror quota exceeded:"),
        "exact message expected: {message}"
    );
    assert_eq!(classify_project_error(&message), "quota exceeded");
    assert!(
        remedy_for(&message).contains("quota"),
        "doctor remedy of the case: {}",
        remedy_for(&message)
    );
}

/// The failed project's message is indeed SEEN BY THE API: `GET
/// /api/projects` exposes `error` as is (the doctor reads it from the
/// same column).
#[tokio::test]
async fn failed_scan_status_reaches_the_projects_endpoint() {
    let (_keep, work) = local_repo("vanishes");
    let dir = tempfile::tempdir().expect("tempdir");
    let db_path = dir.path().join("nexus.db");
    let store = Store::open(&db_path).await.expect("store");
    let state = AppState::with_token_store(
        store,
        UiSource::Absent,
        dir.path().join("cache"),
        std::sync::Arc::new(MemoryTokenStore::default()),
    );
    let app = nexus_api::server::create_router(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let port = listener.local_addr().expect("addr").port();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let body = format!(
        r#"{{"path":{:?},"name":"vanishes"}}"#,
        work.display().to_string()
    );
    let (_, raw) = post_json(port, "/api/projects", &body).await;
    let id = parse_json(&raw)["data"]["id"]
        .as_str()
        .expect("id")
        .to_string();
    // SPEC-023: creation answers BEFORE the scan — the first scan
    // (successful on a live repo) must be finished before breaking the
    // repo, otherwise the second job would overwrite its status.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let (_, raw) = get(port, &format!("/api/projects/{id}")).await;
        if raw.contains("\"status\":\"ok\"") {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the first scan never finished: {raw}"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    std::fs::remove_dir_all(&work).expect("remove");
    // SPEC-023: the rescan is 202 (detached job) — the issue lands on the
    // project, not in the response. The project row flips to "ok" BEFORE
    // the active-scan registry is released: under load (act replay),
    // the POST can fall into that window and get 409
    // `scan_in_progress`. The POST is then repeated while the server
    // answers 409 (50 ms, 10 s max) — the behavior of a retrying
    // client; any other status stays immediate.
    let accept_deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let (status, raw) = loop {
        let attempt = post_json(port, &format!("/api/projects/{id}/scan"), "").await;
        if attempt.0 != 409 || std::time::Instant::now() >= accept_deadline {
            break attempt;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    };
    assert_eq!(status, 202, "job acceptance: {raw}");
    assert!(
        raw.contains(&format!("\"projectId\":\"{id}\"")),
        "ScanAccepted carries the id: {raw}"
    );
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let (_, raw) = get(port, &format!("/api/projects/{id}")).await;
        if raw.contains("\"status\":\"error\"") {
            assert!(
                raw.contains("\"error\":\"repo missing\""),
                "the exact message is carried by the API: {raw}"
            );
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the exact message is carried by the API: {raw}"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let (_, raw) = get(port, &format!("/api/projects/{id}")).await;
    assert!(
        raw.contains("\"error\":\"repo missing\"") && raw.contains("\"status\":\"error\""),
        "projects.error seen by the UI/doctor: {raw}"
    );
}

async fn get(port: u16, path: &str) -> (u16, String) {
    http(port, "GET", path, None).await
}

async fn post_json(port: u16, path: &str, body: &str) -> (u16, String) {
    http(port, "POST", path, Some(body)).await
}

async fn http(port: u16, method: &str, path: &str, body: Option<&str>) -> (u16, String) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .expect("connect");
    let mut request =
        format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n");
    if let Some(body) = body {
        request.push_str("Content-Type: application/json\r\n");
        request.push_str(&format!("Content-Length: {}\r\n\r\n", body.len()));
        request.push_str(body);
    } else {
        request.push_str("\r\n");
    }
    stream.write_all(request.as_bytes()).await.expect("write");
    let mut text = String::new();
    stream.read_to_string(&mut text).await.expect("read");
    let status: u16 = text
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse().ok())
        .unwrap_or(0);
    let body = text
        .split_once("\r\n\r\n")
        .map(|(_, body)| body.to_string())
        .unwrap_or_default();
    (status, body)
}

fn parse_json(raw: &str) -> serde_json::Value {
    serde_json::from_str(raw).unwrap_or_else(|error| panic!("unreadable JSON ({error}): {raw}"))
}
