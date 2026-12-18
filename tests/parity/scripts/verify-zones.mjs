#!/usr/bin/env node
// SPEC-002 — post-run audit of the accepted zones (defense in depth).
//
// The diff engine classifies gaps by JSON path zones, which cannot name a
// project nor a day. This script re-glues the invariants
// check on report.json (+ the goldens of the run, to date the days):
//  - ecart-3 (per fixture): code/tests fields only, on reconstructed days
//    RECONSTRUCTED (date < 0) — the current day is computed, not reconstructed;
//  - ecart-4: only the synthetic order violation ($.data.commits);
//  - ecart-5 (combined view):
//      · loc history total_lines/code_lines/tests* : jour < 0, sauf projets
//        blacklist (ecart-1 echo: their day 0 already differs per fixture);
//      · loc history added/deleted/date: pinned projects only
//        (rebased/cherry-pick : attribution + fallback w=all) ;
//      · summary projects[*].totalLines/codeLines ⇒ projets blacklist ;
//        projects[*].added/deleted/commits ⇒ pinned or blacklist;
//      (since SPEC-052 the activity CSV is no longer a comparison
//      legacy↔nexus: its csvProjects master lives out of zones, with no invariant
//      accepted gap to audit here);
//  - ecart-6 (combined view, commits): fallback invariant through the
//    archived lengths — w7/30/all: golden ≤ nexus (the legacy truncates,
//    the new one shows everything); w1: golden ≥ nexus (the new one must
//    invent nothing today that the legacy does not have).
//
// Usage : node scripts/verify-zones.mjs [report.json] [goldenDir]
// Exits 0 when no invariant is violated.

import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const reportPath = process.argv[2] ?? path.join(HERE, "..", "report.json");
const goldenDir = process.argv[3] ?? path.join(HERE, "..", "golden");

const report = JSON.parse(fs.readFileSync(reportPath, "utf8"));

const BLACKLIST_PROJ = /blacklist-(patterns|edge)/;
const PINNED_PROJ = /^(rebased|cherry-pick)$/;
const CODE_TESTS_FIELDS = /^(codeLines|testLines|testAdded|testDeleted)$/;
const CODE_TESTS_SNAKE = /^(code_lines|test_lines|test_added|test_deleted)$/;
const ATTRIBUTION_SNAKE = /^(added|deleted|date)$/;

let bad = 0;
let checked = 0;
const fail = (msg) => {
  bad++;
  console.log(`✗ ${msg}`);
};
const goldenFor = (fixture, window) =>
  JSON.parse(
    fs.readFileSync(path.join(goldenDir, `${fixture}.${window}.json`), "utf8"),
  );

for (const [fixture, fr] of Object.entries(report.fixtures)) {
  // endpoints whose history lists have different golden/nexus
  // lengths (pinned w=all fallback): index alignment is not
  // meaningful there, the "strict day 0" rule is suspended there
  const lengthMismatch = new Set();
  for (const [window, wr] of Object.entries(fr.windows ?? {})) {
    for (const v of [...(wr.unexplained ?? []), ...(wr.assumed ?? [])]) {
      if (v.path === "$.data.history.length") lengthMismatch.add(`${window}|${v.endpoint}`);
    }
  }
  // strong ecart-6 invariant: outside pinned projects (attribution
  // committer/author), the golden vs nexus commit-line MULTISET is
  // strictly identical — any content gap outside attribution is a
  // regression. Checked once per (window, endpoint) through commitsAudit.
  for (const [window, audit] of Object.entries(fr.commitsAudit ?? {})) {
    for (const endpoint of Object.keys(audit.golden ?? {})) {
      checked++;
      if (!audit.nexus?.[endpoint]) {
        fail(`[ecart-6] ${fixture} w${window} ${endpoint} : signature nexus manquante`);
        continue;
      }
      const strip = (list) =>
        list.filter((line) => !PINNED_PROJ.test(line.split("\x1f")[0])).sort();
      const g = strip(audit.golden[endpoint]);
      const n = strip(audit.nexus[endpoint]);
      if (JSON.stringify(g) !== JSON.stringify(n)) {
        const onlyG = g.filter((x) => !n.includes(x));
        const onlyN = n.filter((x) => !g.includes(x));
        fail(`[ecart-6] w${window} ${endpoint}: different non-pinned contents — golden only: ${JSON.stringify(onlyG).slice(0, 200)}; nexus only: ${JSON.stringify(onlyN).slice(0, 200)}`);
      }
    }
  }
  for (const [window, wr] of Object.entries(fr.windows ?? {})) {
    for (const a of wr.assumed ?? []) {
      checked++;
      const { endpoint, path } = a;

      if (a.zone === "ecart-3-backfill-legacy") {
        const m = path.match(/^\$\.data\.history\[(\d+)\]\.(\w+)$/);
        if (m && endpoint.startsWith("loc:")) {
          const day =
            goldenFor(fixture, window).responses[endpoint]?.data?.history?.[
              Number(m[1])
            ]?.date;
          if (!CODE_TESTS_SNAKE.test(m[2]) || day === undefined || day === 0) {
            fail(`[ecart-3] ${fixture} w${window} ${endpoint} ${path}: day=${day}, field=${m[2]} — out of scope (code/tests, reconstructed day)`);
          }
        } else {
          const field = path.match(/^\$\.data\.(?:totals|projects\[\d+\])\.(\w+)$/)?.[1];
          if (!field || !CODE_TESTS_FIELDS.test(field)) {
            fail(`[ecart-3] ${fixture} w${window} ${endpoint} ${path}: unexpected path (code/tests fields expected)`);
          }
        }
      } else if (a.zone === "ecart-4-globalcommits-insertion-order") {
        if (path !== "$.data.commits") {
          fail(`[ecart-4] ${fixture} w${window} ${path}: only $.data.commits (synthetic order violation) is absorbable`);
        }
      } else if (a.zone === "ecart-5-combined-view-metrics") {
        let m;
        if (
          (m = path.match(/^\$\.data\.history\[(\d+)\]\.(\w+)$/)) &&
          endpoint.startsWith("loc:")
        ) {
          const proj = endpoint.slice(4);
          const day =
            goldenFor(fixture, window).responses[endpoint]?.data?.history?.[
              Number(m[1])
            ]?.date;
          const field = m[2];
          if (CODE_TESTS_SNAKE.test(field) || field === "total_lines") {
            const misaligned = lengthMismatch.has(`${window}|${endpoint}`);
            if (
              !misaligned &&
              day !== undefined &&
              day === 0 &&
              !BLACKLIST_PROJ.test(proj)
            ) {
              fail(`[ecart-5] w${window} ${endpoint} ${path}: total/code on day 0 of a non-blacklisted project (computed day, must be strict)`);
            }
          } else if (ATTRIBUTION_SNAKE.test(field)) {
            if (field === "date") {
              if (!PINNED_PROJ.test(proj) && !lengthMismatch.has(`${window}|${endpoint}`)) {
                fail(`[ecart-5] w${window} ${endpoint} ${path}: date outside a pinned project (day=${day})`);
              }
            } else if (!PINNED_PROJ.test(proj) && !BLACKLIST_PROJ.test(proj)) {
              fail(`[ecart-5] w${window} ${endpoint} ${path}: added/deleted outside a pinned or blacklisted project (day=${day})`);
            }
          } else {
            fail(`[ecart-5] w${window} ${endpoint} ${path}: history field not listed in the audit invariants`);
          }
        } else if (
          (m = path.match(/^\$\.data\.projects\[(\d+)\]\.(\w+)$/)) &&
          endpoint === "summary"
        ) {
          const proj =
            goldenFor(fixture, window).responses.summary.data.projects[
              Number(m[1])
            ]?.name ?? "";
          if (CODE_TESTS_FIELDS.test(m[2])) {
            // ecart-3 echo: code/tests classification, any project
          } else if (
            ["totalLines", "codeLines"].includes(m[2]) &&
            !BLACKLIST_PROJ.test(proj)
          ) {
            fail(`[ecart-5] w${window} summary ${path}: totalLines/codeLines on a non-blacklisted project (${proj})`);
          } else if (
            ["added", "deleted", "commits"].includes(m[2]) &&
            !BLACKLIST_PROJ.test(proj) &&
            !PINNED_PROJ.test(proj)
          ) {
            fail(`[ecart-5] w${window} summary ${path}: added/deleted/commits on a project neither pinned nor blacklisted (${proj})`);
          }
        }
        // summary totals.* and activity daily[*].added/deleted/commits:
        // aggregates of the same causes — no additional invariant
      } else if (a.zone === "ecart-6-combined-view-commits") {
        // content checked above through commitsAudit (non-pinned multiset);
        // the remaining violations are the attribution/fallback echoes
        // (lengths, pagination, daily_counts, fields of the pinned copies)
      }
    }
  }
}

console.log(
  `zones audit: ${checked} accepted gap(s) inspected, ${bad} outside the documented scope`,
);
process.exit(bad > 0 ? 1 : 0);
