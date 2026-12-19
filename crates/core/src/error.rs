//! Scan errors.

use crate::git::GitError;

/// Failure of a project scan (SPEC-003: never a wrong number — either the
/// scan returns a complete result with warnings, or it fails here).
#[derive(Debug, thiserror::Error)]
pub enum ScanError {
    /// `git rev-parse HEAD` failing: empty repository (0 commits) or unreadable
    /// HEAD → project status "error: no commits" (ruled by the spec).
    #[error("no readable HEAD (empty repository or broken checkout)")]
    NoHead,
    /// Failure of the git CLI call layer (spawn, timeout, non-zero code).
    #[error(transparent)]
    Git(#[from] GitError),
    /// Undecodable `%aI`: the commit cannot be attributed to a day without
    /// producing a wrong number → strict failure (should never happen:
    /// git produces RFC 3339).
    #[error("unreadable author date for commit {hash}: {raw:?}")]
    BadAuthorDate {
        /// Hash of the faulty commit.
        hash: String,
        /// Raw string emitted by `%aI`.
        raw: String,
    },
    /// Reversed window (`last_day` before `first_day`).
    #[error("invalid scan window: last day precedes first day")]
    InvalidWindow,
    /// Unresolved calendar edge (last representable day, etc.).
    #[error("date computation failed: {0}")]
    Date(String),
    /// SPEC-014: more than `github_max_files` tracked files in the tree
    /// — the scan is interrupted (defense in depth, no OOM).
    #[error("too many tracked files: {count} > github_max_files ({max})")]
    TooManyFiles {
        /// The number of tree entries.
        count: usize,
        /// The configured ceiling.
        max: usize,
    },
    /// SPEC-023: scan ceiling timeout DURING a named step
    /// (`ScanStep::label`) — the user message carries the actual step
    /// and the actually applied delay (the API mapping builds the
    /// message from `GithubError::Timeout`).
    #[error("{step} timed out (process killed by the scan limit)")]
    GitTimeout {
        /// The user-facing label of the step that was running.
        step: &'static str,
    },
}
