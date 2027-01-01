//! Native average-cost stock-holdings engine — a faithful port of the
//! golden-validated TypeScript under `web/src/lib/holdings`.
//!
//! Given a parsed journal's `transactions` + `prices` and a [`HoldingsScope`],
//! [`compute_holdings`] produces a per-symbol average-cost position report
//! (basis, market value, gains, warnings); [`holdings_series`] maps it over a
//! date series for the holdings-over-time trend.
//!
//! Design mirrors the TS layering and reuses the report engine's substrate:
//! - [`commodities`] — currency-vs-stock classification ([`Currencies`]), the
//!   counting units no holdings pass reports ([`counting_units`]), and which
//!   ISO-4217 code each currency stands for ([`CurrencyCodes`]).
//! - [`types`] — the serde-free report contracts.
//! - [`engine`] — the average-cost pool math (`compute_holdings`), reusing
//!   `reports::{PriceDb, account_matches}` and the non-normalizing `mul_raw`.
//! - [`series`] — `holdings_series`, reusing `reports::periods` bucket math.
//! - [`classify`] — the `holdings:` account tag that splits the page's two tabs.
//! - [`anchor`] — the value chart's y-axis range over a fixed horizon.
//! - [`performance`] — per-bucket flows and the time-weighted return chain.
//! - [`live`] — intraday quotes as same-day `P` directives.
//! - [`other`] — the ACCOUNT-keyed report behind the Other tab: houses, cars,
//!   partnership interests. A separate engine, not a filter over [`engine`];
//!   see its header for why a currency-denominated asset is invisible here.
//!
//! Money stays exact-decimal (`Dec`); every fallible op surfaces through
//! [`crate::reports::ReportError`] rather than unwrapping.

pub mod anchor;
pub mod benchmark;
pub mod classify;
pub mod commodities;
pub mod engine;
pub mod live;
pub mod other;
pub mod performance;
pub mod series;
pub mod shown;
pub mod types;
pub mod window;

#[cfg(test)]
mod counting_units_tests;
#[cfg(test)]
mod test_helpers;

pub use anchor::{AnchorHorizon, ValueRange, anchor_range, anchor_window};
pub use classify::{
    HOLDINGS_TAG, HoldingsClass, VALUATION_TAG, ValuationRole, declared_holdings_classes,
    declared_valuation_roles, parse_holdings_tag, parse_valuation_tag, resolve_holdings_class,
    resolve_valuation_role,
};
pub use commodities::{
    CURRENCY_TAG, Currencies, CurrencyCodes, QuoteCurrency, counting_units, currency_iso_code,
    parse_currency_tag, quote_currency,
};
pub(crate) use engine::held_securities;
pub use engine::{
    DatedFlow, HoldingsFlows, compute_holdings, first_holding_date, first_holding_date_with,
    holdings_flows, last_held_dates, last_held_dates_with, valuation_base,
};
pub use live::{LiveQuote, live_price_directives};
pub use other::{
    OtherHolding, OtherHoldingsReport, OtherHoldingsTotals, OtherHoldingsWarning, OtherInputs,
    OtherWarningKind, first_other_holding_date, other_holdings, other_holdings_series,
};
pub use performance::{ReturnRange, return_anchor_range};
pub use series::{HoldingsPoint, HoldingsSeries, holdings_series, holdings_series_and_flows};
pub use shown::{
    CurrencyTotals, HoldingsView, Shown, ShownHoldings, ShownOtherHoldings, ShownSeries,
    same_currency, shown_holdings, shown_holdings_series, shown_other_holdings,
    shown_other_holdings_series,
};
pub use types::{
    AccountCommodities, ClosedPosition, DEFAULT_RETURN_INCOME, Holding, HoldingPrice,
    HoldingsReport, HoldingsScope, HoldingsTotals, HoldingsWarning, PriceSource, ReturnIncome,
    ScopeMode, WarningKind,
};
pub use window::{SeriesWindow, auto_interval, series_count, series_dates};
