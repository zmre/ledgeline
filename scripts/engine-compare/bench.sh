#!/usr/bin/env bash
# Cold-process + warm timings: hledger 2 vs rustledger vs Ledgeline, following
# https://hledger.org/PERFORMANCE.html. Results are local only (not published).
#
# Prep (once), with ROOT=/tmp/hledger-bench:
#   - hledger corpus: compile hledger's tools/generatejournal.hs (GPL, not vendored)
#     and run `generatejournal N 1000 10 > $ROOT/corpus/{1k,10k,100k,1M}txns-1kaccts.journal`
#   - Ledgeline corpus: `cargo run --release -p ledgeline-core --example gen_journal --
#     1000 10000 100000 1000000`, copied to $ROOT/corpus-ll/
#   - Beancount copies for rustledger (rustledger reads only Beancount):
#       hledger -f X.journal --alias '/^/=Assets:' print --export -o X.beancount   (hledger corpus)
#       hledger -f X.journal -c '1000.00 EUR' -c '$1000.00' print --export -o X.beancount (ours)
#   - rustledger: `cargo install rustledger --locked --root /tmp/rustledger-bench`
#   - `cargo build --release -p ledgeline`
#   - correctness: `ledgeline bench balance --csv X | sort` must equal
#     `hledger -f X balance --flat -O csv | awk -f split-hledger-csv.awk | sort`
#
# Usage (inside: nix-shell -p hyperfine coreutils python3):
#   bench.sh SIZE...            e.g. bench.sh 1k 10k 100k 1M
#   python3 summarize.py $ROOT/results
# Env: SETS="hl ll" (hledger-generated corpus, Ledgeline corpus), REPORTS, TOOLS, OUT, HL, RL, LL, ROOT.
set -uo pipefail

HL=${HL:-$(command -v hledger)}
RL=${RL:-/tmp/rustledger-bench/bin/rledger}
LL=${LL:-$(cd "$(dirname "$0")/../.." && pwd)/target/release/ledgeline}
ROOT=${ROOT:-/tmp/hledger-bench}
OUT=${OUT:-$ROOT/results}
SETS=${SETS:-"hl ll"}
REPORTS=${REPORTS:-"balance print register stats"}
TOOLS=${TOOLS:-"hledger rledger ledgeline"}
has() { case " $TOOLS " in *" $1 "*) return 0 ;; esac; return 1; }
LIMIT=300 # seconds, like the hledger page's 5-minute kill
mkdir -p "$OUT"
export LEDGELINE_IGNORE_USER_HLEDGER_CONF=1

file_for() { # set size ext
    local n
    case $2 in 1k) n=1000 ;; 10k) n=10000 ;; 100k) n=100000 ;; 1M) n=1000000 ;; esac
    case $1 in
    hl) echo "$ROOT/corpus/$2txns-1kaccts.$3" ;;
    ll) echo "$ROOT/corpus-ll/synthetic-v1-$n.$3" ;;
    esac
}

rl_report() { case $1 in balance) echo balances ;; print) echo journal ;; *) echo "$1" ;; esac; }

runs_for() { case $1 in 1M) echo "--runs 2" ;; 100k) echo "--runs 3 --warmup 1" ;; *) echo "--runs 5 --warmup 2" ;; esac; }

# time one command with hyperfine (best-of / median) and one /usr/bin/time -l for peak RSS
measure() { # name cmd
    local name=$1 cmd=$2
    echo ">> $name: $cmd" >&2
    hyperfine -N $RUNS --export-json "$OUT/$name.json" \
        "timeout $LIMIT $cmd" >/dev/null 2>"$OUT/$name.err" || echo "!! $name failed/killed" >&2
    { /usr/bin/time -l timeout $LIMIT $cmd >/dev/null; } 2>&1 | awk '/maximum resident set size/{print $1}' >"$OUT/$name.rss"
}

for size in "$@"; do
    RUNS=$(runs_for "$size")
    for set in $SETS; do
        J=$(file_for "$set" "$size" journal)
        B=$(file_for "$set" "$size" beancount)
        for r in $REPORTS; do
            if has hledger; then
                measure "$set-$size-$r-hledger" "$HL -n -f $J $r"
                # warm: hledger run (parse once) with the report twice minus once = one warm report
                measure "$set-$size-$r-hledger_run1" "$HL -n -f $J run -- $r"
                measure "$set-$size-$r-hledger_run2" "$HL -n -f $J run -- $r -- $r"
            fi
            if has rledger; then
                measure "$set-$size-$r-rledger" "$RL report $B $(rl_report "$r") --no-cache"
                # populate the on-disk cache, then time the cached path
                "$RL" report "$B" "$(rl_report "$r")" >/dev/null 2>&1
                measure "$set-$size-$r-rledger_cached" "$RL report $B $(rl_report "$r")"
            fi
            if has ledgeline; then
                measure "$set-$size-$r-ledgeline" "$LL bench $r $J"
                # warm: ledgeline in-process, report step only (min/median on stderr)
                "$LL" bench "$r" "$J" --warm --repeat 5 >/dev/null 2>"$OUT/$set-$size-$r-ledgeline_warm.txt"
            fi
        done
    done
done
echo "done: $OUT" >&2
