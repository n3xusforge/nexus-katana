import { type Signal, useSignal } from "@preact/signals";
import { useEffect, useLayoutEffect, useRef } from "preact/hooks";
import { t, useT } from "../i18n";
import type { ComponentChildren } from "preact";
import { fetchDashboardActivity } from "../lib/api";
import {
  summaryData,
  summaryError,
  summaryLoading,
  loadSummary,
  loadProjects,
  projectsData,
} from "../lib/stores";
import { periodDays, refreshTick } from "../lib/shell-state";
import type { ActivityDay } from "../lib/generated/ActivityDay";
import type { ProjectSummary } from "../lib/generated/ProjectSummary";
import type { Totals } from "../lib/generated/Totals";
import { useCountUp } from "./use-count-up";
import { projectTableState, type ProjectTableState } from "../lib/scan-progress";
import {
  FILTER_THRESHOLD,
  matchesProjectFilter,
} from "../lib/project-filter";
import type { ProjectInfo } from "../lib/generated/ProjectInfo";
import { IconSearch } from "./Rail";
import READMEViewer from "./READMEViewer";
import SegmentedBar from "./SegmentedBar";
import Sparkline from "./Sparkline";
import SectionTitle from "./SectionTitle";
import ErrorBanner from "./ErrorBanner";
import { Sk, SkLine, SkValue, SkViz } from "./Skeleton";

// Activity volume of a project over the period (sort of the // Projects table).
// The DTO counters are typed `bigint` (u64) but arrive as JSON numbers:
// Number() guarantees client-side arithmetic.
function volumeOf(pc: ProjectSummary): number {
  return Number(pc.commits) + Number(pc.added) + Number(pc.deleted);
}

/**
 * Colour dot per project: stable derivation from the name (FNV-1a hash → index
 * in the theme palette). Two distinct projects may share a
 * colour (the name remains the readable key); the same dot for a given
 * project is guaranteed from one render to the next, so no flicker on sort /
 * FLIP. Pure, no literal hex: only CSS tokens.
 */
const PROJECT_DOT_COLORS = [
  "var(--accent)",
  "var(--green)",
  "var(--orange)",
  "var(--red)",
  "var(--purple)",
];

export function projectDotColor(name: string): string {
  let hash = 0x811c9dc5;
  for (let i = 0; i < name.length; i++) {
    hash ^= name.charCodeAt(i);
    hash = Math.imul(hash, 0x01000193);
  }
  return PROJECT_DOT_COLORS[(hash >>> 0) % PROJECT_DOT_COLORS.length];
}

// Sort by descending volume, stable tiebreak on the name. The 0-volume
// (or unavailable) projects naturally emerge at the end of the list.
function sortProjects(list: ProjectSummary[]): ProjectSummary[] {
  return [...list].sort((a, b) => {
    const va = volumeOf(a);
    const vb = volumeOf(b);
    if (va !== vb) return vb - va;
    return a.name.localeCompare(b.name);
  });
}

/**
 * Loads the daily history (/api/dashboard/activity) of period `d`
 * into the `daily` signal. Used on mount and on every period
 * or refresh change. A failure hides the sparklines ([]) without an error banner — this
 * is not critical data, and values are never invented.
 */
async function loadDailyInto(
  daily: Signal<ActivityDay[]>,
  d: number,
) {
  try {
    const data = await fetchDashboardActivity(d);
    daily.value = data.daily;
  } catch {
    daily.value = [];
  }
}

// Typographic minus sign (U+2212) used as the prefix of the
// "Deleted" counter. Made a constant to avoid an escaped literal in a JSX
// attribute (string attributes do not process JS escape sequences).
const MINUS = "\u2212";

interface OverviewCardProps {
  label: string;
  value: string;
  /**
   * Numeric value to animate (counter). If given, it replaces
   * the display of `value` (which serves as fallback): we render
   * `prefix + useCountUp(numericValue).toLocaleString()`, the prefix staying
   * outside the animated number.
   */
  numericValue?: number;
  /** Prefix ("+", "−") displayed outside the counter. */
  prefix?: string;
  /** Colour modifier of the number (added/deleted/commits); neutral otherwise. */
  tone?: "added" | "deleted" | "commits";
  /** Colour (CSS token) of the dot next to the label. */
  dot: string;
  children?: ComponentChildren;
}

/**
 * "Big number" card of the // Overview section: dot + uppercase label
 * in --font-mono, very large value in tabular-nums, and a visual
 * (segmented gauge or sparkline) anchored at the bottom. Pure presentational.
 *
 * The animated counter (`numericValue`) only animates on value change;
 * the hook is called unconditionally (rules of hooks), without effect when
 * `numericValue` is absent.
 */
function OverviewCard(
  { label, value, numericValue, prefix, tone, dot, children }:
    OverviewCardProps,
) {
  const animated = useCountUp(numericValue ?? 0);
  const display = numericValue !== undefined
    ? `${prefix ?? ""}${animated.toLocaleString()}`
    : value;
  return (
    <div class="overview-card">
      <div class="overview-card-label">
        <span
          class="overview-card-dot"
          style={{ backgroundColor: dot }}
          aria-hidden="true"
        />
        {label}
      </div>
      <div class={`overview-card-value${tone ? ` ${tone}` : ""}`}>
        {display}
      </div>
      <div class="overview-card-viz">{children}</div>
    </div>
  );
}

/** Skeleton of an overview card: same dimensions as the real card. */
function OverviewCardSkeleton({ vizThin = false }: { vizThin?: boolean }) {
  return (
    <div class="overview-card" aria-hidden="true">
      <div class="overview-card-label">
        <span class="overview-card-dot" style={{ backgroundColor: "var(--bg-highlight)" }} />
        <Sk class="sk-label" w="70%" />
      </div>
      <SkValue />
      <div class="overview-card-viz">
        <SkViz thin={vizThin} />
      </div>
    </div>
  );
}

// Number of skeleton rows of the projects table during loading.
const TABLE_SKELETON_ROWS = 6;

const NUM_CELL_CLASS = "project-cell project-cell-num";

/**
 * A row of the `// Projects` table (ARIA grid: role=row / role=cell — no
 * `<table>` because each row is a whole `<a>`). The whole row is a
 * link to the detail page: any click follows the link (SPA router).
 * SPEC-057, variant B: no more 📝 button in the grid — the README viewer
 * only opens from the project page.
 */
/**
 * The word-chip of a row's state (SPEC-024, mockups 04/05): the
 * label comes from `projectTableState` — the state comes from `projectsData`
 * (`/api/projects`, `status`), not from a heuristic on the numbers.
 * Scanning (accent) / Failed and N/A (red `.status-error`, delivered rendering);
 * N/A reserved for the absence of ANY data (greyed row, "—" cells).
 */
/** The word chips per state (SPEC-045: catalogue; `ok` has no
 *  chip — the dot colour is enough). */
function stateChipLabel(state: ProjectTableState): string {
  switch (state) {
    case "scanning":
      return t("dash.chipScanning");
    case "failed":
      return t("dash.chipFailed");
    case "na":
      return t("dash.chipNa");
    case "ok":
      return "";
  }
}

const STATE_CHIP_CLASS: Record<ProjectTableState, string> = {
  scanning: "project-status project-status-scanning",
  failed: "project-status project-status-failed",
  na: "project-status status-error",
  ok: "",
};

function ProjectRow({ pc, status }: { pc: ProjectSummary; status?: string }) {
  const t = useT();
  const hasStock = pc.available && pc.totalLines > 0;
  const codePct = hasStock
    ? (Number(pc.codeLines) / Number(pc.totalLines)) * 100
    : 0;
  const state = projectTableState(pc, status);
  return (
    <a
      href={`/project/${pc.id}`}
      class="project-row"
      role="row"
      data-available={pc.available}
      data-project-id={pc.id}
    >
      <div class="project-cell" role="cell">
        <span
          class="project-dot"
          style={{ backgroundColor: projectDotColor(pc.name) }}
          aria-hidden="true"
        />
        <span class="project-name-text">{pc.name}</span>
        {state !== "ok" && (
          <span class={STATE_CHIP_CLASS[state]}>{stateChipLabel(state)}</span>
        )}
      </div>
      <div class={NUM_CELL_CLASS} role="cell">
        {hasStock
          ? pc.totalLines.toLocaleString()
          : <span class="cell-empty">—</span>}
      </div>
      <div class="project-cell project-cell-code" role="cell">
        {hasStock
          ? (
            <SegmentedBar
              percent={codePct}
              color="var(--accent)"
              segments={14}
              ariaLabel={t("dash.ariaCodeShare", {
                pct: Math.round(codePct),
                total: pc.totalLines.toLocaleString(),
              })}
            />
          )
          : <span class="cell-empty">—</span>}
      </div>
      <div class={NUM_CELL_CLASS} role="cell">
        {pc.available && pc.added > 0
          ? <span class="stat-added">+{pc.added.toLocaleString()}</span>
          : <span class="cell-zero">+0</span>}
      </div>
      <div class={NUM_CELL_CLASS} role="cell">
        {pc.available && pc.deleted > 0
          ? <span class="stat-deleted">−{pc.deleted.toLocaleString()}</span>
          : <span class="cell-zero">−0</span>}
      </div>
      <div class={NUM_CELL_CLASS} role="cell">
        {pc.available
          ? pc.commits.toLocaleString()
          : <span class="cell-empty">—</span>}
      </div>
      <div class="project-cell project-cell-roadmap" role="cell">
        {pc.roadmap && pc.roadmap.totalTasks > 0
          ? (
            <>
              <SegmentedBar
                percent={pc.roadmap.completionPercent}
                color="var(--green)"
                segments={12}
                ariaLabel={t("dash.ariaRoadmap", { pct: pc.roadmap.completionPercent })}
              />
              <span class="roadmap-label">
                {pc.roadmap.completionPercent}%
              </span>
            </>
          )
          : pc.roadmap && pc.roadmap.rawContent
          ? <span class="roadmap-raw">{t("dash.roadmapRaw")}</span>
          : <span class="roadmap-label roadmap-none">—</span>}
      </div>
    </a>
  );
}

/** Skeleton row: same subgrid tracks as a real row. */
function ProjectRowSkeleton() {
  return (
    <div class="project-row" role="row" aria-hidden="true">
      <div class="project-cell"><SkLine w="80%" /></div>
      <div class={NUM_CELL_CLASS}><SkLine w="55%" /></div>
      <div class="project-cell project-cell-code"><SkLine /></div>
      <div class={NUM_CELL_CLASS}><SkLine w="60%" /></div>
      <div class={NUM_CELL_CLASS}><SkLine w="60%" /></div>
      <div class={NUM_CELL_CLASS}><SkLine w="45%" /></div>
      <div class="project-cell project-cell-roadmap"><SkLine /></div>
    </div>
  );
}

/**
 * "Totals" row at the foot of the table: raw sums of the period's metrics
 * and average roadmap progress weighted by task count (hidden if no project has a
 * numbered roadmap). Not clickable, in bold on `--bg-surface`.
 */
function ProjectTotalsRow(
  { totals, roadmapPct: rp }: { totals: Totals; roadmapPct: number | null },
) {
  const t = useT();
  return (
    <div class="projects-total" role="row">
      <div class="project-cell" role="cell">
        <span class="projects-total-label">{t("dash.totals")}</span>
      </div>
      <div class={`${NUM_CELL_CLASS} projects-total-num`} role="cell">
        {totals.totalLines.toLocaleString()}
      </div>
      <div class="project-cell project-cell-code" role="cell">
        <span class="cell-empty">—</span>
      </div>
      <div class={`${NUM_CELL_CLASS} projects-total-num`} role="cell">
        <span class="stat-added">+{totals.added.toLocaleString()}</span>
      </div>
      <div class={`${NUM_CELL_CLASS} projects-total-num`} role="cell">
        <span class="stat-deleted">−{totals.deleted.toLocaleString()}</span>
      </div>
      <div class={`${NUM_CELL_CLASS} projects-total-num`} role="cell">
        {totals.commits.toLocaleString()}
      </div>
      <div class="project-cell project-cell-roadmap" role="cell">
        {rp !== null
          ? <span class="roadmap-label">{Math.round(rp)}%</span>
          : <span class="roadmap-label roadmap-none">—</span>}
      </div>
    </div>
  );
}

/**
 * Dashboard view: // Overview section (4 big-number cards + code/tests
 * gauge) and the // Projects table sorted by activity with FLIP animation.
 * Data coming from /api/summary (stores signals) — skeletons at real
 * dimensions during the first load, retry-able error banner with
 * the SPEC-005 envelope on failure.
 */
export default function DashboardView() {
  const t = useT();
  // Period, search and refresh live in the shell's shared state
  // (shell-state.ts): the period selector and the refresh are in the title
  // bar, the search in the rail — all drive this view via signals.
  const projects = useSignal<ProjectSummary[]>([]);
  // Filter of the "// Projects" grid (SPEC-048): live client-side, the same
  // semantics as Settings › Projects (lib/project-filter.ts). The title's
  // counter and the sort order stay those of the ENTIRE dataset.
  const projectsFilter = useSignal("");
  // SPEC-051 — the collapsible magnifier: `false` = button (rail glyph),
  // `true` = the SPEC-048 field (auto focus). The filter state
  // (`projectsFilter`) stays AS-IS: folded with an active query,
  // filtering CONTINUES (unchanged semantics) and the button carries the
  // accent active state — a filter you no longer see is a filter you
  // forget.
  const filterOpen = useSignal(false);
  const filterBoxRef = useRef<HTMLDivElement>(null);
  const filterInputRef = useRef<HTMLInputElement>(null);
  const totals = useSignal<Totals>({
    totalLines: BigInt(0),
    codeLines: BigInt(0),
    testLines: BigInt(0),
    added: BigInt(0),
    deleted: BigInt(0),
    testAdded: BigInt(0),
    testDeleted: BigInt(0),
    commits: BigInt(0),
  });
  // Aggregated daily history (/api/dashboard/activity) — feeds the
  // sparklines of the Added/Deleted/Commits cards. Stays empty (→ sparkline
  // hidden) if the history is not available: never invented data.
  const daily = useSignal<ActivityDay[]>([]);

  // FLIP: measure of the positions before reordering, then animation to
  // the new position on re-render.
  const gridRef = useRef<HTMLDivElement>(null);
  const positionsRef = useRef<Map<string, DOMRect>>(new Map());
  const orderSeq = useSignal(0);

  const capturePositions = () => {
    const grid = gridRef.current;
    if (!grid) return;
    const map = new Map<string, DOMRect>();
    for (const el of grid.querySelectorAll<HTMLElement>(".project-row")) {
      const key = el.dataset.projectId;
      if (key) map.set(key, el.getBoundingClientRect());
    }
    positionsRef.current = map;
  };

  // Invert + Play: after Preact has reordered the nodes (key=pc.id), we
  // animate each row from its original position to its new position.
  useLayoutEffect(() => {
    if (orderSeq.value === 0) return;
    const prev = positionsRef.current;
    positionsRef.current = new Map();
    if (!prev.size) return;
    if (matchMedia("(prefers-reduced-motion: reduce)").matches) return;
    const grid = gridRef.current;
    if (!grid) return;
    for (const el of grid.querySelectorAll<HTMLElement>(".project-row")) {
      const key = el.dataset.projectId;
      const before = key ? prev.get(key) : undefined;
      if (!before) continue;
      const after = el.getBoundingClientRect();
      const dx = before.left - after.left;
      const dy = before.top - after.top;
      if (Math.abs(dx) < 1 && Math.abs(dy) < 1) continue;
      el.animate(
        [
          { transform: `translate(${dx}px, ${dy}px)` },
          { transform: "translate(0, 0)" },
        ],
        {
          duration: 320,
          easing: "cubic-bezier(0.22, 1, 0.36, 1)",
          composite: "replace",
        },
      );
    }
  }, [orderSeq.value]);

  // Data: every update of the summary store (period load,
  // refresh, SSE) re-sorts and animates. `subscribe` is invoked immediately →
  // null (not yet loaded) is ignored, the skeletons cover this case.
  useEffect(() => {
    return summaryData.subscribe((data) => {
      if (!data) return;
      totals.value = data.totals;
      capturePositions();
      projects.value = sortProjects(data.projects);
      orderSeq.value++;
    });
  }, []);

  // Refresh: reloads the sparkline history with the refresh
  // action. SPEC-024: the SUMMARY is no longer reloaded here — it fires
  // ONCE per wave, on the job counter transition
  // (`onWaveSettled` in App.tsx); this tick only carries the
  // sparklines (no dancing counter).
  useEffect(() => {
    let prev = refreshTick.value;
    return refreshTick.subscribe((t) => {
      if (t === prev) return;
      prev = t;
      loadDailyInto(daily, periodDays.value);
    });
  }, []);

  // Period: reloads when `periodDays` changes (title bar selector).
  // `subscribe` is invoked immediately → we ignore the current value
  // (the initial load is triggered right after). We resynchronise on
  // mount because the persisted period may differ from the default.
  useEffect(() => {
    let prev = periodDays.value;
    loadSummary(prev);
    // The sparkline history loads on mount, whatever the
    // period (including "today").
    loadDailyInto(daily, prev);
    return periodDays.subscribe((d) => {
      if (d === prev) return;
      prev = d;
      loadSummary(d);
      loadDailyInto(daily, d);
    });
  }, []);

  const periodLabel = periodDays.value === 1
    ? t("time.periodToday")
    : periodDays.value === Infinity
    ? t("time.periodAllTime")
    : t("time.periodLastNDays", { n: periodDays.value });

  const loading = summaryLoading.value && summaryData.value === null;

  // Code / tests shares of the stock (LoC composition), in %.
  const totalLines = Number(totals.value.totalLines);
  const codePct = totalLines > 0
    ? (Number(totals.value.codeLines) / totalLines) * 100
    : 0;
  const testPct = totalLines > 0
    ? (Number(totals.value.testLines) / totalLines) * 100
    : 0;

  // Daily series (sparklines): empty → sparkline hidden by the
  // component (no invented data).
  const addedSeries = daily.value.map((d) => Number(d.added));
  const deletedSeries = daily.value.map((d) => Number(d.deleted));
  const commitsSeries = daily.value.map((d) => Number(d.commits));

  // Average roadmap progress, weighted by task count (sum of
  // done tasks / sum of total tasks). Hidden if no project has a
  // numbered roadmap: we display neither a misleading 0 % nor a heavy calculation.
  let roadmapDone = 0;
  let roadmapTotal = 0;
  for (const pc of projects.value) {
    if (pc.roadmap && pc.roadmap.totalTasks > 0) {
      roadmapDone += pc.roadmap.doneTasks;
      roadmapTotal += pc.roadmap.totalTasks;
    }
  }
  const roadmapPct = roadmapTotal > 0
    ? (roadmapDone / roadmapTotal) * 100
    : null;

  // The per-project statuses (`/api/projects`, SPEC-023 hydration):
  // SPEC-024 — the state of the table chips comes FROM HERE (the server-set
  // `status`), not from a heuristic on the numbers. The
  // dashboard loads the hydration on mount (quiet — the skeletons
  // remain the summary's business).
  useEffect(() => {
    void loadProjects({ quiet: true });
  }, []);
  const statusById = new Map<string, string | undefined>(
    (projectsData.value ?? []).map((project) => [project.id, project.status]),
  );
  // Sources for the filter (SPEC-048): the `/api/projects` hydration carries
  // the typed source (`owner/repo@ref` or local path) that the dashboard
  // row does not display — the search still matches on it
  // (same gesture as Settings). Fallback before hydration: the DTO
  // summary path (ProjectSummary.path), already the repository's absolute path.
  const infoById = new Map<string, ProjectInfo>(
    (projectsData.value ?? []).map((project) => [project.id, project]),
  );
  const visibleProjects = projects.value.filter((pc) => {
    const info = infoById.get(pc.id);
    return matchesProjectFilter(
      info ?? {
        name: pc.name,
        path: pc.path,
        source: { kind: "local", path: pc.path },
      },
      projectsFilter.value,
    );
  });
  const showFilter = projects.value.length >= FILTER_THRESHOLD;
  // ACTIVE query per the shared semantics (`matchesProjectFilter`
  // : empty = everything, "empty" including whitespace only): it is what
  // colours the folded button in accent.
  const filterActive = projectsFilter.value.trim() !== "";

  // SPEC-051 — on opening: auto focus in the field; fold on click
  // elsewhere (outside the box). Escape and empty-field blur are carried
  // by the input's handlers. The listener is document-level, armed once
  // per opening (the shell's keydown pattern), cleaned up on
  // fold; the re-render it triggers bubbles before the `click` (the
  // browser then targets the common ancestor, never the reopened button).
  useEffect(() => {
    if (!filterOpen.value) return;
    filterInputRef.current?.focus();
    const onOutside = (e: MouseEvent) => {
      const box = filterBoxRef.current;
      if (box && e.target instanceof Node && box.contains(e.target)) return;
      filterOpen.value = false;
    };
    document.addEventListener("mousedown", onOutside);
    return () => document.removeEventListener("mousedown", onOutside);
  }, [filterOpen.value]);

  const dashboardError = summaryError.value;
  const retryLoad = () => {
    loadSummary(periodDays.value);
    loadDailyInto(daily, periodDays.value);
  };

  return (
    <div class={summaryLoading.value && !loading ? "dashboard-loading" : ""}>
      <div class="section">
        <SectionTitle>{t("dash.overview")}</SectionTitle>
        <div class="overview-grid">
          {loading
            ? (
              <>
                <OverviewCardSkeleton vizThin />
                <OverviewCardSkeleton />
                <OverviewCardSkeleton />
                <OverviewCardSkeleton />
              </>
            )
            : (
              <>
                <OverviewCard
                  label={t("dash.totalLines")}
                  value={totalLines.toLocaleString()}
                  numericValue={totalLines}
                  dot="var(--accent)"
                >
                  <SegmentedBar
                    parts={[
                      { value: codePct, color: "var(--accent)", label: t("dash.code") },
                      { value: testPct, color: "var(--green)", label: t("dash.tests") },
                    ]}
                    segments={30}
                    ariaLabel={t("dash.ariaCodeTestsTotal", {
                      code: Math.round(codePct),
                      tests: Math.round(testPct),
                    })}
                  />
                  <span class="overview-card-foot">
                    {t("dash.footCodeTests", {
                      code: Number(totals.value.codeLines).toLocaleString(),
                      tests: Number(totals.value.testLines).toLocaleString(),
                    })}
                  </span>
                </OverviewCard>
                <OverviewCard
                  label={t("dash.addedCard")}
                  value={`+${Number(totals.value.added).toLocaleString()}`}
                  numericValue={Number(totals.value.added)}
                  prefix="+"
                  tone="added"
                  dot="var(--green)"
                >
                  <Sparkline
                    values={addedSeries}
                    color="var(--green)"
                    ariaLabel={t("dash.addedPerDay", { period: periodLabel })}
                  />
                </OverviewCard>
                <OverviewCard
                  label={t("dash.deletedCard")}
                  value={`\u2212${Number(totals.value.deleted).toLocaleString()}`}
                  numericValue={Number(totals.value.deleted)}
                  prefix={MINUS}
                  tone="deleted"
                  dot="var(--red)"
                >
                  <Sparkline
                    values={deletedSeries}
                    color="var(--red)"
                    ariaLabel={t("dash.deletedPerDay", { period: periodLabel })}
                  />
                </OverviewCard>
                <OverviewCard
                  label={t("dash.commitsCard")}
                  value={Number(totals.value.commits).toLocaleString()}
                  numericValue={Number(totals.value.commits)}
                  tone="commits"
                  dot="var(--orange)"
                >
                  <Sparkline
                    values={commitsSeries}
                    color="var(--orange)"
                    ariaLabel={t("dash.commitsPerDay", { period: periodLabel })}
                  />
                </OverviewCard>
              </>
            )}
        </div>
        {
          /* Flow bar: code/tests split of the lines added over the
             period — varies with Today/3D/30D/All. Only if tests
             are measured: without known tests, the code share would not
             be "100 % code". */
        }
        {Number(totals.value.added) > 0 && Number(totals.value.testAdded) > 0 && (
          <div class="code-test-split">
            <SegmentedBar
              parts={[
                {
                  value: Number(totals.value.added) -
                    Number(totals.value.testAdded),
                  color: "var(--accent)",
                  label: t("dash.code"),
                },
                {
                  value: Number(totals.value.testAdded),
                  color: "var(--green)",
                  label: t("dash.tests"),
                },
              ]}
              segments={30}
              ariaLabel={t("dash.ariaSplitAdded", {
                code: Math.round(
                  ((Number(totals.value.added) -
                    Number(totals.value.testAdded)) /
                    Number(totals.value.added)) * 100,
                ),
                tests: Math.round(
                  (Number(totals.value.testAdded) /
                    Number(totals.value.added)) * 100,
                ),
                period: periodLabel,
              })}
            />
            <span class="code-test-label">
              {t("dash.splitLabel", {
                code: (Number(totals.value.added) -
                  Number(totals.value.testAdded)).toLocaleString(),
                tests: Number(totals.value.testAdded).toLocaleString(),
                period: periodLabel,
              })}
            </span>
          </div>
        )}
      </div>
      {dashboardError && !loading && (
        <ErrorBanner
          error={dashboardError}
          message={t("dash.errSummary")}
          suffix={
            projects.value.length > 0 ? t("common.lastKnown") : undefined
          }
          onRetry={retryLoad}
        />
      )}
      <div class="section">
        <div class="projects-section-head">
          <SectionTitle count={projects.value.length}>{t("dash.projectsTitle")}</SectionTitle>
          {/* SPEC-051: NO inline status row anymore — the
              CSV export confirmation lives in the bottom-right toast
              (ToastHost in the shell), the row renders nothing
              more. */}
          {/* SPEC-057: the "sorted by activity · 📝 = readme" meta is
              REMOVED — the sort is visible in the card order and the
              activity column, the glyph legend lived on the
              cards (removed too, variant B). The row only carries
              the title and the filter tool. */}
          {/* SPEC-051/057: filter COLLAPSIBLE as the LAST child of the
              row — the existing `space-between` calibrates it to the RIGHT
              EDGE, aligned with the grid; on click, the same
              `.projects-filter` box (inset, border, radius-md, auto focus)
              extends TO THE LEFT from that fixed edge. Magnifier
              button (rail glyph, accent if an active query is folded) closed.
              Rendered from FILTER_THRESHOLD = 6, unchanged threshold;
              Settings › Projects keeps its permanent field. */}
          {showFilter &&
            (filterOpen.value ? (
              <div class="projects-filter" ref={filterBoxRef}>
                <IconSearch />
                <input
                  type="text"
                  class="filter-input"
                  ref={filterInputRef}
                  placeholder={t("dash.projectsFilterPlaceholder")}
                  aria-label={t("dash.projectsFilterAria")}
                  value={projectsFilter.value}
                  onInput={(e) => {
                    projectsFilter.value = e.currentTarget.value;
                  }}
                  onKeyDown={(e) => {
                    // Fold path n°1: Escape. The query survives (filtering
                    // continues, unchanged semantics) — only the screen
                    // folds.
                    if (e.key === "Escape") filterOpen.value = false;
                  }}
                  onBlur={() => {
                    // Fold path n°2: blur with an EMPTY field. With an
                    // active query, we stay open (clicking elsewhere
                    // and Escape remain the two other doors).
                    if (projectsFilter.value.trim() === "") {
                      filterOpen.value = false;
                    }
                  }}
                />
              </div>
            ) : (
              <button
                type="button"
                class={
                  filterActive
                    ? "projects-filter-toggle active"
                    : "projects-filter-toggle"
                }
                aria-label={t("dash.projectsFilterToggle")}
                onClick={() => {
                  filterOpen.value = true;
                }}
              >
                <IconSearch />
              </button>
            ))}
        </div>
        {loading
          ? (
            <div class="projects-table" role="table" aria-hidden="true">
              <div class="projects-head" role="row">
                <span class="projects-head-cell" role="columnheader">
                  {t("common.project")}
                </span>
                <span
                  class="projects-head-cell projects-head-num"
                  role="columnheader"
                >
                  {t("dash.headLines")}
                </span>
                <span class="projects-head-cell" role="columnheader">
                  {t("dash.headCodeTests")}
                </span>
                <span
                  class="projects-head-cell projects-head-num"
                  role="columnheader"
                >
                  {t("common.added")}
                </span>
                <span
                  class="projects-head-cell projects-head-num"
                  role="columnheader"
                >
                  {t("common.deleted")}
                </span>
                <span
                  class="projects-head-cell projects-head-num"
                  role="columnheader"
                >
                  {t("common.commits")}
                </span>
                <span class="projects-head-cell" role="columnheader">
                  {t("common.roadmap")}
                </span>
              </div>
              <div class="projects-body" role="rowgroup">
                {Array.from({ length: TABLE_SKELETON_ROWS }, (_, i) => (
                  <ProjectRowSkeleton key={i} />
                ))}
              </div>
            </div>
          )
          : projects.value.length === 0
          ? (
            <div class="empty-state" data-empty-state>
              <h2>{t("dash.noProjects")}</h2>
              <p>
                {t("dash.noProjectsHint1")} <code>POST /api/projects</code>{" "}
                {t("dash.noProjectsHintOr")} <code>nexus migrate</code>
                {t("dash.noProjectsHint2")}
              </p>
            </div>
          )
          : (
            <div
              class="projects-table"
              role="table"
              aria-label={t("dash.ariaSortedTable")}
              ref={gridRef}
            >
              <div class="projects-head" role="row">
                <span class="projects-head-cell" role="columnheader">
                  {t("common.project")}
                </span>
                <span
                  class="projects-head-cell projects-head-num"
                  role="columnheader"
                >
                  {t("dash.headLines")}
                </span>
                <span class="projects-head-cell" role="columnheader">
                  {t("dash.headCodeTests")}
                </span>
                <span
                  class="projects-head-cell projects-head-num"
                  role="columnheader"
                >
                  {t("common.added")}
                </span>
                <span
                  class="projects-head-cell projects-head-num"
                  role="columnheader"
                >
                  {t("common.deleted")}
                </span>
                <span
                  class="projects-head-cell projects-head-num"
                  role="columnheader"
                >
                  {t("common.commits")}
                </span>
                <span class="projects-head-cell" role="columnheader">
                  {t("common.roadmap")}
                </span>
              </div>
              {visibleProjects.length === 0 ? (
                /* SPEC-048, board 02: the grid yields to the
                   message (dedicated key `dash.projectsNoMatch`, rendered
                   discreet/italic like the Settings reference) — neither
                   rows nor a Totals row, which no longer makes sense. */
                <div class="projects-body" role="rowgroup">
                  <div class="projects-filter-row" role="row">
                    <span class="projects-filter-none" role="cell">
                      {t("dash.projectsNoMatch", { filter: projectsFilter.value })}
                    </span>
                  </div>
                </div>
              ) : (
                <>
                  <div class="projects-body" role="rowgroup">
                    {visibleProjects.map(
                      (pc) => (
                        <ProjectRow key={pc.id} pc={pc} status={statusById.get(pc.id)} />
                      ),
                    )}
                  </div>
                  {/* The totals stay those of the ENTIRE dataset (SPEC-048:
                      the filter hides rows, it recomputes nothing —
                      same stance as the title's counter). */}
                  <ProjectTotalsRow totals={totals.value} roadmapPct={roadmapPct} />
                </>
              )}
            </div>
          )}
      </div>
      <READMEViewer />
    </div>
  );
}
