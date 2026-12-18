// SPEC-002 — common helpers of the parity harness.
// No npm dependency: node stdlib only.

import { spawn, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

export const PARITY_DIR = path.resolve(
  path.dirname(fileURLToPath(import.meta.url)),
  "..",
);
export const REPO_ROOT = path.resolve(PARITY_DIR, "..", "..");
export const FIXTURES_DIR = path.join(PARITY_DIR, ".fixtures");
export const GOLDEN_DIR = path.join(PARITY_DIR, "golden");
export const MANIFESTS_DIR = path.join(PARITY_DIR, "fixtures");
export const EXPECTED_DIFF_PATH = path.join(PARITY_DIR, "expected-diff.json");

/** Apps. */
/** Repository of the old app — provided via the environment, never hardcoded. */
export const LEGACY_APP_DIR = process.env.LEGACY_APP_DIR ?? "";
/** Custom legacy command (spec: LEGACY_APP), {port} substituted. */
export const LEGACY_APP = process.env.LEGACY_APP ?? "";
export const LEGACY_PORT = parseInt(process.env.LEGACY_PORT ?? "8310", 10);
export const NEXUS_PORT = parseInt(process.env.NEXUS_PORT ?? "8311", 10);
export const NEXUS_BIN = process.env.NEXUS_BIN ?? "target/release/nexus";

/** Fails legibly when the old app cannot be located. */
export function requireLegacyApp() {
  if (!LEGACY_APP && !LEGACY_APP_DIR) {
    die(
      "LEGACY_APP_DIR (path of the legacy repository) or LEGACY_APP (command) required — see tests/parity/README.md",
      1,
    );
  }
}

/** Captured windows (SPEC-002 mission: 1, 7, 30, all). */
export const WINDOWS = ["1", "7", "30", "all"];

/** Value of the `days` parameter sent to the endpoints for each window. */
export function daysParam(window) {
  return window === "all" ? "Infinity" : window;
}

export const TZ = "Europe/Paris";

/** Frozen authors of the fixtures (deterministic hashes). */
export const AUTHORS = {
  ada: { name: "Ada Lovelace", email: "ada@example.com" },
  grace: { name: "Grace Hopper", email: "grace@example.com" },
};

/** Today's date (YYYY-MM-DD) in the snapshots' timezone (Europe/Paris). */
export function todayInParis(now = new Date()) {
  return new Intl.DateTimeFormat("en-CA", {
    timeZone: TZ,
    year: "numeric",
    month: "2-digit",
    day: "2-digit",
  }).format(now);
}

/** UTC offset of a calendar date in Europe/Paris, e.g. "+01:00". */
export function parisOffset(dateStr) {
  const parts = new Intl.DateTimeFormat("en-CA", {
    timeZone: TZ,
    year: "numeric",
    month: "2-digit",
    day: "2-digit",
    hour: "2-digit",
    minute: "2-digit",
    timeZoneName: "longOffset",
    hourCycle: "h23",
  }).formatToParts(new Date(`${dateStr}T12:00:00Z`));
  const raw =
    parts.find((p) => p.type === "timeZoneName")?.value ?? "GMT+00:00";
  return raw.replace(/^GMT/, "") || "+00:00";
}

/** Calendar day + n days (UTC arithmetic). */
export function addDays(dateStr, days) {
  return new Date(Date.parse(`${dateStr}T00:00:00Z`) + days * 86400000)
    .toISOString()
    .slice(0, 10);
}

/** Number of whole days between two calendar dates (b - a). */
export function daysBetween(a, b) {
  return Math.round(
    (Date.parse(`${b}T00:00:00Z`) - Date.parse(`${a}T00:00:00Z`)) / 86400000,
  );
}

/** Full ISO 8601 instant (with the Paris offset) for a day + local time. */
export function isoAt(dateStr, time) {
  return `${dateStr}T${time}${parisOffset(dateStr)}`;
}

/** Reproducible git environment (no global config, no GPG). */
export function gitEnv() {
  return {
    PATH: process.env.PATH,
    HOME: process.env.HOME,
    GIT_CONFIG_NOSYSTEM: "1",
    LC_ALL: "C",
    GIT_TERMINAL_PROMPT: "0",
  };
}

const GIT_IDENTITY = [
  "-c", "user.name=Parity Bot",
  "-c", "user.email=parity@fixture.local",
  "-c", "commit.gpgsign=false",
  "-c", "core.autocrlf=false",
  "-c", "gc.auto=0",
];

/** Synchronous git; throws when exit != 0. */
export function git(args, cwd, opts = {}) {
  const res = spawnSync("git", [...GIT_IDENTITY, ...args], {
    cwd,
    env: { ...gitEnv(), ...opts.env },
    encoding: "utf8",
    maxBuffer: 64 * 1024 * 1024,
  });
  if (res.status !== 0) {
    throw new Error(
      `git ${args.join(" ")} failed (code ${res.status}) in ${cwd}\n${res.stderr}`,
    );
  }
  return res.stdout;
}

/** Runs a command, throws when exit != 0. */
export function runChecked(cmd, args, opts = {}) {
  const res = spawnSync(cmd, args, {
    encoding: "utf8",
    maxBuffer: 64 * 1024 * 1024,
    ...opts,
  });
  if (res.status !== 0) {
    throw new Error(
      `${cmd} ${args.join(" ")} failed (code ${res.status})\n${res.stderr ?? res.stdout}`,
    );
  }
  return res;
}

/** Detached long-lived process (own process group, reliable kill). */
export function spawnDetached(cmd, args, opts = {}) {
  const child = spawn(cmd, args, {
    detached: true,
    stdio: opts.stdio ?? ["ignore", "pipe", "pipe"],
    ...opts,
  });
  const killTree = (signal = "SIGTERM") => {
    try {
      process.kill(-child.pid, signal);
    } catch {
      try {
        child.kill(signal);
      } catch {
        /* already dead */
      }
    }
  };
  return { child, killTree };
}

export function rmrf(p) {
  fs.rmSync(p, { recursive: true, force: true });
}

export function ensureDir(p) {
  fs.mkdirSync(p, { recursive: true });
}

/** Harness log, prefixed, on stderr so no JSON output gets polluted. */
export function log(msg) {
  process.stderr.write(`[parity] ${msg}\n`);
}

export function die(msg, code = 1) {
  process.stderr.write(`[parity] ERREUR: ${msg}\n`);
  process.exit(code);
}

/** sleep unusable in top-level await inside spawnSync — fetch helpers. */
export async function fetchJson(url, timeoutMs = 10000) {
  const ctrl = new AbortController();
  const timer = setTimeout(() => ctrl.abort(), timeoutMs);
  try {
    const res = await fetch(url, { signal: ctrl.signal });
    const text = await res.text();
    let body = null;
    try {
      body = JSON.parse(text);
    } catch {
      body = text;
    }
    return { status: res.status, body };
  } finally {
    clearTimeout(timer);
  }
}

/** Stable JSON (sorted keys) for hashing the manifests. */
export function stableStringify(value) {
  if (value === null || typeof value !== "object") return JSON.stringify(value);
  if (Array.isArray(value)) {
    return `[${value.map(stableStringify).join(",")}]`;
  }
  const keys = Object.keys(value).sort();
  return `{${keys.map((k) => `${JSON.stringify(k)}:${stableStringify(value[k])}`).join(",")}}`;
}

export function sha256(text) {
  return createHash("sha256").update(text).digest("hex");
}
