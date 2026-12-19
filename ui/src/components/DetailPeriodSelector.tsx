import PeriodSelector from "./PeriodSelector";
import { detailPeriodDays, setDetailPeriodDays } from "../lib/shell-state";

/**
 * Detail page period selector (SPEC-050): rendered in the
 * `.topbar-controls` slot of the shell in `detail` variant — FIVE options,
 * the SAME set as the dashboard (1 / 3 / 7 / 30 / Whole history, same
 * `.period-selector`/`.period-btn`/`.period-active` classes). It writes to
 * the DEDICATED `detailPeriodDays` signal (persisted `dr.detail.period.days`,
 * independent of the dashboard): ONE window chosen here re-calibrates the four
 * activity numbers of the metric bar, the window of the Commits
 * table AND the three charts of the Activity section — the local
 * selector of `ChartsSection` is gone. NO refresh nor auto-refresh here:
 * `TopbarActions` stays dashboard-only (contract 1).
 */
export default function DetailPeriodSelector() {
  return (
    <PeriodSelector
      days={detailPeriodDays.value}
      onChange={setDetailPeriodDays}
    />
  );
}
