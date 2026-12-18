//! GitHub auth — device flow + bundle + keyring (SPEC-022, amending
//! SPEC-009), endpoints:
//!
//! | Method | Path | Response | Notes |
//! |---|---|---|---|
//! | GET | `/api/auth/github` | [`GithubAuthStatus`] | `{present, login, installed}` — connected ≠ installed |
//! | POST | `/api/auth/github/start` | [`DeviceFlowStart`] | step [1]: user_code + verification_uri |
//! | POST | `/api/auth/github/poll` | [`DeviceFlowPoll`] | step [3]: ONE poll request, after the interval |
//! | DELETE | `/api/auth/github` | 204 | logout = deletion of the keyring entry |
//!
//! The `device_code` lives in session memory ([`AppState::auth_flow`])
//! — neither the database nor the disk. On authorization, the received
//! `ghu_`/`ghr_` pair is completed with the `login` (`GET /user`, on
//! `api.github.com`) THEN written to [`nexus_core::TokenStore`] (OS
//! keyring); no response carries a value. `slow_down` adds +5 s
//! CUMULATED to the session interval; past `expires_in`, the flow is
//! abandoned with the "expired" message without any partial write.
//!
//! `PUT /api/github/token` does not exist and never will: no route
//! accepts a secret coming from the browser (SPEC-022).
//!
//! The interval wait happens INSIDE the handler (the tokio session
//! lock serializes polls): two simultaneous calls wait their
//! turn then each re-wait the current interval — never a
//! burst, and the timestamps of the requests seen by GitHub (or the test
//! stub) respect the interval.
//!
//! ## The legacy token announcement line
//!
//! The old SPEC-009 OAuth token (raw `gho_…` value, non-JSON) is
//! purged at first load ([`nexus_core::auth::load_bundle`]); the
//! `github_legacy_purged` KV flag keeps the announcement line
//! (`legacyRemoved` in the DTO) alive until reconnecting, which clears it.

use std::sync::Arc;
use std::time::Duration;

use axum::extract::State;
use axum::http::StatusCode;

use nexus_core::auth::{
    AccessToken, AuthError, DeviceFlowClient, DeviceFlowSession, SessionPoll, TokenBundle,
};
use nexus_core::sources::github::{GithubApi, GithubError};

use crate::dto::{DeviceFlowPoll, DeviceFlowStart, DeviceFlowStatus, GithubAuthStatus};
use crate::error::{ApiError, ApiOk, ApiResult};
use crate::server::AppState;
use crate::settings::GithubSettings;

/// The KV key of the announcement flag (the old OAuth token has been purged) —
/// carried by the database, NOT by the keyring (which only ever carried the
/// secret). Alive until reconnecting, which clears it.
const LEGACY_PURGED_KEY: &str = "github_legacy_purged";

/// `GET /api/auth/github` — `{present, login, installed}` (SPEC-022).
/// The bundle read refreshes PROACTIVELY at `expiresAt − 5 min`
/// (single-flight); `installed` is derived from a `GET /user/installations`
/// (non-empty page 1), done ONLY when a bundle exists — a 401 from
/// this probe triggers the REACTIVE refresh (once), a `bad_refresh_token`
/// purges and answers `present: false` (the UI "Session ended" card).
/// A keyring failure is an explicit error (503
/// [`ApiError::keyring_unavailable`]) — never a lying "absent".
pub async fn auth_status(State(state): State<AppState>) -> ApiResult<GithubAuthStatus> {
    let settings = GithubSettings::load(&state.store).await?;
    let now_epoch = chrono::Utc::now().timestamp();
    match resolve_access(&state, &settings.oauth_base, now_epoch).await? {
        AccessToken::LegacyRemoved => {
            // Migration SPEC-009 → SPEC-022: purge done at load;
            // the flag announces the line under the not-connected card.
            set_legacy_purged(&state, true).await;
            Ok(ApiOk::new(absent_status(&state, true).await))
        }
        AccessToken::Reauthorize => Ok(ApiOk::new(absent_status(&state, false).await)),
        AccessToken::Absent => Ok(ApiOk::new(absent_status(&state, false).await)),
        AccessToken::Token { access, login } => {
            match probe_installed(&state, &settings, &access, now_epoch).await {
                ProbeInstalled::Done(installed) => Ok(ApiOk::new(GithubAuthStatus {
                    present: true,
                    login: Some(login),
                    installed: Some(installed),
                    legacy_removed: false,
                })),
                // Session revoked along the way: purge done,
                // `present: false` — the UI switches to the "Session
                // ended" card (present went from true to false).
                ProbeInstalled::Reauthorized => Ok(ApiOk::new(absent_status(&state, false).await)),
                ProbeInstalled::Failed(error) => Err(error),
            }
        }
    }
}

/// The "no bundle" status: `{present: false, login: null,
/// installed: null}` + the legacy announcement flag.
async fn absent_status(state: &AppState, legacy_removed: bool) -> GithubAuthStatus {
    let legacy_removed = legacy_removed || read_legacy_purged(state).await;
    GithubAuthStatus {
        present: false,
        login: None,
        installed: None,
        legacy_removed,
    }
}

/// The bundle read (single-flight proactive refresh included), off the
/// blocking thread (the ureq client is blocking).
async fn resolve_access(
    state: &AppState,
    oauth_base: &str,
    now_epoch: i64,
) -> Result<AccessToken, ApiError> {
    let github = Arc::clone(&state.github);
    let oauth_base = oauth_base.to_string();
    tokio::task::spawn_blocking(move || github.access_token(&oauth_base, now_epoch))
        .await
        .unwrap_or_else(|error| Err(AuthError::Network(format!("auth task failed: {error}"))))
        .map_err(auth_error)
}

/// The outcome of the `installed` probe ([`auth_status`]).
enum ProbeInstalled {
    /// The installations list was read (`true` = non-empty page 1).
    Done(bool),
    /// Purge done (revocation / `bad_refresh_token`) — `present:
    /// false`.
    Reauthorized,
    /// Explicit error (keyring, network, quota).
    Failed(ApiError),
}

/// The `installed` probe: `GET /user/installations`, with the
/// REACTIVE refresh on 401 (once only — a second 401 purges, never a
/// loop).
async fn probe_installed(
    state: &AppState,
    settings: &GithubSettings,
    access: &str,
    now_epoch: i64,
) -> ProbeInstalled {
    let outcome = spawn_installations(&settings.api_base, access, now_epoch).await;
    let Err(GithubError::Unauthorized) = outcome else {
        return classify_installations(state, outcome);
    };
    // 401 on the `ghu_`: reactive refresh (single-flight), then ONE retry.
    match refresh_now(state, &settings.oauth_base, now_epoch).await {
        Ok(nexus_core::RefreshOutcome::Retry(bundle)) => {
            let retry = spawn_installations(&settings.api_base, &bundle.access, now_epoch).await;
            match retry {
                Err(GithubError::Unauthorized) => {
                    // Revocation confirmed even on a fresh pair:
                    // purge + reconnection, NO further retry.
                    let _ = state.tokens.delete();
                    ProbeInstalled::Reauthorized
                }
                other => classify_installations(state, other),
            }
        }
        Ok(nexus_core::RefreshOutcome::Reauthorize) => ProbeInstalled::Reauthorized,
        Err(error) => ProbeInstalled::Failed(auth_error(error)),
    }
}

async fn spawn_installations(
    api_base: &str,
    access: &str,
    now_epoch: i64,
) -> Result<Vec<u64>, GithubError> {
    let api = GithubApi::new(api_base);
    let access = access.to_string();
    tokio::task::spawn_blocking(move || api.installations(&access, now_epoch))
        .await
        .unwrap_or_else(|error| Err(GithubError::Network(format!("api task failed: {error}"))))
}

fn classify_installations(
    state: &AppState,
    outcome: Result<Vec<u64>, GithubError>,
) -> ProbeInstalled {
    match outcome {
        Ok(list) => ProbeInstalled::Done(!list.is_empty()),
        Err(GithubError::RateLimited(wait)) => {
            state
                .mirrors
                .mark_rate_limited(chrono::Utc::now().timestamp() + wait);
            ProbeInstalled::Failed(ApiError::invalid_project(
                GithubError::RateLimited(wait).to_string(),
            ))
        }
        Err(error) => ProbeInstalled::Failed(ApiError::bad_gateway(format!(
            "github installations unreachable: {error}"
        ))),
    }
}

/// The reactive refresh under the single-flight lock (off thread).
async fn refresh_now(
    state: &AppState,
    oauth_base: &str,
    now_epoch: i64,
) -> Result<nexus_core::RefreshOutcome, AuthError> {
    let github = Arc::clone(&state.github);
    let oauth_base = oauth_base.to_string();
    tokio::task::spawn_blocking(move || github.refresh_now(&oauth_base, now_epoch))
        .await
        .unwrap_or_else(|error| Err(AuthError::Network(format!("auth task failed: {error}"))))
}

/// `POST /api/auth/github/start` — step [1] of the device flow (scope
/// `offline_access`, the GitHub App identity is a core constant).
/// Replaces a flow in progress (the user can restart); the
/// `device_code` stays in session memory, the response only carries
/// the display (`user_code` + `verification_uri`).
pub async fn auth_start(State(state): State<AppState>) -> ApiResult<DeviceFlowStart> {
    let settings = GithubSettings::load(&state.store).await?;
    let client = DeviceFlowClient::new(&settings.oauth_base);
    let start = client.start().map_err(auth_error)?;
    let now_epoch = chrono::Utc::now().timestamp();
    let session = DeviceFlowSession::new(start.clone(), now_epoch);
    let display = DeviceFlowStart {
        user_code: start.user_code,
        verification_uri: start.verification_uri,
        expires_in_seconds: start.expires_in,
        interval_seconds: start.interval,
    };
    *state.auth_flow.lock().await = Some(session);
    Ok(ApiOk::new(display))
}

/// `POST /api/auth/github/poll` — step [3]: waits the current interval
/// of the session, makes ONE poll request, updates the session
/// (`slow_down` → +5 s cumulated) and returns the outcome. On
/// `authorized`: the `login` is read (`GET /user`, on `api.github.com`),
/// THEN the `ghu_`/`ghr_` bundle is written to the keyring BEFORE the
/// response leaves: keyring failure = explicit 503, no partial entry
/// (the keyring write is atomic), the session stays as-is.
pub async fn auth_poll(State(state): State<AppState>) -> ApiResult<DeviceFlowPoll> {
    let mut guard = state.auth_flow.lock().await;
    let Some(session) = guard.as_mut() else {
        return Err(ApiError::bad_request(
            "no github device flow in progress — call POST /api/auth/github/start first",
        ));
    };

    // Never a burst: the current interval is waited BEFORE the
    // request (the session lock held during the wait serializes
    // concurrent polls).
    let interval = session.interval;
    tokio::time::sleep(Duration::from_secs(interval)).await;

    // Abandon at `expires_in`: "expired" message, purged session,
    // NO partial keyring entry.
    let now_epoch = chrono::Utc::now().timestamp();
    if session.expired_at(now_epoch) {
        let interval = session.interval;
        *guard = None;
        return Ok(ApiOk::new(expired_poll(interval)));
    }

    let settings = GithubSettings::load(&state.store).await?;
    let client = DeviceFlowClient::new(&settings.oauth_base);
    let poll = client.poll(&session.device_code).map_err(auth_error)?;
    let decision = session.apply(poll);
    match decision {
        SessionPoll::Pending { interval } => Ok(ApiOk::new(DeviceFlowPoll {
            status: DeviceFlowStatus::Pending,
            interval_seconds: interval,
            scope: None,
            message: None,
        })),
        SessionPoll::Authorized { grant } => {
            // [1] The bundle login: `GET /user` with the received `ghu_`
            // (on `api.github.com`). Three brief attempts — a network
            // failure must not cost an authorization; beyond, the
            // session is purged and NOTHING is stored (the received pair
            // is dropped, the user restarts Connect).
            let interval = session.interval;
            let api = GithubApi::new(&settings.api_base);
            let access = grant.access_token.clone();
            let login = tokio::task::spawn_blocking(move || {
                let mut last = Err(GithubError::Network("no attempt".to_string()));
                for _ in 0..3 {
                    match api.authenticated_user(&access, now_epoch) {
                        Ok(login) if !login.is_empty() => return Ok(login),
                        other => last = other,
                    }
                    std::thread::sleep(Duration::from_millis(300));
                }
                last
            })
            .await
            .unwrap_or_else(|error| Err(GithubError::Network(format!("api task failed: {error}"))));
            let login = match login {
                Ok(login) if !login.is_empty() => login,
                other => {
                    *guard = None;
                    return Err(ApiError::bad_gateway(format!(
                        "github user profile unreachable — connect again ({})",
                        other
                            .err()
                            .map(|error| error.to_string())
                            .unwrap_or_else(|| "unexpected response".to_string())
                    )));
                }
            };

            // [2] The bundle is written first — failure = EXPLICIT error
            // (no file fallback), the session stays for a re-poll
            // once the keyring is repaired.
            let bundle = TokenBundle::from_grant(grant, login, now_epoch);
            state.tokens.set(&bundle.serialize()).map_err(auth_error)?;
            // Reconnecting clears the legacy announcement line.
            set_legacy_purged(&state, false).await;

            // [3] Then the session is purged: the flow is over, the
            // response carries the scope (never a value).
            let scope = session.scope.clone();
            *guard = None;
            Ok(ApiOk::new(DeviceFlowPoll {
                status: DeviceFlowStatus::Authorized,
                interval_seconds: interval,
                scope,
                message: None,
            }))
        }
        SessionPoll::Expired => {
            let interval = session.interval;
            *guard = None;
            Ok(ApiOk::new(expired_poll(interval)))
        }
        SessionPoll::Denied => {
            *guard = None;
            Ok(ApiOk::new(DeviceFlowPoll {
                status: DeviceFlowStatus::Denied,
                interval_seconds: interval,
                scope: None,
                message: Some("github authorization denied".to_string()),
            }))
        }
        SessionPoll::Error(code) => {
            *guard = None;
            Ok(ApiOk::new(DeviceFlowPoll {
                status: DeviceFlowStatus::Error,
                interval_seconds: interval,
                scope: None,
                message: Some(format!("github device flow: {code}")),
            }))
        }
    }
}

/// `DELETE /api/auth/github` — logout: deletion of the keyring bundle
/// (idempotent: an absent entry remains a 204 success) + purge of
/// any device flow session in progress. Revocation on the GitHub SIDE
/// is manual
/// and documented (github.com → Settings → Installed GitHub Apps for
/// the installation, Authorized OAuth Apps for the authorization).
pub async fn auth_logout(State(state): State<AppState>) -> Result<StatusCode, ApiError> {
    state.tokens.delete().map_err(auth_error)?;
    *state.auth_flow.lock().await = None;
    Ok(StatusCode::NO_CONTENT)
}

/// The "expired" poll: message carrying exactly "expired".
fn expired_poll(interval: u64) -> DeviceFlowPoll {
    DeviceFlowPoll {
        status: DeviceFlowStatus::Expired,
        interval_seconds: interval,
        scope: None,
        message: Some("expired".to_string()),
    }
}

/// The value of the legacy announcement flag (KV store, tolerant read:
/// a database failure is already an API error at this point).
async fn read_legacy_purged(state: &AppState) -> bool {
    state
        .store
        .get_setting(LEGACY_PURGED_KEY)
        .await
        .ok()
        .flatten()
        .as_deref()
        == Some("true")
}

/// Writes (or clears) the legacy announcement flag. At best: a database
/// failure here is already a failure visible everywhere else.
async fn set_legacy_purged(state: &AppState, value: bool) {
    let _ = state
        .store
        .set_setting(LEGACY_PURGED_KEY, if value { "true" } else { "false" })
        .await;
}

/// Bridge [`AuthError`] → error envelope. Messages are explicit
/// (SPEC-009 contract: "keyring failure = explicit error") and never
/// carry a token value (keyring and transport errors
/// are generated by the platform/HTTP client, not by the GitHub
/// bodies).
fn auth_error(error: AuthError) -> ApiError {
    match &error {
        AuthError::Keyring(detail) => ApiError::keyring_unavailable(detail.clone()),
        AuthError::Network(detail) => ApiError::bad_gateway(format!(
            "github authorization endpoint unreachable: {detail}"
        )),
        AuthError::Protocol(code) => {
            ApiError::bad_request(format!("github device flow rejected the request: {code}"))
        }
        AuthError::Refresh(code) => {
            // SPEC-064 contract 7: a REFRESH refusal is never rendered as
            // a device-flow failure (the wrong-flow message of SPEC-009).
            ApiError::bad_request(format!("github refresh rejected the request: {code}"))
        }
    }
}
