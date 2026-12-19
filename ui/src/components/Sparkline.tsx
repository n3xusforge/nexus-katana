interface SparklineProps {
  /** Series of values, in chronological order. */
  values: number[];
  /** Colour (CSS token) of the bars. Default: var(--accent). */
  color?: string;
  /** Accessible label describing the plotted trend. */
  ariaLabel?: string;
}

/**
 * Heights (in %, bounded 0–100) of the bars, proportional to the maximum of the
 * series. Returns an empty array if the series is empty or flat at zero — nothing to
 * plot, the component then reserves the height without bars rather than inventing
 * signal. Pure and testable.
 */
export function sparklineHeights(values: number[]): number[] {
  const max = Math.max(...values, 0);
  if (values.length === 0 || max <= 0) return [];
  return values.map((v) => Math.max(0, Math.min(100, (v / max) * 100)));
}

/** Minimal height (%) of a non-zero bar — a quiet day stays visible. */
export const SPARKLINE_MIN_PERCENT = 10;

/**
 * Applies the height floor: any **non-zero** bar (proportion > 0)
 * never goes below `minPercent` (~4px on 40px), so that a quiet day
 * next to a peak stays readable; zero values (proportion 0) stay at
 * 0 (no bar, no floor). The proportionality of strong days is
 * preserved above the floor. Pure and testable.
 */
function applyMinHeight(
  proportions: number[],
  minPercent: number,
): number[] {
  return proportions.map((p) => p > 0 ? Math.max(p, minPercent) : 0);
}

/**
 * Heights of the bars to plot, trend threshold + height floor
 * applied: a trend requires ≥ 2 points. Below (0 or 1 point, e.g.
 * `Today` = a single measure) as for an empty/flat-at-zero series, returns
 * `[]` → the component reserves the slot height without plotting bars (avoids
 * a single full bar that compares to nothing, and a block jump on
 * period change). Above the threshold, the proportions are computed
 * then an `SPARKLINE_MIN_PERCENT` floor is applied to non-zero bars
 * (quiet days visible). Pure and testable; `sparklineHeights` stays the
 * raw proportions, without floor.
 */
export function sparklineBars(values: number[]): number[] {
  if (values.length < 2) return [];
  return applyMinHeight(sparklineHeights(values), SPARKLINE_MIN_PERCENT);
}

/**
 * Segmented sparkline — mini-chart of discreet vertical bars (flex), the
 * height of each bar being proportional to the value. Visual signature
 * of the "future night" theme, 100 % driven by tokens (no literal
 * colour). Pure presentational, reusable everywhere.
 *
 * The `.sparkline` container is ALWAYS rendered (height reserved, even empty):
 * without a plottable trend (< 2 points, e.g. `Today`, or empty/flat-at-zero series)
 * it stays empty without bars — the card keeps its height and the block does not jump
 * on period change.
 */
export default function Sparkline(
  { values, color = "var(--accent)", ariaLabel }: SparklineProps,
) {
  const heights = sparklineBars(values);
  return (
    <span class="sparkline" role="img" aria-label={ariaLabel ?? "Trend"}>
      {heights.map((h, i) => {
        // Current bar = last of the series (period in progress): full
        // opacity + halo of its own colour, via `.spark-bar-current` + the
        // colour exposed as `color` (for `currentColor` in the CSS).
        const isCurrent = i === heights.length - 1;
        return (
          <i
            key={i}
            class={isCurrent ? "spark-bar spark-bar-current" : "spark-bar"}
            style={{
              height: `${h}%`,
              backgroundColor: color,
              color,
            }}
            aria-hidden="true"
          />
        );
      })}
    </span>
  );
}
