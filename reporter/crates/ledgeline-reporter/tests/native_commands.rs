//! Reporter's own report commands on the invented business
//! books (`tests/fixtures/business`), against figures computed by hand from
//! `books.journal` (the comments say how), and — where hledger can compute
//! the same thing — against hledger itself.
//!
//! The hand figures need no hledger. The cross-checks are gated on
//! `LEDGELINE_HLEDGER`, like the other tests that run hledger.

use std::path::{Path, PathBuf};
use std::process::Command;

use ledgeline_core::vault::VaultPath;
use reporter_core::engine::{Engine, HledgerEngine};
use reporter_core::table::{DataTable, Row};
use reporter_core::{DataSpec, Inputs, NativeEngine, ReportRoot};

fn business() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/business")
}

fn inputs_in(root: &Path, journals: &[&str]) -> Inputs {
    let paths: Vec<VaultPath> = journals
        .iter()
        .map(|j| VaultPath::new(j).expect("path"))
        .collect();
    ReportRoot::local(root)
        .preflight(&paths)
        .expect("pre-flight")
}

fn books() -> Inputs {
    inputs_in(&business(), &["books.journal"])
}

fn spec(source: &str) -> DataSpec {
    DataSpec::from_words(&shlex::split(source).expect("splits")).expect("valid")
}

fn native(inputs: &Inputs, source: &str) -> DataTable {
    NativeEngine::fixed("2026-12-07")
        .run(&spec(source), inputs)
        .unwrap_or_else(|e| panic!("{source}: {e}"))
}

/// A row's cells as the table shows them.
fn shown(table: &DataTable, row: &Row) -> Vec<String> {
    row.cells
        .iter()
        .map(|c| table.styles.format(&c.value))
        .chain(row.total.iter().map(|c| table.styles.format(&c.value)))
        .collect()
}

/// `name → shown cells` for every row, then the totals row.
fn grid(table: &DataTable) -> Vec<(String, Vec<String>)> {
    table
        .rows
        .iter()
        .chain(table.totals.as_ref())
        .map(|row| (row.name.clone(), shown(table, row)))
        .collect()
}

fn line(name: &str, cells: &[&str]) -> (String, Vec<String>) {
    (
        name.to_string(),
        cells.iter().map(|c| (*c).to_string()).collect(),
    )
}

// As of 2026-11-30 (`-e 2026-12-01`):
// - Acme: 1001 $5,000 due 08-31 less the $2,000 tagged payment = $3,000, 91
//   days late; 1003 $1,200 due 11-04 less the $200 credit memo = $1,000, 26
//   days late. (December's payment and invoice 1005 are after the cutoff.)
// - Globex: 1002 $1,800 due 10-20 (no due tag: +30 days) less the untagged
//   $500 (first in, first out) = $1,300, 41 days late.
// - Hooli: a $400 deposit, no invoice: an unapplied credit, Current.
// - Initech: 1000 paid by the untagged July payment (first in, first out);
//   1004 $2,500 due 12-10, Current.
// Total $7,400 = hledger's `bal "accounts receivable" -e 2026-12-01`.
#[test]
fn aging_receivable_summary_by_hand() {
    let table = native(&books(), "aging receivable -e 2026-12-01");
    assert_eq!(table.row_header, "Customer");
    let headers: Vec<&str> = table.columns.iter().map(|c| c.label.as_str()).collect();
    assert_eq!(headers, ["Current", "1–30", "31–60", "61–90", "91+"]);
    assert_eq!(
        grid(&table),
        [
            line(
                "Acme",
                &["0", "$1,000.00", "0", "0", "$3,000.00", "$4,000.00"]
            ),
            line("Globex", &["0", "0", "$1,300.00", "0", "0", "$1,300.00"]),
            line("Hooli", &["$-400.00", "0", "0", "0", "0", "$-400.00"]),
            line("Initech", &["$2,500.00", "0", "0", "0", "0", "$2,500.00"]),
            line(
                "Total",
                &[
                    "$2,100.00",
                    "$1,000.00",
                    "$1,300.00",
                    "0",
                    "$3,000.00",
                    "$7,400.00"
                ]
            ),
        ]
    );
}

#[test]
fn aging_detail_lists_each_open_item_by_bucket() {
    let table = native(&books(), "aging receivable --detail -e 2026-12-01");
    assert_eq!(table.fields, ["Number", "Due", "Days"]);
    let titles: Vec<&str> = table.sections.iter().map(|s| s.title.as_str()).collect();
    assert_eq!(titles, ["Current", "1–30", "31–60", "91+"]);
    let items: Vec<(String, Vec<String>, Vec<String>)> = table
        .rows
        .iter()
        .map(|r| (r.name.clone(), r.fields.clone(), shown(&table, r)))
        .collect();
    let item = |party: &str, fields: [&str; 3], cells: [&str; 2]| {
        (
            party.to_string(),
            fields.map(str::to_string).to_vec(),
            cells.map(str::to_string).to_vec(),
        )
    };
    assert_eq!(
        items,
        [
            item("Hooli", ["", "", ""], ["$-400.00", "$-400.00"]),
            item(
                "Initech",
                ["1004", "2026-12-10", ""],
                ["$2,500.00", "$2,500.00"]
            ),
            item(
                "Acme",
                ["1003", "2026-11-04", "26"],
                ["$1,200.00", "$1,000.00"]
            ),
            item(
                "Globex",
                ["1002", "2026-10-20", "41"],
                ["$1,800.00", "$1,300.00"]
            ),
            item(
                "Acme",
                ["1001", "2026-08-31", "91"],
                ["$5,000.00", "$3,000.00"]
            ),
        ]
    );
    let total = table.totals.as_ref().expect("totals");
    assert_eq!(table.styles.format(&total.cells[1].value), "$7,400.00");
}

// Payables, positive = owed by you: B-78 $2,000 less $800 = $1,200, due 11-14
// (16 days); H-9 $300 due 12-05; S-1 $150 (due 09-09 by terms) less the
// untagged $100 = $50, 82 days. B-77 is paid. Total $1,550 = minus hledger's
// payable balance.
#[test]
fn aging_payable_by_hand() {
    let table = native(&books(), "aging payable -e 2026-12-01");
    assert_eq!(table.row_header, "Vendor");
    assert_eq!(
        grid(&table),
        [
            line("CloudCo", &["$300.00", "0", "0", "0", "0", "$300.00"]),
            line("Northwind", &["0", "$1,200.00", "0", "0", "0", "$1,200.00"]),
            line("Stationery Ltd", &["0", "0", "0", "$50.00", "0", "$50.00"]),
            line(
                "Total",
                &["$300.00", "$1,200.00", "0", "$50.00", "0", "$1,550.00"]
            ),
        ]
    );
}

// With `aging-match = "fifo"` the numbers on payments are ignored: Acme's
// $200 credit memo (named for 1003) goes to Acme's oldest open invoice,
// 1001, instead: 1001 open $2,800 (91+), 1003 open $1,200 (1–30). The
// total can't change.
#[test]
fn the_fifo_setting_moves_tagged_credits_to_the_oldest_invoice() {
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::copy(
        business().join("books.journal"),
        dir.path().join("books.journal"),
    )
    .expect("copy");
    std::fs::write(
        dir.path().join("ledgeline.toml"),
        "[reporter]\naging-match = \"fifo\"\n",
    )
    .expect("write");
    let table = native(
        &inputs_in(dir.path(), &["books.journal"]),
        "aging receivable -e 2026-12-01",
    );
    let grid = grid(&table);
    assert_eq!(
        grid[0],
        line(
            "Acme",
            &["0", "$1,200.00", "0", "0", "$2,800.00", "$4,000.00"]
        )
    );
    assert_eq!(
        grid.last().expect("totals").1.last().map(String::as_str),
        Some("$7,400.00")
    );
}

#[test]
fn balances_by_hand() {
    let table = native(&books(), "balances receivable -e 2026-12-01");
    assert_eq!(
        grid(&table),
        [
            line("Acme", &["$4,000.00"]),
            line("Globex", &["$1,300.00"]),
            line("Hooli", &["$-400.00"]),
            line("Initech", &["$2,500.00"]),
            line("Total", &["$7,400.00"]),
        ]
    );
    let detail = native(&books(), "balances receivable --detail -e 2026-12-01");
    let acme = &detail.sections[0];
    assert_eq!(acme.title, "Acme");
    assert_eq!(
        shown(&detail, &acme.totals),
        ["$6,200.00", "$4,000.00", "$4,000.00"]
    );
    let vendors = native(&books(), "balances payable -e 2026-12-01");
    assert_eq!(
        grid(&vendors).last().cloned(),
        Some(line("Total", &["$1,550.00"]))
    );
}

// At cost, through 2026-11-30: checking $9,325 (see the statement test),
// receivable $7,400, brokerage 10 VTI @ $250 less 2 @ $260 = $1,980; payable
// $1,550; opening $10,000; consulting $11,400 invoiced less the $200 credit
// memo = $11,200; contractors $3,500, office $150, hosting $300, software 5
// × ($15 + $4) = $95. Debits = credits = $22,750.
#[test]
fn trial_balance_by_hand() {
    let table = native(&books(), "trial-balance -e 2026-12-01");
    assert_eq!(
        grid(&table),
        [
            line("assets:accounts receivable", &["$7,400.00", "0"]),
            line("assets:brokerage", &["$1,980.00", "0"]),
            line("assets:checking", &["$9,325.00", "0"]),
            line("liabilities:accounts payable", &["0", "$1,550.00"]),
            line("equity:opening", &["0", "$10,000.00"]),
            line("revenue:consulting", &["0", "$11,200.00"]),
            line("expenses:contractors", &["$3,500.00", "0"]),
            line("expenses:hosting", &["$300.00", "0"]),
            line("expenses:office", &["$150.00", "0"]),
            line("expenses:software", &["$95.00", "0"]),
            line("Total", &["$22,750.00", "$22,750.00"]),
        ]
    );
}

// From 2026-10-01, revenue and expenses before it are one retained-earnings
// row: $7,700 invoiced less $1,500 + $150 + 3 × $19 = $5,993 (a credit).
#[test]
fn a_fiscal_trial_balance_rolls_earlier_profit_into_retained_earnings() {
    let table = native(&books(), "trial-balance -b 2026-10-01 -e 2026-12-01");
    let grid = grid(&table);
    assert!(grid.contains(&line(
        "Retained earnings (before 2026-10-01)",
        &["0", "$5,993.00"]
    )));
    assert!(grid.contains(&line("revenue:consulting", &["0", "$3,500.00"])));
    assert_eq!(
        grid.last().cloned(),
        Some(line("Total", &["$21,043.00", "$21,043.00"]))
    );
}

// Receivable before October: $900 + $5,000 + $1,800 − $900 − $2,000 =
// $4,800; then +$1,200 −$200 +$2,500 −$500 −$400 = $7,400.
#[test]
fn the_general_ledger_by_hand() {
    let table = native(
        &books(),
        "ledger 'accounts receivable' -b 2026-10-01 -e 2026-12-01",
    );
    assert_eq!(table.sections.len(), 1);
    let balances: Vec<String> = table
        .rows
        .iter()
        .map(|r| table.styles.format(&r.cells[1].value))
        .collect();
    assert_eq!(
        balances,
        [
            "$4,800.00",
            "$6,000.00",
            "$5,800.00",
            "$8,300.00",
            "$7,800.00",
            "$7,400.00"
        ]
    );
    assert_eq!(
        shown(&table, &table.sections[0].totals),
        ["$2,600.00", "$7,400.00"]
    );
}

// Net income July–November: $11,200 − $4,045 = $7,155. Cash starts at 0
// (the opening is on 07-01, in the window) and ends at $9,325.
#[test]
fn the_statement_of_cash_flows_by_hand() {
    let table = native(&books(), "statement cashflow -b 2026-07-01 -e 2026-12-01");
    let find = |name: &str| {
        table
            .rows
            .iter()
            .chain(table.sections.iter().map(|s| &s.totals))
            .chain(table.totals.as_ref())
            .find(|r| r.name == name)
            .map(|r| table.styles.format(&r.cells[0].value))
            .unwrap_or_else(|| panic!("no {name}"))
    };
    assert_eq!(find("Net income"), "$7,155.00");
    assert_eq!(find("Beginning cash"), "0");
    assert_eq!(find("Ending cash"), "$9,325.00");
    assert_eq!(find("Net change in cash"), "$9,325.00");
    let titles: Vec<&str> = table.sections.iter().map(|s| s.title.as_str()).collect();
    assert_eq!(
        titles,
        [
            "Operating activities",
            "Investing activities",
            "Financing activities",
            "Cash"
        ]
    );
}

// 8 VTI left at an average $250: basis $2,000, worth 8 × $270 = $2,160;
// the two sold realised 2 × ($260 − $250) = $20.
#[test]
fn holdings_and_gains_by_hand() {
    let table = native(&books(), "holdings -e 2026-12-01");
    assert_eq!(table.rows[0].fields, ["8 VTI", "$270.00"]);
    assert_eq!(
        shown(&table, &table.rows[0]),
        ["$2,000.00", "$2,160.00", "$160.00", "$20.00"]
    );
    let gains = native(&books(), "gains -e 2026-12-01");
    assert_eq!(
        grid(&gains),
        [
            line("VTI", &["$160.00", "$20.00", "$180.00"]),
            line("Total", &["$160.00", "$20.00", "$180.00"]),
        ]
    );
}

#[test]
fn subscriptions_and_insights() {
    let table = native(&books(), "subscriptions -e 2026-12-01");
    assert_eq!(
        grid(&table)[..2],
        [
            line("Figma", &["$15.00", "$180.00", "5"]),
            line("GitHub", &["$4.00", "$48.00", "5"]),
        ]
    );
    // Only what they cost in a year adds up.
    let unsummed: Vec<bool> = table.columns.iter().map(|c| c.unsummed).collect();
    assert_eq!(unsummed, [true, false, true]);
    let insights = native(&books(), "insights -b 2026-07-01 -e 2026-12-01");
    let revenue = &insights.rows[0];
    assert_eq!(revenue.name, "Revenue");
    // Jul 1–Sep 15: $900 + $5,000; Sep 16–Nov 30: $1,800 + $1,000 + $2,500.
    assert_eq!(
        shown(&insights, revenue),
        ["$5,900.00", "$5,300.00", "$-600.00"]
    );
}

// Through 2026-11-30: Acme's 2.5 h + 3 h (1.5 h is on invoice 1004, and
// December is after the cutoff); Globex support is billable with no
// customer linked.
#[test]
fn unbilled_time_by_hand() {
    let inputs = inputs_in(&business(), &["books.journal", "time.journal"]);
    let table = native(&inputs, "unbilled time -e 2026-12-01");
    assert_eq!(
        grid(&table),
        [
            line("Acme", &["5.5"]),
            line("(needs a customer) time:globex:support", &["0.75"]),
            line("Total", &["6.25"]),
        ]
    );
    assert_eq!(table.rows[0].fields, ["2026-11-02", "2026-11-20"]);
}

/// The invariants, across commands, on the same books.
#[test]
fn the_reports_reconcile_with_each_other() {
    let books = books();
    let total = |table: &DataTable, column: usize| {
        let totals = table.totals.as_ref().expect("totals");
        let cell = if column == usize::MAX {
            totals.total.as_ref().expect("total")
        } else {
            &totals.cells[column]
        };
        table.styles.format(&cell.value)
    };
    let aging = native(&books, "aging receivable -e 2026-12-01");
    let balances = native(&books, "balances receivable -e 2026-12-01");
    let ledger = native(&books, "ledger 'accounts receivable' -e 2026-12-01");
    let trial = native(&books, "trial-balance -e 2026-12-01");
    let receivable = trial
        .rows
        .iter()
        .find(|r| r.name == "assets:accounts receivable")
        .expect("row");
    assert_eq!(total(&aging, usize::MAX), total(&balances, 0));
    assert_eq!(total(&aging, usize::MAX), total(&ledger, 1));
    assert_eq!(
        total(&aging, usize::MAX),
        trial.styles.format(&receivable.cells[0].value)
    );
    assert_eq!(total(&trial, 0), total(&trial, 1));
    let statement = native(&books, "statement cashflow -b 2026-07-01 -e 2026-12-01");
    let checking = trial
        .rows
        .iter()
        .find(|r| r.name == "assets:checking")
        .expect("row");
    assert_eq!(
        total(&statement, 0),
        trial.styles.format(&checking.cells[0].value)
    );
}

/// The gallery reports (every command, every business group) all run
/// without hledger, except their hledger blocks.
#[test]
fn every_gallery_report_runs_its_native_blocks() {
    let root = ReportRoot::local(&business());
    let engine = NativeEngine::fixed("2026-12-07");
    let (paths, _) = root.report_paths();
    assert_eq!(paths.len(), 5);
    for path in paths {
        let report = root.load(&path).expect("loads");
        let journals = root
            .resolve_journals(&path, &report.frontmatter)
            .expect("journals");
        let inputs = root.preflight(&journals.paths).expect("pre-flight");
        for block in &report.blocks {
            let spec = block.body.data_spec(&root.args(&path)).expect("valid");
            if let DataSpec::Native(_) = spec {
                engine
                    .run(&spec, &inputs)
                    .unwrap_or_else(|e| panic!("{path} {}: {e}", block.id));
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Against hledger
// ---------------------------------------------------------------------------

fn hledger() -> Option<HledgerEngine> {
    let path = std::env::var("LEDGELINE_HLEDGER")
        .ok()
        .filter(|v| !v.is_empty());
    if path.is_none() {
        eprintln!("skipped; set LEDGELINE_HLEDGER to an hledger binary to run it");
    }
    path.map(|p| HledgerEngine::resolve([PathBuf::from(p)]).expect("hledger runs"))
}

/// `name → first cell` of an hledger balance table, zeros left out.
fn balances_of(table: &DataTable) -> Vec<(String, String)> {
    table
        .rows
        .iter()
        .filter(|r| !r.cells[0].value.is_zero())
        .map(|r| (r.name.clone(), table.styles.format(&r.cells[0].value)))
        .collect()
}

#[test]
fn customer_balances_match_hledgers_pivot() {
    let Some(hledger) = hledger() else { return };
    let books = books();
    let ours = native(&books, "balances receivable -e 2026-12-01");
    let theirs = hledger
        .run(
            &spec("bal 'accounts receivable' --pivot customer -e 2026-12-01"),
            &books,
        )
        .expect("hledger");
    let ours: Vec<(String, String)> = ours
        .rows
        .iter()
        .map(|r| (r.name.clone(), ours.styles.format(&r.cells[0].value)))
        .collect();
    assert_eq!(ours, balances_of(&theirs));
}

#[test]
fn payable_aging_is_minus_hledgers_payable_balance() {
    let Some(hledger) = hledger() else { return };
    let books = books();
    let aging = native(&books, "aging payable -e 2026-12-01");
    let theirs = hledger
        .run(&spec("bal 'accounts payable' -e 2026-12-01"), &books)
        .expect("hledger");
    let total = aging
        .totals
        .as_ref()
        .and_then(|t| t.total.as_ref())
        .expect("total");
    let theirs = theirs.totals.as_ref().expect("totals").cells[0]
        .value
        .clone();
    assert_eq!(
        aging.styles.format(&total.value),
        aging.styles.format(&negated(&theirs))
    );
}

fn negated(m: &reporter_core::table::Mixed) -> reporter_core::table::Mixed {
    reporter_core::table::Mixed::new(m.quantities().iter().map(|q| {
        reporter_core::table::Quantity {
            commodity: q.commodity.clone(),
            value: q.value.neg().expect("negates"),
        }
    }))
}

#[test]
fn trial_balance_nets_to_hledgers_balance_at_cost() {
    let Some(hledger) = hledger() else { return };
    let books = books();
    for end in ["2026-10-01", "2026-12-01", "2027-01-01"] {
        let ours = native(&books, &format!("trial-balance -e {end}"));
        let theirs = hledger
            .run(&spec(&format!("bal -B -e {end}")), &books)
            .expect("hledger");
        let mut net: Vec<(String, String)> = ours
            .rows
            .iter()
            .map(|r| {
                let value = reporter_core::table::Mixed::new(
                    r.cells[0]
                        .value
                        .quantities()
                        .iter()
                        .cloned()
                        .chain(negated(&r.cells[1].value).quantities().iter().cloned()),
                );
                (r.name.clone(), ours.styles.format(&value))
            })
            .collect();
        net.sort();
        let mut theirs = balances_of(&theirs);
        theirs.sort();
        assert_eq!(net, theirs, "as of {end}");
    }
}

#[test]
fn ledger_closings_match_hledgers_balances() {
    let Some(hledger) = hledger() else { return };
    let books = books();
    let ours = native(&books, "ledger -b 2026-09-01 -e 2026-12-01");
    let theirs = hledger
        .run(&spec("bal -e 2026-12-01"), &books)
        .expect("hledger");
    let mut closings: Vec<(String, String)> = ours
        .sections
        .iter()
        .filter(|s| !s.totals.cells[1].value.is_zero())
        .map(|s| {
            (
                s.title.clone(),
                ours.styles.format(&s.totals.cells[1].value),
            )
        })
        .collect();
    closings.sort();
    let mut theirs = balances_of(&theirs);
    theirs.sort();
    assert_eq!(closings, theirs);
}

// ---------------------------------------------------------------------------
// The CLI
// ---------------------------------------------------------------------------

/// Settings folders that aren't there, so no test reads this machine's
/// `ui-prefs.toml`.
const NO_SETTINGS: &str = concat!(env!("CARGO_TARGET_TMPDIR"), "/no-settings");

#[test]
fn query_runs_native_blocks_with_no_hledger_at_all() {
    let output = Command::new(env!("CARGO_BIN_EXE_ledgeline-reporter"))
        .env("LEDGELINE_HLEDGER", "/no/such/hledger")
        .env("LEDGELINE_CONFIG_DIR", NO_SETTINGS)
        .env("PATH", "")
        .args(["query", "-O", "md"])
        .arg(business().join("reports/time.md"))
        .output()
        .expect("runs");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        stdout.contains("| Acme | 2026-11-02 | 2026-11-20 | 5.5 |"),
        "{stdout}"
    );
}

#[test]
fn check_run_needs_hledger_only_for_hledger_blocks() {
    let dir = tempfile::tempdir().expect("tempdir");
    for file in ["books.journal", "ledgeline.toml"] {
        std::fs::copy(business().join(file), dir.path().join(file)).expect("copy");
    }
    std::fs::create_dir(dir.path().join("reports")).expect("mkdir");
    std::fs::copy(
        business().join("reports/who-owes-you.md"),
        dir.path().join("reports/who-owes-you.md"),
    )
    .expect("copy");
    let output = Command::new(env!("CARGO_BIN_EXE_ledgeline-reporter"))
        .env("LEDGELINE_HLEDGER", "/no/such/hledger")
        .env("LEDGELINE_CONFIG_DIR", NO_SETTINGS)
        .env("PATH", "")
        .args(["check", "--run"])
        .arg(dir.path())
        .output()
        .expect("runs");
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
