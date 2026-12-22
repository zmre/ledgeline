//! Commodity filters and conversions on the grouped statements and Accounts,
//! against hledger 2 ground truth on `fixtures/conversions/multi-currency.journal`.
//!
//! Every expected figure was read off `hledger` 2.0.99, never off our own
//! output, and the command that produced it is quoted beside it (always with
//! `-f fixtures/conversions/multi-currency.journal`). hledger's `-e` is
//! exclusive, so its `-e 2026-07-01` is our inclusive `2026-06-30`.
//!
//! `LEDGELINE_HLEDGER_CONVERSION_CHECK=1` (set by `just hledger-checks`)
//! re-runs the headline commands against the hledger binary
//! (`LEDGELINE_HLEDGER`, else `hledger` on `PATH`) and checks the figures
//! quoted from them are still what it prints, so the expectations cannot
//! drift from hledger unnoticed.

mod common;

use std::collections::{BTreeMap, BTreeSet};

use ledgeline_core::model::Commodity;
use ledgeline_core::reports::{
    AccountReport, AccountReportOpts, AccountTypes, account_report_converted,
};
use ledgeline_core::reports::{
    AccountType, BalanceSheetReport, BsSectionKind, CommodityFilter, Conversion, Converted,
    IncomeStatementReport, Interval, IsOpts, MixedAmount, RETAINED_EARNINGS_GROUP, ReportError,
    ReportPrices, ShowIn, StatementShape, VALUATION_ADJUSTMENT_GROUP, Valuation, account_decls,
    balance_sheet_converted, declared_types, income_statement_columns_converted,
    income_statement_converted, income_statement_grouped,
};
use ledgeline_core::reports::{
    FlowOpts, FlowReport, IS_GROUP_TAG, account_sections, declared_groups, income_statement_flows,
    income_statement_flows_converted,
};
use ledgeline_core::{Dec, Journal, parse_journal};

const FIXTURE: &str = "conversions/multi-currency.journal";

fn journal() -> Journal {
    let path = common::fixtures_dir().join(FIXTURE);
    let text = std::fs::read_to_string(&path).expect("fixture readable");
    parse_journal(&text, &path.to_string_lossy()).expect("fixture parses")
}

fn prices(journal: &Journal) -> ReportPrices {
    ReportPrices::of(journal).expect("prices")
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
    // hledger bs -V --infer-market-prices -e 2026-07-01, but for VTI: -V
    // leaves its 5 shares a share count, where market value reads its
    // purchase price, as
    // hledger bal assets:brokerage:us -X $ --infer-market-prices -e 2026-07-01
    //   $3,350.00
    let Converted { report, .. } = sheet(&Conversion {
        show_in: ShowIn::Market,
        ..Conversion::default()
    });
    for (account, expected) in [
        ("assets:bank:chase", ma(&[("₹", "61296.90")])),
        ("assets:brokerage:us", ma(&[("$", "3350.00")])),
        ("assets:brokerage:de", ma(&[("€", "360.00")])),
        ("assets:cash:eur", ma(&[("$", "726.00")])),
        ("assets:rewards", ma(&[("POINTS", "500")])),
    ] {
        assert_eq!(member(&report, account), expected, "{account}");
    }
    assert_eq!(report.meta.unpriced, [c("POINTS")]);
    assert_eq!(
        report.base,
        Some(c("₹")),
        "-V has no single target; the base is where most of it lands"
    );
    assert!(report.check.is_zero());
}

/// Market value never values a share in another share. The swap's cost
/// prices AAPL in GOOG, and `-V` shows the AAPL in GOOG; market value takes
/// the AAPL's own latest price in money (its purchase), and values the GOOG
/// back through the AAPL it cost, as `-X $` does.
#[test]
fn market_never_values_a_share_in_another_share() {
    // hledger -f fixtures/conversions/share-swap.journal bal type:AL -V --infer-market-prices -e 2026-07-01
    //   10 GOOG assets:broker
    // hledger -f fixtures/conversions/share-swap.journal bal assets:broker -X $ --infer-market-prices -e 2026-07-01
    //   $3,700.00
    let path = common::fixtures_dir().join("conversions/share-swap.journal");
    let text = std::fs::read_to_string(&path).expect("fixture readable");
    let book = parse_journal(&text, &path.to_string_lossy()).expect("fixture parses");
    let Converted { report, .. } = try_sheet(
        &book,
        &Conversion {
            show_in: ShowIn::Market,
            ..Conversion::default()
        },
    )
    .expect("sheet");
    assert_eq!(member(&report, "assets:broker"), ma(&[("$", "3700")]));
    assert!(
        report.meta.unpriced.is_empty(),
        "{:?}",
        report.meta.unpriced
    );
    // The swap is named the way the GOOG's value read it: GOOG in AAPL.
    let priced: Vec<(&str, &str)> = report
        .meta
        .from_costs
        .iter()
        .map(|cost| (cost.commodity.0.as_str(), cost.target.0.as_str()))
        .collect();
    assert_eq!(priced, [("AAPL", "$"), ("GOOG", "AAPL")]);
}

/// A book whose prices never reach money has nothing else to value in:
/// market value reads each commodity in its own latest price, as `-V` does,
/// just as Show in keeps whatever such a book's prices reach.
#[test]
fn market_on_a_book_without_money_reads_its_prices_as_hledger_bal_v() {
    // hledger -f <this book> bal type:AL -V --infer-market-prices -e 2026-07-01
    //   1.00 BTC assets:wallet:btc, 0.50 BTC assets:wallet:eth
    let text = "\
account assets:wallet:btc ; type: A
account assets:wallet:eth ; type: A
account equity:opening    ; type: E

P 2026-01-01 ETH 0.05 BTC

2026-01-02 opening
    assets:wallet:btc    1 BTC
    assets:wallet:eth    10 ETH
    equity:opening
";
    let book = parse_journal(text, "inline.journal").expect("parses");
    let Converted { report, .. } = try_sheet(
        &book,
        &Conversion {
            show_in: ShowIn::Market,
            ..Conversion::default()
        },
    )
    .expect("sheet");
    assert_eq!(member(&report, "assets:wallet:eth"), ma(&[("BTC", "0.5")]));
    assert_eq!(member(&report, "assets:wallet:btc"), ma(&[("BTC", "1")]));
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

// ---------------------------------------------------------------------------
// Income statement
// ---------------------------------------------------------------------------

/// hledger's `is` with no period covers the whole journal, 2026-01-01..2026-06-15.
fn is_opts<'a>(names: &'a BTreeMap<String, String>) -> IsOpts<'a> {
    IsOpts {
        from: "2026-01-01",
        to: "2026-06-30",
        value: Valuation::None,
        value_in: None,
        compare: false,
        depth: None,
        names,
        budget: None,
    }
}

fn statement_of(journal: &Journal, conversion: &Conversion) -> Converted<IncomeStatementReport> {
    let shape = StatementShape::of(journal);
    income_statement_converted(
        &journal.transactions,
        &prices(journal),
        conversion,
        &is_opts(&shape.names),
        &shape.declared,
        &shape.is_sections,
        &shape.is_groups,
    )
    .expect("statement")
}

fn statement(conversion: &Conversion) -> Converted<IncomeStatementReport> {
    statement_of(&journal(), conversion)
}

/// One account's current figure on the statement, signed as displayed.
fn is_row(report: &IncomeStatementReport, account: &str) -> MixedAmount {
    report
        .sections
        .iter()
        .flat_map(|section| &section.groups)
        .flat_map(|group| &group.rows)
        .find(|row| row.account == account)
        .map(|row| row.amounts.current.clone())
        .unwrap_or_default()
}

#[test]
fn each_posting_is_valued_at_its_own_date_as_hledger_value_then() {
    // hledger is --value=then,₹ --infer-market-prices
    let Converted { report, .. } = statement(&Conversion {
        show_in: in_("₹"),
        ..Conversion::default()
    });
    for (account, expected) in [
        ("income:salary", ma(&[("₹", "450000.00")])),
        ("income:rewards", ma(&[("POINTS", "500")])),
        ("expenses:food", ma(&[("₹", "6500.00")])),
        // €80 @@ $88 on 2026-03-05, the dollar at ₹83 then.
        ("expenses:travel", ma(&[("₹", "7304.00")])),
        // $0.36 at ₹83 in March, $0.50 at ₹84 in April.
        ("expenses:ai", ma(&[("₹", "71.88")])),
    ] {
        assert_eq!(is_row(&report, account), expected, "{account}");
    }
    assert_eq!(
        report.net_income.current,
        ma(&[("₹", "436124.12"), ("POINTS", "500")])
    );
    assert_eq!(report.base, Some(c("₹")));
    assert_eq!(report.meta.unpriced, vec![c("POINTS")]);
}

#[test]
fn market_without_a_target_matches_hledger_value_then() {
    // hledger is --value=then --infer-market-prices -e 2026-07-01
    //   $88.00 travel, 320,000 TOK ai
    //   Net: $-88.00, 500 POINTS, -320,000 TOK, ₹443,500.00
    // but for the tokens, which -V leaves as tokens and market value reads
    // at the price each purchase paid:
    // hledger is expenses:ai --value=then,$ --infer-market-prices -e 2026-07-01
    //   $0.86
    let Converted { report, .. } = statement(&Conversion {
        show_in: ShowIn::Market,
        ..Conversion::default()
    });
    assert_eq!(is_row(&report, "expenses:travel"), ma(&[("$", "88.00")]));
    assert_eq!(is_row(&report, "expenses:ai"), ma(&[("$", "0.86")]));
    assert_eq!(
        report.net_income.current,
        ma(&[("$", "-88.86"), ("POINTS", "500"), ("₹", "443500.00")])
    );
    assert_eq!(report.meta.unpriced, vec![c("POINTS")]);
    assert_eq!(report.base, Some(c("₹")), "where most of it lands");
}

#[test]
fn at_cost_matches_hledger_is_b() {
    // hledger is -B
    let Converted { report, .. } = statement(&Conversion {
        at_cost: true,
        ..Conversion::default()
    });
    assert_eq!(is_row(&report, "expenses:travel"), ma(&[("$", "88.00")]));
    assert_eq!(is_row(&report, "expenses:ai"), ma(&[("$", "0.86")]));
    // hledger is -B --value=then,₹ --infer-market-prices
    let Converted { report, .. } = statement(&Conversion {
        at_cost: true,
        show_in: in_("₹"),
        ..Conversion::default()
    });
    assert_eq!(is_row(&report, "expenses:travel"), ma(&[("₹", "7304.00")]));
    assert_eq!(is_row(&report, "expenses:ai"), ma(&[("₹", "71.88")]));
}

#[test]
fn a_filtered_statement_keeps_only_those_amounts() {
    // hledger is 'cur:€' --value=then,₹ --infer-market-prices
    let Converted { report, .. } = statement(&Conversion {
        filter: only(&["€"]),
        show_in: in_("₹"),
        ..Conversion::default()
    });
    assert_eq!(is_row(&report, "expenses:travel"), ma(&[("₹", "7304.00")]));
    assert!(is_row(&report, "expenses:food").is_zero());
    assert_eq!(report.net_income.current, ma(&[("₹", "-7304.00")]));
    // hledger is cur:TOK -B
    let Converted { report, .. } = statement(&Conversion {
        filter: only(&["TOK"]),
        at_cost: true,
        ..Conversion::default()
    });
    assert_eq!(is_row(&report, "expenses:ai"), ma(&[("$", "0.86")]));
    assert_eq!(report.net_income.current, ma(&[("$", "-0.86")]));
}

#[test]
fn a_statement_reports_the_cost_implied_prices_it_used() {
    let Converted { report, .. } = statement(&Conversion {
        show_in: in_("₹"),
        ..Conversion::default()
    });
    let used: BTreeSet<(&str, &str, &str)> = report
        .meta
        .from_costs
        .iter()
        .map(|price| {
            (
                price.commodity.0.as_str(),
                price.target.0.as_str(),
                price.date.as_str(),
            )
        })
        .collect();
    // The tokens' own purchase prices, and the dinner's euro rate.
    assert!(used.contains(&("TOK", "$", "2026-03-10")), "{used:?}");
    assert!(used.contains(&("TOK", "$", "2026-04-10")), "{used:?}");
    assert!(used.contains(&("€", "$", "2026-03-05")), "{used:?}");
}

#[test]
fn interval_columns_value_each_posting_at_its_date_too() {
    let journal = journal();
    let shape = StatementShape::of(&journal);
    let Converted { report, .. } = income_statement_columns_converted(
        &journal.transactions,
        &prices(&journal),
        &Conversion {
            show_in: in_("₹"),
            ..Conversion::default()
        },
        &is_opts(&shape.names),
        Interval::Monthly,
        &shape.declared,
        &shape.is_sections,
        &shape.is_groups,
    )
    .expect("columns");
    assert_eq!(report.buckets.len(), 6);
    // hledger is --value=then,₹ --infer-market-prices -M: Net ₹436,124.12 in total.
    assert_eq!(
        report.net_income.total,
        ma(&[("₹", "436124.12"), ("POINTS", "500")])
    );
}

#[test]
fn as_recorded_is_the_unvalued_statement() {
    // On the main sample, with every kind of posting there is, the identity
    // conversion is exactly the unvalued statement.
    let journal = common::fixture_journal();
    let shape = StatementShape::of(&journal);
    let opts = IsOpts {
        from: "2026-01-01",
        to: "2026-07-08",
        compare: true,
        ..is_opts(&shape.names)
    };
    let legacy = income_statement_grouped(
        &journal.transactions,
        &journal.prices,
        &opts,
        &shape.declared,
        &shape.is_sections,
        &shape.is_groups,
    )
    .expect("legacy");
    let converted = income_statement_converted(
        &journal.transactions,
        &prices(&journal),
        &Conversion::default(),
        &opts,
        &shape.declared,
        &shape.is_sections,
        &shape.is_groups,
    )
    .expect("converted");
    assert_eq!(converted.report, legacy);
}

// ---------------------------------------------------------------------------
// Flows
// ---------------------------------------------------------------------------

fn flows_of(
    journal: &Journal,
    conversion: &Conversion,
    from: &str,
    to: &str,
) -> Converted<FlowReport> {
    income_statement_flows_converted(
        &journal.transactions,
        &prices(journal),
        conversion,
        &FlowOpts {
            from,
            to,
            value_in: None,
        },
        &declared(journal),
        &account_sections(journal),
        &declared_groups(journal, IS_GROUP_TAG),
    )
    .expect("flows")
}

fn dec(quantity: &str) -> Dec {
    Dec::parse(quantity, '.').expect("decimal")
}

#[test]
fn flows_in_rupees_decompose_the_statement_valued_then() {
    // hledger is --value=then,₹ --infer-market-prices: Revenues ₹450,000 (and
    // 500 POINTS, which no price reaches), Expenses ₹13,875.88.
    let journal = journal();
    let Converted { report, .. } = flows_of(
        &journal,
        &Conversion {
            show_in: in_("₹"),
            ..Conversion::default()
        },
        "2026-01-01",
        "2026-06-30",
    );
    assert_eq!(report.base, Some(c("₹")));
    assert_eq!(report.inflows.section_total, dec("450000.00"));
    assert_eq!(report.inflows.total, dec("450000.00"));
    assert_eq!(report.outflows.section_total, dec("13875.88"));
    assert_eq!(report.outflows.total, dec("13875.88"));
    assert_eq!(report.meta.unpriced, vec![c("POINTS")]);
    let card = report
        .outflows
        .nodes
        .iter()
        .find(|node| node.account.as_deref() == Some("liabilities:card"))
        .expect("the card funded the dinner and the tokens");
    assert_eq!(card.total, dec("7375.88"));
}

#[test]
fn flows_as_recorded_draw_the_most_used_commodity_and_list_the_rest() {
    let journal = journal();
    let Converted {
        report,
        commodities,
    } = flows_of(&journal, &Conversion::default(), "2026-01-01", "2026-06-30");
    // Rupees are what most statement postings are in.
    assert_eq!(report.base, Some(c("₹")));
    assert_eq!(report.outflows.total, dec("6500.00"));
    assert!(
        report.meta.unpriced.is_empty(),
        "nothing was converted, so nothing is unpriced"
    );
    assert_eq!(
        commodities.present,
        ["₹", "TOK", "POINTS", "€"]
            .iter()
            .map(|s| c(s))
            .collect::<Vec<_>>(),
        "the statement's own commodities, the others offered to draw instead"
    );
    assert_eq!(
        report.not_drawn,
        ["$", "POINTS", "TOK", "€"]
            .iter()
            .map(|s| c(s))
            .collect::<Vec<_>>(),
        "what the drawn transactions hold besides rupees is named, never dropped silently"
    );
}

#[test]
fn flows_shown_in_one_commodity_leave_nothing_undrawn() {
    let journal = journal();
    let Converted { report, .. } = flows_of(
        &journal,
        &Conversion {
            show_in: in_("₹"),
            ..Conversion::default()
        },
        "2026-01-01",
        "2026-06-30",
    );
    assert!(
        report.not_drawn.is_empty(),
        "a valued report names what it can't convert in unpriced instead"
    );
}

#[test]
fn a_one_currency_book_as_recorded_still_names_its_base() {
    // A book kept in dollars alone reads the same as recorded as in $, so the
    // statement's % change and the sheet's column headings keep their base.
    let journal = {
        let path = common::fixtures_dir().join("reports/is-sections.journal");
        let text = std::fs::read_to_string(&path).expect("readable");
        parse_journal(&text, &path.to_string_lossy()).expect("parses")
    };
    let as_recorded = Conversion::default();
    assert_eq!(
        statement_of(&journal, &as_recorded).report.base,
        Some(c("$"))
    );
    assert_eq!(
        try_sheet(&journal, &as_recorded)
            .expect("sheet")
            .report
            .base,
        Some(c("$"))
    );
    // Several commodities as recorded have no one base.
    assert_eq!(statement(&as_recorded).report.base, None);
}

#[test]
fn flows_as_recorded_on_a_one_currency_book_are_the_plain_diagrams() {
    let journal = {
        let path = common::fixtures_dir().join("reports/is-sections.journal");
        let text = std::fs::read_to_string(&path).expect("readable");
        parse_journal(&text, &path.to_string_lossy()).expect("parses")
    };
    let legacy = income_statement_flows(
        &journal.transactions,
        &journal.prices,
        &FlowOpts {
            from: "2026-01-01",
            to: "2026-12-31",
            value_in: None,
        },
        &declared(&journal),
        &account_sections(&journal),
        &declared_groups(&journal, IS_GROUP_TAG),
    )
    .expect("legacy");
    let Converted { report, .. } =
        flows_of(&journal, &Conversion::default(), "2026-01-01", "2026-12-31");
    assert_eq!(report, legacy);
}

// ---------------------------------------------------------------------------
// Accounts
// ---------------------------------------------------------------------------

fn accounts(conversion: &Conversion) -> Converted<AccountReport> {
    let journal = journal();
    let types = AccountTypes::from_declared(declared(&journal));
    account_report_converted(
        &journal.transactions,
        &prices(&journal),
        conversion,
        &AccountReportOpts {
            from: "2026-01-01",
            to: "2026-06-30",
            interval: Some(Interval::Quarterly),
            depth: 3,
            known: None,
            types: &types,
        },
    )
    .expect("accounts")
}

fn account_row(report: &AccountReport, account: &str) -> Vec<MixedAmount> {
    report
        .sections
        .iter()
        .flat_map(|section| &section.rows)
        .find(|row| row.account == account)
        .map(|row| row.values.clone())
        .unwrap_or_else(|| panic!("a row for {account}"))
}

#[test]
fn accounts_value_balances_at_each_end_and_changes_then() {
    let Converted {
        report,
        commodities,
    } = accounts(&Conversion {
        show_in: in_("₹"),
        ..Conversion::default()
    });
    // hledger bal -H -Q -X ₹ --infer-market-prices -b 2026-01-01 -e 2026-07-01
    for (account, q1, q2) in [
        ("assets:brokerage:us", "153550.00", "284750.00"),
        ("assets:brokerage:de", "31042.00", "33660.00"),
        ("assets:cash:eur", "60258.00", "61710.00"),
    ] {
        assert_eq!(
            account_row(&report, account),
            [ma(&[("₹", q1)]), ma(&[("₹", q2)])],
            "{account}"
        );
    }
    // hledger bal -Q --value=then,₹ --infer-market-prices -b 2026-01-01 -e 2026-07-01
    assert_eq!(
        account_row(&report, "expenses:ai"),
        [ma(&[("₹", "29.88")]), ma(&[("₹", "42.00")])]
    );
    assert_eq!(
        account_row(&report, "expenses:travel"),
        [ma(&[("₹", "7304.00")]), MixedAmount::new()]
    );
    assert_eq!(report.meta.unpriced, vec![c("POINTS")]);
    assert!(!report.meta.from_costs.is_empty());
    assert_eq!(commodities.present.first(), Some(&c("$")));
    assert!(commodities.show_in.contains(&c("₹")));
}

#[test]
fn accounts_narrowed_to_one_commodity_value_only_it() {
    // hledger bal -H -Q cur:AAPL -X \$ --infer-market-prices -b 2026-01-01 -e 2026-07-01:
    // 10 AAPL at $185, then at $210.
    let Converted { report, .. } = accounts(&Conversion {
        filter: only(&["AAPL"]),
        show_in: in_("$"),
        ..Conversion::default()
    });
    assert_eq!(
        account_row(&report, "assets:brokerage:us"),
        [ma(&[("$", "1850.00")]), ma(&[("$", "2100.00")])]
    );
}

/// The headline hledger commands this file's figures were read from, each
/// with lines its output must still hold (column padding aside).
const HLEDGER_FIGURES: &[(&[&str], &[&str])] = &[
    (
        &[
            "bal",
            "-X",
            "₹",
            "--infer-market-prices",
            "-e",
            "2026-07-01",
            "assets",
        ],
        &[
            "₹943,500.00  assets:bank:hdfc",
            "₹61,296.90  assets:bank:chase",
            "₹284,750.00  assets:brokerage:us",
            "₹33,660.00  assets:brokerage:de",
            "₹61,710.00  assets:cash:eur",
            "500 POINTS  assets:rewards",
            "₹1,384,916.90",
        ],
    ),
    (
        &[
            "is",
            "--value=then,₹",
            "--infer-market-prices",
            "-b",
            "2026-01-01",
            "-e",
            "2026-07-01",
        ],
        &[
            "income:salary || ₹450,000.00",
            "expenses:food || ₹6,500.00",
            "expenses:travel || ₹7,304.00",
            "expenses:ai || ₹71.88",
            "|| ₹13,875.88",
            "Net: || 500 POINTS, ₹436,124.12",
        ],
    ),
    (
        &[
            "bs",
            "-V",
            "-e",
            "2026-07-01",
            "assets:brokerage",
            "assets:cash",
        ],
        &[
            "assets:brokerage:us || $2,100.00, 5 VTI",
            "assets:brokerage:de || €360.00",
            "assets:cash:eur || $726.00",
        ],
    ),
    (
        &[
            "bal",
            "assets:brokerage:us",
            "-X",
            "$",
            "--infer-market-prices",
            "-e",
            "2026-07-01",
        ],
        &["$3,350.00  assets:brokerage:us"],
    ),
    (
        &[
            "is",
            "--value=then",
            "--infer-market-prices",
            "-e",
            "2026-07-01",
        ],
        &[
            "expenses:travel || $88.00",
            "expenses:ai || 320,000 TOK",
            "Net: || $-88.00, 500 POINTS, -320,000 TOK, ₹443,500.00",
        ],
    ),
    (
        &[
            "is",
            "expenses:ai",
            "--value=then,$",
            "--infer-market-prices",
            "-e",
            "2026-07-01",
        ],
        &["expenses:ai || $0.86"],
    ),
    (
        &[
            "bal",
            "-B",
            "-X",
            "₹",
            "--infer-market-prices",
            "-e",
            "2026-07-01",
            "assets:brokerage",
            "assets:cash",
        ],
        &[
            "₹263,500.00  assets:brokerage:us",
            "₹31,790.00  assets:brokerage:de",
            "₹60,860.00  assets:cash:eur",
        ],
    ),
];

/// Every figure quoted from [`HLEDGER_FIGURES`] is still what hledger prints.
#[test]
fn the_quoted_figures_are_still_what_hledger_prints() {
    const CHECK: &str = "LEDGELINE_HLEDGER_CONVERSION_CHECK";
    if std::env::var_os(CHECK).is_none() {
        eprintln!("skipping: set {CHECK}=1 (or run `just hledger-checks`)");
        return;
    }
    let hledger = std::env::var_os("LEDGELINE_HLEDGER").unwrap_or_else(|| "hledger".into());
    let file = common::fixtures_dir().join(FIXTURE);
    // Runs of spaces are column padding; compare with them squeezed to one.
    let squeeze = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
    for (args, figures) in HLEDGER_FIGURES {
        let mut command = std::process::Command::new(&hledger);
        command.arg("-f").arg(&file).args(*args);
        if std::env::var_os("LC_ALL").is_none() && std::env::var_os("LANG").is_none() {
            command.env("LC_ALL", "C.UTF-8");
        }
        let output = command.output().expect("hledger runs");
        assert!(
            output.status.success(),
            "hledger {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr)
        );
        let printed = String::from_utf8(output.stdout).expect("UTF-8 output");
        let lines: Vec<String> = printed.lines().map(squeeze).collect();
        for figure in *figures {
            let figure = squeeze(figure);
            assert!(
                lines.iter().any(|line| line.contains(&figure)),
                "hledger {} no longer prints {figure:?}:\n{printed}",
                args.join(" ")
            );
        }
    }
}
