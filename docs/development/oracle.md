---
title: The hledger oracle
description: "How native engines are checked against hledger: committed goldens, the equivalence rule, adding a case, regenerating after an hledger bump, and plugging an engine in."
order: 47
tags: [development]
---

# The hledger oracle

Some places Ledgeline runs, like the iOS apps, have no `hledger` binary. There, the work hledger does on the desktop (turning a CSV into transactions with a rules file, answering Reporter's `bal`, `reg`, `bs` and friends) has to be done by Rust engines inside the app. Those engines are built from hledger's manual, its observed output and its own test suite, and checked against hledger itself.

The oracle is that check. hledger's answers to a corpus of cases are captured once as committed `-O json` goldens. Any engine's answer to the same case is compared with the golden under one equivalence rule. The goldens are committed so `cargo test` runs the comparison anywhere, including the Nix test sandbox, which has no hledger.

## What's where

| Path | What it is |
| --- | --- |
| `fixtures/oracle/import/cases.toml` | The import cases: a CSV and a rules file each, plus overlap-detection (`[[dedup]]`) cases |
| `fixtures/oracle/import/golden/` | hledger's answers: `NAME/hledger.json` (and `NAME/hledger.warnings` when hledger warned), or `NAME/hledger.stderr` for a pair hledger refuses; for a dedup case, `proposed.json`, `dry-run.journal` and the state files |
| `fixtures/oracle/import/features/`, `dedup/` | Small fixtures written for one rules feature each |
| `fixtures/oracle/import/upstream/csv-test/` | Cases taken from hledger's own `hledger/test/csv.test` |
| `fixtures/oracle/import/upstream/csv-merge-test/` | Cases taken from `hledger/test/csv-merge.test` (the `merge by`, `merge while` and `each row` rules) |
| `fixtures/oracle/reports/cases.toml` | The report cases: journals plus a Reporter block's source line |
| `fixtures/oracle/reports/golden/NAME.json` | hledger's `-O json` for each |
| `fixtures/oracle/reports/upstream/` | Journals taken from hledger's own functional tests (`hledger/test/`), one folder per test file |
| `fixtures/oracle/flags/` | Hand-made report cases, one per flag precedence or span rule, in the same format (see [Report options](reporter.md#report-options)) |
| `*/HLEDGER_VERSION` | The hledger that made the goldens; `HLEDGER_VERSION.BRANCH` the one that made a branch's |
| `ledgeline_core::oracle` (feature `oracle`) | The canonical transaction and the comparator |
| `reporter_core::table::compare` (feature `oracle`) | The same rule for whole `DataTable`s |
| `crates/ledgeline-core/tests/oracle_import.rs` | The import suite |
| `reporter/crates/reporter-core/tests/oracle_reports.rs` | The report suite |
| `reporter/crates/reporter-core/tests/oracle_flags.rs` | Every report and flags case resolved by core's report-options interpreter: its columns against hledger's `prDates`/`cbrDates`, and no row deeper than the resolved depth. A report case the interpreter refuses is pending and counted in the summary line |
| `scripts/gen-import-corpus.sh`, `scripts/gen-report-corpus.sh [DIR]` | Regenerate the goldens (`just oracle-corpus`); the report script takes `fixtures/oracle/flags` for the flags corpus |
| `scripts/extract-upstream-csv-tests.sh [csv-merge.test]` | Re-seed the cases taken from hledger's CSV tests (`csv.test`, or `csv-merge.test`) |
| `scripts/extract-upstream-report-tests.sh` | Re-seed the report cases taken from hledger's functional tests |
| `fixtures/native-check/` | Journals that each probe one rule of `hledger check`, `check accounts` and `check commodities`, with `expected.tsv`: hledger's pass or fail, and the file and line of the first problem, for every journal and command |
| `crates/ledgeline-core/tests/native_check.rs` | `ledgeline_core::hledger_check` (the three commands without hledger, for the iOS apps) against `expected.tsv`. `LOCATION_DIFFERS` lists the cases named at another line on purpose, `REFUSED` the ones the native checks decline to answer |
| `scripts/gen-native-check-golden.sh` | Regenerates `expected.tsv` (also run by `just oracle-corpus`) |

Both `oracle` features are off by default. Each crate turns its own on for its tests through a dev-dependency on itself, and any other crate's tests can enable them the same way.

## The equivalence rule

Results are compared as parsed values, never as text. Whitespace, alignment, digit grouping and the number of displayed decimals don't matter.

- **Exact:** dates and secondary dates, transaction and posting status marks, codes, descriptions, transaction and posting comments (each line trimmed, blank lines dropped), accounts, real or virtual postings, commodities, costs (`@` or `@@`, their commodity, and their quantity under the same rule as any quantity; a `@@` total carries its amount's sign, as in hledger's JSON), balance assertions (present or not, `=`/`==`, `*`, and the asserted amount), tags, the number of transactions and of postings in each, and the sign of every amount.
- **Quantities** must be equal at full precision, or differ by at most half a unit of the commodity's display precision. The precision is hledger's (`asprecision` in its JSON). At precision 2, `10.555` against `10.56` passes and `10.555` against `10.561` fails.
- **Opposite signs always fail**, whatever their size: `0.01` against `-0.01` fails even where half a unit is wider. The difference is reported as `sign`.
- **Zero against non-zero always fails**, even within half a unit: `0` against `0.001` at precision 2 is reported as `zero vs non-zero`. A small amount that one side has and the other doesn't usually has a cause worth finding.
- **A posting on another account always fails.**
- **Order:** postings, transactions and report rows are ordered lists, and order is part of hledger's answer. When the only difference is the order, the comparator reports one difference of its own kind (`posting order (order only)`, `transaction order (order only)`, `row order (order only)`) instead of a list of field mismatches, so it is easy to tell apart from a wrong number. It still fails the case (`ORDER_ONLY_FAILS` in each suite).

In a report table, a commodity missing from one side's cell counts as zero there, so an empty cell and `$0` agree, and an empty cell against `$0.001` is a zero-vs-non-zero failure. Commodity styles (symbol side, spacing, digit groups) are display and aren't compared.

The half-unit allowance is for an engine against hledger (`Tolerance::HalfDisplayUnit`, the default of `compare` and `compare_tables`). The live check below compares hledger with its own committed answers, where any change at all is news, so it uses `Tolerance::Exact` (`compare_with`, `compare_tables_with`): quantities must be equal at full precision, and everything else is the same.

### Tags

hledger's JSON mixes inherited tags into a posting's `ptags`: the posting's own, then its account's, then its commodities'. It also adds hidden tags of its own (`_generated-posting`, `_modified-transaction`, `_ptype`). Transaction tags are not copied into `ptags`. Core's model keeps a posting's own tags, plus the generated-posting pair on an auto posting.

Both sides go through the same filter, `oracle::own_tags`: a tag counts when its name doesn't start with `_` and the item's own comment declares it. So inherited and hidden tags drop out of hledger's side and generated ones out of ours, the same way.

### Differences read like this

```text
case feature-costs-and-postings: 1 difference(s)
    txn #2 2026-04-15 "sell msft", posting 3 (assets:broker:cash): quantity: hledger 798.50 $ | ours 798.40 $ (beyond ±0.005)
```

Each line names the case, the transaction (position, date, description), the posting, the field, then hledger's value and ours. A missing or extra transaction is shown whole. Report differences name the row and column instead.

## Running it

```sh
# Always on: goldens decode and equal themselves; each case goes to the native engine.
cargo test -p ledgeline-core --test oracle_import
cargo test -p ledgeline-reporter-core --test oracle_reports
cargo test -p ledgeline-reporter-core --test oracle_flags
cargo test -p ledgeline-core --test native_check

# Live: re-run hledger on every case and compare with the committed goldens.
LEDGELINE_HLEDGER=$(which hledger) LEDGELINE_HLEDGER_ORACLE_CHECK=1 \
    cargo test -p ledgeline-core --test oracle_import
LEDGELINE_HLEDGER=$(which hledger) LEDGELINE_HLEDGER_ORACLE_CHECK=1 \
    cargo test -p ledgeline-reporter-core --test oracle_reports
LEDGELINE_HLEDGER=$(which hledger) LEDGELINE_HLEDGER_ORACLE_CHECK=1 \
    cargo test -p ledgeline-reporter-core --test oracle_flags
LEDGELINE_HLEDGER=$(which hledger) LEDGELINE_HLEDGER_ORACLE_CHECK=1 \
    cargo test -p ledgeline-core --test native_check
```

The always-on suites print a summary such as `import oracle: 0 pending, 201 passing, 0 failing`. A pending case has no native engine yet and doesn't fail the test. A failing case does, and the failure lists its differences.

A report case with `differs = "why"` is a known difference: Ledgeline means to answer it differently from hledger, and the summary counts it apart. It must still differ, so the suite fails once it agrees, and its golden stays hledger's answer for the live check. Each says why. The nine at present come from three hledger rules Ledgeline doesn't copy:

- **Cash by name.** Once some account declares Cash, hledger stops reading Cash from other accounts' names (six cases). The `reading-base-type-*` cases declare the base type and agree.
- **`--related` with `type:`.** hledger matches those postings without account types, so `type:` matches none of them (two cases).
- **`aregister -V` with `not:cur:`.** hledger's `aregister` tests the term on the amounts after valuing them, so euro postings shown in dollars pass `not:cur:€`. Ledgeline tests the amounts as written, as hledger's own `balance` and `register` do (one case; `values-reg-not-currency` shows `register`).

The import suite asks two more things of the engine. When hledger warned about a case it accepted (`hledger.warnings`), the engine's `Conversion::warnings` must hold the same warnings, compared as text without hledger's `Warning: FILE:` prefix, in any order. When hledger refuses a case at a line of the rules file, the engine's refusal must name that line; `ERROR_LINE_DIFFERENCES` lists the cases where ours names a different line on purpose, each with why.

The live check is part of `just hledger-checks`. It takes the binary from `LEDGELINE_HLEDGER` (else `hledger` on `PATH`), runs it with `--no-conf`, a scrubbed environment and `LC_ALL=C.UTF-8`, and compares its answer with the golden under the same rule, with quantities exactly equal. In its messages "hledger" is the golden and "ours" is the live hledger.

| Variable | Effect |
| --- | --- |
| `LEDGELINE_HLEDGER_ORACLE_CHECK=1` | Turns on the live check in every suite above |
| `LEDGELINE_HLEDGER` | The hledger the live check runs |
| `HLEDGER` | The hledger the generator scripts run (default `hledger`) |
| `HLEDGER_SRC` | Where the `extract-upstream-*` scripts find hledger's source (default: the flake's `hledger-src` input) |
| `HLEDGER_BRANCH` | The hledger built from an unreleased branch that `gen-import-corpus.sh` runs the `branch` cases on; without it, their goldens are kept |
| `LEDGELINE_HLEDGER_BRANCH` | The same binary for the live check; without it, the `branch` cases are skipped and the check says how many |
| `LEDGELINE_ORACLE_PENDING=WORDS` | The report suite also lists, by name and source, each pending case whose reason contains `WORDS` (`change:`), with `--nocapture` |

### On your own books: shadow mode

The corpus is invented books. To compare the engines on real ones, run a debug build of Reporter with `LEDGELINE_REPORTER_SHADOW=1`: every hledger block the native engine computes also runs on hledger, and any difference is printed to stderr under the same rule, with the block's source. `ledgeline-reporter query REPORT.md` does it for one report from a terminal. The dev shell sets the variable. Release builds ignore it.

A debug build of Ledgeline does the same for the assistant without being asked. Each `hledger` tool or `totals` report the native engine answers is also run on hledger when hledger runs. Any difference goes to stderr, prefixed `ledgeline: shadow:` and with the hledger command. So does a journal the native engine refuses that hledger reads. The assistant still gets the native answer.

## Adding a case

**An import case.** Put the CSV and rules file under `fixtures/` (a new feature fixture goes in `fixtures/oracle/import/features/`) and add an entry to `fixtures/oracle/import/cases.toml`:

```toml
[[case]]
name = "feature-amount-in-out"
csv = "fixtures/oracle/import/features/amount-in-out.csv"
rules = "fixtures/oracle/import/features/amount-in-out.csv.rules"
notes = "what the case is for"
```

Add `expect = "error"` when hledger refuses the pair: the golden is then its stderr, kept for reference, and a native engine must refuse too, in its own words. Add `upstream = "hledger/test/…"` when the case comes from one of hledger's tests, and `branch = "…"` when it uses rules only an unreleased hledger branch reads. Then run `scripts/gen-import-corpus.sh`.

The generator runs `hledger --no-conf --ignore-lots print -f CSV --rules RULES -O json` from the repository root, the same command line the import preview uses (`--ignore-lots` only on hledger 2). A dedup case runs in a scratch folder with the data file always named `bank.csv`, because hledger keeps its `.latest`/`.seen` state per file name: `import --catchup` on the old CSV, then `import --dry-run` and `import` on the new one. Its optional `old_rules` names a different rules file for the catch-up, for data whose rules changed how overlap is found.

**A report case.** Add an entry to `fixtures/oracle/reports/cases.toml` with the journals and the block's source line, exactly as a Reporter block would carry it, then run `scripts/gen-report-corpus.sh`:

```toml
[[case]]
name = "sample-bal-monthly"
journals = ["fixtures/sample.journal"]
source = "bal -M -b 2026-01-01 -e 2026-07-01 expenses"
```

Use fixed dates. A relative period or a bare `--forecast` makes the golden depend on the day it was made. The source must pass Reporter's validator, and the live check runs the validator's canonical argv for it.

The manifests are TOML kept to a flat subset (one `key = "value"` per line, double quotes, no escapes) because the generators read them with `scripts/oracle-manifest.awk`. Inside a source, put a word with spaces or shell characters in single quotes (`'--period=monthly in 2013'`, `'amt:>0'`). The generator splits it into words honouring the quotes and expands nothing.

### Cases from hledger's tests

Many cases come from hledger's own test suite: the CSV cases from `hledger/test/csv.test`, and most report cases from its functional tests for balance, register, the compound reports, budgets, forecasts, pivots, queries and valuation. Each one records its upstream file in the manifest (`upstream = "hledger/test/…"`), so if we ever needed to rebuild a part of the engines without those tests, we can find and replace exactly those cases.

`scripts/extract-upstream-report-tests.sh` reads the pinned hledger's test files and keeps a test when it reads its journal with `-f` (the test's stdin block, or a journal file beside it), its command passes Reporter's validator once the `-f` files are taken out, hledger answers it, the answer is the same under two far-apart `--today` dates, and the answer decodes into a `DataTable` from a journal core can read. Flags that only change how a report is printed (`-O csv`, `--pretty`, `-w`) are dropped, and the case's `notes` say so. The script ends with the tests it left out, counted by reason, and lists by name any answer the suite could not use. The goldens come from running hledger, never from the tests' expected text. Then run `scripts/gen-report-corpus.sh`.

### Rules from an unreleased hledger branch

A case that uses rules only an unreleased hledger branch reads says `branch = "NAME"`, since the bundled hledger can't make its golden. Build hledger from a checkout of that branch, then:

```sh
HLEDGER_SRC=~/src/hledger HLEDGER=/path/to/branch/hledger \
    scripts/extract-upstream-csv-tests.sh csv-merge.test   # if its cases come from a test file
HLEDGER_BRANCH=/path/to/branch/hledger scripts/gen-import-corpus.sh
```

The binary's version goes to `HLEDGER_VERSION.NAME`. Without `HLEDGER_BRANCH`, `gen-import-corpus.sh` keeps those goldens as they are and regenerates the rest. The live check (`just hledger-checks`) runs them on `LEDGELINE_HLEDGER_BRANCH` when it is set, and otherwise skips them and says so, so the bundled hledger's check doesn't fail on rules it can't read. Once the branch reaches the hledger Ledgeline bundles, drop the `branch` keys and regenerate. No case needs one at present.

An upstream case may be an empty report, since some of hledger's tests check exactly that. A case written here should show something, and the suite says so if it doesn't.

After adding fixtures, check `git status --ignored --short fixtures`: the repository's `.gitignore` hides `*-journal` names and `fixtures/**/ledgeline.toml`, and a global gitignore may drop `*.pem`. `git add -f` anything that should be committed.

## After an hledger bump

1. `just hledger-checks`. The oracle's live check fails on every case whose answer changed, and names the field.
2. `just oracle-corpus`, which regenerates both corpora, `fixtures/native-check/expected.tsv` and each `HLEDGER_VERSION`.
3. Review the diff of `fixtures/oracle/` and `fixtures/native-check/` as a list of hledger's behaviour changes. A native engine that matched the old answer now fails the always-on suite, which is the point.
4. When hledger's tests change, re-run `scripts/extract-upstream-csv-tests.sh` before `gen-import-corpus.sh`, and `scripts/extract-upstream-report-tests.sh` before `gen-report-corpus.sh`.

## Plugging in a native engine

Each suite has one hook, and an engine plugs in by changing that one function.

**Imports.** `native_import` in `oracle_import.rs` returns `None` today:

```rust
fn native_import(csv: &Path, rules: &Path) -> Option<Result<Vec<CanonTransaction>, String>> {
    Some(rules_engine::convert(csv, rules).map(|journal| oracle::from_journal(&journal)))
}
```

`Err` is a refusal, which is right for an `expect = "error"` case and a failure for any other. `native_dedup` takes the case (the old CSV, the new CSV and the rules for each) and returns a `DedupOutcome`: the `.latest`/`.seen` text after catching up, the proposed transactions, and the state after the import.

An engine that produces core `Transaction`s gets the canonical form from `CanonTransaction::from(&txn)` or `oracle::from_journal`. One that produces hledger-shaped JSON uses `oracle::from_hledger_print`.

**Reports.** `native_report` in `oracle_reports.rs` runs Reporter's `NativeEngine`, which hands hledger commands to core's `commands` module (`print` so far, over `commands::load`, hledger's reading step). A `NeedsHledger` answer counts as pending, with its reason; the test prints the pending cases grouped by reason, most first, which is the list of what to build next. As `commands` computes more, cases start passing or failing with no change to the suite. The `reading-*` cases cover what hledger's own tests don't: several `-f` files, timedot and timeclock entries among transactions, and `--alias`.
