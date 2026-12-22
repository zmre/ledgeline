#!/usr/bin/env bash
# Builds Ledgeline Timer for development, signs it ad-hoc and runs it in the
# foreground (Ctrl-C quits). `just timer` runs this.
#
# Usage: apple/timer/dev.sh [--no-run]
#   Builds the Rust staticlib (invoicer-ffi, `timer` feature only) and the
#   UniFFI bindings generated from it, then the app against them.
#   --no-run   build and sign, don't run
#
# Output: target/timer/Ledgeline Timer.app (and target/timer/ffi/).
#
# Cargo runs in the calling shell (the dev shell: `direnv allow`, or
# `nix develop -c just timer`); the Swift build runs under `env -i` in a
# `nix shell` with the flake's own swift, so the dev shell's SDK 14.4
# variables can't reach it (see build.sh).
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
OUT="$ROOT/target/timer"
APP="$OUT/Ledgeline Timer.app"

die() { printf 'apple/timer/dev.sh: %s\n' "$*" >&2; exit 1; }

RUN=1
for arg in "$@"; do
    case "$arg" in
        --no-run) RUN=0 ;;
        *) die "usage: $0 [--no-run]" ;;
    esac
done

NIX="$(command -v nix || true)"
[[ -n "$NIX" ]] || die "nix not found on PATH"
mkdir -p "$OUT"

command -v cargo >/dev/null || die "cargo not found: run inside the dev shell (direnv allow, or nix develop -c just timer)"
FFI="$OUT/ffi"
mkdir -p "$FFI/lib" "$FFI/swift"
echo "== Rust: invoicer-ffi with the timer feature"
(cd "$ROOT" && cargo build --release --locked -p invoicer-ffi --no-default-features --features timer --lib)
# Where cargo put it: CARGO_TARGET_DIR, a config's build.target-dir, else
# target/ (cargo metadata knows which).
CARGO_TARGET="$(cd "$ROOT" && cargo metadata --format-version 1 --no-deps \
    | sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p')"
[[ -n "$CARGO_TARGET" ]] || die "cargo metadata named no target directory"
cp "$CARGO_TARGET/release/libinvoicer_ffi.a" "$FFI/lib/"
# The generator's own build rebuilds the crate's lib with `bindgen` on, so it
# reads the copy taken above. The same flags as flake.nix.
echo "== UniFFI bindings"
rm -f "$FFI"/swift/*
(cd "$ROOT" && cargo run --release --locked -p invoicer-ffi --no-default-features --features timer,bindgen \
    --bin uniffi-bindgen -- generate "$FFI/lib/libinvoicer_ffi.a" \
    --language swift --no-format --metadata-no-deps --out-dir "$FFI/swift")
BUILD_ARGS=(--out "$OUT" --ffi "$FFI" --assets-car "$ROOT/assets/invoicer/Assets.car")

echo "== Swift"
SDK="$("$NIX" build --inputs-from "$ROOT" nixpkgs#apple-sdk_27 --no-link --print-out-paths)"
env -i HOME="$HOME" USER="${USER:-$(id -un)}" TERM="${TERM:-dumb}" \
    PATH=/usr/bin:/bin:/usr/sbin:/sbin TIMER_SDK="$SDK" \
    "$NIX" shell --inputs-from "$ROOT" nixpkgs#swift nixpkgs#darwin.cctools nixpkgs#bash \
    --command bash "$SCRIPT_DIR/build.sh" "${BUILD_ARGS[@]}"

# Ad-hoc, hardened runtime, sealed: as the nix build signs it.
/usr/bin/codesign --force --options runtime --timestamp=none --sign - "$APP"
/usr/bin/codesign --verify --strict "$APP"
echo "Built and signed: $APP"

[[ "$RUN" == 1 ]] || exit 0

# A second copy of the Timer quits at launch, so say why up front.
running="$(/usr/bin/pgrep -fl 'Ledgeline Timer.app/Contents/MacOS/ledgeline-timer' || true)"
if [[ -n "$running" ]]; then
    echo "Ledgeline Timer is already running; quit it first (right-click its menu bar icon → Quit):" >&2
    echo "$running" >&2
    exit 1
fi
echo "Running (Ctrl-C quits). Not launched through Launch Services, so a second"
echo "launch doesn't reach this copy, and Start at login stays off (not installed)."
OS_ACTIVITY_DT_MODE=1 exec "$APP/Contents/MacOS/ledgeline-timer"
