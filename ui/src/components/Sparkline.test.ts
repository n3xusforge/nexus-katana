import { expect, test } from "vitest";
import {
  SPARKLINE_MIN_PERCENT,
  sparklineBars,
  sparklineHeights,
} from "./Sparkline";

test("sparklineHeights — height proportional to the max", () => {
  expect(sparklineHeights([0, 50, 100])).toEqual([0, 50, 100]);
  expect(sparklineHeights([10, 20, 30, 40])).toEqual([25, 50, 75, 100]);
});

test("sparklineHeights — empty or flat-at-0 series → nothing to draw", () => {
  expect(sparklineHeights([])).toEqual([]);
  expect(sparklineHeights([0, 0, 0])).toEqual([]);
});

test("sparklineHeights — negative values clamped to 0", () => {
  expect(sparklineHeights([-5, 10])).toEqual([0, 100]);
});

test("sparklineBars — threshold ≥ 2 points (a trend needs 2 points)", () => {
  // 0 and 1 point → no drawable trend (e.g. `Today` = a single measure).
  expect(sparklineBars([])).toEqual([]);
  expect(sparklineBars([5])).toEqual([]);
  // ≥ 2 points → drawn normally (delegated to sparklineHeights).
  expect(sparklineBars([10, 20])).toEqual([50, 100]);
  expect(sparklineBars([0, 50, 100])).toEqual([0, 50, 100]);
});

test("sparklineBars — flat-at-0 series → nothing to draw even with ≥ 2 points", () => {
  expect(sparklineBars([0, 0])).toEqual([]);
});

test("sparklineHeights — keeps the raw proportions, no floor", () => {
  // The floor only applies to the drawing (sparklineBars), not the proportions.
  expect(
    sparklineHeights([90624, 72128, 1729])[2] < SPARKLINE_MIN_PERCENT,
    "raw proportion below the floor",
  ).toBe(true);
});

test("sparklineBars — tiny non-zero quiet day → height ≥ MIN_PERCENT", () => {
  // Real case: a peak dominates, the quiet day (today) stays visible.
  const bars = sparklineBars([90624, 72128, 1729]);
  expect(Math.min(...bars) >= SPARKLINE_MIN_PERCENT).toBe(true);
  expect(bars[2] >= SPARKLINE_MIN_PERCENT).toBe(true);
  // The strong days stay proportional (above the floor).
  expect(bars[0]).toBe(100);
});

test("sparklineBars — value 0 → height 0 (no floor)", () => {
  const bars = sparklineBars([0, 100, 0, 50]);
  expect(bars[0]).toBe(0);
  expect(bars[2]).toBe(0);
  // The non-zero ones take the floor at minimum.
  expect(bars[1]).toBe(100);
  expect(bars[3]).toBe(Math.max(50, SPARKLINE_MIN_PERCENT));
});
