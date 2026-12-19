# Changelog — Nexus // Katana

The changelog starts at the first public release.

## [0.3.2] — 2026-12-19

### Fixed
- Update rail button (SPEC-054, desktop): the downloading state now
  spins the shared segmented spinner INSIDE the button (the
  RefreshButton pattern) — the SVG progress ring that rendered as an
  overlay visually overflowing the button is gone. And when the
  download ends, the app installs and relaunches ITSELF
  (`restartAfterInstall` chained automatically): the ⏻ "restart to
  install" button no longer exists — the click that started the update
  is the only click; the fresh session after the relaunch checks,
  finds no update and stays neutral (no badge, no button). Locales
  updated: `shell.update.restart` removed, `shell.update.downloading`
  now announces the automatic restart (fr/en/de/es/it).

### Changed
- The SPEC-013 binary budget is 24 MB (was 20 MB): the first effective
  measurement of the gate (v0.3.1) landed at 22.0 MB stripped — the
  growth follows the 0.3.x feature wave; the gate keeps watching for a
  NEW overshoot.

## [0.3.1] — 2026-12-18

### Added
- Release chain (SPEC-055): the release workflows are active —
  `desktop-release.yml` builds the desktop bundles on the three OSes
  (macOS universal DMG, Windows NSIS, Linux AppImage), SIGNS the
  updater artifacts with the minisign key held in the GitHub secrets
  (written to runner temp files, never echoed), scans every binary for
  forbidden identity patterns and personal paths before anything ships
  (SPEC-055 contract 10 — the runner paths remapped to neutral
  `/usr/src/…`), and a `workflow_dispatch` runs the WHOLE chain as a
  DRY RUN (nothing published, everything lands as inspection
  artifacts, `latest.json` generated from the real signatures) — the
  first tag only adds the publication. The `latest.json` feed is a
  homemade deterministic jq script attached to every release and always
  describing the last desktop release (the CLI/desktop misalignment is
  tolerated); its endpoint is the one wired in `tauri.conf.json`
  (SPEC-053/054). The tag MUST equal the workspace version (explicit
  gate, SPEC-044 single source).

### Fixed
- Local scans now ignore symlinks (index mode 120000) exactly like the
  GitHub source — no more double-counted files, external targets read, or
  `/dev/zero`/FIFO hangs: a tracked path that is not a regular file on disk
  is skipped, and a file above the remote 256 MiB blob ceiling is ignored
  with a warning. Numbers of an already-scanned repository move once, on
  the day of the next scan; previous days keep their values.
- Desktop, GitHub pane: the four external links of the card (device flow,
  Install, its footer link, manage installations) and the two of the
  creation modal now open in the system browser. `target="_blank"` asked
  Tauri for a new window it never granted, so every click was silently
  dropped. A new scoped bridge `open_github_page` validates the URL
  against a three-page allowlist before spawning anything
  (SPEC-064).
- Desktop, GitHub pane: the App slug is the real one everywhere —
  `nexus-katana-portal` (the card, the modal, `nexus login`,
  `docs/github-mode.md`) — from one constant per language; the
  displayed link texts are derived from the URLs instead of being
  recopied.
- Desktop, GitHub pane: the device flow's code can be copied
  (`enable_clipboard_access()` + `navigator.clipboard`, "Copied" for
  1.5 s, "Copy failed" in the card).
- GitHub auth: a refresh rejected with `incorrect_client_credentials`
  or `invalid_client` (a bundle issued by a previous App registration)
  now purges the stored bundle and asks for reconnection, exactly like
  `bad_refresh_token`; any other refresh code says "github refresh
  rejected the request", never "device flow" (SPEC-064).
- Cross-platform: the Linux tray module of `nexus serve` is no longer
  compiled on macOS/Windows (serve keeps no tray there, as before).
- Cross-platform: git subprocesses launched by the API no longer block
  async worker threads (the scan's HEAD check and the project path
  validation run on the blocking pool), and the roadmap listing no
  longer holds its cache lock during the git call.
- Cross-platform: `nexus serve` arms its SIGTERM handler before
  binding — a stop signal arriving during startup (tray attempt
  included) now drains cleanly (exit 0) instead of killing the process
  with the default disposition.
- Cross-platform: the git environment no longer carries unix-only
  sentinels on Windows — the empty-config global is `nul` (not
  `/dev/null`) and no askpass program is imposed (the terminal refusal
  GIT_TERMINAL_PROMPT=0 is the portable non-interactivity guarantee).
- Windows: CTRL_BREAK_EVENT is now a clean stop gesture — the serve
  registers the break signal beside ctrl-c (the same drain, exit 0):
  a stop request sent to the process group drains cleanly instead of
  being ignored (a new process group has the ctrl-c disabled by
  default).
- Cross-platform: git remote URLs keep FORWARD slashes on every
  platform — a windows-local `github_git_base` no longer produces a
  mixed-separator URL, and the credential scope of a file:// remote is
  the FULL repo URL (a windows path can no longer be read as an URL
  authority, which narrowed the scope to the base directory and would
  have offered the credential header to every repo under it).
- Cross-platform: the mirror install RETRIES the rename of the fresh
  clone (bounded 5 × 200ms) — under Windows the fresh files can hold
  transient open handles (the AV/indexer) and the opt-in mirror
  install failed with os error 5 for real users.
- Cross-platform: `nexus serve` arms its SIGTERM handler before
  binding — a stop signal arriving during startup (tray attempt
  included) now drains cleanly (exit 0) instead of killing the process
  with the default disposition.
- Windows-only red of v0.3.1 (`rescan_rewrites_only_the_day_and_the_dashboard_follows`,
  api http_contract): the rescan's run is opened BY THE JOB, a few ms
  after the 202 (SPEC-024) — until then, the FIRST scan's settled state
  (`ok`, `activeScans` 0) still satisfied `wait_project_settled`, so the
  test could exit the wait before scan #2 ever ran and read scan #1's
  figures (totalLines 3 instead of 4) under the Windows runner's load
  (Ubuntu won the same race by timing only). The test now reads the run
  baseline before the POST and waits for the new run's creation
  (SPEC-033's deterministic start signal, the guard the `available` and
  parity tests already use) before waiting for the settle — no polling
  penalty when the job is fast — and its failure message carries the
  project's state (status, error, lastScannedAt) and the day's row, so
  a future red names its mechanism. The two SSE ring tests that trigger
  a rescan then read the events (`sse_endpoint_streams_scan_events`,
  `sse_resumes_from_last_event_id`) get the same guard. Test harness
  only — no product change. Second batch (same run, same family): the
  I3 sampler (`storage_active_scans_equals_running_runs`) now witnesses
  the wave through the store (`count_running_scan_runs`, the very query
  behind `activeScans`, read in the database) instead of racing the
  flight with HTTP probes — on the loaded windows runner every probe
  had landed blind and a whole wave went unseen; the failure now tells
  « the scans never opened runs » from « the exposed counter lied ».
  `wait_all_settled`'s deadline follows the SPEC-063 hygiene (120s →
  240s: a heavy wave crawling under two overlapping wave tests at 120s
  was still legitimate work) and its deadline message carries BOTH the
  projects list and storage — it used to print storage under a
  `projects=` label (shadowed binding), which misdirects diagnosis.
  Third batch (same run family, `github_sources`): the rescan triggers
  now tolerate the END-OF-RACE 409 — the previous job writes its `ok`
  a few micro-cycles BEFORE releasing the lock, so an immediate 409
  after a settle is a job tail, not a refusal (bounded retry, the
  contract of http_contract's `scan_accepted`; the windows runner hit
  it on a fast round in `shim_proves_ls_remote_only_when_sha_is_unchanged`).
  Fourth batch (msrv job, same run family): the last two unguarded
  rescan→settle sites (`scan_in_progress_returns_409`, the beta rescan
  of the pool test) get the run-creation guard — a stale settle read
  the CREATION scan's `ok` and the assert caught the fresh scan's
  `running` (the shape first judged insensitive was not: the assert
  observes the project AFTER the wait). The beta rescan also tolerates
  the end-of-race 409. With these, every rescan trigger of the http
  contract is followed by a deterministic freshness proof (run counted
  before the POST, `wait_run_created` after the 202) before its settle.


- Test harness, windows-runner determinism (the stale-settle family
  caught across runs 50431725026 / 50434595696 / 50436768941): every
  scan observation in the api http contract now rests on a
  deterministic signal instead of a scheduling lottery. Rescan
  triggers are followed by the run's creation as the freshness proof
  (baseline `run_count` before the POST, `wait_run_created` after the
  202, then the settle — necessarily that job's close); rescan POSTs
  tolerate the end-of-race 409 (a job tail writes its `ok` a few
  micro-cycles before releasing the lock); the I3 sampler witnesses
  the wave in the store (`count_running_scan_runs`, the query behind
  `activeScans`, read in the database); `wait_all_settled`'s deadline
  is 240s and its failure carries BOTH the projects list and storage;
  the disconnect test's break gestures are receipted by the run row
  (a gesture swallowed by the RST-before-dispatch race is retried
  instead of burning the deadline against a job that never existed),
  its SSE witness subscribes after that receipt, and
  `collect_events_shared`'s capture cap is 60s (the clone-sleep
  fixture alone is 10s + the 900-file numstat pass under the 2-vCPU
  contention — 20s left less than 2x the sleep; healthy runs stop at
  the predicate, so nothing healthy pays the difference). Test
  harness only — no product change. Run 50438711602 completed the
  diagnosis: the disconnect GESTURE itself was swallowed before
  dispatch (the RST of an immediate drop discards the request bytes
  before the descheduled serve parses them — "no run written past 1"
  across the whole deadline); the gesture now holds the connection
  ~200ms before the break, which still lands before any response byte
  is read and mid-job, and the run receipt retries any gesture still
  swallowed.

### Changed
- Release chain (SPEC-066): a `v*` tag push now builds NOTHING until
  `ci.yml` is green on the tag's commit — both release workflows gained
  a CI gate (the root `ci-gate` job of `desktop-release.yml`, the same
  poll at the top of the `plan` job of `Release`): the run's conclusion
  is queried through the API every 30 s for at most 60 min; failure,
  cancellation or absence at the deadline stops the chain at the gate —
  nothing builds, nothing publishes. The desktop legs no longer upload
  anything to the release themselves: in BOTH modes they produce
  inspection artifacts, and one `publish` job — reached only when the
  version gate, the CI gate and ALL three legs succeeded — creates or
  updates the release (the macOS Gatekeeper note if absent) and uploads
  the bundles + updater artifacts + `.sig` in one shot, so a partial
  release is impossible (the v0.3.1 finding: AppImage + setup.exe went
  public while the DMG and the CLI archives were cancelled by the arm64
  capacity). The build-provenance attestation stays in the legs (the
  provenance must reference the run that actually built the bytes);
  a release without any `.sig` is refused. The publication excludes the
  bundler's own tooling (the `linuxdeploy*.AppImage` intermediates that
  went public on v0.3.1), and both CI gates read the runs API through an
  explicit `actions: read` scope — an explicit workflow-level
  `permissions:` block leaves every unlisted scope at none, so the
  gate's API call would take a silent 403 and every tag would die at
  the deadline. Dry runs are unchanged: a
  dispatch builds and publishes nothing and checks no CI gate (no tag);
  the version gate (tag == workspace version) now runs after the CI
  gate.
  The windows leg of `ci.yml` now runs its test harness at 2 threads —
  the runner's contention between the harness, the spawned servers and
  the git children produced five different timing flakes across five
  consecutive runs.

### Changed
- Release chain (SPEC-066): a `v*` tag push now builds NOTHING until
  `ci.yml` is green on the tag's commit — both release workflows gained
  a CI gate (the root `ci-gate` job of `desktop-release.yml`, the same
  poll at the top of the `plan` job of `Release`): the run's conclusion
  is queried through the API every 30 s for at most 60 min; failure,
  cancellation or absence at the deadline stops the chain at the gate —
  nothing builds, nothing publishes. The desktop legs no longer upload
  anything to the release themselves: in BOTH modes they produce
  inspection artifacts, and one `publish` job — reached only when the
  version gate, the CI gate and ALL three legs succeeded — creates or
  updates the release (the macOS Gatekeeper note if absent) and uploads
  the bundles + updater artifacts + `.sig` in one shot, so a partial
  release is impossible (the v0.3.1 finding: AppImage + setup.exe went
  public while the DMG and the CLI archives were cancelled by the arm64
  capacity). The build-provenance attestation stays in the legs (the
  provenance must reference the run that actually built the bytes);
  a release without any `.sig` is refused. The publication excludes the
  bundler's own tooling (the `linuxdeploy*.AppImage` intermediates that
  went public on v0.3.1), and both CI gates read the runs API through an
  explicit `actions: read` scope — an explicit workflow-level
  `permissions:` block leaves every unlisted scope at none, so the
  gate's API call would take a silent 403 and every tag would die at
  the deadline. Dry runs are unchanged: a
  dispatch builds and publishes nothing and checks no CI gate (no tag);
  the version gate (tag == workspace version) now runs after the CI
  gate.

## [0.3.0] — first public release

### Added
- First public release: the source is published under
  **GPL-3.0-or-later** ([LICENSE](LICENSE)) at
  github.com/n3xusforge/nexus-katana — the local-first development
  metrics dashboard: the `nexus` CLI (`serve`, `scan`, `doctor`), the
  SQLite store, the embedded dashboard SPA, and the Tauri v2 desktop
  app (integrated title bar, tray, native CSV save dialogs).
- GitHub mode: read-only by construction — the GitHub App
  `nexus-katana` (device flow, `Contents: Read` + `Metadata: Read`,
  no client secret anywhere), credentials kept in the OS keyring and
  revocable from GitHub at any time. What is downloaded, where it
  lives and how to delete it: [docs/github-mode.md](docs/github-mode.md).
- Desktop updater chain: signed release artifacts verified in-app, a
  per-channel `latest.json` endpoint on GitHub Releases, and an update
  button in the sidebar rail. The pacman channel installs from the
  in-repo PKGBUILD and reports updates without self-updating.
- Distribution: GitHub Releases with per-release `SHA256SUMS` and
  artifact attestations (macOS/Windows bundles ship unsigned —
  first-launch steps in the README), the Docker image
  `ghcr.io/n3xusforge/nexus-katana`, and the Homebrew tap
  `n3xusforge/homebrew-tap`.
- License and contributions: GPL-3.0-or-later with the canonical
  LICENSE at the root; issues are welcome (bugs, ideas), pull requests
  are not accepted for now — see
  [CONTRIBUTING.md](CONTRIBUTING.md).
- Supply-chain gates: `cargo deny check advisories licenses` — RustSec
  advisories and a deny-by-default license allowlist both fail the
  build ([deny.toml](deny.toml)).

### Fixed
- Language switch: the Settings screen no longer shifts when changing
  language. The Language pane (the only one displayed at the moment of
  a switch) locks its geometry across locales: the sub and the help
  live in a 2-line slot sized in em (at worst the text truncates inside
  its slot and the full text stays in `title`), the field's label is a
  guaranteed single line, and the select is stable by construction —
  rail, topbar and sub-nav measured at zero delta on the switch.
- Shipped binaries no longer embed local build paths (RUSTFLAGS
  `--remap-path-prefix` in the packaging build).
- Settings: switching the interface language (EN, FR, DE, ES, IT) can
  no longer change any nav row's height or position — each sub-nav
  label is locked to a single line (`settings-nav-label`: nowrap +
  ellipsis; at worst it truncates inside its own row, it never wraps;
  the caption is covered by the same guarantee).
- GitHub sign-in: the embedded client ID now points at the OSS org
  app (the previous registration was deleted).
