#!/usr/bin/env bash
# Regenerate assets/dmg/background.tiff, the picture in the macOS DMG's window,
# from graphics-sources/dmg-background.svg. Run by hand on a Mac (`just dmg-art`)
# after the SVG changes, look at the result, and commit both.
#
# One TIFF holds the picture at 1x and 2x, so Finder draws it sharp on a Retina
# display and at the right size on any other. `tiffutil`, which pairs them, is
# part of macOS.
#
#   Usage: scripts/gen-dmg-art.sh [preview.png]
#
# With a file name, also write a mock-up of the window: the picture with the
# icons and their names drawn on top, names black in the left half and white in
# the right half, since Finder may use either.
#
# Needs `resvg`, `magick` and $DMG_FONTS (Inter), all from `nix develop .#dmg`.
set -euo pipefail
cd "$(dirname "$0")/.."

src=graphics-sources/dmg-background.svg
out=assets/dmg/background.tiff
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

render() { # <scale> <output.png>
    # Only the pinned font, so the picture is the same on every Mac.
    resvg --skip-system-fonts --use-fonts-dir "${DMG_FONTS:?run this in nix develop .#dmg}" \
        --zoom "$1" "$src" "$2"
}
render 1 "$tmp/background.png"
render 2 "$tmp/background@2x.png"

# tiffutil goes by the `@2x` name: without it, the larger picture is taken for
# a bigger one rather than a sharper one.
/usr/bin/tiffutil -cathidpicheck "$tmp/background.png" "$tmp/background@2x.png" -out "$tmp/both.tiff"
/usr/bin/tiffutil -lzw "$tmp/both.tiff" -out "$out"
echo "Wrote $out"

[ $# -gt 0 ] || exit 0

# At 2x. An app's 1024px picture is its whole icon, so it is drawn at 96pt.
# The Applications folder is drawn by macOS, so it is a plain box here.
icon() { # <x> <y> <name> <picture or ''>
    if [ -n "$4" ]; then
        magick "$tmp/preview.png" \( "$4" -resize 192x192 \) \
            -geometry "+$(($1 * 2 - 96))+$(($2 * 2 - 96))" -composite "$tmp/preview.png"
    else
        magick "$tmp/preview.png" -fill '#6FB7E9' -draw "roundrectangle \
            $(($1 * 2 - 84)),$(($2 * 2 - 66)) $(($1 * 2 + 84)),$(($2 * 2 + 70)) 14,14" "$tmp/preview.png"
    fi
    local ink=black
    [ "$1" -lt 360 ] || ink=white
    magick "$tmp/preview.png" -font "$DMG_FONTS/Inter.ttc" -pointsize 24 -fill "$ink" \
        -gravity north -annotate "+$(($1 * 2 - 720))+$(($2 * 2 + 110))" "$3" "$tmp/preview.png"
}
cp "$tmp/background@2x.png" "$tmp/preview.png"
icon 180 126 "Ledgeline" assets/ledgeline.png
icon 540 126 "Applications" ""
icon 180 352 "Ledgeline Invoicer" assets/invoicer/ledgeline-invoicer.png
icon 540 352 "Ledgeline Reporter" assets/reporter/ledgeline-reporter.png
cp "$tmp/preview.png" "$1"
echo "Wrote $1"
