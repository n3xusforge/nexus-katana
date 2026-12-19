import { describe, expect, it } from "vitest";
import {
  GITHUB_APP_INSTALL_URL,
  GITHUB_APP_SLUG,
  GITHUB_DEVICE_LOGIN_URL,
  GITHUB_INSTALLATIONS_URL,
  GITHUB_PAGES,
  displayUrl,
  isGithubPage,
} from "./github-links";

/**
 * SPEC-064 (D3a) — the UI side of the ONE source. The same values are
 * locked in `crates/core/src/links.rs` (`the_constants_match_the_contract_literals`):
 * an accidental edit on either side turns a test red, never silent.
 */
describe("SPEC-064 — github-links, the UI source", () => {
  it("locks the three pages and the real App slug", () => {
    expect(GITHUB_APP_SLUG).toBe("nexus-katana-portal");
    expect(GITHUB_DEVICE_LOGIN_URL).toBe("https://github.com/login/device");
    expect(GITHUB_APP_INSTALL_URL).toBe(
      "https://github.com/apps/nexus-katana-portal/installations/new",
    );
    expect(GITHUB_INSTALLATIONS_URL).toBe(
      "https://github.com/settings/installations",
    );
    expect(GITHUB_PAGES).toEqual([
      GITHUB_DEVICE_LOGIN_URL,
      GITHUB_APP_INSTALL_URL,
      GITHUB_INSTALLATIONS_URL,
    ]);
    // The install page is DERIVED from the slug (one source).
    expect(GITHUB_APP_INSTALL_URL).toBe(
      `https://github.com/apps/${GITHUB_APP_SLUG}/installations/new`,
    );
    // The dead slug is nowhere.
    expect(GITHUB_APP_INSTALL_URL).not.toContain("apps/nexus-katana/");
  });

  it("displayUrl removes the scheme and nothing else", () => {
    expect(displayUrl(GITHUB_APP_INSTALL_URL)).toBe(
      "github.com/apps/nexus-katana-portal/installations/new",
    );
    expect(displayUrl(GITHUB_DEVICE_LOGIN_URL)).toBe(
      "github.com/login/device",
    );
    expect(displayUrl("http://example.test/x?y=1")).toBe("example.test/x?y=1");
    expect(displayUrl("not a url")).toBe("not a url");
  });

  it("isGithubPage accepts the three pages and their ?query form", () => {
    for (const page of GITHUB_PAGES) {
      expect(isGithubPage(page)).toBe(true);
      expect(isGithubPage(`${page}?user_code=WDJB-MJHT`)).toBe(true);
    }
    for (const url of [
      "https://github.com/apps/nexus-katana/installations/new",
      "https://github.com/login/deviceXYZ",
      "http://github.com/login/device",
      "https://github.com.evil/login/device",
      "javascript:alert(1)",
      "",
    ]) {
      expect(isGithubPage(url)).toBe(false);
    }
  });
});
