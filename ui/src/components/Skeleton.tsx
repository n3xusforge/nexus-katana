/**
 * Loading skeleton (mandated states SPEC-006): shimmer block at the
 * dimensions of the real content — never a full-screen spinner. The
 * `.sk*` classes live in `styles/skeleton.css` (the only addition to the verbatim legacy CSS).
 */
export function Sk(
  { h, w, class: extra = "" }: { h?: string; w?: string; class?: string },
) {
  return (
    <span
      class={`sk${extra ? ` ${extra}` : ""}`}
      style={{ height: h, width: w }}
      aria-hidden="true"
    />
  );
}

/** Skeletal text line (table cell, card footer). */
export function SkLine({ w }: { w?: string }) {
  return <Sk class="sk-line" w={w} />;
}

/** Big number of an "overview" card (actual height 2.25rem). */
export function SkValue() {
  return <Sk class="sk-value" />;
}

/** Card visual: sparkline (2.5rem) or segmented gauge (0.6rem). */
export function SkViz({ thin = false }: { thin?: boolean }) {
  return <Sk class={thin ? "sk-viz-thin" : "sk-viz"} />;
}

/** Fills a `.chart-container` / `.dashboard-chart-container`. */
export function SkChart() {
  return <Sk class="sk-chart" />;
}
