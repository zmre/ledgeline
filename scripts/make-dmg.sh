#!/usr/bin/env bash
# Build the one macOS DMG that holds all three apps.
#
#   Usage: scripts/make-dmg.sh <version> <arch> <folder holding the three .apps>
#
# Writes dist/Ledgeline-<version>-<arch>.dmg. It neither signs nor publishes:
# the release workflow signs the apps before this and the DMG after it. Locally,
# `just package-dmg` runs it.
#
# The window's picture and icon positions (scripts/dmg-layout.py) are a nicety
# and must not cost a release. If laying the window out fails, the DMG is built
# without them: the same three apps and Applications shortcut in a plain window,
# with a warning. Set DMG_REQUIRE_LAYOUT=1 to fail instead, as a rehearsal should.
#
# bash 3.2, as macOS ships.
set -euo pipefail

usage="usage: make-dmg.sh <version> <arch> <apps folder>"
version="${1:?$usage}"
arch="${2:?$usage}"
apps=$(cd "${3:?$usage}" && pwd)
cd "$(dirname "$0")/.."

volume="Ledgeline $version"
out="dist/Ledgeline-$version-$arch.dmg"
tmp=$(mktemp -d)
mounted=""

# A runner's malware scanner or indexer can hold a volume for a moment.
detach() { # <mount point>
    local try
    for try in 1 2 3 4 5; do
        hdiutil detach "$1" >/dev/null 2>&1 && return 0
        sleep "$try"
    done
    hdiutil detach -force "$1"
}

cleanup() {
    [ -z "$mounted" ] || detach "$mounted" || true
    rm -rf "$tmp"
}
trap cleanup EXIT

# Sets $mounted.
attach() { # <image> <-readonly|-readwrite>
    mounted=$(hdiutil attach "$1" "$2" -nobrowse -noautoopen | awk -F'\t' 'END { print $NF }')
    [ -d "$mounted" ]
}

release_volume() {
    detach "$mounted" && mounted=""
}

# The picture is found by the volume's name, so the image must be mounted under
# its own, not the "Ledgeline X.Y.Z 1" a second volume of that name gets.
under_its_own_name() {
    [ "$mounted" = "/Volumes/$volume" ] && return 0
    echo "make-dmg: another volume called \"$volume\" is open; eject it and try again" >&2
    return 1
}

layout_tool() { # <write|check> <volume>
    nix develop --accept-flake-config .#dmg -c python3 scripts/dmg-layout.py "$1" "$2"
}

# --- What goes in -------------------------------------------------------------

staging="$tmp/root"
mkdir -p "$staging/.background" dist
for app in "Ledgeline" "Ledgeline Invoicer" "Ledgeline Reporter"; do
    [ -d "$apps/$app.app" ] || { echo "make-dmg: no $app.app in $apps" >&2; exit 1; }
    # `ditto`, not `cp -R`: the apps are signed and stapled, and ditto is the
    # copier Apple documents as keeping everything that carries, extended
    # attributes included. Losing them gives a DMG whose app is un-notarized on
    # the user's Mac only.
    ditto "$apps/$app.app" "$staging/$app.app"
done
ln -s /Applications "$staging/Applications"
cp assets/dmg/background.tiff "$staging/.background/background.tiff"

# --- With the window laid out -------------------------------------------------

# Chained with `&&`: `set -e` does nothing inside a function called from `if`.
build_with_layout() {
    hdiutil create -volname "$volume" -srcfolder "$staging" -fs HFS+ \
        -format UDRW -ov "$tmp/writable.dmg" \
        && attach "$tmp/writable.dmg" -readwrite \
        && under_its_own_name \
        && layout_tool write "$mounted" \
        && release_volume \
        && hdiutil convert "$tmp/writable.dmg" -format UDZO -ov -o "$out" \
        && attach "$out" -readonly \
        && layout_tool check "$mounted" \
        && release_volume
}

if build_with_layout; then
    echo "make-dmg: built $out"
    exit 0
fi

# --- Without it ---------------------------------------------------------------

[ -z "$mounted" ] || release_volume
rm -f "$out"
if [ "${DMG_REQUIRE_LAYOUT:-}" = "1" ]; then
    echo "make-dmg: the window could not be laid out (DMG_REQUIRE_LAYOUT=1)" >&2
    exit 1
fi
echo "::warning::The DMG's window could not be laid out, so this one opens as a plain window."
hdiutil create -volname "$volume" -srcfolder "$staging" -fs HFS+ -format UDZO -ov "$out"
echo "make-dmg: built $out, without a window layout"
