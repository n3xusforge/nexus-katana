// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { render } from "preact";
import type { VNode } from "preact";
import GithubPane from "./GithubPane";
import AddProjectModal from "./AddProjectModal";
import type { GithubAuthStatus } from "../../lib/generated/GithubAuthStatus";
import type { DeviceFlowStart } from "../../lib/generated/DeviceFlowStart";
import type { GithubRepoPage } from "../../lib/generated/GithubRepoPage";
import type { DeviceFlowPoll } from "../../lib/generated/DeviceFlowPoll";

/**
 * The four named UI tests of SPEC-022:
 *
 * - `github_card_covers_all_four_states` — not connected, device flow
 *   (code INSIDE the card), authorized not installed (chip + Install +
 *   Check again), connected (Replace / Disconnect, no primary); refusal
 *   and expiry displayed INSIDE the card (role="alert");
 * - `token_never_reaches_browser_storage` — after connect + listing:
 *   localStorage, sessionStorage, cookies, DOM — NOTHING (no route
 *   carries a value; the UI is never a secret channel);
 * - `repo_name_with_html_is_escaped` — a repository name containing
 *   HTML is rendered TEXT (no injection);
 * - `disconnect_clears_state` — Disconnect brings the card back to "Not
 *   connected" (and must NEVER be mistaken for an ended session).
 */

/** Lets signals and promises flush (simulated timers). */
async function flush() {
  for (let round = 0; round < 2; round++) {
    await vi.advanceTimersByTimeAsync(30);
    await vi.advanceTimersByTimeAsync(0);
  }
}

async function mount(ui: () => VNode) {
  const container = document.createElement("div");
  document.body.appendChild(container);
  render(ui(), container);
  await flush();
  return {
    container,
    unmount: () => render(null, container),
  };
}

async function click(el: Element) {
  el.dispatchEvent(new MouseEvent("click", { bubbles: true }));
  await flush();
}

/** The mutable fixtures: tests write, the stub reads at call
 *  time — a single global stub per test. */
let authFixture: GithubAuthStatus;
/** Hook called when the selector hits /api/github/repos: the
 *  tests use it to evolve the SERVER at call
 *  time (server-side purge, installation change). */
let reposHook: (() => void) | null = null;
type ReposFixture = GithubRepoPage | { error: { code: string; message: string } };
let reposFixture: ReposFixture;
let pollFixture: DeviceFlowPoll | null = null;
let startFixture: DeviceFlowStart | null = null;
/** SPEC-064: the status route refuses (a refresh 400) — the message must
 *  reach the card as-is, in `role="alert"`. */
let statusErrorFixture: { code: string; message: string } | null = null;

function stubApi() {
  vi.stubGlobal(
    "fetch",
    ((path: string, init?: { method?: string }) => {
      const method = init?.method ?? "GET";
      const route = `${method} ${String(path).split("?")[0]}`;
      if (route === "GET /api/auth/github") {
        if (statusErrorFixture !== null) {
          return Promise.resolve({
            ok: false,
            status: 400,
            json: () =>
              Promise.resolve({ ok: false, error: statusErrorFixture }),
          });
        }
        return Promise.resolve({
          ok: true,
          status: 200,
          json: () => Promise.resolve({ ok: true, data: authFixture }),
        });
      }
      if (route === "POST /api/auth/github/start") {
        if (startFixture === null) {
          return Promise.resolve({
            ok: false,
            status: 500,
            json: () =>
              Promise.resolve({
                ok: false,
                error: { code: "internal", message: "no start fixture" },
              }),
          });
        }
        return Promise.resolve({
          ok: true,
          status: 200,
          json: () => Promise.resolve({ ok: true, data: startFixture }),
        });
      }
      if (route === "POST /api/auth/github/poll") {
        const result = pollFixture ?? {
          status: "pending",
          intervalSeconds: BigInt(60),
          scope: null,
          message: null,
        };
        return Promise.resolve({
          ok: true,
          status: 200,
          json: () => Promise.resolve({ ok: true, data: result }),
        });
      }
      if (route === "DELETE /api/auth/github") {
        return Promise.resolve({ ok: true, status: 204, json: () => Promise.resolve(null) });
      }
      if (route === "GET /api/github/repos") {
        if (reposHook !== null) reposHook();
        if ("error" in reposFixture) {
          const failure = reposFixture as { error: { code: string; message: string } };
          return Promise.resolve({
            ok: false,
            status: 409,
            json: () => Promise.resolve({ ok: false, error: failure.error }),
          });
        }
        return Promise.resolve({
          ok: true,
          status: 200,
          json: () => Promise.resolve({ ok: true, data: reposFixture }),
        });
      }
      if (route === "GET /api/projects") return Promise.resolve({ ok: true, status: 200, json: () => Promise.resolve({ ok: true, data: [] }) });
      if (route === "GET /api/settings") return Promise.resolve({ ok: true, status: 200, json: () => Promise.resolve({ ok: true, data: { values: {} } }) });
      if (route === "GET /api/storage") {
        return Promise.resolve({
          ok: true,
          status: 200,
          json: () =>
            Promise.resolve({
              ok: true,
              data: {
                mirrors: [],
                totalBytes: 0,
                tmpBytes: 0,
                tmpEntries: 0,
                activeScans: 0,
              },
            }),
        });
      }
      return Promise.reject(new Error(`unexpected fetch: ${method} ${path}`));
    }) as unknown as typeof fetch,
  );
}

const FLOW: DeviceFlowStart = {
  userCode: "WDJB-MJHT",
  verificationUri: "https://github.com/login/device",
  expiresInSeconds: BigInt(900),
  intervalSeconds: BigInt(60),
};

const REPOS: GithubRepoPage = {
  repos: [
    {
      owner: "n3xusforge",
      name: "nexus-katana",
      private: true,
      defaultBranch: "main",
      updatedAt: new Date(Date.now() - 2 * 3600_000).toISOString(),
      archived: false,
    },
  ],
  page: 1,
  hasMore: false,
  total: BigInt(12),
};

beforeEach(() => {
  vi.useFakeTimers();
  reposFixture = REPOS;
  pollFixture = null;
  startFixture = FLOW;
  reposHook = null;
  statusErrorFixture = null;
  document.cookie = "";
});

afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
  document.body.innerHTML = "";
});

describe("SPEC-022 — the GitHub card", () => {
  it("github_card_covers_all_four_states", async () => {
    // [1] NOT CONNECTED: "Not connected" card, Connect the ONLY primary,
    // the device flow + installation + read-only note inside the card,
    // NO token field.
    authFixture = { present: false, login: null, installed: null, legacyRemoved: false };
    stubApi();
    const pane = await mount(() => <GithubPane />);
    expect(pane.container.textContent).toContain("Not connected");
    expect(pane.container.textContent).toContain("Connecting runs a device flow");
    expect(pane.container.textContent).toContain("Contents");
    expect(pane.container.querySelector("input[type='password']")).toBeNull();
    expect(pane.container.querySelector("input[type='text']")).toBeNull();
    const primaries = [...pane.container.querySelectorAll("button.primary")];
    expect(primaries).toHaveLength(1);
    expect(primaries[0].textContent).toBe("Connect");

    // [2] DEVICE FLOW: the code displays LARGE INSIDE the card, the
    // link, the waiting note, Cancel on the right — no form.
    await click(primaries[0]);
    expect(pane.container.textContent).toContain("Waiting for you on github.com");
    const code = pane.container.querySelector(".settings-flow-code-lg");
    expect(code?.textContent).toBe("WDJB-MJHT");
    expect(pane.container.textContent).toContain("polling follows the interval sent by GitHub");
    expect([...pane.container.querySelectorAll("button")].map((b) => b.textContent)).toContain(
      "Cancel",
    );
    // No automatic opening: the link is an <a>, nothing navigates.
    const link = pane.container.querySelector<HTMLAnchorElement>("a[href='https://github.com/login/device']");
    expect(link?.getAttribute("target")).toBe("_blank");

    // [2b] REFUSAL (access_denied): back to not connected with the message
    // INSIDE the card (role="alert"), nothing stored.
    pollFixture = { status: "denied", intervalSeconds: BigInt(1), scope: null, message: null };
    await vi.advanceTimersByTimeAsync(200);
    await flush();
    expect(pane.container.textContent).toContain("Not connected");
    const alert = pane.container.querySelector("[role='alert']");
    expect(alert?.textContent).toBe(
      "Authorization denied on github.com — nothing was stored.",
    );
    expect(alert?.closest(".settings-card")).not.toBeNull();

    // [2c] EXPIRY: dedicated message in the card.
    startFixture = { ...FLOW };
    await click([...pane.container.querySelectorAll("button.primary")][0]);
    pollFixture = { status: "expired", intervalSeconds: BigInt(1), scope: null, message: null };
    await vi.advanceTimersByTimeAsync(200);
    await flush();
    expect(
      pane.container.querySelector("[role='alert']")?.textContent,
    ).toBe("This code expired — connect again.");

    // [3] AUTHORIZED NOT INSTALLED: orange "installation pending" chip,
    // explanation, Install (GitHub link) + Check again.
    authFixture = { present: true, login: "n3xusforge", installed: false, legacyRemoved: false };
    await pane.unmount();
    const pending = await mount(() => <GithubPane />);
    expect(pending.container.textContent).toContain("connected · n3xusforge");
    expect(pending.container.textContent).toContain("installation pending");
    expect(pending.container.textContent).toContain("the repository list would be empty");
    const install = pending.container.querySelector<HTMLAnchorElement>(
      "a[href='https://github.com/apps/nexus-katana-portal/installations/new']",
    );
    expect(install?.classList.contains("primary")).toBe(true);
    expect(
      [...pending.container.querySelectorAll("button")].map((b) => b.textContent),
    ).toContain("Check again");
    // This screen's primary is the Install LINK (the primary
    // buttons are absent).
    expect(pending.container.querySelectorAll("button.primary")).toHaveLength(0);

    // Check again re-reads the status WITHOUT reloading the page (the
    // /api/auth/github fetch goes out again, the document stays).
    authFixture = { present: true, login: "n3xusforge", installed: true, legacyRemoved: false };
    const before = pending.container.querySelectorAll("button").length;
    await click(
      [...pending.container.querySelectorAll("button")].find(
        (b) => b.textContent === "Check again",
      )!,
    );
    expect(pending.container.textContent).toContain("connected · n3xusforge");
    expect(pending.container.querySelectorAll("button").length).toBeGreaterThanOrEqual(before);

    // [4] CONNECTED: "N repositories" (aggregated total), read-only
    // reminder, Replace + Disconnect (danger), NO primary, card
    // footer with the install/revoke link after a rule.
    expect(pending.container.textContent).toContain("12 repositories visible through the installation");
    const paneButtons = [...pending.container.querySelectorAll("button")].map(
      (b) => b.textContent,
    );
    expect(paneButtons).toContain("Replace");
    expect(paneButtons).toContain("Disconnect");
    expect(pending.container.querySelectorAll("button.primary")).toHaveLength(0);
    const danger = pending.container.querySelector("button.danger");
    expect(danger?.textContent).toBe("Disconnect");
    expect(pending.container.textContent).toContain("Settings → Installed GitHub Apps");
    expect(pending.container.querySelector(".settings-card-foot")).not.toBeNull();
    pending.unmount();
  });

  it("token_never_reaches_browser_storage", async () => {
    // The COMPLETE browser-side flow: status → Connect → poll
    // (authorized) → status → listing. NO browser storage is
    // touched: localStorage, sessionStorage, cookies — nothing; the DOM
    // contains no form of token.
    authFixture = { present: false, login: null, installed: null, legacyRemoved: false };
    stubApi();
    const pane = await mount(() => <GithubPane />);
    await click([...pane.container.querySelectorAll("button.primary")][0]);
    pollFixture = { status: "authorized", intervalSeconds: BigInt(1), scope: null, message: null };
    await vi.advanceTimersByTimeAsync(200);
    await flush();
    authFixture = { present: true, login: "n3xusforge", installed: true, legacyRemoved: false };
    await pane.unmount();

    const modal = await mount(() => <AddProjectModal onClose={() => {}} />);
    await click(
      [...modal.container.querySelectorAll(".settings-source-toggle button")][1],
    );
    await flush();
    expect(modal.container.textContent).toContain("n3xusforge/nexus-katana");

    // The three storages + the cookies: NO form of token (the
    // UI preferences persisted by the app belong there — never a
    // secret: no route returns one, nothing writes one). An
    // unavailable storage (sandbox) is treated as empty.
    const collect = (storage: Storage | undefined | null): string[] => {
      if (!storage || typeof storage.length !== "number") return [];
      const entries: string[] = [];
      for (let index = 0; index < storage.length; index++) {
        const key = storage.key(index) ?? "";
        entries.push(`${key}=${storage.getItem(key) ?? ""}`);
      }
      return entries;
    };
    const stored: string = [
      ...collect(window.localStorage as Storage | null),
      ...collect(window.sessionStorage as Storage | null),
      document.cookie,
    ].join("\n");
    expect(stored).not.toContain("ghu_");
    expect(stored).not.toContain("ghr_");
    // No form of token in the rendered DOM.
    const html = modal.container.innerHTML + pane.container.innerHTML;
    expect(html).not.toContain("ghu_");
    expect(html).not.toContain("ghr_");
    modal.unmount();
  });

  it("repo_name_with_html_is_escaped", async () => {
    // A repository with a HOSTILE name (the stub returns what "GitHub"
    // would return): the name is rendered TEXT — no injected <img>, no
    // onerror handler, the raw string stays visible.
    const hostile = "<img src=x onerror=window.__pwned=1>";
    authFixture = { present: true, login: "n3xusforge", installed: true, legacyRemoved: false };
    reposFixture = {
      ...REPOS,
      repos: [
        {
          owner: "n3xusforge",
          name: hostile,
          private: false,
          defaultBranch: "main",
          updatedAt: new Date(Date.now() - 3600_000).toISOString(),
          archived: false,
        },
      ],
    };
    stubApi();
    const modal = await mount(() => <AddProjectModal onClose={() => {}} />);
    await click(
      [...modal.container.querySelectorAll(".settings-source-toggle button")][1],
    );
    await flush();
    // No tag from the NAME: the HTML is escaped by the rendering.
    expect(modal.container.querySelector(".settings-picklist img")).toBeNull();
    expect((window as { __pwned?: boolean }).__pwned).toBeUndefined();
    // The raw string is VISIBLE as text (selectable, copyable).
    const row = modal.container.querySelector(".settings-pickname");
    expect(row?.textContent).toBe(`n3xusforge/${hostile}`);
    modal.unmount();
  });

  it("disconnect_clears_state", async () => {
    authFixture = { present: true, login: "n3xusforge", installed: true, legacyRemoved: false };
    stubApi();
    const pane = await mount(() => <GithubPane />);
    expect(pane.container.textContent).toContain("connected · n3xusforge");

    await click(
      [...pane.container.querySelectorAll("button")].find(
        (b) => b.textContent === "Disconnect",
      )!,
    );
    // The card goes back to "Not connected", the primary returns.
    expect(pane.container.textContent).toContain("Not connected");
    expect(pane.container.textContent).not.toContain("connected · n3xusforge");
    const primaries = [...pane.container.querySelectorAll("button.primary")];
    expect(primaries).toHaveLength(1);
    expect(primaries[0].textContent).toBe("Connect");
    // A LOCAL logout is NOT an ended session: no
    // "Session ended" card (the server-side purge, however, triggers it).
    expect(pane.container.textContent).not.toContain("Session ended");
    pane.unmount();
  });

  it("session_ended_card_on_server_side_purge", async () => {
    // The server-side purge (bad_refresh_token, revocation): the
    // selector receives 401 `not_authorized` AND, at the same moment, the
    // status goes present:false — the hook re-reads the status, sees the
    // true → false transition WITHOUT a local logout → the "Session
    // ended" card displays INSIDE the dialog, with Connect starting over.
    authFixture = { present: true, login: "n3xusforge", installed: true, legacyRemoved: false };
    reposFixture = {
      error: { code: "not_authorized", message: "no GitHub account connected" },
    };
    // The server purge happens BETWEEN the selector's probe and the
    // status re-read: the hook observes the real transition.
    reposHook = () => {
      authFixture = { present: false, login: null, installed: null, legacyRemoved: false };
    };
    stubApi();
    const modal = await mount(() => <AddProjectModal onClose={() => {}} />);
    await click(
      [...modal.container.querySelectorAll(".settings-source-toggle button")][1],
    );
    await flush();
    expect(modal.container.textContent).toContain("Session ended");
    expect(modal.container.textContent).toContain(
      "Your GitHub session expired, was revoked, or was issued by a previous app registration.",
    );
    // SPEC-064 contract 8: no error banner at the same time.
    expect(modal.container.querySelector("[role='alert']")).toBeNull();
    const primaries = [...modal.container.querySelectorAll("button.primary")];
    expect(primaries.map((b) => b.textContent)).toContain("Connect");
    modal.unmount();
  });

  it("not_installed_picker_surfaces_the_install_card", async () => {
    // The selector receiving 409 `github_not_installed` surfaces the
    // SAME Install card ("UI" Contract) — never a silent empty
    // list.
    authFixture = { present: true, login: "n3xusforge", installed: true, legacyRemoved: false };
    reposFixture = {
      error: {
        code: "github_not_installed",
        message: "the Nexus Katana GitHub App is not installed on any account",
      },
    };
    stubApi();
    const modal = await mount(() => <AddProjectModal onClose={() => {}} />);
    await click(
      [...modal.container.querySelectorAll(".settings-source-toggle button")][1],
    );
    await flush();
    expect(modal.container.textContent).toContain("installation pending");
    expect(
      modal.container.querySelector<HTMLAnchorElement>(
        "a[href='https://github.com/apps/nexus-katana-portal/installations/new']",
      ),
    ).not.toBeNull();
    expect(
      [...modal.container.querySelectorAll("button")].map((b) => b.textContent),
    ).toContain("Check again");
    modal.unmount();
  });
});

// ---------------------------------------------------------------------------
// SPEC-064 — the external links, one source, and the honest refresh. The
// mockups (assets/spec-64, plates 01–05) lock what the user sees; these
// tests lock the bridge calls, the derived labels and the copy feedback.
// ---------------------------------------------------------------------------

import {
  GITHUB_APP_INSTALL_URL,
  GITHUB_INSTALLATIONS_URL,
  displayUrl,
} from "../../lib/github-links";

/** A click that can be prevented (the bridge must call preventDefault). */
function clickWithDefault(el: Element): MouseEvent {
  const event = new MouseEvent("click", { bubbles: true, cancelable: true });
  el.dispatchEvent(event);
  return event;
}

/** Defines `navigator.clipboard` for one test (happy-dom has none). */
function stubClipboard(writeText: (text: string) => Promise<void>): void {
  Object.defineProperty(navigator, "clipboard", {
    value: { writeText },
    configurable: true,
  });
}

/** Contract 2 invariant over a rendered subtree. */
function expectDerivedLabels(container: Element): void {
  const anchors = [
    ...container.querySelectorAll<HTMLAnchorElement>("a[href*='github.com']"),
  ];
  expect(anchors.length).toBeGreaterThan(0);
  for (const anchor of anchors) {
    const href = anchor.getAttribute("href") ?? "";
    const text = anchor.textContent ?? "";
    expect(
      text === displayUrl(href) || !/github\.com\//.test(text),
      `label "${text}" of ${href} must be displayUrl(href) or carry no github.com/ path`,
    ).toBe(true);
  }
}

describe("SPEC-064 — the GitHub pane's external links", () => {
  afterEach(() => {
    Object.defineProperty(navigator, "clipboard", {
      value: undefined,
      configurable: true,
    });
  });

  it("desktop: every GitHub link hands the URL to open_github_page, never window.open", async () => {
    const invoke = vi.fn(async () => undefined);
    vi.stubGlobal("__TAURI_INTERNALS__", { invoke });
    const open = vi.spyOn(globalThis, "open").mockImplementation(() => null);

    // [1] The device flow link carries the URL RECEIVED from GitHub.
    authFixture = { present: false, login: null, installed: null, legacyRemoved: false };
    stubApi();
    const pane = await mount(() => <GithubPane />);
    await click([...pane.container.querySelectorAll("button.primary")][0]);
    const device = pane.container.querySelector<HTMLAnchorElement>(
      `a[href='${FLOW.verificationUri}']`,
    )!;
    expect(device.textContent).toBe(displayUrl(FLOW.verificationUri));
    let event = clickWithDefault(device);
    await flush();
    expect(event.defaultPrevented).toBe(true);
    expect(invoke).toHaveBeenCalledWith("open_github_page", {
      url: FLOW.verificationUri,
    });
    pane.unmount();

    // [2] Install (the primary anchor) AND its footer link.
    authFixture = { present: true, login: "n3xusforge", installed: false, legacyRemoved: false };
    invoke.mockClear();
    const pending = await mount(() => <GithubPane />);
    const installLinks = [
      ...pending.container.querySelectorAll<HTMLAnchorElement>(
        `a[href='${GITHUB_APP_INSTALL_URL}']`,
      ),
    ];
    expect(installLinks).toHaveLength(2);
    for (const link of installLinks) {
      event = clickWithDefault(link);
      await flush();
      expect(event.defaultPrevented).toBe(true);
    }
    expect(invoke).toHaveBeenCalledTimes(2);
    expect(invoke).toHaveBeenNthCalledWith(1, "open_github_page", {
      url: GITHUB_APP_INSTALL_URL,
    });
    pending.unmount();

    // [3] Manage installations (connected state).
    authFixture = { present: true, login: "n3xusforge", installed: true, legacyRemoved: false };
    invoke.mockClear();
    const connected = await mount(() => <GithubPane />);
    const manage = connected.container.querySelector<HTMLAnchorElement>(
      `a[href='${GITHUB_INSTALLATIONS_URL}']`,
    )!;
    event = clickWithDefault(manage);
    await flush();
    expect(event.defaultPrevented).toBe(true);
    expect(invoke).toHaveBeenCalledWith("open_github_page", {
      url: GITHUB_INSTALLATIONS_URL,
    });
    expect(open).not.toHaveBeenCalled();
    connected.unmount();
  });

  it("desktop: the creation modal's two GitHub links use the same bridge", async () => {
    const invoke = vi.fn(async () => undefined);
    vi.stubGlobal("__TAURI_INTERNALS__", { invoke });

    // Install (authorised, not installed).
    authFixture = { present: true, login: "n3xusforge", installed: false, legacyRemoved: false };
    stubApi();
    const modal = await mount(() => <AddProjectModal onClose={() => {}} />);
    await click([...modal.container.querySelectorAll(".settings-source-toggle button")][1]);
    await flush();
    const install = modal.container.querySelector<HTMLAnchorElement>(
      `a[href='${GITHUB_APP_INSTALL_URL}']`,
    )!;
    let event = clickWithDefault(install);
    await flush();
    expect(event.defaultPrevented).toBe(true);
    expect(invoke).toHaveBeenCalledWith("open_github_page", {
      url: GITHUB_APP_INSTALL_URL,
    });
    modal.unmount();

    // Device flow (not connected → Connect).
    authFixture = { present: false, login: null, installed: null, legacyRemoved: false };
    invoke.mockClear();
    const modal2 = await mount(() => <AddProjectModal onClose={() => {}} />);
    await click([...modal2.container.querySelectorAll(".settings-source-toggle button")][1]);
    await flush();
    await click(
      [...modal2.container.querySelectorAll("button.primary")].find(
        (b) => b.textContent === "Connect",
      )!,
    );
    const device = modal2.container.querySelector<HTMLAnchorElement>(
      `a[href='${FLOW.verificationUri}']`,
    )!;
    expect(device.textContent).toBe(displayUrl(FLOW.verificationUri));
    event = clickWithDefault(device);
    await flush();
    expect(event.defaultPrevented).toBe(true);
    expect(invoke).toHaveBeenCalledWith("open_github_page", {
      url: FLOW.verificationUri,
    });
    modal2.unmount();
  });

  it("web: the anchors keep target=_blank and never invoke", async () => {
    authFixture = { present: true, login: "n3xusforge", installed: false, legacyRemoved: false };
    stubApi();
    const pane = await mount(() => <GithubPane />);
    const install = pane.container.querySelector<HTMLAnchorElement>(
      `a[href='${GITHUB_APP_INSTALL_URL}']`,
    )!;
    expect(install.getAttribute("target")).toBe("_blank");
    const event = clickWithDefault(install);
    await flush();
    expect(event.defaultPrevented).toBe(false);
    expect(
      (globalThis as { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__,
    ).toBeUndefined();
    pane.unmount();
  });

  it("a refusal names the URL and the reason next to the link; the URL stays", async () => {
    const message =
      "cannot open https://github.com.evil/login/device: not a GitHub page this bridge may open";
    const invoke = vi.fn(async () => {
      throw message;
    });
    vi.stubGlobal("__TAURI_INTERNALS__", { invoke });
    authFixture = { present: false, login: null, installed: null, legacyRemoved: false };
    stubApi();
    const pane = await mount(() => <GithubPane />);
    await click([...pane.container.querySelectorAll("button.primary")][0]);
    const device = pane.container.querySelector<HTMLAnchorElement>(
      `a[href='${FLOW.verificationUri}']`,
    )!;
    clickWithDefault(device);
    await flush();
    const alert = pane.container.querySelector("[role='alert']");
    expect(alert?.textContent).toBe(message);
    expect(alert?.classList.contains("settings-link-error")).toBe(true);
    // The URL stays on screen, displayed without its scheme.
    expect(pane.container.textContent).toContain(
      displayUrl(FLOW.verificationUri),
    );
    pane.unmount();
  });

  it("copy: writeText, Copied + role=status, back to Copy after 1.5 s", async () => {
    const writeText = vi.fn(async () => undefined);
    stubClipboard(writeText);
    authFixture = { present: false, login: null, installed: null, legacyRemoved: false };
    stubApi();
    const pane = await mount(() => <GithubPane />);
    await click([...pane.container.querySelectorAll("button.primary")][0]);

    const copy = pane.container.querySelector<HTMLButtonElement>(".copy-btn")!;
    expect(copy.textContent).toBe("Copy");
    await click(copy);
    expect(writeText).toHaveBeenCalledWith("WDJB-MJHT");
    expect(pane.container.querySelector(".copy-btn")?.textContent).toBe("Copied");
    expect(pane.container.querySelector(".copy-btn")?.classList.contains("copied")).toBe(true);
    const status = pane.container.querySelector(".copy-status[role='status']");
    expect(status?.textContent).toBe(
      "Code copied — paste it on github.com/login/device.",
    );
    // The code stays readable and selectable.
    expect(pane.container.querySelector(".settings-flow-code-lg")?.textContent).toBe(
      "WDJB-MJHT",
    );

    await vi.advanceTimersByTimeAsync(1_600);
    expect(pane.container.querySelector(".copy-btn")?.textContent).toBe("Copy");
    expect(pane.container.querySelector(".copy-status")).toBeNull();
    pane.unmount();
  });

  it("copy failure: Copy failed in the card, the code stays, no modal", async () => {
    const writeText = vi.fn(async () => {
      throw new Error("denied");
    });
    stubClipboard(writeText);
    authFixture = { present: false, login: null, installed: null, legacyRemoved: false };
    stubApi();
    const pane = await mount(() => <GithubPane />);
    await click([...pane.container.querySelectorAll("button.primary")][0]);
    await click(pane.container.querySelector(".copy-btn")!);

    expect(pane.container.querySelector(".copy-btn")?.textContent).toBe("Copy failed");
    expect(pane.container.textContent).toContain("Copy failed");
    expect(pane.container.querySelector(".settings-flow-code-lg")?.textContent).toBe(
      "WDJB-MJHT",
    );
    expect(pane.container.querySelector(".settings-modal")).toBeNull();
    await vi.advanceTimersByTimeAsync(1_600);
    expect(pane.container.querySelector(".copy-btn")?.textContent).toBe("Copy");
    pane.unmount();
  });

  it("contract 2: the labels are derived on the pane AND the modal; no dead slug", async () => {
    // Pane — device flow.
    authFixture = { present: false, login: null, installed: null, legacyRemoved: false };
    stubApi();
    const pane = await mount(() => <GithubPane />);
    await click([...pane.container.querySelectorAll("button.primary")][0]);
    expectDerivedLabels(pane.container);
    pane.unmount();

    // Pane — authorised, not installed.
    authFixture = { present: true, login: "n3xusforge", installed: false, legacyRemoved: false };
    const pending = await mount(() => <GithubPane />);
    expectDerivedLabels(pending.container);
    expect(pending.container.textContent).toContain(
      "github.com/apps/nexus-katana-portal/installations/new",
    );
    pending.unmount();

    // Pane — connected (the manage label carries no github.com/ path).
    authFixture = { present: true, login: "n3xusforge", installed: true, legacyRemoved: false };
    const connected = await mount(() => <GithubPane />);
    expectDerivedLabels(connected.container);
    expect(connected.container.textContent).toContain(
      "Settings → Installed GitHub Apps",
    );
    connected.unmount();

    // Modal — authorised, not installed, and device flow.
    authFixture = { present: true, login: "n3xusforge", installed: false, legacyRemoved: false };
    const modal = await mount(() => <AddProjectModal onClose={() => {}} />);
    await click([...modal.container.querySelectorAll(".settings-source-toggle button")][1]);
    await flush();
    expectDerivedLabels(modal.container);

    expect(displayUrl(GITHUB_APP_INSTALL_URL)).toBe(
      "github.com/apps/nexus-katana-portal/installations/new",
    );
    for (const container of [modal.container]) {
      expect(container.innerHTML).not.toContain("apps/nexus-katana/");
    }
    modal.unmount();
  });

  it("a refresh 400 is displayed as-is, never as a device-flow failure", async () => {
    statusErrorFixture = {
      code: "invalid_request",
      message: "github refresh rejected the request: server_error",
    };
    stubApi();
    const pane = await mount(() => <GithubPane />);
    const alert = pane.container.querySelector("[role='alert']");
    expect(alert?.textContent).toBe(
      "github refresh rejected the request: server_error",
    );
    expect(pane.container.textContent).not.toContain("device flow");
    pane.unmount();
  });
});
