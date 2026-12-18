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

function stubApi() {
  vi.stubGlobal(
    "fetch",
    ((path: string, init?: { method?: string }) => {
      const method = init?.method ?? "GET";
      const route = `${method} ${String(path).split("?")[0]}`;
      if (route === "GET /api/auth/github") {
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
      "a[href='https://github.com/apps/nexus-katana/installations/new']",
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
      "Your GitHub session expired or was revoked.",
    );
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
        "a[href='https://github.com/apps/nexus-katana/installations/new']",
      ),
    ).not.toBeNull();
    expect(
      [...modal.container.querySelectorAll("button")].map((b) => b.textContent),
    ).toContain("Check again");
    modal.unmount();
  });
});
