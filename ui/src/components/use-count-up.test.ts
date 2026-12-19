import { afterEach, expect, test } from "vitest";
import {
  computeFrame,
  easeOutCubic,
  interpolate,
  prefersReducedMotion,
} from "./use-count-up";

// ---------------------------------------------------------------------------
// Pure helpers: easeOutCubic
// ---------------------------------------------------------------------------

test("easeOutCubic — exact bounds 0→0 and 1→1", () => {
  expect(easeOutCubic(0)).toBe(0);
  expect(easeOutCubic(1)).toBe(1);
});

test("easeOutCubic — monotonically increasing over [0,1]", () => {
  let prev = -1;
  for (let i = 0; i <= 100; i++) {
    const t = i / 100;
    const v = easeOutCubic(t);
    // Strict growth (never going back) within [0,1].
    expect(v > prev, `easeOutCubic(${t}) must grow`).toBe(true);
    expect(v >= 0 && v <= 1).toBe(true);
    prev = v;
  }
});

test("easeOutCubic — \"ease-out\": fast progress at the start", () => {
  // At the time midpoint, 50 % of the distance is already covered.
  expect(easeOutCubic(0.5) > 0.5).toBe(true);
});

test("easeOutCubic — clamps t outside the interval (safety)", () => {
  expect(easeOutCubic(-0.5)).toBe(0);
  expect(easeOutCubic(1.5)).toBe(1);
});

// ---------------------------------------------------------------------------
// Pure helpers: interpolate
// ---------------------------------------------------------------------------

test("interpolate — from (t=0) and to (t=1) bounds", () => {
  expect(interpolate(10, 20, 0)).toBe(10);
  expect(interpolate(10, 20, 1)).toBe(20);
});

test("interpolate — median value", () => {
  expect(interpolate(10, 20, 0.5)).toBe(15);
});

test("interpolate — handles any from→to (negatives, reverse order)", () => {
  expect(interpolate(-5, 5, 0.5)).toBe(0);
  expect(interpolate(100, 0, 0.25)).toBe(75);
});

// ---------------------------------------------------------------------------
// Pure helper: computeFrame (frame logic extracted from the hook)
// ---------------------------------------------------------------------------

test("computeFrame — interpolates from `from` to `to` according to t", () => {
  expect(computeFrame({ from: 0, to: 100 }, 0, false)).toBe(0);
  expect(computeFrame({ from: 0, to: 100 }, 1, false)).toBe(100);
  // t=0.5 with easeOutCubic(0.5)≈0.875 → 87.5.
  expect(
    Math.round(computeFrame({ from: 0, to: 100 }, 0.5, false) ?? -1),
  ).toBe(88);
});

test("computeFrame — returns null if the target is unchanged (no flash)", () => {
  expect(computeFrame({ from: 42, to: 42 }, 0, false)).toBeNull();
  expect(computeFrame({ from: 42, to: 42 }, 1, false)).toBeNull();
});

test("computeFrame — returns null in reduced-motion (direct jump)", () => {
  expect(computeFrame({ from: 0, to: 100 }, 0.5, true)).toBeNull();
});

// ---------------------------------------------------------------------------
// prefersReducedMotion — SSR-safe guard (no DOM here: node environment)
// ---------------------------------------------------------------------------

test("prefersReducedMotion — does not throw and returns a boolean", () => {
  expect(typeof prefersReducedMotion()).toBe("boolean");
});

test("prefersReducedMotion — returns false without window", () => {
  // Simulates a server environment: no `window` at all.
  const g = globalThis as { window?: unknown };
  const originalWindow = g.window;
  delete g.window;
  try {
    expect(prefersReducedMotion()).toBe(false);
  } finally {
    if (originalWindow !== undefined) g.window = originalWindow;
  }
});

const g = globalThis as {
  window?: unknown;
  matchMedia?: unknown;
};
const savedWindow = g.window;
const savedMatchMedia = g.matchMedia;

afterEach(() => {
  if (savedWindow !== undefined) g.window = savedWindow;
  else delete g.window;
  if (savedMatchMedia !== undefined) g.matchMedia = savedMatchMedia;
  else delete g.matchMedia;
});

test("prefersReducedMotion — consults matchMedia when window exists", () => {
  // Simulates a browser: `window` defined (pointing to globalThis) and a
  // test `matchMedia`. `prefersReducedMotion` reads the global `matchMedia`.
  g.window = globalThis;
  g.matchMedia = () => ({ matches: true }) as MediaQueryList;
  expect(prefersReducedMotion()).toBe(true);
  g.matchMedia = () => ({ matches: false }) as MediaQueryList;
  expect(prefersReducedMotion()).toBe(false);
  // Guard: a `window` present but without `matchMedia` → false, without throwing.
  delete g.matchMedia;
  expect(prefersReducedMotion()).toBe(false);
});
