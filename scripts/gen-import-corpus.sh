#!/usr/bin/env bash
# Regenerate the CSV-import oracle goldens under fixtures/oracle/import/golden/
# from the real hledger, for every case in fixtures/oracle/import/cases.toml.
#
# Why goldens: a native rules engine has to produce what hledger produces,
# and the only authority on that is hledger. These are its real answers,
# committed, so `cargo test` compares against them with no hledger installed
# (crates/ledgeline-core/tests/oracle_import.rs). Rerun after an hledger bump
# and REVIEW THE DIFF: a change here is hledger changing its mind.
# See docs/development/oracle.md.
#
# For each [[case]]:
#   hledger --no-conf [--ignore-lots] print -f CSV --rules RULES -O json
# (the argv the import pipeline's preview uses) writes golden/NAME/hledger.json.
# A case with expect = "error" must fail; its stderr goes to
# golden/NAME/hledger.stderr, for reference only.
#
# For each [[dedup]], in a scratch folder (never the fixtures), with the data
# file always staged as `bank.csv` (hledger keys its state on the file name):
#   1. the old CSV:  import --catchup              -> catchup.latest / .seen
#   2. the new CSV:  import --dry-run              -> dry-run.journal
#   3. the new CSV:  import, then print -O json     -> proposed.json
#                    and the state files after it  -> import.latest / .seen
#
# hledger writes absolute paths into its JSON (`sourceName`) and errors; the
# repository and scratch prefixes are stripped so the goldens are portable
# and disclose nobody's home directory.
#
# Never reads $LEDGER_FILE or a config: every call passes -f and --no-conf.
set -euo pipefail

cd "$(dirname "$0")/.."
root=$(pwd -P)

HLEDGER=${HLEDGER:-hledger}
export LC_ALL=C.UTF-8 LANG=C.UTF-8
unset LEDGER_FILE

DIR=fixtures/oracle/import
MANIFEST=$DIR/cases.toml
OUT=$DIR/golden

version=$("$HLEDGER" --version)
# hledger 2 tracks lots on what it reads; the import pipeline turns that off
# (entries as the rules wrote them), and 1.x rejects the flag.
as_written=()
case "$version" in
    "hledger 1."*) ;;
    *) as_written=(--ignore-lots) ;;
esac

rm -rf "$OUT"
mkdir -p "$OUT"

scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
scratch_real=$(cd "$scratch" && pwd -P)

# Strip the repository and scratch prefixes from stdin.
portable() {
    sed -e "s#$root/##g" -e "s#$scratch_real/##g" -e "s#$scratch/##g"
}

refuse_paths() {
    if grep -q -e "$root" -e "$scratch_real" "$1"; then
        echo "refusing to commit an absolute path in $1" >&2
        exit 1
    fi
}

ok=0
errors=0
while IFS=$'\t' read -r _ name csv rules expect; do
    dest=$OUT/$name
    mkdir -p "$dest"
    if "$HLEDGER" --no-conf "${as_written[@]}" print -f "$csv" --rules "$rules" -O json \
        </dev/null >"$scratch/out" 2>"$scratch/err"; then
        if [ "$expect" = "error" ]; then
            echo "ERROR: $name: hledger accepted it, but the manifest expects an error" >&2
            exit 1
        fi
        portable <"$scratch/out" >"$dest/hledger.json"
        refuse_paths "$dest/hledger.json"
        ok=$((ok + 1))
        printf '%-40s ok\n' "$name"
    else
        if [ "$expect" != "error" ]; then
            echo "ERROR: $name: hledger refused it:" >&2
            sed 's/^/    /' "$scratch/err" >&2
            exit 1
        fi
        portable <"$scratch/err" >"$dest/hledger.stderr"
        errors=$((errors + 1))
        printf '%-40s error (expected)\n' "$name"
    fi
done < <(awk -v table=case -v keys=name,csv,rules,expect -f scripts/oracle-manifest.awk "$MANIFEST")

# Copy the state file hledger left for bank.csv, if any, to $2.EXT.
keep_state() {
    local work=$1 prefix=$2
    for kind in latest seen; do
        if [ -f "$work/.$kind.bank.csv" ]; then
            cp "$work/.$kind.bank.csv" "$prefix.$kind"
        fi
    done
}

dedups=0
while IFS=$'\t' read -r _ name old new rules; do
    dest=$OUT/$name
    work=$scratch/$name
    mkdir -p "$dest" "$work"
    cp "$rules" "$work/bank.rules"
    : >"$work/main.journal"
    run_import() {
        (cd "$work" && "$HLEDGER" --no-conf -I -f main.journal import "$@" \
            --rules bank.rules bank.csv </dev/null)
    }
    cp "$old" "$work/bank.csv"
    run_import --catchup >/dev/null
    keep_state "$work" "$dest/catchup"
    cp "$new" "$work/bank.csv"
    run_import --dry-run | portable >"$dest/dry-run.journal"
    run_import >/dev/null
    keep_state "$work" "$dest/import"
    (cd "$work" && "$HLEDGER" --no-conf -I -f main.journal print -O json </dev/null) |
        portable >"$dest/proposed.json"
    refuse_paths "$dest/proposed.json"
    dedups=$((dedups + 1))
    printf '%-40s dedup\n' "$name"
done < <(awk -v table=dedup -v keys=name,old,new,rules -f scripts/oracle-manifest.awk "$MANIFEST")

echo "$version" >"$DIR/HLEDGER_VERSION"
echo "regenerated $ok import goldens, $errors error cases and $dedups dedup cases in $OUT ($version)"
