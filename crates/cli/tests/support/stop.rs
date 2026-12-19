//! The stop-signal delivery of the CLI tests, PER PLATFORM (SPEC-063):
//! the shell `kill` is unix-only — under Windows the MSYS PIDs ≠ the
//! Windows PIDs (the CI printed "kill: 5496: No such process" and the
//! serve never received the stop).
//!
//! Windows delivery: **WAS BLOCKED, now solved (SPEC-063)**. The
//! console FFI (GenerateConsoleCtrlEvent) is `unsafe` and the
//! workspace FORBIDS `unsafe_code` (E0453 confirmed: an attribute
//! cannot relax a forbid; windows-sys/windows are unsafe wrappers —
//! no safe route in the product crates). THE ROUTES CONSIDERED:
//! (i) a detached fixture crate OUTSIDE the workspace lints (e.g.
//!     `tests/stop-sender` excluded from the root `[workspace]`) — the
//!     unsafe lives there, wired as a gated dev-dep;
//! (ii) a `crates/cli` [lints] override (broad: the whole crate loses
//!     the guard — not recommended).
//! The RECEPTION side is proven ready and already committed: the serve
//! child spawns with CREATE_NEW_PROCESS_GROUP (below) and CTRL_C_EVENT
//! reaches the app's tokio ctrl-c handler (SPEC-019: intercept, drain,
//! exit 0) — CTRL_BREAK would terminate the process instead (no tokio
//! listener).
//!
//! Unix: `kill -<signal>` unchanged.

/// Spawns the command with the WINDOWS process-group flag: the child
/// gets its own console ctrl group, so the targeted CTRL_C_EVENT (the
/// lead's decided delivery, pending the unsafe-carrier route) reaches
/// IT alone. Unix: unchanged.
pub fn spawn_with_platform_flags(command: &mut std::process::Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        // CREATE_NEW_PROCESS_GROUP.
        command.creation_flags(0x0000_0200);
    }
    #[cfg(unix)]
    let _ = command;
}

/// Stops the nexus child. `signal_name` is the unix signal vocabulary
/// ("INT"/"TERM").
pub fn stop_nexus(child_pid: u32, signal_name: &str) {
    #[cfg(unix)]
    {
        std::process::Command::new("kill")
            .arg(format!("-{signal_name}"))
            .arg(child_pid.to_string())
            .status()
            .expect("spawn kill");
    }
    #[cfg(windows)]
    {
        let _ = signal_name;
        // SPEC-063 (wave 15): CTRL_BREAK to the child's own group — the
        // RELIABLE delivery (the CTRL_C was inert). The app registered
        // the BREAK listener (SPEC-019 amended): the same clean drain.
        // The delivery result is LOGGED (Ok/Err).
        match nexus_win_ctrl::send_ctrl_break_to_group(child_pid) {
            Ok(()) => eprintln!("windows: CTRL_BREAK_EVENT delivered to {child_pid}"),
            Err(error) => {
                eprintln!("windows: the CTRL_BREAK delivery to {child_pid} FAILED: {error}")
            }
        }
    }
}
