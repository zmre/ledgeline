#!/usr/bin/env bash
# Capture hledger 2's verdict on each assert rule in rules.txt, checked
# against book.journal, into expected/NN.txt: PASS, or hledger's message after
# the quoted rule, without its "To see ..." hint (which names a command line,
# not a finding).
#
# These are the parity oracle for crates/ledgeline-core/tests/assert_rules.rs
# (plan 55 WP4). They come from hledger 2 (`$HLEDGER2`, else `hledger2`),
# never from Ledgeline. No rule may use a relative date: the goldens would
# change with the day they were captured.
set -euo pipefail
cd "$(dirname "$0")"
HLEDGER2=${HLEDGER2:-hledger2}
rm -f expected/*.txt
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
n=0
rule=""
emit() {
    n=$((n + 1))
    out=$(printf 'expected/%02d.txt' "$n")
    { cat book.journal; printf '%s\n' "$rule"; } > "$scratch/book.journal"
    if "$HLEDGER2" -f "$scratch/book.journal" check > "$scratch/out" 2>&1; then
        echo PASS > "$out"
    else
        # Drop the location lines up to the first blank line, and the hint.
        awk 'body { print } /^$/ && !body { body = 1 }' "$scratch/out" \
            | grep -v '^To see' > "$out"
    fi
}
while IFS= read -r line || [ -n "$line" ]; do
    if [ "$line" = "---" ]; then
        emit
        rule=""
    else
        rule="${rule:+$rule
}$line"
    fi
done < rules.txt
[ -n "$rule" ] && emit
echo "captured $n assert rule verdicts with $("$HLEDGER2" --version)"
