// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Mock } from "vitest";
import { render } from "preact";
import DashboardView from "./DashboardView";
import ProjectsPane, { FILTER_THRESHOLD } from "./settings/ProjectsPane";
import {
  FILTER_THRESHOLD as SHARED_THRESHOLD,
  matchesProjectFilter,
  projectSourceLine,
} from "../lib/project-filter";
import { projectsData, summaryData } from "../lib/stores";
import {
  lastScanEvent,
  lastScanFailure,
  scanJobsInFlight,
  scanProgressMap,
} from "../lib/scan-progress";
import type { ProjectInfo } from "../lib/generated/ProjectInfo";
import type { ProjectSummary } from "../lib/generated/ProjectSummary";
import type { Totals } from "../lib/generated/Totals";

/**
 * SPEC-048 — filter of the dashboard's "// Projects" grid.
 *
 * Three parts:
 * - the SHARED semantics (lib/project-filter.ts): a single
 *   implementation for Settings › Projects and the dashboard — case,
 *   trim, search over name + source (local path or
 *   `owner/repo@ref`), empty needle = everything; the FILTER_THRESHOLD
 *   = 6 threshold is re-exported by ProjectsPane (the pane's historical
 *   API stays intact);
 * - the dashboard mounted with its real stores: display threshold 6,
 *   live filtering on every keystroke (no debounce, no network beyond
 *   the initial loads), title counter kept at the TOTAL, unchanged
 *   sort order, no-result state (dedicated message, grid that
 *   makes room, hidden Totals), back to empty = everything;
 * - SPEC-051 — the COLLAPSIBLE magnifier: the field exists only open
 *   (click on the rail-glyph button, auto focus), three collapses
 *   (Escape, blur with an empty field, click elsewhere), an active
 *   query collapsed = filtering continues + accent button;
 * - SPEC-057 — the "sorted by activity" meta is REMOVED: the magnifier
 *   is the LAST child of the row (right edge, closed as well as open)
 *   and, variant B, the 📝 button and the README column leave the grid.
 */

/** Lets signals, promises and the effect scheduler flush
 *  (simulated timers — two rounds cover effect → fetch → re-render). */
async function flush() {
  for (let round = 0; round < 2; round++) {
    await vi.advanceTimersByTimeAsync(30);
    await vi.advanceTimersByTimeAsync(0);
  }
}

/** Projects a test ProjectInfo (real fields of the ts-rs DTO). */
function info(overrides: Partial<ProjectInfo>): ProjectInfo {
  return {
    id: "p-x",
    name: "x",
    path: "/repos/x",
    sourceKind: "local",
    source: { kind: "local", path: "/repos/x" },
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

/** A /api/summary project (ProjectSummary, exact golden keys). */
function summaryOf(info_: ProjectInfo, commits: number): ProjectSummary {
  return {
    id: info_.id,
    name: info_.name,
    path: info_.path,
    available: true,
    hasReadme: info_.hasReadme,
    ...ZEROS,
    commits: BigInt(commits),
    roadmap: null,
  };
}

/** Mockup 01 dataset: 8 projects — 5 github sources `acme/*` (the
 *  "acme" query matches the SOURCE, which the row does not display) and
 *  3 local ones. Decreasing commits: the sort order is known. */
const GITHUB_INFOS = [
  info({
    id: "p-atlas-web",
    name: "atlas-web",
    path: "/mirrors/acme/atlas-web",
    sourceKind: "github",
    source: { kind: "github", owner: "acme", repo: "atlas-web", ref: "main" },
  }),
  info({
    id: "p-atlas-cli",
    name: "atlas-cli",
    path: "/mirrors/acme/atlas-cli",
    sourceKind: "github",
    source: { kind: "github", owner: "acme", repo: "atlas-cli", ref: "v2" },
  }),
  info({
    id: "p-atlas-api",
    name: "atlas-api",
    path: "/mirrors/acme/atlas-api",
    sourceKind: "github",
    source: { kind: "github", owner: "acme", repo: "atlas-api", ref: "main" },
  }),
  info({
    id: "p-atlas-docs",
    name: "atlas-docs",
    path: "/mirrors/acme/atlas-docs",
    sourceKind: "github",
    source: { kind: "github", owner: "acme", repo: "atlas-docs", ref: "main" },
  }),
  info({
    id: "p-orbit-site",
    name: "orbit-site",
    path: "/mirrors/acme/orbit-site",
    sourceKind: "github",
    source: { kind: "github", owner: "acme", repo: "orbit-site", ref: "main" },
  }),
];

const LOCAL_INFOS = [
  info({ id: "p-nexus", name: "nexus-katana", path: "/repos/nexus-katana" }),
  info({ id: "p-renames", name: "renames-lab", path: "/repos/renames-lab" }),
  info({
    id: "p-merge-play",
    name: "merge-commit-play",
    path: "/repos/merge-commit-play",
  }),
];

const EIGHT_INFOS = [...GITHUB_INFOS, ...LOCAL_INFOS];
const EIGHT_COMMITS = [60, 50, 40, 30, 20, 10, 9, 8];

const TOTALS: Totals = {
  ...ZEROS,
  totalLines: BigInt(1234),
  commits: BigInt(227),
};

/** Fetch stub: the dashboard's four endpoints answer the
 *  `infos` dataset (truncated to `count`) — no real fetch, no network.
 *  Returns the vi.fn mock (call counting). */
function stubDashboardFetch(infos: ProjectInfo[]) {
  const list = infos.slice();
  const summaries = list.map((p, i) => summaryOf(p, EIGHT_COMMITS[i] ?? 0));
  return vi.fn((path: string, init?: { method?: string }) => {
    if (
      (init?.method ?? "GET") === "GET" &&
      String(path) === "/api/projects"
    ) {
      return Promise.resolve({
        ok: true,
        status: 200,
        json: () => Promise.resolve({ ok: true, data: list }),
      });
    }
    if (String(path).startsWith("/api/summary?days=")) {
      return Promise.resolve({
        ok: true,
        status: 200,
        json: () =>
          Promise.resolve({
            ok: true,
            data: { totals: { ...TOTALS }, projects: summaries, days: 7 },
          }),
      });
    }
    if (String(path).startsWith("/api/dashboard/activity?days=")) {
      return Promise.resolve({
        ok: true,
        status: 200,
        json: () =>
          Promise.resolve({ ok: true, data: { days: 7, daily: [] } }),
      });
    }
    return Promise.reject(new Error(`unexpected fetch: ${path}`));
  }) as unknown as Mock & typeof fetch;
}

/** Mounts the REAL DashboardView (global stores fed by the stub
 *  fetch, real path: initial loads then hydration). */
async function mountDashboard(infos: ProjectInfo[]) {
  const fetchMock = stubDashboardFetch(infos);
  vi.stubGlobal("fetch", fetchMock);
  const container = document.createElement("div");
  document.body.appendChild(container);
  render(<DashboardView />, container);
  await flush();
  return {
    container,
    fetchMock: fetchMock as unknown as Mock,
    input: () =>
      container.querySelector<HTMLInputElement>(".projects-filter input")!,
    /** SPEC-051: opens the magnifier (click on the collapsed button) and
     *  flushes — the SPEC-048 field exists only OPEN. */
    toggle: async () => {
      container
        .querySelector<HTMLButtonElement>(".projects-filter-toggle")!
        .dispatchEvent(new MouseEvent("click", { bubbles: true }));
      await flush();
    },
    rows: () => [
      ...container.querySelectorAll<HTMLAnchorElement>("a.project-row"),
    ],
    unmount: () => render(null, container),
  };
}

/** Types a value into the filter field (a single input event —
 *  client-side live, no debounce). */
async function type(input: HTMLInputElement, value: string) {
  input.value = value;
  input.dispatchEvent(new Event("input", { bubbles: true }));
  await flush();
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

describe("shared semantics (lib/project-filter.ts)", () => {
  it("the threshold is unique and equals 6 (lib + ProjectsPane re-export)", () => {
    expect(FILTER_THRESHOLD).toBe(6);
    expect(SHARED_THRESHOLD).toBe(6);
  });

  it("empty needle (or spaces only) = everything", () => {
    const p = EIGHT_INFOS[0];
    for (const needle of ["", "   ", "\t"]) {
      expect(matchesProjectFilter(p, needle)).toBe(true);
    }
  });

  it("case-insensitive and trimmed on both ends", () => {
    const p = LOCAL_INFOS[0];
    expect(matchesProjectFilter(p, "NEXUS")).toBe(true);
    expect(matchesProjectFilter(p, "  nexus  ")).toBe(true);
    expect(matchesProjectFilter(p, "  NEXUS\t")).toBe(true);
    expect(matchesProjectFilter(p, "nexus-katana")).toBe(true);
    expect(matchesProjectFilter(p, "xus-KAT")).toBe(true);
  });

  it("searches the source: local path OR owner/repo@ref", () => {
    const local = LOCAL_INFOS[0];
    expect(projectSourceLine(local)).toBe("/repos/nexus-katana");
    expect(matchesProjectFilter(local, "/repos/nexus")).toBe(true);

    const github = GITHUB_INFOS[1];
    expect(projectSourceLine(github)).toBe("acme/atlas-cli@v2");
    expect(matchesProjectFilter(github, "acme")).toBe(true);
    expect(matchesProjectFilter(github, "acme/atlas-cli@v2")).toBe(true);
    expect(matchesProjectFilter(github, "atlas-cli@")).toBe(true);
  });

  it("name + source concatenated: a straddling needle matches", () => {
    const p = info({
      id: "p-fusion",
      name: "fusion",
      path: "/repos/fusion",
      source: { kind: "github", owner: "acme", repo: "fusion", ref: "main" },
    });
    // "fusion acme" exists in neither the name nor the source alone.
    expect(matchesProjectFilter(p, "fusion acme")).toBe(true);
    expect(matchesProjectFilter(p, "fusion/acme")).toBe(false);
  });

  it("sans correspondance : false", () => {
    for (const p of EIGHT_INFOS) {
      expect(matchesProjectFilter(p, "wgpu")).toBe(false);
    }
  });
});

describe("DashboardView — filter of the \"// Projects\" grid", () => {
  it("below the threshold (5 projects): no filter or magnifier button, the row carries only the title", async () => {
    const { container, unmount } = await mountDashboard(
      EIGHT_INFOS.slice(0, FILTER_THRESHOLD - 1),
    );
    expect(container.querySelector(".projects-filter")).toBeNull();
    expect(container.querySelector(".projects-filter-toggle")).toBeNull();
    // SPEC-057: the sort meta is REMOVED at every width — below the
    // threshold, the header row contains ONLY the title.
    expect(container.querySelector(".projects-meta")).toBeNull();
    const head = container.querySelector(".projects-section-head")!;
    expect(head.children).toHaveLength(1);
    expect(head.children[0].className).toContain("section-slash");
    expect(container.querySelectorAll("a.project-row")).toHaveLength(5);
    unmount();
  });

  it("from 6 projects on: the magnifier is the LAST child of the row (right edge); open, the field in the same spot", async () => {
    const { container, toggle, input, unmount } = await mountDashboard(
      EIGHT_INFOS,
    );
    // Closed: the SPEC-057 meta no longer exists and the magnifier button
    // is the LAST child of the row — space-between pins it to the right
    // edge, aligned with the grid (the exact geometry stays with the
    // manual pass; the DOM order is the reference here).
    const head = container.querySelector(".projects-section-head")!;
    expect(container.querySelector(".projects-meta")).toBeNull();
    let children = [...head.children].map((el) => el.className);
    expect(children.indexOf("projects-filter-toggle")).toBeGreaterThan(
      children.findIndex((c) => c.includes("section-slash")),
    );
    expect(children[children.length - 1]).toBe("projects-filter-toggle");
    // Open: the `.projects-filter` box takes the SAME last-child
    // spot — pinned right edge, extension to the left —,
    // same field attributes.
    await toggle();
    expect(container.querySelector(".projects-meta")).toBeNull();
    children = [...head.children].map((el) => el.className);
    expect(children.indexOf("projects-filter")).toBeGreaterThan(
      children.findIndex((c) => c.includes("section-slash")),
    );
    expect(children[children.length - 1]).toBe("projects-filter");
    expect(input().getAttribute("placeholder")).toBe("Filter projects…");
    expect(input().getAttribute("aria-label")).toBe("Filter projects");
    unmount();
  });

  it("live filtering over name + source: \"acme\" leaves only the 5 github ones", async () => {
    const { toggle, input, rows, unmount } = await mountDashboard(EIGHT_INFOS);
    await toggle();
    expect(rows()).toHaveLength(8);
    await type(input(), "acme");
    // The source matches even though NO dashboard row displays it.
    expect(rows()).toHaveLength(5);
    for (const row of rows()) {
      expect(GITHUB_INFOS.some((g) => g.id === row.dataset.projectId)).toBe(
        true,
      );
    }
    unmount();
  });

  it("the title counter stays at the TOTAL (never the filtered count)", async () => {
    const { container, toggle, input, unmount } = await mountDashboard(
      EIGHT_INFOS,
    );
    await toggle();
    const count = () =>
      container.querySelector(".section-slash-count")?.textContent;
    expect(count()).toBe("(8)");
    await type(input(), "acme");
    expect(count()).toBe("(8)");
    await type(input(), "wgpu");
    expect(count()).toBe("(8)");
    unmount();
  });

  it("the sort order (activity) is unchanged: subset in the same order", async () => {
    const { toggle, input, rows, unmount } = await mountDashboard(EIGHT_INFOS);
    await toggle();
    const before = rows().map((r) => r.dataset.projectId);
    await type(input(), "atlas");
    const after = rows().map((r) => r.dataset.projectId);
    expect(after).toEqual(before.filter((id) => id?.startsWith("p-atlas")));
    unmount();
  });

  it("trim + case: \"  NEXUS  \" ≡ \"nexus\"", async () => {
    const { toggle, input, rows, unmount } = await mountDashboard(EIGHT_INFOS);
    await toggle();
    await type(input(), "  NEXUS  ");
    expect(rows()).toHaveLength(1);
    expect(rows()[0].dataset.projectId).toBe("p-nexus");
    unmount();
  });

  it("no-result state: dedicated message in the grid, Totals hidden; empty = everything", async () => {
    const { container, toggle, input, rows, unmount } = await mountDashboard(
      EIGHT_INFOS,
    );
    await toggle();
    expect(container.querySelector(".projects-total")).not.toBeNull();
    await type(input(), "wgpu");
    expect(rows()).toHaveLength(0);
    const message = container.querySelector(".projects-filter-none");
    expect(message?.textContent).toContain("wgpu");
    // The grid makes room for the message: no Totals line without
    // a displayed line (mockup 02) — the field stays editable.
    expect(container.querySelector(".projects-total")).toBeNull();
    await type(input(), "");
    expect(rows()).toHaveLength(8);
    expect(container.querySelector(".projects-total")).not.toBeNull();
    expect(container.querySelector(".projects-filter-none")).toBeNull();
    unmount();
  });

  it("no fetch beyond the initial loads: opening and filtering do not talk to the network", async () => {
    const { fetchMock, toggle, input, rows, unmount } = await mountDashboard(
      EIGHT_INFOS,
    );
    const callsAfterLoad = fetchMock.mock.calls.length;
    await toggle();
    await type(input(), "acme");
    await type(input(), "wgpu");
    await type(input(), "");
    expect(rows()).toHaveLength(8);
    expect(fetchMock.mock.calls.length).toBe(callsAfterLoad);
    unmount();
  });
});

describe("SPEC-051 — collapsible magnifier", () => {
  it("closed by default: magnifier button (EXACT rail glyph), no field", async () => {
    const { container, unmount } = await mountDashboard(EIGHT_INFOS);
    const toggle = container.querySelector<HTMLButtonElement>(
      ".projects-filter-toggle",
    )!;
    expect(toggle).not.toBeNull();
    expect(container.querySelector(".projects-filter")).toBeNull();
    expect(toggle.getAttribute("aria-label")).toBe("Filter projects");
    // Neutral without a query: no accent active state.
    expect(toggle.className).not.toContain("active");
    // The rail glyph: `circle cx=11 cy=11 r=7` + `line 21,21 →
    // 16.5,16.5` (IconSearch imported from Rail — a single definition).
    expect(toggle.querySelector("svg circle")?.getAttribute("cx")).toBe("11");
    expect(toggle.querySelector("svg circle")?.getAttribute("cy")).toBe("11");
    expect(toggle.querySelector("svg circle")?.getAttribute("r")).toBe("7");
    const line = toggle.querySelector("svg line")!;
    expect(line.getAttribute("x1")).toBe("21");
    expect(line.getAttribute("y1")).toBe("21");
    expect(line.getAttribute("x2")).toBe("16.5");
    expect(line.getAttribute("y2")).toBe("16.5");
    unmount();
  });

  it("on click: the button becomes the SPEC-048 field, automatic focus", async () => {
    const { container, toggle, input, unmount } = await mountDashboard(
      EIGHT_INFOS,
    );
    await toggle();
    expect(container.querySelector(".projects-filter")).not.toBeNull();
    expect(container.querySelector(".projects-filter-toggle")).toBeNull();
    // Auto focus (contract 2): the field receives focus when opened.
    expect(input()).toBe(document.activeElement);
    expect(input().value).toBe("");
    unmount();
  });

  it("Escape collapses, the ACTIVE query keeps filtering, accent button", async () => {
    const { container, toggle, input, rows, unmount } = await mountDashboard(
      EIGHT_INFOS,
    );
    await toggle();
    await type(input(), "acme");
    expect(rows()).toHaveLength(5);
    input().dispatchEvent(
      new KeyboardEvent("keydown", { key: "Escape", bubbles: true }),
    );
    await flush();
    // Collapsed…
    expect(container.querySelector(".projects-filter")).toBeNull();
    // …with an accent active state on the button (contract 3: a filter
    // you no longer see is a filter you forget)…
    const collapsed = container.querySelector(".projects-filter-toggle")!;
    expect(collapsed.className).toContain("active");
    // …and filtering CONTINUES (unchanged semantics).
    expect(rows()).toHaveLength(5);
    // Reopening: the query is still in the field.
    await toggle();
    expect(input().value).toBe("acme");
    unmount();
  });

  it("blur with an EMPTY field collapses (collapse #2)", async () => {
    const { container, toggle, input, unmount } = await mountDashboard(
      EIGHT_INFOS,
    );
    await toggle();
    input().dispatchEvent(new Event("blur"));
    await flush();
    expect(container.querySelector(".projects-filter")).toBeNull();
    expect(container.querySelector(".projects-filter-toggle")).not.toBeNull();
    unmount();
  });

  it("blur with an active query does NOT collapse (Escape and click elsewhere remain the exits)", async () => {
    const { container, toggle, input, unmount } = await mountDashboard(
      EIGHT_INFOS,
    );
    await toggle();
    await type(input(), "acme");
    input().dispatchEvent(new Event("blur"));
    await flush();
    expect(container.querySelector(".projects-filter")).not.toBeNull();
    unmount();
  });

  it("click elsewhere (outside the box) collapses — active query: filtering and accent", async () => {
    const { container, toggle, input, rows, unmount } = await mountDashboard(
      EIGHT_INFOS,
    );
    await toggle();
    await type(input(), "acme");
    // SPEC-057: the meta no longer exists — the "click elsewhere" targets
    // the row TITLE (outside the box), the collapse does not change.
    container
      .querySelector(".projects-section-head .section-slash")!
      .dispatchEvent(new MouseEvent("mousedown", { bubbles: true }));
    await flush();
    expect(container.querySelector(".projects-filter")).toBeNull();
    expect(
      container.querySelector(".projects-filter-toggle.active"),
    ).not.toBeNull();
    // Filtering continues collapsed (mockup 01: filtered grid, accent
    // button, counter at the total).
    expect(rows()).toHaveLength(5);
    unmount();
  });

  it("click INSIDE the box does not collapse", async () => {
    const { container, toggle, unmount } = await mountDashboard(EIGHT_INFOS);
    await toggle();
    container.querySelector(".projects-filter")!.dispatchEvent(
      new MouseEvent("mousedown", { bubbles: true }),
    );
    await flush();
    expect(container.querySelector(".projects-filter")).not.toBeNull();
    unmount();
  });
});

describe("SPEC-057 — variant B: the 📝 glyph leaves the grid", () => {
  it("even with README: no .project-readme-btn button, no README column (7 headers, 7 cells per row)", async () => {
    const withReadme = EIGHT_INFOS.map((p, i) =>
      i === 0 ? { ...p, hasReadme: true } : p,
    );
    const { container, rows, unmount } = await mountDashboard(withReadme);
    // The 📝 button (SPEC-051/FIX-2) left the name cell — a
    // project WITH a README no longer renders anything extra (opening
    // the viewer remains the project page's business).
    expect(container.querySelector(".project-readme-btn")).toBeNull();
    expect(container.textContent).not.toContain("📝");
    // The 8th column (already empty of content) is removed with its
    // sr-only header: 7 headers, 7 cells per row, no readme cell.
    expect(container.querySelectorAll(".projects-head-cell")).toHaveLength(7);
    expect(container.querySelector(".projects-head-readme")).toBeNull();
    expect(container.querySelector(".project-cell-readme")).toBeNull();
    for (const row of rows()) {
      expect(row.querySelectorAll("[role=cell]")).toHaveLength(7);
    }
    // The Totals line too (7 cells, no dead column).
    expect(
      container.querySelector(".projects-total")!.querySelectorAll("[role=cell]"),
    ).toHaveLength(7);
    unmount();
  });
});

describe("Settings › Projects — shared semantics unregressed", () => {
  it("the pane still filters through the same implementation", async () => {
    const six = EIGHT_INFOS.slice(0, 6).map((p, i) => ({
      ...p,
      lastScannedAt: new Date(Date.now() - 60_000 * (i + 1)).toISOString(),
    }));
    const container = document.createElement("div");
    document.body.appendChild(container);
    render(
      <ProjectsPane
        projects={six}
        loading={false}
        onAdd={() => {}}
        onEdit={() => {}}
        onDelete={() => {}}
      />,
      container,
    );
    await flush();
    const input = container.querySelector<HTMLInputElement>(
      ".settings-filter input",
    )!;
    expect(input).not.toBeNull();
    input.value = "acme";
    input.dispatchEvent(new Event("input", { bubbles: true }));
    await flush();
    const rows = [...container.querySelectorAll(".settings-project-row")];
    expect(rows).toHaveLength(5);
    render(null, container);
    document.body.removeChild(container);
  });
});
