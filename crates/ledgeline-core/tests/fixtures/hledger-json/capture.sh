#!/usr/bin/env bash
# Goldens for `ledgeline_core::hledger::json` (plan 57 R1): hledger's `-O json`
# for every report shape the decoder reads, over the invented books in
# `books/` (the spike S3 journal, reporter/spikes/s3). Re-run after an hledger
# upgrade and review the diff:
#
#   crates/ledgeline-core/tests/fixtures/hledger-json/capture.sh
#
# writes `v2/` with `hledger` (2.x) and `v1/` with `hledger1` (1.5x), the two
# the dev shell provides. hledger writes absolute source paths into `print`
# and `aregister` (`tsourcepos`); they are rewritten to `/books/…` so the
# goldens do not depend on where the repository is checked out.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
capture() {
    local bin=$1 out=$here/$2
    mkdir -p "$out"
    run() {
        local name=$1; shift
        "$bin" --no-conf --pager=n --color=n -f "$here/books/all.journal" "$@" -O json \
            | sed "s#$here/books/#/books/#g" >"$out/$name.json"
    }
    run bal          bal
    run bal_pct      bal -% expenses
    run bal_M_pivot  bal -M --pivot color expenses
    run bal_budget   bal -M --budget -b 2026-10 -e 2027-01
    run bal_count    bal -D --count habits -b 2026-12-01 -e 2026-12-04
    run bal_H        bal -M -H body
    run bal_T_A      bal -M -T -A fitness
    run reg          reg fitness
    run areg         areg assets:checking
    run print        print
    run bs           bs -M
    run bse          bse
    run is           is -M
    run cf           cf
}
capture hledger v2
capture hledger1 v1
