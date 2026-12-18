# nexus-desktop — Tauri v2 app (SPEC-010)

The same application in a native window: it embeds the **in-process**
server (`nexus-api` + store + core) and loads the **same SPA** as the
web — no CSS, no desktop-specific route.

```
nexus-desktop (single process)
├── [1] lock <data_dir>/nexus.lock  → server/desktop cohabitation
├── [2] nexus-api (axum) on 127.0.0.1:0  (EPHEMERAL port)
├── [3] WebView → http://127.0.0.1:<port>   (SPEC-005 Host guard unchanged)
└── [4] invoke : pick_directory, reveal_data_dir, open_export_csv
```

## Server / desktop cohabitation — `<data_dir>/nexus.lock`

```jsonc
{ "pid": 1234, "port": 8311, "kind": "serve" | "desktop", "started_at": "…" }
```

| Situation at desktop launch | Behavior |
|---|---|
| lock absent or dead PID | lock created, in-process server started on `:0` |
| live `nexus serve` (kind=serve) | **no second server**: the window opens `http://127.0.0.1:<lock port>` directly (port validated by a `GET /api/summary` probe) |
| another live desktop | single-instance plugin (DBus): focus of the existing window, the new instance exits before `run` even runs |
| locked but unreadable lock | native error panel, **no data overwritten**, exit 1 |

**Cohabitation chain (single shared implementation `nexus_api::lock`)**:
`nexus serve` writes the lock **after its bind** — real port, whatever
`--port` (default 8311, `--port 0`, `--port N`) — and removes it at clean
shutdown (SIGINT/SIGTERM). A brutal shutdown (SIGKILL, crash) leaves the
lock: the live-PID check invalidates it at the next startup. The
desktop reads this lock and reuses **the recorded port** (validated by a
`GET /api/summary` probe) — never a constant. Defense in depth:
SQLite WAL + `busy_timeout=5000` (SPEC-004).

## Directories

- **Data**: standard OS root `nexus-katana` (`~/.local/share/`
  on Linux, `~/Library/Application Support/` on macOS,
  `%LOCALAPPDATA%` on Windows) — the same as the GitHub cache
  (SPEC-008/014): `<data_dir>/nexus.db`, `<data_dir>/nexus.lock`,
  `<data_dir>/mirrors/`. Override: `NEXUS_DATA_DIR`.
- **UI**: disk first (unchanged web, dev loop), resolved in
  order: `NEXUS_UI_DIST`, `<cwd>/ui/dist` (repository root),
  `<cwd>/../../ui/dist` (launched from `crates/desktop`),
  `<exe>/ui/dist`, `<exe>/../ui/dist`, `<exe>/../../ui/dist`.
  SPEC-016: if NONE of these candidates contains an `index.html`
  (packaged binary — the AppImage carries no on-disk `ui/dist`),
  the UI EMBEDDED in the binary (nexus-api build table) is served
  as the last resort; the clear message only remains for a binary
  compiled without `ui/dist`.

## CSV export — the system browser (SPEC-041)

The Export CSV buttons (dashboard rail, project page) produce the
SAME download as on the web: the desktop WebView has no
download handler and no new window, so the click goes through
the `open_export_csv` IPC command — a SCOPED bridge, not a
general URL opener:

- the UI only transmits the **path** (`/api/export/csv`, no query
  since SPEC-046) — never an arbitrary URL: the origin
  `http://127.0.0.1:<ephemeral port>` is rebuilt on the desktop side,
  from the `main` window's URL (the port never crossed the IPC);
- validation BEFORE any spawn: `http` scheme, `127.0.0.1` host, exact
  `/api/export/csv` path — everything else is refused without launching any
  process;
- opened by the standard OS tool (the same table as
  `reveal_data_dir` and the tray of `nexus serve`): the user's real
  browser does the download, exactly as on the web
  (same headers, same flow); the app window does not change;
- failure (tool missing, window already closed at the end of shutdown): one
  log line, NON-fatal — rejected promise, no new dialog.

Expected behavior per OS:

| OS | Tool | Validation |
|---|---|---|
| Linux/BSD | `xdg-open` | reference gate (desktop manual pass) |
| macOS | `open` | stays manual (pass on a real machine) |
| Windows | `explorer` | stays manual (pass on a real machine) |

The ephemeral port may enter the browser history: on the
next session, the entry is dead (no server on that port) — the
same behavior already accepted for the tray's "Open dashboard"
(SPEC-040). The web, on its side, does not change: the browser keeps its
tab, the URL is identical byte for byte.

## Linux (WebKitGTK)

**Runtime** packages: `libwebkit2gtk-4.1`, `libgtk-3`.
**Build** packages (desktop CI, SPEC-012):
`libwebkit2gtk-4.1-dev libgtk-3-dev libayatana-appindicator3-dev`.

## Build

```sh
cargo build --release -p nexus-desktop   # binary target/release/nexus-desktop
```

Bundling (SPEC-011): `bundle.active = true` in `tauri.conf.json`,
Linux target = AppImage (`cargo tauri build --bundles appimage`, the release
workflow's `packages-linux` job — linuxdeploy is downloaded by the
bundler). Phase v1: **unsigned** (SPEC-011 strategy); the updater stays
disabled (`createUpdaterArtifacts: false`, no signing key).

## AppImage verification — entry + embedded icons

The bundler generates the `.desktop` entry **inside** the AppImage at build,
from `tauri.conf.json`: `Name=nexus` (derived from the productName —
renaming the launcher display would require a dedicated bundler
config, out of scope), `Exec=nexus-desktop`, `Icon=nexus-desktop`,
`Terminal=false`, no `Categories` (bundler default, noted). The
embedded icons are the real `bundle.icon` set — the
"double slash" artwork (`packaging/icons/`), never again the green flat fill.

Verification at every build (release manual pass):

```sh
cargo tauri build --bundles appimage -- --profile dist
./target/dist/bundle/appimage/nexus_<version>_amd64.AppImage \
  --appimage-extract
# The generated entry MUST be in the squashfs:
find squashfs-root -name '*.desktop'
#   squashfs-root/nexus.desktop
#   squashfs-root/usr/share/applications/nexus.desktop
# The icons MUST be the real artwork (multi-colored, not a flat fill):
find squashfs-root/usr/share/icons -name '*.png'
#   hicolor 32x32 / 64x64 / 128x128 / 256x256@2 / 512x512 …
rm -rf squashfs-root
```

Note: the AppImage bundler also deploys the WebView libraries
(libtwebkit2gtk & co, ~300 MB uncompressed) — existing bundler
behavior, independent of the icon set.
