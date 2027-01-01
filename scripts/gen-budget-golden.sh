#!/usr/bin/env bash
# Regenerate the budget-report goldens under fixtures/budget/ from the
# fixtures/budget/*.journal sources via the hledger CLI. Mirrors gen-golden.sh:
# goldens are committed, all dates are FIXED constants (never "today") so the
# `hledger bal -M --budget -O json` output is deterministic, and rerunning after
# an hledger upgrade yields a reviewable diff. The matching `.txt` capture is
# committed alongside each JSON purely as a human-readable reference. Run in the
# nix dev shell.
set -euo pipefail

cd "$(dirname "$0")/.."

DIR=fixtures/budget

# name|args|out-stem — one budget report each. `args` are the hledger flags
# (fixed -b/-e span, plus any --budget=DESCPAT). The Rust golden test
# (tests/budget_golden.rs) runs budget_report with matching parameters.
cases=(
  "basic|-b 2026-01-01 -e 2026-03-01 --budget|basic"
  "parents|-b 2026-01-01 -e 2026-02-01 --budget|parents"
  "unbudgeted|-b 2026-01-01 -e 2026-02-01 --budget|unbudgeted"
  "descpat|-b 2026-01-01 -e 2026-02-01 --budget=housing|descpat-housing"
  "descpat|-b 2026-01-01 -e 2026-02-01 --budget=grocer|descpat-grocer"
  "weekly|-b 2026-01-01 -e 2026-02-01 --budget|weekly"
  # One rule per period expression hledger accepts. The grammar in
  # `parse::parse_period_spec` was inferred from this CLI, so this case is the
  # only thing that proves our occurrences are hledger's and not our reading of
  # them. Six months, because the shortest form that distinguishes a multiplier,
  # a bound and an anchored weekday from a plain `~ monthly` needs that long.
  "period-forms|-b 2026-01-01 -e 2026-07-01 --budget|period-forms"
  # With a query: the actuals it picks, against the goals of its accounts.
  # `dining` and `snacks` are counted under expenses:food, whose goal the query
  # leaves out.
  "basic|-b 2026-01-01 -e 2026-03-01 --budget food|basic-food"
  "basic|-b 2026-01-01 -e 2026-03-01 --budget not:bus|basic-not-bus"
  "basic|-b 2026-01-01 -e 2026-03-01 --budget dining|basic-dining"
  "parents|-b 2026-01-01 -e 2026-02-01 --budget snacks|parents-snacks"
  "parents|-b 2026-01-01 -e 2026-02-01 --budget not:snacks|parents-not-snacks"
)

for case in "${cases[@]}"; do
  IFS='|' read -r name args stem <<<"$case"
  # shellcheck disable=SC2086 # word-splitting of $args is intentional
  hledger -f "$DIR/$name.journal" bal -M $args -O json >"$DIR/$stem.budget.json"
  # shellcheck disable=SC2086
  hledger -f "$DIR/$name.journal" bal -M $args >"$DIR/$stem.budget.txt"
done

# Budgets shown in $ (the Budget tab's bars under Show in $): ONE column over
# the whole span with `--value=then,$ --infer-market-prices`, so every actual is
# valued at its own date, as the tab values each posting. No -M: the tab's bar
# is the span, and a span of flows valued at their dates is the sum of its
# months. The goals here are all in $, so valuing them changes nothing. The
# Rust test (tests/budget_valued_golden.rs) runs budget_report_converted +
# budget_summary over the same span and compares each bar with its row.
# journal|args|out-stem
valued=(
  "$DIR/valued.journal|-b 2026-01-01 -e 2026-03-01|valued-jan-feb"
  "$DIR/valued.journal|-b 2026-02-01 -e 2026-02-20|valued-feb-partial"
  # The sample journal ("Try with sample data"): the e2e/docs year to date as
  # of the pinned 2026-07-08, the Munich trip's month, and the Berlin trip's.
  "fixtures/sample.journal|-b 2026-01-01 -e 2026-07-09|sample-ytd"
  "fixtures/sample.journal|-b 2026-06-01 -e 2026-07-01|sample-2026-06"
  "fixtures/sample.journal|-b 2025-09-01 -e 2025-10-01|sample-2025-09"
)

for case in "${valued[@]}"; do
  IFS='|' read -r journal args stem <<<"$case"
  # shellcheck disable=SC2086
  hledger -f "$journal" bal --budget --value='then,$' --infer-market-prices $args -O json >"$DIR/$stem.valued.json"
  # shellcheck disable=SC2086
  hledger -f "$journal" bal --budget --value='then,$' --infer-market-prices $args >"$DIR/$stem.valued.txt"
done

hledger --version >"$DIR/HLEDGER_VERSION"

echo "regenerated $(ls "$DIR"/*.budget.json "$DIR"/*.valued.json | wc -l | tr -d ' ') budget goldens in $DIR ($(cat "$DIR/HLEDGER_VERSION"))"
