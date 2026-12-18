// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { readFileSync, statSync } from "node:fs";
import { resolve } from "node:path";
import { render } from "preact";
import { LocationProvider, Router, Route } from "preact-iso";
import DashboardRoute from "./routes/dashboard";
import ProjectRoute from "./routes/project";
import { projectsData, summaryData } from "./lib/stores";
import {
  lastScanEvent,
  lastScanFailure,
  scanJobsInFlight,
  scanProgressMap,
} from "./lib/scan-progress";
import type { ProjectInfo } from "./lib/generated/ProjectInfo";
import type { ProjectSummary } from "./lib/generated/ProjectSummary";

/**
 * SPEC-030 — the desktop's scroll port (the scrollbar no longer crosses
 * the title bar; the web does not move a pixel).
 *
 * Two guards, both honest about happy-dom's limits:
 *
 * 1. SOURCE guard on the stylesheets (the rendered DOM is already
 *    frozen, identically, by the whole existing suite that passes
 *    unchanged — no class, no element changed): the four
 *    rules gated under `.desktop-app` (exact selectors — the class is
 *    set ON `<body>` by AppShell, hence `body.desktop-app` and not
 *    `.desktop-app body`, and the `#app` link without which the content
 *    would be cut with NO scrollbar at all) and `html { height: 100% }`
 *    in base.css. happy-dom does NOT compute layout: this
 *    guard freezes the SOURCE, not the pixels — same posture as SPEC-027
 *    (`color-scheme`) and SPEC-028 (GTK behavior); the real
 *    geometry (thumb under the topbar, 12 px, pinned footer) stays proven
 *    by the spec's manual desktop + browser pass.
 *
 * 2. Back to top on navigation (contract 4): the `.app-content` port
 *    is recreated per route (each route renders its own AppShell →
 *    Preact replaces the subtree), so a push navigates to a FRESH port
 *    whose `scrollTop` is 0. The test mounts the REAL
 *    dashboard/project routes under a `LocationProvider` + `Router`
 *    like the app (settings-view.test.tsx pattern) and navigates via a
 *    REAL click on a dashboard link (the real mechanism: preact-iso
 *    intercepts the click → pushState → `wasPush` → its `scrollTo(0, 0)`
 *    becomes a harmless no-op on desktop, the window no longer
 *    scrolling, and keeps serving the web). It protects the property
 *    even if a refactor brought a persistent AppShell above the
 *    Router — that is its reason for being. Back navigation does NOT
 *    restore the position (accepted and stated consequence, contract 4:
 *    the native restoration targets the document, which no longer
 *    scrolls; the recreated port starts at 0 — the web, it, keeps it).
 */

// Source guard on the stylesheets. The `?raw` form is not honest under
// vitest: the `.css?raw` import is intercepted by CSS stubbing (css
// disabled by default) and returns an EMPTY STRING. The files are read
// from disk from the tests cwd (ui/ locally as in CI,
// working-directory: ui — fallback to ui/ if run from the root);
// the guarantee is identical (the rule can no longer disappear without
// a failure) — same pattern as native-selects.test.tsx.
function readStyle(relative: string): string {
  const path = [
    resolve(process.cwd(), relative),
    resolve(process.cwd(), "ui", relative),
  ].find((p) => {
    try {
      return statSync(p).isFile();
    } catch {
      return false;
    }
  });
  return readFileSync(path ?? resolve(process.cwd(), relative), "utf8");
}

const baseCss = readStyle("src/styles/base.css");
const layoutCss = readStyle("src/styles/layout.css");

/** Flattens whitespace: the guard freezes the rules, not their indentation. */
const flat = (css: string): string => css.replace(/\s+/g, " ");

/** Lets signals, promises and the effect scheduler flush
 *  (simulated timers — two rounds cover effect → fetch → re-render). */
async function flush() {
  for (let round = 0; round < 2; round++) {
    await vi.advanceTimersByTimeAsync(30);
    await vi.advanceTimersByTimeAsync(0);
  }
}

/** Simulates a click on an element (bubbling, like a real click). */
async function click(el: Element) {
  el.dispatchEvent(new MouseEvent("click", { bubbles: true }));
  await flush();
}

/** Projects a test ProjectInfo (real fields of the ts-rs DTO).
 *  hasReadme: false and empty roadmapGlobs → no doc fetch: the detail
 *  page stays on skeletons + failure banners, which is enough — the
 *  test's subject is the PORT, not the content. */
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
    blacklist: [],
    testsGlobs: [],
    roadmapGlobs: [],
    color: null,
    legacyId: null,
    importedUntil: null,
    createdAt: "2026-01-01T00:00:00Z",
    updatedAt: "2026-01-01T00:00:00Z",
    available: true,
    hasReadme: false,
    headHash: "abc1234",
    hashFull: "abc1234def5678",
    lastScannedAt: null,
    ...overrides,
  };
}

/** Zeros shared by Totals (8 golden keys) and ProjectSummary. */
const ZEROS = {
  totalLines: BigInt(0),
  codeLines: BigInt(0),
  testLines: BigInt(0),
  added: BigInt(0),
  deleted: BigInt(0),
  testAdded: BigInt(0),
  testDeleted: BigInt(0),
  commits: BigInt(0),
};

/** A project in /api/summary (ProjectSummary, exact golden keys) —
 *  zeros everywhere: counters without animation, empty sparklines. */
const ALPHA_SUMMARY: ProjectSummary = {
  id: "p-alpha",
  name: "alpha",
  path: "/repos/alpha",
  available: true,
  hasReadme: false,
  ...ZEROS,
  roadmap: null,
};

/** Fetch stub: ONE line answers 200, everything else REJECTS. Each
 *  caller of the two routes catches its failures (banners/skeletons) —
 *  no real fetch is attempted. */
function stubFetch() {
  vi.stubGlobal(
    "fetch",
    ((path: string, init?: { method?: string }) => {
      const ok =
        (init?.method ?? "GET") === "GET" && String(path) === "/api/projects";
      if (ok) {
        return Promise.resolve({
          ok: true,
          status: 200,
          json: () => Promise.resolve({ ok: true, data: [] }),
        });
      }
      const summary = String(path).startsWith("/api/summary?days=");
      if (summary) {
        return Promise.resolve({
          ok: true,
          status: 200,
          json: () =>
            Promise.resolve({
              ok: true,
              data: {
                totals: { ...ZEROS },
                projects: [ALPHA_SUMMARY],
                days: 7,
              },
            }),
        });
      }
      const project404 = String(path) === "/api/projects/p-alpha";
      if (project404) {
        return Promise.resolve({
          ok: true,
          status: 200,
          json: () => Promise.resolve({ ok: true, data: project({}) }),
        });
      }
      const activity = String(path).startsWith("/api/dashboard/activity?days=");
      if (activity) {
        return Promise.resolve({
          ok: true,
          status: 200,
          json: () => Promise.resolve({ ok: true, data: { days: 7, daily: [] } }),
        });
      }
      return Promise.reject(new Error(`unexpected fetch: ${path}`));
    }) as unknown as typeof fetch,
  );
}

/** Mounts the routes like the app: LocationProvider + Router with the
 *  REAL route components (dashboard + detail). */
async function mountRouter(initialUrl: string) {
  window.history.replaceState({}, "", initialUrl);
  const container = document.createElement("div");
  document.body.appendChild(container);
  render(
    <LocationProvider>
      <Router>
        <Route path="/" component={DashboardRoute} />
        <Route path="/project/:id" component={ProjectRoute} />
        <Route default component={() => null} />
      </Router>
    </LocationProvider>,
    container,
  );
  await flush();
  return {
    container,
    port: () => container.querySelector<HTMLElement>(".app-content")!,
    unmount: () => render(null, container),
  };
}

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
  // Signals are global: reset so nothing leaks.
  summaryData.value = null;
  projectsData.value = null;
  scanProgressMap.value = {};
  scanJobsInFlight.value = 0;
  lastScanEvent.value = null;
  lastScanFailure.value = null;
  document.body.innerHTML = "";
});

describe("SPEC-030 — scroll port source guard", () => {
  it("html { height: 100% } is declared in base.css (root link, global)", () => {
    // The spec's ONLY global rule: inert outside desktop (body stays
    // height:auto) — its mere presence is guarded here.
    const htmlBlock = baseCss.match(/(^|\n)html\s*\{[^}]*\}/)?.[0];
    expect(htmlBlock).toBeDefined();
    expect(flat(htmlBlock!)).toContain("height: 100%;");
  });

  it("the four SPEC-030 rules live in layout.css, gated under .desktop-app", () => {
    const css = flat(layoutCss);
    // EXACT selectors (opposable amendments to the mockup review):
    // `body.desktop-app` (the class is set ON <body> by AppShell —
    // `.desktop-app body` would never match) and the `#app` link
    // (without it, .app falls on a height:auto parent and overflow:hidden
    // cuts the content with NO scrollbar at all).
    expect(css).toContain(
      "body.desktop-app { height: 100%; overflow: hidden; }",
    );
    expect(css).toContain("body.desktop-app #app { height: 100%; }");
    expect(css).toContain("body.desktop-app .app { height: 100%; }");
    expect(css).toContain(
      "body.desktop-app .app-content { min-height: 0; overflow-y: auto; }",
    );
    // The mockup prefix `html.spec30` did not follow the copy (the
    // rules live gated under .desktop-app, not under a marker).
    expect(css).not.toContain("spec30");
  });

  it("the web keeps its 6px scrollbar (no desktop width leaks to the global scope)", () => {
    const base = flat(baseCss);
    expect(base).toContain("::-webkit-scrollbar { width: 6px; height: 6px; }");
    // SPEC-028's 12px rule stays gated under .desktop-app (it now covers
    // the port, a descendant of body.desktop-app) — never global.
    expect(flat(layoutCss)).toContain(
      ".desktop-app ::-webkit-scrollbar { width: 12px; }",
    );
    const globalTwelve = base.match(
      /(^|\n)\s*::-webkit-scrollbar\s*\{[^}]*width:\s*12px/,
    );
    expect(globalTwelve).toBeNull();
  });
});

describe("SPEC-030 — the port is recreated per route: back to top", () => {
  it("opening a project from a scrolled list shows the top (scrollTop 0 on a FRESH port)", async () => {
    stubFetch();
    const view = await mountRouter("/");
    const before = view.port();
    expect(before).not.toBeNull();
    // happy-dom stores scrollTop without computing layout (no
    // clamp): the set value is read back as is — that is the scenario's
    // starting point, not a geometry proof.
    before.scrollTop = 400;
    expect(before.scrollTop).toBe(400);

    // The REAL navigation mechanism: click on the dashboard's project
    // row (an <a href="/project/p-alpha">) — preact-iso intercepts
    // (pushState, wasPush) and the router pushes its page.
    const link = view.container.querySelector<HTMLAnchorElement>(
      'a.project-row[href="/project/p-alpha"]',
    );
    expect(link).not.toBeNull();
    await click(link!);

    expect(window.location.pathname).toBe("/project/p-alpha");
    // The detail route is indeed rendered (crumb or title with the project
    // name once fetchProject resolves).
    await flush();
    expect(view.container.textContent).toContain("alpha");

    const after = view.port();
    // The port is a NEW ELEMENT: that is the very mechanism of the desktop
    // back-to-top (AppShell recreated per route). A refactor that brought
    // a persistent AppShell above the Router would reuse
    // this element with its scrollTop — that is exactly the regression
    // this test catches.
    expect(after).not.toBe(before);
    expect(after.scrollTop).toBe(0);
    view.unmount();
  });

  it("back navigation: the position is not restored (new port at 0 — accepted gap, contract 4)", async () => {
    stubFetch();
    const view = await mountRouter("/");
    const before = view.port();
    before.scrollTop = 400;
    const link = view.container.querySelector<HTMLAnchorElement>(
      'a.project-row[href="/project/p-alpha"]',
    )!;
    await click(link!);
    expect(window.location.pathname).toBe("/project/p-alpha");
    await flush();
    const detail = view.port();
    expect(detail).not.toBe(before);

    // Back push: history.back() → popstate (happy-dom dispatches
    // the same-document event for pushState entries) → the router
    // re-mounts the dashboard, FRESH port at 0. The 400 position is NOT
    // restored: the native restoration targets the document, which no
    // longer scrolls under desktop — accepted and stated consequence
    // (contract 4); the web, it, keeps it via the router's scrollTo on
    // the next push.
    window.history.back();
    await flush();
    expect(window.location.pathname).toBe("/");
    const back = view.port();
    expect(back).not.toBe(detail);
    expect(back.scrollTop).toBe(0);
    view.unmount();
  });

  it("the existing UI suite passes unchanged: the rendered DOM stays free of desktop classes outside Tauri", async () => {
    // Contract 5 (web unchanged): AppShell sets .desktop-app only under
    // Tauri (isTauriDesktop) — outside Tauri, NO class on <body>: the
    // web matches NONE of the spec's rules, its DOM is identical (the
    // whole existing suite passes unchanged, the rest of this file
    // touches no component).
    stubFetch();
    const view = await mountRouter("/");
    expect(document.body.classList.contains("desktop-app")).toBe(false);
    expect(document.body.getAttribute("class")).toBeNull();
    view.unmount();
  });
});
