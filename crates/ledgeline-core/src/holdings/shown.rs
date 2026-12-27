//! The Holdings page's choice of what to show its money in.
//!
//! The reports in [`super::engine`] and [`super::other`] value everything in
//! ONE commodity, the base. The page shows them one of two ways
//! ([`HoldingsView`]):
//!
//! - **As recorded** (the default): each holding in the currency it is quoted
//!   in, with totals per currency. AAPL priced in `$` reads in `$`, SAP priced
//!   in `€` reads in `€`, and nothing is converted except what has to be: a
//!   lot bought in one currency and quoted in another keeps the basis it cost
//!   on its purchase date, at that date's rate.
//! - **Show in X**: everything converted into X, prices at the valuation
//!   date's rate and each lot's basis at its purchase date's rate. Where a
//!   holding is quoted in another currency, its gain is split in two: the
//!   **price gain** (the gain in its quote currency, at today's rate) and the
//!   **currency gain** (what the rate's move since purchase made), so the
//!   stock's performance and the exchange rate's can be told apart. A holding
//!   nothing converts into X stays in its own currency, with its own totals,
//!   and its currency is named in [`ReportMeta::unpriced`].
//!
//! Both are built from the same reports: the holdings are grouped by the
//! currency they are quoted in, and each group is one engine report pinned to
//! that currency (`value_in`) and narrowed to the group's symbols
//! (`selection`). A report narrowed to some symbols is a part of the whole, so
//! the groups' rows are exactly the rows of the unnarrowed report.
//!
//! Prices and rates are the converted reports' ([`ReportPrices`]): `P`
//! directives, prices implied by costs, and unit aliases, chained either way
//! along a price, as hledger's `-X` reads them with `--infer-market-prices`.
//!
//! The currency filter (`HoldingsView::filter`) keeps the holdings quoted in
//! the currencies it names, and on the Other tab the rows held in them. It
//! matches by currency identity ([`same_currency`]), so `EUR` is `€`, and a
//! `$` its directive tags `CAD` is the Canadian dollar.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, HashMap};

use crate::decimal::Dec;
use crate::model::{AccountDeclaration, Commodity, Transaction};
use crate::price_table::PriceSet;
use crate::reports::prices::mul_converting;
use crate::reports::{
    CommodityFilter, PriceDb, ReportCommodities, ReportError, ReportMeta, ReportPrices,
};

use super::commodities::CurrencyCodes;
use super::engine::{
    HoldingsFlows, HoldingsInputs, SoleFacts, holdings_report_with, is_money, quote_currencies,
    scoped_securities, top_movers,
};
use super::other::{OtherHoldingsReport, OtherInputs};
use super::series::{HoldingsSeries, series_and_flows_from};
use super::types::{HoldingsReport, HoldingsScope, HoldingsTotals};
use super::window::SeriesWindow;

/// What the Holdings page shows its money in, and which holdings it counts.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HoldingsView {
    /// `None`: as recorded, each holding in its own quote currency. `Some`:
    /// everything converted into this commodity.
    pub show_in: Option<Commodity>,
    /// Which holdings count, by the currency each is quoted in (Stocks) or
    /// held in (Other), matched by [`same_currency`]. A holding with no
    /// price at all has no currency: an `Except` filter keeps it, an `Only`
    /// one does not.
    pub filter: CommodityFilter,
}

/// One currency's totals on a report that keeps currencies apart.
#[derive(Debug, Clone, PartialEq)]
pub struct CurrencyTotals<T> {
    /// The currency the totals are in.
    pub currency: Commodity,
    /// The totals.
    pub totals: T,
}

/// A report as the Holdings page shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct Shown<R, T> {
    /// The report. Each row carries the currency its money is in; `base` and
    /// `totals` are the first currency's: the Show in target, or as recorded
    /// the currency most holdings are quoted in.
    pub report: R,
    /// The totals in every currency a row is in, the report's own `base`
    /// first. One entry when everything is in one currency.
    pub by_currency: Vec<CurrencyTotals<T>>,
    /// What the page can filter by and show in.
    pub commodities: ReportCommodities,
    /// `unpriced`: the currencies nothing converts into the Show in target,
    /// whose holdings stay in them. `from_costs`: the cost-implied prices a
    /// conversion used.
    pub meta: ReportMeta,
}

/// The Stocks tab as the page shows it.
pub type ShownHoldings = Shown<HoldingsReport, HoldingsTotals>;

/// The Other tab as the page shows it.
pub type ShownOtherHoldings = Shown<OtherHoldingsReport, super::other::OtherHoldingsTotals>;

/// A chart of the holdings as the page shows it: one currency, with the
/// currencies of the holdings it leaves out named.
#[derive(Debug, Clone, PartialEq)]
pub struct ShownSeries {
    /// The series, in one currency (its `base`).
    pub series: HoldingsSeries,
    /// The currencies of the holdings the chart leaves out: as recorded,
    /// every currency but the one drawn; under Show in, the ones nothing
    /// converts into it.
    pub not_shown: Vec<Commodity>,
}

/// Whether `a` and `b` are one currency: the same symbol, or one stands for
/// an ISO code the other fits ([`CurrencyCodes::fits`]), so `€` and `EUR` are
/// one, and so are a `$` tagged `CAD` and `CAD`.
#[must_use]
pub fn same_currency(codes: &CurrencyCodes, a: &Commodity, b: &Commodity) -> bool {
    a == b
        || codes
            .iso_code(&a.0)
            .is_some_and(|iso| codes.fits(&b.0, iso))
        || codes
            .iso_code(&b.0)
            .is_some_and(|iso| codes.fits(&a.0, iso))
}

/// Whether `filter` keeps holdings in `currency` (`None`: no price at all).
fn keeps(filter: &CommodityFilter, codes: &CurrencyCodes, currency: Option<&Commodity>) -> bool {
    match (filter, currency) {
        (CommodityFilter::All, _) => true,
        (CommodityFilter::Only(_), None) => false,
        (CommodityFilter::Except(_), None) => true,
        (CommodityFilter::Only(kept), Some(currency)) => {
            kept.iter().any(|kept| same_currency(codes, kept, currency))
        }
        (CommodityFilter::Except(dropped), Some(currency)) => !dropped
            .iter()
            .any(|dropped| same_currency(codes, dropped, currency)),
    }
}

/// A selection that keeps no row: `""` is the bare-number currency, never a
/// security and never an Other row's account, while an EMPTY selection keeps
/// every row.
fn nothing() -> BTreeSet<String> {
    BTreeSet::from([String::new()])
}

/// How often each commodity is written in the journal (amounts and costs):
/// "most used" for ordering the page's lists.
fn usage(txns: &[Transaction]) -> HashMap<Commodity, usize> {
    let mut counts: HashMap<Commodity, usize> = HashMap::new();
    for amount in txns
        .iter()
        .flat_map(|txn| &txn.postings)
        .flat_map(|posting| &posting.amounts)
    {
        for commodity in std::iter::once(&amount.commodity)
            .chain(amount.effective_cost().map(|cost| &cost.amount.commodity))
        {
            match counts.get_mut(commodity) {
                Some(count) => *count += 1,
                None => {
                    counts.insert(commodity.clone(), 1);
                }
            }
        }
    }
    counts
}

/// Rows grouped by the currency they are shown in.
#[derive(Debug, Default)]
struct Groups {
    /// Each currency with its rows, most rows held first (then most used in
    /// the journal, then most priced-in, then by symbol).
    by_currency: Vec<(Commodity, BTreeSet<String>)>,
    /// Rows with no price at all, so no currency.
    unquoted: BTreeSet<String>,
    /// Whether the scope had no rows to group at all, before any filter.
    scope_is_empty: bool,
}

impl Groups {
    /// Group `rows` by `currency_of`, ranking each currency by how many of
    /// its rows are in `held`.
    fn new(
        rows: &BTreeSet<String>,
        held: &BTreeSet<String>,
        currency_of: impl Fn(&str) -> Option<Commodity>,
        usage: &HashMap<Commodity, usize>,
        db: &PriceDb,
    ) -> Self {
        let mut members: BTreeMap<Commodity, BTreeSet<String>> = BTreeMap::new();
        let mut unquoted = BTreeSet::new();
        for row in rows {
            match currency_of(row) {
                Some(currency) => {
                    members.entry(currency).or_default().insert(row.clone());
                }
                None => {
                    unquoted.insert(row.clone());
                }
            }
        }
        let mut by_currency: Vec<(Commodity, BTreeSet<String>)> = members.into_iter().collect();
        let candidates = db.base_candidates();
        by_currency.sort_by_key(|(currency, rows)| {
            (
                Reverse(rows.iter().filter(|row| held.contains(*row)).count()),
                Reverse(usage.get(currency).copied().unwrap_or(0)),
                candidates
                    .iter()
                    .position(|candidate| candidate == currency)
                    .unwrap_or(usize::MAX),
            )
        });
        Self {
            by_currency,
            unquoted,
            scope_is_empty: rows.is_empty(),
        }
    }

    /// The currencies, in rank order: the page's `present`.
    fn currencies(&self) -> Vec<Commodity> {
        self.by_currency
            .iter()
            .map(|(currency, _)| currency.clone())
            .collect()
    }

    /// These groups narrowed to the ones `filter` keeps.
    fn kept(self, filter: &CommodityFilter, codes: &CurrencyCodes) -> Self {
        Self {
            by_currency: self
                .by_currency
                .into_iter()
                .filter(|(currency, _)| keeps(filter, codes, Some(currency)))
                .collect(),
            unquoted: if keeps(filter, codes, None) {
                self.unquoted
            } else {
                BTreeSet::new()
            },
            scope_is_empty: self.scope_is_empty,
        }
    }

    /// The selection of a report over these groups when none has a currency:
    /// the unpriced rows, or no row at all when the filter left none, or
    /// `scope`'s own when there was nothing to group (so an empty portfolio
    /// reads as the engine always read it).
    fn uncurrencied(&self, scope: &HoldingsScope) -> BTreeSet<String> {
        if self.scope_is_empty {
            scope.selection.clone()
        } else {
            selection_of(&self.unquoted)
        }
    }
}

/// [`ReportError::Unconvertible`] unless `target` is one of `included` (the
/// currencies the kept rows are in) or `converts` one of them into it.
/// Vacuously fine when nothing is kept.
fn admit(
    included: &[Commodity],
    target: &Commodity,
    converts: impl Fn(&Commodity, &Commodity) -> Result<bool, ReportError>,
) -> Result<(), ReportError> {
    if included.is_empty() {
        return Ok(());
    }
    for currency in included {
        if currency == target || converts(currency, target)? {
            return Ok(());
        }
    }
    Err(ReportError::Unconvertible(target.clone()))
}

/// A group's rows as a report selection: never empty, which would keep
/// every row.
fn selection_of(rows: &BTreeSet<String>) -> BTreeSet<String> {
    if rows.is_empty() {
        nothing()
    } else {
        rows.clone()
    }
}

/// The Show in offer: of the currencies something is priced in by `db` and
/// the book's own money (every currency its entries are written in), each
/// that `rate` converts one of `included` (the currencies the rows are in)
/// into at `as_of`, most used first. `db` is the price database the tab
/// converts with, so a listed target always converts. A shown row's own
/// currency is offered too when another currency could be converted into
/// it. Never a security: AAPL is no currency to show holdings in.
fn show_in_offer(
    included: &[Commodity],
    db: &PriceDb,
    usage: &HashMap<Commodity, usize>,
    is_currency: impl Fn(&Commodity) -> bool,
    rate: impl Fn(&Commodity, &Commodity) -> Result<bool, ReportError>,
) -> Result<Vec<Commodity>, ReportError> {
    let from: BTreeSet<Commodity> = included.iter().cloned().collect();
    let mut candidates: BTreeSet<Commodity> = db
        .targets_from(0)
        .into_iter()
        .chain(usage.keys().cloned())
        .filter(|commodity| is_currency(commodity))
        .collect();
    candidates.extend(from.iter().cloned());
    let reachable = db.connected_targets(&from, &candidates);
    let mut offer = Vec::with_capacity(reachable.len());
    for candidate in reachable {
        let mut converts = false;
        for currency in included {
            if currency != &candidate && rate(currency, &candidate)? {
                converts = true;
                break;
            }
        }
        if converts {
            offer.push(candidate);
        }
    }
    let ranked = db.base_candidates();
    offer.sort_by_key(|commodity| {
        (
            Reverse(usage.get(commodity).copied().unwrap_or(0)),
            ranked
                .iter()
                .position(|target| target == commodity)
                .unwrap_or(usize::MAX),
        )
    });
    Ok(offer)
}

/// The Stocks tab's report shown as `view` asks: see the module doc.
///
/// `prices` is the journal's [`ReportPrices`] over the same `P` directives as
/// `explicit` (live quotes included). `scope.value_in` is ignored: the view's
/// `show_in` says what to show.
///
/// # Errors
/// [`ReportError::Unconvertible`] for a Show in target nothing in scope
/// converts into; [`ReportError::Decimal`] on overflow.
#[allow(clippy::too_many_arguments)] // each is one input of the journal or the request
pub fn shown_holdings(
    txns: &[Transaction],
    explicit: &(impl PriceSet + ?Sized),
    accounts: &[AccountDeclaration],
    commodity_tags: &[(Commodity, Vec<(String, String)>)],
    prices: &ReportPrices,
    scope: &HoldingsScope,
    view: &HoldingsView,
) -> Result<ShownHoldings, ReportError> {
    let inputs =
        HoldingsInputs::build_from(txns, explicit, accounts, commodity_tags)?.routed(prices);
    let codes = CurrencyCodes::from_tags(commodity_tags);
    let usage = usage(txns);
    let (rows, held) = scoped_securities(&inputs, scope)?;
    let quotes = quote_currencies(&inputs, &rows, &scope.as_of);
    let all = Groups::new(
        &rows,
        &held,
        |symbol| quotes.get(symbol).cloned(),
        &usage,
        prices.db(),
    );
    let present = all.currencies();
    let groups = all.kept(&view.filter, &codes);
    // Which currencies convert is a question, not a figure: the reports below
    // name the cost-implied prices their own conversions take.
    let rate_at = |from: &Commodity, to: &Commodity| -> Result<Option<Dec>, ReportError> {
        inputs.probe_rate(from, to, &scope.as_of)
    };
    let included: Vec<Commodity> = groups.currencies();
    let show_in = show_in_offer(
        &included,
        prices.db(),
        &usage,
        |commodity| is_money(&inputs, &commodity.0),
        |from, to| Ok(rate_at(from, to)?.is_some()),
    )?;
    let commodities = ReportCommodities {
        present,
        show_in,
        has_costs: false,
    };
    if let Some(target) = &view.show_in {
        admit(&included, target, |from, to| {
            Ok(rate_at(from, to)?.is_some())
        })?;
    }

    let facts = SoleFacts::new(&inputs, scope, &scope.as_of);
    let report_in = |currency: &Commodity, symbols: &BTreeSet<String>| {
        let pinned = HoldingsScope {
            value_in: Some(currency.clone()),
            selection: selection_of(symbols),
            ..scope.clone()
        };
        holdings_report_with(&inputs, &pinned, &facts)
    };

    let mut parts: Vec<HoldingsReport> = Vec::new();
    let mut unconverted: Vec<Commodity> = Vec::new();
    match &view.show_in {
        None if groups.by_currency.is_empty() => {
            // Nothing kept has a currency: one report, in the commodity the
            // engine would choose, the empty portfolio's real zero included.
            parts.push(holdings_report_with(
                &inputs,
                &HoldingsScope {
                    value_in: None,
                    selection: groups.uncurrencied(scope),
                    ..scope.clone()
                },
                &facts,
            )?);
        }
        None => {
            for (index, (currency, symbols)) in groups.by_currency.iter().enumerate() {
                let mut symbols = symbols.clone();
                if index == 0 {
                    // A holding with no price shows beside the first
                    // currency's, unpriced, as it always has.
                    symbols.extend(groups.unquoted.iter().cloned());
                }
                parts.push(report_in(currency, &symbols)?);
            }
        }
        Some(target) => {
            let mut converted: BTreeSet<String> = groups.unquoted.clone();
            let mut foreign: Vec<(&Commodity, &BTreeSet<String>, Dec)> = Vec::new();
            let mut apart: Vec<(&Commodity, &BTreeSet<String>)> = Vec::new();
            for (currency, symbols) in &groups.by_currency {
                if currency == target {
                    converted.extend(symbols.iter().cloned());
                    continue;
                }
                match rate_at(currency, target)? {
                    Some(rate) => {
                        converted.extend(symbols.iter().cloned());
                        foreign.push((currency, symbols, rate));
                    }
                    None => apart.push((currency, symbols)),
                }
            }
            let mut main = report_in(target, &converted)?;
            split_gains(&mut main, &foreign, |currency, symbols| {
                report_in(currency, symbols)
            })?;
            parts.push(main);
            for (currency, symbols) in apart {
                unconverted.push(currency.clone());
                parts.push(report_in(currency, symbols)?);
            }
        }
    }

    let (report, by_currency) = merge_stocks(parts);
    unconverted.sort();
    let mut from_costs = inputs.used_cost_prices();
    from_costs.sort();
    Ok(Shown {
        report,
        by_currency,
        commodities,
        meta: ReportMeta {
            unpriced: unconverted,
            from_costs,
        },
    })
}

/// Whether two values of one holding are the same but for the rounding of a
/// converted figure ([`mul_converting`]): within a millionth of it.
fn same_value(a: Dec, b: Dec) -> bool {
    a == b
        || a.sub(b)
            .and_then(Dec::abs)
            .and_then(|gap| Ok(gap.mul(Dec::new(1_000_000, 0))? <= a.abs()?))
            .unwrap_or(false)
}

/// Split each gain of `main` (shown in its base) whose holding is quoted in
/// one of `foreign`'s currencies into its price and currency parts: the price
/// gain is the gain in the quote currency (`report_in` that currency for the
/// group's symbols) at the valuation date's `rate`, and the currency gain the
/// rest. The totals' split sums the same rows the gain total does, a row in
/// the base counting all of its gain as price gain.
///
/// The split reads the shown value as the quote currency's value at `rate`,
/// which makes the currency gain exactly what the rate's move since purchase
/// did to the cost. A holding with a price of its own in the base (`P AAPL
/// $185` beside a newer `P AAPL €190`) is valued at that price instead, and
/// the rate takes no part in its value: its gain has no such split, so it gets
/// none, and neither do the totals, rather than a currency gain that is
/// really the gap between two prices.
fn split_gains(
    main: &mut HoldingsReport,
    foreign: &[(&Commodity, &BTreeSet<String>, Dec)],
    report_in: impl Fn(&Commodity, &BTreeSet<String>) -> Result<HoldingsReport, ReportError>,
) -> Result<(), ReportError> {
    if foreign.is_empty() {
        return Ok(());
    }
    // Per symbol: its gain and market value in its quote currency, and the
    // quote currency's rate into the base.
    let mut quoted: BTreeMap<String, (Option<Dec>, Option<Dec>, Dec)> = BTreeMap::new();
    for (currency, symbols, rate) in foreign {
        for holding in report_in(currency, symbols)?.holdings {
            quoted.insert(holding.symbol, (holding.gain, holding.market_value, *rate));
        }
    }
    let mut price_total = Some(Dec::zero());
    let mut currency_total = Some(Dec::zero());
    for holding in &mut main.holdings {
        let Some(gain) = holding.gain else {
            continue; // not in the gain total either
        };
        let (price, currency) = match quoted.get(&holding.symbol) {
            None => (Some(gain), Some(Dec::zero())),
            Some((quoted_gain, quoted_value, rate)) => {
                let through_quote = match (holding.market_value, quoted_value) {
                    (Some(shown), Some(quoted)) => {
                        same_value(shown, mul_converting(*quoted, *rate)?)
                    }
                    _ => false,
                };
                let price = match quoted_gain {
                    Some(quoted) if through_quote => Some(mul_converting(*quoted, *rate)?),
                    _ => None,
                };
                let currency = price.map(|price| gain.sub(price)).transpose()?;
                holding.price_gain = price;
                holding.currency_gain = currency;
                (price, currency)
            }
        };
        price_total = match (price_total, price) {
            (Some(sum), Some(part)) => Some(sum.add(part)?),
            _ => None,
        };
        currency_total = match (currency_total, currency) {
            (Some(sum), Some(part)) => Some(sum.add(part)?),
            _ => None,
        };
    }
    if main
        .holdings
        .iter()
        .any(|holding| quoted.contains_key(&holding.symbol))
    {
        main.totals.price_gain = price_total;
        main.totals.currency_gain = currency_total;
    }
    let (gainers, losers) = top_movers(&main.holdings);
    main.top_gainers = gainers;
    main.top_losers = losers;
    Ok(())
}

/// One report from the per-currency `parts` (the first is the report's own
/// base), with each part's totals.
fn merge_stocks(
    parts: Vec<HoldingsReport>,
) -> (HoldingsReport, Vec<CurrencyTotals<HoldingsTotals>>) {
    let mut parts = parts.into_iter();
    let Some(mut report) = parts.next() else {
        unreachable!("one report at least");
    };
    let mut by_currency = vec![CurrencyTotals {
        currency: Commodity(report.base.clone()),
        totals: report.totals.clone(),
    }];
    let mut merged = false;
    for part in parts {
        if part.holdings.is_empty() && part.closed.is_empty() {
            continue;
        }
        merged = true;
        by_currency.push(CurrencyTotals {
            currency: Commodity(part.base.clone()),
            totals: part.totals,
        });
        report.holdings.extend(part.holdings);
        report.closed.extend(part.closed);
        report.warnings.extend(part.warnings);
    }
    if merged {
        let (gainers, losers) = top_movers(&report.holdings);
        report.top_gainers = gainers;
        report.top_losers = losers;
    }
    (report, by_currency)
}

/// The Stocks tab's chart shown as `view` asks: as recorded, the holdings in
/// the first currency of [`shown_holdings`]' report; under Show in, every
/// holding that converts. The holdings left out are named by currency in
/// [`ShownSeries::not_shown`]. With the flows behind it, for a benchmark.
///
/// # Errors
/// As [`shown_holdings`].
#[allow(clippy::too_many_arguments)] // each is one input of the journal or the request
pub fn shown_holdings_series(
    txns: &[Transaction],
    explicit: &(impl PriceSet + ?Sized),
    accounts: &[AccountDeclaration],
    commodity_tags: &[(Commodity, Vec<(String, String)>)],
    prices: &ReportPrices,
    scope: &HoldingsScope,
    view: &HoldingsView,
    window: &SeriesWindow,
) -> Result<(ShownSeries, HoldingsFlows), ReportError> {
    let inputs =
        HoldingsInputs::build_from(txns, explicit, accounts, commodity_tags)?.routed(prices);
    let codes = CurrencyCodes::from_tags(commodity_tags);
    let usage = usage(txns);
    let (rows, held) = scoped_securities(&inputs, scope)?;
    let quotes = quote_currencies(&inputs, &rows, &scope.as_of);
    let groups = Groups::new(
        &rows,
        &held,
        |symbol| quotes.get(symbol).cloned(),
        &usage,
        prices.db(),
    )
    .kept(&view.filter, &codes);
    let (pinned, not_shown) = chart_scope(scope, view, &groups, |from, to| {
        Ok(inputs.probe_rate(from, to, &scope.as_of)?.is_some())
    })?;
    let (series, flows) = series_and_flows_from(&inputs, &pinned, window, true)?;
    Ok((ShownSeries { series, not_shown }, flows.unwrap_or_default()))
}

/// The scope a chart of `groups` is drawn over, and the currencies it leaves
/// out: as recorded the first group (with the unpriced rows), under Show in
/// every group that `converts` into the target.
///
/// # Errors
/// [`ReportError::Unconvertible`] for a Show in target nothing kept converts
/// into, as [`shown_holdings`].
fn chart_scope(
    scope: &HoldingsScope,
    view: &HoldingsView,
    groups: &Groups,
    converts: impl Fn(&Commodity, &Commodity) -> Result<bool, ReportError>,
) -> Result<(HoldingsScope, Vec<Commodity>), ReportError> {
    if let Some(target) = &view.show_in {
        admit(&groups.currencies(), target, &converts)?;
    }
    if groups.by_currency.is_empty() {
        return Ok((
            HoldingsScope {
                value_in: view.show_in.clone(),
                selection: groups.uncurrencied(scope),
                ..scope.clone()
            },
            Vec::new(),
        ));
    }
    let pin = |currency: &Commodity, rows: BTreeSet<String>| HoldingsScope {
        value_in: Some(currency.clone()),
        selection: selection_of(&rows),
        ..scope.clone()
    };
    Ok(match &view.show_in {
        None => {
            let (first, rows) = &groups.by_currency[0];
            let mut rows = rows.clone();
            rows.extend(groups.unquoted.iter().cloned());
            let others = groups.by_currency[1..]
                .iter()
                .map(|(currency, _)| currency.clone())
                .collect();
            (pin(first, rows), others)
        }
        Some(target) => {
            let mut rows = groups.unquoted.clone();
            let mut apart = Vec::new();
            for (currency, members) in &groups.by_currency {
                if currency == target || converts(currency, target)? {
                    rows.extend(members.iter().cloned());
                } else {
                    apart.push(currency.clone());
                }
            }
            apart.sort();
            (pin(target, rows), apart)
        }
    })
}

/// The currency an Other row's balance is in: each currency in it as itself,
/// each other commodity (`1 HOUSE`) as the commodity of its latest price at
/// `as_of` (hledger's `-V`), followed a few hops while that is no currency
/// either and has a price of its own. One currency → it; a commodity with no
/// price at all, or several currencies (a mixed balance) → `None`, shown
/// beside the first currency's rows.
fn row_currency(
    balance: &crate::reports::MixedAmount,
    db: &PriceDb,
    as_of: &str,
    is_currency: impl Fn(&str) -> bool,
) -> Option<Commodity> {
    let mut found: Option<Commodity> = None;
    for (commodity, _) in balance.iter() {
        let mut currency = commodity.clone();
        for _ in 0..=super::engine::QUOTE_HOPS {
            if is_currency(&currency.0) {
                break;
            }
            match db.lookup(&currency, as_of) {
                Some(price) if price.commodity != commodity => currency = price.commodity.clone(),
                _ => break,
            }
        }
        if currency == *commodity && !is_currency(&commodity.0) {
            return None; // no price at all
        }
        match &found {
            None => found = Some(currency),
            Some(seen) if *seen == currency => {}
            Some(_) => return None,
        }
    }
    found
}

/// The Other tab's report shown as `view` asks: rows grouped by the currency
/// their balance is in ([`row_currency`]), each group valued in its own as
/// recorded, or everything in the Show in target. A row nothing converts into
/// the target stays in its own currency.
///
/// # Errors
/// As [`shown_holdings`].
#[allow(clippy::too_many_arguments)] // each is one input of the journal or the request
pub fn shown_other_holdings(
    txns: &[Transaction],
    explicit: &(impl PriceSet + ?Sized),
    accounts: &[AccountDeclaration],
    commodity_tags: &[(Commodity, Vec<(String, String)>)],
    scope: &HoldingsScope,
    view: &HoldingsView,
) -> Result<ShownOtherHoldings, ReportError> {
    let inputs = OtherInputs::build_with(txns, explicit, accounts, commodity_tags)?;
    let codes = CurrencyCodes::from_tags(commodity_tags);
    let usage = usage(txns);
    let balances = inputs.row_balances(scope, &scope.as_of)?;
    let rows: BTreeSet<String> = balances.keys().cloned().collect();
    let currency_of = |row: &str| {
        balances.get(row).and_then(|balance| {
            row_currency(balance, inputs.db(), &scope.as_of, |c| {
                inputs.currencies().is_currency(c)
            })
        })
    };
    let all = Groups::new(&rows, &rows, currency_of, &usage, inputs.db());
    let present = all.currencies();
    let groups = all.kept(&view.filter, &codes);
    let converts = |from: &Commodity, to: &Commodity| -> Result<bool, ReportError> {
        Ok(from == to || inputs.db().route(from, to, &scope.as_of)?.is_some())
    };
    let included = groups.currencies();
    let show_in = show_in_offer(
        &included,
        inputs.db(),
        &usage,
        |commodity| inputs.currencies().is_currency(&commodity.0),
        converts,
    )?;
    let commodities = ReportCommodities {
        present,
        show_in,
        has_costs: false,
    };
    if let Some(target) = &view.show_in {
        admit(&included, target, converts)?;
    }
    let report_in = |currency: &Commodity, rows: &BTreeSet<String>| {
        inputs.report(&HoldingsScope {
            value_in: Some(currency.clone()),
            selection: selection_of(rows),
            ..scope.clone()
        })
    };
    let mut parts = Vec::new();
    let mut unconverted = Vec::new();
    match &view.show_in {
        None if groups.by_currency.is_empty() => {
            parts.push(inputs.report(&HoldingsScope {
                value_in: None,
                selection: groups.uncurrencied(scope),
                ..scope.clone()
            })?);
        }
        None => {
            for (index, (currency, members)) in groups.by_currency.iter().enumerate() {
                let mut members = members.clone();
                if index == 0 {
                    members.extend(groups.unquoted.iter().cloned());
                }
                parts.push(report_in(currency, &members)?);
            }
        }
        Some(target) => {
            let mut converted = groups.unquoted.clone();
            let mut apart = Vec::new();
            for (currency, members) in &groups.by_currency {
                if converts(currency, target)? {
                    converted.extend(members.iter().cloned());
                } else {
                    apart.push((currency, members));
                }
            }
            parts.push(report_in(target, &converted)?);
            for (currency, members) in apart {
                unconverted.push(currency.clone());
                parts.push(report_in(currency, members)?);
            }
        }
    }
    let (report, by_currency) = merge_other(parts);
    unconverted.sort();
    Ok(Shown {
        report,
        by_currency,
        commodities,
        meta: ReportMeta {
            unpriced: unconverted,
            from_costs: Vec::new(),
        },
    })
}

/// [`merge_stocks`] for the Other tab.
fn merge_other(
    parts: Vec<OtherHoldingsReport>,
) -> (
    OtherHoldingsReport,
    Vec<CurrencyTotals<super::other::OtherHoldingsTotals>>,
) {
    let mut parts = parts.into_iter();
    let Some(mut report) = parts.next() else {
        unreachable!("one report at least");
    };
    let mut by_currency = vec![CurrencyTotals {
        currency: Commodity(report.base.clone()),
        totals: report.totals.clone(),
    }];
    for part in parts {
        if part.holdings.is_empty() {
            continue;
        }
        by_currency.push(CurrencyTotals {
            currency: Commodity(part.base.clone()),
            totals: part.totals,
        });
        report.holdings.extend(part.holdings);
        report.warnings.extend(part.warnings);
    }
    (report, by_currency)
}

/// The Other tab's chart shown as `view` asks, as [`shown_holdings_series`]
/// draws the Stocks one.
///
/// # Errors
/// As [`shown_holdings`].
#[allow(clippy::too_many_arguments)] // each is one input of the journal or the request
pub fn shown_other_holdings_series(
    txns: &[Transaction],
    explicit: &(impl PriceSet + ?Sized),
    accounts: &[AccountDeclaration],
    commodity_tags: &[(Commodity, Vec<(String, String)>)],
    scope: &HoldingsScope,
    view: &HoldingsView,
    window: &SeriesWindow,
) -> Result<ShownSeries, ReportError> {
    let inputs = OtherInputs::build_with(txns, explicit, accounts, commodity_tags)?;
    let codes = CurrencyCodes::from_tags(commodity_tags);
    let usage = usage(txns);
    let balances = inputs.row_balances(scope, &scope.as_of)?;
    let rows: BTreeSet<String> = balances.keys().cloned().collect();
    let groups = Groups::new(
        &rows,
        &rows,
        |row| {
            balances.get(row).and_then(|balance| {
                row_currency(balance, inputs.db(), &scope.as_of, |c| {
                    inputs.currencies().is_currency(c)
                })
            })
        },
        &usage,
        inputs.db(),
    )
    .kept(&view.filter, &codes);
    let (pinned, not_shown) = chart_scope(scope, view, &groups, |from, to| {
        Ok(inputs.db().route(from, to, &scope.as_of)?.is_some())
    })?;
    let series = inputs.series(&pinned, window)?;
    Ok(ShownSeries { series, not_shown })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(symbol: &str) -> Commodity {
        Commodity(symbol.to_string())
    }

    #[test]
    fn a_glyph_and_its_code_are_one_currency() {
        let codes = CurrencyCodes::default();
        assert!(same_currency(&codes, &c("€"), &c("EUR")));
        assert!(same_currency(&codes, &c("EUR"), &c("€")));
        assert!(same_currency(&codes, &c("$"), &c("USD")));
        assert!(!same_currency(&codes, &c("$"), &c("€")));
        assert!(!same_currency(&codes, &c("$"), &c("CAD")));
    }

    #[test]
    fn a_tagged_dollar_is_the_currency_its_tag_names() {
        let codes = CurrencyCodes::from_tags(&[(
            c("$"),
            vec![("currency".to_string(), "CAD".to_string())],
        )]);
        assert!(same_currency(&codes, &c("$"), &c("CAD")));
        assert!(same_currency(&codes, &c("CAD"), &c("$")));
        assert!(!same_currency(&codes, &c("$"), &c("USD")));
    }

    #[test]
    fn only_drops_what_has_no_price_and_except_keeps_it() {
        let codes = CurrencyCodes::default();
        let only = CommodityFilter::Only(BTreeSet::from([c("€")]));
        let except = CommodityFilter::Except(BTreeSet::from([c("€")]));
        assert!(keeps(&only, &codes, Some(&c("EUR"))));
        assert!(!keeps(&only, &codes, Some(&c("$"))));
        assert!(!keeps(&only, &codes, None));
        assert!(!keeps(&except, &codes, Some(&c("EUR"))));
        assert!(keeps(&except, &codes, Some(&c("$"))));
        assert!(keeps(&except, &codes, None));
    }
}
