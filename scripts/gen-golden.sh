#!/usr/bin/env bash
# Regenerate fixtures/golden/ from fixtures/sample.journal via the hledger CLI.
# Goldens are committed; rerunning after an hledger upgrade produces a
# reviewable diff. All dates are FIXED constants (never "today") so the
# output is deterministic. Run via `just golden` or directly in the nix shell.
set -euo pipefail

cd "$(dirname "$0")/.."

JOURNAL=fixtures/sample.journal
OUT=fixtures/golden
mkdir -p "$OUT"

hledger -f "$JOURNAL" bs -O json --depth 1 -e 2026-07-01 > "$OUT/bs-d1.json"
hledger -f "$JOURNAL" bs -O json --depth 3 -e 2026-07-01 > "$OUT/bs-d3.json"
hledger -f "$JOURNAL" is -O json -b 2026-01-01 -e 2026-07-01 --depth 2 > "$OUT/is-d2.json"
hledger -f "$JOURNAL" cashflow -O json -M -b 2026-01-01 -e 2026-07-01 > "$OUT/cf-monthly.json"
hledger -f "$JOURNAL" bal -O json --value=end,'$' --infer-market-prices -e 2026-07-01 assets liabilities > "$OUT/networth-spot.json"
hledger -f "$JOURNAL" bal -O json --value=end,'$' --infer-market-prices --depth 5 -e 2026-07-01 assets liabilities > "$OUT/networth-d5.json"
hledger --version > "$OUT/HLEDGER_VERSION"

# Running-balance parity: `hledger reg -H` over a pinned subtree, one
# commodity at a time. --ignore-assertions (not -I, which hledger 2 also reads
# as --ignore-lots) because the fixture deliberately holds a failing
# assertion. -E keeps zero-amount postings, which hledger 2 hides by default
# (1.x showed them; with -E both print the same bytes). Read by
# crates/ledgeline-core/tests/running_balance.rs.
RUNNING=fixtures/journal-view/errors/running
hledger --no-conf -f "$RUNNING/main.journal" reg --ignore-assertions -E -H -O csv 'assets:bank' 'cur:\$' > "$RUNNING/reg-usd.csv"
hledger --no-conf -f "$RUNNING/main.journal" reg --ignore-assertions -E -H -O csv 'assets:bank' 'cur:EUR' > "$RUNNING/reg-eur.csv"
# The same register narrowed by a description query: the running balance over a
# search. Captured from hledger 2.0.
hledger --no-conf -f "$RUNNING/main.journal" reg --ignore-assertions -E -H -O csv 'assets:bank' 'desc:euro' 'cur:\$' > "$RUNNING/reg-q-euro-usd.csv"
hledger --no-conf -f "$RUNNING/main.journal" reg --ignore-assertions -E -H -O csv 'assets:bank' 'desc:euro' 'cur:EUR' > "$RUNNING/reg-q-euro-eur.csv"
hledger --no-conf -f "$RUNNING/main.journal" reg --ignore-assertions -E -H -O csv -b 2026-01-12 'assets:bank' 'desc:euro' 'cur:EUR' > "$RUNNING/reg-q-euro-eur-from.csv"
hledger --no-conf -f "$RUNNING/main.journal" reg --ignore-assertions -E -H -O csv 'assets:bank' 'desc:same day' 'cur:\$' > "$RUNNING/reg-q-sameday-usd.csv"

echo "regenerated $(ls "$OUT" | wc -l | tr -d ' ') files in $OUT ($(cat "$OUT/HLEDGER_VERSION"))"
