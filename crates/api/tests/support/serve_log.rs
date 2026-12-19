//! The tail of a serve log for the readiness/startup-death panics
//! (SPEC-063): never an angle blind again on a Windows runtime failure.
//! Tolerant read — a missing/unreadable log SAYS so instead of
//! panicking (the panic itself already carries the real failure).
//!
//! Shared by every harness that spawns `nexus serve` (github_auth_e2e,
//! github_sources).

use std::path::Path;

/// The tail of the serve log (the last 40 lines, truncated cleanly at a
/// line boundary, the cut announced).
#[must_use]
pub fn dump_serve_log(log: &Path) -> String {
    const TAIL_LINES: usize = 40;
    match std::fs::read_to_string(log) {
        Ok(content) => {
            let lines: Vec<&str> = content.lines().collect();
            let start = lines.len().saturating_sub(TAIL_LINES);
            let mut dump = format!("last {} line(s) of {}:", lines.len() - start, log.display());
            for line in &lines[start..] {
                dump.push_str("\n  ");
                dump.push_str(line);
            }
            if start > 0 {
                dump.push_str(&format!("\n  (… {start} earlier line(s) truncated)"));
            }
            dump
        }
        Err(error) => format!("serve log {} unreadable: {error}", log.display()),
    }
}
