//! Currency identity: which commodities are money, and which ISO-4217 code
//! each one stands for, over the invented books in `fixtures/conversions/`.
//!
//! `multi-currency.journal` keeps rupees, dollars and euros as cash and holds
//! AAPL, SAP and VTI. `dollar-is-cad.journal` writes `$` for the Canadian
//! dollar and says so with a `currency:` tag on its commodity directive.

mod common;

use ledgeline_core::holdings::{HoldingsScope, ScopeMode, compute_holdings};
use ledgeline_core::{Journal, parse_journal};
use std::collections::BTreeSet;

fn fixture(name: &str) -> Journal {
    let path = common::fixtures_dir().join("conversions").join(name);
    let text = std::fs::read_to_string(&path).expect("the fixture reads");
    parse_journal(&text, &path.to_string_lossy()).expect("the fixture parses")
}

fn scope(as_of: &str) -> HoldingsScope {
    HoldingsScope {
        accounts: BTreeSet::new(),
        mode: ScopeMode::Include,
        as_of: as_of.to_string(),
        gain_since: None,
        value_in: None,
        selection: Default::default(),
        return_income: Default::default(),
    }
}

fn held_symbols(journal: &Journal, as_of: &str) -> Vec<String> {
    let report = compute_holdings(
        &journal.transactions,
        &journal.prices,
        &journal.accounts,
        &journal.commodity_tags,
        &scope(as_of),
    )
    .expect("holdings compute");
    let mut symbols: Vec<String> = report
        .holdings
        .into_iter()
        .map(|holding| holding.symbol)
        .collect();
    symbols.sort();
    symbols
}

/// A rupee balance is cash, like the dollars and euros beside it: it is never
/// a security on Holdings, so the price updater never looks up a ticker "₹".
#[test]
fn rupee_cash_is_not_a_security() {
    let journal = fixture("multi-currency.journal");
    let held = held_symbols(&journal, "2026-07-01");
    for cash in ["₹", "$", "€"] {
        assert!(
            !held.iter().any(|symbol| symbol == cash),
            "{cash} is cash, not a holding: {held:?}"
        );
    }
    for stock in ["AAPL", "SAP", "VTI"] {
        assert!(
            held.iter().any(|symbol| symbol == stock),
            "{stock} is held: {held:?}"
        );
    }
}
