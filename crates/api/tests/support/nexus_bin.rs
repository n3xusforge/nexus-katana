//! The `nexus` binary of this build (the same as parity): CARGO_TARGET_DIR
//! deduced from the crate's OUT_DIR, otherwise `target/<profile>/<exe>`.
//!
//! SPEC-063: ONE resolver for every test file — the probe carries the
//! PLATFORM exe name (`nexus.exe` on Windows: the bare `nexus` probe
//! missed the built binary there, and the per-file copies drifted).

use std::path::PathBuf;

/// The `nexus` binary of this build.
#[must_use]
pub fn nexus_bin() -> PathBuf {
    if let Some(bin) = std::env::var_os("NEXUS_BIN") {
        return PathBuf::from(bin);
    }
    // The binary lives at the cargo profile level: <target>/<profile>/nexus.
    // The layout of the intermediate directories (deps/, build/<crate>/out/)
    // varies with the target dir configuration — we walk up the ancestors
    // of the test exe until we find the profile carrying the binary. The
    // probe carries the PLATFORM exe name.
    let bin_name = format!("nexus{}", std::env::consts::EXE_SUFFIX);
    let test_exe = std::env::current_exe().expect("current_exe");
    test_exe
        .ancestors()
        .map(|dir| dir.join(&bin_name))
        .find(|candidate| candidate.is_file())
        .expect("nexus binary not found along the test exe ancestors — build first: cargo build -p nexus-cli")
}
