//! SPEC-063 (lead decision, route 1) — the windows console-ctrl
//! delivery for the TEST harnesses.
//!
//! ## Why the `unsafe` exists HERE (and nowhere else in the workspace)
//!
//! `GenerateConsoleCtrlEvent` exposes NO safe std wrapper — the only
//! way to ask a DETACHED child for a clean console ctrl delivery is
//! the raw FFI. The workspace forbids `unsafe_code` in every product
//! crate; THIS crate opts out (`[lints] workspace = false`) and hosts
//! the single justified exception.
//!
//! ## The FFI surface
//!
//! TWO… actually ONE call: `GenerateConsoleCtrlEvent` — and nothing
//! else (no handles, no allocations, no other API).
//!
//! ## The invariant
//!
//! The targeted pid is a child spawned by the harness with
//! CREATE_NEW_PROCESS_GROUP (its own console ctrl group): the
//! CTRL_C_EVENT reaches the child's tokio ctrl-c handler (SPEC-019:
//! intercept, drain, exit 0) and NEVER the caller's process. NB:
//! CTRL_BREAK would NOT reach that listener (no tokio listener for
//! it; the default disposition terminates the process) — CTRL_C_EVENT
//! is the only event mapping to the app's clean shutdown path
//! (verified by reading, wave 14).
//!
//! ## The safe API
//!
//! The harnesses call `send_ctrl_c_to_group` — they never touch the
//! FFI; the product crates stay `forbid(unsafe_code)`.

#![allow(unsafe_code)]
// The LOCAL justification is the module head above: this crate exists
// to host the FFI (its [lints] detach it from the workspace's
// unsafe_code=forbid — the allow documents the intent per scope).

/// Asks the child (spawned by the harness with CREATE_NEW_PROCESS_GROUP)
/// for a clean shutdown: CTRL_C_EVENT to the child's own process group —
/// the app's tokio ctrl-c handler (SPEC-019: intercept, drain, exit 0)
/// catches it and drains.
///
/// On non-windows targets the crate is never USED (a cfg(windows)
/// dev-dependency of the harness crates) — the unix harnesses keep
/// their shell `kill`; this function returns Ok unused there.
pub fn send_ctrl_c_to_group(pid: u32) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        use windows::Win32::System::Console::{CTRL_C_EVENT, GenerateConsoleCtrlEvent};
        // The INVARIANT holds (see the module head): a
        // harness-spawned child in its own console ctrl group.
        let result = unsafe { GenerateConsoleCtrlEvent(CTRL_C_EVENT, pid) };
        result.map_err(|error| {
            std::io::Error::other(format!(
                "GenerateConsoleCtrlEvent(CTRL_C_EVENT, {pid}) failed: {error}"
            ))
        })
    }
    #[cfg(not(windows))]
    {
        let _ = pid;
        Ok(())
    }
}

/// CTRL_BREAK_EVENT to the child's own process group: the RELIABLE
/// delivery to a CREATE_NEW_PROCESS_GROUP child (the CTRL_C delivery
/// was INERT — the new group has the ctrl-c disabled by default, the
/// handler never saw the event). The app registers a BREAK listener
/// (SPEC-019 amended) and drains cleanly.
#[cfg(windows)]
pub fn send_ctrl_break_to_group(pid: u32) -> std::io::Result<()> {
    use windows::Win32::System::Console::{CTRL_BREAK_EVENT, GenerateConsoleCtrlEvent};
    // The INVARIANT holds (see the module head): a harness-spawned
    // child in its own console ctrl group.
    let result = unsafe { GenerateConsoleCtrlEvent(CTRL_BREAK_EVENT, pid) };
    result.map_err(|error| {
        std::io::Error::other(format!(
            "GenerateConsoleCtrlEvent(CTRL_BREAK_EVENT, {pid}) failed: {error}"
        ))
    })
}
