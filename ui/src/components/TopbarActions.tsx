import AutoRefreshControl from "./AutoRefreshControl";
import PeriodSelector from "./PeriodSelector";
import RefreshButton from "./RefreshButton";
import { t } from "../i18n";
import { periodDays, refreshTick, setPeriodDays } from "../lib/shell-state";
import {
  ApiError,
  scanAll,
  type ApiFailure,
} from "../lib/api";
import { waveOpened } from "../lib/scan-progress";
import { REFRESH_OK, type RefreshAttempt } from "./refresh-outcome";

/**
 * Contextual controls of the title bar (dashboard): period selector
 * + refresh (+ auto-refresh control). Renders the CHILDREN of the
 * `.topbar-controls` slot — the container belongs to `AppShell`, which renders
 * it always (even empty outside the dashboard: it is what pushes the window
 * group to the right edge, layout.css `margin-left: auto`). Drives the shared
 * state:
 * - the period writes to `periodDays` via `setPeriodDays` (persisted in
 *   `localStorage`; DashboardView reloads /api/summary);
 * - the refresh writes to `refreshTick` (DashboardView reloads the summary
 *   and the activity after the scan).
 * The Refresh button hosts the **auto-refresh engine**: the timer triggers
 * the same "full refresh" (global scan then data reload),
 * pause on hidden tab. The switch + the interval live in
 * `AutoRefreshControl` (persisted).
 */
export default function TopbarActions() {
  /**
   * Dashboard "full refresh", legacy semantics (`GET /api/snapshot`
   * → `forceAllSnapshots`): `POST /api/scan` triggers ONE JOB PER PROJECT
   * and answers **202** `{triggered}` (SPEC-023) — each project's outcome
   * arrives via the SSE, the button stays at "Refreshing…" until the jobs
   * in flight return to zero (`trackJobs`), then `onRefreshComplete`
   * (→ `refreshTick`) reloads the summary and the activity.
   * - `triggered === 0` → ok (no project to scan);
   * - HTTP failure (SPEC-005 envelope) → error, not retryable;
   * - network failure → propagated (classified + single retry in RefreshButton).
   */
  const refreshAll = async (): Promise<RefreshAttempt> => {
    let outcome;
    try {
      outcome = await scanAll();
    } catch (err) {
      if (err instanceof ApiError && err.code !== "network") {
        const failure: ApiFailure = err.failure;
        return {
          result: "error",
          message: t("err.refreshFailedHttp", {
            code: failure.code,
            message: failure.message,
          }),
          retryable: false,
        };
      }
      throw err; // transient network: classification + retry on the RefreshButton side
    }
    if (Number(outcome.triggered) === 0) {
      return REFRESH_OK;
    }
    // SPEC-024: the wave was opened LOCALLY — the total (`triggered`
    // of the 202) is known and the aggregated strip's "x of y" is true.
    waveOpened(Number(outcome.triggered));
    return {
      result: "ok",
      message: "",
      retryable: false,
    };
  };

  return (
    <>
      <PeriodSelector
        days={periodDays.value}
        onChange={setPeriodDays}
      />
      <RefreshButton
        autoRefresh
        trackJobs
        refresh={refreshAll}
        onRefreshComplete={() => refreshTick.value++}
      />
      <AutoRefreshControl />
    </>
  );
}
