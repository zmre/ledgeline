#!/usr/bin/env bash
# Build the Ledgeline iOS/iPadOS apps (plan 42; the invoicer: plan 51).
# Modelled on mbr's apple/ios/build.sh.
#
# Usage: apple/ios/build.sh [--app ledgeline|invoicer] [MODE]
#   rust     SPA + Rust staticlibs + Swift bindings + xcframework
#   build    ...then the simulator app (Debug Swift); the default mode
#   run      ...then boot a simulator, install and launch it
#   device   ...a signed Release build for a device instead
#   install  install the last `device` build on $LEDGELINE_IOS_DEVICE and
#            launch it (no build)
#   test     ...run the Swift unit tests (LedgelineTests) on the simulator
#
# --app picks the app (default: ledgeline; LEDGELINE_IOS_APP works too). Both
# are targets of the one XcodeGen project and share apple/ios/Shared; each
# has its own bundle id, scheme, FFI crate, xcframework, bindings folder and
# SPA. The invoicer's half (plan 51 phase 2) is laid out below but not wired
# yet: it needs crates `invoicer-ffi` and scripts/ios-check.sh building it.
#
# Environment:
#   LEDGELINE_SIM_DEVICE            simulator for `run` (default: "iPhone 17")
#   LEDGELINE_IOS_DEVICE            device UDID (`xcrun devicectl list devices`):
#                                   `device` builds for it and registers it with
#                                   the team; `install` needs it
#   LEDGELINE_IOS_NO_SIGN           with `device`: compile and link, don't sign
#   LEDGELINE_IOS_SKIP_SPA          skip `bun run build` (reuse web/build as is)
#   LEDGELINE_XCODE_DEVELOPER_DIR   Xcode's Developer dir
#                                   (default: /Applications/Xcode.app/Contents/Developer)
#
# The Rust staticlib is ALWAYS a release build, whatever the Swift
# configuration: rust-embed bakes the SPA into release builds only, and a
# debug build would read `crates/ledgeline-server/spa/` from disk at run time,
# a path that does not exist on a phone.
#
# Runs inside `nix develop` (re-execs itself there if the iOS rust targets are
# missing). The cross-compile shims are scripts/ios-check.sh's; xcodebuild runs
# with the nix shell scrubbed from its environment.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROJECT_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
XCODE_DEV="${LEDGELINE_XCODE_DEVELOPER_DIR:-/Applications/Xcode.app/Contents/Developer}"
DERIVED="$PROJECT_ROOT/target/ios-derived-data"

usage() {
    echo "usage: $0 [--app ledgeline|invoicer] [rust|build|run|device|install|test]" >&2
    exit 2
}

APP_NAME="${LEDGELINE_IOS_APP:-ledgeline}"
MODE=build
while [[ $# -gt 0 ]]; do
    case "$1" in
        --app)
            [[ $# -ge 2 ]] || usage
            APP_NAME="$2"
            shift 2
            ;;
        --app=*)
            APP_NAME="${1#--app=}"
            shift
            ;;
        rust | build | run | device | install | test)
            MODE="$1"
            shift
            ;;
        *) usage ;;
    esac
done
# The re-exec inside `nix develop` below passes the parsed choice on.
export LEDGELINE_IOS_APP="$APP_NAME"

# Everything that differs between the apps.
#   BUNDLE_ID      what simctl/devicectl launch
#   SCHEME         the Xcode target and scheme (project.yml)
#   FFI_CRATE      the staticlib crate, and the features it is built with
#   LIB            its staticlib's file name
#   XCFRAMEWORK    what project.yml links (apple/ios/<name>.xcframework)
#   GENERATED      where the UniFFI Swift goes (checked in)
#   BINDINGS       the files UniFFI writes there, per crate in the library
#   SPA_DIR        the SPA the staticlib embeds (built first)
case "$APP_NAME" in
    ledgeline)
        BUNDLE_ID=com.zmre.ledgeline.ios
        SCHEME=Ledgeline
        FFI_CRATE=ledgeline-ffi
        FFI_FEATURES=mobile
        LIB=libledgeline_ffi.a
        XCFRAMEWORK=LedgelineFFI
        GENERATED="$SCRIPT_DIR/Generated"
        BINDINGS=(ledgeline_ffi.swift ledgeline_ffiFFI.h ledgeline_ffiFFI.modulemap)
        SPA_DIR=web
        ;;
    invoicer)
        # Plan 51 (V1, V5): not buildable until invoicer-ffi lands. The
        # library links ledgeline-ffi's `transport`, so UniFFI's library mode
        # writes both crates' Swift; both header/modulemap pairs go into the
        # xcframework (see step 4).
        BUNDLE_ID=com.zmre.ledgeline.invoicer.ios
        SCHEME=Invoicer
        FFI_CRATE=invoicer-ffi
        FFI_FEATURES=
        LIB=libinvoicer_ffi.a
        XCFRAMEWORK=InvoicerFFI
        GENERATED="$SCRIPT_DIR/Generated/Invoicer"
        BINDINGS=(
            invoicer_ffi.swift invoicer_ffiFFI.h invoicer_ffiFFI.modulemap
            ledgeline_ffi.swift ledgeline_ffiFFI.h ledgeline_ffiFFI.modulemap
        )
        SPA_DIR=invoicer/web
        ;;
    *)
        echo "error: unknown app '$APP_NAME' (ledgeline or invoicer)" >&2
        usage
        ;;
esac
DEVICE_APP="$DERIVED/Build/Products/Release-iphoneos/$SCHEME.app"

xcrun_xcode() { DEVELOPER_DIR="$XCODE_DEV" /usr/bin/xcrun "$@"; }

# `install` builds nothing: it needs no nix shell.
if [[ "$MODE" == "install" ]]; then
    if [[ -z "${LEDGELINE_IOS_DEVICE:-}" ]]; then
        echo "error: set LEDGELINE_IOS_DEVICE to the device's UDID (xcrun devicectl list devices)" >&2
        exit 2
    fi
    if [[ ! -d "$DEVICE_APP" ]]; then
        echo "error: no device build at $DEVICE_APP; run '$0 device' first" >&2
        exit 1
    fi
    xcrun_xcode devicectl device install app --device "$LEDGELINE_IOS_DEVICE" "$DEVICE_APP"
    xcrun_xcode devicectl device process launch --device "$LEDGELINE_IOS_DEVICE" "$BUNDLE_ID"
    exit 0
fi

has_ios_targets() {
    local sysroot
    sysroot="$(rustc --print sysroot 2>/dev/null)" || return 1
    [[ -d "$sysroot/lib/rustlib/aarch64-apple-ios" && -d "$sysroot/lib/rustlib/aarch64-apple-ios-sim" ]]
}

if ! has_ios_targets; then
    if [[ -n "${LEDGELINE_IOS_BUILD_REEXEC:-}" ]]; then
        echo "error: iOS rust targets missing even inside nix develop (see rustToolchainDev in flake.nix)" >&2
        exit 1
    fi
    echo "iOS rust targets not in this shell; re-running inside nix develop..."
    export LEDGELINE_IOS_BUILD_REEXEC=1
    exec nix develop "$PROJECT_ROOT" -c "$0" --app "$APP_NAME" "$MODE"
fi

cd "$PROJECT_ROOT"

# The invoicer's Rust side (plan 51 phase 1) is not on this branch yet: stop
# before building the wrong crate under its name.
if [[ "$APP_NAME" == invoicer ]]; then
    if [[ ! -d invoicer/crates/invoicer-ffi ]] || ! grep -q LEDGELINE_IOS_CRATE scripts/ios-check.sh; then
        echo "error: --app invoicer needs invoicer/crates/invoicer-ffi and scripts/ios-check.sh" >&2
        echo "       honouring LEDGELINE_IOS_CRATE (plan 51 phase 1); not wired yet" >&2
        exit 1
    fi
fi

# Host cargo never sees an Xcode DEVELOPER_DIR: the nix cc wrapper that links
# host build scripts refuses one (see scripts/ios-check.sh).
host_cargo() {
    if [[ "${DEVELOPER_DIR:-}" == /Applications/* ]]; then
        env -u DEVELOPER_DIR cargo "$@"
    else
        cargo "$@"
    fi
}

# 1. The SPA. ledgeline-server's build.rs mirrors web/build into spa/, which
# the release staticlib embeds; without it the app serves a placeholder page.
# (The invoicer's: ledgeline-invoicer embeds invoicer/web/build the same way.)
if [[ -z "${LEDGELINE_IOS_SKIP_SPA:-}" ]]; then
    echo "Building the SPA ($SPA_DIR/)..."
    (
        cd "$SPA_DIR"
        [[ -d node_modules ]] || bun install --frozen-lockfile
        bun run build
    )
elif [[ ! -f "$SPA_DIR/build/index.html" ]]; then
    echo "error: LEDGELINE_IOS_SKIP_SPA is set but $SPA_DIR/build/index.html does not exist" >&2
    exit 1
fi

# 2. The staticlibs (release, both targets), through ios-check.sh's shims.
# ios-check.sh builds ledgeline-ffi; LEDGELINE_IOS_CRATE / _FEATURES name the
# crate for the invoicer (plan 51 phase 1 teaches ios-check.sh to honour them).
start=$(date +%s)
LEDGELINE_XCODE_DEVELOPER_DIR="$XCODE_DEV" LEDGELINE_IOS_CRATE="$FFI_CRATE" \
    LEDGELINE_IOS_FEATURES="$FFI_FEATURES" "$PROJECT_ROOT/scripts/ios-check.sh" build
for target in aarch64-apple-ios aarch64-apple-ios-sim; do
    echo "  $target: $(du -h "target/$target/release/$LIB" | cut -f1)"
done
echo "  Rust: $(($(date +%s) - start))s"

# 3. Swift bindings from the device library, with the crate's own generator
# (a host binary). Written to scratch first and copied only when they differ,
# so an unchanged API leaves the checked-in files (and Xcode's incremental
# build) alone.
# The generator is ledgeline-ffi's bin for both apps: library mode reads the
# metadata of every UniFFI crate linked into the staticlib.
echo "Generating Swift bindings..."
SCRATCH="$PROJECT_ROOT/target/ios-bindings-$APP_NAME"
rm -rf "$SCRATCH"
host_cargo run --quiet -p ledgeline-ffi --features bindgen --bin uniffi-bindgen -- \
    generate --library "target/aarch64-apple-ios/release/$LIB" \
    --language swift --out-dir "$SCRATCH"
mkdir -p "$GENERATED"
for file in "${BINDINGS[@]}"; do
    if ! cmp -s "$SCRATCH/$file" "$GENERATED/$file"; then
        cp "$SCRATCH/$file" "$GENERATED/$file"
        echo "  updated ${GENERATED#"$SCRIPT_DIR"/}/$file (commit it)"
    fi
done

# 4. The xcframework (device + simulator slices, one shared header set).
# Every crate's header goes in; inside an xcframework the module map must be
# named module.modulemap, so the per-crate maps are concatenated into one.
echo "Creating $XCFRAMEWORK.xcframework..."
HEADERS="$PROJECT_ROOT/target/ios-headers-$APP_NAME"
rm -rf "$HEADERS" "$SCRIPT_DIR/$XCFRAMEWORK.xcframework"
mkdir -p "$HEADERS"
for file in "${BINDINGS[@]}"; do
    case "$file" in
        *.h) cp "$GENERATED/$file" "$HEADERS/" ;;
        *.modulemap) cat "$GENERATED/$file" >>"$HEADERS/module.modulemap" ;;
    esac
done
xcrun_xcode xcodebuild -create-xcframework \
    -library "target/aarch64-apple-ios/release/$LIB" -headers "$HEADERS" \
    -library "target/aarch64-apple-ios-sim/release/$LIB" -headers "$HEADERS" \
    -output "$SCRIPT_DIR/$XCFRAMEWORK.xcframework" >/dev/null

[[ "$MODE" == "rust" ]] && exit 0

# The app's version is the workspace's.
VERSION="$(sed -n '/^\[workspace.package\]/,/^\[/s/^version *= *"\(.*\)"/\1/p' Cargo.toml | head -1)"

# 5. The Xcode project. XcodeGen comes from nixpkgs on demand (not installed
# globally); a global one wins when present.
cd "$SCRIPT_DIR"
echo "Generating Xcode project..."
if command -v xcodegen >/dev/null 2>&1; then
    xcodegen generate --quiet
else
    nix run nixpkgs#xcodegen -- generate --quiet
fi

# xcodebuild with the nix shell scrubbed out of its environment: it must use
# Xcode's SDKs, clang and ld, never the nix wrappers earlier on PATH.
xcodebuild_clean() {
    env -i HOME="$HOME" USER="$USER" TMPDIR="${TMPDIR:-/tmp}" \
        PATH=/usr/bin:/bin:/usr/sbin:/sbin \
        DEVELOPER_DIR="$XCODE_DEV" \
        /usr/bin/xcodebuild "$@"
}

# A fixed derived-data directory per checkout (Xcode's default is keyed by a
# hash of the project path, so every worktree would get its own anyway, but
# this one is findable).
if [[ "$MODE" == "device" ]]; then
    echo "Building for device..."
    signing=(-allowProvisioningUpdates)
    if [[ -n "${LEDGELINE_IOS_NO_SIGN:-}" ]]; then
        signing=(CODE_SIGNING_ALLOWED=NO)
    fi
    # A development profile needs at least one registered device, and the
    # generic destination never registers one: name the phone to register it.
    destination='generic/platform=iOS'
    if [[ -n "${LEDGELINE_IOS_DEVICE:-}" ]]; then
        destination="id=$LEDGELINE_IOS_DEVICE"
        [[ -z "${LEDGELINE_IOS_NO_SIGN:-}" ]] && signing+=(-allowProvisioningDeviceRegistration)
    fi
    xcodebuild_clean -project Ledgeline.xcodeproj -scheme "$SCHEME" \
        -configuration Release -destination "$destination" \
        -derivedDataPath "$DERIVED" "${signing[@]}" \
        MARKETING_VERSION="$VERSION" build
    echo "App: $DEVICE_APP"
    echo "Install with: LEDGELINE_IOS_DEVICE=<udid> $0 --app $APP_NAME install"
    exit 0
fi

SIM="${LEDGELINE_SIM_DEVICE:-iPhone 17}"
if [[ "$MODE" == "test" ]]; then
    echo "Running the unit tests on $SIM..."
    # The unit tests are Ledgeline's scheme's (they cover Shared/ too).
    xcodebuild_clean -project Ledgeline.xcodeproj -scheme Ledgeline \
        -configuration Debug -destination "platform=iOS Simulator,name=$SIM" \
        -derivedDataPath "$DERIVED" MARKETING_VERSION="$VERSION" test
    exit $?
fi

echo "Building for simulator..."
xcodebuild_clean -project Ledgeline.xcodeproj -scheme "$SCHEME" \
    -configuration Debug -destination 'generic/platform=iOS Simulator' \
    -derivedDataPath "$DERIVED" MARKETING_VERSION="$VERSION" build
APP="$DERIVED/Build/Products/Debug-iphonesimulator/$SCHEME.app"
echo "App: $APP"

if [[ "$MODE" == "run" ]]; then
    simctl() { xcrun_xcode simctl "$@"; }
    simctl boot "$SIM" 2>/dev/null || true
    simctl bootstatus "$SIM" -b >/dev/null
    DEVELOPER_DIR="$XCODE_DEV" open -a Simulator 2>/dev/null || true
    simctl install "$SIM" "$APP"
    echo "Launching (Ctrl-C to stop; app output follows)..."
    simctl launch --console-pty --terminate-running-process "$SIM" "$BUNDLE_ID"
fi
