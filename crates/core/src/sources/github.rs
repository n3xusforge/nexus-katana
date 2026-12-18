//! GitHub sources — ephemeral copies (and opt-in mirrors, SPEC-008
//! amended by SPEC-014).
//!
//! ## Copy model (SPEC-014)
//!
//! | Mode | Default | What remains after the scan |
//! |---|---|---|
//! | ephemeral | **yes** | NOTHING (`tmp/scan-XXXX` purged — success, error, panic) |
//! | persistent (`keep_offline=true`) | no | bare mirror (`mirrors/<owner>/<repo>.git`) |
//!
//! The reader is the same for both: contents come from git OBJECTS
//! (`ls-tree -r` + `cat-file --batch`, see
//! [`crate::scan::scan_objects`]) — NEVER from disk. A malicious public
//! repository can no longer have a symlink to a local file read.
//!
//! ## Per-scan pipeline (replaces the SPEC-008 worktree pipeline)
//!
//! ```text
//! [1] ls-remote   git ls-remote <url> <ref>       → sha (no objects)
//! [2] unchanged?  sha == last known head_sha      → snapshot rewritten
//!                 from the database: NO clone, no network
//! [3] clone       git clone --bare <url> tmp/scan-XXXX  (FULL,
//!                 SPEC-023: no more --filter=blob:none)
//! [4] read        ls-tree -r <sha> + cat-file --batch (streamed)
//! [5] numstat     git log --numstat … at the sha (SPEC-003 window)
//! [6] purge       tmp removed — or moved to mirrors/ when
//!                 keep_offline (opt-in persistence)
//! ```
//!
//! The clone is FULL since SPEC-023: the `blob:none` filter chopped the
//! same transfer into ~17 HTTPS negotiations (measured ×33
//! slower than the full transfer) while the numstat window
//! requires every blob anyway. The `file://` transport ignored
//! the filter anyway (full clone, git warning). Partial
//! mirrors left behind by earlier versions are MIGRATED at the
//! first fetch: `fetch --refetch` once THEN the detection key
//! is emptied — a network failure leaves the mirror detectably partial
//! and re-completed at the next fetch ([`MirrorManager::fetch_mirror`]).
//!
//! ## Invariants (SPEC-014, each has a named test)
//!
//! - **I1** no copy survives the scan except an explicit `keep_offline`;
//! - **I2** contents read from git objects only (symlink never
//!   followed);
//! - **I3** cache and tmp private (`0700`, `umask(0o077)`), tmp NEVER in
//!   `/tmp`;
//! - **I4** no clone when the sha has not changed (`ls-remote` first);
//! - **I5** no repository code executed: no hooks, no LFS smudge,
//!   no submodules (`--no-recurse-submodules`);
//! - **I6** credentials only through `GIT_CONFIG_*` in the environment
//!   (SPEC-009) — never a URL, never argv, never persisted config;
//! - **I7** any copy left over from a crash is removed at the
//!   next startup ([`MirrorManager::sweep_tmp`]);
//! - **I8** the user sees what is stored (Storage view, API).
//!
//! ## git process isolation
//!
//! `GIT_TERMINAL_PROMPT=0` (never a credential prompt),
//! `GIT_LFS_SKIP_SMUDGE=1` (the repository does not decide to run LFS),
//! `GIT_CONFIG_GLOBAL=/dev/null` + `GIT_CONFIG_NOSYSTEM=1` (the machine's
//! config — smudge filters, hooksPath — cannot inject anything), `LC_ALL=C`
//! (classifiable error messages). No hook can run: a
//! bare clone checks out nothing.
//!
//! ## Error taxonomy (SPEC-008 + SPEC-022)
//!
//! `github network` / `github rate limited` / `github private —
//! authenticate` / `ref not found: <ref>` / `repo not found` + the
//! SPEC-014 ceilings (`too many tracked files`, `scan timeout`). SPEC-022
//! adds `github unauthorized` (the `ghu_` is rejected — the route triggers
//! the reactive refresh) and `github app not installed` (no installation
//! of the App — 409 on the API side). Messages are filtered (remote URL and
//! cache paths replaced) before reaching `scan_runs.error`.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use thiserror::Error;

use crate::git::{self, GitError, GitOutput};
use crate::scan::ScanStep;

/// Historical network timeout of SPEC-008 ("unreachable network" detection)
/// — the per-scan ceiling (`github_scan_timeout_s`, default 300) is carried
/// by the caller and takes precedence for heavy operations.
pub const NETWORK_TIMEOUT: Duration = Duration::from_secs(30);

/// One MiB in bytes — KV quotas are integers in megabytes.
const MIB: u64 = 1_048_576;

/// Dated stamp of the GitHub rate limit, in the cache directory.
const RATE_LIMIT_STAMP: &str = ".github-rate-limited-until";

/// Stamp of a mirror's last fetch date (LRU basis).
const LAST_FETCH_STAMP: &str = "nexus-last-fetch";

/// Prefix of the ephemeral clone directories.
const TMP_PREFIX: &str = "scan-";

/// git config key that betrays a PARTIAL mirror (cloned with a blob
/// filter by an earlier version, SPEC-014) — SPEC-023 refetches it
/// then empties the key on the first pass (the emptying NEVER precedes the
/// refetch: a failure must leave the mirror detectably partial).
const PARTIAL_FILTER_KEY: &str = "remote.origin.partialclonefilter";

/// The environment IMPOSED on every git process (SPEC-014): no credential
/// prompt (neither terminal: `GIT_TERMINAL_PROMPT=0`; nor the machine's GUI:
/// inherited askpass programs are removed by [`crate::git::run_with_env`] and a
/// muted askpass sits at the head of the chain), LFS neutralized (the repository does
/// not decide to run a smudge), global and system config ignored
/// (no machine `filter.*.smudge` nor `core.hooksPath` can
/// apply), classifiable messages.
pub const GIT_SAFE_ENV: &[(&str, &str)] = &[
    // SPEC-063: the PORTABLE non-interactivity guarantee — git itself
    // refuses terminal prompts on EVERY platform (Windows included,
    // where an askpass program is no longer imposed at all).
    ("GIT_TERMINAL_PROMPT", "0"),
    // Muted askpass as the FIRST link of git's chain (`GIT_ASKPASS`
    // preempts `core.askPass`, `SSH_ASKPASS` and the compiled
    // default path): it answers empty, git then fails immediately with
    // "Authentication failed" / "could not read Username" — classifiable
    // `Private`, never a dialog (durable test:
    // `tests/git_askpass_neutralized.rs`). SPEC-063: UNIX ONLY —
    // "/bin/true" does not exist on Windows, where the terminal refusal
    // above is the whole guarantee.
    #[cfg(unix)]
    ("GIT_ASKPASS", GIT_ASKPASS_MUTED),
    ("GIT_LFS_SKIP_SMUDGE", "1"),
    // SPEC-063: the empty-config sentinel is PLATFORM-AWARE — "/dev/null"
    // is a unix device path; "nul" is the canonical Windows null device
    // (git opens it and reads EOF = an empty config).
    ("GIT_CONFIG_GLOBAL", GIT_CONFIG_GLOBAL_SENTINEL),
    ("GIT_CONFIG_NOSYSTEM", "1"),
    ("LC_ALL", "C"),
];

/// The muted askpass program imposed on git processes (unix). `/bin/true`
/// exists on all usual POSIX systems and answers empty: git fails
/// in ~11 ms without any prompt (measured). On an exotic system without
/// `/bin/true` (NixOS), git fails at spawn (`cannot exec`) and falls back
/// to the same classifiable fatal — measured fallback: 27 ms, NO access to the
/// next sources of the chain (`core.askPass`, `SSH_ASKPASS`,
/// compiled askpass). SPEC-063: Windows imposes NO askpass at all —
/// the terminal refusal (GIT_TERMINAL_PROMPT=0) is the whole guarantee.
#[cfg(unix)]
const GIT_ASKPASS_MUTED: &str = "/bin/true";

/// SPEC-063: the empty-config global sentinel per platform — "/dev/null"
/// (the unix device) vs "nul" (the canonical Windows null device: git
/// opens it and reads EOF = an empty config).
#[cfg(unix)]
pub const GIT_CONFIG_GLOBAL_SENTINEL: &str = "/dev/null";
#[cfg(windows)]
pub const GIT_CONFIG_GLOBAL_SENTINEL: &str = "nul";

// ---------------------------------------------------------------------------
// Source model: { kind: "github", owner, repo, ref } (SPEC-008 DTO)
// ---------------------------------------------------------------------------

/// A GitHub repository: owner, name, ref (branch, tag or full sha).
/// Validation is strict: `owner`/`repo` end up in a cache
/// path and `ref` in git `argv` — a bounded charset is the guardrail.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GithubSource {
    /// Owner (GitHub login).
    pub owner: String,
    /// Repository name.
    pub repo: String,
    /// Branch, tag or full sha; empty = `default_branch` resolution
    /// by the API at creation (SPEC-008).
    pub ref_: String,
}

/// A character allowed in owner/repo: alphanumeric, `.`, `_`, `-`.
fn is_name_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'.' || byte == b'_' || byte == b'-'
}

/// Validation of an owner/repo: non-empty, bounded charset, no `..`,
/// never a hidden or relative component (leading `.`) — the name qualifies a
/// mirror path `<owner>/<repo>.git`.
fn validate_name(kind: &str, value: &str) -> Result<(), GithubError> {
    if value.is_empty() {
        return Err(GithubError::Invalid(format!("github {kind} is empty")));
    }
    if value.as_bytes()[0] == b'.' || value.as_bytes()[0] == b'-' {
        return Err(GithubError::Invalid(format!(
            "github {kind} {value:?} must start with an alphanumeric character"
        )));
    }
    if !value.bytes().all(is_name_byte) {
        return Err(GithubError::Invalid(format!(
            "github {kind} {value:?} contains invalid characters (allowed: a-z A-Z 0-9 . _ -)"
        )));
    }
    if value.contains("..") {
        return Err(GithubError::Invalid(format!(
            "github {kind} {value:?} must not contain \"..\""
        )));
    }
    Ok(())
}

/// Validation of a ref: non-empty, never an option prefix (`-`),
/// never a rev-parse separator (`:`), never `..` (range
/// ambiguity) nor space/control. Charset deliberately bounded: branch,
/// tag and full sha are enough.
fn validate_ref(value: &str) -> Result<(), GithubError> {
    if value.is_empty() {
        return Ok(()); // ref absent: default_branch resolution (SPEC-008)
    }
    if value.starts_with('-') || value.starts_with('/') {
        return Err(GithubError::Invalid(format!(
            "github ref {value:?} must not start with \"-\" or \"/\""
        )));
    }
    if value.contains("..") || value.contains(':') || value.contains('@') {
        return Err(GithubError::Invalid(format!(
            "github ref {value:?} must not contain \"..\", \":\" or \"@\""
        )));
    }
    if !value
        .bytes()
        .all(|b| is_name_byte(b) || b == b'/' || b == b'+')
    {
        return Err(GithubError::Invalid(format!(
            "github ref {value:?} contains invalid characters (allowed: a-z A-Z 0-9 . _ - / +)"
        )));
    }
    Ok(())
}

impl GithubSource {
    /// Validates and builds the source. An empty `ref_` is accepted (the
    /// `default_branch` resolution happens at creation, via the API).
    pub fn parse(owner: &str, repo: &str, ref_: &str) -> Result<Self, GithubError> {
        validate_name("owner", owner)?;
        validate_name("repo", repo)?;
        validate_ref(ref_)?;
        Ok(Self {
            owner: owner.to_string(),
            repo: repo.to_string(),
            ref_: ref_.to_string(),
        })
    }

    /// The ref is a full sha (40 hex digits): `ls-remote` is useless
    /// (a sha does not change — I4 trivially) and `ls-remote <sha>` cannot
    /// resolve an object by its hash.
    #[must_use]
    pub fn ref_is_sha(&self) -> bool {
        self.ref_.len() == 40 && self.ref_.bytes().all(|b| b.is_ascii_hexdigit())
    }
}

// ---------------------------------------------------------------------------
// Errors — SPEC-008 taxonomy + SPEC-014 ceilings
// ---------------------------------------------------------------------------

/// Failure of the GitHub pipeline. The `Display` carries THE project message
/// (`projects.error` / `scan_runs.error`) — never a cache path nor
/// a remote URL (filtered at construction, see [`sanitize`]).
#[derive(Debug, Error, PartialEq, Eq)]
pub enum GithubError {
    /// Validation rejected (charset, empty field) — 422 on the API side.
    #[error("invalid github source: {0}")]
    Invalid(String),
    /// Unreachable network (DNS, connection, timeout) or unexpected HTTP
    /// response: `github network`.
    #[error("github network: {0}")]
    Network(String),
    /// HTTP 403/429 + `X-RateLimit-Remaining: 0` (or `Retry-After`):
    /// `github rate limited`, no request before the deadline (seconds).
    #[error("github rate limited (retry after {0}s)")]
    RateLimited(i64),
    /// HTTP 404 on the anonymous call: private repository or absent for an
    /// anonymous caller — points to SPEC-009 (keyring).
    #[error("github private — authenticate")]
    Private,
    /// The repository was renamed or deleted (404 at clone/fetch).
    #[error("repo not found")]
    RepoNotFound,
    /// `git rev-parse` does not know the ref.
    #[error("ref not found: {0}")]
    RefNotFound(String),
    /// Disk quota exceeded (`mirror_max_per_repo_mb` or
    /// `mirror_quota_mb` after eviction) — refused at creation.
    #[error("mirror quota exceeded: {0}")]
    Quota(String),
    /// The project's mirror was evicted (LRU, total quota) — clear message
    /// on the project, a new scan re-clones it.
    #[error("mirror evicted (quota exceeded): {0}")]
    Evicted(String),
    /// SPEC-014 ceiling amended by SPEC-023: git process killed after
    /// `github_scan_timeout_s` DURING the named step (`ScanStep::label`).
    /// The message carries the TRUTH — which step was running, which delay
    /// actually applied — and the remedy, in user language: no
    /// setting identifier (`github_scan_timeout_s`), no git
    /// command name on screen (the technical truth stays in the logs,
    /// span `scan`).
    #[error(
        "{1} took longer than the {0} s scan limit. Raise the limit in Settings → Advanced, or keep a local copy to scan faster next time."
    )]
    Timeout(u64, &'static str),
    /// Unclassified git failure (network, rev-parse on a broken repository…).
    #[error("github mirror failed: {0}")]
    Git(String),
    /// HTTP 401 from the REST API: the `ghu_` is revoked/invalid (SPEC-022)
    /// — the caller triggers the reactive refresh (once, never in a
    /// loop); a second 401 purges and points to reconnection.
    #[error("github unauthorized (token rejected)")]
    Unauthorized,
    /// The App is installed on no account (SPEC-022): the repository
    /// list would be empty — 409 `github_not_installed` on the API side,
    /// "installation pending" screen on the UI side.
    #[error("github app not installed on any account")]
    NotInstalled,
}

/// Filters a git error message before logging: the remote URL and
/// cache paths are replaced — nothing from a sensitive local path
/// leaves the machine (SPEC-008: "filtered messages"). No
/// credential can leak: the token (SPEC-009) lives ONLY in
/// the git process environment (`GIT_CONFIG_*`, see
/// [`crate::auth::credential_env`]) — never in argv, never in a
/// message git might emit.
fn sanitize(message: &str, remote: Option<&str>, cache_root: &Path) -> String {
    let mut filtered = message.to_string();
    if let Some(remote) = remote {
        filtered = filtered.replace(remote, "<remote>");
    }
    let root = cache_root.to_string_lossy().into_owned();
    filtered = filtered.replace(&root, "<cache>");
    // Compaction: multi-line git messages (hints, locale) must
    // not drown `scan_runs.error`.
    filtered.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Classifies a git stderr from clone/fetch/ls-remote per the
/// SPEC-008 taxonomy. The git call runs with `LC_ALL=C`: the patterns are
/// deterministic.
fn classify_git_failure(stderr: &str, remote: Option<&str>, cache_root: &Path) -> GithubError {
    let lower = stderr.to_lowercase();
    let clean = sanitize(stderr, remote, cache_root);
    // Decisive order: "repository … not found" / "does not exist" /
    // "does not appear to be a git repository" (missing local file://)
    // BEFORE the authentication patterns (an anonymous GitHub 404 arrives
    // with both).
    if (lower.contains("not found") || lower.contains("does not exist"))
        && (lower.contains("repositor") || lower.contains("fatal"))
        || lower.contains("does not appear to be a git repository")
    {
        return GithubError::RepoNotFound;
    }
    if lower.contains("authentication failed")
        || lower.contains("could not read username")
        || lower.contains("terminal prompts disabled")
        || lower.contains("could not read password")
    {
        return GithubError::Private;
    }
    GithubError::Network(clean)
}

/// A [`GitError`] failure → [`GithubError`]: the timeout is the scan
/// ceiling (process killed, SPEC-014) carried by the running STEP (SPEC-023 —
/// the user message names the actual step), the rest is classified by
/// filtered stderr.
fn classify_git_error(
    error: &GitError,
    remote: Option<&str>,
    cache_root: &Path,
    timeout_s: u64,
    step: &'static str,
) -> GithubError {
    match error {
        GitError::Timeout { .. } => GithubError::Timeout(timeout_s, step),
        other => classify_git_failure(&other.to_string(), remote, cache_root),
    }
}

// ---------------------------------------------------------------------------
// Permissions (I3): umask + private directories
// ---------------------------------------------------------------------------

/// Creates a **private** cache directory (SPEC-014 I3): on Unix, creation
/// is ATOMIC at 0700 (`DirBuilder::mode` — never a 0755 window
/// between a `create_dir_all` and a `set_permissions`); the mode applies
/// to every component created by the recursion. A pre-existing directory
/// (left at 0755 by an earlier version) is re-tightened to 0700.
/// Elsewhere (Windows): normal creation — the profile's inherited ACL is
/// documented in the spec. The FILES created inside (by the child git,
/// 0644) are unreachable to other accounts anyway: the
/// 0700 parent directory carries the guarantee.
///
/// The creation primitive is [`crate::dirs::ensure_data_dir`]; the
/// only difference is the RE-TIGHTENING to 0700 of a directory that already exists —
/// the SPEC-014 guarantee on `mirrors/` and `tmp/`, deliberately
/// DISTINCT from the DATA directory (existing permissions never re-touched).
pub(crate) fn ensure_private_dir(path: &Path) -> std::io::Result<()> {
    let existed = path.is_dir();
    crate::dirs::ensure_data_dir(path)?;
    #[cfg(unix)]
    if existed {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700));
    }
    #[cfg(not(unix))]
    let _ = existed;
    Ok(())
}

// ---------------------------------------------------------------------------
// The cache manager: mirrors/ (opt-in) + tmp/ (ephemeral)
// ---------------------------------------------------------------------------

/// The application cache directory: `<root>/mirrors/<owner>/<repo>.git`
/// (SPEC-014 opt-in) and `<root>/tmp/scan-XXXX` (ephemeral copies, NEVER
/// in `/tmp`).
///
/// Paths per OS (SPEC-008/014): Linux
/// `~/.local/share/nexus-katana/{mirrors,tmp}`, macOS
/// `~/Library/Application Support/nexus-katana/{mirrors,tmp}`, Windows
/// `%LOCALAPPDATA%\nexus-katana\{mirrors,tmp}` (profile-inherited ACL,
/// documented).
#[derive(Debug, Clone)]
pub struct MirrorManager {
    root: PathBuf,
    /// The cancel flag of the server that built THIS manager
    /// (SPEC-029): every git call of the mirror operations (ls-remote,
    /// clone, fetch…) is born in ITS scope — stopping THIS server kills
    /// them with their group. A manager built without a server
    /// (tests, doctor) carries a never-triggered flag.
    cancel: crate::git::CancelFlag,
}

impl MirrorManager {
    /// A manager pointing at `root` = the CACHE DIRECTORY (tests and the
    /// server pass an explicit directory; production
    /// passes [`MirrorManager::default_root`]). `mirrors/` and `tmp/` live
    /// under it.
    #[must_use]
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            cancel: crate::git::CancelFlag::new(),
        }
    }

    /// Carries the calling server's cancel flag (SPEC-029) — called by
    /// `AppState::with_shutdown_signal`, which receives the `Shutdown`
    /// of the server being built.
    #[must_use]
    pub fn with_cancel(mut self, cancel: crate::git::CancelFlag) -> Self {
        self.cancel = cancel;
        self
    }

    /// The cancel flag carried by THIS manager (so that the direct git
    /// calls of the scan layer are born in the SAME scope
    /// as the mirror operations).
    #[must_use]
    pub fn git_cancel(&self) -> &crate::git::CancelFlag {
        &self.cancel
    }

    /// The cache directory per OS (root `nexus-katana/`; the
    /// `mirrors/` and `tmp/` subdirectories live under it). No environment
    /// variable is read here — the test override is carried by
    /// [`MirrorManager::new`].
    #[must_use]
    pub fn default_root() -> PathBuf {
        let base = if cfg!(target_os = "windows") {
            std::env::var_os("LOCALAPPDATA")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("C:\\Users\\Public\\AppData\\Local"))
        } else if cfg!(target_os = "macos") {
            std::env::var_os("HOME")
                .map(|home| PathBuf::from(home).join("Library/Application Support"))
                .unwrap_or_else(|| PathBuf::from("/tmp"))
        } else {
            // Linux: XDG_DATA_HOME else ~/.local/share (XDG specification).
            std::env::var_os("XDG_DATA_HOME")
                .map(PathBuf::from)
                .or_else(|| {
                    std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share"))
                })
                .unwrap_or_else(|| PathBuf::from("/tmp"))
        };
        base.join("nexus-katana")
    }

    /// The cache root.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The persistent mirrors directory (opt-in).
    #[must_use]
    pub fn mirrors_dir(&self) -> PathBuf {
        self.root.join("mirrors")
    }

    /// The ephemeral clones directory — NEVER `/tmp` (SPEC-014 I3:
    /// readable by other accounts, predictable names).
    #[must_use]
    pub fn tmp_dir(&self) -> PathBuf {
        self.root.join("tmp")
    }

    /// The mirror path `<mirrors>/<owner>/<repo>.git`.
    #[must_use]
    pub fn mirror_path(&self, owner: &str, repo: &str) -> PathBuf {
        self.mirrors_dir().join(owner).join(format!("{repo}.git"))
    }

    /// The clone URL of a repository: `<base>/<owner>/<repo>.git` —
    /// production stays `https://github.com` (SPEC-008); the base is a
    /// setting (`github_git_base`) for test isolation (file://).
    /// SPEC-063: git URLs keep FORWARD slashes — a local base carries
    /// platform path separators (backslashes on Windows): normalized
    /// ONCE here, so the URL handed to git in argv and the credential
    /// scope derive from the SAME string (a backslashed URL made
    /// `credential_origin` read the whole base directory as the URL
    /// authority — the credential scope narrowed to the base instead of
    /// the exact repo URL).
    #[must_use]
    pub fn remote_url(base: &str, owner: &str, repo: &str) -> String {
        let base = base.trim_end_matches('/');
        format!("{base}/{owner}/{repo}.git").replace('\\', "/")
    }

    /// A git call with the IMPOSED environment (SPEC-014): timeout,
    /// stdout/stderr capture, never a prompt, never the machine's config.
    /// SPEC-029: the call is born in the cancel scope of the server
    /// carried by THIS manager — the stop kills the process with its group.
    fn git(&self, cwd: &Path, args: &[&str], timeout: Duration) -> Result<GitOutput, GitError> {
        crate::git::scoped_cancel(&self.cancel, || {
            git::run_with_env(cwd, args, timeout, GIT_SAFE_ENV)
        })
    }

    /// Like [`MirrorManager::git`], with the `GIT_CONFIG_*` variables
    /// carrying the credential (SPEC-009): the token lives ONLY in
    /// the git process environment (`Authorization: Basic` header on
    /// `http.<origin of the exact URL>/.extraheader` — the scope follows what
    /// git actually opens, including a local test server) —
    /// never in argv, never in the remote URL, never in a persisted
    /// config. The caller passes `None` to stay 100% anonymous
    /// (public repositories).
    fn git_authed(
        &self,
        cwd: &Path,
        args: &[&str],
        timeout: Duration,
        token: &str,
        remote: &str,
    ) -> Result<GitOutput, GitError> {
        // The scope: the origin (scheme + host + port) of the exact URL
        // passed to git; without an authority (file://), the full URL — the
        // file transport ignores the header, the scope is harmless there.
        let base = crate::auth::credential_origin(remote).unwrap_or(remote);
        // Values owned outside the borrow vector (key/value
        // live until the git call, not beyond the iteration).
        let credential = crate::auth::credential_env(token, base);
        let mut env: Vec<(&str, &str)> = GIT_SAFE_ENV.to_vec();
        for (key, value) in &credential {
            env.push((key.as_str(), value.as_str()));
        }
        crate::git::scoped_cancel(&self.cancel, || git::run_with_env(cwd, args, timeout, &env))
    }

    /// The same call, authenticated or not depending on `token` (SPEC-009: a
    /// public repository needs no token; a private one requires it).
    /// `remote` is the exact URL targeted — it bounds the scope of the
    /// injected credential.
    fn git_maybe_authed(
        &self,
        cwd: &Path,
        args: &[&str],
        timeout: Duration,
        token: Option<&str>,
        remote: &str,
    ) -> Result<GitOutput, GitError> {
        match token {
            Some(token) => self.git_authed(cwd, args, timeout, token, remote),
            None => self.git(cwd, args, timeout),
        }
    }

    /// git failure → classified error + filtered message. `step` (SPEC-023):
    /// the step that was running — a timeout names it in the user
    /// message (`ScanStep::label`).
    fn git_failure(
        &self,
        error: &GitError,
        remote: Option<&str>,
        timeout_s: u64,
        step: &'static str,
    ) -> GithubError {
        classify_git_error(error, remote, &self.root, timeout_s, step)
    }

    // -- [1] ls-remote (I4: no object downloaded) ---------------------------

    /// `git ls-remote <url> <ref>` → the sha of the ref. An EMPTY output
    /// (git exits 0 without a match) is an unfound ref. Transport
    /// failures are classified (network / private / missing repo).
    /// `token` (SPEC-009): `Some` for a private repository (the credential
    /// goes through `GIT_CONFIG_*`), `None` for the anonymous call.
    pub fn ls_remote(
        &self,
        remote: &str,
        ref_: &str,
        timeout: Duration,
        timeout_s: u64,
        token: Option<&str>,
    ) -> Result<String, GithubError> {
        let out = self
            .git_maybe_authed(
                &self.root,
                &["ls-remote", remote, ref_],
                timeout,
                token,
                remote,
            )
            .map_err(|error| {
                // The announced step is the copy acquisition (SPEC-023:
                // the screens' vocabulary — ls-remote is its first
                // gesture, a timeout there carries the same label).
                self.git_failure(&error, Some(remote), timeout_s, ScanStep::Clone.label())
            })?;
        let text = String::from_utf8_lossy(&out.stdout);
        let wanted_head = format!("refs/heads/{ref_}");
        let wanted_tag = format!("refs/tags/{ref_}");
        let mut fallback: Option<String> = None;
        for line in text.lines() {
            let Some((sha, name)) = line.split_once('\t') else {
                continue;
            };
            let name = name.trim();
            let sha = sha.trim();
            if name == wanted_head || name == wanted_tag {
                return Ok(sha.to_string());
            }
            if fallback.is_none() && name.ends_with(&format!("/{ref_}")) {
                fallback = Some(sha.to_string());
            }
        }
        // Exact match missing: a single remaining line
        // (git `tail-match` pattern) does the job.
        if let Some(sha) = fallback {
            return Ok(sha);
        }
        Err(GithubError::RefNotFound(ref_.to_string()))
    }

    // -- [2] Is the sha already local? --------------------------------------

    /// Resolves a ref into a commit sha INSIDE a local bare repository
    /// (`<ref>^{commit}`: an annotated ref is peeled, a full sha passes).
    /// Used by the persistent mirror (ref known locally = offline scan)
    /// and to normalize the sha of an annotated tag after clone.
    pub fn resolve_local(
        &self,
        repo: &Path,
        ref_: &str,
        timeout: Duration,
    ) -> Result<String, GithubError> {
        let spec = format!("{ref_}^{{commit}}");
        let out = self
            .git(repo, &["rev-parse", &spec], timeout)
            .map_err(|_| GithubError::RefNotFound(ref_.to_string()))?;
        let sha = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if sha.len() < 40 || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(GithubError::RefNotFound(ref_.to_string()));
        }
        Ok(sha)
    }

    /// Does the persistent mirror already know this sha?
    #[must_use]
    pub fn mirror_has(&self, owner: &str, repo: &str, sha: &str, timeout: Duration) -> bool {
        let mirror = self.mirror_path(owner, repo);
        self.git(&mirror, &["cat-file", "-e", sha], timeout).is_ok()
    }

    // -- [3] Ephemeral clone (I1, I3) ---------------------------------------

    /// Ephemeral clone `--bare --no-recurse-submodules` — FULL CLONE
    /// since SPEC-023 (§2: the `blob:none` filter chopped the same
    /// transfer into ~17 HTTPS negotiations and made the scan ~×33
    /// slower than the full transfer on the measurement repository; the
    /// numstat window covering the whole history, every blob ends up
    /// needed whatever the scenario) — into `tmp/scan-XXXX`
    /// (0700, NEVER `/tmp`). `token` (SPEC-009): `GIT_CONFIG_*`
    /// credential for a private repository, anonymous otherwise. A failure MID
    /// TRANSFER (network cut, corrupted repository) leaves git behind
    /// with a partial directory: it is purged immediately — `tmp/` stays
    /// empty (SPEC-014 proof no. 18). The scanned sha has already been resolved by
    /// [`MirrorManager::ls_remote`]; the cost is capped by the scan
    /// budget: a too-big history fails HONESTLY at the
    /// `clone` step (actual step + delay in the message).
    pub fn clone_ephemeral(
        &self,
        remote: &str,
        timeout: Duration,
        timeout_s: u64,
        token: Option<&str>,
    ) -> Result<PathBuf, GithubError> {
        let tmp_dir = self.tmp_dir();
        ensure_private_dir(&tmp_dir)
            .map_err(|error| GithubError::Git(format!("cache not writable: {error}")))?;
        let unique = format!("{TMP_PREFIX}{}-{}", now_epoch_millis(), worktree_counter());
        let path = tmp_dir.join(unique);
        let owner_dir = path
            .parent()
            .ok_or_else(|| GithubError::Git("tmp path without parent".to_string()))?;
        // The directory name is owned OUTSIDE the argument vector (a
        // temporary Cow would die before the git call).
        let dir_name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let clone_args: Vec<&str> = vec![
            "clone",
            "--bare",
            "--no-recurse-submodules",
            remote,
            dir_name.as_str(),
        ];
        let clone_result = self.git_maybe_authed(owner_dir, &clone_args, timeout, token, remote);
        // The clone stderr (progress, warnings) is no longer
        // inspected: without a filter, the SPEC-014 "filtering not
        // recognized" degradation is moot (every clone is full).
        let _: GitOutput = match clone_result {
            Ok(out) => out,
            Err(error) => {
                // No partial file survives a failed clone (I7, no. 18).
                let _ = std::fs::remove_dir_all(&path);
                return Err(self.git_failure(
                    &error,
                    Some(remote),
                    timeout_s,
                    ScanStep::Clone.label(),
                ));
            }
        };
        ensure_private_dir(&path)
            .map_err(|error| GithubError::Git(format!("tmp permissions: {error}")))?;
        Ok(path)
    }

    /// Purges a temporary scan directory — ALWAYS called (success,
    /// failure; the startup sweep covers panic/SIGKILL, I7).
    pub fn purge_tmp(&self, path: &Path) {
        if path.starts_with(self.tmp_dir()) && path.exists() {
            let _ = std::fs::remove_dir_all(path);
        }
    }

    /// The STARTUP sweep (I7): any residual `tmp/scan-*` (crash,
    /// SIGKILL, panic) is removed. Returns the number of removed directories.
    pub fn sweep_tmp(&self) -> usize {
        let mut removed = 0;
        let Ok(entries) = std::fs::read_dir(self.tmp_dir()) else {
            return 0;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with(TMP_PREFIX) && std::fs::remove_dir_all(entry.path()).is_ok() {
                removed += 1;
            }
        }
        if removed > 0 {
            tracing_or_silent(&format!("startup sweep: {removed} tmp scan dir(s) removed"));
        }
        removed
    }

    /// Disk usage of the tmp directory (bytes) — Storage view.
    #[must_use]
    pub fn tmp_usage(&self) -> u64 {
        dir_size(&self.tmp_dir())
    }

    /// The number of residual tmp/scan-* directories — Storage view.
    #[must_use]
    pub fn tmp_entries(&self) -> usize {
        std::fs::read_dir(self.tmp_dir())
            .map(|entries| {
                entries
                    .flatten()
                    .filter(|entry| entry.file_name().to_string_lossy().starts_with(TMP_PREFIX))
                    .count()
            })
            .unwrap_or(0)
    }

    // -- Opt-in persistence (keep_offline) ----------------------------------

    /// `git fetch --prune origin` on the persistent mirror (incremental
    /// fetch — never a re-clone). SPEC-023: a PARTIAL mirror
    /// (left by an earlier version with `--filter=blob:none` —
    /// detected via `remote.origin.partialclonefilter`) is MIGRATED once
    /// : `fetch --refetch` then the detection key emptied (capped by the
    /// scan timeout) — a mirror without blobs could not keep its
    /// "offline scans" promise (every blob read demanded the
    /// network). Later fetches are normal incrementals. A failure
    /// of the migration leaves the key IN PLACE: the mirror stays detected
    /// partial and is re-completed at the next fetch (no loop — see
    /// `failed_refetch_leaves_the_mirror_partial`). `token` (SPEC-009):
    /// `GIT_CONFIG_*` credential if present, anonymous otherwise.
    pub fn fetch_mirror(
        &self,
        owner: &str,
        repo: &str,
        remote: &str,
        timeout: Duration,
        timeout_s: u64,
        token: Option<&str>,
    ) -> Result<(), GithubError> {
        let mirror = self.mirror_path(owner, repo);
        // Partial mirror migration (succeeds once: the config is
        // emptied only AFTER a full refetch).
        if self.mirror_is_partial(&mirror) {
            tracing::info!(
                target: "nexus_core",
                mirror = %format!("{owner}/{repo}"),
                "partial mirror detected — refetching with no blob filter (SPEC-023)"
            );
            // SURVIVAL ORDER: the `fetch --refetch` BEFORE the emptying of the
            // detection key. A network failure (or a crash between the
            // two) leaves the key IN PLACE: the mirror stays DETECTABLE
            // partial, re-completed at the next fetch (a `--refetch` is
            // idempotent — redoing it brings only what is missing).
            // The reverse order (emptying first) was the blocking defect
            // fixed here: the first failed fetch made the partial mirror
            // UNDETECTABLE for life — every blob read kept
            // demanding the network, silently (keepOffline promise of
            // SPEC-014 broken, ×33 defect still there).
            self.git_maybe_authed(
                &mirror,
                &["fetch", "--prune", "--refetch", "origin"],
                timeout,
                token,
                remote,
            )
            .map_err(|error| {
                self.git_failure(&error, Some(remote), timeout_s, ScanStep::Clone.label())
            })?;
            self.git(
                &mirror,
                &["config", "--unset-all", PARTIAL_FILTER_KEY],
                timeout,
            )
            .map_err(|error| {
                self.git_failure(&error, Some(remote), timeout_s, ScanStep::Clone.label())
            })?;
            return Ok(());
        }
        self.git_maybe_authed(
            &mirror,
            &["fetch", "--prune", "origin"],
            timeout,
            token,
            remote,
        )
        .map_err(|error| {
            self.git_failure(&error, Some(remote), timeout_s, ScanStep::Clone.label())
        })?;
        Ok(())
    }

    /// `true` if the mirror is PARTIAL (cloned with a blob filter by
    /// an earlier version): the `remote.origin.partialclonefilter` key
    /// is set in its config.
    fn mirror_is_partial(&self, mirror: &Path) -> bool {
        self.git(
            mirror,
            &["config", PARTIAL_FILTER_KEY],
            Duration::from_secs(2),
        )
        .is_ok()
    }

    /// Installation of an ephemeral clone as a persistent mirror
    /// (keep_offline=true): MOVE of the tmp directory to
    /// `mirrors/<owner>/<repo>.git` (0700), per-repository quota check
    /// (clean refusal: the too-big mirror is removed), last-fetch
    /// stamp.
    pub fn install_mirror(
        &self,
        tmp: &Path,
        owner: &str,
        repo: &str,
        max_per_repo_mb: u64,
        now_epoch: i64,
    ) -> Result<(), GithubError> {
        let mirror = self.mirror_path(owner, repo);
        let bytes = dir_size(tmp);
        if bytes > max_per_repo_mb.saturating_mul(MIB) {
            self.purge_tmp(tmp);
            return Err(GithubError::Quota(format!(
                "{} MiB is above mirror_max_per_repo_mb ({max_per_repo_mb} MiB)",
                bytes / MIB
            )));
        }
        if mirror.exists() {
            // An existing mirror is replaced (the tmp was just cloned up
            // to date) — rare case: the mirror vanished in the middle of a cycle.
            let _ = std::fs::remove_dir_all(&mirror);
        }
        if let Some(parent) = mirror.parent() {
            ensure_private_dir(parent)
                .map_err(|error| GithubError::Git(format!("cache not writable: {error}")))?;
        }
        // SPEC-063: the rename is RETRIED on Windows: the fresh clone's
        // directory can hold TRANSIENT open handles (the AV/indexer
        // scanning the new files — os error 5, Access Denied, for a few
        // hundred milliseconds). Bounded retries (5 × 200 ms); on the
        // final failure, NO orphan: the tmp is purged (as before).
        let mut install_error: Option<std::io::Error> = None;
        for attempt in 0..5 {
            match std::fs::rename(tmp, &mirror) {
                Ok(()) => {
                    install_error = None;
                    break;
                }
                Err(error) => {
                    install_error = Some(error);
                    if attempt < 4 {
                        std::thread::sleep(std::time::Duration::from_millis(200));
                    }
                }
            }
        }
        if let Some(error) = install_error {
            // Cross-device rename impossible here (tmp and mirrors live under
            // the same cache directory); on failure, NO orphan:
            // the tmp is purged.
            let _ = std::fs::remove_dir_all(tmp);
            return Err(GithubError::Git(format!("mirror install failed: {error}")));
        }
        if mirror.exists() {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&mirror, std::fs::Permissions::from_mode(0o700));
            }
        }
        self.touch_last_fetch(owner, repo, now_epoch);
        Ok(())
    }

    /// Writes the last-fetch stamp (LRU basis, epoch seconds) —
    /// called by the API after a mirror fetch or a local
    /// reuse (the used mirror is the most recent, it leaves last).
    pub fn touch_last_fetch(&self, owner: &str, repo: &str, now_epoch: i64) {
        let stamp = self.mirror_path(owner, repo).join(LAST_FETCH_STAMP);
        let _ = std::fs::write(stamp, now_epoch.to_string());
    }

    /// A mirror's last fetch date (0 if absent: a mirror without a
    /// stamp is the oldest eviction candidate).
    #[must_use]
    pub fn last_fetch(&self, owner: &str, repo: &str) -> i64 {
        let stamp = self.mirror_path(owner, repo).join(LAST_FETCH_STAMP);
        std::fs::read_to_string(stamp)
            .ok()
            .and_then(|text| text.trim().parse().ok())
            .unwrap_or(0)
    }

    /// The present mirrors: `(owner, repo)` sorted by ascending last fetch
    /// (oldest first — LRU eviction order).
    #[must_use]
    pub fn list_mirrors(&self) -> Vec<(String, String)> {
        let mut mirrors = Vec::new();
        let Ok(owners) = std::fs::read_dir(self.mirrors_dir()) else {
            return mirrors;
        };
        for owner in owners.flatten() {
            let owner_name = owner.file_name().to_string_lossy().to_string();
            if owner_name.starts_with('.') {
                continue;
            }
            let Ok(repos) = std::fs::read_dir(owner.path()) else {
                continue;
            };
            for repo in repos.flatten() {
                let repo_name = repo.file_name().to_string_lossy().to_string();
                if let Some(name) = repo_name.strip_suffix(".git") {
                    mirrors.push((owner_name.clone(), name.to_string()));
                }
            }
        }
        mirrors.sort_by_key(|(owner, repo)| self.last_fetch(owner, repo));
        mirrors
    }

    /// Disk usage of the mirrors directory (bytes).
    #[must_use]
    pub fn usage_bytes(&self) -> u64 {
        dir_size(&self.mirrors_dir())
    }

    /// Disk usage of ONE mirror (bytes) — Storage view (I8).
    #[must_use]
    pub fn mirror_bytes(&self, owner: &str, repo: &str) -> u64 {
        dir_size(&self.mirror_path(owner, repo))
    }

    /// LRU eviction while usage exceeds `quota_bytes` — the mirror with
    /// the oldest last fetch leaves first. Returns the
    /// evicted `(owner, repo)` pairs (the API puts their projects in error).
    /// The most recently fetched mirror is evicted only last; a
    /// cache reduced to a single mirror is never emptied.
    #[must_use]
    pub fn evict_lru(&self, quota_bytes: u64) -> Vec<(String, String)> {
        let mut evicted = Vec::new();
        let mut mirrors = self.list_mirrors();
        while self.usage_bytes() > quota_bytes && mirrors.len() > 1 {
            let Some((owner, repo)) = mirrors.first().cloned() else {
                break;
            };
            if self.remove_mirror(&owner, &repo) {
                evicted.push((owner.clone(), repo.clone()));
            }
            mirrors.remove(0);
        }
        evicted
    }

    /// Removes a whole mirror (Storage view, removal of the last
    /// project referencing it, LRU eviction).
    pub fn remove_mirror(&self, owner: &str, repo: &str) -> bool {
        let mirror = self.mirror_path(owner, repo);
        if !mirror.exists() {
            return false;
        }
        std::fs::remove_dir_all(&mirror).is_ok()
    }

    /// ORPHAN purge (Storage view): the residual `tmp/scan-*` and
    /// mirrors no longer used by any project. Returns
    /// (removed tmp, removed mirrors, freed bytes).
    pub fn purge_orphans(&self, used: &dyn Fn(&str, &str) -> bool) -> (usize, usize, u64) {
        let before = dir_size(&self.root);
        let removed_tmp = self.sweep_tmp();
        let mut removed_mirrors = 0;
        for (owner, repo) in self.list_mirrors() {
            if !used(&owner, &repo) && self.remove_mirror(&owner, &repo) {
                removed_mirrors += 1;
            }
        }
        let freed = before.saturating_sub(dir_size(&self.root));
        (removed_tmp, removed_mirrors, freed)
    }

    // -- Rate limit (dated stamp in the cache) ------------------------------

    /// The pending rate limit deadline (`None` = no request
    /// blocked) — dated stamp in the cache, read BEFORE any request.
    #[must_use]
    pub fn rate_limited_until(&self) -> Option<i64> {
        let stamp = self.root.join(RATE_LIMIT_STAMP);
        std::fs::read_to_string(stamp)
            .ok()
            .and_then(|text| text.trim().parse().ok())
    }

    /// Records the `retry-after` deadline (epoch s) — no GitHub call
    /// may go out before it (SPEC-008).
    pub fn mark_rate_limited(&self, until_epoch: i64) {
        let _ = ensure_private_dir(&self.root);
        let _ = std::fs::write(self.root.join(RATE_LIMIT_STAMP), until_epoch.to_string());
    }

    /// Clears the stamp (called after a successful request).
    pub fn clear_rate_limit(&self) {
        let _ = std::fs::remove_file(self.root.join(RATE_LIMIT_STAMP));
    }
}

/// Informational log (tracing) without panic — logging is never an
/// error path.
fn tracing_or_silent(message: &str) {
    tracing::info!(target: "nexus_core", "{message}");
}
/// Process-local counter (uniqueness of tmp/scan-* paths).
fn worktree_counter() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    COUNTER.fetch_add(1, Ordering::Relaxed)
}

fn now_epoch_millis() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

/// The size of a file tree (bytes, what `du` counts).
fn dir_size(path: &Path) -> u64 {
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(_) => return 0,
    };
    if metadata.is_file() {
        return metadata.len();
    }
    if !metadata.is_dir() {
        return 0;
    }
    let mut total = 0;
    let Ok(entries) = std::fs::read_dir(path) else {
        return total;
    };
    for entry in entries.flatten() {
        total += dir_size(&entry.path());
    }
    total
}

// ---------------------------------------------------------------------------
// Client API GitHub — GET /repos/{owner}/{repo} (default_branch + size)
// ---------------------------------------------------------------------------

/// What the `GET /repos/{owner}/{repo}` call gives the SPEC-014 contract:
/// the `default_branch` (resolution at creation) and the estimated
/// `size` (in kilobytes — required field of the repository object, REST doc
/// GitHub "Repositories"), displayed BEFORE the first clone.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RepoInfo {
    /// `default_branch` field (required string; `None` if the response
    /// does not carry one — partial stub).
    pub default_branch: Option<String>,
    /// `size` field (required int): the repository size in KILOBYTES.
    pub size_kb: Option<u64>,
}

/// Minimal GitHub REST API client (anonymous, public repositories).
///
/// Reference documentation (read before implementation — SPEC-008 mission
/// and SPEC-014 review): `GET /repos/{owner}/{repo}` answers 200 with
/// the repository object (`default_branch` and `size` required, `size` =
/// size in kilobytes), 301 (moved), 403 (refused) or 404 (missing
/// resource — this is also the answer for a private repository accessed
/// anonymously). Rate limit headers: `x-ratelimit-remaining`,
/// `x-ratelimit-reset` (UTC epoch seconds) and `retry-after` (seconds,
/// secondary limits) — exceeding the primary limit gives 403 **or 429**
/// with `x-ratelimit-remaining: 0`, and the response headers are the
/// authoritative source. Every request carries a `User-Agent` (required by
/// GitHub).
pub struct GithubApi {
    agent: ureq::Agent,
    base_url: String,
}

impl GithubApi {
    /// An anonymous client targeting `base_url` (production:
    /// `https://api.github.com`, setting `github_api_base`).
    #[must_use]
    pub fn new(base_url: impl Into<String>) -> Self {
        // http_status_as_error(false): 4xx/5xx arrive as Ok(response)
        // with their HEADERS — indispensable for reading the rate limit.
        let config = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(NETWORK_TIMEOUT))
            .build();
        Self {
            agent: ureq::Agent::new_with_config(config),
            base_url: base_url.into().trim_end_matches('/').to_string(),
        }
    }

    /// `GET /repos/{owner}/{repo}` → [`RepoInfo`] (default_branch + size).
    /// Errors: 404 → [`GithubError::Private`] (a private repository answers
    /// 404 to anonymous callers), 403/429 with exhausted budget →
    /// [`GithubError::RateLimited`] (the deadline is `retry-after`, else
    /// `x-ratelimit-reset`, else 60 s — GitHub docs), the rest →
    /// [`GithubError::Network`].
    pub fn repo_info(
        &self,
        owner: &str,
        repo: &str,
        now_epoch: i64,
    ) -> Result<RepoInfo, GithubError> {
        let url = format!("{}/repos/{owner}/{repo}", self.base_url);
        let request = self
            .agent
            .get(&url)
            .header("User-Agent", crate::NAME)
            .header("Accept", "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2022-11-28");
        let mut response = match request.call() {
            Ok(response) => response,
            Err(error) => return Err(network_error(&error)),
        };
        let status = response.status().as_u16();
        let remaining = header(&response, "x-ratelimit-remaining");
        let retry_after =
            header(&response, "retry-after").and_then(|raw| raw.trim().parse::<i64>().ok());
        if status == 403 || status == 429 {
            if remaining.is_some_and(|value| value.trim() == "0") {
                // Primary limit: do not retry before x-ratelimit-reset
                // (UTC epoch seconds); retry-after (secondary limits)
                // takes precedence when present.
                let wait = retry_after
                    .or_else(|| {
                        header(&response, "x-ratelimit-reset")
                            .and_then(|raw| raw.trim().parse::<i64>().ok())
                            .map(|reset| (reset - now_epoch).max(1))
                    })
                    .unwrap_or(60);
                return Err(GithubError::RateLimited(wait));
            }
            if let Some(wait) = retry_after {
                return Err(GithubError::RateLimited(wait));
            }
            return Err(GithubError::Network(format!("http {status}")));
        }
        if status == 404 {
            // An anonymous caller cannot tell "private" from "absent": GitHub
            // answers 404 to both — the spec rules (referral to SPEC-009).
            return Err(GithubError::Private);
        }
        if status != 200 {
            return Err(GithubError::Network(format!("http {status}")));
        }
        let body = match response.body_mut().read_to_string() {
            Ok(body) => body,
            Err(error) => return Err(network_error(&error)),
        };
        let json: serde_json::Value = serde_json::from_str(&body)
            .map_err(|error| GithubError::Network(format!("unexpected response: {error}")))?;
        Ok(RepoInfo {
            default_branch: json
                .get("default_branch")
                .and_then(serde_json::Value::as_str)
                .map(str::to_string),
            size_kb: json.get("size").and_then(serde_json::Value::as_u64),
        })
    }

    /// `default_branch` alone (resolution at creation without a ref).
    pub fn default_branch(
        &self,
        owner: &str,
        repo: &str,
        now_epoch: i64,
    ) -> Result<String, GithubError> {
        self.repo_info(owner, repo, now_epoch).and_then(|info| {
            info.default_branch.ok_or_else(|| {
                GithubError::Network("unexpected response (missing default_branch)".to_string())
            })
        })
    }

    /// `GET /user` (GitHub REST docs "Get the authenticated user") — the
    /// `login` of the bundle (SPEC-022: read ONCE at login, kept
    /// across refresh). Called with the `ghu_` in the `Authorization:
    /// Bearer` header — the token NEVER leaves this header (never the URL,
    /// never a body, never a response returned to the caller).
    pub fn authenticated_user(&self, token: &str, now_epoch: i64) -> Result<String, GithubError> {
        let json = self.authed_get_json("/user", token, now_epoch)?;
        json.get("login")
            .and_then(serde_json::Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| GithubError::Network("unexpected response (missing login)".to_string()))
    }

    /// `GET /user/installations?per_page=100` (GitHub REST docs "List
    /// app installations accessible to the user access token", SPEC-022)
    /// — the App installations visible to the connected account.
    /// Returns the `id`s in the order returned by GitHub (the selector's
    /// aggregation walks them sequentially). `installed` (state
    /// "authorized but not installed") is derived from this non-empty
    /// page 1. NEVER `/user/repos` (removed by SPEC-022).
    pub fn installations(&self, token: &str, now_epoch: i64) -> Result<Vec<u64>, GithubError> {
        let json = self.authed_get_json("/user/installations?per_page=100", token, now_epoch)?;
        let items = json
            .get("installations")
            .and_then(serde_json::Value::as_array)
            .ok_or_else(|| {
                GithubError::Network("unexpected response (missing installations)".to_string())
            })?;
        Ok(items
            .iter()
            .filter_map(|item| item.get("id").and_then(serde_json::Value::as_u64))
            .collect())
    }

    /// `GET /user/installations/{installation_id}/repositories` (REST
    /// docs "List repositories accessible to the user access token") —
    /// one page of repositories of ONE installation, `total_count` in front. The
    /// token travels ONLY in the `Authorization` header (never
    /// the URL, never the response).
    pub fn installation_repos(
        &self,
        token: &str,
        installation_id: u64,
        page: u32,
        per_page: u32,
        now_epoch: i64,
    ) -> Result<InstallReposPage, GithubError> {
        let path = format!(
            "/user/installations/{installation_id}/repositories?per_page={per_page}&page={page}"
        );
        let json = self.authed_get_json(&path, token, now_epoch)?;
        let items = json
            .get("repositories")
            .and_then(serde_json::Value::as_array)
            .ok_or_else(|| {
                GithubError::Network("unexpected response (missing repositories)".to_string())
            })?;
        Ok(InstallReposPage {
            total_count: json
                .get("total_count")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(u64::try_from(items.len()).unwrap_or(u64::MAX)),
            repos: items.iter().map(parse_repo).collect(),
        })
    }

    /// The requested page of the selector (SPEC-022 "Listing"): walks
    /// the installations SEQUENTIALLY until the window
    /// `[(page-1)·100, page·100)` is filled, then probes (`per_page=1`) the
    /// remaining installations to complete the aggregated total. `total` =
    /// sum of the `total_count`s; `has_more` = remainder of the current
    /// installation OR remaining installations. Without an installation:
    /// [`GithubError::NotInstalled`] (409 on the API side). The exact global
    /// multi-installation sort is an accepted gap: the
    /// descending `updated_at` sort applies to the aggregated page.
    pub fn installations_repos_page(
        &self,
        token: &str,
        page: u32,
        now_epoch: i64,
    ) -> Result<InstallationsRepoPage, GithubError> {
        const PAGE_SIZE: usize = 100;
        let installations = self.installations(token, now_epoch)?;
        if installations.is_empty() {
            return Err(GithubError::NotInstalled);
        }
        let skip = usize::try_from(u64::from(page.saturating_sub(1)) * 100).unwrap_or(usize::MAX);
        let mut collected: Vec<UserRepo> = Vec::with_capacity(PAGE_SIZE);
        let mut total: u64 = 0;
        let mut has_more = false;
        let mut skip_left = skip;
        'outer: for (index, installation) in installations.iter().enumerate() {
            // Page 1 of this installation: total_count known from here
            // (constant across all the installation's pages).
            let mut current = self.installation_repos(token, *installation, 1, 100, now_epoch)?;
            total += current.total_count;
            let pages = current.total_count.div_ceil(100);
            let mut page_number: u32 = 1;
            loop {
                let items_on_page = current.repos.len();
                for repo in current.repos.drain(..) {
                    if skip_left > 0 {
                        skip_left -= 1;
                    } else if collected.len() < PAGE_SIZE {
                        collected.push(repo);
                    }
                }
                if collected.len() >= PAGE_SIZE {
                    // Window full: remainder of THIS installation (items
                    // consumed < its total) OR remaining
                    // installations — even exhausted, the next one may have
                    // repositories.
                    let consumed = u64::from(page_number - 1) * 100
                        + u64::try_from(items_on_page).unwrap_or(0);
                    has_more = consumed < current.total_count || index + 1 < installations.len();
                    // The aggregated total: probe (per_page=1) each
                    // remaining installation — one round-trip each.
                    for later in &installations[index + 1..] {
                        let probe = self.installation_repos(token, *later, 1, 1, now_epoch)?;
                        total += probe.total_count;
                    }
                    break 'outer;
                }
                page_number += 1;
                if u64::from(page_number) > pages {
                    break;
                }
                current =
                    self.installation_repos(token, *installation, page_number, 100, now_epoch)?;
            }
        }
        // Descending `updated_at` sort of the aggregated page (the
        // installations endpoint offers no `sort` — accepted gap).
        collected.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
        Ok(InstallationsRepoPage {
            repos: collected,
            total,
            has_more,
        })
    }

    /// The authenticated GET common to the `/user*` routes (SPEC-022):
    /// `Authorization: Bearer <ghu_>` — the token travels ONLY in
    /// this header (never the URL, never a body) — plus the classification
    /// of failures: 403/429 with exhausted budget → [`GithubError::RateLimited`]
    /// (same headers as [`GithubApi::repo_info`], authoritative
    /// source), 401 → [`GithubError::Unauthorized`] (the reactive
    /// refresh belongs to the caller), any other non-200 →
    /// [`GithubError::Network`] (status only, never a body that could
    /// echo values). A cross-host redirect does NOT transfer
    /// the `Authorization` header (ureq: `RedirectAuthHeaders::Never`,
    /// default — proof `redirect_to_other_host_does_not_forward_authorization`).
    fn authed_get_json(
        &self,
        path_and_query: &str,
        token: &str,
        now_epoch: i64,
    ) -> Result<serde_json::Value, GithubError> {
        let url = format!("{}{path_and_query}", self.base_url);
        let request = self
            .agent
            .get(&url)
            .header("User-Agent", crate::NAME)
            .header("Accept", "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2022-11-28")
            .header("Authorization", format!("Bearer {token}"));
        let mut response = match request.call() {
            Ok(response) => response,
            Err(error) => return Err(network_error(&error)),
        };
        let status = response.status().as_u16();
        let remaining = header(&response, "x-ratelimit-remaining");
        let retry_after =
            header(&response, "retry-after").and_then(|raw| raw.trim().parse::<i64>().ok());
        if status == 403 || status == 429 {
            if remaining.is_some_and(|value| value.trim() == "0") {
                let wait = retry_after
                    .or_else(|| {
                        header(&response, "x-ratelimit-reset")
                            .and_then(|raw| raw.trim().parse::<i64>().ok())
                            .map(|reset| (reset - now_epoch).max(1))
                    })
                    .unwrap_or(60);
                return Err(GithubError::RateLimited(wait));
            }
            if let Some(wait) = retry_after {
                return Err(GithubError::RateLimited(wait));
            }
            return Err(GithubError::Network(format!("http {status}")));
        }
        if status == 401 {
            return Err(GithubError::Unauthorized);
        }
        if status != 200 {
            return Err(GithubError::Network(format!("http {status}")));
        }
        let body = match response.body_mut().read_to_string() {
            Ok(body) => body,
            Err(error) => return Err(network_error(&error)),
        };
        serde_json::from_str(&body)
            .map_err(|error| GithubError::Network(format!("unexpected response: {error}")))
    }
}

/// One page of repositories of ONE installation (REST docs: `total_count`
/// first + `repositories` array).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallReposPage {
    /// The `total_count` field of the response.
    pub total_count: u64,
    /// The repository page (SPEC-021 mapping kept).
    pub repos: Vec<UserRepo>,
}

/// The selector's aggregated page (SPEC-022): the requested window, the
/// total SUMMED across installations, the next-page indicator.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallationsRepoPage {
    /// The repositories of the requested window (≤ 100).
    pub repos: Vec<UserRepo>,
    /// Sum of the `total_count`s of all installations.
    pub total: u64,
    /// `true` when a next page makes sense (remainder of the current
    /// installation or remaining installations).
    pub has_more: bool,
}

/// The projection of the GitHub repository object consumed by the
/// selector (SPEC-021 mapping kept — `full_name` is not re-read:
/// `owner.login` + `name` are enough). NO sensitive field: no token,
/// no permissions, no clone URL.
fn parse_repo(item: &serde_json::Value) -> UserRepo {
    UserRepo {
        owner: item
            .pointer("/owner/login")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_string(),
        name: item
            .get("name")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_string(),
        private: item
            .get("private")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false),
        default_branch: item
            .get("default_branch")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_string(),
        updated_at: item
            .get("updated_at")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_string(),
        archived: item
            .get("archived")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false),
    }
}

/// A repository visible to the installation (SPEC-022, projection IDENTICAL to
/// SPEC-021) — consumed by the repository selector, which does not change.
/// NO sensitive field: no token, no permissions, no clone URL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserRepo {
    /// Owner (`owner.login`).
    pub owner: String,
    /// Repository name.
    pub name: String,
    /// `true` if private (selector badge).
    pub private: bool,
    /// Default branch (placeholder of the ref field).
    pub default_branch: String,
    /// Last update date RFC 3339 (`sort=updated` sort).
    pub updated_at: String,
    /// `true` if archived.
    pub archived: bool,
}

fn header(response: &ureq::http::Response<ureq::Body>, name: &str) -> Option<String> {
    response
        .headers()
        .get(name)
        .and_then(|value| value.to_str().ok())
        .map(str::to_string)
}

/// Any transport error (DNS, refused connection, timeout) is a
/// network failure — the detail is filtered.
fn network_error(error: &ureq::Error) -> GithubError {
    let detail = match error {
        ureq::Error::Timeout(_) => "timeout (30s)".to_string(),
        ureq::Error::HostNotFound => "host not found".to_string(),
        ureq::Error::StatusCode(code) => format!("http {code}"),
        other => other.to_string(),
    };
    GithubError::Network(detail)
}

// ---------------------------------------------------------------------------
// Tests — no network: local bare repositories (file://), synthetic stderr
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn manager(dir: &tempfile::TempDir) -> MirrorManager {
        MirrorManager::new(dir.path().to_path_buf())
    }

    /// A local bare repo serving as upstream, with `commits` commits.
    /// The whole corpus (work clone + bare) lives in `fixtures`, a
    /// folder SEPARATE from the cache — never a work clone in the
    /// scope of [`MirrorManager::list_mirrors`].
    fn bare_upstream(fixtures: &tempfile::TempDir, name: &str, commits: usize) -> PathBuf {
        let work = fixtures.path().join(format!("{name}-work"));
        std::fs::create_dir_all(&work).unwrap();
        let run = |args: &[&str], cwd: &Path| {
            let output = Command::new("git")
                .args(args)
                .current_dir(cwd)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_AUTHOR_NAME", "Ada")
                .env("GIT_AUTHOR_EMAIL", "ada@example.com")
                .env("GIT_COMMITTER_NAME", "Ada")
                .env("GIT_COMMITTER_EMAIL", "ada@example.com")
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "git {args:?} failed: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        };
        run(&["init", "-q", "-b", "main"], &work);
        for i in 0..commits {
            std::fs::write(
                work.join(format!("f{i}.ts")),
                format!("export const n{i} = {i};\n"),
            )
            .unwrap();
            run(&["add", "-A"], &work);
            run(&["commit", "-q", "-m", &format!("commit {i}")], &work);
        }
        let bare = fixtures
            .path()
            .join("upstream")
            .join("ada")
            .join(format!("{name}.git"));
        std::fs::create_dir_all(bare.parent().unwrap()).unwrap();
        run(
            &[
                "clone",
                "-q",
                "--mirror",
                &work.to_string_lossy(),
                &bare.to_string_lossy(),
            ],
            fixtures.path(),
        );
        bare
    }

    #[test]
    fn validation_accepts_branches_tags_and_shas() {
        assert!(GithubSource::parse("ada", "katana", "main").is_ok());
        assert!(GithubSource::parse("ada", "katana", "v1.0.0+build").is_ok());
        assert!(
            GithubSource::parse("ada", "katana", "3e5c8b8c9d0e1f2a3b4c5d6e7f8a9b0c1d2e3f4a")
                .is_ok()
        );
        assert!(GithubSource::parse("ada", "katana", "").is_ok()); // default_branch
        assert!(GithubSource::parse("ada", "katana.dev_x", "feature/x").is_ok());
    }

    #[test]
    fn validation_rejects_traversal_options_and_separators() {
        assert!(matches!(
            GithubSource::parse("", "katana", "main"),
            Err(GithubError::Invalid(_))
        ));
        assert!(matches!(
            GithubSource::parse("../etc", "katana", "main"),
            Err(GithubError::Invalid(_))
        ));
        assert!(matches!(
            GithubSource::parse("ada", "..", "main"),
            Err(GithubError::Invalid(_))
        ));
        assert!(matches!(
            GithubSource::parse("ada", "-repo", "main"),
            Err(GithubError::Invalid(_))
        ));
        assert!(matches!(
            GithubSource::parse("ada", "katana", "-x"),
            Err(GithubError::Invalid(_))
        ));
        assert!(matches!(
            GithubSource::parse("ada", "katana", "a:b"),
            Err(GithubError::Invalid(_))
        ));
        assert!(matches!(
            GithubSource::parse("ada", "katana", "a..b"),
            Err(GithubError::Invalid(_))
        ));
        assert!(matches!(
            GithubSource::parse("ada lovelace", "katana", "main"),
            Err(GithubError::Invalid(_))
        ));
    }

    #[test]
    fn ref_is_sha_detects_full_shas() {
        let source =
            GithubSource::parse("ada", "k", "3e5c8b8c9d0e1f2a3b4c5d6e7f8a9b0c1d2e3f4a").unwrap();
        assert!(source.ref_is_sha());
        let branch = GithubSource::parse("ada", "k", "main").unwrap();
        assert!(!branch.ref_is_sha());
        let short = GithubSource::parse("ada", "k", "3e5c8b8").unwrap();
        assert!(!short.ref_is_sha());
    }

    #[test]
    fn remote_url_joins_base_owner_repo() {
        assert_eq!(
            MirrorManager::remote_url("https://github.com", "ada", "katana"),
            "https://github.com/ada/katana.git"
        );
        assert_eq!(
            MirrorManager::remote_url("https://github.com/", "ada", "katana"),
            "https://github.com/ada/katana.git"
        );
        assert_eq!(
            MirrorManager::remote_url("file:///tmp/up", "ada", "katana"),
            "file:///tmp/up/ada/katana.git"
        );
        // SPEC-063: git URLs keep FORWARD slashes — a windows-local
        // base carries backslashes: normalized once here (the URL
        // handed to git in argv and the credential scope derive from
        // this single string).
        assert_eq!(
            MirrorManager::remote_url("file://C:\\base\\upstream", "ada", "katana"),
            "file://C:/base/upstream/ada/katana.git"
        );
    }

    #[test]
    fn git_failures_are_classified_per_taxonomy() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = manager(&dir);
        assert!(matches!(
            classify_git_failure(
                "fatal: repository 'https://github.com/a/b.git/' not found",
                None,
                mgr.root()
            ),
            GithubError::RepoNotFound
        ));
        assert!(matches!(
            classify_git_failure(
                "fatal: could not read Username for 'https://github.com': terminal prompts disabled",
                None,
                mgr.root()
            ),
            GithubError::Private
        ));
        let network = classify_git_failure(
            "fatal: unable to access 'https://github.com/': Could not resolve host: github.com",
            None,
            mgr.root(),
        );
        assert!(matches!(network, GithubError::Network(_)));
        // The network message is filtered: neither the remote URL nor
        // the cache root.
        let filtered = classify_git_failure(
            "fatal: unable to access 'file:///tmp/opencode/xxx/up.git/': connection refused",
            Some("file:///tmp/opencode/xxx/up.git"),
            mgr.root(),
        );
        let text = filtered.to_string();
        assert!(!text.contains("/tmp/opencode"), "path filtered: {text}");
        assert!(text.contains("<remote>"), "remote filtered: {text}");
    }

    /// I4 + ephemeral pipeline: ls-remote resolves, the clone lands in
    /// tmp/scan-XXXX at 0700, the object read (ls-tree + cat-file via
    /// scan_objects) gives the same numbers as a disk scan (I2),
    /// the purge leaves zero file (I1).
    #[test]
    fn ephemeral_pipeline_ls_remote_clone_objects_purge() {
        use crate::config::ProjectConfig;
        use crate::scan::{ScanCaps, scan_objects, scan_project};

        let fixtures = tempfile::tempdir().unwrap();
        let cache = tempfile::tempdir().unwrap();
        let upstream = bare_upstream(&fixtures, "katana", 2);
        let mgr = manager(&cache);
        let remote = format!("file://{}", upstream.display());

        // [1] ls-remote: no object, no mirror created.
        let sha = mgr
            .ls_remote(&remote, "main", NETWORK_TIMEOUT, 300, None)
            .unwrap();
        assert_eq!(sha.len(), 40);
        assert!(!mgr.mirrors_dir().join("ada").exists(), "no mirror");
        assert_eq!(mgr.list_mirrors(), Vec::<(String, String)>::new());

        // [3] Ephemeral clone into tmp/scan-XXXX, 0700.
        let tmp = mgr
            .clone_ephemeral(&remote, NETWORK_TIMEOUT, 300, None)
            .unwrap();
        assert!(
            tmp.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with(TMP_PREFIX)
        );
        assert!(
            tmp.parent().unwrap() == mgr.tmp_dir(),
            "clone in the cache tmp/, never /tmp"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&tmp).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o700, "private ephemeral clone (I3)");
        }

        // [4] Object read — same numbers as the local disk scan
        // of the same sha (I2, SPEC-014 proof #15 without symlink).
        let work = fixtures.path().join("katana-work");
        let config = ProjectConfig::with_defaults();
        let window = crate::config::ScanWindow::single_day(chrono_local_today());
        let now = chrono::Utc::now().fixed_offset();
        let from_disk = scan_project(&work, &config, &window, now).unwrap();
        assert_eq!(from_disk.head_hash, sha);
        let from_objects = scan_objects(
            &tmp,
            &sha,
            &config,
            &window,
            now,
            &ScanCaps {
                timeout: NETWORK_TIMEOUT,
                ..ScanCaps::default()
            },
        )
        .unwrap();
        assert_eq!(from_disk.total_lines, from_objects.total_lines);
        assert_eq!(from_disk.code_lines, from_objects.code_lines);
        assert_eq!(from_disk.test_lines, from_objects.test_lines);
        assert_eq!(from_disk.commits.len(), from_objects.commits.len());
        assert_eq!(from_disk.days.len(), from_objects.days.len());
        for (a, b) in from_disk.days.iter().zip(from_objects.days.iter()) {
            assert_eq!(a, b, "identical day aggregate");
        }
        assert!(
            from_objects
                .warnings
                .iter()
                .all(|w| !w.contains("unreadable")),
            "no unreadable warning: {:?}",
            from_objects.warnings
        );

        // [6] Purge: zero file of the repo survives (I1).
        mgr.purge_tmp(&tmp);
        assert!(!tmp.exists());
        assert_eq!(mgr.tmp_entries(), 0);
        assert_eq!(mgr.tmp_usage(), 0);
    }

    /// SPEC-014 PROOF #22 — hostile file names through the object
    /// reader: space, UTF-8 accents, quote, newline WITHIN the name,
    /// deep path. Same counters as the disk read (SPEC-003)
    /// on the same tree — `ls-tree -z` + `cat-file --batch` never
    /// quote (raw bytes, NUL-separated), unlike the non -z mode.
    #[test]
    fn hostile_file_names_count_identically_through_objects_and_disk() {
        use crate::config::{ProjectConfig, ScanWindow};
        use crate::scan::{ScanCaps, scan_objects, scan_project};

        let fixtures = tempfile::tempdir().unwrap();
        let cache = tempfile::tempdir().unwrap();
        let work = fixtures.path().join("hostile-work");
        std::fs::create_dir_all(&work).unwrap();
        let run = |args: &[&str], cwd: &Path| {
            let output = Command::new("git")
                .args(args)
                .current_dir(cwd)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_AUTHOR_NAME", "Ada")
                .env("GIT_AUTHOR_EMAIL", "ada@example.com")
                .env("GIT_COMMITTER_NAME", "Ada")
                .env("GIT_COMMITTER_EMAIL", "ada@example.com")
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "git {args:?} failed: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        };
        run(&["init", "-q", "-b", "main"], &work);
        // One file per name trap, each with a distinct line count
        // to verify the blob ⇆ path attribution. SPEC-063: the hostile
        // set is PLATFORM-AWARE — NTFS forbids `"` and control
        // characters in names, so Windows exercises the legal-but-
        // twisted set (unicode, spaces, depth); Unix keeps the full
        // hostile set. The PROPERTY is unchanged: the blob ⇆ path
        // attribution is IDENTICAL through the objects and the disk.
        #[cfg(unix)]
        let files: Vec<(String, String)> = vec![
            ("src/a b.ts".to_string(), "1\n2\n3\n".to_string()), // spaces
            ("src/café-ü.ts".to_string(), "1\n2\n3\n4\n".to_string()), // non-ASCII UTF-8
            ("src/re\"port.ts".to_string(), "1\n2\n".to_string()), // quote
            ("src/new\nline.ts".to_string(), "1\n".to_string()), // newline within the name
            (
                "deep/a/b/c/d/e/f/g.ts".to_string(),
                "1\n2\n3\n4\n5\n".to_string(),
            ), // depth
            ("src/plain.ts".to_string(), "1\n".to_string()),
        ];
        #[cfg(not(unix))]
        let files: Vec<(String, String)> = vec![
            ("src/a b.ts".to_string(), "1\n2\n3\n".to_string()), // spaces
            ("src/café-ü.ts".to_string(), "1\n2\n3\n4\n".to_string()), // non-ASCII UTF-8
            ("src/-not-a-flag.ts".to_string(), "1\n2\n".to_string()), // leading dash
            ("src/a--b--name.ts".to_string(), "1\n".to_string()), // double dashes
            (
                "deep/a/b/c/d/e/f/g.ts".to_string(),
                "1\n2\n3\n4\n5\n".to_string(),
            ), // depth
            ("src/plain.ts".to_string(), "1\n".to_string()),
        ];
        for (path, content) in &files {
            let full = work.join(path);
            std::fs::create_dir_all(full.parent().unwrap()).unwrap();
            std::fs::write(full, content).unwrap();
        }
        run(&["add", "-A"], &work);
        run(&["commit", "-q", "-m", "hostile names"], &work);

        let upstream = fixtures.path().join("upstream/ada/hostile.git");
        std::fs::create_dir_all(upstream.parent().unwrap()).unwrap();
        run(
            &[
                "clone",
                "-q",
                "--mirror",
                &work.to_string_lossy(),
                &upstream.to_string_lossy(),
            ],
            fixtures.path(),
        );

        let mgr = manager(&cache);
        let remote = format!("file://{}", upstream.display());
        let sha = mgr
            .ls_remote(&remote, "main", NETWORK_TIMEOUT, 300, None)
            .unwrap();
        let tmp = mgr
            .clone_ephemeral(&remote, NETWORK_TIMEOUT, 300, None)
            .unwrap();

        let config = ProjectConfig::with_defaults();
        let window = ScanWindow::single_day(chrono_local_today());
        let now = chrono::Utc::now().fixed_offset();
        let from_disk = scan_project(&work, &config, &window, now).unwrap();
        let from_objects = scan_objects(
            &tmp,
            &sha,
            &config,
            &window,
            now,
            &ScanCaps {
                timeout: NETWORK_TIMEOUT,
                ..ScanCaps::default()
            },
        )
        .unwrap();
        mgr.purge_tmp(&tmp);

        // Same totals, day for day, commit for commit — including the
        // hostile-named files (newline included: ls-files -z on the
        // disk side, ls-tree -z on the objects side, neither quotes).
        assert_eq!(from_disk.total_lines, from_objects.total_lines);
        assert_eq!(from_disk.code_lines, from_objects.code_lines);
        assert_eq!(from_disk.test_lines, from_objects.test_lines);
        assert_eq!(from_disk.commits.len(), from_objects.commits.len());
        for (disk, objects) in from_disk.commits.iter().zip(from_objects.commits.iter()) {
            assert_eq!(disk, objects, "identical commit (hash, numstat)");
        }
        assert_eq!(from_disk.days, from_objects.days, "identical day aggregate");
        // Expected Σ of the 6 files: 3+4+2+1+5+1 = 16 lines.
        assert_eq!(from_objects.total_lines, 16);
        assert!(
            !from_objects
                .warnings
                .iter()
                .any(|w| w.contains("unreadable"))
        );
    }

    fn chrono_local_today() -> chrono::NaiveDate {
        chrono::Utc::now()
            .with_timezone(&chrono_tz::Europe::Paris)
            .date_naive()
    }

    /// I4: when the ref is unknown to the repo, ls-remote comes out
    /// empty → dedicated RefNotFound.
    #[test]
    fn ls_remote_unknown_ref_is_ref_not_found() {
        let fixtures = tempfile::tempdir().unwrap();
        let cache = tempfile::tempdir().unwrap();
        let upstream = bare_upstream(&fixtures, "katana", 1);
        let mgr = manager(&cache);
        let remote = format!("file://{}", upstream.display());
        assert!(matches!(
            mgr.ls_remote(&remote, "nope", NETWORK_TIMEOUT, 300, None),
            Err(GithubError::RefNotFound(reference)) if reference == "nope"
        ));
        // An absent repo is RepoNotFound (not "network").
        let missing = fixtures.path().join("nowhere").join("ghost.git");
        assert!(matches!(
            mgr.ls_remote(
                &format!("file://{}", missing.display()),
                "main",
                NETWORK_TIMEOUT,
                300,
                None,
            ),
            Err(GithubError::RepoNotFound)
        ));
    }

    /// I7: the startup sweep removes any residual tmp/scan-*.
    #[test]
    fn startup_sweep_removes_leftover_scan_dirs() {
        let cache = tempfile::tempdir().unwrap();
        let mgr = manager(&cache);
        std::fs::create_dir_all(mgr.tmp_dir().join("scan-abc").join("objects/pack")).unwrap();
        std::fs::write(mgr.tmp_dir().join("scan-abc").join("HEAD"), "ref: main\n").unwrap();
        std::fs::create_dir_all(mgr.tmp_dir().join("scan-def")).unwrap();
        // A non-scan directory is respected.
        std::fs::create_dir_all(mgr.tmp_dir().join("other")).unwrap();
        // tmp_entries counts only the scan-* (what the sweep destroys).
        assert_eq!(mgr.tmp_entries(), 2);
        let removed = mgr.sweep_tmp();
        assert_eq!(removed, 2);
        assert_eq!(mgr.tmp_entries(), 0);
        assert!(mgr.tmp_dir().join("other").exists());
    }

    /// I1 + opt-in persistence: the ephemeral clone installed as a
    /// mirror (keep_offline) stays at 0700, listed, with an LRU
    /// buffer.
    #[test]
    fn keep_offline_installs_the_mirror_private_and_listed() {
        let fixtures = tempfile::tempdir().unwrap();
        let cache = tempfile::tempdir().unwrap();
        let upstream = bare_upstream(&fixtures, "katana", 1);
        let mgr = manager(&cache);
        let remote = format!("file://{}", upstream.display());
        let tmp = mgr
            .clone_ephemeral(&remote, NETWORK_TIMEOUT, 300, None)
            .unwrap();
        mgr.install_mirror(&tmp, "ada", "katana", 512, 1_000)
            .unwrap();
        let mirror = mgr.mirror_path("ada", "katana");
        assert!(mirror.is_dir());
        assert!(!tmp.exists(), "tmp moved (installed), nothing left behind");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&mirror).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o700, "private mirror (I3)");
            let dir_mode = std::fs::metadata(mgr.mirrors_dir())
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(dir_mode, 0o700, "mirrors/ at 0700 (SPEC-014 proof #5)");
        }
        assert_eq!(mgr.last_fetch("ada", "katana"), 1_000);
        assert_eq!(mgr.list_mirrors(), vec![("ada".into(), "katana".into())]);
        // The mirror knows the ref: local resolution (offline scan).
        let sha = mgr.resolve_local(&mirror, "main", NETWORK_TIMEOUT).unwrap();
        assert_eq!(sha.len(), 40);
        assert!(mgr.mirror_has("ada", "katana", &sha, NETWORK_TIMEOUT));
        // Per-repo quota: a too-big mirror is refused and deleted.
        let tmp2 = mgr
            .clone_ephemeral(&remote, NETWORK_TIMEOUT, 300, None)
            .unwrap();
        let error = mgr.install_mirror(&tmp2, "ada", "huge", 0, 2_000);
        assert!(matches!(error, Err(GithubError::Quota(_))), "{error:?}");
        assert!(!mgr.mirror_path("ada", "huge").exists());
    }

    /// SPEC-014 PROOF #5 (mechanism) — ATOMIC creation at 0700:
    /// every component of a new path is private FROM ITS CREATION
    /// (`DirBuilder::mode` passed to mkdir — never a 0755 window),
    /// and an old directory (laid down at 0755 by an earlier version)
    /// is brought back to 0700.
    #[test]
    #[cfg(unix)]
    fn ensure_private_dir_creates_atomically_at_0700() {
        use std::os::unix::fs::PermissionsExt;

        let cache = tempfile::tempdir().unwrap();
        let nested = cache.path().join("mirrors/ada/nested.git");
        ensure_private_dir(&nested).unwrap();
        for component in [
            cache.path().join("mirrors"),
            cache.path().join("mirrors/ada"),
            nested.clone(),
        ] {
            let mode = std::fs::metadata(&component).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o700, "atomic 0700 creation: {component:?}");
        }

        // Bringing back an old directory.
        let legacy = cache.path().join("legacy.git");
        std::fs::create_dir_all(&legacy).unwrap();
        std::fs::set_permissions(&legacy, std::fs::Permissions::from_mode(0o755)).unwrap();
        ensure_private_dir(&legacy).unwrap();
        let mode = std::fs::metadata(&legacy).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700, "old directory brought back to 0700");
    }

    /// I4: ls-remote alone when the mirror already knows the sha — no
    /// fetch (tested at the API level with a git shim, here we verify
    /// the brick: mirror_has).
    #[test]
    fn mirror_has_answers_without_network() {
        let fixtures = tempfile::tempdir().unwrap();
        let cache = tempfile::tempdir().unwrap();
        let upstream = bare_upstream(&fixtures, "katana", 1);
        let mgr = manager(&cache);
        let remote = format!("file://{}", upstream.display());
        let sha = mgr
            .ls_remote(&remote, "main", NETWORK_TIMEOUT, 300, None)
            .unwrap();
        let tmp = mgr
            .clone_ephemeral(&remote, NETWORK_TIMEOUT, 300, None)
            .unwrap();
        mgr.install_mirror(&tmp, "ada", "katana", 512, 0).unwrap();
        assert!(mgr.mirror_has("ada", "katana", &sha, NETWORK_TIMEOUT));
    }

    /// The migration of a PARTIAL mirror is RESILIENT to failure
    /// (blocking default fixed in `fetch_mirror`: the detection key was
    /// emptied BEFORE the `fetch --refetch` — a network failure made the
    /// partial mirror undetectable for life, silently). Scenario:
    /// mirror marked partial, refetch against an UNREACHABLE repo →
    /// the failure leaves the `remote.origin.partialclonefilter` key IN
    /// PLACE, so the next fetch is AGAIN detected partial; the idempotent
    /// refetch then succeeds, the key is emptied, and the complete mirror
    /// scans without network.
    #[test]
    fn failed_refetch_leaves_the_mirror_partial() {
        let fixtures = tempfile::tempdir().unwrap();
        let cache = tempfile::tempdir().unwrap();
        let upstream = bare_upstream(&fixtures, "katana", 2);
        let mgr = manager(&cache);
        let good = format!("file://{}", upstream.display());
        let sha = mgr
            .ls_remote(&good, "main", NETWORK_TIMEOUT, 300, None)
            .unwrap();

        // The mirror "of an earlier version": a clone without blobs
        // carrying the filter key. The file:// transport ignores the
        // filter (documented) — the key suffices to reproduce the exact
        // partial STATE that `fetch_mirror` must detect and migrate.
        let tmp = mgr
            .clone_ephemeral(&good, NETWORK_TIMEOUT, 300, None)
            .unwrap();
        mgr.install_mirror(&tmp, "ada", "katana", 512, 0).unwrap();
        let mirror = mgr.mirror_path("ada", "katana");
        let run = Command::new("git")
            .args(["config", "remote.origin.partialclonefilter", "blob:none"])
            .current_dir(&mirror)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .expect("git config");
        assert!(run.status.success(), "filter key set");

        // First fetch: the mirror's origin points to an UNREACHABLE
        // repo (the fetch starts from the mirror's config, as in
        // reality — network down or repo moved) → FAILURE. The key must
        // SURVIVE this failure.
        let missing = format!("file://{}/nowhere/ghost.git", fixtures.path().display());
        let run = Command::new("git")
            .args(["remote", "set-url", "origin", &missing])
            .current_dir(&mirror)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .expect("git remote set-url");
        assert!(run.status.success(), "origin diverted");
        assert!(
            mgr.fetch_mirror("ada", "katana", &missing, NETWORK_TIMEOUT, 300, None)
                .is_err(),
            "the fetch to an unreachable repo fails"
        );
        let key = Command::new("git")
            .args(["config", "remote.origin.partialclonefilter"])
            .current_dir(&mirror)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .expect("git config read");
        assert!(
            key.status.success(),
            "default fixed: the detection key survives the refetch failure \
             (the old order emptied it BEFORE the fetch — partial mirror for life)"
        );

        // Next fetch: the mirror is AGAIN detected partial, the refetch
        // (idempotent) succeeds against the real repo (origin restored:
        // the network "comes back"), the key is emptied.
        let run = Command::new("git")
            .args(["remote", "set-url", "origin", &good])
            .current_dir(&mirror)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .expect("git remote set-url");
        assert!(run.status.success(), "origin restored");
        mgr.fetch_mirror("ada", "katana", &good, NETWORK_TIMEOUT, 300, None)
            .expect("second fetch completes the mirror");
        let key = Command::new("git")
            .args(["config", "remote.origin.partialclonefilter"])
            .current_dir(&mirror)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .expect("git config read");
        assert!(
            !key.status.success(),
            "the key is emptied after a SUCCESSFUL migration"
        );
        // keepOffline promise (SPEC-014): the complete mirror answers
        // without network, and later fetchs are no longer migrations.
        assert!(mgr.mirror_has("ada", "katana", &sha, NETWORK_TIMEOUT));
        mgr.fetch_mirror("ada", "katana", &good, NETWORK_TIMEOUT, 300, None)
            .expect("incremental fetch");
    }

    /// Documented git behavior (SPEC-014, kept SPEC-023): on
    /// file:// transport git ignores any blob filter (complete clone,
    /// "filtering not recognized" warning, NEVER an
    /// error). SPEC-023 no longer passes any filter at all (full
    /// clone); this test remains the proof that the file:// test clones
    /// were already complete — and stays green on any git version.
    #[test]
    fn blob_filter_is_requested_and_degrades_quietly_on_file_transport() {
        let fixtures = tempfile::tempdir().unwrap();
        let work = fixtures.path().join("f-work");
        std::fs::create_dir_all(&work).unwrap();
        let run = |args: &[&str], cwd: &Path| {
            Command::new("git")
                .args(args)
                .current_dir(cwd)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                // SPEC-033: explicit identity through env — the CI
                // container has no global git config (`git commit` would
                // require user.name/email and would fail).
                .env("GIT_AUTHOR_NAME", "nexus-test")
                .env("GIT_AUTHOR_EMAIL", "test@nexus.local")
                .env("GIT_COMMITTER_NAME", "nexus-test")
                .env("GIT_COMMITTER_EMAIL", "test@nexus.local")
                .output()
                .unwrap()
        };
        assert!(run(&["init", "-q", "-b", "main"], &work).status.success());
        std::fs::write(work.join("a.ts"), "export const a = 1;\n").unwrap();
        assert!(run(&["add", "-A"], &work).status.success());
        assert!(run(&["commit", "-q", "-m", "init"], &work).status.success());
        let target = fixtures.path().join("partial.git");
        let out = run(
            &[
                "clone",
                "--bare",
                "--filter=blob:none",
                &work.to_string_lossy(),
                &target.to_string_lossy(),
            ],
            fixtures.path(),
        );
        assert!(out.status.success(), "the ignored filter is never an error");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains("filtering not recognized") || stderr.contains("filter"),
            "degradation reported by git: {stderr}"
        );
    }

    /// I6 + SPEC-014 proof #13: with a test token injected through
    /// `GIT_CONFIG_*` (SPEC-009 mechanism), the token appears NEITHER in
    /// argv NOR on disk — only in the git process's environment.
    #[test]
    fn credentials_travel_by_env_only_never_argv_nor_disk() {
        let fixtures = tempfile::tempdir().unwrap();
        let cache = tempfile::tempdir().unwrap();
        let upstream = bare_upstream(&fixtures, "katana", 1);

        // SPEC-063: the shim is the CROSS-PLATFORM FIXTURE BINARY
        // (nexus-git-shim — no shell script: Windows skipped it
        // entirely), copied under the platform git name; it logs argv
        // NUL-separated, dumps the WHOLE environment (`env`'s
        // replacement: the token IS meant to be witnessed here — the
        // fake token, a tempdir log), then runs the real git.
        let shim_dir = fixtures.path().join("shim");
        std::fs::create_dir_all(&shim_dir).unwrap();
        let argv_log = shim_dir.join("argv.log");
        let argv_log = argv_log.to_string_lossy().to_string();
        let env_log = shim_dir.join("env.log");
        let env_log = env_log.to_string_lossy().to_string();
        let real_git = which_git();
        let shim_exe = shim_dir.join(format!("git{}", std::env::consts::EXE_SUFFIX));
        std::fs::copy(nexus_git_shim::shim_bin_path(), &shim_exe)
            .expect("copy the git shim fixture binary");

        let mgr = MirrorManager::new(cache.path().to_path_buf());
        let remote = format!("file://{}", upstream.display());
        let token = "NEXUS_TEST_TOKEN=ghp_test1234567890abcdef";
        // The PATH passed to the git process = shim first + real PATH
        // (the shim bin reads its config from the environment).
        // SPEC-063: the platform separator (env::join_paths).
        let shim_dir_display = std::env::join_paths(std::iter::once(shim_dir.clone()).chain(
            std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()),
        ))
        .expect("join PATH")
        .to_string_lossy()
        .to_string();
        let mut env: Vec<(&str, &str)> = GIT_SAFE_ENV.to_vec();
        // SPEC-063: the shim bin's config (the log paths + the real
        // git) travels through the environment (inherited by every git
        // process the app spawns); the shim dumps the WHOLE environment
        // (the `env` replacement — the token IS meant to be witnessed
        // here: the fake token, a tempdir log).
        env.push(("NEXUS_SHIM_ARGV_LOG", argv_log.as_str()));
        env.push(("NEXUS_SHIM_ENV_LOG", env_log.as_str()));
        env.push(("NEXUS_SHIM_REAL_GIT", real_git.as_str()));
        // SPEC-063: the shim dumps the WHOLE environment (the `env`
        // replacement — the token IS meant to be witnessed here).
        env.push(("NEXUS_SHIM_ENV_MODE", "full"));
        // The shim is resolved by the PATH passed TO THE GIT PROCESS
        // (the shim logs then runs the real git). SPEC-063 (wave 17):
        // this push was LOST in the wave-16 staging (the ENV_MODE
        // insertion replaced it): the real git ran, the shim never
        // wrote its logs and the env witness read a missing file.
        env.push(("PATH", &shim_dir_display));
        // SPEC-009 injection: only through GIT_CONFIG_* (environment).
        let extra = [
            ("GIT_CONFIG_COUNT", "1"),
            ("GIT_CONFIG_KEY_0", "http.https://github.com/.extraheader"),
            (
                "GIT_CONFIG_VALUE_0",
                "Authorization: Basic base64(x-access-token:ghp_test1234567890abcdef)",
            ),
            ("NEXUS_TEST_TOKEN", "ghp_test1234567890abcdef"),
        ];
        env.extend(extra);
        let output = crate::git::run_with_env(
            mgr.root(),
            &["ls-remote", &remote, "main"],
            NETWORK_TIMEOUT,
            &env,
        )
        .unwrap();
        assert!(String::from_utf8_lossy(&output.stdout).contains('\t'));

        // argv captured by the shim: 0 occurrences of the token (I6:
        // never in argv — argv ends up in /proc/<pid>/cmdline, readable
        // by everyone).
        let argv = std::fs::read_to_string(&argv_log).unwrap();
        assert!(
            !argv.contains("ghp_test1234567890abcdef"),
            "argv: never a token"
        );
        assert!(argv.contains("ls-remote"), "the shim did see the git call");
        // The token IS passed through the environment (the allowed
        // channel — this is the exact mechanism SPEC-009 will reuse).
        // SPEC-063 (wave 17): the failure NAMES the log path — the
        // MSRV run lost it while the sibling shim test kept its argv
        // log (the mechanism was not statically decodable).
        let env_text = std::fs::read_to_string(&env_log)
            .unwrap_or_else(|error| panic!("the shim's env log {env_log} unreadable: {error}"));
        assert!(
            env_text.contains(token),
            "the token travels through GIT_CONFIG_* in env (SPEC-009 channel)"
        );
        // Nothing on disk in the cache nor in the fixtures (the shim and
        // its log live outside the cache deliberately).
        fn walk_contains(dir: &Path, needle: &str) -> bool {
            let mut found = false;
            if let Ok(entries) = std::fs::read_dir(dir) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if path.is_dir() {
                        found = found || walk_contains(&path, needle);
                    } else if let Ok(text) = std::fs::read_to_string(&path) {
                        found = found || text.contains(needle);
                    }
                }
            }
            found
        }
        assert!(
            !walk_contains(mgr.root(), "ghp_test1234567890abcdef"),
            "no token written to disk in the cache (I6)"
        );
    }

    /// SPEC-063 (wave 18): the resolver is the FIXTURE LIB's
    /// PATH walk — the Unix `which` on the Windows runners is the MSYS
    /// one and prints `/c/...` paths Command cannot spawn
    /// (ERROR_PATH_NOT_FOUND, os error 3, in the shim's re-spawn).
    fn which_git() -> String {
        nexus_git_shim::find_real_git()
            .to_string_lossy()
            .into_owned()
    }

    #[test]
    fn default_root_follows_the_os_table() {
        let root = MirrorManager::default_root();
        assert!(root.ends_with("nexus-katana") || root.to_string_lossy().ends_with("nexus-katana"));
    }
}
