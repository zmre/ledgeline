//! Goldens for `ledgeline_core::hledger::json`: hledger's real `-O json` for
//! every report shape the decoder reads, from hledger 2 (`v2/`) and 1.5x
//! (`v1/`), over the invented books in `fixtures/hledger-json/books/`.
//! `fixtures/hledger-json/capture.sh` regenerates them.
//!
//! Each test decodes the same report from both versions and checks the
//! numbers the books imply, worked out by hand from `books/all.journal` — so a
//! decoder that read `floatingPoint`, dropped a commodity or misread a budget
//! pair fails here, not in a report a user is looking at.

use ledgeline_core::Dec;
use ledgeline_core::hledger::json::{
    AregisterRow, BalanceReport, BudgetReport, CompoundReport, MixedAmount, PeriodicReport,
    PostingKind, RegisterRow, Transaction,
};
use ledgeline_core::model::CommoditySide;
use serde::de::DeserializeOwned;
use std::path::Path;

const VERSIONS: [&str; 2] = ["v1", "v2"];

fn decode<T: DeserializeOwned>(version: &str, name: &str) -> T {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/hledger-json")
        .join(version)
        .join(format!("{name}.json"));
    let text = std::fs::read_to_string(&path).expect("a captured golden");
    serde_json::from_str(&text).unwrap_or_else(|error| panic!("{version}/{name}: {error}"))
}

/// `(commodity, mantissa, places)` per amount, for compact assertions.
fn amounts(mixed: &MixedAmount) -> Vec<(&str, i128, u32)> {
    mixed
        .iter()
        .map(|amount| {
            (
                amount.commodity.as_str(),
                amount.quantity.mantissa,
                amount.quantity.places,
            )
        })
        .collect()
}

#[test]
fn a_plain_balance_is_rows_and_a_total() {
    for version in VERSIONS {
        let report: BalanceReport = decode(version, "bal");
        let row = |name: &str| {
            report
                .rows
                .iter()
                .find(|row| row.name == name)
                .unwrap_or_else(|| panic!("{version}: {name}"))
        };
        assert_eq!(
            amounts(&row("assets:checking").amounts),
            [("$", 145_790, 2)],
            "{version}: 1,000.00 + 500.00 - 42.10, exactly"
        );
        assert_eq!(amounts(&row("body:weight").amounts), [("lb", 1810, 1)]);
        assert_eq!(amounts(&row("fitness:run").amounts), [("mi", 81, 1)]);
        assert_eq!(
            amounts(&row("habits:meditate").amounts),
            [("", 2, 0)],
            "{version}: timedot hours are a bare number"
        );
        assert_eq!(row("expenses:food").display_name, "expenses:food");
        assert_eq!(row("expenses:food").indent, 0);

        let style = row("assets:checking").amounts[0]
            .style
            .clone()
            .expect("a style");
        assert_eq!(style.side, CommoditySide::Left);
        assert!(!style.spaced);
        assert_eq!(style.decimal_mark, Some('.'));
        assert_eq!(style.precision, 2);
        let groups = style.digit_groups.expect("thousands");
        assert_eq!((groups.mark, groups.sizes.as_slice()), (',', &[3_u8][..]));
        let miles = row("fitness:run").amounts[0]
            .style
            .clone()
            .expect("a style");
        assert_eq!((miles.side, miles.spaced), (CommoditySide::Right, true));

        // The money nets to zero; the counters do not.
        assert!(
            report
                .total
                .iter()
                .all(|amount| amount.commodity != "$" || amount.quantity.mantissa == 0),
            "{version}: {:?}",
            amounts(&report.total)
        );

        let percent: BalanceReport = decode(version, "bal_pct");
        assert_eq!(amounts(&percent.rows[0].amounts), [("%", 100, 0)]);
    }
}

#[test]
fn a_periodic_balance_has_a_cell_per_period_and_a_totals_row() {
    for version in VERSIONS {
        let report: PeriodicReport = decode(version, "bal_T_A");
        let labels: Vec<String> = report.dates.iter().map(|span| span.label()).collect();
        assert_eq!(labels, ["2026-10", "2026-11", "2026-12"], "{version}");
        let run = &report.rows[0];
        assert_eq!(run.name.as_deref(), Some("fitness:run"));
        assert!(run.amounts[0].is_empty(), "{version}: no run in October");
        assert_eq!(amounts(&run.amounts[1]), [("mi", 50, 1)]);
        assert_eq!(amounts(&run.amounts[2]), [("mi", 31, 1)]);
        assert_eq!(amounts(&run.total), [("mi", 81, 1)]);
        assert_eq!(
            run.average[0].quantity,
            Dec::new(27, 1),
            "{version}: 8.1 / 3, exact"
        );
        assert_eq!(report.totals.name, None, "{version}: hledger writes []");

        // A day with nothing is present, as an empty (zero) cell.
        let count: PeriodicReport = decode(version, "bal_count");
        assert_eq!(count.dates.len(), 3);
        let meditate = &count.rows[0];
        assert_eq!(meditate.name.as_deref(), Some("habits:meditate"));
        assert_eq!(
            meditate.amounts.iter().map(Vec::len).collect::<Vec<_>>(),
            [1, 1, 0],
            "{version}"
        );
        assert_eq!(
            meditate.average[0].quantity,
            Dec::new(6_666_666_667, 10),
            "{version}: 2/3, never a float"
        );

        let pivot: PeriodicReport = decode(version, "bal_M_pivot");
        assert!(
            pivot
                .rows
                .iter()
                .any(|row| row.name.as_deref() == Some("blue")),
            "{version}: a pivot row is the tag value"
        );

        let historical: PeriodicReport = decode(version, "bal_H");
        let weight = &historical.rows[0];
        assert_eq!(weight.name.as_deref(), Some("body:weight"));
        assert_eq!(
            amounts(weight.amounts.last().expect("a period")),
            [("lb", 1810, 1)],
            "{version}: the level at the end"
        );
    }
}

#[test]
fn a_budget_cell_is_an_actual_and_goal_pair() {
    for version in VERSIONS {
        let report: BudgetReport = decode(version, "bal_budget");
        let labels: Vec<String> = report.dates.iter().map(|span| span.label()).collect();
        assert_eq!(labels, ["2026-10", "2026-11", "2026-12"], "{version}");
        let food = report
            .rows
            .iter()
            .find(|row| row.name.as_deref() == Some("expenses:food"))
            .unwrap_or_else(|| panic!("{version}: expenses:food"));
        let november = &food.amounts[1];
        assert_eq!(
            november.actual.as_ref().map(amounts),
            Some(vec![("$", 4210, 2)]),
            "{version}"
        );
        assert_eq!(
            november.budget.as_ref().map(amounts),
            Some(vec![("$", 300, 0)]),
            "{version}"
        );
        let run = report
            .rows
            .iter()
            .find(|row| row.name.as_deref() == Some("fitness:run"))
            .unwrap_or_else(|| panic!("{version}: fitness:run"));
        assert_eq!(
            run.amounts[2].budget.as_ref().map(amounts),
            Some(vec![("mi", 20, 0)])
        );
        // Somewhere an account has actuals and no goal: `null`, not an error.
        assert!(
            report
                .rows
                .iter()
                .flat_map(|row| &row.amounts)
                .any(|cell| cell.budget.is_none()),
            "{version}"
        );
    }
}

#[test]
fn register_lines_carry_the_posting_and_a_running_total() {
    for version in VERSIONS {
        let rows: Vec<RegisterRow> = decode(version, "reg");
        assert_eq!(rows.len(), 2, "{version}");
        assert_eq!(rows[0].date.as_deref(), Some("2026-11-04"));
        assert_eq!(rows[0].description.as_deref(), Some("run"));
        assert_eq!(rows[0].posting.account, "fitness:run");
        assert_eq!(rows[0].posting.kind, PostingKind::Virtual);
        assert!(
            rows[0]
                .posting
                .tags
                .contains(&("unit".to_string(), "mi".to_string())),
            "{version}: inherited account tags"
        );
        assert_eq!(amounts(&rows[1].posting.amount), [("mi", 31, 1)]);
        assert_eq!(amounts(&rows[1].running), [("mi", 81, 1)]);
    }
}

#[test]
fn aregister_lines_carry_the_transaction_and_the_balance() {
    for version in VERSIONS {
        let rows: Vec<AregisterRow> = decode(version, "areg");
        assert_eq!(rows.len(), 3, "{version}");
        assert_eq!(rows[0].transaction.description, "Opening");
        assert_eq!(rows[0].other_accounts, ["equity:opening"]);
        assert!(!rows[0].split);
        assert_eq!(amounts(&rows[0].change), [("$", 100_000, 2)]);
        let last = rows.last().expect("a row");
        assert_eq!(last.transaction.description, "Grocer");
        assert_eq!(amounts(&last.change), [("$", -4210, 2)]);
        assert_eq!(amounts(&last.balance), [("$", 145_790, 2)]);
    }
}

#[test]
fn print_is_a_list_of_transactions() {
    for version in VERSIONS {
        let transactions: Vec<Transaction> = decode(version, "print");
        let acme = transactions
            .iter()
            .find(|txn| txn.description == "Acme")
            .unwrap_or_else(|| panic!("{version}: Acme"));
        assert_eq!(acme.date, "2026-10-05");
        assert!(
            acme.tags
                .contains(&("invoice".to_string(), "101".to_string())),
            "{version}: {:?}",
            acme.tags
        );
        assert_eq!(acme.postings.len(), 2);
        assert_eq!(acme.postings[0].account, "assets:checking");
        assert_eq!(amounts(&acme.postings[1].amount), [("$", -50_000, 2)]);
        assert!(transactions.iter().all(|txn| txn.index > 0));
    }
}

#[test]
fn compound_reports_stack_their_sections() {
    for version in VERSIONS {
        let bs: CompoundReport = decode(version, "bs");
        assert!(
            bs.title.contains("Balance Sheet"),
            "{version}: {}",
            bs.title
        );
        assert_eq!(bs.dates.len(), 3);
        let sections: Vec<(&str, bool)> = bs
            .subreports
            .iter()
            .map(|sub| (sub.title.as_str(), sub.increases_total))
            .collect();
        assert_eq!(sections, [("Assets", true), ("Liabilities", false)]);
        let assets = &bs.subreports[0].report;
        assert_eq!(
            amounts(assets.totals.amounts.last().expect("a period")),
            [("$", 145_790, 2)],
            "{version}"
        );
        assert_eq!(bs.totals.name, None);

        let is: CompoundReport = decode(version, "is");
        let titles: Vec<&str> = is.subreports.iter().map(|sub| sub.title.as_str()).collect();
        assert_eq!(titles, ["Revenues", "Expenses"], "{version}");

        for name in ["bse", "cf"] {
            let report: CompoundReport = decode(version, name);
            assert!(!report.subreports.is_empty(), "{version}/{name}");
        }
    }
}
