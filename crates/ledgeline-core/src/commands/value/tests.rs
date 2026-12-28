//! Reports at market value on a small invented journal. Every expectation
//! is hledger 2.0.99's answer to the same journal and arguments, with
//! `--today=2026-12-20` (checked 2026-12-20). Register rows read: date,
//! description, account, amount, running total; balance rows: account,
//! then each column's amount.

use crate::hledger::json;
use crate::report_options::Command;

use super::super::Answer;
use super::super::balance::balance;
use super::super::register::tests::{amounts, journal, options, rows};
use super::super::{over, print::print};

/// AAPL priced monthly, € once, and a price far in the future, which never
/// moves a report's end.
const BOOKS: &str = "\
P 2026-01-01 AAPL $100
P 2026-02-01 AAPL $110
P 2026-03-01 AAPL $120
P 2026-02-15 € $1.25
P 3000-01-01 AAPL $999

2026-01-10 buy
    assets:broker      10 AAPL @ $100
    assets:cash

2026-02-10 buy more
    assets:broker       5 AAPL @ $112
    assets:cash

2026-02-20 trip
    expenses:travel      €100
    assets:cash         $-125
";

/// Each row of a balance report: its name, then its amounts per column.
fn balances(words: &[&str]) -> Vec<String> {
    let answer = over(
        balance,
        &[&journal(BOOKS)],
        &options(Command::Balance, words),
    )
    .unwrap_or_else(|e| panic!("{e}"));
    let line = |name: &str, cells: &[json::MixedAmount]| {
        let cells: Vec<String> = cells.iter().map(amounts).collect();
        format!("{name}: {}", cells.join(" | "))
    };
    match answer {
        Answer::Balance(report) => report
            .rows
            .iter()
            .map(|row| line(&row.name, std::slice::from_ref(&row.amounts)))
            .chain([line("=", std::slice::from_ref(&report.total))])
            .collect(),
        Answer::PeriodicBalance(report) => report
            .rows
            .iter()
            .chain([&report.totals])
            .map(|row| line(row.name.as_deref().unwrap_or("="), &row.amounts))
            .collect(),
        other => panic!("not a balance report: {other:?}"),
    }
}

#[test]
fn then_values_each_posting_on_its_own_date() {
    assert_eq!(
        rows(BOOKS, &["--value=then", "assets:broker"]),
        [
            "2026-01-10 | buy | assets:broker | $1000 | $1000",
            "2026-02-10 | buy more | assets:broker | $550 | $1550",
        ]
    );
}

#[test]
fn end_values_every_posting_on_the_last_day_a_price_reaches() {
    assert_eq!(
        rows(BOOKS, &["--value=end", "assets:broker"]),
        [
            "2026-01-10 | buy | assets:broker | $1200 | $1200",
            "2026-02-10 | buy more | assets:broker | $600 | $1800",
        ]
    );
}

#[test]
fn end_with_an_interval_values_each_period_at_its_end() {
    assert_eq!(
        rows(
            BOOKS,
            &["--market", "--monthly", "--empty", "assets:broker"]
        ),
        [
            "2026-01-01 | - | assets:broker | $1000 | $1000",
            "2026-02-01 | - | assets:broker | $550 | $1550",
            "2026-03-01 | - |  | 0 | $1550",
        ]
    );
}

#[test]
fn balances_are_valued_after_they_are_added_up() {
    assert_eq!(
        balances(&["--market", "--historical", "--monthly", "assets:broker"]),
        [
            "assets:broker: $1000 | $1650 | $1800",
            "=: $1000 | $1650 | $1800",
        ]
    );
    assert_eq!(
        balances(&["--market", "--cumulative", "--monthly", "assets:broker"]),
        [
            "assets:broker: $1000 | $1550 | $1550",
            "=: $1000 | $1550 | $1550",
        ]
    );
}

#[test]
fn exchange_reads_a_price_backwards() {
    assert_eq!(
        rows(BOOKS, &["--exchange=€", "expenses", "assets:cash"]),
        [
            "2026-01-10 | buy | assets:cash | €-800 | €-800",
            "2026-02-10 | buy more | assets:cash | €-448 | €-1248",
            "2026-02-20 | trip | expenses:travel | €100 | €-1148",
            "- | - | assets:cash | €-100 | €-1248",
        ]
    );
}

#[test]
fn a_commodity_priced_only_later_is_left_as_it_is() {
    assert_eq!(
        balances(&["--value=2026-01-15"]),
        [
            "assets:broker: $1500",
            "assets:cash: $-1685",
            "expenses:travel: €100",
            "=: $-185, €100",
        ]
    );
    assert_eq!(
        balances(&["--market"]),
        [
            "assets:broker: $1800",
            "assets:cash: $-1685",
            "expenses:travel: $125",
            "=: $240",
        ]
    );
}

#[test]
fn print_writes_a_value_at_every_place_it_has() {
    let printed = over(
        print,
        &[&journal(BOOKS)],
        &options(Command::Print, &["--market", "date:2026-02-20"]),
    )
    .unwrap_or_else(|e| panic!("{e}"));
    let amounts: Vec<(String, String, u32)> = printed
        .iter()
        .flat_map(|txn| &txn.postings)
        .flat_map(|posting| &posting.amount)
        .map(|amount| {
            (
                amount.commodity.clone(),
                amounts(&vec![amount.clone()]),
                amount.style.as_ref().map_or(0, |style| style.precision),
            )
        })
        .collect();
    assert_eq!(
        amounts,
        [
            ("$".to_string(), "$125".to_string(), 0),
            ("$".to_string(), "$-125".to_string(), 0),
        ]
    );
}

/// Dollars valued in euros through the euro's dollar price, read
/// backwards at a rate that doesn't end (1/1.20).
const EUROS: &str = "\
commodity $1,000.00
commodity €1,000.00

P 2026-05-01 € $1.20

2026-05-10 salary
    assets:checking    $3,000.00
    income:salary

2026-05-11 coffee
    expenses:food    $1.00
    assets:checking
";

/// Each printed amount: its quantity (normalized) and the places it shows.
fn printed(books: &str, words: &[&str]) -> Vec<(String, u32)> {
    over(print, &[&journal(books)], &options(Command::Print, words))
        .unwrap_or_else(|e| panic!("{e}"))
        .iter()
        .flat_map(|txn| &txn.postings)
        .flat_map(|posting| &posting.amount)
        .map(|amount| {
            (
                amounts(&vec![amount.clone()]),
                amount.style.as_ref().map_or(0, |style| style.precision),
            )
        })
        .collect()
}

#[test]
fn a_value_through_a_price_read_backwards_is_divided_out() {
    // hledger 2.0.99 gives €2,500.00000000: it multiplies by a 255-place
    // reciprocal, so lands a hair under 2500 and shows 8 places. Divided,
    // the value is 2500 exactly and, like every value `print` writes, shows
    // its own digits, none. A value that doesn't end shows 8 places, as
    // hledger's does (€0.83333333).
    assert_eq!(
        printed(EUROS, &["--exchange=€"]),
        [
            ("€2500".to_string(), 0),
            ("€-2500".to_string(), 0),
            ("€0.833333333333".to_string(), 8),
            ("€-0.833333333333".to_string(), 8),
        ]
    );
}
