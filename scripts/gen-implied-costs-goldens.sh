#!/usr/bin/env bash
# Regenerate the inferred-cost goldens in fixtures/implied-costs/golden/.
#
# For each journal, hledger's `print -O json` (auto.journal with --auto):
# what hledger reads, inferred conversion costs included. explicit.journal is
# Ledgeline's own output (the costs written out, see
# crates/ledgeline-core/tests/implied_costs.rs, which rewrites it with
# LEDGELINE_WRITE_GOLDENS=1); its golden is hledger reading it back.
#
# crates/ledgeline-core/tests/implied_costs.rs compares against these without
# hledger installed. Run in the dev shell ($HLEDGER, default `hledger`).
set -euo pipefail

HLEDGER=${HLEDGER:-hledger}
cd "$(dirname "$0")/.."
dir=fixtures/implied-costs

# hledger, scrubbed, with the repository's path taken out of `sourceName`.
run() {
    env -i PATH="$PATH" HOME="$HOME" LC_ALL=C.UTF-8 LANG=C.UTF-8 \
        "$HLEDGER" --no-conf "$@" | sed "s#$PWD/##g"
}

for name in conversions lots explicit; do
    run -f "$dir/$name.journal" print -O json > "$dir/golden/$name.json"
done
run --auto -f "$dir/auto.journal" print -O json > "$dir/golden/auto.json"
run --version > "$dir/golden/HLEDGER_VERSION"
echo "wrote $dir/golden/"
