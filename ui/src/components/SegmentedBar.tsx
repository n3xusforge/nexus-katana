interface SegmentedBarProps {
  /** `percent` MODE — percentage (0–100) of coloured segments. Tight bounds enforced. */
  percent?: number;
  /** `percent` MODE — colour (CSS token) of the filled segments. Default: var(--accent). */
  color?: string;
  /** Total number of discrete blocks. Default: 30. */
  segments?: number;
  /** `parts` MODE — multi-colour proportion (100 % full bar). E.g. code + tests. */
  parts?: BarPart[];
  /** Accessible label; default depends on the mode. */
  ariaLabel?: string;
}

/** A part of a proportion-mode bar (`parts`). `value` is the share in % */
export interface BarPart {
  value: number;
  color: string;
  label: string;
}

/**
 * Number of filled segments for a given percentage. Pure and testable:
 * `round(segments * percent / 100)`, percent being bounded to [0, 100].
 */
export function filledSegments(percent: number, segments: number): number {
  const clamped = Math.max(0, Math.min(100, percent));
  return Math.round((segments * clamped) / 100);
}

/**
 * Distribution of the segments across the parts of a proportion-mode bar.
 * Returns the bounds (start index included, end excluded) of each part, from
 * index 0: part `i` occupies `[bounds[i], bounds[i+1])`. The
 * normalisation relies on the sum of the `value`s (a 0 % part occupies no
 * segment). Pure and testable.
 */
export function partsSegments(
  parts: BarPart[],
  segments: number,
): Array<[number, number]> {
  const sum = parts.reduce((acc, p) => acc + p.value, 0);
  const bounds: Array<[number, number]> = [];
  let start = 0;
  for (const p of parts) {
    const filled = sum > 0 ? Math.round((segments * p.value) / sum) : 0;
    bounds.push([start, start + filled]);
    start += filled;
  }
  return bounds;
}

/**
 * Descriptor of a block in proportion mode: class and (token) colour inline.
 * `cls` NEVER contains `seg-block-current` — a proportion is a full
 * bar, without "current segment" emphasis (REDESIGN-1d stays limited to
 * `percent` mode). Pure and testable.
 */
export interface PartBlock {
  cls: string;
  color?: string;
}

/**
 * Colour/class of the block of index `i` for a proportion-mode bar. The
 * parts are normalised by their sum: the bar fills to 100 % (a
 * 0 % part occupies nothing, the others share the whole width). Only
 * a null sum (all parts at 0, e.g. totalLines 0) leaves the bar
 * empty (`color === undefined`). Pure and testable.
 */
export function partBlockAt(
  parts: BarPart[],
  segments: number,
  i: number,
): PartBlock {
  const bounds = partsSegments(parts, segments);
  for (let p = 0; p < bounds.length; p++) {
    const [start, end] = bounds[p];
    if (i >= start && i < end) {
      return { cls: "seg-block seg-block-filled", color: parts[p].color };
    }
  }
  return { cls: "seg-block", color: undefined };
}

/**
 * Segmented bar — visual signature of the "future night" theme. Discrete
 * blocks instead of a smooth bar. Pure presentational, no business
 * logic: reusable everywhere (code·tests, roadmap, proportion…).
 *
 * Two modes:
 * - `percent` (+ `color`): mono-colour progress gauge. The last
 *   filled segment is highlighted (`.seg-block-current`, REDESIGN-1d).
 * - `parts`: multi-colour proportion, 100 % full bar (it is a
 *   distribution, not a progression) → NO current segment emphasis.
 */
export default function SegmentedBar(
  { percent, color = "var(--accent)", segments = 30, parts, ariaLabel }:
    SegmentedBarProps,
) {
  // Proportion mode (parts) — full bar, each block takes the colour of its
  // part, never a current segment.
  if (parts && parts.length > 0) {
    const total = parts.reduce((acc, p) => acc + p.value, 0);
    const defaultLabel = parts
      .map((p) => {
        const pct = total > 0 ? (p.value / total) * 100 : 0;
        return `${p.label} ${Math.round(pct)} %`;
      })
      .join(" / ");
    const blocks = Array.from({ length: segments }, (_, i) => {
      const { cls, color } = partBlockAt(parts, segments, i);
      return (
        <i
          key={i}
          class={cls}
          style={color ? { backgroundColor: color, color } : undefined}
          aria-hidden="true"
        />
      );
    });
    return (
      <span class="seg-bar" role="img" aria-label={ariaLabel ?? defaultLabel}>
        {blocks}
      </span>
    );
  }

  // Progression mode (percent) — historic behaviour, with emphasis of the
  // last filled segment.
  const filled = filledSegments(percent ?? 0, segments);
  return (
    <span
      class="seg-bar"
      role="img"
      aria-label={ariaLabel ?? `${Math.round(percent ?? 0)} %`}
    >
      {Array.from({ length: segments }, (_, i) => {
        const isFilled = i < filled;
        // Current segment = last *filled* segment (index filled - 1), not the
        // very last block (which can be empty). No segment highlighted if
        // filled === 0. Full opacity + halo via `.seg-block-current` + the
        // colour exposed as `color` (for `currentColor` in the CSS).
        const isCurrent = isFilled && i === filled - 1;
        const cls = isCurrent
          ? "seg-block seg-block-filled seg-block-current"
          : isFilled
          ? "seg-block seg-block-filled"
          : "seg-block";
        // Colour applied only to filled blocks, via a CSS token
        // (default var(--accent)) — never a literal hex in the component.
        return (
          <i
            key={i}
            class={cls}
            style={isFilled ? { backgroundColor: color, color } : undefined}
            aria-hidden="true"
          />
        );
      })}
    </span>
  );
}
