import { signal } from "@preact/signals";
import { exportCsvSaveNative } from "./tauri";
import { showToast } from "./toast";
import {
  persistedBool,
  persistedMs,
  persistedPeriodDays,
  persistedSignal,
} from "./persisted-signal";

/**
 * Shared state of the "future night" shell, consumed by several islands
 * (Rail, TopbarActions, DashboardView). The module signals are shared
 * between all islands client-side (same module instance); on the
 * server side they keep their initial value (never mutated in SSR), which makes
 * the initial rendering deterministic and leak-free between requests.
 */

/**
 * Selected period (days), persisted in `localStorage` (`dr.period.days`,
 * REDESIGN-2l) via `persistedSignal` — initial read client-side only,
 * default value `1` (Today) in SSR. The `persistedPeriodDays` validator
 * handles `1/3/7/30` and the `"Infinity"` sentinel (All), which is not
 * JSON-serialisable. `DashboardView` already resynchronises the data on
 * mount when the restored value ≠ 1.
 */
const period = persistedSignal("dr.period.days", 1, persistedPeriodDays);

/** Selected period for reading (days; `Infinity` = All). */
export const periodDays = period.signal;

/** Sets and persists the selected period. */
export const setPeriodDays = period.set;

/**
 * Detail page period (SPEC-050): DEDICATED signal, persisted in
 * `localStorage` (`dr.detail.period.days`) via `persistedSignal` — the detail
 * page choice stays INDEPENDENT of the dashboard one (`dr.period.days`).
 * Same `persistedPeriodDays` validator as-is (1/3/7/30 + the
 * "Infinity" sentinel for All, already proven on the dashboard side), fallback to the default
 * in case of a corrupted value. The default is **1 day** ("Today"), a decision
 * FROZEN on board 01 (alignment on the dashboard's actual default,
 * observed `dr.period.days = 1`) — it is the constant below AND the
 * fallback (contract 4). This signal drives, from ONE single selector rendered in the
 * `.topbar-controls` slot of the `detail` variant, the four activity
 * numbers of the metric bar, the Commits table window and
 * the three charts of the Activity section.
 */
const DETAIL_PERIOD_DEFAULT_DAYS = 1;

const detailPeriod = persistedSignal(
  "dr.detail.period.days",
  DETAIL_PERIOD_DEFAULT_DAYS,
  persistedPeriodDays,
);

/** Detail page period for reading (days; `Infinity` = All). */
export const detailPeriodDays = detailPeriod.signal;

/** Sets and persists the detail page period. */
export const setDetailPeriodDays = detailPeriod.set;

/**
 * The result of the last desktop CSV export (SPEC-043, SPEC-051): a
 * bottom-right TOAST (the minimal system of `lib/toast.ts` rendered by the
 * shell `ToastHost`) replaces the D1-A inline row — the
 * Rail trigger (dashboard) and the ExportButton button (project page)
 * feed the SAME channel, visible from anywhere during the ~6 s
 * lifetime (the toast survives navigation: the signal is a module one, the
 * ToastHost is in the shell). The web DOM gains NO element:
 * this flow is only called under `isTauriDesktop()` (contract 8) and
 * cancelling the dialog produces NOTHING (the SPEC-043 discretion
 * survives: the contract only enumerates success and failure).
 */

/**
 * Starts the desktop export (`export_csv_save`, SPEC-043) and carries the
 * outcome into the toast (SPEC-051): written → success toast (key
 * `shell.exportSaved` reused); cancelled → clean no-op, said
 * quietly — NO notification; failure → error toast on the same
 * channel (`shell.exportFailed`, `--red` text) + console.error (the
 * desktop log carries the named cause). Called ONLY under
 * `isTauriDesktop()` — the web branch stays `globalThis.open` (SPEC-041
 * unchanged) and never touches the toast.
 */
export function startNativeCsvExport(query: string): void {
  exportCsvSaveNative(query).then(
    (path) => {
      if (path) {
        showToast({ key: "shell.exportSaved", params: { path } });
      }
    },
    (error: unknown) => {
      console.error("Export CSV:", error);
      showToast({ key: "shell.exportFailed", tone: "error" });
    },
  );
}

/** Counter incremented after a successful refresh; DashboardView reloads the
    summary data when it changes. */
export const refreshTick = signal(0);

/**
 * Auto-refresh (specs/REDESIGN-2i): enabled by default at 60 s, configurable
 * to 10 min or off (via `autoRefreshEnabled`). Persisted in `localStorage`
 * (`dr.autoRefresh.enabled` / `dr.autoRefresh.intervalMs`) via
 * `persistedSignal` — initial read client-side only, safe default
 * value in SSR (REDESIGN-2i "Error conditions").
 */

/** Intervals offered by the control (60 s to observe the cycle, 10 min
    the target value in production). */
export const AUTO_REFRESH_INTERVALS_MS = [60_000, 600_000] as const;

/** Validation bounds of the persisted interval (1 s → 1 h). */
const MIN_INTERVAL_MS = 1_000;
const MAX_INTERVAL_MS = 3_600_000;

const enabled = persistedSignal(
  "dr.autoRefresh.enabled",
  true,
  persistedBool,
);
const interval = persistedSignal(
  "dr.autoRefresh.intervalMs",
  60_000,
  (raw) => {
    const ms = persistedMs(MIN_INTERVAL_MS)(raw);
    if (ms > MAX_INTERVAL_MS) throw new Error(`interval too large: ${ms}`);
    return ms;
  },
);

/** Auto-refresh enabled? (persisted) */
export const autoRefreshEnabled = enabled.signal;
export const setAutoRefreshEnabled = enabled.set;

/** Period between two auto-refreshes in ms (persisted). */
export const autoRefreshIntervalMs = interval.signal;
export const setAutoRefreshIntervalMs = interval.set;
