//! Legacy response envelope and typed errors.
//!
//! Envelope imposed by the mission (and visible verbatim in the goldens):
//!
//! ```jsonc
//! { "ok": true,  "data": … }
//! { "ok": false, "error": { "code": "not_found", "message": "…" } }
//! ```
//!
//! The `(HTTP code, business code)` pair follows the SPEC-005 table
//! (amended SPEC-007 for `invalid_project`, SPEC-014 for
//! `mirror_in_use`, SPEC-009 for `keyring_unavailable`/`bad_gateway`,
//! SPEC-021 for `invalid_input` (422, `GET /api/fs/list`) and SPEC-022
//! for `not_authorized` (401, renamed from `not_connected` SPEC-021) and
//! `github_not_installed` (409, `GET /api/github/repos`)):
//! `bad_request` (400), `not_found` (404), `scan_in_progress` (409),
//! `invalid_project` (422: non-directory, non-git path, non-compilable
//! glob), `unsupported_media_type` (415: mutation without JSON),
//! `internal` (500, neutral message — the detail lives only in the
//! `tracing` logs), `mirror_in_use` (409), `keyring_unavailable` (503,
//! SPEC-009: EXPLICIT message — never a disk fallback),
//! `bad_gateway` (502, GitHub endpoint unreachable).

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Serialize;

/// Success response: `{"ok": true, "data": …}`.
#[derive(Debug, Serialize)]
pub struct ApiOk<T> {
    ok: bool,
    data: T,
}

impl<T> ApiOk<T> {
    /// Wraps a success `data` (all 2xx routes go through here).
    pub fn new(data: T) -> Self {
        Self { ok: true, data }
    }
}

impl<T: Serialize> IntoResponse for ApiOk<T> {
    fn into_response(self) -> Response {
        axum::Json(self).into_response()
    }
}

/// Error response: `{"ok": false, "error": {"code", "message"}}`.
#[derive(Debug, Serialize)]
pub struct ApiErrorBody {
    ok: bool,
    error: ErrorField,
}

#[derive(Debug, Serialize)]
struct ErrorField {
    code: &'static str,
    message: String,
}

/// API error: HTTP status + business code + message.
#[derive(Debug, thiserror::Error)]
#[error("{code}: {message}")]
pub struct ApiError {
    status: StatusCode,
    code: &'static str,
    message: String,
}

impl ApiError {
    fn new(status: StatusCode, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status,
            code,
            message: message.into(),
        }
    }

    /// 400 — invalid parameter (unknown days, malformed date, unreadable
    /// JSON body).
    pub fn bad_request(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, "bad_request", message)
    }

    /// 422 — invalid project (SPEC-007, SPEC-005 alignment: "path not
    /// git, unreadable HEAD, non-compilable glob"). Validated messages:
    /// "path … is not a directory", "not a git repository", and globs
    /// quote the faulty pattern.
    pub fn invalid_project(message: impl Into<String>) -> Self {
        Self::new(StatusCode::UNPROCESSABLE_ENTITY, "invalid_project", message)
    }

    /// 422 — invalid input outside projects (SPEC-021: `GET /api/fs/list`
    /// refuses a relative, missing or unreadable path with a clear
    /// message — never the content of a raw system error).
    pub fn invalid_input(message: impl Into<String>) -> Self {
        Self::new(StatusCode::UNPROCESSABLE_ENTITY, "invalid_input", message)
    }

    /// 401 — no GitHub account connected (SPEC-022: `GET
    /// /api/github/repos` requires the keyring bundle; the UI client must
    /// first go through the device flow of `/settings/github`). Code
    /// renamed in SPEC-022: was `not_connected` (SPEC-021) — the
    /// renaming is an accepted gap, noted in the CHANGELOG.
    pub fn not_authorized() -> Self {
        Self::new(
            StatusCode::UNAUTHORIZED,
            "not_authorized",
            "no GitHub account connected — connect from Settings → GitHub",
        )
    }

    /// 409 — the account is authorized BUT the App is not installed on any
    /// account (SPEC-022: "connected ≠ installed") — the list would
    /// be empty; the UI surfaces the `Install` screen (dedicated state).
    pub fn github_not_installed() -> Self {
        Self::new(
            StatusCode::CONFLICT,
            "github_not_installed",
            "the Nexus Katana GitHub App is not installed on any account — install it from Settings → GitHub",
        )
    }

    /// 404 — missing project or resource.
    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(StatusCode::NOT_FOUND, "not_found", message)
    }

    /// 409 — a scan is already running for the project.
    pub fn scan_in_progress(message: impl Into<String>) -> Self {
        Self::new(StatusCode::CONFLICT, "scan_in_progress", message)
    }

    /// 409 — a mirror of the Storage view is used by projects
    /// (SPEC-014: the body quotes the ids).
    pub fn mirror_in_use(message: impl Into<String>) -> Self {
        Self::new(StatusCode::CONFLICT, "mirror_in_use", message)
    }

    /// 503 — the OS keyring is unavailable (SPEC-009: "keyring failure =
    /// explicit error, no file fallback"). The platform detail
    /// is IN the message (error generated by the platform — it never
    /// carries a token value): the user knows what to fix.
    pub fn keyring_unavailable(message: impl Into<String>) -> Self {
        Self::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "keyring_unavailable",
            message,
        )
    }

    /// 502 — the GitHub authorization endpoint is unreachable from the
    /// server (SPEC-009: device flow transport). Same convention:
    /// the transport detail is in the message, never a GitHub body.
    pub fn bad_gateway(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_GATEWAY, "bad_gateway", message)
    }

    /// 404 on the GitHub/Storage routes with an invalid owner/repo —
    /// the charset validation IS the traversal control (SPEC-014
    /// proof 16: no deletion outside `mirrors/`).
    pub fn github_bad_source(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, "bad_request", message)
    }

    /// 415 — mutating request without `Content-Type: application/json`.
    pub fn unsupported_media_type(message: impl Into<String>) -> Self {
        Self::new(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "unsupported_media_type",
            message,
        )
    }

    /// 403 — `Host` header outside the allowlist (anti DNS-rebinding).
    pub fn forbidden(message: impl Into<String>) -> Self {
        Self::new(StatusCode::FORBIDDEN, "forbidden", message)
    }

    /// 500 — everything else; neutral message, detail logged server-side.
    pub fn internal(context: impl std::fmt::Display) -> Self {
        tracing::error!(target: "nexus_api", error = %context, "internal error");
        Self::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "internal error",
        )
    }

    /// Bridge from store errors (SQL constraint, validation…).
    pub fn from_store(error: nexus_store::StoreError) -> Self {
        use nexus_store::StoreError as E;
        match &error {
            E::InvalidDay(day) => Self::bad_request(format!("invalid day {day:?}")),
            E::InvalidTimestamp(ts) => Self::bad_request(format!("invalid timestamp {ts:?}")),
            E::InvalidTimezone(tz) => Self::bad_request(format!("unknown IANA timezone {tz:?}")),
            other => Self::internal(other),
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let body = ApiErrorBody {
            ok: false,
            error: ErrorField {
                code: self.code,
                message: self.message,
            },
        };
        (self.status, axum::Json(body)).into_response()
    }
}

/// Handler result shortcut.
pub type ApiResult<T> = Result<ApiOk<T>, ApiError>;
