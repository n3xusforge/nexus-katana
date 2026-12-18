#!/usr/bin/env python3
# Assembles a macOS .icns from the PNGs rendered by rsvg-convert
# (SPEC-039, M8). Python stdlib only: no package to install.
#
#   ./make-icns.py -o crates/desktop/icons/icon.icns \
#       16:icon-16.png 32:icon-32.png 64:icon-64.png 128:icon-128.png \
#       256:icon-256.png 512:icon-512.png 1024:icon-1024.png
#
# ICNS format: "icns" + total length (u32 BE), then type+length+data
# chunks. Sizes ≥ 16 carry PNGs (encoding accepted by macOS for ALL these
# codes since 10.7 — this is what png2icns & co produce). Codes:
# icp4=16, icp5=32, icp6=64, ic07=128, ic08=256, ic09=512, ic10=1024.

import struct
import sys
from pathlib import Path

TYPES = {16: b"icp4", 32: b"icp5", 64: b"icp6", 128: b"ic07",
         256: b"ic08", 512: b"ic09", 1024: b"ic10"}


def main() -> int:
    args = sys.argv[1:]
    if "-o" not in args:
        print("usage: make-icns.py -o OUT.icns SIZE:PNG …", file=sys.stderr)
        return 2
    out = Path(args[args.index("-o") + 1])
    pairs = args[args.index("-o") + 2:]
    if not pairs:
        print("no SIZE:PNG entries", file=sys.stderr)
        return 2

    chunks = b""
    for pair in pairs:
        size_s, png_s = pair.split(":", 1)
        size = int(size_s)
        data = Path(png_s).read_bytes()
        code = TYPES[size]
        chunks += code + struct.pack(">I", len(data) + 8) + data

    blob = b"icns" + struct.pack(">I", len(chunks) + 8) + chunks
    out.write_bytes(blob)
    print(f"{out}: {len(blob)} bytes, {len(pairs)} sizes")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
