/**
 * SPEC-064 — the GitHub pages of the pane, ONE source on the UI side.
 *
 * D3a: the same three URLs live in `crates/core/src/links.rs` (the Rust
 * side is the SOLE opening authority, `is_allowed_github_page`). There is
 * no endpoint and no boot request: the duplication is LOCKED by a test on
 * each side (`github-links.test.ts` here, `links.rs` there), never
 * silent. No component, no catalogue value and no CLI message writes a
 * `github.com/...` URL in hard (contract 1).
 *
 * `isGithubPage` is a UI guard (is this href one of the three pages?) —
 * it is NEVER the authority: the desktop bridge re-validates every URL
 * before spawning, and a refusal is displayed next to the link.
 */

/** The public App slug — the REAL App is `nexus-katana-portal` (the
 *  `NEXUS_CLIENT_ID` is the portal's and does not change). */
export const GITHUB_APP_SLUG = "nexus-katana-portal";

/** The device flow page (GitHub's `verification_uri`). */
export const GITHUB_DEVICE_LOGIN_URL = "https://github.com/login/device";

/** The App installation page ("authorised, not installed") — DERIVED
 *  from the slug (one source). */
export const GITHUB_APP_INSTALL_URL = `https://github.com/apps/${GITHUB_APP_SLUG}/installations/new`;

/** The installations management page ("connected"). */
export const GITHUB_INSTALLATIONS_URL = "https://github.com/settings/installations";

/** The three pages the desktop bridge may open (D2a). */
export const GITHUB_PAGES = [
  GITHUB_DEVICE_LOGIN_URL,
  GITHUB_APP_INSTALL_URL,
  GITHUB_INSTALLATIONS_URL,
] as const;

/** The URL as DISPLAYED: the scheme removed (`github.com/login/device`).
 *  Every GitHub anchor of the pane and the modal derives its text from
 *  this (contract 2) — or carries a translated label without
 *  `github.com/` (the "manage" link). */
export function displayUrl(url: string): string {
  return url.replace(/^https?:\/\//, "");
}

/** UI guard: is `url` one of the three pages? An exact match, or an
 *  exact match followed by `?` + query (`verification_uri_complete`).
 *  Same rule as `nexus_core::links::is_allowed_github_page`, which stays
 *  the authority. */
export function isGithubPage(url: string): boolean {
  return GITHUB_PAGES.some(
    (page) => url === page || url.startsWith(`${page}?`),
  );
}
