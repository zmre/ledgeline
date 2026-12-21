//! Books written in bare numbers (`2,500.00`, no currency symbol) are in the
//! EMPTY commodity `""`, and every report treats it as a commodity like any
//! other: it is the journal's dominant commodity, the valuation base when there
//! are no prices, and money rather than an unpriced holding.
//!
//! These used to fall back to `$` at each of those points, which emptied net
//! worth, top transactions, subscriptions and the startup metrics, listed the
//! book's own money as a holding, and labelled everything in dollars.
//!
//! `fixtures/bare-numbers/` holds one book twice: with `commodity 1,000.00`
//! declaring the empty commodity's style, and with no directive at all. Figures
//! are hledger 2.0's, from `hledger -f fixtures/bare-numbers/undeclared.journal
//! bs`/`is`.

mod common;

use common::fixtures_dir;
use ledgeline_core::holdings::{HoldingsScope, ReturnIncome, ScopeMode, compute_holdings};
use ledgeline_core::journal_meta::dominant_commodity;
use ledgeline_core::model::Commodity;
use ledgeline_core::reports::{
    COVERAGE_MIN_DEFAULT, DIMENSION_KEYS_DEFAULT, InsightsOpts, SaasOpts, SubscriptionOpts,
    detect_subscriptions, insights, saas_metrics,
};
use ledgeline_core::{Dec, Journal, parse_journal};
use std::collections::BTreeSet;

const VARIANTS: [&str; 2] = ["declared.journal", "undeclared.journal"];
const AS_OF: &str = "2026-06-30";

fn book(name: &str) -> Journal {
    let path = fixtures_dir().join("bare-numbers").join(name);
    let text = std::fs::read_to_string(&path).expect("fixture readable");
    parse_journal(&text, &path.to_string_lossy()).expect("fixture parses")
}

fn bare() -> Commodity {
    Commodity(String::new())
}

/// The same book in euros: a currency other than `$`, and no `P` prices either.
fn euro_book() -> Journal {
    let text = std::fs::read_to_string(
        fixtures_dir()
            .join("bare-numbers")
            .join("undeclared.journal"),
    )
    .expect("fixture readable");
    let euros: String = text
        .lines()
        .map(|line| {
            let posted =
                line.starts_with("    ") && line.trim_end().ends_with(|c: char| c.is_ascii_digit());
            if posted {
                format!("{line} EUR\n")
            } else {
                format!("{line}\n")
            }
        })
        .collect();
    parse_journal(&euros, "euros.journal").expect("euro twin parses")
}

fn whole_portfolio() -> HoldingsScope {
    HoldingsScope {
        accounts: BTreeSet::new(),
        mode: ScopeMode::Exclude,
        as_of: AS_OF.to_string(),
        gain_since: None,
        value_in: None,
        selection: Default::default(),
        return_income: ReturnIncome::default(),
    }
}

#[test]
fn the_declaration_styles_the_empty_commodity() {
    let journal = book("declared.journal");
    let declared: Vec<&Commodity> = journal.commodity_styles.iter().map(|(c, _)| c).collect();
    assert_eq!(
        declared,
        [&bare()],
        "`commodity 1,000.00` declares \"\", not `1,000.00`"
    );
}

#[test]
fn a_bare_number_book_is_in_the_empty_commodity() {
    for name in VARIANTS {
        assert_eq!(dominant_commodity(&book(name)), "", "{name}");
    }
}

#[test]
fn insights_values_a_bare_number_book_in_its_own_commodity() {
    for name in VARIANTS {
        let report = insights(
            &book(name),
            &InsightsOpts {
                start: "2025-07-01",
                end: AS_OF,
                cost_exclude: &[],
                change_min: Dec::zero(),
            },
        )
        .expect("insights succeeds");
        assert_eq!(report.base, "", "{name}");
        // hledger: assets 8,260.52, liabilities 95.94.
        assert_eq!(
            report.net_worth.current.get(&bare()),
            Some(Dec::new(816_458, 2)),
            "{name}"
        );
        assert!(
            !report.top_txns.is_empty(),
            "{name}: top transactions are ranked in \"\""
        );
        assert!(
            report.meta.unpriced.is_empty(),
            "{name}: the book's own money is not an unpriced commodity"
        );
        assert!(
            report.not_shown.is_empty(),
            "{name}: a book in one commodity leaves nothing out"
        );
    }
}

#[test]
fn bare_numbers_are_money_not_holdings() {
    for name in VARIANTS {
        let journal = book(name);
        let report = compute_holdings(
            &journal.transactions,
            &journal.prices,
            &journal.accounts,
            &journal.commodity_tags,
            &whole_portfolio(),
        )
        .expect("holdings succeeds");
        assert_eq!(report.base, "", "{name}");
        assert!(report.holdings.is_empty(), "{name}: {:?}", report.holdings);
        assert!(report.warnings.is_empty(), "{name}: {:?}", report.warnings);
    }
}

#[test]
fn an_unpriced_euro_book_is_valued_in_euros_not_dollars() {
    let journal = euro_book();
    let report = insights(
        &journal,
        &InsightsOpts {
            start: "2025-07-01",
            end: AS_OF,
            cost_exclude: &[],
            change_min: Dec::zero(),
        },
    )
    .expect("insights succeeds");
    assert_eq!(report.base, "EUR");
    let eur = Commodity("EUR".to_string());
    assert_eq!(
        report.net_worth.current.get(&eur),
        Some(Dec::new(816_458, 2))
    );
}

#[test]
fn subscriptions_are_detected_and_labelled_in_the_empty_commodity() {
    let journal = book("undeclared.journal");
    let report = detect_subscriptions(
        &journal,
        &SubscriptionOpts {
            as_of: AS_OF,
            ..SubscriptionOpts::default()
        },
    )
    .expect("detection succeeds");
    let streaming = report
        .monthly
        .iter()
        .find(|row| row.payee == "Streaming")
        .unwrap_or_else(|| panic!("{:?}", report.monthly));
    assert_eq!(streaming.commodity, bare());
    assert_eq!(report.monthly_totals[0].commodity, bare());
}

#[test]
fn startup_metrics_count_a_bare_number_book() {
    let journal = book("undeclared.journal");
    let dims: Vec<String> = DIMENSION_KEYS_DEFAULT
        .iter()
        .map(|key| (*key).to_string())
        .collect();
    let report = saas_metrics(
        &journal,
        &SaasOpts {
            start: "2025-07-01",
            end: AS_OF,
            dims: &dims,
            coverage_min: COVERAGE_MIN_DEFAULT,
            top_n: 5,
            with_customer_matrix: false,
            as_of: None,
        },
    )
    .expect("saas metrics compute");
    assert_eq!(report.base, "");
    // Six salaries of 2,500.00 in the window.
    assert_eq!(report.current.revenue, Dec::new(1_500_000, 2));
    assert_eq!(report.current.cash, Some(Dec::new(826_052, 2)));
}
