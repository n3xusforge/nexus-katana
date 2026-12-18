#!/usr/bin/env node
// SPEC-002 — parity runner: the NEW app vs the goldens.
//
// npm run parity            → exit 0 (parity) | 1 (out-of-zone gaps)
//                              | 2 (binaire absent) | 3 (infrastructure)
// npm run parity -- --self-test → diff engine self-test (real detection)
//
// ISOLATION (exact mirror of golden.mjs): ONE nexus server on a
// FRESH temporary database per fixture. A cumulative server would bias parity
// from the 2nd fixture on (totals stacking the previous projects). On full
// selection (no --fixtures=), the `all-projects` case — one server, the
// projects of every fixture, like golden captureCombined — is then
// replayed against golden/all-projects.<window>.json.
//
// Variables: NEXUS_BIN (default target/release/nexus, relative to the
// repository root), NEXUS_PORT (default 8311).

import fs from "node:fs";
import path from "node:path";
import {
  FIXTURES_DIR,
  GOLDEN_DIR,
  MANIFESTS_DIR,
  NEXUS_BIN,
  NEXUS_PORT,
  PARITY_DIR,
  REPO_ROOT,
  WINDOWS,
  die,
  ensureDir,
  log,
  rmrf,
  sha256,
  spawnDetached,
  stableStringify,
  todayInParis,
} from "./common.mjs";
import { ENDPOINTS, captureWindow, getText } from "./capture.mjs";
import { diffWindow, loadZones, selfTest } from "./diff.mjs";

const args = process.argv.slice(2);

// --- engine self-test ---------------------------------------------------------
if (args.includes("--self-test")) {
  const results = selfTest();
  let failed = 0;
  for (const r of results) {
    log(`${r.ok ? "✓" : "✗"} ${r.name}`);
    if (!r.ok) failed++;
  }
  if (failed > 0) die(`engine self-test: ${failed} failure(s)`, 1);
  log("diff engine self-test: everything passes");
  process.exit(0);
}

// Folder of the goldens to compare (CI "same run" mode: --golden-dir /tmp/…)
const GOLDEN_SRC = (() => {
  const eq = args.find((a) => a.startsWith("--golden-dir="))?.split("=")[1];
  if (eq !== undefined) return path.resolve(eq);
  const idx = args.indexOf("--golden-dir");
  return idx >= 0 && args[idx + 1] ? path.resolve(args[idx + 1]) : GOLDEN_DIR;
})();

// --- binary resolution --------------------------------------------------------
const nexusBin = path.isAbsolute(NEXUS_BIN)
  ? NEXUS_BIN
  : path.join(REPO_ROOT, NEXUS_BIN);
if (!fs.existsSync(nexusBin)) {
  log("┌────────────────────────────────────────────────────────────────┐");
  log("│ nexus binary not found — parity NOT run (exit 2)               │");
  log("└────────────────────────────────────────────────────────────────┘");
  log(`expected path: ${nexusBin}`);
  log("build it first: cargo build --release  (or NEXUS_BIN=/path/nexus)");
  log("the goldens and the diff contract are in place; this command");
  log("will exit 0/1 as soon as the binary exists — never as a fake success.");
  process.exit(2);
}

// --- helpers ------------------------------------------------------------------

function loadFixture(name) {
  const manifest = JSON.parse(
    fs.readFileSync(path.join(MANIFESTS_DIR, `${name}.json`), "utf8"),
  );
  const runtimePath = path.join(FIXTURES_DIR, name, "manifest.json");
  if (!fs.existsSync(runtimePath)) {
    die(`fixture "${name}" not generated — run \`npm run fixtures\` first`);
  }
  const runtime = JSON.parse(fs.readFileSync(runtimePath, "utf8"));
  if (sha256(stableStringify(manifest)) !== runtime.runtime?.manifestSha256) {
    die(`manifest of "${name}" out of sync — rerun \`npm run fixtures\``);
  }
  return { manifest, runtime };
}

async function waitForNexus(baseUrl, child) {
  const deadline = Date.now() + 60000;
  for (;;) {
    if (child.exitCode !== null) {
      throw new Error(`nexus serve mort (code ${child.exitCode})`);
    }
    try {
      const res = await fetch(`${baseUrl}/api/summary?days=1`, {
        signal: AbortSignal.timeout(2000),
      });
      if (res.ok) return;
    } catch {
      /* not ready */
    }
    if (Date.now() > deadline) throw new Error("nexus start timeout");
    await new Promise((r) => setTimeout(r, 300));
  }
}

/** Resolves a versioned-manifest project → POST /api/projects payload. */
function resolveProject(proj, fixtureDir) {
  return {
    path: fixtureDir,
    name: proj.name,
    blacklist: proj.blacklist ?? [],
    tests: proj.tests ?? [],
    roadmapPath: proj.roadmapPath ?? null,
  };
}

async function addProject(nexusBaseUrl, resolved) {
  const res = await fetch(`${nexusBaseUrl}/api/projects`, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(resolved),
  });
  if (!res.ok) {
    throw new Error(
      `POST /api/projects → ${res.status} : ${(await res.text()).slice(0, 200)}`,
    );
  }
  const body = await res.json();
  const id = body?.data?.id ?? body?.id;
  if (!id) {
    throw new Error("POST /api/projects: id missing from the response");
  }
  return { name: resolved.name, id };
}

function startNexus(dataDir, logFile) {
  const { child, killTree } = spawnDetached(
    nexusBin,
    ["serve", "--port", String(NEXUS_PORT), "--data-dir", dataDir],
    { stdio: ["ignore", "pipe", "pipe"] },
  );
  const logStream = fs.createWriteStream(logFile);
  child.stdout?.pipe(logStream);
  child.stderr?.pipe(logStream);
  return { child, killTree };
}

/**
 * SPEC-023 — creation answers BEFORE the scan (201, detached job): same
 * active wait as the http_contract tests (`wait_project_settled`) —
 * every project leaves `running` (ok/error) AND `activeScans` falls back to 0,
 * otherwise the capture reads empty aggregates (a real race observed: the
 * tiny fixtures no longer suffice to win the race).
 */
async function waitForSettled(baseUrl, projects) {
  const deadline = Date.now() + 60000;
  const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
  for (;;) {
    let settled = true;
    for (const p of projects) {
      const res = await fetch(`${baseUrl}/api/projects/${p.id}`, {
        signal: AbortSignal.timeout(2000),
      });
      const body = await res.json();
      const status = body?.data?.status ?? "";
      if (status !== "ok" && status !== "error") settled = false;
    }
    const storage = await (await fetch(`${baseUrl}/api/storage`)).json();
    const active = storage?.data?.activeScans ?? 0;
    if (settled && active === 0) return;
    if (Date.now() > deadline) {
      throw new Error("timeout: the creation scans never finished");
    }
    await sleep(20);
  }
}

async function stopNexus(child, killTree) {
  killTree("SIGTERM");
  for (let i = 0; i < 50 && child.exitCode === null; i++) {
    await new Promise((r) => setTimeout(r, 100));
  }
  if (child.exitCode === null) killTree("SIGKILL");
  await new Promise((r) => setTimeout(r, 200));
}

function tailLog(logFile) {
  if (!fs.existsSync(logFile)) return;
  const tail = fs.readFileSync(logFile, "utf8").split("\n").slice(-15).join("\n");
  if (tail.trim()) log(`— nexus.log (${logFile}) :\n${tail}`);
}

/** Infrastructure error (API contract, goldens from another day, …) → exit 3. */
function infraError(message) {
  const err = new Error(message);
  err.infra = true;
  return err;
}

/**
 * One parity case = one nexus server on a FRESH database, the case's projects
 * added through the API, then a diff of every window against the same-named golden.
 * @param {object} p
 * @param {string} p.label case name (= the golden's name, e.g. "basic", "all-projects")
 * @param {Array<object>} p.projects RESOLVED projects (resolveProject: path included)
 * @param {string} p.baseDate shared capture base (the fixtures' runtime)
 * @param {string} p.runRoot run's temporary folder (SQLite database per case)
 * @param {Array<object>} p.zones accepted-gap zones (expected-diff.json)
 */
async function runCase({ label, projects, baseDate, runRoot, zones }) {
  const fixtureReport = { windows: {}, unexplained: 0, assumed: 0 };
  const caseDir = path.join(runRoot, label);
  const dataDir = path.join(caseDir, "data");
  ensureDir(dataDir);
  const logFile = path.join(caseDir, "nexus.log");
  const { child, killTree } = startNexus(dataDir, logFile);
  const baseUrl = `http://127.0.0.1:${NEXUS_PORT}`;
  try {
    await waitForNexus(baseUrl, child);
    log(`▶ ${label} — nexus started on a fresh database (pid ${child.pid}, ${projects.length} project(s))`);

    // nexus ids resolved by adding through the projects API — the creation
    // scans finish BEFORE the first capture (SPEC-023).
    const nexusProjects = [];
    for (const proj of projects) {
      nexusProjects.push(await addProject(baseUrl, proj));
    }
    await waitForSettled(baseUrl, nexusProjects);

    const ctx = { baseDate, fixturesRoot: FIXTURES_DIR };
    for (const window of WINDOWS) {
      const goldenFile = path.join(GOLDEN_SRC, `${label}.${window}.json`);
      if (!fs.existsSync(goldenFile)) {
        // incomplete golden corpus for this case: infrastructure error
        // (exit 3), never a fake parity failure (exit 1)
        throw infraError(`missing golden: ${path.basename(goldenFile)} — incomplete corpus for "${label}"`);
      }
      const golden = JSON.parse(fs.readFileSync(goldenFile, "utf8"));
      if (golden.meta.baseDate !== baseDate) {
        // goldens from another day than the fixtures: infrastructure error
        // (exit 3, the harness's "same day" contract)
        throw infraError(`golden baseDate (${golden.meta.baseDate}) ≠ fixtures (${baseDate}) for "${label}" — rerun \`npm run fixtures\` + \`npm run golden\` then \`npm run parity\` on the same day`);
      }
      const actual = await captureWindow(baseUrl, nexusProjects, window, ctx);
      if (window === "30") {
        // The csvProjects master (SPEC-046) lives in the window-30
        // golden — convention: the reference window. The endpoint takes no
        // query and is window-independent: captured ONCE per case,
        // outside the legacy comparison (the bytes are compared bit-by-bit by
        // diffCsvProjects, no gap zone covers them).
        actual.csvProjects = await getText(ENDPOINTS.csvProjects(baseUrl));
      }
      const result = diffWindow(label, window, golden.responses, actual, zones);
      fixtureReport.windows[window] = {
        unexplained: result.unexplained,
        assumed: result.assumed.map((a) => ({
          endpoint: a.endpoint,
          path: a.path,
          zone: a.zone,
          golden: a.golden,
          actual: a.actual,
        })),
      };
      // combined view: commit signatures for the verify-zones audit
      // (invariant: outside pinned projects, golden multiset = nexus)
      if (label === "all-projects") {
        const signature = (responses) => {
          const sig = {};
          for (const [key, body] of Object.entries(responses)) {
            if (key === "globalCommits" || key.startsWith("commits:")) {
              sig[key] = (body?.data?.commits ?? []).map((c) =>
                [
                  key.startsWith("commits:") ? key.slice(8) : c.project_id,
                  c.hash,
                  c.date,
                  c.insertions,
                  c.deletions,
                  c.files_changed,
                ].join("\x1f"),
              );
            }
          }
          return sig;
        };
        fixtureReport.commitsAudit ??= {};
        fixtureReport.commitsAudit[window] = {
          golden: signature(golden.responses),
          nexus: signature(actual),
        };
      }
      fixtureReport.unexplained += result.unexplained.length;
      fixtureReport.assumed += result.assumed.length;
      if (result.unexplained.length > 0) {
        log(`✗ ${label} w${window}: ${result.unexplained.length} out-of-zone gap(s)`);
        for (const v of result.unexplained.slice(0, 10)) {
          log(`    ${v.endpoint} ${v.path} : golden=${JSON.stringify(v.golden)} ≠ nexus=${JSON.stringify(v.actual)}`);
        }
      } else {
        log(`✓ ${label} w${window}: parity (${result.assumed.length} accepted gap(s) in zone)`);
      }
    }
  } catch (e) {
    tailLog(logFile);
    throw e;
  } finally {
    await stopNexus(child, killTree);
  }
  return fixtureReport;
}

async function runParity() {
  const zones = loadZones();
  const allNames = fs
    .readdirSync(FIXTURES_DIR)
    .filter((d) => fs.existsSync(path.join(MANIFESTS_DIR, `${d}.json`)))
    .sort();
  const selectedArg = args
    .find((a) => a.startsWith("--fixtures="))
    ?.split("=")[1]
    ?.split(",")
    .filter(Boolean);
  const selected = selectedArg ?? allNames;
  const unknown = selected.filter((n) => !allNames.includes(n));
  if (unknown.length > 0) {
    die(`fixtures inconnues : ${unknown.join(", ")} (connues : ${allNames.join(", ")})`);
  }

  // freshness contract: goldens, fixtures and the nexus capture on the same day
  // (snapshot dates are relative to the capture day)
  let runtime0 = null;
  for (const n of fs
    .readdirSync(FIXTURES_DIR)
    .filter((d) => fs.existsSync(path.join(FIXTURES_DIR, d, "manifest.json")))
    .sort()) {
    const rt = JSON.parse(
      fs.readFileSync(path.join(FIXTURES_DIR, n, "manifest.json"), "utf8"),
    );
    const b = rt.runtime?.baseDate;
    if (!runtime0 || b > runtime0) runtime0 = b;
  }
  if (runtime0 !== todayInParis()) {
    log(`goldens from ${runtime0} ≠ today (${todayInParis()}) —`);
    die("rerun `npm run fixtures` + `npm run golden` then `npm run parity` on the same day", 3);
  }

  const runRoot = fs.mkdtempSync("/tmp/opencode/parity-nexus-");
  const report = {
    spec: "SPEC-002 — Golden master parity",
    startedAt: new Date().toISOString(),
    nexusBin,
    zones: zones.map((z) => z.id),
    fixtures: {},
    summary: { ok: false, unexplained: 0, assumed: 0 },
  };

  try {
    // one fixture = one server + a fresh database (isolation, like golden.mjs)
    for (const fixtureName of selected) {
      const { manifest, runtime } = loadFixture(fixtureName);
      const fixtureReport = await runCase({
        label: fixtureName,
        projects: manifest.projects.map((p) =>
          resolveProject(p, path.join(FIXTURES_DIR, fixtureName)),
        ),
        baseDate: runtime.runtime.baseDate,
        runRoot,
        zones,
      });
      report.fixtures[fixtureName] = fixtureReport;
      report.summary.unexplained += fixtureReport.unexplained;
      report.summary.assumed += fixtureReport.assumed;
    }

    // all-projects case: one server, the projects of ALL the fixtures
    // added in sequence — exactly the construction of golden captureCombined
    // (which produced golden/all-projects.<w>.json). Rejected with --fixtures=:
    // the combined golden only matches the full selection.
    if (!selectedArg) {
      const loaded = selected.map((n) => ({ name: n, ...loadFixture(n) }));
      const baseDate = loaded[0].runtime.runtime.baseDate;
      if (loaded.some((l) => l.runtime.runtime.baseDate !== baseDate)) {
        die(
          "heterogeneous baseDate across fixtures — rerun `npm run fixtures` in one single pass",
          3,
        );
      }
      const combinedProjects = loaded.flatMap(({ name, manifest }) =>
        manifest.projects.map((p) =>
          resolveProject(p, path.join(FIXTURES_DIR, name)),
        ),
      );
      const fixtureReport = await runCase({
        label: "all-projects",
        projects: combinedProjects,
        baseDate,
        runRoot,
        zones,
      });
      report.fixtures["all-projects"] = fixtureReport;
      report.summary.unexplained += fixtureReport.unexplained;
      report.summary.assumed += fixtureReport.assumed;
    }

    report.finishedAt = new Date().toISOString();
    report.summary.ok = report.summary.unexplained === 0;
    fs.writeFileSync(
      path.join(PARITY_DIR, "report.json"),
      JSON.stringify(report, null, 2) + "\n",
    );
    log(`report archived: tests/parity/report.json`);
    if (report.summary.ok) {
      log(`PARITY OK — ${report.summary.assumed} documented accepted gap(s), 0 out of zone`);
      process.exitCode = 0;
    } else {
      log(`PARITY FAILED — ${report.summary.unexplained} gap(s) outside the accepted zones`);
      process.exitCode = 1;
    }
  } catch (e) {
    if (e.infra) {
      log(`infrastructure error: ${e.message}`);
    } else {
      log(`infrastructure error (the nexus API contract must be confirmed in phase 2): ${e.message}`);
    }
    process.exitCode = 3;
  } finally {
    rmrf(runRoot);
  }
}

await runParity();
