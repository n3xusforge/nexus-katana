# nexus-katana — local tasks (counterpart of .github/workflows)

# list the recipes
default:
    @just --list

# format all the Rust
fmt:
    cargo fmt --all

# lint every Rust target (fatal warnings)
lint:
    cargo clippy --all-targets -- -D warnings

# all the Rust tests
test:
    cargo test --all

# fmt + lint + test (before every commit)
check: fmt lint test

# the exact CI gates, without the network. SPEC-063 (wave 17): the
# gate is WIDENED to the whole workspace (--no-fail-fast: one run =
# the complete failure inventory), the windows cross-check, and the
# MSRV toolchain (the pinned rust-version, check first) — NO fix can
# push the red to a neighboring job any more.
ci:
    cargo fmt --all --check
    cargo clippy --all-targets -- -D warnings
    cargo test --workspace --no-fail-fast
    just leak
    just cross-windows
    just msrv

# SPEC-063 (wave 17): the local MSRV gate — the pinned rust-version of
# the workspace ([workspace.package]), check --workspace --all-targets
# at minimum (the full test: `cargo +<msrv> test --workspace
# --no-fail-fast` if the duration is acceptable). Installs the
# toolchain if missing (rustup, network on the first run).
msrv:
    #!/usr/bin/env bash
    set -euo pipefail
    version="$(sed -n 's/^rust-version = "\(.*\)"$/\1/p' Cargo.toml)"
    rustup toolchain install "$version" --profile minimal
    # ISOLATED target dir: the MSRV toolchain must not thrash the
    # default target/ (every switch back would recompile the world).
    CARGO_TARGET_DIR="${HOME}/.cache/nexus-msrv-target" cargo +"$version" check --workspace --all-targets

# replays the rust job of the real workflow with act (Docker required).
# - --matrix os:ubuntu-latest: act has no macos/windows images; without the
#   filter it tries the whole matrix and fails. The 3 OSes stay covered by
#   the remote CI — act only replays the legacy ubuntu job (SPEC-012).
# - CARGO_TARGET_DIR=/tmp/act-target: redundant with .actrc but explicit;
#   keeps Swatinem/rust-cache@v2 from wiping the host target/ (the workspace
#   is bind-mounted into the container).
act:
    act push -j rust --matrix os:ubuntu-latest --env CARGO_TARGET_DIR=/tmp/act-target

# RustSec advisories gate (SPEC-034): vulnerabilities + yanked crates
# fail, unmaintained warns. Network required on the first run
# (downloading the RustSec database, cached afterwards).
deny:
    cargo deny check advisories licenses

# SPEC-063 — windows cross-check (local): catches the unused/cfg/unix-only
# lint class on Linux, WITHOUT a Windows machine (the CI-only windows
# lints of the tray family were invisible from here). VERDICT aws-lc-sys
# (2026-12-17, mingw-w64-gcc 16.2.0): PASSES through its internal cc-rs
# builder — no cmake, no NASM friction; the whole workspace (desktop
# included) cross-compiles for windows-gnu. On a host WITHOUT the mingw
# toolchain the check is skipped with a clear message (portability of
# the recipe); honest scope: compilation only (no test runs), and the
# desktop's windows runtime GUI behavior stays Windows-CI territory.
cross-windows:
    #!/usr/bin/env bash
    if ! command -v x86_64-w64-mingw32-gcc >/dev/null 2>&1; then
        echo "mingw-w64-gcc manquant, cross-check sauté (install: sudo pacman -S mingw-w64-gcc)"
        exit 0
    fi
    nice -19 cargo check --all-targets --target x86_64-pc-windows-gnu

# lists the active specs and the done specs (.dev/specs, outside git)
specs:
    @echo "active:"; ls .dev/specs/*.md 2>/dev/null | grep -v -e README -e REGISTRE -e backlog || true
    @echo "done ($(ls .dev/specs/done/*.md 2>/dev/null | wc -l)):"; ls .dev/specs/done 2>/dev/null || true

# dev loop (SPEC-005): builds the SPA into ui/dist (the disk
# wins at UI source resolution — SPEC-016) then starts
# `nexus serve` on the local loopback. Arguments pass through as is
# to the server: `just dev --port 9000 --data-dir /tmp/nexus-dev`.
# Does NOT depend on the `ui` target: it runs `npm ci` on every call —
# here the installation only runs when ui/node_modules is missing, so
# the loop stays instant after the first launch. The real
# listening address is logged by the server itself (address=…).
dev *args:
    @[ -d ui/node_modules ] || npm ci --prefix ui
    npm run build --prefix ui
    cargo run -p nexus-cli -- serve {{args}}

# SPEC-016 — builds the dashboard SPA into ui/dist: prerequisite of
# EMBEDDING (nexus-api's build.rs reads the folder at
# compile time) and of the served dev loop (the disk wins). Run it
# before packaging or serving the UI locally; `cargo build`/`test`
# stay runnable without Node (empty table + visible warning).
ui:
    npm ci --prefix ui
    npm run build --prefix ui

# SPEC-013 — MEASURED budgets: perf fixture (30 repos × 200 commits ×
# ~300 files) → cold/warm scans, p95 /api/summary, stripped binary
# size. Budget/measured/gap table printed; exit 1 on the first
# exceeded budget. NEGATIVE test: lowering a budget makes the command fail —
#   BUDGET_COLD_S=0.001 just bench   # → FAIL line, exit 1
bench:
    cargo build --release -p nexus-cli
    node tests/bench/bench.mjs

# SPEC-017 — anti-regression guard: no leftover of the author's private
# identities and names in the VERSIONED files. The patterns live in
# `.dev/pii.motifs` (git-ignored — this versioned file must never
# contain the names it forbids). One line = one pattern (regex, rust
# charset, case-insensitive); `.dev/` is excluded from the search. Without
# the file, the guard is inactive (traced exit 0): it is a local
# hygiene tool, not a CI gate.
# SPEC-038 — the SAME pattern list also scans the COMMIT MESSAGES
# of the whole reachable history (`git log --format=%B --all`: dev,
# main, tags, working branches) — the exact hole that let the faulty
# messages of the pre-OSS audit through. A message already scrubbed and stale is
# listed in `.dev/pii.msg-exempt` (outside git, one line = one SHA, `#`
# lines are ignored): never plain patterns in a versioned
# file. A message hit is repaired by a targeted filter-repo pass or a
# documented exemption — not by editing the guard.
pii:
    #!/usr/bin/env bash
    set -euo pipefail
    f=.dev/pii.motifs
    if [ ! -f "$f" ]; then
        echo "pii: no personal patterns — create .dev/pii.motifs (one regex per line, outside git)"
        exit 0
    fi
    motifs=$(tr -d '\r' < "$f" | grep -v '^\s*$' | paste -sd'|')
    if [ -z "$motifs" ]; then
        echo "pii: empty patterns — guard inactive"
        exit 0
    fi
    fail=0
    # 1) versioned files (SPEC-017, unchanged)
    if git grep -inE "$motifs" -- . ':!.dev' ; then
        echo "pii: personal patterns found above — neutralize them (SPEC-017)" >&2
        fail=1
    fi
    # 2) commit messages of the whole history (SPEC-038)
    exempt=""
    if [ -f .dev/pii.msg-exempt ]; then
        exempt=$(tr -d '\r' < .dev/pii.msg-exempt | grep -v '^\s*$' | grep -v '^#' || true)
    fi
    while read -r commit; do
        if [ -n "$exempt" ] && printf '%s\n' "$exempt" | grep -qx "$commit" ; then
            continue
        fi
        if git log --format=%B -1 "$commit" | grep -inE "$motifs" ; then
            echo "pii (messages): $(git log --format=%h -1 "$commit") — pattern present in the commit message (SPEC-038): targeted filter-repo pass or .dev/pii.msg-exempt exemption" >&2
            fail=1
        fi
    done < <(git rev-list --all)
    if [ "$fail" -ne 0 ]; then
        exit 1
    fi
    echo "pii: no trace of the personal patterns in the versioned files nor in the commit messages"

# SPEC-060 — leak gate: forbidden identity patterns in the tracked tree
# (pre-OSS org/account names, real /home paths). The pattern list lives
# OUTSIDE git (.dev/scan/patterns.txt — same rule as .dev/pii.motifs:
# this versioned tree must never contain the names it forbids, and the
# scanner must not publish them). One line = one POSIX ERE,
# case-insensitive; documented exemptions in .dev/scan/allowlist.txt.
# Without the list the gate is inactive (traced exit 0): public
# contributors don't ship the private list, so `just ci` stays green on
# a fresh public clone.
leak:
    node scripts/leak-scan.mjs
