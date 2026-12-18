#!/usr/bin/env node
// SPEC-060 — leak gate: scan the TRACKED tree for forbidden identity
// patterns (pre-OSS org/account names, real machine paths).
//
// The pattern list lives OUTSIDE git, in `.dev/scan/patterns.txt`
// (git-ignored, same rule as `.dev/pii.motifs`): this versioned script
// must never contain — nor publish — the names it forbids. One line =
// one POSIX ERE (case-insensitive), `#` comments allowed. Documented
// exemptions live in `.dev/scan/allowlist.txt`, one entry per line:
//   [<path-glob> :: ]<JavaScript regex source>
// A hit is exempt when its file matches the glob (when present) AND its
// line matches the regex. `#` comments allowed there too.
//
// Without the pattern list the gate is INACTIVE (warning, exit 0):
// public contributors don't have the private list, so `just ci` stays
// green on a fresh public clone.
//
// Exit codes: 0 clean (or skipped), 1 leak found, 2 tooling error.
import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import path from "node:path";
import process from "node:process";

const root = (() => {
  const r = spawnSync("git", ["rev-parse", "--show-toplevel"], {
    encoding: "utf8",
  });
  if (r.status !== 0) {
    console.error("leak: not inside a git repository");
    process.exit(2);
  }
  return r.stdout.trim();
})();

const lines = (p) => {
  try {
    return readFileSync(p, "utf8")
      .replaceAll("\r\n", "\n")
      .split("\n")
      .map((l) => l.trim());
  } catch {
    return null; // file absent — caller decides whether that is fatal
  }
};

const nonComment = (l) => l.length > 0 && !l.startsWith("#");

const patterns = lines(path.join(root, ".dev/scan/patterns.txt"));
if (patterns === null) {
  console.warn(
    "leak: no pattern list — create .dev/scan/patterns.txt (one ERE per line, outside git); skipping",
  );
  process.exit(0);
}
const motifs = patterns.filter(nonComment);
if (motifs.length === 0) {
  console.warn("leak: empty patterns — gate inactive");
  process.exit(0);
}

// `<glob> :: <regex>` — glob optional (`:: <regex>` = any path);
// `*` in the glob matches anything incl. `/`.
const allowlist = (lines(path.join(root, ".dev/scan/allowlist.txt")) ?? [])
  .filter(nonComment)
  .map((l, i) => {
    let glob = null;
    let source = l;
    if (source.startsWith(":: ")) {
      source = source.slice(3);
    } else {
      const sep = source.indexOf(" :: ");
      if (sep !== -1) {
        glob = source.slice(0, sep);
        source = source.slice(sep + 4);
      }
    }
    let re;
    try {
      re = new RegExp(source, "i");
    } catch (e) {
      console.error(
        `leak: invalid allowlist regex (line ${i + 1}): ${e.message}`,
      );
      process.exit(2);
    }
    const globRe =
      glob === null
        ? null
        : new RegExp(
            `^${glob.replaceAll(/[.*+?^${}()|[\]\\]/g, "\\$&").replaceAll("\\*", ".*")}$`,
          );
    return { globRe, re };
  });

const exempt = (file, text) =>
  allowlist.some((a) => (!a.globRe || a.globRe.test(file)) && a.re.test(text));

let hits = 0;
let allowed = 0;
for (const motif of motifs) {
  const r = spawnSync(
    "git",
    ["grep", "-In", "-i", "-E", "-e", motif, "--", "."],
    { cwd: root, encoding: "utf8", maxBuffer: 64 * 1024 * 1024 },
  );
  if (r.status > 1) {
    console.error(`leak: git grep failed (exit ${r.status})\n${r.stderr}`);
    process.exit(2);
  }
  for (const l of r.stdout.split("\n")) {
    if (!l) continue;
    const c1 = l.indexOf(":");
    const c2 = l.indexOf(":", c1 + 1);
    const file = l.slice(0, c1);
    const line = l.slice(c1 + 1, c2);
    const text = l.slice(c2 + 1);
    if (exempt(file, text)) {
      allowed += 1;
      continue;
    }
    if (hits === 0) console.error("leak: forbidden pattern in tracked files — STOP");
    console.error(`leak: ${file}:${line}: ${text.trim()}`);
    hits += 1;
  }
}

if (hits > 0) {
  console.error(
    `leak: ${hits} hit(s) — neutralize them (SPEC-060); documented exemptions go to .dev/scan/allowlist.txt`,
  );
  process.exit(1);
}
console.log(
  `leak: ${motifs.length} pattern(s) scanned, 0 hit (${allowed} allowlisted line(s))`,
);
