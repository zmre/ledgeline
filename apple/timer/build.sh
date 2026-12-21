#!/usr/bin/env bash
# Compiles Ledgeline Timer and assembles "Ledgeline Timer.app". No signing:
# the caller signs (flake.nix with rcodesign, `just timer` with codesign).
#
# Usage: apple/timer/build.sh --out DIR --ffi DIR [--version V] [--icns FILE] [--assets-car FILE]
#   --out DIR         where "Ledgeline Timer.app" is written (replaced)
#   --ffi DIR         the Rust side: DIR/lib/libinvoicer_ffi.a and the UniFFI
#                     bindings generated from it in DIR/swift/ (invoicer_ffi.swift,
#                     invoicer_ffiFFI.h, invoicer_ffiFFI.modulemap)
#   --version V       CFBundleShortVersionString (default: the workspace's)
#   --icns FILE       the flat icon (the Invoicer's), optional
#   --assets-car FILE the layered icon (the Invoicer's Assets.car), optional
#
# Environment:
#   TIMER_SDK   the apple-sdk to build against (nixpkgs `apple-sdk_27`). Required.
#   SWIFTC      swiftc to use (default: the one on PATH, nixpkgs' swift)
#
# Every SDK variable is set here, from TIMER_SDK, rather than trusted from
# the caller. nixpkgs' swiftc links through its cc-wrapper clang, which reads
# DEVELOPER_DIR_<target> and otherwise falls back to its own apple-sdk-14.4:
# the binary would compile against SDK 27 and record "sdk 14.4", and AppKit
# picks its linked-on-or-after behaviour from that field. The build fails if
# the recorded SDK is not TIMER_SDK's.
set -euo pipefail
# macOS /bin/bash is 3.2, where an empty array is "unbound" under set -u:
# arrays that may be empty expand as ${a[@]+"${a[@]}"}.

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"

die() { printf 'apple/timer/build.sh: %s\n' "$*" >&2; exit 1; }

OUT="" FFI="" VERSION="" ICNS="" ASSETS_CAR=""
while [[ $# -gt 0 ]]; do
    case "$1" in
        --out) OUT="$2"; shift 2 ;;
        --ffi) FFI="$2"; shift 2 ;;
        --version) VERSION="$2"; shift 2 ;;
        --icns) ICNS="$2"; shift 2 ;;
        --assets-car) ASSETS_CAR="$2"; shift 2 ;;
        *) die "unknown argument: $1" ;;
    esac
done
[[ -n "$OUT" ]] || die "--out is required"
[[ -n "$FFI" ]] || die "--ffi is required"
[[ -f "$FFI/lib/libinvoicer_ffi.a" ]] || die "no $FFI/lib/libinvoicer_ffi.a"
[[ -f "$FFI/swift/invoicer_ffi.swift" ]] || die "no $FFI/swift/invoicer_ffi.swift"
[[ -n "${TIMER_SDK:-}" && -d "$TIMER_SDK" ]] || die "TIMER_SDK must name an apple-sdk (nixpkgs apple-sdk_27)"
if [[ -z "$VERSION" ]]; then
    VERSION="$(sed -n '/^\[workspace.package\]/,/^\[/s/^version *= *"\(.*\)"/\1/p' "$ROOT/Cargo.toml" | head -1)"
fi
[[ -n "$VERSION" ]] || die "no version (pass --version)"

SWIFTC="${SWIFTC:-$(command -v swiftc || true)}"
[[ -n "$SWIFTC" ]] || die "swiftc not found (nixpkgs swift)"

# --- SDK ----------------------------------------------------------------------
SDKROOT="$TIMER_SDK/Platforms/MacOSX.platform/Developer/SDKs/MacOSX.sdk"
[[ -d "$SDKROOT" ]] || die "no MacOSX.sdk in $TIMER_SDK"
SDK_VERSION="$(grep -o '"Version" *: *"[0-9.]*"' "$SDKROOT/SDKSettings.json" | head -1 | grep -o '[0-9.]*"$' | tr -d '"' || true)"
[[ -n "$SDK_VERSION" ]] || die "cannot read the SDK version from $SDKROOT/SDKSettings.json"
export SDKROOT
export DEVELOPER_DIR="$TIMER_SDK"
export DEVELOPER_DIR_arm64_apple_darwin="$TIMER_SDK"
# The cc-wrapper warns about any target but its own; this one is deliberate.
export NIX_CC_WRAPPER_SUPPRESS_TARGET_WARNING=1

TARGET="arm64-apple-macos14.0"
WORK="$OUT/.timer-build"
APP="$OUT/Ledgeline Timer.app"
rm -rf "$WORK" "$APP"
mkdir -p "$WORK/modules"

# An explicit module cache: a nix build's HOME is not writable.
COMMON=(-O -target "$TARGET" -sdk "$SDKROOT" -module-cache-path "$WORK/module-cache")

# --- The TimerFFI module ------------------------------------------------------
# The generated bindings are a module of their own, so they keep the Swift 5
# language mode UniFFI writes them for while the app is checked as Swift 6.
# Every crate's bindings UniFFI wrote (library mode writes one set per UniFFI
# crate linked into the library; today that is invoicer_ffi alone). Headers
# and module maps go to a writable copy: clang may write beside a module map,
# and a store path is read-only.
mkdir -p "$WORK/ffi"
cp "$FFI"/swift/*.h "$FFI"/swift/*.modulemap "$WORK/ffi/"
FFI_FLAGS=(-I "$WORK/ffi")
for map in "$WORK"/ffi/*.modulemap; do
    FFI_FLAGS+=(-Xcc "-fmodule-map-file=$map")
done
FFI_SOURCES=("$FFI"/swift/*.swift)
# What the Rust staticlib needs from the system (FSEvents for the watcher,
# Security and SystemConfiguration for the std pieces).
LINK_FLAGS=(
    -L "$FFI/lib" -linvoicer_ffi
    -framework CoreFoundation -framework CoreServices
    -framework Security -framework SystemConfiguration
)
echo "TimerFFI: the UniFFI bindings in $FFI"

"$SWIFTC" "${COMMON[@]}" -swift-version 5 -wmo -parse-as-library \
    -module-name TimerFFI -emit-library -static \
    -emit-module -emit-module-path "$WORK/modules/TimerFFI.swiftmodule" \
    ${FFI_FLAGS[@]+"${FFI_FLAGS[@]}"} \
    -o "$WORK/libTimerFFI.a" "${FFI_SOURCES[@]}"

# --- The app ------------------------------------------------------------------
"$SWIFTC" "${COMMON[@]}" -swift-version 6 -wmo \
    -module-name LedgelineTimer \
    -I "$WORK/modules" ${FFI_FLAGS[@]+"${FFI_FLAGS[@]}"} \
    -L "$WORK" -lTimerFFI ${LINK_FLAGS[@]+"${LINK_FLAGS[@]}"} \
    -framework AppKit -framework Carbon -framework ServiceManagement \
    -Xlinker -dead_strip \
    -o "$WORK/ledgeline-timer" \
    "$SCRIPT_DIR"/Sources/*.swift

BIN="$WORK/ledgeline-timer"
# otool's output is read once into a variable and parsed from there. Piped
# into a reader that stops early (`awk … exit`, `grep -q`), otool dies of
# SIGPIPE: under pipefail that failed the build now and then, and in an `if`
# it turned a match into a pass. Here an otool failure stops the build.
load_commands="$(otool -l "$BIN")"
linked="$(otool -L "$BIN")"
build_version="$(awk '/LC_BUILD_VERSION/{found=1} found && /sdk/{print $2; exit}' <<<"$load_commands")"
minos="$(awk '/LC_BUILD_VERSION/{found=1} found && /minos/{print $2; exit}' <<<"$load_commands")"
# Each LC_RPATH's `path` line (two lines after its `cmd`).
rpaths="$(awk '/cmd LC_RPATH/{rpath=NR} rpath && NR == rpath + 2 {print $2}' <<<"$load_commands")"
echo "ledgeline-timer: minos $minos, sdk $build_version"
[[ "$build_version" == "$SDK_VERSION" ]] \
    || die "the binary records sdk $build_version, not $SDK_VERSION (the cc-wrapper fell back to its own SDK)"
[[ "$minos" == "14.0" ]] || die "the binary records minos $minos, not 14.0"
# Only system libraries: the Swift runtime from /usr/lib/swift, frameworks.
# The first line of `otool -L` is the binary's own path.
libraries="${linked#*$'\n'}"
if [[ "$libraries" == */nix/store* || "$rpaths" == */nix/store* ]]; then
    printf '%s\n' "$linked" "rpaths:" "$rpaths" >&2
    die "ledgeline-timer references /nix/store; it would not run on another Mac"
fi

# --- The bundle ---------------------------------------------------------------
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$BIN" "$APP/Contents/MacOS/ledgeline-timer"
sed "s/@version@/$VERSION/g" "$SCRIPT_DIR/Info.plist.in" > "$APP/Contents/Info.plist"
# plutil is not in nixpkgs; lint where it exists (a local build).
if command -v plutil >/dev/null; then plutil -lint "$APP/Contents/Info.plist" >/dev/null; fi
printf 'APPL????' > "$APP/Contents/PkgInfo"
[[ -z "$ICNS" ]] || cp "$ICNS" "$APP/Contents/Resources/ledgeline-invoicer.icns"
[[ -z "$ASSETS_CAR" ]] || cp "$ASSETS_CAR" "$APP/Contents/Resources/Assets.car"
chmod -R u+w "$APP"
rm -rf "$WORK"
echo "$APP"
