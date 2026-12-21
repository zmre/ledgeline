//! Commodity filters and conversions on the grouped statements and Accounts,
//! against hledger 2 ground truth on `fixtures/conversions/multi-currency.journal`.
//!
//! Every expected figure was read off `hledger` 2.0.99, never off our own
//! output, and the command that produced it is quoted beside it (always with
//! `-f fixtures/conversions/multi-currency.journal`). hledger's `-e` is
//! exclusive, so its `-e 2026-07-01` is our inclusive `2026-06-30`.
//!
//! `LEDGELINE_HLEDGER_CONVERSION_CHECK=1` re-runs those commands against the
//! hledger binary (`LEDGELINE_HLEDGER`, else `hledger` on `PATH`) and checks
//! every quoted figure is still what it prints, so the expectations cannot
//! drift from hledger unnoticed.

mod common;

use std::collections::{BTreeMap, BTreeSet};

use ledgeline_core::model::Commodity;
use ledgeline_core::reports::{
    AccountType, BalanceSheetReport, BsSectionKind, CommodityFilter, Conversion, Converted,
    MixedAmount, RETAINED_EARNINGS_GROUP, ReportError, ReportPrices, ShowIn,
    VALUATION_ADJUSTMENT_GROUP, account_decls, balance_sheet_converted, declared_types,
};
use ledgeline_core::{Dec, Journal, parse_journal};

const FIXTURE: &str = "conversions/multi-currency.journal";

fn journal() -> Journal {
    let path = common::fixtures_dir().join(FIXTURE);
    let text = std::fs::read_to_string(&path).expect("fixture readable");
    parse_journal(&text, &path.to_string_lossy()).expect("fixture parses")
}

fn prices(journal: &Journal) -> ReportPrices {
    ReportPrices::new(
        &journal.transactions,
        &journal.prices,
        &journal.commodity_aliases,
    )
    .expect("prices")
}

fn declared(journal: &Journal) -> BTreeMap<String, AccountType> {
    declared_types(&account_decls(journal))
}

fn c(symbol: &str) -> Commodity {
    Commodity(symbol.to_string())
}

/// A mixed amount from `(commodity, "1234.56")` pairs.
fn ma(entries: &[(&str, &str)]) -> MixedAmount {
    entries
        .iter()
        .fold(MixedAmount::new(), |mut acc, (commodity, quantity)| {
            acc.accumulate(&c(commodity), Dec::parse(quantity, '.').expect("decimal"))
                .expect("no overflow");
            acc
        })
}

fn only(symbols: &[&str]) -> CommodityFilter {
    CommodityFilter::Only(symbols.iter().map(|s| c(s)).collect())
}

fn in_(symbol: &str) -> ShowIn {
    ShowIn::In(c(symbol))
}

fn sheet(conversion: &Conversion) -> Converted<BalanceSheetReport> {
    let journal = journal();
    try_sheet(&journal, conversion).expect("sheet")
}

fn try_sheet(
    journal: &Journal,
    conversion: &Conversion,
) -> Result<Converted<BalanceSheetReport>, ReportError> {
    balance_sheet_converted(
        &journal.transactions,
        &prices(journal),
        conversion,
        "2026-06-30",
        None,
        &declared(journal),
        &BTreeMap::new(),
        &BTreeMap::new(),
    )
}

/// One account's figure on the sheet, signed as displayed.
fn member(report: &BalanceSheetReport, account: &str) -> MixedAmount {
    report
        .sections
        .iter()
        .flat_map(|section| &section.groups)
        .find_map(|group| group.members.get(account).cloned())
        .unwrap_or_default()
}

/// A synthetic equity line's figure.
fn line(report: &BalanceSheetReport, name: &str) -> MixedAmount {
    report.sections[2]
        .groups
        .iter()
        .find(|group| group.name == name)
        .map(|group| group.total.clone())
        .unwrap_or_default()
}

fn section_total(report: &BalanceSheetReport, kind: BsSectionKind) -> MixedAmount {
    report
        .sections
        .iter()
        .find(|section| section.kind == kind)
        .map(|section| section.total.clone())
        .unwrap_or_default()
}

// ---------------------------------------------------------------------------
// Balance sheet
// ---------------------------------------------------------------------------

#[test]
fn shown_in_rupees_matches_hledger_bal_x() {
    // hledger bal -X ₹ --infer-market-prices -e 2026-07-01
    let Converted { report, .. } = sheet(&Conversion {
        show_in: in_("₹"),
        ..Conversion::default()
    });
    for (account, expected) in [
        ("assets:bank:hdfc", ma(&[("₹", "943500.00")])),
        ("assets:bank:chase", ma(&[("₹", "61296.90")])),
        // VTI from its cost: no P directive prices it.
        ("assets:brokerage:us", ma(&[("₹", "284750.00")])),
        // SAP → € → $ → ₹.
        ("assets:brokerage:de", ma(&[("₹", "33660.00")])),
        ("assets:cash:eur", ma(&[("₹", "61710.00")])),
        // Reward points have no price at all, so they stay as they are.
        ("assets:rewards", ma(&[("POINTS", "500")])),
        ("equity:opening", ma(&[("₹", "925000.00")])),
    ] {
        assert_eq!(member(&report, account), expected, "{account}");
    }
    // hledger bs -X ₹ --infer-market-prices -e 2026-07-01: the assets total.
    assert_eq!(
        section_total(&report, BsSectionKind::Assets),
        ma(&[("₹", "1384916.90"), ("POINTS", "500")])
    );
    assert_eq!(report.base, Some(c("₹")));
    assert_eq!(report.meta.unpriced, vec![c("POINTS")]);
    assert!(report.check.is_zero(), "check {:?}", report.check);
    assert!(report.balanced);
}

#[test]
fn retained_earnings_is_net_income_on_the_same_basis() {
    // hledger is --value=then,₹ --infer-market-prices: Net 500 POINTS, ₹436,124.12.
    let Converted { report, .. } = sheet(&Conversion {
        show_in: in_("₹"),
        ..Conversion::default()
    });
    assert_eq!(
        line(&report, RETAINED_EARNINGS_GROUP),
        ma(&[("₹", "436124.12"), ("POINTS", "500")])
    );
    // A = L + E: the valuation adjustment is what valuing moved.
    assert_eq!(
        line(&report, VALUATION_ADJUSTMENT_GROUP),
        ma(&[("₹", "23792.78")])
    );
}

#[test]
fn a_figure_from_a_cost_implied_price_names_it() {
    let Converted { report, .. } = sheet(&Conversion {
        show_in: in_("₹"),
        ..Conversion::default()
    });
    let from_costs: BTreeSet<(String, String, String)> = report
        .meta
        .from_costs
        .iter()
        .map(|price| {
            (
                price.commodity.0.clone(),
                price.target.0.clone(),
                price.date.clone(),
            )
        })
        .collect();
    assert!(
        from_costs.contains(&("VTI".to_string(), "$".to_string(), "2026-05-01".to_string())),
        "{from_costs:?}"
    );
    assert!(
        !from_costs
            .iter()
            .any(|(commodity, _, _)| commodity == "AAPL"),
        "AAPL has a P price on 2026-06-30, which wins"
    );
}

#[test]
fn market_values_each_commodity_in_its_own_price_as_hledger_bal_v() {
    // hledger bs -V -e 2026-07-01 (identical with --infer-market-prices).
    let Converted { report, .. } = sheet(&Conversion {
        show_in: ShowIn::Market,
        ..Conversion::default()
    });
    for (account, expected) in [
        ("assets:bank:chase", ma(&[("₹", "61296.90")])),
        ("assets:brokerage:us", ma(&[("$", "2100.00"), ("VTI", "5")])),
        ("assets:brokerage:de", ma(&[("€", "360.00")])),
        ("assets:cash:eur", ma(&[("$", "726.00")])),
        ("assets:rewards", ma(&[("POINTS", "500")])),
    ] {
        assert_eq!(member(&report, account), expected, "{account}");
    }
    assert_eq!(report.base, None, "-V has no single commodity");
    assert!(report.check.is_zero());
}

#[test]
fn at_cost_matches_hledger_bal_b() {
    // hledger bal -B -e 2026-07-01
    let Converted { report, .. } = sheet(&Conversion {
        at_cost: true,
        ..Conversion::default()
    });
    for (account, expected) in [
        ("assets:bank:chase", ma(&[("$", "721.14")])),
        ("assets:brokerage:us", ma(&[("$", "3100.00")])),
        ("assets:brokerage:de", ma(&[("€", "340.00")])),
        ("assets:cash:eur", ma(&[("$", "1090.00"), ("€", "-340.00")])),
        (
            "equity:opening",
            ma(&[("$", "5000.00"), ("₹", "500000.00")]),
        ),
    ] {
        assert_eq!(member(&report, account), expected, "{account}");
    }
    assert!(
        line(&report, VALUATION_ADJUSTMENT_GROUP).is_zero(),
        "at cost, nothing was revalued"
    );
    assert!(report.check.is_zero());
}

#[test]
fn at_cost_then_in_rupees_matches_hledger_bal_b_x() {
    // hledger bal -B -X ₹ --infer-market-prices -e 2026-07-01
    let Converted { report, .. } = sheet(&Conversion {
        at_cost: true,
        show_in: in_("₹"),
        ..Conversion::default()
    });
    for (account, expected) in [
        ("assets:brokerage:us", ma(&[("₹", "263500.00")])),
        ("assets:brokerage:de", ma(&[("₹", "31790.00")])),
        ("assets:cash:eur", ma(&[("₹", "60860.00")])),
    ] {
        assert_eq!(member(&report, account), expected, "{account}");
    }
    assert!(report.check.is_zero());
}

#[test]
fn the_filter_reads_each_amounts_own_commodity_before_conversion() {
    // hledger bal 'cur:€' -X ₹ --infer-market-prices -e 2026-07-01
    let Converted { report, .. } = sheet(&Conversion {
        filter: only(&["€"]),
        show_in: in_("₹"),
        ..Conversion::default()
    });
    assert_eq!(member(&report, "assets:cash:eur"), ma(&[("₹", "61710.00")]));
    assert!(member(&report, "assets:bank:chase").is_zero());
    // hledger bal 'cur:\$' -B -e 2026-07-01
    let Converted { report, .. } = sheet(&Conversion {
        filter: only(&["$"]),
        at_cost: true,
        ..Conversion::default()
    });
    assert_eq!(member(&report, "assets:bank:chase"), ma(&[("$", "721.14")]));
    assert_eq!(member(&report, "equity:opening"), ma(&[("$", "5000.00")]));
    assert!(
        member(&report, "assets:cash:eur").is_zero(),
        "the euros are filtered out before -B could make them dollars"
    );
    // The integrity check never moves with the view.
    assert!(report.check.is_zero());
    assert!(report.balanced);
}

#[test]
fn except_drops_a_commodity() {
    // hledger bal not:cur:POINTS -X ₹ --infer-market-prices -e 2026-07-01
    let Converted { report, .. } = sheet(&Conversion {
        filter: CommodityFilter::Except(BTreeSet::from([c("POINTS")])),
        show_in: in_("₹"),
        ..Conversion::default()
    });
    assert!(member(&report, "assets:rewards").is_zero());
    assert_eq!(
        section_total(&report, BsSectionKind::Assets),
        ma(&[("₹", "1384916.90")])
    );
    assert!(report.meta.unpriced.is_empty());
}

#[test]
fn as_recorded_is_the_journal_as_written() {
    // hledger bal -e 2026-07-01
    let Converted {
        report,
        commodities,
    } = sheet(&Conversion::default());
    assert_eq!(
        member(&report, "assets:brokerage:us"),
        ma(&[("AAPL", "10"), ("VTI", "5")])
    );
    assert_eq!(member(&report, "assets:cash:eur"), ma(&[("€", "660.00")]));
    assert_eq!(report.base, None);
    assert!(report.meta.unpriced.is_empty());
    assert!(report.meta.from_costs.is_empty());
    assert!(report.check.is_zero());
    // Most used first; $ and ₹ both have ten amounts, and tie lexically.
    assert_eq!(
        commodities.present,
        ["$", "₹", "€", "POINTS", "TOK", "AAPL", "SAP", "VTI"]
            .iter()
            .map(|s| c(s))
            .collect::<Vec<_>>()
    );
    assert_eq!(
        commodities.show_in,
        ["$", "₹", "€"].iter().map(|s| c(s)).collect::<Vec<_>>()
    );
    assert!(commodities.has_costs);
}

#[test]
fn a_unit_alias_is_offered_only_for_its_own_commodity() {
    // hledger bal cur:TOK -X kTOK: 320 kTOK.
    let Converted { commodities, .. } = sheet(&Conversion {
        filter: only(&["TOK"]),
        ..Conversion::default()
    });
    assert_eq!(
        commodities.show_in,
        ["$", "₹", "€", "kTOK"]
            .iter()
            .map(|s| c(s))
            .collect::<Vec<_>>()
    );
    assert!(commodities.has_costs, "the tokens were bought at a cost");
    let Converted { commodities, .. } = sheet(&Conversion::default());
    assert!(!commodities.show_in.contains(&c("kTOK")));
}

#[test]
fn a_target_nothing_converts_into_is_refused() {
    let journal = journal();
    let refused = try_sheet(
        &journal,
        &Conversion {
            show_in: in_("USDD"),
            ..Conversion::default()
        },
    );
    assert_eq!(refused, Err(ReportError::Unconvertible(c("USDD"))));
    // Points are priced in nothing, so they reach nothing.
    let refused = try_sheet(
        &journal,
        &Conversion {
            filter: only(&["POINTS"]),
            show_in: in_("₹"),
            ..Conversion::default()
        },
    );
    assert_eq!(refused, Err(ReportError::Unconvertible(c("₹"))));
}
