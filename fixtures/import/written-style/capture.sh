#!/usr/bin/env bash
# Recaptures each case's hledger-import.txt: what `hledger import --dry-run`
# writes for the case's statement into its target journal. Run from the
# dev shell (or with HLEDGER pointing at hledger) after an hledger update,
# then review the diff: crates/ledgeline-core/tests/import_written_style.rs
# holds Ledgeline's writer to these files.
set -euo pipefail
hledger=${HLEDGER:-hledger}
here=$(cd "$(dirname "$0")" && pwd)
for case in "$here"/*/; do
  scratch=$(mktemp -d)
  cp "$case"target.journal "$case"statement.csv "$case"statement.csv.rules "$scratch"/
  LC_ALL=C.UTF-8 "$hledger" --no-conf -f "$scratch/target.journal" \
    import --dry-run "$scratch/statement.csv" \
    | grep -v -e '^;' -e '^would import' >"$case"hledger-import.txt
  rm -r -- "$scratch"
done
"$hledger" --version | cut -d, -f1 >"$here/HLEDGER_VERSION"
