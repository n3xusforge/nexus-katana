import { useSignal } from "@preact/signals";
import { useEffect } from "preact/hooks";
import { useT } from "../i18n";
import AppShell from "../components/AppShell";
import ChartsSection from "../charts/ChartsSection";
import CommitTable from "../components/CommitTable";
import ExportButton from "../components/ExportButton";
import ReadmeSection from "../components/ReadmeSection";
import READMEViewer from "../components/READMEViewer";
import RefreshButton from "../components/RefreshButton";
import ErrorBanner from "../components/ErrorBanner";
import { Sk, SkLine, SkValue } from "../components/Skeleton";
import { REFRESH_OK, type RefreshAttempt } from "../components/refresh-outcome";
import {
  ApiError,
  fetchLatestSnapshot,
  fetchProject,
  fetchProjectCommits,
  fetchProjectLoc,
  fetchDoc,
  scanProject,
  networkFailure,
  type ApiFailure,
} from "../lib/api";
import { lastScanEvent, stripStepLabel, scanProgressMap } from "../lib/scan-progress";
import type { CommitPageData } from "../lib/generated/CommitPageData";
import type { LocData } from "../lib/generated/LocData";
import type { ProjectInfo } from "../lib/generated/ProjectInfo";
import type { SnapshotDetail } from "../lib/generated/SnapshotDetail";
import { detailPeriodDays } from "../lib/shell-state";
import { periodWindowLabel } from "../components/PeriodSelector";
import { parseRoadmapContent, type ParsedRoadmap } from "../lib/roadmap";

/**
 * "/project/:id" route — detail page: metric bar (the current
 * stock ONCE + the four ACTIVITY numbers of the window),
 * 3 charts, commits table, History table and roadmap. SPEC-050: the
 * window (1D/3D/7D/30D/All) comes from the UNIFIED topbar selector
 * (persisted signal `dr.detail.period.days`) — it re-calibrates the four
 * activity numbers, the Commits table AND the three charts.
 * SPA scope: everything is fetched (skeletons during loading), a
 * project in `status: error` displays a banner with the ENTIRE message
 * (real step + real delay + remedy, never truncated — SPEC-023) enriched
 * with the date and the **Retry scan** button, and the Refresh starts the
 * project scan (202, detached job) then reloads the data on the SSE return —
 * without a page reload.
 */

/** The state of a window series (SPEC-050): have the `history` points (loc)
 * or `daily_counts` (commits) been loaded FOR the current window,
 * and did the return succeed? `null` = in flight (skeletons). */
interface WindowSeries {
  days: number;
  ok: boolean;
}

/** Resolves the roadmap file: the project globs, then the legacy default. */
function roadmapCandidates(project: ProjectInfo): string[] {
  const globs = project.roadmapGlobs.filter((g) => g.trim() !== "");
  return globs.length > 0 ? globs : ["ROADMAP.md"];
}

/** The ceiling announced by a timeout message ("the 300 s scan limit")
 *  — the real duration applied by the server, in seconds. */
export function scanLimitFromMessage(error: string | null | undefined): number | null {
  const match = error?.match(/the (\d+) s scan limit/);
  return match ? Number(match[1]) : null;
}

async function loadRoadmap(
  id: string,
  project: ProjectInfo,
): Promise<ParsedRoadmap | null> {
  for (const candidate of roadmapCandidates(project)) {
    try {
      const doc = await fetchDoc(id, candidate);
      const parsed = parseRoadmapContent(doc.content);
      if (parsed) return parsed;
    } catch {
      // candidate absent (404/unresolved path): try the next one
    }
  }
  return null;
}

export default function ProjectRoute({ id }: { id: string }) {
  const t = useT();
  const project = useSignal<ProjectInfo | null>(null);
  const projectError = useSignal<ApiFailure | null>(null);
  const snapshot = useSignal<SnapshotDetail | null>(null);
  const snapshotError = useSignal<ApiFailure | null>(null);
  const loc = useSignal<LocData | null>(null);
  const commitsMeta = useSignal<CommitPageData | null>(null);
  // SPEC-050: state of the current window's series (history/daily_counts)
  // — skeletons of the four activity numbers as long as the selector's
  // window has not been reloaded, dash "—" if it failed.
  const locSeries = useSignal<WindowSeries | null>(null);
  const countsSeries = useSignal<WindowSeries | null>(null);
  const roadmap = useSignal<ParsedRoadmap | null>(null);
  const notFound = useSignal(false);
  // increment triggered after a successful scan → quiet reload of the data
  const dataTick = useSignal(0);

  // SPEC-045: the tab title lives in ITS OWN effect (language + project
  // name) — independent of data loading: a language
  // change triggers no fetch.
  useEffect(() => {
    document.title = project.value !== null
      ? t("titles.projectNamed", { name: project.value.name })
      : t("titles.project");
  }, [t, project.value?.name]);

  useEffect(() => {
    let cancelled = false;

    async function loadAll() {
      projectError.value = null;
      snapshotError.value = null;
      notFound.value = false;
      try {
        const info = await fetchProject(id);
        if (cancelled) return;
        project.value = info;
      } catch (err) {
        if (cancelled) return;
        if (err instanceof ApiError && err.code === "not_found") {
          notFound.value = true;
        } else {
          projectError.value = err instanceof ApiError
            ? err.failure
            : networkFailure(err);
        }
        return;
      }

      // Last known snapshot (the metric bar's current
      // stock) — SPEC-050: the window series (history and
      // daily_counts) are loaded by the dedicated effect below, which
      // follows the topbar period selector.
      try {
        const detail = await fetchLatestSnapshot(id);
        if (!cancelled) snapshot.value = detail;
      } catch (err) {
        if (!cancelled) {
          snapshotError.value = err instanceof ApiError
            ? err.failure
            : networkFailure(err);
        }
      }
      if (!cancelled && project.value) {
        roadmap.value = await loadRoadmap(id, project.value);
      }
    }

    void loadAll();
    return () => {
      cancelled = true;
    };
  }, [id]);

  // SPEC-050 — the window series: `history` (loc) and
  // `daily_counts` (commits) follow the UNIFIED topbar selector;
  // a window change reloads both. The four activity
  // numbers of the metric bar, the History table and the charts
  // gate (`history.length`) derive from them — zero new calls:
  // the endpoints already accept any window, `all` included.
  useEffect(() => {
    let cancelled = false;
    const wanted = detailPeriodDays.value;

    async function loadWindow() {
      try {
        const locData = await fetchProjectLoc(id, wanted);
        if (!cancelled) {
          loc.value = locData;
          locSeries.value = { days: wanted, ok: true };
        }
      } catch (err) {
        if (!cancelled) {
          // The OLD window's points must not stay under
          // a window they do not describe: we remove them.
          loc.value = null;
          locSeries.value = { days: wanted, ok: false };
          snapshotError.value = snapshotError.value ??
            (err instanceof ApiError ? err.failure : networkFailure(err));
        }
      }
      try {
        const commits = await fetchProjectCommits(id, wanted);
        if (!cancelled) {
          commitsMeta.value = commits;
          countsSeries.value = { days: wanted, ok: true };
        }
      } catch {
        // `daily_counts` only serves the History table's Commits column
        // and the commits number — a failure removes them (same
        // convention as the column: "—"), without hiding the rest.
        if (!cancelled) {
          commitsMeta.value = null;
          countsSeries.value = { days: wanted, ok: false };
        }
      }
    }

    void loadWindow();
    return () => {
      cancelled = true;
    };
  }, [id, detailPeriodDays.value]);

  // After a scan (Refresh): quiet reload of the page data.
  useEffect(() => {
    if (dataTick.value <= 1) return;
    let cancelled = false;
    (async () => {
      try {
        snapshot.value = await fetchLatestSnapshot(id);
        snapshotError.value = null;
      } catch (err) {
        if (!cancelled) {
          snapshotError.value = err instanceof ApiError
            ? err.failure
            : networkFailure(err);
        }
      }
      // SPEC-050: the current window's series (no longer a hardcoded `30`)
      // — a failure stays silent: the data already on
      // screen still describes the right window, it is just
      // slightly behind the scan.
      try {
        loc.value = await fetchProjectLoc(id, detailPeriodDays.value);
      } catch {
        // silent: the concerned chart's banner displays the error
      }
      try {
        commitsMeta.value = await fetchProjectCommits(
          id,
          detailPeriodDays.value,
        );
      } catch {
        // silent: same reason — the History table keeps its numbers
      }
      if (!cancelled && project.value) {
        roadmap.value = await loadRoadmap(id, project.value);
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [dataTick.value]);

  // SPEC-023: the detached job's outcome arrives via the SSE — scan.done /
  // scan.failed for THIS project reload the page (status, banner,
  // numbers). No polling.
  useEffect(() => {
    const unsubscribe = lastScanEvent.subscribe((event) => {
      if (
        event &&
        (event.event === "scan.done" || event.event === "scan.failed") &&
        event.project_id === id
      ) {
        dataTick.value++;
        void (async () => {
          try {
            project.value = await fetchProject(id);
          } catch {
            // silent: the full reload remains possible
          }
        })();
      }
    });
    return unsubscribe;
  }, [id]);

  // Retry scan (banner): same path as the Refresh — 202, the outcome
  // arrives via the SSE (the effect above reloads the page).
  const retrying = useSignal(false);
  const retryScan = async (): Promise<void> => {
    retrying.value = true;
    try {
      await scanProject(id);
      project.value = await fetchProject(id);
    } catch {
      // 409 scan_in_progress: the job is already in flight — the SSE will reload.
    } finally {
      retrying.value = false;
    }
  };

  const scanRefresh = async (): Promise<RefreshAttempt> => {
    try {
      // SPEC-023: the scan answers 202 (detached job) — the outcome arrives via
      // the SSE; the button stays at "Refreshing…" until the jobs in flight
      // return to zero (trackJobs), then reloads the page.
      await scanProject(id);
      return REFRESH_OK;
    } catch (err) {
      if (err instanceof ApiError && err.code !== "network") {
        return {
          result: "error",
          message: t("err.scanFailedStatus", {
            code: err.code,
            message: err.message,
          }),
          retryable: false,
        };
      }
      throw err; // network failure: classified + single retry by RefreshButton
    }
  };

  const reloadAfterScan = () => {
    dataTick.value++;
  };

  // History table: LOC history (chronological) + commits/day
  // (daily_counts, descending on the API side) aligned by date. Display in
  // legacy order: DESCENDING dates (the reporter's `getSnapshotHistory`
  // sorts `b.date.localeCompare(a.date)`) — the API returns chronological
  // order, suited to the charts; gap found by the SPEC-002 pixel
  // proof (reversed History table).
  const countsByDate = new Map<string, number>();
  for (const dc of commitsMeta.value?.daily_counts ?? []) {
    countsByDate.set(dc.date, Number(dc.count));
  }
  const history = [...(loc.value?.history ?? [])].sort((a, b) =>
    b.date.localeCompare(a.date),
  );

  // SPEC-050 — the current window (unified topbar selector) and the
  // four ACTIVITY numbers it recomputes (contract 2a), derived from the
  // already-loaded series — zero new endpoints:
  // - commits_W = Σ daily_counts.count (snapshot_day semantics, identical
  //   to /api/summary — NOT the `commits` table count);
  // - +lines_W / −lines_W = Σ history.added / Σ history.deleted;
  // - Δ LOC = history[last].total_lines − history[first].total_lines
  //   over the window's points (the API returns chronological order) —
  //   net variation of the stock, deliberately ≠ Σ(added−deleted) when
  //   days without a snapshot separate two points (definition locked
  //   by the spec).
  // The current stock (last snapshot) stays displayed ONCE, outside the
  // window; the activity labels carry the window ("Added · 7 d").
  const days = detailPeriodDays.value;
  const locResolved = locSeries.value?.days === days;
  const countsResolved = countsSeries.value?.days === days;
  const locOk = locResolved && locSeries.value?.ok === true;
  const locFailed = locResolved && !locOk;
  const countsOk = countsResolved && countsSeries.value?.ok === true;
  const countsFailed = countsResolved && !countsOk;
  const points = loc.value?.history ?? [];
  const windowCommits = (commitsMeta.value?.daily_counts ?? []).reduce(
    (sum, dc) => sum + Number(dc.count),
    0,
  );
  const windowAdded = points.reduce((sum, p) => sum + Number(p.added), 0);
  const windowDeleted = points.reduce((sum, p) => sum + Number(p.deleted), 0);
  const windowDeltaLoc = points.length > 0
    ? Number(points[points.length - 1].total_lines) - Number(points[0].total_lines)
    : 0;
  // The window carried by the labels: short form for the four
  // activity metrics ("1 d", "30 d", "all" — board 01), long
  // form for the count row and the History title ("window
  // 30 days" — board 02).
  const windowShort = days === Infinity
    ? t("time.windowAllShort")
    : t("time.windowNDays", { n: days });
  const windowLong = periodWindowLabel(days, t);

  if (notFound.value) {
    return (
      <AppShell variant="detail" crumb={t("proj.title")}>
        <div class="not-found">
          <h1>{t("proj.notFoundTitle")}</h1>
          <p>
            {t("proj.notFoundBody1")} <code>{id}</code>
            {t("proj.notFoundBody2")}
          </p>
          <a href="/" class="back-link">{t("shell.backToDashboard")}</a>
        </div>
      </AppShell>
    );
  }

  const info = project.value;
  const scanFailed = info !== null && info.status === "error";
  // SPEC-024 (mockup 06): the discreet marker of the running scan — seen by
  // the hydration (`info.status === "running"`, page loaded mid-scan)
  // OR by the SSE session (`scanProgressMap`, scan started from this
  // page). The step follows the Settings view ("Scanning — reading history")
  // when it is known; the last scan's numbers STAY.
  const runStepLabel = (() => {
    const entry = info !== null ? scanProgressMap.value[info.id] : undefined;
    return entry !== undefined && entry.step !== undefined
      ? stripStepLabel(entry.step)
      : undefined;
  })();
  const scanning = info !== null &&
    (info.status === "running" || scanProgressMap.value[info.id] !== undefined);
  // The banner meta (SPEC-023, mockup 05): the duration actually
  // applied (from the message — "the 300 s scan limit") and the date of
  // the failure (the status toggle).
  const limitSeconds = scanLimitFromMessage(info?.error);
  const failedAt = info?.updatedAt ? new Date(info.updatedAt) : null;
  const now = new Date();
  const failedAtLabel = failedAt
    ? failedAt.toDateString() === now.toDateString()
      ? t("proj.failedToday", { time: failedAt.toTimeString().slice(0, 5) })
      : t("proj.failedOn", {
        date: failedAt.toISOString().slice(0, 10),
        time: failedAt.toTimeString().slice(0, 5),
      })
    : null;

  return (
    <AppShell variant="detail" crumb={info?.name ?? t("proj.title")} periodSelector>
      <div class="project-detail">
        <a href="/" class="back-link">{t("proj.backToDashboard")}</a>

        <div class="project-header">
          {info
            ? (
              <>
                <h1 class="project-name">{info.name}</h1>
                <code class="project-path">{info.path}</code>
                {/* SPEC-024 (mockup 06): the discreet running-scan
                    marker — the last scan's numbers STAY, the state is
                    said by the ring and the WORD, no invented banner.
                    The step follows the Settings view ("Scanning — reading
                    history") when it is known to the session. */}
                {scanning && (
                  <span class="project-runmark" role="status">
                    <span class="project-runmark-ring" aria-hidden="true" />
                    {runStepLabel
                      ? t("proj.scanningStep", { step: runStepLabel })
                      : t("proj.scanning")}
                  </span>
                )}
                {info.hasReadme && <ReadmeSection projectId={info.id} />}
                <RefreshButton
                  trackJobs
                  refresh={scanRefresh}
                  onRefreshComplete={reloadAfterScan}
                />
              </>
            )
            : (
              <>
                <h1 class="project-name" aria-hidden="true">
                  <Sk class="sk-value" w="40%" />
                </h1>
                <code class="project-path"><SkLine w="30%" /></code>
              </>
            )}
        </div>

        {scanFailed && info && (
          <div class="backfill-banner" role="alert" data-state="error">
            <strong>{t("proj.scanFailed")}</strong>
            {" "}
            —{" "}
            {snapshot.value
              ? t("proj.failedLastKnown")
              : t("proj.failedNoData")}
            <p class="scan-error-message">
              {info.error ?? t("proj.unknownError")}
            </p>
            <p class="scan-error-meta">
              {limitSeconds !== null && `${t("proj.failedAfter", { n: limitSeconds })} — `}
              {failedAtLabel && `${failedAtLabel}. `}
              {t("proj.retryRuns")}
            </p>
            <div class="scan-error-actions">
              <button
                type="button"
                class="settings-btn primary retry-btn"
                disabled={retrying.value}
                onClick={() => {
                  void retryScan();
                }}
              >
                {retrying.value ? t("proj.retrying") : t("proj.retryScan")}
              </button>
              <button
                type="button"
                class="settings-btn retry-btn"
                onClick={reloadAfterScan}
              >
                {t("common.reload")}
              </button>
            </div>
          </div>
        )}

        <READMEViewer />

        {projectError.value && (
          <ErrorBanner
            error={projectError.value}
            message={t("err.unableProject")}
            onRetry={reloadAfterScan}
          />
        )}

        {info && !snapshot.value && !snapshotError.value && (
          <div class="metrics-bar" aria-hidden="true">
            {Array.from({ length: 5 }, (_, i) => (
              <div class="metric" key={i}>
                <SkValue />
                <span class="metric-label">…</span>
              </div>
            ))}
          </div>
        )}

        {snapshot.value && (
          <div class="metrics-bar">
            {/* SPEC-050 (contract 2a): the current stock, visible ONCE —
                it comes from the last snapshot and does not depend on the window. */}
            <div class="metric">
              <span class="metric-value">
                {Number(snapshot.value.totalLines).toLocaleString()}
              </span>
              <span class="metric-label">{t("proj.metricStockLines")}</span>
            </div>
            {/* The four ACTIVITY numbers of the window: re-calibrated by the
                topbar selector; skeleton while in flight (SPEC-006
                pattern), dash "—" if the series failed (History
                table convention). */}
            <div class="metric">
              {countsOk
                ? (
                  <span class="metric-value">
                    {windowCommits.toLocaleString()}
                  </span>
                )
                : countsFailed
                ? <span class="metric-value">—</span>
                : <SkValue />}
              <span class="metric-label">
                {t("proj.metricCommitsWindow", { window: windowShort })}
              </span>
            </div>
            <div class="metric">
              {locOk
                ? (
                  <span class={`metric-value${windowAdded > 0 ? " added" : ""}`}>
                    +{windowAdded.toLocaleString()}
                  </span>
                )
                : locFailed
                ? <span class="metric-value">—</span>
                : <SkValue />}
              <span class="metric-label">
                {t("proj.metricAddedWindow", { window: windowShort })}
              </span>
            </div>
            <div class="metric">
              {locOk
                ? (
                  <span
                    class={`metric-value${windowDeleted > 0 ? " deleted" : ""}`}
                  >
                    −{windowDeleted.toLocaleString()}
                  </span>
                )
                : locFailed
                ? <span class="metric-value">—</span>
                : <SkValue />}
              <span class="metric-label">
                {t("proj.metricDeletedWindow", { window: windowShort })}
              </span>
            </div>
            <div class="metric">
              {locOk
                ? (
                  <span class="metric-value">
                    {windowDeltaLoc > 0 ? "+" : windowDeltaLoc < 0 ? "−" : ""}
                    {Math.abs(windowDeltaLoc).toLocaleString()}
                  </span>
                )
                : locFailed
                ? <span class="metric-value">—</span>
                : <SkValue />}
              <span class="metric-label">
                {t("proj.metricDeltaLocWindow", { window: windowShort })}
              </span>
            </div>
          </div>
        )}

        {snapshotError.value && !snapshot.value && (
          <p class="no-data">
            {t("proj.noSnapshot")}
            {snapshotError.value.code === "not_found"
              ? "."
              : ` (${snapshotError.value.code}: ${snapshotError.value.message}).`}
          </p>
        )}

        {history.length >= 1 && <ChartsSection projectId={id} />}

        <section class="section">
          <div class="section-header-row">
            <h2 class="section-title">{t("proj.sectionCommits")}</h2>
            {/* SPEC-051: no more inline status row — the
                CSV export confirmation lives in the bottom-right toast
                (ToastHost in the shell). */}
            <ExportButton />
          </div>
          {/* SPEC-050: the Commits table window follows the unified
              topbar selector — no more hardcoded `days={30}`. */}
          <CommitTable projectId={id} days={days} />
        </section>

        {history.length > 1 && (
          <section class="section">
            {/* SPEC-050: the title carries the window — the History table
                shows the selector window's points. */}
            <h2 class="section-title">
              {t("proj.sectionHistoryWindow", { window: windowLong })}
            </h2>
            <div class="table-wrapper">
              <table class="history-table">
                <thead>
                  <tr>
                    <th>{t("common.date")}</th>
                    <th>{t("proj.headTotalLines")}</th>
                    <th>{t("common.added")}</th>
                    <th>{t("common.deleted")}</th>
                    <th>{t("common.commits")}</th>
                  </tr>
                </thead>
                <tbody>
                  {history.map((s) => (
                    <tr key={s.date}>
                      <td class="mono">{s.date}</td>
                      <td class="num">
                        {Number(s.total_lines).toLocaleString()}
                      </td>
                      <td
                        class={`num${s.added > 0 ? " added" : ""}`}
                      >
                        +{Number(s.added).toLocaleString()}
                      </td>
                      <td class={`num${s.deleted > 0 ? " deleted" : ""}`}>
                        −{Number(s.deleted).toLocaleString()}
                      </td>
                      <td class="num">{countsByDate.get(s.date) ?? "—"}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          </section>
        )}

        {roadmap.value && roadmap.value.rawContent && (
          <section class="section">
            <h2 class="section-title">{t("common.roadmap")}</h2>
            <div class="roadmap-raw-content">
              <pre>{roadmap.value.rawContent}</pre>
            </div>
          </section>
        )}

        {roadmap.value && roadmap.value.totalTasks > 0 && (
          <section class="section">
            <h2 class="section-title">
              {t("proj.roadmapProgress", {
                pct: roadmap.value.completionPercent,
                done: roadmap.value.doneTasks,
                total: roadmap.value.totalTasks,
              })}
            </h2>
            <div class="roadmap-bar-wide">
              <div
                class="roadmap-fill-wide"
                style={`width:${roadmap.value.completionPercent}%`}
              />
            </div>
            {roadmap.value.sections.map((sec) => (
              <div class="roadmap-section" key={sec.title}>
                <h3 class="roadmap-section-title">{sec.title}</h3>
                <ul class="roadmap-tasks">
                  {sec.tasks.map((task, i) => (
                    <li
                      key={`${sec.title}:${i}`}
                      class={task.done ? "task-done" : "task-pending"}
                    >
                      <span class="task-check">{task.done ? "x" : " "}</span>
                      {task.label}
                    </li>
                  ))}
                </ul>
              </div>
            ))}
          </section>
        )}
      </div>
    </AppShell>
  );
}
