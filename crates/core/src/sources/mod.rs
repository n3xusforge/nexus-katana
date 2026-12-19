//! Project sources — the scope of "where the scanned files come from".
//!
//! - [`github`] — GitHub repositories tracked through **ephemeral copies** (and
//!   opt-in mirrors, SPEC-008 amended by SPEC-014); the SPEC-003
//!   metrics pipeline runs on object reading IDENTICALLY to
//!   a local source, which guarantees the mirror ⇆ local clone parity
//!   at the same sha.
//!
//! Tokens and keys: [`crate::auth`] (SPEC-009) — the GitHub token lives
//! in the OS keyring and enters this pipeline only THROUGH THE ENVIRONMENT
//! (`GIT_CONFIG_*`, see [`github::MirrorManager`]): never in argv,
//! never in the remote URL, never in a persisted config.

pub mod github;

pub use github::{
    GithubApi, GithubError, GithubSource, InstallReposPage, InstallationsRepoPage, MirrorManager,
    NETWORK_TIMEOUT, UserRepo,
};
