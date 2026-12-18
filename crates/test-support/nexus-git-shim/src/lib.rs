//! SPEC-063: the path resolver of the git shim FIXTURE binary — the
//! harnesses (nexus-api, nexus-core, nexus-cli tests) resolve the
//! built binary at RUNTIME by walking the test exe's ancestors (the
//! same pattern as the nexus binary resolver).
//!
//! SPEC-063 (wave 17): NO `cargo test` invocation builds this bin —
//! cargo emits a member's bin only for THAT member's own integration
//! tests (CARGO_BIN_EXE is per-package), and this bin has none; the
//! MSRV job was green only because its `cargo build --locked
//! --all-targets` step emits it. The CI rust jobs (clippy + `cargo
//! test --all`) therefore build the shim bin EXPLICITLY first (the
//! "build the git shim fixture binary" step of ci.yml).

use std::path::PathBuf;

/// The path of the built `nexus-git-shim` binary (the platform exe
/// name; the profile carrying it is found along the test exe's
/// ancestors).
#[must_use]
pub fn shim_bin_path() -> PathBuf {
    let bin_name = format!("nexus-git-shim{}", std::env::consts::EXE_SUFFIX);
    let test_exe = std::env::current_exe().expect("current_exe");
    test_exe
        .ancestors()
        .map(|dir| dir.join(&bin_name))
        .find(|candidate| candidate.is_file())
        .expect(
            "nexus-git-shim binary not found along the test exe ancestors — build first: cargo build -p nexus-git-shim",
        )
}

/// The path of the REAL git, resolved by walking the CURRENT process's
/// PATH for the platform git name (`git` on unix, `git.exe` on Windows).
///
/// SPEC-063 (wave 18): the ONE resolver for every shim harness — the
/// Unix `which` utility is WRONG here: on the Windows runners it is the
/// MSYS `which` of Git-for-Windows, which prints an MSYS path
/// (`/c/Program Files/...`) that Rust's Command cannot spawn
/// (CreateProcess answers ERROR_PATH_NOT_FOUND, os error 3 — the
/// wave-18 failure of the env-witness test: the shim re-spawned
/// nothing). The PATH walk returns a real Win32 path on Windows and the
/// same absolute path as `which` on unix.
///
/// # Panics
///
/// Panics when no `git` executable is found on PATH — the harness
/// cannot run without it (same discipline as [`shim_bin_path`]).
#[must_use]
pub fn find_real_git() -> PathBuf {
    let exe = format!("git{}", std::env::consts::EXE_SUFFIX);
    let path = std::env::var_os("PATH").unwrap_or_default();
    let found = std::env::split_paths(&path)
        .map(|dir| dir.join(&exe))
        .find(|candidate| candidate.is_file());
    found.unwrap_or_else(|| panic!("git not found on PATH — the shim harness needs the real git"))
}
