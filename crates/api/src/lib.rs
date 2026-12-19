//! HTTP transport of **nexus-katana** — `nexus-api` (SPEC-005).
//!
//! Surface 1:1 with the old app (verbatim shapes of the
//! `tests/parity/golden/*.json` goldens, SPEC-002), extended by the minimum
//! needed to manage projects without `.env`:
//!
//! | Method | Path | Notes |
//! |---|---|---|
//! | GET | `/api/summary?days=` | aggregates across all projects |
//! | GET | `/api/dashboard/activity?days=` | commits/day across all projects |
//! | GET | `/api/commits?days=&limit=&page=` | all projects, paginated |
//! | GET | `/api/export/csv` | `text/csv`, activity per window (one line per project), stable bytes (WITHOUT parameter) |
//! | GET | `/api/snapshot?project=&date=` | one day of one project |
//! | GET | `/api/snapshot/:id` | latest snapshot of a project |
//! | GET | `/api/projects` | list + statuses (`hashFull` here and in snapshots) |
//! | POST | `/api/projects` | shape validation then **immediate 201** — the scan lives in a detached job, progress arrives over SSE (SPEC-023) |
//! | GET/PATCH/DELETE | `/api/projects/:id` | globs/name/color editing, cascade delete — DELETE answers 409 during a scan (SPEC-023) |
//! | POST | `/api/projects/:id/scan` | **202** `ScanAccepted`: detached job, issued over SSE, 409 if already running (SPEC-023) |
//! | POST | `/api/scan` | **202** `{triggered}`: one job per project, issued over SSE (SPEC-023) |
//! | GET | `/api/projects/:id/loc?days=` | LOC/code/tests per day |
//! | GET | `/api/projects/:id/commits?days=` | project commits, paginated |
//! | GET | `/api/projects/:id/doc?path=` | markdown source (README, roadmap…) |
//! | GET | `/api/projects/:id/asset?path=` | raw file |
//! | GET | `/api/settings` | KV (defaults + database) |
//! | PUT | `/api/settings` | per-key validated write (mirror quotas, GitHub bases — SPEC-005/008) |
//! | POST | `/api/auth/github/start` | SPEC-009: device flow, start step |
//! | POST | `/api/auth/github/poll` | SPEC-009: device flow, poll step (interval waited server-side) |
//! | GET/DELETE | `/api/auth/github` | SPEC-009: token presence (boolean) / logout |
//! | GET | `/api/events` | SSE: `scan.started`/`progress`/`done`/`failed` (SPEC-013), incremental `id:` + `Last-Event-ID` resume, `: ping` heartbeat every 15 s; the stream ENDS at the shared shutdown signal (SPEC-019) |
//! | GET | `/` and non-API routes | static UI — disk (`NEXUS_UI_DIST` then `<cwd>/ui/dist`) first, compile-time embedded table otherwise (SPEC-016) — otherwise a clear message |
//!
//! Legacy envelope `{"ok":true,"data":…}` / `{"ok":false,"error":{"code",
//! "message"}}`, fields with the exact names of the goldens (documented mix
//! of camelCase and snake_case), project ids as **strings**.
//!
//! Local security (non-negotiable): bind `127.0.0.1` by default (the
//! `--bind` validation refuses everything else), anti
//! DNS-rebinding `Host` guard, mutations without `Content-Type: application/json` refused.
//! Outbound network: the GitHub pipeline of SPEC-008/009 (`clone`/`fetch` and
//! `GET /repos/{owner}/{repo}`, device flow `login/device/code` +
//! `login/oauth/access_token`) — nothing else uses it and neither do the
//! tests: GitHub is simulated there by a bare `file://` repository and a
//! local HTTP stub. The GitHub token NEVER leaves the keyring (SPEC-009): it only
//! travels in the git process environment (`GIT_CONFIG_*`).
//!
//! New dependencies compared to the earlier specs (pinned in
//! `[workspace.dependencies]`, SPEC-001 policy "no addition without
//! a spec" — justified here, SPEC-005 requires them):
//!
//! - `axum` 0.8 (workspace pre-pin): router/middlewares/SSE;
//! - `tokio-stream`: broadcast → `Stream` adapter of `/api/events`;
//! - `futures-core`: `Stream` trait of the SSE stream signature;
//! - `tracing-subscriber` (consumed by `nexus-cli`): structured
//!   `tracing` logs, SPEC-005 "structured log";
//! - `ts-rs` (pre-pin): TypeScript bindings toward `ui/src/lib/generated/`.
//!
//! UI embedding (SPEC-016): the build script (`build.rs`, codegen
//! `include_bytes!` shared with the tests via `crates/api/build_assets.rs`)
//! produces the [`ui_embed`] table — no new dependency, never
//! a compile failure without `ui/dist` (empty table + `cargo:warning` +
//! `none` flag); the disk-first resolution is [`server::UiSource`].

pub mod auth;
pub mod doctor;
pub mod dto;
pub mod error;
pub mod events;
pub mod guards;
pub mod handlers;
pub mod jobs;
/// The cohabitation lock `<data_dir>/nexus.lock` (SPEC-010):
/// single implementation shared by `nexus serve` (write after bind,
/// removal on clean shutdown) and the desktop app (read to decide
/// whether to start) — cli → api and desktop → api arrows of SPEC-001.
pub mod lock;
/// `tracing` logging (SPEC-013): CLI/desktop shared init,
/// anti-secret filter at write time, desktop file rotation.
pub mod logging;
pub mod query;
pub mod scan;
pub mod server;
pub mod settings;
/// The shared shutdown signal (SPEC-019): a single `watch` between the
/// trigger (ctrl-c/SIGTERM, injection) and the `/api/events` SSE streams
/// that end at shutdown — the graceful drain of axum can finish, the
/// process hands back control (port freed, lock removed).
pub mod shutdown;
/// The UI embedded at compile time (SPEC-016): `include_bytes!` table
/// generated by `build.rs`, `NEXUS_UI_EMBEDDED` flag, pure read.
pub mod ui_embed;

/// Re-export of the store crate (SPEC-029): the desktop, which has no right
/// to a direct arrow toward nexus-store (SPEC-001: desktop → api, core),
/// checks the "absence of a `running` run" during its bounded drain through
/// THIS re-export — `nexus_api::nexus_store::Store`.
pub use nexus_store;

/// Name of the crate, as reported in the logs.
pub const NAME: &str = "nexus-api";

/// The enumeration/codegen logic of `build.rs`, compiled INTO the
/// lib test suite so it can be tested there (the build script itself is not
/// run by `cargo test`) — std only, no cross-dependency
/// risk. Single source: `crates/api/build_assets.rs` (`#[path]`).
#[cfg(test)]
#[path = "../build_assets.rs"]
mod build_assets;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::guards::host_allowed;

    #[test]
    fn host_allowlist_accepts_loopback_only() {
        for host in [
            "127.0.0.1",
            "127.0.0.1:8311",
            "localhost",
            "localhost:8311",
            "[::1]",
            "[::1]:8311",
            "::1",
        ] {
            assert!(host_allowed(host), "{host} should be allowed");
        }
        for host in [
            "",
            "example.com",
            "example.com:80",
            "evil.example",
            "1.2.3.4",
            "1.2.3.4:8311",
            "[fe80::1]:8311",
            "127.0.0.1.evil.com",
        ] {
            assert!(!host_allowed(host), "{host} should be refused");
        }
    }

    #[test]
    fn name_is_stable() {
        assert_eq!(NAME, "nexus-api");
    }

    // -------------------------------------------------------------------
    // SPEC-011 — configurable Host allowlist (NEXUS_EXTRA_HOSTS): the
    // original loopback behavior (SPEC-005) is unchanged, configured
    // hosts are added WITHOUT replacing the default refusal.
    // -------------------------------------------------------------------
    #[test]
    fn host_allowlist_extends_with_configured_extra_hosts() {
        use crate::guards::host_allowed_with;
        let extra = vec![
            "nexus.local".to_string(),
            "10.11.12.13".to_string(),
            "MYHOST.invalid".to_string(), // case-insensitive comparison
        ];
        // Loopback always accepted, opt-in or not.
        for host in ["localhost:8311", "127.0.0.1", "[::1]:8311"] {
            assert!(host_allowed_with(host, &extra), "{host} should be allowed");
            assert!(host_allowed_with(host, &[]), "{host} should be allowed");
        }
        // Configured hosts: accepted (with or without a port in the header).
        for host in [
            "nexus.local",
            "nexus.local:8311",
            "10.11.12.13:8311",
            "myhost.invalid",
        ] {
            assert!(host_allowed_with(host, &extra), "{host} should be allowed");
        }
        // Everything else stays refused — the opt-in does NOT open the door.
        for host in ["", "example.com", "1.2.3.4", "evil.nexus.local.invalid"] {
            assert!(!host_allowed_with(host, &extra), "{host} should be refused");
        }
        // Empty list = strict SPEC-005 behavior.
        for host in ["nexus.local", "10.11.12.13", "1.2.3.4"] {
            assert!(!host_allowed_with(host, &[]), "{host} should be refused");
        }
    }

    // -------------------------------------------------------------------
    // SPEC-011 — container opt-in of the bind (NEXUS_CONTAINER=1): without
    // the opt-in, `0.0.0.0` stays refused (SPEC-005, CLI test
    // serve_refuses_non_loopback_bind); with it, that is the ONLY accepted
    // non-loopback bind (port publishing `-p 8311:8311`).
    // -------------------------------------------------------------------
    #[test]
    fn parse_bind_accepts_unspecified_only_in_container_mode() {
        use crate::server::parse_bind_in;
        // Without the opt-in: SPEC-005 status quo.
        assert!(parse_bind_in("0.0.0.0", false).is_err());
        assert!(parse_bind_in("192.168.1.10", false).is_err());
        // With the opt-in: only the IPv4 unspecified address.
        assert_eq!(
            parse_bind_in("0.0.0.0", true).ok(),
            Some(std::net::IpAddr::from([0, 0, 0, 0]))
        );
        assert!(parse_bind_in("192.168.1.10", true).is_err());
        assert!(parse_bind_in("::", true).is_err());
        // Loopback does not change, opt-in or not.
        for raw in ["127.0.0.1", "localhost", "::1"] {
            assert!(parse_bind_in(raw, false).is_ok(), "{raw} should be allowed");
            assert!(parse_bind_in(raw, true).is_ok(), "{raw} should be allowed");
        }
    }
}
