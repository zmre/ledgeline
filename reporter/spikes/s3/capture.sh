#!/usr/bin/env bash
# Spike S3 (plan 57): capture hledger 2.0 JSON for every report shape Reporter
# reads. Invented data only. Usage: capture.sh OUTDIR
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
out=${1:?usage: capture.sh OUTDIR}
mkdir -p "$out"
run() {
    local name=$1; shift
    hledger --no-conf --pager=n --color=n -f "$here/all.journal" "$@" -O json >"$out/$name.json"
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
