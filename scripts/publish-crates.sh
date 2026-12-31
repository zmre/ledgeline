#!/usr/bin/env bash
# Publish ledgeline-core, ledgeline-shell, ledgeline-assistant,
# ledgeline-apple-email-import, ledgeline-sync, ledgeline-reporter-core,
# ledgeline, ledgeline-invoicer-core, ledgeline-invoicer and
# ledgeline-reporter to crates.io.
#
#   scripts/publish-crates.sh --dry-run   package and verify-build all ten
#   scripts/publish-crates.sh             ...and upload them
#
# Safe to run again after a failed upload: a crate whose version is already on
# crates.io is left out, since cargo refuses the whole command over one that
# "already exists". A dry run always takes all ten and asks the registry nothing
# about them.
#
# Used by release.yml for both: the `crates-dry-run` job (every run, dry or
# tagged) and the `publish` job (tags only, after the GitHub Release). One
# script, so the rehearsal is the same command as the real thing.
#
# # Why one `cargo publish` and not one per crate
#
# Since cargo 1.90, `cargo publish -p a -p b -p c` packages every selected
# crate and verify-builds each against a local overlay of the others BEFORE
# uploading any of them. Three separate calls uploaded core and shell first,
# so a `ledgeline` that failed its verify build left them on the registry
# (yank-only, never deletable) while `cargo install ledgeline` still gave the
# previous version. Uploads go in dependency order: core, shell, then the
# apps (ledgeline-invoicer-core before ledgeline-invoicer,
# ledgeline-reporter-core before both ledgeline, whose Custom report draws
# with it, and ledgeline-reporter; it needs only ledgeline-core. Reporter also
# needs ledgeline-assistant, already ahead of it; ledgeline needs
# ledgeline-apple-email-import, which needs ledgeline-shell, and
# ledgeline-sync, which needs ledgeline-core and
# ledgeline-apple-email-import).
#
# # The SPA
#
# `crates/ledgeline-server/spa/` is git-ignored, so a fresh checkout has none,
# and `build.rs` would write its placeholder there for cargo to package. The
# real SPA is built by Nix (`.#spaBuild`) and staged in, then checked:
# a placeholder packages exactly as happily as the real UI, and the result
# would be a published, unyankable version whose UI is one line of text.
#
# `--allow-dirty` is load-bearing: `spa/` was just written and is git-ignored
# by design, so cargo would otherwise refuse to package it. Run from a clean
# checkout (CI's is a tag) so nothing else can be dirty.
#
# All three apps embed a SPA this way: Ledgeline's (`.#spaBuild`), the
# invoicer's (`.#invoicerSpaBuild`, in `invoicer/crates/ledgeline-invoicer/spa/`)
# and Reporter's (`.#reporterSpaBuild`, the SPA plus its report-page widget,
# in `reporter/crates/ledgeline-reporter/spa/`).
#
# The FFI crates (`ledgeline-ffi`, `invoicer-ffi`, `reporter-ffi`) are `publish = false` and
# are not selected here: they exist to be linked into the iOS apps.
set -euo pipefail

cd "$(dirname "$0")/.."

# A plain string, not an array: macOS's /bin/bash 3.2 treats an empty array
# under `set -u` as unbound.
mode=
case "${1:-}" in
  --dry-run) mode=--dry-run ;;
  "") ;;
  *) echo "usage: $0 [--dry-run]" >&2; exit 2 ;;
esac

crates="ledgeline-core ledgeline-shell ledgeline-assistant
  ledgeline-apple-email-import ledgeline-sync ledgeline-reporter-core
  ledgeline ledgeline-invoicer-core ledgeline-invoicer
  ledgeline-reporter"

# on_registry <crate> <version>: whether crates.io has it. The sparse index has
# one JSON line per version; a crate never published is a 404. Any other answer
# stops the script rather than guess.
on_registry() {
  local crate=$1 version=$2 body status
  body=$(mktemp)
  status=$(curl -sS -o "$body" -w '%{http_code}' \
    "https://index.crates.io/${crate:0:2}/${crate:2:2}/$crate") || status=000
  case "$status" in
    200) if grep -qF "\"vers\":\"$version\"" "$body"; then rm -f "$body"; return 0; fi ;;
    404) ;;
    *) rm -f "$body"
       echo "error: crates.io's index answered $status for $crate; not publishing." >&2
       exit 1 ;;
  esac
  rm -f "$body"
  return 1
}

version=$(./scripts/release.sh current)
packages=
for crate in $crates; do
  if [ -z "$mode" ] && on_registry "$crate" "$version"; then
    echo "$crate $version is already on crates.io; leaving it out."
  else
    packages="$packages -p $crate"
  fi
done
if [ -z "$packages" ]; then
  echo "Every crate is already on crates.io at $version. Nothing to publish."
  exit 0
fi

# stage <nix attr> <crate spa dir>: build one SPA and stage it into a crate.
stage() {
  local attr=$1 spa=$2 index=$2/index.html
  echo "==> Building .#$attr and staging it into $spa"
  nix build -L ".#$attr" -o "result-$attr"
  rm -rf "$spa"
  mkdir -p "$spa"
  cp -RL "result-$attr/." "$spa/"
  chmod -R u+w "$spa"

  if [ ! -f "$index" ]; then
    echo "error: $index is missing" >&2
    exit 1
  fi
  if grep -q "SPA not built" "$index"; then
    echo "error: the staged SPA in $spa is the build.rs PLACEHOLDER, not the real UI." >&2
    echo "  Publishing this would ship a crate whose entire UI is an error page." >&2
    exit 1
  fi
  echo "Staged SPA looks real ($(find "$spa" -type f | wc -l | tr -d ' ') files)."
}

stage spaBuild crates/ledgeline-server/spa
stage invoicerSpaBuild invoicer/crates/ledgeline-invoicer/spa
stage reporterSpaBuild reporter/crates/ledgeline-reporter/spa

# `docs-embed/`, the user docs the AI assistant searches offline, is
# git-ignored too and is otherwise written by build.rs on the first build.
# A clean checkout (CI's) has none, so cargo would package none, and the
# verify build's build.rs would then create it inside the package, which
# `cargo publish` refuses ("Source directory was modified by build.rs").
# The same selection as build.rs's `docs()`: every `.md` under docs/, minus
# the `development`, `invoicer` and `images` trees.
docs=crates/ledgeline-server/docs-embed
echo "==> Staging the user docs into $docs"
rm -rf "$docs"
(cd docs && find . -type d \( -name development -o -name invoicer -o -name images \) -prune \
  -o -type f -name '*.md' -print) |
  while IFS= read -r file; do
    mkdir -p "$docs/$(dirname "$file")"
    cp "docs/$file" "$docs/$file"
  done
[ -f "$docs/index.md" ] || { echo "error: $docs/index.md is missing" >&2; exit 1; }
echo "Staged docs ($(find "$docs" -type f | wc -l | tr -d ' ') files)."

echo "==> cargo publish $mode$packages"
# shellcheck disable=SC2086 # $mode is empty or one word; $packages is a list
nix develop path:. --command cargo publish $mode $packages --allow-dirty
