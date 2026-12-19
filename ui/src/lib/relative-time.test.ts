import { describe, expect, it } from "vitest";
import { compactAge, relativeTime } from "./relative-time";

/**
 * Relative ages of the Settings page (SPEC-021): the labels of mockups
 * 01 ("2 min ago", "yesterday", "never scanned") and 05 ("2h", "3d",
 * "1w", "1mo", "1y") are locked.
 */

const NOW = Date.parse("2026-12-07T12:00:00Z");
const ago = (seconds: number): string =>
  new Date(NOW - seconds * 1000).toISOString();

describe("relativeTime (project line)", () => {
  it("says \"never scanned\" with no date or an unreadable date", () => {
    expect(relativeTime(null, NOW)).toBe("never scanned");
    expect(relativeTime(undefined, NOW)).toBe("never scanned");
    expect(relativeTime("pas une date", NOW)).toBe("never scanned");
  });

  it("follows the mockup labels: minutes, yesterday, days", () => {
    expect(relativeTime(ago(20), NOW)).toBe("just now");
    expect(relativeTime(ago(2 * 60), NOW)).toBe("2 min ago");
    expect(relativeTime(ago(3 * 3600), NOW)).toBe("3 h ago");
    expect(relativeTime(ago(24 * 3600), NOW)).toBe("yesterday");
    expect(relativeTime(ago(3 * 24 * 3600), NOW)).toBe("3 days ago");
  });

  it("switches to months and years beyond 30 days", () => {
    expect(relativeTime(ago(45 * 24 * 3600), NOW)).toBe("1 month ago");
    expect(relativeTime(ago(2 * 30 * 24 * 3600), NOW)).toBe("2 months ago");
    expect(relativeTime(ago(400 * 24 * 3600), NOW)).toBe("1 year ago");
  });
});

describe("compactAge (repository selector)", () => {
  it("follows mockup 05 metadata: 2h · 3d · 1w · 1mo · 1y", () => {
    expect(compactAge(ago(30 * 60), NOW)).toBe("now");
    expect(compactAge(ago(2 * 3600), NOW)).toBe("2h");
    expect(compactAge(ago(3 * 24 * 3600), NOW)).toBe("3d");
    expect(compactAge(ago(8 * 24 * 3600), NOW)).toBe("1w");
    expect(compactAge(ago(5 * 30 * 24 * 3600), NOW)).toBe("5mo");
    expect(compactAge(ago(400 * 24 * 3600), NOW)).toBe("1y");
  });

  it("renders \"—\" with no date", () => {
    expect(compactAge(null, NOW)).toBe("—");
  });
});
