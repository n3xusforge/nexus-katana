//! Domain core of **nexus-katana**.
//!
//! This crate owns everything that is pure computation — no HTTP, no SQL:
//!
//! - [`glob`] — the single glob engine (blacklist, `tests_globs`,
//!   `roadmap_globs`) with the exact SPEC-003 semantics;
//! - [`git`] — the `git` CLI oracle layer (`ls-files`, `log --numstat`),
//!   timeout, captured stderr;
//! - [`numstat`] — tolerant-but-strict parsing of the `%x1f` log format
//!   and every numstat path shape (renames, quoted, binary);
//! - [`loc`] — exact `wc -l` equivalent (counting `0x0A` bytes);
//! - [`metrics`] — project-timezone day bounds and author-date day
//!   computation;
//! - [`roadmap`] — legacy-exact roadmap parsing;
//! - [`links`] — the GitHub pages the desktop bridge may open, the sole
//!   opening authority (SPEC-064);
//! - [`types`] — the serde + ts-rs DTOs (camelCase legacy names);
//! - [`config`] — project glob/timezone configuration and scan window;
//! - [`scan`] — the public entry point [`scan_project`].
//!
//! Persistence lives in `nexus-store`, transport in `nexus-api`; both land
//! with their own specs (SPEC-001). The metric semantics implemented here
//! are SPEC-003-metrics-semantics; every number is derived from the `git`
//! CLI output only — no git library. The GitHub source pipeline (SPEC-008)
//! performs exactly two kinds of network I/O, both confined to
//! [`sources::github`]: anonymous `git clone --mirror` / `git fetch` and
//! the anonymous `GET /repos/{owner}/{repo}` API call.
//!
//! The `migration` (SPEC-004) module lives in `nexus-store`.

pub mod auth;
pub mod config;
pub mod dirs;
pub mod error;
pub mod git;
pub mod glob;
pub mod links;
pub mod loc;
pub mod metrics;
pub mod numstat;
pub mod roadmap;
pub mod scan;
pub mod sources;
pub mod types;

pub use auth::{
    AccessToken, AuthError, BundleRead, DeviceFlowClient, DeviceFlowSession, DeviceFlowStart,
    GithubAuth, KeyringTokenStore, MemoryTokenStore, NEXUS_CLIENT_ID, RefreshOutcome, SessionPoll,
    TokenBundle, TokenGrant, TokenPoll, TokenStore,
};
pub use config::{DEFAULT_TESTS_GLOBS, ProjectConfig, ScanWindow};
pub use error::ScanError;
pub use glob::{Glob, GlobSet};
pub use metrics::DEFAULT_TIMEZONE;
pub use scan::{ScanCaps, ScanStep, scan_objects, scan_project};
pub use sources::{
    GithubApi, GithubError, GithubSource, InstallReposPage, InstallationsRepoPage, MirrorManager,
    UserRepo,
};
pub use types::{Commit, DailyActivity, Roadmap, RoadmapSection, ScanResult, Snapshot};

/// Crate name, as reported by parity harness logs.
pub const NAME: &str = "nexus-core";

/// Revision of the metric semantics implemented by this crate.
///
/// Bumped whenever SPEC-003 changes a number the dashboard displays, so a
/// database built by an older binary can be detected at a glance. Revision
/// 1 is the initial SPEC-003 semantics (the stub revision was 0).
#[must_use]
pub fn semantics_revision() -> u32 {
    1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn name_is_stable() {
        assert_eq!(NAME, "nexus-core");
    }

    #[test]
    fn semantics_revision_starts_at_one() {
        assert_eq!(semantics_revision(), 1);
    }
}
