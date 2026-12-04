#!/usr/bin/env bash
# Regenerate the hermetic parse-corpus goldens under fixtures/corpus/ from the
# real hledger CLI. The corpus is a curated set of journal snippets adapted from
# hledger's own parse tests (hledger/test/journal/*.test); the committed
# *.print.json goldens let crates/ledgeline-core/tests/corpus.rs run without
# hledger installed. Rerunning after an hledger upgrade produces a reviewable
# diff. Run directly in the nix shell (sibling of scripts/gen-golden.sh).
#
# For each fixtures/corpus/*.journal (a journal hledger ACCEPTS): capture
#   hledger -f FILE print -O json  ->  FILE-without-.journal + .print.json
# For each fixtures/corpus/errors/*.journal (a journal hledger REJECTS): confirm
# `hledger print` exits non-zero and drop a .expect-error marker beside it.
#
# Plan 55 (hledger 2): Ledgeline reads every book the way hledger 2.0 does, so
# hledger 2 is the oracle too. With `hledger2` (or $HLEDGER2) on PATH:
#   - every fixtures/corpus/*.journal and fixtures/corpus/hledger2/*.journal
#     gets a `.print-2.json` golden from hledger 2, with the absolute repo path
#     stripped from sourceName;
#   - the error set must be rejected by hledger 2 as well;
#   - fixtures/corpus/hledger2/errors/*.journal are hledger 2's NEW strictness
#     errors: hledger 2 must reject them and hledger 1.52 accept them
#     (Ledgeline reads them with a strict-syntax diagnostic).
# The 1.52 goldens and error set need hledger 1.52 specifically: it comes from
# $HLEDGER, else `hledger1`, else `hledger` (the dev shell's names changed when
# `hledger` became 2.0).
set -euo pipefail

if [ -z "${HLEDGER:-}" ]; then
    if command -v hledger1 > /dev/null; then HLEDGER=hledger1; else HLEDGER=hledger; fi
fi
case "$("$HLEDGER" --version)" in
    "hledger 1."*) ;;
    *) echo "ERROR: $HLEDGER is not hledger 1.x; set HLEDGER to a 1.52 binary" >&2; exit 1 ;;
esac

cd "$(dirname "$0")/.."

CORPUS=fixtures/corpus
ERRORS=$CORPUS/errors

accepted=0
for f in "$CORPUS"/*.journal; do
    out="${f%.journal}.print.json"
    if ! "$HLEDGER" -f "$f" print -O json > "$out"; then
        echo "ERROR: hledger rejected $f, but it is a corpus (accepted) fixture" >&2
        rm -f "$out"
        exit 1
    fi
    accepted=$((accepted + 1))
done

rejected=0
for f in "$ERRORS"/*.journal; do
    if "$HLEDGER" -f "$f" print -O json > /dev/null 2>&1; then
        echo "ERROR: hledger accepted $f, but it is an error (rejected) fixture" >&2
        exit 1
    fi
    : > "${f%.journal}.expect-error"
    rejected=$((rejected + 1))
done

echo "regenerated $accepted print.json goldens in $CORPUS ($("$HLEDGER" --version))"
echo "confirmed $rejected rejected fixtures in $ERRORS"

# --- hledger 2 -------------------------------------------------------------
HLEDGER2=${HLEDGER2:-hledger2}
if ! command -v "$HLEDGER2" > /dev/null; then
    echo "skipping hledger 2 goldens: $HLEDGER2 not found" >&2
    exit 0
fi
root="$PWD/"
accepted2=0
for f in "$CORPUS"/*.journal "$CORPUS"/hledger2/*.journal; do
    out="${f%.journal}.print-2.json"
    if ! "$HLEDGER2" -f "$f" print -O json > "$out.tmp"; then
        echo "ERROR: hledger 2 rejected $f, but it is a corpus (accepted) fixture" >&2
        rm -f "$out.tmp"
        exit 1
    fi
    sed "s#\"$root#\"#g" "$out.tmp" > "$out"
    rm -f "$out.tmp"
    accepted2=$((accepted2 + 1))
done
for f in "$ERRORS"/*.journal; do
    if "$HLEDGER2" -f "$f" print -O json > /dev/null 2>&1; then
        echo "ERROR: hledger 2 accepted $f, but it is an error (rejected) fixture" >&2
        exit 1
    fi
done
strict=0
for f in "$CORPUS"/hledger2/errors/*.journal; do
    if "$HLEDGER2" -f "$f" print -O json > /dev/null 2>&1; then
        echo "ERROR: hledger 2 accepted $f, but it is a strictness fixture" >&2
        exit 1
    fi
    if ! "$HLEDGER" -f "$f" print -O json > /dev/null 2>&1; then
        echo "ERROR: hledger 1.52 rejected $f, but it is a strictness fixture" >&2
        exit 1
    fi
    strict=$((strict + 1))
done
echo "regenerated $accepted2 print-2.json goldens ($("$HLEDGER2" --version))"
echo "confirmed $strict hledger 2 strictness fixtures"
