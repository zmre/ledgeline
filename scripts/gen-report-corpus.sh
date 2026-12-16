#!/usr/bin/env bash
# Regenerate the report oracle goldens under fixtures/oracle/reports/golden/
# from the real hledger, for every case in fixtures/oracle/reports/cases.toml.
# Another corpus in the same format can be named as the argument
# (`scripts/gen-report-corpus.sh fixtures/oracle/flags`).
#
# Each case is a Reporter block's source line over fixture journals. hledger
# answers it with `-O json`, which is committed so a native report engine can
# be compared with it in `cargo test`, with no hledger installed
# (reporter/crates/reporter-core/tests/oracle_reports.rs). Rerun after an
# hledger bump and REVIEW THE DIFF. See docs/development/oracle.md.
#
# The command line is the source's words, then the arguments Reporter always
# adds (`--no-conf --pager=n --color=n -O json`), then `-f` per journal. The
# live check in the test runs the validator's canonical argv for the same
# source; both must give the same answer, and the check says so if not.
#
# hledger writes absolute paths into `print` and `aregister` (`sourceName`);
# the repository prefix is stripped so the goldens are portable.
#
# Never reads $LEDGER_FILE or a config: every call passes -f and --no-conf.
set -euo pipefail

cd "$(dirname "$0")/.."
root=$(pwd -P)

HLEDGER=${HLEDGER:-hledger}
export LC_ALL=C.UTF-8 LANG=C.UTF-8
unset LEDGER_FILE

DIR=${1:-fixtures/oracle/reports}
MANIFEST=$DIR/cases.toml
OUT=$DIR/golden

rm -rf "$OUT"
mkdir -p "$OUT"

count=0
while IFS=$'\t' read -r _ name journals source; do
    # The source is split the way a shell would, so it must not be able to
    # do anything else a shell would.
    case "$source" in
        *['$`;&<>()\']*)
            echo "ERROR: $name: the source may not contain \$ \` ; & < > ( ) or \\" >&2
            exit 1
            ;;
    esac
    eval "words=($source)"
    files=()
    for journal in $journals; do
        files+=(-f "$journal")
    done
    if ! "$HLEDGER" "${words[@]}" --no-conf --pager=n --color=n -O json "${files[@]}" \
        </dev/null >"$OUT/$name.json.tmp"; then
        echo "ERROR: $name: hledger refused: $source" >&2
        exit 1
    fi
    sed "s#$root/##g" "$OUT/$name.json.tmp" >"$OUT/$name.json"
    rm -f "$OUT/$name.json.tmp"
    if grep -q "$root" "$OUT/$name.json"; then
        echo "refusing to commit an absolute path in $name.json" >&2
        exit 1
    fi
    count=$((count + 1))
    printf '%-32s %s\n' "$name" "$source"
done < <(awk -v table=case -v keys=name,journals,source -f scripts/oracle-manifest.awk "$MANIFEST")

"$HLEDGER" --version >"$DIR/HLEDGER_VERSION"
echo "regenerated $count report goldens in $OUT ($(cat "$DIR/HLEDGER_VERSION"))"
