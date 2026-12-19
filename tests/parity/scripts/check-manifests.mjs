#!/usr/bin/env node
// SPEC-002 — oracle check: the captured goldens must match
// the manifests' HAND-COMPUTED expectations (fixtures/*.json).
//
// npm run check [-- --fixtures=a,b]
//
// Deux niveaux :
//  1. git audit: legacy filtered numstat + raw and per-project wc, recomputed
//     from the .fixtures/ repositories and compared against the manifests;
//  2. golden audit: every expected number (snapshots, today, aggregates,
//     commit lines, authors, roadmap) compared against golden/*.json.

import fs from "node:fs";
import path from "node:path";
import { execFileSync } from "node:child_process";
import {
  FIXTURES_DIR,
  GOLDEN_DIR,
  MANIFESTS_DIR,
  daysBetween,
  die,
  log,
} from "./common.mjs";
import { CSV_PROJECTS_HEADER, parseCsvRows } from "./capture.mjs";

// --- documented legacy model --------------------------------------------------

const BLACKLIST_BUILTIN =
  /\.(md|markdown|json|lock|map|svg|png|jpg|jpeg|gif|ico|webp|woff2|woff|ttf|eot|otf|mp3|mp4|wav|avi|zip|tar|gz|rar|pdf|db|sqlite|min\.js|min\.css|html|htm)$/;

function globToRegex(p) {
  return p
    .replace(/[.+^${}()|[\]\\]/g, "\\$&")
    .replace(/\*/g, ".*")
    .replace(/\?/g, ".");
}

/** Legacy blacklist regex: anchored at END of string only. */
function legacyRegex(patterns) {
  const parts = [BLACKLIST_BUILTIN.source, ...patterns.map(globToRegex)];
  return new RegExp(`(?:${parts.join("|")})$`);
}

/** NEW path of a numstat line (plain renames and braces). */
function numstatNewPath(raw) {
  const arrow = raw.indexOf(" => ");
  if (arrow < 0) return raw;
  const brace = raw.lastIndexOf("{", arrow);
  const close = brace >= 0 ? raw.indexOf("}", arrow) : -1;
  if (brace >= 0 && close >= 0) {
    return (
      raw.slice(0, brace) + raw.slice(arrow + 4, close) + raw.slice(close + 1)
    );
  }
  return raw.slice(arrow + 4);
}

/**
 * Legacy backfill reconstruction (first launch, fresh database):
 * ensure/backfill race → latestTotalLines is 0 for projects backfilled
 * before the current-day snapshot is written (`backfillLatestTotalLines` absent),
 * or the real LOC for projects seen afterwards (e.g. the 2nd project of a fixture).
 * For each MISSING day going UP: total = max(0, L - Δ) then
 * Δ -= (added - deleted). → the 1st day sits at L, the following ones climb.
 */
function simulateBackfillTotals(snapshotDays, latestTotalLines = 0) {
  let delta = 0;
  return snapshotDays.map((d) => {
    const total = Math.max(0, latestTotalLines - delta);
    delta -= d.added - d.deleted;
    return { ...d, totalLines: total, codeLines: total, testLines: 0 };
  });
}

/**
 * Which days are visible for a given window.
 * - window=1 → only the current-day snapshot;
 * - fixtures with old pinned dates: the 7/30 windows cut into January;
 *   on the fallback endpoints (loc/commits), even "all" falls back to 30/7;
 * - relative fixtures: the whole history fits in the 7-day window.
 */
function visibleTimeline(mode, window, { fallbackCap = false } = {}) {
  if (window === "1") return "today";
  if (mode !== "relative") {
    return fallbackCap || window !== "all" ? "today" : "all";
  }
  return "all";
}

/** Full chronology of a project: historical days + the current-day snapshot. */
function projectTimeline(expectedProj, baseDate) {
  const today = expectedProj.today ?? {
    totalLines: 0, codeLines: 0, testLines: 0, added: 0, deleted: 0, commits: 0,
  };
  const offset = (day) =>
    typeof day === "string"
      ? daysBetween(baseDate, day) // pinned day → offset from the capture
      : day;
  const days = simulateBackfillTotals(
    expectedProj.snapshotDays ?? [],
    expectedProj.backfillLatestTotalLines ?? 0,
  ).map(
    (d) => ({
      day: offset(d.day),
      totalLines: d.totalLines,
      codeLines: d.codeLines,
      testLines: d.testLines,
      added: d.added,
      deleted: d.deleted,
      commits: d.commitCount ?? d.commits ?? 0,
    }),
  );
  days.push({
    day: 0,
    totalLines: today.totalLines,
    codeLines: today.codeLines,
    testLines: today.testLines,
    added: today.added,
    deleted: today.deleted,
    commits: today.commits ?? 0,
  });
  return days;
}

// --- niveau 1 : audit git ----------------------------------------------------

function auditGit(name, manifest) {
  const errors = [];
  const repo = path.join(FIXTURES_DIR, name);
  const ls = execGitLs(repo);
  const rawWc = {};
  let rawTotal = 0;
  for (const f of ls) {
    const p = path.join(repo, f);
    let st;
    try {
      st = fs.statSync(p);
    } catch {
      continue;
    }
    if (st.isDirectory()) continue; // gitlink → wc partiel (skipped)
    const bytes = fs.readFileSync(p);
    let n = 0;
    for (const b of bytes) if (b === 0x0a) n++;
    rawWc[f] = n;
    rawTotal += n;
  }
  if (rawTotal !== manifest.expected.headTotalWc) {
    errors.push(
      `expected raw HEAD wc ${manifest.expected.headTotalWc} ≠ actual ${rawTotal}`,
    );
  }
  for (const proj of manifest.projects) {
    const re = legacyRegex(proj.blacklist ?? []);
    const tests = legacyRegex(proj.tests ?? []);
    let total = 0, code = 0, test = 0;
    for (const [f, n] of Object.entries(rawWc)) {
      if (re.test(f)) continue;
      total += n;
      if (tests.test(f)) test += n;
      else code += n;
    }
    const expectedToday =
      manifest.expected.perProject?.[proj.name]?.today ??
      manifest.expected.today;
    if (
      expectedToday &&
      (expectedToday.totalLines !== total ||
        expectedToday.codeLines !== code ||
        expectedToday.testLines !== test)
    ) {
      errors.push(
        `[${proj.name}] expected today LOC ${expectedToday.totalLines}/${expectedToday.codeLines}/${expectedToday.testLines} ≠ actual wc ${total}/${code}/${test}`,
      );
    }
  }
  if (manifest.expected.commits) {
    const out = gitLogNumstat(repo);
    const byMsg = {};
    let cur = null;
    const re = legacyRegex(manifest.projects[0]?.blacklist ?? []);
    for (const line of out.split("\n")) {
      if (line.startsWith("\x1f")) {
        cur = line.slice(1);
        byMsg[cur] = { a: 0, d: 0 };
        continue;
      }
      if (!cur || !line.trim()) continue;
      const [a, d, p] = line.split("\t");
      const filePath = numstatNewPath(p);
      if (re.test(filePath)) continue;
      if (a !== "-") byMsg[cur].a += parseInt(a, 10);
      if (d !== "-") byMsg[cur].d += parseInt(d, 10);
    }
    for (const [id, exp] of Object.entries(manifest.expected.commits)) {
      const commit = manifest.commits.find((c) => c.id === id);
      const act = commit ? byMsg[commit.message] : null;
      if (!act) {
        errors.push(`commit ${id} (${commit?.message}) not found in git log`);
        continue;
      }
      if (act.a !== exp.numstatAdded || act.d !== exp.numstatDeleted) {
        errors.push(
          `commit ${id} expected filtered numstat +${exp.numstatAdded}/-${exp.numstatDeleted} ≠ actual +${act.a}/-${act.d}`,
        );
      }
    }
  }
  return errors;
}

function execGitLs(repo) {
  return execFileSync("git", ["-C", repo, "ls-files", "-z"], {
    encoding: "buffer",
    maxBuffer: 64 * 1024 * 1024,
  })
    .toString("utf8")
    .split("\0")
    .filter(Boolean);
}

function gitLogNumstat(repo) {
  if (!fs.existsSync(path.join(repo, ".git"))) return "";
  try {
    return execFileSync(
      "git",
      [
        "-C", repo, "-c", "core.quotepath=false",
        "log", "--numstat", "--no-merges", "--format=%x1f%s",
      ],
      {
        encoding: "utf8",
        maxBuffer: 64 * 1024 * 1024,
        stdio: ["ignore", "pipe", "ignore"],
      },
    );
  } catch {
    return ""; // repository without a commit
  }
}

// --- niveau 2 : audit golden -------------------------------------------------

function compare(label, expected, actual, errors) {
  const norm = (v) =>
    v !== null && typeof v === "object" ? JSON.stringify(v) : v;
  if (norm(expected) !== norm(actual)) {
    errors.push(
      `${label}: expected ${JSON.stringify(expected)} ≠ golden ${JSON.stringify(actual)}`,
    );
  }
}

function auditGolden(name, manifest, goldenDir) {
  const errors = [];
  const mode = manifest.dates.mode ?? "relative";
  const unavailable = manifest.expected.unavailable === true;
  const projectNames = manifest.projects.map((p) => p.name);

  for (const window of ["1", "7", "30", "all"]) {
    const file = path.join(goldenDir, `${name}.${window}.json`);
    if (!fs.existsSync(file)) {
      errors.push(`missing golden: ${path.basename(file)}`);
      continue;
    }
    const golden = JSON.parse(fs.readFileSync(file, "utf8"));
    const r = golden.responses;

    // summary: project by project (matched by name)
    for (const pname of projectNames) {
      const exp =
        manifest.expected.perProject?.[pname] ?? manifest.expected;
      const proj = r.summary.data.projects.find((p) => p.name === pname);
      if (!proj) {
        errors.push(`w${window} project "${pname}" missing from the golden summary`);
        continue;
      }
      compare(`w${window} ${pname}.available`, !unavailable, proj.available, errors);
      if (unavailable) {
        for (const k of ["totalLines", "codeLines", "testLines", "added", "deleted", "testAdded", "testDeleted", "commits"]) {
          compare(`w${window} ${pname}.${k}`, 0, proj[k], errors);
        }
        compare(`w${window} ${pname}.roadmap`, null, proj.roadmap, errors);
        continue;
      }
      const timeline = visibleTimeline(mode, window);
      const fields = timeline === "all" ? (exp.aggregateAll ?? exp.today) : exp.today;
      for (const k of ["totalLines", "codeLines", "testLines", "added", "deleted", "testAdded", "testDeleted", "commits"]) {
        compare(`w${window} ${pname}.${k}`, fields[k] ?? 0, proj[k], errors);
      }
      if (exp.roadmap) {
        compare(`w${window} ${pname}.roadmap.percent`, exp.roadmap.completionPercent, proj.roadmap?.completionPercent, errors);
        compare(`w${window} ${pname}.roadmap.done`, exp.roadmap.doneTasks, proj.roadmap?.doneTasks, errors);
        compare(`w${window} ${pname}.roadmap.total`, exp.roadmap.totalTasks, proj.roadmap?.totalTasks, errors);
        compare(`w${window} ${pname}.roadmap.rawContent`, exp.roadmap.rawContent, proj.roadmap?.rawContent, errors);
      }
    }

    // summary totals (sum of the projects) for single-project fixtures
    if (!manifest.expected.perProject && !unavailable) {
      const fields =
        visibleTimeline(mode, window) === "all"
          ? manifest.expected.aggregateAll
          : manifest.expected.today;
      for (const k of ["totalLines", "codeLines", "testLines", "added", "deleted", "testAdded", "testDeleted", "commits"]) {
        compare(`w${window} totals.${k}`, fields?.[k] ?? 0, r.summary.data.totals[k], errors);
      }
    }

    if (unavailable) continue;

    const timelines = new Map();
    const baseDate = golden.meta.baseDate;
    for (const pname of projectNames) {
      const exp = manifest.expected.perProject?.[pname] ?? manifest.expected;
      timelines.set(pname, projectTimeline(exp, baseDate));
    }

    // loc + commits: per project, fallback endpoints (30/7 d)
    for (const pname of projectNames) {
      const timeline = timelines.get(pname);
      const visible =
        visibleTimeline(mode, window, { fallbackCap: true }) === "all"
          ? timeline
          : [timeline[timeline.length - 1]];

      const loc = r[`loc:${pname}`]?.data;
      if (loc) {
        compare(`w${window} ${pname} loc.length`, visible.length, loc.history.length, errors);
        for (let i = 0; i < Math.min(visible.length, loc.history.length); i++) {
          const e = visible[i];
          const a = loc.history[i];
          compare(`w${window} ${pname} loc[${i}].date`, e.day, a.date, errors);
          compare(`w${window} ${pname} loc[${i}].total_lines`, e.totalLines, a.total_lines, errors);
          compare(`w${window} ${pname} loc[${i}].code_lines`, e.codeLines, a.code_lines, errors);
          compare(`w${window} ${pname} loc[${i}].test_lines`, e.testLines, a.test_lines, errors);
          compare(`w${window} ${pname} loc[${i}].added`, e.added, a.added, errors);
          compare(`w${window} ${pname} loc[${i}].deleted`, e.deleted, a.deleted, errors);
        }
      }

      const pc = r[`commits:${pname}`]?.data;
      if (pc) {
        const expProj = manifest.expected.perProject?.[pname] ?? manifest.expected;
        const allRows = expProj.commitRows ?? manifest.expected.commitRows ?? [];
        const todayRows = allRows.filter((row) => row.today === true);
        const expectedRows =
          visibleTimeline(mode, window, { fallbackCap: true }) === "all"
            ? allRows
            : todayRows;
        compare(`w${window} ${pname} commits.total`, expectedRows.length, pc.pagination.total, errors);
        compare(`w${window} ${pname} authors`, manifest.expected.authors, pc.authors, errors);
        for (let i = 0; i < Math.min(expectedRows.length, pc.commits.length); i++) {
          const row = expectedRows[i];
          const commit = manifest.commits.find((c) => c.id === row.id);
          const a = pc.commits[i];
          if (commit) {
            compare(`w${window} ${pname} commits[${i}].message`, commit.message, a.message, errors);
          }
          compare(`w${window} ${pname} commits[${i}].insertions`, row.insertions, a.insertions, errors);
          compare(`w${window} ${pname} commits[${i}].deletions`, row.deletions, a.deletions, errors);
          compare(`w${window} ${pname} commits[${i}].files_changed`, row.files_changed, a.files_changed, errors);
        }
      }
    }

    // activity: global merge (per-day sum, ascending order)
    const merged = new Map();
    for (const timeline of timelines.values()) {
      for (const d of timeline) {
        const cur = merged.get(d.day) ?? { day: d.day, added: 0, deleted: 0 };
        cur.added += d.added;
        cur.deleted += d.deleted;
        merged.set(d.day, cur);
      }
    }
    const mergedAll = [...merged.values()].sort((a, b) => a.day - b.day);
    const act = r.activity?.data?.daily ?? [];
    const expectedAct =
      visibleTimeline(mode, window) === "all"
        ? mergedAll
        : [mergedAll[mergedAll.length - 1]];
    compare(`w${window} activity.length`, expectedAct.length, act.length, errors);
    for (let i = 0; i < Math.min(expectedAct.length, act.length); i++) {
      compare(`w${window} activity[${i}].date`, expectedAct[i].day, act[i].date, errors);
      compare(`w${window} activity[${i}].added`, expectedAct[i].added, act[i].added, errors);
      compare(`w${window} activity[${i}].deleted`, expectedAct[i].deleted, act[i].deleted, errors);
    }

    // Activity CSV (csvProjects, SPEC-052): master captured on the NEXUS side
    // (the legacy does not produce this format), stored in the
    // window-30 file — convention: the reference window. No date
    // column: the audit is independent of the capture day. Checked here:
    // EXACT header, ONE line per project (even without data), 19 fields
    // per line, and round-trip quoting (the names de-quoted by the
    // RFC 4180 parser land back on the manifests' names, in
    // id order = creation order).
    if (window === "30") {
      if (r.csvProjects === undefined) {
        errors.push(
          "golden .30 without csvProjects — missing nexus capture: `npm run csv-projects`",
        );
      } else {
        const [header, ...csvProjects] = parseCsvRows(r.csvProjects);
        if (header?.join(",") !== CSV_PROJECTS_HEADER) {
          errors.push(`csv header inattendu : ${header?.join(",")}`);
        } else {
          compare(
            `w${window} csvProjects.rows`,
            projectNames.length,
            csvProjects.length,
            errors,
          );
          for (const [i, row] of csvProjects.entries()) {
            compare(`w${window} csvProjects[${i}].columns`, 19, row.length, errors);
          }
          compare(
            `w${window} csvProjects.names`,
            JSON.stringify(projectNames),
            JSON.stringify(csvProjects.map((row) => row[0])),
            errors,
          );
        }
      }
    } else if (r.csvProjects !== undefined) {
      errors.push(
        `csvProjects must exist ONLY in window 30 (present in w${window})`,
      );
    }
  }
  return errors;
}

// --- main --------------------------------------------------------------------

const args = process.argv.slice(2);
const selected = args
  .find((a) => a.startsWith("--fixtures="))
  ?.split("=")[1]
  ?.split(",")
  .filter(Boolean);
// CI "same run" mode: read the goldens from an arbitrary folder
const GOLDEN_SRC = (() => {
  const eq = args.find((a) => a.startsWith("--golden-dir="))?.split("=")[1];
  if (eq !== undefined) return path.resolve(eq);
  const idx = args.indexOf("--golden-dir");
  return idx >= 0 && args[idx + 1] ? path.resolve(args[idx + 1]) : GOLDEN_DIR;
})();

const manifestFiles = fs
  .readdirSync(MANIFESTS_DIR)
  .filter((f) => f.endsWith(".json"))
  .sort();
const names = selected ?? manifestFiles.map((f) => f.replace(/\.json$/, ""));

let failed = 0;
for (const name of names) {
  const manifest = JSON.parse(
    fs.readFileSync(path.join(MANIFESTS_DIR, `${name}.json`), "utf8"),
  );
  if (!fs.existsSync(path.join(FIXTURES_DIR, name, "manifest.json"))) {
    log(`⚠ ${name}: repository not generated (npm run fixtures) — audit skipped`);
    continue;
  }
  const gitErrors = auditGit(name, manifest);
  const goldenErrors = fs.existsSync(path.join(GOLDEN_SRC, `${name}.1.json`))
    ? auditGolden(name, manifest, GOLDEN_SRC)
    : [];
  const errors = [...gitErrors, ...goldenErrors];
  if (errors.length === 0) {
    log(`✓ ${name}: manifest ↔ git ↔ golden consistent`);
  } else {
    failed += errors.length;
    log(`✗ ${name} :`);
    for (const e of errors) log(`   - ${e}`);
  }
}
if (failed > 0) {
  die(`${failed} manifest/git/golden gap(s)`, 1);
}
log("oracle verified: manifests (hand-computed values) = real git = goldens");
