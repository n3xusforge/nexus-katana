#!/usr/bin/env node
// SPEC-002 — golden capture: starts the OLD app on each fixture and
// archives its API responses into golden/<fixture>.<window>.json (versioned).
//
// npm run golden [-- --fixtures=basic,trailing-newline --windows=1,all --local]
//
// With `--local`, writes golden/*.local.json (git-ignored, experimentation)
// instead of the reference goldens.
//
// SPEC-046 — the `csvProjects` master is NOT here (the legacy does not produce
// this format): it is captured on the NEXUS side by scripts/capture-csv-projects.mjs
// (`npm run csv-projects`), which merges it into the window-30 golden.
// Reordering the chain: fixtures → golden → csv-projects → parity/check.

import fs from "node:fs";
import path from "node:path";
import {
  FIXTURES_DIR,
  GOLDEN_DIR,
  LEGACY_APP,
  LEGACY_APP_DIR,
  LEGACY_PORT,
  MANIFESTS_DIR,
  WINDOWS,
  die,
  ensureDir,
  fetchJson,
  log,
  requireLegacyApp,
  rmrf,
  runChecked,
  sha256,
  stableStringify,
  todayInParis,
} from "./common.mjs";
import { startLegacy } from "./legacy.mjs";
import { captureWindow } from "./capture.mjs";

function parseArgs() {
  const argv = process.argv.slice(2);
  const get = (name) => {
    const eq = argv.find((a) => a.startsWith(`--${name}=`))?.split("=")[1];
    if (eq !== undefined) return eq;
    // `--name value` shape (space)
    const idx = argv.indexOf(`--${name}`);
    return idx >= 0 ? argv[idx + 1] : undefined;
  };
  const has = (name) => argv.includes(`--${name}`);
  return {
    fixtures: get("fixtures")?.split(",").filter(Boolean),
    windows: get("windows")?.split(",").filter(Boolean) ?? WINDOWS,
    // arbitrary output folder (CI "same run" mode); default: golden/
    outDir: get("out") ? path.resolve(get("out")) : GOLDEN_DIR,
    local: has("local"),
  };
}

function loadFixture(name) {
  const dir = path.join(FIXTURES_DIR, name);
  const manifestPath = path.join(dir, "manifest.json");
  if (!fs.existsSync(manifestPath)) {
    die(
      `fixture "${name}" missing from .fixtures/ — run \`npm run fixtures\` first`,
      1,
    );
  }
  const runtime = JSON.parse(fs.readFileSync(manifestPath, "utf8"));
  const versioned = JSON.parse(
    fs.readFileSync(path.join(MANIFESTS_DIR, `${name}.json`), "utf8"),
  );
  if (sha256(stableStringify(versioned)) !== runtime.runtime?.manifestSha256) {
    die(`manifest of "${name}" out of sync — rerun \`npm run fixtures\``);
  }
  return { dir, runtime, projects: runtime.projects };
}

async function legacyProjects(baseUrl, expectedNames) {
  const { body } = await fetchJson(`${baseUrl}/api/summary?days=1`);
  const byName = new Map(body.data.projects.map((p) => [p.name, p.id]));
  const projects = expectedNames.map((name) => {
    const id = byName.get(name);
    if (!id) {
      throw new Error(`project "${name}" not found on the legacy side`);
    }
    return { name, id };
  });
  return projects;
}

function goldenPath(fixture, window, local, outDir) {
  const suffix = local ? ".local" : "";
  return path.join(outDir, `${fixture}.${window}${suffix}.json`);
}

async function captureOne(fixtureName, windows, local, runRoot, outDir) {
  const { runtime, projects: configured } = loadFixture(fixtureName);
  const runDir = path.join(runRoot, fixtureName);
  rmrf(runDir);
  ensureDir(runDir);
  const baseDate = runtime.runtime.baseDate;
  const fixturesRoot = FIXTURES_DIR;

  log(`▶ ${fixtureName} — legacy start (${configured.length} project(s))`);
  // the versioned manifests do not carry the path (assigned at
  // generation): all projects of a fixture share its repository
  const legacyProjectsConfigured = configured.map((p) => ({
    ...p,
    path: path.join(FIXTURES_DIR, fixtureName),
  }));
  const legacy = await startLegacy({
    projects: legacyProjectsConfigured,
    runDir,
    port: LEGACY_PORT,
    log,
  });
  try {
    const projects = await legacyProjects(legacy.baseUrl, configured.map((p) => p.name));
    const ctx = { baseDate, fixturesRoot };
    for (const w of windows) {
      const responses = await captureWindow(
        legacy.baseUrl,
        projects,
        w,
        ctx,
      );
      const golden = {
        meta: {
          fixture: fixtureName,
          window: w,
          capturedAt: new Date().toISOString(),
          baseDate,
          fixtureManifestSha256: runtime.runtime.manifestSha256,
          projects: projects.map((p) => ({ name: p.name, legacyId: p.id })),
          legacy: {
            // normalized local path — the repository is meant to become public
            source: "{{LEGACY_APP}}",
            launch: LEGACY_APP ? "LEGACY_APP (custom)" : "vite-dev (copie sandbox)",
            port: LEGACY_PORT,
          },
        },
        responses,
      };
      const file = goldenPath(fixtureName, w, local, outDir);
      fs.writeFileSync(file, JSON.stringify(golden, null, 2) + "\n");
      log(`  ✓ ${path.relative(process.cwd(), file)}`);
    }
  } catch (e) {
    // on failure: keep the server logs for diagnosis
    const logFile = path.join(runDir, "server.log");
    if (fs.existsSync(logFile)) {
      log(`— server.log kept at ${logFile}`);
      log(fs.readFileSync(logFile, "utf8").split("\n").slice(-15).join("\n"));
    }
    throw e;
  } finally {
    await legacy.stop();
    rmrf(runDir);
  }
}

async function captureCombined(fixtureNames, windows, local, runRoot, outDir) {
  const runDir = path.join(runRoot, "all-projects");
  rmrf(runDir);
  ensureDir(runDir);
  const fixtureRuntimes = [];
  let baseDate = null;
  for (const name of fixtureNames) {
    const { runtime } = loadFixture(name);
    baseDate ??= runtime.runtime.baseDate;
    if (runtime.runtime.baseDate !== baseDate) {
      die(
        "heterogeneous baseDate across fixtures — rerun `npm run fixtures` in one single pass",
      );
    }
    fixtureRuntimes.push({ name, runtime });
  }
  const configured = fixtureRuntimes.flatMap(
    ({ name, runtime }) => runtime.projects,
  );
  log(`▶ all-projects — legacy start (${configured.length} projects)`);
  const legacyConfigured = [];
  for (const { runtime, name } of fixtureRuntimes) {
    for (const p of runtime.projects) {
      legacyConfigured.push({ ...p, path: path.join(FIXTURES_DIR, name) });
    }
  }
  const legacy = await startLegacy({
    projects: legacyConfigured,
    runDir,
    port: LEGACY_PORT,
    log,
  });
  try {
    const projects = await legacyProjects(
      legacy.baseUrl,
      legacyConfigured.map((p) => p.name),
    );
    const ctx = { baseDate, fixturesRoot: FIXTURES_DIR };
    for (const w of windows) {
      const responses = await captureWindow(legacy.baseUrl, projects, w, ctx);
      const golden = {
        meta: {
          fixture: "all-projects",
          window: w,
          capturedAt: new Date().toISOString(),
          baseDate,
          fixtures: fixtureNames,
          projects: projects.map((p) => ({ name: p.name, legacyId: p.id })),
          legacy: {
            // normalized local path — the repository is meant to become public
            source: "{{LEGACY_APP}}",
            launch: LEGACY_APP ? "LEGACY_APP (custom)" : "vite-dev (copie sandbox)",
            port: LEGACY_PORT,
          },
        },
        responses,
      };
      const file = goldenPath("all-projects", w, local, outDir);
      fs.writeFileSync(file, JSON.stringify(golden, null, 2) + "\n");
      log(`  ✓ ${path.relative(process.cwd(), file)}`);
    }
  } finally {
    await legacy.stop();
    rmrf(runDir);
  }
}

function legacyRepoStatus() {
  return runChecked(
    "git",
    ["-C", LEGACY_APP_DIR, "status", "--porcelain"],
    { encoding: "utf8" },
  ).stdout;
}

// --- main -------------------------------------------------------------------
const args = parseArgs();
const allNames = fs
  .readdirSync(FIXTURES_DIR)
  .filter((d) => fs.existsSync(path.join(FIXTURES_DIR, d, "manifest.json")))
  .filter((d) => fs.existsSync(path.join(MANIFESTS_DIR, `${d}.json`)))
  .sort();

const selected = args.fixtures ?? allNames;
const unknown = selected.filter((n) => !allNames.includes(n));
if (unknown.length > 0) {
  die(`fixtures inconnues: ${unknown.join(", ")} (connues: ${allNames.join(", ")})`);
}

const runRoot = fs.mkdtempSync("/tmp/opencode/parity-golden-");
const statusBefore = LEGACY_APP_DIR ? legacyRepoStatus() : null;
log(
  LEGACY_APP_DIR
    ? `legacy git state before capture: ${statusBefore ? "DIRTY (user work present)" : "clean"}`
    : "legacy git state unchecked (LEGACY_APP_DIR missing, custom command)",
);
if (statusBefore) {
  log(statusBefore);
}

requireLegacyApp();
ensureDir(args.outDir);
try {
  for (const name of selected) {
    await captureOne(name, args.windows, args.local, runRoot, args.outDir);
  }
  if (!args.fixtures && !args.local) {
    await captureCombined(selected, args.windows, args.local, runRoot, args.outDir);
  }
} finally {
  if (LEGACY_APP_DIR) {
    const statusAfter = legacyRepoStatus();
    if (statusAfter !== statusBefore) {
      log("⚠️  the legacy repository was MODIFIED during the capture:");
      log(statusAfter);
      if (!statusBefore) {
        // clean before → only our modifications are present: restore
        log("restoring the modified files (git restore)...");
        runChecked("git", ["-C", LEGACY_APP_DIR, "restore", "."]);
        const after = legacyRepoStatus();
        if (after) {
          die(`incomplete restoration — residual state:\n${after}`, 1);
        }
        log("✓ legacy repository restored (to be reported)");
      } else {
        die(
          "the legacy repository was DIRTY before the capture (user work) — no automatic restoration, fix by hand",
          1,
        );
      }
    } else {
      log(`✓ legacy git state unchanged (before = after)`);
    }
  }
  rmrf(runRoot);
}
log(`golden done (baseDate=${todayInParis()})`);
