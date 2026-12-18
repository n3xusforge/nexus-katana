#!/usr/bin/env node
// SPEC-002 — endpoint capture + normalization.
//
// Normalization applied to BOTH sides (golden and nexus capture) before
// comparison:
//  1. absolute fixture paths → "{{FIXTURES}}/<fixture>"
//  2. project ids → "{{project:<name>}}" (each side resolves through its own
//     name→id mapping, ids are not comparable across apps)
//  3. snapshot dates (today-relative) → integer = days before the
//     capture base (0 = capture day). Commit dates (ISO, pinned
//     in the fixtures) stay literal.

import { daysBetween, daysParam } from "./common.mjs";

export const ENDPOINTS = {
  summary: (base, w) => `${base}/api/summary?days=${daysParam(w)}`,
  activity: (base, w) => `${base}/api/dashboard/activity?days=${daysParam(w)}`,
  globalCommits: (base, w) =>
    `${base}/api/commits?days=${daysParam(w)}&limit=200`,
  // SPEC-046, SPEC-052 format — the activity export accepts NO
  // parameter anymore: ONE endpoint without a query, captured on the NEXUS
  // side only (the legacy does not produce this format; the bytes live in
  // the window-30 golden, the "reference window" convention).
  csvProjects: (base) => `${base}/api/export/csv`,
};

/** The EXACT header of the activity CSV (SPEC-052 contract, 19 columns). */
export const CSV_PROJECTS_HEADER =
  "project,commits_1d,commits_3d,commits_7d,commits_30d,commits_all,plus_1d,plus_3d,plus_7d,plus_30d,plus_all,minus_1d,minus_3d,minus_7d,minus_30d,minus_all,loc,tests,code_share";

export function projectEndpoint(kind, base, projectId, w) {
  return `${base}/api/projects/${projectId}/${kind}?days=${daysParam(w)}&limit=200`;
}

async function getJson(url) {
  const res = await fetch(url);
  const text = await res.text();
  if (res.status !== 200) {
    throw new Error(`GET ${url} → ${res.status} : ${text.slice(0, 200)}`);
  }
  return JSON.parse(text);
}

/** Raw TEXT body of a GET 200 (the CSV export: bytes compared as is). */
export async function getText(url) {
  const res = await fetch(url);
  const text = await res.text();
  if (res.status !== 200) {
    throw new Error(`GET ${url} → ${res.status} : ${text.slice(0, 200)}`);
  }
  return text;
}

/**
 * Captures the endpoints for a given window. The activity CSV
 * (`csvProjects`, SPEC-052) is NOT here: it is captured outside windows,
 * nexus side only (scripts/capture-csv-projects.mjs for the master,
 * replayed by a single call in parity.mjs).
 *
 * @param {string} baseUrl
 * @param {Array<{name:string,id:string}>} projects (in config order)
 * @param {string} window "1"|"7"|"30"|"all"
 * @param {object} ctx { baseDate, fixturesRoot }
 */
export async function captureWindow(baseUrl, projects, window, ctx) {
  const responses = {};
  responses.summary = await getJson(ENDPOINTS.summary(baseUrl, window));
  responses.activity = await getJson(ENDPOINTS.activity(baseUrl, window));
  for (const p of projects) {
    responses[`loc:${p.name}`] = await getJson(
      projectEndpoint("loc", baseUrl, p.id, window),
    );
    responses[`commits:${p.name}`] = await getJson(
      projectEndpoint("commits", baseUrl, p.id, window),
    );
  }
  responses.globalCommits = await getJson(
    ENDPOINTS.globalCommits(baseUrl, window),
  );
  return normalizeAll(responses, projects, ctx);
}

/** Rewrites the absolute fixture paths into a stable token. */
export function normalizePathStrings(value, fixturesRoot) {
  if (typeof value === "string") {
    if (fixturesRoot && value.startsWith(fixturesRoot)) {
      return `{{FIXTURES}}${value.slice(fixturesRoot.length)}`;
    }
    return value;
  }
  if (Array.isArray(value)) {
    return value.map((v) => normalizePathStrings(v, fixturesRoot));
  }
  if (value && typeof value === "object") {
    return Object.fromEntries(
      Object.entries(value).map(([k, v]) => [
        k,
        normalizePathStrings(v, fixturesRoot),
      ]),
    );
  }
  return value;
}

/** Replaces project ids with named tokens (per-side mapping). */
export function replaceProjectIds(value, idToName) {
  if (typeof value === "string") {
    return idToName[value] ?? value;
  }
  if (Array.isArray(value)) {
    return value.map((v) => replaceProjectIds(v, idToName));
  }
  if (value && typeof value === "object") {
    return Object.fromEntries(
      Object.entries(value).map(([k, v]) => [
        k,
        replaceProjectIds(v, idToName),
      ]),
    );
  }
  return value;
}

/** Converts a YYYY-MM-DD snapshot date into "days before the base". */
function toDayOffset(dateStr, baseDate) {
  if (typeof dateStr !== "string" || !/^\d{4}-\d{2}-\d{2}$/.test(dateStr)) {
    return dateStr;
  }
  return daysBetween(baseDate, dateStr); // negative = past
}

/** Applies the date normalization to the known paths of a JSON response. */
function normalizeDates(endpointKey, body, baseDate) {
  const walk = (node, path) => {
    if (Array.isArray(node)) return node.map((n) => walk(n, path));
    if (!node || typeof node !== "object") return node;
    const out = {};
    for (const [k, v] of Object.entries(node)) {
      const p = `${path}.${k}`;
      if (
        (k === "date" || k === "day") &&
        typeof v === "string" &&
        /^\d{4}-\d{2}-\d{2}$/.test(v) &&
        // COMMIT dates are pinned → literal
        !/T\d{2}:\d{2}/.test(v)
      ) {
        out[k] = toDayOffset(v, baseDate);
      } else {
        out[k] = walk(v, p);
      }
    }
    return out;
  };
  return walk(body, endpointKey);
}

/** Full normalization chain over every response of a window. */
export function normalizeAll(responses, projects, ctx) {
  const { baseDate, fixturesRoot } = ctx;
  const idToName = Object.fromEntries(projects.map((p) => [p.id, p.name]));
  const out = {};
  for (const [key, body] of Object.entries(responses)) {
    const endpointKey = key.includes(":") ? key.split(":")[0] : key;
    let normalized =
      typeof body === "string" ? body : structuredClone(body);
    normalized = normalizePathStrings(normalized, fixturesRoot);
    normalized = replaceProjectIds(normalized, idToName);
    normalized = normalizeDates(endpointKey, normalized, baseDate);
    out[key] = normalized;
  }
  return out;
}

/**
 * RFC 4180 parsing of a CSV (the legacy did not quote; the SPEC-046 format
 * quotes names minimally: comma, quote, newline —
 * quotes doubled inside). Returns the lines as arrays of
 * fields; the header line is not handled separately, the final newline
 * produces no empty line.
 */
export function parseCsvRows(csvText) {
  const rows = [];
  let row = [];
  let field = "";
  let inQuotes = false;
  for (let i = 0; i < csvText.length; i++) {
    const c = csvText[i];
    if (inQuotes) {
      if (c === '"') {
        if (csvText[i + 1] === '"') {
          field += '"';
          i++;
        } else {
          inQuotes = false;
        }
      } else {
        field += c;
      }
    } else if (c === '"') {
      inQuotes = true;
    } else if (c === ",") {
      row.push(field);
      field = "";
    } else if (c === "\n" || c === "\r") {
      if (c === "\r" && csvText[i + 1] === "\n") i++;
      row.push(field);
      rows.push(row);
      row = [];
      field = "";
    } else {
      field += c;
    }
  }
  if (field !== "" || row.length > 0) {
    row.push(field);
    rows.push(row);
  }
  return rows;
}
