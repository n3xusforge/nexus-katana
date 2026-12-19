#!/usr/bin/env node
/**
 * SPEC-045 — i18n inventory generator: reads `src/i18n/catalogues/en.ts`
 * and updates the key → EN text → domain table between the
 * INVENTORY:BEGIN / INVENTORY:END markers at the top of the file. THIS
 * table is the review's reference (real magnitude).
 *
 * Usage: `node scripts/i18n-inventory.mjs` (from `ui/`). Zero dependencies.
 */

import { readFileSync, writeFileSync } from "node:fs";
import { resolve } from "node:path";

const file = resolve(process.cwd(), "src/i18n/catalogues/en.ts");
const source = readFileSync(file, "utf8");

const BEGIN = "<!-- INVENTORY:BEGIN -->";
const END = "<!-- INVENTORY:END -->";
const beginAt = source.indexOf(BEGIN);
const endAt = source.indexOf(END);
if (beginAt === -1 || endAt === -1 || endAt < beginAt) {
  throw new Error(
    `[i18n-inventory] markers ${BEGIN} / ${END} not found at the top of ${file}`,
  );
}

// A catalogue entry: `"dotted.key": "text",` (one line; multi-line
// texts are forbidden — the template stays on one line).
const entryRe = /^  "([\w.]+)": ("(?:[^"\\]|\\.)*"),$/;

const domainLabels = {
  common: "common (transverse)",
  titles: "titles (document.title)",
  shell: "shell (rail, topbar, window, 404, period, refresh/auto, export, update)",
  scan: "scan (aggregate strip, steps, progress labels)",
  gs: "gs (global search — shell domain)",
  dash: "dashboard (cards, projects table, code/tests split)",
  time: "time (periods, relative ages)",
  proj: "project (detail page)",
  cf: "cf (commit filters — project domain)",
  err: "errors (banners, refresh/export/scan statuses)",
  chart: "chart (charts — project domain)",
  set: "settings (nav + panes)",
  gh: "gh (shared GitHub card — settings domain)",
  modal: "modals (project modals, explorer)",
  form: "form (form fields and errors — modals domain)",
  readme: "readme (README viewer — modals domain)",
};

const entries = [];
for (const [index, line] of source.split("\n").entries()) {
  const match = entryRe.exec(line);
  if (!match) continue;
  const [, key, rawValue] = match;
  const text = JSON.parse(rawValue);
  entries.push({ key, text, line: index + 1 });
}
if (entries.length === 0) {
  throw new Error(`[i18n-inventory] no entry found in ${file}`);
}

const byDomain = new Map();
for (const entry of entries) {
  const domain = entry.key.split(".")[0];
  if (!byDomain.has(domain)) byDomain.set(domain, []);
  byDomain.get(domain).push(entry);
}

const unescape = (text) =>
  text.replace(/</g, "&lt;").replace(/\|/g, "\\|").replace(/\n/g, " ");

const rows = [];
const summary = [];
for (const [domain, list] of byDomain) {
  const label = domainLabels[domain] ?? domain;
  summary.push(`| ${label} | ${list.length} |`);
  for (const entry of list) {
    rows.push(`| \`${entry.key}\` | ${unescape(entry.text)} | ${label} |`);
  }
}

const table = [
  "",
  `Total strings: **${entries.length}** — breakdown by domain:`,
  "",
  "| Domain | Keys |",
  "|---|---|",
  ...summary,
  "",
  "Exact inventory key → EN text → domain:",
  "",
  "| Key | EN text | Domain |",
  "|---|---|---|",
  ...rows,
  "",
].join("\n");

const next =
  source.slice(0, beginAt + BEGIN.length) + "\n" + table + source.slice(endAt);
writeFileSync(file, next, "utf8");
console.log(
  `[i18n-inventory] ${entries.length} keys, ${byDomain.size} domains — table regenerated in ${file}`,
);
