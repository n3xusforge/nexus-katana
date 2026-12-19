// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { render } from "preact";
import type { VNode } from "preact";
import AutoRefreshControl from "./AutoRefreshControl";
import CommitFilters from "./CommitFilters";
import SearchView from "./SearchView";
import { projectsData } from "../lib/stores";
import type { ProjectInfo } from "../lib/generated/ProjectInfo";
import {
  AUTO_REFRESH_INTERVALS_MS,
  setAutoRefreshEnabled,
  setAutoRefreshIntervalMs,
} from "../lib/shell-state";
import { readFileSync, statSync } from "node:fs";
import { resolve } from "node:path";

// api module mock (hoisted by vitest before the imports): SearchView and
// the stores went through it — the view reads authors/pagination/commits;
// a fetch failure is not an assertion (the error banner is out of
// scope here). SearchView also reads useLocation: a bare context is
// enough (no Router in this guard).
vi.mock("../lib/api", () => ({
  ApiError: class ApiError extends Error {
    failure: unknown;
    constructor(failure: unknown) {
      super("api");
      this.failure = failure;
    }
  },
  fetchGlobalCommits: vi.fn(async () => ({
    authors: [],
    commits: [],
    pagination: { page: 1, pages: 1, total: 0 },
  })),
  fetchProjects: vi.fn(async () => []),
  fetchSettings: vi.fn(async () => ({})),
  fetchSummary: vi.fn(async () => ({})),
  networkFailure: vi.fn(() => ({ code: "network", message: "boom" })),
}));
vi.mock("preact-iso", () => ({
  useLocation: () => ({ query: {}, route: () => {} }),
}));

// Source guard on tokens.css. The `?raw` form suggested by the spec
// is not honest under vitest: the `.css?raw` import is intercepted
// by CSS stubbing (css disabled by default) and returns an EMPTY STRING,
// and `import.meta.url` is not reliable here (the web-transform pipeline
// resolves it to the happy-dom origin http://localhost:3000, not a disk
// path). The file is therefore read from disk from the tests cwd (ui/
// locally as in CI, working-directory: ui — fallback to ui/ if run from
// the root); the guarantee is identical (the declaration can no longer
// disappear without a failure).
const tokensCss = readFileSync(
  [
    resolve(process.cwd(), "src/styles/tokens.css"),
    resolve(process.cwd(), "ui/src/styles/tokens.css"),
  ].find((p) => {
    try {
      return statSync(p).isFile();
    } catch {
      return false;
    }
  }) ?? "src/styles/tokens.css",
  "utf8",
);

/**
 * SPEC-027 — guard of the three native selects' NON-CSS contract (the
 * CSS, it, is guarded by the visual pass and the source guard below).
 * DOM and classes frozen (contract 3): `.auto-refresh-interval` (1
 * select, aria-label + options), the commit filter's `.filter-select`
 * (2 selects, `All authors` first + provided authors) and the Search
 * view's SCOPE `.filter-select` (SPEC-047: `All projects` first +
 * provided projects). This test prevents losing accessibility or
 * options when touching the components — it does NOT test the dark
 * rendering (happy-dom does not compute `color-scheme` nor native
 * styles); see the spec's manual browser + desktop pass.
 */

function mount(ui: () => VNode) {
  const container = document.createElement("div");
  document.body.appendChild(container);
  render(ui(), container);
  return {
    select: (cls: string) => container.querySelector(`select.${cls}`),
    html: () => container.innerHTML,
    unmount: () => render(null, container),
  };
}

describe("native-selects — the three selects' non-CSS contract (SPEC-027)", () => {
  beforeEach(() => {
    // happy-dom under vitest does not expose localStorage here (window
    // without storage): persisted-signal falls back to memory via
    // hasStorage() — the tested state is the component's default
    // behavior, not the persistence (guarded by persisted-signal.test.ts).
    setAutoRefreshEnabled(true);
    setAutoRefreshIntervalMs(60_000);
  });

  afterEach(() => {
    vi.unstubAllGlobals();
    document.body.innerHTML = "";
  });

  it("the topbar interval keeps its class, its aria-label and renders 60s/10min", async () => {
    const view = mount(() => <AutoRefreshControl />);
    const select = view.select("auto-refresh-interval");
    expect(select).not.toBeNull();

    // Accessibility non-regression: the exact aria-label is frozen.
    expect(select!.getAttribute("aria-label")).toBe("Auto-refresh interval");

    // Real options = AUTO_REFRESH_INTERVALS_MS, in the component's order.
    const options = [...select!.querySelectorAll("option")];
    expect(options.map((o) => o.textContent)).toEqual(["60s", "10min"]);
    expect(options.map((o) => o.value)).toEqual(
      AUTO_REFRESH_INTERVALS_MS.map(String),
    );
    view.unmount();
  });

  it("the commit filter keeps .filter-select, All authors first, authors rendered", async () => {
    vi.stubGlobal(
      "fetch",
      vi.fn(async () => ({
        json: async () => ({ ok: true, data: { authors: ["alice", "bob"] } }),
      })),
    );
    const view = mount(() => <CommitFilters projectId="p1" onSearch={() => {}} />);

    // The fetch → signal → re-render chain goes through the microtasks and
    // preact's effect scheduler (rAF, not covered by the fake timers)
    // : we wait for the promised state in real timers.
    await vi.waitFor(() => {
      const options = [
        ...view.select("filter-select")!.querySelectorAll("option"),
      ];
      expect(options.slice(1).map((o) => o.textContent)).toEqual([
        "alice",
        "bob",
      ]);
    });

    const select = view.select("filter-select")!;
    const options = [...select.querySelectorAll("option")];
    expect(options[0].textContent).toBe("All authors");
    expect(options[0].value).toBe("");

    // The neighboring input does not move (contract: the rule unifies the
    // selects, not the input) — unchanged DOM.
    expect(view.html()).toContain("filter-input");
    view.unmount();
  });

  it("the Search view's scope keeps .filter-select, All projects first, projects rendered", () => {
    // The project list is already hydrated: the select renders the names,
    // without reloading (loadProjects is short-circuited by SearchView).
    const asProject = (id: string, name: string) =>
      ({ id, name, status: "ok" }) as unknown as ProjectInfo;
    projectsData.value = [asProject("3", "alpha"), asProject("11", "bravo")];
    const view = mount(() => <SearchView />);

    const select = view.select("filter-select")!;
    expect(select).not.toBeNull();
    // Accessibility is frozen: the scope's aria-label.
    expect(select.getAttribute("aria-label")).toBe("Search scope");

    const options = [...select.querySelectorAll("option")];
    // "All projects" first, semantically-empty `all` value (no
    // `project=` parameter sent).
    expect(options[0].textContent).toBe("All projects");
    expect(options[0].value).toBe("all");
    expect(options.slice(1).map((o) => o.textContent)).toEqual([
      "alpha",
      "bravo",
    ]);
    expect(options.slice(1).map((o) => o.value)).toEqual(["3", "11"]);

    // NO author select in the view (contract 4 — locked mockup):
    // A SINGLE select on the page.
    expect(view.html().match(/<select/g)?.length).toBe(1);
    // The neighboring input keeps the common rule (the contract unifies
    // the selects, not the input) — unchanged DOM.
    expect(view.html()).toContain("filter-input");
    view.unmount();
    projectsData.value = null;
  });

  it("source guard: color-scheme: dark is declared in tokens.css's :root", () => {
    // Stated honesty: happy-dom does not compute `color-scheme` — this
    // test guards the DECLARATION at the source (it can no longer
    // disappear without a failure); the BEHAVIOR (dark open list) stays
    // proven by the spec's manual browser + desktop pass.
    expect(tokensCss).toMatch(/:root\s*\{[^}]*color-scheme:\s*dark/s);
  });
});
