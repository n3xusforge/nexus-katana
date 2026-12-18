# Changelog — Nexus // Katana

Versions prior to the first public release are archived internally.

## [0.3.1] — 2026-12-18

### Added
- Release chain (SPEC-055): the workflows run since the OSS flip —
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
