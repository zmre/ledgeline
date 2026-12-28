//! Reports at cost on small invented journals. Every expectation is
//! hledger 2.0.99's answer to the same journal and arguments (checked
//! 2026-12-20). Register rows read: date, description, account, amount,
//! running total.

use crate::hledger::json;
use crate::report_options::Command;

use super::super::register::tests::{journal, options, rows};
use super::super::{over, print::print};

/// Two lots bought (one at a `{{total}}`), then a sale from both.
const LOTS: &str = "\
2026-01-01 buy
    assets:broker      10 AAPL {$50}
    assets:cash

2026-02-01 buy more
    assets:broker      3 AAPL {{$500}}
    assets:cash

2026-03-01 sell
    assets:broker     -11 AAPL {} @ $60.5
    assets:cash
    revenue:gains
";

/// Currency exchanges with equity conversion postings, with and without a
/// cost written.
const EXCHANGES: &str = "\
2026-01-01 exchange
    assets:eur            €100 @ $1.10
    equity:conversion    €-100
    equity:conversion     $110
    assets:usd           $-110

2026-01-02 exchange, no cost written
    assets:eur            €50
    equity:conversion    €-50
    equity:conversion     $56
    assets:usd           $-56
";

#[test]
fn cost_counts_a_lot_at_its_basis() {
    assert_eq!(
        rows(LOTS, &["--cost", "assets:broker"]),
        [
            "2026-01-01 | buy | assets:broker | $500 | $500",
            "2026-02-01 | buy more | assets:broker | $500 | $1000",
            "2026-03-01 | sell | assets:broker | $-666.6666666667 | $333.3333333333",
        ]
    );
}

#[test]
fn transacted_cost_counts_a_sale_at_its_price() {
    assert_eq!(
        rows(LOTS, &["--value=transacted", "assets:broker"]),
        [
            "2026-01-01 | buy | assets:broker | $500 | $500",
            "2026-02-01 | buy more | assets:broker | $500 | $1000",
            "2026-03-01 | sell | assets:broker | $-665.5 | $334.5",
        ]
    );
}

#[test]
fn the_query_sees_a_sale_from_several_lots_at_its_cost() {
    assert_eq!(
        rows(LOTS, &["--cost", "cur:AAPL"]),
        [
            "2026-01-01 | buy | assets:broker | $500 | $500",
            "2026-02-01 | buy more | assets:broker | $500 | $1000",
        ]
    );
    assert_eq!(
        rows(LOTS, &["--cost", "cur:\\$", "assets:broker"]),
        ["2026-03-01 | sell | assets:broker | $-666.6666666667 | $-666.6666666667"]
    );
    assert_eq!(
        rows(LOTS, &["--value=transacted", "cur:AAPL"]),
        [
            "2026-01-01 | buy | assets:broker | $500 | $500",
            "2026-02-01 | buy more | assets:broker | $500 | $1000",
            "2026-03-01 | sell | assets:broker | $-665.5 | $334.5",
        ]
    );
}

#[test]
fn cost_leaves_out_equity_conversion_postings() {
    assert_eq!(
        rows(EXCHANGES, &["--cost"]),
        [
            "2026-01-01 | exchange | assets:eur | $110 | $110",
            "- | - | assets:usd | $-110 | $0",
            "2026-01-02 | exchange, no cost written | assets:eur | €50 | $0, €50",
            "- | - | assets:usd | $-56 | $-56, €50",
        ]
    );
}

#[test]
fn the_query_sees_the_amounts_as_written() {
    assert_eq!(
        rows(EXCHANGES, &["--cost", "cur:€"]),
        [
            "2026-01-01 | exchange | assets:eur | $110 | $110",
            "2026-01-02 | exchange, no cost written | assets:eur | €50 | $110, €50",
        ]
    );
}

/// Each printed posting of `account`: the account, then each amount as
/// `print` writes it, and `/` its display precision.
fn printed(text: &str, words: &[&str], account: &str) -> Vec<String> {
    over(print, &[&journal(text)], &options(Command::Print, words))
        .unwrap_or_else(|e| panic!("{e}"))
        .iter()
        .flat_map(|txn| &txn.postings)
        .filter(|posting| posting.account.starts_with(account))
        .map(|posting| {
            let amounts: Vec<String> = posting.amount.iter().map(shown).collect();
            format!("{} {}", posting.account, amounts.join(", "))
        })
        .collect()
}

/// An amount as commodity and quantity at its display precision, then `/`
/// that precision.
fn shown(amount: &json::Amount) -> String {
    let precision = amount.style.as_ref().map_or(0, |style| style.precision);
    let quantity = amount
        .quantity
        .rounded_even(precision)
        .rounded(precision)
        .expect("a quantity at its precision");
    let digits = format!(
        "{:0>width$}",
        quantity.mantissa.unsigned_abs(),
        width = quantity.places as usize + 1
    );
    let (whole, fraction) = digits.split_at(digits.len() - quantity.places as usize);
    let sign = if quantity.mantissa < 0 { "-" } else { "" };
    let point = if fraction.is_empty() { "" } else { "." };
    format!(
        "{}{sign}{whole}{point}{fraction} /{precision}",
        amount.commodity
    )
}

#[test]
fn print_at_cost_shows_each_cost_at_its_own_precision() {
    assert_eq!(
        printed(LOTS, &["--cost"], "assets:broker"),
        [
            "assets:broker $500 /0",
            "assets:broker $500.00000000 /8",
            "assets:broker $-666.66666667 /8",
        ]
    );
}

#[test]
fn print_at_cost_drops_equity_conversion_postings() {
    assert_eq!(
        printed(EXCHANGES, &["--cost"], ""),
        [
            "assets:eur $110.00 /2",
            "assets:usd $-110 /0",
            "assets:eur €50 /0",
            "assets:usd $-56 /0",
        ]
    );
}
