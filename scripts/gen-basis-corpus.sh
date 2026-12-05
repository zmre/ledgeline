#!/usr/bin/env bash
# Regenerate the hledger 2 cost-basis parity goldens (plan 55, "Basis parity,
# 2026-12-05").
#
# Splits hledger 2.0's own shelltests into cases and captures what hledger 2
# says about BASIS and the gains built on it, for
# crates/ledgeline-core/tests/basis_corpus.rs to hold Ledgeline to without
# hledger installed:
#
#   holdings.test   every `holdings` case with its own command (its -e/-b/-p
#                   dates, --lots, -X/-V, queries, intervals, --change, ...);
#   journal/gain.test  every `bal --gain` / `bs --gain` case.
#
# For each case NN of a test file T, in fixtures/corpus/hledger2/basis/:
#
#   T-NN.journal  the case's input journal, when it is the first case to use
#                 that input (later cases name it), copied verbatim under
#                 hledger's licence (GPL-3.0-or-later) with a provenance header;
#   T-NN.json     {"source", "case", "title", "journal", "args", "output",
#                 "output_e"}: hledger's `-O json` output for the case's
#                 command (any other -O replaced), `floatingPoint` dropped, and
#                 for a single-date holdings report also with `-E` added
#                 (`output_e`), because the JSON has no totals row and only -E
#                 shows the realised gain of a closed position. `--chart` is
#                 dropped: its records are the same cost and value, reshaped.
#
# A case whose command pipes through other tools, reads a file, or that
# hledger 2 refuses, gets no golden (the test lists them). Run in the dev
# shell; HLEDGER2 overrides the binary (default `hledger`, 2.0 there).
set -euo pipefail

HLEDGER2=${HLEDGER2:-hledger}
case "$("$HLEDGER2" --version)" in
    "hledger 2."*) ;;
    *) echo "ERROR: $HLEDGER2 is not hledger 2.x; set HLEDGER2" >&2; exit 1 ;;
esac
SRC=${HLEDGER2_SRC:-/tmp/hledger2-src}
[ -d "$SRC/hledger/test" ] || {
    echo "ERROR: no hledger 2.0 source at $SRC (git clone -b 2.0 https://github.com/hledgerorg/hledger $SRC)" >&2
    exit 1
}

cd "$(dirname "$0")/.."
out=fixtures/corpus/hledger2/basis
mkdir -p "$out"
rm -f "$out"/*.journal "$out"/*.json
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

# split TESTFILE DIR: one DIR/N.cmd per `$ hledger` command (N its case
# number), and DIR/N.input naming the case that first used its input journal,
# whose journal is DIR/N.journal and title DIR/N.title.
split() {
    awk -v dir="$2" '
        function flush_journal(   i, last) {
            # drop the trailing case-heading comments and blank lines
            last = n
            while (last > 0 && (lines[last] ~ /^#/ || lines[last] ~ /^[ \t]*$/)) last--
            journal = ""
            for (i = 1; i <= last; i++) journal = journal lines[i] "\n"
            n = 0
        }
        /^<$/ { reading = 1; n = 0; owner = ""; next }
        /^# \*\* [0-9]+\./ {
            match($0, /[0-9]+/); num = substr($0, RSTART, RLENGTH)
            title = $0; sub(/^# \*\* /, "", title)
        }
        /^\$ / {
            if (reading) { flush_journal(); reading = 0 }
            if (owner == "" && journal != "") {
                owner = num
                printf "%s", journal > (dir "/" num ".journal")
                print title > (dir "/" num ".title")
            }
            if (owner != "") print owner > (dir "/" num ".input")
            cmd = $0; sub(/^\$ /, "", cmd)
            print cmd > (dir "/" num ".cmd")
            next
        }
        reading { lines[++n] = $0 }
    ' "$1"
}

json() { jq -c 'walk(if type == "object" then del(.floatingPoint) else . end)'; }

captured=0
skipped=0
for spec in holdings.test:holdings journal/gain.test:gain; do
    test_file=${spec%%:*}
    prefix=${spec##*:}
    dir="$work/$prefix"
    mkdir -p "$dir"
    split "$SRC/hledger/test/$test_file" "$dir"
    for cmd_file in "$dir"/*.cmd; do
        num=$(basename "$cmd_file" .cmd)
        case_id=$(printf '%s-%02d' "$prefix" "$num")
        cmd=$(cat "$cmd_file")
        if [[ "$cmd" == *"|"* || ! -f "$dir/$num.input" ]]; then
            skipped=$((skipped + 1))
            continue
        fi
        owner=$(cat "$dir/$num.input")
        journal=$(printf '%s-%02d.journal' "$prefix" "$owner")
        if [ ! -f "$out/$journal" ]; then
            {
                printf '; hledger 2.0 hledger/test/%s, input of case %s: %s\n' \
                    "$test_file" "$owner" "$(cat "$dir/$owner.title")"
                printf '; Copied from https://github.com/hledgerorg/hledger (GPL-3.0-or-later).\n'
                cat "$dir/$owner.journal"
            } > "$out/$journal"
        fi
        # The command's words, as the shell would split them (the test files
        # quote query arguments: balance:'>$150').
        eval "words=( $cmd )"
        args=()
        i=1 # words[0] is `hledger`
        while [ $i -lt ${#words[@]} ]; do
            word=${words[$i]}
            case "$word" in
                -f-) ;;
                -f) i=$((i + 1)) ;; # `-f -`
                -O) i=$((i + 1)) ;;
                -O*|--output-format=*) ;;
                # a chart's records are the rows' cost and value, reshaped
                --chart) ;;
                *) args+=("$word") ;;
            esac
            i=$((i + 1))
        done
        if ! "$HLEDGER2" --no-conf -f "$out/$journal" "${args[@]}" -O json > "$work/out.json" 2> "$work/err"; then
            skipped=$((skipped + 1))
            continue
        fi
        output_e=null
        if [ "${args[0]}" = holdings ] \
            && ! printf '%s\n' "${args[@]}" | grep -qxE -- '-E|--empty|-[DWMQY]|--(daily|weekly|monthly|quarterly|yearly)'; then
            "$HLEDGER2" --no-conf -f "$out/$journal" "${args[@]}" -E -O json | json > "$work/out-e.json"
            output_e=$(cat "$work/out-e.json")
        fi
        title=$(grep -m1 -E "^# \\*\\* $num\\." "$SRC/hledger/test/$test_file" | sed 's/^# \*\* //')
        printf '%s\n' "${args[@]}" | jq -R . | jq -s . > "$work/args.json"
        json < "$work/out.json" > "$work/output.json"
        jq -n \
            --arg source "hledger 2.0 hledger/test/$test_file (GPL-3.0-or-later)" \
            --argjson case "$num" \
            --arg title "$title" \
            --arg journal "$journal" \
            --slurpfile args "$work/args.json" \
            --slurpfile output "$work/output.json" \
            --argjson output_e "$output_e" \
            '{source: $source, case: $case, title: $title, journal: $journal,
              args: $args[0], output: $output[0], output_e: $output_e}' \
            > "$out/$case_id.json"
        captured=$((captured + 1))
    done
done
echo "$captured cases captured, $skipped skipped ($("$HLEDGER2" --version))"
