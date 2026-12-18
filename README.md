# nexus-katana

A self-hosted development metrics dashboard. It scans local and GitHub git
repositories and builds a per-day history of lines of code, code-vs-tests
split and commit activity. Everything — HTTP API, SQLite storage and the
single-page UI — ships in one static binary, run as a local web app or as a
desktop app (Tauri).

## Screenshots

![Dashboard — project rail, summary cards, activity history](docs/screenshots/dashboard.png)

| | |
|---|---|
| ![Project detail — LOC history, code vs tests, commits](docs/screenshots/project.png) | ![Settings — projects](docs/screenshots/settings.png) |
| ![New project — local path or GitHub](docs/screenshots/add-project.png) | ![GitHub App — read-only, revocable](docs/screenshots/github-card.png) |

*Dashboard, project detail, settings, the async add-project dialog and the
read-only GitHub App card. All data on these shots is fictional.*

## Features

- **Dashboard** — project rail, summary cards, activity chart (7 / 30 / all
  days) and per-project sparklines
- **Project detail** — three charts (LOC history, code vs tests, commits),
  commit table, README and markdown roadmap panels
- **Global commit search** — across all projects, with CSV export
- **CSV import / export** — one-click export of the metrics history; the
  desktop app saves it through the OS native save dialog (see
  **Desktop integration** below)
- **Markdown roadmaps** — checkbox progress (`- [ ]` / `- [x]`) tracked per
  project
- **Interface in five languages** — English (source), Français (fully
  translated), Deutsch, Español, Italiano; a language setting in
  Settings → Language applies immediately and persists on the machine.
  On first launch the browser's language is used when supported,
  English otherwise. Server error messages stay in English.
- **Local or GitHub projects** — scan a local path, or a public/private
  GitHub repo (read-only **GitHub App**: device flow, no token to paste,
  credentials in the OS keyring, revocable from GitHub at any time) —
  adding a project answers immediately and the scan streams its five
  steps live (close the dialog, keep watching; a scan is never cancelled
  by closing the page)

  Adding a GitHub repository? See
  [docs/github-mode.md](docs/github-mode.md) — what is downloaded, where
  it is stored, what leaves your machine, and how to delete it.

## Install

**Build from source** — the channel that works everywhere today (Linux,
macOS, Windows):

```bash
git clone https://github.com/n3xusforge/nexus-katana && cd nexus-katana
npm ci --prefix ui && npm run build --prefix ui   # dashboard SPA
cargo build --release -p nexus-cli                # the `nexus` binary
./target/release/nexus serve                      # http://127.0.0.1:8311
```

**Docker** — multi-stage image (`rust:1.94` → `debian:bookworm-slim` +
git, the scanner's oracle), dashboard on port 8311, SQLite store and
GitHub mirrors kept in the `/data` volume:

```bash
docker build -t nexus-katana .
docker run -p 8311:8311 -v nexus-data:/data nexus-katana
```

Inside the container the server listens on `0.0.0.0` behind the container
network only — the image sets the `NEXUS_CONTAINER=1` opt-in; outside a
container the binary stays loopback-only. The Host guard is unchanged:
through `-p 8311:8311` the browser speaks to `localhost:8311`, which is
already allowlisted; to reach the dashboard by container IP or name,
extend the allowlist with `-e NEXUS_EXTRA_HOSTS="dashboard.lan,198.51.100.10"`.

**Archives** — `cargo dist build` (the release pipeline's own builder)
produces `dist/nexus-cli-<target>.tar.xz` with a `.sha256` per artifact
and a global `SHA256SUMS`; untar and run `nexus`. Size budgets are
checked in the release workflow: binary < 20 MB, archive < 12 MB,
Docker image < 50 MB.

**Arch (CachyOS)** — a local `PKGBUILD` ships in the repository
(`packaging/arch/`; an AUR package is planned). It builds a real pacman
package: the `nexus` CLI **and** the `nexus-desktop` app, with the
dashboard SPA embedded, the desktop entry "Nexus // Katana" and the full
hicolor icon set — after install, the app shows up in your launcher like
any other and opens the native window. Runtime dependencies: `git`,
`glibc`/`gcc-libs`, `webkit2gtk-4.1` + `gtk3` (the Tauri webview). The
exact recipe (archive the current HEAD, then `makepkg`) sits in the
PKGBUILD's header comment; at tag time only its `source=` line switches
to the GitHub release archive.

Hosted channels — GitHub Releases, Homebrew tap, Scoop bucket, winget,
`.deb`/`.rpm`, desktop AppImage and `ghcr.io` images — are wired in the
release workflow and publish with the first tagged release. The
`.deb`/`.rpm` carry the same content as the Arch package (both binaries,
desktop entry, icons).

**Desktop integration** — every OS opens the dashboard like a normal app:

- **Linux** — packages install a versioned desktop entry
  ([packaging/nexus-katana.desktop](packaging/nexus-katana.desktop),
  `Exec=nexus-desktop`, `Categories=Development`) and the hicolor icons;
  your GNOME/KDE launcher picks both up. The AppImage is self-contained:
  its launcher entry is generated by the bundler and displays as
  `nexus` (derived from the product name).
- **Windows** — the NSIS installer (bundler default) creates a Start
  Menu shortcut and an uninstaller, and bootstraps the WebView2 runtime
  if missing.
- **macOS** — the DMG is a standard drag-install: drop the app into
  Applications (bundler default).

**CSV export in the desktop app** — clicking Export (dashboard rail or
project page) opens the OS **native save dialog** with a CSV filter and a
timestamped default file name (`nexus-katana-projects-YYYY-MM-DD.csv`).
The exported file is the synthesis CSV (one row per project: LOC, test
LOC and code share at 1/3/7/30 days and over all history) and is
byte-for-byte identical to what the same URL downloads in a browser
(same shared builder as the HTTP endpoint); cancelling the dialog writes
nothing and leaves no error. A one-line status next to the Export control
reports the saved path, the cancellation, or a short failure message
(the desktop log carries the cause) — it is replaced by the next export
and cleared on navigation. The dialog is the OS's own:
- **Linux** — the GTK file chooser;
- **macOS** — `NSSavePanel`;
- **Windows** — `IFileDialog`.
Overwriting an existing file goes through the OS's own confirmation.
macOS and Windows were reviewed on the code path and documentation only
(runtime passes on real machines are still to be done by the user).

**System tray** — `nexus serve` shows a tray icon as soon as the server
is actually running (port bound, lock written): the menu has exactly two
entries, "Open dashboard" (opens the bound URL — `127.0.0.1` or
`::1` — with the OS opener) and "Quit", which stops the server
through the same graceful shutdown path as Ctrl-C (SSE clients closed,
running scans cancelled, `nexus.lock` released, exit 0). The icon
leaves the notification area before the process exits, in every clean
stop path.

- **Linux** — the icon speaks the freedesktop StatusNotifierItem
  protocol: KDE Plasma shows it natively; GNOME Shell requires the
  AppIndicator extension
  ([AppIndicator Support](https://extensions.gnome.org/extension/615/appindicator-support/),
  preinstalled on Ubuntu). Without a session bus or a tray host (SSH
  session, window manager without a tray), the failure is logged once
  and the server runs without the icon — never the other way around.
- **Headless servers** — start with `--no-tray` to skip the tray
  entirely (a single log line notes it); Ctrl-C and SIGTERM behave
  exactly as before.
- **macOS & Windows** — the `nexus serve` tray is a documented no-op
  for now: the server behaves exactly as before, and the desktop app
  has its own window with its own controls.

**Desktop bundles (macOS, Windows) ship unsigned** from GitHub Releases.
macOS: on first launch, right-click the app → Open (Gatekeeper). Windows:
SmartScreen → "More info" → "Run anyway". Verify any download against the
per-release `SHA256SUMS`, or stronger with artifact attestations:
`gh attestation verify <file> -R n3xusforge/nexus-katana`.

## Security

- **Local-first** — the HTTP server binds to `127.0.0.1` only; it never
  leaves loopback unless you explicitly opt in (`NEXUS_CONTAINER=1`
  inside a container), and a Host allowlist rejects unexpected `Host`
  headers (DNS-rebinding style requests).
- **GitHub mode is read-only by construction** — a GitHub App scoped to
  `Contents` + `Metadata` (no pushes, no issues, no webhooks),
  device-flow authentication, credentials stored in the OS keyring,
  revocable from GitHub at any time. What is downloaded, where it lives
  and how to delete it: [docs/github-mode.md](docs/github-mode.md).
- **Desktop bundles ship unsigned** (see Install for the first-launch
  steps) — verify downloads against `SHA256SUMS` or artifact
  attestations.
- Found a vulnerability? Report it **privately**, please — see
  [SECURITY.md](SECURITY.md).

## Structure

- `crates/core` — domain, git scanning, metrics, sources, migration
- `crates/store` — SQLite persistence (sqlx)
- `crates/api` — axum HTTP API and SSE, serves the built dashboard
- `crates/cli` — the `nexus` binary: serve, scan, doctor
- `crates/desktop` — Tauri v2 desktop shell, same core in-process
- `ui/` — Vite + Preact dashboard (embedded in the binary at build time)
- `tests/parity` — golden-master acceptance harness (deterministic
  fixtures + API captures), `tests/bench` — measured size/latency
  budgets enforced on every release

## Development

```bash
just check    # fmt + clippy + tests
just ci       # the exact CI gates, no network
just deny     # RustSec advisories gate via cargo-deny
just act      # replay the GitHub workflows locally (Docker + act required)
```

`just dev` builds the dashboard into `ui/dist`, then serves it with
`nexus serve` on http://127.0.0.1:8311 (Ctrl-C to stop). CI runs the Rust
job on Linux, macOS and Windows on every push and pull request. UI
changes also go through `npm run lint --prefix ui`, `npm run typecheck
--prefix ui` and `npm run test --prefix ui`.

See [CONTRIBUTING.md](CONTRIBUTING.md) for the full workflow.

## License

This project is licensed under **GPL-3.0-or-later** — GNU General
Public License v3.0 or any later version, at your choice. The full
text is in [LICENSE](LICENSE).

---

## Contributing

**Issues** are welcome (bugs, ideas) — in French or in English.
**Pull requests are not accepted for now**: they will be politely
closed without review. The details of the policy (and the "patches"
nuance) are in
[CONTRIBUTING.md](CONTRIBUTING.md).
