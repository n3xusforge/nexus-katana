# packaging/icons — source artwork of the app icon

`nexus-katana.svg` is the **single artwork source** of the
"double slash" icon (two parallel katana cuts, green `#34d399` /
purple `#a78bfa`, kissaki tips, light halo, dark tile `#0e1216`),
drawn by hand from the design-validated reference
(`.dev/specs/assets/spec-39/icone-ref/double-slash.jpg`, outside git).
Every PNG derives from it by export, never by retouching.

## Export — the exact chain (reproducible)

Tools: `rsvg-convert` (librsvg) for the PNGs, ImageMagick for the
`.ico`, `make-icns.py` (Python stdlib, no dependency) for the
`.icns`. From the repository root:

```sh
# 1. hicolor PNGs (7 sizes) — installed under /usr/share/icons/hicolor/
for s in 16 24 32 48 64 128 256; do
  mkdir -p packaging/icons/hicolor/${s}x${s}/apps
  rsvg-convert -w $s -h $s packaging/icons/nexus-katana.svg \
    -o packaging/icons/hicolor/${s}x${s}/apps/nexus-katana.png
done

# 1 bis. Tray glyph (bare SNI icon: WITHOUT the tile) — derived from the SAME
# drawing as the artwork source, viewBox cropped to the glyph
# (nexus-katana-tray.svg). Both PNGs are embedded in the CLI binary
# by include_bytes! (crates/cli/src/tray.rs) — 24 px and 32 px:
rsvg-convert -w 24 -h 24 packaging/icons/nexus-katana-tray.svg \
  -o packaging/icons/tray/nexus-katana-tray-24.png
rsvg-convert -w 32 -h 32 packaging/icons/nexus-katana-tray.svg \
  -o packaging/icons/tray/nexus-katana-tray-32.png

# 2. Tauri set (same names/paths as SPEC-010 — real content)
rsvg-convert -w 32  -h 32  packaging/icons/nexus-katana.svg -o crates/desktop/icons/32x32.png
rsvg-convert -w 64  -h 64  packaging/icons/nexus-katana.svg -o crates/desktop/icons/64x64.png
rsvg-convert -w 128 -h 128 packaging/icons/nexus-katana.svg -o crates/desktop/icons/128x128.png
rsvg-convert -w 256 -h 256 packaging/icons/nexus-katana.svg -o crates/desktop/icons/128x128@2x.png
rsvg-convert -w 512 -h 512 packaging/icons/nexus-katana.svg -o crates/desktop/icons/icon.png

# 3. icon.ico — 6 sizes (16, 24, 32, 48, 64, 256), a single call
#    (render the 6 PNGs into a work folder first)
magick 16.png 24.png 32.png 48.png 64.png 256.png crates/desktop/icons/icon.ico

# 4. icon.icns — 7 PNG entries (16→1024), icp4/icp5/icp6/
#    ic07/ic08/ic09/ic10 chunks
./packaging/icons/make-icns.py -o crates/desktop/icons/icon.icns \
  16:16.png 32:32.png 64:64.png 128:128.png 256:256.png 512:512.png 1024:1024.png
```

## 16 px legibility

The tray size is the exit criterion: the two cuts stay
distinct at 16×16 (see the render proof in the branch review).
The glyph is deliberately thick (~9-13% of the viewBox per blade) and the
halo is a low-opacity border — invisible at 16 px, it does not dirty
the small sizes. No "simplified" variant: one single
source, one single export.

## `nexus-katana-tray.svg` — the tray glyph

Derived from the artwork source (SAME drawings, SAME colors, SAME halo)
with one single difference: the dark tile is removed — SNI
(StatusNotifierItem) icons are bare, not app tiles. Square
viewBox cropped on the measured glyph (trim of the 1024 render, ~4% margin:
the host draws the pixmap at its exact size). Exports embedded in the
CLI binary for the tray icon of `nexus serve` (step 1 bis of the
chain above); a CLI test freezes the contractual dimensions
(24/32) and the background transparency.

## Install per channel

- **PKGBUILD / .deb / .rpm**: the 7 hicolor PNGs →
  `/usr/share/icons/hicolor/<size>/apps/nexus-katana.png` (mode 644);
  the `.desktop` entry (sibling of this folder:
  `packaging/nexus-katana.desktop`) references `Icon=nexus-katana`.
- **Tauri**: `tauri.conf.json → bundle.icon` points at the
  `crates/desktop/icons/` set (unchanged in its list, content replaced).
