//! Effective settings (`settings` KV, SPEC-005) and the GitHub subset
//! consumed by the SPEC-008 pipeline: disk quotas of the mirrors and the
//! URL bases. Defaults carry the spec values; a value
//! written to the database (PUT `/api/settings`, import, test) overrides
//! the default.

use std::collections::BTreeMap;

use nexus_store::Store;

use crate::error::ApiError;

/// The return type of internal reads: the same API error, without
/// the response envelope (`ApiResult` already wraps in `ApiOk`).
type SettingsResult<T> = Result<T, ApiError>;

/// KV default — `mirror_quota_mb`: max **total** size of the mirrors
/// (SPEC-008: 2048; the old 512 default, set before the spec, is aligned).
pub const DEFAULT_MIRROR_QUOTA_MB: u64 = 2048;
/// KV default — `mirror_max_per_repo_mb`: a bigger mirror is refused
/// at creation (SPEC-008: 512).
pub const DEFAULT_MIRROR_MAX_PER_REPO_MB: u64 = 512;
/// KV default — `github_api_base`: base of the GitHub REST API
/// (`GET /repos/{owner}/{repo}`; test override: local HTTP stub).
pub const DEFAULT_GITHUB_API_BASE: &str = "https://api.github.com";
/// KV default — `github_oauth_base`: base of the OAuth device flow
/// endpoints (SPEC-009). GitHub docs place `login/device/code` and
/// `login/oauth/access_token` on `github.com` — NOT on
/// `api.github.com` (the REST API): hence a DEDICATED setting, independent
/// of `github_api_base` (which remains the SPEC-008 REST API, default
/// `https://api.github.com`). Test override: local HTTP stub.
pub const DEFAULT_GITHUB_OAUTH_BASE: &str = "https://github.com";
/// KV default — `github_git_base`: base of the clone URLs
/// (`<base>/<owner>/<repo>.git`; production stays `https://github.com`,
/// test override: local bare `file://` repository).
pub const DEFAULT_GITHUB_GIT_BASE: &str = "https://github.com";
/// KV default — `github_max_blob_mb`: a bigger blob is IGNORED with
/// a warning, the scan continues (SPEC-014, defense in depth).
pub const DEFAULT_GITHUB_MAX_BLOB_MB: u64 = 256;
/// KV default — `github_max_files`: more tracked files → scan
/// interrupted, explicit `status=error` (never an OOM).
pub const DEFAULT_GITHUB_MAX_FILES: u64 = 200_000;
/// KV default — `github_scan_timeout_s`: git process killed beyond
/// (SPEC-014: "git process killed, status=error").
pub const DEFAULT_GITHUB_SCAN_TIMEOUT_S: u64 = 300;
/// KV default — reference timezone of the global endpoints (legacy
/// `SNAPSHOT_TIMEZONE` inheritance).
pub const DEFAULT_SNAPSHOT_TIMEZONE: &str = "Europe/Paris";

/// The defaults, as exposed by `GET /api/settings`.
pub fn defaults() -> Vec<(&'static str, serde_json::Value)> {
    vec![
        (
            "mirror_quota_mb",
            serde_json::json!(DEFAULT_MIRROR_QUOTA_MB),
        ),
        (
            "mirror_max_per_repo_mb",
            serde_json::json!(DEFAULT_MIRROR_MAX_PER_REPO_MB),
        ),
        (
            "github_api_base",
            serde_json::json!(DEFAULT_GITHUB_API_BASE),
        ),
        (
            "github_oauth_base",
            serde_json::json!(DEFAULT_GITHUB_OAUTH_BASE),
        ),
        (
            "github_git_base",
            serde_json::json!(DEFAULT_GITHUB_GIT_BASE),
        ),
        (
            "github_max_blob_mb",
            serde_json::json!(DEFAULT_GITHUB_MAX_BLOB_MB),
        ),
        (
            "github_max_files",
            serde_json::json!(DEFAULT_GITHUB_MAX_FILES),
        ),
        (
            "github_scan_timeout_s",
            serde_json::json!(DEFAULT_GITHUB_SCAN_TIMEOUT_S),
        ),
        (
            "snapshot_timezone",
            serde_json::json!(DEFAULT_SNAPSHOT_TIMEZONE),
        ),
    ]
}

/// "Per-key" validation of a write (`PUT /api/settings`, SPEC-005:
/// "per-key validation"). An unknown key or an out-of-range value is
/// a `400 bad_request` citing the key — never a silent write.
pub fn validate_setting(key: &str, value: &serde_json::Value) -> Result<(), ApiError> {
    let bad =
        |message: String| ApiError::bad_request(format!("invalid setting {key:?}: {message}"));
    match key {
        "mirror_quota_mb"
        | "mirror_max_per_repo_mb"
        | "github_max_blob_mb"
        | "github_max_files"
        | "github_scan_timeout_s" => {
            let Some(mib) = value.as_u64() else {
                return Err(bad("expected a positive integer (MiB)".to_string()));
            };
            if mib == 0 {
                return Err(bad("must be >= 1 MiB".to_string()));
            }
            Ok(())
        }
        "github_api_base" => validate_base(value, &["http://", "https://"], &bad),
        "github_oauth_base" => validate_base(value, &["http://", "https://"], &bad),
        "github_git_base" => validate_base(value, &["http://", "https://", "file://"], &bad),
        "snapshot_timezone" => {
            let Some(raw) = value.as_str() else {
                return Err(bad("expected an IANA timezone string".to_string()));
            };
            if raw.parse::<chrono_tz::Tz>().is_err() {
                return Err(bad(format!("{raw:?} is not a valid IANA timezone")));
            }
            Ok(())
        }
        _ => Err(ApiError::bad_request(format!("unknown setting {key:?}"))),
    }
}

fn validate_base(
    value: &serde_json::Value,
    schemes: &[&str],
    bad: &(dyn Fn(String) -> ApiError + '_),
) -> Result<(), ApiError> {
    let Some(raw) = value.as_str() else {
        return Err(bad("expected a URL string".to_string()));
    };
    if raw.contains("..") || raw.contains(' ') {
        return Err(bad(format!("{raw:?} is not a valid URL base")));
    }
    if !schemes.iter().any(|scheme| raw.starts_with(scheme)) {
        return Err(bad(format!("must start with {}", schemes.join(", "))));
    }
    Ok(())
}

/// The effective KV: defaults merged with the database (same data as
/// `GET /api/settings`).
pub async fn effective(store: &Store) -> SettingsResult<BTreeMap<String, serde_json::Value>> {
    let mut values: BTreeMap<String, serde_json::Value> = defaults()
        .into_iter()
        .map(|(key, value)| (key.to_string(), value))
        .collect();
    for (key, value) in store
        .list_settings()
        .await
        .map_err(crate::error::ApiError::from_store)?
    {
        values.insert(
            key,
            serde_json::from_str(&value).unwrap_or(serde_json::json!(value)),
        );
    }
    Ok(values)
}

/// The subset consumed by the GitHub pipeline (SPEC-008), read at
/// every scan and every creation — a modified setting applies to the
/// next cycle without restart.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GithubSettings {
    /// `mirror_quota_mb` — quota of the PERSISTENT MIRRORS (SPEC-014:
    /// quotas no longer concern the ephemeral copy).
    pub quota_mb: u64,
    /// `mirror_max_per_repo_mb` — install refusal beyond.
    pub max_per_repo_mb: u64,
    /// `github_api_base` — REST API (default_branch, size, rate limit).
    pub api_base: String,
    /// `github_oauth_base` — OAuth device flow (SPEC-009: base of the
    /// `login/device/code` + `login/oauth/access_token` endpoints).
    pub oauth_base: String,
    /// `github_git_base` — base of the clone URLs.
    pub git_base: String,
    /// `github_max_blob_mb` — blob ignored + warning beyond.
    pub max_blob_mb: u64,
    /// `github_max_files` — scan interrupted beyond.
    pub max_files: u64,
    /// `github_scan_timeout_s` — git process killed beyond.
    pub scan_timeout_s: u64,
}

impl GithubSettings {
    /// KV read with fallback to the defaults (a non-decodable value —
    /// written by hand to the database — falls back to the default, never
    /// a failing run for a setting).
    pub async fn load(store: &Store) -> SettingsResult<Self> {
        let effective = effective(store).await?;
        let u64_of = |key: &str, default: u64| {
            effective
                .get(key)
                .and_then(serde_json::Value::as_u64)
                .filter(|value| *value > 0)
                .unwrap_or(default)
        };
        let string_of = |key: &str, default: &str| {
            effective
                .get(key)
                .and_then(serde_json::Value::as_str)
                .filter(|value| !value.is_empty())
                .unwrap_or(default)
                .to_string()
        };
        Ok(Self {
            quota_mb: u64_of("mirror_quota_mb", DEFAULT_MIRROR_QUOTA_MB),
            max_per_repo_mb: u64_of("mirror_max_per_repo_mb", DEFAULT_MIRROR_MAX_PER_REPO_MB),
            api_base: string_of("github_api_base", DEFAULT_GITHUB_API_BASE),
            oauth_base: string_of("github_oauth_base", DEFAULT_GITHUB_OAUTH_BASE),
            git_base: string_of("github_git_base", DEFAULT_GITHUB_GIT_BASE),
            max_blob_mb: u64_of("github_max_blob_mb", DEFAULT_GITHUB_MAX_BLOB_MB),
            max_files: u64_of("github_max_files", DEFAULT_GITHUB_MAX_FILES),
            scan_timeout_s: u64_of("github_scan_timeout_s", DEFAULT_GITHUB_SCAN_TIMEOUT_S),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_the_spec_values() {
        let raw = defaults();
        let quota = raw
            .iter()
            .find(|(key, _)| *key == "mirror_quota_mb")
            .map(|(_, value)| value.clone())
            .unwrap();
        assert_eq!(quota, serde_json::json!(2048), "SPEC-008: default 2048");
        let per_repo = raw
            .iter()
            .find(|(key, _)| *key == "mirror_max_per_repo_mb")
            .map(|(_, value)| value.clone())
            .unwrap();
        assert_eq!(per_repo, serde_json::json!(512));
        // SPEC-009: the default OAuth base is github.com (the
        // login/* endpoints do not exist on api.github.com); the
        // REST base stays api.github.com (SPEC-008).
        let oauth = raw
            .iter()
            .find(|(key, _)| *key == "github_oauth_base")
            .map(|(_, value)| value.clone())
            .unwrap();
        assert_eq!(oauth, serde_json::json!("https://github.com"));
    }

    #[test]
    fn validation_rejects_unknown_keys_and_bad_values() {
        assert!(validate_setting("mirror_quota_mb", &serde_json::json!(4096)).is_ok());
        assert!(validate_setting("mirror_quota_mb", &serde_json::json!(0)).is_err());
        assert!(validate_setting("mirror_quota_mb", &serde_json::json!("big")).is_err());
        assert!(validate_setting("mirror_max_per_repo_mb", &serde_json::json!(512)).is_ok());
        assert!(validate_setting("github_max_blob_mb", &serde_json::json!(256)).is_ok());
        assert!(validate_setting("github_max_files", &serde_json::json!(200_000)).is_ok());
        assert!(validate_setting("github_scan_timeout_s", &serde_json::json!(300)).is_ok());
        assert!(validate_setting("github_scan_timeout_s", &serde_json::json!(0)).is_err());
        assert!(
            validate_setting("github_api_base", &serde_json::json!("http://127.0.0.1:9")).is_ok()
        );
        assert!(validate_setting("github_git_base", &serde_json::json!("file:///tmp/up")).is_ok());
        assert!(validate_setting("github_git_base", &serde_json::json!("ftp://x")).is_err());
        // SPEC-009: the OAuth base (device flow) follows the same rules
        // as the REST base — http(s) only, no `..` and no space.
        assert!(
            validate_setting(
                "github_oauth_base",
                &serde_json::json!("https://github.com")
            )
            .is_ok()
        );
        assert!(
            validate_setting(
                "github_oauth_base",
                &serde_json::json!("http://127.0.0.1:9")
            )
            .is_ok()
        );
        assert!(validate_setting("github_oauth_base", &serde_json::json!("ftp://x")).is_err());
        assert!(validate_setting("github_oauth_base", &serde_json::json!(1)).is_err());
        assert!(validate_setting("snapshot_timezone", &serde_json::json!("Europe/Paris")).is_ok());
        assert!(validate_setting("snapshot_timezone", &serde_json::json!("Mars/Olympus")).is_err());
        assert!(validate_setting("snake_oil", &serde_json::json!(1)).is_err());
    }
}
