/**
 * Relative ages (SPEC-021): the project row carries "2 min ago",
 * "yesterday", "never scanned" (mockup 01); the repositories selector
 * carries the compact form "2h · 3d · 1w · 1mo · 1y" (mockup 05).
 * Pure functions over the passed timestamp — no hidden clock on the
 * module side (the tests inject `now`).
 *
 * SPEC-045: the project row forms become parameterised keys
 * (`{n}`) — one key per grammatical form, no plural
 * engine. The compact selector form stays unit codes
 * (`2h`, `3d`…): format excluded from the catalogue (see the head of
 * `i18n/catalogues/en.ts`.
 */

import { t } from "../i18n";

const MINUTE = 60;
const HOUR = 60 * MINUTE;
const DAY = 24 * HOUR;

/** An age in seconds from `iso` to `now`; `null` if undated. */
function ageSeconds(
  iso: string | null | undefined,
  now: number,
): number | null {
  if (!iso) return null;
  const then = Date.parse(iso);
  if (Number.isNaN(then)) return null;
  return Math.max(0, Math.round((now - then) / 1000));
}

/**
 * Project row: "just now" (< 1 min), "N min ago", "N h ago",
 * "yesterday" (24–48 h), "N days ago", "N months ago", "N years ago".
 * Undated (or unreadable): "never scanned".
 */
export function relativeTime(
  iso: string | null | undefined,
  now: number = Date.now(),
): string {
  const age = ageSeconds(iso, now);
  if (age === null) return t("time.neverScanned");
  if (age < MINUTE) return t("time.justNow");
  if (age < HOUR) return t("time.minAgo", { n: Math.floor(age / MINUTE) });
  if (age < DAY) return t("time.hoursAgo", { n: Math.floor(age / HOUR) });
  const days = Math.floor(age / DAY);
  if (days === 1) return t("time.yesterday");
  if (days < 30) return t("time.daysAgo", { n: days });
  const months = Math.floor(days / 30);
  if (months < 12) {
    return months > 1
      ? t("time.monthsAgo", { n: months })
      : t("time.monthAgo", { n: months });
  }
  const years = Math.floor(days / 365);
  return years > 1
    ? t("time.yearsAgo", { n: years })
    : t("time.yearAgo", { n: years });
}

/**
 * Metadata of a repository in the selector: "now", "2h", "3d", "1w",
 * "1mo", "1y" (mockup 05, `main · 2h`). Undated: "—".
 */
export function compactAge(
  iso: string | null | undefined,
  now: number = Date.now(),
): string {
  const age = ageSeconds(iso, now);
  if (age === null) return "—";
  if (age < HOUR) return "now";
  if (age < DAY) return `${Math.floor(age / HOUR)}h`;
  const days = Math.floor(age / DAY);
  if (days < 7) return `${days}d`;
  if (days < 30) return `${Math.floor(days / 7)}w`;
  if (days < 365) return `${Math.floor(days / 30)}mo`;
  return `${Math.floor(days / 365)}y`;
}
