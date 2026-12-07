//! Counting units ([`super::commodities::counting_units`]) through every
//! holdings surface: the Stocks report and its pre-passes, the Other tab, the
//! stock diagnostics and the price updater's symbol list (which is the Stocks
//! report's rows, `prices_api::symbols_to_price`).
//!
//! Journals are parsed from text rather than built by hand, so `(account)` and
//! `[account]` reach the engine exactly as the parser types them.

use std::collections::BTreeSet;

use crate::holdings::commodities::counting_units;
use crate::holdings::test_helpers::scope;
use crate::holdings::{
    HoldingsReport, HoldingsScope, OtherHoldingsReport, ScopeMode, WarningKind, compute_holdings,
    first_holding_date, last_held_dates, other_holdings, valuation_base,
};
use crate::model::{Commodity, Journal};
use crate::{parse_journal, wire};

const AS_OF: &str = "2026-12-31";

/// A `ledgeline-repo-journal`-shaped book: only unbalanced virtual postings, in units,
/// on untyped accounts — plus a loyalty-miles tally on an `assets:` account,
/// which the Stocks tab (untyped-or-asset) and the Other tab (exactly Asset)
/// would both otherwise pick up.
const COUNTERS_ONLY: &str = "\
commodity 1. star
commodity 1. line

account github:zmre:ledgeline:stars
account github:zmre:ledgeline:lines:added
account github:zmre:ledgeline:lines:removed

2026-01-01 stars
    (github:zmre:ledgeline:stars)  1 star = 1 star

2026-01-02 commit
    (github:zmre:ledgeline:lines:added)  120 line
    (github:zmre:ledgeline:lines:removed)  -30 line

2026-01-03 stars
    (github:zmre:ledgeline:stars)  2 star = 3 star

2026-01-04 flight
    (assets:rewards:miles)  5000 mile
";

/// Real money, a security bought with an `@` cost and another as a lot, and a
/// counter (`km`) in the same book.
const MIXED_WITH_RUN: &str = "\
2026-01-01 opening
    assets:bank  $10,000.00
    equity:opening

2026-01-05 buy
    assets:broker  10 AAPL @ $150.00
    assets:bank

2026-01-06 buy a lot
    assets:broker  5 MSFT {$300.00}
    assets:bank  $-1,500.00

2026-02-01 run
    (fitness:runs)  5 km

P 2026-03-01 AAPL $180.00
P 2026-03-01 MSFT $310.00
";

fn journal(text: &str) -> Journal {
    parse_journal(text, "/tmp/counting-units.journal").expect("journal parses")
}

fn everything() -> HoldingsScope {
    scope(AS_OF, ScopeMode::Include, &[])
}

fn stocks(journal: &Journal) -> HoldingsReport {
    compute_holdings(
        &journal.transactions,
        &journal.prices,
        &journal.accounts,
        &journal.commodity_tags,
        &everything(),
    )
    .expect("compute_holdings succeeds")
}

fn other(journal: &Journal) -> OtherHoldingsReport {
    other_holdings(
        &journal.transactions,
        &journal.prices,
        &journal.accounts,
        &everything(),
    )
    .expect("other_holdings succeeds")
}

fn units(journal: &Journal) -> BTreeSet<Commodity> {
    counting_units(&journal.transactions)
}

fn commodities(symbols: &[&str]) -> BTreeSet<Commodity> {
    symbols
        .iter()
        .map(|s| Commodity((*s).to_string()))
        .collect()
}

fn symbols(report: &HoldingsReport) -> Vec<&str> {
    report.holdings.iter().map(|h| h.symbol.as_str()).collect()
}

#[test]
fn a_journal_of_only_counters_holds_nothing() {
    let j = journal(COUNTERS_ONLY);
    assert_eq!(units(&j), commodities(&["line", "mile", "star"]));

    let report = stocks(&j);
    assert!(report.holdings.is_empty(), "{:?}", report.holdings);
    assert!(report.closed.is_empty(), "{:?}", report.closed);
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
    // Nothing for the scope chooser, either: a tally account holds no security.
    assert!(report.accounts.is_empty(), "{:?}", report.accounts);

    // The Problems drawer's stock half, and the price updater's symbol list
    // (`symbols_to_price` maps exactly `report.holdings`), are both empty.
    assert!(wire::journal_to_stock_diagnostics(&j).is_empty());

    // The pre-passes the chart and auto prices use agree.
    let scope = everything();
    assert_eq!(
        first_holding_date(&j.transactions, &j.accounts, &scope),
        None
    );
    assert!(
        last_held_dates(&j.transactions, &j.accounts, &scope)
            .expect("last_held_dates succeeds")
            .is_empty()
    );
    // No held symbol can nominate a unit as the valuation base.
    assert_eq!(
        valuation_base(&j.transactions, &j.prices, &j.accounts, &scope).expect("a base"),
        Commodity("$".to_string())
    );

    // The miles tally sits on an `assets:` account: not an Other holding either.
    let other = other(&j);
    assert!(other.holdings.is_empty(), "{:?}", other.holdings);
    assert!(other.accounts.is_empty(), "{:?}", other.accounts);
    assert!(other.warnings.is_empty(), "{:?}", other.warnings);
}

/// A ticker that is tallied somewhere AND bought for real is a security, and
/// keeps every warning a forgotten price and basis raise.
#[test]
fn a_counted_commodity_also_posted_for_real_is_still_a_security() {
    let j = journal(
        "\
2026-01-01 tally
    (stats:stars)  1 STAR

2026-01-02 transfer in, no cost
    assets:broker  10 STAR
    equity:opening
",
    );
    assert!(units(&j).is_empty());

    let report = stocks(&j);
    assert_eq!(symbols(&report), ["STAR"]);
    let kinds: Vec<WarningKind> = report.warnings.iter().map(|w| w.kind).collect();
    assert!(kinds.contains(&WarningKind::MissingBasis), "{kinds:?}");
    assert!(kinds.contains(&WarningKind::Unpriced), "{kinds:?}");
    assert!(!wire::journal_to_stock_diagnostics(&j).is_empty());
}

/// `[account]` balances against its balanced-virtual siblings: it moves the
/// commodity from somewhere, so it is not a tally.
#[test]
fn a_balanced_virtual_posting_is_not_a_counter() {
    let j = journal(
        "\
2026-01-01 earmark
    [savings:goal]  5 GOAL
    [equity:goals]  -5 GOAL
",
    );
    assert!(units(&j).is_empty());
    assert_eq!(symbols(&stocks(&j)), ["GOAL"]);
}

/// Every place a commodity can be mentioned counts as a use: a regular
/// posting's cost or balance assertion in a unit makes it ordinary.
#[test]
fn a_cost_or_assertion_on_a_regular_posting_is_a_use() {
    let priced = journal(
        "\
2026-01-01 tally
    (stats:runs)  1 km

2026-01-02 bought by the km
    assets:broker  10 X @ 2 km
    equity:opening
",
    );
    assert!(!units(&priced).contains(&Commodity("km".to_string())));

    let asserted = journal(
        "\
2026-01-01 tally
    (stats:runs)  1 km

2026-01-02 check
    assets:other  $0 = 0 km
    equity:opening
",
    );
    assert!(!units(&asserted).contains(&Commodity("km".to_string())));
}

/// A counter alongside real money and securities changes nothing about them:
/// the reports with and without it are identical, field for field.
#[test]
fn a_counter_in_a_money_journal_is_invisible_to_holdings() {
    let with_run = journal(MIXED_WITH_RUN);
    let without_run =
        journal(&MIXED_WITH_RUN.replace("2026-02-01 run\n    (fitness:runs)  5 km\n\n", ""));
    assert_eq!(units(&with_run), commodities(&["km"]));
    assert!(units(&without_run).is_empty());

    let report = stocks(&with_run);
    assert_eq!(symbols(&report), ["AAPL", "MSFT"]);
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
    assert!(!report.accounts.iter().any(|a| a.starts_with("fitness")));
    assert_eq!(report, stocks(&without_run));
    assert_eq!(other(&with_run), other(&without_run));
    assert_eq!(
        serde_json::to_value(wire::journal_to_stock_diagnostics(&with_run)).expect("serializes"),
        serde_json::to_value(wire::journal_to_stock_diagnostics(&without_run)).expect("serializes"),
    );
}
