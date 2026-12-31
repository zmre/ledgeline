#!/bin/sh
# Answers as `diskutil` does to what protected books ask of it, with images made
# and opened by `hdiutil`. For rehearsing the ASIF check: no test runs the real
# `diskutil`, except when a person starts `just locked-books-check-asif`.
set -u
PATH=/usr/bin:/bin:/usr/sbin:/sbin
said=$(mktemp -d) || exit 1
trap 'rm -r "$said"' EXIT

fail() {
    echo "Error: $1" >&2
    exit 1
}

case "$*" in
"image --stdinpassphrase create --encrypt blank --format ASIF --size 100m --volumeName "*)
    hdiutil create -quiet -encryption AES-256 -stdinpass -size 12m -fs APFS -volname "${11}" "${12}.dmg" 2>"$said/err" || fail "not made"
    mv "${12}.dmg" "${12}"
    ;;
"image --stdinpassphrase create blank --format ASIF --size 100m --volumeName "*)
    hdiutil create -quiet -size 12m -fs APFS -volname "${10}" "${11}.dmg" 2>"$said/err" || fail "not made"
    mv "${11}.dmg" "${11}"
    ;;
"image --stdinpassphrase --plist attach "*)
    if hdiutil attach -plist -noautoopen -stdinpass "$5" >"$said/out" 2>"$said/err"; then
        sed 's|<string>/dev/|<string>|' "$said/out"
    elif grep -q "Authentication error" "$said/err"; then
        fail "Incorrect passphrase"
    else
        fail "The disk image is corrupted"
    fi
    ;;
"eject "*)
    if ! hdiutil detach "$2" >"$said/out" 2>&1; then
        for process in $(lsof -w -t -- "$2"); do
            echo "Unmount was dissented by PID $process ($(ps -o comm= -p "$process"))" >&2
            exit 1
        done
        fail "not ejected"
    fi
    echo "Disk $2 ejected"
    ;;
*)
    echo "the stand-in doesn't know: $*" >&2
    exit 64
    ;;
esac
