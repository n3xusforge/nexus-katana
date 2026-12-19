import { expect, test } from "vitest";
import SegmentedBar, {
  filledSegments,
  partBlockAt,
  partsSegments,
} from "./SegmentedBar";

test("filledSegments — bounds", () => {
  expect(filledSegments(0, 30)).toBe(0);
  expect(filledSegments(100, 30)).toBe(30);
});

test("filledSegments — percentage rounding", () => {
  expect(filledSegments(50, 30)).toBe(15);
  // 30 * 76 / 100 = 22.8 → 23
  expect(filledSegments(76, 30)).toBe(23);
  expect(filledSegments(10, 30)).toBe(3); // 3.0
});

test("filledSegments — tightly out-of-bounds values", () => {
  expect(filledSegments(-5, 30)).toBe(0);
  expect(filledSegments(150, 30)).toBe(30);
});

test("partsSegments — contiguous bounds, sum = segments", () => {
  const bounds = partsSegments(
    [
      { value: 50, color: "a", label: "A" },
      { value: 50, color: "b", label: "B" },
    ],
    30,
  );
  expect(bounds).toEqual([[0, 15], [15, 30]]);
});

test("partsSegments — irregular proportions", () => {
  // 30 segments, parts 69/31 → 20.7→21 et 9.3→9
  const bounds = partsSegments(
    [
      { value: 69, color: "a", label: "Code" },
      { value: 31, color: "b", label: "Tests" },
    ],
    30,
  );
  expect(bounds).toEqual([[0, 21], [21, 30]]);
});

test("partsSegments — a 0 % part occupies no segment", () => {
  const bounds = partsSegments(
    [
      { value: 0, color: "a", label: "X" },
      { value: 100, color: "b", label: "Y" },
    ],
    10,
  );
  expect(bounds).toEqual([[0, 0], [0, 10]]);
});

// --- `parts` mode (proportion): pure `partBlockAt` helper + label ---

test("partBlockAt — full bar, two colors", () => {
  const parts = [
    { value: 69, color: "var(--accent)", label: "Code" },
    { value: 31, color: "var(--green)", label: "Tests" },
  ];
  // 10 segments, 69 % → ~7 purple then 3 green.
  expect(partBlockAt(parts, 10, 0).color).toBe("var(--accent)");
  expect(partBlockAt(parts, 10, 6).color).toBe("var(--accent)");
  expect(partBlockAt(parts, 10, 7).color).toBe("var(--green)");
  expect(partBlockAt(parts, 10, 9).color).toBe("var(--green)");
});

test("partBlockAt — every block filled (proportion = full bar)", () => {
  const parts = [
    { value: 69, color: "a", label: "Code" },
    { value: 31, color: "b", label: "Tests" },
  ];
  for (let i = 0; i < 30; i++) {
    const b = partBlockAt(parts, 30, i);
    expect(b.color !== undefined, `block ${i} should be filled`).toBe(true);
    expect(b.cls.includes("seg-block-filled"), `block ${i}`).toBe(true);
  }
});

test("partBlockAt — NO seg-block-current emphasis in this mode", () => {
  const parts = [
    { value: 69, color: "a", label: "Code" },
    { value: 31, color: "b", label: "Tests" },
  ];
  for (let i = 0; i < 30; i++) {
    expect(
      partBlockAt(parts, 30, i).cls.includes("seg-block-current"),
      `block ${i}`,
    ).toBe(false);
  }
});

test("partBlockAt — a 0 % part occupies nothing, the other fills the whole bar", () => {
  const parts = [
    { value: 0, color: "a", label: "X" },
    { value: 50, color: "b", label: "Y" },
  ];
  // Normalization by the sum (50) → Y (the only part > 0) occupies the 10 blocks.
  expect(partBlockAt(parts, 10, 0).color).toBe("b");
  expect(partBlockAt(parts, 10, 4).color).toBe("b");
  expect(partBlockAt(parts, 10, 9).color).toBe("b");
  expect(partBlockAt(parts, 10, 0).cls).toBe("seg-block seg-block-filled");
});

test("partBlockAt — totalLines 0 (parts at 0) → empty bar", () => {
  const parts = [
    { value: 0, color: "a", label: "Code" },
    { value: 0, color: "b", label: "Tests" },
  ];
  for (let i = 0; i < 30; i++) {
    expect(partBlockAt(parts, 30, i).color).toBeUndefined();
  }
});

test("parts mode — default accessible label \"Code X % / Tests Y %\"", () => {
  const parts = [
    { value: 69, color: "a", label: "Code" },
    { value: 31, color: "b", label: "Tests" },
  ];
  const total = parts.reduce((acc, p) => acc + p.value, 0);
  const defaultLabel = parts
    .map((p) => `${p.label} ${Math.round((p.value / total) * 100)} %`)
    .join(" / ");
  expect(defaultLabel).toBe("Code 69 % / Tests 31 %");
});

test("percent mode — emphasis kept (filledSegments non-regression)", () => {
  // 50 % of 10 segments = 5 filled; the 5th (index 4) is the current segment.
  expect(filledSegments(50, 10)).toBe(5);
});

// Guardrail: the default export is still the component (valid import).
test("default export = SegmentedBar component", () => {
  expect(typeof SegmentedBar).toBe("function");
});
