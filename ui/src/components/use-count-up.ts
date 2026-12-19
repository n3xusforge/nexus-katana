import { useEffect, useState } from "preact/hooks";

/**
 * Animated counter (specs/REDESIGN-2j): animates a numeric value when it
 * changes, to make a refresh (auto or manual) perceptible rather than a
 * number that jumps at once.
 *
 * - On mount: displays `target` directly (no counting from 0).
 * - When `target` changes: animates from the current displayed value → `target`
 *   over ~600 ms with an ease-out-cubic easing.
 * - Does nothing if `target` equals the current value (no flash).
 * - Honours `prefers-reduced-motion`: skips the animation (displays `target`
 *   directly), SSR-safe guard.
 */

/** Duration of the animation in ms. */
const DURATION_MS = 600;

/**
 * Ease-out-cubic easing: starts fast, slows down at the end. `t` is
 * normalised [0,1]; the bounds are exact (0→0, 1→1) and the curve monotone.
 */
export function easeOutCubic(t: number): number {
  const clamped = Math.min(1, Math.max(0, t));
  return 1 - Math.pow(1 - clamped, 3);
}

/** Linear interpolation from `from` to `to` at point `t` ([0,1]). */
export function interpolate(from: number, to: number, t: number): number {
  return from + (to - from) * t;
}

/**
 * `prefers-reduced-motion` active? SSR-safe guard: neither `matchMedia` nor
 * `window` exists on the server side. Returns `false` when the preference is
 * not readable (SSR / old browsers) — we then animate normally.
 */
export function prefersReducedMotion(): boolean {
  if (typeof window === "undefined") return false;
  if (typeof matchMedia !== "function") return false;
  return matchMedia("(prefers-reduced-motion: reduce)").matches;
}

export interface CountUpFrame {
  /** Value displayed at the start of the animation. */
  from: number;
  /** Target value (end). */
  to: number;
}

/**
 * Value to display for a counter frame, extracted from the hook to stay
 * pure and testable. Returns `null` when there is **nothing to animate**:
 * - `reducedMotion` active → jump straight to the target (handled by the caller,
 *   which will display `to` without an rAF loop);
 * - `from` identical to `to` → no flash.
 * Otherwise, returns the interpolated value at progress `t` ([0,1]).
 */
export function computeFrame(
  frame: CountUpFrame,
  t: number,
  reducedMotion: boolean,
): number | null {
  if (reducedMotion) return null;
  if (frame.from === frame.to) return null;
  return interpolate(frame.from, frame.to, easeOutCubic(t));
}

/**
 * Hook: returns the current (animated) value to display for a numeric
 * target. See the module header for the detailed behaviour.
 */
export function useCountUp(target: number): number {
  const [displayed, setDisplayed] = useState(target);

  useEffect(() => {
    // No change → no animation (no flash at every tick).
    if (target === displayed) return;

    // Accessibility: skip the animation and display the target directly.
    if (prefersReducedMotion()) {
      setDisplayed(target);
      return;
    }

    const from = displayed;
    let start: number | null = null;
    let raf = 0;

    const step = (now: number) => {
      if (start === null) start = now;
      const t = Math.min(1, (now - start) / DURATION_MS);
      setDisplayed(interpolate(from, target, easeOutCubic(t)));
      if (t < 1) raf = requestAnimationFrame(step);
    };

    raf = requestAnimationFrame(step);
    // Cleanup: cancels the frame in flight on unmount or on every new
    // target (no orphan frame, no leak).
    return () => cancelAnimationFrame(raf);
  }, [target]);

  return displayed;
}
