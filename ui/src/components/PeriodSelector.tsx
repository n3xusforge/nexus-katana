import { useT, type TKey, type TFunc } from "../i18n";

interface PeriodOption {
  /** Label key (SPEC-045: the catalogue carries "Today", "3 days"…). */
  labelKey: TKey;
  days: number;
}

const PERIODS: PeriodOption[] = [
  { labelKey: "shell.periodToday", days: 1 },
  { labelKey: "shell.periodNDays", days: 3 },
  { labelKey: "shell.periodNDays", days: 7 },
  { labelKey: "shell.periodNDays", days: 30 },
  { labelKey: "shell.periodAll", days: Infinity },
];

interface PeriodSelectorProps {
  days: number;
  onChange: (days: number) => void;
}

/** The label of a period (exported: DashboardView composes the sparkline
 *  aria labels with the same vocabulary). */
export function periodLabelKey(days: number): TKey {
  return days === 1
    ? "shell.periodToday"
    : days === Infinity
    ? "shell.periodAll"
    : "shell.periodNDays";
}

/**
 * The "long" label of a window, prose form (SPEC-050, boards
 * 01/02): "1 day", "3 days"… "whole history" — carried by the
 * count row of the Commits table and the title of the History table.
 * 3/7/30 reuse `shell.periodNDays` (same words as the selector);
 * 1 day (singular) and All have their dedicated forms `time.windowOneDay`
 * / `time.windowAllLong`. `t` is passed by the caller (useT).
 */
export function periodWindowLabel(days: number, t: TFunc): string {
  return days === 1
    ? t("time.windowOneDay")
    : days === Infinity
    ? t("time.windowAllLong")
    : t("shell.periodNDays", { n: days });
}

export default function PeriodSelector(
  { days, onChange }: PeriodSelectorProps,
) {
  const t = useT();
  return (
    <div class="period-selector">
      {PERIODS.map((p) => (
        <button
          type="button"
          key={p.days}
          class={`period-btn ${days === p.days ? "period-active" : ""}`}
          aria-pressed={days === p.days ? "true" : "false"}
          onClick={() => onChange(p.days)}
        >
          {t(p.labelKey, p.days === Infinity ? undefined : { n: p.days })}
        </button>
      ))}
    </div>
  );
}

export { PERIODS };
