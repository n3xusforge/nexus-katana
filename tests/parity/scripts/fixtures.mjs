#!/usr/bin/env node
// SPEC-002 — fixture generator.
// Reads the versioned manifests (fixtures/*.json), materializes deterministic
// git repositories into .fixtures/ and writes a run-time manifest.json in them
// (resolved dates, hashes). The versioned manifests stay the only source
// of truth (contents + expectations computed by hand).

import fs from "node:fs";
import path from "node:path";
import {
  AUTHORS,
  FIXTURES_DIR,
  MANIFESTS_DIR,
  addDays,
  ensureDir,
  git,
  isoAt,
  log,
  rmrf,
  sha256,
  stableStringify,
  todayInParis,
} from "./common.mjs";

const baseDate = todayInParis();

function listManifests() {
  return fs
    .readdirSync(MANIFESTS_DIR)
    .filter((f) => f.endsWith(".json"))
    .sort()
    .map((f) => path.join(MANIFESTS_DIR, f))
    .map((p) => JSON.parse(fs.readFileSync(p, "utf8")));
}

/** Resolves the ISO date (with the Paris offset) of a commit. */
function resolveDates(commit) {
  if (commit.date) {
    return { authorDate: commit.date, committerDate: commit.date };
  }
  const authorDate = commit.authorDate
    ? commit.authorDate
    : isoAt(addDays(baseDate, commit.day), commit.time ?? "10:00");
  let committerDate = authorDate;
  if (commit.committedDay !== undefined) {
    committerDate = isoAt(
      addDays(baseDate, commit.committedDay),
      commit.committedTime ?? "12:00",
    );
  }
  return { authorDate, committerDate };
}

function writeFileContent(repoDir, spec, previous) {
  const target = path.join(repoDir, spec.path);
  ensureDir(path.dirname(target));
  if (spec.binary) {
    const bytes =
      spec.op === "append" && previous
        ? Buffer.concat([previous, Buffer.from(spec.base64, "base64")])
        : Buffer.from(spec.base64, "base64");
    fs.writeFileSync(target, bytes);
    return bytes;
  }
  if (spec.op === "create" || spec.op === "write") {
    fs.writeFileSync(target, spec.content, "utf8");
    return spec.content;
  }
  if (spec.op === "append") {
    const prev =
      previous ?? fs.readFileSync(target, "utf8");
    fs.writeFileSync(target, prev + spec.content, "utf8");
    return prev + spec.content;
  }
  if (spec.op === "replace") {
    const prev = previous ?? fs.readFileSync(target, "utf8");
    if (!prev.includes(spec.find)) {
      throw new Error(
        `replace not found in ${spec.path}: ${JSON.stringify(spec.find)}`,
      );
    }
    const next = prev.replace(spec.find, spec.replaceWith);
    fs.writeFileSync(target, next, "utf8");
    return next;
  }
  throw new Error(`op inconnue: ${spec.op}`);
}

/** Builds a repository (simple or submodule inner). */
function buildRepo(fixture, repoDir, commits, { bare = false } = {}) {
  rmrf(repoDir);
  ensureDir(repoDir);
  git(["init", "-q", "-b", "main"], repoDir);

  const branchHeads = new Map();
  const fileState = new Map(); // path → content (text) or Buffer (binary)

  for (const commit of commits) {
    const target = commit.branch ?? "main";
    if (!bare && commit.branchFrom && !branchHeads.has(commit.branchFrom)) {
      throw new Error(
        `unknown base branch: ${commit.branchFrom} (fixture ${fixture.name})`,
      );
    }
    if (!bare && branchHeads.size > 0 && !branchHeads.has(target)) {
      const from = commit.branchFrom ?? "main";
      git(["checkout", "-q", "-b", target, from], repoDir);
    } else if (!bare && branchHeads.has(target)) {
      git(["checkout", "-q", target], repoDir);
    }

    if (!bare && commit.merge) {
      const { committerDate, authorDate } = resolveDates(commit);
      const author = AUTHORS[commit.author];
      git(
        [
          "merge", "--no-ff", "--no-edit", "-m", commit.message,
          commit.merge,
        ],
        repoDir,
        {
          env: {
            GIT_AUTHOR_DATE: authorDate,
            GIT_COMMITTER_DATE: committerDate,
            GIT_AUTHOR_NAME: author.name,
            GIT_AUTHOR_EMAIL: author.email,
            GIT_COMMITTER_NAME: author.name,
            GIT_COMMITTER_EMAIL: author.email,
          },
        },
      );
    } else {
      for (const rename of commit.renames ?? []) {
        ensureDir(path.dirname(path.join(repoDir, rename.to)));
        git(["mv", rename.from, rename.to], repoDir);
        fileState.set(rename.to, fileState.get(rename.from));
        fileState.delete(rename.from);
      }
      for (const file of commit.files ?? []) {
        const previous = fileState.get(file.path);
        const state = writeFileContent(repoDir, file, previous);
        fileState.set(file.path, state);
      }
      if (!bare && commit.submodule) {
        // local file protocol: required since git 2.38
        git(
          [
            "-c", "protocol.file.allow=always",
            "submodule", "add", commit.submodule.url, commit.submodule.path,
          ],
          repoDir,
        );
      }
      const { committerDate, authorDate } = resolveDates(commit);
      const author = AUTHORS[commit.author];
      git(["add", "-A", "--", "."], repoDir);
      git(["commit", "-q", "--allow-empty", "-m", commit.message], repoDir, {
        env: {
          GIT_AUTHOR_DATE: authorDate,
          GIT_COMMITTER_DATE: committerDate,
          GIT_AUTHOR_NAME: author.name,
          GIT_AUTHOR_EMAIL: author.email,
          GIT_COMMITTER_NAME: author.name,
          GIT_COMMITTER_EMAIL: author.email,
        },
      });
    }
    branchHeads.set(target, git(["rev-parse", "HEAD"], repoDir).trim());
  }
  return branchHeads;
}

function buildFixture(manifest) {
  const repoDir = path.join(FIXTURES_DIR, manifest.name);
  log(`fixture ${manifest.name} → ${repoDir}`);

  const resolved = { baseDate, submodules: {}, commits: {}, headHashes: {} };

  // submodule inner repositories, first (the commit referencing them accesses them)
  for (const sub of manifest.submodules ?? []) {
    const innerDir = path.join(FIXTURES_DIR, sub.name);
    const heads = buildRepo(manifest, innerDir, sub.commits, { bare: false });
    resolved.submodules[sub.name] = { path: innerDir, head: heads.get("main") };
  }

  const heads = buildRepo(manifest, repoDir, manifest.commits ?? []);
  resolved.headHashes = Object.fromEntries(heads);

  // hash of every commit of the log (git reverse chronological order)
  const byMessage = new Map();
  if (heads.get("main")) {
    const logOut = git(
      ["log", "--format=%H%x1f%s", "--no-merges"],
      repoDir,
    );
    for (const line of logOut.split("\n").filter(Boolean)) {
      const [hash, message] = line.split("\x1f");
      byMessage.set(message, hash);
    }
  }
  for (const commit of manifest.commits ?? []) {
    const h = commit.merge ? undefined : byMessage.get(commit.message);
    resolved.commits[commit.id] = {
      hash: h ?? null,
      ...resolveDates(commit),
    };
  }

  // run-time manifest.json (not versioned, copy + runtime context)
  const runtime = {
    ...manifest,
    runtime: {
      baseDate,
      generatedAt: new Date().toISOString(),
      manifestSha256: sha256(stableStringify(manifest)),
      ...resolved,
    },
  };
  fs.writeFileSync(
    path.join(repoDir, "manifest.json"),
    JSON.stringify(runtime, null, 2) + "\n",
    "utf8",
  );

  const count = (manifest.commits ?? []).length;
  const head = heads.get("main") ?? "(no commit)";
  log(`  ✓ ${count} commit(s), HEAD ${head.slice(0, 10)}`);
  return { name: manifest.name, commits: count, head };
}

export function generateAll(selected) {
  ensureDir(FIXTURES_DIR);
  const manifests = listManifests().filter(
    (m) => !selected || selected.includes(m.name),
  );
  if (manifests.length === 0) {
    throw new Error("no manifest selected");
  }
  const results = manifests.map(buildFixture);
  log(
    `done: ${results.length} repo(s) in ${FIXTURES_DIR} (baseDate=${baseDate})`,
  );
  return { baseDate, results };
}

// --- CLI -------------------------------------------------------------------
const args = process.argv.slice(2);
const selected = args.find((a) => a.startsWith("--fixtures="))?.split("=")[1]
  ?.split(",")
  .filter(Boolean);
generateAll(selected);
