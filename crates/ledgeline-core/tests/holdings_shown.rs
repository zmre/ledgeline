//! The Holdings page's money: as recorded (each holding in its own quote
//! currency, totals per currency) or shown in one currency, with the gain of
//! a holding quoted in another currency split into its price and currency
//! parts. hledger 2.0.99 is the oracle for every converted figure; each test
//! quotes the command it was read from.
//!
//! `fixtures/conversions/multi-currency.journal` holds AAPL and VTI in
//! dollars and SAP in euros, among rupee, dollar and euro cash.
//! `unconnected-quote.journal` adds BHP, quoted in Australian dollars that no
//! price connects to anything. `euro-book.journal` is kept in euros and holds
//! one stock quoted in dollars. `sample.journal` quotes every holding in
//! dollars and must read exactly as it did before; its euro cash makes euros
//! a currency to show it in.

mod common;

use ledgeline_core::decimal::Dec;
use ledgeline_core::holdings::{
    Holding, HoldingsScope, HoldingsView, ScopeMode, SeriesWindow, ShownHoldings, compute_holdings,
    holdings_series_and_flows, other_holdings, other_holdings_series, shown_holdings,
    shown_holdings_series, shown_other_holdings, shown_other_holdings_series,
};
use ledgeline_core::model::Commodity;
use ledgeline_core::reports::{CommodityFilter, Interval, ReportError, ReportPrices};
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

fn c(symbol: &str) -> Commodity {
    Commodity(symbol.to_string())
}

fn d(text: &str) -> Dec {
    Dec::parse(text, '.').expect("a decimal")
}

fn prices(journal: &Journal) -> ReportPrices {
    ReportPrices::new(
        &journal.transactions,
        &journal.prices,
        &journal.commodity_aliases,
    )
    .expect("prices build")
}

fn shown(
    journal: &Journal,
    as_of: &str,
    view: &HoldingsView,
) -> Result<ShownHoldings, ReportError> {
    shown_holdings(
        &journal.transactions,
        &journal.prices,
        &journal.accounts,
        &journal.commodity_tags,
        &prices(journal),
        &scope(as_of),
        view,
    )
}

fn show_in(symbol: &str) -> HoldingsView {
    HoldingsView {
        show_in: Some(c(symbol)),
        filter: CommodityFilter::All,
    }
}

fn row<'r>(report: &'r ShownHoldings, symbol: &str) -> &'r Holding {
    report
        .report
        .holdings
        .iter()
        .find(|holding| holding.symbol == symbol)
        .unwrap_or_else(|| panic!("{symbol} is a row"))
}

fn symbols(report: &ShownHoldings) -> Vec<&str> {
    let mut symbols: Vec<&str> = report
        .report
        .holdings
        .iter()
        .map(|holding| holding.symbol.as_str())
        .collect();
    symbols.sort_unstable();
    symbols
}

/// A row's market value, basis, gain, price gain and currency gain, in the
/// currency the row is in.
type Figures = (
    Option<Dec>,
    Option<Dec>,
    Option<Dec>,
    Option<Dec>,
    Option<Dec>,
);

fn figures(holding: &Holding) -> Figures {
    (
        holding.market_value,
        holding.basis,
        holding.gain,
        holding.price_gain,
        holding.currency_gain,
    )
}

/// As recorded, each holding is in the currency it is quoted in: AAPL and
/// VTI in dollars, SAP in euros. Nothing converts, so the figures are
/// hledger's `-V` and `-B`:
///
/// ```text
/// hledger -f fixtures/conversions/multi-currency.journal bal assets:brokerage -V --infer-market-prices -e 2026-07-01 -N
///   $2,100.00 + 5 VTI  assets:brokerage:us   (VTI's price is its cost, $1,250)
///   €360.00            assets:brokerage:de
/// hledger -f fixtures/conversions/multi-currency.journal bal assets:brokerage -B -e 2026-07-01 -N
///   $3,100.00          assets:brokerage:us
///   €340.00            assets:brokerage:de
/// ```
#[test]
fn as_recorded_keeps_each_holding_in_its_quote_currency() {
    let journal = fixture("multi-currency.journal");
    let shown = shown(&journal, "2026-06-30", &HoldingsView::default()).expect("holdings");

    assert_eq!(shown.commodities.present, vec![c("$"), c("€")]);
    assert_eq!(shown.report.base, "$", "the currency most holdings are in");
    assert_eq!(row(&shown, "AAPL").currency, "$");
    assert_eq!(row(&shown, "VTI").currency, "$");
    assert_eq!(row(&shown, "SAP").currency, "€");
    assert_eq!(
        row(&shown, "POINTS").currency,
        "$",
        "unpriced, beside the first"
    );
    assert!(row(&shown, "POINTS").market_value.is_none());

    let totals: Vec<(String, Dec, Option<Dec>, Option<Dec>)> = shown
        .by_currency
        .iter()
        .map(|entry| {
            (
                entry.currency.0.clone(),
                entry.totals.market_value,
                entry.totals.basis,
                entry.totals.gain,
            )
        })
        .collect();
    assert_eq!(
        totals,
        vec![
            ("$".to_string(), d("3350"), Some(d("3100")), Some(d("250"))),
            ("€".to_string(), d("360"), Some(d("340")), Some(d("20"))),
        ]
    );
    assert_eq!(shown.report.totals, shown.by_currency[0].totals);
    for holding in &shown.report.holdings {
        assert!(holding.price_gain.is_none() && holding.currency_gain.is_none());
    }
    assert!(shown.meta.unpriced.is_empty());
}

/// Show in ₹: every holding converts, its price at the valuation date's rate
/// and its basis at its purchase date's.
///
/// ```text
/// hledger -f fixtures/conversions/multi-currency.journal bal assets:brokerage -X ₹ --infer-market-prices -e 2026-07-01 -N
///   ₹284,750.00  assets:brokerage:us   (AAPL ₹178,500 + VTI ₹106,250)
///   ₹33,660.00   assets:brokerage:de
/// hledger -f fixtures/conversions/multi-currency.journal bal assets:brokerage -B --value=then,₹ --infer-market-prices -e 2026-07-01 -N
///   ₹258,550.00  assets:brokerage:us   (AAPL ₹153,550 + VTI ₹105,000)
///   ₹30,759.80   assets:brokerage:de
/// ```
///
/// The price gain is the gain in the quote currency at today's rate: AAPL
/// gained $250 (×85 = ₹21,250), VTI nothing, SAP €20 (×1.10×85 = ₹1,870).
/// The rest is what the rupee's moves made.
#[test]
fn show_in_converts_and_splits_each_gain() {
    let journal = fixture("multi-currency.journal");
    let shown = shown(&journal, "2026-06-30", &show_in("₹")).expect("holdings");

    assert_eq!(shown.report.base, "₹");
    assert_eq!(
        figures(row(&shown, "AAPL")),
        (
            Some(d("178500")),
            Some(d("153550")),
            Some(d("24950")),
            Some(d("21250")),
            Some(d("3700")),
        )
    );
    assert_eq!(
        figures(row(&shown, "VTI")),
        (
            Some(d("106250")),
            Some(d("105000")),
            Some(d("1250")),
            Some(d("0")),
            Some(d("1250")),
        )
    );
    assert_eq!(
        figures(row(&shown, "SAP")),
        (
            Some(d("33660")),
            Some(d("30759.8")),
            Some(d("2900.2")),
            Some(d("1870")),
            Some(d("1030.2")),
        )
    );
    for holding in &shown.report.holdings {
        assert_eq!(holding.currency, "₹");
    }
    let totals = &shown.report.totals;
    assert_eq!(totals.market_value, d("318410"));
    assert_eq!(totals.basis, Some(d("289309.8")));
    assert_eq!(totals.gain, Some(d("29100.2")));
    assert_eq!(totals.price_gain, Some(d("23120")));
    assert_eq!(totals.currency_gain, Some(d("5980.2")));
    assert_eq!(shown.by_currency.len(), 1);
    assert!(shown.meta.unpriced.is_empty());
    // SAP's basis took the euro's rate from the 2026-02-10 exchange,
    // `€1,000.00 @@ $1,090.00`: a price implied by a cost, and named.
    assert!(
        shown
            .meta
            .from_costs
            .iter()
            .any(|from| from.commodity == c("€") && from.target == c("$")),
        "{:?}",
        shown.meta.from_costs
    );
}

/// Show in $: only SAP is quoted in another currency, so only its gain is
/// split, and a dollar holding's gain is all price gain in the totals.
///
/// ```text
/// hledger -f fixtures/conversions/multi-currency.journal bal assets:brokerage -X $ --infer-market-prices -e 2026-07-01 -N
///   $3,350.00  assets:brokerage:us
///   $396.00    assets:brokerage:de
/// hledger -f fixtures/conversions/multi-currency.journal bal assets:brokerage -B --value=then,$ --infer-market-prices -e 2026-07-01 -N
///   $3,100.00  assets:brokerage:us
///   $370.60    assets:brokerage:de
/// ```
#[test]
fn show_in_splits_only_what_another_currency_quotes() {
    let journal = fixture("multi-currency.journal");
    let shown = shown(&journal, "2026-06-30", &show_in("$")).expect("holdings");

    let aapl = row(&shown, "AAPL");
    assert!(aapl.price_gain.is_none() && aapl.currency_gain.is_none());
    assert_eq!(
        figures(row(&shown, "SAP")),
        (
            Some(d("396")),
            Some(d("370.6")),
            Some(d("25.4")),
            Some(d("22")),
            Some(d("3.4")),
        )
    );
    let totals = &shown.report.totals;
    assert_eq!(totals.market_value, d("3746"));
    assert_eq!(totals.basis, Some(d("3470.6")));
    assert_eq!(totals.gain, Some(d("275.4")));
    assert_eq!(totals.price_gain, Some(d("272")));
    assert_eq!(totals.currency_gain, Some(d("3.4")));
}

/// The Show in list is the currencies a held currency converts into, the
/// most written in the journal first (dollars: every cost is in them); never
/// a security.
#[test]
fn the_offer_lists_currencies_a_holding_converts_into() {
    let journal = fixture("multi-currency.journal");
    let shown = shown(&journal, "2026-06-30", &HoldingsView::default()).expect("holdings");
    assert_eq!(shown.commodities.show_in, vec![c("$"), c("₹"), c("€")]);
    for currency in &shown.commodities.show_in {
        assert!(!["AAPL", "SAP", "VTI", "POINTS"].contains(&currency.0.as_str()));
    }
    assert!(!shown.commodities.has_costs);
}

/// The currency filter keeps the holdings quoted in what it names, matched by
/// currency: `EUR` is `€`. A holding with no price has no currency, so `Only`
/// drops it and `Except` keeps it.
#[test]
fn the_currency_filter_keeps_holdings_by_their_quote_currency() {
    let journal = fixture("multi-currency.journal");
    let only_euros = HoldingsView {
        show_in: None,
        filter: CommodityFilter::Only(BTreeSet::from([c("EUR")])),
    };
    let shown_euros = shown(&journal, "2026-06-30", &only_euros).expect("holdings");
    assert_eq!(symbols(&shown_euros), vec!["SAP"]);
    assert_eq!(shown_euros.report.base, "€");
    assert_eq!(shown_euros.commodities.present, vec![c("$"), c("€")]);
    assert_eq!(shown_euros.report.totals.market_value, d("360"));

    let not_dollars = HoldingsView {
        show_in: None,
        filter: CommodityFilter::Except(BTreeSet::from([c("USD")])),
    };
    let shown_others = shown(&journal, "2026-06-30", &not_dollars).expect("holdings");
    assert_eq!(symbols(&shown_others), vec!["POINTS", "SAP"]);

    let euros_in_rupees = HoldingsView {
        show_in: Some(c("₹")),
        filter: CommodityFilter::Only(BTreeSet::from([c("€")])),
    };
    let converted = shown(&journal, "2026-06-30", &euros_in_rupees).expect("holdings");
    assert_eq!(symbols(&converted), vec!["SAP"]);
    assert_eq!(converted.report.totals.market_value, d("33660"));
}

/// A holding nothing converts into the Show in currency stays in its own,
/// with its own totals, and its currency is named.
///
/// ```text
/// hledger -f fixtures/conversions/unconnected-quote.journal bal assets:brokerage -X $ --infer-market-prices -e 2026-07-01 -N
///   $2,100.00  assets:brokerage:us
///   $396.00    assets:brokerage:de
///   20 BHP     assets:brokerage:au
/// hledger -f fixtures/conversions/unconnected-quote.journal bal assets:brokerage -V -e 2026-07-01 -N
///   AUD 900.00 assets:brokerage:au
/// ```
#[test]
fn a_holding_that_cannot_convert_stays_in_its_currency_and_is_named() {
    let journal = fixture("unconnected-quote.journal");
    let shown = shown(&journal, "2026-06-30", &show_in("$")).expect("holdings");

    assert_eq!(shown.meta.unpriced, vec![c("AUD")]);
    assert_eq!(row(&shown, "BHP").currency, "AUD");
    assert_eq!(row(&shown, "SAP").currency, "$");
    let currencies: Vec<&str> = shown
        .by_currency
        .iter()
        .map(|entry| entry.currency.0.as_str())
        .collect();
    assert_eq!(currencies, vec!["$", "AUD"]);
    assert_eq!(shown.report.totals.market_value, d("2496"));
    assert_eq!(shown.by_currency[1].totals.market_value, d("900"));
    assert!(row(&shown, "BHP").price_gain.is_none());
    assert!(!shown.commodities.show_in.contains(&c("AUD")));
}

/// A currency no holding converts into is refused, not shown as zero.
#[test]
fn a_show_in_nothing_converts_into_is_refused() {
    let journal = fixture("unconnected-quote.journal");
    assert!(matches!(
        shown(&journal, "2026-06-30", &show_in("JPY")),
        Err(ReportError::Unconvertible(target)) if target == c("JPY")
    ));
}

/// The chart is one currency: as recorded the first one, the others named;
/// under Show in, everything that converts.
#[test]
fn the_chart_draws_one_currency_and_names_the_rest() {
    let journal = fixture("unconnected-quote.journal");
    let window = SeriesWindow::counted(Interval::Monthly, 3);
    let series = |view: &HoldingsView| {
        shown_holdings_series(
            &journal.transactions,
            &journal.prices,
            &journal.accounts,
            &journal.commodity_tags,
            &prices(&journal),
            &scope("2026-06-30"),
            view,
            &window,
        )
        .expect("series")
        .0
    };
    let recorded = series(&HoldingsView::default());
    assert_eq!(recorded.not_shown.len(), 2, "{:?}", recorded.not_shown);
    let in_dollars = series(&show_in("$"));
    assert_eq!(in_dollars.series.base, "$");
    assert_eq!(in_dollars.not_shown, vec![c("AUD")]);
    let last = in_dollars.series.points.last().expect("a point");
    assert_eq!(last.market_value, d("2496"));
}

/// `sample.journal` quotes every holding in dollars: as recorded is the
/// report it always was, row for row. Its euro cash makes euros a currency
/// to show either tab in.
#[test]
fn a_book_in_one_currency_reads_as_before() {
    let journal = common::fixture_journal();
    for as_of in ["2026-03-31", "2026-12-31"] {
        let before = compute_holdings(
            &journal.transactions,
            &journal.prices,
            &journal.accounts,
            &journal.commodity_tags,
            &scope(as_of),
        )
        .expect("holdings");
        let shown = shown(&journal, as_of, &HoldingsView::default()).expect("holdings");
        assert_eq!(shown.report, before, "as of {as_of}");
        assert_eq!(shown.by_currency.len(), 1);
        assert_eq!(shown.commodities.present, vec![c("$")]);
        assert_eq!(shown.commodities.show_in, vec![c("EUR")]);
        assert!(shown.meta.unpriced.is_empty() && shown.meta.from_costs.is_empty());

        let window = SeriesWindow::counted(Interval::Monthly, 6);
        let (series_before, flows_before) = holdings_series_and_flows(
            &journal.transactions,
            &journal.prices,
            &journal.accounts,
            &journal.commodity_tags,
            &scope(as_of),
            &window,
        )
        .expect("series");
        let (series, flows) = shown_holdings_series(
            &journal.transactions,
            &journal.prices,
            &journal.accounts,
            &journal.commodity_tags,
            &prices(&journal),
            &scope(as_of),
            &HoldingsView::default(),
            &window,
        )
        .expect("series");
        assert_eq!(series.series, series_before, "as of {as_of}");
        assert_eq!(flows, flows_before);
        assert!(series.not_shown.is_empty());

        let other_before = other_holdings(
            &journal.transactions,
            &journal.prices,
            &journal.accounts,
            &scope(as_of),
        )
        .expect("other");
        let other = shown_other_holdings(
            &journal.transactions,
            &journal.prices,
            &journal.accounts,
            &journal.commodity_tags,
            &scope(as_of),
            &HoldingsView::default(),
        )
        .expect("other");
        assert_eq!(other.report, other_before, "as of {as_of}");
        assert_eq!(other.by_currency.len(), 1);
        assert_eq!(other.commodities.show_in, vec![c("EUR")]);

        let other_series_before = other_holdings_series(
            &journal.transactions,
            &journal.prices,
            &journal.accounts,
            &scope(as_of),
            &window,
        )
        .expect("other series");
        let other_series = shown_other_holdings_series(
            &journal.transactions,
            &journal.prices,
            &journal.accounts,
            &journal.commodity_tags,
            &scope(as_of),
            &HoldingsView::default(),
            &window,
        )
        .expect("other series");
        assert_eq!(other_series.series, other_series_before, "as of {as_of}");
    }
}

/// The Other tab keeps each row in the currency its balance is in, and Show
/// in converts it at the valuation date's rate:
///
/// ```text
/// hledger -f fixtures/conversions/unconnected-quote.journal bal assets:property assets:vehicles -X $ -e 2026-07-01 -N
///   $220,000.00  assets:property:flat
///   $20,000.00   assets:vehicles:car
/// ```
#[test]
fn the_other_tab_keeps_each_row_in_its_currency() {
    let journal = fixture("unconnected-quote.journal");
    let other = |view: &HoldingsView| {
        shown_other_holdings(
            &journal.transactions,
            &journal.prices,
            &journal.accounts,
            &journal.commodity_tags,
            &scope("2026-06-30"),
            view,
        )
        .expect("other holdings")
    };
    let value_of = |shown: &ledgeline_core::holdings::ShownOtherHoldings, account: &str| {
        let row = shown
            .report
            .holdings
            .iter()
            .find(|row| row.account == account)
            .unwrap_or_else(|| panic!("{account} is a row"));
        (row.currency.clone(), row.value)
    };

    let recorded = other(&HoldingsView::default());
    assert_eq!(
        value_of(&recorded, "assets:property:flat"),
        ("€".to_string(), Some(d("200000")))
    );
    assert_eq!(
        value_of(&recorded, "assets:vehicles:car"),
        ("$".to_string(), Some(d("20000")))
    );
    assert_eq!(recorded.by_currency.len(), 2);

    let in_dollars = other(&show_in("$"));
    assert_eq!(
        value_of(&in_dollars, "assets:property:flat"),
        ("$".to_string(), Some(d("220000")))
    );
    assert_eq!(in_dollars.report.totals.value, d("240000"));
    assert!(in_dollars.meta.unpriced.is_empty());

    let only_euros = other(&HoldingsView {
        show_in: None,
        filter: CommodityFilter::Only(BTreeSet::from([c("EUR")])),
    });
    let accounts: Vec<&str> = only_euros
        .report
        .holdings
        .iter()
        .map(|row| row.account.as_str())
        .collect();
    assert_eq!(accounts, vec!["assets:property:flat"]);
    assert_eq!(only_euros.report.base, "€");
}

/// A filter that keeps no currency keeps no holding: the table and the chart
/// are empty, never the whole portfolio.
#[test]
fn a_filter_that_keeps_nothing_shows_nothing() {
    let journal = fixture("multi-currency.journal");
    let only_yen = HoldingsView {
        show_in: None,
        filter: CommodityFilter::Only(BTreeSet::from([c("JPY")])),
    };
    let shown = shown(&journal, "2026-06-30", &only_yen).expect("holdings");
    assert!(shown.report.holdings.is_empty(), "{:?}", symbols(&shown));
    assert_eq!(shown.report.totals.market_value, d("0"));
    assert_eq!(shown.commodities.present, vec![c("$"), c("€")]);

    let (series, _) = shown_holdings_series(
        &journal.transactions,
        &journal.prices,
        &journal.accounts,
        &journal.commodity_tags,
        &prices(&journal),
        &scope("2026-06-30"),
        &only_yen,
        &SeriesWindow::counted(Interval::Monthly, 3),
    )
    .expect("series");
    for point in &series.series.points {
        assert_eq!(point.market_value, d("0"), "{}", point.date);
    }
}

/// Books kept in euros whose only stock is quoted in dollars can be shown in
/// euros, the book's own money, though no holding is quoted in them. The one
/// dollar purchase, `$1,850.00 @@ €1,700.00`, is the only rate, and it never
/// terminates (€0.918918…): kept to too few places it gave €1,932.00.
///
/// ```text
/// hledger -f fixtures/conversions/euro-book.journal bal assets:broker -V -X € --infer-market-prices -e 2026-07-01 -N
///            €1,929.73  assets:broker
/// hledger -f fixtures/conversions/euro-book.journal bal assets:broker --gain -X € --infer-market-prices -e 2026-07-01 -N
///              €229.73  assets:broker
/// hledger -f fixtures/conversions/euro-book.journal bal assets:broker -B --value=then,€ --infer-market-prices -e 2026-07-01 -N
///            €1,700.00  assets:broker
/// ```
///
/// The basis is the €1,700.00 the dollars cost, and the rate has not moved
/// since, so the whole gain is the price's.
#[test]
fn a_book_can_be_shown_in_its_own_money_though_no_holding_is_quoted_in_it() {
    let journal = fixture("euro-book.journal");
    let recorded = shown(&journal, "2026-06-30", &HoldingsView::default()).expect("holdings");
    assert_eq!(recorded.commodities.present, vec![c("$")]);
    assert_eq!(recorded.commodities.show_in, vec![c("€")]);
    assert_eq!(row(&recorded, "AAPL").currency, "$");

    let in_euros = shown(&journal, "2026-06-30", &show_in("€")).expect("holdings");
    let aapl = row(&in_euros, "AAPL");
    assert_eq!(aapl.currency, "€");
    let cents = |value: Option<Dec>| value.map(|value| value.rounded_even(2));
    assert_eq!(cents(aapl.market_value), Some(d("1929.73")));
    assert_eq!(cents(aapl.basis), Some(d("1700")));
    assert_eq!(cents(aapl.gain), Some(d("229.73")));
    assert_eq!(cents(aapl.price_gain), Some(d("229.73")));
    assert_eq!(cents(aapl.currency_gain), Some(d("0")));
    assert!(in_euros.meta.unpriced.is_empty());
    assert_eq!(
        in_euros.meta.from_costs.len(),
        1,
        "{:?}",
        in_euros.meta.from_costs
    );
}

fn parsed(text: &str) -> Journal {
    ledgeline_core::lots::apply_journal(&parse_journal(text, "inline.journal").expect("parses"))
}

/// A lot sold under Show in leaves with its own basis, converted at the
/// lot's date, not with the average cost: the FIFO sale takes the dollar lot
/// (10 × $180.00, when a euro was $1.25), so in euros it cost €1,440.00 and
/// sold for €1,562.50 ($2,000.00 when a euro was $1.28).
///
/// ```text
/// hledger -f lots-two-currencies.journal+sale print --lots -x date:2026-04-01
///     assets:broker:{2026-01-15, $180.00}   -10 AAPL {2026-01-15, $180.00} @ $200.00
///     revenues:gain                          $-200
/// ```
///
/// The average cost of the pool (€2,240.00 over 15 shares) gave €69.17.
#[test]
fn a_lot_sold_under_show_in_leaves_with_its_own_basis_at_its_date() {
    let path = common::fixtures_dir()
        .join("conversions")
        .join("lots-two-currencies.journal");
    let text = std::fs::read_to_string(&path).expect("the fixture reads");
    let journal = parsed(&format!(
        "{text}
2026-04-01 Sell Apple
    assets:broker       -10 AAPL @ $200.00
    assets:cash:usd
    revenues:gain
"
    ));

    let recorded = shown(&journal, "2026-06-30", &HoldingsView::default()).expect("holdings");
    assert_eq!(row(&recorded, "AAPL").realised, Some(d("200")));

    let in_euros = shown(&journal, "2026-06-30", &show_in("€")).expect("holdings");
    let aapl = row(&in_euros, "AAPL");
    assert_eq!(aapl.realised, Some(d("122.5")));
    // The euro lot is all that is left: 5 × €160.00.
    assert_eq!(aapl.basis, Some(d("800")));
}

/// An ISO code a `P` directive prices something in is money, though no
/// posting moves it: SAP is quoted in `EUR`, so as recorded it reads in
/// euros, unconverted, and `EUR` is a currency the page holds.
///
/// ```text
/// hledger -f p-declared.journal bal assets:broker -V -e 2026-07-01 -N
///           360.00 EUR  assets:broker
/// hledger -f p-declared.journal bal assets:broker -B --value=then,EUR -e 2026-07-01 -N
///           320.00 EUR  assets:broker
/// ```
#[test]
fn an_iso_code_a_price_is_written_in_is_money() {
    let journal = parsed(
        "\
commodity $1,000.00
account assets:cash      ; type: C
account assets:broker    ; type: A
account equity:opening   ; type: E

P 2026-01-01 EUR $1.25
P 2026-06-30 EUR $1.10
P 2026-06-30 SAP 180.00 EUR

2026-01-01 Opening
    assets:cash          $1,000.00
    equity:opening

2026-01-15 Buy SAP
    assets:broker        2 SAP @ $200.00
    assets:cash
",
    );
    let recorded = shown(&journal, "2026-06-30", &HoldingsView::default()).expect("holdings");
    let sap = row(&recorded, "SAP");
    assert_eq!(sap.currency, "EUR");
    assert_eq!(sap.market_value, Some(d("360")));
    assert_eq!(sap.basis, Some(d("320")));
    assert_eq!(recorded.commodities.present, vec![c("EUR")]);

    // Shown in the currency it is quoted in, the gain is all the price's.
    let in_euros = shown(&journal, "2026-06-30", &show_in("EUR")).expect("holdings");
    let sap = row(&in_euros, "SAP");
    assert_eq!(sap.gain, Some(d("40")));
    assert!(sap.price_gain.is_none() && sap.currency_gain.is_none());

    // Shown in dollars it is converted, and the euro's fall is the FX part:
    // €320.00 of cost × ($1.10 − $1.25) = −$48.00; the €40.00 rise at $1.10
    // is +$44.00.
    let in_dollars = shown(&journal, "2026-06-30", &show_in("$")).expect("holdings");
    assert_eq!(
        figures(row(&in_dollars, "SAP")),
        (
            Some(d("396")),
            Some(d("400")),
            Some(d("-4")),
            Some(d("44")),
            Some(d("-48")),
        )
    );
}

/// Show in converts an Other row's cost at the rate on each purchase date,
/// as the Stocks tab converts a basis: the house cost €300,000.00 when a euro
/// was $1.20, so $360,000.00, whatever the euro is worth now.
///
/// ```text
/// hledger -f house.journal bal assets:house -X $ -e 2026-07-01 -N
///          $385,000.00  assets:house
/// hledger -f house.journal bal assets:house -B --value=then,$ -e 2026-07-01 -N
///          $360,000.00  assets:house
/// ```
#[test]
fn an_other_rows_cost_converts_at_its_purchase_date() {
    let journal = parsed(
        "\
commodity $1,000.00
commodity €1,000.00
account assets:cash:eur  ; type: C
account assets:house     ; type: A, holdings: other
account equity:opening   ; type: E

P 2025-01-01 € $1.20
P 2026-06-30 € $1.10
P 2026-06-30 HOUSE €350,000.00

2025-01-01 Opening
    assets:cash:eur      €300,000.00
    equity:opening

2025-01-02 Buy the house
    assets:house         1 HOUSE @@ €300,000.00
    assets:cash:eur
",
    );
    let other = |view: &HoldingsView| {
        shown_other_holdings(
            &journal.transactions,
            &journal.prices,
            &journal.accounts,
            &journal.commodity_tags,
            &scope("2026-06-30"),
            view,
        )
        .expect("other holdings")
    };
    let house = |shown: &ledgeline_core::holdings::ShownOtherHoldings| {
        let row = &shown.report.holdings[0];
        (row.currency.clone(), row.value, row.cost, row.change)
    };
    assert_eq!(
        house(&other(&HoldingsView::default())),
        (
            "€".to_string(),
            Some(d("350000")),
            Some(d("300000")),
            Some(d("50000"))
        )
    );
    let in_dollars = other(&show_in("$"));
    assert_eq!(
        house(&in_dollars),
        (
            "$".to_string(),
            Some(d("385000")),
            Some(d("360000")),
            Some(d("25000"))
        )
    );
    assert_eq!(in_dollars.report.totals.cost, Some(d("360000")));
}

/// A holding valued by a direct price in the Show in currency has no split:
/// AAPL's newest quote is in euros, but it has a dollar price of its own, so
/// shown in dollars it is worth 2 × $185.00 (hledger's `-X`), a figure the
/// euro's rate takes no part in. Splitting it as if it had been converted
/// through euros made up +$51.33 of price gain and −$81.33 of FX.
///
/// ```text
/// hledger -f older-direct.journal bal assets:broker -X $ -e 2026-07-01 -N
///              $370.00  assets:broker
/// hledger -f older-direct.journal bal assets:broker -V -e 2026-07-01 -N
///              €380.00  assets:broker
/// ```
#[test]
fn a_gain_valued_by_a_direct_price_is_not_split() {
    let journal = parsed(
        "\
commodity $1,000.00
commodity €1,000.00
account assets:cash      ; type: C
account assets:broker    ; type: A
account equity:opening   ; type: E

P 2026-01-01 € $1.20
P 2026-01-15 AAPL $185.00
P 2026-06-30 AAPL €190.00
P 2026-06-30 € $1.10

2026-01-01 Opening
    assets:cash          $1,000.00
    equity:opening

2026-01-10 Buy Apple
    assets:broker        2 AAPL @ $200.00
    assets:cash
",
    );
    let recorded = shown(&journal, "2026-06-30", &HoldingsView::default()).expect("holdings");
    assert_eq!(row(&recorded, "AAPL").currency, "€");
    assert_eq!(row(&recorded, "AAPL").market_value, Some(d("380")));

    let in_dollars = shown(&journal, "2026-06-30", &show_in("$")).expect("holdings");
    assert_eq!(
        figures(row(&in_dollars, "AAPL")),
        (Some(d("370")), Some(d("400")), Some(d("-30")), None, None)
    );
    let totals = &in_dollars.report.totals;
    assert_eq!(totals.gain, Some(d("-30")));
    assert_eq!((totals.price_gain, totals.currency_gain), (None, None));
}

/// As recorded converts nothing on `euro-book.journal` (AAPL is bought and
/// quoted in dollars), so no rate a purchase implies is named, though the
/// Show in offer of euros reads one.
#[test]
fn as_recorded_names_no_rate_it_did_not_use() {
    let journal = fixture("euro-book.journal");
    let recorded = shown(&journal, "2026-06-30", &HoldingsView::default()).expect("holdings");
    assert_eq!(recorded.commodities.show_in, vec![c("€")]);
    assert!(
        recorded.meta.from_costs.is_empty(),
        "{:?}",
        recorded.meta.from_costs
    );
}

/// Show in names only the rates its figures took. SAP was quoted in pounds,
/// and pounds reach dollars only through a purchase (`£1,000.00 @@
/// $1,250.00`); its newest quote is in euros, which a `P` price converts. Its
/// value takes the euro quote, so the purchase's rate converted nothing.
#[test]
fn show_in_names_only_the_rates_its_figures_took() {
    let journal = parsed(
        "\
commodity $1,000.00
commodity €1,000.00
commodity £1,000.00
account assets:cash:usd  ; type: C
account assets:cash:eur  ; type: C
account assets:cash:gbp  ; type: C
account assets:broker    ; type: A
account equity:opening   ; type: E

P 2026-01-01 € $1.10
P 2026-02-01 SAP £150.00
P 2026-06-30 SAP €180.00

2026-01-01 Opening
    assets:cash:usd      $10,000.00
    assets:cash:eur      €1,000.00
    equity:opening

2026-01-10 Pounds
    assets:cash:gbp      £1,000.00 @@ $1,250.00
    assets:cash:usd

2026-03-01 Buy SAP
    assets:broker        2 SAP @ €170.00
    assets:cash:eur
",
    );
    let in_dollars = shown(&journal, "2026-06-30", &show_in("$")).expect("holdings");
    assert_eq!(row(&in_dollars, "SAP").market_value, Some(d("396")));
    assert!(
        in_dollars.meta.from_costs.is_empty(),
        "{:?}",
        in_dollars.meta.from_costs
    );
}

/// An Other row's cost in a currency with no rate on the day it was paid is
/// unknown, though a rate converts its value today, and the warning says
/// when the rate is missing.
///
/// ```text
/// hledger -f house-early.journal bal assets:house -B --value=then,$ -e 2026-07-01 -N
///          €300,000.00  assets:house
/// ```
#[test]
fn an_other_cost_with_no_rate_when_paid_is_unknown_and_says_so() {
    let journal = parsed(
        "\
commodity $1,000.00
commodity €1,000.00
account assets:cash:eur  ; type: C
account assets:house     ; type: A, holdings: other
account equity:opening   ; type: E

P 2026-01-01 € $1.10
P 2026-06-30 HOUSE €350,000.00

2025-01-01 Opening
    assets:cash:eur      €300,000.00
    equity:opening

2025-01-02 Buy the house
    assets:house         1 HOUSE @@ €300,000.00
    assets:cash:eur
",
    );
    let in_dollars = shown_other_holdings(
        &journal.transactions,
        &journal.prices,
        &journal.accounts,
        &journal.commodity_tags,
        &scope("2026-06-30"),
        &show_in("$"),
    )
    .expect("other holdings");
    let house = &in_dollars.report.holdings[0];
    assert_eq!(house.value, Some(d("385000")));
    assert_eq!((house.cost, house.change), (None, None));
    let messages: Vec<&str> = in_dollars
        .report
        .warnings
        .iter()
        .map(|warning| warning.message.as_str())
        .collect();
    assert_eq!(
        messages,
        vec![
            "assets:house's cost includes € with no price in $ on the day it was paid \
             — cost and change unknown"
        ]
    );
}
