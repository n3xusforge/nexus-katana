# tests/parity — Golden master parity harness (SPEC-002)

Differential harness proving that the new app (nexus) produces the same
numbers as the old Deno app on known test repositories: the oracle
(goldens + diff contract).

```
npm run fixtures      # (re)generates the test repositories into .fixtures/ (git-ignored)
npm run golden        # captures the OLD app's output → golden/*.json (versioned)
npm run csv-projects  # captures the summary CSV on the NEXUS side → golden/<fixture>.30.json (SPEC-046)
npm run parity        # same computation on the new app + diff vs golden/
npm run check         # checks manifests (hand-computed values) ↔ real git ↔ goldens
```

## Run

```bash
cd tests/parity
npm run fixtures          # deterministic repositories into .fixtures/
npm run golden            # starts the old app, captures 4 windows per fixture
npm run csv-projects      # starts nexus, captures the summary CSV → golden/<fixture>.30.json
npm run parity            # for EVERY fixture: one nexus server + a FRESH SQLite database,
                          # 4 windows + the CSV — then the combined all-projects case against
                          # its golden (0/1/2/3)
npm run parity -- --self-test   # diff engine self-test (real detection)
npm run check             # oracle: manifests = git = goldens
npm run verify-zones      # audit of report.json's accepted gaps (per-zone invariants)
```

Enforced order: `fixtures` → `golden` → `csv-projects` → `parity`, **on the
same day** (snapshot dates are relative to the capture day; `parity`
refuses otherwise, exit 3). After a manifest change: `fixtures` then
`golden` then `csv-projects`.

### The `csvProjects` master (SPEC-046, SPEC-052 format)

The activity CSV (one line per project: per-window flow
`commits_W`/`plus_W`/`minus_W` unsigned + current state `loc`/`tests`/
`code_share` read once, 19 columns) has **no** legacy↔nexus comparison:
it diverges BY CONTRACT (the old app does not produce this format). Its
golden is a master captured **on the NEXUS side** (`npm run
csv-projects`), stored in `golden/<fixture>.30.json` (convention: the
reference window), and replayed **bit-by-bit** by `parity` — any future
byte divergence breaks the harness; no accepted-gap zone covers
it. The CSV has neither an id column nor a date column: it is day-neutral
(windows relative to today, relative fixtures regenerated the same day),
so the capture may refresh a versioned corpus from another day —
but `parity` always refuses a legacy corpus from another day.

### Environment variables

| Variable | Role | Default |
|---|---|---|
| `LEGACY_APP_DIR` | path of the old app's repository (required for `golden`, never hardcoded) | — |
| `LEGACY_APP` | custom command for the old app (`{port}` substituted) | vite-dev on a sandboxed copy |
| `LEGACY_PORT` / `NEXUS_PORT` | ports of the two servers | 8310 / 8311 |
| `NEXUS_BIN` | the `nexus serve` binary under test | `target/release/nexus` (relative to the repository root) |

Filters: `npm run golden -- --fixtures=basic,renames --windows=1,all`;
`golden` without `--fixtures` captures everything + the combined view
`golden/all-projects.<window>.json` (17 projects, alphabetical order).
`parity` follows exactly the same rule: without `--fixtures`, it replays the
combined case against those goldens; with `--fixtures=`, it stops at the
listed fixtures (the combined golden only matches the full selection).

### Two usages: reviewed reference vs CI

Snapshot dates are relative to the capture day: fixtures,
goldens and parity of one run must share the **same day**.

1. **Reviewed reference** (default) — the goldens versioned in `golden/`
   carry the day of their capture:

   ```bash
   LEGACY_APP_DIR=/path/to/the-old-app npm run fixtures
   LEGACY_APP_DIR=/path/to/the-old-app npm run golden    # → golden/ (versioned, committed)
   npm run csv-projects                                  # CSV master on the nexus side
   npm run parity                                        # vs versioned golden/
   npm run check                                         # oracle vs versioned golden/
   ```

2. **CI / same run** — fixtures + golden + check in the same job, goldens
   in a temporary folder (`--out`), **no versioned file modified**:

   ```bash
   LEGACY_APP_DIR=… npm run fixtures
   LEGACY_APP_DIR=… npm run golden -- --out /tmp/parity-goldens
   npm run csv-projects -- --out /tmp/parity-goldens
   npm run check -- --golden-dir /tmp/parity-goldens
   npm run parity -- --golden-dir /tmp/parity-goldens   # when the binary exists
   ```

   `git status --porcelain` stays empty after the run: neither the fixtures
   (`.fixtures/`, ignored) nor the temporary goldens touch the versioned
   tree. On a run from another day, `parity`/`check` fail
   cleanly (exit 3 / "missing golden") instead of producing a fake
   result — rerun `fixtures` + `golden` first.

## Sandboxing of the old app

The legacy app runs on a **tar copy** of its repository inside a temporary
folder: `.env`, `.git`, `data/`, `_fresh/` excluded; `node_modules`
copied (symlinks preserved). Every write of the app (DB, caches) stays in
the temp dir — the original repository is verified by `git status --porcelain`
before/after each capture and restored if it moved (reported in the output).

The environment is fully provided by the harness: `PROJECT_n` =
fixture paths + displayed names (3rd field = custom roadmap),
`DB_PATH`/`PORT` inside the temp dir, `MODE=local`, `SNAPSHOT_TIMEZONE=Europe/Paris`,
notifications and sync off. The user's `.env` is **never** read.

Launched in dev mode (`deno run -A npm:vite`): the **current source** is
authoritative — the legacy repository's `_fresh/server.js` bundle is stale (built on
July 31, before the D1 refactor: no `--numstat`, no `--root`).
`LEGACY_APP` allows replacing the command.

## What a diff means

`npm run parity` compares, **field by field**, the normalized API responses
of the new app against the goldens:

- exit **0**: parity — only gaps **inside the `expected_diff` zones**
  (documented accepted gaps, `expected-diff.json`);
- exit **1**: at least one **out-of-zone** gap → diff table in the
  output and `tests/parity/report.json`;
- exit **2**: nexus binary missing (never a fake success);
- exit **3**: infrastructure error (nexus API contract to confirm,
  goldens from another day, …).

Normalizations (both sides, before comparison):

1. absolute fixture paths → `{{FIXTURES}}/…`;
2. project ids → named tokens (each side resolves with its own
   mapping; ids are not comparable across apps);
3. snapshot dates → integers "days before the capture base" (0 =
   capture day). Commit dates (ISO, pinned in the
   fixtures) stay literal.

The numbered criterion (spec): every numeric field EQUALS the golden except
inside the `expected_diff` zones; elsewhere diff = 0, no tolerance.
`npm run parity -- --self-test` demonstrates that the engine really detects
( removed field, modified figure, accepted zones, normalizations).

## The fixtures and what they trap

| Fixture | What it traps |
|---|---|
| `basic` | base reference; root commit (shortstat 0/0/0 vs dayDiff +3); rising backfill reconstruction (0→3→7) |
| `trailing-newline` | file without a final `\n`: numstat +3 but `wc -l` = 2 (SPEC-003) |
| `renames` | pure `git mv` (0/0, files=1) and braces `src/{compA.ts => compB.ts}` → attributed to the NEW path |
| `quoted-path` | space, accents (`"src/caf\303\251.ts"`), quotes (`\"`) → non-`-z` parsing + unquote; README.md in the commit line but excluded from added |
| `binary-files` | numstat `-` → 0/0; LOC counts the `\n` bytes of non-blacklisted binaries (`data/blob.bin`); png/woff excluded by the built-in blacklist |
| `merge-commit` | merge excluded (`--no-merges`): no snapshot nor commit on the merge day; two authors |
| `submodule` | gitlink (mode 160000): numstat `1 0`, `wc -l` on a directory → tolerated skipped, LOC = .gitmodules only |
| `rebased` | author date January, committer date = today: author day at 0, rebase counted TODAY by the legacy; "all" falls back to 30 d |
| `cherry-pick` | same for cherry-pick (author date kept, committer today) |
| `blacklist-patterns` | `dist/` (no effect in legacy, end-of-string anchoring) vs `dist/**` on the same repository, 2 projects — accepted gap 1 |
| `blacklist-edge` | `*.min.js` (also filtered by the built-in blacklist), `node_modules/` (missed in legacy), `docs/**` (over-filters `other/docs/*`) — accepted gap 1 |
| `tests-globs` | `PROJECT_n_TESTS`: real code/tests split TODAY (10/7), historical backfill code=total/tests=0 — accepted gap 3 |
| `roadmap-shapes` | sectioned roadmap (tasks before the 1st `##` ignored, `- [X]` unrecognized, percent 75), without checkboxes (raw mode), only `[X]` (raw mode) |
| `empty-repo` | HEAD without a commit → project unavailable, clean state, CSV line with name only (empty cells, never 0 — SPEC-046) |

Each fixture has a **versioned** manifest (`fixtures/<name>.json`): definition
(contents, commits, dates) + expectations **computed by hand** (`expected.*`:
wc per file, numstat filtered per commit, snapshots per day with
backfill reconstruction, aggregates, commit lines, authors, roadmap).
`npm run check` re-glues these three planes: manifest ↔ real git ↔ goldens.

Dates: `mode: "relative"` (D-n relative to the generation day, pinned
in the run) or `"pinned"` (absolute, e.g. January); committer dates
always pinned (0 = generation day at noon) → deterministic hashes.

## The accepted-gap zones (`expected-diff.json`)

The 14 **per-fixture** cases carry the strict assertions cause by cause
(zones 1, 2, 2b, 3); the combined `all-projects` view has its own zones (5,
6) because the same causes stack there and it reveals a race
artifact specific to the legacy. `npm run verify-zones` (automatic at the end of the
mission, script `scripts/verify-zones.mjs` over `report.json`) re-glues the
business invariants field by field — a zone never masks beyond what
it documents.

1. **Badly anchored blacklist** (ecart-1, fixtures `blacklist-patterns`,
   `blacklist-edge`) — the legacy only anchors at the end of the string: `dist/`,
   `node_modules/` filter nothing; `docs/**` over-filters (`other/docs/*`
   also filtered). The new semantics (SPEC-003) applies every gitignore
   glob. Surface: summary/loc/activity LOC/added/deleted (the summary
   CSV is no longer a legacy↔nexus comparison since SPEC-046).
2. **"All" falls back to 30/7 days** (ecart-2, pinned fixtures) on
   commits/loc; summary/activity return the true all.
2b. **Attribution of pinned copies** (ecart-2b, `rebased`,
   `cherry-pick`) — the legacy counts rebase/cherry-pick at the
   COMMITTER date (today), the new one at the AUTHOR date (January):
   short-window aggregates, `activity` distribution. Snapshot dates,
   totals and code lines stay strictly equal.
3. **Classification of reconstructed days** (ecart-3, every fixture) —
   the backfill is kept on both sides (2026-12-05 decision):
   `total_lines`, `added`, `deleted` and the dates stay strictly
   equal, day by day. The real gap is the classification: on
   RECONSTRUCTED days, the legacy sets `code = total`, `tests = 0`,
   `testAdded = testDeleted = 0` (it does not reclassify the historical
   flows); the new one computes code/tests by globs (SPEC-003) over
   those same days. Windows 7/30/all; `w1` is deliberately OUT of zone:
   the current day is computed, not reconstructed, and must be strictly
   equal.
4. **Insertion order of `globalCommits`** (ecart-4, `orderOnly`, oracle
   finding, not a spec gap) — at equal timestamp, the legacy returns
   its internal insertion order (ensure/backfill races, not derivable
   from the goldens) while the new one sorts by ascending id; observed on
   every fixture with ≥ 2 commits (windows 7/30/all). No guessed sorting: the
   engine absorbs a synthetic `orderOnly` violation ONLY if the set
   of lines is strictly identical (multiset) — any content gap
   stays out of zone. (The SPEC-046 summary CSV is no longer a
   legacy↔nexus comparison: its master is compared bit-by-bit, with no order tolerance.)
5. **Combined view, metrics** (ecart-5, `all-projects`) — causes
   1/2b/3 stack there at the aggregate level, plus an oracle finding specific to
   this view: the legacy's ensure/backfill race reconstructs
   `total_lines` of past days with L = the LOC of the day ALREADY WRITTEN (per-
   fixture: L = 0 for the 1st backfilled project) — a race order not
   derivable from the goldens. `verify-zones` enforces: total/code on the
   current day outside blacklisted projects = regression; added/deleted/date
   outside pinned projects = regression.
6. **Combined view, commits** (ecart-6, `all-projects`) — echoes of causes
   2/2b on the commit lists (30/7-day fallback, attribution of
   copies). `verify-zones` enforces the strong invariant: outside pinned
   projects, the golden vs nexus commit-line MULTISET is
   strictly identical (signatures archived in `report.json`
   → `commitsAudit`).

## Gaps and legacy behaviors confirmed by the oracle

Behaviors observed while capturing the old app, frozen in the goldens
(`npm run check` re-glues them to the manifests' hand-computed expectations). Read
before implementing the `legacy-compat` mode on the nexus side:

| Finding (observed, not assumed) | Consequence for the new app | Proof in the goldens |
|---|---|---|
| Root commit: the commit line is 0/0/0 (`shortstat hash^..hash` fails) but `dayDiff` counts its lines (`--root`) | legacy internal inconsistency NOT to reproduce: the day's `added` ≠ the commit line's `insertions` | `golden/basic.30.json` → `loc` day -3: `added: 3`; `commits:basic` line "init app": `insertions: 0, files_changed: 0` |
| Backfill reconstructs `total_n = max(0, L − Δ)` going UP (negative cumulated Δ), 1st day = the race's L (0); on those reconstructed days it sets `code = total`, `test = 0` | accepted gap n°3: the backfill is kept on both sides (2026-12-05 decision) — only the code/tests classification of reconstructed days differs (globs on the new side) | `golden/basic.30.json` → `loc`: `total_lines` 0 → 3 → 7 → 7 identical on both sides; `code_lines = total_lines`, `test_lines = 0` on the legacy reconstructed days |
| Gitlink: numstat `1 0` (creation, not `- -`); `wc -l` on the directory fails → tolerated, `skipped=1` | our engine excludes the gitlink from the file stock and counts the text numstat | `golden/submodule.30.json` → `today.totalLines: 3` (= .gitmodules only); day -2: `added: 4` (3 + gitlink 1) |
| `*.min.js` is **already** filtered by the built-in blacklist (`BLACKLIST_EXTENSIONS`) | not a gap: filtered by both semantics | `golden/blacklist-edge.30.json` → `today.totalLines: 6` = src(3) + node_modules(3), without `app.min.js` nor `lib/vendor.min.js` |
| `node_modules/` filters nothing (end-of-string anchoring); `docs/**` over-filters (`other/docs/*` also excluded) | accepted gap n°1: asymmetric legacy anchoring; our engine anchors both ends | same file: missing the 6 gitignore-expected lines (LOC 6 ≠ 5; `other/docs/extra.ts` absent from the legacy total) |
| Test lines count in `added` (the legacy only filters the blacklist); `test_added` is a subset | expected, to keep: `added` includes tests | `golden/tests-globs.30.json` → day -2: `added: 17` (= code 10 + tests 7); historical `testAdded` at 0 (gap n°3) |
| "All" falls back to 30 d (loc, project commits) and 7 d (global commits); summary/activity return the true all | accepted gap n°2 + n°2b: the new one really returns the whole history; on the pinned fixtures, the "all" of activity (and the short windows) also differs by the ATTRIBUTION of copies (the legacy counts rebase/cherry-pick at the committer date — today —, the new one at the author date — January) | `golden/rebased.all.json` → `loc.history` 1 entry (day 0) while `summary` aggregates 3 (2 January snapshots + today); same for `golden/cherry-pick.all.json`; `activity.daily`: the copy on day 0 on the legacy side, on the author day on the new side |
| The order of `globalCommits` lines at equal timestamp/content follows the legacy's internal insertion | not reproduced (not derivable from the goldens, not a semantics to imitate): MULTISET comparison + synthetic `orderOnly` violation (zone n°4). The summary CSV (SPEC-046) sorts by ascending id and replays bit-by-bit | every fixture with ≥ 2 commits, windows 7/30/all |
| "All" really works on summary/activity (`parseDaysParam` accepts `Infinity`) | on the RELATIVE fixtures (e.g. `basic`), the `all` windows of those endpoints compare with no gap zone | `golden/basic.all.json` → `summary.data.days: null` (serialized Infinity) and aggregates `added: 8, commits: 3` over the 4 snapshots |

Additional details (versioned manifests, `fixtures/*.json`, `traps` +
`expected` fields): 0x1f as the reporter's separator (subjects containing
`|`), `days` window bounded to 365 outside `Infinity`, commit lines inserted by
`getCommitsForDay` NOT blacklist-filtered (README.md in `insertions` on
`quoted-path`), the current day snapshot's `headHash` = full `rev-parse HEAD`,
historical headHash = hash of the oldest commit of the day (`dayMap`
overwriting), stable ensure/backfill race: 1st backfilled project at L=0, the
following ones with the LOC of the already-written day.

## Layout

```
tests/parity/
├── package.json            # npm scripts (zero dependency: Node stdlib)
├── expected-diff.json      # accepted-gap zones + justifications
├── fixtures/*.json         # versioned manifests (definition + hand-computed expectations)
├── golden/*.json           # versioned reference (capture of the old app)
├── golden/*.local.json     # local experimentation (git-ignored)
├── .fixtures/              # generated repositories (git-ignored)
└── scripts/
    ├── common.mjs          # paths, git, Paris dates, spawn
    ├── fixtures.mjs        # generator (reads fixtures/*.json)
    ├── legacy.mjs          # sandbox launcher of the old app
    ├── capture.mjs         # endpoints + normalization
    ├── golden.mjs          # legacy capture orchestration
    ├── capture-csv-projects.mjs # csvProjects master on the nexus side (SPEC-046)
    ├── diff.mjs            # diff engine + zones + self-test
    ├── parity.mjs          # runner (exit 0/1/2/3) + report.json
    ├── check-manifests.mjs # oracle: manifest ↔ git ↔ goldens
    └── verify-zones.mjs    # per-zone invariant audit (report.json)
```
