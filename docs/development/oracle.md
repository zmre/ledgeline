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
| `fixtures/oracle/import/golden/` | hledger's answers: `NAME/hledger.json`, or `NAME/hledger.stderr` for a pair hledger refuses; for a dedup case, `proposed.json`, `dry-run.journal` and the state files |
| `fixtures/oracle/import/features/`, `dedup/` | Small fixtures written for one rules feature each |
| `fixtures/oracle/import/upstream/csv-test/` | Cases taken from hledger's own `hledger/test/csv.test` |
| `fixtures/oracle/reports/cases.toml` | The report cases: journals plus a Reporter block's source line |
| `fixtures/oracle/reports/golden/NAME.json` | hledger's `-O json` for each |
| `fixtures/oracle/flags/` | Hand-made report cases, one per flag precedence or span rule, in the same format (see [Report options](reporter.md#report-options)) |
| `*/HLEDGER_VERSION` | The hledger that made the goldens |
| `ledgeline_core::oracle` (feature `oracle`) | The canonical transaction and the comparator |
| `reporter_core::table::compare` (feature `oracle`) | The same rule for whole `DataTable`s |
| `crates/ledgeline-core/tests/oracle_import.rs` | The import suite |
| `reporter/crates/reporter-core/tests/oracle_reports.rs` | The report suite |
| `reporter/crates/reporter-core/tests/oracle_flags.rs` | Every report and flags case resolved by core's report-options interpreter: its columns against hledger's `prDates`/`cbrDates`, and no row deeper than the resolved depth |
| `scripts/gen-import-corpus.sh`, `scripts/gen-report-corpus.sh [DIR]` | Regenerate the goldens (`just oracle-corpus`); the report script takes `fixtures/oracle/flags` for the flags corpus |
| `scripts/extract-upstream-csv-tests.sh` | Re-seed the cases taken from hledger's CSV tests |

Both `oracle` features are off by default. Each crate turns its own on for its tests through a dev-dependency on itself, and any other crate's tests can enable them the same way.

## The equivalence rule

Results are compared as parsed values, never as text. Whitespace, alignment, digit grouping and the number of displayed decimals don't matter.

- **Exact:** dates and secondary dates, status marks, codes, descriptions, comments (each line trimmed, blank lines dropped), accounts, real or virtual postings, commodities, cost kinds (`@` or `@@`), balance assertion flags, tags, the number of transactions and of postings in each, and the sign of every amount.
- **Quantities** must be equal at full precision, or differ by at most half a unit of the commodity's display precision. The precision is hledger's (`asprecision` in its JSON). At precision 2, `10.555` against `10.56` passes and `10.555` against `10.561` fails.
- **A sign flip always fails**, whatever its size: `0.01` against `-0.01` fails even where half a unit is wider. Zero counts as its own sign.
- **A posting on another account always fails.**
- **Order:** postings and report rows are ordered lists. When the only difference is the order (of postings, transactions or rows), the comparator reports one order-only difference instead of a list of field mismatches. The suites fail on it for now (`ORDER_ONLY_FAILS`), and that can be relaxed in one place.

In a report table, a commodity missing from one side's cell counts as zero there, so an empty cell and `$0` agree. Commodity styles (symbol side, spacing, digit groups) are display and aren't compared.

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

# Live: re-run hledger on every case and compare with the committed goldens.
LEDGELINE_HLEDGER=$(which hledger) LEDGELINE_HLEDGER_ORACLE_CHECK=1 \
    cargo test -p ledgeline-core --test oracle_import
LEDGELINE_HLEDGER=$(which hledger) LEDGELINE_HLEDGER_ORACLE_CHECK=1 \
    cargo test -p ledgeline-reporter-core --test oracle_reports
LEDGELINE_HLEDGER=$(which hledger) LEDGELINE_HLEDGER_ORACLE_CHECK=1 \
    cargo test -p ledgeline-reporter-core --test oracle_flags
```

The always-on suites print a summary such as `import oracle: 153 pending, 0 passing, 0 failing`. A pending case has no native engine yet and doesn't fail the test. A failing case does, and the failure lists its differences.

The live check is part of `just hledger-checks`. It takes the binary from `LEDGELINE_HLEDGER` (else `hledger` on `PATH`), runs it with `--no-conf`, a scrubbed environment and `LC_ALL=C.UTF-8`, and compares its answer with the golden under the same rule. In its messages "hledger" is the golden and "ours" is the live hledger.

| Variable | Effect |
| --- | --- |
| `LEDGELINE_HLEDGER_ORACLE_CHECK=1` | Turns on the live check in both suites |
| `LEDGELINE_HLEDGER` | The hledger the live check runs |
| `HLEDGER` | The hledger the generator scripts run (default `hledger`) |
| `HLEDGER_SRC` | Where `extract-upstream-csv-tests.sh` finds hledger's source (default: the flake's `hledger-src` input) |

## Adding a case

**An import case.** Put the CSV and rules file under `fixtures/` (a new feature fixture goes in `fixtures/oracle/import/features/`) and add an entry to `fixtures/oracle/import/cases.toml`:

```toml
[[case]]
name = "feature-amount-in-out"
csv = "fixtures/oracle/import/features/amount-in-out.csv"
rules = "fixtures/oracle/import/features/amount-in-out.csv.rules"
notes = "what the case is for"
```

Add `expect = "error"` when hledger refuses the pair: the golden is then its stderr, kept for reference, and a native engine must refuse too, in its own words. Add `upstream = "hledger/test/…"` when the case comes from one of hledger's tests. Then run `scripts/gen-import-corpus.sh`.

The generator runs `hledger --no-conf --ignore-lots print -f CSV --rules RULES -O json` from the repository root, the same command line the import preview uses (`--ignore-lots` only on hledger 2). A dedup case runs in a scratch folder with the data file always named `bank.csv`, because hledger keeps its `.latest`/`.seen` state per file name: `import --catchup` on the old CSV, then `import --dry-run` and `import` on the new one.

**A report case.** Add an entry to `fixtures/oracle/reports/cases.toml` with the journals and the block's source line, exactly as a Reporter block would carry it, then run `scripts/gen-report-corpus.sh`:

```toml
[[case]]
name = "sample-bal-monthly"
journals = ["fixtures/sample.journal"]
source = "bal -M -b 2026-01-01 -e 2026-07-01 expenses"
```

Use fixed dates. A relative period or a bare `--forecast` makes the golden depend on the day it was made. The source must pass Reporter's validator, and the live check runs the validator's canonical argv for it.

The manifests are TOML kept to a flat subset (one `key = "value"` per line, double quotes, no escapes) because the generators read them with `scripts/oracle-manifest.awk`.

After adding fixtures, check `git status --ignored --short fixtures`: the repository's `.gitignore` hides `*-journal` names and `fixtures/**/ledgeline.toml`, and a global gitignore may drop `*.pem`. `git add -f` anything that should be committed.

## After an hledger bump

1. `just hledger-checks`. The oracle's live check fails on every case whose answer changed, and names the field.
2. `just oracle-corpus`, which regenerates both corpora and `HLEDGER_VERSION`.
3. Review the diff of `fixtures/oracle/` as a list of hledger's behaviour changes. A native engine that matched the old answer now fails the always-on suite, which is the point.
4. When hledger's tests change, re-run `scripts/extract-upstream-csv-tests.sh` before `gen-import-corpus.sh`.

## Plugging in a native engine

Each suite has one hook, and an engine plugs in by changing that one function.

**Imports.** `native_import` in `oracle_import.rs` returns `None` today:

```rust
fn native_import(csv: &Path, rules: &Path) -> Option<Result<Vec<CanonTransaction>, String>> {
    Some(rules_engine::convert(csv, rules).map(|journal| oracle::from_journal(&journal)))
}
```

`Err` is a refusal, which is right for an `expect = "error"` case and a failure for any other. `native_dedup` takes the old CSV, the new CSV and the rules, and returns a `DedupOutcome`: the `.latest`/`.seen` text after catching up, the proposed transactions, and the state after the import.

An engine that produces core `Transaction`s gets the canonical form from `CanonTransaction::from(&txn)` or `oracle::from_journal`. One that produces hledger-shaped JSON uses `oracle::from_hledger_print`.

**Reports.** `native_report` in `oracle_reports.rs` already runs Reporter's `NativeEngine` and counts its `NeedsHledger` answer as pending. Once `NativeEngine` computes an hledger command, that command's cases start passing or failing with no change to the suite.
