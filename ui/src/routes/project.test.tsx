// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { render } from "preact";
import { LocationProvider, Route, Router } from "preact-iso";
import type { CommitLine } from "../lib/generated/CommitLine";
import type { CommitPageData } from "../lib/generated/CommitPageData";
import type { DailyCount } from "../lib/generated/DailyCount";
import type { LocData } from "../lib/generated/LocData";
import type { LocPoint } from "../lib/generated/LocPoint";
import type { Pagination } from "../lib/generated/Pagination";
import type { ProjectInfo } from "../lib/generated/ProjectInfo";
import type { SnapshotDetail } from "../lib/generated/SnapshotDetail";

/**
 * SPEC-050 — the detail page under the UNIFIED period selector
 * (1D/3D/7D/30D/All, persisted signal `dr.detail.period.days` rendered
 * in the topbar):
 *
 * - **figures recomputed per window**: the four activity metrics
 *   (commits = Σ daily_counts, +lines = Σ added, −lines = Σ deleted,
 *   Δ LOC = last − first `total_lines` of the window) derive from the
 *   synthetic series of EACH window — the current stock stays
 *   displayed ONCE and does not move;
 * - **local selector ABSENT**: a single `.period-selector` in the whole
 *   DOM (the topbar), the "// Activity" row carries NO button;
 * - **charts recomputed per window**: the three components (mocked —
 *   Chart.js has no 2D canvas under happy-dom) receive the current
 *   window; "All history" goes on the wire as `days=Infinity`
 *   (same convention as the dashboard, accepted by `parse_days`);
 * - **table refetched**: the hardcoded `days={30}` is gone — a
 *   window change relaunches the table on page 1 WITH skeletons
 *   and author/search filters kept;
 * - **default 1 day**: on open the default is "Today" (mockup
 *   01); a persisted value is restored, a corrupted value
 *   falls back to 1 day (contract 4).
 *
 * The network is a stub of the global `fetch`: ProjectRoute goes through
 * `lib/api` (the `{ok,data}` wrapper), CommitTable and CommitFilters
 * through raw `fetch` — the three paths take the SAME stub, which routes
 * by window (`?days=`) and knows how to HOLD the window-30 responses
 * to prove the skeletons. `vi.resetModules` + dynamic import for
 * the persistence tests: the signal reads at module init.
 */

// ---------------------------------------------------------------------------
// Fixtures (ts-rs DTO, real fields)
// ---------------------------------------------------------------------------

const INFO: ProjectInfo = {
  id: "px",
  name: "nexus-katana",
  path: "/repos/nexus-katana",
  sourceKind: "local",
  source: { kind: "local", path: "/repos/nexus-katana" },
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
  headHash: "a1b2c3d",
  hashFull: "a1b2c3def5678",
  lastScannedAt: null,
};

const SNAPSHOT: SnapshotDetail = {
  projectId: "px",
  date: "2026-12-14",
  totalLines: 18432n,
  codeLines: 15000n,
  testLines: 3432n,
  added: 412n,
  deleted: 118n,
  commitCount: 3,
  testAdded: 60n,
  testDeleted: 12n,
  testCommits: 1,
  headHash: "a1b2c3d",
  hashFull: "a1b2c3def5678",
  createdAt: "2026-12-14T08:00:00Z",
};

function point(
  date: string,
  total_lines: bigint,
  added: bigint,
  deleted: bigint,
): LocPoint {
  return {
    date,
    total_lines,
    code_lines: 14000n,
    test_lines: total_lines - 14000n,
    added,
    deleted,
    test_added: 10n,
    test_deleted: 2n,
  };
}

/** Synthetic series PER window: figures deliberately ≠ from one
    window to the next (the test proves the recomputation, not the values). */
const LOC_BY_DAYS: Record<string, LocPoint[]> = {
  "1": [point("2026-12-14", 18500n, 412n, 118n)],
  "3": [
    point("2026-12-12", 17900n, 900n, 450n),
    point("2026-12-14", 18500n, 300n, 700n),
  ],
  "7": [
    point("2026-12-08", 17200n, 2400n, 300n),
    point("2026-12-14", 18500n, 300n, 700n),
  ],
  "30": [
    point("2026-11-20", 15000n, 6000n, 2000n),
    point("2026-12-08", 17200n, 2400n, 300n),
    point("2026-12-14", 18500n, 300n, 700n),
  ],
  Infinity: [
    point("2026-09-01", 10000n, 9000n, 500n),
    point("2026-12-14", 18500n, 300n, 700n),
  ],
};

const COUNTS_BY_DAYS: Record<string, DailyCount[]> = {
  "1": [{ date: "2026-12-14", count: 3n }],
  "3": [
    { date: "2026-12-14", count: 3n },
    { date: "2026-12-12", count: 10n },
  ],
  "7": [
    { date: "2026-12-14", count: 3n },
    { date: "2026-12-08", count: 10n },
  ],
  "30": [
    { date: "2026-12-14", count: 3n },
    { date: "2026-12-08", count: 60n },
    { date: "2026-11-20", count: 25n },
  ],
  Infinity: [
    { date: "2026-12-14", count: 3n },
    { date: "2026-09-01", count: 500n },
  ],
};

const COMMIT_LINE: CommitLine = {
  hash: "a1b2c3d",
  author: "n3xusforge",
  date: "2026-12-14T10:00:00+01:00",
  message: "feat(spec-050): period selector on the detail page",
  insertions: 268n,
  deletions: 74n,
  files_changed: 6,
};

function commitsData(days: number, pagination: Pagination): CommitPageData {
  return {
    project_id: "px",
    days: 30,
    commits: [COMMIT_LINE],
    daily_counts: COUNTS_BY_DAYS[String(days)] ?? [],
    pagination,
    authors: ["n3xusforge"],
  };
}

function locData(days: number): LocData {
  return {
    project_id: "px",
    days: 30,
    history: LOC_BY_DAYS[String(days)] ?? [],
  };
}

/** Σ of a window's counts (the expected commits figure). */
function sumCounts(days: number): number {
  return (COUNTS_BY_DAYS[String(days)] ?? []).reduce(
    (sum, dc) => sum + Number(dc.count),
    0,
  );
}

/** Σ added / deleted and Δ LOC (last − first total_lines). */
function sums(days: number) {
  const points = LOC_BY_DAYS[String(days)] ?? [];
  return {
    added: points.reduce((s, p) => s + Number(p.added), 0),
    deleted: points.reduce((s, p) => s + Number(p.deleted), 0),
    delta: points.length > 0
      ? Number(points[points.length - 1].total_lines) -
        Number(points[0].total_lines)
      : 0,
  };
}

// ---------------------------------------------------------------------------
// Network: a global stub routed by window, with a hold for `days=30`
// (proves the skeletons during the window reload).
// ---------------------------------------------------------------------------

interface ResponseLike {
  ok: boolean;
  status: number;
  json: () => Promise<unknown>;
}

const jsonOk = (data: unknown): ResponseLike => ({
  ok: true,
  status: 200,
  json: async () => ({ ok: true, data }),
});

const jsonError = (status: number): ResponseLike => ({
  ok: false,
  status,
  json: async () => ({
    ok: false,
    error: { code: "not_found", message: "absent" },
  }),
});

function deferred<T>(): { promise: Promise<T>; resolve: (v: T) => void } {
  let resolve!: (v: T) => void;
  const promise = new Promise<T>((r) => {
    resolve = r;
  });
  return { promise, resolve };
}

let calls: string[];
let locGate30: { promise: Promise<ResponseLike>; resolve: (v: ResponseLike) => void };
let commitGate30: { promise: Promise<ResponseLike>; resolve: (v: ResponseLike) => void };
let storage: Map<string, string>;

function parseDays(url: string): number {
  const raw = new URL(url, "http://test").searchParams.get("days") ?? "1";
  return raw === "Infinity" ? Infinity : Number(raw);
}

/** The Commits calls of the table and the refetch (not CommitFilters'
    `limit=1` author pick, orthogonal to the window). */
function tableCommitCalls(): string[] {
  return calls.filter((u) => u.includes("/commits?") && u.includes("limit=50"));
}

function locCalls(): string[] {
  return calls.filter((u) => u.includes("/loc?"));
}

beforeEach(() => {
  calls = [];
  locGate30 = deferred<ResponseLike>();
  commitGate30 = deferred<ResponseLike>();
  storage = new Map();
  vi.stubGlobal("localStorage", {
    getItem: (k: string) => storage.get(k) ?? null,
    setItem: (k: string, v: string) => void storage.set(k, v),
    removeItem: (k: string) => void storage.delete(k),
  });
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: string | URL | Request) => {
      const url = String(input instanceof Request ? input.url : input);
      calls.push(url);
      const u = new URL(url, "http://test");
      const path = u.pathname;
      const days = parseDays(url);
      if (path === "/api/projects/px") return jsonOk(INFO);
      if (path === "/api/snapshot/px") return jsonOk(SNAPSHOT);
      if (path.endsWith("/doc")) return jsonError(404);
      if (path === "/api/projects/px/loc") {
        // Window 30 HELD: the test decides when the answer arrives.
        if (days === 30) return locGate30.promise;
        return jsonOk(locData(days));
      }
      if (path === "/api/projects/px/commits") {
        if (url.includes("limit=1")) {
          // CommitFilters author pick (orthogonal to the window).
          return jsonOk(commitsData(days, {
            page: 1,
            limit: 1,
            total: 0n,
            pages: 0,
          }));
        }
        // Window 30 HELD: table skeletons until the unlock.
        if (days === 30) return commitGate30.promise;
        return jsonOk(commitsData(days, {
          page: 1,
          limit: 50,
          total: BigInt(sumCounts(days)),
          pages: 1,
        }));
      }
      return jsonOk({});
    }),
  );
});

afterEach(() => {
  document.body.innerHTML = "";
  vi.unstubAllGlobals();
  vi.resetModules();
});

/** Flushes microtasks AND preact effects (effects go through rAF). */
async function flush() {
  await new Promise((resolve) => setTimeout(resolve, 0));
  await new Promise((resolve) => requestAnimationFrame(() => resolve(null)));
  await new Promise((resolve) => setTimeout(resolve, 0));
}

/** Mounting as in the app (LocationProvider + Router: Rail and AppShell
    read useRoute/useLocation), with a FRESH instance of the route:
    the `dr.detail.period.days` signal reads at module INIT —
    vi.resetModules + dynamic import start from the beforeEach storage
    stub (fresh state, 1-day default, or pre-seeded value). */
async function mountRoute(id = "px") {
  vi.resetModules();
  const { default: FreshRoute } = await import("./project");
  const container = document.createElement("div");
  document.body.appendChild(container);
  render(
    <LocationProvider>
      <Router>
        {[
          // A single child → explicit array: the Router type
          // expects NestedArray<VNode> (an isolated VNode does not type).
          <Route
            key="project"
            default
            component={() => <FreshRoute id={id} />}
          />,
        ]}
      </Router>
    </LocationProvider>,
    container,
  );
  return container;
}

// The three charts are MOCKED (Chart.js requires a 2D canvas, absent
// under happy-dom): they record the received window — that is exactly
// the "charts recomputed per window" contract. The state lives in
// vi.hoisted: the factories run DURING the project.tsx import, before
// the init of the test module body.
const chartDays = vi.hoisted(
  () => ({ loc: "?", codeTest: "?", commit: "?" }) as Record<string, string>,
);

vi.mock("../charts/LocChart", async () => {
  const { h } = await import("preact");
  return {
    default: (props: { days: number | undefined }) => {
      chartDays.loc = String(props.days);
      return h("div", { "data-chart": "loc", "data-days": String(props.days) });
    },
  };
});
vi.mock("../charts/CodeTestChart", async () => {
  const { h } = await import("preact");
  return {
    default: (props: { days: number | undefined }) => {
      chartDays.codeTest = String(props.days);
      return h("div", {
        "data-chart": "codeTest",
        "data-days": String(props.days),
      });
    },
  };
});
vi.mock("../charts/CommitChart", async () => {
  const { h } = await import("preact");
  return {
    default: (props: { days: number | undefined }) => {
      chartDays.commit = String(props.days);
      return h("div", {
        "data-chart": "commit",
        "data-days": String(props.days),
      });
    },
  };
});

/** The topbar selector button for a given EN label. */
function periodButton(container: Element, label: string): HTMLButtonElement {
  const buttons = [...container.querySelectorAll(".period-btn")];
  const hit = buttons.find((b) => b.textContent === label);
  expect(hit, `selector "${label}" button`).not.toBeUndefined();
  return hit as HTMLButtonElement;
}

/** The five values of the metrics bar (stock then activity). */
function metricValues(container: Element): string[] {
  return [...container.querySelectorAll(".metrics-bar .metric-value")].map(
    (el) => el.textContent ?? "",
  );
}

/** The five labels (stock then the four activity ones with window). */
function metricLabels(container: Element): string[] {
  return [...container.querySelectorAll(".metrics-bar .metric-label")].map(
    (el) => el.textContent ?? "",
  );
}

describe("SPEC-050 — detail page under the unified selector", () => {
  it("1-day default: five metrics (stock + windowed activity), a SINGLE selector (topbar), charts at 1", async () => {
    const container = await mountRoute();
    await flush();

    // A SINGLE selector in the whole page, INSIDE the topbar (mockup 01)…
    expect(container.querySelectorAll(".period-selector").length).toBe(1);
    expect(
      container.querySelector(".topbar-controls .period-selector"),
    ).not.toBeNull();
    expect(container.querySelectorAll(".period-btn").length).toBe(5);
    expect(
      container.querySelector(".period-btn.period-active")?.textContent,
    ).toBe("Today");

    // …and the "// Activity" row carries NO selector (contract 2c:
    // the ChartsSection local selector is gone).
    const activityHeader = [...container.querySelectorAll(".section-header-row")]
      .find((row) => row.querySelector("h2")?.textContent === "Activity");
    expect(activityHeader).not.toBeUndefined();
    expect(activityHeader?.querySelector(".period-selector")).toBeNull();
    expect(activityHeader?.querySelectorAll("button").length ?? 0).toBe(0);

    // Five metrics: the stock ONCE, then the four activity ones.
    expect(container.querySelectorAll(".metrics-bar .metric").length).toBe(5);
    const values = metricValues(container);
    expect(values[0]).toBe(Number(SNAPSHOT.totalLines).toLocaleString());
    expect(values[1]).toBe(sumCounts(1).toLocaleString());
    expect(values[2]).toBe(`+${sums(1).added.toLocaleString()}`);
    expect(values[3]).toBe(`\u2212${sums(1).deleted.toLocaleString()}`);
    expect(values[4]).toBe(sums(1).delta === 0
      ? "0"
      : sums(1).delta.toLocaleString());
    // The activity labels carry the window (the heart of the bug).
    const labels = metricLabels(container);
    expect(labels[0]).toBe("Lines (current stock)");
    expect(labels[1]).toBe("Commits · 1 d");
    expect(labels[2]).toBe("Added · 1 d");
    expect(labels[3]).toBe("Deleted · 1 d");
    expect(labels[4]).toBe("Δ LOC · 1 d");

    // The series are loaded for the default's window.
    expect(locCalls().some((u) => u.includes("days=1"))).toBe(true);
    expect(tableCommitCalls().some((u) => u.includes("days=1"))).toBe(true);

    // The three charts receive the current window.
    expect(chartDays).toEqual({ loc: "1", codeTest: "1", commit: "1" });

    // The table carries the window in its count line.
    expect(container.querySelector(".commit-count")?.textContent).toBe(
      `${sumCounts(1)} commits · 1 day · page 1/1`,
    );
    // The History title carries the window too — in window 1, the series
    // has A SINGLE point: no History table at all (gates on `length > 1`).
    const historyTitle = [...container.querySelectorAll(".section-title")]
      .map((el) => el.textContent ?? "")
      .find((text) => text.startsWith("History"));
    expect(historyTitle).toBeUndefined();

    // The default writes nothing to localStorage until a choice is made.
    expect(storage.has("dr.detail.period.days")).toBe(false);
    expect(storage.has("dr.period.days")).toBe(false);
  });

  it("1D → 30D switch: figures recomputed with skeletons, table refetched (page 1, filters kept), charts recomputed, stock unchanged", async () => {
    const container = await mountRoute();
    await flush();

    // An active search filter BEFORE the window change: it
    // must survive (orthogonal to the window, contract 2b).
    const input = container.querySelector(
      ".commit-filters .filter-input",
    ) as HTMLInputElement;
    input.value = "period";
    input.dispatchEvent(new Event("input", { bubbles: true }));
    const form = container.querySelector(".commit-filters") as HTMLFormElement;
    form.dispatchEvent(
      new Event("submit", { bubbles: true, cancelable: true }),
    );
    await flush();
    expect(
      tableCommitCalls().some((u) =>
        u.includes("days=1") && u.includes("page=1") && u.includes("q="),
      ),
    ).toBe(true);

    periodButton(container, "30 days").click();

    // The window-30 loc response is HELD: the FOUR activity
    // cells switch to skeleton while in flight (SPEC-006 pattern),
    // the table too — and the STOCK stays displayed.
    await flush();
    expect(container.querySelectorAll(".metrics-bar .sk").length).toBe(4);
    expect(
      container.querySelector(".table-wrapper[aria-hidden='true']"),
    ).not.toBeNull();
    expect(metricValues(container)[0]).toBe(
      Number(SNAPSHOT.totalLines).toLocaleString(),
    );

    // The charts already FOLLOW the new window (the signal drives).
    expect(chartDays).toEqual({ loc: "30", codeTest: "30", commit: "30" });

    // Unlock: the 30 series arrive, everything recomputes.
    locGate30.resolve(jsonOk(locData(30)));
    commitGate30.resolve(jsonOk(commitsData(30, {
      page: 1,
      limit: 50,
      total: BigInt(sumCounts(30)),
      pages: 1,
    })));
    await flush();

    const values = metricValues(container);
    expect(values[0]).toBe(Number(SNAPSHOT.totalLines).toLocaleString()); // stock IDENTICAL
    expect(values[1]).toBe(sumCounts(30).toLocaleString());
    expect(values[2]).toBe(`+${sums(30).added.toLocaleString()}`);
    expect(values[3]).toBe(`\u2212${sums(30).deleted.toLocaleString()}`);
    expect(values[4]).toBe(`+${sums(30).delta.toLocaleString()}`);
    const labels = metricLabels(container);
    expect(labels[1]).toBe("Commits · 30 d");
    expect(labels[2]).toBe("Added · 30 d");
    expect(labels[3]).toBe("Deleted · 30 d");
    expect(labels[4]).toBe("Δ LOC · 30 d");

    // No metric skeleton left, the 30 table is back (page 1).
    expect(container.querySelectorAll(".metrics-bar .sk").length).toBe(0);
    expect(
      container.querySelector(".table-wrapper[aria-hidden='true']"),
    ).toBeNull();
    expect(container.querySelector(".commit-count")?.textContent).toBe(
      `${sumCounts(30)} commits · 30 days · page 1/1`,
    );
    const historyTitle = [...container.querySelectorAll(".section-title")]
      .map((el) => el.textContent ?? "")
      .find((text) => text.startsWith("History"));
    expect(historyTitle).toBe("History (30 days)");

    // The table RELAUNCHED for the window: page 1, filter kept
    // (`page=` isolates the table calls from the figures
    // recomputation, which does not paginate).
    const reload = tableCommitCalls()
      .filter((u) => u.includes("page="))
      .find((u) => u.includes("days=30"));
    expect(reload).not.toBeUndefined();
    expect(reload).toContain("page=1");
    expect(reload).toContain("q=");
    expect(reload).toContain(encodeURIComponent("period"));

    // The 30 series were reloaded for the figures too.
    expect(locCalls().some((u) => u.includes("days=30"))).toBe(true);

    // The detail choice is persisted under ITS OWN key, not the dashboard's.
    expect(storage.get("dr.detail.period.days")).toBe("30");
    expect(storage.has("dr.period.days")).toBe(false);
  });

  it("\"All history\": days=Infinity on the series, the charts and the table, All labels", async () => {
    const container = await mountRoute();
    await flush();

    periodButton(container, "All").click();
    await flush();

    expect(chartDays).toEqual({
      loc: "Infinity",
      codeTest: "Infinity",
      commit: "Infinity",
    });
    expect(locCalls().some((u) => u.includes("days=Infinity"))).toBe(true);
    expect(
      tableCommitCalls().some((u) => u.includes("days=Infinity")),
    ).toBe(true);

    const values = metricValues(container);
    expect(values[1]).toBe(sumCounts(Infinity).toLocaleString());
    expect(values[4]).toBe(`+${sums(Infinity).delta.toLocaleString()}`);
    const labels = metricLabels(container);
    expect(labels[1]).toBe("Commits · all");
    expect(labels[4]).toBe("Δ LOC · all");
    const historyTitle = [...container.querySelectorAll(".section-title")]
      .map((el) => el.textContent ?? "")
      .find((text) => text.startsWith("History"));
    expect(historyTitle).toBe("History (all history)");

    expect(storage.get("dr.detail.period.days")).toBe("Infinity");
  });

  it("3D and 7D windows: the figures follow every selector option", async () => {
    const container = await mountRoute();
    await flush();

    periodButton(container, "3 days").click();
    await flush();
    expect(metricValues(container)[1]).toBe(sumCounts(3).toLocaleString());
    expect(metricValues(container)[2]).toBe(
      `+${sums(3).added.toLocaleString()}`,
    );
    expect(metricLabels(container)[1]).toBe("Commits · 3 d");

    periodButton(container, "7 days").click();
    await flush();
    expect(metricValues(container)[1]).toBe(sumCounts(7).toLocaleString());
    expect(metricValues(container)[4]).toBe(
      `+${sums(7).delta.toLocaleString()}`,
    );
    expect(metricLabels(container)[1]).toBe("Commits · 7 d");
    expect(chartDays).toEqual({ loc: "7", codeTest: "7", commit: "7" });
  });
});

describe("SPEC-050 — persisted default restored, 1-day fallback (contract 4)", () => {
  it("a persisted value (7) is restored: series, selector and labels at 7 from open", async () => {
    storage.set("dr.detail.period.days", "7");
    const container = await mountRoute();
    await flush();

    expect(
      container.querySelector(".period-btn.period-active")?.textContent,
    ).toBe("7 days");
    expect(chartDays).toEqual({ loc: "7", codeTest: "7", commit: "7" });
    expect(locCalls().every((u) => u.includes("days=7"))).toBe(true);
    expect(metricLabels(container)[1]).toBe("Commits · 7 d");
  });

  it("a corrupted value falls back to 1 day: the page opens on Today", async () => {
    storage.set("dr.detail.period.days", "banana");
    const container = await mountRoute();
    await flush();

    expect(
      container.querySelector(".period-btn.period-active")?.textContent,
    ).toBe("Today");
    expect(chartDays).toEqual({ loc: "1", codeTest: "1", commit: "1" });
    expect(locCalls().every((u) => u.includes("days=1"))).toBe(true);
  });
});
