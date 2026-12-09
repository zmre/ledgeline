#!/usr/bin/env bash
# Regenerate the manual's display-type images (docs/reporter/images/lr-*.svg)
# from gallery.md over the invented books.journal. Run from anywhere, inside
# the dev shell (it needs hledger 2 on PATH). The date is pinned so the
# images come out the same every time.
#
# `render` writes charts only: the Table and Template examples in
# docs/reporter/display-types.md are written by hand from `query` and `embed`
# output, not by this script.
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo="$(cd "$here/../.." && pwd)"
cargo build -p ledgeline-reporter --manifest-path "$repo/Cargo.toml"
"$repo/target/debug/ledgeline-reporter" check "$here" --run
"$repo/target/debug/ledgeline-reporter" render "$here/gallery.md" \
    --root "$here" --dir "$repo/docs/reporter/images" --today 2026-12-08 --width 640
