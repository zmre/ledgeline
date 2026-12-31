//! Holdings report contracts — port of `web/src/lib/holdings/types.ts`.
//!
//! Plain, serde-free domain types (like [`crate::reports`]); the wire layer in
//! `ledgeline-server` maps them to camelCase JSON. Money is exact [`Dec`];
//! `gain_pct` is a display-boundary `f64` (so the report types are `PartialEq`
//! but not `Eq`).

use crate::decimal::Dec;
use crate::model::{Commodity, Tindex};
use crate::reports::account_matches;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

/// Holdings, each an account and a commodity in it: the commodities by
/// account.
pub type AccountCommodities = BTreeMap<String, BTreeSet<String>>;

/// Include vs. exclude semantics for a [`HoldingsScope`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScopeMode {
    /// Keep accounts matching the set (empty set = everything).
    Include,
    /// Drop accounts matching the set (empty set = everything).
    Exclude,
    /// Keep these commodities of these accounts and nothing else, whatever the
    /// set: a name stands for itself, not for what is under it. What a filter
    /// leaves is one of these.
    Exactly(Arc<AccountCommodities>),
}

/// The account subtree selection + valuation date a report is computed over.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HoldingsScope {
    /// Subtree roots (same subtree invariant as the journal filter).
    pub accounts: BTreeSet<String>,
    /// Include or exclude; `Include` + empty set = everything.
    pub mode: ScopeMode,
    /// Snapshot date (`YYYY-MM-DD`), inclusive.
    pub as_of: String,
    /// Optional gain-measurement window start (`YYYY-MM-DD`).
    ///
    /// `None` (the default) = all-time average-cost gain: per-holding
    /// `gain` = `market_value − basis`, exactly as before. `Some(start)`
    /// switches `gain`/`gain_pct` (and the portfolio totals + gainers/losers) to
    /// a windowed gain `market_value(as_of) − value_at_start`, where
    /// `value_at_start` is the position's market value at `start` (the shares
    /// held at `start`, priced as of `start`; `0` when not held then, and
    /// null-propagating when held-but-unpriced at `start`). `basis` is
    /// unaffected — it always stays the all-time average-cost basis.
    pub gain_since: Option<String>,
    /// The commodity to value the whole report in, overriding the automatic
    /// choice. Mirrors `NetWorthOpts::value_in` (and hledger's
    /// `--value=end,COMM`).
    ///
    /// `None` (the default) lets the engine choose — see
    /// `engine::choose_base`, which walks `PriceDb::base_candidates` and takes
    /// the first that actually prices the in-scope holdings. Set it when the
    /// caller knows better: the `/api/holdings` `valueIn` query param, or the
    /// journal's own `D` default-commodity directive.
    pub value_in: Option<Commodity>,
    /// The holdings filter: which ROWS the report counts, empty =
    /// every row. Keyed by the row identity of the engine reading the scope —
    /// commodity symbols for the Stocks engine ([`super::compute_holdings`],
    /// the series and the benchmark flows), row accounts for the Other engine
    /// ([`super::other_holdings`]) — mirroring the SPA's one `holdings` set,
    /// which holds whichever the open tab is keyed by.
    ///
    /// It narrows what is COUNTED, never how it is valued: the valuation base
    /// is still chosen from the whole account scope, so a filtered total is
    /// always a part of the unfiltered one, in the same commodity.
    pub selection: BTreeSet<String>,
    /// Which income accounts' credits are RETURN rather than new money when
    /// they fund an acquisition: a reinvested dividend, a
    /// staking reward. Income on any other account — an RSU vest to
    /// `income:rsu`, salary paid in shares — is money arriving from outside,
    /// a flow like a deposit. See [`ReturnIncome`].
    pub return_income: ReturnIncome,
}

/// The account-name filters that mark an income account's credits as RETURN
/// on the holdings they buy: an account is
/// one when it is income-typed AND its full name contains any filter,
/// case-insensitively. Default [`DEFAULT_RETURN_INCOME`].
///
/// By name, not type alone, because type alone cannot tell a dividend from an
/// RSU vest or a paycheck paid in shares, and counting those as return makes
/// a vest read as a huge gain. The filters are a setting
/// (`returnIncomeAccounts`), so a journal that books dividends as
/// `income:distributions` can say so.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReturnIncome(Vec<String>);

/// [`ReturnIncome`]'s default filters.
pub const DEFAULT_RETURN_INCOME: &[&str] = &["dividend", "staking"];

impl ReturnIncome {
    /// Filters from `patterns`: trimmed, lowercased, blanks dropped.
    pub fn new<S: AsRef<str>>(patterns: impl IntoIterator<Item = S>) -> Self {
        Self(
            patterns
                .into_iter()
                .map(|pattern| pattern.as_ref().trim().to_lowercase())
                .filter(|pattern| !pattern.is_empty())
                .collect(),
        )
    }

    /// No account's income is return: every income-funded buy is a flow.
    #[must_use]
    pub fn none() -> Self {
        Self(Vec::new())
    }

    /// Whether `account`'s name matches a filter. The caller checks the type.
    #[must_use]
    pub fn matches(&self, account: &str) -> bool {
        if self.0.is_empty() {
            return false;
        }
        let name = account.to_lowercase();
        self.0.iter().any(|pattern| name.contains(pattern.as_str()))
    }
}

impl Default for ReturnIncome {
    fn default() -> Self {
        Self::new(DEFAULT_RETURN_INCOME)
    }
}

impl HoldingsScope {
    /// Whether `account` is one the scope counts, some commodity of it at
    /// least.
    #[must_use]
    pub fn includes(&self, account: &str) -> bool {
        let under_a_root = || {
            self.accounts
                .iter()
                .any(|root| account_matches(root, account))
        };
        match &self.mode {
            ScopeMode::Include => self.accounts.is_empty() || under_a_root(),
            ScopeMode::Exclude => !under_a_root(),
            ScopeMode::Exactly(kept) => kept.contains_key(account),
        }
    }

    /// Whether the scope counts `commodity` in `account`, an account it
    /// [`includes`](Self::includes).
    #[must_use]
    pub fn counts(&self, account: &str, commodity: &str) -> bool {
        match &self.mode {
            ScopeMode::Include | ScopeMode::Exclude => true,
            ScopeMode::Exactly(kept) => kept
                .get(account)
                .is_some_and(|commodities| commodities.contains(commodity)),
        }
    }

    /// This scope over those of `kept` in an account it includes.
    #[must_use]
    pub fn narrowed(self, kept: &AccountCommodities) -> Self {
        let kept = kept
            .iter()
            .filter(|(account, _)| self.includes(account))
            .map(|(account, commodities)| (account.clone(), commodities.clone()))
            .collect();
        Self {
            accounts: BTreeSet::new(),
            mode: ScopeMode::Exactly(Arc::new(kept)),
            ..self
        }
    }

    /// Whether the [`selection`](Self::selection) keeps the row keyed `key`.
    #[must_use]
    pub fn selects(&self, key: &str) -> bool {
        self.selection.is_empty() || self.selection.contains(key)
    }
}

/// Where a holding's price came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PriceSource {
    /// A `P` price directive dated ≤ `as_of`.
    Directive,
    /// A usable cost annotation (the fallback when no directive prices it).
    Cost,
}

/// A holding's resolved price: a per-unit quantity in the base commodity, its
/// date, and its provenance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HoldingPrice {
    /// Per-unit price in the base commodity.
    pub qty: Dec,
    /// Date of the pricing directive / cost annotation.
    pub date: String,
    /// Directive vs. cost-annotation provenance.
    pub source: PriceSource,
}

/// One stock position in the scoped journal.
#[derive(Debug, Clone, PartialEq)]
pub struct Holding {
    /// The commodity symbol.
    pub symbol: String,
    /// The `name:` tag if seen, else the symbol.
    pub name: String,
    /// In-scope accounts currently holding shares (net > 0), sorted. Empty for a
    /// net-short position that no account holds any of.
    pub accounts: Vec<String>,
    /// Net shares held. Non-zero by construction (a fully sold-out position is
    /// dropped), but NOT necessarily positive: a symbol sold without ever being
    /// bought is reported net-short, because the balance sheet carries and values
    /// exactly those shares. See [`WarningKind::NegativeShares`].
    pub shares: Dec,
    /// Average-cost basis in the base commodity; `None` = tainted (some lot
    /// lacked a usable cost, or the pool went short so the opening lot is
    /// missing).
    pub basis: Option<Dec>,
    /// Date the current position was opened (reset on each full sell-out);
    /// `None` only if never bought in scope.
    pub first_basis_date: Option<String>,
    /// The resolved price, or `None` when unpriced.
    pub price: Option<HoldingPrice>,
    /// `shares × price`; `None` when unpriced.
    pub market_value: Option<Dec>,
    /// The UNREALISED gain: `market_value − basis`, or under a `gain_since`
    /// window its change over the window (value change, less money in and
    /// out, less [`Self::realised`]: hledger 2's `holdings -b` UGain).
    /// `None` when an input is missing.
    pub gain: Option<Dec>,
    /// `gain` over the capital it was earned on × 100 (display-boundary
    /// float): the basis, or under a window the value at its start plus the
    /// net cost added since (hledger's UGain%). `None` when that is not
    /// positive.
    pub gain_pct: Option<f64>,
    /// The gain realised by sales: each sale's proceeds less the basis that
    /// left with it (the average cost of the shares sold; on a lot book, the
    /// sold lots' own cost). All time, or inside the `gain_since` window.
    /// `None` when a sale's gain could not be known (sold from an unknown
    /// basis, or at a price with no rate to the base). `gain + realised` is
    /// hledger's `bal --gain`.
    pub realised: Option<Dec>,
    /// The commodity this row's money (basis, price, value, gains) is in:
    /// the report's `base`, or on a Holdings page showing each holding as
    /// recorded, the holding's own quote currency.
    pub currency: String,
    /// The part of [`Self::gain`] the security's own price made: its gain in
    /// the currency it is quoted in, converted at the valuation date's rate.
    /// Set only where the row is shown in another currency than its quote
    /// currency, and `None` when that gain is unknown.
    pub price_gain: Option<Dec>,
    /// The part of [`Self::gain`] the exchange rate made since purchase:
    /// `gain − price_gain`. Set exactly when [`Self::price_gain`] is.
    pub currency_gain: Option<Dec>,
}

/// A position with no shares left whose sales realised a gain over the
/// report's period (all time, or the `gain_since` window): it has no row, but
/// its realised gain counts in the totals, as hledger's `holdings` counts a
/// closed position's RGain.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClosedPosition {
    /// The commodity symbol.
    pub symbol: String,
    /// The `name:` tag if seen, else the symbol.
    pub name: String,
    /// The realised gain; `None` when unknowable (see [`Holding::realised`]).
    pub realised: Option<Dec>,
    /// The commodity the realised gain is in ([`Holding::currency`]).
    pub currency: String,
}

/// The kind of a scope-local holdings warning.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WarningKind {
    /// A lot was acquired without a usable cost annotation (basis unknown).
    MissingBasis,
    /// Net shares went negative (an opening position was likely never entered).
    ///
    /// The row is still reported, with its (negative) market value counted in
    /// `totals.market_value` and its `basis`/`gain` left `None`. Consumers that
    /// present a portfolio table are expected to hide such rows and say so —
    /// nobody "holds" −2 shares — but the totals must keep the value, or the
    /// portfolio stops reconciling with the balance sheet.
    NegativeShares,
    /// No market price or usable cost annotation (excluded from totals).
    Unpriced,
}

/// A scope-local warning surfaced alongside the holdings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HoldingsWarning {
    /// The affected symbol.
    pub symbol: String,
    /// What went wrong.
    pub kind: WarningKind,
    /// Human-readable detail.
    pub message: String,
    /// The transactions this warning is anchored to — 1-based [`Tindex`]es, in
    /// journal order, deduped. Never empty: a pool only exists because some
    /// transaction touched it.
    ///
    /// This is what lets a consumer flag the offending ROW rather than only
    /// naming the symbol, which is why `/api/diagnostics` can carry these
    /// warnings in the SPA's `Problem` shape (`{txnIndex, rule, severity,
    /// message}`) alongside the unbalanced/assertion findings.
    ///
    /// One warning can name several transactions:
    /// [`WarningKind::MissingBasis`] anchors to EVERY acquisition lot of the
    /// currently-held position whose cost was unusable, so a symbol bought
    /// cost-lessly three times flags three rows. The other two kinds anchor to
    /// exactly one: the transaction that took the running total negative
    /// ([`WarningKind::NegativeShares`], falling back to the latest touch when
    /// the pool opened short), and the latest transaction touching the symbol
    /// ([`WarningKind::Unpriced`] — pricing is a property of the position, not
    /// of any one lot).
    pub txns: Vec<Tindex>,
}

/// Portfolio-level totals. `basis`/`gain`/`gain_pct` are PARTIAL: they sum over
/// only the holdings that carry the needed inputs (a known basis / a reference,
/// plus a market value), so a single cost-less or unpriced row no longer blanks
/// the whole portfolio. Each is `None` only when its set is empty — every shown
/// holding excluded (an empty portfolio still reports a real zero).
#[derive(Debug, Clone, PartialEq)]
pub struct HoldingsTotals {
    /// Sum of priced market values (unpriced holdings excluded; net-short rows
    /// INCLUDED, negatively). Adding the scope's cash reproduces the valued
    /// balance sheet exactly.
    pub market_value: Dec,
    /// Sum of basis over priced holdings with a known basis; `None` only when
    /// none qualify (all shown holdings tainted/unpriced).
    pub basis: Option<Dec>,
    /// Sum of `market_value − reference` over the qualifying rows, or `None`.
    pub gain: Option<Dec>,
    /// `gain / reference-sum × 100` over the qualifying rows, or `None`.
    pub gain_pct: Option<f64>,
    /// Sum of the known realised gains, held rows and [`ClosedPosition`]s
    /// alike (no price needed); `None` only when there are some and none is
    /// known.
    pub realised: Option<Dec>,
    /// [`Self::gain`]'s price part ([`Holding::price_gain`]), summed over
    /// the same rows, a row shown in its own quote currency counting its
    /// whole gain. Set only when some row is shown in another currency than
    /// its quote currency, and `None` when one of those rows' split is
    /// unknown.
    pub price_gain: Option<Dec>,
    /// [`Self::gain`]'s currency part ([`Holding::currency_gain`]), summed
    /// over the same rows. Set exactly when [`Self::price_gain`] is.
    pub currency_gain: Option<Dec>,
}

/// The full holdings report for a scope at `as_of`.
#[derive(Debug, Clone, PartialEq)]
pub struct HoldingsReport {
    /// Snapshot date.
    pub as_of: String,
    /// Base valuation commodity (`PriceDb` base, else `"$"`).
    pub base: String,
    /// Holdings with `shares != 0`, sorted by market value desc (unpriced last,
    /// then by symbol).
    pub holdings: Vec<Holding>,
    /// Positions closed over the period that realised a gain (by symbol).
    pub closed: Vec<ClosedPosition>,
    /// Every account that could hold a security, over the whole journal and
    /// ignoring the scope — the scope chooser's option list, sorted.
    ///
    /// Engine-side rather than derived in the UI because a `holdings: other`
    /// account is not a stock account however many non-currency commodities it
    /// holds, and the SPA's account feed carries `type:` but no tags. Mirrors
    /// `OtherHoldingsReport::accounts`.
    pub accounts: Vec<String>,
    /// Portfolio totals.
    pub totals: HoldingsTotals,
    /// `gain_pct > 0` only, sorted desc, ≤ 5.
    pub top_gainers: Vec<Holding>,
    /// `gain_pct < 0` only, sorted asc, ≤ 5.
    pub top_losers: Vec<Holding>,
    /// Scope-local warnings.
    pub warnings: Vec<HoldingsWarning>,
}
