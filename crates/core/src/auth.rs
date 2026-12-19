//! GitHub auth (SPEC-022, amending SPEC-009): device flow of a **GitHub
//! App** + OS keyring, versioned `ghu_`/`ghr_` bundle.
//!
//! ## Identity (SPEC-022 "Decision")
//!
//! GitHub access goes through a read-only GitHub App (`nexus-katana`)
//! created by the maintainer: the client ID is PUBLIC and embedded — a
//! `client_id` is not a secret. NO client secret exists in the
//! repository, the config or the binary, ever:
//!
//! - the device flow exchange (`POST /login/oauth/access_token`) carries
//!   only `client_id` + `device_code` + `grant_type` — the docs mark
//!   `client_secret` "Required unless the user access token was
//!   generated using the device flow";
//! - the refresh (`grant_type=refresh_token`) falls under the
//!   same exemption: `client_id` + `refresh_token`, no secret;
//! - `scope=offline_access` is the only supported value for a
//!   GitHub App: it forces an EXPIRING token (8 h) and a refresh token
//!   (6 months), even if expiration is disabled on the App side. The
//!   permissions come not from scopes but from the App registration
//!   (`Contents: Read` + `Metadata: Read`, nothing else).
//!
//! ## Device flow (GitHub docs "Generating a user access token")
//!
//! ```text
//! POST {base}/login/device/code            client_id + scope=offline_access
//!   → 200 { device_code, user_code, verification_uri, expires_in, interval }
//! POST {base}/login/oauth/access_token     client_id + device_code + grant_type
//!   → 200 { access_token "ghu_", expires_in 28800, refresh_token "ghr_",
//!           refresh_token_expires_in 15897600, scope "", token_type }
//!   | 200 { error: "authorization_pending" }  → re-poll at the exact interval
//!   | 200 { error: "slow_down", interval }    → interval + 5 s CUMULATIVE
//!   | 200 { error: "expired_token" }          → flow over
//!   | 200 { error: "access_denied" }          → refused, nothing is stored
//! ```
//!
//! Polling is driven BY THE CALLER (UI, CLI, tests): this layer
//! provides the state ([`DeviceFlowSession`]) and the network call
//! ([`DeviceFlowClient::poll`]); the caller waits `interval` between two
//! polls ([`SLOW_DOWN_EXTRA_SECS`] being added by
//! [`DeviceFlowSession::apply`], cumulatively). The network timeout is the
//! SPEC-008 one ([`crate::sources::github::NETWORK_TIMEOUT`]).
//!
//! ## Storage: the versioned bundle
//!
//! The OS keyring (`service=nexus-katana`, `entry=github`, trait
//! [`TokenStore`]) carries a **versioned** JSON value [`TokenBundle`]:
//!
//! ```json
//! { "v": 1, "access": "ghu_…", "refresh": "ghr_…",
//!   "expiresAt": "2026-12-08T20:12:34Z", "login": "n3xusforge" }
//! ```
//!
//! - **non-JSON** value (the old SPEC-009 OAuth token `gho_…`):
//!   detected at load ⇒ removed ([`BundleRead::LegacyRemoved`])
//!   — the UI announces it, the docs say to revoke the old authorization;
//! - unknown `v`: purge + reconnection ([`BundleRead::UnknownVersion`],
//!   forward compat);
//! - keyring failure: explicit error ([`AuthError::Keyring`]), NO
//!   file fallback. [`MemoryTokenStore`] remains the test hook
//!   (`NEXUS_KEYRING=memory`).
//!
//! ## Refresh (SPEC-022 "Refresh")
//!
//! - triggered **at `expiresAt − 5 min`** ([`REFRESH_MARGIN_SECS`],
//!   proactive, before any use of the `ghu_`) **or on a 401** from
//!   `api.github.com` (reactive);
//! - **single-flight**: one mutex ([`GithubAuth`]); N concurrent
//!   callers ⇒ ONE refresh POST, all leave with the
//!   fresh bundle;
//! - **atomic rotation**: using a `ghr_` invalidates the WHOLE
//!   pair (docs: "Once you use a refresh token, that refresh token
//!   and the old user access token will no longer work") — the new
//!   bundle is written to the keyring BEFORE any other call goes out
//!   ([`GithubAuth::refresh_now`], test
//!   `refresh_rotation_persists_new_bundle_before_use`);
//! - `bad_refresh_token` ⇒ **purge** + [`RefreshOutcome::Reauthorize`]
//!   (the UI reconnect card); no loop retry is armed. SPEC-064:
//!   `incorrect_client_credentials` and `invalid_client` (a bundle
//!   issued by a PREVIOUS App registration) get the SAME purge +
//!   reauthorization; any other refresh code is [`AuthError::Refresh`].
//!
//! ## Use in the git process (SPEC-008/014, unchanged)
//!
//! [`credential_env`] builds the `GIT_CONFIG_*` variables: the token
//! goes ONLY into the git process environment, never in argv,
//! never in the remote URL, never in a persisted config nor in a
//! log.

use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::sources::github::NETWORK_TIMEOUT;

/// Client ID of the `nexus-katana` GitHub App of the n3xusforge org (App
/// created on 2026-12-15 — device flow enabled, permissions Contents: Read +
/// Metadata: Read). A GitHub App client ID
/// is public by design — it is NOT a secret; no client
/// secret exists anywhere in the project (the device flow is the OAuth
/// flow intended for public clients, and the docs exempt
/// `client_secret` from BOTH the exchange and the refresh of a token coming from the device
/// flow).
pub const NEXUS_CLIENT_ID: &str = "Iv23li712L4VZgTwRns0";

/// Requested scope — the only supported value for a GitHub App (docs:
/// "The only supported value is `offline_access`"). It forces an
/// expiring token + a refresh token, even if the App has expiration disabled.
/// The permissions come from the App registration (`Contents:
/// Read` + `Metadata: Read`), NOT from scopes.
pub const GITHUB_SCOPE: &str = "offline_access";

/// Keyring service (SPEC-009: "Storage" table).
pub const KEYRING_SERVICE: &str = "nexus-katana";
/// Keyring entry in the [`KEYRING_SERVICE`] service.
pub const KEYRING_ENTRY: &str = "github";

/// Base of the OAuth device flow + refresh endpoints (GitHub docs: the
/// `login/device/code` and `login/oauth/access_token` endpoints live on
/// `github.com`, NOT on `api.github.com`). Injectable for tests via
/// the KV setting `github_oauth_base` (nexus-api).
pub const DEFAULT_OAUTH_BASE: &str = "https://github.com";

/// Imposed `grant_type` value for the poll (GitHub docs).
pub const DEVICE_GRANT_TYPE: &str = "urn:ietf:params:oauth:grant-type:device_code";

/// `grant_type` value of the refresh (GitHub docs "Refreshing
/// user access tokens").
pub const REFRESH_GRANT_TYPE: &str = "refresh_token";

/// Default poll interval in seconds (GitHub docs: default 5 —
/// applied when the start response does not carry one).
pub const DEFAULT_POLL_INTERVAL_SECS: u64 = 5;

/// Default `device_code` lifetime in seconds (GitHub docs:
/// default 900 — applied when the start response does not carry one).
pub const DEFAULT_DEVICE_CODE_TTL_SECS: u64 = 900;

/// `slow_down` bonus: "5 extra seconds are added to the minimum
/// `interval`" (GitHub docs) — applied CUMULATIVELY on each
/// `slow_down` received (RFC 8628 §3.5), on top of the `interval` suggested by
/// the response.
pub const SLOW_DOWN_EXTRA_SECS: u64 = 5;

/// Bundle format version ([`TokenBundle`]). A different `v` counts as
/// an absent bundle (purge + reconnection — forward compat).
pub const BUNDLE_VERSION: u32 = 1;

/// PROACTIVE refresh margin: the `ghu_` is refreshed at
/// `expiresAt − 5 min` (SPEC-022: "before any use") — never later.
pub const REFRESH_MARGIN_SECS: i64 = 300;

/// Default user access token lifetime (GitHub docs: `expires_in`
/// is always 28800, 8 h — applied when the response does not carry one).
pub const ACCESS_TTL_SECS_DEFAULT: u64 = 28_800;

/// Default refresh token lifetime (GitHub docs:
/// `refresh_token_expires_in` is always 15897600, 6 months). The `ghr_`
/// expiry date is NOT stored: an expired `ghr_` shows at
/// use time (`bad_refresh_token` ⇒ purge + reconnection).
pub const REFRESH_TTL_SECS_DEFAULT: u64 = 15_897_600;

// ---------------------------------------------------------------------------
// Errors — explicit, never a secret in the message
// ---------------------------------------------------------------------------

/// Failure of the auth layer (SPEC-009: "keyring failure = explicit error,
/// no file fallback"). Messages carry platform
/// details (keyring, transport) — never a token value.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum AuthError {
    /// The OS keyring refused the operation (absent, locked, unreachable
    /// D-Bus…) — bubbled up as is, NO disk fallback.
    #[error("github keyring: {0}")]
    Keyring(String),
    /// HTTP transport to the OAuth base unreachable or response
    /// unreadable (30 s timeout, DNS, unexpected JSON).
    #[error("github network: {0}")]
    Network(String),
    /// Protocol error returned by GitHub outside the expected codes
    /// (`device_flow_disabled`, `incorrect_client_credentials`,
    /// `incorrect_device_code`, `unsupported_grant_type` — docs): the
    /// raw code is quoted, without values.
    #[error("github device flow: {0}")]
    Protocol(String),
    /// SPEC-064 — a REFRESH grant refused with a code that is neither a
    /// session end (`bad_refresh_token`) nor a reauthorization
    /// (`incorrect_client_credentials`, `invalid_client`, both purged):
    /// the code is quoted. The API renders it as "github refresh
    /// rejected the request: {code}" — NEVER the "device flow" wording
    /// (the wrong-flow message of SPEC-009/022).
    #[error("github refresh: {0}")]
    Refresh(String),
}

// ---------------------------------------------------------------------------
// Keyring: the trait + the two implementations
// ---------------------------------------------------------------------------

/// Storage of the GitHub BUNDLE (SPEC-022: the value is the serialized
/// [`TokenBundle`] JSON — SPEC-009 kept the raw token there). The exposed
/// state is a boolean ([`TokenStore::present`]) — the value leaves the
/// trait ONLY to be decoded into a bundle (never logged, never returned
/// by the API).
pub trait TokenStore: Send + Sync {
    /// The raw value (bundle JSON), if present. A keyring
    /// failure is an explicit error — never `Ok(None)` (which
    /// would mean "absent").
    fn get(&self) -> Result<Option<String>, AuthError>;

    /// Writes (or replaces) the value in the keyring.
    fn set(&self, value: &str) -> Result<(), AuthError>;

    /// Deletes the entry (logout). Absent = ok (idempotent logout).
    fn delete(&self) -> Result<(), AuthError>;

    /// Presence of a value — the boolean exposed to the UI and to `nexus
    /// doctor` (a `true` does not guarantee a VALID bundle: reading
    /// goes through [`load_bundle`], which purges the old format).
    fn present(&self) -> Result<bool, AuthError> {
        self.get().map(|value| value.is_some())
    }
}

/// MEMORY implementation of [`TokenStore`] — for tests and
/// integration servers. The value never leaves this process.
#[derive(Default)]
pub struct MemoryTokenStore {
    value: Mutex<Option<String>>,
}

impl MemoryTokenStore {
    /// An empty store.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

impl TokenStore for MemoryTokenStore {
    fn get(&self) -> Result<Option<String>, AuthError> {
        self.value
            .lock()
            .map(|guard| guard.clone())
            .map_err(|_| AuthError::Keyring("token store lock poisoned".to_string()))
    }

    fn set(&self, value: &str) -> Result<(), AuthError> {
        self.value
            .lock()
            .map(|mut guard| *guard = Some(value.to_string()))
            .map_err(|_| AuthError::Keyring("token store lock poisoned".to_string()))
    }

    fn delete(&self) -> Result<(), AuthError> {
        self.value
            .lock()
            .map(|mut guard| *guard = None)
            .map_err(|_| AuthError::Keyring("token store lock poisoned".to_string()))
    }
}

/// REAL implementation of [`TokenStore`] — the OS keyring via the
/// `keyring` crate (v3.6.3, feature `sync-secret-service`: Secret Service
/// D-Bus under Linux, the desktop keyring; `crypto-rust`: encryption of
/// the D-Bus session without system OpenSSL). The binaries (`nexus serve`,
/// desktop) build it via [`default_token_store`]; tests
/// pass [`MemoryTokenStore`].
pub struct KeyringTokenStore;

impl KeyringTokenStore {
    /// The `service=nexus-katana` / `entry=github` entry. Construction
    /// is LAZY (no D-Bus connection — crate docs: "
    /// Creating this credential does not create a matching item"): a
    /// machine without a keyring fails only at the first operation, with an
    /// explicit [`AuthError::Keyring`].
    fn entry(&self) -> Result<keyring::Entry, AuthError> {
        keyring::Entry::new(KEYRING_SERVICE, KEYRING_ENTRY)
            .map_err(|error| AuthError::Keyring(error.to_string()))
    }
}

impl TokenStore for KeyringTokenStore {
    fn get(&self) -> Result<Option<String>, AuthError> {
        match self.entry()?.get_password() {
            Ok(value) => Ok(Some(value)),
            // Absent entry = "no bundle", NOT an error.
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(error) => Err(AuthError::Keyring(error.to_string())),
        }
    }

    fn set(&self, value: &str) -> Result<(), AuthError> {
        self.entry()?
            .set_password(value)
            .map_err(|error| AuthError::Keyring(error.to_string()))
    }

    fn delete(&self) -> Result<(), AuthError> {
        match self.entry()?.delete_credential() {
            Ok(()) => Ok(()),
            // Idempotent logout: an already-absent entry is a success.
            Err(keyring::Error::NoEntry) => Ok(()),
            Err(error) => Err(AuthError::Keyring(error.to_string())),
        }
    }
}

/// The BINARIES' store: the real OS keyring. The variable
/// `NEXUS_KEYRING=memory` selects [`MemoryTokenStore`] — a TEST-only
/// hook (same convention as `NEXUS_CACHE_DIR`), for disk-free
/// e2e on machines without a keyring: the bundle then stays in
/// the server process memory, never on disk.
#[must_use]
pub fn default_token_store() -> std::sync::Arc<dyn TokenStore> {
    if std::env::var_os("NEXUS_KEYRING").is_some_and(|value| value == "memory") {
        std::sync::Arc::new(MemoryTokenStore::new())
    } else {
        std::sync::Arc::new(KeyringTokenStore)
    }
}

// ---------------------------------------------------------------------------
// The versioned ghu_/ghr_ bundle (SPEC-022 "Storage")
// ---------------------------------------------------------------------------

/// The token pair + metadata stored in the keyring (versioned JSON,
/// SPEC-022: `{v, access, refresh, expiresAt, login}` — exactly five
/// keys, `expiresAt` in RFC 3339). Single-use rotation makes the pair
/// an ATOM: refreshing consumes the `ghr_` and invalidates the `ghu_` — the
/// new bundle is written BEFORE any use
/// ([`GithubAuth::refresh_now`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TokenBundle {
    /// Format version ([`BUNDLE_VERSION`]) — an unknown `v` counts as
    /// an absent bundle (purge + reconnection).
    pub v: u32,
    /// The user access token (`ghu_…`, 8 h).
    pub access: String,
    /// The refresh token (`ghr_…`, 6 months, single-use rotation).
    pub refresh: String,
    /// Expiry instant of `access` (`received + expires_in`), RFC 3339.
    pub expires_at: String,
    /// The GitHub login of the connected account (`GET /user`, read once at
    /// login — the refresh keeps the same identity).
    pub login: String,
}

/// Failure to read a keyring value as a bundle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BundleParseError {
    /// Non-JSON value: the old SPEC-009 OAuth token (raw `gho_…`).
    /// The purge + the migration announcement belong to the caller.
    LegacyRawToken,
    /// Valid JSON but unknown `v` — purge + reconnection (forward
    /// compat).
    UnknownVersion,
    /// JSON of another shape (missing fields…) — treated as
    /// [`BundleParseError::UnknownVersion`].
    Malformed,
}

impl TokenBundle {
    /// A bundle from a successful GitHub response (device flow OR
    /// refresh). `expiresAt` = `now + expires_in` (docs default 28800 when
    /// the response does not carry one). `login` is read at login
    /// (`GET /user`) and kept as is across refresh.
    #[must_use]
    pub fn from_grant(grant: TokenGrant, login: String, now_epoch: i64) -> Self {
        let expires_in = if grant.expires_in == 0 {
            ACCESS_TTL_SECS_DEFAULT
        } else {
            grant.expires_in
        };
        Self {
            v: BUNDLE_VERSION,
            access: grant.access_token,
            refresh: grant.refresh_token,
            expires_at: rfc3339(
                now_epoch.saturating_add(
                    i64::try_from(expires_in).unwrap_or(i64::MAX - now_epoch.max(0)),
                ),
            ),
            login,
        }
    }

    /// The exact serialization stored in the keyring (compact JSON).
    #[must_use]
    pub fn serialize(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|_| "{}".to_string())
    }

    /// Decodes a keyring value. No side effect here: the purge is
    /// the caller's decision ([`load_bundle`] carries it).
    pub fn parse(raw: &str) -> Result<Self, BundleParseError> {
        let value: serde_json::Value =
            serde_json::from_str(raw).map_err(|_| BundleParseError::LegacyRawToken)?;
        let version = value.get("v").and_then(serde_json::Value::as_u64);
        if version != Some(u64::from(BUNDLE_VERSION)) {
            return Err(BundleParseError::UnknownVersion);
        }
        serde_json::from_value(value).map_err(|_| BundleParseError::Malformed)
    }

    /// The `access` deadline in epoch seconds, if `expiresAt` is
    /// readable (an unreadable date forces the refresh — safe path).
    #[must_use]
    pub fn expires_epoch(&self) -> Option<i64> {
        chrono::DateTime::parse_from_rfc3339(&self.expires_at)
            .ok()
            .map(|instant| instant.timestamp())
    }

    /// Is the PROACTIVE refresh triggered at `now_epoch`? (`expiresAt −
    /// [`REFRESH_MARGIN_SECS`]` reached, or unreadable `expiresAt` — in
    ///which case refreshing is the only safe path.)
    #[must_use]
    pub fn needs_refresh(&self, now_epoch: i64) -> bool {
        match self.expires_epoch() {
            Some(expires) => now_epoch >= expires.saturating_sub(REFRESH_MARGIN_SECS),
            None => true,
        }
    }
}

/// RFC 3339 at seconds precision, `Z` form (the SPEC-022 Contract format:
/// `2026-12-08T20:12:34Z`).
fn rfc3339(epoch: i64) -> String {
    chrono::DateTime::from_timestamp(epoch, 0)
        .unwrap_or(chrono::DateTime::UNIX_EPOCH)
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

/// The outcome of loading the keyring value (purges already done).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BundleRead {
    /// No value in the keyring.
    Absent,
    /// NON-JSON value (the old SPEC-009 OAuth token `gho_…`):
    /// removed by [`load_bundle`] — the caller announces the migration.
    LegacyRemoved,
    /// Unknown `v` or JSON of another shape: removed — reconnection.
    UnknownVersion,
    /// The current bundle, valid.
    Bundle(TokenBundle),
}

/// Reads the keyring value and PURGES whatever is not a `v1` bundle:
/// the raw OAuth token (non-JSON) and unknown `v`s disappear
/// at first load (SPEC-022: "purge at startup", forward
/// compat). A keyring failure bubbles up ([`AuthError::Keyring`], never a
/// file fallback).
pub fn load_bundle(store: &dyn TokenStore) -> Result<BundleRead, AuthError> {
    let Some(raw) = store.get()? else {
        return Ok(BundleRead::Absent);
    };
    match TokenBundle::parse(&raw) {
        Ok(bundle) => Ok(BundleRead::Bundle(bundle)),
        Err(BundleParseError::LegacyRawToken) => {
            store.delete()?;
            Ok(BundleRead::LegacyRemoved)
        }
        Err(BundleParseError::UnknownVersion | BundleParseError::Malformed) => {
            store.delete()?;
            Ok(BundleRead::UnknownVersion)
        }
    }
}

/// Writes the bundle to the keyring ([`TokenBundle::serialize`] JSON) — the ONLY
/// write path of the pair. Keyring failure = explicit error, no
/// partial write (the keyring set is atomic).
pub fn store_bundle(store: &dyn TokenStore, bundle: &TokenBundle) -> Result<(), AuthError> {
    store.set(&bundle.serialize())
}

/// Deletes the keyring entry (logout, `bad_refresh_token` purge,
/// legacy purge) — idempotent.
pub fn purge_bundle(store: &dyn TokenStore) -> Result<(), AuthError> {
    store.delete()
}

// ---------------------------------------------------------------------------
// GithubAuth: token resolution + single-flight refresh
// ---------------------------------------------------------------------------

/// The token resolver (SPEC-022 "Refresh"): reads the bundle, refreshes it
/// AT `expiresAt − 5 min` (proactive) or on demand (reactive
/// after a 401 from `api.github.com`), under a single-flight MUTEX — N
/// concurrent callers ⇒ ONE refresh POST, all leave with
/// the fresh bundle. The OAuth base is passed per call (setting
/// `github_oauth_base`, injectable for tests).
pub struct GithubAuth {
    store: Arc<dyn TokenStore>,
    /// The single-flight lock: held during read→POST→WRITE. Later
    /// callers re-read the store under the lock and find the
    /// fresh bundle — their POST never happens.
    refresh_lock: Mutex<()>,
}

/// The outcome of [`GithubAuth::access_token`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AccessToken {
    /// A token ready for use (the bundle was fresh or has just been
    /// rotated) + the bundle's login.
    Token { access: String, login: String },
    /// No bundle — 401 `not_authorized` on the API side.
    Absent,
    /// The old non-JSON OAuth token was purged at load —
    /// the caller announces the migration then answers `not_authorized`.
    LegacyRemoved,
    /// Unknown bundle (`v` ≠ 1) purged, or `bad_refresh_token` /
    /// `incorrect_client_credentials` / `invalid_client`: store purged,
    /// reconnection is the only way out (`github_reauthorize` to the
    /// UI). No retry is armed.
    Reauthorize,
}

/// The outcome of a REQUESTED refresh ([`GithubAuth::refresh_now`], the
/// reactive path after a 401).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RefreshOutcome {
    /// The store carries a fresh bundle (just rotated here, or already
    /// rotated by another caller under the lock): the caller RETRIES its
    /// request with `bundle.access`.
    Retry(TokenBundle),
    /// Store purged (`bad_refresh_token`, absent bundle) — reconnection.
    Reauthorize,
}

impl GithubAuth {
    /// A resolver over `store` (the binaries' OS keyring, the tests'
    /// memory — [`default_token_store`]).
    #[must_use]
    pub fn new(store: Arc<dyn TokenStore>) -> Self {
        Self {
            store,
            refresh_lock: Mutex::new(()),
        }
    }

    /// The underlying store (logout, device flow writes, tests).
    #[must_use]
    pub fn store(&self) -> &Arc<dyn TokenStore> {
        &self.store
    }

    /// The token ready for use: reads the bundle, refreshes when
    /// `expiresAt − 5 min` is reached (single-flight), writes the fresh
    /// bundle BEFORE returning the token. The purge (`legacy`, unknown `v`,
    /// `bad_refresh_token`) happens HERE.
    pub fn access_token(&self, oauth_base: &str, now_epoch: i64) -> Result<AccessToken, AuthError> {
        let _guard = self.lock()?;
        match load_bundle(&*self.store)? {
            BundleRead::Absent => Ok(AccessToken::Absent),
            BundleRead::LegacyRemoved => Ok(AccessToken::LegacyRemoved),
            BundleRead::UnknownVersion => Ok(AccessToken::Reauthorize),
            BundleRead::Bundle(bundle) if !bundle.needs_refresh(now_epoch) => {
                Ok(AccessToken::Token {
                    access: bundle.access,
                    login: bundle.login,
                })
            }
            BundleRead::Bundle(_) => match self.refresh_locked(oauth_base, now_epoch)? {
                RefreshOutcome::Retry(bundle) => Ok(AccessToken::Token {
                    access: bundle.access,
                    login: bundle.login,
                }),
                RefreshOutcome::Reauthorize => Ok(AccessToken::Reauthorize),
            },
        }
    }

    /// The REACTIVE refresh (after a 401 from `api.github.com`): re-reads the
    /// store UNDER THE LOCK — another caller may have already rotated the
    /// pair while the 401 was going out with the old token. Returns
    /// [`RefreshOutcome::Retry`] with the fresh bundle (rotated or already
    /// present), [`RefreshOutcome::Reauthorize`] when reconnection is the
    /// only way out. NO automatic retry is armed here.
    pub fn refresh_now(
        &self,
        oauth_base: &str,
        now_epoch: i64,
    ) -> Result<RefreshOutcome, AuthError> {
        let _guard = self.lock()?;
        match load_bundle(&*self.store)? {
            // Purged meanwhile (concurrent logout, purge already done):
            // reconnection is the answer — not a transport error.
            BundleRead::Absent | BundleRead::LegacyRemoved | BundleRead::UnknownVersion => {
                Ok(RefreshOutcome::Reauthorize)
            }
            BundleRead::Bundle(bundle) if !bundle.needs_refresh(now_epoch) => {
                // Already fresh (another caller rotated under the lock
                // while OUR 401 was going out with the old token):
                // retrying with the current token is enough, no POST.
                Ok(RefreshOutcome::Retry(bundle))
            }
            BundleRead::Bundle(_) => self.refresh_locked(oauth_base, now_epoch),
        }
    }

    /// The refresh POST + atomic rotation (the lock is ALREADY held
    /// by [`GithubAuth::access_token`] or [`GithubAuth::refresh_now`]):
    /// the new bundle is written to the keyring BEFORE the function
    /// returns — so before any call goes out again with a token
    /// (the `ghr_` use invalidated the old WHOLE pair).
    fn refresh_locked(
        &self,
        oauth_base: &str,
        now_epoch: i64,
    ) -> Result<RefreshOutcome, AuthError> {
        let bundle = match load_bundle(&*self.store)? {
            BundleRead::Bundle(bundle) => bundle,
            // Purged meanwhile (concurrency): reconnection.
            _ => return Ok(RefreshOutcome::Reauthorize),
        };
        let client = DeviceFlowClient::new(oauth_base);
        match client.refresh(&bundle.refresh)? {
            TokenPoll::Authorized { grant } => {
                let renewed = TokenBundle::from_grant(grant, bundle.login, now_epoch);
                // ATOMIC ROTATION: write BEFORE any use (the
                // old pair is already invalidated on GitHub's side).
                store_bundle(&*self.store, &renewed)?;
                Ok(RefreshOutcome::Retry(renewed))
            }
            TokenPoll::Other(code)
                if code == "bad_refresh_token"
                    || code == "incorrect_client_credentials"
                    || code == "invalid_client" =>
            {
                // Session over (six months without use, revocation), OR
                // the bundle was issued by a PREVIOUS App registration
                // (`incorrect_client_credentials` / `invalid_client`):
                // exactly the same outcome — purge + reconnection signal,
                // NO retry armed (SPEC-064 contract 7).
                purge_bundle(&*self.store)?;
                Ok(RefreshOutcome::Reauthorize)
            }
            TokenPoll::Other(code) => Err(AuthError::Refresh(code)),
            TokenPoll::Pending | TokenPoll::SlowDown { .. } => Err(AuthError::Protocol(
                "unexpected authorization_pending on a refresh grant".to_string(),
            )),
            TokenPoll::Expired => Err(AuthError::Protocol("expired_token".to_string())),
            TokenPoll::Denied => Err(AuthError::Protocol("access_denied".to_string())),
        }
    }

    /// The single-flight lock. A poisoned lock (panic of a holder)
    /// is an explicit error — never silence.
    fn lock(&self) -> Result<std::sync::MutexGuard<'_, ()>, AuthError> {
        self.refresh_lock
            .lock()
            .map_err(|_| AuthError::Keyring("refresh lock poisoned".to_string()))
    }
}

// ---------------------------------------------------------------------------
// Device flow: HTTP client + state machine
// ---------------------------------------------------------------------------

/// The success response of `POST {base}/login/oauth/access_token` (device
/// flow OR refresh): `access_token` `ghu_` (docs: `expires_in`
/// always 28800), `refresh_token` `ghr_` (`refresh_token_expires_in`
/// always 15897600), `scope: ""` for a GitHub App (the permissions
/// come from the App registration, not from scopes).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TokenGrant {
    /// The `ghu_…` user access token — destined ONLY for the
    /// [`TokenStore`] (never logged, never returned by the API).
    pub access_token: String,
    /// Lifetime of the `access_token` (seconds, docs: 28800).
    pub expires_in: u64,
    /// The `ghr_…` refresh token (single-use rotation).
    pub refresh_token: String,
    /// Lifetime of the `refresh_token` (seconds, docs: 15897600).
    pub refresh_token_expires_in: u64,
    /// The returned scopes (`""` for a GitHub App — the UI does not display
    /// it; `None` if absent or empty).
    pub scope: Option<String>,
}

/// A poll step returned by [`DeviceFlowClient::poll`] or
/// [`DeviceFlowClient::refresh`] — GitHub's RAW shape; the state
/// machine ([`DeviceFlowSession::apply`]) translates it into a decision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TokenPoll {
    /// `access_token` received (the [`TokenGrant`] carries the whole pair).
    Authorized {
        /// The `ghu_`/`ghr_` pair received.
        grant: TokenGrant,
    },
    /// `authorization_pending` — the user has not validated yet.
    Pending,
    /// `slow_down` — the interval suggested by GitHub when present;
    /// the session adds [`SLOW_DOWN_EXTRA_SECS`] to it anyway
    /// (cumulative).
    SlowDown {
        /// The response's `interval`, when carried.
        interval: Option<u64>,
    },
    /// `expired_token` — the `device_code` expired, start a flow again.
    Expired,
    /// `access_denied` — the user cancelled.
    Denied,
    /// Any other protocol `error` (`device_flow_disabled`,
    /// `incorrect_client_credentials`, `bad_refresh_token`…) — the code
    /// is quoted as is.
    Other(String),
}

/// An in-progress device flow — LIVE memory only (the API's session
/// state touches neither the database nor disk; the `device_code` is
/// ephemeral and non-secret).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceFlowSession {
    /// The device code (40 characters) sent to the poll.
    pub device_code: String,
    /// The displayed user code (UI + CLI).
    pub user_code: String,
    /// The displayed verification URL (UI + CLI).
    pub verification_uri: String,
    /// Current interval between two polls (seconds) — `slow_down` grows
    /// it cumulatively.
    pub interval: u64,
    /// Epoch deadline (seconds): `start + expires_in`; past it, the
    /// flow is abandoned with the "expired" message (no further
    /// poll, no partial keyring entry).
    pub deadline_epoch: i64,
    /// Returned scopes (filled at authorization — `""` for a GitHub
    /// App, then absent from the display).
    pub scope: Option<String>,
}

impl DeviceFlowSession {
    /// Session built from a start response, at epoch `now_epoch`. The
    /// `device_code` stays server-side (or CLI-side) — it is NEVER
    /// returned to the UI.
    #[must_use]
    pub fn new(start: DeviceFlowStart, now_epoch: i64) -> Self {
        Self {
            device_code: start.device_code,
            user_code: start.user_code,
            verification_uri: start.verification_uri,
            interval: if start.interval == 0 {
                DEFAULT_POLL_INTERVAL_SECS
            } else {
                start.interval
            },
            deadline_epoch: now_epoch
                .saturating_add(i64::try_from(start.expires_in).unwrap_or(i64::MAX)),
            scope: None,
        }
    }

    /// Has the `device_code` expired at `now_epoch`?
    #[must_use]
    pub fn expired_at(&self, now_epoch: i64) -> bool {
        now_epoch >= self.deadline_epoch
    }

    /// Translates a poll step into a decision, UPDATING the
    /// session (cumulative interval on `slow_down`). The
    /// [`SessionPoll::Authorized`] decision carries the received pair: the caller
    /// reads the login (`GET /user`) THEN writes the bundle to the
    /// [`TokenStore`] (failure = explicit error).
    pub fn apply(&mut self, poll: TokenPoll) -> SessionPoll {
        match poll {
            TokenPoll::Authorized { grant } => {
                // scope "" (GitHub App): nothing to display.
                self.scope = grant.scope.clone().filter(|scope| !scope.is_empty());
                SessionPoll::Authorized { grant }
            }
            TokenPoll::Pending => SessionPoll::Pending {
                interval: self.interval,
            },
            TokenPoll::SlowDown { interval } => {
                // RFC 8628 §3.5: +5 s CUMULATIVE on each slow_down; the
                // value suggested by GitHub can only confirm
                // (never reduce) the current interval.
                self.interval = self.interval.saturating_add(SLOW_DOWN_EXTRA_SECS);
                if let Some(suggested) = interval.filter(|value| *value > 0) {
                    self.interval = self.interval.max(suggested);
                }
                SessionPoll::Pending {
                    interval: self.interval,
                }
            }
            TokenPoll::Expired => SessionPoll::Expired,
            TokenPoll::Denied => SessionPoll::Denied,
            TokenPoll::Other(code) => SessionPoll::Error(code),
        }
    }
}

/// The decision produced by [`DeviceFlowSession::apply`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionPoll {
    /// Continue — re-poll after `interval` seconds.
    Pending {
        /// The current interval (seconds).
        interval: u64,
    },
    /// Authorized: the received pair is to be written to the [`TokenStore`] (after
    /// reading the login), the flow is over.
    Authorized {
        /// The `ghu_`/`ghr_` pair (single use: the keyring call).
        grant: TokenGrant,
    },
    /// `expired_token` received — the flow is over, start again.
    Expired,
    /// `access_denied` — the user refused, the flow is over.
    Denied,
    /// Protocol error — the flow is over, the code is quoted.
    Error(String),
}

/// HTTP client of the device flow AND the refresh (ureq, blocking — same style
/// as [`crate::sources::github::GithubApi`]). The request fields
/// are EXACTLY the GitHub docs' ones: `client_id` + `scope` at start;
/// `client_id` + `device_code` + `grant_type` at poll; `client_id` +
/// `grant_type=refresh_token` + `refresh_token` at refresh. No client
/// secret (the docs exempt `client_secret` from BOTH the exchange and the refresh
/// of a token coming from the device flow).
pub struct DeviceFlowClient {
    agent: ureq::Agent,
    base_url: String,
}

impl DeviceFlowClient {
    /// A client targeting `base_url` (production: `https://github.com`,
    /// setting `github_oauth_base`; tests: local HTTP stub).
    #[must_use]
    pub fn new(base_url: impl Into<String>) -> Self {
        let config = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(NETWORK_TIMEOUT))
            .build();
        Self {
            agent: ureq::Agent::new_with_config(config),
            base_url: base_url.into().trim_end_matches('/').to_string(),
        }
    }

    /// Step [1] of the device flow: `POST /login/device/code`. Non-200
    /// HTTP errors are [`AuthError::Network`] (the message quotes the
    /// status, never a body that could echo values).
    pub fn start(&self) -> Result<DeviceFlowStart, AuthError> {
        let url = format!("{}/login/device/code", self.base_url);
        let body = serde_json::json!({
            "client_id": NEXUS_CLIENT_ID,
            "scope": GITHUB_SCOPE,
        });
        let json = self.post_json(&url, &body)?;
        Ok(DeviceFlowStart {
            device_code: string_field(&json, "device_code")?,
            user_code: string_field(&json, "user_code")?,
            verification_uri: string_field(&json, "verification_uri")?,
            expires_in: json
                .get("expires_in")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(DEFAULT_DEVICE_CODE_TTL_SECS),
            interval: json
                .get("interval")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(DEFAULT_POLL_INTERVAL_SECS),
        })
    }

    /// Step [3]: `POST /login/oauth/access_token` (one poll = one
    /// request; WAITING for `interval` belongs to the caller, before
    /// each call — never a burst). WITHOUT `client_secret` (docs:
    /// "Required unless the user access token was generated using the
    /// device flow").
    pub fn poll(&self, device_code: &str) -> Result<TokenPoll, AuthError> {
        let url = format!("{}/login/oauth/access_token", self.base_url);
        let body = serde_json::json!({
            "client_id": NEXUS_CLIENT_ID,
            "device_code": device_code,
            "grant_type": DEVICE_GRANT_TYPE,
        });
        let json = self.post_json(&url, &body)?;
        Self::parse_token_response(json)
    }

    /// The refresh: `POST /login/oauth/access_token` with
    /// `grant_type=refresh_token` — WITHOUT `client_secret` (same docs
    /// exemption as the exchange, the pair coming from the device flow). Single-use
    /// rotation: the response carries a COMPLETELY fresh pair and
    /// the old pair is dead from the response on.
    pub fn refresh(&self, refresh_token: &str) -> Result<TokenPoll, AuthError> {
        let url = format!("{}/login/oauth/access_token", self.base_url);
        let body = serde_json::json!({
            "client_id": NEXUS_CLIENT_ID,
            "grant_type": REFRESH_GRANT_TYPE,
            "refresh_token": refresh_token,
        });
        let json = self.post_json(&url, &body)?;
        Self::parse_token_response(json)
    }

    /// The common exchange/refresh decoding: success = `access_token`
    /// present (the whole pair arrives with it: `expires_in`,
    /// `refresh_token`, `refresh_token_expires_in`, `scope` — docs
    /// defaults applied when absent); otherwise `error` is a protocol
    /// code.
    fn parse_token_response(json: serde_json::Value) -> Result<TokenPoll, AuthError> {
        if let Some(token) = json.get("access_token").and_then(serde_json::Value::as_str) {
            return Ok(TokenPoll::Authorized {
                grant: TokenGrant {
                    access_token: token.to_string(),
                    expires_in: json
                        .get("expires_in")
                        .and_then(serde_json::Value::as_u64)
                        .unwrap_or(ACCESS_TTL_SECS_DEFAULT),
                    refresh_token: json
                        .get("refresh_token")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or_default()
                        .to_string(),
                    refresh_token_expires_in: json
                        .get("refresh_token_expires_in")
                        .and_then(serde_json::Value::as_u64)
                        .unwrap_or(REFRESH_TTL_SECS_DEFAULT),
                    scope: json
                        .get("scope")
                        .and_then(serde_json::Value::as_str)
                        .filter(|scope| !scope.is_empty())
                        .map(str::to_string),
                },
            });
        }
        let Some(error) = json.get("error").and_then(serde_json::Value::as_str) else {
            return Err(AuthError::Network(
                "unexpected response (neither access_token nor error)".to_string(),
            ));
        };
        match error {
            "authorization_pending" => Ok(TokenPoll::Pending),
            "slow_down" => Ok(TokenPoll::SlowDown {
                interval: json.get("interval").and_then(serde_json::Value::as_u64),
            }),
            // The docs name the code `expired_token` ("If the device
            // code expired, then you will see the `token_expired` error"
            // — the code table is authoritative: `expired_token`).
            "expired_token" => Ok(TokenPoll::Expired),
            "access_denied" => Ok(TokenPoll::Denied),
            other => Ok(TokenPoll::Other(other.to_string())),
        }
    }

    /// JSON POST + JSON response parse (Accept: application/json —
    /// otherwise GitHub answers in URL-encoded form, doc "You can also
    /// receive the response in different formats").
    fn post_json(
        &self,
        url: &str,
        body: &serde_json::Value,
    ) -> Result<serde_json::Value, AuthError> {
        let mut response = match self
            .agent
            .post(url)
            .header("User-Agent", crate::NAME)
            .header("Accept", "application/json")
            .send_json(body)
        {
            Ok(response) => response,
            Err(error) => return Err(network_error(&error)),
        };
        let status = response.status().as_u16();
        let text = match response.body_mut().read_to_string() {
            Ok(text) => text,
            Err(error) => return Err(AuthError::Network(error.to_string())),
        };
        if !(200..300).contains(&status) {
            // The body is NOT reused (it would echo submitted
            // values): the status alone qualifies the failure.
            return Err(AuthError::Network(format!("http {status}")));
        }
        serde_json::from_str(&text)
            .map_err(|error| AuthError::Network(format!("unexpected response: {error}")))
    }
}

/// The response of `POST {base}/login/device/code` (required fields of the
/// GitHub docs; `verification_uri_expires_in` is ignored — the UI simply
/// displays the link and the code). `device_code` is NOT a secret:
/// the poll needs it, but it must not be returned to the UI
/// (the API's display DTO omits it — it lives in the server session).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceFlowStart {
    /// The device code (40 characters) to send back to the poll.
    pub device_code: String,
    /// Code for the user to type (8 characters, central dash).
    pub user_code: String,
    /// URL where the code is typed (`https://github.com/login/device`) —
    /// displayed as a CLICKABLE LINK, never opened automatically.
    pub verification_uri: String,
    /// Lifetime of the `device_code`/`user_code` (seconds, default 900).
    pub expires_in: u64,
    /// Minimal interval between two polls (seconds, default 5).
    pub interval: u64,
}

fn string_field(json: &serde_json::Value, key: &str) -> Result<String, AuthError> {
    json.get(key)
        .and_then(serde_json::Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| AuthError::Network(format!("unexpected response (missing {key:?})")))
}

/// Any transport error is a network failure — filtered detail (same
/// convention as SPEC-008).
fn network_error(error: &ureq::Error) -> AuthError {
    let detail = match error {
        ureq::Error::Timeout(_) => "timeout (30s)".to_string(),
        ureq::Error::HostNotFound => "host not found".to_string(),
        ureq::Error::StatusCode(code) => format!("http {code}"),
        other => other.to_string(),
    };
    AuthError::Network(detail)
}

// ---------------------------------------------------------------------------
// Token injection into the git process (SPEC-008: GIT_CONFIG_*)
// ---------------------------------------------------------------------------

/// The token's `Authorization` header: `Basic base64(x-access-token:<token>)`
/// (SPEC-008: the git process authenticates as `x-access-token`).
#[must_use]
pub fn basic_auth_value(token: &str) -> String {
    format!(
        "Basic {}",
        base64_encode(format!("x-access-token:{token}").as_bytes())
    )
}

/// A credential's scope: the ORIGIN of the exact URL passed to git —
/// `scheme://host[:port]`, without a trailing slash (SPEC-009: the scope must
/// match what git actually opens, including for a local test
/// server `http://127.0.0.1:<port>`). A URL without an authority
/// (`file:///path/…`) has no origin: the caller falls back to
/// the full URL (the file transport ignores the HTTP header — the scope
/// has no effect there, it stays harmless).
#[must_use]
pub fn credential_origin(remote_url: &str) -> Option<&str> {
    let (scheme, rest) = remote_url.split_once("://")?;
    // SPEC-063: the file scheme has NO origin — its scope is the FULL
    // URL (the caller's fallback; the file transport ignores the
    // header, so the scope stays harmless there). A windows-local base
    // carries BACKSLASHES that an authority split on '/' would
    // otherwise misread: the scope narrowed to the base directory
    // (wider than the repo — the credential header offered to every
    // repo under it) or to the drive (`file://C:` — narrower, breaking
    // the credential). Both break the exact-scope property.
    if scheme == "file" {
        return None;
    }
    let authority = rest.split('/').next().unwrap_or_default();
    if authority.is_empty() {
        return None;
    }
    Some(&remote_url[..scheme.len() + 3 + authority.len()])
}

/// The environment variables carrying the credential TO THE GIT PROCESS
/// ONLY (SPEC-008/014: "never in `argv`, never in the remote
/// URL, never written to a persisted git config nor to the logs"):
///
/// - `GIT_CONFIG_COUNT=1`;
/// - `GIT_CONFIG_KEY_0=http.<base>/.extraheader` — the scope is the EXACT
///   base targeted by git (normalized: scheme + host + port, no trailing
///   slash). Production: `https://github.com` →
///   `http.https://github.com/.extraheader` (the historical SPEC-008 key);
///   local test: `http.http://127.0.0.1:<port>/.extraheader` — a local test
///   server can thus OBSERVE the header;
/// - `GIT_CONFIG_VALUE_0=Authorization: Basic base64(x-access-token:<token>)`.
///
/// These variables live for the duration of the git call (child process
/// memory); the token value never goes through argv nor a
/// config file (git reads `GIT_CONFIG_*` in memory, `GIT_CONFIG_GLOBAL=/dev/null`
/// being imposed elsewhere — SPEC-014). NB: git applies an
/// `http.<url>.extraheader` PROACTIVELY — the header goes out on the
/// FIRST request, without a 401 round-trip (verified experimentally,
/// test `credential_http_handshake`).
#[must_use]
pub fn credential_env(token: &str, base: &str) -> Vec<(String, String)> {
    let base = base.trim_end_matches('/');
    vec![
        ("GIT_CONFIG_COUNT".to_string(), "1".to_string()),
        (
            "GIT_CONFIG_KEY_0".to_string(),
            format!("http.{base}/.extraheader"),
        ),
        (
            "GIT_CONFIG_VALUE_0".to_string(),
            format!("Authorization: {}", basic_auth_value(token)),
        ),
    ]
}

/// Standard base64 (RFC 4648, alphabet `A–Z a–z 0–9 + /`, padding `=`) —
/// hand-written to avoid a dependency for ~20 lines: the input
/// is an HTTP header, the encoder must be exact and nothing else.
#[must_use]
pub fn base64_encode(data: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = chunk.get(1).map_or(0, |b| u32::from(*b));
        let b2 = chunk.get(2).map_or(0, |b| u32::from(*b));
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(char::from(ALPHABET[(triple >> 18) as usize & 0x3F]));
        out.push(char::from(ALPHABET[(triple >> 12) as usize & 0x3F]));
        out.push(if chunk.len() > 1 {
            char::from(ALPHABET[(triple >> 6) as usize & 0x3F])
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            char::from(ALPHABET[triple as usize & 0x3F])
        } else {
            '='
        });
    }
    out
}

// ---------------------------------------------------------------------------
// Tests — local HTTP stub (no network), pure state machine, base64
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    // -- base64 (RFC 4648 §10 vectors) --------------------------------------

    #[test]
    fn base64_matches_rfc4648_vectors() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
        assert_eq!(base64_encode(b"foob"), "Zm9vYg==");
        assert_eq!(base64_encode(b"fooba"), "Zm9vYmE=");
        assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn basic_auth_value_is_the_spec_header() {
        // base64("x-access-token:t0k3n") verified by independent decoding.
        let value = basic_auth_value("t0k3n");
        assert!(value.starts_with("Basic "));
        let decoded = decode_ascii_base64(value.trim_start_matches("Basic "));
        assert_eq!(decoded, "x-access-token:t0k3n");
    }

    /// Minimal test decoder (standard alphabet) — independent of
    /// the encoder so the test means something.
    fn decode_ascii_base64(text: &str) -> String {
        let alphabet = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut bits: Vec<u32> = Vec::new();
        for byte in text.trim_end_matches('=').bytes() {
            let index = alphabet
                .iter()
                .position(|candidate| *candidate == byte)
                .expect("base64 character");
            let index = u32::try_from(index).expect("index < 64");
            bits.extend([
                (index >> 5) & 1,
                (index >> 4) & 1,
                (index >> 3) & 1,
                (index >> 2) & 1,
                (index >> 1) & 1,
                index & 1,
            ]);
        }
        bits.chunks(8)
            // Only the COMPLETE bytes are decoded: the padding
            // bits of the last base64 character are ignored.
            .filter(|byte_bits| byte_bits.len() == 8)
            .map(|byte_bits| {
                let value = byte_bits.iter().fold(0_u32, |acc, bit| (acc << 1) | *bit);
                u8::try_from(value).unwrap_or(b'?')
            })
            .fold(String::new(), |mut acc, byte| {
                acc.push(char::from(byte));
                acc
            })
    }

    #[test]
    fn credential_env_shape_matches_spec008() {
        // Production base: the historical SPEC-008 key is kept.
        let env = credential_env("s3cr3t", "https://github.com");
        assert_eq!(env.len(), 3);
        assert_eq!(env[0], ("GIT_CONFIG_COUNT".to_string(), "1".to_string()));
        assert_eq!(
            env[1].0, "GIT_CONFIG_KEY_0",
            "exact extraheader key (SPEC-008)"
        );
        assert_eq!(env[1].1, "http.https://github.com/.extraheader");
        assert!(env[2].0 == "GIT_CONFIG_VALUE_0");
        assert!(
            env[2].1.starts_with("Authorization: Basic "),
            "Basic header (SPEC-008)"
        );
        // The token never appears in clear text in the value: only its
        // base64 form in the header is there.
        assert!(!env[2].1.contains("s3cr3t"));
        let decoded = decode_ascii_base64(env[2].1.trim_start_matches("Authorization: Basic "));
        assert_eq!(decoded, "x-access-token:s3cr3t");
    }

    #[test]
    fn credential_env_scope_follows_the_actual_base() {
        // Normalized base (trailing slash absorbed) and local TEST base:
        // a local server can observe the header (proof
        // `credential_http_handshake`).
        let env = credential_env("t", "https://github.com/");
        assert_eq!(
            env[1].1, "http.https://github.com/.extraheader",
            "trailing slash normalized"
        );
        let env = credential_env("t", "http://127.0.0.1:37281");
        assert_eq!(
            env[1].1, "http.http://127.0.0.1:37281/.extraheader",
            "local scope: exact scheme + host + port"
        );
    }

    #[test]
    fn credential_origin_extracts_scheme_host_port() {
        assert_eq!(
            credential_origin("https://github.com/ada/katana.git"),
            Some("https://github.com")
        );
        assert_eq!(
            credential_origin("http://127.0.0.1:37281/ada/katana.git"),
            Some("http://127.0.0.1:37281")
        );
        assert_eq!(
            credential_origin("https://github.com:8443/ada/katana.git"),
            Some("https://github.com:8443")
        );
        // URL without authority (file transport: the header is ignored
        // there).
        assert_eq!(credential_origin("file:///tmp/up/ada/katana.git"), None);
        // SPEC-063: the file scheme has NO origin even with a
        // windows-local base — backslashes (or a drive letter after
        // `file://`) must never become an URL authority: the scope
        // falls back to the FULL URL (exactly one repo, never a wider
        // prefix).
        assert_eq!(credential_origin("file://C:/base/ada/katana.git"), None);
        assert_eq!(credential_origin("file:///C:/base/ada/katana.git"), None);
        assert_eq!(
            credential_origin("file://C:\\base\\upstream\\ada\\katana.git"),
            None
        );
    }

    // -- In-memory store (trait) --------------------------------------------

    #[test]
    fn memory_store_round_trip_and_logout() {
        let store = MemoryTokenStore::new();
        assert_eq!(store.get().unwrap(), None);
        assert!(!store.present().unwrap());
        store.set("abc").unwrap();
        assert!(store.present().unwrap());
        assert_eq!(store.get().unwrap().as_deref(), Some("abc"));
        store.delete().unwrap();
        assert_eq!(store.get().unwrap(), None);
        // Idempotent logout.
        store.delete().unwrap();
        assert!(!store.present().unwrap());
    }

    // -- Versioned bundle ----------------------------------------------------

    /// The test couple: `ghu_`/`ghr_` + adjustable TTL (0 = expired).
    fn make_grant(access: &str, refresh: &str, expires_in: u64) -> TokenGrant {
        TokenGrant {
            access_token: access.to_string(),
            expires_in,
            refresh_token: refresh.to_string(),
            refresh_token_expires_in: REFRESH_TTL_SECS_DEFAULT,
            scope: None,
        }
    }

    /// A bundle stored in the store: ghu_1/ghr_1, expired an hour ago
    /// (the proactive refresh triggers on any call).
    fn stale_bundle() -> TokenBundle {
        let mut bundle = TokenBundle::from_grant(
            make_grant(
                "ghu_test111111111111111111111111",
                "ghr_test111111111111111111111111",
                3_600,
            ),
            "n3xusforge".to_string(),
            1_000,
        );
        // Expired: expiresAt = epoch 1_001 → any `now >= 701` triggers.
        bundle.expires_at = rfc3339(1_001);
        bundle
    }

    fn stored_bundle(store: &MemoryTokenStore) -> TokenBundle {
        let raw = store.get().expect("keyring ok").expect("bundle present");
        TokenBundle::parse(&raw).expect("valid bundle")
    }

    #[test]
    fn bundle_serializes_the_exact_five_keys() {
        let bundle = TokenBundle::from_grant(
            make_grant("ghu_a", "ghr_a", 2_880),
            "n3xusforge".to_string(),
            1_000,
        );
        let json = bundle.serialize();
        let value: serde_json::Value = serde_json::from_str(&json).expect("JSON");
        let mut keys: Vec<&str> = value
            .as_object()
            .expect("object")
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            vec!["access", "expiresAt", "login", "refresh", "v"],
            "exactly the five keys of the SPEC-022 Contract: {json}"
        );
        assert_eq!(value["v"], 1);
        assert_eq!(value["login"], "n3xusforge");
        // RFC 3339 in seconds, Z form — received 1000 + 2880 s = epoch
        // 3880.
        assert_eq!(value["expiresAt"], "1970-01-01T01:04:40Z");
        assert!(value["expiresAt"].as_str().unwrap().ends_with('Z'));
        assert!(!value["expiresAt"].as_str().unwrap().contains('.'));
    }

    #[test]
    fn legacy_raw_token_is_detected_and_purged_on_load() {
        let store = MemoryTokenStore::new();
        // The old OAuth token of SPEC-009: raw value, non-JSON.
        store.set("gho_legacy0000000000000000000000000").unwrap();
        assert_eq!(
            load_bundle(&store).expect("read"),
            BundleRead::LegacyRemoved
        );
        // Purged at first start (no re-read will ever see it again).
        assert_eq!(store.get().unwrap(), None, "the old token is deleted");
        assert_eq!(load_bundle(&store).unwrap(), BundleRead::Absent);
    }

    #[test]
    fn unknown_version_is_purged_forward_compat() {
        let store = MemoryTokenStore::new();
        store.set(r#"{"v":99,"access":"ghu_x","refresh":"ghr_x","expiresAt":"2026-01-01T00:00:00Z","login":"x"}"#)
            .unwrap();
        assert_eq!(
            load_bundle(&store).expect("read"),
            BundleRead::UnknownVersion,
            "an unknown v counts as an absent bundle (purge + reconnection)"
        );
        assert_eq!(store.get().unwrap(), None);
        // A JSON of another shape: same treatment.
        store.set(r#"{"hello":"world"}"#).unwrap();
        assert_eq!(load_bundle(&store).unwrap(), BundleRead::UnknownVersion);
        assert_eq!(store.get().unwrap(), None);
    }

    #[test]
    fn needs_refresh_fires_five_minutes_before_expiry() {
        let mut bundle = TokenBundle::from_grant(
            make_grant("ghu_a", "ghr_a", 2_880),
            "n3xusforge".to_string(),
            10_000,
        );
        // expiresAt = 12_880: the refresh triggers at 12_580 (−5 min).
        assert!(!bundle.needs_refresh(12_579), "still fresh at −5 min − 1 s");
        assert!(
            bundle.needs_refresh(12_580),
            "triggered at expiresAt − 5 min"
        );
        assert!(bundle.needs_refresh(12_879), "triggered at expiresAt − 1 s");
        assert!(bundle.needs_refresh(12_880), "triggered at expiresAt");
        // Unreadable date: the refresh is the safe path.
        bundle.expires_at = "not-a-date".to_string();
        assert!(bundle.needs_refresh(0), "unreadable expiresAt → refresh");
    }

    // -- State machine (cumulative intervals, expiry) ------------------------

    fn session(interval: u64, ttl: i64, now: i64) -> DeviceFlowSession {
        DeviceFlowSession::new(
            DeviceFlowStart {
                device_code: "device_code_value".to_string(),
                user_code: "WDJB-MJHT".to_string(),
                verification_uri: "https://github.com/login/device".to_string(),
                expires_in: u64::try_from(ttl).unwrap_or(900),
                interval,
            },
            now,
        )
    }

    #[test]
    fn slow_down_increases_interval_cumulatively() {
        let mut flow = session(5, 900, 0);
        assert_eq!(
            flow.apply(TokenPoll::SlowDown { interval: None }),
            SessionPoll::Pending { interval: 10 },
            "+5 s at the first slow_down"
        );
        assert_eq!(
            flow.apply(TokenPoll::SlowDown { interval: None }),
            SessionPoll::Pending { interval: 15 },
            "+5 s CUMULATED at the second slow_down"
        );
        // The interval suggested by GitHub can never shorten it.
        assert_eq!(
            flow.apply(TokenPoll::SlowDown { interval: Some(12) }),
            SessionPoll::Pending { interval: 20 },
            "suggestion ≥ current only"
        );
        assert_eq!(
            flow.apply(TokenPoll::SlowDown { interval: Some(99) }),
            SessionPoll::Pending { interval: 99 },
            "larger suggestion kept"
        );
    }

    #[test]
    fn pending_keeps_interval_authorized_carries_scope() {
        let mut flow = session(5, 900, 0);
        assert_eq!(
            flow.apply(TokenPoll::Pending),
            SessionPoll::Pending { interval: 5 }
        );
        let grant = make_grant(
            "ghu_test111111111111111111111111",
            "ghr_test111111111111111111111111",
            2_880,
        );
        assert_eq!(
            flow.apply(TokenPoll::Authorized {
                grant: grant.clone(),
            }),
            SessionPoll::Authorized { grant }
        );
        // scope "" (GitHub App) → None (nothing to display).
        let mut flow = session(5, 900, 0);
        let app_grant = TokenGrant {
            scope: Some(String::new()),
            ..make_grant("ghu_b", "ghr_b", 2_880)
        };
        assert!(matches!(
            flow.apply(TokenPoll::Authorized { grant: app_grant }),
            SessionPoll::Authorized { .. }
        ));
        assert_eq!(flow.scope, None, "empty scope → absent from the display");
    }

    #[test]
    fn expiry_at_deadline_blocks_further_polls() {
        let flow = session(5, 30, 1_000);
        assert!(!flow.expired_at(1_029), "before the deadline");
        assert!(flow.expired_at(1_030), "at the deadline (>=)");
        // A session built WITHOUT a TTL (expires_in = 0) is expired at
        // construction time — the docs default (900 s) is applied by
        // the CLIENT ([`DeviceFlowClient::start`], see the test
        // `start_defaults_per_docs_when_fields_are_absent`), the session
        // honors what it receives. The interval, for its part, falls
        // back to the docs default when it is 0.
        let flow = DeviceFlowSession::new(
            DeviceFlowStart {
                device_code: "d".to_string(),
                user_code: "WDJB-MJHT".to_string(),
                verification_uri: "https://github.com/login/device".to_string(),
                expires_in: 0,
                interval: 0,
            },
            0,
        );
        assert_eq!(flow.interval, DEFAULT_POLL_INTERVAL_SECS);
        assert!(flow.expired_at(0), "expires_in=0: immediate deadline");
    }

    #[test]
    fn terminal_polls_close_the_flow() {
        let mut flow = session(5, 900, 0);
        assert_eq!(flow.apply(TokenPoll::Expired), SessionPoll::Expired);
        let mut flow = session(5, 900, 0);
        assert_eq!(flow.apply(TokenPoll::Denied), SessionPoll::Denied);
        let mut flow = session(5, 900, 0);
        assert_eq!(
            flow.apply(TokenPoll::Other("device_flow_disabled".to_string())),
            SessionPoll::Error("device_flow_disabled".to_string())
        );
    }

    // -- Local HTTP stub: device flow + refresh (no network) ----------------

    struct StubState {
        /// Scripted responses of POST /login/oauth/access_token (pop
        /// front; empty = authorization_pending).
        script: Vec<String>,
        /// (method, path, body) of every received request.
        requests: Vec<(String, String, String)>,
    }

    struct Stub {
        base: String,
        shared: Arc<Mutex<StubState>>,
    }

    impl Stub {
        fn spawn() -> Self {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("stub bind");
            let base = format!("http://{}", listener.local_addr().expect("stub addr"));
            let shared = Arc::new(Mutex::new(StubState {
                script: Vec::new(),
                requests: Vec::new(),
            }));
            let shared_thread = Arc::clone(&shared);
            std::thread::spawn(move || {
                for stream in listener.incoming() {
                    let Ok(mut stream) = stream else {
                        continue;
                    };
                    let response = {
                        let mut state = shared_thread.lock().expect("stub state");
                        let Some((method, path, body)) = read_request(&mut stream) else {
                            continue;
                        };
                        state.requests.push((method.clone(), path.clone(), body));
                        if path == "/login/device/code" {
                            r#"{"device_code":"dc_core00000000000000000000000000a","user_code":"WDJB-MJHT","verification_uri":"https://github.com/login/device","expires_in":900,"interval":5}"#.to_string()
                        } else if state.script.is_empty() {
                            r#"{"error":"authorization_pending"}"#.to_string()
                        } else {
                            state.script.remove(0)
                        }
                    };
                    let http = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}",
                        response.len()
                    );
                    use std::io::Write;
                    let _ = stream.write_all(http.as_bytes());
                    let _ = stream.flush();
                }
            });
            Stub { base, shared }
        }

        fn script(&self, responses: &[&str]) {
            self.shared.lock().expect("stub state").script = responses
                .iter()
                .map(|response| (*response).to_string())
                .collect();
        }

        fn requests(&self) -> Vec<(String, String, String)> {
            self.shared.lock().expect("stub state").requests.clone()
        }

        /// The (method, path) of the POSTs to the token endpoint.
        fn token_posts(&self) -> Vec<String> {
            self.requests()
                .into_iter()
                .filter(|(method, path, _)| method == "POST" && path == "/login/oauth/access_token")
                .map(|(_, _, body)| body)
                .collect()
        }
    }

    /// Reads ONE HTTP/1.1 request: (method, path, body per
    /// Content-Length).
    fn read_request(stream: &mut std::net::TcpStream) -> Option<(String, String, String)> {
        use std::io::Read;
        let mut buffer = Vec::new();
        let mut chunk = [0_u8; 1024];
        let header_end = loop {
            let read = stream.read(&mut chunk).ok()?;
            if read == 0 {
                return None;
            }
            buffer.extend_from_slice(&chunk[..read]);
            if let Some(position) = find_subslice(&buffer, b"\r\n\r\n") {
                break position + 4;
            }
            if buffer.len() > 64 * 1024 {
                return None;
            }
        };
        let text = String::from_utf8_lossy(&buffer[..header_end]);
        let mut lines = text.lines();
        let request_line = lines.next()?.to_string();
        let mut parts = request_line.split_whitespace();
        let method = parts.next()?.to_string();
        let path = parts.next()?.to_string();
        let mut content_length = 0_usize;
        for line in lines {
            if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                content_length = value.trim().parse().ok()?;
            }
        }
        while buffer.len() < header_end + content_length {
            let read = stream.read(&mut chunk).ok()?;
            if read == 0 {
                break;
            }
            buffer.extend_from_slice(&chunk[..read]);
        }
        let body = String::from_utf8_lossy(&buffer[header_end..]).to_string();
        Some((method, path, body))
    }

    fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
        haystack
            .windows(needle.len())
            .position(|window| window == needle)
    }

    fn auth_with(store: &Arc<MemoryTokenStore>) -> GithubAuth {
        GithubAuth::new(Arc::clone(store) as Arc<dyn TokenStore>)
    }

    /// The stub's refresh response: an ENTIRELY new couple.
    fn refresh_grant(access: &str, refresh: &str, expires_in: u64) -> String {
        format!(
            r#"{{"access_token":"{access}","expires_in":{expires_in},"refresh_token":"{refresh}","refresh_token_expires_in":15897600,"scope":"","token_type":"bearer"}}"#
        )
    }

    // -- SPEC-022: the three named refresh tests -----------------------------

    #[test]
    fn refresh_rotation_persists_new_bundle_before_use() {
        let stub = Stub::spawn();
        let store = Arc::new(MemoryTokenStore::new());
        store.set(&stale_bundle().serialize()).unwrap();
        let auth = auth_with(&store);

        // [1] The proactive refresh: the new couple is WRITTEN TO THE
        // STORE before `access_token` returns — the caller can only
        // leave with the already-persisted token.
        stub.script(&[&refresh_grant(
            "ghu_rotated000000000000000000000a",
            "ghr_rotated000000000000000000000a",
            3_600,
        )]);
        let now = 2_000;
        let AccessToken::Token { access, login } = auth
            .access_token(&stub.base, now)
            .expect("proactive refresh")
        else {
            panic!("expected Token");
        };
        assert_eq!(access, "ghu_rotated000000000000000000000a");
        assert_eq!(login, "n3xusforge", "the bundle's login is kept");
        let persisted = stored_bundle(&store);
        assert_eq!(persisted.access, "ghu_rotated000000000000000000000a");
        assert_eq!(persisted.refresh, "ghr_rotated000000000000000000000a");
        assert_eq!(
            persisted.expires_epoch(),
            Some(now + 3_600),
            "expiresAt = received + expires_in"
        );

        // [2] The old couple is NEVER used again: the refresh POST
        // carried ghr_1 (the STALE one), and if a second refresh fires,
        // it carries ghr_2 (the NEW one, re-read from the store) —
        // never ghr_1.
        stub.script(&[&refresh_grant(
            "ghu_second00000000000000000000000a",
            "ghr_second00000000000000000000000a",
            3_600,
        )]);
        // ghu_2 expires at now+3600: let us force the refresh window by
        // advancing the clock past the margin.
        let later = now + 3_600;
        let AccessToken::Token { access, .. } = auth
            .access_token(&stub.base, later)
            .expect("second refresh")
        else {
            panic!("expected Token");
        };
        assert_eq!(access, "ghu_second00000000000000000000000a");

        let posts = stub.token_posts();
        assert_eq!(posts.len(), 2, "one POST per refresh exactly");
        let bodies: Vec<serde_json::Value> = posts
            .iter()
            .map(|body| serde_json::from_str(body).expect("JSON body of the POST"))
            .collect();
        for body in &bodies {
            assert_eq!(
                body["grant_type"], "refresh_token",
                "grant_type=refresh_token: {body}"
            );
            assert!(
                body.get("client_secret").is_none(),
                "no client_secret, ever (device flow exempt): {body}"
            );
        }
        assert_eq!(
            bodies[0]["refresh_token"], "ghr_test111111111111111111111111",
            "the first POST consumes the STALE ghr_"
        );
        assert_eq!(
            bodies[1]["refresh_token"], "ghr_rotated000000000000000000000a",
            "the second POST consumes the NEW ghr_ re-read from the store — the old couple is never used again"
        );
    }

    #[test]
    fn concurrent_refresh_single_flight() {
        let stub = Stub::spawn();
        let store = Arc::new(MemoryTokenStore::new());
        store.set(&stale_bundle().serialize()).unwrap();
        let auth = Arc::new(GithubAuth::new(Arc::clone(&store) as Arc<dyn TokenStore>));
        // ONE single refresh response: any second POST would fall on
        // `authorization_pending` → explicit error (and the test
        // would count > 1 POST).
        stub.script(&[&refresh_grant(
            "ghu_single00000000000000000000000a",
            "ghr_single00000000000000000000000a",
            3_600,
        )]);

        // N tasks refresh AT THE SAME TIME (lock released between the
        // spawns to maximize concurrency).
        let barrier = Arc::new(std::sync::Barrier::new(8));
        let mut handles = Vec::new();
        for _ in 0..8 {
            let auth = Arc::clone(&auth);
            let base = stub.base.clone();
            let barrier = Arc::clone(&barrier);
            handles.push(std::thread::spawn(move || {
                barrier.wait();
                auth.access_token(&base, 2_000)
            }));
        }
        for handle in handles {
            let AccessToken::Token { access, .. } = handle.join().expect("thread").expect("ok")
            else {
                panic!("expected Token for every caller");
            };
            assert_eq!(
                access, "ghu_single00000000000000000000000a",
                "all leave with the new bundle"
            );
        }
        // The stub saw only ONE refresh_token POST.
        assert_eq!(
            stub.token_posts().len(),
            1,
            "single-flight: a single refresh POST for N callers"
        );
    }

    #[test]
    fn bad_refresh_token_clears_and_signals_reconnect() {
        let stub = Stub::spawn();
        let store = Arc::new(MemoryTokenStore::new());
        store.set(&stale_bundle().serialize()).unwrap();
        let auth = auth_with(&store);
        stub.script(&[r#"{"error":"bad_refresh_token"}"#]);

        // The refresh answers bad_refresh_token: purge + Reauthorize.
        let outcome = auth
            .access_token(&stub.base, 2_000)
            .expect("no network error");
        assert_eq!(
            outcome,
            AccessToken::Reauthorize,
            "the github_reauthorize signal (reconnect card of the UI)"
        );
        assert_eq!(store.get().unwrap(), None, "store purged");
        assert_eq!(stub.token_posts().len(), 1, "a single POST, no loop");

        // No retry armed: the next call finds an empty store →
        // Absent (and does NOT go back to GitHub).
        assert_eq!(
            auth.access_token(&stub.base, 2_000).unwrap(),
            AccessToken::Absent
        );
        assert_eq!(stub.token_posts().len(), 1, "still a single POST");
    }

    // -- SPEC-064: the refresh tells the truth ------------------------------

    #[test]
    fn a_bundle_from_a_previous_app_registration_is_purged_like_a_session_end() {
        // Contract 7: `incorrect_client_credentials` and `invalid_client`
        // are handled EXACTLY like `bad_refresh_token` — purge + the
        // reauthorization signal, no retry armed.
        for code in ["incorrect_client_credentials", "invalid_client"] {
            let stub = Stub::spawn();
            let store = Arc::new(MemoryTokenStore::new());
            store.set(&stale_bundle().serialize()).unwrap();
            let auth = auth_with(&store);
            let body = format!(r#"{{"error":"{code}"}}"#);
            stub.script(&[body.as_str()]);

            assert_eq!(
                auth.access_token(&stub.base, 2_000)
                    .expect("no network error"),
                AccessToken::Reauthorize,
                "{code}: reauthorization, not an error"
            );
            assert_eq!(store.get().unwrap(), None, "{code}: the bundle is purged");
            assert_eq!(stub.token_posts().len(), 1, "{code}: one POST, no loop");
            assert_eq!(
                auth.access_token(&stub.base, 2_000).unwrap(),
                AccessToken::Absent,
                "{code}: the next call finds an empty store"
            );
            assert_eq!(stub.token_posts().len(), 1, "{code}: still one POST");
        }
    }

    #[test]
    fn any_other_refresh_code_is_a_refresh_error_never_a_device_flow_one() {
        // Contract 7: every other refresh code becomes
        // `AuthError::Refresh` (the API renders "github refresh rejected
        // the request: …"), and the store is NOT purged.
        let stub = Stub::spawn();
        let store = Arc::new(MemoryTokenStore::new());
        store.set(&stale_bundle().serialize()).unwrap();
        let auth = auth_with(&store);
        stub.script(&[r#"{"error":"server_error"}"#]);

        let error = auth
            .access_token(&stub.base, 2_000)
            .expect_err("a non-purged refresh code is an explicit error");
        assert!(
            matches!(&error, AuthError::Refresh(code) if code == "server_error"),
            "AuthError::Refresh(server_error): {error:?}"
        );
        assert!(
            error.to_string().contains("refresh"),
            "the refresh wording: {error}"
        );
        assert!(
            !error.to_string().contains("device flow"),
            "never the device-flow wording on a refresh: {error}"
        );
        assert!(
            store.get().unwrap().is_some(),
            "a non-purged code keeps the bundle"
        );
    }

    // -- credential_env: never the token in argv -----------------------------

    #[test]
    fn credential_env_never_puts_token_in_argv() {
        use nexus_git_shim as shim_crate;

        // A `git` shim that logs the argv THEN runs the real git:
        // the capture covers ANY argv the git process could see.
        // SPEC-063: the shim is the CROSS-PLATFORM FIXTURE BINARY
        // (nexus-git-shim — no shell script: Windows skipped it
        // entirely), copied under the platform git name; it logs argv
        // NUL-separated (the same byte format as the old script) and
        // runs the real git. Its config travels through the
        // environment (the log path + the real git, inherited by the
        // git process nexus spawns).
        let dir = tempfile::tempdir().unwrap();
        let argv_log = dir.path().join("argv.log");
        let argv_log = argv_log.to_string_lossy().to_string();
        // SPEC-063: the REAL git, resolved BEFORE the shim dir is
        // prepended to the child's PATH (the shim redirects to it —
        // never into itself). SPEC-063 (wave 18): the FIXTURE LIB's
        // PATH walk — the Unix `which` on the Windows runners is the
        // MSYS one (`/c/...` paths, unspawnable by Command:
        // ERROR_PATH_NOT_FOUND in the shim's re-spawn).
        let real_git = shim_crate::find_real_git();
        let shim_exe = dir
            .path()
            .join(format!("git{}", std::env::consts::EXE_SUFFIX));
        std::fs::copy(shim_crate::shim_bin_path(), &shim_exe)
            .expect("copy the git shim fixture binary");

        // The BUNDLE's token (ghu_ form of SPEC-022).
        let access = "ghu_argv0000000000000000000000000a";
        let env_pairs = credential_env(access, "https://github.com");
        let mut env: Vec<(&str, &str)> = GIT_SAFE_ENV_FOR_TESTS.to_vec();
        for (key, value) in &env_pairs {
            env.push((key.as_str(), value.as_str()));
        }
        let mut env_with_path: Vec<(&str, &str)> = env;
        // The shim at the head of PATH: it is THE one receiving the
        // call. SPEC-063: the platform separator (env::join_paths).
        let path_value = std::env::join_paths(std::iter::once(dir.path().to_path_buf()).chain(
            std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()),
        ))
        .expect("join PATH")
        .to_string_lossy()
        .to_string();
        env_with_path.push(("PATH", &path_value));
        env_with_path.push(("NEXUS_SHIM_ARGV_LOG", &argv_log));
        let real_git_str = real_git.to_string_lossy().to_string();
        env_with_path.push(("NEXUS_SHIM_REAL_GIT", &real_git_str));

        // git is invoked on a nonexistent file:// path: it fails
        // (no network, no request issued) BUT the shim has already
        // logged the full argv.
        let output = crate::git::run_with_env(
            dir.path(),
            &["ls-remote", "file:///definitely/absent/up.git"],
            std::time::Duration::from_secs(20),
            &env_with_path,
        );
        assert!(output.is_err(), "the absent repo fails (however it does)");
        let argv = std::fs::read_to_string(&argv_log).expect("the shim saw the call");
        assert!(
            argv.contains("ls-remote"),
            "the git process's argv was indeed captured: {argv}"
        );
        assert!(
            !argv.contains(access),
            "SPEC-022: 0 occurrences of the token in the git process's argv"
        );
        assert!(
            !argv.contains("GIT_CONFIG_VALUE_0"),
            "the credential's value is never a git argument"
        );
    }

    use crate::sources::github::GIT_SAFE_ENV as GIT_SAFE_ENV_FOR_TESTS;

    // -- keyring unavailable: explicit error, NO file ------------------------

    /// A [`TokenStore`] that fails like an absent OS keyring.
    struct FailingStore;

    impl TokenStore for FailingStore {
        fn get(&self) -> Result<Option<String>, AuthError> {
            Err(AuthError::Keyring(
                "The name org.freedesktop.secrets was not provided by any .service files"
                    .to_string(),
            ))
        }
        fn set(&self, _value: &str) -> Result<(), AuthError> {
            Err(AuthError::Keyring("bus unavailable".to_string()))
        }
        fn delete(&self) -> Result<(), AuthError> {
            Err(AuthError::Keyring("bus unavailable".to_string()))
        }
    }

    #[test]
    fn keyring_missing_is_an_error_not_a_file() {
        let watched = tempfile::tempdir().unwrap();
        let before = dir_snapshot(watched.path());
        let auth = GithubAuth::new(Arc::new(FailingStore));

        // Read: EXPLICIT error (never a misleading "absent").
        let error = auth
            .access_token("https://github.com", 1_000)
            .expect_err("dead keyring → error");
        assert!(
            matches!(error, AuthError::Keyring(_)),
            "explicit AuthError::Keyring, got {error:?}"
        );
        assert!(
            error.to_string().contains("org.freedesktop.secrets"),
            "the message carries the platform detail (never a token): {error}"
        );

        // Write (device flow succeeded but dead keyring): explicit
        // error too.
        let error = store_bundle(&FailingStore, &stale_bundle()).expect_err("write refused");
        assert!(matches!(error, AuthError::Keyring(_)));

        // NO file fallback: the watched directory received nothing.
        let after = dir_snapshot(watched.path());
        assert_eq!(before, after, "no file written (no fallback)");

        // Purge: the error also surfaces (honest logout).
        assert!(purge_bundle(&FailingStore).is_err());
    }

    /// The inventory (path + size) of every file under `root`.
    fn dir_snapshot(root: &std::path::Path) -> Vec<(String, u64)> {
        fn walk(dir: &std::path::Path, into: &mut Vec<(String, u64)>) {
            let Ok(entries) = std::fs::read_dir(dir) else {
                return;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    walk(&path, into);
                } else if let Ok(meta) = entry.metadata() {
                    into.push((path.display().to_string(), meta.len()));
                }
            }
        }
        let mut files = Vec::new();
        walk(root, &mut files);
        files.sort();
        files
    }
}
