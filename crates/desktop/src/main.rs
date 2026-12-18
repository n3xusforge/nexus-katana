//! `nexus-desktop` binary (SPEC-010): the Tauri v2 app embedding the
//! nexus server in-process. All the logic lives in the lib
//! [`nexus_desktop`]; this main stays tiny — and installs NOTHING:
//! the only owner of the logging init is `nexus_desktop::run()`
//! (SPEC-013, via `nexus_api::logging::init`). A subscriber init
//! HERE installed a second global dispatcher and panicked the startup
//! (SPEC-026 — the `tests/startup_logs.rs` guard launches the binary to
//! keep it from coming back).
//!
//! `windows_subsystem = "windows"`: on Windows in release, do not
//! open a console — the Tauri apps' standard (official template).

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    nexus_desktop::run();
}
