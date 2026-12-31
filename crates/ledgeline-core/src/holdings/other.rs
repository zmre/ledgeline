//! Other holdings — everything you own that is neither a security nor cash: a
//! house, a car, a partnership interest, a receivable.
//!
//! This is the Holdings page's second tab, and it is a DIFFERENT ENGINE, not a
//! filter over [`super::engine`]. That one is keyed by commodity and its first
//! act is to drop every currency amount (`engine.rs`, the `Currencies::is_currency` skip in
//! `replay_pools`), so a house booked as `$150,000.00` produces no pool, no
//! symbol and no row — it is not hidden, it is structurally invisible. Here the
//! thing you own IS the account, and its value is that account's balance.
//!
//! What the two tabs share: the scope (`scope_accounts`), the `holdings:` tag
//! that splits them ([`super::classify`]), the `change %` arithmetic
//! (`engine::gain_pct`), and the wire shape of the trend
//! ([`HoldingsSeries`]) — so the chart component draws both with no new code.
//!
//! Valuation reads explicit `P` directives PLUS prices inferred from `@`/`@@`
//! cost annotations, the same set (and the same precedence) as
//! [`net_worth`](crate::reports::net_worth). It deliberately differs from the
//! balance sheet, which is explicit-`P`-only to match `hledger bs -V`: an
//! account whose only price evidence is the annotation on its own purchase
//! should still show that value, because otherwise the common case — one
//! `1 HOUSE @ $150,000` and nothing else — reads as unpriced.

use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, HashMap};

use crate::decimal::Dec;
use crate::model::{AccountDeclaration, AccountName, Commodity, Transaction};
use crate::price_table::PriceSet;
use crate::reports::{
    AccountType, AccountTypes, MixedAmount, PostingFilter, PriceDb, ReportError, ValuationMeta,
    account_decls_from, account_totals, bucket_label, declared_types, effective_date,
    infer_market_prices, last_n_buckets, value_at,
};
use crate::wire::{account_tag_map, inherited_account_tags};

use super::classify::{
    HoldingsClass, ValuationRole, declared_holdings_classes, declared_valuation_roles,
    resolve_holdings_class, resolve_valuation_role,
};
use super::commodities::Currencies;
use super::engine::{FallbackBase, gain_pct, scope_accounts};
use super::performance::attach_point_flows;
use super::series::{HoldingsPoint, HoldingsSeries};
use super::types::HoldingsScope;
use super::window::{SeriesWindow, series_dates};

/// One non-stock, non-cash asset account.
#[derive(Debug, Clone, PartialEq)]
pub struct OtherHolding {
    /// Full account path — the row's identity.
    pub account: String,
    /// The nearest declared `name:` tag (own, then ancestors), else the
    /// account's last segment.
    pub name: String,
    /// The balance AS WRITTEN, so the UI can show `1 HOUSE` next to its dollar
    /// value. Empty of anything but the base commodity for a dollar-booked
    /// asset, which is the common case.
    pub commodities: MixedAmount,
    /// Market value at `as_of` in the base commodity; `None` when any held
    /// commodity has no price route to the base (see
    /// [`OtherWarningKind::Unpriced`]).
    pub value: Option<Dec>,
    /// The same balance at COST (hledger `-B`), valued into the base.
    pub cost: Option<Dec>,
    /// `value − reference`, where the reference is `cost` for an all-time
    /// window and the value at the window start otherwise.
    pub change: Option<Dec>,
    /// `change / reference × 100` (display-boundary float); `None` when the
    /// reference is missing or non-positive.
    pub change_pct: Option<f64>,
    /// The commodity `value`, `cost` and `change` are in: the report's base,
    /// unless the Holdings page shows this row in its own currency
    /// ([`super::shown`]).
    pub currency: String,
}

/// Why a row could not be valued (or costed).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OtherWarningKind {
    /// No chain of prices reaches the base commodity (excluded from totals).
    Unpriced,
    /// The row's VALUE is fine but its at-cost basis holds a commodity with no
    /// route to the base, so `cost` and `change` read `None`. The value still
    /// counts toward the totals; only the cost and change columns go dark.
    ///
    /// Never emitted alongside [`Unpriced`](Self::Unpriced) for the same row: an
    /// unpriceable value already excludes the row wholesale and warns once, and
    /// a second warning about its cost would restate the first.
    UnpricedCost,
}

/// A scope-local warning surfaced alongside the rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OtherHoldingsWarning {
    /// The affected account.
    pub account: String,
    /// What went wrong.
    pub kind: OtherWarningKind,
    /// Human-readable detail.
    pub message: String,
}

/// Totals over the rows. `cost`/`change`/`change_pct` are PARTIAL on the same
/// rule as [`HoldingsTotals`](super::types::HoldingsTotals): they sum over only
/// the rows carrying the needed input, so one unpriced asset no longer blanks
/// the whole tab. Each is `None` only when its set is empty.
#[derive(Debug, Clone, PartialEq)]
pub struct OtherHoldingsTotals {
    /// Sum of priced values; unpriced rows excluded. An empty tab reports a
    /// real zero.
    pub value: Dec,
    /// Sum of cost over rows that have both a value and a cost.
    pub cost: Option<Dec>,
    /// Sum of `value − reference` over the qualifying rows.
    pub change: Option<Dec>,
    /// `change / reference-sum × 100` over the qualifying rows.
    pub change_pct: Option<f64>,
}

/// The full other-holdings report for a scope at `as_of`.
#[derive(Debug, Clone, PartialEq)]
pub struct OtherHoldingsReport {
    /// Snapshot date.
    pub as_of: String,
    /// Base valuation commodity.
    pub base: String,
    /// Rows, by value desc; unpriced last, then by account.
    pub holdings: Vec<OtherHolding>,
    /// Every account that could be a row, over the whole journal and ignoring
    /// the scope — the scope chooser's option list, sorted.
    ///
    /// The engine hands this over rather than letting the UI derive it because
    /// membership depends on the `holdings:` tag, and the SPA's account feed
    /// carries only `type:`. A UI-side approximation would offer a tagged house
    /// on neither tab and a `holdings: none` account on one it can never appear
    /// in.
    pub accounts: Vec<String>,
    /// Totals over the rows.
    pub totals: OtherHoldingsTotals,
    /// Scope-local warnings.
    pub warnings: Vec<OtherHoldingsWarning>,
}

/// Everything a snapshot reads that does not depend on `as_of`, hoisted so a
/// `count`-point series builds the price database, the type memo and the tag map
/// once rather than once per point (the shape [`super::engine::HoldingsInputs`]
/// exists for, and for the same measured reason).
pub struct OtherInputs<'a> {
    /// The journal's transactions without its counting units
    /// ([`Currencies::without_counting_units`]): a tally posted to an asset
    /// account is not part of what that account holds.
    txns: Cow<'a, [Transaction]>,
    db: PriceDb,
    types: AccountTypes,
    classes: BTreeMap<String, HoldingsClass>,
    roles: BTreeMap<String, ValuationRole>,
    account_tags: HashMap<&'a str, &'a [(String, String)]>,
    /// Each posting-bearing account mapped to the account that OWNS its row.
    /// Precomputed from the whole journal, so the tree shape — and therefore the
    /// row set — does not change as `as_of` moves.
    row_roots: BTreeMap<String, String>,
    /// Which commodities this journal uses as money ([`Currencies`]).
    currencies: Currencies,
    /// The base when there are no prices to choose one from ([`FallbackBase`]).
    fallback_base: FallbackBase,
}

impl<'a> OtherInputs<'a> {
    /// Build the inputs every Other-holdings question shares, once.
    ///
    /// # Errors
    /// Returns [`ReportError`] on decimal overflow while inferring prices.
    pub fn build(
        txns: &'a [Transaction],
        explicit_prices: &(impl PriceSet + ?Sized),
        accounts: &'a [AccountDeclaration],
    ) -> Result<Self, ReportError> {
        Self::build_with(txns, explicit_prices, accounts, &[])
    }

    /// [`OtherInputs::build`], reading the journal's commodity directives'
    /// tags: a symbol a `currency:` tag declares money is cash here, as
    /// everywhere ([`Currencies::with_currency_tags`]).
    ///
    /// # Errors
    /// As [`OtherInputs::build`].
    pub fn build_with(
        txns: &'a [Transaction],
        explicit_prices: &(impl PriceSet + ?Sized),
        accounts: &'a [AccountDeclaration],
        commodity_tags: &[(Commodity, Vec<(String, String)>)],
    ) -> Result<Self, ReportError> {
        let classes = declared_holdings_classes(accounts);
        let types = AccountTypes::from_declared(declared_types(&account_decls_from(accounts)));
        let currencies = Currencies::from_journal(txns, |account| types.resolve(account))
            .with_currency_tags(commodity_tags);
        let txns = currencies.without_counting_units(txns);
        // Inferred first so an explicit `P` wins a same-date tie — hledger's
        // precedence, and exactly the order `net_worth` combines them in.
        let db = PriceDb::with_inferred(&infer_market_prices(&txns)?, explicit_prices);
        let currencies = currencies.with_priced_codes(&db.targets_from(0));
        Ok(Self {
            db,
            roles: declared_valuation_roles(accounts),
            account_tags: account_tag_map(accounts),
            row_roots: row_roots(&txns, &classes, &types, &currencies),
            txns,
            classes,
            types,
            currencies,
            fallback_base: FallbackBase::default(),
        })
    }

    /// The account owning `account`'s row ([`row_roots`]); itself when it
    /// owns its own.
    fn row_root<'s>(&'s self, account: &'s str) -> &'s str {
        self.row_roots.get(account).map_or(account, String::as_str)
    }

    /// Every commodity the in-scope (and [`selected`](HoldingsScope::selection))
    /// rows hold at `scope.as_of` — the symbols a live quote could move.
    ///
    /// # Errors
    /// Returns [`ReportError`] on decimal overflow.
    pub fn held_commodities(
        &self,
        scope: &HoldingsScope,
    ) -> Result<BTreeSet<Commodity>, ReportError> {
        let base = self.base(scope);
        Ok(rows_at(self, scope, &scope.as_of, &base)?
            .into_iter()
            .flat_map(|row| {
                row.commodities
                    .iter()
                    .map(|(commodity, _)| commodity.clone())
                    .collect::<Vec<_>>()
            })
            .collect())
    }

    /// The commodity the whole report is denominated in.
    ///
    /// Unlike the stock engine's `choose_base`, there is nothing to optimize
    /// for: that one walks price candidates looking for the one that prices the
    /// most *symbols*, because a portfolio of securities has no inherent
    /// currency. These accounts are mostly denominated in the journal's own
    /// currency already, so the balance sheet's rule — caller's override, else
    /// the price database's base — is both simpler and what the rest of the app
    /// shows.
    fn base(&self, scope: &HoldingsScope) -> Commodity {
        scope
            .value_in
            .clone()
            .or_else(|| self.db.base_commodity().cloned())
            .unwrap_or_else(|| self.fallback_base.get(&self.txns, &self.currencies).clone())
    }
}

/// The parent path of `account`, or `None` for a single-segment root.
fn parent_of(account: &str) -> Option<&str> {
    account.rfind(':').map(|cut| &account[..cut])
}

/// Map every posting-bearing account to the account that owns its ROW.
///
/// A great many real journals split one asset across sibling accounts, because
/// that is how you carry a cost/market split without booking the asset as its
/// own commodity:
///
/// ```journal
/// assets:home:cost        ; what you paid
/// assets:home:unrealized  ; the mark against it
/// ```
///
/// Those are one house. Reported as two rows they are not merely untidy: they
/// sit apart once the table sorts by value, and each one's cost equals its own
/// balance, so both report a change of zero and the tab's whole subject
/// disappears.
///
/// Two rules, in order:
///
/// 1. **An explicit `holdings:` tag wins.** The nearest tagged ancestor-or-self
///    owns the row. Tagging is how you say "this subtree is one thing" when the
///    shape below is unusual.
/// 2. **Otherwise, roll up to a parent that is purely a container**: it has no
///    postings of its own, and its posting-bearing descendants that could
///    themselves be Other-tab rows are ALL direct children, of which there are
///    at least two.
///
/// Rule 2 is deliberately shallow — applied once, never iterated. That is what
/// keeps `assets:partnerships:angel-continuity` one row while leaving
/// `assets:partnerships` alone: the fund's children are leaves, but
/// `assets:partnerships`'s child is not, so the walk stops. And the "at least
/// two" clause is what stops a lone `assets:vehicles:car` from being relabelled
/// `assets:vehicles`, which would trade a name for nothing.
///
/// Both clauses of rule 2 look ONLY at accounts this tab could show. Merging
/// exists to reunite the halves of one holding, so a sibling that can never be
/// a row here — a cash account, a `holdings: none`/`stocks` subtree, a child
/// rule 1 already claimed — is not a half of anything. Counting one would merge
/// a LONE qualifying child into a row wearing the container's name, whose value
/// (the qualifying subtree only) disagrees with the container's real subtree
/// balance on the balance sheet.
fn row_roots(
    txns: &[Transaction],
    classes: &BTreeMap<String, HoldingsClass>,
    types: &AccountTypes,
    currencies: &Currencies,
) -> BTreeMap<String, String> {
    let posted: BTreeSet<&str> = txns
        .iter()
        .flat_map(|txn| txn.postings.iter())
        .map(|posting| posting.account.0.as_str())
        .collect();

    // Accounts that ever post a non-currency amount: untagged, those are the
    // Stocks tab's material (`is_other_holding`'s commodity rule), so they are
    // never Other-tab merge material either.
    let non_currency: BTreeSet<&str> = txns
        .iter()
        .flat_map(|txn| txn.postings.iter())
        .filter(|posting| {
            posting
                .amounts
                .iter()
                .any(|amount| !currencies.is_currency(&amount.commodity.0))
        })
        .map(|posting| posting.account.0.as_str())
        .collect();

    // Whether `account` could be one half of a rule-2 merge: untagged (a tag
    // anywhere up the chain means rule 1 owns it, or the tab excludes it), an
    // exact Asset, and never booked in a non-currency commodity. The date-free
    // counterpart of `is_other_holding`, which rule 2 must approximate here
    // because the tree shape is precomputed once for every `as_of`.
    let mergeable = |account: &str| {
        resolve_holdings_class(account, classes).is_none()
            && types.resolve(account) == Some(AccountType::Asset)
            && !non_currency.contains(account)
    };

    // Per candidate parent: how many MERGEABLE posting-bearing descendants it
    // has, and whether every one of them is a direct child.
    let mut descendants: BTreeMap<&str, (usize, bool)> = BTreeMap::new();
    for account in posted.iter().filter(|account| mergeable(account)) {
        let mut ancestor = parent_of(account);
        while let Some(name) = ancestor {
            let direct = parent_of(account) == Some(name);
            let entry = descendants.entry(name).or_insert((0, true));
            entry.0 += 1;
            entry.1 &= direct;
            ancestor = parent_of(name);
        }
    }

    posted
        .iter()
        .map(|account| {
            // 1 — the nearest explicitly tagged ancestor-or-self.
            let mut name: Option<&str> = Some(account);
            while let Some(current) = name {
                if classes.contains_key(current) {
                    return ((*account).to_string(), current.to_string());
                }
                name = parent_of(current);
            }
            // 2 — a container parent, once, and only for merge material.
            let root = Some(*account)
                .filter(|candidate| mergeable(candidate))
                .and_then(parent_of)
                .filter(|parent| !posted.contains(*parent))
                .filter(|parent| {
                    descendants
                        .get(*parent)
                        .is_some_and(|(count, all_direct)| *count >= 2 && *all_direct)
                })
                .unwrap_or(account);
            ((*account).to_string(), root.to_string())
        })
        .collect()
}

/// One holding's figures at a date, accumulated over its whole subtree.
struct RowFacts {
    account: String,
    commodities: MixedAmount,
    value: Option<Dec>,
    cost: Option<Dec>,
    /// Commodities in the row's BALANCE with no route to the base (value is
    /// `None`).
    unpriced: Vec<Commodity>,
    /// Commodities in the row's at-cost BASIS with no route to the base (cost
    /// is `None`). Disjoint failure from `unpriced`: a written-off asset's cost
    /// residue can be unpriceable while the surviving balance is plain base
    /// currency.
    unpriced_cost: UnpricedCost,
}

/// The commodities that leave a row's cost unknown, by why.
#[derive(Debug, Default)]
struct UnpricedCost {
    /// No route to the base at the as-of date, so at no date before it.
    as_of: Vec<Commodity>,
    /// A route to the base at the as-of date, but none on the day the cost
    /// was paid, at whose rate it converts ([`CostSide`]).
    when_paid: Vec<Commodity>,
}

impl UnpricedCost {
    fn is_empty(&self) -> bool {
        self.as_of.is_empty() && self.when_paid.is_empty()
    }
}

/// Value `ma` in `base`, refusing a PARTIAL answer: if any commodity has no
/// route to the base, the caller gets `None` plus the offending commodities.
///
/// The balance sheet keeps the unpriced remainder visible in a mixed amount
/// instead, which is right for a report whose columns are mixed amounts. Here a
/// row is one number, and a number that silently omits part of the asset it
/// claims to describe is the "plausible figure instead of an error" failure this
/// codebase already refuses elsewhere.
fn value_or_nothing(
    ma: &MixedAmount,
    base: &Commodity,
    db: &PriceDb,
    as_of: &str,
) -> Result<(Option<Dec>, Vec<Commodity>), ReportError> {
    let mut meta = ValuationMeta::default();
    let priced = value_at(ma, base, db, as_of, Some(&mut meta))?;
    if meta.unpriced.is_empty() {
        Ok((Some(priced), Vec::new()))
    } else {
        Ok((None, meta.unpriced))
    }
}

/// A row's balance AT COST (hledger `-B`), kept so that each cost converts
/// into the base at the rate on the date it was paid, as the Stocks tab
/// converts a basis: a house bought for €300,000.00 when a euro was $1.20
/// cost $360,000.00, whatever the euro is worth now (`hledger -B
/// --value=then,$`).
#[derive(Debug, Default)]
struct CostSide {
    /// Money in another commodity than the base, and a cost written in
    /// anything, by the date it was paid: `(commodity, date)` → quantity.
    dated: BTreeMap<(Commodity, String), Dec>,
    /// The rest, valued at the as-of date like the balance: the base itself,
    /// which needs no rate, and a commodity held at no cost (`1 TRACTOR`),
    /// whose price is the asset's own rather than an exchange rate.
    undated: MixedAmount,
}

impl CostSide {
    /// Add those of `posting`'s amounts `scope` counts, at cost, paid on
    /// `date`.
    fn add(
        &mut self,
        posting: &crate::model::Posting,
        date: &str,
        base: &Commodity,
        currencies: &Currencies,
        scope: &HoldingsScope,
    ) -> Result<(), ReportError> {
        for amount in posting
            .amounts_at_cost()
            .filter(|amount| scope.counts(&posting.account.0, &amount.commodity.0))
        {
            let (commodity, quantity) = amount.at_cost_basis()?;
            let costed = *commodity != amount.commodity;
            if *commodity != *base && (costed || currencies.is_currency(&commodity.0)) {
                let key = (commodity.clone(), date.to_string());
                let slot = self.dated.entry(key).or_insert_with(Dec::zero);
                *slot = slot.add(quantity)?;
            } else {
                self.undated.accumulate(commodity, quantity)?;
            }
        }
        Ok(())
    }

    /// The cost in `base`, each dated amount at its own date's rate and the
    /// rest at `as_of`'s, refusing a partial answer as [`value_or_nothing`]
    /// does.
    fn value(
        &self,
        base: &Commodity,
        db: &PriceDb,
        as_of: &str,
    ) -> Result<(Option<Dec>, UnpricedCost), ReportError> {
        let mut now = ValuationMeta::default();
        let mut then = ValuationMeta::default();
        let mut undated = self.undated.clone();
        undated.drop_zeros();
        let mut total = value_at(&undated, base, db, as_of, Some(&mut now))?;
        for ((commodity, date), quantity) in &self.dated {
            if quantity.is_zero() {
                continue;
            }
            let mut amount = MixedAmount::new();
            amount.accumulate(commodity, *quantity)?;
            total = total.add(value_at(&amount, base, db, date, Some(&mut then))?)?;
        }
        if now.unpriced.is_empty() && then.unpriced.is_empty() {
            return Ok((Some(total), UnpricedCost::default()));
        }
        // A price stays in effect once declared, so what has no rate on the
        // as-of date had none when it was paid either: say so as of that date.
        let mut unpriced = UnpricedCost {
            as_of: now.unpriced,
            when_paid: Vec::new(),
        };
        for commodity in then.unpriced {
            let mut unit = MixedAmount::new();
            unit.accumulate(&commodity, Dec::new(1, 0))?;
            let (rate_now, _) = value_or_nothing(&unit, base, db, as_of)?;
            match rate_now {
                Some(_) => unpriced.when_paid.push(commodity),
                None if !unpriced.as_of.contains(&commodity) => unpriced.as_of.push(commodity),
                None => {}
            }
        }
        unpriced.as_of.sort();
        Ok((None, unpriced))
    }
}

/// The nearest declared `name:` for `account`, else its last path segment.
fn display_name(account: &str, tags: &HashMap<&str, &[(String, String)]>) -> String {
    let name = AccountName(account.to_string());
    inherited_account_tags(&name, tags)
        .into_iter()
        .find(|(key, value)| key == "name" && !value.trim().is_empty())
        .map(|(_, value)| value.trim().to_string())
        .unwrap_or_else(|| {
            account
                .rsplit(':')
                .next()
                .unwrap_or(account)
                .trim()
                .to_string()
        })
}

/// Whether an account holding `commodities` belongs on this tab, ignoring scope
/// and date.
///
/// Two rules, both of which must hold:
/// 1. an effective account type of EXACTLY [`AccountType::Asset`] — `Cash` folds
///    into `Asset` under `is_account_type`, so the loose test would drag in every
///    `type:C` account, which is precisely what this tab excludes;
/// 2. a `holdings:` class of `other`, or no class AND no non-currency commodity.
///
/// One function because [`rows_at`] and [`candidate_accounts`] must agree: an
/// account the scope chooser offers but the table can never show is a dead
/// option, and one the table shows but the chooser omits cannot be deselected.
fn is_other_holding(inputs: &OtherInputs<'_>, account: &str, commodities: &MixedAmount) -> bool {
    if inputs.types.resolve(account) != Some(AccountType::Asset) {
        return false;
    }
    match resolve_holdings_class(account, &inputs.classes) {
        Some(HoldingsClass::Other) => true,
        Some(HoldingsClass::Stocks | HoldingsClass::None) => false,
        None => commodities
            .iter()
            .all(|(commodity, _)| inputs.currencies.is_currency(&commodity.0)),
    }
}

/// Every account that could ever be a row, over the WHOLE journal and ignoring
/// the scope — what the scope chooser offers.
///
/// Neither scope- nor date-filtered, deliberately, and for the reason
/// `view.ts`'s `stockAccounts` gives on the Stocks tab: an option that vanishes
/// the moment you deselect it, or when you travel back a month, cannot be used
/// to compose a scope.
///
/// Membership is per-posting EVER-HELD, the `stock_accounts` semantics, not the
/// lifetime NET balance. A disposed asset nets to exactly zero over the whole
/// journal, yet it is still a row at any `as_of` before the disposal — and a
/// row the table shows that the chooser omits cannot be deselected. Summing
/// each posting's ABSOLUTE amount gives `is_other_holding` every commodity the
/// account ever held, not just what survived the netting.
fn candidate_accounts(inputs: &OtherInputs<'_>) -> Result<Vec<String>, ReportError> {
    // Row ROOTS, deduped — the chooser must offer the same thing the table shows
    // it, or a holding the reader can see is one they cannot deselect. `BTreeSet`
    // both dedupes the siblings that share a root and keeps the list sorted.
    Ok(ever_held(inputs, None)?
        .into_iter()
        .map(|account| {
            inputs
                .row_roots
                .get(account)
                .cloned()
                .unwrap_or_else(|| account.to_string())
        })
        .collect::<BTreeSet<String>>()
        .into_iter()
        .collect())
}

/// The accounts, of those with a part in a report over `scope` when there is
/// one, that ever held an other holding: each posting's ABSOLUTE amount is
/// summed, so an account that nets to zero over the journal still carries
/// every commodity it ever held into [`is_other_holding`].
fn ever_held<'s>(
    inputs: &'s OtherInputs<'_>,
    scope: Option<&HoldingsScope>,
) -> Result<BTreeSet<&'s str>, ReportError> {
    let keep = |account: &str, commodities: &MixedAmount| {
        scope.is_none_or(|scope| {
            scope.includes(account)
                && scope.selects(inputs.row_root(account))
                && commodities
                    .iter()
                    .any(|(commodity, _)| scope.counts(account, &commodity.0))
        })
    };
    let mut gross: BTreeMap<&str, MixedAmount> = BTreeMap::new();
    for posting in inputs.txns.iter().flat_map(|txn| txn.postings.iter()) {
        let entry = gross.entry(posting.account.0.as_str()).or_default();
        for amount in &posting.amounts {
            entry.accumulate(&amount.commodity, amount.quantity.abs()?)?;
        }
    }
    Ok(gross
        .into_iter()
        .filter_map(|(account, mut commodities)| {
            commodities.drop_zeros();
            (!commodities.is_zero()
                && keep(account, &commodities)
                && is_other_holding(inputs, account, &commodities))
            .then_some(account)
        })
        .collect())
}

/// The date of the first transaction, on or before `scope.as_of`, that posts to
/// an in-scope account this tab reports — where an "all time" Other chart
/// starts. `None` when nothing in scope ever qualified.
///
/// Membership is [`candidate_accounts`]' ever-held test, so the chart's first
/// point and the scope chooser's options agree about which accounts count.
///
/// # Errors
/// Returns [`ReportError`] on decimal overflow.
pub fn first_other_holding_date(
    txns: &[Transaction],
    prices: &(impl PriceSet + ?Sized),
    accounts: &[AccountDeclaration],
    scope: &HoldingsScope,
) -> Result<Option<String>, ReportError> {
    OtherInputs::build(txns, prices, accounts)?.first_holding_date(scope)
}

impl OtherInputs<'_> {
    /// [`first_other_holding_date`] over inputs already built, so a series
    /// that starts at inception builds them once rather than twice.
    ///
    /// # Errors
    /// Returns [`ReportError`] on decimal overflow.
    pub fn first_holding_date(&self, scope: &HoldingsScope) -> Result<Option<String>, ReportError> {
        let qualifies = ever_held(self, Some(scope))?;
        Ok(self
            .txns
            .iter()
            .filter(|txn| txn.date.as_str() <= scope.as_of.as_str())
            .filter(|txn| {
                txn.postings.iter().any(|posting| {
                    qualifies.contains(posting.account.0.as_str())
                        && (posting.amounts.is_empty()
                            || posting.amounts.iter().any(|amount| {
                                scope.counts(&posting.account.0, &amount.commodity.0)
                            }))
                })
            })
            .map(|txn| txn.date.clone())
            .min())
    }
}

/// What `scope` counts of `held`, a balance of `account`.
fn kept_of(
    scope: &HoldingsScope,
    account: &str,
    held: &MixedAmount,
) -> Result<MixedAmount, ReportError> {
    let mut kept = MixedAmount::new();
    for (commodity, quantity) in held.iter() {
        if scope.counts(account, &commodity.0) {
            kept.accumulate(commodity, *quantity)?;
        }
    }
    Ok(kept)
}

/// Every in-scope other holding at `as_of`, unsorted: the accounts passing
/// [`is_other_holding`] that also hold a non-zero balance at `as_of` and sit
/// inside the scope.
fn rows_at(
    inputs: &OtherInputs<'_>,
    scope: &HoldingsScope,
    as_of: &str,
    base: &Commodity,
) -> Result<Vec<RowFacts>, ReportError> {
    let in_scope = scope_accounts(scope);
    let written = account_totals(
        &*inputs.txns,
        &PostingFilter {
            to: Some(as_of),
            ..PostingFilter::default()
        },
    )?;

    // Accumulate per ROW ROOT rather than per account, so an asset split across
    // sibling accounts is one holding. `held` is the whole subtree (the value);
    // `basis` takes only the accounts that are not a mark (the cost). The
    // difference between them IS the unrealized gain, which is the entire reason
    // the two are tracked apart.
    let mut held: BTreeMap<&str, MixedAmount> = BTreeMap::new();
    let mut basis: BTreeMap<&str, CostSide> = BTreeMap::new();
    // Each cost account, with the row its cost goes to.
    let mut cost_rows: HashMap<&str, &str> = HashMap::new();
    for (account, balance) in &written {
        let mut commodities = balance.clone();
        commodities.drop_zeros();
        if commodities.is_zero()
            || !in_scope(account)
            || !is_other_holding(inputs, account, &commodities)
        {
            continue;
        }
        // Whether it is a holding is a question about all of the account; what
        // is counted is what the scope keeps of it.
        let commodities = kept_of(scope, account, &commodities)?;
        if commodities.is_zero() {
            continue;
        }
        let root = inputs.row_root(account);
        // The holdings filter (`HoldingsScope::selection`) is keyed by the ROW,
        // so it applies after the roll-up: selecting a house selects both its
        // cost and its mark account.
        if !scope.selects(root) {
            continue;
        }
        held.entry(root).or_default().ma_add_assign(&commodities)?;

        // A mark contributes to value and NOT to cost. Everything else is money
        // in, taken at cost (hledger `-B`), which is also what keeps a
        // commodity-booked asset's basis at what was paid for it.
        if resolve_valuation_role(account, &inputs.roles) == ValuationRole::Cost {
            basis.entry(root).or_default();
            cost_rows.insert(account.as_str(), root);
        }
    }
    // The cost side posting by posting, so each cost keeps its own date.
    for txn in inputs.txns.iter() {
        for posting in &txn.postings {
            let date = effective_date(txn, posting);
            if date > as_of {
                continue;
            }
            if let Some(root) = cost_rows.get(posting.account.0.as_str())
                && let Some(side) = basis.get_mut(root)
            {
                side.add(posting, date, base, &inputs.currencies, scope)?;
            }
        }
    }

    let mut rows = Vec::with_capacity(held.len());
    for (root, mut commodities) in held {
        commodities.drop_zeros();
        if commodities.is_zero() {
            continue;
        }
        let (value, unpriced) = value_or_nothing(&commodities, base, &inputs.db, as_of)?;
        // No cost side at all means the holding is ALL mark — nothing was ever
        // recorded as money in — so its cost is unknown rather than zero, and it
        // drops out of the cost and change totals instead of claiming an
        // infinite gain. A cost side that EXISTS but cannot be priced is the
        // same `None` with a different cause, so the offending commodities are
        // kept for the warning rather than discarded.
        let (cost, unpriced_cost) = match basis.get(root) {
            Some(side) => side.value(base, &inputs.db, as_of)?,
            None => (None, UnpricedCost::default()),
        };
        rows.push(RowFacts {
            account: root.to_string(),
            commodities,
            value,
            cost,
            unpriced,
            unpriced_cost,
        });
    }
    Ok(rows)
}

/// Non-stock, non-cash assets for the scoped journal as of `scope.as_of`.
///
/// `scope.gain_since` means here exactly what it means on the Stocks tab
/// (`HoldingsScope::gain_since`): `None` measures change against the all-time
/// cost, `Some(start)` against the account's value at `start`. So a dollar-booked
/// van reports an all-time change of exactly zero — cost IS value — which is the
/// correct answer for an asset nobody has revalued, not a missing feature.
///
/// # Errors
/// Returns [`ReportError`] on decimal overflow or an unrecognized `holdings:`
/// class.
pub fn other_holdings(
    txns: &[Transaction],
    prices: &(impl PriceSet + ?Sized),
    accounts: &[AccountDeclaration],
    scope: &HoldingsScope,
) -> Result<OtherHoldingsReport, ReportError> {
    OtherInputs::build(txns, prices, accounts)?.report(scope)
}

impl OtherInputs<'_> {
    /// The price database this tab values with: `P` directives and the
    /// prices implied by costs.
    pub(crate) fn db(&self) -> &PriceDb {
        &self.db
    }

    /// Which commodities this journal uses as money.
    pub(crate) fn currencies(&self) -> &Currencies {
        &self.currencies
    }

    /// What each in-scope (and selected) row holds at `as_of`, as written,
    /// by row.
    ///
    /// # Errors
    /// Returns [`ReportError`] on decimal overflow.
    pub(crate) fn row_balances(
        &self,
        scope: &HoldingsScope,
        as_of: &str,
    ) -> Result<BTreeMap<String, MixedAmount>, ReportError> {
        Ok(rows_at(self, scope, as_of, &self.base(scope))?
            .into_iter()
            .map(|row| (row.account, row.commodities))
            .collect())
    }

    /// [`other_holdings`] over inputs already built.
    ///
    /// # Errors
    /// As [`other_holdings`].
    pub fn report(&self, scope: &HoldingsScope) -> Result<OtherHoldingsReport, ReportError> {
        let inputs = self;
        let base = inputs.base(scope);
        let rows = rows_at(inputs, scope, &scope.as_of, &base)?;

        // The windowed reference: each account's value at the window start, priced
        // as of the start.
        //
        // Three cases, and the difference between the last two matters. ABSENT from
        // this map = not held at `start`, which references zero: buying a car
        // mid-window shows the whole car as that window's change, which is what the
        // phrase has to mean if the rows are to sum to the total. Present-and-`Some`
        // = held and priced. Present-and-`None` = held at `start` but UNPRICEABLE
        // then, which propagates null rather than collapsing to zero — treating it
        // as zero would report the asset's entire current value as this window's
        // change, a fabricated number that looks perfectly plausible. Same
        // null-propagation the stock engine documents on `HoldingsScope::gain_since`.
        let opening: BTreeMap<String, Option<Dec>> = match scope.gain_since.as_deref() {
            Some(start) => rows_at(inputs, scope, start, &base)?
                .into_iter()
                .map(|row| (row.account, row.value))
                .collect(),
            None => BTreeMap::new(),
        };

        let mut holdings = Vec::with_capacity(rows.len());
        let mut warnings = Vec::new();
        let mut total_value = Dec::zero();
        let mut total_cost: Option<Dec> = None;
        let mut total_change: Option<Dec> = None;
        let mut total_reference: Option<Dec> = None;

        for row in rows {
            if !row.unpriced.is_empty() {
                let names: Vec<&str> = row.unpriced.iter().map(|c| c.0.as_str()).collect();
                warnings.push(OtherHoldingsWarning {
                    account: row.account.clone(),
                    kind: OtherWarningKind::Unpriced,
                    message: format!(
                        "{} holds {} with no price in {} as of {} — excluded from totals",
                        row.account,
                        names.join(", "),
                        base.0,
                        scope.as_of
                    ),
                });
            } else if !row.unpriced_cost.is_empty() {
                // Only when the value itself is priced: an unpriced value already
                // excluded the row and warned wholesale, and a second warning about
                // its (equally unpriceable) cost would restate the first.
                let names = |commodities: &[Commodity]| {
                    commodities
                        .iter()
                        .map(|c| c.0.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                };
                let mut causes = Vec::new();
                if !row.unpriced_cost.as_of.is_empty() {
                    causes.push(format!(
                        "{} with no price in {} as of {}",
                        names(&row.unpriced_cost.as_of),
                        base.0,
                        scope.as_of
                    ));
                }
                if !row.unpriced_cost.when_paid.is_empty() {
                    causes.push(format!(
                        "{} with no price in {} on the day it was paid",
                        names(&row.unpriced_cost.when_paid),
                        base.0
                    ));
                }
                warnings.push(OtherHoldingsWarning {
                    account: row.account.clone(),
                    kind: OtherWarningKind::UnpricedCost,
                    message: format!(
                        "{}'s cost includes {} — cost and change unknown",
                        row.account,
                        causes.join(", and ")
                    ),
                });
            }

            let reference = match scope.gain_since.as_deref() {
                // Absent = not held at the window start = a real zero; present-and-
                // `None` = held but unpriceable then, and stays `None`.
                Some(_) => opening
                    .get(&row.account)
                    .copied()
                    .unwrap_or_else(|| Some(Dec::zero())),
                None => row.cost,
            };
            let change = match (row.value, reference) {
                (Some(value), Some(reference)) => Some(value.sub(reference)?),
                _ => None,
            };
            let change_pct = match (change, reference) {
                (Some(change), Some(reference)) => gain_pct(change, reference),
                _ => None,
            };

            if let Some(value) = row.value {
                total_value = total_value.add(value)?;
                if let Some(cost) = row.cost {
                    total_cost = Some(match total_cost {
                        Some(sum) => sum.add(cost)?,
                        None => cost,
                    });
                }
                if let (Some(change), Some(reference)) = (change, reference) {
                    total_change = Some(match total_change {
                        Some(sum) => sum.add(change)?,
                        None => change,
                    });
                    total_reference = Some(match total_reference {
                        Some(sum) => sum.add(reference)?,
                        None => reference,
                    });
                }
            }

            holdings.push(OtherHolding {
                name: display_name(&row.account, &inputs.account_tags),
                account: row.account,
                commodities: row.commodities,
                value: row.value,
                cost: row.cost,
                change,
                change_pct,
                currency: base.0.clone(),
            });
        }

        // Value desc, unpriced last, then by account — the stock report's ordering,
        // so the two tables read the same way.
        holdings.sort_by(|a, b| match (a.value, b.value) {
            (None, None) => a.account.cmp(&b.account),
            (None, Some(_)) => Ordering::Greater,
            (Some(_), None) => Ordering::Less,
            (Some(av), Some(bv)) => bv.cmp(&av).then_with(|| a.account.cmp(&b.account)),
        });

        let totals = OtherHoldingsTotals {
            value: total_value,
            cost: total_cost,
            change: total_change,
            change_pct: match (total_change, total_reference) {
                (Some(change), Some(reference)) => gain_pct(change, reference),
                _ => None,
            },
        };
        Ok(OtherHoldingsReport {
            as_of: scope.as_of.clone(),
            base: base.0,
            holdings,
            accounts: candidate_accounts(inputs)?,
            totals,
            warnings,
        })
    }
}

/// Total other-holdings value (and cost) at each of the last `count` period
/// boundaries ending at `scope.as_of`, oldest first.
///
/// Returns the stock tab's [`HoldingsSeries`] unchanged so one chart component
/// draws both trends: `market_value` is the summed row values at each bucket
/// end, `basis` the summed costs. A `start` dates the first point exactly as
/// the stock series does ([`super::window::series_dates`]).
///
/// The base commodity is resolved ONCE from `scope.as_of` and every point pinned
/// to it, for [`holdings_series`](super::series::holdings_series)' reason: a
/// trend line whose units change partway along is worse than no trend.
///
/// # Errors
/// Returns [`ReportError`] on decimal overflow, a bad bucket key, or an
/// unrecognized `holdings:` class.
pub fn other_holdings_series(
    txns: &[Transaction],
    prices: &(impl PriceSet + ?Sized),
    accounts: &[AccountDeclaration],
    scope: &HoldingsScope,
    window: &SeriesWindow,
) -> Result<HoldingsSeries, ReportError> {
    OtherInputs::build(txns, prices, accounts)?.series(scope, window)
}

impl OtherInputs<'_> {
    /// [`other_holdings_series`] over inputs already built.
    ///
    /// # Errors
    /// As [`other_holdings_series`].
    pub fn series(
        &self,
        scope: &HoldingsScope,
        window: &SeriesWindow,
    ) -> Result<HoldingsSeries, ReportError> {
        let keys = last_n_buckets(&scope.as_of, window.interval, window.count)?;
        let dates = series_dates(&keys, &scope.as_of, window.start.as_deref())?;
        let base = self.base(scope);

        let mut has_basis = false;
        let mut points = Vec::with_capacity(keys.len());
        for (key, date) in keys.iter().zip(dates) {
            // One `account_totals` pass per point. The stock series went to some
            // length to avoid that (PERF-5b) because its per-point cost included
            // rebuilding the price database and re-sorting the journal; here those
            // are hoisted into `OtherInputs` and what remains is the aggregation
            // itself. If a profile ever says otherwise, the fix is `net_worth`'s
            // shape — bucket the postings once and prefix-sum — not a second
            // aggregation primitive.
            let rows = rows_at(self, scope, &date, &base)?;
            let mut market_value = Dec::zero();
            let mut basis: Option<Dec> = None;
            for row in rows {
                if let Some(value) = row.value {
                    market_value = market_value.add(value)?;
                    if let Some(cost) = row.cost {
                        basis = Some(match basis {
                            Some(sum) => sum.add(cost)?,
                            None => cost,
                        });
                    }
                }
            }
            if basis.is_some() {
                has_basis = true;
            }
            points.push(HoldingsPoint {
                date,
                bucket: key.clone(),
                label: bucket_label(key),
                market_value,
                basis,
                flow: Dec::zero(),
                return_pct: None,
            });
        }
        let flows = self.point_flows(scope, &points, &base)?;
        attach_point_flows(&mut points, &flows)?;
        Ok(HoldingsSeries {
            base: base.0,
            points,
            has_basis,
        })
    }
}

impl OtherInputs<'_> {
    /// Net money INTO the in-scope (and selected) rows during each point's
    /// bucket, `(previous point, point]`, in `base` — the Other tab's analogue
    /// of the Stocks engine's flows. Zero on the first point.
    ///
    /// A row here is an account balance, not a pool of shares with a cost per
    /// leg, so the flow is read from the OTHER side of each transaction: the
    /// money that left (or arrived in) the rest of the balance sheet. For every
    /// transaction posting to a member account, the flow is minus the sum of
    /// its legs on Asset/Cash/Liability accounts that are NOT members, each
    /// valued in `base` on the transaction's date. So:
    ///
    /// - buying a house from cash and a mortgage is the whole price in;
    /// - selling it is the proceeds out — including a gain booked only at the
    ///   sale, which the row's value never showed;
    /// - a revaluation (mark account against equity or income) and
    ///   depreciation (against an expense) touch no other balance-sheet
    ///   account, so they are NOT flows: they are the return;
    /// - an opening balance against equity is no flow either;
    /// - a transfer between two member rows nets to nothing, one to an
    ///   out-of-scope or unselected asset is a flow out.
    ///
    /// A counter-leg with no price route to `base` is left out.
    fn point_flows(
        &self,
        scope: &HoldingsScope,
        points: &[HoldingsPoint],
        base: &Commodity,
    ) -> Result<Vec<Dec>, ReportError> {
        let mut flows = vec![Dec::zero(); points.len()];
        let (Some(first), Some(last)) = (points.first(), points.last()) else {
            return Ok(flows);
        };
        let members = ever_held(self, Some(scope))?;
        let balance_sheet = |account: &str| {
            matches!(
                self.types.resolve(account),
                Some(AccountType::Asset | AccountType::Cash | AccountType::Liability)
            )
        };
        for txn in self.txns.iter() {
            let date = txn.date.as_str();
            if date <= first.date.as_str() || date > last.date.as_str() {
                continue;
            }
            if !txn
                .postings
                .iter()
                .any(|posting| members.contains(posting.account.0.as_str()))
            {
                continue;
            }
            let mut outside = MixedAmount::default();
            for posting in txn
                .postings
                .iter()
                .filter(|posting| balance_sheet(&posting.account.0))
            {
                // What the scope leaves out of an account in the report is
                // outside it too: dollars swapped for the euros it counts.
                let account = posting.account.0.as_str();
                let member = members.contains(account);
                for amount in &posting.amounts {
                    if !member || !scope.counts(account, &amount.commodity.0) {
                        outside.accumulate(&amount.commodity, amount.quantity)?;
                    }
                }
            }
            outside.drop_zeros();
            if outside.is_zero() {
                continue;
            }
            let (Some(value), _) = value_or_nothing(&outside, base, &self.db, date)? else {
                continue;
            };
            // The bucket ending at or after `date`; `date > first` makes it ≥ 1.
            let bucket = points.partition_point(|point| point.date.as_str() < date);
            if let Some(slot) = flows.get_mut(bucket) {
                *slot = slot.sub(value)?;
            }
        }
        Ok(flows)
    }
}
