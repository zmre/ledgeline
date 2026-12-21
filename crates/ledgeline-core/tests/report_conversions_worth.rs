//! Net worth and the statement of cash flows under the Commodities choices,
//! against hledger 2 ground truth on `fixtures/conversions/multi-currency.journal`
//! and `fixtures/sample.journal`.
//!
//! Every expected figure was read off `hledger` 2.0.99, never off our own
//! output, and the command that produced it is quoted beside it (with
//! `-f fixtures/conversions/multi-currency.journal` unless it says otherwise).
//! hledger's `-e` is exclusive, so its `-e 2026-07-01` is our inclusive
//! `2026-06-30`.
//!
//! `LEDGELINE_HLEDGER_CONVERSION_CHECK=1` (set by `just hledger-checks`)
//! re-runs the headline commands and checks the quoted figures are still what
//! hledger prints.

mod common;

use std::collections::BTreeMap;

use ledgeline_core::model::Commodity;
use ledgeline_core::reports::{
    AccountType, CashFlowStatement, CfOpts, CfSectionKind, CfTags, CommodityFilter, Conversion,
    Converted, FromCost, Interval, MixedAmount, NetWorthOpts, PeriodReport, ReportError,
    ReportPrices, ShowIn, account_decls, cash_flow_statement, cash_flow_statement_converted,
    declared_types, net_worth_converted,
};
use ledgeline_core::{Dec, Journal, parse_journal};

const FIXTURE: &str = "conversions/multi-currency.journal";

fn load(name: &str) -> Journal {
    let path = common::fixtures_dir().join(name);
    let text = std::fs::read_to_string(&path).expect("fixture readable");
    parse_journal(&text, &path.to_string_lossy()).expect("fixture parses")
}

fn journal() -> Journal {
    load(FIXTURE)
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

fn market() -> Conversion {
    Conversion {
        show_in: ShowIn::Market,
        ..Conversion::default()
    }
}

fn in_(symbol: &str) -> Conversion {
    Conversion {
        show_in: ShowIn::In(c(symbol)),
        ..Conversion::default()
    }
}

// ---------------------------------------------------------------------------
// Net worth
// ---------------------------------------------------------------------------

fn worth_of(
    journal: &Journal,
    conversion: &Conversion,
    interval: Interval,
    count: usize,
) -> Result<Converted<PeriodReport>, ReportError> {
    net_worth_converted(
        &journal.transactions,
        &prices(journal),
        conversion,
        &NetWorthOpts {
            end: "2026-06-30",
            interval,
            count,
            depth: 3,
            value_in: None,
            declared: &declared(journal),
        },
    )
}

/// Net worth at 2026-06-30, one yearly column, rows at depth 3.
fn worth(conversion: &Conversion) -> Converted<PeriodReport> {
    worth_of(&journal(), conversion, Interval::Yearly, 1).expect("net worth")
}

fn row(report: &PeriodReport, account: &str) -> MixedAmount {
    report
        .rows
        .iter()
        .find(|row| row.account == account)
        .map(|row| row.values.last().cloned().unwrap_or_default())
        .unwrap_or_default()
}

fn has_row(report: &PeriodReport, account: &str) -> bool {
    report.rows.iter().any(|row| row.account == account)
}

#[test]
fn market_value_reads_each_commodity_in_its_own_price() {
    // hledger bal type:AL -V --infer-market-prices -e 2026-07-01
    //   ₹943,500.00 hdfc, ₹61,296.90 chase, $2,100.00 + 5 VTI brokerage:us,
    //   €360.00 brokerage:de, $726.00 cash:eur, 500 POINTS rewards.
    // VTI has a cost but no `P` line, in a journal with `P` lines, so -V
    // leaves it a share count; market value reads its purchase price, as
    // hledger bal assets:brokerage:us assets:cash:eur -X $ --infer-market-prices -e 2026-07-01
    //   $3,350.00 brokerage:us, $726.00 cash:eur, $4,076.00 in all
    // POINTS have neither, so net worth leaves them out, and a row holding
    // nothing else (rewards) is not shown.
    let Converted {
        report,
        commodities,
    } = worth(&market());
    assert_eq!(row(&report, "assets:bank:hdfc"), ma(&[("₹", "943500")]));
    assert_eq!(row(&report, "assets:bank:chase"), ma(&[("₹", "61296.90")]));
    assert_eq!(row(&report, "assets:brokerage:us"), ma(&[("$", "3350")]));
    assert_eq!(row(&report, "assets:brokerage:de"), ma(&[("€", "360")]));
    assert_eq!(row(&report, "assets:cash:eur"), ma(&[("$", "726")]));
    assert!(!has_row(&report, "assets:rewards"));
    assert_eq!(
        report.totals,
        [ma(&[("₹", "1004796.90"), ("$", "4076"), ("€", "360")])]
    );
    let meta = report.meta.expect("meta");
    assert_eq!(meta.unpriced, [c("POINTS")]);
    assert_eq!(
        meta.from_costs,
        [FromCost {
            commodity: c("VTI"),
            target: c("$"),
            date: "2026-05-01".to_string(),
            price: Dec::parse("250.00", '.').expect("decimal"),
        }]
    );
    assert!(commodities.present.contains(&c("POINTS")));
    for target in ["₹", "$", "€"] {
        assert!(commodities.show_in.contains(&c(target)), "{target}");
    }
}

/// `meta` covers every column on the screen, not the latest alone.
#[test]
fn meta_names_what_any_column_leaves_out_and_every_cost_it_priced_from() {
    // hledger bal type:AL -M -H -V --infer-market-prices -b 2026-01-01 -e 2026-07-01
    //   brokerage:de: 0, 0, 2 SAP, 2 SAP, 2 SAP, €360.00
    //   cash:eur: 0, $1,090.00, $726.00, $726.00, $726.00, $726.00
    // SAP's one `P` line is dated 2026-06-30, so from March to May market
    // value reads its purchase price, as
    // hledger bal assets:brokerage:de -M -H -X € --infer-market-prices -b 2026-01-01 -e 2026-07-01
    //   0, 0, €340.00, €340.00, €340.00, €360.00
    // The euros are valued from the 2026-02-10 and 2026-03-05 conversions
    // until the euro's 2026-06-30 `P` line, and VTI from its purchase.
    let Converted { report, .. } =
        worth_of(&journal(), &market(), Interval::Monthly, 6).expect("net worth");
    let de = report
        .rows
        .iter()
        .find(|row| row.account == "assets:brokerage:de")
        .expect("valued, so shown");
    assert_eq!(
        de.values,
        [
            MixedAmount::new(),
            MixedAmount::new(),
            ma(&[("€", "340")]),
            ma(&[("€", "340")]),
            ma(&[("€", "340")]),
            ma(&[("€", "360")])
        ]
    );
    let meta = report.meta.expect("meta");
    assert_eq!(meta.unpriced, [c("POINTS")]);
    let dates: Vec<(&str, &str, &str)> = meta
        .from_costs
        .iter()
        .map(|cost| {
            (
                cost.commodity.0.as_str(),
                cost.target.0.as_str(),
                cost.date.as_str(),
            )
        })
        .collect();
    assert_eq!(
        dates,
        [
            ("SAP", "€", "2026-03-01"),
            ("VTI", "$", "2026-05-01"),
            ("€", "$", "2026-02-10"),
            ("€", "$", "2026-03-05")
        ]
    );
}

#[test]
fn shown_in_rupees_matches_hledger_x_and_leaves_points_out() {
    // hledger bal type:AL -M -H --value=end,₹ --infer-market-prices
    //   -b 2026-01-01 -e 2026-07-01
    //   ₹1,065,000.00  ₹1,215,000.00  ₹1,351,996.12
    //   500 POINTS, ₹1,356,875.76  500 POINTS, ₹1,356,875.76
    //   500 POINTS, ₹1,384,916.90
    let Converted { report, .. } =
        worth_of(&journal(), &in_("₹"), Interval::Monthly, 6).expect("net worth");
    let rupees = |text: &str| ma(&[("₹", text)]);
    assert_eq!(
        report.totals,
        [
            rupees("1065000"),
            rupees("1215000"),
            rupees("1351996.12"),
            rupees("1356875.76"),
            rupees("1356875.76"),
            rupees("1384916.90"),
        ]
    );
    // The same column's rows: hledger bal type:AL -X ₹ --infer-market-prices -e 2026-07-01
    assert_eq!(row(&report, "assets:brokerage:us"), rupees("284750"));
    assert_eq!(row(&report, "assets:brokerage:de"), rupees("33660"));
    assert_eq!(row(&report, "assets:cash:eur"), rupees("61710"));
    assert_eq!(report.meta.expect("meta").unpriced, [c("POINTS")]);
}

#[test]
fn a_month_before_a_price_is_valued_from_the_purchase() {
    // At 2026-02-28 the euro's latest price is the 2026-02-10 purchase's:
    // hledger bal assets:cash:eur -X $ --infer-market-prices -e 2026-03-01
    //   $1,090.00
    let Converted { report, .. } =
        worth_of(&journal(), &market(), Interval::Monthly, 6).expect("net worth");
    let eur = report
        .rows
        .iter()
        .find(|row| row.account == "assets:cash:eur")
        .expect("row");
    assert_eq!(eur.values[1], ma(&[("$", "1090")]));
}

#[test]
fn at_cost_matches_hledger_b_and_keeps_each_currency() {
    // hledger bal type:AL -B -e 2026-07-01
    //   ₹943,500.00 hdfc, $721.14 chase, $3,100.00 brokerage:us,
    //   €340.00 brokerage:de, $1,090.00 + €-340.00 cash:eur, 500 POINTS rewards
    //   total $4,911.14, ₹943,500.00 (and 500 POINTS, left out here)
    let Converted { report, .. } = worth(&Conversion {
        at_cost: true,
        ..market()
    });
    assert_eq!(row(&report, "assets:bank:chase"), ma(&[("$", "721.14")]));
    assert_eq!(row(&report, "assets:brokerage:us"), ma(&[("$", "3100")]));
    assert_eq!(row(&report, "assets:brokerage:de"), ma(&[("€", "340")]));
    assert_eq!(
        row(&report, "assets:cash:eur"),
        ma(&[("$", "1090"), ("€", "-340")])
    );
    assert_eq!(report.totals, [ma(&[("$", "4911.14"), ("₹", "943500")])]);
    assert_eq!(report.meta.expect("meta").unpriced, [c("POINTS")]);
}

#[test]
fn at_cost_in_rupees_matches_hledger_b_x() {
    // hledger bal type:AL -B -X ₹ --infer-market-prices -e 2026-07-01
    //   ₹1,360,946.90 (and 500 POINTS, left out here)
    let Converted { report, .. } = worth(&Conversion {
        at_cost: true,
        ..in_("₹")
    });
    assert_eq!(report.totals, [ma(&[("₹", "1360946.90")])]);
}

#[test]
fn the_filter_reads_each_amounts_own_commodity_first() {
    // hledger bal type:AL cur:\$ -V -e 2026-07-01
    //   ₹61,296.90  assets:bank:chase
    let Converted { report, .. } = worth(&Conversion {
        filter: CommodityFilter::Only([c("$")].into()),
        ..market()
    });
    assert_eq!(report.totals, [ma(&[("₹", "61296.90")])]);
    assert!(report.meta.expect("meta").unpriced.is_empty());
}

#[test]
fn a_target_nothing_converts_into_is_refused() {
    let err = worth_of(&journal(), &in_("GBP"), Interval::Yearly, 1).expect_err("refused");
    assert!(matches!(err, ReportError::Unconvertible(target) if target == c("GBP")));
}

/// Market value on the sample values everything in dollars: the gifted GLD
/// from the dollars its gift was written against, read backwards, the TSLA
/// short from its sale, and the NVDA held over 2025's year end from its
/// purchase. hledger's `-V` leaves those three as share counts; `-X $` reads
/// the same prices, so it is the oracle here.
#[test]
fn market_value_on_the_sample_reads_purchase_prices_where_there_is_no_p_line() {
    // hledger -f fixtures/sample.journal bal type:AL -V --infer-market-prices -e 2026-07-01
    //   $212,301.22, 5.0 GLD, -2.0 TSLA
    // hledger -f fixtures/sample.journal bal type:AL -X $ --infer-market-prices -e 2026-07-01 -c '$1,000.0000'
    //   $212,671.2250
    // hledger -f fixtures/sample.journal bal assets:broker:taxable:nvda -Y -H -X $ --infer-market-prices -b 2022-01-01 -e 2026-07-01
    //   0  0  0  $2,283.00  0
    let sample = load("sample.journal");
    let Converted { report, .. } =
        worth_of(&sample, &market(), Interval::Yearly, 5).expect("net worth");
    assert_eq!(
        report.totals.last().expect("a column"),
        &ma(&[("$", "212671.2250")])
    );
    let meta = report.meta.expect("meta");
    assert!(meta.unpriced.is_empty(), "{:?}", meta.unpriced);
    for (commodity, date) in [
        ("GLD", "2025-08-20"),
        ("TSLA", "2026-06-22"),
        ("NVDA", "2025-11-05"),
    ] {
        assert!(
            meta.from_costs
                .iter()
                .any(|cost| cost.commodity == c(commodity) && cost.date == date),
            "{commodity} {date} in {:?}",
            meta.from_costs
        );
    }
}

/// A cost written on the other leg (`$-1,000.00 @ 0.005 GLD`) prices the
/// dollars in GLD. Market value reads it backwards for the GLD, as `-X $`
/// does, and names it the way it read it: GLD in $, at $200.
#[test]
fn a_cost_on_the_other_leg_values_the_gift_backwards() {
    // hledger -f fixtures/sample.journal bal assets:broker -V --infer-market-prices -e 2026-07-01
    //   $6,609.75 cash, $5,269.88 aapl, $5,282.75 vti, 5.0 GLD gld, -2.0 TSLA tsla
    // hledger -f fixtures/sample.journal bal assets:broker -X $ --infer-market-prices -e 2026-07-01
    //   $1,000.00 gld, $-630.00 tsla, $17,532.38 in all (with -c '$1,000.0000': $17,532.3750)
    let sample = load("sample.journal");
    let deep = |conversion: &Conversion| {
        net_worth_converted(
            &sample.transactions,
            &prices(&sample),
            conversion,
            &NetWorthOpts {
                end: "2026-06-30",
                interval: Interval::Yearly,
                count: 1,
                depth: 5,
                value_in: None,
                declared: &declared(&sample),
            },
        )
        .expect("net worth")
        .report
    };
    for (label, report) in [("market", deep(&market())), ("in $", deep(&in_("$")))] {
        assert_eq!(
            row(&report, "assets:broker:taxable:gld"),
            ma(&[("$", "1000")]),
            "{label}"
        );
        assert_eq!(
            row(&report, "assets:broker:taxable:tsla"),
            ma(&[("$", "-630")]),
            "{label}"
        );
        assert_eq!(
            row(&report, "assets:broker:taxable"),
            ma(&[("$", "17532.375")]),
            "{label}"
        );
        let from_costs = report.meta.expect("meta").from_costs;
        for expected in [
            FromCost {
                commodity: c("GLD"),
                target: c("$"),
                date: "2025-08-20".to_string(),
                price: Dec::parse("200", '.').expect("decimal"),
            },
            FromCost {
                commodity: c("TSLA"),
                target: c("$"),
                date: "2026-06-22".to_string(),
                price: Dec::parse("315.00", '.').expect("decimal"),
            },
        ] {
            assert!(
                from_costs.contains(&expected),
                "{label}: {expected:?} in {from_costs:?}"
            );
        }
    }
}

/// Money is never valued in something that isn't money. With no `P` line at
/// all, hledger's `-V --infer-market-prices` reads `$-1,000.00 @ 0.005 GLD`
/// as a price of the dollars and shows them in GLD; market value keeps the
/// dollars and values the GLD from them.
#[test]
fn money_is_never_valued_in_what_is_not_money() {
    // hledger -f <this book> bal type:AL -V --infer-market-prices -e 2026-07-01
    //   $1,000.00 aapl, -5 GLD cash, 5 GLD gld
    // hledger -f <this book> bal type:AL -X $ --infer-market-prices -e 2026-07-01
    //   $1,000.00 aapl, $-1,000.00 cash, $1,000.00 gld, $1,000.00 in all
    let text = "\
account assets:cash   ; type: C
account assets:aapl   ; type: A
account assets:gld    ; type: A
account equity:gift   ; type: E

2026-01-01 buy
    assets:aapl    10 AAPL @ $100
    assets:cash

2026-01-02 gift
    assets:gld     5 GLD
    equity:gift    $-1,000.00 @ 0.005 GLD
";
    let book = parse_journal(text, "inline.journal").expect("parses");
    let Converted { report, .. } =
        worth_of(&book, &market(), Interval::Yearly, 1).expect("net worth");
    assert_eq!(row(&report, "assets:aapl"), ma(&[("$", "1000")]));
    assert_eq!(row(&report, "assets:cash"), ma(&[("$", "-1000")]));
    assert_eq!(row(&report, "assets:gld"), ma(&[("$", "1000")]));
    assert_eq!(report.totals, [ma(&[("$", "1000")])]);
    assert!(report.meta.expect("meta").unpriced.is_empty());
}

/// Shares bought with dollars, then half of them swapped for another share:
/// the swap's cost (`-10 AAPL @@ 5 GOOG`) prices AAPL in GOOG.
const SWAP: &str = "conversions/share-swap.journal";

/// Every commodity any row or total of `report` holds.
fn shown_commodities(report: &PeriodReport) -> Vec<String> {
    report
        .rows
        .iter()
        .flat_map(|row| &row.values)
        .chain(&report.totals)
        .flat_map(|figure| figure.iter().map(|(commodity, _)| commodity.0.clone()))
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect()
}

/// The two prices the swap book's market value takes from costs: the AAPL's
/// purchase, and the swap read the GOOG's way round (10 AAPL for 5 GOOG).
fn swap_costs() -> [FromCost; 2] {
    [
        FromCost {
            commodity: c("AAPL"),
            target: c("$"),
            date: "2026-01-10".to_string(),
            price: Dec::parse("185.00", '.').expect("decimal"),
        },
        FromCost {
            commodity: c("GOOG"),
            target: c("AAPL"),
            date: "2026-02-15".to_string(),
            price: Dec::parse("2", '.').expect("decimal"),
        },
    ]
}

/// Net worth never values a share in another share. hledger's `-V` reads the
/// swap's price and shows the AAPL in GOOG; market value takes the AAPL's own
/// latest price in money, its purchase. The GOOG has a cost, the 10 AAPL it
/// was swapped for, and the AAPL is worth dollars, so the GOOG is valued back
/// through it, as `-X $` values it: nothing is left out.
#[test]
fn a_share_swapped_for_another_is_valued_in_money_never_in_shares() {
    // hledger -f fixtures/conversions/share-swap.journal bal type:AL -V --infer-market-prices -e 2026-07-01
    //   $6,300.00 bank, 10 GOOG broker
    // hledger -f fixtures/conversions/share-swap.journal bal type:AL -X $ --infer-market-prices -e 2026-07-01
    //   $6,300.00 bank, $3,700.00 broker (the AAPL at its $185.00 purchase,
    //   the GOOG read back through the AAPL it cost), $10,000.00 in all
    let book = load(SWAP);
    let Converted { report, .. } =
        worth_of(&book, &market(), Interval::Yearly, 1).expect("net worth");
    assert_eq!(row(&report, "assets:bank"), ma(&[("$", "6300")]));
    assert_eq!(row(&report, "assets:broker"), ma(&[("$", "3700")]));
    assert_eq!(report.totals, [ma(&[("$", "10000")])]);
    assert_eq!(shown_commodities(&report), ["$"]);
    let meta = report.meta.expect("meta");
    assert!(meta.unpriced.is_empty(), "{:?}", meta.unpriced);
    assert_eq!(meta.from_costs, swap_costs());
}

/// Swapped and partly swapped back, each share is priced in the other. The
/// rule follows each price at most once, so the chain ends, and both shares
/// are valued in dollars as `-X $` values them.
#[test]
fn shares_swapped_back_and_forth_are_still_valued_in_money() {
    // hledger -f <share-swap.journal + 2026-03-10 -2 GOOG @@ 4 AAPL / 4 AAPL> bal type:AL -X $ --infer-market-prices -e 2026-07-01
    //   $6,300.00 bank, $3,700.00 broker, $10,000.00 in all
    let path = common::fixtures_dir().join(SWAP);
    let text = std::fs::read_to_string(path).expect("fixture readable")
        + "\n2026-03-10 swap back\n    assets:broker     -2 GOOG @@ 4 AAPL\n    assets:broker     4 AAPL\n";
    let book = parse_journal(&text, "swap.journal").expect("parses");
    let Converted { report, .. } =
        worth_of(&book, &market(), Interval::Yearly, 1).expect("net worth");
    assert_eq!(row(&report, "assets:broker"), ma(&[("$", "3700")]));
    assert_eq!(report.totals, [ma(&[("$", "10000")])]);
    assert_eq!(shown_commodities(&report), ["$"]);
    assert!(report.meta.expect("meta").unpriced.is_empty());
}

/// Once the GOOG has a dollar price, the AAPL's latest price (the swap's, in
/// GOOG) leads to dollars, and the AAPL is valued in them by `-X`'s route:
/// its own purchase price.
#[test]
fn a_share_priced_in_a_priced_share_is_valued_in_that_shares_money() {
    // hledger -f <share-swap.journal + P 2026-03-01 GOOG $400.00> bal type:AL -X $ --infer-market-prices -e 2026-07-01
    //   $6,300.00 bank, $3,850.00 broker
    let path = common::fixtures_dir().join(SWAP);
    let text =
        std::fs::read_to_string(path).expect("fixture readable") + "\nP 2026-03-01 GOOG $400.00\n";
    let book = parse_journal(&text, "swap.journal").expect("parses");
    let Converted { report, .. } =
        worth_of(&book, &market(), Interval::Yearly, 1).expect("net worth");
    assert_eq!(row(&report, "assets:broker"), ma(&[("$", "3850")]));
    assert_eq!(report.totals, [ma(&[("$", "10150")])]);
    assert!(report.meta.expect("meta").unpriced.is_empty());
}

/// A share whose only price is in another share takes that share's money
/// through it, as `-X $` does, where `-V` stops at the other share.
#[test]
fn a_share_priced_only_in_another_share_reaches_money_through_it() {
    // hledger -f <this book> bal type:AL -V --infer-market-prices -e 2026-07-01
    //   $10,000.00 bank, 10.0 GOOG broker
    // hledger -f <this book> bal type:AL -X $ --infer-market-prices -e 2026-07-01
    //   $10,000.00 bank, $4,000.00 broker, $14,000.00 in all
    let text = "\
account assets:bank    ; type: C
account assets:broker  ; type: A
account equity:opening ; type: E

P 2026-03-01 AAPL 0.5 GOOG
P 2026-03-01 GOOG $400.00

2026-01-02 opening
    assets:bank       $10,000.00
    assets:broker     20 AAPL
    equity:opening
";
    let book = parse_journal(text, "inline.journal").expect("parses");
    let Converted { report, .. } =
        worth_of(&book, &market(), Interval::Yearly, 1).expect("net worth");
    assert_eq!(row(&report, "assets:broker"), ma(&[("$", "4000")]));
    assert_eq!(report.totals, [ma(&[("$", "14000")])]);
    let meta = report.meta.expect("meta");
    assert!(meta.unpriced.is_empty());
    assert!(meta.from_costs.is_empty(), "two P prices, no cost");
}

/// Before any `P` line is in effect, hledger's -V values each commodity by
/// the price its own cost implies.
#[test]
fn a_book_priced_only_by_its_purchases_is_valued_from_them() {
    // hledger -f fixtures/conversions/costs-only.journal bal type:AL -V --infer-market-prices -e 2026-07-01
    //   $6,060.00 bank, $3,000.00 broker, $1,090.00 cash:eur, 500 POINTS rewards
    //   $10,150.00 and 500 POINTS in all
    let book = load("conversions/costs-only.journal");
    let Converted { report, .. } =
        worth_of(&book, &market(), Interval::Yearly, 1).expect("net worth");
    assert_eq!(row(&report, "assets:bank"), ma(&[("$", "6060")]));
    assert_eq!(row(&report, "assets:broker"), ma(&[("$", "3000")]));
    assert_eq!(row(&report, "assets:cash:eur"), ma(&[("$", "1090")]));
    assert!(!has_row(&report, "assets:rewards"));
    assert_eq!(report.totals, [ma(&[("$", "10150")])]);
    let meta = report.meta.expect("meta");
    assert_eq!(meta.unpriced, [c("POINTS")]);
    let priced: Vec<(&str, &str, &str)> = meta
        .from_costs
        .iter()
        .map(|cost| {
            (
                cost.commodity.0.as_str(),
                cost.target.0.as_str(),
                cost.date.as_str(),
            )
        })
        .collect();
    assert_eq!(
        priced,
        [("AAPL", "$", "2026-04-15"), ("€", "$", "2026-02-10")]
    );
}

/// A book with no prices at all has nothing to value against, so it reads
/// exactly as written.
#[test]
fn a_book_without_prices_reads_as_recorded() {
    let text = "\
2026-01-05 Opening
    assets:bank      $100.00
    equity:opening

2026-01-06 Run
    assets:km        5 KM
    equity:opening
";
    let book = parse_journal(text, "inline.journal").expect("parses");
    let Converted { report, .. } =
        worth_of(&book, &market(), Interval::Yearly, 1).expect("net worth");
    assert_eq!(report.totals, [ma(&[("$", "100.00"), ("KM", "5")])]);
    assert!(report.meta.expect("meta").unpriced.is_empty());
}

// ---------------------------------------------------------------------------
// Statement of cash flows
// ---------------------------------------------------------------------------

fn cf_opts(interval: Option<Interval>) -> CfOpts<'static> {
    CfOpts {
        from: "2026-01-01",
        to: "2026-06-30",
        interval,
        depth: 3,
    }
}

fn statement(
    journal: &Journal,
    conversion: &Conversion,
    interval: Option<Interval>,
) -> Converted<CashFlowStatement> {
    cash_flow_statement_converted(
        &journal.transactions,
        &prices(journal),
        conversion,
        &cf_opts(interval),
        &CfTags::from_journal(journal),
    )
    .expect("statement")
}

/// One activity line's Total, by its account.
fn line(report: &CashFlowStatement, kind: CfSectionKind, account: &str) -> MixedAmount {
    report
        .sections
        .iter()
        .filter(|section| section.kind == kind)
        .flat_map(|section| &section.lines)
        .find(|line| line.name == account)
        .map(|line| line.total.total.clone())
        .unwrap_or_default()
}

#[test]
fn as_recorded_is_the_statement_it_always_was() {
    for name in [FIXTURE, "sample.journal"] {
        let journal = load(name);
        for interval in [None, Some(Interval::Monthly)] {
            let before = cash_flow_statement(
                &journal.transactions,
                &cf_opts(interval),
                &CfTags::from_journal(&journal),
            )
            .expect("statement");
            let Converted { report, .. } = statement(&journal, &Conversion::default(), interval);
            assert_eq!(report, before, "{name} {interval:?}");
        }
    }
}

#[test]
fn shown_in_rupees_values_flows_then_and_balances_at_their_dates() {
    let Converted { report, .. } = statement(&journal(), &in_("₹"), None);
    // hledger is --value=then,₹ --infer-market-prices -b 2026-01-01 -e 2026-07-01
    //   Net: 500 POINTS, ₹436,124.12
    assert_eq!(
        report.net_income.total,
        ma(&[("₹", "436124.12"), ("POINTS", "500")])
    );
    // hledger bal assets:brokerage assets:rewards equity liabilities -B
    //   --value=then,₹ --infer-market-prices -e 2026-07-01
    //   ₹258,550.00 brokerage:us, ₹30,759.80 brokerage:de, 500 POINTS rewards,
    //   ₹-915,000.00 equity:opening, ₹88.36 liabilities:card
    // Each line is the negated change.
    let investing = |account| line(&report, CfSectionKind::Investing, account);
    assert_eq!(investing("assets:brokerage:us"), ma(&[("₹", "-258550")]));
    assert_eq!(investing("assets:brokerage:de"), ma(&[("₹", "-30759.80")]));
    assert_eq!(investing("assets:rewards"), ma(&[("POINTS", "-500")]));
    assert_eq!(
        line(&report, CfSectionKind::Financing, "equity:opening"),
        ma(&[("₹", "915000")])
    );
    assert_eq!(
        line(&report, CfSectionKind::Operating, "liabilities:card"),
        ma(&[("₹", "-88.36")])
    );
    // hledger bal type:C -X ₹ --infer-market-prices -e 2026-07-01
    //   ₹1,066,506.90
    assert_eq!(report.ending_cash.total, ma(&[("₹", "1066506.90")]));
    assert!(report.beginning_cash.total.is_zero());
    // The cash postings at cost, valued then:
    // hledger bal type:C -B --value=then,₹ --infer-market-prices -e 2026-07-01
    //   ₹1,061,725.96
    // so rates moved the cash held by ₹1,066,506.90 − ₹1,061,725.96.
    assert_eq!(report.exchange.total, ma(&[("₹", "4780.94")]));
    assert_eq!(report.net_change.total, report.ending_cash.total);
    assert!(report.reconciles);
    assert_eq!(report.base, Some(c("₹")));
    assert!(report.meta.unpriced.contains(&c("POINTS")));
}

#[test]
fn monthly_columns_in_rupees_reconcile_and_chain() {
    let Converted { report, .. } = statement(&journal(), &in_("₹"), Some(Interval::Monthly));
    assert!(report.reconciles);
    // Each month opens on the cash the month before closed on.
    for column in 1..report.buckets.len() {
        assert_eq!(
            report.beginning_cash.values[column],
            report.ending_cash.values[column - 1],
            "column {column}"
        );
    }
    // hledger bal type:C -X ₹ --infer-market-prices -e 2026-07-01
    assert_eq!(
        report.ending_cash.values.last().expect("a column"),
        &ma(&[("₹", "1066506.90")])
    );
}

/// Every line but cash is at cost already, so At cost is offered only when a
/// cash posting has a cost: the fixture's euros bought `@@ $1,090.00` do,
/// and a book whose costs are all on shares and expenses doesn't.
#[test]
fn at_cost_is_offered_only_when_cash_has_a_cost() {
    assert!(
        statement(&journal(), &Conversion::default(), None)
            .commodities
            .has_costs
    );
    let text = "\
account assets:bank        ; type: C
account assets:broker      ; type: A
account liabilities:card   ; type: L
account expenses:travel    ; type: X
account equity:opening     ; type: E

2026-01-02 Opening
    assets:bank      $5,000.00
    equity:opening

2026-01-15 Buy Apple
    assets:broker    10 AAPL @ $185.00
    assets:bank

2026-03-05 Dinner in Paris
    expenses:travel  €80.00 @@ $88.00
    liabilities:card
";
    let book = parse_journal(text, "inline.journal").expect("parses");
    let Converted { commodities, .. } = statement(&book, &Conversion::default(), None);
    assert!(
        commodities.present.contains(&c("€")),
        "{:?}",
        commodities.present
    );
    assert!(!commodities.has_costs);
}

#[test]
fn at_cost_takes_the_cash_at_cost_too() {
    // hledger bal type:C -B -e 2026-07-01
    //   ₹943,500.00 hdfc, $721.14 chase, $1,090.00 + €-340.00 cash:eur
    let Converted { report, .. } = statement(
        &journal(),
        &Conversion {
            at_cost: true,
            ..Conversion::default()
        },
        None,
    );
    assert_eq!(
        report.ending_cash.total,
        ma(&[("₹", "943500"), ("$", "1811.14"), ("€", "-340")])
    );
    assert!(report.exchange.total.is_zero());
    assert!(report.reconciles);
}

#[test]
fn a_filter_that_hides_one_side_says_it_does_not_reconcile() {
    // Euros alone: the dollars that bought them are left out, so the cash
    // balances move by more than the activities explain.
    let Converted { report, .. } = statement(
        &journal(),
        &Conversion {
            filter: CommodityFilter::Only([c("€")].into()),
            ..Conversion::default()
        },
        None,
    );
    assert!(!report.reconciles);
}

#[test]
fn a_target_nothing_on_the_statement_converts_into_is_refused() {
    let journal = journal();
    let err = cash_flow_statement_converted(
        &journal.transactions,
        &prices(&journal),
        &in_("GBP"),
        &cf_opts(None),
        &CfTags::from_journal(&journal),
    )
    .expect_err("refused");
    assert!(matches!(err, ReportError::Unconvertible(target) if target == c("GBP")));
}

// ---------------------------------------------------------------------------
// hledger still prints what is quoted
// ---------------------------------------------------------------------------

/// The headline hledger commands this file's figures were read from, each
/// with lines its output must still hold (column padding aside).
const HLEDGER_FIGURES: &[(&[&str], &[&str])] = &[
    (
        &["bal", "type:AL", "-V", "-e", "2026-07-01"],
        &[
            "₹943,500.00  assets:bank:hdfc",
            "₹61,296.90  assets:bank:chase",
            "€360.00  assets:brokerage:de",
            "$726.00  assets:cash:eur",
            "500 POINTS  assets:rewards",
        ],
    ),
    (
        &[
            "bal",
            "type:AL",
            "-V",
            "--infer-market-prices",
            "-e",
            "2026-07-01",
        ],
        &["5 VTI  assets:brokerage:us", "500 POINTS  assets:rewards"],
    ),
    (
        &[
            "bal",
            "assets:brokerage:de",
            "-V",
            "--infer-market-prices",
            "-e",
            "2026-06-01",
        ],
        &["2 SAP  assets:brokerage:de"],
    ),
    (
        &[
            "bal",
            "assets:brokerage:us",
            "assets:cash:eur",
            "-X",
            "$",
            "--infer-market-prices",
            "-e",
            "2026-07-01",
        ],
        &[
            "$3,350.00  assets:brokerage:us",
            "$726.00  assets:cash:eur",
            "$4,076.00",
        ],
    ),
    (
        &[
            "bal",
            "assets:brokerage:de",
            "-M",
            "-H",
            "-X",
            "€",
            "--infer-market-prices",
            "-b",
            "2026-01-01",
            "-e",
            "2026-07-01",
        ],
        &["assets:brokerage:de || 0 0 €340.00 €340.00 €340.00 €360.00"],
    ),
    (
        &["bal", "type:AL", "-B", "-e", "2026-07-01"],
        &[
            "$721.14  assets:bank:chase",
            "$3,100.00  assets:brokerage:us",
            "€340.00  assets:brokerage:de",
            "$4,911.14",
        ],
    ),
    (
        &[
            "bal",
            "type:AL",
            "-B",
            "-X",
            "₹",
            "--infer-market-prices",
            "-e",
            "2026-07-01",
        ],
        &["₹1,360,946.90"],
    ),
    (
        &[
            "bal",
            "type:C",
            "-X",
            "₹",
            "--infer-market-prices",
            "-e",
            "2026-07-01",
        ],
        &["₹1,066,506.90"],
    ),
    (
        &[
            "bal",
            "type:C",
            "-B",
            "--value=then,₹",
            "--infer-market-prices",
            "-e",
            "2026-07-01",
        ],
        &["₹1,061,725.96"],
    ),
    (
        &[
            "bal",
            "assets:brokerage",
            "equity",
            "liabilities",
            "-B",
            "--value=then,₹",
            "--infer-market-prices",
            "-e",
            "2026-07-01",
        ],
        &[
            "₹258,550.00  assets:brokerage:us",
            "₹30,759.80  assets:brokerage:de",
            "₹-915,000.00  equity:opening",
            "₹88.36  liabilities:card",
        ],
    ),
];

/// The figures quoted from hledger on `fixtures/sample.journal`.
const HLEDGER_SAMPLE_FIGURES: &[(&[&str], &[&str])] = &[
    (
        &[
            "bal",
            "type:AL",
            "-V",
            "--infer-market-prices",
            "-e",
            "2026-07-01",
        ],
        &["$212,301.22", "5.0 GLD", "-2.0 TSLA"],
    ),
    (
        &[
            "bal",
            "type:AL",
            "-X",
            "$",
            "--infer-market-prices",
            "-e",
            "2026-07-01",
            "-c",
            "$1,000.0000",
        ],
        &["$212,671.2250"],
    ),
    (
        &[
            "bal",
            "assets:broker:taxable:nvda",
            "-Y",
            "-H",
            "-X",
            "$",
            "--infer-market-prices",
            "-b",
            "2022-01-01",
            "-e",
            "2026-07-01",
        ],
        &["assets:broker:taxable:nvda || 0 0 0 $2,283.00 0"],
    ),
    (
        &[
            "bal",
            "assets:broker",
            "-X",
            "$",
            "--infer-market-prices",
            "-e",
            "2026-07-01",
        ],
        &[
            "$1,000.00  assets:broker:taxable:gld",
            "$-630.00  assets:broker:taxable:tsla",
            "$17,532.38",
        ],
    ),
];

/// The figures quoted from hledger on `fixtures/conversions/costs-only.journal`.
const HLEDGER_COSTS_ONLY_FIGURES: &[(&[&str], &[&str])] = &[(
    &[
        "bal",
        "type:AL",
        "-V",
        "--infer-market-prices",
        "-e",
        "2026-07-01",
    ],
    &[
        "$6,060.00  assets:bank",
        "$3,000.00  assets:broker",
        "$1,090.00  assets:cash:eur",
        "500 POINTS  assets:rewards",
        "$10,150.00",
    ],
)];

/// The figures quoted from hledger on `fixtures/conversions/share-swap.journal`:
/// `-V` values the AAPL in GOOG, which market value never does; `-X $` is
/// the figure market value matches.
const HLEDGER_SWAP_FIGURES: &[(&[&str], &[&str])] = &[
    (
        &[
            "bal",
            "type:AL",
            "-V",
            "--infer-market-prices",
            "-e",
            "2026-07-01",
        ],
        &["$6,300.00  assets:bank", "10 GOOG  assets:broker"],
    ),
    (
        &[
            "bal",
            "type:AL",
            "-X",
            "$",
            "--infer-market-prices",
            "-e",
            "2026-07-01",
        ],
        &[
            "$6,300.00  assets:bank",
            "$3,700.00  assets:broker",
            "$10,000.00",
        ],
    ),
];

/// Every figure quoted from [`HLEDGER_FIGURES`], [`HLEDGER_SAMPLE_FIGURES`],
/// [`HLEDGER_COSTS_ONLY_FIGURES`] and [`HLEDGER_SWAP_FIGURES`] is still what
/// hledger prints.
#[test]
fn the_quoted_figures_are_still_what_hledger_prints() {
    const CHECK: &str = "LEDGELINE_HLEDGER_CONVERSION_CHECK";
    if std::env::var_os(CHECK).is_none() {
        eprintln!("skipping: set {CHECK}=1 (or run `just hledger-checks`)");
        return;
    }
    let hledger = std::env::var_os("LEDGELINE_HLEDGER").unwrap_or_else(|| "hledger".into());
    let squeeze = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
    let sets = [
        (FIXTURE, HLEDGER_FIGURES),
        ("sample.journal", HLEDGER_SAMPLE_FIGURES),
        ("conversions/costs-only.journal", HLEDGER_COSTS_ONLY_FIGURES),
        (SWAP, HLEDGER_SWAP_FIGURES),
    ];
    for (args, figures, file) in sets.iter().flat_map(|(name, set)| {
        let file = common::fixtures_dir().join(name);
        set.iter()
            .map(move |(args, figures)| (*args, *figures, file.clone()))
    }) {
        let mut command = std::process::Command::new(&hledger);
        command.arg("-f").arg(&file).args(args);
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
        for figure in figures {
            let figure = squeeze(figure);
            assert!(
                lines.iter().any(|line| line.contains(&figure)),
                "hledger {} no longer prints {figure:?}:\n{printed}",
                args.join(" ")
            );
        }
    }
}
