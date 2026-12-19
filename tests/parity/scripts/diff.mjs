#!/usr/bin/env node
// SPEC-002 — golden ↔ capture diff engine, field by field.
//
// Contract (spec): every numeric field of the API responses EQUALS the
// golden, EXCEPT inside the `expected_diff` zones (3 documented accepted gaps
// in expected-diff.json + the legacy insertion order, the orderOnly zone).
// Elsewhere: diff = 0, no tolerance.
//
// Comparison over NORMALIZED responses (see capture.mjs):
//  - fixture paths → {{FIXTURES}}/...
//  - project ids → named tokens (each side resolves through its mapping)
//  - snapshot dates → integers "days before the capture base"

import fs from "node:fs";
import { EXPECTED_DIFF_PATH, stableStringify } from "./common.mjs";
import { normalizeAll } from "./capture.mjs";

export function loadZones(path = EXPECTED_DIFF_PATH) {
  return JSON.parse(fs.readFileSync(path, "utf8")).zones;
}

/** Does a zone selector match a violation path? */
function segmentMatches(patternSeg, pathSeg) {
  if (patternSeg === pathSeg) return true;
  if (patternSeg === "*") return true;
  // jokers internes : "loc:*" matche "loc:basic"
  if (patternSeg.includes("*")) {
    const re = new RegExp(
      `^${patternSeg.split("*").map((s) => s.replace(/[.+^${}()|[\]\\]/g, "\\$&")).join(".*")}$`,
    );
    return re.test(pathSeg);
  }
  return false;
}

export function zoneMatches(zone, violation) {
  const { fixture, window, endpoint, path } = violation;
  // the `orderOnly` zone: absorbs ONLY the synthetic order violations
  // (same set of lines, different sequence) — never a content gap.
  if (zone.orderOnly && !violation.orderOnly) return false;
  if (zone.fixtures && !zone.fixtures.includes("*") && !zone.fixtures.includes(fixture)) {
    return false;
  }
  if (zone.windows && !zone.windows.includes(window)) return false;
  if (zone.endpoints && !zone.endpoints.some((e) => segmentMatches(e, endpoint))) {
    return false;
  }
  const normPath = path.startsWith("$.") ? path : `$.${path}`;
  const segs = normPath.slice(2).split(".");
  const patterns = (zone.paths ?? []).map((p) =>
    (p.startsWith("$.") ? p : `$.${p}`).slice(2).split("."),
  );
  // PREFIX matching: a "$.data.history" zone covers everything
  // under history; a precise leaf zone only matches its own subtree.
  return patterns.some((pattern) => {
    if (pattern.length > segs.length) return false;
    return pattern.every((s, i) => segmentMatches(s, segs[i]));
  });
}

/** Gap covered by an accepted zone? Returns the zone or null. */
export function classify(violation, zones) {
  for (const zone of zones) {
    if (zoneMatches(zone, violation)) return zone;
  }
  return null;
}

/**
 * Deep golden ↔ actual diff over normalized responses.
 * @returns {Array<{endpoint:string, path:string, golden:*, actual:*}>}
 */
export function diffResponses(endpoint, golden, actual, maxDepth = 64) {
  const violations = [];
  const walk = (a, b, path, depth) => {
    if (depth > maxDepth) {
      violations.push({ endpoint, path: `${path}…`, golden: "…", actual: "…" });
      return;
    }
    const bothNull = a === null || b === null;
    if (bothNull || typeof a !== "object" || typeof b !== "object") {
      if (a !== b) violations.push({ endpoint, path, golden: a, actual: b });
      return;
    }
    if (Array.isArray(a) !== Array.isArray(b)) {
      violations.push({ endpoint, path, golden: Array.isArray(a) ? "[…]" : "{…}", actual: Array.isArray(b) ? "[…]" : "{…}" });
      return;
    }
    if (Array.isArray(a)) {
      if (a.length !== b.length) {
        violations.push({
          endpoint,
          path: `${path}.length`,
          golden: a.length,
          actual: b.length,
        });
      }
      for (let i = 0; i < Math.min(a.length, b.length); i++) {
        walk(a[i], b[i], `${path}[${i}]`, depth + 1);
      }
      return;
    }
    const keys = new Set([...Object.keys(a), ...Object.keys(b)]);
    for (const k of keys) {
      if (!(k in a) || !(k in b)) {
        violations.push({
          endpoint,
          path: `${path}.${k}`,
          golden: k in a ? a[k] : "<absent>",
          actual: k in b ? b[k] : "<absent>",
        });
        continue;
      }
      walk(a[k], b[k], `${path}.${k}`, depth + 1);
    }
  };
  walk(golden, actual, "$", 0);
  return violations;
}

/** Same multiset of lines (order does not matter)? */
function multisetEqual(a, b) {
  if (a.length !== b.length) return false;
  const count = new Map();
  for (const item of a) {
    const k = stableStringify(item);
    count.set(k, (count.get(k) ?? 0) + 1);
  }
  for (const item of b) {
    const k = stableStringify(item);
    const n = count.get(k);
    if (!n) return false;
    count.set(k, n - 1);
  }
  return true;
}

function arrayJsonEqual(a, b) {
  return stableStringify(a) === stableStringify(b);
}

/**
 * Activity CSV (SPEC-052): compared BYTE FOR BYTE. The `csvProjects`
 * golden is a master captured on the NEXUS side (the legacy does not produce
 * this format — it diverges BY CONTRACT, the CSV's -vs-legacy comparison
 * is gone); any future byte divergence is ONE out-of-zone
 * violation (no accepted-gap zone covers this field). The violation
 * names the first divergent byte to guide the diagnosis.
 */
export function diffCsvProjects(fixture, window, golden, actual) {
  if (golden === actual) return [];
  const g = String(golden);
  const a = String(actual);
  let i = 0;
  while (i < Math.min(g.length, a.length) && g[i] === a[i]) i++;
  const context = (text) =>
    JSON.stringify(text.slice(Math.max(0, i - 20), i + 20));
  return [
    {
      fixture,
      window,
      endpoint: "csvProjects",
      path: `$.bytes[${i}]`,
      golden: `${g.length} bytes, around the first gap: ${context(g)}`,
      actual: `${a.length} bytes, around the first gap: ${context(a)}`,
    },
  ];
}

/**
 * globalCommits — commit line order: at equal timestamp, the legacy
 * returns its insertion order (internal sync race, not derivable from the
 * goldens) while the new app sorts by ascending id. If the SET of
 * lines is strictly identical and only the sequence differs, we
 * emit ONE synthetic `orderOnly` violation (path `$.data.commits`),
 * absorbable only by the dedicated zone (orderOnly: true). Any content
 * gap (field, missing/extra commit) stays a real per-field gap,
 * one the zone cannot absorb.
 */
export function diffGlobalCommits(fixture, window, golden, actual) {
  const violations = diffResponses("globalCommits", golden, actual).map(
    (v) => ({ ...v, fixture, window }),
  );
  const gc = golden?.data?.commits;
  const ac = actual?.data?.commits;
  if (
    Array.isArray(gc) &&
    Array.isArray(ac) &&
    // sequence equality INSENSITIVE to object key order (the legacy
    // and nexus DTOs do not rank the same fields in the same order)
    stableStringify(gc) !== stableStringify(ac) &&
    multisetEqual(gc, ac)
  ) {
    const rest = violations.filter(
      (v) => !v.path.startsWith("$.data.commits"),
    );
    rest.push({
      fixture,
      window,
      endpoint: "globalCommits",
      path: "$.data.commits",
      golden: `${gc.length} commit(s), legacy insertion order`,
      actual: `${ac.length} commit(s), same set, nexus ascending id order`,
      orderOnly: true,
    });
    return rest;
  }
  return violations;
}

/**
 * Full diff of one window: returns { violations, assumed, unexplained }.
 */
export function diffWindow(fixture, window, goldenResponses, actualResponses, zones) {
  const violations = [];
  const keys = new Set([
    ...Object.keys(goldenResponses),
    ...Object.keys(actualResponses),
  ]);
  for (const key of keys) {
    // endpoint = FULL key ("loc:<project>", "commits:<project>"):
    // the zones target loc:*/commits:* and the report names the project involved.
    const endpoint = key;
    const g = goldenResponses[key];
    const a = actualResponses[key];
    if (g === undefined || a === undefined) {
      violations.push({
        fixture,
        window,
        endpoint,
        path: "$",
        golden:
          g === undefined
            ? `<absent> — endpoint missing from the capture (${key === "csvProjects" ? "csvProjects master: rerun \`npm run csv-projects\`, SPEC-046" : "response missing from the golden"})`
            : "<absent>",
        actual: a === undefined ? "<absent>" : "<present>",
      });
      continue;
    }
    if (key === "csvProjects") {
      violations.push(...diffCsvProjects(fixture, window, g, a));
      continue;
    }
    if (key === "globalCommits") {
      violations.push(...diffGlobalCommits(fixture, window, g, a));
      continue;
    }
    violations.push(...diffResponses(endpoint, g, a).map((v) => ({ ...v, fixture, window })));
  }

  const assumed = [];
  const unexplained = [];
  for (const v of violations) {
    const zone = classify(v, zones);
    if (zone) {
      assumed.push({ ...v, zone: zone.id, reason: zone.reason });
    } else {
      unexplained.push(v);
    }
  }
  return { violations, assumed, unexplained };
}

/** Engine self-test (real gap detection, spec: "vigilance test"). */
export function selfTest() {
  const zones = loadZones();
  const results = [];
  const check = (name, cond) => {
    results.push({ name, ok: Boolean(cond) });
  };

  const base = {
    summary: {
      data: { totals: { totalLines: 7, added: 8 }, projects: [{ name: "x", totalLines: 7 }], days: 30 },
    },
    "loc:basic": { data: { history: [{ date: -3, total_lines: 0 }, { date: 0, total_lines: 7 }] } },
    csvProjects: "project,col_1d,col_3d\nx,7,7\n",
  };

  // 1. identique → 0 violation
  const v1 = diffWindow("basic", "30", base, structuredClone(base), zones);
  check("identique → 0 violation", v1.violations.length === 0);

  // 2. a removed field → detected and NOT explained (out of zone)
  const tampered = structuredClone(base);
  delete tampered.summary.data.totals.totalLines;
  const v2 = diffWindow("basic", "30", base, tampered, zones);
  check(
    "removed field → violation detected",
    v2.violations.some((v) => v.path === "$.data.totals.totalLines"),
  );
  check(
    "removed field (out-of-zone fixture) → unexplained",
    v2.unexplained.length === 1,
  );

  // 3. same state, different ids/paths → identical once normalized;
  //    pinned dates give the same offset on both sides (shared baseDate)
  const captureWithIds = (id) =>
    normalizeAll(
      {
        summary: {
          ok: true,
          data: { days: 7, projects: [{ id, name: "basic", path: "/fixtures/root/basic", totalLines: 7 }] },
        },
        activity: {
          ok: true,
          data: { days: 7, daily: [{ date: "2026-01-12", added: 1, deleted: 0 }] },
        },
      },
      [{ name: "basic", id }],
      { baseDate: "2026-12-05", fixturesRoot: "/fixtures/root" },
    );
  const nexusA = captureWithIds("project_1");
  const nexusB = captureWithIds("uuid-42");
  const v3 = diffWindow("basic", "7", nexusA, nexusB, zones);
  check("ids/paths/pinned dates normalized → 0 violations", v3.violations.length === 0);
  check(
    "pinned date → stable offset from the shared base (-327)",
    nexusA.activity.data.daily[0].date === -327,
  );

  // 4. gap inside an accepted zone → explained by the right zone
  const zoneFixture = { fixture: "rebased", window: "all" };
  const vg = diffResponses("loc:rebased", { data: { history: [1, 2] } }, { data: { history: [1] } });
  const classified = classify({ ...vg[0], ...zoneFixture }, zones);
  check(
    "loc/all gap on rebased → zone ecart-2",
    classified?.id === "ecart-2-window-all-fallback",
  );

  // 5. modified number on the basic fixture → unexplained
  const wrong = structuredClone(base);
  wrong.summary.data.totals.added = 9;
  const v5 = diffWindow("basic", "30", base, wrong, zones);
  check(
    "modified figure → detected and unexplained",
    v5.unexplained.some((v) => v.path === "$.data.totals.added"),
  );

  // 6. matcher (a): the endpoints produced by diffWindow keep their full
  //    key — loc:* / commits:* must match "loc:<project>"
  const locGolden = {
    "loc:projet-x": {
      data: { history: [{ date: -2, total_lines: 3 }, { date: 0, total_lines: 7 }] },
    },
  };
  const locActual = structuredClone(locGolden);
  locActual["loc:projet-x"].data.history[0].total_lines = 4;
  const v6 = diffWindow("blacklist-patterns", "1", locGolden, locActual, zones);
  check(
    "loc:* matches the full loc:<project> endpoint → zone ecart-1",
    v6.unexplained.length === 0 &&
      v6.assumed.some(
        (a) =>
          a.zone === "ecart-1-blacklist-end-anchoring" &&
          a.endpoint === "loc:projet-x" &&
          a.path === "$.data.history[0].total_lines",
      ),
  );
  const v6b = diffWindow(
    "basic",
    "1",
    locGolden,
    structuredClone(locActual),
    zones,
  );
  check(
    "same loc:<project> gap on an out-of-zone fixture → unexplained",
    v6b.unexplained.length === 1 && v6b.assumed.length === 0,
  );

  const commitsGolden = {
    "commits:rebased": {
      data: { commits: [{ hash: "a", insertions: 5 }], pagination: { total: 1 } },
    },
  };
  const commitsActual = structuredClone(commitsGolden);
  commitsActual["commits:rebased"].data.commits[0].insertions = 6;
  const v7 = diffWindow("rebased", "7", commitsGolden, commitsActual, zones);
  check(
    "commits:* matches the full commits:<project> endpoint → zone ecart-2b",
    v7.unexplained.length === 0 &&
      v7.assumed.some((a) => a.zone === "ecart-2b-window-all-fallback-aggregates"),
  );

  // 7. matcher (b): activity paths are $.data.daily[*] (not $.daily[*])
  const actGolden = {
    activity: {
      ok: true,
      data: { days: 30, daily: [{ date: -2, added: 2, deleted: 0 }] },
    },
  };
  const actActual = structuredClone(actGolden);
  actActual.activity.data.daily[0].added = 5;
  const v8 = diffWindow("blacklist-edge", "7", actGolden, actActual, zones);
  check(
    "path $.data.daily[*] matches the activity gap → zone ecart-1",
    v8.unexplained.length === 0 &&
      v8.assumed.some((a) => a.path === "$.data.daily[0].added"),
  );
  const actActual2 = structuredClone(actGolden);
  actActual2.activity.data.days = 7;
  const v8b = diffWindow("blacklist-edge", "7", actGolden, actActual2, zones);
  check(
    "activity gap outside the zone fields ($.data.days) → unexplained",
    v8b.unexplained.length === 1 && v8b.unexplained[0].path === "$.data.days",
  );

  // 8. the activity CSV (csvProjects, SPEC-052) is compared BYTE FOR
  //    BYTE: a nexus master, no gap zone covers it. The headers below are
  //    SYNTHETIC self-test templates —
  //    the engine does not know the format, it compares bytes.
  const csvGolden = "project,col_1d,col_3d\nbasic,7,7\np,3,3\n";
  const csvWith = (row0) => `project,col_1d,col_3d\n${row0}\np,3,3\n`;
  const v9 = diffWindow(
    "blacklist-patterns",
    "30",
    { csvProjects: csvGolden },
    { csvProjects: csvWith("basic,7,8") },
    zones,
  );
  check(
    "csvProjects: one modified byte → ONE out-of-zone violation (first divergent byte named)",
    v9.unexplained.length === 1 &&
      v9.unexplained[0].endpoint === "csvProjects" &&
      v9.unexplained[0].path === "$.bytes[30]",
  );
  const v9b = diffWindow(
    "blacklist-patterns",
    "30",
    { csvProjects: csvGolden },
    { csvProjects: "project,col_1d,col_3d\np,3,3\nbasic,7,7\n" },
    zones,
  );
  check(
    "csvProjects: reordered lines → violation (BYTE comparison, not a set comparison)",
    v9b.unexplained.length === 1,
  );
  const v9c = diffWindow(
    "blacklist-patterns",
    "30",
    { csvProjects: csvGolden },
    { csvProjects: "project,col_1d\nbasic,7\n" },
    zones,
  );
  check(
    "csvProjects: different columns (length) → violation",
    v9c.unexplained.length === 1 && v9c.unexplained[0].path === "$.bytes[14]",
  );
  const v9d = diffWindow(
    "blacklist-patterns",
    "30",
    { csvProjects: csvGolden },
    structuredClone({ csvProjects: csvGolden }),
    zones,
  );
  check(
    "csvProjects : octets identiques → 0 violation",
    v9d.violations.length === 0,
  );
  const v9e = diffWindow(
    "blacklist-patterns",
    "30",
    { csvProjects: csvGolden },
    {},
    zones,
  );
  check(
    "csvProjects: master missing from the capture → absence violation, unexplained",
    v9e.unexplained.length === 1 && v9e.unexplained[0].path === "$",
  );

  // 9. globalCommits order: same set + different sequence → ONE
  //    synthetic orderOnly violation, absorbed by the ecart-4 zone alone
  const commitA = { project_id: "p1", hash: "aaa", date: "2026-12-03T10:00:00+01:00", insertions: 3 };
  const commitB = { project_id: "p2", hash: "aaa", date: "2026-12-03T10:00:00+01:00", insertions: 3 };
  const gc = (commits, total) => ({
    globalCommits: {
      ok: true,
      data: { commits, pagination: { total: total ?? commits.length }, authors: ["Ada"] },
    },
  });
  const v10 = diffWindow(
    "blacklist-patterns",
    "7",
    gc([commitA, commitB]),
    gc([commitB, commitA]),
    zones,
  );
  check(
    "globalCommits: same set, different order → 1 orderOnly gap in zone ecart-4",
    v10.unexplained.length === 0 &&
      v10.assumed.length === 1 &&
      v10.assumed[0].zone === "ecart-4-globalcommits-insertion-order" &&
      v10.assumed[0].path === "$.data.commits",
  );
  const v10b = diffWindow(
    "blacklist-patterns",
    "7",
    gc([commitA, commitB]),
    gc([{ ...commitB, insertions: 9 }, commitA]),
    zones,
  );
  check(
    "globalCommits: different content (insertions) → NOT absorbed by the orderOnly zone",
    v10b.unexplained.length >= 1 && v10b.assumed.length === 0,
  );
  const v10c = diffWindow(
    "submodule",
    "30",
    gc([{ hash: "aaa", date: "D1", insertions: 3, project_id: "p1" }]),
    gc([{ project_id: "p1", insertions: 3, date: "D1", hash: "aaa" }]),
    zones,
  );
  check(
    "globalCommits: same lines, different KEY order → 0 violations (DTO, not a reordering)",
    v10c.violations.length === 0,
  );
  const v10d = diffWindow(
    "blacklist-patterns",
    "7",
    gc([commitA, commitB]),
    gc([commitB, commitA], 3),
    zones,
  );
  check(
    "globalCommits: pagination checked even under reordering",
    v10d.unexplained.some((v) => v.path === "$.data.pagination.total"),
  );

  // 10. combined view (all-projects): dedicated zones, not the per-fixture zones
  const v11 = diffWindow(
    "all-projects",
    "7",
    {
      "loc:binary-files": {
        data: { history: [{ date: -2, total_lines: 9, code_lines: 9 }] },
      },
    },
    {
      "loc:binary-files": {
        data: { history: [{ date: -2, total_lines: 0, code_lines: 0 }] },
      },
    },
    zones,
  );
  check(
    "combined view: reconstructed-day total_lines/code_lines → zone ecart-5 (backfill race), not ecart-3",
    v11.unexplained.length === 0 &&
      v11.assumed.length === 2 &&
      v11.assumed.every((a) => a.zone === "ecart-5-combined-view-metrics"),
  );
  const v12 = diffWindow(
    "all-projects",
    "7",
    {
      "loc:basic": {
        data: { history: [{ date: 0, total_lines: 7, code_lines: 7 }] },
      },
    },
    {
      "loc:basic": {
        data: { history: [{ date: 0, total_lines: 9, code_lines: 9 }] },
      },
    },
    zones,
  );
  check(
    "combined view: day-0 total_lines of a non-blacklisted project stays in zone ecart-5 (but the verify-zones audit flags it)",
    v12.unexplained.length === 0 &&
      v12.assumed.every((a) => a.zone === "ecart-5-combined-view-metrics"),
  );
  const v13 = diffWindow(
    "all-projects",
    "7",
    { csvProjects: "project,loc_all\nbasic,7\n" },
    { csvProjects: "project,loc_all\nbasic,9\n" },
    zones,
  );
  check(
    "combined view: one modified byte of the csvProjects master → OUT-of-zone violation (no zone covers the nexus CSV)",
    v13.unexplained.length === 1 &&
      v13.assumed.length === 0 &&
      v13.unexplained[0].path === "$.bytes[22]",
  );
  const v13b = diffWindow(
    "all-projects",
    "7",
    { csvProjects: "project,loc_all\nbasic,7\nautre,2\n" },
    { csvProjects: "project,loc_all\nautre,2\nbasic,7\n" },
    zones,
  );
  check(
    "combined view: reordered csvProjects lines → violation (bytes, not a multiset)",
    v13b.unexplained.length === 1 &&
      v13b.assumed.length === 0,
  );
  const v14 = diffWindow(
    "all-projects",
    "7",
    { "commits:rebased": { data: { commits: [{ hash: "a" }], pagination: { total: 1 } } } },
    { "commits:rebased": { data: { commits: [{ hash: "a" }, { hash: "b" }], pagination: { total: 2 } } } },
    zones,
  );
  check(
    "combined view: pinned commits (fallback/attribution) → zone ecart-6, not ecart-2b",
    v14.unexplained.length === 0 &&
      v14.assumed.length === 2 &&
      v14.assumed.every((a) => a.zone === "ecart-6-combined-view-commits"),
  );

  return results;
}
