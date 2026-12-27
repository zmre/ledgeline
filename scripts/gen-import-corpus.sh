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
# golden/NAME/hledger.stderr, for reference only. Warnings hledger prints for
# a case it accepts go to golden/NAME/hledger.warnings.
#
# A case with `branch = "B"` uses rules that are only on hledger's branch B,
# not yet in a release. Its golden comes from $HLEDGER_BRANCH, an hledger
# built from that branch, and that binary's version goes to
# HLEDGER_VERSION.B. Without HLEDGER_BRANCH, those goldens are kept as they
# are.
#
# For each [[dedup]], in a scratch folder (never the fixtures), with the data
# file always staged as `bank.csv` (hledger keys its state on the file name):
#   1. the old CSV:  import --catchup              -> catchup.latest / .seen
#      (with `old_rules`, when the case names one)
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

scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
scratch_real=$(cd "$scratch" && pwd -P)

# The previous goldens, for the branch cases kept when there is no binary.
if [ -d "$OUT" ]; then
    mv "$OUT" "$scratch/previous"
fi
mkdir -p "$OUT"

branch_version=
if [ -n "${HLEDGER_BRANCH:-}" ]; then
    branch_version=$("$HLEDGER_BRANCH" --version)
fi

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
kept=0
branches=()
# Unit separators, not tabs: tabs are IFS whitespace, so an empty `expect`
# between two values would vanish and shift `branch` into its place.
while IFS=$'\037' read -r _ name csv rules expect branch; do
    dest=$OUT/$name
    bin=$HLEDGER
    if [ -n "$branch" ]; then
        if [ -z "$branch_version" ]; then
            if [ ! -d "$scratch/previous/$name" ]; then
                echo "ERROR: $name: needs hledger's $branch branch; set HLEDGER_BRANCH" >&2
                exit 1
            fi
            cp -R "$scratch/previous/$name" "$dest"
            kept=$((kept + 1))
            printf '%-40s kept (no HLEDGER_BRANCH for %s)\n' "$name" "$branch"
            continue
        fi
        bin=$HLEDGER_BRANCH
        case " ${branches[*]-} " in
            *" $branch "*) ;;
            *) branches+=("$branch") ;;
        esac
    fi
    mkdir -p "$dest"
    if "$bin" --no-conf "${as_written[@]}" print -f "$csv" --rules "$rules" -O json \
        </dev/null >"$scratch/out" 2>"$scratch/err"; then
        if [ "$expect" = "error" ]; then
            echo "ERROR: $name: hledger accepted it, but the manifest expects an error" >&2
            exit 1
        fi
        portable <"$scratch/out" >"$dest/hledger.json"
        refuse_paths "$dest/hledger.json"
        if [ -s "$scratch/err" ]; then
            portable <"$scratch/err" >"$dest/hledger.warnings"
            refuse_paths "$dest/hledger.warnings"
        fi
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
done < <(awk -v table=case -v keys=name,csv,rules,expect,branch -f scripts/oracle-manifest.awk "$MANIFEST" |
    tr '\t' '\037')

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
while IFS=$'\t' read -r _ name old new rules old_rules; do
    dest=$OUT/$name
    work=$scratch/$name
    mkdir -p "$dest" "$work"
    cp "${old_rules:-$rules}" "$work/bank.rules"
    : >"$work/main.journal"
    run_import() {
        (cd "$work" && "$HLEDGER" --no-conf -I -f main.journal import "$@" \
            --rules bank.rules bank.csv </dev/null)
    }
    cp "$old" "$work/bank.csv"
    run_import --catchup >/dev/null
    keep_state "$work" "$dest/catchup"
    cp "$rules" "$work/bank.rules"
    cp "$new" "$work/bank.csv"
    run_import --dry-run | portable >"$dest/dry-run.journal"
    run_import >/dev/null
    keep_state "$work" "$dest/import"
    (cd "$work" && "$HLEDGER" --no-conf -I -f main.journal print -O json </dev/null) |
        portable >"$dest/proposed.json"
    refuse_paths "$dest/proposed.json"
    dedups=$((dedups + 1))
    printf '%-40s dedup\n' "$name"
done < <(awk -v table=dedup -v keys=name,old,new,rules,old_rules -f scripts/oracle-manifest.awk "$MANIFEST")

echo "$version" >"$DIR/HLEDGER_VERSION"
for branch in "${branches[@]-}"; do
    [ -n "$branch" ] && echo "$branch_version" >"$DIR/HLEDGER_VERSION.$branch"
done
echo "regenerated $ok import goldens, $errors error cases and $dedups dedup cases in $OUT ($version)"
if [ "$kept" -gt 0 ]; then
    echo "kept $kept goldens from hledger branches (set HLEDGER_BRANCH to regenerate them)"
fi
