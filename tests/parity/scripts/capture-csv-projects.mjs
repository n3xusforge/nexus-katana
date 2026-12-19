#!/usr/bin/env node
// SPEC-046, SPEC-052 format — capture of the `csvProjects` golden on the NEXUS side
// (SPEC-046: if the CSV disappears, it diverges BY CONTRACT). For each fixture: a nexus
// server on a FRESH database, the projects added in manifest order,
// the `/api/export/csv` export (WITHOUT query) captured then merged into the
// window-30 golden — convention: the reference window. NO
// normalization: the CSV has neither id nor date, the bytes are compared
// bit-by-bit at replay (diffCsvProjects); one project per line, in
// id order = manifest creation order.
//
// npm run csv-projects [-- --fixtures=a,b --out <dir>]
//
// Enforced order: `fixtures` → `golden` → `csv-projects` → `parity`, the
// same day. The CSV is "day-neutral" (no date column, windows
// relative to today, relative fixtures regenerated the same day,
// pinned dates outside the windows): merging into the versioned corpus
// of another day does not bias it — but `parity`, on its side, always refuses
// a legacy corpus from another day (exit 3, SPEC-002 contract).
//
// Variables: NEXUS_BIN (default target/release/nexus), NEXUS_PORT (8311).

import fs from "node:fs";
import path from "node:path";
import {
  FIXTURES_DIR,
  GOLDEN_DIR,
  MANIFESTS_DIR,
  NEXUS_BIN,
  NEXUS_PORT,
  die,
  ensureDir,
  log,
  rmrf,
  spawnDetached,
  todayInParis,
} from "./common.mjs";
import { ENDPOINTS, getText } from "./capture.mjs";

// --- arguments ------------------------------------------------------------
const args = process.argv.slice(2);
const getArg = (name) => {
  const eq = args.find((a) => a.startsWith(`--${name}=`))?.split("=")[1];
  if (eq !== undefined) return eq;
  const idx = args.indexOf(`--${name}`);
  return idx >= 0 ? args[idx + 1] : undefined;
};
const GOLDEN_SRC = getArg("out") ? path.resolve(getArg("out")) : GOLDEN_DIR;
const selectedArg = getArg("fixtures")?.split(",").filter(Boolean);

// --- binary resolution (mirror of parity.mjs) ------------------------------
const nexusBin = path.isAbsolute(NEXUS_BIN)
  ? NEXUS_BIN
  : path.join(path.resolve(GOLDEN_DIR, "..", "..", ".."), NEXUS_BIN);
if (!fs.existsSync(nexusBin)) {
  die(`nexus binary not found: ${nexusBin} — build it first: cargo build --release`, 2);
}

// --- helpers (mirror of parity.mjs, already reviewed there) -----------------
function loadFixture(name) {
  const manifest = JSON.parse(
    fs.readFileSync(path.join(MANIFESTS_DIR, `${name}.json`), "utf8"),
  );
  const runtimePath = path.join(FIXTURES_DIR, name, "manifest.json");
  if (!fs.existsSync(runtimePath)) {
    die(`fixture "${name}" not generated — run \`npm run fixtures\` first`);
  }
  const runtime = JSON.parse(fs.readFileSync(runtimePath, "utf8"));
  if (runtime.runtime?.baseDate !== todayInParis()) {
    die(
      `fixtures of "${name}" generated on ${runtime.runtime?.baseDate} ≠ today — rerun \`npm run fixtures\` on the capture day (the CSV has no date column, but the windows are relative to today)`,
      3,
    );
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
 * SPEC-023: creation answers BEFORE the scan (201, detached job) — the same
 * active wait as the http_contract tests (`wait_project_settled`):
 * every project leaves `running` AND `activeScans` falls back to 0, otherwise
 * the CSV would be captured before the snapshots are written.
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
      throw new Error("timeout: the scans never finished");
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

/**
 * Captures the CSV of one case (one server, a fresh database, the projects added
 * in manifest order) then merges it into golden/<label>.30.json.
 */
async function captureCase(label, projects) {
  const goldenFile = path.join(GOLDEN_SRC, `${label}.30.json`);
  if (!fs.existsSync(goldenFile)) {
    die(`missing golden: ${path.basename(goldenFile)} — run \`npm run golden\` first`);
  }
  const golden = JSON.parse(fs.readFileSync(goldenFile, "utf8"));
  const runDir = fs.mkdtempSync("/tmp/opencode/csv-projects-");
  const dataDir = path.join(runDir, "data");
  ensureDir(dataDir);
  const logFile = path.join(runDir, "nexus.log");
  const { child, killTree } = startNexus(dataDir, logFile);
  const baseUrl = `http://127.0.0.1:${NEXUS_PORT}`;
  try {
    await waitForNexus(baseUrl, child);
    log(`▶ ${label} — nexus started on a fresh database (${projects.length} project(s))`);
    const nexusProjects = [];
    for (const proj of projects) {
      nexusProjects.push(await addProject(baseUrl, proj));
    }
    await waitForSettled(baseUrl, nexusProjects);
    const csv = await getText(ENDPOINTS.csvProjects(baseUrl));
    const lines = csv.trimEnd().split("\n");
    log(
      `  ✓ csvProjects: ${lines.length - 1} project line(s), header ${JSON.stringify(lines[0])}`,
    );
    golden.responses.csvProjects = csv;
    fs.writeFileSync(goldenFile, JSON.stringify(golden, null, 2) + "\n");
    log(`  → merged into ${path.relative(process.cwd(), goldenFile)}`);
  } catch (e) {
    if (fs.existsSync(logFile)) {
      const tail = fs.readFileSync(logFile, "utf8").split("\n").slice(-15).join("\n");
      if (tail.trim()) log(`— nexus.log :\n${tail}`);
    }
    throw e;
  } finally {
    await stopNexus(child, killTree);
    rmrf(runDir);
  }
}

// --- main -------------------------------------------------------------------
const allNames = fs
  .readdirSync(MANIFESTS_DIR)
  .filter((f) => f.endsWith(".json"))
  .map((f) => f.replace(/\.json$/, ""))
  .sort();
const selected = selectedArg ?? allNames;
const unknown = selected.filter((n) => !allNames.includes(n));
if (unknown.length > 0) {
  die(`fixtures inconnues : ${unknown.join(", ")} (connues : ${allNames.join(", ")})`);
}

ensureDir(GOLDEN_SRC);
try {
  for (const name of selected) {
    const { manifest } = loadFixture(name);
    await captureCase(
      name,
      manifest.projects.map((p) => resolveProject(p, path.join(FIXTURES_DIR, name))),
    );
  }
  // all-projects combined case (one server, the projects of ALL
  // fixtures) — same construction as the golden captureCombined; rejected with
  // --fixtures= (the combined golden only matches the full selection).
  if (!selectedArg) {
    const loaded = selected.map((n) => ({ name: n, ...loadFixture(n) }));
    const combinedProjects = loaded.flatMap(({ manifest, name }) =>
      manifest.projects.map((p) => resolveProject(p, path.join(FIXTURES_DIR, name))),
    );
    await captureCase("all-projects", combinedProjects);
  }
} catch (e) {
  log(e.stack ?? e.message);
  die(e.message, 3);
}
log("csv-projects capture done");
