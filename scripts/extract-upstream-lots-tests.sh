#!/usr/bin/env bash
# Add hledger's new lot test journals to the lot parity corpus.
#
# fixtures/corpus/hledger2/lots/PREFIX-NN.journal are the input journals (the
# `<` stdin blocks) of hledger's lot shelltests, NN the block's number in its
# test file when it was first copied. hledger adds cases in the middle of its
# test files, so after an hledger bump the numbers no longer line up. This
# script splits each test file of the pinned hledger source into its inputs
# and, for every input whose journal is not already in the corpus under its
# prefix, writes it as the next free PREFIX-NN.journal, with a provenance
# header naming the hledger commit and the input's number there. Journals
# already in the corpus keep their names, so goldens, divergence lists and
# tests that name a fixture stay put; an upstream case whose journal changed
# arrives as a new fixture beside the old one, which still says what hledger
# does with the old text.
#
# Then run scripts/gen-lots-corpus.sh for the goldens, and review the new
# fixtures: an input that is not a journal (a timeclock or CSV block), or
# that only makes sense with its test's command, can be deleted.
#
#   scripts/extract-upstream-lots-tests.sh
#
# HLEDGER_SRC overrides where the hledger source is (default: the flake's
# `hledger-src` input); HLEDGER_REV names the commit in the headers (default:
# the rev flake.nix pins).
set -euo pipefail

cd "$(dirname "$0")/.."

if [ -z "${HLEDGER_SRC:-}" ]; then
    HLEDGER_SRC=$(nix flake archive --json 2>/dev/null |
        grep -o '"hledger-src":{"inputs":{[^}]*},"path":"[^"]*"' |
        sed 's/.*"path":"\([^"]*\)"/\1/')
fi
TESTS=$HLEDGER_SRC/hledger/test
[ -d "$TESTS" ] || { echo "ERROR: no $TESTS (set HLEDGER_SRC)" >&2; exit 1; }
HLEDGER_REV=${HLEDGER_REV:-$(grep -o 'github:simonmichael/hledger/[0-9a-f]*' flake.nix | head -1 | sed 's#.*/##')}
short=${HLEDGER_REV:0:9}

out=fixtures/corpus/hledger2/lots
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

# test file (relative to hledger/test) and the fixture prefix it feeds
files=(
    "check-lots.test check-lots"
    "holdings.test holdings"
    "journal/infer-cost.test infer-cost"
    "journal/infer-costbasis.test infer-costbasis"
    "journal/lots.test lots"
    "journal/lots-acquire.test lots-acquire"
    "journal/lots-acquire-entries.test lots-acquire-entries"
    "journal/lots-clopen.test lots-clopen"
    "journal/lots-display-mode.test lots-display-mode"
    "journal/lots-dispose.test lots-dispose"
    "journal/lots-dispose-entries.test lots-dispose-entries"
    "journal/lots-errors.test lots-errors"
    "journal/lots-methods.test lots-methods"
    "journal/lots-none.test lots-none"
    "journal/lots-short.test lots-short"
    "journal/lots-transfer.test lots-transfer"
    "journal/lots-transfer-entries.test lots-transfer-entries"
)

# split TESTFILE DIR: DIR/N.journal and DIR/N.title for the Nth `<` block,
# its journal without the trailing comment and blank lines (the next case's
# heading), its title the last `# ** ` heading before it.
split() {
    awk -v dir="$2" '
        function flush(   i, last, body) {
            last = n
            while (last > 0 && (lines[last] ~ /^#/ || lines[last] ~ /^[ \t]*$/)) last--
            body = ""
            for (i = 1; i <= last; i++) body = body lines[i] "\n"
            printf "%s", body > (dir "/" num ".journal")
            print title > (dir "/" num ".title")
            close(dir "/" num ".journal"); close(dir "/" num ".title")
            reading = 0
        }
        /^# \*\* / { title = $0; sub(/^# \*\* /, "", title) }
        /^<$/ { if (reading) flush(); reading = 1; n = 0; num++; next }
        /^\$ / { if (reading) flush(); next }
        /^>/ { if (reading) flush(); next }
        reading { lines[++n] = $0 }
        END { if (reading) flush() }
    ' "$1"
}

# A fixture's journal: everything after its two header lines, without the
# trailing comment and blank lines, as split() writes it.
body() {
    tail -n +3 "$1" | awk '{ lines[++n] = $0 }
        END { while (n > 0 && (lines[n] ~ /^#/ || lines[n] ~ /^[ \t]*$/)) n--
              for (i = 1; i <= n; i++) print lines[i] }'
}

added=0
for entry in "${files[@]}"; do
    read -r test prefix <<< "$entry"
    [ -f "$TESTS/$test" ] || { echo "WARNING: no $TESTS/$test" >&2; continue; }
    dir=$work/$prefix
    mkdir -p "$dir"
    split "$TESTS/$test" "$dir"
    # the journals already in the corpus under this prefix, by content
    : > "$work/$prefix.known"
    for f in "$out/$prefix"-[0-9]*.journal; do
        [ -e "$f" ] || continue
        body "$f" | cksum >> "$work/$prefix.known"
    done
    last=$(find "$out" -name "$prefix-[0-9]*.journal" | sed "s#.*/$prefix-##; s#\.journal##" | sort -n | tail -1)
    next=$((10#${last:-0} + 1))
    count=$(find "$dir" -name "*.journal" | wc -l)
    for num in $(seq 1 "$count"); do
        j=$dir/$num.journal
        [ -s "$j" ] || continue
        sum=$(cksum < "$j")
        if grep -qxF "$sum" "$work/$prefix.known"; then
            continue
        fi
        name=$(printf '%s-%02d.journal' "$prefix" "$next")
        {
            echo "; hledger $short hledger/test/$test, input $num: $(cat "$dir/$num.title")"
            echo "; Copied from https://github.com/hledgerorg/hledger (GPL-3.0-or-later)."
            cat "$j"
        } > "$out/$name"
        echo "$sum" >> "$work/$prefix.known"
        echo "added $name (input $num)"
        next=$((next + 1))
        added=$((added + 1))
    done
done
echo "$added added from hledger $short"
