#!/usr/bin/env bash
# Regenerate the hledger 2 lot-tracking parity goldens.
#
# fixtures/corpus/hledger2/lots/*.journal are the input journals of hledger
# 2.0's own lot tests (hledger/test/journal/lots*.test, check-lots.test,
# holdings.test; and, for cost-basis inference, journal/infer-costbasis.test,
# journal/infer-cost.test, errors/basis.j and query-amt.test #6) and its
# examples/lots/ journals, copied verbatim under
# hledger's licence (GPL-3.0-or-later) with a two-line provenance header, plus
# Ledgeline's own `ll-*.journal` fixtures. For each journal this captures, with
# hledger 2 ($HLEDGER2, default `hledger`: the dev shell's, built from the
# commit of hledger's `main` that flake.nix pins):
#
#   FILE.print-2.json   `print -O json` (the collapsed view Ledgeline serves),
#                       minified, `floatingPoint` dropped and repo paths
#                       stripped from `sourceName`;
#   FILE.lots-2.json    `bal --lots -N --flat -O json`, reduced to
#                       [[lot account, [[commodity, mantissa, places], ...]], ...];
#   FILE.holdings-2.json `holdings --lots -e 2100-01-01 -O json`, reduced to
#                       [[lot account, commodity, units mantissa, places,
#                       unit cost, total cost, realised gain], ...] (hledger's
#                       display strings for the money);
#   FILE.error-2.txt    instead of all three, when hledger 2 refuses the journal:
#                       its error message, paths stripped.
#
# crates/ledgeline-core/tests/lots_corpus.rs compares Ledgeline against these
# without hledger installed. Rerunning after an hledger upgrade gives a
# reviewable diff. Run in the dev shell.
set -euo pipefail

HLEDGER2=${HLEDGER2:-hledger}
case "$("$HLEDGER2" --version)" in
    "hledger 2."*) ;;
    *) echo "ERROR: $HLEDGER2 is not hledger 2.x; set HLEDGER2" >&2; exit 1 ;;
esac

cd "$(dirname "$0")/.."
root="$PWD/"
dir=fixtures/corpus/hledger2/lots

accepted=0
refused=0
for f in "$dir"/*.journal; do
    base="${f%.journal}"
    rm -f "$base.print-2.json" "$base.lots-2.json" "$base.holdings-2.json" "$base.error-2.txt"
    if "$HLEDGER2" -f "$f" print -O json > "$base.tmp" 2> "$base.err"; then
        jq -c 'walk(if type == "object" then del(.floatingPoint) else . end)' "$base.tmp" \
            | sed "s#\"$root#\"#g" > "$base.print-2.json"
        "$HLEDGER2" -f "$f" bal --lots -N --flat -O json \
            | jq -c '[.[0][] | [.[0], [.[3][] | [.acommodity, .aquantity.decimalMantissa, .aquantity.decimalPlaces]]]]' \
            > "$base.lots-2.json"
        if "$HLEDGER2" -f "$f" holdings --lots -e 2100-01-01 -O json > "$base.tmp" 2> /dev/null; then
            jq -c '[.[] | [.account, .commodity, .units.decimalMantissa, .units.decimalPlaces, .unitcost, .totalcost, .rgain]]' \
                "$base.tmp" > "$base.holdings-2.json"
        fi
        accepted=$((accepted + 1))
    else
        sed -e "s#$root##g" -e 's#^hledger2\?: Error: ##' "$base.err" > "$base.error-2.txt"
        refused=$((refused + 1))
    fi
    rm -f "$base.tmp" "$base.err"
done
echo "$accepted accepted, $refused refused ($("$HLEDGER2" --version))"
