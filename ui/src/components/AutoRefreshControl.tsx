import { useT } from "../i18n";
import {
  AUTO_REFRESH_INTERVALS_MS,
  autoRefreshEnabled,
  autoRefreshIntervalMs,
  setAutoRefreshEnabled,
  setAutoRefreshIntervalMs,
} from "../lib/shell-state";

/** Interval labels (60 s to observe the cycle, 10 min in
 *  prod). Compact units: outside the catalogue (see the head of
 *  `i18n/catalogues/en.ts`). */
const INTERVAL_LABELS: Record<number, string> = {
  60_000: "60s",
  600_000: "10min",
};

/**
 * Topbar auto-refresh control (specs/REDESIGN-2i): an on/off switch
 * (`role="switch"` + `aria-checked`) and an interval selector
 * (60 s / 10 min). The state lives in `shell-state.ts` (signals shared with the
 * RefreshButton engine) and is **persisted** in `localStorage` at every
 * change. The engine reads `autoRefreshEnabled` / `autoRefreshIntervalMs` and
 * only shows the interval selector when auto-refresh is active.
 *
 */
export default function AutoRefreshControl() {
  const t = useT();
  const enabled = autoRefreshEnabled.value;
  const intervalMs = autoRefreshIntervalMs.value;
  return (
    <div class="auto-refresh">
      <button
        type="button"
        class={`auto-refresh-toggle${enabled ? " is-on" : ""}`}
        role="switch"
        aria-checked={enabled}
        aria-label={t("shell.autoRefreshAria")}
        title={t("shell.autoRefreshAria")}
        onClick={() => setAutoRefreshEnabled(!enabled)}
        data-on={enabled}
      >
        <span class="auto-refresh-switch" aria-hidden="true" />
        <span class="auto-refresh-label">{t("shell.autoRefresh")}</span>
      </button>
      {enabled && (
        <select
          class="auto-refresh-interval"
          aria-label={t("shell.autoRefreshIntervalAria")}
          title={t("shell.autoRefreshIntervalAria")}
          value={String(intervalMs)}
          onChange={(e) =>
            setAutoRefreshIntervalMs(Number(e.currentTarget.value))}
        >
          {AUTO_REFRESH_INTERVALS_MS.map((ms) => (
            <option key={ms} value={String(ms)}>
              {INTERVAL_LABELS[ms] ?? `${Math.round(ms / 1000)}s`}
            </option>
          ))}
        </select>
      )}
    </div>
  );
}
