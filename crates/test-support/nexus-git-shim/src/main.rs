//! SPEC-063 — the cross-platform git shim of the github_auth_e2e
//! harness (replaces the unix-only shell script, which Windows skipped
//! entirely: an extension-less shebang script is not resolvable by
//! CreateProcess, the capture stayed empty and the anti-leak assertions
//! concluded from nothing).
//!
//! Behavior — byte-compatible with the old shell shim:
//! - argv appended NUL-separated to NEXUS_SHIM_ARGV_LOG;
//! - the audited env keys appended as `KEY=value` lines to
//!   NEXUS_SHIM_ENV_LOG — `GIT_CONFIG_COUNT` and `GIT_CONFIG_KEY_0`
//!   document the SPEC-022 injection; the VALUE of GIT_CONFIG_VALUE_0
//!   (the token) is NEVER copied to disk;
//! - then the REAL git (NEXUS_SHIM_REAL_GIT) runs with the same
//!   arguments and inherited stdio; its exit code is propagated.
//!
//! The harness passes the paths + the real git through the
//! environment: every `git` process nexus spawns inherits them.

use std::io::Write;

fn append_line(path: &std::path::Path, line: &str) {
    // LOUD on purpose: the logs are the tests' EVIDENCE (the argv and
    // the env captures) — a silent skip would hide a broken capture
    // (the wave-16 windows failure: the env.log absent, the assert
    // concluded from nothing).
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .expect("append to the shim log");
    writeln!(file, "{line}").expect("write the shim log");
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();

    // argv: NUL-separated (same byte format as the shell shim).
    if let Some(argv_log) = std::env::var_os("NEXUS_SHIM_ARGV_LOG") {
        let argv_log = std::path::PathBuf::from(argv_log);
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&argv_log)
        {
            for arg in &args {
                let _ = file.write_all(arg.as_bytes());
                let _ = file.write_all(b"\0");
            }
        }
    }

    // The audited env keys — every audited key is emitted (an unset one
    // carries an empty value), same as the shell `printf 'KEY=%s\n'`.
    // SPEC-063 wave 8: each block OPENS with the invocation (the full
    // argv — the token NEVER travels through argv, proven by the
    // harness) so a failing capture NAMES the git call; and
    // GIT_CONFIG_VALUE_0 logs its PRESENCE only — never its value.
    let argv_display = args.join(" ");
    let full_env = std::env::var("NEXUS_SHIM_ENV_MODE").as_deref() == Ok("full");
    let env_log_path = std::env::var_os("NEXUS_SHIM_ENV_LOG").map(std::path::PathBuf::from);
    // SPEC-063 (wave 17): the shim LOGS its own config (the mode, the
    // log paths) — the CI failures name the capture's state instead of
    // an unattributed absence.
    eprintln!("nexus-git-shim: env mode={full_env} env_log={env_log_path:?}");
    if let Some(env_log) = env_log_path {
        append_line(&env_log, &format!("=== git invoked: {argv_display} ==="));
        // SPEC-063 (wave 16): NEXUS_SHIM_ENV_MODE=full dumps the WHOLE
        // environment instead (the sources harness's `env` witness —
        // the fake token is MEANT to be seen there; the default keeps
        // the anti-leak discipline: the audited keys only, NEVER the
        // credential values).
        if full_env {
            for (key, value) in std::env::vars() {
                append_line(&env_log, &format!("{key}={value}"));
            }
        } else {
            for key in [
                "GIT_TERMINAL_PROMPT",
                "GIT_LFS_SKIP_SMUDGE",
                "GIT_CONFIG_GLOBAL",
                "GIT_CONFIG_NOSYSTEM",
                "LC_ALL",
                "GIT_CONFIG_COUNT",
                "GIT_CONFIG_KEY_0",
            ] {
                let value = std::env::var(key).unwrap_or_default();
                append_line(&env_log, &format!("{key}={value}"));
            }
            let value0_present = std::env::var_os("GIT_CONFIG_VALUE_0").is_some();
            append_line(
                &env_log,
                &format!("GIT_CONFIG_VALUE_0 present={value0_present}"),
            );
        }
    }

    // SPEC-063 (wave 13): the SOURCES harness's clone behaviors, ported
    // from the unix-only shell shim: the shim sleeps
    // NEXUS_SHIM_SLEEP_CLONE_SECS before running a `clone` (the SIGKILL
    // and timeout firing windows). 0/absent = no sleep (the auth_e2e
    // usage). SPEC-063 (wave 19): the PLANNED-CLONE MARKER (the -C
    // directory + the last argument pre-created — the clone-started
    // witness of the SIGKILL window) is GATED by NEXUS_SHIM_MARK_CLONE:
    // it PRE-CREATED the clone destination, and the real git then
    // refused the clone ("destination path already exists") — a
    // sleep-then-COMPLETE clone (the disconnect test's deterministic
    // running window) was impossible by construction. Sleep and marker
    // are independent now: the sleep is transparent, the marker is
    // armed only where a kill is MEANT to interrupt the clone.
    let sleep_clone_secs: u64 = std::env::var("NEXUS_SHIM_SLEEP_CLONE_SECS")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(0);
    let mark_clone = std::env::var("NEXUS_SHIM_MARK_CLONE").as_deref() == Ok("1");
    if (sleep_clone_secs > 0 || mark_clone) && args.iter().any(|arg| arg == "clone") {
        if mark_clone {
            let mut dir_c: Option<String> = None;
            let mut last: Option<String> = None;
            let mut previous: Option<String> = None;
            for arg in &args {
                if previous.as_deref() == Some("-C") {
                    dir_c = Some(arg.clone());
                }
                previous = Some(arg.clone());
                last = Some(arg.clone());
            }
            if let (Some(dir_c), Some(last)) = (&dir_c, &last) {
                let planned = std::path::Path::new(dir_c).join(last).join("nexus-planned");
                if let Some(parent) = planned.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                let _ = std::fs::write(&planned, b"planned\n");
            }
        }
        if sleep_clone_secs > 0 {
            std::thread::sleep(std::time::Duration::from_secs(sleep_clone_secs));
        }
    }

    // The real git: same arguments, inherited stdio, exit code propagated.
    let Some(real_git) = std::env::var_os("NEXUS_SHIM_REAL_GIT") else {
        eprintln!("nexus-git-shim: NEXUS_SHIM_REAL_GIT missing — cannot run git");
        std::process::exit(1);
    };
    let status = std::process::Command::new(real_git)
        .args(&args)
        .status()
        .expect("spawn the real git");
    std::process::exit(status.code().unwrap_or(1));
}
