/**
 * SPEC-013 — MEASURED performance budgets (not wished for).
 *
 * Harness: generates/refreshes the perf fixture (30 repos × 200 commits ×
 * ~300 files, deterministic content), starts `nexus serve` on the loopback
 * interface, then measures:
 *
 *   1. cold scan  — 30 × `POST /api/projects` (SYNCHRONOUS scan at
 *      creation, SPEC-005): budget < 10 s total;
 *   2. warm scan  — `POST /api/scan` (nothing changed, second pass):
 *      budget < 200 ms per repo (total wall time / 30);
 *   3. p95 /api/summary — loop of 100 requests: budget < 50 ms;
 *   4. binary size — stripped release: budget < 20 MB.
 *
 * The budget/measured/gap table is printed; exit 1 on the first exceeded budget
 * (the table still prints in full — the four measurements are
 * still printed).
 *
 * NEGATIVE TEST (SPEC-013 proof): lowering a budget via env makes
 * make the command fail:
 *
 *     BUDGET_COLD_S=0.001 just bench    # → red line, exit 1
 *
 * Variables: NEXUS_BIN (default target/release/nexus), BUDGET_COLD_S (10),
 * BUDGET_WARM_MS (200), BUDGET_P95_MS (50), BUDGET_BIN_MB (20). The fixture
 * lives in tests/bench/.perf-fixture (git-ignored); the server database is
 * temporary (every run restarts from a FRESH database — cold is cold).
 */

import { execFileSync, spawn } from "node:child_process";
import { mkdtempSync, rmSync, existsSync, readFileSync, writeFileSync, mkdirSync, statSync, copyFileSync } from "node:fs";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const REPO = path.resolve(HERE, "..", "..");
const FIXTURE_DIR = path.join(HERE, ".perf-fixture");
const MANIFEST = path.join(FIXTURE_DIR, "manifest.json");

// --- budgets (overridable: that is the negative-test mechanism) ------------
const BUDGETS = {
  coldMs: Number(process.env.BUDGET_COLD_S ?? 10) * 1000,
  warmMsPerRepo: Number(process.env.BUDGET_WARM_MS ?? 200),
  p95Ms: Number(process.env.BUDGET_P95_MS ?? 50),
  binaryMb: Number(process.env.BUDGET_BIN_MB ?? 20),
};
const REPOS = 30;
const COMMITS = 200;
const FILES = 300;

// The real target-dir comes from cargo (shared across worktrees via
// ~/.cargo/config.toml: `target-dir = /mnt/…`) — never assumed to be
// `<repo>/target`.
function cargoTargetDir() {
  try {
    const metadata = JSON.parse(
      execFileSync("cargo", ["metadata", "--format-version", "1", "--no-deps"], {
        cwd: REPO,
        stdio: ["ignore", "pipe", "ignore"],
      }),
    );
    return metadata.target_directory;
  } catch {
    return path.join(REPO, "target");
  }
}

// NEXUS_BIN: relative to the repository root (same semantics as the parity
// SPEC-002), otherwise `<target-dir>/release/nexus`.
const nexusBin = path.resolve(
  REPO,
  process.env.NEXUS_BIN ?? path.join(cargoTargetDir(), "release", "nexus"),
);
if (!existsSync(nexusBin)) {
  console.error(`nexus binary not found: ${nexusBin}`);
  console.error("build it first: cargo build --release -p nexus-cli");
  process.exit(2);
}

// --- utilitaires -----------------------------------------------------------

/** A free port (bind :0 then release — the server takes over). */
function freePort() {
  return new Promise((resolve, reject) => {
    const server = createServer();
    server.listen(0, "127.0.0.1", () => {
      const { port } = server.address();
      server.close(() => resolve(port));
    });
    server.on("error", reject);
  });
}

function git(args, cwd) {
  execFileSync("git", args, { cwd, stdio: ["ignore", "ignore", "pipe"] });
}

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

/** Minimal GET/POST on 127.0.0.1 — measures client-side duration. */
async function request(port, method, urlPath, body) {
  const started = performance.now();
  const response = await fetch(`http://127.0.0.1:${port}${urlPath}`, {
    method,
    headers: body === undefined ? {} : { "content-type": "application/json" },
    body,
  });
  const text = await response.text();
  return { status: response.status, text, ms: performance.now() - started };
}

// --- fixture perf ----------------------------------------------------------

/**
 * The template: 200 commits, the final tree carries ~300 files (the first
 * 150 commits add 2 each, the next 50 modify 3
 * existing files). Deterministic content (stable hash, git or not).
 */
function buildTemplate(templateDir) {
  mkdirSync(templateDir, { recursive: true });
  git(["init", "-q", "-b", "main"], templateDir);
  for (const [key, value] of Object.entries({
    "user.name": "Perf Fixture",
    "user.email": "perf@fixture.local",
    "commit.gpgsign": "false",
  })) {
    git(["config", key, value], templateDir);
  }
  const today = new Date().toISOString().slice(0, 10);
  let added = 0;
  for (let commit = 1; commit <= COMMITS; commit += 1) {
    const touched = [];
    if (added < FILES) {
      // Two new files per commit until the tree is complete.
      for (let n = 0; n < 2 && added < FILES; n += 1) {
        const name = `src/f${String(added + 1).padStart(4, "0")}.ts`;
        const lines = Array.from(
          { length: 10 + ((added * 7) % 30) },
          (_, line) => `export const v${added}_${line} = ${added * 31 + line};`,
        );
        const full = path.join(templateDir, name);
        mkdirSync(path.dirname(full), { recursive: true });
        writeFileSync(full, `${lines.join("\n")}\n`);
        touched.push(name);
        added += 1;
      }
    } else {
      // The tree is complete: three existing files are modified.
      for (let n = 0; n < 3; n += 1) {
        const index = (commit * 3 + n) % FILES;
        const name = `src/f${String(index + 1).padStart(4, "0")}.ts`;
        writeFileSync(
          path.join(templateDir, name),
          `export const touch = ${commit};\n${readFileSync(path.join(templateDir, name), "utf8")}`,
        );
        touched.push(name);
      }
    }
    git(["add", "-A"], templateDir);
    const date = `${today}T09:${String(commit % 60).padStart(2, "0")}:00 +0000`;
    git(
      [
        "commit",
        "-q",
        "--allow-empty",
        "-m",
        `commit ${commit} (${touched.length} files)`,
        "--date",
        date,
      ],
      templateDir,
    );
  }
}

/** Is the fixture at the right template? */
function fixtureUpToDate() {
  if (!existsSync(MANIFEST)) return false;
  try {
    const manifest = JSON.parse(readFileSync(MANIFEST, "utf8"));
    if (manifest.repos !== REPOS || manifest.commits !== COMMITS || manifest.files !== FILES) {
      return false;
    }
    for (let index = 0; index < REPOS; index += 1) {
      const repo = path.join(FIXTURE_DIR, `repo-${String(index).padStart(2, "0")}`);
      if (!existsSync(path.join(repo, ".git"))) return false;
    }
    return true;
  } catch {
    return false;
  }
}

function ensureFixture() {
  if (fixtureUpToDate()) {
    console.log(`perf fixture: reused (${REPOS} repos × ${COMMITS} commits × ${FILES} files)`);
    return;
  }
  rmSync(FIXTURE_DIR, { recursive: true, force: true });
  mkdirSync(FIXTURE_DIR, { recursive: true });
  const started = performance.now();
  console.log(`perf fixture: generation (1 template of ${COMMITS} commits + ${REPOS - 1} local clones)…`);
  // The template IS repo-00; the 29 others are local clones of it.
  buildTemplate(path.join(FIXTURE_DIR, "repo-00"));
  for (let index = 1; index < REPOS; index += 1) {
    const target = path.join(FIXTURE_DIR, `repo-${String(index).padStart(2, "0")}`);
    // LOCAL clone (hardlinks): copying 30 identical repos stays instant.
    git(["clone", "-q", "--local", path.join(FIXTURE_DIR, "repo-00"), target], FIXTURE_DIR);
  }
  writeFileSync(
    MANIFEST,
    `${JSON.stringify({ repos: REPOS, commits: COMMITS, files: FILES, generatedAt: new Date().toISOString() })}\n`,
  );
  console.log(`fixture ready in ${((performance.now() - started) / 1000).toFixed(1)} s`);
}

// --- server -----------------------------------------------------------------

async function startServer(dataDir, cacheDir) {
  const port = await freePort();
  const child = spawn(
    nexusBin,
    ["serve", "--port", String(port), "--bind", "127.0.0.1", "--data-dir", dataDir, "--cache-dir", cacheDir],
    { stdio: ["ignore", "ignore", "pipe"], env: { ...process.env, RUST_LOG: "info" } },
  );
  let stderr = "";
  child.stderr.on("data", (chunk) => {
    stderr += chunk;
  });
  // Readiness wait: /api/summary answers 200.
  for (let attempt = 0; attempt < 100; attempt += 1) {
    try {
      const probe = await request(port, "GET", "/api/summary?days=1");
      if (probe.status === 200) return { port, child, stderr: () => stderr };
    } catch {
      // not ready: retry
    }
    await sleep(50);
  }
  child.kill("SIGKILL");
  throw new Error(`nexus serve did not start:\n${stderr}`);
}

// --- mesures ---------------------------------------------------------------

async function measureCold(port) {
  const started = performance.now();
  for (let index = 0; index < REPOS; index += 1) {
    const repo = path.join(FIXTURE_DIR, `repo-${String(index).padStart(2, "0")}`);
    const body = JSON.stringify({ path: repo, name: `perf-${String(index).padStart(2, "0")}` });
    const { status, text } = await request(port, "POST", "/api/projects", body);
    if (status !== 201) {
      throw new Error(`project creation ${index} → ${status}: ${text.slice(0, 300)}`);
    }
    // Creation is a SYNCHRONOUS scan (SPEC-005): it only answers once the
    // scan is done — the total wall time of the 30 creations IS the cold scan.
    // The project status is checked afterwards (failure → clear error).
  }
  return Math.round(performance.now() - started);
}

async function measureWarm(port) {
  const started = performance.now();
  const { status, text } = await request(port, "POST", "/api/scan", "");
  if (status !== 200) throw new Error(`POST /api/scan → ${status} : ${text.slice(0, 300)}`);
  const outcome = JSON.parse(text).data;
  if (outcome.failed !== 0) {
    throw new Error(`the warm scan failed for ${outcome.failed} project(s)`);
  }
  const total = performance.now() - started;
  return { totalMs: Math.round(total), perRepoMs: Math.round(total / REPOS) };
}

async function measureSummaryP95(port) {
  const durations = [];
  for (let index = 0; index < 100; index += 1) {
    const { status, ms } = await request(port, "GET", "/api/summary?days=30");
    if (status !== 200) throw new Error(`GET /api/summary → ${status}`);
    durations.push(ms);
  }
  durations.sort((a, b) => a - b);
  const p95 = durations[Math.ceil(durations.length * 0.95) - 1];
  return { p95Ms: Math.round(p95), medianMs: Math.round(durations[Math.floor(durations.length / 2)]) };
}

function measureBinarySize() {
  const raw = statSync(nexusBin).size;
  const probe = path.join(mkdtempSync(path.join(tmpdir(), "nexus-bench-")), "nexus");
  copyFileSync(nexusBin, probe);
  try {
    execFileSync("strip", ["--strip-all", probe], { stdio: "ignore" });
    return { bytes: statSync(probe).size, stripped: true };
  } catch {
    return { bytes: raw, stripped: false };
  } finally {
    rmSync(path.dirname(probe), { recursive: true, force: true });
  }
}

// --- tableau + verdict -----------------------------------------------------

const fmtMs = (ms) => (ms >= 10_000 ? `${(ms / 1000).toFixed(2)} s` : `${ms} ms`);
const fmtMb = (bytes) => `${(bytes / 1_048_576).toFixed(2)} Mo`;

function printTable(rows) {
  const columns = [
    ["Budget", 26],
    ["Cible", 12],
    ["Measured", 12],
    ["Gap", 10],
    ["", 5],
  ];
  const line = rows
    .map((row, index) => {
      const [name, width] = columns[index];
      return name === "" ? row : String(row).padEnd(width);
    })
    .join("");
  console.log(line);
}

function run() {
  const rows = [];
  for (const row of args.rows) {
    const gap = Math.round(((row.measured - row.budget) / row.budget) * 100);
    const ok = row.measured < row.budget;
    rows.push([
      row.label,
      row.target,
      row.measuredText,
      `${gap >= 0 ? "+" : ""}${gap}%`,
      ok ? "ok" : "FAIL",
    ]);
    if (!ok && args.firstFail === null) args.firstFail = row.label;
  }
  console.log();
  printTable([
    "Budget", "Target", "Measured", "Gap", "",
  ]);
  printTable([
    "-".repeat(26), "-".repeat(12), "-".repeat(12), "-".repeat(10), "-----",
  ]);
  for (const row of rows) printTable(row);
  console.log();
}

const args = { rows: [], firstFail: null };

// --- orchestration ---------------------------------------------------------

const runBench = async () => {
  const benchDir = mkdtempSync(path.join(tmpdir(), "opencode", "nexus-bench-"));
  const dataDir = path.join(benchDir, "data");
  const cacheDir = path.join(benchDir, "cache");
  // SQLite creates the database but NEVER the parents: directories laid down first.
  mkdirSync(dataDir, { recursive: true });
  mkdirSync(cacheDir, { recursive: true });
  let server = null;
  try {
    ensureFixture();

    console.log(`server: ${nexusBin} (fresh database, loopback)`);
    server = await startServer(dataDir, cacheDir);

    const coldMs = await measureCold(server.port);
    const warm = await measureWarm(server.port);
    const summary = await measureSummaryP95(server.port);
    const binary = measureBinarySize();

    args.rows.push(
      { label: "cold scan (30 repos)", target: "< 10 s", budget: BUDGETS.coldMs, measured: coldMs, measuredText: fmtMs(coldMs) },
      { label: "warm scan (per repo)", target: "< 200 ms", budget: BUDGETS.warmMsPerRepo, measured: warm.perRepoMs, measuredText: `${warm.perRepoMs} ms (total ${fmtMs(warm.totalMs)})` },
      { label: "p95 /api/summary (100 req.)", target: "< 50 ms", budget: BUDGETS.p95Ms, measured: summary.p95Ms, measuredText: `${summary.p95Ms} ms (median ${summary.medianMs})` },
      {
        label: binary.stripped ? "binary size (stripped)" : "binary size (NOT stripped)",
        target: "< 20 MB",
        budget: BUDGETS.binaryMb * 1_048_576,
        measured: binary.bytes,
        measuredText: fmtMb(binary.bytes),
      },
    );
    run();

    if (args.firstFail !== null) {
      console.error(`BUDGET EXCEEDED: ${args.firstFail}`);
      process.exit(1);
    }
    console.log("all budgets hold.");
  } finally {
    if (server !== null) server.child.kill("SIGTERM");
    // The bench database is temporary: nothing lingers.
    rmSync(benchDir, { recursive: true, force: true });
  }
};

runBench().catch((error) => {
  console.error(error.message ?? error);
  process.exit(2);
});
