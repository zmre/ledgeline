#!/usr/bin/env bash
# Protected books in real ASIF images: `just locked-books-check-asif`.
#
#   check-asif.sh <diskutil>
#
# For a person to start, never an agent or CI: it runs `diskutil`, on two small
# images it makes in a temp folder and removes again, also after a Ctrl-C. It
# takes about a minute, asks for nothing and ends with PASS or FAIL. What it said
# is kept in /tmp/ledgeline-asif-check.txt.
set -uo pipefail
diskutil=${1:?usage: check-asif.sh <diskutil>}
report=/tmp/ledgeline-asif-check.txt
cd "$(dirname "$0")/.." || exit 1

echo "Building the check…"
cargo test -q -p ledgeline-shell --test locked_books_asif --no-run || exit 1

dir=$(mktemp -d) || exit 1
run() {
    LEDGELINE_ASIF_CHECK="$diskutil" LEDGELINE_ASIF_CHECK_DIR="$dir" \
        cargo test -q -p ledgeline-shell --test locked_books_asif -- --exact "$1" --nocapture 2>&1
}
clean_up() {
    trap '' INT TERM
    if run eject_what_the_check_left >/dev/null; then
        rm -rf "$dir"
    else
        echo "An image couldn't be ejected. Eject \"LedgelineCheck\" in Finder, then delete $dir"
    fi
}
trap clean_up EXIT
trap 'echo; echo "Stopped. Cleaning up…"; exit 130' INT TERM

{ sw_vers; date; } >"$report"
if run asif_images_open_and_lock | tee -a "$report"; then result=PASS; else result=FAIL; fi
echo "$result" >>"$report"
echo
echo "$result  (the details are in $report)"
[ "$result" = PASS ]
