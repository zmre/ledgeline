#!/usr/bin/env bash
# Regenerate fixtures/native-check/expected.tsv: hledger's verdict on every
# fixture there for `check`, `check accounts` and `check commodities`.
#
# Why goldens at all: `ledgeline_core::hledger_check` answers those three
# commands without hledger (the iOS apps have none), and the only authority on
# what they answer is hledger. These are its verdicts, committed, so
# `cargo test` stays HERMETIC while still being anchored to the binary.
# `crates/ledgeline-core/tests/native_check.rs` compares the native checks with
# them, and with LEDGELINE_HLEDGER_ORACLE_CHECK=1 reruns hledger to prove they
# are still right.
#
# Each line is FIXTURE, COMMAND (check / accounts / commodities), then `pass`,
# or `fail` and the FILE:LINE hledger's error starts with (the first line of a
# range), FILE relative to fixtures/native-check. Only the top-level
# *.journal files are cases; include/ holds what they include.
#
# Run from the nix dev shell (`HLEDGER=hledger1` to capture with another
# binary). Rerun after an hledger upgrade and REVIEW THE DIFF: a change here is
# a change in what the native checks must answer.
set -euo pipefail

cd "$(dirname "$0")/../fixtures/native-check"

HLEDGER=$(command -v "${HLEDGER:-hledger}")
# hledger prints the canonical path, so strip the canonical prefix.
here=$(pwd -P)
out=expected.tsv

{
  echo "# hledger's verdicts on the fixtures here; scripts/gen-native-check-golden.sh writes this."
  echo "# fixture	command	outcome	location"
  for fixture in *.journal; do
    for command in check accounts commodities; do
      args=(check)
      [ "$command" != check ] && args+=("$command")
      # As Ledgeline runs hledger: no config file, a scrubbed environment.
      if err=$(env -i PATH="$PATH" HOME="$HOME" LC_ALL=C.UTF-8 \
        "$HLEDGER" --no-conf "${args[@]}" -f "$fixture" 2>&1 >/dev/null); then
        printf '%s\t%s\tpass\n' "$fixture" "$command"
      else
        # `hledger: Error: /abs/FILE:LINE[-LINE][:COL]:` on the first line
        # (no fixture path holds a colon).
        location=$(printf '%s\n' "$err" | head -1 |
          sed -nE "s|^hledger: Error: $here/([^:]*):([0-9]+)(-[0-9]+)?(:[0-9]+)?:\$|\\1:\\2|p")
        printf '%s\t%s\tfail\t%s\n' "$fixture" "$command" "${location:-?}"
      fi
    done
  done
} >"$out"

if grep -q "$here" "$out"; then
  echo "refusing to commit an absolute path in $out" >&2
  exit 1
fi

"$HLEDGER" --version >HLEDGER_VERSION

echo "captured $(grep -vc '^#' "$out") verdicts in fixtures/native-check/$out ($(cat HLEDGER_VERSION))"
