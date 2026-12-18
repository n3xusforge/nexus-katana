#!/usr/bin/env bash
# SPEC-055 — the latest.json feed of the desktop updater (SPEC-053/054).
#
# The HOMEMADE jq script — the user's fixed decision (2026-12-14): NOT
# tauri-action. A PURE FUNCTION: every value arrives as an argument, the
# output is DETERMINISTIC (jq -S: sorted keys — the same input yields the
# same JSON, byte for byte).
#
#   - version   = the WORKSPACE version (Cargo.toml — the SPEC-044 single
#                 source, read by the caller and passed here);
#   - signature = the FULL CONTENT of the .sig file (minisign, produced by
#                 createUpdaterArtifacts) — the updater compares the
#                 embedded signature, not a path;
#   - platforms: linux-x86_64 = the .AppImage; windows-x86_64 = the NSIS
#                 setup; darwin-aarch64 AND darwin-x86_64 = the SAME
#                 universal .app.tar.gz (two keys, one asset);
#   - notes/pub_date = the release's own (ISO 8601).
#
# The caller (workflows/latest-json.yml) does the discovery (which
# release, which asset names) and passes the concrete values; this script
# only composes and normalizes.

set -euo pipefail

usage() {
    echo "usage: latest-json.sh --version V --notes-file F --pub-date ISO \\"
    echo "       --sig-tarball F --url-tarball U --sig-nsis F --url-nsis U \\"
    echo "       --sig-appimage F --url-appimage U [--out FILE]"
    exit 2
}

version="" notes_file="" pub_date=""
sig_tarball="" url_tarball="" sig_nsis="" url_nsis="" sig_appimage="" url_appimage=""
out=""

while [ $# -gt 0 ]; do
    case "$1" in
        --version) version="$2"; shift 2 ;;
        --notes-file) notes_file="$2"; shift 2 ;;
        --pub-date) pub_date="$2"; shift 2 ;;
        --sig-tarball) sig_tarball="$2"; shift 2 ;;
        --url-tarball) url_tarball="$2"; shift 2 ;;
        --sig-nsis) sig_nsis="$2"; shift 2 ;;
        --url-nsis) url_nsis="$2"; shift 2 ;;
        --sig-appimage) sig_appimage="$2"; shift 2 ;;
        --url-appimage) url_appimage="$2"; shift 2 ;;
        --out) out="$2"; shift 2 ;;
        *) echo "latest-json.sh: unknown argument $1" >&2; usage ;;
    esac
done

for required in version notes_file pub_date sig_tarball url_tarball \
                sig_nsis url_nsis sig_appimage url_appimage; do
    if [ -z "${!required}" ]; then
        echo "latest-json.sh: missing --${required//_/-}" >&2
        usage
    fi
done

for sig in "$sig_tarball" "$sig_nsis" "$sig_appimage"; do
    if [ ! -s "$sig" ]; then
        echo "latest-json.sh: the signature file '$sig' is absent or empty \
(the signing chain failed — refusing to publish a feed without it)" >&2
        exit 1
    fi
done

    # SPEC-055 (the dry-run fix): trim/0 exists only in jq >= 1.7 — the
    # ubuntu-22.04 runner ships jq 1.6 and the feed died on 11 compile
    # errors. The def re-implements it with gsub (jq >= 1.5) so the
    # program compiles on 1.6 AND 1.7 (on 1.7 the def SHADOWS the
    # builtin with identical behavior — one definition, shared).
    json="$(jq -n -S \
    --arg version "$version" \
    --rawfile notes "$notes_file" \
    --arg pub_date "$pub_date" \
    --rawfile sig_tarball "$sig_tarball" \
    --arg url_tarball "$url_tarball" \
    --rawfile sig_nsis "$sig_nsis" \
    --arg url_nsis "$url_nsis" \
    --rawfile sig_appimage "$sig_appimage" \
    --arg url_appimage "$url_appimage" \
    'def trim: gsub("^\\s+|\\s+$"; "");
    {
        version: ($version | trim),
        notes: ($notes | trim),
        pub_date: ($pub_date | trim),
        platforms: {
            "darwin-aarch64": {
                signature: ($sig_tarball | trim),
                url: ($url_tarball | trim)
            },
            "darwin-x86_64": {
                signature: ($sig_tarball | trim),
                url: ($url_tarball | trim)
            },
            "linux-x86_64": {
                signature: ($sig_appimage | trim),
                url: ($url_appimage | trim)
            },
            "windows-x86_64": {
                signature: ($sig_nsis | trim),
                url: ($url_nsis | trim)
            }
        }
    }')"

if [ -n "$out" ]; then
    printf '%s\n' "$json" > "$out"
else
    printf '%s\n' "$json"
fi
