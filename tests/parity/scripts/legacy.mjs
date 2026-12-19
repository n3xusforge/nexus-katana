#!/usr/bin/env node
// SPEC-002 — launcher of the old Deno app (path provided by
// `LEGACY_APP_DIR`, never hardcoded).
//
// Strict sandboxing:
//  - the app runs on a COPY of its repository inside a temporary folder
//    (real .env, .git, data/, _fresh/, node_modules excluded) → never the
//    user's .env, never a write into their repository;
//  - node_modules is copied (symlinks preserved) so the vite caches
//    get written into the copy, not into the original repository;
//  - launched in dev mode (vite): the current SOURCE is authoritative, not
//    the _fresh/ bundle (stale: built on July 31, without the D1 refactor);
//  - env fully provided by the harness (PROJECT_n, PORT, DB_PATH, MODE,
//    SNAPSHOT_TIMEZONE, notifications and sync off).
//
// LEGACY_APP (optional): custom command, {port} substituted, launched
// via sh -c inside the sandboxed copy.

import fs from "node:fs";
import path from "node:path";
import {
  LEGACY_APP,
  LEGACY_APP_DIR,
  ensureDir,
  fetchJson,
  log,
  requireLegacyApp,
  runChecked,
  spawnDetached,
} from "./common.mjs";

export { LEGACY_APP_DIR };

/**
 * Sandboxed copy of the legacy repository (tar with symlinks preserved).
 * @returns {string} path of the copy
 */
function prepareSandboxCopy(runDir) {
  const copyDir = path.join(runDir, "app");
  ensureDir(copyDir);
  const t0 = Date.now();
  runChecked("bash", [
    "-c",
    [
      `tar -cf -`,
      "--exclude=./.env",
      "--exclude=./.env.bak-*",
      "--exclude=./.git",
      "--exclude=./data",
      "--exclude=./_fresh",
      "--exclude=./.openchamber",
      "--exclude=./opencode.jsonc",
      "--exclude=./.config",
      `-C ${JSON.stringify(LEGACY_APP_DIR)} .`,
      `| tar -xf - -C ${JSON.stringify(copyDir)}`,
    ].join(" "),
  ]);
  log(`sandbox copy ready (${((Date.now() - t0) / 1000).toFixed(1)}s)`);
  return copyDir;
}

/**
 * Starts the legacy app for a list of projects.
 * @param {object} opts
 * @param {Array<{path:string,name:string,blacklist?:string[],tests?:string[],roadmapPath?:string|null}>} opts.projects
 * @param {string} opts.runDir temporary folder (DB, copy, logs)
 * @param {number} opts.port
 * @param {object} opts.envOverride env git/PATH
 * @param {(m:string)=>void} [opts.log]
 * @param {string} [opts.fixturesRoot] fixtures root (for normalization)
 */
export async function startLegacy(opts) {
  const { projects, runDir, port } = opts;
  const out = opts.log ?? log;
  const dbPath = path.join(runDir, "reporter.db");

  requireLegacyApp();

  // free port? (legible failure rather than a fake start)
  try {
    const probe = await fetch(`http://127.0.0.1:${port}/api/summary`, {
      signal: AbortSignal.timeout(1500),
    });
    if (probe.status === 200) {
      throw new Error(
        `port ${port} is already taken by a server that answers — pick another LEGACY_PORT`,
      );
    }
  } catch (e) {
    if (e instanceof Error && e.message.startsWith("port")) throw e;
    /* connection refused = free port ✓ */
  }

  const copyDir = prepareSandboxCopy(runDir);

  const env = {
    PATH: process.env.PATH,
    HOME: process.env.HOME,
    NO_COLOR: "1",
    DENO_NO_UPDATE_CHECK: "1",
    MODE: "local",
    PORT: String(port),
    DB_PATH: dbPath,
    SNAPSHOT_TIMEZONE: "Europe/Paris",
    NOTIFICATIONS_ENABLED: "false",
    SYNC_TARGET: "",
    RC_URL: "",
    RC_USER_ID: "",
    RC_TOKEN: "",
  };
  projects.forEach((p, i) => {
    const n = i + 1;
    // PROJECT_n format: "/path,Displayed name,path/to/custom/roadmap"
    const parts = [p.path, p.name];
    if (p.roadmapPath) parts.push(p.roadmapPath);
    env[`PROJECT_${n}`] = parts.join(",");
    const bl = (p.blacklist ?? []).join(",");
    if (bl) env[`PROJECT_${n}_BLACKLIST`] = bl;
    const tp = (p.tests ?? []).join(",");
    if (tp) env[`PROJECT_${n}_TESTS`] = tp;
  });

  // trace of the sandboxed env (no secrets) for debugging
  const envTrace = Object.fromEntries(
    Object.entries(env).filter(([k]) => k !== "PATH" && k !== "HOME"),
  );
  fs.writeFileSync(
    path.join(runDir, "sandbox-env.json"),
    JSON.stringify(envTrace, null, 2) + "\n",
  );

  let child, killTree;
  if (LEGACY_APP) {
    const cmd = LEGACY_APP.replaceAll("{port}", String(port));
    ({ child, killTree } = spawnDetached("bash", ["-c", cmd], {
      cwd: copyDir,
      env,
      stdio: ["ignore", "pipe", "pipe"],
    }));
  } else {
    ({ child, killTree } = spawnDetached(
      "deno",
      ["run", "-A", "npm:vite", "--port", String(port), "--strictPort"],
      { cwd: copyDir, env, stdio: ["ignore", "pipe", "pipe"] },
    ));
  }

  const logStream = fs.createWriteStream(path.join(runDir, "server.log"));
  child.stdout?.pipe(logStream);
  child.stderr?.pipe(logStream);

  const baseUrl = `http://127.0.0.1:${port}`;

  // checks that OUR process is the one answering (not a third-party server)
  const isOurs = async () => {
    if (child.exitCode !== null) return false;
    try {
      const { status } = await fetchJson(`${baseUrl}/api/summary?days=1`, 3000);
      return status === 200;
    } catch {
      return false;
    }
  };

  const deadline = Date.now() + 120000;
  // 1) the server answers — and it is our child that listens
  for (;;) {
    if (child.exitCode !== null) {
      throw new Error(
        `legacy: dead process (code ${child.exitCode}) — port ${port} already taken? see ${runDir}/server.log`,
      );
    }
    if (await isOurs()) break;
    if (Date.now() > deadline) {
      killTree("SIGKILL");
      const logFile = path.join(runDir, "server.log");
      const tail = fs.existsSync(logFile)
        ? fs.readFileSync(logFile, "utf8").split("\n").slice(-20).join("\n")
        : "(server.log vide)";
      throw new Error(
        `legacy: start timeout — port ${port}, see ${logFile}\n--- server.log (last 20 lines) ---\n${tail}`,
      );
    }
    await new Promise((r) => setTimeout(r, 500));
  }
  out(`legacy started on ${baseUrl} (pid ${child.pid})`);

  // identity: the summary must reflect OUR projects (avoids capturing a
  // third-party server lingering on the port)
  {
    const { body } = await fetchJson(`${baseUrl}/api/summary?days=1`, 10000);
    const got = new Set((body?.data?.projects ?? []).map((p) => p.name));
    const missing = projects.filter((p) => !got.has(p.name));
    if (missing.length > 0) {
      killTree("SIGKILL");
      throw new Error(
        `legacy: projects missing from /api/summary: ${missing.map((p) => p.name).join(", ")} — third-party server on port ${port} or config ignored`,
      );
    }
  }

  // 2) the backfill (floating promise at startup) is finished
  for (;;) {
    try {
      const { status, body } = await fetchJson(
        `${baseUrl}/api/backfill/status`,
        3000,
      );
      if (
        status === 200 &&
        body?.data?.completed === true &&
        body?.data?.running === false
      ) {
        out(`legacy backfill finished (${body.data.completedProjects}/${body.data.totalProjects})`);
        break;
      }
    } catch {
      /* retry */
    }
    if (Date.now() > deadline) {
      killTree("SIGKILL");
      throw new Error("legacy: timeout waiting for the backfill");
    }
    await new Promise((r) => setTimeout(r, 500));
  }

  return {
    baseUrl,
    pid: child.pid,
    dbPath,
    copyDir,
    stop: async () => {
      killTree("SIGTERM");
      for (let i = 0; i < 50 && child.exitCode === null; i++) {
        await new Promise((r) => setTimeout(r, 100));
      }
      if (child.exitCode === null) killTree("SIGKILL");
      await new Promise((r) => setTimeout(r, 200));
      logStream.end();
    },
  };
}

export { prepareSandboxCopy };
