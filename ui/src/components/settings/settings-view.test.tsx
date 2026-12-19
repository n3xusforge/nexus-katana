// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { render } from "preact";
import { LocationProvider, Router, Route } from "preact-iso";
import type { VNode } from "preact";
import SettingsNav from "./SettingsNav";
import SettingsRoute from "../../routes/settings";
import ProjectsPane, { FILTER_THRESHOLD } from "./ProjectsPane";
import AddProjectModal from "./AddProjectModal";
import GithubPane from "./GithubPane";
import StoragePane from "./StoragePane";
import AdvancedPane from "./AdvancedPane";
import LanguagePane from "./LanguagePane";
import AboutPane from "./AboutPane";
import FolderExplorer from "./FolderExplorer";
import { projectsData, settingsData } from "../../lib/stores";
import { setLanguage, type Lang } from "../../i18n";
import {
  lastScanEvent,
  lastScanFailure,
  scanJobsInFlight,
  scanProgressMap,
} from "../../lib/scan-progress";
import type { StorageView } from "../../lib/api";
import type { ProjectInfo } from "../../lib/generated/ProjectInfo";
import type { Settings } from "../../lib/generated/Settings";
import type { GithubRepoPage } from "../../lib/generated/GithubRepoPage";

/**
 * Tests of the SPEC-021 target structure (side navigation):
 * navigation (active link, counter, red counter on error), pane
 * toggle, unknown slug normalized, Projects default, filter (threshold
 * 6, case-insensitivity), project row (states, relative date, "never
 * scanned", error), creation modal (opening, More options, error under
 * the field, Escape), GitHub selector (list, single selection, filter
 * on the loaded page, Load more, owner/repo fallback, connection card;
 * advanced fields folded in More options in all three GitHub branches
 * — the POST carries them once opened), GitHub/
 * Storage/Import/Advanced/About panes (SPEC-044: static identity, no
 * network call), no duplicated h1, explorer (no
 * call while closed; Browse switches to the native dialog when
 * __TAURI_INTERNALS__ is injected), row ⋯ menu not clipped (CSS
 * guard: the list no longer clips, corners carried by the rows, flip
 * class present), nav labels carried by a single-line
 * `span.settings-nav-label` in the five languages + CSS source guard
 * (SPEC-061: a language switch cannot move a nav row).
 */

/** Lets signals and promises flush (simulated timers).
 *
 * preact schedules EFFECTS and signal RE-RENDERS on the next frame
 * (`requestAnimationFrame` with a `setTimeout(16)` fallback — hooks.js
 * `afterNextFrame`): each round covers one frame + the microtasks
 * (resolved fetches); two rounds let effect → fetch → re-render finish.
 */
async function flush() {
  for (let round = 0; round < 2; round++) {
    await vi.advanceTimersByTimeAsync(30);
    await vi.advanceTimersByTimeAsync(0);
  }
}

/** Mounts a tree, flushes the initial renders and makes the DOM testable. */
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

/** Simulates a click on an element (bubbling, like a real click). */
async function click(el: Element) {
  el.dispatchEvent(new MouseEvent("click", { bubbles: true }));
  await flush();
}

/** Simulates a keyboard key at the document level. */
async function pressKey(key: string) {
  document.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true }));
  await flush();
}

/** Projects a test ProjectInfo (real fields of the ts-rs DTO). */
function project(overrides: Partial<ProjectInfo>): ProjectInfo {
  return {
    id: "p-alpha",
    name: "alpha",
    path: "/repos/alpha",
    sourceKind: "local",
    source: { kind: "local", path: "/repos/alpha" },
    keepOffline: false,
    status: "ok",
    error: null,
    timezone: "Europe/Paris",
    blacklist: ["dist/**"],
    testsGlobs: ["tests/**"],
    roadmapGlobs: ["ROADMAP.md"],
    color: null,
    legacyId: null,
    importedUntil: null,
    createdAt: "2026-01-01T00:00:00Z",
    updatedAt: "2026-01-01T00:00:00Z",
    available: true,
    hasReadme: true,
    headHash: "abc1234",
    hashFull: "abc1234def5678",
    lastScannedAt: new Date(Date.now() - 120_000).toISOString(),
    ...overrides,
  };
}

const alpha = project({});
const beta = project({
  id: "p-beta",
  name: "beta",
  path: "/cache/mirrors/octocat/hello-world.git",
  source: { kind: "github", owner: "octocat", repo: "hello-world", ref: "main" },
  sourceKind: "github",
});
const gamma = project({
  id: "p-gamma",
  name: "gamma",
  path: "/repos/gamma",
  status: "error",
  error: "scan failed: not a git repository",
  lastScannedAt: null,
});
const never = project({
  id: "p-never",
  name: "never-scanned",
  path: "/repos/never-scanned",
  lastScannedAt: null,
});

const STORAGE_FIXTURE: StorageView = {
  mirrors: [
    {
      owner: "acme",
      repo: "gateway",
      path: "mirrors/acme/gateway.git",
      bytes: 253_335_934,
      lastFetchAt: 1_799_999_999,
      projectIds: ["p-beta"],
    },
  ],
  totalBytes: 301_289_096,
  tmpBytes: 0,
  tmpEntries: 0,
  activeScans: 0,
};

/** Fetches called since mounting (path → counter). */
let fetchCalls: string[];

/** Stubs the SPEC-005 wrapped GETs by path prefix.
 *
 * On overlap, the LAST match wins: tests write the defaults then their
 * overrides (e.g. connected auth) afterwards. */
function stubApi(
  fixtures: Array<{
    match: (path: string, init?: { method?: string }) => boolean;
    data: unknown;
  }> = [],
) {
  fetchCalls = [];
  vi.stubGlobal(
    "fetch",
    ((path: string, init?: { method?: string }) => {
      fetchCalls.push(String(path));
      const found = [...fixtures].reverse().find((fixture) =>
        fixture.match(String(path), init),
      );
      if (!found) throw new Error(`unexpected fetch: ${path}`);
      return Promise.resolve({
        ok: true,
        status: 200,
        json: () => Promise.resolve({ ok: true, data: found.data }),
      });
    }) as unknown as typeof fetch,
  );
}

const DEFAULT_FIXTURES = () => [
  { match: (p: string) => p === "/api/projects", data: [] },
  { match: (p: string) => p === "/api/settings", data: { values: {} } },
  { match: (p: string) => p === "/api/auth/github", data: { present: false, login: null, installed: null, legacyRemoved: false } },
  {
    match: (p: string) => p === "/api/storage",
    data: STORAGE_FIXTURE,
  },
];

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
  delete (globalThis as { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__;
  // Signals are global: reset the stores to their initial state
  // so nothing leaks into the other tests.
  projectsData.value = null;
  settingsData.value = null;
  scanProgressMap.value = {};
  scanJobsInFlight.value = 0;
  lastScanEvent.value = null;
  lastScanFailure.value = null;
  document.body.innerHTML = "";
});

describe("SettingsNav", () => {
  it("renders the caption and six real links; the active entry carries aria-current", async () => {
    const { container, unmount } = await mount(() => (
      <SettingsNav active="github" projects={[]} />
    ));
    const caption = container.querySelector(".settings-nav-caption");
    expect(caption?.textContent).toBe("Settings");
    const links = [...container.querySelectorAll("a")];
    // The counter lives INSIDE the Projects link (0 projects here). SPEC-044:
    // the About entry, in LAST position. SPEC-045: Language inserted
    // BETWEEN Advanced and About (validated mockup). SPEC-049: the Import
    // entry is removed — six entries (mockup 01).
    expect(links.map((a) => a.textContent)).toEqual([
      "Projects0",
      "GitHub",
      "Storage",
      "Advanced",
      "Language",
      "About",
    ]);
    expect(links.map((a) => a.getAttribute("href"))).toEqual([
      "/settings",
      "/settings/github",
      "/settings/storage",
      "/settings/advanced",
      "/settings/language",
      "/settings/about",
    ]);
    const current = container.querySelector('a[aria-current="page"]');
    expect(current?.textContent).toBe("GitHub");
    unmount();
  });

  it("project counter: absent while loading, red on error", async () => {
    const { container, unmount } = await mount(() => (
      <SettingsNav active="projects" projects={null} />
    ));
    expect(container.querySelector(".settings-nav-count")).toBeNull();
    unmount();

    const { container: withError, unmount: unmount2 } = await mount(() => (
      <SettingsNav active="projects" projects={[alpha, gamma]} />
    ));
    const count = withError.querySelector(".settings-nav-count")!;
    expect(count.textContent).toBe("2");
    expect(count.classList.contains("err")).toBe(true);
    unmount2();

    const { container: withoutError, unmount: unmount3 } = await mount(() => (
      <SettingsNav active="projects" projects={[alpha, beta]} />
    ));
    const plain = withoutError.querySelector(".settings-nav-count")!;
    expect(plain.textContent).toBe("2");
    expect(plain.classList.contains("err")).toBe(false);
    unmount3();
  });
});

describe("SettingsRoute (side navigation)", () => {
  /**
   * Mounts the route as in the app: LocationProvider + Router with the
   * two Settings routes (SPEC-021) — `useRoute`/`route()` need the
   * full context, and the URL params arrive as props.
   */
  async function mountRoute(initialUrl: string) {
    window.history.replaceState({}, "", initialUrl);
    return mount(() => (
      <LocationProvider>
        <Router>
          <Route path="/" component={() => null} />
          <Route path="/settings" component={SettingsRoute} />
          <Route path="/settings/:section" component={SettingsRoute} />
          <Route default component={() => null} />
        </Router>
      </LocationProvider>
    ));
  }

  it("Projects by default, a SINGLE h1 in the page", async () => {
    stubApi([
      { match: (p: string) => p === "/api/projects", data: [{ ...alpha, id: 1 }] },
      ...DEFAULT_FIXTURES().slice(1),
    ]);
    const { container, unmount } = await mountRoute("/settings");
    const headings = [...container.querySelectorAll("h1")];
    expect(headings).toHaveLength(1);
    expect(headings[0].textContent).toBe("Projects");
    // With projects, the only primary on screen: New project.
    const primaries = [...container.querySelectorAll("button.primary")];
    expect(primaries.map((b) => b.textContent)).toEqual(["New project"]);
    unmount();
  });

  it("pane toggle: /settings/github renders GitHub with its status card", async () => {
    stubApi(DEFAULT_FIXTURES());
    const { container, unmount } = await mountRoute("/settings/github");
    expect(container.querySelector("h1")?.textContent).toBe("GitHub");
    expect(container.textContent).toContain("Not connected");
    // A single primary on this pane too.
    expect([...container.querySelectorAll("button.primary")]).toHaveLength(1);
    unmount();
  });

  it("unknown slug: Projects rendered AND URL normalized to /settings", async () => {
    stubApi(DEFAULT_FIXTURES());
    const { container, unmount } = await mountRoute("/settings/foo");
    expect(container.querySelector("h1")?.textContent).toBe("Projects");
    // replaceState: no extra history entry.
    expect(window.location.pathname).toBe("/settings");
    expect(window.history.length).toBe(1);
    unmount();
  });

  it("navigation is real links (<a href>), not JS tabs", async () => {
    stubApi(DEFAULT_FIXTURES());
    const { container, unmount } = await mountRoute("/settings");
    const github = container.querySelector<HTMLAnchorElement>(
      'a[href="/settings/github"]',
    )!;
    expect(github).not.toBeNull();
    expect(github.tagName).toBe("A");
    unmount();
  });

  it("deep link /settings/about: the About pane is rendered, the known URL is not normalized", async () => {
    stubApi(DEFAULT_FIXTURES());
    const { container, unmount } = await mountRoute("/settings/about");
    expect(container.querySelector("h1")?.textContent).toBe("About");
    expect(window.location.pathname).toBe("/settings/about");
    // The nav entry carries the active state (scoped to the Settings nav: the
    // Rail also carries an aria-current, first in the DOM).
    const current = container.querySelector(
      '.settings-nav a[aria-current="page"]',
    );
    expect(current?.getAttribute("href")).toBe("/settings/about");
    unmount();
  });
});

describe("ProjectsPane", () => {
  it("project row: dot, local/github·ref chip, mono source, relative date, menu", async () => {
    const edited: ProjectInfo[] = [];
    const deleted: ProjectInfo[] = [];
    const { container, unmount } = await mount(() => (
      <ProjectsPane
        projects={[alpha, beta, gamma, never]}
        loading={false}
        onAdd={() => {}}
        onEdit={(p) => edited.push(p)}
        onDelete={(p) => deleted.push(p)}
      />
    ));
    const rows = [...container.querySelectorAll(".settings-project-row")];
    expect(rows).toHaveLength(4);

    // Source chips.
    expect(rows[0].querySelector(".settings-chip")?.textContent).toBe("local");
    expect(rows[1].querySelector(".settings-chip")?.textContent).toBe(
      "github · main",
    );
    // Monospace sources: absolute path / owner/repo@ref.
    expect(rows[0].querySelector(".settings-project-source")?.textContent).toBe(
      "/repos/alpha",
    );
    expect(rows[1].querySelector(".settings-project-source")?.textContent).toBe(
      "octocat/hello-world@main",
    );

    // Relative date ("2 min ago", fixture at -120 s) and "never scanned".
    expect(rows[0].querySelector(".settings-project-when")?.textContent).toBe(
      "2 min ago",
    );
    expect(rows[3].querySelector(".settings-project-when")?.textContent).toBe(
      "never scanned",
    );

    // Error: the message replaces the date, in red, full text in title.
    const errorWhen = rows[2].querySelector(
      ".settings-project-when.err",
    ) as HTMLElement;
    expect(errorWhen?.textContent).toBe("scan failed: not a git repository");
    expect(errorWhen?.getAttribute("title")).toBe(
      "scan failed: not a git repository",
    );
    expect(rows[2].querySelector(".project-dot.err")).not.toBeNull();
    // The dot carries the state: no "ok" badge doubling the color.
    expect(container.querySelector(".project-status")).toBeNull();

    // ⋯ menu: Edit project… / Delete… under the button.
    const kebab = rows[0].querySelector(".settings-kebab")!;
    await click(kebab);
    const menu = rows[0].querySelector(".settings-menu")!;
    expect(menu).not.toBeNull();
    const items = [...menu.querySelectorAll("button")].map((b) => b.textContent);
    expect(items).toEqual(["Edit project…", "Delete…"]);

    // Closes on outside click.
    await click(document.body);
    expect(rows[0].querySelector(".settings-menu")).toBeNull();

    // Reopening: Escape closes AND returns focus to the ⋯ button.
    await click(kebab);
    await pressKey("Escape");
    expect(rows[0].querySelector(".settings-menu")).toBeNull();
    expect(document.activeElement).toBe(kebab);

    // Edit and delete go through the callbacks.
    await click(kebab);
    await click(menu.querySelectorAll("button")[0]);
    expect(edited).toEqual([alpha]);
    await click(rows[0].querySelector(".settings-kebab")!);
    await click(
      rows[0].querySelectorAll(".settings-menu button")[1],
    );
    expect(deleted).toEqual([alpha]);
    unmount();
  });

  it("loading: six skeleton rows, no premature empty state", async () => {
    const { container, unmount } = await mount(() => (
      <ProjectsPane
        projects={[]}
        loading
        onAdd={() => {}}
        onEdit={() => {}}
        onDelete={() => {}}
      />
    ));
    const rows = [...container.querySelectorAll(".settings-project-row")];
    expect(rows).toHaveLength(6);
    expect(rows.every((r) => r.getAttribute("aria-hidden") === "true")).toBe(
      true,
    );
    expect(container.querySelector(".settings-project-name")).toBeNull();
    unmount();
  });

  it("empty: an invitation sentence and the button, no empty frame", async () => {
    const { container, unmount } = await mount(() => (
      <ProjectsPane
        projects={[]}
        loading={false}
        onAdd={() => {}}
        onEdit={() => {}}
        onDelete={() => {}}
      />
    ));
    expect(container.querySelector(".settings-empty-title")?.textContent).toBe(
      "No project yet.",
    );
    expect(
      container.querySelector(".settings-empty-sub")?.textContent,
    ).toContain("Add a local folder or a GitHub repository");
    const emptyButton = container.querySelector(".settings-empty button")!;
    expect(emptyButton.textContent).toBe("New project");
    // The empty-state button opens the same modal as the header primary.
    let added = 0;
    const { container: wired, unmount: unmount2 } = await mount(() => (
      <ProjectsPane
        projects={[]}
        loading={false}
        onAdd={() => {
          added++;
        }}
        onEdit={() => {}}
        onDelete={() => {}}
      />
    ));
    await click(wired.querySelector(".settings-empty button")!);
    expect(added).toBe(1);
    unmount2();
    unmount();
  });

  it("filter: shown from SIX projects on, case-insensitive, on name and source", async () => {
    const six = [
      alpha,
      beta,
      gamma,
      never,
      project({ id: "p-delta", name: "delta", path: "/repos/delta" }),
      project({ id: "p-echo", name: "echo", path: "/repos/echo" }),
    ];
    const { container, unmount } = await mount(() => (
      <ProjectsPane
        projects={six}
        loading={false}
        onAdd={() => {}}
        onEdit={() => {}}
        onDelete={() => {}}
      />
    ));
    const input = container.querySelector<HTMLInputElement>(
      ".settings-filter input",
    )!;
    expect(input).not.toBeNull();

    // Case-insensitive, on the name.
    input.value = "ALPHA";
    input.dispatchEvent(new Event("input", { bubbles: true }));
    await flush();
    let rows = [...container.querySelectorAll(".settings-project-row")];
    expect(rows).toHaveLength(1);
    expect(rows[0].querySelector(".settings-project-name")?.textContent).toContain(
      "alpha",
    );

    // On the source (path or owner/repo).
    input.value = "octocat/hello";
    input.dispatchEvent(new Event("input", { bubbles: true }));
    await flush();
    rows = [...container.querySelectorAll(".settings-project-row")];
    expect(rows).toHaveLength(1);
    expect(rows[0].querySelector(".settings-project-source")?.textContent).toBe(
      "octocat/hello-world@main",
    );
    unmount();

    // Five projects: no filter (threshold 6).
    const { container: few, unmount: unmount2 } = await mount(() => (
      <ProjectsPane
        projects={six.slice(0, FILTER_THRESHOLD - 1)}
        loading={false}
        onAdd={() => {}}
        onEdit={() => {}}
        onDelete={() => {}}
      />
    ));
    expect(few.querySelector(".settings-filter")).toBeNull();
    unmount2();
  });
});

describe("ProjectsPane — the ⋯ menu is not clipped (fix/popover-clipping)", () => {
  // The clipping is NOT observable in happy-dom (no layout: an
  // `overflow: hidden` cuts nothing) — the visual proof lives in the
  // harness chrome (screenshots + computed styles). This guard locks
  // the invariant here: the list NO LONGER clips, and the rounded corners
  // of the group are carried by the extreme rows (otherwise hover
  // overflows).
  // (Path resolved from the cwd: vitest runs from ui/ — `npm run test`.)
  const css = readFileSync(
    resolve(process.cwd(), "src/styles/settings.css"),
    "utf8",
  );

  it(".settings-list: no clipping overflow, corners carried by the rows", () => {
    const listBlock = css.match(/(^|\n)\.settings-list\s*\{[^}]*\}/)?.[0];
    expect(listBlock).toBeDefined();
    expect(listBlock).not.toMatch(/overflow\s*:\s*(hidden|clip)/);
    expect(css).toMatch(
      /\.settings-list\s*>\s*:first-child\s*\{[^}]*border-top-left-radius/,
    );
    expect(css).toMatch(
      /\.settings-list\s*>\s*:last-child\s*\{[^}]*border-bottom-left-radius/,
    );
    // The flip exists: the class set by the component has a rule.
    expect(css).toMatch(/\.settings-menu\.up\s*\{[^}]*bottom\s*:/);
  });
});

describe("AddProjectModal", () => {
  it("local mode by default: toggle, path, Browse…, More options folded", async () => {
    stubApi(DEFAULT_FIXTURES());
    const { container, unmount } = await mount(() => <AddProjectModal onClose={() => {}} />);
    const toggle = [...container.querySelectorAll(".settings-source-toggle button")];
    expect(toggle.map((b) => b.textContent)).toEqual(["Local folder", "GitHub"]);
    expect(toggle.map((b) => b.getAttribute("aria-pressed"))).toEqual(["true", "false"]);
    // Focus entered the form (path field).
    expect(document.activeElement?.getAttribute("placeholder")).toBe(
      "/home/you/my-repo",
    );
    // More options folded: the globs are in the DOM but the details is closed.
    const details = container.querySelector("details.settings-more-options")!;
    expect(details.hasAttribute("open")).toBe(false);
    expect(details.textContent).toContain("Tests globs");
    // The footer: ghost Cancel + primary Add project.
    const foot = [...container.querySelectorAll(".settings-modal-foot button")];
    expect(foot.map((b) => b.textContent)).toEqual(["Cancel", "Add project"]);
    expect(foot[0].classList.contains("ghost")).toBe(true);
    expect(foot[1].classList.contains("primary")).toBe(true);
    unmount();
  });

  it("submit without path: error UNDER the field, nothing sent", async () => {
    stubApi(DEFAULT_FIXTURES());
    const { container, unmount } = await mount(() => <AddProjectModal onClose={() => {}} />);
    const addButton = [...container.querySelectorAll(".settings-modal-foot button")][1];
    await click(addButton);
    const fieldError = container.querySelector(".settings-field .settings-error");
    expect(fieldError?.textContent ?? "").toContain("path");
    // Never a network call: validation is local.
    expect(fetchCalls.filter((p) => p === "/api/projects")).toHaveLength(0);
    unmount();
  });

  it("Escape closes the modal and hands control back to the original button", async () => {
    stubApi(DEFAULT_FIXTURES());
    const opener = document.createElement("button");
    opener.id = "opener";
    document.body.appendChild(opener);
    opener.focus();
    let closed = 0;
    const container = document.createElement("div");
    document.body.appendChild(container);
    // As in the app: closing = unmounting the modal (signal → false).
    const close = () => {
      closed++;
      render(null, container);
    };
    render(<AddProjectModal onClose={close} />, container);
    await flush();
    await pressKey("Escape");
    expect(closed).toBe(1);
    // Focus restoration: control returns to the original button.
    expect(document.activeElement?.id).toBe("opener");
    container.remove();
  });

  it("More options unfolded: all three globs are there, with an error under the offending field", async () => {
    stubApi(DEFAULT_FIXTURES());
    const { container, unmount } = await mount(() => <AddProjectModal onClose={() => {}} />);
    const summary = container.querySelector("summary")!;
    await click(summary);
    const details = container.querySelector("details.settings-more-options")!;
    expect(details.hasAttribute("open")).toBe(true);
    const labels = [...details.querySelectorAll(".settings-field > span")].map(
      (s) => s.textContent,
    );
    expect(labels).toEqual(["Tests globs", "Roadmap globs", "Blacklist"]);
    // A non-compilable glob: the error appears under the relevant field
    // (same text as SPEC-007/020).
    const tests = details.querySelectorAll("input")[0] as HTMLInputElement;
    tests.value = "bad[";
    tests.dispatchEvent(new Event("input", { bubbles: true }));
    await flush();
    const addButton = [...container.querySelectorAll(".settings-modal-foot button")][1];
    await click(addButton);
    const errors = [...container.querySelectorAll(".settings-more-options .settings-error")];
    expect(errors).toHaveLength(1);
    expect(errors[0].textContent).toContain("character classes");
    unmount();
  });
});

describe("AddProjectModal — local folder pick", () => {
  it("explorer: no call while closed; Browse opens, Use this folder fills, Escape does not close the modal", async () => {
    stubApi([
      ...DEFAULT_FIXTURES(),
      {
        match: (p: string) => p.startsWith("/api/fs/list"),
        data: {
          path: "/home/you/Code",
          parent: "/home/you",
          dirs: [
            { name: "sample-ui", path: "/home/you/Code/sample-ui" },
            { name: "gateway", path: "/home/you/Code/gateway" },
          ],
        },
      },
    ]);
    const { container, unmount } = await mount(() => <AddProjectModal onClose={() => {}} />);
    // Closed: the /api/fs/list route is NEVER called.
    expect(fetchCalls.filter((p) => p.startsWith("/api/fs/list"))).toHaveLength(0);
    expect(container.querySelector(".settings-explorer")).toBeNull();

    const browse = container.querySelector<HTMLButtonElement>('[data-testid="browse-button"]')!;
    await click(browse);
    const explorer = container.querySelector(".settings-explorer")!;
    expect(explorer).not.toBeNull();
    expect(fetchCalls.filter((p) => p.startsWith("/api/fs/list"))).toHaveLength(1);
    // ".." row, directories only.
    const rows = [...explorer.querySelectorAll(".settings-drow-label")].map((r) =>
      r.textContent?.trim(),
    );
    expect(rows).toContain("..");
    expect(rows.some((r) => r?.includes("sample-ui"))).toBe(true);

    // "Use this folder" fills the field, closes, focus on Browse.
    const use = [...explorer.querySelectorAll("button")].find(
      (b) => b.textContent === "Use this folder",
    )!;
    await click(use);
    const pathInput = container.querySelector<HTMLInputElement>(
      '.settings-path-row input[type="text"]',
    )!;
    expect(pathInput.value).toBe("/home/you/Code");
    expect(container.querySelector(".settings-explorer")).toBeNull();
    expect(document.activeElement).toBe(browse);

    // Escape while the explorer is open: the explorer closes, NOT the modal,
    // and focus returns to the Browse button.
    await click(browse);
    expect(container.querySelector(".settings-explorer")).not.toBeNull();
    await pressKey("Escape");
    expect(container.querySelector(".settings-explorer")).toBeNull();
    expect(container.querySelector(".settings-modal")).not.toBeNull();
    expect(document.activeElement).toBe(browse);

    // The field stays editable after a pick.
    pathInput.value = "/opt/other";
    pathInput.dispatchEvent(new Event("input", { bubbles: true }));
    await flush();
    expect(pathInput.value).toBe("/opt/other");
    unmount();
  });

  it("Browse switches to the native dialog when __TAURI_INTERNALS__ is present", async () => {
    stubApi(DEFAULT_FIXTURES());
    const invoked: Array<[string, unknown]> = [];
    (globalThis as { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__ = {
      invoke: (cmd: string, args?: unknown) => {
        invoked.push([cmd, args]);
        return Promise.resolve("/native/picked");
      },
    };
    const { container, unmount } = await mount(() => <AddProjectModal onClose={() => {}} />);
    const browse = container.querySelector<HTMLButtonElement>('[data-testid="browse-button"]')!;
    await click(browse);
    // The system NATIVE dialog, not the explorer.
    expect(invoked).toHaveLength(1);
    expect(invoked[0][0]).toBe("pick_directory");
    expect(container.querySelector(".settings-explorer")).toBeNull();
    expect(fetchCalls.filter((p) => p.startsWith("/api/fs/list"))).toHaveLength(0);
    const pathInput = container.querySelector<HTMLInputElement>(
      '.settings-path-row input[type="text"]',
    )!;
    expect(pathInput.value).toBe("/native/picked");

    // Native cancellation: the field stays unchanged.
    (globalThis as { __TAURI_INTERNALS__?: { invoke: () => Promise<unknown> } })
      .__TAURI_INTERNALS__!.invoke = () => Promise.resolve(null);
    await click(browse);
    expect(pathInput.value).toBe("/native/picked");
    unmount();
  });

  it("the explorer alone: breadcrumb, going up, Use this folder", async () => {
    const pages = new Map<string, unknown>([
      [
        "/api/fs/list?path=%2Fhome%2Fyou%2FCode",
        {
          path: "/home/you/Code",
          parent: "/home/you",
          dirs: [{ name: "sample-ui", path: "/home/you/Code/sample-ui" }],
        },
      ],
      [
        "/api/fs/list?path=%2Fhome%2Fyou",
        {
          path: "/home/you",
          parent: "/home",
          dirs: [{ name: "Code", path: "/home/you/Code" }],
        },
      ],
    ]);
    stubApi([
      {
        match: (p: string) => p.startsWith("/api/fs/list"),
        data: "",
      },
    ]);
    // Exact-page resolution: the stub is redone by hand.
    fetchCalls = [];
    vi.stubGlobal(
      "fetch",
      ((path: string) => {
        fetchCalls.push(String(path));
        const data = pages.get(String(path));
        if (data === undefined) throw new Error(`unexpected fetch: ${path}`);
        return Promise.resolve({
          ok: true,
          status: 200,
          json: () => Promise.resolve({ ok: true, data }),
        });
      }) as unknown as typeof fetch,
    );
    let used: string | null = null;
    const { container, unmount } = await mount(() => (
      <FolderExplorer
        initialPath="/home/you/Code"
        onUse={(path) => {
          used = path;
        }}
        onCancel={() => {}}
      />
    ));
    // Breadcrumb: the segments of the current path.
    const crumbs = [...container.querySelectorAll(".settings-crumb")].map(
      (c) => c.textContent,
    );
    expect(crumbs).toEqual(["/", "home", "you", "Code"]);
    // Going up via ".." → the request carries the parent.
    await click(
      [...container.querySelectorAll(".settings-drow")].find(
        (r) => r.querySelector(".settings-drow-label")?.textContent === "..",
      )!,
    );
    expect(fetchCalls.at(-1)).toBe("/api/fs/list?path=%2Fhome%2Fyou");
    const use = [...container.querySelectorAll("button")].find(
      (b) => b.textContent === "Use this folder",
    )!;
    await click(use);
    expect(used).toBe("/home/you");
    unmount();
  });
});

describe("AddProjectModal — GitHub entry", () => {
  const REPOS_PAGE: GithubRepoPage = {
    // `total` is a u64 on the Rust side (bigint in the ts-rs binding); the
    // value travels in JSON (number) and the UI reads it via Number().
    total: BigInt(2),
    repos: [
      {
        owner: "n3xusforge",
        name: "nexus-katana",
        private: true,
        defaultBranch: "main",
        updatedAt: new Date(Date.now() - 2 * 3600_000).toISOString(),
        archived: false,
      },
      {
        owner: "n3xusforge",
        name: "sample-repo",
        private: false,
        defaultBranch: "main",
        updatedAt: new Date(Date.now() - 30 * 24 * 3600_000).toISOString(),
        archived: false,
      },
    ],
    page: 1,
    hasMore: false,
  };

  it("not connected: connection card instead of the selector, owner/repo under the card", async () => {
    stubApi(DEFAULT_FIXTURES());
    const { container, unmount } = await mount(() => <AddProjectModal onClose={() => {}} />);
    const githubToggle = [...container.querySelectorAll(
      ".settings-source-toggle button",
    )][1];
    await click(githubToggle);
    // The card replaces the selector; the code will display in the dialog.
    expect(container.textContent).toContain("GitHub is not connected");
    expect(container.textContent).toContain(
      "Connect to pick among your repositories, private ones included — read-only, no token to paste.",
    );
    // The owner/repo fallback stays available for a public repository.
    const labels = [...container.querySelectorAll(".settings-field > span")].map(
      (s) => s.textContent,
    );
    expect(labels).toContain("Owner");
    expect(labels).toContain("Repository");
    expect(labels).toContain("Ref — optional");
    // No selector call without an account.
    expect(fetchCalls.filter((p) => p.startsWith("/api/github/repos?"))).toHaveLength(0);
    // The footer stays "Add project" while nothing is typed (disabled).
    const add = [...container.querySelectorAll(".settings-modal-foot button")][1];
    expect(add.textContent).toBe("Add project");
    expect((add as HTMLButtonElement).disabled).toBe(true);
    unmount();
  });

  it("connected: selector rendered, single selection, the footer takes the repository name", async () => {
    stubApi([
      ...DEFAULT_FIXTURES(),
      { match: (p: string) => p === "/api/auth/github", data: { present: true, login: "n3xusforge", installed: true, legacyRemoved: false } },
      { match: (p: string) => p.startsWith("/api/github/repos?"), data: REPOS_PAGE },
    ]);
    const { container, unmount } = await mount(() => <AddProjectModal onClose={() => {}} />);
    const githubToggle = [...container.querySelectorAll(
      ".settings-source-toggle button",
    )][1];
    await click(githubToggle);
    await flush();
    // The repository list is rendered with badges and default branch.
    const rows = [...container.querySelectorAll(".settings-pickrow")];
    expect(rows).toHaveLength(2);
    expect(rows[0].textContent).toContain("n3xusforge/nexus-katana");
    expect(rows[0].textContent).toContain("private");
    expect(rows[0].textContent).toContain("main · 2h");
    expect(rows[1].textContent).toContain("public");

    // Single selection: the first repo becomes selected, the second one
    // deselects it (radio).
    await click(rows[0]);
    expect(container.querySelectorAll(".settings-pickrow.sel")).toHaveLength(1);
    await click(rows[1]);
    const sel = container.querySelectorAll(".settings-pickrow.sel");
    expect(sel).toHaveLength(1);
    expect(sel[0].textContent).toContain("n3xusforge/sample-repo");
    // The footer takes the chosen repository name ("Add owner/name").
    const add = [...container.querySelectorAll(".settings-modal-foot button")][1];
    expect(add.textContent).toBe("Add n3xusforge/sample-repo");
    expect((add as HTMLButtonElement).disabled).toBe(false);
    // The optional ref and the "public repository" fallback are there.
    expect(container.textContent).toContain("Ref — optional");
    expect(container.textContent).toContain("Add a public repository by name…");
    unmount();
  });

  it("connected: the filter applies to the loaded page (no new call), Load more fetches page 2", async () => {
    const page1: GithubRepoPage = { ...REPOS_PAGE, hasMore: true };
    const page2: GithubRepoPage = {
      total: BigInt(3),
      repos: [
        {
          owner: "n3xusforge",
          name: "old-app",
          private: false,
          defaultBranch: "main",
          updatedAt: new Date(Date.now() - 365 * 24 * 3600_000).toISOString(),
          archived: false,
        },
      ],
      page: 2,
      hasMore: false,
    };
    stubApi([
      ...DEFAULT_FIXTURES(),
      { match: (p: string) => p === "/api/auth/github", data: { present: true, login: "n3xusforge", installed: true, legacyRemoved: false } },
      {
        match: (p: string) => p.startsWith("/api/github/repos?page=1"),
        data: page1,
      },
      {
        match: (p: string) => p.startsWith("/api/github/repos?page=2"),
        data: page2,
      },
    ]);
    const { container, unmount } = await mount(() => <AddProjectModal onClose={() => {}} />);
    const githubToggle = [...container.querySelectorAll(
      ".settings-source-toggle button",
    )][1];
    await click(githubToggle);
    await flush();
    expect(container.querySelectorAll(".settings-pickrow")).toHaveLength(2);

    // The filter applies ONLY to what is loaded — no network call.
    const before = fetchCalls.filter((p) => p.startsWith("/api/github/repos")).length;
    const filterInput = container.querySelector<HTMLInputElement>(
      ".settings-picker-search input",
    )!;
    filterInput.value = "sample-repo";
    filterInput.dispatchEvent(new Event("input", { bubbles: true }));
    await flush();
    expect(container.querySelectorAll(".settings-pickrow")).toHaveLength(1);
    expect(fetchCalls.filter((p) => p.startsWith("/api/github/repos")).length).toBe(
      before,
    );

    // Load more: the next page appends.
    filterInput.value = "";
    filterInput.dispatchEvent(new Event("input", { bubbles: true }));
    await flush();
    const loadMore = [...container.querySelectorAll("button")].find(
      (b) => b.textContent === "Load more",
    )!;
    expect(loadMore).not.toBeNull();
    await click(loadMore);
    await flush();
    const names = [...container.querySelectorAll(".settings-pickname")].map((n) =>
      n.textContent,
    );
    expect(names).toContain("n3xusforge/old-app");
    expect(names).toHaveLength(3);
    unmount();
  });

  it("connected: switch to the owner/repo fallback and back to \"My repositories\"", async () => {
    stubApi([
      ...DEFAULT_FIXTURES(),
      { match: (p: string) => p === "/api/auth/github", data: { present: true, login: "n3xusforge", installed: true, legacyRemoved: false } },
      { match: (p: string) => p.startsWith("/api/github/repos?"), data: REPOS_PAGE },
    ]);
    const { container, unmount } = await mount(() => <AddProjectModal onClose={() => {}} />);
    const githubToggle = [...container.querySelectorAll(
      ".settings-source-toggle button",
    )][1];
    await click(githubToggle);
    await flush();
    await click(
      [...container.querySelectorAll("button")].find(
        (b) => b.textContent === "Add a public repository by name…",
      )!,
    );
    // The three fallback fields (mockup 14) + back to "My repositories".
    const labels = [...container.querySelectorAll(".settings-field > span")].map(
      (s) => s.textContent,
    );
    expect(labels).toContain("Owner");
    expect(labels).toContain("Repository");
    expect(labels).toContain("Ref — optional");
    expect(labels).toContain("Name — optional, defaults to owner/repo");
    expect(
      [...container.querySelectorAll("button")].find(
        (b) => b.textContent === "← My repositories",
      ),
    ).not.toBeNull();
    // Back: the selector returns.
    await click(
      [...container.querySelectorAll("button")].find(
        (b) => b.textContent === "← My repositories",
      )!,
    );
    expect(container.querySelectorAll(".settings-pickrow").length).toBeGreaterThan(0);
    unmount();
  });

  /**
   * SPEC-021 rendering rule: in all three GitHub branches, Name, offline
   * copy and globs live ONLY inside a closed
   * `details.settings-more-options` — present in the DOM (the form
   * sends them as is), absent from the visible part
   * (a `details:not([open])` renders nothing).
   */
  function assertAdvancedFolded(container: HTMLElement) {
    const details = container.querySelector("details.settings-more-options")!;
    expect(details.hasAttribute("open")).toBe(false);
    expect(details.textContent).toBe(
      "More options — name, offline mirror, test globs, roadmap, blacklist" +
        "Name — optional, defaults to owner/repo" +
        "Keep a local mirror for offline scans" +
        "Tests globsRoadmap globsBlacklist",
    );
    // A SINGLE copy of each advanced field, all three inside the
    // closed details: nothing leaks into the visible part.
    const advanced = [
      [...container.querySelectorAll("label.settings-field")].filter(
        (l) => l.textContent?.includes("Name — optional"),
      ),
      [...container.querySelectorAll("label.settings-field-inline")],
      [...container.querySelectorAll("label.settings-field")].filter(
        (l) => l.textContent?.includes("Tests globs"),
      ),
    ].flat();
    expect(advanced.length).toBe(3);
    for (const field of advanced) {
      expect(field.closest("details:not([open])")).toBe(details);
    }
  }

  it("the three GitHub branches: advanced fields only inside closed \"More options\"", async () => {
    // Not connected (mockup 13): card + owner/repo/ref, nothing else.
    stubApi(DEFAULT_FIXTURES());
    const hidden = await mount(() => <AddProjectModal onClose={() => {}} />);
    await click([...hidden.container.querySelectorAll(".settings-source-toggle button")][1]);
    expect(hidden.container.textContent).toContain("GitHub is not connected");
    assertAdvancedFolded(hidden.container);
    hidden.unmount();

    // Connected, selector (mockup 05): list + Ref + link, nothing else.
    stubApi([
      ...DEFAULT_FIXTURES(),
      { match: (p: string) => p === "/api/auth/github", data: { present: true, login: "n3xusforge", installed: true, legacyRemoved: false } },
      { match: (p: string) => p.startsWith("/api/github/repos?"), data: REPOS_PAGE },
    ]);
    const picker = await mount(() => <AddProjectModal onClose={() => {}} />);
    await click([...picker.container.querySelectorAll(".settings-source-toggle button")][1]);
    await flush();
    expect(picker.container.querySelectorAll(".settings-pickrow").length).toBeGreaterThan(0);
    assertAdvancedFolded(picker.container);
    expect(picker.container.textContent).toContain("Add a public repository by name…");

    // Connected, manual fallback (mockup 14): ← My repositories + 3 fields.
    await click(
      [...picker.container.querySelectorAll("button")].find(
        (b) => b.textContent === "Add a public repository by name…",
      )!,
    );
    expect(picker.container.textContent).toContain("← My repositories");
    assertAdvancedFolded(picker.container);
    // No owner/repo composed placeholder on the folded Name field.
    const nameInput = picker.container.querySelector<HTMLInputElement>(
      "details.settings-more-options label.settings-field input",
    )!;
    expect(nameInput.getAttribute("placeholder")).toBe("");
    picker.unmount();
  });

  it("manual: More options open and filled — the POST carries name, keepOffline and the globs", async () => {
    stubApi([
      ...DEFAULT_FIXTURES(),
      { match: (p: string) => p === "/api/auth/github", data: { present: true, login: "n3xusforge", installed: true, legacyRemoved: false } },
      { match: (p: string) => p.startsWith("/api/github/repos?"), data: REPOS_PAGE },
    ]);
    // stubApi only captures the path: wrap it to read the POST bodies.
    const posts: string[] = [];
    const stubbed = globalThis.fetch;
    vi.stubGlobal(
      "fetch",
      ((path: string, init?: { method?: string; body?: string }) => {
        if (init?.method === "POST") posts.push(init.body ?? "");
        return (stubbed as (p: string, i?: unknown) => Promise<Response>)(
          String(path),
          init,
        );
      }) as typeof fetch,
    );
    const { container, unmount } = await mount(() => <AddProjectModal onClose={() => {}} />);
    await click([...container.querySelectorAll(".settings-source-toggle button")][1]);
    await flush();
    await click(
      [...container.querySelectorAll("button")].find(
        (b) => b.textContent === "Add a public repository by name…",
      )!,
    );
    // The third-party repository typed by hand + the fallback OPEN and filled.
    const fields = [...container.querySelectorAll(".settings-grid-3 input")];
    (fields[0] as HTMLInputElement).value = "octocat";
    fields[0].dispatchEvent(new Event("input", { bubbles: true }));
    (fields[1] as HTMLInputElement).value = "hello-world";
    fields[1].dispatchEvent(new Event("input", { bubbles: true }));
    await click(container.querySelector("details.settings-more-options summary")!);
    const advancedInputs = [
      ...container.querySelectorAll("details.settings-more-options input"),
    ] as HTMLInputElement[];
    // Name, mirror checkbox, then the three globs. Flush in between:
    // name/checkbox reschedule a re-render — the glob closures must
    // only write to the current state object (same sequencing
    // as real human typing).
    advancedInputs[0].value = "custom-name";
    advancedInputs[0].dispatchEvent(new Event("input", { bubbles: true }));
    (advancedInputs[1] as HTMLInputElement).click();
    await flush();
    advancedInputs[2].value = "tests/**, **/*.test.ts";
    advancedInputs[2].dispatchEvent(new Event("input", { bubbles: true }));
    advancedInputs[3].value = "docs/ROADMAP.md";
    advancedInputs[3].dispatchEvent(new Event("input", { bubbles: true }));
    advancedInputs[4].value = "dist/**, vendor/**";
    advancedInputs[4].dispatchEvent(new Event("input", { bubbles: true }));
    await flush();
    const add = [...container.querySelectorAll(".settings-modal-foot button")][1];
    expect(add.textContent).toBe("Add octocat/hello-world");
    await click(add);
    // ONE POST, with the advanced fields as opened and filled — the
    // same body as before the fold (unchanged SPEC-021 contract).
    expect(posts).toHaveLength(1);
    expect(JSON.parse(posts[0])).toEqual({
      source: { kind: "github", owner: "octocat", repo: "hello-world" },
      name: "custom-name",
      blacklist: ["dist/**", "vendor/**"],
      testsGlobs: ["tests/**", "**/*.test.ts"],
      roadmapGlobs: ["docs/ROADMAP.md"],
      keepOffline: true,
    });
    unmount();
  });
});

describe("Remaining panes", () => {
  it("GitHub: status card, a single primary, folded doc, pointer to docs/github-mode.md", async () => {
    stubApi(DEFAULT_FIXTURES());
    const { container, unmount } = await mount(() => <GithubPane />);
    expect(container.querySelector("h1")?.textContent).toBe("GitHub");
    expect(container.textContent).toContain("Not connected");
    expect(container.textContent).toContain(
      "Public repositories work without an account.",
    );
    const primaries = container.querySelectorAll("button.primary");
    expect(primaries).toHaveLength(1);
    expect(primaries[0].textContent).toBe("Connect");
    // Doc inside a folded <details>.
    const doc = container.querySelector("details.settings-doc")!;
    expect(doc.hasAttribute("open")).toBe(false);
    expect(doc.querySelector("summary")?.textContent).toContain(
      "How the GitHub mode works",
    );
    expect(container.textContent).toContain("docs/github-mode.md");
    unmount();
  });

  it("Storage: total, quota read from mirror_quota_mb and consistent gauge, secondary purge", async () => {
    settingsData.value = { values: { mirror_quota_mb: 2048 } } as Settings;
    stubApi([{ match: (p: string) => p === "/api/storage", data: STORAGE_FIXTURE }]);
    const { container, unmount } = await mount(() => <StoragePane />);
    const total = container.querySelector(".settings-tot-big")!;
    expect(total.textContent).toBe("287.3 MiB used");
    const meta = container.querySelector(".settings-tot-meta")!;
    expect(meta.textContent).toContain("1 mirror");
    expect(meta.textContent).toContain("quota 2 048 MB");
    // Gauge = used / quota, consistent with GET /api/storage + setting.
    const gauge = container.querySelector(".settings-gauge > span") as HTMLElement;
    const expected = Math.min(
      100,
      Math.round((STORAGE_FIXTURE.totalBytes / (2048 * 1_048_576)) * 100),
    );
    expect(gauge.style.width).toBe(`${expected}%`);
    // Purge orphans: secondary (not .primary).
    const purge = [...container.querySelectorAll("button")].find(
      (b) => b.textContent === "Purge orphans",
    )!;
    expect(purge.classList.contains("primary")).toBe(false);
    // One mirror: one row; the empty state would be ONE row in the table.
    const bodyRows = container.querySelectorAll("tbody tr");
    expect(bodyRows).toHaveLength(1);
    unmount();
  });

  it("Advanced: Key/Value table identical to GET /api/settings", async () => {
    const settings: Settings = { values: { scan_depth_max: 200, theme: "night" } };
    const { container, unmount } = await mount(() => <AdvancedPane settings={settings} />);
    expect(container.querySelector("h1")?.textContent).toBe("Advanced");
    const heads = [...container.querySelectorAll("thead th")].map((th) => th.textContent);
    expect(heads).toEqual(["Key", "Value"]);
    const rows = [...container.querySelectorAll("tbody tr")].map((tr) => tr.textContent);
    expect(rows).toEqual(["scan_depth_max200", "theme\"night\""]);
    unmount();
  });

  it("About: STATIC identity — name, version badge ALONE, license, one external link", async () => {
    // stubApi([]): any unplanned fetch THROWS — and fetchCalls stays empty:
    // the pane makes NO network call (same posture as read-only).
    stubApi([]);
    const { container, unmount } = await mount(() => <AboutPane version="0.2.0" />);
    expect(container.querySelector("h1")?.textContent).toBe("About");
    // Name, with the `//` signature as prefix (a single copy).
    expect(container.querySelector(".settings-about-name")?.textContent).toBe(
      "// Nexus // Katana",
    );
    // Version passed as a PROP (pure function), badge ALONE — the build
    // source mention is dead (SPEC-056): negative check below.
    expect(
      container.querySelector(".settings-about-version-badge")?.textContent,
    ).toBe("v0.2.0");
    expect(container.textContent).not.toContain("Cargo.toml [workspace.package]");
    // Short description present.
    expect(container.querySelector(".settings-about-desc")?.textContent).toContain(
      "local-first dashboard",
    );
    // Two rows: GPL-3.0-or-later license, ONE external link (opened in a tab
    // without referrer) — the Documentation row, a duplicate of the
    // repository, is dead.
    const rows = [...container.querySelectorAll(".settings-about-row")];
    expect([...rows.map((r) => r.querySelector("dt")?.textContent)]).toEqual([
      "Licence",
      "Repository",
    ]);
    expect(rows[0].querySelector("dd")?.textContent).toBe("GPL-3.0-or-later");
    const links = [
      ...container.querySelectorAll<HTMLAnchorElement>(".settings-about-row a"),
    ];
    expect(
      links.map((a) => [a.getAttribute("href"), a.getAttribute("target"), a.getAttribute("rel")]),
    ).toEqual([["https://github.com/n3xusforge/nexus-katana", "_blank", "noreferrer"]]);
    // Static proven: zero fetches during mount.
    expect(fetchCalls).toHaveLength(0);
    unmount();
  });
});

// ---------------------------------------------------------------------------
// SPEC-023 — async addition: the spec's named tests
// ---------------------------------------------------------------------------

/** The project created by the modal POST (immediate 201, detached scan). */
const CREATED_ID = "p-created";

/** Fixtures for async tracking: POST /api/projects (immediate 201) and
 *  POST /api/projects/:id/scan (202 ScanAccepted). */
function stubAsyncCreate(status = "running") {
  stubApi([
    {
      // SPEC-023: the POST answers an immediate 201 — { id } alone, WITHOUT the scan.
      match: (p, init) =>
        p === "/api/projects" && (init?.method ?? "GET") === "POST",
      data: { id: CREATED_ID },
    },
    {
      match: (p) => p === `/api/projects/${CREATED_ID}/scan`,
      data: { projectId: CREATED_ID },
    },
    {
      match: (p, init) =>
        p === "/api/projects" && (init?.method ?? "GET") === "GET",
      data: [
        {
          id: CREATED_ID,
          name: "blog-engine",
          path: "",
          sourceKind: "github",
          source: { kind: "github", owner: "acme", repo: "blog-engine", ref: "main" },
          keepOffline: false,
          status,
          error: null,
          timezone: "Europe/Paris",
          blacklist: [],
          testsGlobs: [],
          roadmapGlobs: ["ROADMAP.md"],
          color: null,
          legacyId: null,
          importedUntil: null,
          createdAt: "2026-01-01T00:00:00Z",
          updatedAt: "2026-01-01T00:00:00Z",
          available: status === "ok",
          hasReadme: false,
          headHash: null,
          hashFull: null,
          lastScannedAt: status === "ok" ? "2026-01-01T00:00:00Z" : null,
        },
      ],
    },
    { match: (p) => p === "/api/settings", data: { values: {} } },
    {
      match: (p) => p === "/api/auth/github",
      data: { present: false, login: null, installed: null, legacyRemoved: false },
    },
    { match: (p) => p === "/api/storage", data: STORAGE_FIXTURE },
  ]);
}

/** Opens the modal, switches to NOT CONNECTED GitHub (owner/repo fallback),
 *  fills the fields and submits — the POST answers 201 immediately. */
async function addGithubProject(container: HTMLElement): Promise<void> {
  const githubToggle = [...container.querySelectorAll(
    ".settings-source-toggle button",
  )].find((b) => b.textContent === "GitHub")!;
  await click(githubToggle);
  const owner = container.querySelector<HTMLInputElement>(
    'input[placeholder="octocat"]',
  )!;
  owner.value = "acme";
  owner.dispatchEvent(new Event("input", { bubbles: true }));
  await flush();
  const repo = container.querySelector<HTMLInputElement>(
    'input[placeholder="hello-world"]',
  )!;
  repo.value = "blog-engine";
  repo.dispatchEvent(new Event("input", { bubbles: true }));
  await flush();
  const addButton = [...container.querySelectorAll(".settings-modal-foot button")].find(
    (b) => b.textContent === "Add acme/blog-engine",
  )!;
  await click(addButton);
}

describe("SPEC-023 — modal_shows_five_steps_and_close_keeps_tracking", () => {
  it("after the 201, the modal switches to the FIVE live steps; Close keeps tracking", async () => {
    stubAsyncCreate();
    let closed = 0;
    const container = document.createElement("div");
    document.body.appendChild(container);
    render(<AddProjectModal onClose={() => closed++} />, container);
    await flush();

    // Creation answers BEFORE the scan: the POST /api/projects goes out, the
    // modal switches to the steps view (5 GitHub steps, in order).
    await addGithubProject(container);
    // The selected repository block stays displayed during the steps
    // (mockup 01): the scan target does not disappear.
    const trackedRepo = container.querySelector(".settings-scan-repo");
    expect(trackedRepo).not.toBeNull();
    expect(trackedRepo?.textContent).toContain("acme/blog-engine");
    expect(trackedRepo?.textContent).toContain("default branch");
    const steps = [...container.querySelectorAll(".settings-scan-step")];
    expect(steps.map((step) => step.getAttribute("data-step"))).toEqual([
      "clone",
      "files",
      "log",
      "roadmap",
      "write",
    ]);
    expect(container.querySelector(".settings-scan-head")?.textContent).toBe(
      "FIRST SCAN — LIVE STEPS",
    );
    // The user-facing labels (no mechanism on screen).
    expect(container.textContent).toContain("Download repository");
    expect(container.textContent).toContain("Reading history");
    expect(container.textContent).toContain("Writing snapshots");
    // The sentence for the user: closing does not stop the scan.
    expect(container.textContent).toContain(
      "You can close this dialog at any time",
    );

    // The steps live: clone → files (the running step's glyph is
    // the ring, done ones carry ✓).
    lastScanEvent.value = {
      event: "scan.progress",
      project_id: CREATED_ID,
      step: "clone",
      files_done: 0,
    };
    await flush();
    vi.advanceTimersByTime(800);
    lastScanEvent.value = {
      event: "scan.progress",
      project_id: CREATED_ID,
      step: "files",
      files_done: 42,
      files_total: 91,
    };
    await flush();
    expect(
      container.querySelector('[data-step="clone"]')?.classList.contains("done"),
    ).toBe(true);
    expect(
      container.querySelector('[data-step="files"]')?.classList.contains("running"),
    ).toBe(true);
    // The running step displays ITS live duration (local clock).
    vi.advanceTimersByTime(1000);
    lastScanEvent.value = {
      event: "scan.progress",
      project_id: CREATED_ID,
      step: "files",
      files_done: 42,
      files_total: 91,
    };
    await flush();
    expect(
      container.querySelector('[data-step="files"] .settings-scan-meta')
        ?.textContent,
    ).toBe("1 s");
    expect(
      container.querySelector('[data-step="roadmap"] .settings-scan-meta')
        ?.textContent,
    ).toBe("—");

    // The SINGLE action closes without losing tracking: ✕, Escape and the
    // button do the same thing; the scan continues in the list.
    const closeButton = [...container.querySelectorAll(".settings-modal-foot button")].find(
      (b) => b.textContent === "Close — keep watching in Projects",
    );
    expect(closeButton).toBeDefined();
    await click(closeButton!);
    expect(closed).toBe(1);
    container.remove();

    // The row lives in the list (scan.started seen in session: ring +
    // "Scanning — <step>" + elapsed time; NO additional
    // chip — the word carries the state).
    const running = project({
      id: CREATED_ID,
      name: "blog-engine",
      status: "running",
      available: false,
    });
    // The live scans card (the SSE writes it; here the test sets it
    // directly — same payload as the events above).
    scanProgressMap.value = {
      [CREATED_ID]: {
        projectId: CREATED_ID,
        step: "files",
        filesDone: 42,
        filesTotal: 91,
        startedAt: Date.now() - 3_000,
        stepAt: Date.now(),
      },
    };
    const pane = document.createElement("div");
    document.body.appendChild(pane);
    render(
      <ProjectsPane
        projects={[running]}
        loading={false}
        onAdd={() => {}}
        onEdit={() => {}}
        onDelete={() => {}}
      />,
      pane,
    );
    await flush();
    const scanLabel = pane.querySelector(".settings-project-scan-text");
    expect(scanLabel?.textContent).toBe("Scanning — reading files · 42/91");
    expect(pane.querySelector(".scan-ring")).not.toBeNull();
    // NO ADDITIONAL scan chip (the word carries the state) — the
    // source chip stays, though.
    expect(pane.querySelector(".settings-chip.failed")).toBeNull();
    pane.remove();
  });
});

describe("SPEC-023 — modal_failure_shows_full_message_and_retry_relaunches", () => {
  it("failure: offending step + FULL message + Retry scan that relaunches", async () => {
    stubAsyncCreate();
    let closed = 0;
    const container = document.createElement("div");
    document.body.appendChild(container);
    render(<AddProjectModal onClose={() => closed++} />, container);
    await flush();
    await addGithubProject(container);
    await flush();

    // The selected repository block stays displayed in the failure view
    // (mockup 02 — the scan target does not disappear).
    const trackedRepo = container.querySelector(".settings-scan-repo");
    expect(trackedRepo).not.toBeNull();
    expect(trackedRepo?.textContent).toContain("acme/blog-engine");

    // Two steps done, then failure at the log pass (FULL message in
    // user language, duration_ms of scan.failed).
    lastScanEvent.value = {
      event: "scan.progress",
      project_id: CREATED_ID,
      step: "clone",
      files_done: 0,
    };
    await flush();
    lastScanEvent.value = {
      event: "scan.progress",
      project_id: CREATED_ID,
      step: "files",
      files_done: 64,
      files_total: 64,
    };
    await flush();
    lastScanEvent.value = {
      event: "scan.progress",
      project_id: CREATED_ID,
      step: "log",
      files_done: 0,
    };
    await flush();
    const longError =
      "Reading history took longer than the 300 s scan limit. Raise the limit in " +
      "Settings → Advanced, or keep a local copy to scan faster next time.";
    lastScanEvent.value = {
      event: "scan.failed",
      project_id: CREATED_ID,
      error: longError,
      duration_ms: 300_000,
    };
    await flush();

    // The failure view: the offending step ("stopped after 300 s"), the
    // unreached steps ("not reached"), the COMPLETE message in the
    // role="alert" card (never truncated by the UI).
    expect(container.querySelector(".settings-scan-head")?.textContent).toBe(
      "FIRST SCAN — FAILED",
    );
    const failedStep = container.querySelector('[data-step="log"]');
    expect(failedStep?.classList.contains("failed")).toBe(true);
    expect(
      failedStep?.querySelector(".settings-scan-meta")?.textContent,
    ).toBe("stopped after 300 s");
    expect(
      container.querySelector('[data-step="roadmap"] .settings-scan-meta')
        ?.textContent,
    ).toBe("not reached");
    expect(
      container.querySelector('[data-step="write"] .settings-scan-meta')
        ?.textContent,
    ).toBe("not reached");
    const alert = container.querySelector(".settings-scan-alert");
    expect(alert?.getAttribute("role")).toBe("alert");
    expect(alert?.textContent).toBe(longError);
    expect(container.textContent).toContain(
      "it's already in Projects, marked failed",
    );

    // Two actions: Close keeps, Retry scan RELAUNCHES (POST /scan → the
    // modal goes back to steps mode).
    const fetchesBefore = fetchCalls.filter((p) =>
      p === `/api/projects/${CREATED_ID}/scan`,
    ).length;
    const retry = [...container.querySelectorAll("button")].find(
      (b) => b.textContent === "Retry scan",
    )!;
    await click(retry);
    expect(
      fetchCalls.filter((p) => p === `/api/projects/${CREATED_ID}/scan`).length,
    ).toBe(fetchesBefore + 1);
    expect(container.querySelector(".settings-scan-alert")).toBeNull();
    expect(container.querySelector(".settings-scan-head")?.textContent).toBe(
      "FIRST SCAN — LIVE STEPS",
    );
    // The steps are reset (the job restarts from clone).
    expect(container.querySelector('[data-step="clone"]')?.classList.contains("done")).toBe(
      false,
    );

    // Back in tracking mode, the single action closes; the project already
    // exists in the list.
    const closeButton = [...container.querySelectorAll(".settings-modal-foot button")].find(
      (b) => b.textContent === "Close — keep watching in Projects",
    )!;
    await click(closeButton);
    expect(closed).toBe(1);
    container.remove();
  });
});

describe("SPEC-023 — list_row_states_running_failed_done_distinguishable_without_color", () => {
  it("ring+word for running, chip+⚠ for failed, relative time for done", async () => {
    const longError =
      "Reading history took longer than the 300 s scan limit. Raise the limit in " +
      "Settings → Advanced, or keep a local copy to scan faster next time.";
    const running = project({
      id: "p-run",
      name: "katana-site",
      status: "running",
      available: false,
    });
    const failed = project({
      id: "p-fail",
      name: "blog-engine",
      status: "error",
      error: longError,
      available: false,
    });
    const done = project({ id: "p-ok", name: "sample-ui" });
    const { container, unmount } = await mount(() => (
      <ProjectsPane
        projects={[running, failed, done]}
        loading={false}
        onAdd={() => {}}
        onEdit={() => {}}
        onDelete={() => {}}
      />
    ));
    const rows = [...container.querySelectorAll(".settings-project-row")];

    // Running: ring (glyph) + "Scanning — reading history" + elapsed
    // time (scan.started seen in session); NO chip added.
    scanProgressMap.value = {
      "p-run": {
        projectId: "p-run",
        step: "log",
        filesDone: 0,
        startedAt: Date.now() - 12_000,
        stepAt: Date.now() - 1_000,
      },
    };
    await flush();
    expect(rows[0].querySelector(".scan-ring")).not.toBeNull();
    expect(rows[0].querySelector(".settings-project-scan-text")?.textContent).toBe(
      "Scanning — reading history",
    );
    expect(rows[0].querySelector(".settings-project-scan-time")?.textContent).toBe(
      "12 s",
    );
    // NO ADDITIONAL scan chip (the word carries the state) — the
    // source chip stays, though.
    expect(rows[0].querySelector(".settings-chip.failed")).toBeNull();

    // Failed: `failed` chip + ⚠ glyph + message (the DATA is
    // whole in the DOM and in title — the list only truncates the
    // DISPLAY, in CSS 24ch).
    expect(rows[1].querySelector(".settings-chip.failed")?.textContent).toBe(
      "failed",
    );
    expect(rows[1].querySelector(".settings-project-warn")?.textContent).toBe("⚠");
    const errorWhen = rows[1].querySelector(
      ".settings-project-when.err",
    ) as HTMLElement;
    expect(errorWhen?.textContent).toBe(longError);
    expect(errorWhen?.getAttribute("title")).toBe(longError);

    // Done: relative time as before ("2 min ago").
    expect(rows[2].querySelector(".settings-project-when")?.textContent).toBe(
      "2 min ago",
    );
    expect(rows[2].querySelector(".scan-ring")).toBeNull();
    expect(rows[2].querySelector(".settings-chip.failed")).toBeNull();
    unmount();
  });
});

describe("SPEC-023 — mobile_360_running_row_fits", () => {
  // The real layout is not observable in happy-dom (no layout): the
  // guard locks the CSS invariant — at 360 px, the scan line (glyph +
  // step + time) and the menu move to the bottom row, aligned right,
  // WITHOUT a hollow row; the glyph has a fixed size and the step
  // text truncates cleanly (nothing is hard-cut).
  const css = readFileSync(
    resolve(process.cwd(), "src/styles/settings.css"),
    "utf8",
  );

  it("the bottom row exists (640px wrap) and the scan line fits", () => {
    // The existing mobile block: the line moves under the source, aligned
    // right (SPEC-021 structure kept, mockup 06).
    const mobile = css.match(/@media \(max-width: 640px\)\s*\{[\s\S]*\n\}/)?.[0];
    expect(mobile).toBeDefined();
    expect(mobile).toMatch(/\.settings-project-row\s*\{[^}]*flex-wrap:\s*wrap/);
    expect(mobile).toMatch(/\.settings-project-side\s*\{[^}]*margin-left:\s*auto/);
    // Mockup 06: the identity takes the WHOLE first row — the
    // right group (age/error/scan + menu) ALWAYS moves down to the
    // bottom row, aligned right, without a hollow row (wrap alone
    // left the scan line on top at 360 px).
    expect(mobile).toMatch(
      /\.settings-project-identity\s*\{[^}]*flex-basis:\s*100%/,
    );
    // Nothing is cut: the source chip moves under the name instead
    // of being clipped ("github · May" no longer exists).
    expect(mobile).toMatch(/\.settings-project-name\s*\{[^}]*flex-wrap:\s*wrap/);
    // The scan line: FIXED-size glyph, cleanly truncated text.
    const ring = css.match(/\.scan-ring\s*\{[^}]*\}/)?.[0];
    expect(ring).toMatch(/width:\s*0\.7rem/);
    expect(ring).toMatch(/border-radius:\s*50%/);
    const text = css.match(/\.settings-project-scan-text\s*\{[^}]*\}/)?.[0];
    expect(text).toMatch(/overflow:\s*hidden/);
    expect(text).toMatch(/text-overflow:\s*ellipsis/);
    expect(text).toMatch(/white-space:\s*nowrap/);
    // The time does not push the line (flex-shrink: 0).
    expect(css).toMatch(/\.settings-project-scan-time\s*\{[^}]*flex-shrink:\s*0/);
  });
});

describe("SPEC-023 — storage_meta_shows_truthful_active_scans", () => {
  const base = { ...STORAGE_FIXTURE };

  it("during a scan: \"1 scan running · tmp 2.6 MiB (1 directory)\", full glyph", async () => {
    stubApi([
      { match: (p) => p === "/api/projects", data: [] },
      { match: (p) => p === "/api/settings", data: { values: {} } },
      {
        match: (p) => p === "/api/storage",
        data: { ...base, activeScans: 1, tmpBytes: 2_726_298, tmpEntries: 1 },
      },
    ]);
    const { container, unmount } = await mount(() => <StoragePane />);
    await flush();
    const meta = container.querySelector(".settings-storage-scan-meta");
    expect(meta?.textContent).toContain("1 scan running");
    expect(meta?.textContent).toContain("2.6 MiB");
    expect(meta?.textContent).toContain("(1 directory)");
    expect(meta?.querySelector(".scan-meta-dot.active")).not.toBeNull();
    unmount();
  });

  it("after the scan: \"0 scans running · tmp empty\", empty ring", async () => {
    stubApi(DEFAULT_FIXTURES());
    const { container, unmount } = await mount(() => <StoragePane />);
    await flush();
    const meta = container.querySelector(".settings-storage-scan-meta");
    expect(meta?.textContent).toContain("0 scans running");
    expect(meta?.textContent).toContain("empty");
    expect(meta?.textContent).toContain(
      "nothing is left behind, even if the page was closed mid-scan",
    );
    expect(meta?.querySelector(".scan-meta-dot.idle")).not.toBeNull();
    unmount();
  });
});

describe("LanguagePane — SPEC-045", () => {
  /** Resets the app to EN and clears storage between tests. */
  afterEach(() => {
    setLanguage("en");
    document.body.innerHTML = "";
    document.documentElement.removeAttribute("lang");
  });

  /** Mounts the route as in the app (LocationProvider + Router with the
   *  two Settings routes — copy of the SettingsRoute harness above). */
  async function mountRoute(initialUrl: string) {
    window.history.replaceState({}, "", initialUrl);
    return mount(() => (
      <LocationProvider>
        <Router>
          <Route path="/" component={() => null} />
          <Route path="/settings" component={SettingsRoute} />
          <Route path="/settings/:section" component={SettingsRoute} />
          <Route default component={() => null} />
        </Router>
      </LocationProvider>
    ));
  }

  it("the pane: h1 Language, dark native select, five endogenous languages", async () => {
    const { container, unmount } = await mount(() => <LanguagePane />);
    expect(container.querySelector("h1")?.textContent).toBe("Language");
    const select = container.querySelector("select.settings-lang-select");
    expect(select).not.toBeNull();
    // SPEC-027: the native select keeps a class (the dark rule is
    // shared in components.css); the OS draws the open list.
    expect(select!.getAttribute("aria-label")).toBe("Interface language");
    const options = [...select!.querySelectorAll("option")];
    // ENDOGENOUS labels, EN source first, in mockup order.
    expect(options.map((o) => o.textContent)).toEqual([
      "English",
      "Français",
      "Deutsch",
      "Español",
      "Italiano",
    ]);
    expect(options.map((o) => o.value)).toEqual(["en", "fr", "de", "es", "it"]);
    // The help text carries the "to be re-read" caveat and the browser default.
    expect(container.querySelector(".settings-hint")?.textContent).toContain(
      "initial translations",
    );
    expect(container.querySelector(".settings-hint")?.textContent).toContain(
      "browser's language",
    );
    unmount();
  });

  it("changing the select applies IMMEDIATELY (re-renders, no reload, no URL movement)", async () => {
    const urlBefore = window.location.href;
    const { container, unmount } = await mount(() => (
      <div>
        <LanguagePane />
        <SettingsNav active="language" projects={[]} />
      </div>
    ));
    // EN render by default: the nav says "Settings".
    expect(container.querySelector(".settings-nav-caption")?.textContent).toBe(
      "Settings",
    );
    const select = container.querySelector<HTMLSelectElement>(
      "select.settings-lang-select",
    )!;
    select.value = "fr";
    select.dispatchEvent(new Event("change", { bubbles: true }));
    await flush();
    // Immediate application: the nav renders in French, without
    // reload (the URL did not move) and without an Apply button.
    expect(container.querySelector(".settings-nav-caption")?.textContent).toBe(
      "Réglages",
    );
    expect(window.location.href).toBe(urlBefore);
    // The select reflects the new value.
    expect(select.value).toBe("fr");
    unmount();
  });

  it("deep link /settings/language: the pane is rendered, the known URL is not normalized", async () => {
    stubApi(DEFAULT_FIXTURES());
    const { container, unmount } = await mountRoute("/settings/language");
    expect(container.querySelector("h1")?.textContent).toBe("Language");
    expect(window.location.pathname).toBe("/settings/language");
    const current = container.querySelector(
      '.settings-nav a[aria-current="page"]',
    );
    expect(current?.getAttribute("href")).toBe("/settings/language");
    unmount();
  });
});

// ---------------------------------------------------------------------------
// SPEC-061 — nav labels locked to a single line across locales
// ---------------------------------------------------------------------------

describe("SPEC-061 — each label lives in span.settings-nav-label (five languages)", () => {
  // happy-dom computes NO styles (no layout): the guarantee is
  // STRUCTURAL here — every label is carried by the single-line span
  // and the chip stays outside it — while the rule itself is locked by
  // the CSS SOURCE guard below (same posture as filter-focus.test.ts
  // and the ⋯-menu guard). The measured proof (row heights constant
  // EN/FR/DE/ES/IT) lives in the acceptance run on the real render.
  const LABELS: Record<Lang, string[]> = {
    en: ["Projects", "GitHub", "Storage", "Advanced", "Language", "About"],
    fr: ["Projets", "GitHub", "Stockage", "Avancé", "Langue", "À propos"],
    de: ["Projekte", "GitHub", "Speicher", "Erweitert", "Sprache", "Über"],
    es: [
      "Proyectos",
      "GitHub",
      "Almacenamiento",
      "Avanzado",
      "Idioma",
      "Acerca de",
    ],
    it: ["Progetti", "GitHub", "Archiviazione", "Avanzate", "Lingua", "Informazioni"],
  };

  afterEach(() => {
    setLanguage("en");
    document.body.innerHTML = "";
  });

  it("the six labels are inside span.settings-nav-label, exact text, in EN/FR/DE/ES/IT", async () => {
    for (const code of Object.keys(LABELS) as Lang[]) {
      setLanguage(code);
      const { container, unmount } = await mount(() => (
        <SettingsNav active="language" projects={[]} />
      ));

      // Structure: one label span per entry, nothing else carries text
      // in the link (the chip is a separate slot, OUTSIDE the span).
      const links = [...container.querySelectorAll(".settings-nav a")];
      expect(links).toHaveLength(6);
      const spans = links.map((link) =>
        link.querySelector(".settings-nav-label"),
      );
      expect(spans.every((span) => span !== null)).toBe(true);
      expect(spans.map((span) => span!.textContent)).toEqual(LABELS[code]);

      // The chip (Projects) is a SIBLING of the span, never its child.
      const chip = container.querySelector(".settings-nav-count");
      expect(chip).not.toBeNull();
      expect(chip!.closest(".settings-nav-label")).toBeNull();

      // The caption is the caption class, not a label span.
      const caption = container.querySelector(".settings-nav-caption")!;
      expect(caption.classList.contains("settings-nav-label")).toBe(false);
      expect(caption.textContent).toBeTruthy();
      unmount();
    }
  });

  it("a language switch swaps the label INSIDE the same structural slot (span under the same link)", async () => {
    const { container, unmount } = await mount(() => (
      <SettingsNav active="language" projects={[alpha]} />
    ));
    const languageLink = container.querySelector<HTMLAnchorElement>(
      'a[href="/settings/language"]',
    )!;
    expect(languageLink.querySelector(".settings-nav-label")!.textContent).toBe(
      "Language",
    );

    setLanguage("de");
    await flush();
    // The link still carries ONE label span, now in German — the span
    // is the only text slot: no second line is even possible.
    const spans = languageLink.querySelectorAll(".settings-nav-label");
    expect(spans).toHaveLength(1);
    expect(spans[0].textContent).toBe("Sprache");
    unmount();
  });
});

describe("SPEC-061 — CSS source guard (.settings-nav-label + caption)", () => {
  const css = readFileSync(
    resolve(process.cwd(), "src/styles/settings.css"),
    "utf8",
  );

  it("the label rule carries nowrap + hidden + ellipsis + min-width: 0; the caption nowrap", () => {
    // The DESKTOP rule (line starts with the selector — the <640px
    // block's rules are indented and never match).
    const label = css.match(/(^|\n)\.settings-nav-label\s*\{[^}]*\}/)?.[0];
    expect(label).toBeDefined();
    expect(label).toMatch(/white-space:\s*nowrap/);
    expect(label).toMatch(/overflow:\s*hidden/);
    expect(label).toMatch(/text-overflow:\s*ellipsis/);
    expect(label).toMatch(/min-width:\s*0/);

    const caption = css.match(/(^|\n)\.settings-nav-caption\s*\{[^}]*\}/)?.[0];
    expect(caption).toBeDefined();
    expect(caption).toMatch(/white-space:\s*nowrap/);
  });
});

// ---------------------------------------------------------------------------
// SPEC-062 — the language switch screen does not move: the Language pane
// (the ONLY pane displayed at the moment of a language switch) locks its
// geometry across locales — sub and help in a 2-line em slot, guaranteed
// single-line field label, full text in `title`.
// ---------------------------------------------------------------------------

describe("SPEC-062 — Language pane prose lives in clamped 2-line slots (five languages)", () => {
  const TEXTS: Record<Lang, { sub: string; field: string; help: string }> = {
    en: {
      sub: "Interface language — applied immediately, stored on this machine.",
      field: "Language",
      help: "English is the source language.",
    },
    fr: {
      sub: "Langue de l'interface — appliquée immédiatement, gardée sur cette machine.",
      field: "Langue",
      help: "L'anglais est la langue source.",
    },
    de: {
      sub: "Sprache der Oberfläche — sofort angewendet, auf diesem Rechner gespeichert.",
      field: "Sprache",
      help: "Englisch ist die Quellsprache.",
    },
    es: {
      sub: "Idioma de la interfaz — aplicado de inmediato, guardado en esta máquina.",
      field: "Idioma",
      help: "El inglés es el idioma de origen.",
    },
    it: {
      sub: "Lingua dell'interfaccia — applicata immediatamente, salvata su questa macchina.",
      field: "Lingua",
      help: "L'inglese è la lingua di origine.",
    },
  };

  afterEach(() => {
    setLanguage("en");
    document.body.innerHTML = "";
  });

  it("the whole pane is scoped by .settings-language; sub and help carry the full text in `title`", async () => {
    const { container, unmount } = await mount(() => <LanguagePane />);

    // The scope: ONE wrapper carries the pane, so the slot rules stay
    // scoped to this pane (no shared rule is touched).
    expect(container.querySelector(".settings-language")).not.toBeNull();
    expect(
      container.querySelector(".settings-language .settings-pane-head"),
    ).not.toBeNull();

    // Sub: the full text is its `title` (the slot clamps the rendering,
    // the data stays whole) — PaneHeader's `subTitle`, Language pane only.
    const sub = container.querySelector<HTMLParagraphElement>(
      ".settings-language .settings-pane-sub",
    )!;
    expect(sub.textContent).toBe(TEXTS.en.sub);
    expect(sub.getAttribute("title")).toBe(TEXTS.en.sub);

    // Help: same guarantee, set directly by the pane.
    const help = container.querySelector<HTMLParagraphElement>(
      ".settings-language .settings-hint",
    )!;
    expect(help.getAttribute("title")).toBeTruthy();
    expect(help.textContent!.startsWith("English is the source language.")).toBe(
      true,
    );
    unmount();
  });

  it("exact texts (sub, field label, help) across EN/FR/DE/ES/IT — the slots only change their text, never their geometry", async () => {
    for (const code of Object.keys(TEXTS) as Lang[]) {
      setLanguage(code);
      const { container, unmount } = await mount(() => <LanguagePane />);

      const sub = container.querySelector(".settings-language .settings-pane-sub")!;
      expect(sub.textContent).toBe(TEXTS[code].sub);
      expect(sub.getAttribute("title")).toBe(TEXTS[code].sub);

      // The field label: the exact translated text, ONE line slot.
      const label = container.querySelector(
        ".settings-language .settings-field > span",
      )!;
      expect(label.textContent).toBe(TEXTS[code].field);

      // The help: the translated text, with its `title` twin.
      const help = container.querySelector(".settings-language .settings-hint")!;
      expect(help.textContent!.startsWith(TEXTS[code].help)).toBe(true);
      expect(help.getAttribute("title")).toBe(help.textContent);

      // The select stays the select (stable by construction, SPEC-027).
      expect(
        container.querySelector(".settings-language select.settings-lang-select"),
      ).not.toBeNull();
      unmount();
    }
  });
});

describe("SPEC-062 — CSS source guard (.settings-language slots)", () => {
  const css = readFileSync(
    resolve(process.cwd(), "src/styles/settings.css"),
    "utf8",
  );

  it("sub + help: 2-line em slot (min-height 3em, clamp 2) — scoped to .settings-language", () => {
    // The DESKTOP rule (line starts with the selector — the <640px
    // block's rules are indented and never match).
    const slot = css.match(
      /(^|\n)\.settings-language \.settings-pane-sub,\n\.settings-language \.settings-hint\s*\{[^}]*\}/,
    )?.[0];
    expect(slot).toBeDefined();
    expect(slot).toMatch(/min-height:\s*3em/);
    expect(slot).toMatch(/display:\s*-webkit-box/);
    expect(slot).toMatch(/-webkit-line-clamp:\s*2/);
    expect(slot).toMatch(/-webkit-box-orient:\s*vertical/);
    expect(slot).toMatch(/overflow:\s*hidden/);
  });

  it("field label: guaranteed single line (nowrap + hidden + ellipsis + min-width: 0)", () => {
    const label = css.match(
      /(^|\n)\.settings-language \.settings-field > span\s*\{[^}]*\}/,
    )?.[0];
    expect(label).toBeDefined();
    expect(label).toMatch(/white-space:\s*nowrap/);
    expect(label).toMatch(/overflow:\s*hidden/);
    expect(label).toMatch(/text-overflow:\s*ellipsis/);
    expect(label).toMatch(/min-width:\s*0/);
  });

  it("the slot rules are scoped: the base sub/hint rules never gain a clamp", () => {
    // The contract is the Language pane ONLY: the other panes keep
    // their content-driven height. The base .settings-pane-sub /
    // .settings-hint rules (SPEC-021) must never carry the slot —
    // only the .settings-language scope does.
    for (const m of css.matchAll(/(^|\n)\.(settings-pane-sub|settings-hint)\s*\{[^}]*\}/g)) {
      expect(m[0]).not.toMatch(/-webkit-line-clamp|min-height:\s*3em/);
    }
  });
});
