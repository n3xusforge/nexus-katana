//! The installed `git` shim FIXTURE of the github integration harnesses
//! (SPEC-063): ONE implementation for every test file — the fixture
//! binary `nexus-git-shim` (the `[[bin]]` of this package,
//! cross-checked by `just cross-windows`) copied under the platform git
//! name, the paths + the real git passed through the environment
//! (inherited by every `git` process nexus spawns), and the optional
//! clone-sleep behavior (the SIGKILL/timeout firing windows) gated by
//! NEXUS_SHIM_SLEEP_CLONE_SECS.

// The REAL git: the first PATH entry carrying the platform git
// executable (resolved BEFORE the shim dir is prepended to PATH — the
// shim redirects to it, never into itself). SPEC-063 (wave 18): the
// resolver lives in the fixture crate's lib (ONE implementation for
// every harness — the Unix `which` prints MSYS paths on the Windows
// runners, unspawnable by Command: ERROR_PATH_NOT_FOUND).
use nexus_git_shim::find_real_git;
use std::path::PathBuf;

/// The installed shim: the dir (prepended to PATH), the log paths, the
/// real git behind it, and the clone-sleep window (0 = never sleeps).
pub struct GitShim {
    /// The shim directory (prepended to PATH by the harness): carries
    /// the fixture binary under the platform git name.
    pub dir: PathBuf,
    /// argv, NUL-separated (appended per invocation).
    pub argv_log: PathBuf,
    /// The audited env keys, `KEY=value` lines (appended per
    /// invocation).
    pub env_log: PathBuf,
    /// The REAL git, resolved BEFORE the shim dir is prepended to PATH
    /// (the shim redirects to it — never into itself).
    pub real_git: PathBuf,
    /// The seconds the shim sleeps before running a `clone` (the
    /// SIGKILL/timeout firing windows; 0 = never).
    pub sleep_clone_secs: u64,
    /// The planned-clone marker (`nexus-planned` in the destination,
    /// pre-created): the clone-started witness of the SIGKILL window —
    /// armed ONLY where a kill is MEANT to interrupt the clone (it
    /// pre-creates the destination: the real git then refuses the
    /// clone — a sleep-then-COMPLETE clone cannot carry it).
    pub mark_clone: bool,
}

impl GitShim {
    /// Installs the shim into `dir` (the CALLER owns it: a fresh
    /// tempdir or a scratch dir of the test). `sleep_clone_secs` > 0
    /// arms the clone-sleep behavior (the shim sleeps before running a
    /// clone — the deterministic running window of the disconnect test,
    /// the timeout/kill firing windows of the sources harness).
    pub fn install(dir: &std::path::Path, sleep_clone_secs: u64) -> GitShim {
        std::fs::create_dir_all(dir).expect("shim dir");
        let real_git = find_real_git();
        // The FIXTURE BINARY (cross-checked by `just cross-windows`) is
        // copied into the shim dir under the git name the OS resolves:
        // `git` on unix, `git.exe` on Windows.
        let shim_exe = dir.join(format!("git{}", std::env::consts::EXE_SUFFIX));
        std::fs::copy(nexus_git_shim::shim_bin_path(), &shim_exe)
            .expect("copy the git shim fixture binary");
        GitShim {
            dir: dir.to_path_buf(),
            argv_log: dir.join("argv.log"),
            env_log: dir.join("env.log"),
            real_git,
            sleep_clone_secs,
            mark_clone: false,
        }
    }

    /// The env block every `git` process nexus spawns inherits: the log
    /// paths, the real git, the clone-sleep window, and the PATH
    /// carrying the shim dir FIRST (when `prepend` — platform
    /// separator).
    pub fn apply_to(&self, command: &mut std::process::Command, prepend_path: bool) {
        command.env("NEXUS_SHIM_REAL_GIT", &self.real_git);
        command.env("NEXUS_SHIM_ARGV_LOG", &self.argv_log);
        command.env("NEXUS_SHIM_ENV_LOG", &self.env_log);
        command.env(
            "NEXUS_SHIM_SLEEP_CLONE_SECS",
            self.sleep_clone_secs.to_string(),
        );
        if self.mark_clone {
            command.env("NEXUS_SHIM_MARK_CLONE", "1");
        }
        if prepend_path {
            let mut new_path: Vec<_> =
                std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()).collect();
            new_path.insert(0, self.dir.clone());
            command.env("PATH", std::env::join_paths(&new_path).expect("join PATH"));
        }
    }

    /// argv, NUL-flattened into words (the subcommand matchers).
    /// (The auth_e2e binary matches via `env_text`/`argv_text` only —
    /// the sources binary uses this: unused there is NOT dead here,
    /// each test binary compiles the shared module separately.)
    #[allow(dead_code)]
    pub fn argv_words(&self) -> Vec<String> {
        std::fs::read_to_string(&self.argv_log)
            .unwrap_or_default()
            .split('\0')
            .filter(|part| !part.is_empty())
            .map(str::to_string)
            .collect()
    }

    /// The whole argv text (substring search forbidden — the token
    /// never travels through argv; the matchers use the words).
    /// (Unused by the sources binary — kept for the auth_e2e binary;
    /// each test binary compiles the shared module separately.)
    #[allow(dead_code)]
    pub fn argv_text(&self) -> String {
        std::fs::read_to_string(&self.argv_log).unwrap_or_default()
    }

    /// The audited env text (the `KEY=value` lines).
    /// (Unused by the sources and http_contract binaries — kept for the
    /// auth_e2e binary; each test binary compiles the shared module
    /// separately.)
    #[allow(dead_code)]
    pub fn env_text(&self) -> String {
        std::fs::read_to_string(&self.env_log).unwrap_or_default()
    }
}
