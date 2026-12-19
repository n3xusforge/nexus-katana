//! Local HTTP guard rails (SPEC-005, non-negotiable):
//!
//! - anti **DNS-rebinding**: the `Host` header must target loopback
//!   (`localhost`, `127.0.0.1`, `[::1]`, optional port) — otherwise 403;
//!   SPEC-011: the allowlist is EXTENDED by configuration (`NEXUS_EXTRA_HOSTS`)
//!   for the container case, where the dashboard is reached through the
//!   container's IP or name — explicit opt-in, empty by default;
//! - any **mutating** request (POST/PATCH/PUT/DELETE) without
//!   `Content-Type: application/json` is refused (415): the UI is served
//!   same-origin, nothing else has to write.
//!
use std::sync::OnceLock;

use axum::extract::Request;
use axum::http::{HeaderMap, Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

/// Middleware: checks the `Host` header against the loopback allowlist
/// extended by [`extra_hosts`] (SPEC-011: `NEXUS_EXTRA_HOSTS`).
pub async fn host_guard(req: Request, next: Next) -> Response {
    let host = req
        .headers()
        .get(axum::http::header::HOST)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("");
    if host_allowed(host) {
        next.run(req).await
    } else {
        refusal(
            StatusCode::FORBIDDEN,
            "forbidden",
            format!("host {host:?} is not allowed (loopback only)"),
        )
    }
}

/// The extra allowlisted hosts (SPEC-011, "the Host guard moves to a
/// configured allowlist for docker"): variable `NEXUS_EXTRA_HOSTS`,
/// names or IPs separated by commas (an optional port is ignored —
/// the `Host` header carries a port, the config does not need one). Empty by
/// default: without explicit opt-in, the allowlist stays strict loopback
/// (SPEC-005). Read ONCE at first call — changing the list requires
/// restarting the server.
fn extra_hosts() -> &'static [String] {
    static EXTRA_HOSTS: OnceLock<Vec<String>> = OnceLock::new();
    EXTRA_HOSTS.get_or_init(|| {
        std::env::var("NEXUS_EXTRA_HOSTS")
            .unwrap_or_default()
            .split(',')
            .map(str::trim)
            .filter(|entry| !entry.is_empty())
            .map(|entry| match entry.rsplit_once(':') {
                // "name:port" in the config: keep the name only, the
                // port of a `Host` header is already split off by
                // [`host_allowed_with`].
                Some((name, port))
                    if !port.is_empty() && port.chars().all(|c| c.is_ascii_digit()) =>
                {
                    name.to_ascii_lowercase()
                }
                _ => entry.to_ascii_lowercase(),
            })
            .collect()
    })
}

/// `true` if `host[:port]` targets `localhost`, `127.0.0.1` or `[::1]`.
/// A missing port is accepted; any other name/IP is refused. An IPv6
/// may be bracketed (`[::1]:8311`, the shape of `Host` headers) or bare
/// (`::1`) — both interpretations are accepted, they stay loopback.
#[must_use]
pub fn host_allowed(host: &str) -> bool {
    host_allowed_with(host, extra_hosts())
}

/// The pure variant of [`host_allowed`]: `extra` a list of names/IPs
/// (lowercase or not — case-insensitive comparison) accepted in
/// addition to loopback (SPEC-011). Testable without touching the env.
#[must_use]
pub fn host_allowed_with(host: &str, extra: &[String]) -> bool {
    let host = host.trim();
    let mut candidates: Vec<&str> = Vec::with_capacity(2);
    if let Some(rest) = host.strip_prefix('[') {
        // Bracketed shape: everything before the first `]`.
        match rest.split_once(']') {
            Some((inside, _port)) => candidates.push(inside),
            None => return false,
        }
    } else {
        candidates.push(host);
        // Interpretation "name : numeric port" (never valid for a
        // complete bare IPv6, but without effect on other names).
        if let Some((name, port)) = host.rsplit_once(':')
            && !port.is_empty()
            && port.chars().all(|c| c.is_ascii_digit())
        {
            candidates.push(name);
        }
    }
    candidates.into_iter().any(|name| {
        // Loopback keeps the original EXACT comparison (SPEC-005)
        // ; configured hosts are compared case-insensitively (DNS
        // names are, `Host` headers are not always normalized).
        matches!(name, "localhost" | "127.0.0.1" | "::1")
            || extra
                .iter()
                .any(|allowed| allowed.eq_ignore_ascii_case(name))
    })
}

/// Middleware: refuses mutations without `Content-Type: application/json`
/// (the MIME essence is compared: `application/json; charset=utf-8`
/// passes, `text/plain` is refused).
pub async fn content_type_guard(req: Request, next: Next) -> Response {
    const MUTATING: &[Method] = &[Method::POST, Method::PATCH, Method::PUT, Method::DELETE];
    if MUTATING.contains(req.method()) && !req_headers_are_json(req.headers()) {
        refusal(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "unsupported_media_type",
            "mutating requests require Content-Type: application/json",
        )
    } else {
        next.run(req).await
    }
}

fn req_headers_are_json(headers: &HeaderMap) -> bool {
    headers
        .get(axum::http::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| {
            value
                .split(';')
                .next()
                .is_some_and(|mime| mime.trim().eq_ignore_ascii_case("application/json"))
        })
}

/// Guard error body — same JSON shape as [`crate::error::ApiError`]
/// (`{"ok": false, "error": {"code", "message"}}`): the error body is
/// uniform across every != 2xx response.
fn refusal(status: StatusCode, code: &'static str, message: impl Into<String>) -> Response {
    (
        status,
        axum::Json(serde_json::json!({
            "ok": false,
            "error": { "code": code, "message": message.into() }
        })),
    )
        .into_response()
}
