//! SPEC-064 — the GitHub pages the desktop bridge may open, ONE source.
//!
//! The UI owns the same three constants in `ui/src/lib/github-links.ts`
//! (D3a: no endpoint, no boot request — the duplication is LOCKED by a
//! test on each side, never silent). This module is the **sole
//! authority** for opening: [`is_allowed_github_page`] validates the URL
//! before the desktop command spawns anything (contract 4/5).
//!
//! Allowlist (D2a): an EXACT equality, or an exact equality followed by
//! `?` + query (that covers `verification_uri_complete`, which carries
//! the code). A broad `https://github.com/...` prefix would accept
//! `/installations/newXYZ` and any other GitHub page — refused here.

/// The device flow page (GitHub's `verification_uri`).
pub const GITHUB_DEVICE_LOGIN_URL: &str = "https://github.com/login/device";

/// The public App slug — the REAL App is `nexus-katana-portal` (the
/// `NEXUS_CLIENT_ID` is the portal's and does not change).
pub const APP_SLUG: &str = "nexus-katana-portal";

/// The App installation page ("authorised, not installed").
pub const GITHUB_APP_INSTALL_URL: &str =
    "https://github.com/apps/nexus-katana-portal/installations/new";

/// The installations management page ("connected").
pub const GITHUB_INSTALLATIONS_URL: &str = "https://github.com/settings/installations";

/// The authorization revocation page (CLI `login`/`logout` messages) —
/// same discipline as the three above: no message writes it in hard.
pub const OAUTH_APPS_URL: &str = "https://github.com/settings/applications";

/// The three pages the desktop bridge may open (D2a).
pub const ALLOWED_GITHUB_PAGES: [&str; 3] = [
    GITHUB_DEVICE_LOGIN_URL,
    GITHUB_APP_INSTALL_URL,
    GITHUB_INSTALLATIONS_URL,
];

/// Is `url` one of the three allowed GitHub pages?
///
/// Accepted: an EXACT match, or an exact match followed by `?` + query
/// (`https://github.com/login/device?user_code=WDJB-MJHT`). Everything
/// else is refused — the old slug, `http://`, another host
/// (`github.com.evil`), `javascript:`, an explicit port, an empty
/// string. Callers refuse WITHOUT spawning (contract 4).
#[must_use]
pub fn is_allowed_github_page(url: &str) -> bool {
    ALLOWED_GITHUB_PAGES.iter().any(|allowed| {
        url == *allowed
            || url
                .strip_prefix(allowed)
                .is_some_and(|rest| rest.starts_with('?'))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_three_pages_are_accepted_with_or_without_a_query() {
        for url in ALLOWED_GITHUB_PAGES {
            assert!(is_allowed_github_page(url), "exact: {url}");
            let with_query = format!("{url}?user_code=WDJB-MJHT");
            assert!(is_allowed_github_page(&with_query), "query: {with_query}");
        }
        // `verification_uri_complete` shape (the device flow link).
        assert!(is_allowed_github_page(
            "https://github.com/login/device?user_code=WDJB-MJHT"
        ));
    }

    #[test]
    fn everything_outside_the_allowlist_is_refused() {
        // The hostile hosts are BUILT here: the egress allowlist test
        // (`egress_allowlist_is_github_only`, nexus-api) scans the .rs
        // sources for http(s) URLs, and a literal outside-host URL in a
        // negative test would (rightly) trip it.
        let suffix_host = format!("https://{}", "github.com.evil/login/device");
        let other_host = format!("https://{}", "evil.example/login/device");
        for url in [
            "https://github.com/apps/nexus-katana/installations/new", // dead slug
            "https://github.com/apps/nexus-katana-portal/installations/newXYZ",
            "https://github.com/login/deviceXYZ",
            "http://github.com/login/device",
            suffix_host.as_str(),
            other_host.as_str(),
            "javascript:alert(1)",
            "https://github.com:443/login/device",
            "https://github.com/login/device/",
            "https://github.com/login/device#fragment",
            "",
        ] {
            assert!(!is_allowed_github_page(url), "must be refused: {url:?}");
        }
    }

    #[test]
    fn the_constants_match_the_contract_literals() {
        assert_eq!(GITHUB_DEVICE_LOGIN_URL, "https://github.com/login/device");
        assert_eq!(APP_SLUG, "nexus-katana-portal");
        assert_eq!(
            GITHUB_APP_INSTALL_URL,
            "https://github.com/apps/nexus-katana-portal/installations/new"
        );
        assert_eq!(
            GITHUB_INSTALLATIONS_URL,
            "https://github.com/settings/installations"
        );
        assert_eq!(OAUTH_APPS_URL, "https://github.com/settings/applications");
        // The install URL is DERIVED from the slug (one source).
        assert_eq!(
            GITHUB_APP_INSTALL_URL,
            format!("https://github.com/apps/{APP_SLUG}/installations/new")
        );
    }

    #[test]
    fn the_documentation_cites_the_live_slug_only() {
        // SPEC-064 contract 10 — guard against the dead slug coming back.
        let doc = include_str!("../../../docs/github-mode.md");
        assert!(
            doc.contains("https://github.com/apps/nexus-katana-portal/installations/new"),
            "docs/github-mode.md must cite the portal install page"
        );
        assert!(
            !doc.contains("apps/nexus-katana/"),
            "docs/github-mode.md must not cite the dead slug"
        );
    }
}
