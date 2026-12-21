//! Average-cost stock-holdings engine — port of
//! `web/src/lib/holdings/engine.ts`.
//!
//! One average-cost pool per symbol across the WHOLE scope (not per account): an
//! in-scope→in-scope transfer nets to zero shares and zero basis impact. Basis
//! is kept in the valuation base commodity; a cost-less acquisition lot taints
//! the pool (`basis = None`) — we never guess a basis from price directives.
//!
//! Four movements are NOT ordinary acquisitions and are handled apart, because
//! reading them as one produced a confidently-wrong number:
//! - a **split** re-denominates an open position — it scales `shares` and leaves
//!   `basis`/`first_basis_date` alone (see [`is_redenomination`]);
//! - a **same-transaction round trip** at two different prices is not the pure
//!   transfer its zero net makes it look like (see [`is_pure_transfer`]);
//! - a pool that ever goes **negative** is tainted for good: the lot that was
//!   oversold was never entered, so nothing bought later has a knowable average
//!   cost. A pool that is STILL negative at `as_of` is reported all the same —
//!   its market value is real on the balance sheet, so withholding it left
//!   `Σ market_value + cash` disagreeing with net worth (see
//!   [`compute_holdings`]); presentation is the SPA's business, not the engine's;
//! - a **return of capital** (cash out of a one-security account) reduces basis.
//!
//! Under a `gain_since` window the gain is `mv(as_of) − mv(start) − flows`, so
//! money paid in or taken out moves the baseline instead of masquerading as a
//! gain (see `reference_of` in [`compute_holdings`]).
//!
//! All money math is exact [`Dec`], reusing the same non-normalizing multiply
//! (`reports::prices::mul_raw`) as the valuation engine so the ported numbers
//! line up with the TS `domain/money` representation bit-for-bit. The only
//! rounding is the half-even sell reduction (`div_round_half_even`), matching the
//! TS `divRoundHalfEven`.

use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::{Mutex, PoisonError};

use crate::decimal::{Dec, DecError};
use crate::model::{AccountDeclaration, Commodity, Cost, CostKind, Tindex, Transaction};
use crate::price_table::PriceSet;
use crate::reports::account_types::{
    AccountTypes, account_decls_from, declared_types, is_account_type,
};
use crate::reports::prices::{div_round_half_even, mul_raw, per_unit_from_total, pow10};
use crate::reports::{
    AccountType, FromCost, MixedAmount, PostingFilter, PriceDb, ReportError, ReportPrices,
    ValuationMeta, account_matches, account_totals, infer_market_prices, value_at,
};
use crate::wire::{account_tag_map, inherited_account_tags};

use super::classify::{HoldingsClass, declared_holdings_classes, resolve_holdings_class};
use super::commodities::Currencies;
use super::types::{
    ClosedPosition, Holding, HoldingPrice, HoldingsReport, HoldingsScope, HoldingsTotals,
    HoldingsWarning, PriceSource, ReturnIncome, ScopeMode, WarningKind,
};

/// Rescale both operands to a common precision and return the mantissa pair
/// (port of the TS `commonMantissas`).
fn common_mantissas(a: Dec, b: Dec) -> Result<(i128, i128), ReportError> {
    let places = a.places.max(b.places);
    let scale = |x: Dec| -> Result<i128, ReportError> {
        let factor = pow10(places - x.places)?;
        Ok(x.mantissa.checked_mul(factor).ok_or(DecError::Overflow)?)
    };
    Ok((scale(a)?, scale(b)?))
}

/// Average-cost basis left after a sell: `basis × sharesAfter / sharesBefore`,
/// computed exactly on mantissas and rounded HALF-EVEN to the basis's own
/// precision (port of the TS `reduceBasis`).
fn reduce_basis(basis: Dec, shares_after: Dec, shares_before: Dec) -> Result<Dec, ReportError> {
    let (after_m, before_m) = common_mantissas(shares_after, shares_before)?;
    let numerator = basis
        .mantissa
        .checked_mul(after_m)
        .ok_or(DecError::Overflow)?;
    Ok(Dec::new(
        div_round_half_even(numerator, before_m)?,
        basis.places,
    ))
}

/// True when securities can actually be HELD in `account` — i.e. its root is not
/// equity/income/expense. Those three are the funding/disposal counter-side of a
/// share movement (the "source" of the shares, exactly like `equity:opening` for
/// cash), so a share leg posted to them must NOT count toward a symbol's net
/// shares. If it did, a share transfer-in booked against `equity`/`income` would
/// net the acquiring transaction to zero (the shares never enter the pool) and a
/// later sale would drive the per-symbol net negative — even though the balance
/// sheet, which sums only asset + liability accounts, shows it non-negative. This
/// keeps holdings' net shares equal to the balance-sheet net for the symbol.
///
/// Subtypes fold into their parents: a `type: V` conversion account is equity
/// and a `type: G` gain account is revenue, so neither holds shares either.
fn is_holding_account(account: &str, declared: &BTreeMap<String, AccountType>) -> bool {
    ![
        AccountType::Equity,
        AccountType::Revenue,
        AccountType::Expense,
    ]
    .into_iter()
    .any(|category| is_account_type(account, declared, category))
}

/// The magnitude of a share count rendered to exactly two decimal places,
/// computed on the exact mantissa (never via `f64`) for the negative-shares
/// warning text. Fractional places beyond two are truncated toward zero — a
/// share deficit below a hundredth of a share needs no finer detail in a
/// human-readable warning. Overflow-saturating, so it is panic-free.
fn abs_shares_2dp(shares: Dec) -> String {
    let magnitude = shares.mantissa.unsigned_abs();
    let hundredths = match shares.places.cmp(&2) {
        Ordering::Less => magnitude.saturating_mul(10u128.saturating_pow(2 - shares.places)),
        Ordering::Equal => magnitude,
        Ordering::Greater => magnitude / 10u128.saturating_pow(shares.places - 2),
    };
    format!("{}.{:02}", hundredths / 100, hundredths % 100)
}

/// A dated per-unit price in the base commodity (port of the TS `DatedPrice`).
#[derive(Debug, Clone, PartialEq, Eq)]
struct DatedPrice {
    qty: Dec,
    date: String,
}

/// Why a pool's basis is unknown. Distinct from the wire-level [`WarningKind`]
/// (which the SPA matches exhaustively and so cannot grow here) purely so the
/// warning MESSAGE can name the actual cause — all three used to be reported
/// identically as "acquired without a cost annotation".
#[derive(Debug, Clone, PartialEq, Eq)]
enum TaintReason {
    /// An acquisition lot arrived with no cost annotation at all.
    CostlessLot,
    /// A lot's cost was annotated in a commodity with no rate to the base.
    UnconvertibleCost(String),
    /// Net shares dipped below zero, so the average cost of whatever is held
    /// afterwards is unknowable (see the sticky taint in [`build_pools`]).
    WentNegative,
}

/// Average-cost pool for one stock symbol.
///
/// Alongside the running arithmetic each pool carries its TRANSACTION
/// ATTRIBUTION — `costless_buy_txns` / `negative_cross_txn` / `last_txn` — so a
/// warning can name the rows that caused it rather than only the symbol. That is
/// bookkeeping over the same date-ordered walk, not extra math, and it is what
/// `/api/diagnostics` needs to hand the SPA a `Problem` with a `txnIndex`.
///
/// `Clone` so a replay can FREEZE the running pool at a series boundary and keep
/// going — the pool at each point is the same object the single-date build
/// finished with, not a re-derivation of it.
#[derive(Clone)]
struct SymbolPool {
    /// Net shares over processed postings (may be zero or negative).
    shares: Dec,
    /// Running basis in the base commodity; meaningful only when `taint` is
    /// `None`.
    basis: Dec,
    /// Why the basis is untrustworthy; `None` while it is still exact. First
    /// cause wins, so the message names the EARLIEST thing that went wrong.
    taint: Option<TaintReason>,
    /// True once net shares dipped below zero. Sticky: re-buying does not
    /// restore a knowable average cost, because the lot that was oversold was
    /// never entered in the first place.
    went_negative: bool,
    /// Transactions holding ≥ 1 acquisition lot of the CURRENTLY held position
    /// whose cost was unusable (absent, or annotated in a commodity with no rate
    /// to the base). Journal order, deduped, and cleared alongside `taint` by a
    /// clean close — the lots it named are gone, so it no longer describes
    /// anything held.
    costless_buy_txns: Vec<Tindex>,
    /// The most recent transaction that took the running share total from
    /// non-negative to negative; `None` for a pool that has never been short.
    ///
    /// It is kept even after the pool recovers, because a pool that dipped below
    /// zero and came back still warns (its taint is sticky), and that crossing is
    /// still the row that explains why.
    negative_cross_txn: Option<Tindex>,
    /// The latest transaction touching this symbol. Every pool has one — it is
    /// created BY such a transaction — so it is the always-available anchor for
    /// a warning about the position as a whole rather than about one lot.
    last_txn: Tindex,
    /// Net value contributed to this symbol inside the gain window
    /// `(gain_since, as_of]` — buy costs minus sell proceeds, in the base
    /// commodity. `None` once an in-window leg could not be valued at all;
    /// always `Some(0)` when no window is set.
    window_flow: Option<Dec>,
    /// The gain sales realised, all time: each sale's proceeds less the basis
    /// that left with it (the average cost of the shares sold, or on a lot
    /// book the sold lots' own), in the base commodity. `None` once a sale's
    /// could not be known: sold from an unknown basis, or for proceeds with no
    /// rate to the base.
    realised: Option<Dec>,
    /// [`Self::realised`] inside the gain window `(gain_since, as_of]` only;
    /// `Some(0)` when no window is set. Restarted with `window_flow`.
    window_realised: Option<Dec>,
    /// Date the current position was opened (reset on each re-open); `None`
    /// until a buy is seen.
    first_basis_date: Option<String>,
    /// Accounts whose own net shares are `> 0`, sorted.
    accounts: Vec<String>,
    /// Latest `name:` tag seen — posting-comment tag first, then the
    /// `commodity`-directive tag (keyed by symbol), then the account's own +
    /// ancestors' declared tag, then the txn tag — else the symbol.
    name: String,
}

impl SymbolPool {
    /// A fresh pool for `symbol`, opened by transaction `txn`.
    fn new(symbol: &str, txn: Tindex) -> Self {
        Self {
            shares: Dec::zero(),
            basis: Dec::zero(),
            taint: None,
            went_negative: false,
            costless_buy_txns: Vec::new(),
            negative_cross_txn: None,
            last_txn: txn,
            window_flow: Some(Dec::zero()),
            realised: Some(Dec::zero()),
            window_realised: Some(Dec::zero()),
            first_basis_date: None,
            accounts: Vec::new(),
            name: symbol.to_string(),
        }
    }

    /// Record `reason` unless the basis is already tainted (first cause wins).
    fn taint_with(&mut self, reason: TaintReason) {
        if self.taint.is_none() {
            self.taint = Some(reason);
        }
    }

    /// Blame `txn` for a cost-less acquisition lot. Deduped against the last
    /// entry only: the walk is date-ordered, so a repeat can only be adjacent.
    fn blame_costless_lot(&mut self, txn: Tindex) {
        if self.costless_buy_txns.last() != Some(&txn) {
            self.costless_buy_txns.push(txn);
        }
    }

    /// Add one sale's realised gain (`None`: unknowable) to the all-time
    /// total and, inside the gain window, to the window's.
    fn record_realised(&mut self, gain: Option<Dec>, in_window: bool) -> Result<(), DecError> {
        let add = |running: Option<Dec>| match (running, gain) {
            (Some(running), Some(gain)) => running.add(gain).map(Some),
            _ => Ok(None),
        };
        self.realised = add(self.realised)?;
        if in_window {
            self.window_realised = add(self.window_realised)?;
        }
        Ok(())
    }
}

/// The gain one selling leg realised, in the base commodity: its proceeds
/// less the basis that left the pool with it (`basis_before − basis_after`).
///
/// `None` for a leg that is not a sale (no price on it: a bare move out of
/// scope, or a leak — those leave at no price, so they realise nothing).
/// `Some(None)` when the gain cannot be known: the basis was already unknown,
/// the leg sold more than was held, or its price has no rate to the base.
#[allow(clippy::too_many_arguments)] // private; each is one fact about the leg
fn sale_gain(
    entry: &LotEntry,
    leg_after: Dec,
    basis_before: Dec,
    basis_after: Dec,
    basis_known: bool,
    inputs: &HoldingsInputs<'_>,
    base: &Commodity,
    date: &str,
) -> Result<Option<Option<Dec>>, ReportError> {
    let Some(cost) = entry.cost.as_ref() else {
        return Ok(None);
    };
    if !basis_known || leg_after.mantissa < 0 {
        return Ok(Some(None));
    }
    let Some(value) = signed_cost_in_base(entry.qty, cost, inputs, base, date)? else {
        return Ok(Some(None));
    };
    // A sale's value is signed like its quantity, so the proceeds are its
    // negation.
    let leaving = basis_before.sub(basis_after)?;
    Ok(Some(Some(value.neg()?.sub(leaving)?)))
}

/// One in-scope stock leg gathered from a posting.
struct LotEntry {
    qty: Dec,
    cost: Option<Cost>,
    /// For a leg that sends lots away (a disposal, a transfer out), the basis
    /// that leaves with them, in the base commodity: the selected lots' own
    /// cost, as hledger 2's lot tracking picked them ([`lot_basis_leaving`]).
    /// `None` without lot tracking, where the average cost applies.
    lot_basis: Option<Dec>,
}

/// The cost basis of the lots a posting sends away, `Σ quantity × basis`
/// over its lot fragments (negative), when lot tracking selected them and
/// every basis is in `base`. The per-lot basis replaces the
/// average cost a sale would otherwise take with it, so the basis left
/// behind — and the Gain % built on it — is the lots still held.
fn lot_basis_leaving(posting: &crate::model::Posting, base: &Commodity) -> Option<Dec> {
    use crate::model::LotRole;
    let lot = posting.lot.as_deref()?;
    if !matches!(lot.role, LotRole::Dispose | LotRole::TransferFrom) || lot.fragments.is_empty() {
        return None;
    }
    lot.fragments.iter().try_fold(Dec::zero(), |sum, fragment| {
        let basis = &fragment.amount.lot_cost()?.basis;
        if &basis.commodity != base {
            return None;
        }
        sum.add(mul_raw(fragment.amount.quantity, basis.quantity).ok()?)
            .ok()
    })
}

/// On a lot book, per symbol: the units of the long lots held in scope on
/// `as_of` and their cost basis in `base` (`None` when some lot's cost has no
/// rate to `base` on its acquisition date, as for a cost annotation). Empty
/// for a book without lots.
///
/// This is the basis hledger 2 reports and the lots view lists: each lot at
/// its own cost, an AVERAGE or AVERAGEALL pool's lots at the pool's average.
/// The replay cannot follow an AVERAGEALL pool, whose average moves when a
/// lot is bought in ANOTHER account, out of this scope, so the report reads
/// the lots instead.
fn lot_bases(
    inputs: &HoldingsInputs<'_>,
    base: &Commodity,
    as_of: &str,
    in_scope: &dyn Fn(&str) -> bool,
    selection: &BTreeSet<String>,
) -> Result<BTreeMap<String, (Dec, Option<Dec>)>, ReportError> {
    let Some(cfg) = inputs.lot_config.as_deref() else {
        return Ok(BTreeMap::new());
    };
    let mut bases: BTreeMap<String, (Dec, Option<Dec>)> = BTreeMap::new();
    for lot in crate::lots::holdings::held_lots_with(cfg, inputs.txns, as_of)? {
        if lot.units.mantissa <= 0
            || !in_scope(&lot.account)
            || !is_holding_account(&lot.account, &inputs.declared)
            || !selects(selection, &lot.commodity.0)
        {
            continue;
        }
        let cost = if lot.unit_cost.commodity == *base {
            Some(lot.cost)
        } else {
            inputs
                .rate(&lot.unit_cost.commodity, base, &lot.date)?
                .map(|rate| mul_raw(lot.cost, rate))
                .transpose()?
        };
        let entry = bases
            .entry(lot.commodity.0)
            .or_insert((Dec::zero(), Some(Dec::zero())));
        entry.0 = entry.0.add(lot.units)?;
        entry.1 = match (entry.1, cost) {
            (Some(sum), Some(cost)) => Some(sum.add(cost)?),
            _ => None,
        };
    }
    Ok(bases)
}

/// The value of the first `name` tag in `tags`, if present.
fn tag_value<'a>(tags: &'a [(String, String)], name: &str) -> Option<&'a str> {
    tags.iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.as_str())
}

/// Map each `commodity` directive's symbol to its declared `name:` tag, if it
/// has one. A directive with other tags (`CUSIP`/`basis`/`type`) but no `name`
/// is omitted entirely, so the name resolver falls through to the next
/// precedence rung rather than picking a wrong tag. This is the canonical,
/// intentional place a security is named. Mirrors [`crate::wire::account_tag_map`]
/// (built once in [`compute_holdings`], threaded into [`build_pools`]).
fn commodity_name_map(
    commodity_tags: &[(Commodity, Vec<(String, String)>)],
) -> HashMap<&str, &str> {
    commodity_tags
        .iter()
        .filter_map(|(commodity, tags)| {
            tag_value(tags, "name").map(|name| (commodity.0.as_str(), name))
        })
        .collect()
}

/// Journal order: date asc, then txn index asc (input order is never assumed).
fn journal_order<'a>(txns: impl IntoIterator<Item = &'a Transaction>) -> Vec<&'a Transaction> {
    let mut ordered: Vec<&Transaction> = txns.into_iter().collect();
    ordered.sort_by(|a, b| a.date.cmp(&b.date).then_with(|| a.index.0.cmp(&b.index.0)));
    ordered
}

/// [`journal_order`] restricted to the transactions a stock pool can see:
/// those posting to an account that carries a security (a non-currency amount)
/// somewhere in the journal.
///
/// Every rule the replay, the sole-symbol facts and the cost-price fold apply
/// reads either a security amount or a currency leg in an account that holds
/// one, so a transaction with neither changes no state. Dropping it moves no
/// number: the replay freezes a boundary at the next transaction that does
/// change state (or at the end), from the same state. On a journal that is
/// mostly spending, the replay then walks only the transactions that trade.
fn stock_order<'a>(txns: &'a [Transaction], currencies: &Currencies) -> Vec<&'a Transaction> {
    let holds_securities: HashSet<&str> = txns
        .iter()
        .flat_map(|txn| &txn.postings)
        .filter(|posting| {
            posting
                .amounts
                .iter()
                .any(|amount| currencies.is_security(&amount.commodity.0))
        })
        .map(|posting| posting.account.0.as_str())
        .collect();
    journal_order(txns.iter().filter(|txn| {
        txn.postings
            .iter()
            .any(|posting| holds_securities.contains(posting.account.0.as_str()))
    }))
}

/// A buy lot's cost in the base commodity, or `None` when it has none (or an
/// unconvertible one). Port of the TS `costInBase`.
///
/// The rate is the one on the lot's own date, so a lot bought in another
/// currency keeps the basis it cost at the time ([`HoldingsInputs::rate`]).
fn cost_in_base(
    qty: Dec,
    cost: Option<&Cost>,
    inputs: &HoldingsInputs<'_>,
    base: &Commodity,
    date: &str,
) -> Result<Option<Dec>, ReportError> {
    let Some(cost) = cost else {
        return Ok(None);
    };
    let own = if cost.kind == CostKind::Unit {
        mul_raw(qty, cost.amount.quantity)?
    } else {
        cost.amount.quantity
    };
    if cost.amount.commodity == *base {
        return Ok(Some(own));
    }
    match inputs.rate(&cost.amount.commodity, base, date)? {
        Some(rate) => Ok(Some(mul_raw(own, rate)?)),
        None => Ok(None),
    }
}

/// A leg's cost in the base commodity, SIGNED by the leg's own direction: a buy
/// is value flowing INTO the pool, a sell value flowing out. `@@` totals are
/// written unsigned in a journal (`-10 VTI @@ $1500.00`), so their sign has to
/// come from the quantity rather than from the annotation.
fn signed_cost_in_base(
    qty: Dec,
    cost: &Cost,
    inputs: &HoldingsInputs<'_>,
    base: &Commodity,
    date: &str,
) -> Result<Option<Dec>, ReportError> {
    let Some(value) = cost_in_base(qty, Some(cost), inputs, base, date)? else {
        return Ok(None);
    };
    if cost.kind == CostKind::Unit {
        return Ok(Some(value)); // `qty × unit_price` already carries the sign
    }
    let magnitude = value.abs()?;
    Ok(Some(if qty.mantissa < 0 {
        magnitude.neg()?
    } else {
        magnitude
    }))
}

/// The value one in-scope leg moved into (`> 0`) or out of (`< 0`) the pool, in
/// the base commodity — a contribution or a withdrawal for the windowed gain.
/// A cost annotation is authoritative; a bare leg (an external transfer in or
/// out) falls back to the market price on its own date. `None` when neither is
/// available, which makes the whole window's gain honestly unknown rather than
/// quietly wrong.
fn leg_flow(
    entry: &LotEntry,
    commodity: &Commodity,
    inputs: &HoldingsInputs<'_>,
    base: &Commodity,
    date: &str,
) -> Result<Option<Dec>, ReportError> {
    match entry.cost.as_ref() {
        Some(cost) => signed_cost_in_base(entry.qty, cost, inputs, base, date),
        None => inputs
            .security_price(commodity, base, date)?
            .map(|price| mul_raw(entry.qty, price))
            .transpose()
            .map_err(ReportError::from),
    }
}

/// The money one transaction credits to revenue accounts that has not yet been
/// matched to a security's arrival — see [`symbol_flows`]. Read lazily, because
/// most transactions never need it.
enum IncomeFunding {
    /// Not read yet.
    Unread,
    /// Credited income left to match, in the base commodity (`≥ 0`).
    Left(Dec),
    /// A revenue leg had no rate to the base, so the income cannot be sized.
    Unconvertible,
}

impl IncomeFunding {
    /// Read the income on first use: the money (currency, or base-commodity)
    /// amounts on revenue accounts, valued in `base` on the transaction's date
    /// and negated, so income EARNED is positive. A net debit to income (a
    /// reversal) funds nothing.
    fn read(
        &mut self,
        txn: &Transaction,
        inputs: &HoldingsInputs<'_>,
        base: &Commodity,
        return_income: &ReturnIncome,
    ) -> Result<(), ReportError> {
        if !matches!(self, IncomeFunding::Unread) {
            return Ok(());
        }
        let mut credited = Dec::zero();
        for posting in &txn.postings {
            if !is_return_income(&posting.account.0, &inputs.declared, return_income) {
                continue;
            }
            for amount in &posting.amounts {
                if amount.commodity != *base && !inputs.currencies.is_currency(&amount.commodity.0)
                {
                    continue; // a security credited in kind: counted by quantity instead
                }
                let value = if amount.commodity == *base {
                    amount.quantity
                } else {
                    match inputs.rate(&amount.commodity, base, &txn.date)? {
                        Some(rate) => mul_raw(amount.quantity, rate)?,
                        None => {
                            *self = IncomeFunding::Unconvertible;
                            return Ok(());
                        }
                    }
                };
                credited = credited.sub(value)?;
            }
        }
        *self = IncomeFunding::Left(if credited.mantissa > 0 {
            credited
        } else {
            Dec::zero()
        });
        Ok(())
    }
}

/// The flows one symbol's in-window legs in `txn` contribute, one entry per
/// leg (`None` = a leg that could not be valued) plus, when part of the
/// movement is RETURN or LOSS rather than money, one negating adjustment.
///
/// Money a holding EARNS is return, not new money in, and a
/// quantity a holding PAYS AWAY to an expense is a loss, not money taken out.
/// Classified by account TYPE ([`resolve_account_type`](crate::reports::account_types::resolve_account_type): the declared type, the
/// name only as its inference fallback), and, for income, by NAME too: only an
/// income account matching `return_income` ([`ReturnIncome`], the
/// `returnIncomeAccounts` setting, `dividend`/`staking` by default) funds
/// return. Income on any other account — an RSU vest to `income:rsu`, salary
/// paid in shares — is money arriving from outside: a flow, like a deposit.
///
/// - **Net arrival (`net > 0`)** — income-funded first in kind, then in money:
///   - the symbol's own quantity credited to revenue accounts (`assets +0.01
///     ETH / income:staking -0.01 ETH`, an RSU vest booked in shares) is
///     exempt pro rata to the net, capped at it;
///   - money credited to revenue accounts (`assets 0.5 VTI @ $200 /
///     income:dividends -$100`, a staking reward at fair value) exempts that
///     much of what is left, capped at it. One income leg funding several
///     symbols is matched to them in symbol order until used up; income
///     credited beyond the arrivals (a cash dividend booked beside a
///     reinvestment) exempts nothing more. A revenue leg with no rate to the
///     base exempts the whole arrival: the journal says income paid for it
///     and the split cannot be sized. Mixed funding (part income, part cash)
///     leaves exactly the cash part as the flow.
/// - **Net departure (`net < 0`)** — the symbol's own quantity debited to
///   expense accounts (`expenses:fees 0.0001 BTC`, a fee taken in shares) is
///   exempt pro rata, capped at the net. Money legs on expense accounts are
///   NOT: a cash commission beside a trade is outside the flow on a buy
///   already (only the shares' cost is), and counting it on sells alone would
///   treat the two sides differently.
/// - Income on a departure (a gain booked to `income:gains` on a sale) and an
///   expense on an arrival change nothing; nor does an EQUITY counter-leg
///   (an opening balance or an ACATS transfer is money arriving from outside
///   the scope, as before).
///
/// What this does to the numbers: the leg still adds its quantity, and with a
/// cost annotation its cost to the basis, exactly as before — so the all-time
/// gain (`value − basis`) is unchanged, and a staking reward at fair value is
/// still basis (the tax view: income now, gain only on what the coin does
/// next). Only the FLOW changes, so a windowed gain (`value_end − value_start −
/// flows`) and the Performance return now include the reward or dividend, the
/// total-return reading benchmarks use, and an in-kind fee lowers both.
#[allow(clippy::too_many_arguments)] // private; each is a distinct replay input
fn symbol_flows(
    txn: &Transaction,
    entries: &[LotEntry],
    net: Dec,
    commodity: &Commodity,
    inputs: &HoldingsInputs<'_>,
    base: &Commodity,
    funding: &mut IncomeFunding,
    return_income: &ReturnIncome,
) -> Result<Vec<Option<Dec>>, ReportError> {
    let mut flows = entries
        .iter()
        .map(|entry| leg_flow(entry, commodity, inputs, base, &txn.date))
        .collect::<Result<Vec<_>, _>>()?;
    let (counter_type, magnitude) = match net.mantissa.signum() {
        1 => (AccountType::Revenue, net),
        -1 => (AccountType::Expense, net.neg()?),
        _ => return Ok(flows), // a costed round trip: real money both ways
    };
    if !touches_income_or_expense(txn, &inputs.declared) {
        return Ok(flows);
    }
    // Revenue is credited (negative) for an arrival; expense debited
    // (positive) for a departure. Either way, oriented to `magnitude`'s sign.
    let counter = if counter_type == AccountType::Revenue {
        return_income_symbol_total(txn, &commodity.0, &inputs.declared, return_income)?
    } else {
        typed_symbol_total(txn, &commodity.0, &inputs.declared, counter_type)?
    };
    let in_kind = if counter_type == AccountType::Revenue {
        counter.neg()?
    } else {
        counter
    };
    let in_kind = if in_kind.mantissa <= 0 {
        Dec::zero()
    } else if in_kind.sub(magnitude)?.mantissa >= 0 {
        return Ok(Vec::new()); // all of it in kind: no flow, not even unvalued
    } else {
        in_kind
    };
    let mut valued = Dec::zero();
    for flow in flows.iter().flatten() {
        valued = valued.add(*flow)?;
    }
    // `valued × in_kind / magnitude`, keeping `valued`'s sign and precision.
    let mut exempt = if in_kind.is_zero() {
        Dec::zero()
    } else {
        reduce_basis(valued, in_kind, magnitude)?
    };
    if counter_type == AccountType::Revenue {
        let left = valued.sub(exempt)?;
        if left.mantissa > 0 {
            funding.read(txn, inputs, base, return_income)?;
            match funding {
                IncomeFunding::Unconvertible => return Ok(Vec::new()),
                IncomeFunding::Left(income) => {
                    let take = if income.sub(left)?.mantissa >= 0 {
                        left
                    } else {
                        *income
                    };
                    *income = income.sub(take)?;
                    exempt = exempt.add(take)?;
                }
                IncomeFunding::Unread => {} // unreachable: just read
            }
        }
    }
    if !exempt.is_zero() {
        flows.push(Some(exempt.neg()?));
    }
    Ok(flows)
}

/// True when `symbol` is the ONLY commodity whose quantity moves in `txn` — no
/// cash consideration, no second security. A split re-labels one security's
/// share count; nothing else changes hands.
fn moves_only(txn: &Transaction, symbol: &str) -> bool {
    txn.postings
        .iter()
        .flat_map(|posting| &posting.amounts)
        .all(|amount| amount.quantity.is_zero() || amount.commodity.0 == symbol)
}

/// True when any posting of `txn` moves a non-zero quantity of `symbol`.
fn moves_symbol(txn: &Transaction, symbol: &str) -> bool {
    txn.postings
        .iter()
        .flat_map(|posting| &posting.amounts)
        .any(|amount| amount.commodity.0 == symbol && !amount.quantity.is_zero())
}

/// True when every `symbol` amount in `txn` — in any account, in or out of
/// scope — is free of a cost annotation.
fn all_symbol_legs_costless(txn: &Transaction, symbol: &str) -> bool {
    txn.postings
        .iter()
        .flat_map(|posting| &posting.amounts)
        .all(|amount| amount.commodity.0 != symbol || amount.effective_cost().is_none())
}

/// True when any posting of `txn` lands in a revenue or expense account. Those
/// mark compensation (an RSU vest), a fee, or a gift — value really did arrive
/// or leave, so the transaction is never a pure re-denomination.
fn touches_income_or_expense(txn: &Transaction, declared: &BTreeMap<String, AccountType>) -> bool {
    txn.postings.iter().any(|posting| {
        let account = &posting.account.0;
        is_account_type(account, declared, AccountType::Revenue)
            || is_account_type(account, declared, AccountType::Expense)
    })
}

/// Signed total of `symbol` legs posted to EQUITY accounts in `txn` — the
/// counter-side that absorbs a split booked as `assets +n / equity:splits -n`.
fn equity_share_total(
    txn: &Transaction,
    symbol: &str,
    declared: &BTreeMap<String, AccountType>,
) -> Result<Dec, ReportError> {
    typed_symbol_total(txn, symbol, declared, AccountType::Equity)
}

/// Whether `account` is an income account whose credits are RETURN: income
/// by type, and matching a `return_income` filter by name.
fn is_return_income(
    account: &str,
    declared: &BTreeMap<String, AccountType>,
    return_income: &ReturnIncome,
) -> bool {
    is_account_type(account, declared, AccountType::Revenue) && return_income.matches(account)
}

/// Signed total of `symbol` legs posted to RETURN income accounts in `txn`
/// ([`is_return_income`]).
fn return_income_symbol_total(
    txn: &Transaction,
    symbol: &str,
    declared: &BTreeMap<String, AccountType>,
    return_income: &ReturnIncome,
) -> Result<Dec, ReportError> {
    let mut total = Dec::zero();
    for posting in &txn.postings {
        if !is_return_income(&posting.account.0, declared, return_income) {
            continue;
        }
        for amount in &posting.amounts {
            if amount.commodity.0 == symbol {
                total = total.add(amount.quantity)?;
            }
        }
    }
    Ok(total)
}

/// Signed total of `symbol` legs posted to accounts of type `ty` in `txn`.
fn typed_symbol_total(
    txn: &Transaction,
    symbol: &str,
    declared: &BTreeMap<String, AccountType>,
    ty: AccountType,
) -> Result<Dec, ReportError> {
    let mut total = Dec::zero();
    for posting in &txn.postings {
        if !is_account_type(&posting.account.0, declared, ty) {
            continue;
        }
        for amount in &posting.amounts {
            if amount.commodity.0 == symbol {
                total = total.add(amount.quantity)?;
            }
        }
    }
    Ok(total)
}

/// True when this transaction RE-DENOMINATES an already-open `symbol` position
/// (a stock split, or a reverse split) rather than changing the value held. A
/// split must leave `basis` and `first_basis_date` alone and only scale the
/// share count — treating its cost-less share leg as an acquisition destroys
/// the basis of a cleanly-annotated position.
///
/// The test is deliberately narrow. Everything below must hold:
/// - the position is already open in scope (`shares > 0`) — a cost-less arrival
///   into an EMPTY pool is a transfer-in whose basis genuinely is unknown;
/// - no `symbol` leg anywhere in the transaction carries a cost annotation;
/// - `symbol` is the only commodity that moves (no cash, no second security);
/// - no revenue/expense account is touched (that would be a vest, fee or gift);
/// - and the shares are visibly absorbed rather than sourced: either the
///   in-scope legs contain BOTH signs (the same-transaction `-n`/`+m` spelling)
///   or an equity leg carries the opposite sign to the net (`equity:splits`).
///
/// **Known ambiguity.** An ACATS-style share transfer-in booked against equity
/// (`assets:brokerA +5 TSLA` / `equity:transfers -5 TSLA`) is spelled exactly
/// like the second form. When the pool is EMPTY the two are told apart (a
/// transfer-in taints, as before); when the same symbol is already held they are
/// indistinguishable from the journal alone, and this reads it as a split. That
/// is the trade the fix accepts: silently keeping a correct basis through the
/// common case (splits) at the cost of an over-optimistic basis in the rare one
/// (topping up a position by external transfer with no cost recorded).
fn is_redenomination(
    txn: &Transaction,
    symbol: &str,
    entries: &[LotEntry],
    net: Dec,
    shares_before: Dec,
    declared: &BTreeMap<String, AccountType>,
) -> Result<bool, ReportError> {
    if shares_before.mantissa <= 0
        || net.is_zero()
        || !all_symbol_legs_costless(txn, symbol)
        || !moves_only(txn, symbol)
        || touches_income_or_expense(txn, declared)
    {
        return Ok(false);
    }
    let two_sided = entries.iter().any(|entry| entry.qty.mantissa > 0)
        && entries.iter().any(|entry| entry.qty.mantissa < 0);
    if two_sided {
        return Ok(true);
    }
    let equity = equity_share_total(txn, symbol, declared)?;
    Ok(equity.mantissa != 0 && (equity.mantissa > 0) != (net.mantissa > 0))
}

/// True when a zero-net set of in-scope legs really is a pure MOVE between
/// in-scope accounts (leave the basis alone) rather than a same-transaction
/// round trip that re-prices the position.
///
/// Cost-compatible means one of two things: nothing was re-costed on the way in
/// (every incoming leg is bare, the ordinary transfer spelling), or the legs'
/// costs cancel exactly (the position was moved at a single price). A sell at
/// one price paired with a re-buy at another moves real money and must be
/// processed leg by leg.
fn is_pure_transfer(
    entries: &[LotEntry],
    inputs: &HoldingsInputs<'_>,
    base: &Commodity,
    date: &str,
) -> Result<bool, ReportError> {
    if entries
        .iter()
        .filter(|entry| entry.qty.mantissa > 0)
        .all(|entry| entry.cost.is_none())
    {
        return Ok(true);
    }
    let mut total = Dec::zero();
    for entry in entries {
        let Some(cost) = entry.cost.as_ref() else {
            return Ok(false); // a bare leg alongside costed ones: not comparable
        };
        let Some(value) = signed_cost_in_base(entry.qty, cost, inputs, base, date)? else {
            return Ok(false); // unconvertible cost: cannot prove it nets out
        };
        total = total.add(value)?;
    }
    Ok(total.is_zero())
}

/// For every in-scope holding account, the single stock symbol it holds, or
/// `None` when it holds several. A currency posting into a one-security account
/// is a basis adjustment (a return of capital); in an account that mixes cash
/// and shares it cannot be attributed to anything and is left alone.
///
/// The DEFINITION of the rule, kept as the oracle
/// [`sole_symbols_at`] is checked against; the replay reads the equivalent
/// [`SoleSymbolFacts`] instead so no `as_of` needs its own journal pass.
#[cfg(test)]
fn sole_symbols_by_account(
    txns: &[Transaction],
    as_of: &str,
    in_scope: &dyn Fn(&str) -> bool,
    declared: &BTreeMap<String, AccountType>,
    currencies: &Currencies,
) -> BTreeMap<String, Option<String>> {
    let mut sole: BTreeMap<String, Option<String>> = BTreeMap::new();
    for txn in txns {
        if txn.date.as_str() > as_of {
            continue;
        }
        for posting in &txn.postings {
            if !in_scope(&posting.account.0) || !is_holding_account(&posting.account.0, declared) {
                continue;
            }
            for amount in &posting.amounts {
                if !currencies.is_security(&amount.commodity.0) {
                    continue;
                }
                let slot = sole
                    .entry(posting.account.0.clone())
                    .or_insert_with(|| Some(amount.commodity.0.clone()));
                if slot.as_deref() != Some(amount.commodity.0.as_str()) {
                    *slot = None; // a second security: no longer attributable
                }
            }
        }
    }
    sole
}

/// What [`sole_symbols_by_account`] answers for one account at ANY `as_of`,
/// reduced to two dates.
///
/// This is the ONE thing in the replay that looks past the transaction being
/// processed: the sole-symbol map is resolved from the whole `≤ as_of` range and
/// then applied to every transaction in it, so a single shared replay cannot
/// simply carry it forward — an account that is one-security in July and
/// two-security in September answers differently for a July point and a
/// September one, about the very same July transaction. Reducing it to
/// `(first_date, symbol, ambiguous_from)` makes any date's answer an O(accounts)
/// read, which is what lets [`pool_snapshots`] tell cheaply whether the points
/// agree (they nearly always do) and share one replay.
struct SoleSymbolFacts {
    /// Date of the account's first in-scope non-currency posting. Before it the
    /// account is ABSENT from the map — so a cash leg dated EARLIER than the
    /// account's first security reduces no basis at an early `as_of`, but does
    /// at a later one.
    first_date: String,
    /// The commodity of that first posting: the sole symbol for as long as the
    /// account holds only one.
    symbol: String,
    /// Date a SECOND distinct commodity first appeared, from which the account
    /// answers `Some(None)` — held securities are no longer attributable.
    ambiguous_from: Option<String>,
}

/// [`SoleSymbolFacts`] per account, for every `as_of` up to `as_of`.
///
/// Restricted to the accounts the replay can actually ASK about — those that
/// take a currency leg OUT at some point — because the restriction is what keeps
/// a series to one replay. An ordinary `assets:broker:cash` is asked about
/// constantly but holds no security, so it has no facts and answers "absent"
/// forever; an ordinary `assets:broker:vti` holds one but never pays cash out,
/// so it is never asked. Dropping both leaves most journals with an EMPTY map,
/// which is trivially the same at every point.
fn sole_symbol_facts(
    ordered: &[&Transaction],
    as_of: &str,
    in_scope: &dyn Fn(&str) -> bool,
    declared: &BTreeMap<String, AccountType>,
    currencies: &Currencies,
) -> BTreeMap<String, SoleSymbolFacts> {
    let mut facts: BTreeMap<String, SoleSymbolFacts> = BTreeMap::new();
    let mut asked_about: BTreeSet<&str> = BTreeSet::new();
    for txn in ordered {
        if txn.date.as_str() > as_of {
            break; // `ordered` is date-ascending
        }
        for posting in &txn.postings {
            if !in_scope(&posting.account.0) || !is_holding_account(&posting.account.0, declared) {
                continue;
            }
            for amount in &posting.amounts {
                if currencies.is_counting_unit(&amount.commodity.0) {
                    continue;
                }
                if currencies.is_currency(&amount.commodity.0) {
                    if amount.quantity.mantissa < 0 {
                        asked_about.insert(posting.account.0.as_str());
                    }
                    continue;
                }
                match facts.get_mut(&posting.account.0) {
                    Some(known) => {
                        if known.ambiguous_from.is_none() && known.symbol != amount.commodity.0 {
                            known.ambiguous_from = Some(txn.date.clone());
                        }
                    }
                    None => {
                        facts.insert(
                            posting.account.0.clone(),
                            SoleSymbolFacts {
                                first_date: txn.date.clone(),
                                symbol: amount.commodity.0.clone(),
                                ambiguous_from: None,
                            },
                        );
                    }
                }
            }
        }
    }
    facts.retain(|account, _| asked_about.contains(account.as_str()));
    facts
}

/// [`sole_symbols_by_account`]'s answer at `as_of`, read off precomputed facts
/// instead of re-scanning the journal.
fn sole_symbols_at(
    facts: &BTreeMap<String, SoleSymbolFacts>,
    as_of: &str,
) -> BTreeMap<String, Option<String>> {
    facts
        .iter()
        .filter(|(_, known)| known.first_date.as_str() <= as_of)
        .map(|(account, known)| {
            let sole = match known.ambiguous_from.as_deref() {
                Some(from) if from <= as_of => None,
                _ => Some(known.symbol.clone()),
            };
            (account.clone(), sole)
        })
        .collect()
}

/// Everything a holdings replay reads that does NOT depend on `as_of`: the one
/// date-ordered view of the journal, the price database, security names from
/// account and `commodity` directives, and declared account types (so a share
/// movement's funding leg is recognized by TYPE rather than by what its root is
/// called).
///
/// Hoisting these is half of PERF-5b: a 12-point series used to rebuild all of
/// it — including a fresh `PriceDb` and a fresh sort of the whole journal —
/// twelve times over.
///
/// `pub(crate)` so a caller that needs several reports over one journal —
/// Insights' two gain windows plus its explicit-price movers probe — builds
/// the price-independent parts once (see [`HoldingsInputs::repriced`]).
pub(crate) struct HoldingsInputs<'a> {
    txns: &'a [Transaction],
    /// Journal order (date asc, then txn index asc) of the transactions that
    /// can touch a stock pool ([`stock_order`]). The only sort the report
    /// needs, shared by the replay, the sole-symbol facts and every
    /// `latest_cost_prices` scan `choose_base` runs per candidate.
    ordered: Vec<&'a Transaction>,
    /// Borrowed when the caller already holds the database (Insights builds
    /// one per request and shares it across every box), owned otherwise.
    db: Cow<'a, PriceDb>,
    account_tags: HashMap<&'a str, &'a [(String, String)]>,
    commodity_names: HashMap<&'a str, &'a str>,
    declared: BTreeMap<String, AccountType>,
    /// Declared `holdings:` classes, read once so [`scope_predicate`] can drop
    /// the accounts the Other tab owns.
    classes: BTreeMap<String, HoldingsClass>,
    /// The scope chooser's option list ([`stock_accounts`]), which depends on
    /// neither the scope nor `as_of` — so a `count`-point series computes it
    /// once rather than once per point.
    accounts: Vec<String>,
    /// Which commodities this journal uses as money ([`Currencies`]).
    currencies: Currencies,
    /// The lot configuration of a lot book: `Some` when lot tracking
    /// found lots in these transactions, so a holding's basis can be read off
    /// the lots it holds ([`lot_bases`]). `None` for a book without lots.
    lot_config: Option<std::sync::Arc<crate::lots::config::Config>>,
    /// The base when there are no prices to choose one from ([`FallbackBase`]).
    fallback_base: FallbackBase,
    /// How a commodity converts into another: `None`, a direct `P` price
    /// only (the rule every report but the Holdings page's own reads);
    /// `Some`, any route ([`HoldingsInputs::routed`]).
    routes: Option<Routes<'a>>,
}

/// Rates for a report that converts: any chain of `P` directives, prices
/// implied by costs and unit alias rates, read either way along a price —
/// hledger's `-X` with `--infer-market-prices` ([`ReportPrices::rate`]).
/// Each rate is resolved once per pair and date, and every cost-implied price
/// a rate took is kept, so the report can say so.
struct Routes<'a> {
    prices: &'a ReportPrices,
    /// `(from, to, date)` → rate, `None` where nothing connects them.
    memo: Mutex<HashMap<(Commodity, Commodity, String), Option<Dec>>>,
    /// The cost-implied prices the rates used.
    from_costs: Mutex<BTreeSet<FromCost>>,
}

impl<'a> HoldingsInputs<'a> {
    /// # Errors
    /// Propagates a [`ReportError::Decimal`] overflow from the price inference.
    /// An `account` directive whose `holdings:` value is outside the closed
    /// vocabulary is NOT an error here — it reads as untagged and is reported as
    /// an `account-tag` diagnostic instead.
    fn build(
        txns: &'a [Transaction],
        prices: &(impl PriceSet + ?Sized),
        accounts: &'a [AccountDeclaration],
        commodity_tags: &'a [(Commodity, Vec<(String, String)>)],
    ) -> Result<Self, ReportError> {
        Self::with_db(
            txns,
            Cow::Owned(PriceDb::from_source(prices)),
            accounts,
            commodity_tags,
        )
    }

    /// [`HoldingsInputs::build`] for a caller outside this module.
    ///
    /// # Errors
    /// As [`HoldingsInputs::build`].
    pub(crate) fn build_from(
        txns: &'a [Transaction],
        prices: &(impl PriceSet + ?Sized),
        accounts: &'a [AccountDeclaration],
        commodity_tags: &'a [(Commodity, Vec<(String, String)>)],
    ) -> Result<Self, ReportError> {
        Self::build(txns, prices, accounts, commodity_tags)
    }

    /// [`HoldingsInputs::build`] over a price database the caller already has.
    ///
    /// # Errors
    /// As [`HoldingsInputs::build`].
    pub(crate) fn with_db(
        txns: &'a [Transaction],
        db: Cow<'a, PriceDb>,
        accounts: &'a [AccountDeclaration],
        commodity_tags: &'a [(Commodity, Vec<(String, String)>)],
    ) -> Result<Self, ReportError> {
        let declared = declared_types(&account_decls_from(accounts));
        let classes = declared_holdings_classes(accounts);
        let currencies =
            Currencies::from_declared(txns, &declared).with_currency_tags(commodity_tags);
        let ordered = stock_order(txns, &currencies);
        Ok(Self {
            txns,
            db,
            account_tags: account_tag_map(accounts),
            commodity_names: commodity_name_map(commodity_tags),
            accounts: stock_accounts(&ordered, &declared, &classes, &currencies),
            ordered,
            declared,
            classes,
            currencies,
            lot_config: crate::lots::holdings::has_lots(txns).then(|| {
                std::sync::Arc::new(crate::lots::config::Config::from_parts(
                    txns,
                    accounts,
                    commodity_tags,
                ))
            }),
            fallback_base: FallbackBase::default(),
            routes: None,
        })
    }

    /// These inputs converting one commodity into another by any route
    /// through `prices` (P directives, costs and unit aliases, either way
    /// along a price, chained), as the Holdings page's Show in does, rather
    /// than by a direct `P` price alone.
    ///
    /// Three things change, all of them only where two commodities meet: a
    /// lot's cost in another currency converts at its date by such a route;
    /// a security quoted in another commodity converts at the valuation date
    /// by one; and a price taken from a cost in another commodity converts at
    /// the valuation date, as a price hledger inferred from the cost would. A
    /// book in one currency reads the same either way.
    pub(crate) fn routed(self, prices: &'a ReportPrices) -> Self {
        Self {
            routes: Some(Routes {
                prices,
                memo: Mutex::default(),
                from_costs: Mutex::default(),
            }),
            ..self
        }
    }

    /// Whether these inputs convert by route ([`HoldingsInputs::routed`]).
    fn is_routed(&self) -> bool {
        self.routes.is_some()
    }

    /// One unit of `from` in `to` on `date`: a direct `P` price, or with
    /// [`HoldingsInputs::routed`] any route. `None` when nothing converts it.
    ///
    /// # Errors
    /// Returns [`ReportError`] on decimal overflow along a route.
    pub(crate) fn rate(
        &self,
        from: &Commodity,
        to: &Commodity,
        date: &str,
    ) -> Result<Option<Dec>, ReportError> {
        let Some(routes) = &self.routes else {
            return Ok(self
                .db
                .lookup_in(from, to, date)
                .map(|price| price.quantity));
        };
        let key = (from.clone(), to.clone(), date.to_string());
        if let Some(rate) = routes
            .memo
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&key)
        {
            return Ok(*rate);
        }
        let found = routes.prices.rate(from, to, date)?;
        let rate = found.map(|(rate, used)| {
            if !used.is_empty() {
                routes
                    .from_costs
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .extend(used);
            }
            rate
        });
        routes
            .memo
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(key, rate);
        Ok(rate)
    }

    /// The latest `P` price of `symbol` on or before `as_of`, in `base`
    /// ([`latest_directive_price`]), converting one priced in another
    /// commodity at [`HoldingsInputs::rate`].
    fn directive_price(
        &self,
        symbol: &str,
        base: &Commodity,
        as_of: &str,
    ) -> Result<Option<DatedPrice>, ReportError> {
        directive_price_by(
            &self.db,
            &|from, to, date| self.rate(from, to, date),
            symbol,
            base,
            as_of,
        )
    }

    /// A security's market price in `base` on `date`, for a leg moved with
    /// no cost: a direct `P` price, or with [`HoldingsInputs::routed`] its
    /// latest `P` price converted to the base ([`Self::directive_price`]).
    fn security_price(
        &self,
        symbol: &Commodity,
        base: &Commodity,
        date: &str,
    ) -> Result<Option<Dec>, ReportError> {
        if self.is_routed() {
            return Ok(self
                .directive_price(&symbol.0, base, date)?
                .map(|price| price.qty));
        }
        Ok(self
            .db
            .lookup_in(symbol, base, date)
            .map(|price| price.quantity))
    }

    /// Every cost-implied price a routed rate has used so far, in order.
    pub(crate) fn used_cost_prices(&self) -> Vec<FromCost> {
        self.routes.as_ref().map_or_else(Vec::new, |routes| {
            routes
                .from_costs
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .iter()
                .cloned()
                .collect()
        })
    }

    /// The valuation commodity when no price names one ([`FallbackBase`]).
    pub(crate) fn fallback_base(&self) -> &Commodity {
        self.fallback_base.get(self.txns, &self.currencies)
    }

    /// These inputs valued with a different price database. Everything else is
    /// price-independent, so it is copied rather than re-derived: the copies
    /// are a pointer per transaction plus per-account tables, against the full
    /// journal passes [`HoldingsInputs::with_db`] makes.
    pub(crate) fn repriced<'b>(&'b self, db: &'b PriceDb) -> HoldingsInputs<'b> {
        HoldingsInputs {
            txns: self.txns,
            ordered: self.ordered.clone(),
            db: Cow::Borrowed(db),
            account_tags: self.account_tags.clone(),
            commodity_names: self.commodity_names.clone(),
            declared: self.declared.clone(),
            classes: self.classes.clone(),
            accounts: self.accounts.clone(),
            currencies: self.currencies.clone(),
            lot_config: self.lot_config.clone(),
            fallback_base: self.fallback_base.clone(),
            // A repriced copy reads its own database directly: the routes
            // belong to the prices they were built over.
            routes: None,
        }
    }
}

/// The replay state frozen at one `as_of` — exactly what a single-date
/// [`build_pools`]-plus-[`latest_cost_prices`] pair used to hand
/// [`assemble_report`].
#[derive(Default)]
struct PoolSnapshot {
    pools: BTreeMap<String, SymbolPool>,
    cost_prices: BTreeMap<String, CostPrice>,
}

/// Freeze the running state into a report-ready snapshot: clone the pools and
/// fill in each one's `accounts` (the in-scope accounts whose OWN net shares are
/// still positive) from the per-account tallies — the same final pass the
/// single-date build did, now done once per boundary.
fn freeze(
    pools: &BTreeMap<String, SymbolPool>,
    per_account: &BTreeMap<String, BTreeMap<String, Dec>>,
    cost_prices: &BTreeMap<String, CostPrice>,
) -> PoolSnapshot {
    let mut pools = pools.clone();
    for (symbol, accounts) in per_account {
        if let Some(pool) = pools.get_mut(symbol) {
            // BTreeMap key order is lexical, matching the TS explicit `.sort()`.
            pool.accounts = accounts
                .iter()
                .filter(|(_, shares)| shares.mantissa > 0)
                .map(|(account, _)| account.clone())
                .collect();
        }
    }
    PoolSnapshot {
        pools,
        cost_prices: cost_prices.clone(),
    }
}

/// Which gain window(s) a [`replay_pools`] pass accumulates `window_flow` over.
#[derive(Clone, Copy)]
enum FlowWindow<'a> {
    /// No window: every pool's `window_flow` stays `Some(0)`.
    None,
    /// One window `(start, as_of]`, shared by every snapshot.
    Since(&'a str),
    /// Back-to-back windows: snapshot `i` covers `(as_ofs[i - 1], as_ofs[i]]`,
    /// and snapshot 0 has no in-window flow. Each snapshot is exactly what a
    /// [`FlowWindow::Since`] replay to `as_ofs[i]` from `as_ofs[i - 1]` would
    /// have frozen: the flow is reset to that replay's `Some(0)` starting value
    /// at every boundary, so adjacent gain windows share one pass.
    Chained,
}

impl FlowWindow<'_> {
    /// Called after freezing each boundary: a chained window restarts there,
    /// at the `Some(0)` a fresh [`FlowWindow::Since`] replay starts from.
    fn restart(self, pools: &mut BTreeMap<String, SymbolPool>) {
        if matches!(self, FlowWindow::Chained) {
            for pool in pools.values_mut() {
                pool.window_flow = Some(Dec::zero());
                pool.window_realised = Some(Dec::zero());
            }
        }
    }
}

/// Build one average-cost pool per stock symbol — plus the latest usable cost
/// price per symbol — from postings whose account passes `in_scope`, snapshotting
/// the running state at each date in `as_ofs`. Port of the TS `buildPools`; see
/// that function's doc for the netting/taint/reduction rules.
///
/// `as_ofs` is ASCENDING, and each snapshot is what a replay stopped at that
/// date would have produced, because every rule below reads only the
/// transaction being processed and the pool state before it — the one exception,
/// the sole-symbol map, is passed in already resolved for these dates (see
/// [`pool_snapshots`]). This is the other half of PERF-5b: 12 points cost one
/// pass, not twelve.
///
/// `window`, unless [`FlowWindow::None`], additionally accumulates each pool's
/// `window_flow`: the value contributed to (or withdrawn from) the symbol over
/// the gain window, which the windowed gain subtracts so a paycheck
/// contribution is not reported as a gain.
///
/// `flow_log`, when given, additionally receives every in-window flow as it is
/// accumulated — one [`LoggedFlow`] per leg, dated — which is how
/// [`holdings_flows`] exposes the SAME contributions `window_flow` sums without
/// a second copy of the rules that decide what a contribution is.
#[allow(clippy::too_many_arguments)] // private; each is a distinct replay input
fn replay_pools(
    inputs: &HoldingsInputs<'_>,
    base: &Commodity,
    as_ofs: &[&str],
    window: FlowWindow<'_>,
    in_scope: &dyn Fn(&str) -> bool,
    selection: &BTreeSet<String>,
    return_income: &ReturnIncome,
    sole_symbols: &BTreeMap<String, Option<String>>,
    mut flow_log: Option<&mut Vec<LoggedFlow>>,
) -> Result<Vec<PoolSnapshot>, ReportError> {
    let HoldingsInputs {
        ordered,
        account_tags,
        commodity_names,
        declared,
        currencies,
        ..
    } = inputs;
    let mut pools: BTreeMap<String, SymbolPool> = BTreeMap::new();
    // symbol -> account -> net shares.
    let mut per_account: BTreeMap<String, BTreeMap<String, Dec>> = BTreeMap::new();
    // Folded into the same pass rather than run as a second one: it is the same
    // date-ordered walk, and it is the ONLY other input that is a running
    // prefix of the journal.
    let mut cost_prices: BTreeMap<String, CostPrice> = BTreeMap::new();
    let mut snapshots: Vec<PoolSnapshot> = Vec::with_capacity(as_ofs.len());
    let Some(&last) = as_ofs.last() else {
        return Ok(snapshots);
    };
    // A chained window opens at the first snapshot; every later boundary
    // restarts it below, so "after the first date" is "inside some window".
    let window_start = match window {
        FlowWindow::None => None,
        FlowWindow::Since(start) => Some(start),
        FlowWindow::Chained => as_ofs.first().copied(),
    };

    for txn in ordered {
        if txn.date.as_str() > last {
            break; // `ordered` is date-ascending, so nothing later can qualify
        }
        // Freeze every boundary this transaction has moved past. A `while`, not
        // an `if`: consecutive points can share a date, and empty buckets are
        // common at the start of a long series.
        while snapshots.len() < as_ofs.len() && txn.date.as_str() > as_ofs[snapshots.len()] {
            snapshots.push(freeze(&pools, &per_account, &cost_prices));
            window.restart(&mut pools);
        }
        fold_cost_prices(txn, inputs, base, &mut cost_prices)?;
        // The gain window is half-open: `mv(window_start)` already includes
        // everything dated ≤ `window_start`, so only later flows are additions.
        let in_window = window_start.is_some_and(|start| txn.date.as_str() > start);

        // Gather this txn's in-scope stock legs per symbol (posting order
        // preserved within each symbol's Vec; symbols are independent pools),
        // plus any return-of-capital basis reductions.
        let mut by_symbol: BTreeMap<String, Vec<LotEntry>> = BTreeMap::new();
        let mut basis_returns: BTreeMap<String, Dec> = BTreeMap::new();
        // This transaction's income money, read on first use (see `symbol_flows`).
        let mut funding = IncomeFunding::Unread;
        for posting in &txn.postings {
            // Skip out-of-scope accounts and non-holding (equity/income/expense)
            // legs: the latter are a share movement's funding/disposal counter-
            // side, not a place shares are held (see `is_holding_account`).
            if !in_scope(&posting.account.0) || !is_holding_account(&posting.account.0, declared) {
                continue;
            }
            for amount in &posting.amounts {
                // A tally, not a holding: neither a share leg nor cash
                // (`Currencies::is_counting_unit`).
                if currencies.is_counting_unit(&amount.commodity.0) {
                    continue;
                }
                if currencies.is_currency(&amount.commodity.0) {
                    // Return of capital: cash paid OUT of an account that holds
                    // exactly one security, in a transaction that moves none of
                    // that security and touches no income/expense account, is a
                    // basis reduction — not a dividend (which lands in a cash
                    // account and correctly leaves shares and basis alone).
                    if amount.quantity.mantissa < 0
                        && let Some(Some(symbol)) = sole_symbols.get(&posting.account.0)
                        && !moves_symbol(txn, symbol)
                        && !touches_income_or_expense(txn, declared)
                    {
                        let reduction = if amount.commodity == *base {
                            Some(amount.quantity)
                        } else {
                            inputs
                                .rate(&amount.commodity, base, &txn.date)?
                                .map(|rate| mul_raw(amount.quantity, rate))
                                .transpose()?
                        };
                        if let Some(reduction) = reduction {
                            let slot = basis_returns
                                .entry(symbol.clone())
                                .or_insert_with(Dec::zero);
                            *slot = slot.add(reduction)?;
                        }
                    }
                    continue;
                }
                // The holdings filter (`HoldingsScope::selection`): an
                // unselected symbol gets no pool, so it adds nothing to the
                // totals and logs no flow. Its return of capital below finds
                // no pool either and is dropped with it.
                if !selects(selection, &amount.commodity.0) {
                    continue;
                }
                let symbol = amount.commodity.0.clone();
                by_symbol.entry(symbol.clone()).or_default().push(LotEntry {
                    qty: amount.quantity,
                    // A lot basis counts as the cost hledger 2 derives from it.
                    cost: amount.effective_cost().map(crate::model::CostView::to_cost),
                    lot_basis: (posting.amounts.len() == 1)
                        .then(|| lot_basis_leaving(posting, base))
                        .flatten(),
                });

                // Ensure the pool exists; update its name, latest-touch anchor
                // and per-account tally.
                let pool = pools
                    .entry(symbol.clone())
                    .or_insert_with(|| SymbolPool::new(&symbol, txn.index));
                pool.last_txn = txn.index;
                // Precedence: the posting's own `name:` comment tag, then the
                // `commodity`-directive `name:` (keyed by symbol — the canonical
                // place a security is named), then the account's own + ancestors'
                // declared `name:` (most-specific first), then the txn `name:`.
                let name = tag_value(&posting.tags, "name")
                    .map(str::to_string)
                    .or_else(|| commodity_names.get(symbol.as_str()).map(|&n| n.to_string()))
                    .or_else(|| {
                        inherited_account_tags(&posting.account, account_tags)
                            .into_iter()
                            .find(|(key, _)| key == "name")
                            .map(|(_, value)| value)
                    })
                    .or_else(|| tag_value(&txn.tags, "name").map(str::to_string));
                if let Some(name) = name {
                    pool.name = name;
                }
                let accounts = per_account.entry(symbol).or_default();
                // Updated in place: `insert` wanted an owned name per amount.
                match accounts.get_mut(&posting.account.0) {
                    Some(held) => *held = held.add(amount.quantity)?,
                    None => {
                        accounts.insert(posting.account.0.clone(), amount.quantity);
                    }
                }
            }
        }

        for (symbol, entries) in &by_symbol {
            let mut net = Dec::zero();
            for entry in entries {
                net = net.add(entry.qty)?;
            }
            let Some(pool) = pools.get_mut(symbol) else {
                continue; // unreachable: gathered above
            };
            // A zero net is a move between in-scope accounts — but only when the
            // legs are cost-compatible. A sell-and-re-buy of equal size at
            // DIFFERENT prices also nets to zero and must not be swallowed.
            if net.is_zero() && is_pure_transfer(entries, inputs, base, &txn.date)? {
                continue; // zero shares, zero basis impact, zero flow
            }
            // A split only re-labels the share count: scale `shares` and leave
            // `basis`/`first_basis_date` (and the flow — no value moved) alone.
            if is_redenomination(txn, symbol, entries, net, pool.shares, declared)? {
                let before = pool.shares;
                pool.shares = pool.shares.add(net)?;
                if pool.shares.mantissa < 0 {
                    // A "split" that removes more than was ever held is not one;
                    // fall back to the same sticky taint a bare oversell gets.
                    pool.went_negative = true;
                    pool.taint_with(TaintReason::WentNegative);
                    if before.mantissa >= 0 {
                        pool.negative_cross_txn = Some(txn.index);
                    }
                }
                continue;
            }
            // A move that leaks: bare legs only, more leaving than arriving (a
            // wallet move paying its network fee in the coin, or part of a move
            // landing out of scope). The arriving legs are the SAME units as the
            // leaving ones, so process just the net as one disposal: the basis
            // falls pro rata, as for any sale. Leg by leg, the arriving bare leg
            // read as a cost-less acquisition and tainted the whole pool.
            let leaked;
            let entries: &[LotEntry] = if net.mantissa < 0
                && entries.iter().any(|entry| entry.qty.mantissa > 0)
                && entries.iter().all(|entry| entry.cost.is_none())
            {
                leaked = LotEntry {
                    qty: net,
                    cost: None,
                    lot_basis: None,
                };
                std::slice::from_ref(&leaked)
            } else {
                entries
            };
            let before = pool.shares;
            let commodity = Commodity(symbol.clone());
            if in_window {
                for flow in symbol_flows(
                    txn,
                    entries,
                    net,
                    &commodity,
                    inputs,
                    base,
                    &mut funding,
                    return_income,
                )? {
                    if let Some(log) = flow_log.as_deref_mut() {
                        log.push(LoggedFlow {
                            date: txn.date.clone(),
                            amount: flow,
                        });
                    }
                    pool.window_flow = match (pool.window_flow, flow) {
                        (Some(running), Some(flow)) => Some(running.add(flow)?),
                        _ => None, // an unvaluable in-window leg: gain unknowable
                    };
                }
            }
            for entry in entries {
                let leg_before = pool.shares;
                let leg_after = leg_before.add(entry.qty)?;
                if entry.qty.mantissa > 0 {
                    if leg_before.mantissa <= 0 {
                        // (re)opening the position resets its basis date
                        pool.first_basis_date = Some(txn.date.clone());
                    }
                    if leg_before.mantissa == 0 && !pool.went_negative {
                        // Re-opening after a CLEAN close: every lot whose cost was
                        // unknown has been sold, so nothing still held is described
                        // by the old taint and the new position's basis is knowable
                        // again. `reduce_basis` already drove the basis to zero on
                        // the closing sell, so the lot cost added just below is the
                        // whole of it.
                        //
                        // Gated on `went_negative` because a pool that passed
                        // through zero from BELOW never really closed — those
                        // shares were sold without ever being entered, so the
                        // basis of what is held now is genuinely unknown (HOLD-4)
                        // and the taint must stay.
                        pool.taint = None;
                        // …and neither do the rows it blamed: those lots are
                        // sold, so flagging them would point at transactions
                        // that no longer describe anything held.
                        pool.costless_buy_txns.clear();
                    }
                    match cost_in_base(entry.qty, entry.cost.as_ref(), inputs, base, &txn.date)? {
                        None => {
                            pool.taint_with(match entry.cost.as_ref() {
                                None => TaintReason::CostlessLot,
                                Some(cost) => {
                                    TaintReason::UnconvertibleCost(cost.amount.commodity.0.clone())
                                }
                            });
                            // Blamed for BOTH taint reasons: an unconvertible
                            // cost is as unusable as an absent one, and the row
                            // to look at is the same one either way.
                            pool.blame_costless_lot(txn.index);
                        }
                        Some(lot_cost) => pool.basis = pool.basis.add(lot_cost)?,
                    }
                } else if entry.qty.mantissa < 0 && leg_before.mantissa > 0 {
                    let basis_before = pool.basis;
                    let basis_known = pool.taint.is_none();
                    pool.basis = match entry.lot_basis {
                        // The lots that left, at their own cost.
                        Some(leaving) if leg_after.mantissa > 0 => pool.basis.add(leaving)?,
                        _ if leg_after.mantissa >= 0 => {
                            reduce_basis(pool.basis, leg_after, leg_before)?
                        }
                        _ => Dec::new(0, pool.basis.places),
                    };
                    if let Some(gain) = sale_gain(
                        entry,
                        leg_after,
                        basis_before,
                        pool.basis,
                        basis_known,
                        inputs,
                        base,
                        &txn.date,
                    )? {
                        pool.record_realised(gain, in_window)?;
                    }
                }
                if leg_after.mantissa < 0 {
                    // Sticky: once more shares have left than ever arrived, the
                    // opening lot was never entered, so the average cost of
                    // anything bought afterwards is unknowable. Re-buying used
                    // to silently pile a full new cost onto a zeroed basis.
                    pool.went_negative = true;
                    pool.taint_with(TaintReason::WentNegative);
                }
                pool.shares = leg_after;
            }
            // The CROSSING is a property of the transaction, not of a leg: a
            // txn that sells into the red and buys back out of it inside itself
            // never left the position short, so it is not the row to flag.
            if before.mantissa >= 0 && pool.shares.mantissa < 0 {
                pool.negative_cross_txn = Some(txn.index);
            }
        }

        // Return of capital reduces the basis of the security it was paid on.
        for (symbol, reduction) in &basis_returns {
            let Some(pool) = pools.get_mut(symbol) else {
                continue;
            };
            let reduced = pool.basis.add(*reduction)?;
            // Capital returned beyond the basis is a realised gain, not a
            // negative cost; clamp rather than report a below-zero basis.
            pool.basis = if reduced.mantissa < 0 {
                Dec::new(0, reduced.places)
            } else {
                reduced
            };
            if in_window && let Some(log) = flow_log.as_deref_mut() {
                log.push(LoggedFlow {
                    date: txn.date.clone(),
                    amount: Some(*reduction),
                });
            }
            if in_window && let Some(running) = pool.window_flow {
                // Cash left the position: a withdrawal, like a partial sell.
                pool.window_flow = Some(running.add(*reduction)?);
            }
        }
    }

    // Boundaries after the last transaction still restart a chained window:
    // with nothing dated after `mid`, the end snapshot must not inherit the
    // previous window's flows.
    while snapshots.len() < as_ofs.len() {
        snapshots.push(freeze(&pools, &per_account, &cost_prices));
        window.restart(&mut pools);
    }
    Ok(snapshots)
}

/// [`replay_pools`] over dates that may not agree about the sole-symbol map.
///
/// The map is resolved from the whole `≤ as_of` range, so points that disagree
/// about it would have replayed the SAME transaction differently and cannot
/// share a pass. Consecutive points that agree — nearly always all of them, see
/// [`sole_symbol_facts`] — get one replay between them; a disagreement splits
/// the series there and costs one extra pass, never a wrong number.
///
/// `flows`, when given, is a flow window start and the log its flows go to.
/// Only the FINAL run records them: it replays the whole journal up to the last
/// date with that date's sole-symbol map, which is exactly the replay
/// [`holdings_flows`] runs, so the log is identical and never doubled.
#[allow(clippy::too_many_arguments)] // private; each is a distinct replay input
fn pool_snapshots(
    inputs: &HoldingsInputs<'_>,
    facts: &BTreeMap<String, SoleSymbolFacts>,
    base: &Commodity,
    as_ofs: &[String],
    in_scope: &dyn Fn(&str) -> bool,
    selection: &BTreeSet<String>,
    return_income: &ReturnIncome,
    flows: Option<(&str, &mut Vec<LoggedFlow>)>,
) -> Result<Vec<PoolSnapshot>, ReportError> {
    let mut snapshots: Vec<PoolSnapshot> = Vec::with_capacity(as_ofs.len());
    let mut run: Vec<&str> = Vec::new();
    let mut run_symbols: BTreeMap<String, Option<String>> = BTreeMap::new();
    for as_of in as_ofs {
        let sole = sole_symbols_at(facts, as_of);
        if !run.is_empty() && sole != run_symbols {
            snapshots.extend(replay_pools(
                inputs,
                base,
                &run,
                FlowWindow::None,
                in_scope,
                selection,
                return_income,
                &run_symbols,
                None,
            )?);
            run.clear();
        }
        run_symbols = sole;
        run.push(as_of.as_str());
    }
    if !run.is_empty() {
        let (window_start, log) =
            flows.map_or((None, None), |(start, log)| (Some(start), Some(log)));
        snapshots.extend(replay_pools(
            inputs,
            base,
            &run,
            window_start.map_or(FlowWindow::None, FlowWindow::Since),
            in_scope,
            selection,
            return_income,
            &run_symbols,
            log,
        )?);
    }
    Ok(snapshots)
}

/// Latest `P` directive ≤ `as_of` pricing `symbol` in `base` (ties: last
/// declared wins), with its date. Port of the TS `latestDirectivePrice`
/// (`PriceDb::lookup_in` returns only the `Amount`, and the date is what
/// `HoldingPrice.date` reports, so this reads the directive itself).
///
/// A directive priced in `base` always wins, at any date. Failing that, the
/// latest directive in ANY commodity that converts to `base` is used, applying
/// exactly the same conversion [`latest_cost_prices`] already applies to cost
/// annotations — so a `P XYZ 100.00 EUR` + `P EUR $1.10` pair prices XYZ instead
/// of reading as unpriced and dropping it out of the portfolio totals. The
/// security's quote keeps its own date; the rate that converts it is the one in
/// force at `as_of`, the valuation date.
///
/// Reads [`PriceDb`]'s per-commodity index, which is date-sorted, so the
/// in-effect entries are a binary search away and only this symbol's directives
/// are ever looked at. Scanning the raw slice instead cost `O(P)` over EVERY
/// directive in the journal, and this sits inside a per-symbol loop inside a
/// per-date one. Same element chosen, same tie-breaking: walking that prefix
/// newest-first makes the first base-priced hit the latest one, and a later
/// same-date directive is still reached before the earlier one it supersedes.
#[cfg(test)]
fn latest_directive_price(
    db: &PriceDb,
    symbol: &str,
    base: &Commodity,
    as_of: &str,
) -> Result<Option<DatedPrice>, ReportError> {
    directive_price_by(
        db,
        &|from, to, date| Ok(db.lookup_in(from, to, date).map(|price| price.quantity)),
        symbol,
        base,
        as_of,
    )
}

/// One unit of the first commodity in the second at a date, or `None`:
/// [`HoldingsInputs::rate`], or a bare direct lookup in a test.
type RateFn<'r> = dyn Fn(&Commodity, &Commodity, &str) -> Result<Option<Dec>, ReportError> + 'r;

/// [`latest_directive_price`] over `db`'s directives, converting a directive
/// priced in another commodity with `rate`.
fn directive_price_by(
    db: &PriceDb,
    rate: &RateFn<'_>,
    symbol: &str,
    base: &Commodity,
    as_of: &str,
) -> Result<Option<DatedPrice>, ReportError> {
    // The index is keyed by `Commodity`, which does not borrow as `str`; one
    // key per (symbol, date) is noise next to the scan it replaces.
    let key = Commodity(symbol.to_string());
    if !db.ever_priced_in(&key, base) {
        // Nothing prices `symbol` in `base` at any date, so the base-priced arm
        // below can never fire and the answer is just the newest directive whose
        // own target converts. Asking each of the symbol's few targets once
        // settles that — "none converts" without touching the prefix at all,
        // which is what a symbol quoted only in other currencies used to pay a
        // full in-effect scan for at every series point.
        let mut rates: BTreeMap<&Commodity, Dec> = BTreeMap::new();
        for target in db.price_targets(&key) {
            if let Some(rate) = rate(target, base, as_of)? {
                rates.insert(target, rate);
            }
        }
        if rates.is_empty() {
            return Ok(None);
        }
        return db
            .in_effect_by_target(&key, as_of)
            .into_iter()
            .find_map(|directive| {
                let rate = rates.get(directive.price.commodity)?;
                Some(
                    mul_raw(directive.price.quantity, *rate).map(|qty| DatedPrice {
                        qty,
                        date: directive.date.to_string(),
                    }),
                )
            })
            .transpose()
            .map_err(ReportError::from);
    }
    let mut converted: Option<DatedPrice> = None;
    for directive in db.in_effect_by_target(&key, as_of) {
        if *directive.price.commodity == *base {
            return Ok(Some(DatedPrice {
                qty: directive.price.quantity,
                date: directive.date.to_string(),
            }));
        }
        if converted.is_none()
            && let Some(rate) = rate(directive.price.commodity, base, as_of)?
        {
            converted = Some(DatedPrice {
                qty: mul_raw(directive.price.quantity, rate)?,
                date: directive.date.to_string(),
            });
        }
    }
    Ok(converted)
}

/// Fold one transaction's cost annotations into the running "latest usable
/// base-commodity price per symbol" map — the WHOLE journal is scanned (not just
/// in-scope), buys and sells alike. Later dates overwrite earlier ones, so
/// walking the journal in date order leaves the latest annotation ≤ the current
/// date standing: the map is a running prefix, which is what lets a series read
/// it off at each boundary instead of rescanning.
///
/// A converting report ([`HoldingsInputs::routed`]) keeps each cost in its own
/// commodity instead ([`CostPrice::unit`]) and converts it at the valuation
/// date, as hledger's `-X` values a price it inferred from a cost: VTI bought
/// at `$250` is worth `$250` in rupees at today's rate, not at the purchase
/// day's.
fn fold_cost_prices(
    txn: &Transaction,
    inputs: &HoldingsInputs<'_>,
    base: &Commodity,
    latest: &mut BTreeMap<String, CostPrice>,
) -> Result<(), ReportError> {
    for posting in &txn.postings {
        for amount in &posting.amounts {
            let Some(cost) = amount.effective_cost() else {
                continue;
            };
            if !inputs.currencies.is_security(&amount.commodity.0) || amount.quantity.is_zero() {
                continue;
            }
            let per_unit = if cost.kind == CostKind::Unit {
                cost.amount.quantity
            } else {
                per_unit_from_total(cost.amount.quantity, amount.quantity)?
            };
            let price = if cost.amount.commodity == *base {
                CostPrice {
                    qty: per_unit,
                    date: txn.date.clone(),
                    unit: None,
                }
            } else if inputs.is_routed() {
                CostPrice {
                    qty: per_unit,
                    date: txn.date.clone(),
                    unit: Some(cost.amount.commodity.clone()),
                }
            } else {
                match inputs.rate(&cost.amount.commodity, base, &txn.date)? {
                    Some(rate) => CostPrice {
                        qty: mul_raw(per_unit, rate)?,
                        date: txn.date.clone(),
                        unit: None,
                    },
                    None => continue,
                }
            };
            latest.insert(amount.commodity.0.clone(), price);
        }
    }
    Ok(())
}

/// A security's latest cost annotation, as a per-unit price.
#[derive(Debug, Clone, PartialEq, Eq)]
struct CostPrice {
    /// Per unit, in the base, or in [`Self::unit`] when that is set.
    qty: Dec,
    /// The annotated transaction's date.
    date: String,
    /// `None`: `qty` is already in the base. `Some`: `qty` is in this
    /// commodity, to be converted at the valuation date.
    unit: Option<Commodity>,
}

impl CostPrice {
    /// The price in `base` at `as_of`, or `None` when its commodity has no
    /// rate to the base then.
    fn in_base(
        &self,
        inputs: &HoldingsInputs<'_>,
        base: &Commodity,
        as_of: &str,
    ) -> Result<Option<Dec>, ReportError> {
        match &self.unit {
            None => Ok(Some(self.qty)),
            Some(unit) => inputs
                .rate(unit, base, as_of)?
                .map(|rate| mul_raw(self.qty, rate))
                .transpose()
                .map_err(ReportError::from),
        }
    }
}

/// Per symbol, the latest cost annotation ≤ `as_of` usable as a base-commodity
/// price. Port of the TS `latestCostPrices`.
///
/// Only [`coverage`] still calls this: it measures a CANDIDATE base, so it runs
/// before the replay has a base to fold prices in. The report's own copy comes
/// out of the replay.
fn latest_cost_prices(
    inputs: &HoldingsInputs<'_>,
    base: &Commodity,
    as_of: &str,
) -> Result<BTreeMap<String, CostPrice>, ReportError> {
    let mut latest: BTreeMap<String, CostPrice> = BTreeMap::new();
    for txn in &inputs.ordered {
        if txn.date.as_str() > as_of {
            break; // `ordered` is date-ascending
        }
        fold_cost_prices(txn, inputs, base, &mut latest)?;
    }
    Ok(latest)
}

/// The valuation commodity used when the journal declares no prices at all and
/// the caller names none either: the journal's most-posted CURRENCY (by
/// [`crate::journal_meta::most_posted_commodity`]'s count, the bare-number
/// commodity `""` included), else `$`.
///
/// It used to be `$` outright, so a book kept in `EUR` or in bare numbers was
/// valued in a commodity it never uses: every bare amount became an unpriced
/// holding, and net worth came out empty. Computed on first use, so a journal
/// with prices never walks its postings for it.
#[derive(Debug, Default, Clone)]
pub(super) struct FallbackBase(std::sync::OnceLock<Commodity>);

impl FallbackBase {
    pub(super) fn get(&self, txns: &[Transaction], currencies: &Currencies) -> &Commodity {
        self.0.get_or_init(|| fallback_base(txns, currencies))
    }
}

/// [`FallbackBase`]'s rule, for a report with no holdings inputs to cache it on.
pub(crate) fn fallback_base(txns: &[Transaction], currencies: &Currencies) -> Commodity {
    Commodity(
        crate::journal_meta::most_posted_commodity(txns, |commodity| {
            currencies.is_currency(commodity)
        })
        .unwrap_or_else(|| "$".to_string()),
    )
}

/// Every non-currency commodity with a POSITIVE net quantity in scope at
/// `as_of` — exactly the symbols that become rows in the report, and so exactly
/// the ones whose pricing decides whether the portfolio reads as a number or as
/// zero.
///
/// A deliberately cheap pre-pass: it nets share quantities and nothing else,
/// with none of [`build_pools`]'s basis/taint/split/flow machinery, because it
/// has to run BEFORE a base commodity exists — choosing that base is what it is
/// for.
fn held_symbols(
    txns: &[Transaction],
    as_of: &str,
    in_scope: &dyn Fn(&str) -> bool,
    declared: &BTreeMap<String, AccountType>,
    currencies: &Currencies,
) -> Result<Vec<Commodity>, ReportError> {
    let mut net: BTreeMap<&str, Dec> = BTreeMap::new();
    for txn in txns {
        if txn.date.as_str() > as_of {
            continue;
        }
        for posting in &txn.postings {
            if !in_scope(&posting.account.0) || !is_holding_account(&posting.account.0, declared) {
                continue;
            }
            for amount in &posting.amounts {
                if !currencies.is_security(&amount.commodity.0) {
                    continue;
                }
                let slot = net
                    .entry(amount.commodity.0.as_str())
                    .or_insert_with(Dec::zero);
                *slot = slot.add(amount.quantity)?;
            }
        }
    }
    Ok(net
        .into_iter()
        .filter(|(_, shares)| shares.mantissa > 0)
        .map(|(symbol, _)| Commodity(symbol.to_string()))
        .collect())
}

/// Every account that could ever hold a security — what the Stocks tab's scope
/// chooser offers.
///
/// Neither scope- nor date-filtered, deliberately: an option that vanished the
/// moment you deselected it could not be reselected, and one that vanished when
/// you travelled back a month would make a scope impossible to compose. That is
/// the rule the SPA's `stockAccounts` already followed.
///
/// `txns` may be the [`stock_order`] subset: only a posting that carries a
/// security can add an option, and every such posting's transaction is in it.
///
/// It is engine-side for the same reason [`super::other::candidate_accounts`]
/// is: a `holdings: other` account is not a stock account however many
/// non-currency commodities it holds, and the SPA's account feed carries `type:`
/// but no tags — so a house booked as `1 HOME` would be offered on a tab where
/// selecting it can only ever produce an empty report.
fn stock_accounts(
    txns: &[&Transaction],
    declared: &BTreeMap<String, AccountType>,
    classes: &BTreeMap<String, HoldingsClass>,
    currencies: &Currencies,
) -> Vec<String> {
    let mut out = BTreeSet::new();
    for txn in txns {
        for posting in &txn.postings {
            let account = posting.account.0.as_str();
            if !is_holding_account(account, declared)
                || matches!(
                    resolve_holdings_class(account, classes),
                    Some(HoldingsClass::Other | HoldingsClass::None)
                )
            {
                continue;
            }
            if posting
                .amounts
                .iter()
                .any(|amount| currencies.is_security(&amount.commodity.0))
            {
                out.insert(posting.account.0.clone());
            }
        }
    }
    out.into_iter().collect()
}

/// How many of `held` the report could actually put a per-unit price on if it
/// valued everything in `target`.
///
/// It runs the SAME two lookups [`compute_holdings`] runs — a `P` directive
/// (direct, or converted through a rate to `target`) and then a cost annotation
/// — so a candidate's measured coverage can never disagree with the report the
/// candidate is being chosen for.
fn coverage(
    held: &[Commodity],
    target: &Commodity,
    inputs: &HoldingsInputs<'_>,
    as_of: &str,
) -> Result<usize, ReportError> {
    let cost_prices = latest_cost_prices(inputs, target, as_of)?;
    let mut covered = 0;
    for symbol in held {
        let priced = symbol == target
            || inputs.directive_price(&symbol.0, target, as_of)?.is_some()
            || match cost_prices.get(&symbol.0) {
                Some(cost) => cost.in_base(inputs, target, as_of)?.is_some(),
                None => false,
            };
        if priced {
            covered += 1;
        }
    }
    Ok(covered)
}

/// The commodity a holdings report over `scope` values everything in.
///
/// `scope.value_in` wins outright when set — that is the caller (a `valueIn`
/// query param, or the journal's own `D` directive) saying what the answer
/// should be denominated in, and second-guessing it would just move the
/// surprise somewhere else.
///
/// Otherwise the candidates from [`PriceDb::base_candidates`] are walked in rank
/// order and the one that prices the MOST in-scope holdings wins, ties going to
/// the higher-ranked (more frequent, then lexically smaller) candidate. Rank
/// alone — the old rule — has no idea what it is valuing: three jotted-down
/// `P … 1.15 EUR` travel cross-rates outvote the single `P VTI $120.00` pricing
/// an entire portfolio, EUR becomes the base, nothing connects VTI to EUR, and a
/// $1,200 portfolio reports $0 (HOLD-3). Coverage is what makes the DEFAULT
/// safe, which matters far more than the override: almost nobody will set one.
///
/// This is NOT what hledger does, because hledger never faces the question: its
/// `-V` values each commodity in ITS OWN latest price target, so the same
/// journal yields `$1,200.00` for VTI and leaves the untouched travel currencies
/// in EUR — a multi-commodity result this report's single `base` field cannot
/// represent. Picking the base that prices the most of the portfolio is the
/// closest single-commodity approximation of that.
fn choose_base(
    inputs: &HoldingsInputs<'_>,
    as_of: &str,
    value_in: Option<&Commodity>,
    in_scope: &dyn Fn(&str) -> bool,
) -> Result<Commodity, ReportError> {
    if let Some(target) = value_in {
        return Ok(target.clone());
    }
    let db = &inputs.db;
    // One candidate (the overwhelmingly common single-currency journal) or none:
    // there is nothing to choose between, so skip the scan entirely and leave
    // that journal exactly as fast as it was.
    let candidates = db.base_candidates();
    if candidates.len() < 2 {
        return Ok(candidates
            .first()
            .cloned()
            .unwrap_or_else(|| inputs.fallback_base().clone()));
    }
    let held = held_symbols(
        inputs.txns,
        as_of,
        in_scope,
        &inputs.declared,
        &inputs.currencies,
    )?;
    if held.is_empty() {
        return Ok(candidates[0].clone());
    }
    let mut best = &candidates[0];
    let mut best_covered = 0;
    for candidate in candidates {
        let covered = coverage(&held, candidate, inputs, as_of)?;
        if covered > best_covered {
            best = candidate;
            best_covered = covered;
        }
        if best_covered == held.len() {
            break; // nothing can beat pricing everything
        }
    }
    Ok(best.clone())
}

/// The commodity a holdings report over `scope` will value everything in —
/// [`choose_base`] exposed so callers can pin it.
///
/// [`holdings_series`](crate::holdings::holdings_series) uses it to value every
/// point of a trend in ONE commodity (the scope's holdings, and so the safest
/// base, differ from bucket to bucket), and the HTTP layer uses it to answer
/// "what would this request be denominated in?" without computing the report.
///
/// # Errors
/// Returns [`ReportError`] on decimal overflow.
pub fn valuation_base(
    txns: &[Transaction],
    prices: &(impl PriceSet + ?Sized),
    accounts: &[AccountDeclaration],
    scope: &HoldingsScope,
) -> Result<Commodity, ReportError> {
    // No `commodity` directives: choosing a base never reads a security's name.
    let inputs = HoldingsInputs::build(txns, prices, accounts, &[])?;
    let predicate = scope_predicate(scope, &inputs.classes);
    choose_base(&inputs, &scope.as_of, scope.value_in.as_ref(), &predicate)
}

/// True when valuing this scope in `target` prices at least one of the holdings
/// it contains (vacuously true for a scope that holds nothing).
///
/// The HTTP layer's admission test for an explicit `valueIn`: a commodity that
/// prices NOTHING — a typo, or a real commodity with no route to the portfolio —
/// yields a report of all-zero totals and one `unpriced` warning per row, which
/// is precisely the "plausible number instead of an error" failure this review is
/// against. Answering `400` instead costs one cheap netting pass.
///
/// # Errors
/// Returns [`ReportError`] on decimal overflow.
pub fn prices_any_held(
    txns: &[Transaction],
    prices: &(impl PriceSet + ?Sized),
    accounts: &[AccountDeclaration],
    scope: &HoldingsScope,
    target: &Commodity,
) -> Result<bool, ReportError> {
    // No `commodity` directives: measuring coverage never reads a security's name.
    let inputs = HoldingsInputs::build(txns, prices, accounts, &[])?;
    let predicate = scope_predicate(scope, &inputs.classes);
    let held = held_symbols(
        txns,
        &scope.as_of,
        &predicate,
        &inputs.declared,
        &inputs.currencies,
    )?;
    if held.is_empty() {
        return Ok(true);
    }
    Ok(coverage(&held, target, &inputs, &scope.as_of)? > 0)
}

/// [`prices_any_held`]'s admission question, asked about the OTHER tab: true
/// when valuing this scope's Other-tab rows in `target` prices at least one of
/// the commodities they hold (vacuously true for a scope holding nothing).
///
/// A sibling rather than a flag on [`prices_any_held`] because the two tabs
/// measure DIFFERENT sets built by different means: [`scope_predicate`] drops
/// every `holdings: other`/`none` account and [`held_symbols`] nets non-currency
/// share quantities, while this tab's rows are account balances whose CURRENCY
/// amounts count too (a dollar-booked van is valued through `$`). Gating an
/// Other request on the stocks-scoped test measured a portfolio the endpoint
/// never serves: a commodity pricing every Other row was refused for pricing no
/// stock, and a journal with no stocks at all vacuously admitted any typo.
///
/// The price set (cost-inferred directives, then explicit `P`) and the route
/// test ([`value_at`]) are exactly the ones [`super::other`] values rows with,
/// so admission can never disagree with the report it admits.
///
/// # Errors
/// Returns [`ReportError`] on decimal overflow or an `account` directive whose
/// `holdings:` value is outside the closed vocabulary.
pub fn prices_any_held_other(
    txns: &[Transaction],
    prices: &(impl PriceSet + ?Sized),
    accounts: &[AccountDeclaration],
    scope: &HoldingsScope,
    target: &Commodity,
) -> Result<bool, ReportError> {
    let held = other_held_commodities(txns, accounts, scope)?;
    if held.is_empty() {
        return Ok(true);
    }
    // Inferred first so an explicit `P` wins a same-date tie — the same set and
    // order `other::OtherInputs::build` values the rows with.
    let db = PriceDb::with_inferred(&infer_market_prices(txns)?, prices);
    // One unit of each held commodity through the report's own valuation:
    // whatever `meta` says is unpriced is exactly what the rows will warn about.
    let units = held
        .iter()
        .try_fold(MixedAmount::default(), |mut units, commodity| {
            units.ma_add_assign(&MixedAmount::single(commodity.clone(), Dec::new(1, 0)))?;
            Ok::<_, ReportError>(units)
        })?;
    let mut meta = ValuationMeta::default();
    value_at(&units, target, &db, &scope.as_of, Some(&mut meta))?;
    Ok(meta.unpriced.len() < held.len())
}

/// Every commodity held at `scope.as_of` by an in-scope account belonging to
/// the OTHER tab — the set whose price coverage [`prices_any_held_other`]
/// measures, mirroring the account walk of `other::rows_at`.
fn other_held_commodities(
    txns: &[Transaction],
    accounts: &[AccountDeclaration],
    scope: &HoldingsScope,
) -> Result<BTreeSet<Commodity>, ReportError> {
    let types = AccountTypes::from_declared(declared_types(&account_decls_from(accounts)));
    let classes = declared_holdings_classes(accounts);
    let currencies = Currencies::from_journal(txns, |account| types.resolve(account));
    let in_scope = scope_accounts(scope);
    let totals = account_totals(
        &currencies.without_counting_units(txns),
        &PostingFilter {
            to: Some(&scope.as_of),
            ..PostingFilter::default()
        },
    )?;
    Ok(totals.iter().filter(|(account, _)| in_scope(account)).fold(
        BTreeSet::new(),
        |mut held, (account, balance)| {
            let mut commodities = balance.clone();
            commodities.drop_zeros();
            if !commodities.is_zero()
                && is_other_holding_account(account, &commodities, &types, &classes, &currencies)
            {
                held.extend(commodities.iter().map(|(commodity, _)| commodity.clone()));
            }
            held
        },
    ))
}

/// The Other tab's membership rule — `other::is_other_holding`, restated over
/// the same classify/type primitives because that function is private to its
/// report. Kept in lockstep deliberately: the admission test and the report
/// must agree about membership, or a request is refused over rows it would
/// never have served. Exactly [`AccountType::Asset`] (no `Cash` folding), then
/// the `holdings:` override, then the untagged all-currency default.
fn is_other_holding_account(
    account: &str,
    commodities: &MixedAmount,
    types: &AccountTypes,
    classes: &BTreeMap<String, HoldingsClass>,
    currencies: &Currencies,
) -> bool {
    types.resolve(account) == Some(AccountType::Asset)
        && match resolve_holdings_class(account, classes) {
            Some(HoldingsClass::Other) => true,
            Some(HoldingsClass::Stocks | HoldingsClass::None) => false,
            None => commodities
                .iter()
                .all(|(commodity, _)| currencies.is_currency(&commodity.0)),
        }
}

/// Account predicate for a scope: `Include` + empty set = everything;
/// `account_matches` subtree semantics. Port of the TS `scopePredicate`.
///
/// It also enforces the `holdings:` tag's half of the two-tab split: an account
/// declared `other` or `none` is not a stock account, whatever commodities it
/// holds. This is the ONE place that exclusion lives, because `in_scope` is
/// already threaded to all four places a replay decides whether to look at a
/// posting — folding it into `is_holding_account` instead would mean carrying
/// the class map alongside the type map down every one of them.
///
/// A house booked as `1 HOUSE` and tagged `holdings: other` must disappear from
/// here completely, not merely be hidden by the UI: it is counted on the Other
/// tab, and a position counted on both tabs is worse than one counted on
/// neither.
pub(super) fn scope_predicate<'a>(
    scope: &'a HoldingsScope,
    classes: &'a BTreeMap<String, HoldingsClass>,
) -> impl Fn(&str) -> bool + 'a {
    let selected = scope_accounts(scope);
    move |account: &str| {
        !matches!(
            resolve_holdings_class(account, classes),
            Some(HoldingsClass::Other | HoldingsClass::None)
        ) && selected(account)
    }
}

/// The account-selection half of [`scope_predicate`], without the `holdings:`
/// exclusion: `Include` + empty set = everything, `account_matches` subtree
/// semantics.
///
/// Split out because the two Holdings tabs answer the SAME scope question and
/// then disagree about the tag — [`super::other`] wants precisely the accounts
/// `scope_predicate` drops. One implementation of "is this account in the user's
/// scope" means the scope bar cannot mean two different things depending on
/// which tab is open.
pub(super) fn scope_accounts(scope: &HoldingsScope) -> impl Fn(&str) -> bool + '_ {
    let selected: Vec<&str> = scope.accounts.iter().map(String::as_str).collect();
    move |account: &str| {
        let matches = selected.iter().any(|&sel| account_matches(sel, account));
        match scope.mode {
            ScopeMode::Include => selected.is_empty() || matches,
            ScopeMode::Exclude => !matches,
        }
    }
}

/// The securities a report over `scope` can have rows or closed positions
/// for — every one posted to an in-scope holding account on or before
/// `scope.as_of` and kept by its holdings filter — and, of those, the ones
/// held (a positive net) at `scope.as_of`.
pub(crate) fn scoped_securities(
    inputs: &HoldingsInputs<'_>,
    scope: &HoldingsScope,
) -> Result<(BTreeSet<String>, BTreeSet<String>), ReportError> {
    let in_scope = scope_predicate(scope, &inputs.classes);
    let mut net: BTreeMap<&str, Dec> = BTreeMap::new();
    for txn in &inputs.ordered {
        if txn.date.as_str() > scope.as_of.as_str() {
            break; // date-ascending
        }
        for posting in &txn.postings {
            if !in_scope(&posting.account.0)
                || !is_holding_account(&posting.account.0, &inputs.declared)
            {
                continue;
            }
            for amount in &posting.amounts {
                let symbol = amount.commodity.0.as_str();
                if !inputs.currencies.is_security(symbol) || !scope.selects(symbol) {
                    continue;
                }
                let slot = net.entry(symbol).or_insert_with(Dec::zero);
                *slot = slot.add(amount.quantity)?;
            }
        }
    }
    let held = net
        .iter()
        .filter(|(_, shares)| shares.mantissa > 0)
        .map(|(symbol, _)| (*symbol).to_string())
        .collect();
    Ok((net.into_keys().map(str::to_string).collect(), held))
}

/// How many hops [`quote_currencies`] follows from a security quoted in
/// another security (`P BTC 15 ETH`) toward a currency.
pub(crate) const QUOTE_HOPS: usize = 3;

/// The commodity each of `symbols` is quoted in at `as_of`: the commodity of
/// its latest `P` price (hledger's `-V`), else of its latest cost annotation
/// (the price the report falls back to). Of several prices on the latest
/// date, the one in the commodity it was bought in. A security quoted in another security is followed to
/// that one's quote, a few hops at most, so `BTC` priced in `ETH` priced in `$`
/// is quoted in `$`. A symbol with neither is absent: it has no price at all.
pub(crate) fn quote_currencies(
    inputs: &HoldingsInputs<'_>,
    symbols: &BTreeSet<String>,
    as_of: &str,
) -> BTreeMap<String, Commodity> {
    // Each security's latest cost commodity on or before `as_of`, from the
    // same journal-wide walk the cost-price fallback reads.
    let mut costs: BTreeMap<&str, &Commodity> = BTreeMap::new();
    for txn in &inputs.ordered {
        if txn.date.as_str() > as_of {
            break;
        }
        for amount in txn.postings.iter().flat_map(|posting| &posting.amounts) {
            if let Some(cost) = amount.effective_cost()
                && !amount.quantity.is_zero()
                && inputs.currencies.is_security(&amount.commodity.0)
            {
                costs.insert(amount.commodity.0.as_str(), &cost.amount.commodity);
            }
        }
    }
    let quote_of = |symbol: &Commodity| -> Option<Commodity> {
        let bought_in = costs.get(symbol.0.as_str()).copied();
        let quotes = inputs.db.in_effect_by_target(symbol, as_of);
        let Some(latest) = quotes.first() else {
            return bought_in.cloned();
        };
        // Priced in several commodities on its latest date: the one it was
        // bought in, when that is one of them, so its basis needs no rate.
        // Otherwise hledger's choice, the later-declared price.
        let tied = || quotes.iter().take_while(|quote| quote.date == latest.date);
        let chosen = bought_in
            .and_then(|unit| tied().find(|quote| quote.price.commodity == unit))
            .unwrap_or(latest);
        Some(chosen.price.commodity.clone())
    };
    symbols
        .iter()
        .filter_map(|symbol| {
            let mut quote = quote_of(&Commodity(symbol.clone()))?;
            for _ in 0..QUOTE_HOPS {
                if !inputs.currencies.is_security(&quote.0) {
                    break;
                }
                match quote_of(&quote) {
                    Some(next) if next.0 != *symbol => quote = next,
                    _ => break,
                }
            }
            Some((symbol.clone(), quote))
        })
        .collect()
}

/// Whether `commodity` is money in these inputs' journal.
pub(crate) fn is_money(inputs: &HoldingsInputs<'_>, commodity: &str) -> bool {
    inputs.currencies.is_currency(commodity)
}

/// [`HoldingsScope::selects`] over a bare selection, for the replay, which is
/// handed the set rather than the scope (it time-travels `as_of`).
fn selects(selection: &BTreeSet<String>, symbol: &str) -> bool {
    selection.is_empty() || selection.contains(symbol)
}

/// `gain / reference × 100` as a display-boundary `f64`, or `None` when there is
/// no capital to measure against. A zero reference has always been undefined; a
/// NEGATIVE one (possible once windowed withdrawals exceed the starting value)
/// would silently flip the sign of the percentage, so it is refused too.
///
/// Shared with the account-keyed [`super::other`] report, so "change %" means
/// the same arithmetic on both Holdings tabs.
pub(crate) fn gain_pct(gain: Dec, reference: Dec) -> Option<f64> {
    if reference.mantissa <= 0 {
        None
    } else {
        Some((gain.floating_point() / reference.floating_point()) * 100.0)
    }
}

/// Stock holdings, average-cost basis, prices, and gains for the scoped journal
/// as of `scope.as_of`. Port of the TS `computeHoldings`.
///
/// # Errors
/// Returns [`ReportError`] on decimal overflow (unreachable for realistic
/// journals, but never unwrapped).
pub fn compute_holdings(
    txns: &[Transaction],
    prices: &(impl PriceSet + ?Sized),
    accounts: &[AccountDeclaration],
    commodity_tags: &[(Commodity, Vec<(String, String)>)],
    scope: &HoldingsScope,
) -> Result<HoldingsReport, ReportError> {
    let inputs = HoldingsInputs::build(txns, prices, accounts, commodity_tags)?;
    holdings_report(&inputs, scope)
}

/// [`compute_holdings`] from prebuilt [`HoldingsInputs`].
///
/// # Errors
/// As [`compute_holdings`].
pub(crate) fn holdings_report(
    inputs: &HoldingsInputs<'_>,
    scope: &HoldingsScope,
) -> Result<HoldingsReport, ReportError> {
    // `gain_since` re-runs the report at the window start, so the facts have to
    // cover the LATER of the two dates; `as_of` is it.
    let facts = SoleFacts::new(inputs, scope, &scope.as_of);
    holdings_report_with(inputs, scope, &facts)
}

/// The sole-symbol facts ([`sole_symbol_facts`]) for one scope's accounts,
/// capped at a date: built once and shared by every report over that scope
/// dated on or before the cap, whatever its price database.
///
/// Sharing across dates is safe because a later cap never changes an earlier
/// date's answer (`a_later_facts_cap_does_not_change_an_earlier_answer`). The
/// wider cap may keep an account the narrower one drops, but only one first
/// asked about after the earlier date, which a replay stopping at that date
/// never consults. The facts read neither prices nor the base, so a
/// [`HoldingsInputs::repriced`] copy may use them too.
pub(crate) struct SoleFacts {
    /// The cap: no report dated after it may use these facts.
    as_of: String,
    facts: BTreeMap<String, SoleSymbolFacts>,
}

impl SoleFacts {
    /// The facts for `scope`'s accounts (its `as_of` is ignored) up to `as_of`.
    pub(crate) fn new(inputs: &HoldingsInputs<'_>, scope: &HoldingsScope, as_of: &str) -> Self {
        let predicate = scope_predicate(scope, &inputs.classes);
        Self {
            as_of: as_of.to_string(),
            facts: sole_symbol_facts(
                &inputs.ordered,
                as_of,
                &predicate,
                &inputs.declared,
                &inputs.currencies,
            ),
        }
    }
}

/// [`holdings_report`] over facts built for the same scope's accounts and
/// capped at or after `scope.as_of`.
///
/// # Errors
/// As [`compute_holdings`].
pub(crate) fn holdings_report_with(
    inputs: &HoldingsInputs<'_>,
    scope: &HoldingsScope,
    facts: &SoleFacts,
) -> Result<HoldingsReport, ReportError> {
    debug_assert!(facts.as_of >= scope.as_of, "facts capped before the report");
    let predicate = scope_predicate(scope, &inputs.classes);
    let base_commodity = choose_base(inputs, &scope.as_of, scope.value_in.as_ref(), &predicate)?;
    report_at(
        inputs,
        &facts.facts,
        &base_commodity,
        &scope.as_of,
        scope.gain_since.as_deref(),
        &predicate,
        &scope.selection,
        &scope.return_income,
    )
}

/// [`holdings_report`] for two back-to-back gain windows over one
/// scope, `bounds = [start, mid, end]`: the reports for `as_of: mid, gain_since:
/// start` and `as_of: end, gain_since: mid`, every other field taken from
/// `scope` (whose own `as_of` and `gain_since` are ignored).
///
/// Asked for separately those are four replays — each report re-runs itself at
/// its window start — and two of them are the same replay to `mid`. Here one
/// [`FlowWindow::Chained`] pass freezes all three dates and each snapshot serves
/// every report that reads it. That is only valid when both windows resolve the
/// same base and every date agrees on the sole-symbol map (the same condition
/// [`pool_snapshots`] shares a pass under); otherwise this falls back to the two
/// independent reports, never a different number.
///
/// `facts` must be built for `scope`'s accounts and capped at or after `end`.
///
/// # Errors
/// As [`compute_holdings`].
pub(crate) fn holdings_window_pair(
    inputs: &HoldingsInputs<'_>,
    scope: &HoldingsScope,
    bounds: [&str; 3],
    facts: &SoleFacts,
) -> Result<(HoldingsReport, HoldingsReport), ReportError> {
    let [start, mid, end] = bounds;
    debug_assert!(
        facts.as_of.as_str() >= end,
        "facts capped before the window"
    );
    let predicate = scope_predicate(scope, &inputs.classes);
    let value_in = scope.value_in.as_ref();
    let previous_base = choose_base(inputs, mid, value_in, &predicate)?;
    let current_base = choose_base(inputs, end, value_in, &predicate)?;
    let facts_at = |as_of: &str| {
        sole_symbol_facts(
            &inputs.ordered,
            as_of,
            &predicate,
            &inputs.declared,
            &inputs.currencies,
        )
    };
    let facts = &facts.facts;
    let sole = sole_symbols_at(facts, end);
    let shareable = previous_base == current_base
        && start <= mid
        && mid <= end
        && sole_symbols_at(facts, start) == sole
        && sole_symbols_at(facts, mid) == sole;
    if !shareable {
        return Ok((
            report_at(
                inputs,
                &facts_at(mid),
                &previous_base,
                mid,
                Some(start),
                &predicate,
                &scope.selection,
                &scope.return_income,
            )?,
            report_at(
                inputs,
                facts,
                &current_base,
                end,
                Some(mid),
                &predicate,
                &scope.selection,
                &scope.return_income,
            )?,
        ));
    }

    let base = &current_base;
    // Three dates in, three snapshots out.
    let mut snapshots = replay_pools(
        inputs,
        base,
        &bounds,
        FlowWindow::Chained,
        &predicate,
        &scope.selection,
        &scope.return_income,
        &sole,
        None,
    )?
    .into_iter();
    let at_start = snapshots.next().unwrap_or_default();
    let at_mid = snapshots.next().unwrap_or_default();
    let at_end = snapshots.next().unwrap_or_default();
    // A window's baseline is the plain (unwindowed) report at its start, which
    // never reads `window_flow` — so `at_mid` serves as both the previous
    // window's end and the current window's start.
    let values_at = |as_of: &str, snapshot: &PoolSnapshot| {
        assemble_report(
            inputs,
            base,
            as_of,
            None,
            snapshot,
            &BTreeMap::new(),
            &predicate,
            &scope.selection,
        )
        .map(market_values)
    };
    let previous = assemble_report(
        inputs,
        base,
        mid,
        Some(start),
        &at_mid,
        &values_at(start, &at_start)?,
        &predicate,
        &scope.selection,
    )?;
    let current = assemble_report(
        inputs,
        base,
        end,
        Some(mid),
        &at_end,
        &values_at(mid, &at_mid)?,
        &predicate,
        &scope.selection,
    )?;
    Ok((previous, current))
}

/// `symbol → market value` for a window-start report: `Some(0)` = not held,
/// `None` = held but unpriced there.
fn market_values(report: HoldingsReport) -> BTreeMap<String, Option<Dec>> {
    report
        .holdings
        .into_iter()
        .map(|holding| (holding.symbol, holding.market_value))
        .collect()
}

/// [`compute_holdings`] at each of `as_ofs` (ASCENDING), sharing one replay.
///
/// Every report is exactly what [`compute_holdings`] returns for a scope with
/// that `as_of`, `value_in: Some(base)` and `gain_since: None` — the per-point
/// scope [`holdings_series`](super::series::holdings_series) builds — and the
/// pinned `base` is returned alongside, resolved ONCE from `scope.as_of` (see
/// [`valuation_base`], which this replaces for the series so the journal is
/// sorted and the `PriceDb` built once rather than twice).
#[cfg(test)]
pub(super) fn holdings_at_each(
    txns: &[Transaction],
    prices: &(impl PriceSet + ?Sized),
    accounts: &[AccountDeclaration],
    commodity_tags: &[(Commodity, Vec<(String, String)>)],
    scope: &HoldingsScope,
    as_ofs: &[String],
) -> Result<(Commodity, Vec<HoldingsReport>), ReportError> {
    let (base, reports, _) =
        holdings_at_each_with_flows(txns, prices, accounts, commodity_tags, scope, as_ofs, None)?;
    Ok((base, reports))
}

/// [`holdings_at_each`], and — when `flows_after` is given — the in-scope flows
/// over `(flows_after, scope.as_of]` exactly as [`holdings_flows`] reports them,
/// recorded by the same replay rather than a second one. `as_ofs` must then end
/// at `scope.as_of`, as a series' dates do.
pub(super) fn holdings_at_each_with_flows(
    txns: &[Transaction],
    prices: &(impl PriceSet + ?Sized),
    accounts: &[AccountDeclaration],
    commodity_tags: &[(Commodity, Vec<(String, String)>)],
    scope: &HoldingsScope,
    as_ofs: &[String],
    flows_after: Option<&str>,
) -> Result<(Commodity, Vec<HoldingsReport>, Option<HoldingsFlows>), ReportError> {
    let inputs = HoldingsInputs::build(txns, prices, accounts, commodity_tags)?;
    holdings_at_each_from(&inputs, scope, as_ofs, flows_after)
}

/// [`holdings_at_each_with_flows`] over inputs already built.
pub(super) fn holdings_at_each_from(
    inputs: &HoldingsInputs<'_>,
    scope: &HoldingsScope,
    as_ofs: &[String],
    flows_after: Option<&str>,
) -> Result<(Commodity, Vec<HoldingsReport>, Option<HoldingsFlows>), ReportError> {
    let predicate = scope_predicate(scope, &inputs.classes);
    let base_commodity = choose_base(inputs, &scope.as_of, scope.value_in.as_ref(), &predicate)?;
    let Some(last) = as_ofs.last() else {
        return Ok((base_commodity, Vec::new(), None));
    };
    debug_assert!(flows_after.is_none() || last == &scope.as_of);
    let facts = sole_symbol_facts(
        &inputs.ordered,
        last,
        &predicate,
        &inputs.declared,
        &inputs.currencies,
    );
    // The trend tracks market value/basis only; gain windowing is a per-snapshot
    // concern and never applies to a series point, so the flow window (when
    // asked for) only feeds the log and no start snapshot is recursed into.
    let mut log: Vec<LoggedFlow> = Vec::new();
    let snapshots = pool_snapshots(
        inputs,
        &facts,
        &base_commodity,
        as_ofs,
        &predicate,
        &scope.selection,
        &scope.return_income,
        flows_after.map(|after| (after, &mut log)),
    )?;
    let flows = flows_after.map(|_| aggregate_flows(log)).transpose()?;
    let reports = as_ofs
        .iter()
        .zip(snapshots)
        .map(|(as_of, snapshot)| {
            assemble_report(
                inputs,
                &base_commodity,
                as_of,
                None,
                &snapshot,
                &BTreeMap::new(),
                &predicate,
                &scope.selection,
            )
        })
        .collect::<Result<Vec<_>, ReportError>>()?;
    Ok((base_commodity, reports, flows))
}

/// One leg's contribution as [`replay_pools`] computed it, before aggregation:
/// `None` when the leg had neither a usable cost nor a market price on its date.
struct LoggedFlow {
    date: String,
    amount: Option<Dec>,
}

/// Net money moved into (`> 0`) or out of (`< 0`) the in-scope stock holdings on
/// one date, in the report's base commodity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DatedFlow {
    /// `YYYY-MM-DD`.
    pub date: String,
    /// Buys minus sells minus returns of capital, summed over the date.
    pub amount: Dec,
}

/// The dated contributions behind a windowed gain — see [`holdings_flows`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HoldingsFlows {
    /// Date-ascending, one entry per date with a non-zero net flow.
    pub flows: Vec<DatedFlow>,
    /// Legs that moved shares but could be valued neither from a cost
    /// annotation nor from a market price on their date. They are left OUT of
    /// `flows`, so a non-zero count means the flows understate what moved.
    pub unvalued: usize,
}

/// Every contribution to (or withdrawal from) the in-scope stock holdings over
/// `(after, scope.as_of]`, dated and summed per day, in the base commodity.
///
/// These are exactly the flows a `gain_since = after` report subtracts from its
/// windowed gain — the same replay records them, so the rules cannot drift: a
/// buy is positive at its cost, a sell negative at its proceeds, a bare leg is
/// valued at the market price on its date, a return of capital is negative,
/// and a transfer between in-scope accounts or a split is no flow at all.
///
/// `after: None` means "since the beginning of the journal".
///
/// This is the input a benchmark comparison needs: "the same money, on the same
/// dates, into something else" — see [`super::benchmark`].
///
/// # Errors
/// Returns [`ReportError`] on decimal overflow.
pub fn holdings_flows(
    txns: &[Transaction],
    prices: &(impl PriceSet + ?Sized),
    accounts: &[AccountDeclaration],
    commodity_tags: &[(Commodity, Vec<(String, String)>)],
    scope: &HoldingsScope,
    after: Option<&str>,
) -> Result<HoldingsFlows, ReportError> {
    // Every ISO date sorts after "", so an absent bound opens the window at the
    // journal's first transaction.
    let (_, _, flows) = holdings_at_each_with_flows(
        txns,
        prices,
        accounts,
        commodity_tags,
        scope,
        std::slice::from_ref(&scope.as_of),
        Some(after.unwrap_or("")),
    )?;
    Ok(flows.unwrap_or_default())
}

/// Sum a replay's logged legs per date into [`HoldingsFlows`].
fn aggregate_flows(log: Vec<LoggedFlow>) -> Result<HoldingsFlows, ReportError> {
    let mut by_date: BTreeMap<String, Dec> = BTreeMap::new();
    let mut unvalued = 0usize;
    for LoggedFlow { date, amount } in log {
        match amount {
            None => unvalued += 1,
            Some(amount) => {
                let slot = by_date.entry(date).or_insert_with(Dec::zero);
                *slot = slot.add(amount)?;
            }
        }
    }
    Ok(HoldingsFlows {
        flows: by_date
            .into_iter()
            .filter(|(_, amount)| !amount.is_zero())
            .map(|(date, amount)| DatedFlow { date, amount })
            .collect(),
        unvalued,
    })
}

/// The date of the first transaction, on or before `scope.as_of`, that moves a
/// security into or out of an in-scope stock-holding account — where an
/// "all time" chart of the Stocks tab starts. `None` when nothing in scope has
/// ever held a security.
///
/// Uses the same membership test as the report ([`scope_predicate`] plus
/// [`is_holding_account`]), so the chart cannot start at activity the table
/// would never show — including the holdings filter, so a chart narrowed to
/// one symbol starts "all time" at that symbol's first trade.
#[must_use]
pub fn first_holding_date(
    txns: &[Transaction],
    accounts: &[AccountDeclaration],
    scope: &HoldingsScope,
) -> Option<String> {
    first_holding_date_with(txns, accounts, &[], scope)
}

/// [`first_holding_date`], reading the journal's commodity directives' tags
/// so a symbol a `currency:` tag declares money is not a holding
/// ([`Currencies::with_currency_tags`]).
#[must_use]
pub fn first_holding_date_with(
    txns: &[Transaction],
    accounts: &[AccountDeclaration],
    commodity_tags: &[(Commodity, Vec<(String, String)>)],
    scope: &HoldingsScope,
) -> Option<String> {
    let declared = declared_types(&account_decls_from(accounts));
    let classes = declared_holdings_classes(accounts);
    let currencies = Currencies::from_declared(txns, &declared).with_currency_tags(commodity_tags);
    let predicate = scope_predicate(scope, &classes);
    txns.iter()
        .filter(|txn| txn.date.as_str() <= scope.as_of.as_str())
        .filter(|txn| {
            txn.postings.iter().any(|posting| {
                predicate(&posting.account.0)
                    && is_holding_account(&posting.account.0, &declared)
                    && posting.amounts.iter().any(|amount| {
                        currencies.is_security(&amount.commodity.0)
                            && !amount.quantity.is_zero()
                            && scope.selects(&amount.commodity.0)
                    })
            })
        })
        .map(|txn| txn.date.clone())
        .min()
}

/// For every security an in-scope stock-holding account has EVER held (on or
/// before `scope.as_of`), the last date it was held: `scope.as_of` itself
/// while the position is still open, else the date of the transaction that
/// closed it out.
///
/// The automatic price updater's question: "does anyone need a price
/// for this symbol on date D?" is "was it held at some point in `[D, today]`",
/// which is exactly `D <= last held`. A position bought on 1 September still
/// wants prices for the weeks BEFORE then — its history before purchase is
/// what a chart of it, or a "what if I had bought sooner" question, reads —
/// while a position sold on 5 September wants nothing after that week.
///
/// The closing date counts as held: the shares were owned for part of that
/// day, and a sale's own price is a price someone will look up. Netting uses
/// the same membership test as the report ([`scope_predicate`] plus
/// [`is_holding_account`], currencies excluded) in journal order, so a symbol
/// the Stocks tab has shown is one this answers for.
///
/// # Errors
/// Returns [`ReportError`] on decimal overflow.
pub fn last_held_dates(
    txns: &[Transaction],
    accounts: &[AccountDeclaration],
    scope: &HoldingsScope,
) -> Result<BTreeMap<String, String>, ReportError> {
    last_held_dates_with(txns, accounts, &[], scope)
}

/// [`last_held_dates`], reading the journal's commodity directives' tags so
/// a symbol a `currency:` tag declares money is never asked a price for
/// ([`Currencies::with_currency_tags`]).
///
/// # Errors
/// Returns [`ReportError`] on decimal overflow.
pub fn last_held_dates_with(
    txns: &[Transaction],
    accounts: &[AccountDeclaration],
    commodity_tags: &[(Commodity, Vec<(String, String)>)],
    scope: &HoldingsScope,
) -> Result<BTreeMap<String, String>, ReportError> {
    let declared = declared_types(&account_decls_from(accounts));
    let classes = declared_holdings_classes(accounts);
    let currencies = Currencies::from_declared(txns, &declared).with_currency_tags(commodity_tags);
    let predicate = scope_predicate(scope, &classes);
    let as_of = scope.as_of.as_str();

    let mut net: BTreeMap<&str, Dec> = BTreeMap::new();
    let mut last: BTreeMap<&str, &str> = BTreeMap::new();
    for txn in journal_order(txns.iter().filter(|txn| txn.date.as_str() <= as_of)) {
        for posting in &txn.postings {
            if !predicate(&posting.account.0) || !is_holding_account(&posting.account.0, &declared)
            {
                continue;
            }
            for amount in &posting.amounts {
                let symbol = amount.commodity.0.as_str();
                if !currencies.is_security(symbol) || !scope.selects(symbol) {
                    continue;
                }
                let slot = net.entry(symbol).or_insert_with(Dec::zero);
                let before = *slot;
                *slot = slot.add(amount.quantity)?;
                // Held on this date if it was held going in or coming out.
                if before.mantissa > 0 || slot.mantissa > 0 {
                    last.insert(symbol, txn.date.as_str());
                }
            }
        }
    }
    Ok(last
        .into_iter()
        .map(|(symbol, date)| {
            let open = net.get(symbol).is_some_and(|shares| shares.mantissa > 0);
            let last_held = if open { as_of } else { date };
            (symbol.to_string(), last_held.to_string())
        })
        .collect())
}

/// One holdings snapshot at `as_of` from prebuilt inputs — [`compute_holdings`]
/// minus the per-call setup, so the `gain_since` start snapshot can reuse it
/// instead of rebuilding the whole world one level down.
#[allow(clippy::too_many_arguments)] // private; each is a distinct replay input
fn report_at(
    inputs: &HoldingsInputs<'_>,
    facts: &BTreeMap<String, SoleSymbolFacts>,
    base_commodity: &Commodity,
    as_of: &str,
    gain_since: Option<&str>,
    in_scope: &dyn Fn(&str) -> bool,
    selection: &BTreeSet<String>,
    return_income: &ReturnIncome,
) -> Result<HoldingsReport, ReportError> {
    let sole = sole_symbols_at(facts, as_of);
    let snapshot = replay_pools(
        inputs,
        base_commodity,
        &[as_of],
        gain_since.map_or(FlowWindow::None, FlowWindow::Since),
        in_scope,
        selection,
        return_income,
        &sole,
        None,
    )?
    .pop()
    .unwrap_or_default(); // one date in, one snapshot out

    // Gain window: when `gain_since` is set, the gain is measured against
    // each position's market value at that start date (a plain all-time snapshot
    // re-run at `start`), not against its all-time cost basis. `symbol → value at
    // start` (`Some(0)` = not held at `start`; `None` = held-but-unpriced there).
    //
    // The start snapshot is pinned to the SAME base rather than choosing its
    // own: the scope holds different symbols at `start` than at `as_of`, so
    // coverage could legitimately favour a different commodity there — and
    // subtracting a value in one commodity from a value in another is not a gain.
    let start_values: BTreeMap<String, Option<Dec>> = match gain_since {
        None => BTreeMap::new(),
        Some(start) => market_values(report_at(
            inputs,
            facts,
            base_commodity,
            start,
            None,
            in_scope,
            selection,
            return_income,
        )?),
    };
    assemble_report(
        inputs,
        base_commodity,
        as_of,
        gain_since,
        &snapshot,
        &start_values,
        in_scope,
        selection,
    )
}

/// Price one replayed snapshot and turn it into the report for its `as_of`: the
/// per-symbol pricing, warnings, sorting and PARTIAL totals.
///
/// Split out of [`compute_holdings`] because it is the only per-`as_of` work
/// left once the pools are replayed once — and it costs O(symbols), not O(txns),
/// which is why a 60-point series now costs about what a 12-point one does.
#[allow(clippy::too_many_arguments)] // private; each is a distinct report input
fn assemble_report(
    inputs: &HoldingsInputs<'_>,
    base_commodity: &Commodity,
    as_of: &str,
    gain_since: Option<&str>,
    snapshot: &PoolSnapshot,
    start_values: &BTreeMap<String, Option<Dec>>,
    in_scope: &dyn Fn(&str) -> bool,
    selection: &BTreeSet<String>,
) -> Result<HoldingsReport, ReportError> {
    let base = base_commodity.0.clone();
    let PoolSnapshot { pools, cost_prices } = snapshot;
    let lot_bases = lot_bases(inputs, base_commodity, as_of, in_scope, selection)?;
    // The realised gain a row reports: all time, or inside the window.
    let realised_of = |pool: &SymbolPool| {
        if gain_since.is_some() {
            pool.window_realised
        } else {
            pool.realised
        }
    };
    // The capital a holding's UNREALISED gain is measured against: its
    // all-time `basis` (default), or — under `gain_since` — the capital at work
    // over the window, `value_at_start + net_contributions + realised`, which is
    // hledger 2's `holdings -b` denominator (the value at the start plus the
    // net cost added since: the buys at cost less the sold shares' basis).
    //
    // Subtracting the contributions is what makes the windowed number a GAIN
    // rather than a change in value. Without it, buying $1000 more of a
    // flat-priced fund inside the window reads as +$1000 of gain and selling
    // reads as a loss of the whole proceeds — every account taking a paycheck
    // contribution showed a fabricated YTD figure. Adding the window's realised
    // gain back splits what is left in two, as hledger does: `mv − reference`
    // is the change in unrealised gain, and the sales' gain is `realised`, so
    // the two still sum to the window's total return (`mv − start − flows`).
    //
    // A position that is NET SHORT at `as_of` has no reference in either mode.
    // Its opening lot was never entered, so neither its all-time cost nor its
    // value at a window start is a real number, and a fabricated one would
    // distort the whole portfolio's return through the denominator. Refusing it
    // here keeps `gain`/`gain_pct` null on the row (so it never reaches
    // `top_gainers`/`top_losers`) and keeps it out of the gain totals — exactly
    // the treatment a tainted row already gets, while its market value still
    // counts.
    let reference_of = |symbol: &str,
                        shares: Dec,
                        basis: Option<Dec>,
                        realised: Option<Dec>|
     -> Result<Option<Dec>, ReportError> {
        if shares.mantissa <= 0 {
            return Ok(None);
        }
        if gain_since.is_none() {
            return Ok(basis);
        }
        let start = start_values
            .get(symbol)
            .copied()
            .unwrap_or_else(|| Some(Dec::zero()));
        let flow = pools.get(symbol).and_then(|pool| pool.window_flow);
        match (start, flow, realised) {
            (Some(start), Some(flow), Some(realised)) => Ok(Some(start.add(flow)?.add(realised)?)),
            // Held-but-unpriced at the start, an in-window leg that could not be
            // valued, or a sale whose gain is unknown: refuse the windowed gain
            // rather than invent one.
            _ => Ok(None),
        }
    };

    let mut holdings: Vec<Holding> = Vec::new();
    let mut warnings: Vec<HoldingsWarning> = Vec::new();
    let mut closed: Vec<ClosedPosition> = Vec::new();
    // A BTreeMap iterates in symbol order — matches the TS explicit symbol sort.
    for (symbol, pool) in pools {
        if pool.shares.is_zero() {
            // Fully sold: no row, but a gain its sales realised over the period
            // still counts (hledger's "RGain totals include N closed positions").
            let realised = realised_of(pool);
            if realised.is_none_or(|gain| !gain.is_zero()) {
                closed.push(ClosedPosition {
                    symbol: symbol.clone(),
                    name: pool.name.clone(),
                    realised,
                    currency: base.clone(),
                });
            }
            continue;
        }
        // A position that is still NET SHORT at `as_of` is reported like any
        // other, not dropped. The balance sheet carries those shares and values
        // them, so omitting the row made the portfolio total and net worth
        // disagree by exactly the short's market value with nothing on the wire
        // tying them together. Emitting it keeps `Σ market_value` equal to
        // `totals.market_value` by construction and hands the SPA the symbol and
        // the amount it needs to hide the row behind an accurate note.
        //
        // `basis` and `gain` stay `None` — the opening lot was never entered, so
        // there is no cost to report (`taint` is already `WentNegative` here, by
        // the same rule that taints a pool which merely dipped below zero).
        // Anchor for a warning about the POSITION rather than about one lot:
        // the transaction that took the total negative when there was one, else
        // the latest touch (a pool that opened short never "crossed" — its very
        // first transaction is both).
        let crossing = vec![pool.negative_cross_txn.unwrap_or(pool.last_txn)];
        let short = pool.shares.mantissa < 0;
        if short {
            warnings.push(HoldingsWarning {
                symbol: symbol.clone(),
                kind: WarningKind::NegativeShares,
                message: format!(
                    "{symbol}: net shares are negative (-{deficit} shares) — the opening position was likely never entered, so its basis and gain are unknown; its market value is still counted in the totals",
                    deficit = abs_shares_2dp(pool.shares)
                ),
                txns: crossing.clone(),
            });
        }

        let price = match inputs.directive_price(symbol, base_commodity, as_of)? {
            Some(directive) => Some(HoldingPrice {
                qty: directive.qty,
                date: directive.date,
                source: PriceSource::Directive,
            }),
            None => match cost_prices.get(symbol) {
                Some(cost) => {
                    cost.in_base(inputs, base_commodity, as_of)?
                        .map(|qty| HoldingPrice {
                            qty,
                            date: cost.date.clone(),
                            source: PriceSource::Cost,
                        })
                }
                None => None,
            },
        };
        if price.is_none() {
            warnings.push(HoldingsWarning {
                symbol: symbol.clone(),
                kind: WarningKind::Unpriced,
                // Pricing is a property of the position, not of any one lot, so
                // the anchor is the latest transaction touching the symbol.
                message: format!(
                    "{symbol}: no market price or usable cost annotation — excluded from totals"
                ),
                txns: vec![pool.last_txn],
            });
        }
        // A pool that dipped below zero but recovered is shown with a positive
        // share count, and its basis is not knowable, so the warning stays
        // attached to the row. A pool that is STILL short got the sharper
        // "net shares are negative" message above instead — one warning, not two.
        if pool.went_negative && !short {
            warnings.push(HoldingsWarning {
                symbol: symbol.clone(),
                kind: WarningKind::NegativeShares,
                message: format!(
                    "{symbol}: net shares dipped below zero before this date — the opening position was likely never entered, so the average cost of the shares still held is unknown"
                ),
                txns: crossing,
            });
        }
        // `WentNegative` is already reported above; the other two reasons each
        // get their own text (they used to share the cost-less lot's message).
        // Both anchor to every offending lot still held — a symbol bought
        // cost-lessly three times flags all three rows, not just the first.
        match &pool.taint {
            None | Some(TaintReason::WentNegative) => {}
            Some(TaintReason::CostlessLot) => warnings.push(HoldingsWarning {
                symbol: symbol.clone(),
                kind: WarningKind::MissingBasis,
                message: format!("{symbol}: acquired without a cost annotation — basis unknown"),
                txns: pool.costless_buy_txns.clone(),
            }),
            Some(TaintReason::UnconvertibleCost(commodity)) => warnings.push(HoldingsWarning {
                symbol: symbol.clone(),
                kind: WarningKind::MissingBasis,
                message: format!(
                    "{symbol}: cost annotated in {commodity}, which has no price in {base} on that date — basis unknown"
                ),
                txns: pool.costless_buy_txns.clone(),
            }),
        }

        // On a lot book the basis is the lots' own, when the lots in scope are
        // every share held (basis parity): what hledger 2 and the lots
        // view show, AVERAGEALL pools re-averaged across accounts included. A
        // holding partly outside lot tracking (`lots: NONE`) keeps the replay's.
        let basis = if pool.taint.is_none() {
            Some(match lot_bases.get(symbol.as_str()) {
                Some((units, Some(lots))) if units.sub(pool.shares)?.is_zero() => *lots,
                _ => pool.basis,
            })
        } else {
            None
        };
        let realised = realised_of(pool);
        let market_value = match &price {
            Some(p) => Some(mul_raw(pool.shares, p.qty)?),
            None => None,
        };
        // `gain = market_value − reference`, where `reference` is the all-time
        // basis (default) or the window's invested capital (`gain_since`);
        // `basis` itself stays all-time on the row regardless.
        let reference = reference_of(symbol, pool.shares, basis, realised)?;
        let gain = match (market_value, reference) {
            (Some(mv), Some(r)) => Some(mv.sub(r)?),
            _ => None,
        };
        let pct = match (gain, reference) {
            (Some(g), Some(r)) => gain_pct(g, r),
            _ => None,
        };
        holdings.push(Holding {
            symbol: symbol.clone(),
            name: pool.name.clone(),
            accounts: pool.accounts.clone(),
            shares: pool.shares,
            basis,
            first_basis_date: pool.first_basis_date.clone(),
            price,
            market_value,
            gain,
            gain_pct: pct,
            realised,
            currency: base.clone(),
            price_gain: None,
            currency_gain: None,
        });
    }

    // Market value desc; unpriced last; ties (and unpriced) by symbol asc.
    holdings.sort_by(|a, b| match (a.market_value, b.market_value) {
        (None, None) => a.symbol.cmp(&b.symbol),
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(av), Some(bv)) => bv.cmp(&av).then_with(|| a.symbol.cmp(&b.symbol)),
    });

    // PARTIAL totals: rather than refusing the whole portfolio when a single row
    // is tainted or unpriced, `basis`/`gain`/`gainPct` sum over only the rows that
    // carry the needed inputs. `basis` sums the "fully-known" rows — a known
    // `basis` AND a market value; `gain` sums `market_value − reference` over the
    // rows that have a `reference` (all-time `basis` by default, or the window's
    // invested capital under `gain_since`) AND a market value; `gainPct` divides
    // that gain by the reference sum over the same rows. Each is `None` only when
    // its set is empty — i.e. every shown holding is excluded (all tainted/unpriced
    // → an honest dash). An EMPTY portfolio keeps a real zero (you own nothing, so
    // your basis is $0, not "unknown"), matching the series' empty-scope behavior.
    // `market_value` is unrestricted: the whole priced portfolio, INCLUDING any
    // net-short row (whose value is negative). That is what makes
    // `totals.market_value + cash` equal the valued balance sheet.
    let empty = holdings.is_empty();
    let mut market_value = Dec::zero();
    let mut basis_total: Option<Dec> = empty.then_some(Dec::zero());
    let mut gain_total: Option<Dec> = empty.then_some(Dec::zero());
    let mut reference_sum: Option<Dec> = empty.then_some(Dec::zero());
    for holding in &holdings {
        let Some(mv) = holding.market_value else {
            continue; // unpriced rows contribute to no total
        };
        market_value = market_value.add(mv)?;
        if let Some(basis) = holding.basis {
            basis_total = Some(match basis_total {
                Some(bt) => bt.add(basis)?,
                None => basis,
            });
        }
        if let Some(reference) = reference_of(
            &holding.symbol,
            holding.shares,
            holding.basis,
            holding.realised,
        )? {
            gain_total = Some(match gain_total {
                Some(gt) => gt.add(mv.sub(reference)?)?,
                None => mv.sub(reference)?,
            });
            reference_sum = Some(match reference_sum {
                Some(rs) => rs.add(reference)?,
                None => reference,
            });
        }
    }
    let gain_pct_total = match (gain_total, reference_sum) {
        (Some(g), Some(rs)) => gain_pct(g, rs),
        _ => None,
    };
    // Realised gains need no price: every row's and every closed position's
    // known one, `None` only when there are some and none is known.
    let realised_total = holdings
        .iter()
        .map(|holding| holding.realised)
        .chain(closed.iter().map(|position| position.realised))
        .try_fold(
            (Dec::zero(), false, false),
            |(sum, known, unknown), gain| {
                Ok::<_, ReportError>(match gain {
                    Some(gain) => (sum.add(gain)?, true, unknown),
                    None => (sum, known, true),
                })
            },
        )
        .map(|(sum, known, unknown)| (known || !unknown).then_some(sum))?;

    let (top_gainers, top_losers) = top_movers(&holdings);

    Ok(HoldingsReport {
        as_of: as_of.to_string(),
        base,
        holdings,
        closed,
        accounts: inputs.accounts.clone(),
        totals: HoldingsTotals {
            market_value,
            basis: basis_total,
            gain: gain_total,
            gain_pct: gain_pct_total,
            realised: realised_total,
            price_gain: None,
            currency_gain: None,
        },
        top_gainers,
        top_losers,
        warnings,
    })
}

/// The top five gainers and losers of `holdings`: `gain_pct > 0` by percent
/// descending, `gain_pct < 0` ascending.
///
/// Only real signs: gainers gain_pct > 0 (desc), losers gain_pct < 0 (asc).
/// Filtering the already-MV-sorted list + a stable sort matches the TS
/// tie-ordering.
///
/// MEMBERSHIP is decided on the exact `gain`, not on the `f64` percent.
/// `gain_pct` is `Some` only when the reference is strictly positive, so it
/// carries the sign of `gain` exactly — except that a small gain over a large
/// reference can underflow to `0.0`, which dropped the row from BOTH lists
/// (DRY-5). The ORDER within each list still uses `gain_pct`, which is an
/// `f64`-typed figure by definition. A percent means the same in any
/// currency, so rows valued in different ones rank together.
pub(super) fn top_movers(holdings: &[Holding]) -> (Vec<Holding>, Vec<Holding>) {
    let is_gain = |h: &Holding, positive: bool| {
        h.gain_pct.is_some()
            && h.gain.is_some_and(|g| {
                if positive {
                    g.mantissa > 0
                } else {
                    g.mantissa < 0
                }
            })
    };
    let mut top_gainers: Vec<Holding> = holdings
        .iter()
        .filter(|h| is_gain(h, true))
        .cloned()
        .collect();
    top_gainers.sort_by(|a, b| {
        b.gain_pct
            .partial_cmp(&a.gain_pct)
            .unwrap_or(Ordering::Equal)
    });
    top_gainers.truncate(5);

    let mut top_losers: Vec<Holding> = holdings
        .iter()
        .filter(|h| is_gain(h, false))
        .cloned()
        .collect();
    top_losers.sort_by(|a, b| {
        a.gain_pct
            .partial_cmp(&b.gain_pct)
            .unwrap_or(Ordering::Equal)
    });
    top_losers.truncate(5);
    (top_gainers, top_losers)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::holdings::test_helpers::{
        account_decl, amt, buy, buy_no_cost, commodity_tags, pd, posting, scope, scope_in,
        scope_since, sell, txn, usd, with_cost,
    };
    use crate::holdings::types::HoldingsReport;
    use crate::model::PriceDirective;

    /// `latest_directive_price` before it learned to skip symbols never priced
    /// in the base: walk the whole in-effect prefix newest-first.
    fn latest_directive_price_by_scan(
        db: &PriceDb,
        symbol: &str,
        base: &Commodity,
        as_of: &str,
    ) -> Option<DatedPrice> {
        let key = Commodity(symbol.to_string());
        let mut converted = None;
        for directive in db.in_effect_by_target(&key, as_of) {
            if *directive.price.commodity == *base {
                return Some(DatedPrice {
                    qty: directive.price.quantity,
                    date: directive.date.to_string(),
                });
            }
            if converted.is_none()
                && let Some(rate) = db.lookup_in(directive.price.commodity, base, as_of)
            {
                converted = Some(DatedPrice {
                    qty: mul_raw(directive.price.quantity, rate.quantity).expect("no overflow"),
                    date: directive.date.to_string(),
                });
            }
        }
        converted
    }

    /// The target index's early exit picks the same price as the full scan,
    /// at every date, for a symbol priced in the base, one priced only in a
    /// convertible currency, one in a currency that converts only later, and
    /// one in a currency that never converts.
    #[test]
    fn latest_directive_price_matches_the_full_scan() {
        let db = PriceDb::build(&[
            pd("2024-01-01", "EUR", 110, "$"),
            pd("2024-01-01", "GBP", 115, "EUR"),
            pd("2024-02-01", "ABC", 1000, "EUR"),
            pd("2024-03-01", "ABC", 1100, "GBP"),
            pd("2024-04-01", "ABC", 1200, "EUR"),
            pd("2024-02-01", "MIX", 500, "EUR"),
            pd("2024-05-01", "MIX", 600, "$"),
            pd("2024-06-01", "MIX", 700, "EUR"),
            pd("2024-02-01", "LATE", 300, "CHF"),
            pd("2024-06-01", "CHF", 105, "$"),
            pd("2024-02-01", "NONE", 300, "GBP"),
        ]);
        let base = Commodity("$".to_string());
        for symbol in ["ABC", "MIX", "LATE", "NONE", "UNKNOWN"] {
            for as_of in [
                "2023-12-31",
                "2024-01-01",
                "2024-02-01",
                "2024-03-15",
                "2024-04-01",
                "2024-05-01",
                "2024-06-01",
                "2025-01-01",
            ] {
                assert_eq!(
                    latest_directive_price(&db, symbol, &base, as_of).expect("no overflow"),
                    latest_directive_price_by_scan(&db, symbol, &base, as_of),
                    "{symbol} at {as_of}"
                );
            }
        }
    }

    fn only<'a>(report: &'a HoldingsReport, symbol: &str) -> &'a Holding {
        report
            .holdings
            .iter()
            .find(|h| h.symbol == symbol)
            .unwrap_or_else(|| panic!("holding {symbol} should exist"))
    }

    fn run(txns: &[Transaction], prices: &[PriceDirective], sc: &HoldingsScope) -> HoldingsReport {
        compute_holdings(txns, prices, &[], &[], sc).expect("compute_holdings succeeds")
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    // ---- average-cost basis ----

    #[test]
    fn accumulates_per_unit_buys_and_reduces_partial_sell() {
        // Deliberately out of journal order: the engine sorts by date, then index.
        let txns = [
            txn(
                3,
                "2025-03-10",
                vec![
                    sell("assets:broker:vti", "VTI", 5),
                    posting("assets:broker:cash", vec![usd(115_000)], &[]),
                ],
                &[],
            ),
            txn(
                1,
                "2025-01-10",
                vec![
                    buy("assets:broker:vti", "VTI", 10, 20000, true),
                    posting("assets:broker:cash", vec![usd(-200_000)], &[]),
                ],
                &[],
            ),
            txn(
                2,
                "2025-02-10",
                vec![
                    buy("assets:broker:vti", "VTI", 10, 22000, true),
                    posting("assets:broker:cash", vec![usd(-220_000)], &[]),
                ],
                &[],
            ),
        ];
        let report = run(
            &txns,
            &[pd("2025-04-01", "VTI", 25000, "$")],
            &scope("2025-04-30", ScopeMode::Include, &[]),
        );

        assert_eq!(report.base, "$");
        let vti = only(&report, "VTI");
        assert_eq!(vti.shares, Dec::new(15, 0));
        assert_eq!(vti.basis, Some(Dec::new(315_000, 2))); // (2000 + 2200) × 15/20, exact
        let price = vti.price.as_ref().expect("VTI priced");
        assert_eq!(price.date, "2025-04-01");
        assert_eq!(price.source, PriceSource::Directive);
        assert_eq!(price.qty, Dec::new(25000, 2));
        assert_eq!(vti.market_value, Some(Dec::new(3750, 0)));
        assert_eq!(vti.gain, Some(Dec::new(600, 0)));
        assert!(close(vti.gain_pct.unwrap(), (600.0 / 3150.0) * 100.0));
        assert_eq!(vti.accounts, vec!["assets:broker:vti".to_string()]);
        assert_eq!(report.totals.market_value, Dec::new(3750, 0));
        assert_eq!(report.totals.basis, Some(Dec::new(3150, 0)));
        assert_eq!(report.totals.gain, Some(Dec::new(600, 0)));
        assert!(report.warnings.is_empty());
    }

    #[test]
    fn handles_total_cost_buys() {
        let txns = [txn(
            1,
            "2025-01-10",
            vec![buy("assets:broker", "VTI", 4, 85000, false)], // 4 VTI @@ $850.00
            &[],
        )];
        let report = run(
            &txns,
            &[pd("2025-02-01", "VTI", 25000, "$")],
            &scope("2025-03-01", ScopeMode::Include, &[]),
        );
        let vti = only(&report, "VTI");
        assert_eq!(vti.basis, Some(Dec::new(85000, 2)));
        assert_eq!(vti.market_value, Some(Dec::new(1000, 0)));
        assert_eq!(vti.gain, Some(Dec::new(150, 0)));
    }

    #[test]
    fn rounds_sell_reductions_half_even() {
        // 2 @@ $1.01 → sell 1 → 0.505 rounds to 0.50 (even); @@ $1.03 → 0.515 → 0.52.
        let txns = [
            txn(1, "2025-01-10", vec![buy("a", "EEE", 2, 101, false)], &[]),
            txn(2, "2025-01-10", vec![buy("a", "OOO", 2, 103, false)], &[]),
            txn(
                3,
                "2025-02-10",
                vec![sell("a", "EEE", 1), sell("a", "OOO", 1)],
                &[],
            ),
        ];
        let report = run(&txns, &[], &scope("2025-03-01", ScopeMode::Include, &[]));
        assert_eq!(only(&report, "EEE").basis, Some(Dec::new(50, 2)));
        assert_eq!(only(&report, "OOO").basis, Some(Dec::new(52, 2)));
    }

    // ---- scoping ----

    fn two_accounts() -> Vec<Transaction> {
        vec![
            txn(
                1,
                "2025-01-10",
                vec![buy("assets:broker:a", "VTI", 10, 20000, true)],
                &[],
            ),
            txn(
                2,
                "2025-01-20",
                vec![buy("assets:broker:b", "VTI", 5, 21000, true)],
                &[],
            ),
            txn(
                3,
                "2025-01-25",
                vec![buy("assets:other:c", "VTI", 2, 22000, true)],
                &[],
            ),
        ]
    }

    #[test]
    fn include_empty_set_means_all_accounts() {
        let txns = two_accounts();
        let report = run(
            &txns,
            &[pd("2025-02-01", "VTI", 25000, "$")],
            &scope("2025-06-30", ScopeMode::Include, &[]),
        );
        let vti = only(&report, "VTI");
        assert_eq!(vti.shares, Dec::new(17, 0));
        assert_eq!(
            vti.accounts,
            vec![
                "assets:broker:a".to_string(),
                "assets:broker:b".to_string(),
                "assets:other:c".to_string()
            ]
        );
    }

    #[test]
    fn include_matches_whole_subtrees() {
        let txns = two_accounts();
        let report = run(
            &txns,
            &[pd("2025-02-01", "VTI", 25000, "$")],
            &scope("2025-06-30", ScopeMode::Include, &["assets:broker"]),
        );
        let vti = only(&report, "VTI");
        assert_eq!(vti.shares, Dec::new(15, 0));
        assert_eq!(vti.basis, Some(Dec::new(3050, 0)));
        assert_eq!(
            vti.accounts,
            vec!["assets:broker:a".to_string(), "assets:broker:b".to_string()]
        );
    }

    #[test]
    fn exclude_removes_selected_subtrees_only() {
        let txns = two_accounts();
        let report = run(
            &txns,
            &[pd("2025-02-01", "VTI", 25000, "$")],
            &scope("2025-06-30", ScopeMode::Exclude, &["assets:broker:b"]),
        );
        let vti = only(&report, "VTI");
        assert_eq!(vti.shares, Dec::new(12, 0));
        assert_eq!(vti.basis, Some(Dec::new(2440, 0)));
        assert_eq!(
            vti.accounts,
            vec!["assets:broker:a".to_string(), "assets:other:c".to_string()]
        );
    }

    #[test]
    fn in_scope_transfer_nets_to_zero_and_leaves_basis_untouched() {
        let txns = [
            txn(
                1,
                "2025-01-10",
                vec![buy("assets:broker:a", "VTI", 10, 20000, true)],
                &[],
            ),
            txn(
                2,
                "2025-02-10",
                vec![
                    sell("assets:broker:a", "VTI", 4),
                    buy_no_cost("assets:broker:b", "VTI", 4),
                ],
                &[],
            ),
        ];
        let report = run(
            &txns,
            &[pd("2025-02-01", "VTI", 25000, "$")],
            &scope("2025-06-30", ScopeMode::Include, &[]),
        );
        let vti = only(&report, "VTI");
        assert_eq!(vti.shares, Dec::new(10, 0));
        // the cost-less incoming leg must NOT taint the pool
        assert_eq!(vti.basis, Some(Dec::new(200_000, 2)));
        assert_eq!(
            vti.accounts,
            vec!["assets:broker:a".to_string(), "assets:broker:b".to_string()]
        );
    }

    // ---- taint and pricing ----

    #[test]
    fn costless_buy_taints_the_pool() {
        let txns = [
            txn(
                1,
                "2025-01-10",
                vec![buy_no_cost("assets:broker", "GLD", 10)],
                &[],
            ),
            txn(
                2,
                "2025-01-20",
                vec![buy("assets:broker", "VTI", 10, 20000, true)],
                &[],
            ),
        ];
        let prices = [
            pd("2025-02-01", "GLD", 18000, "$"),
            pd("2025-02-01", "VTI", 22000, "$"),
        ];
        let report = run(
            &txns,
            &prices,
            &scope("2025-06-30", ScopeMode::Include, &[]),
        );

        let gld = only(&report, "GLD");
        assert_eq!(gld.basis, None);
        assert_eq!(gld.gain, None);
        assert_eq!(gld.gain_pct, None);
        assert_eq!(gld.market_value, Some(Dec::new(1800, 0))); // priced via directive despite taint
        assert_eq!(
            report.warnings,
            vec![HoldingsWarning {
                symbol: "GLD".to_string(),
                kind: WarningKind::MissingBasis,
                message: report.warnings[0].message.clone(),
                // Anchored to the cost-less buy itself (txn 1), not to the VTI
                // purchase that happens to be the journal's latest transaction.
                txns: vec![Tindex(1)],
            }]
        );
        assert!(report.warnings[0].message.contains("GLD"));
        assert_eq!(report.totals.market_value, Dec::new(4000, 0));
        // Partial totals: GLD (tainted) is excluded, but VTI's basis/gain count.
        assert_eq!(report.totals.basis, Some(Dec::new(2000, 0))); // VTI $2000 only
        assert_eq!(report.totals.gain, Some(Dec::new(200, 0))); // VTI mv $2200 − $2000
        assert!(close(report.totals.gain_pct.unwrap(), 10.0)); // 200 / 2000
    }

    #[test]
    fn non_base_cost_converts_via_directive_else_taints() {
        let txns = [
            txn(
                1,
                "2025-01-10",
                vec![posting(
                    "a",
                    vec![with_cost(amt("VTI", 10, 0), 10000, true, "EUR")],
                    &[],
                )],
                &[],
            ), // 10 VTI @ €100
            txn(
                2,
                "2025-01-10",
                vec![posting(
                    "a",
                    vec![with_cost(amt("XYZ", 10, 0), 10000, true, "GBP")],
                    &[],
                )],
                &[],
            ), // no GBP→$ price: taint
        ];
        let prices = [
            pd("2025-01-01", "EUR", 110, "$"),
            pd("2025-02-01", "VTI", 15000, "$"),
            pd("2025-02-01", "XYZ", 15000, "$"),
        ];
        let report = run(
            &txns,
            &prices,
            &scope("2025-06-30", ScopeMode::Include, &[]),
        );
        assert_eq!(only(&report, "VTI").basis, Some(Dec::new(11_000_000, 4))); // €1000 × 1.10
        assert_eq!(only(&report, "XYZ").basis, None);
        assert_eq!(report.warnings.len(), 1);
        assert_eq!(report.warnings[0].symbol, "XYZ");
        assert_eq!(report.warnings[0].kind, WarningKind::MissingBasis);
    }

    #[test]
    fn falls_back_to_latest_cost_annotation_as_price() {
        let txns = [
            txn(
                1,
                "2025-01-10",
                vec![buy("assets:broker", "XXX", 10, 5000, true)],
                &[],
            ), // @ $50
            txn(
                2,
                "2025-03-01",
                vec![buy("assets:broker", "XXX", 4, 26000, false)],
                &[],
            ), // @@ $260 → $65/share
        ];
        let report = run(&txns, &[], &scope("2025-06-30", ScopeMode::Include, &[]));
        let xxx = only(&report, "XXX");
        let price = xxx.price.as_ref().expect("XXX priced from cost");
        assert_eq!(price.date, "2025-03-01");
        assert_eq!(price.source, PriceSource::Cost);
        assert_eq!(price.qty, Dec::new(65, 0));
        assert_eq!(xxx.shares, Dec::new(14, 0));
        assert_eq!(xxx.basis, Some(Dec::new(760, 0)));
        assert_eq!(xxx.market_value, Some(Dec::new(910, 0)));
        assert!(report.warnings.is_empty());
    }

    #[test]
    fn excludes_unpriced_from_totals_and_sorts_them_last() {
        let txns = [
            txn(
                1,
                "2025-01-10",
                vec![buy("assets:broker", "VTI", 10, 20000, true)],
                &[],
            ),
            txn(
                2,
                "2025-01-20",
                vec![buy_no_cost("assets:broker", "NOP", 3)],
                &[],
            ),
        ];
        let report = run(
            &txns,
            &[pd("2025-02-01", "VTI", 22000, "$")],
            &scope("2025-06-30", ScopeMode::Include, &[]),
        );

        let symbols: Vec<&str> = report.holdings.iter().map(|h| h.symbol.as_str()).collect();
        assert_eq!(symbols, ["VTI", "NOP"]);
        let nop = only(&report, "NOP");
        assert_eq!(nop.price, None);
        assert_eq!(nop.market_value, None);
        assert_eq!(report.totals.market_value, Dec::new(2200, 0));
        // NOP is unpriced (excluded from every total); the basis/gain are VTI's.
        assert_eq!(report.totals.basis, Some(Dec::new(2000, 0)));
        assert_eq!(report.totals.gain, Some(Dec::new(200, 0)));
        let kinds: Vec<(&str, WarningKind)> = report
            .warnings
            .iter()
            .map(|w| (w.symbol.as_str(), w.kind))
            .collect();
        assert_eq!(
            kinds,
            [
                ("NOP", WarningKind::Unpriced),
                ("NOP", WarningKind::MissingBasis)
            ]
        );
    }

    #[test]
    fn totals_are_partial_and_none_only_when_every_row_is_excluded() {
        // One tainted (cost-less) holding + one fully-known holding: the basis
        // total is the KNOWN holding's basis alone (partial), NOT refused.
        let mixed = [
            txn(
                1,
                "2025-01-10",
                vec![buy("assets:broker", "VTI", 10, 20000, true)],
                &[],
            ),
            txn(
                2,
                "2025-01-20",
                vec![buy_no_cost("assets:broker", "GLD", 5)],
                &[],
            ),
        ];
        let prices = [
            pd("2025-02-01", "VTI", 22000, "$"),
            pd("2025-02-01", "GLD", 18000, "$"),
        ];
        let report = run(
            &mixed,
            &prices,
            &scope("2025-06-30", ScopeMode::Include, &[]),
        );
        assert_eq!(
            report.totals.basis,
            Some(Dec::new(2000, 0)),
            "partial = VTI's basis only"
        );
        assert_eq!(report.totals.gain, Some(Dec::new(200, 0)));

        // An ALL-tainted portfolio (both priced, both cost-less) still yields a
        // null basis/gain total — the fully-known set is empty (honest dash).
        let all_tainted = [
            txn(
                1,
                "2025-01-10",
                vec![buy_no_cost("assets:broker", "GLD", 5)],
                &[],
            ),
            txn(
                2,
                "2025-01-20",
                vec![buy_no_cost("assets:broker", "SLV", 5)],
                &[],
            ),
        ];
        let report = run(
            &all_tainted,
            &[
                pd("2025-02-01", "GLD", 18000, "$"),
                pd("2025-02-01", "SLV", 2000, "$"),
            ],
            &scope("2025-06-30", ScopeMode::Include, &[]),
        );
        assert!(!report.totals.market_value.is_zero(), "both are priced");
        assert_eq!(report.totals.basis, None, "no fully-known row → dash");
        assert_eq!(report.totals.gain, None);
        assert_eq!(report.totals.gain_pct, None);
    }

    // ---- firstBasisDate ----

    #[test]
    fn first_basis_date_simple_buy() {
        let txns = [txn(
            1,
            "2025-01-10",
            vec![buy("a", "VTI", 10, 20000, true)],
            &[],
        )];
        let report = run(
            &txns,
            &[pd("2025-02-01", "VTI", 25000, "$")],
            &scope("2025-06-30", ScopeMode::Include, &[]),
        );
        assert_eq!(
            only(&report, "VTI").first_basis_date.as_deref(),
            Some("2025-01-10")
        );
    }

    #[test]
    fn first_basis_date_resets_on_rebuy() {
        let txns = [
            txn(1, "2025-01-10", vec![buy("a", "VTI", 10, 20000, true)], &[]),
            txn(2, "2025-02-10", vec![sell("a", "VTI", 10)], &[]),
            txn(3, "2025-03-10", vec![buy("a", "VTI", 4, 21000, true)], &[]),
        ];
        let report = run(
            &txns,
            &[pd("2025-02-01", "VTI", 25000, "$")],
            &scope("2025-06-30", ScopeMode::Include, &[]),
        );
        assert_eq!(
            only(&report, "VTI").first_basis_date.as_deref(),
            Some("2025-03-10")
        );
    }

    #[test]
    fn first_basis_date_partial_sell_keeps_original() {
        let txns = [
            txn(1, "2025-01-10", vec![buy("a", "VTI", 10, 20000, true)], &[]),
            txn(2, "2025-02-10", vec![sell("a", "VTI", 4)], &[]),
        ];
        let report = run(
            &txns,
            &[pd("2025-02-01", "VTI", 25000, "$")],
            &scope("2025-06-30", ScopeMode::Include, &[]),
        );
        assert_eq!(
            only(&report, "VTI").first_basis_date.as_deref(),
            Some("2025-01-10")
        );
    }

    #[test]
    fn first_basis_date_buy_more_keeps_earliest() {
        let txns = [
            txn(1, "2025-01-10", vec![buy("a", "VTI", 10, 20000, true)], &[]),
            txn(2, "2025-02-10", vec![buy("a", "VTI", 5, 22000, true)], &[]),
        ];
        let report = run(
            &txns,
            &[pd("2025-02-01", "VTI", 25000, "$")],
            &scope("2025-06-30", ScopeMode::Include, &[]),
        );
        assert_eq!(
            only(&report, "VTI").first_basis_date.as_deref(),
            Some("2025-01-10")
        );
    }

    // ---- row filtering ----

    #[test]
    fn drops_fully_sold_symbol_silently() {
        let txns = [
            txn(1, "2025-01-10", vec![buy("a", "VTI", 10, 20000, true)], &[]),
            txn(2, "2025-02-10", vec![sell("a", "VTI", 10)], &[]),
        ];
        let report = run(
            &txns,
            &[pd("2025-02-01", "VTI", 22000, "$")],
            &scope("2025-06-30", ScopeMode::Include, &[]),
        );
        assert!(report.holdings.is_empty());
        assert!(report.warnings.is_empty());
    }

    /// REVISED: the engine no longer drops a net-short pool, it reports it (the
    /// balance sheet values those shares, so hiding them broke reconciliation —
    /// see `report_invariants::holdings_reconcile_even_when_a_short_position_is_open`).
    /// The row carries the short share count and no basis/gain; hiding it is the
    /// SPA's job.
    #[test]
    fn reports_negative_pool_with_warning_but_no_basis() {
        let txns = [txn(1, "2025-01-10", vec![sell("a", "SHT", 5)], &[])];
        let report = run(
            &txns,
            &[pd("2025-02-01", "SHT", 1000, "$")],
            &scope("2025-06-30", ScopeMode::Include, &[]),
        );
        let sht = only(&report, "SHT");
        assert_eq!(sht.shares, Dec::new(-5, 0));
        assert_eq!(sht.market_value, Some(Dec::new(-50, 0)), "-5 × $10.00");
        assert_eq!(sht.basis, None, "the opening lot was never entered");
        assert_eq!(sht.gain, None);
        assert_eq!(sht.gain_pct, None);
        // No account nets positive, so no account "holds" it.
        assert!(sht.accounts.is_empty());
        // The negative value is the whole portfolio total, and is NOT smuggled
        // into the basis/gain totals.
        assert_eq!(report.totals.market_value, Dec::new(-50, 0));
        assert_eq!(report.totals.basis, None);
        assert_eq!(report.totals.gain, None);
        assert!(report.top_gainers.is_empty() && report.top_losers.is_empty());

        assert_eq!(report.warnings.len(), 1, "{:?}", report.warnings);
        assert_eq!(report.warnings[0].symbol, "SHT");
        assert_eq!(report.warnings[0].kind, WarningKind::NegativeShares);
        assert!(report.warnings[0].message.contains("never entered"));
    }

    // ---- asOf time travel ----

    fn aapl_txns() -> Vec<Transaction> {
        vec![
            txn(
                1,
                "2025-01-05",
                vec![posting(
                    "assets:broker",
                    vec![with_cost(amt("AAPL", 10, 0), 10000, true, "$")],
                    &[("name", "Apple Inc.")],
                )],
                &[],
            ),
            txn(
                2,
                "2025-06-05",
                vec![posting(
                    "assets:broker",
                    vec![with_cost(amt("AAPL", 10, 0), 12000, true, "$")],
                    &[],
                )],
                &[("name", "Apple Computer")],
            ),
        ]
    }

    #[test]
    fn early_asof_sees_first_lot_price_and_name() {
        let txns = aapl_txns();
        let prices = [
            pd("2025-01-15", "AAPL", 11000, "$"),
            pd("2025-07-01", "AAPL", 15000, "$"),
        ];
        let report = run(
            &txns,
            &prices,
            &scope("2025-03-01", ScopeMode::Include, &[]),
        );
        let aapl = only(&report, "AAPL");
        assert_eq!(aapl.shares, Dec::new(10, 0));
        assert_eq!(aapl.basis, Some(Dec::new(1000, 0)));
        assert_eq!(aapl.price.as_ref().unwrap().date, "2025-01-15");
        assert_eq!(aapl.price.as_ref().unwrap().qty, Dec::new(11000, 2));
        assert_eq!(aapl.name, "Apple Inc.");
    }

    #[test]
    fn late_asof_sees_both_lots_newer_price_and_txn_name() {
        let txns = aapl_txns();
        let prices = [
            pd("2025-01-15", "AAPL", 11000, "$"),
            pd("2025-07-01", "AAPL", 15000, "$"),
        ];
        let report = run(
            &txns,
            &prices,
            &scope("2025-12-31", ScopeMode::Include, &[]),
        );
        let aapl = only(&report, "AAPL");
        assert_eq!(aapl.shares, Dec::new(20, 0));
        assert_eq!(aapl.basis, Some(Dec::new(2200, 0)));
        assert_eq!(aapl.price.as_ref().unwrap().date, "2025-07-01");
        assert_eq!(aapl.price.as_ref().unwrap().qty, Dec::new(15000, 2));
        assert_eq!(aapl.name, "Apple Computer");
    }

    // ---- name resolution: inherited account-directive tags ----

    fn aapl_buy() -> Vec<Transaction> {
        vec![txn(
            1,
            "2024-01-01",
            vec![buy("assets:broker:aapl", "AAPL", 10, 22000, true)],
            &[],
        )]
    }

    fn aapl_prices() -> Vec<PriceDirective> {
        vec![pd("2024-02-01", "AAPL", 22500, "$")]
    }

    #[test]
    fn account_directive_name_used_when_no_posting_or_txn_name() {
        // The repro: the leaf account declares the name; nothing else does.
        let decls = [account_decl(
            "assets:broker:aapl",
            &[("name", "Apple Inc.")],
        )];
        let report = compute_holdings(
            &aapl_buy(),
            &aapl_prices(),
            &decls,
            &[],
            &scope("2024-12-31", ScopeMode::Include, &[]),
        )
        .expect("compute_holdings succeeds");
        assert_eq!(only(&report, "AAPL").name, "Apple Inc.");
    }

    #[test]
    fn posting_comment_name_wins_over_account_directive_name() {
        let txns = [txn(
            1,
            "2024-01-01",
            vec![posting(
                "assets:broker:aapl",
                vec![with_cost(amt("AAPL", 10, 0), 22000, true, "$")],
                &[("name", "Posting Wins")],
            )],
            &[],
        )];
        let decls = [account_decl(
            "assets:broker:aapl",
            &[("name", "Apple Inc.")],
        )];
        let report = compute_holdings(
            &txns,
            &aapl_prices(),
            &decls,
            &[],
            &scope("2024-12-31", ScopeMode::Include, &[]),
        )
        .expect("compute_holdings succeeds");
        assert_eq!(only(&report, "AAPL").name, "Posting Wins");
    }

    #[test]
    fn account_directive_name_wins_over_txn_name() {
        // Precedence check for the middle rung: account beats a txn-level name.
        let txns = [txn(
            1,
            "2024-01-01",
            vec![buy("assets:broker:aapl", "AAPL", 10, 22000, true)],
            &[("name", "Txn Name")],
        )];
        let decls = [account_decl(
            "assets:broker:aapl",
            &[("name", "Apple Inc.")],
        )];
        let report = compute_holdings(
            &txns,
            &aapl_prices(),
            &decls,
            &[],
            &scope("2024-12-31", ScopeMode::Include, &[]),
        )
        .expect("compute_holdings succeeds");
        assert_eq!(only(&report, "AAPL").name, "Apple Inc.");
    }

    #[test]
    fn ancestor_account_name_is_inherited_by_child_with_none() {
        // Only the ANCESTOR `assets:broker` declares a name; the posted leaf
        // `assets:broker:aapl` has no declaration of its own.
        let decls = [account_decl(
            "assets:broker",
            &[("name", "Broker Holdings")],
        )];
        let report = compute_holdings(
            &aapl_buy(),
            &aapl_prices(),
            &decls,
            &[],
            &scope("2024-12-31", ScopeMode::Include, &[]),
        )
        .expect("compute_holdings succeeds");
        assert_eq!(only(&report, "AAPL").name, "Broker Holdings");
    }

    // ---- name resolution: commodity-directive tags ----

    #[test]
    fn commodity_directive_name_used_for_symbol() {
        // The user's exact multi-tag `commodity` directives: the display name
        // lives on the directive; nothing else names the security.
        let commodities = [
            commodity_tags(
                "NAWGX",
                &[
                    ("CUSIP", "92913X811"),
                    ("basis", "64045.66"),
                    ("name", "VOYA GLOBAL HI DIV LOW VOL A"),
                    ("type", "mutualfund"),
                ],
            ),
            commodity_tags(
                "WMT",
                &[
                    ("CUSIP", "931142103"),
                    ("basis", "15358.22"),
                    ("name", "WALMART INC"),
                ],
            ),
            commodity_tags(
                "TEMFX",
                &[("name", "Templeton Foreign"), ("type", "mutualfund")],
            ),
        ];
        let txns = [txn(
            1,
            "2024-01-01",
            vec![
                buy("assets:broker:nawgx", "NAWGX", 10, 1000, true),
                buy("assets:broker:wmt", "WMT", 10, 1000, true),
                buy("assets:broker:temfx", "TEMFX", 10, 1000, true),
            ],
            &[],
        )];
        let report = compute_holdings(
            &txns,
            &[],
            &[],
            &commodities,
            &scope("2024-12-31", ScopeMode::Include, &[]),
        )
        .expect("compute_holdings succeeds");
        assert_eq!(only(&report, "NAWGX").name, "VOYA GLOBAL HI DIV LOW VOL A");
        assert_eq!(only(&report, "WMT").name, "WALMART INC");
        assert_eq!(only(&report, "TEMFX").name, "Templeton Foreign");
    }

    #[test]
    fn posting_name_overrides_commodity_directive_name() {
        // A per-posting `name:` still wins over the commodity directive.
        let commodities = [commodity_tags("WMT", &[("name", "WALMART INC")])];
        let txns = [txn(
            1,
            "2024-01-01",
            vec![posting(
                "assets:broker:wmt",
                vec![with_cost(amt("WMT", 10, 0), 1000, true, "$")],
                &[("name", "Posting Wins")],
            )],
            &[],
        )];
        let report = compute_holdings(
            &txns,
            &[],
            &[],
            &commodities,
            &scope("2024-12-31", ScopeMode::Include, &[]),
        )
        .expect("compute_holdings succeeds");
        assert_eq!(only(&report, "WMT").name, "Posting Wins");
    }

    #[test]
    fn commodity_directive_name_beats_account_directive_name() {
        // The commodity directive is the canonical security name, so it beats an
        // incidental account-directive `name:`.
        let commodities = [commodity_tags("WMT", &[("name", "WALMART INC")])];
        let decls = [account_decl("assets:broker:wmt", &[("name", "Brokerage")])];
        let txns = [txn(
            1,
            "2024-01-01",
            vec![buy("assets:broker:wmt", "WMT", 10, 1000, true)],
            &[],
        )];
        let report = compute_holdings(
            &txns,
            &[],
            &decls,
            &commodities,
            &scope("2024-12-31", ScopeMode::Include, &[]),
        )
        .expect("compute_holdings succeeds");
        assert_eq!(only(&report, "WMT").name, "WALMART INC");
    }

    #[test]
    fn commodity_directive_without_name_falls_through_to_symbol() {
        // Other tags (CUSIP/type) but NO `name` must NOT be mistaken for the
        // display name — with nothing else naming it, the row shows the symbol.
        let commodities = [commodity_tags(
            "WMT",
            &[("CUSIP", "931142103"), ("type", "stock")],
        )];
        let txns = [txn(
            1,
            "2024-01-01",
            vec![buy("assets:broker:wmt", "WMT", 10, 1000, true)],
            &[],
        )];
        let report = compute_holdings(
            &txns,
            &[],
            &[],
            &commodities,
            &scope("2024-12-31", ScopeMode::Include, &[]),
        )
        .expect("compute_holdings succeeds");
        assert_eq!(only(&report, "WMT").name, "WMT");
    }

    // ---- gainers and losers ----

    #[test]
    fn splits_gainers_and_losers_and_caps_at_five() {
        // All bought at $100/share: G1 +60% … G6 +10%, L1 -30% L2 -20% L3 -10%,
        // Z0 flat, T0 tainted (gain_pct None).
        let priced: [(&str, i128); 10] = [
            ("G1", 16000),
            ("G2", 15000),
            ("G3", 14000),
            ("G4", 13000),
            ("G5", 12000),
            ("G6", 11000),
            ("L1", 7000),
            ("L2", 8000),
            ("L3", 9000),
            ("Z0", 10000),
        ];
        let mut txns: Vec<Transaction> = priced
            .iter()
            .enumerate()
            .map(|(i, (symbol, _))| {
                #[allow(clippy::cast_possible_truncation)]
                let index = (i + 1) as u32;
                txn(
                    index,
                    "2025-01-10",
                    vec![buy("a", symbol, 1, 10000, true)],
                    &[],
                )
            })
            .collect();
        #[allow(clippy::cast_possible_truncation)]
        let last = (priced.len() + 1) as u32;
        txns.push(txn(
            last,
            "2025-01-10",
            vec![buy_no_cost("a", "T0", 1)],
            &[],
        ));
        let mut prices: Vec<PriceDirective> = priced
            .iter()
            .map(|(symbol, cents)| pd("2025-02-01", symbol, *cents, "$"))
            .collect();
        prices.push(pd("2025-02-01", "T0", 99900, "$"));

        let report = run(
            &txns,
            &prices,
            &scope("2025-06-30", ScopeMode::Include, &[]),
        );
        let gainers: Vec<&str> = report
            .top_gainers
            .iter()
            .map(|h| h.symbol.as_str())
            .collect();
        let losers: Vec<&str> = report
            .top_losers
            .iter()
            .map(|h| h.symbol.as_str())
            .collect();
        assert_eq!(gainers, ["G1", "G2", "G3", "G4", "G5"]); // > 0 only, desc, G6 capped off
        assert_eq!(losers, ["L1", "L2", "L3"]); // < 0 only, asc — Z0 and T0 in neither
    }

    #[test]
    fn empty_losers_when_everything_gained() {
        let txns = [
            txn(1, "2025-01-10", vec![buy("a", "AAA", 1, 10000, true)], &[]),
            txn(2, "2025-01-10", vec![buy("a", "BBB", 1, 10000, true)], &[]),
        ];
        let prices = [
            pd("2025-02-01", "AAA", 12000, "$"),
            pd("2025-02-01", "BBB", 11000, "$"),
        ];
        let report = run(
            &txns,
            &prices,
            &scope("2025-06-30", ScopeMode::Include, &[]),
        );
        let gainers: Vec<&str> = report
            .top_gainers
            .iter()
            .map(|h| h.symbol.as_str())
            .collect();
        assert_eq!(gainers, ["AAA", "BBB"]);
        assert!(report.top_losers.is_empty());
    }

    #[test]
    fn gainer_membership_keys_off_the_exact_gain_not_the_float_percent() {
        // Membership used to be `gain_pct.is_some_and(|p| p > 0.0)`, testing a
        // lossy `f64` projection of a quantity the engine already knows exactly.
        // `gain_pct` is `Some` only when the reference is strictly positive, so
        // it carries `gain`'s sign — but it is a division, and a division can
        // land on `0.0` (or `NaN`, when both operands underflow at extreme
        // scales) for a gain that is not zero, which silently dropped the row
        // from BOTH lists. Keying on `gain.mantissa` cannot.
        let txns = [
            txn(1, "2025-01-10", vec![buy("a", "UPP", 1, 10000, true)], &[]),
            txn(2, "2025-01-10", vec![buy("a", "DWN", 1, 10000, true)], &[]),
            txn(3, "2025-01-10", vec![buy("a", "FLT", 1, 10000, true)], &[]),
        ];
        let prices = [
            pd("2025-02-01", "UPP", 12000, "$"),
            pd("2025-02-01", "DWN", 8000, "$"),
            pd("2025-02-01", "FLT", 10000, "$"), // unchanged: a real zero
        ];
        let report = run(
            &txns,
            &prices,
            &scope("2025-06-30", ScopeMode::Include, &[]),
        );

        let names =
            |rows: &[Holding]| -> Vec<String> { rows.iter().map(|h| h.symbol.clone()).collect() };
        assert_eq!(names(&report.top_gainers), ["UPP"]);
        assert_eq!(names(&report.top_losers), ["DWN"]);

        // The invariant, stated directly against the exact figure: a row is a
        // gainer exactly when its `gain` is positive, a loser exactly when
        // negative, and a flat position is neither.
        for holding in &report.top_gainers {
            assert!(holding.gain.expect("a gainer has a gain").mantissa > 0);
        }
        for holding in &report.top_losers {
            assert!(holding.gain.expect("a loser has a gain").mantissa < 0);
        }
        let flat = only(&report, "FLT");
        assert_eq!(flat.gain, Some(Dec::zero()));

        // Nothing with a real, signed gain may be missing from both lists.
        for holding in &report.holdings {
            let Some(gain) = holding.gain else { continue };
            if holding.gain_pct.is_none() || gain.is_zero() {
                continue;
            }
            let listed = report
                .top_gainers
                .iter()
                .chain(&report.top_losers)
                .any(|row| row.symbol == holding.symbol);
            assert!(
                listed,
                "{} has a signed gain but is listed nowhere",
                holding.symbol
            );
        }
    }

    // ---- holdings net == balance-sheet net (equity/income share legs) ----

    #[test]
    fn share_transfer_in_via_equity_is_not_read_as_negative() {
        // Shares transferred in from another institution with the source booked
        // in SHARES to equity (ACATS-style): `assets:brokerA +5 TSLA` /
        // `equity:transfers -5 TSLA`. The balance sheet sums only asset+liability
        // accounts, so its TSLA net is +5. Counting the equity leg would net the
        // acquiring txn to zero (shares never pooled); a later sale would then
        // read −5 — a spurious "negative shares". The pool must track the asset
        // leg alone and stay equal to the balance-sheet net.
        let txns = [txn(
            1,
            "2024-06-01",
            vec![
                buy_no_cost("assets:brokerA", "TSLA", 5),
                sell("equity:transfers", "TSLA", 5),
            ],
            &[],
        )];
        let report = run(
            &txns,
            &[pd("2024-07-01", "TSLA", 30000, "$")],
            &scope("2026-06-30", ScopeMode::Include, &[]),
        );
        let tsla = only(&report, "TSLA");
        assert_eq!(tsla.shares, Dec::new(5, 0)); // matches the assets-only net
        assert_eq!(tsla.accounts, vec!["assets:brokerA".to_string()]);
        // A cost-less transfer-in has an unknown basis (tainted) — NOT a bogus
        // negative-shares warning.
        assert_eq!(tsla.basis, None);
        assert!(
            report
                .warnings
                .iter()
                .all(|w| w.kind != WarningKind::NegativeShares),
            "an equity-sourced transfer-in must not read as negative shares"
        );
    }

    #[test]
    fn share_transfer_in_via_equity_then_full_sell_nets_flat() {
        // Same equity-sourced transfer-in, then the whole position is sold. The
        // asset TSLA nets to 0 — dropped silently, exactly like the balance sheet
        // (which never sees the equity leg), with no negative-shares warning.
        let txns = [
            txn(
                1,
                "2024-06-01",
                vec![
                    buy_no_cost("assets:brokerA", "TSLA", 5),
                    sell("equity:transfers", "TSLA", 5),
                ],
                &[],
            ),
            txn(
                2,
                "2025-06-01",
                vec![sell("assets:brokerA", "TSLA", 5)],
                &[],
            ),
        ];
        let report = run(&txns, &[], &scope("2026-06-30", ScopeMode::Include, &[]));
        assert!(report.holdings.iter().all(|h| h.symbol != "TSLA"));
        assert!(report.warnings.is_empty());
    }

    #[test]
    fn income_denominated_share_leg_does_not_count_toward_net() {
        // An RSU vest booked with the income offset in SHARES: the +10 lands in
        // assets, the −10 in income. Only the asset leg is a holding.
        let txns = [txn(
            1,
            "2025-01-10",
            vec![
                buy_no_cost("assets:broker:tsla", "TSLA", 10),
                sell("income:rsu", "TSLA", 10),
            ],
            &[],
        )];
        let report = run(
            &txns,
            &[pd("2025-02-01", "TSLA", 30000, "$")],
            &scope("2026-06-30", ScopeMode::Include, &[]),
        );
        assert_eq!(only(&report, "TSLA").shares, Dec::new(10, 0));
        assert!(
            report
                .warnings
                .iter()
                .all(|w| w.kind != WarningKind::NegativeShares)
        );
    }

    #[test]
    fn negative_shares_warning_states_the_deficit() {
        // A genuine short (sold, never bought) still warns — now spelling out how
        // far below zero the position is.
        let txns = [txn(
            1,
            "2025-01-10",
            vec![sell("assets:brokerA", "SHT", 5)],
            &[],
        )];
        let report = run(&txns, &[], &scope("2025-06-30", ScopeMode::Include, &[]));
        // Two warnings now: the short itself, then `unpriced` — the row is
        // reported, so (like any other reported row) it is checked for a price.
        // The negative-shares warning is pushed first.
        assert_eq!(report.warnings.len(), 2, "{:?}", report.warnings);
        assert_eq!(report.warnings[1].kind, WarningKind::Unpriced);
        let message = &report.warnings[0].message;
        assert_eq!(report.warnings[0].kind, WarningKind::NegativeShares);
        assert!(message.contains("-5.00 shares"), "message was: {message}");
        assert!(message.contains("never entered"));

        // A fractional deficit renders to two decimals too.
        let frac = [txn(
            1,
            "2025-01-10",
            vec![posting("assets:brokerA", vec![amt("FRC", -45, 1)], &[])],
            &[],
        )];
        let report = run(&frac, &[], &scope("2025-06-30", ScopeMode::Include, &[]));
        assert!(
            report.warnings[0].message.contains("-4.50 shares"),
            "message was: {}",
            report.warnings[0].message
        );
    }

    // ---- gain window (`gain_since`) ----

    #[test]
    fn gain_since_windows_gain_against_value_at_start() {
        // 10 VTI @ $200 in Jan; priced $250 from Jun 2025, $300 from Jan 2026.
        let txns = [txn(
            1,
            "2025-01-10",
            vec![buy("assets:broker:vti", "VTI", 10, 20000, true)],
            &[],
        )];
        let prices = [
            pd("2025-06-01", "VTI", 25000, "$"),
            pd("2026-01-01", "VTI", 30000, "$"),
        ];

        // All-time (no window): gain = mv($3000) − basis($2000) = $1000.
        let all_time = run(
            &txns,
            &prices,
            &scope("2026-06-30", ScopeMode::Include, &[]),
        );
        let vti = only(&all_time, "VTI");
        assert_eq!(vti.basis, Some(Dec::new(2000, 0)));
        assert_eq!(vti.market_value, Some(Dec::new(3000, 0)));
        assert_eq!(vti.gain, Some(Dec::new(1000, 0)));

        // Windowed since 2025-07-01: value_at_start = 10 × $250 (latest ≤ start) =
        // $2500 → gain = $3000 − $2500 = $500; basis is unchanged (all-time).
        let windowed = run(
            &txns,
            &prices,
            &scope_since("2026-06-30", ScopeMode::Include, &[], "2025-07-01"),
        );
        let vti = only(&windowed, "VTI");
        assert_eq!(vti.basis, Some(Dec::new(2000, 0)), "basis stays all-time");
        assert_eq!(vti.market_value, Some(Dec::new(3000, 0)));
        assert_eq!(vti.gain, Some(Dec::new(500, 0)), "windowed gain");
        assert!(close(vti.gain_pct.unwrap(), (500.0 / 2500.0) * 100.0));
        // Totals mirror the window (basis stays all-time).
        assert_eq!(windowed.totals.market_value, Dec::new(3000, 0));
        assert_eq!(windowed.totals.basis, Some(Dec::new(2000, 0)));
        assert_eq!(windowed.totals.gain, Some(Dec::new(500, 0)));
    }

    #[test]
    fn gain_since_before_position_opened_measures_against_the_contribution() {
        // REVISED (was `..._counts_full_value_pct_undefined`). The window starts
        // BEFORE the buy, so `value_at_start` is 0 — but the $2000 spent inside
        // the window is a CONTRIBUTION, not a gain. The old expectation
        // (`gain = $2500`, the entire market value, `gain_pct = None`) is exactly
        // the HOLD-2 defect: it reported the money you put in as money you made.
        //
        // Now the reference is `value_at_start + contributions` = $0 + $2000, so
        // the gain is the $500 the position actually appreciated, and the
        // percentage is defined (25%) because there IS capital to measure
        // against — it just arrived mid-window rather than before it.
        let txns = [txn(
            1,
            "2025-03-10",
            vec![buy("assets:broker:vti", "VTI", 10, 20000, true)],
            &[],
        )];
        let report = run(
            &txns,
            &[pd("2025-01-01", "VTI", 25000, "$")],
            &scope_since("2026-06-30", ScopeMode::Include, &[], "2025-01-15"),
        );
        let vti = only(&report, "VTI");
        assert_eq!(vti.market_value, Some(Dec::new(2500, 0)));
        assert_eq!(
            vti.gain,
            Some(Dec::new(500, 0)),
            "only the appreciation over the $2000 contributed inside the window"
        );
        assert!(close(vti.gain_pct.unwrap(), 25.0));
        assert_eq!(vti.basis, Some(Dec::new(2000, 0)));
        // Totals follow the same reference.
        assert_eq!(report.totals.gain, Some(Dec::new(500, 0)));
    }

    #[test]
    fn windowed_gain_excludes_a_mid_window_contribution() {
        // HOLD-2 case 1: price FLAT at $100 throughout. Hold 10 VTI, buy 10 more
        // inside the window. The old engine reported `mv(asOf) − mv(start)` =
        // $2000 − $1000 = +$1000 (+100%) — the contribution itself.
        let txns = [
            txn(
                1,
                "2025-06-01",
                vec![
                    buy("assets:broker:vti", "VTI", 10, 10000, true),
                    posting("assets:broker:cash", vec![usd(-100_000)], &[]),
                ],
                &[],
            ),
            txn(
                2,
                "2026-03-01",
                vec![
                    buy("assets:broker:vti", "VTI", 10, 10000, true),
                    posting("assets:broker:cash", vec![usd(-100_000)], &[]),
                ],
                &[],
            ),
        ];
        let prices = [
            pd("2025-01-01", "VTI", 10000, "$"),
            pd("2026-01-01", "VTI", 10000, "$"),
            pd("2026-06-30", "VTI", 10000, "$"),
        ];
        let report = run(
            &txns,
            &prices,
            &scope_since("2026-06-30", ScopeMode::Include, &[], "2026-01-01"),
        );
        let vti = only(&report, "VTI");
        assert_eq!(vti.market_value, Some(Dec::new(2000, 0)));
        assert_eq!(vti.gain, Some(Dec::zero()), "a flat price cannot gain");
        assert!(close(vti.gain_pct.unwrap(), 0.0));
        assert_eq!(report.totals.gain, Some(Dec::zero()));
        assert!(report.top_gainers.is_empty(), "nothing actually gained");
    }

    #[test]
    fn windowed_gain_excludes_a_mid_window_withdrawal() {
        // HOLD-2 case 2: price FLAT at $150 throughout. Hold 20 VTI, sell 10
        // inside the window. The old engine reported $1500 − $3000 = −$1500
        // (−50%) — the proceeds, booked as a loss.
        let txns = [
            txn(
                1,
                "2025-06-01",
                vec![
                    buy("assets:broker:vti", "VTI", 20, 10000, true),
                    posting("assets:broker:cash", vec![usd(-200_000)], &[]),
                ],
                &[],
            ),
            txn(
                2,
                "2026-03-01",
                vec![
                    posting(
                        "assets:broker:vti",
                        vec![with_cost(amt("VTI", -10, 0), 15000, true, "$")],
                        &[],
                    ),
                    posting("assets:broker:cash", vec![usd(150_000)], &[]),
                ],
                &[],
            ),
        ];
        let prices = [
            pd("2025-01-01", "VTI", 15000, "$"),
            pd("2026-01-01", "VTI", 15000, "$"),
            pd("2026-06-30", "VTI", 15000, "$"),
        ];
        let report = run(
            &txns,
            &prices,
            &scope_since("2026-06-30", ScopeMode::Include, &[], "2026-01-01"),
        );
        let vti = only(&report, "VTI");
        assert_eq!(vti.market_value, Some(Dec::new(1500, 0)));
        // Split as hledger 2's `holdings -b` splits it: the sale turned $500 of
        // unrealised gain (10 × ($150 − $100)) into realised gain, so the
        // unrealised gain fell by $500 and $500 was realised. Together: $0, the
        // $1500 taken out is a withdrawal, not a loss.
        assert_eq!(vti.gain.map(Dec::normalized), Some(Dec::new(-500, 0)));
        assert_eq!(vti.realised.map(Dec::normalized), Some(Dec::new(500, 0)));
        assert_eq!(
            vti.gain
                .zip(vti.realised)
                .map(|(gain, realised)| gain.add(realised).expect("sum").normalized()),
            Some(Dec::zero()),
            "the $1500 taken out is a withdrawal, not a loss"
        );
        // Over the capital at work: $3000 at the start, less the $1500 of
        // proceeds, plus the $500 realised = $2000 (the start value plus the
        // net cost added, −$1000 of basis sold).
        assert!(close(vti.gain_pct.unwrap(), -25.0));
        assert_eq!(report.totals.realised, Some(Dec::new(50000, 2)));
    }

    // ---- realised gains (basis parity) ----

    /// 10 VTI @ $100, then 10 @ $200 (average $150); sell 5 @ $250 on
    /// 2026-03-01; sell the other 15 @ $300 on 2026-05-01.
    fn sold_out_vti() -> Vec<Transaction> {
        let sale = |index, date: &str, qty: i128, price: i128| {
            txn(
                index,
                date,
                vec![
                    posting(
                        "assets:broker:vti",
                        vec![with_cost(amt("VTI", -qty, 0), price, true, "$")],
                        &[],
                    ),
                    posting("assets:broker:cash", vec![usd(qty * price)], &[]),
                ],
                &[],
            )
        };
        vec![
            txn(
                1,
                "2025-06-01",
                vec![
                    buy("assets:broker:vti", "VTI", 10, 10000, true),
                    posting("assets:broker:cash", vec![usd(-100_000)], &[]),
                ],
                &[],
            ),
            txn(
                2,
                "2025-07-01",
                vec![
                    buy("assets:broker:vti", "VTI", 10, 20000, true),
                    posting("assets:broker:cash", vec![usd(-200_000)], &[]),
                ],
                &[],
            ),
            sale(3, "2026-03-01", 5, 25000),
            sale(4, "2026-05-01", 15, 30000),
        ]
    }

    #[test]
    fn a_sale_realises_its_proceeds_less_the_average_cost_sold() {
        let report = run(
            &sold_out_vti(),
            &[pd("2026-03-31", "VTI", 26000, "$")],
            &scope("2026-03-31", ScopeMode::Include, &[]),
        );
        let vti = only(&report, "VTI");
        // 5 × ($250 − $150) = $500; 15 left at $150 = $2250.
        assert_eq!(vti.realised.map(Dec::normalized), Some(Dec::new(500, 0)));
        assert_eq!(vti.basis.map(Dec::normalized), Some(Dec::new(2250, 0)));
        assert_eq!(
            report.totals.realised.map(Dec::normalized),
            Some(Dec::new(500, 0))
        );
        assert!(report.closed.is_empty());
    }

    #[test]
    fn a_sold_out_position_keeps_its_realised_gain_in_the_totals() {
        // All time: 5 × $100 + 15 × ($300 − $150) = $2750, with no row.
        let report = run(
            &sold_out_vti(),
            &[],
            &scope("2026-06-30", ScopeMode::Include, &[]),
        );
        assert!(report.holdings.is_empty());
        assert_eq!(report.closed.len(), 1);
        assert_eq!(report.closed[0].symbol, "VTI");
        assert_eq!(
            report.closed[0].realised.map(Dec::normalized),
            Some(Dec::new(2750, 0))
        );
        assert_eq!(
            report.totals.realised.map(Dec::normalized),
            Some(Dec::new(2750, 0))
        );

        // A window that starts after the first sale counts only the second.
        let windowed = run(
            &sold_out_vti(),
            &[pd("2026-03-31", "VTI", 26000, "$")],
            &scope_since("2026-06-30", ScopeMode::Include, &[], "2026-03-31"),
        );
        assert_eq!(
            windowed.closed[0].realised.map(Dec::normalized),
            Some(Dec::new(2250, 0))
        );

        // A window after the close lists nothing: the position closed before it.
        let later = run(
            &sold_out_vti(),
            &[],
            &scope_since("2026-12-31", ScopeMode::Include, &[], "2026-06-30"),
        );
        assert!(later.closed.is_empty());
        assert_eq!(later.totals.realised, Some(Dec::zero()));
    }

    #[test]
    fn a_sale_from_an_unknown_basis_realises_an_unknown_gain() {
        // A cost-less lot taints the pool, so what the sale made is unknown —
        // reported as such, never as the whole proceeds.
        let txns = [
            txn(
                1,
                "2025-06-01",
                vec![buy_no_cost("assets:broker:vti", "VTI", 10)],
                &[],
            ),
            txn(
                2,
                "2026-03-01",
                vec![
                    posting(
                        "assets:broker:vti",
                        vec![with_cost(amt("VTI", -4, 0), 25000, true, "$")],
                        &[],
                    ),
                    posting("assets:broker:cash", vec![usd(100_000)], &[]),
                ],
                &[],
            ),
        ];
        let report = run(
            &txns,
            &[pd("2026-03-31", "VTI", 26000, "$")],
            &scope("2026-03-31", ScopeMode::Include, &[]),
        );
        let vti = only(&report, "VTI");
        assert_eq!(vti.basis, None);
        assert_eq!(vti.realised, None);
        assert_eq!(report.totals.realised, None, "nothing known to sum");
    }

    #[test]
    fn a_transfer_out_of_scope_realises_nothing() {
        // A bare leg leaving the scope is a move, not a sale: no price, no gain.
        let txns = [
            txn(
                1,
                "2025-06-01",
                vec![
                    buy("assets:broker:vti", "VTI", 10, 10000, true),
                    posting("assets:broker:cash", vec![usd(-100_000)], &[]),
                ],
                &[],
            ),
            txn(
                2,
                "2026-03-01",
                vec![
                    sell("assets:broker:vti", "VTI", 4),
                    posting("assets:ira:vti", vec![amt("VTI", 4, 0)], &[]),
                ],
                &[],
            ),
        ];
        let report = run(
            &txns,
            &[pd("2026-03-31", "VTI", 26000, "$")],
            &scope("2026-03-31", ScopeMode::Include, &["assets:broker"]),
        );
        let vti = only(&report, "VTI");
        assert_eq!(vti.realised, Some(Dec::zero()));
        assert_eq!(vti.basis.map(Dec::normalized), Some(Dec::new(600, 0)));
    }

    #[test]
    fn windowed_gain_refuses_when_an_in_window_leg_cannot_be_valued() {
        // A mid-window lot is bought with a cost annotated in a currency that has
        // no rate to the base, so the contribution's size is unknowable — the
        // windowed gain is refused rather than silently counting the arrival as a
        // gain.
        let txns = [
            txn(
                1,
                "2025-06-01",
                vec![buy("assets:broker:zzz", "ZZZ", 10, 10000, true)],
                &[],
            ),
            txn(
                2,
                "2026-03-01",
                vec![posting(
                    "assets:broker:zzz",
                    vec![with_cost(amt("ZZZ", 10, 0), 10000, true, "GBP")],
                    &[],
                )],
                &[],
            ),
        ];
        // No GBP→$ rate anywhere, so the £1000 cost cannot be sized in dollars.
        let prices = [
            pd("2026-01-01", "ZZZ", 10000, "$"),
            pd("2026-06-30", "ZZZ", 10000, "$"),
        ];
        let report = run(
            &txns,
            &prices,
            &scope_since("2026-06-30", ScopeMode::Include, &[], "2026-01-01"),
        );
        let zzz = only(&report, "ZZZ");
        assert_eq!(zzz.market_value, Some(Dec::new(2000, 0)));
        assert_eq!(zzz.gain, None, "an unvaluable in-window flow refuses");
        assert_eq!(zzz.gain_pct, None);
        assert_eq!(report.totals.gain, None);
    }

    // ---- stock splits (HOLD-1) ----

    /// 10 AAPL bought cleanly at $100 — basis $1000 — for the split cases.
    fn opened_aapl() -> Transaction {
        txn(
            1,
            "2025-01-05",
            vec![
                buy("assets:broker:aapl", "AAPL", 10, 10000, true),
                posting("assets:broker:cash", vec![usd(-100_000)], &[]),
            ],
            &[],
        )
    }

    #[test]
    fn split_booked_against_equity_scales_shares_and_keeps_basis() {
        // Spelling A: `assets +10 AAPL` / `equity:splits -10 AAPL`. The share-only
        // leg has no cost, which used to taint the pool: basis and gain both
        // collapsed to null, and took the portfolio totals with them.
        let txns = [
            opened_aapl(),
            txn(
                2,
                "2025-06-01",
                vec![
                    buy_no_cost("assets:broker:aapl", "AAPL", 10),
                    sell("equity:splits", "AAPL", 10),
                ],
                &[],
            ),
        ];
        let report = run(
            &txns,
            &[pd("2025-07-01", "AAPL", 6000, "$")],
            &scope("2025-12-31", ScopeMode::Include, &[]),
        );
        let aapl = only(&report, "AAPL");
        assert_eq!(aapl.shares, Dec::new(20, 0));
        assert_eq!(aapl.basis, Some(Dec::new(100_000, 2)), "basis survives");
        assert_eq!(aapl.market_value, Some(Dec::new(1200, 0)));
        assert_eq!(aapl.gain, Some(Dec::new(200, 0)));
        assert_eq!(
            aapl.first_basis_date.as_deref(),
            Some("2025-01-05"),
            "a split does not restart the holding period"
        );
        assert!(report.warnings.is_empty(), "{:?}", report.warnings);
        assert_eq!(report.totals.basis, Some(Dec::new(1000, 0)));
        assert_eq!(report.totals.gain, Some(Dec::new(200, 0)));
    }

    #[test]
    fn split_as_a_same_account_pair_scales_shares_and_keeps_basis() {
        // Spelling B: `assets -10 AAPL` / `assets +20 AAPL`. This one used to
        // wipe the basis TWICE — `reduce_basis(basis, 0, 10)` zeroed it and the
        // cost-less `+20` then tainted it and reset `first_basis_date`.
        let txns = [
            opened_aapl(),
            txn(
                2,
                "2025-06-01",
                vec![
                    sell("assets:broker:aapl", "AAPL", 10),
                    buy_no_cost("assets:broker:aapl", "AAPL", 20),
                    sell("equity:splits", "AAPL", 10),
                ],
                &[],
            ),
        ];
        let report = run(
            &txns,
            &[pd("2025-07-01", "AAPL", 6000, "$")],
            &scope("2025-12-31", ScopeMode::Include, &[]),
        );
        let aapl = only(&report, "AAPL");
        assert_eq!(aapl.shares, Dec::new(20, 0));
        assert_eq!(aapl.basis, Some(Dec::new(100_000, 2)));
        assert_eq!(aapl.first_basis_date.as_deref(), Some("2025-01-05"));
        assert!(report.warnings.is_empty(), "{:?}", report.warnings);
    }

    #[test]
    fn reverse_split_scales_down_and_keeps_basis() {
        // 1-for-2: 10 AAPL become 5. The share count halves, the basis does not.
        let txns = [
            opened_aapl(),
            txn(
                2,
                "2025-06-01",
                vec![
                    sell("assets:broker:aapl", "AAPL", 10),
                    buy_no_cost("assets:broker:aapl", "AAPL", 5),
                    buy_no_cost("equity:splits", "AAPL", 5),
                ],
                &[],
            ),
        ];
        let report = run(
            &txns,
            &[pd("2025-07-01", "AAPL", 24000, "$")],
            &scope("2025-12-31", ScopeMode::Include, &[]),
        );
        let aapl = only(&report, "AAPL");
        assert_eq!(aapl.shares, Dec::new(5, 0));
        assert_eq!(aapl.basis, Some(Dec::new(100_000, 2)));
        assert_eq!(aapl.market_value, Some(Dec::new(1200, 0)));
        assert!(report.warnings.is_empty(), "{:?}", report.warnings);
    }

    #[test]
    fn a_bare_sell_is_never_read_as_a_reverse_split() {
        // Guard: a one-sided cost-less DISPOSAL (no cash, no equity counter-leg)
        // is a sale, not a re-denomination — it must still reduce the basis
        // proportionally. Reading it as a split would leave the basis of a
        // half-sold position at its full original value.
        let txns = [
            opened_aapl(),
            txn(
                2,
                "2025-06-01",
                vec![sell("assets:broker:aapl", "AAPL", 5)],
                &[],
            ),
        ];
        let report = run(
            &txns,
            &[pd("2025-07-01", "AAPL", 12000, "$")],
            &scope("2025-12-31", ScopeMode::Include, &[]),
        );
        let aapl = only(&report, "AAPL");
        assert_eq!(aapl.shares, Dec::new(5, 0));
        assert_eq!(
            aapl.basis,
            Some(Dec::new(50000, 2)),
            "half the basis leaves"
        );
    }

    #[test]
    fn a_share_leg_paired_with_cash_is_never_read_as_a_split() {
        // Guard: any cash consideration in the transaction means value moved, so
        // the cost-less leg is an acquisition with an unknown basis, not a split.
        let txns = [
            opened_aapl(),
            txn(
                2,
                "2025-06-01",
                vec![
                    buy_no_cost("assets:broker:aapl", "AAPL", 10),
                    posting("assets:broker:cash", vec![usd(-120_000)], &[]),
                ],
                &[],
            ),
        ];
        let report = run(
            &txns,
            &[pd("2025-07-01", "AAPL", 12000, "$")],
            &scope("2025-12-31", ScopeMode::Include, &[]),
        );
        let aapl = only(&report, "AAPL");
        assert_eq!(aapl.shares, Dec::new(20, 0));
        assert_eq!(aapl.basis, None, "a cost-less purchase still taints");
        assert_eq!(report.warnings[0].kind, WarningKind::MissingBasis);
    }

    #[test]
    fn an_rsu_vest_into_an_open_position_is_never_read_as_a_split() {
        // Guard: the income leg proves shares arrived from outside as
        // compensation, so their basis is genuinely unknown.
        let txns = [
            opened_aapl(),
            txn(
                2,
                "2025-06-01",
                vec![
                    buy_no_cost("assets:broker:aapl", "AAPL", 10),
                    sell("income:rsu", "AAPL", 10),
                ],
                &[],
            ),
        ];
        let report = run(
            &txns,
            &[pd("2025-07-01", "AAPL", 12000, "$")],
            &scope("2025-12-31", ScopeMode::Include, &[]),
        );
        let aapl = only(&report, "AAPL");
        assert_eq!(aapl.shares, Dec::new(20, 0));
        assert_eq!(aapl.basis, None);
    }

    #[test]
    fn split_detection_ignores_a_second_security_in_the_same_transaction() {
        // Guard: an exchange (`-10 AAPL` / `+5 XYZ`) moves value between two
        // securities and is not a re-denomination of either.
        let txns = [
            opened_aapl(),
            txn(
                2,
                "2025-06-01",
                vec![
                    sell("assets:broker:aapl", "AAPL", 5),
                    buy_no_cost("assets:broker:xyz", "XYZ", 5),
                ],
                &[],
            ),
        ];
        let report = run(
            &txns,
            &[
                pd("2025-07-01", "AAPL", 12000, "$"),
                pd("2025-07-01", "XYZ", 12000, "$"),
            ],
            &scope("2025-12-31", ScopeMode::Include, &[]),
        );
        assert_eq!(only(&report, "AAPL").shares, Dec::new(5, 0));
        assert_eq!(
            only(&report, "AAPL").basis,
            Some(Dec::new(50000, 2)),
            "the AAPL sale still reduces AAPL's basis"
        );
        assert_eq!(only(&report, "XYZ").basis, None);
    }

    #[test]
    fn equity_transfer_into_an_already_held_symbol_reads_as_a_split() {
        // PINS THE ACCEPTED AMBIGUITY. An ACATS-style transfer-in booked against
        // equity is spelled identically to a split; when the pool is EMPTY the
        // two are distinguishable (see
        // `share_transfer_in_via_equity_is_not_read_as_negative`, which still
        // taints), but when the same symbol is already held they are not, and the
        // engine chooses the split reading. The consequence — basis unchanged for
        // a larger share count — is deliberate and documented on
        // `is_redenomination`; this test exists so the choice cannot drift
        // silently.
        let txns = [
            opened_aapl(),
            txn(
                2,
                "2025-06-01",
                vec![
                    buy_no_cost("assets:broker:aapl", "AAPL", 10),
                    sell("equity:transfers", "AAPL", 10),
                ],
                &[],
            ),
        ];
        let report = run(
            &txns,
            &[pd("2025-07-01", "AAPL", 12000, "$")],
            &scope("2025-12-31", ScopeMode::Include, &[]),
        );
        let aapl = only(&report, "AAPL");
        assert_eq!(aapl.shares, Dec::new(20, 0));
        assert_eq!(aapl.basis, Some(Dec::new(100_000, 2)));
    }

    // ---- taint cleared by a clean close ----

    #[test]
    fn a_clean_close_clears_the_taint_so_the_new_lot_reports_its_real_basis() {
        // Gifted 10 GLD with no cost (basis unknowable), sell ALL 10, then buy 5
        // @ $200. The 5 held were bought for exactly $1000 with a full cost
        // annotation and the unknown-cost shares are gone, so the basis IS
        // knowable. Rust used to report `basis: None` here forever — `taint_with`
        // is "first cause wins" and nothing ever cleared it — while the TS engine
        // reported $1000. Verified against a live server before the fix.
        let txns = [
            txn(
                1,
                "2025-01-10",
                vec![
                    posting("assets:broker:gld", vec![amt("GLD", 10, 0)], &[]),
                    posting("income:gifts", vec![amt("GLD", -10, 0)], &[]),
                ],
                &[],
            ),
            txn(
                2,
                "2025-06-01",
                vec![
                    posting(
                        "assets:broker:gld",
                        vec![with_cost(amt("GLD", -10, 0), 15000, true, "$")],
                        &[],
                    ),
                    posting("assets:broker:cash", vec![usd(150_000)], &[]),
                ],
                &[],
            ),
            txn(
                3,
                "2025-09-01",
                vec![
                    buy("assets:broker:gld", "GLD", 5, 20000, true),
                    posting("assets:broker:cash", vec![usd(-100_000)], &[]),
                ],
                &[],
            ),
        ];
        let report = run(
            &txns,
            &[pd("2025-12-31", "GLD", 22000, "$")],
            &scope("2025-12-31", ScopeMode::Include, &[]),
        );
        let gld = only(&report, "GLD");
        assert_eq!(gld.shares, Dec::new(5, 0));
        assert_eq!(
            gld.basis,
            Some(Dec::new(100_000, 2)),
            "the 5 held were bought for $1000, annotated"
        );
        assert_eq!(
            gld.gain,
            Some(Dec::new(10_000, 2)),
            "$1100 mv - $1000 basis"
        );
        assert!(
            report
                .warnings
                .iter()
                .all(|w| w.kind != WarningKind::MissingBasis),
            "nothing held has an unknown cost: {:?}",
            report.warnings
        );
        assert_eq!(report.totals.basis, Some(Dec::new(100_000, 2)));
    }

    #[test]
    fn passing_through_zero_from_below_does_not_clear_the_taint() {
        // The guard that makes the reset above sound. Buy 10 @ $100, oversell 15
        // (shares -5), then buy 5 — shares land on exactly 0 and a later buy sees
        // `leg_before == 0`. But this pool never CLOSED; it was oversold, so the
        // 5 that arrive next still sit on lots that were never entered.
        let txns = [
            txn(
                1,
                "2025-01-05",
                vec![
                    buy("assets:broker:vti", "VTI", 10, 10000, true),
                    posting("assets:broker:cash", vec![usd(-100_000)], &[]),
                ],
                &[],
            ),
            txn(
                2,
                "2025-03-01",
                vec![
                    posting(
                        "assets:broker:vti",
                        vec![with_cost(amt("VTI", -15, 0), 12000, true, "$")],
                        &[],
                    ),
                    posting("assets:broker:cash", vec![usd(180_000)], &[]),
                ],
                &[],
            ),
            txn(
                3,
                "2025-04-01",
                vec![
                    buy("assets:broker:vti", "VTI", 5, 20000, true),
                    posting("assets:broker:cash", vec![usd(-100_000)], &[]),
                ],
                &[],
            ),
            txn(
                4,
                "2025-05-01",
                vec![
                    buy("assets:broker:vti", "VTI", 5, 20000, true),
                    posting("assets:broker:cash", vec![usd(-100_000)], &[]),
                ],
                &[],
            ),
        ];
        let report = run(
            &txns,
            &[pd("2025-07-01", "VTI", 30000, "$")],
            &scope("2025-12-31", ScopeMode::Include, &[]),
        );
        let vti = only(&report, "VTI");
        assert_eq!(vti.shares, Dec::new(5, 0));
        assert_eq!(
            vti.basis, None,
            "oversold: passing through zero from below is not a clean close"
        );
    }

    // ---- oversold-then-reopened pools (HOLD-4) ----

    #[test]
    fn oversold_then_reopened_pool_reports_an_unknown_basis_and_warns() {
        // Buy 10 @ $100, oversell 15 (the opening lot was never entered), re-buy
        // 10 @ $200 → 5 shares held. The old engine zeroed the basis at the
        // crossing and then piled the full $2000 re-buy on top, reporting
        // `basis $2000` ($400/share) for shares whose true average cost is $200 —
        // and, because the pool is positive again at `as_of`, it showed no
        // warning at all.
        let txns = [
            txn(
                1,
                "2025-01-05",
                vec![
                    buy("assets:broker:vti", "VTI", 10, 10000, true),
                    posting("assets:broker:cash", vec![usd(-100_000)], &[]),
                ],
                &[],
            ),
            txn(
                2,
                "2025-03-01",
                vec![
                    posting(
                        "assets:broker:vti",
                        vec![with_cost(amt("VTI", -15, 0), 12000, true, "$")],
                        &[],
                    ),
                    posting("assets:broker:cash", vec![usd(180_000)], &[]),
                ],
                &[],
            ),
            txn(
                3,
                "2025-05-01",
                vec![
                    buy("assets:broker:vti", "VTI", 10, 20000, true),
                    posting("assets:broker:cash", vec![usd(-200_000)], &[]),
                ],
                &[],
            ),
        ];
        let report = run(
            &txns,
            &[pd("2025-07-01", "VTI", 30000, "$")],
            &scope("2025-12-31", ScopeMode::Include, &[]),
        );
        let vti = only(&report, "VTI");
        assert_eq!(vti.shares, Dec::new(5, 0));
        assert_eq!(vti.basis, None, "the average cost is genuinely unknowable");
        assert_eq!(vti.gain, None, "no basis, no gain — not a confident −$500");
        assert_eq!(vti.market_value, Some(Dec::new(1500, 0)));
        let negatives: Vec<&HoldingsWarning> = report
            .warnings
            .iter()
            .filter(|w| w.kind == WarningKind::NegativeShares)
            .collect();
        assert_eq!(negatives.len(), 1, "{:?}", report.warnings);
        assert!(negatives[0].message.contains("dipped below zero"));
        // The taint is reported once, by the warning that explains the cause.
        assert!(
            report
                .warnings
                .iter()
                .all(|w| w.kind != WarningKind::MissingBasis)
        );
        assert_eq!(report.totals.basis, None);
    }

    // ---- FX for directive prices ----

    #[test]
    fn directive_price_in_a_non_base_commodity_is_converted() {
        // `P XYZ 100.00 EUR` + `P EUR $1.10` prices XYZ at $110. The directive
        // path used to demand an exact base match, so XYZ silently fell back to a
        // stale cost annotation (or read as unpriced) while the cost path had
        // been converting all along.
        let txns = [txn(
            1,
            "2025-01-05",
            vec![
                buy("assets:broker:xyz", "XYZ", 10, 9000, true),
                posting("assets:broker:cash", vec![usd(-90000)], &[]),
            ],
            &[],
        )];
        let prices = [
            pd("2025-02-01", "XYZ", 10000, "EUR"),
            pd("2025-02-01", "EUR", 110, "$"),
            pd("2025-02-01", "VTI", 12000, "$"),
        ];
        let report = run(
            &txns,
            &prices,
            &scope("2025-12-31", ScopeMode::Include, &[]),
        );
        assert_eq!(report.base, "$");
        let xyz = only(&report, "XYZ");
        let price = xyz.price.as_ref().expect("XYZ priced via the FX chain");
        assert_eq!(price.source, PriceSource::Directive);
        assert_eq!(price.date, "2025-02-01");
        assert_eq!(price.qty, Dec::new(11000, 2)); // €100.00 × 1.10
        assert_eq!(xyz.market_value, Some(Dec::new(1100, 0)));
        assert!(report.warnings.is_empty(), "{:?}", report.warnings);
    }

    #[test]
    fn a_base_direct_directive_still_wins_over_a_convertible_one() {
        let txns = [txn(
            1,
            "2025-01-05",
            vec![buy("assets:broker:xyz", "XYZ", 10, 9000, true)],
            &[],
        )];
        let prices = [
            pd("2025-02-01", "XYZ", 10000, "EUR"),
            pd("2025-01-15", "XYZ", 5000, "$"),
            pd("2025-02-01", "EUR", 110, "$"),
            pd("2025-02-01", "VTI", 12000, "$"),
        ];
        let report = run(
            &txns,
            &prices,
            &scope("2025-12-31", ScopeMode::Include, &[]),
        );
        let price = only(&report, "XYZ").price.as_ref().expect("priced");
        assert_eq!(price.qty, Dec::new(5000, 2), "the $ directive wins");
        assert_eq!(price.date, "2025-01-15");
    }

    /// With nothing priced in the base, the LATEST convertible directive wins —
    /// the reverse walk must not stop at the first one it can convert.
    #[test]
    fn the_latest_convertible_directive_wins_when_none_is_in_base() {
        let txns = [txn(
            1,
            "2025-01-05",
            vec![buy("assets:broker:xyz", "XYZ", 10, 9000, true)],
            &[],
        )];
        let prices = [
            pd("2025-01-15", "XYZ", 5000, "EUR"),
            pd("2025-02-01", "XYZ", 10000, "EUR"),
            pd("2025-02-01", "EUR", 110, "$"),
            pd("2025-02-01", "VTI", 12000, "$"),
        ];
        let report = run(
            &txns,
            &prices,
            &scope("2025-12-31", ScopeMode::Include, &[]),
        );
        assert_eq!(report.base, "$");
        let price = only(&report, "XYZ").price.as_ref().expect("priced");
        assert_eq!(price.qty, Dec::new(11000, 2), "€100.00 × 1.10, not €50.00");
        assert_eq!(price.date, "2025-02-01");
    }

    /// Same date, declared twice: the LAST declaration wins, and an older
    /// directive later in the file does not displace it. The date order comes
    /// from `PriceDb`'s stable sort now rather than from the raw slice, so pin
    /// both halves of the tie-break.
    #[test]
    fn a_later_same_date_directive_supersedes_the_earlier_one() {
        let txns = [txn(
            1,
            "2025-01-05",
            vec![buy("assets:broker:vti", "VTI", 10, 20000, true)],
            &[],
        )];
        let prices = [
            pd("2025-02-01", "VTI", 30000, "$"),
            pd("2025-02-01", "VTI", 31000, "$"),
            pd("2025-01-01", "VTI", 10000, "$"),
        ];
        let report = run(
            &txns,
            &prices,
            &scope("2025-12-31", ScopeMode::Include, &[]),
        );
        let price = only(&report, "VTI").price.as_ref().expect("priced");
        assert_eq!(price.qty, Dec::new(31000, 2));
        assert_eq!(price.date, "2025-02-01");
    }

    /// A directive dated after `as_of` is not in effect and must not be read.
    #[test]
    fn a_directive_dated_after_the_as_of_is_ignored() {
        let txns = [txn(
            1,
            "2025-01-05",
            vec![buy("assets:broker:vti", "VTI", 10, 20000, true)],
            &[],
        )];
        let prices = [
            pd("2025-06-30", "VTI", 30000, "$"),
            pd("2026-01-01", "VTI", 99900, "$"),
        ];
        let report = run(
            &txns,
            &prices,
            &scope("2025-12-31", ScopeMode::Include, &[]),
        );
        let price = only(&report, "VTI").price.as_ref().expect("priced");
        assert_eq!(price.qty, Dec::new(30000, 2));
        assert_eq!(price.date, "2025-06-30");
    }

    #[test]
    fn unconvertible_cost_warning_names_the_commodity() {
        // The taint message used to claim the lot was "acquired without a cost
        // annotation" even when it carried one that simply could not be valued.
        let txns = [
            txn(
                1,
                "2025-01-10",
                vec![posting(
                    "a",
                    vec![with_cost(amt("XYZ", 10, 0), 10000, true, "GBP")],
                    &[],
                )],
                &[],
            ),
            txn(2, "2025-01-10", vec![buy_no_cost("a", "NOP", 10)], &[]),
        ];
        let prices = [
            pd("2025-02-01", "XYZ", 15000, "$"),
            pd("2025-02-01", "NOP", 15000, "$"),
        ];
        let report = run(
            &txns,
            &prices,
            &scope("2025-06-30", ScopeMode::Include, &[]),
        );
        let messages: BTreeMap<&str, &str> = report
            .warnings
            .iter()
            .map(|w| (w.symbol.as_str(), w.message.as_str()))
            .collect();
        assert!(
            messages["XYZ"].contains("cost annotated in GBP"),
            "was: {}",
            messages["XYZ"]
        );
        assert!(messages["NOP"].contains("acquired without a cost annotation"));
    }

    // ---- same-transaction round trips ----

    #[test]
    fn same_transaction_round_trip_at_a_new_price_repools_the_basis() {
        // Hold 10 VTI (basis $1000); one transaction sells all 10 at $100 and
        // re-buys 10 at $500. The zero-net shortcut used to swallow the whole
        // transaction, leaving `basis $1000` against a $5000 market value and
        // reporting a +400% gain that never happened.
        let txns = [
            txn(
                1,
                "2025-01-05",
                vec![
                    buy("assets:broker:vti", "VTI", 10, 10000, true),
                    posting("assets:broker:cash", vec![usd(-100_000)], &[]),
                ],
                &[],
            ),
            txn(
                2,
                "2025-03-01",
                vec![
                    posting(
                        "assets:broker:vti",
                        vec![with_cost(amt("VTI", -10, 0), 10000, true, "$")],
                        &[],
                    ),
                    buy("assets:broker:vti", "VTI", 10, 50000, true),
                    posting("assets:broker:cash", vec![usd(-400_000)], &[]),
                ],
                &[],
            ),
        ];
        let report = run(
            &txns,
            &[pd("2025-07-01", "VTI", 50000, "$")],
            &scope("2025-12-31", ScopeMode::Include, &[]),
        );
        let vti = only(&report, "VTI");
        assert_eq!(vti.shares, Dec::new(10, 0));
        assert_eq!(vti.basis, Some(Dec::new(500_000, 2)), "re-costed at $500");
        assert_eq!(vti.market_value, Some(Dec::new(5000, 0)));
        assert_eq!(vti.gain, Some(Dec::zero()));
    }

    #[test]
    fn a_transfer_costed_identically_on_both_legs_is_still_a_pure_move() {
        // Guard for the round-trip fix: costs that cancel exactly mean the
        // position merely moved accounts at one price — the basis is untouched.
        let txns = [
            txn(
                1,
                "2025-01-05",
                vec![buy("assets:broker:a", "VTI", 10, 10000, true)],
                &[],
            ),
            txn(
                2,
                "2025-03-01",
                vec![
                    posting(
                        "assets:broker:a",
                        vec![with_cost(amt("VTI", -4, 0), 25000, true, "$")],
                        &[],
                    ),
                    buy("assets:broker:b", "VTI", 4, 25000, true),
                ],
                &[],
            ),
        ];
        let report = run(
            &txns,
            &[pd("2025-07-01", "VTI", 25000, "$")],
            &scope("2025-12-31", ScopeMode::Include, &[]),
        );
        let vti = only(&report, "VTI");
        assert_eq!(vti.shares, Dec::new(10, 0));
        assert_eq!(vti.basis, Some(Dec::new(100_000, 2)), "unchanged");
        assert_eq!(
            vti.accounts,
            vec!["assets:broker:a".to_string(), "assets:broker:b".to_string()]
        );
    }

    // ---- return of capital ----

    #[test]
    fn return_of_capital_reduces_the_basis() {
        // Cash paid out of the account that holds AAPL — and nothing else — is a
        // return of the capital invested, so the basis falls from $1000 to $970.
        let txns = [
            opened_aapl(),
            txn(
                2,
                "2025-04-01",
                vec![
                    posting("assets:broker:cash", vec![usd(3000)], &[]),
                    posting("assets:broker:aapl", vec![usd(-3000)], &[]),
                ],
                &[],
            ),
        ];
        let report = run(
            &txns,
            &[pd("2025-07-01", "AAPL", 11000, "$")],
            &scope("2025-12-31", ScopeMode::Include, &[]),
        );
        let aapl = only(&report, "AAPL");
        assert_eq!(aapl.shares, Dec::new(10, 0), "shares are untouched");
        assert_eq!(aapl.basis, Some(Dec::new(97000, 2)));
        assert_eq!(aapl.gain, Some(Dec::new(130, 0))); // $1100 − $970
    }

    #[test]
    fn an_ordinary_dividend_leaves_shares_and_basis_alone() {
        // Pins the behaviour that is already right: a dividend lands in a CASH
        // account, so it never reaches the security's basis.
        let txns = [
            opened_aapl(),
            txn(
                2,
                "2025-05-01",
                vec![
                    posting("assets:broker:cash", vec![usd(2500)], &[]),
                    posting("income:dividends", vec![usd(-2500)], &[]),
                ],
                &[],
            ),
        ];
        let report = run(
            &txns,
            &[pd("2025-07-01", "AAPL", 11000, "$")],
            &scope("2025-12-31", ScopeMode::Include, &[]),
        );
        let aapl = only(&report, "AAPL");
        assert_eq!(aapl.shares, Dec::new(10, 0));
        assert_eq!(aapl.basis, Some(Dec::new(100_000, 2)));
    }

    #[test]
    fn cash_in_an_account_holding_two_securities_never_touches_a_basis() {
        // Guard: the adjustment is only attributable when the account holds
        // exactly one security. A mixed account's cash movements are left alone.
        let txns = [
            txn(
                1,
                "2025-01-05",
                vec![
                    buy("assets:broker", "AAPL", 10, 10000, true),
                    buy("assets:broker", "VTI", 10, 10000, true),
                ],
                &[],
            ),
            txn(
                2,
                "2025-04-01",
                vec![
                    posting("assets:bank", vec![usd(3000)], &[]),
                    posting("assets:broker", vec![usd(-3000)], &[]),
                ],
                &[],
            ),
        ];
        let report = run(
            &txns,
            &[
                pd("2025-07-01", "AAPL", 10000, "$"),
                pd("2025-07-01", "VTI", 10000, "$"),
            ],
            &scope("2025-12-31", ScopeMode::Include, &[]),
        );
        assert_eq!(only(&report, "AAPL").basis, Some(Dec::new(100_000, 2)));
        assert_eq!(only(&report, "VTI").basis, Some(Dec::new(100_000, 2)));
    }

    #[test]
    fn the_cash_leg_of_a_trade_in_the_same_account_is_not_a_basis_return() {
        // Guard: a brokerage that books the share leg and its cash consideration
        // in ONE account would otherwise have every purchase halve its own basis.
        let txns = [txn(
            1,
            "2025-01-05",
            vec![
                buy("assets:broker", "AAPL", 10, 10000, true),
                posting("assets:broker", vec![usd(-100_000)], &[]),
            ],
            &[],
        )];
        let report = run(
            &txns,
            &[pd("2025-07-01", "AAPL", 11000, "$")],
            &scope("2025-12-31", ScopeMode::Include, &[]),
        );
        assert_eq!(only(&report, "AAPL").basis, Some(Dec::new(100_000, 2)));
    }

    // ---- price staleness ----

    #[test]
    fn a_price_carries_forward_indefinitely_but_reports_its_true_date() {
        // Carry-forward is unbounded by design (a quote does not expire), so a
        // years-old `P` still values the position. The row therefore has to carry
        // the quote's REAL date: that is the only thing a caller can use to tell
        // a live price from a stale one.
        let txns = [txn(
            1,
            "2019-01-05",
            vec![buy("assets:broker:aapl", "AAPL", 10, 10000, true)],
            &[],
        )];
        let report = run(
            &txns,
            &[pd("2019-02-01", "AAPL", 12000, "$")],
            &scope("2026-06-30", ScopeMode::Include, &[]),
        );
        let aapl = only(&report, "AAPL");
        let price = aapl.price.as_ref().expect("carried forward");
        assert_eq!(price.qty, Dec::new(12000, 2));
        assert_eq!(
            price.date, "2019-02-01",
            "seven years stale, and says so — the age is `as_of − price.date`"
        );
        assert_eq!(report.as_of, "2026-06-30");
        assert_eq!(aapl.market_value, Some(Dec::new(1200, 0)));
    }

    #[test]
    fn gain_since_reprioritizes_gainers_and_totals() {
        // AAA is flat within the window; BBB is up within it. The windowed
        // gainers/totals must reflect the window, not all-time.
        let txns = [
            txn(1, "2024-01-10", vec![buy("a", "AAA", 10, 5000, true)], &[]),
            txn(2, "2025-06-10", vec![buy("a", "BBB", 10, 10000, true)], &[]),
        ];
        let prices = [
            pd("2025-07-01", "AAA", 10000, "$"),
            pd("2025-07-01", "BBB", 10000, "$"),
            pd("2026-06-30", "AAA", 10000, "$"),
            pd("2026-06-30", "BBB", 12000, "$"),
        ];
        let report = run(
            &txns,
            &prices,
            &scope_since("2026-06-30", ScopeMode::Include, &[], "2025-07-01"),
        );
        // AAA: start 10×$100, mv 10×$100 → windowed gain 0.
        assert_eq!(only(&report, "AAA").gain, Some(Dec::zero()));
        // BBB: start 10×$100, mv 10×$120 → windowed gain $200.
        assert_eq!(only(&report, "BBB").gain, Some(Dec::new(200, 0)));
        let gainers: Vec<&str> = report
            .top_gainers
            .iter()
            .map(|h| h.symbol.as_str())
            .collect();
        assert_eq!(gainers, ["BBB"], "only BBB gained within the window");
        assert_eq!(report.totals.market_value, Dec::new(2200, 0));
        assert_eq!(
            report.totals.basis,
            Some(Dec::new(1500, 0)),
            "all-time basis"
        );
        assert_eq!(
            report.totals.gain,
            Some(Dec::new(200, 0)),
            "windowed gain total"
        );
    }

    // ---- choosing the valuation commodity (HOLD-3) ----

    /// 10 VTI bought at `$120.00`, priced by one `P VTI $120.00` directive.
    fn usd_portfolio() -> Vec<Transaction> {
        vec![txn(
            1,
            "2026-01-05",
            vec![
                buy("assets:broker:vti", "VTI", 10, 12000, true),
                posting("assets:broker:cash", vec![usd(-120_000)], &[]),
            ],
            &[],
        )]
    }

    /// The single `P VTI $120.00` that prices the portfolio, plus three jotted
    /// travel cross-rates that price nothing it holds.
    fn cross_rate_prices() -> Vec<PriceDirective> {
        vec![
            pd("2026-06-30", "VTI", 12000, "$"),
            pd("2026-07-01", "GBP", 115, "EUR"),
            pd("2026-07-02", "CHF", 115, "EUR"),
            pd("2026-07-03", "SEK", 115, "EUR"),
        ]
    }

    /// HOLD-3. Frequency puts `EUR` first (3 votes to 1) and nothing connects
    /// `VTI` to `EUR`, so the whole $1,200 portfolio used to read `$0` with a
    /// null basis. Coverage is what has to win.
    #[test]
    fn base_prefers_the_commodity_that_actually_prices_the_portfolio() {
        let prices = cross_rate_prices();
        assert_eq!(
            PriceDb::build(&prices).base_commodity(),
            Some(&Commodity("EUR".to_string())),
            "the frequency rule alone still says EUR — that is the bug being overridden"
        );
        let report = run(
            &usd_portfolio(),
            &prices,
            &scope("2026-07-16", ScopeMode::Include, &[]),
        );
        // hledger 1.52: `bal --value=end,'$'` → $1,200.00 assets:broker:vti.
        assert_eq!(report.base, "$");
        assert_eq!(report.totals.market_value, Dec::new(120_000, 2));
        assert_eq!(report.totals.basis, Some(Dec::new(120_000, 2)));
        assert!(
            report.warnings.is_empty(),
            "a fully priced, fully costed position warns about nothing: {:?}",
            report.warnings
        );
    }

    /// When every candidate prices the portfolio equally well, the old ranking
    /// still decides — coverage only breaks the cases it can see a difference in.
    #[test]
    fn base_falls_back_to_frequency_when_coverage_ties() {
        let prices = vec![
            pd("2026-06-30", "VTI", 12000, "$"),
            pd("2026-06-30", "VTI", 11000, "EUR"),
            pd("2026-07-01", "GBP", 115, "EUR"),
        ];
        let report = run(
            &usd_portfolio(),
            &prices,
            &scope("2026-07-16", ScopeMode::Include, &[]),
        );
        assert_eq!(report.base, "EUR", "EUR outvotes $ 2:1 and prices VTI too");
        // hledger 1.52: `bal --value=end,EUR` → 1100.00 EUR assets:broker:vti.
        assert_eq!(report.totals.market_value, Dec::new(110_000, 2));
    }

    /// An explicit `value_in` is used verbatim — including when it prices
    /// nothing. Second-guessing the caller would just move the surprise.
    #[test]
    fn explicit_value_in_is_honoured_over_the_automatic_choice() {
        let txns = usd_portfolio();
        let prices = cross_rate_prices();
        let priced = run(
            &txns,
            &prices,
            &scope_in("2026-07-16", ScopeMode::Include, &[], "$"),
        );
        assert_eq!(priced.base, "$");
        assert_eq!(priced.totals.market_value, Dec::new(120_000, 2));

        let unpriced = run(
            &txns,
            &prices,
            &scope_in("2026-07-16", ScopeMode::Include, &[], "EUR"),
        );
        assert_eq!(unpriced.base, "EUR");
        assert!(unpriced.totals.market_value.is_zero());
        // The HTTP layer refuses this request outright — see `prices_any_held`.
        assert!(
            !prices_any_held(
                &txns,
                &prices,
                &[],
                &scope("2026-07-16", ScopeMode::Include, &[]),
                &Commodity("EUR".to_string()),
            )
            .expect("coverage math does not overflow")
        );
    }

    /// The admission test the `valueIn` param is held to: `$` prices the
    /// portfolio, `EUR` and a typo do not, and a scope holding nothing accepts
    /// anything (there is nothing to leave unpriced).
    #[test]
    fn prices_any_held_answers_the_valuation_admission_question() {
        let txns = usd_portfolio();
        let prices = cross_rate_prices();
        let any = |scope: &HoldingsScope, target: &str| {
            prices_any_held(&txns, &prices, &[], scope, &Commodity(target.to_string()))
                .expect("coverage math does not overflow")
        };
        let held = scope("2026-07-16", ScopeMode::Include, &[]);
        assert!(any(&held, "$"));
        assert!(any(&held, "VTI"), "a commodity always prices itself");
        assert!(!any(&held, "EUR"));
        assert!(!any(&held, "NOPE"));
        // Nothing held at all (before the buy): no holding can be left unpriced.
        let empty = scope("2025-01-01", ScopeMode::Include, &[]);
        assert!(any(&empty, "EUR"));
        assert!(any(&empty, "NOPE"));
    }

    /// A journal whose two tabs are priced through DISJOINT commodities: the
    /// stock (VTI) only in `$` via its cost, the house (`holdings: other`) only
    /// in EUR via an explicit `P`.
    fn split_tab_journal() -> (
        Vec<Transaction>,
        Vec<PriceDirective>,
        Vec<AccountDeclaration>,
    ) {
        let txns = vec![
            txn(
                1,
                "2026-01-05",
                vec![
                    buy("assets:broker:vti", "VTI", 10, 10000, true),
                    posting("equity:opening", vec![usd(-100_000)], &[]),
                ],
                &[],
            ),
            txn(
                2,
                "2026-01-10",
                vec![
                    posting("assets:house", vec![amt("HOUSE", 1, 0)], &[]),
                    posting("equity:opening", vec![amt("HOUSE", -1, 0)], &[]),
                ],
                &[],
            ),
        ];
        let prices = vec![pd("2026-06-01", "HOUSE", 25_000_000, "EUR")];
        let accounts = vec![account_decl(
            "assets:house",
            &[("type", "A"), ("holdings", "other")],
        )];
        (txns, prices, accounts)
    }

    /// The Other tab's admission test measures the OTHER rows, not the stock
    /// portfolio: on the same journal the two functions answer in exactly
    /// opposite directions, which is the scoping the HTTP layer relies on.
    #[test]
    fn prices_any_held_other_measures_the_other_rows_not_the_stock_portfolio() {
        let (txns, prices, accounts) = split_tab_journal();
        let sc = scope("2026-06-30", ScopeMode::Include, &[]);
        let stocks = |target: &str| {
            prices_any_held(
                &txns,
                &prices,
                &accounts,
                &sc,
                &Commodity(target.to_string()),
            )
            .expect("coverage math does not overflow")
        };
        let other = |target: &str| {
            prices_any_held_other(
                &txns,
                &prices,
                &accounts,
                &sc,
                &Commodity(target.to_string()),
            )
            .expect("coverage math does not overflow")
        };
        assert!(other("EUR"), "EUR prices every Other row");
        assert!(!stocks("EUR"), "…and nothing on the Stocks tab");
        assert!(stocks("$"), "`$` prices the stock through its cost");
        assert!(!other("$"), "…and no Other row");
        assert!(other("HOUSE"), "a commodity always prices itself");
        assert!(!other("XYZZY"));
        // Before anything was bought, the Other test is vacuously true too:
        // there is nothing a target could leave unpriced.
        let empty = scope("2025-01-01", ScopeMode::Include, &[]);
        assert!(
            prices_any_held_other(
                &txns,
                &prices,
                &accounts,
                &empty,
                &Commodity("XYZZY".to_string()),
            )
            .expect("coverage math does not overflow")
        );
    }

    /// Scenario (b) of the endpoint bug, at the engine level: a journal with
    /// ONLY Other holdings has an EMPTY stocks held-set, so [`prices_any_held`]
    /// admits any commodity vacuously — which is exactly why it must not gate
    /// this tab. The Other test still refuses a target pricing no row.
    #[test]
    fn an_other_only_journal_is_not_vacuously_admitted() {
        let (mut txns, prices, accounts) = split_tab_journal();
        txns.remove(0); // drop the VTI buy: nothing on the Stocks tab remains
        let sc = scope("2026-06-30", ScopeMode::Include, &[]);
        let typo = Commodity("XYZZY".to_string());
        assert!(
            prices_any_held(&txns, &prices, &accounts, &sc, &typo)
                .expect("coverage math does not overflow"),
            "the stocks test is vacuous here — the bug this sibling exists for"
        );
        assert!(
            !prices_any_held_other(&txns, &prices, &accounts, &sc, &typo)
                .expect("coverage math does not overflow"),
            "a typo prices no Other row and must be refused"
        );
        assert!(
            prices_any_held_other(
                &txns,
                &prices,
                &accounts,
                &sc,
                &Commodity("EUR".to_string())
            )
            .expect("coverage math does not overflow")
        );
    }

    /// Membership and scope both drive the Other admission test: an untagged
    /// all-currency asset (a dollar-booked van) IS an Other row, so its own
    /// currency is admitted — and narrowing the scope away from it changes the
    /// answer, because admission follows the rows actually in scope.
    #[test]
    fn other_admission_follows_membership_and_scope() {
        let txns = vec![
            txn(
                1,
                "2026-01-10",
                vec![
                    posting("assets:vehicles:van", vec![usd(2_450_000)], &[]),
                    posting("equity:opening", vec![usd(-2_450_000)], &[]),
                ],
                &[],
            ),
            txn(
                2,
                "2026-01-15",
                vec![
                    posting("assets:house", vec![amt("HOUSE", 1, 0)], &[]),
                    posting("equity:opening", vec![amt("HOUSE", -1, 0)], &[]),
                ],
                &[],
            ),
        ];
        let prices = vec![pd("2026-06-01", "HOUSE", 25_000_000, "EUR")];
        let accounts = vec![account_decl(
            "assets:house",
            &[("type", "A"), ("holdings", "other")],
        )];
        let other = |sc: &HoldingsScope, target: &str| {
            prices_any_held_other(
                &txns,
                &prices,
                &accounts,
                sc,
                &Commodity(target.to_string()),
            )
            .expect("coverage math does not overflow")
        };
        let all = scope("2026-06-30", ScopeMode::Include, &[]);
        assert!(other(&all, "$"), "the van's own currency admits `$`");
        // Scope down to the house and `$` no longer prices anything in scope.
        let house_only = scope("2026-06-30", ScopeMode::Include, &["assets:house"]);
        assert!(!other(&house_only, "$"));
        assert!(other(&house_only, "EUR"));
    }

    /// The commodity a report will be denominated in, without computing it.
    #[test]
    fn valuation_base_reports_the_choice_the_report_will_make() {
        let txns = usd_portfolio();
        let prices = cross_rate_prices();
        let base = |scope: &HoldingsScope| {
            valuation_base(&txns, &prices, &[], scope)
                .expect("base resolution does not overflow")
                .0
        };
        assert_eq!(base(&scope("2026-07-16", ScopeMode::Include, &[])), "$");
        assert_eq!(
            base(&scope_in("2026-07-16", ScopeMode::Include, &[], "EUR")),
            "EUR"
        );
        // No holdings in scope: nothing to cover, so the ranking answers.
        assert_eq!(base(&scope("2025-01-01", ScopeMode::Include, &[])), "EUR");
    }

    /// With no `P` directives at all there is nothing to rank, and the report
    /// keeps its historical `$` fallback.
    #[test]
    fn base_falls_back_to_dollars_without_any_prices() {
        let report = run(
            &usd_portfolio(),
            &[],
            &scope("2026-07-16", ScopeMode::Include, &[]),
        );
        assert_eq!(report.base, "$");
    }

    // ---- sole-symbol facts (the one rule the replay re-derives) ----

    /// Every shape the sole-symbol rule can take, spread over time so each one
    /// has a BEFORE and an AFTER within the sweep below.
    fn sole_symbol_journal() -> Vec<Transaction> {
        vec![
            // `late` takes cash out BEFORE it has ever held a security. At an
            // early `as_of` it is absent from the map (no reduction); at a late
            // one it is `Some("GLD")` and this very transaction reduces GLD's
            // basis retroactively.
            txn(
                1,
                "2025-01-10",
                vec![
                    posting("assets:broker:late", vec![usd(-1000)], &[]),
                    posting("assets:bank", vec![usd(1000)], &[]),
                ],
                &[],
            ),
            // `one` holds exactly one security, forever.
            txn(
                2,
                "2025-02-10",
                vec![buy("assets:broker:one", "AAPL", 10, 10000, true)],
                &[],
            ),
            txn(
                3,
                "2025-02-20",
                vec![
                    posting("assets:broker:one", vec![usd(-500)], &[]),
                    posting("assets:bank", vec![usd(500)], &[]),
                ],
                &[],
            ),
            // `mixed` is single-security until August, then two.
            txn(
                4,
                "2025-03-10",
                vec![buy("assets:broker:mixed", "VTI", 10, 10000, true)],
                &[],
            ),
            txn(
                5,
                "2025-04-10",
                vec![
                    posting("assets:broker:mixed", vec![usd(-700)], &[]),
                    posting("assets:bank", vec![usd(700)], &[]),
                ],
                &[],
            ),
            // `quiet` holds a security but never pays cash out: never asked
            // about, so the facts drop it.
            txn(
                6,
                "2025-05-10",
                vec![buy("assets:broker:quiet", "GLD", 10, 10000, true)],
                &[],
            ),
            // `sameday` takes on two securities in ONE transaction: ambiguous
            // from that very date, never `Some`.
            txn(
                7,
                "2025-06-10",
                vec![
                    buy("assets:broker:sameday", "AAPL", 1, 10000, true),
                    buy("assets:broker:sameday", "VTI", 1, 10000, true),
                    posting("assets:broker:sameday", vec![usd(-200)], &[]),
                ],
                &[],
            ),
            // A non-holding account: excluded by both implementations.
            txn(
                8,
                "2025-07-10",
                vec![
                    posting("equity:opening", vec![usd(-300)], &[]),
                    posting("assets:bank", vec![usd(300)], &[]),
                ],
                &[],
            ),
            txn(
                9,
                "2025-08-10",
                vec![buy("assets:broker:mixed", "AAPL", 1, 10000, true)],
                &[],
            ),
            txn(
                10,
                "2025-09-10",
                vec![buy("assets:broker:late", "GLD", 3, 10000, true)],
                &[],
            ),
        ]
    }

    /// `sole_symbols_at` reads two dates off a precomputed summary where
    /// `sole_symbols_by_account` re-scans the journal. They must agree at EVERY
    /// date for every account the replay can ask about — this is the only rule
    /// the multi-date replay re-derives rather than moves, and the rule looks
    /// PAST the transaction it is applied to, so an off-by-one here would
    /// silently move a return-of-capital basis reduction.
    #[test]
    fn precomputed_sole_symbols_match_the_rescan_at_every_date() {
        let txns = sole_symbol_journal();
        let sc = scope("2025-12-31", ScopeMode::Include, &[]);
        let predicate = scope_accounts(&sc);
        let declared = BTreeMap::new();
        let currencies = Currencies::from_declared(&txns, &declared);
        let ordered = journal_order(&txns);
        let facts = sole_symbol_facts(&ordered, "2025-12-31", &predicate, &declared, &currencies);

        // Only the accounts that both hold a security AND pay cash out survive;
        // `quiet` (never asked) and `assets:broker:cash`-alikes (never holds)
        // are exactly the ones a series must not be split by.
        let kept: Vec<&str> = facts.keys().map(String::as_str).collect();
        assert_eq!(
            kept,
            [
                "assets:broker:late",
                "assets:broker:mixed",
                "assets:broker:one",
                "assets:broker:sameday",
            ]
        );

        // Sweep the 1st, 10th, 11th and 28th of every month of 2025 — the 10th
        // and 11th straddle every transition date in the journal above.
        for month in 1..=12 {
            for day in [1, 10, 11, 28] {
                let as_of = format!("2025-{month:02}-{day:02}");
                let rescanned =
                    sole_symbols_by_account(&txns, &as_of, &predicate, &declared, &currencies);
                let precomputed = sole_symbols_at(&facts, &as_of);
                for account in facts.keys() {
                    assert_eq!(
                        precomputed.get(account),
                        rescanned.get(account),
                        "{account} at {as_of}"
                    );
                }
            }
        }
    }

    /// The facts are capped at a date, but a LATER cap must not change any
    /// earlier date's answer — `holdings_at_each` builds one set of facts for
    /// the whole series and evaluates every point against it, while
    /// `compute_holdings` caps at its own `as_of`.
    #[test]
    fn a_later_facts_cap_does_not_change_an_earlier_answer() {
        let txns = sole_symbol_journal();
        let sc = scope("2025-12-31", ScopeMode::Include, &[]);
        let predicate = scope_accounts(&sc);
        let declared = BTreeMap::new();
        let currencies = Currencies::from_declared(&txns, &declared);
        let ordered = journal_order(&txns);
        let full = sole_symbol_facts(&ordered, "2025-12-31", &predicate, &declared, &currencies);
        for month in 1..=12 {
            let as_of = format!("2025-{month:02}-15");
            let capped = sole_symbol_facts(&ordered, &as_of, &predicate, &declared, &currencies);
            let from_full = sole_symbols_at(&full, &as_of);
            let from_capped = sole_symbols_at(&capped, &as_of);
            // The wider cap may KEEP an account the narrow one drops (it is
            // asked about later), but never disagrees about one they share.
            for (account, sole) in &from_capped {
                assert_eq!(from_full.get(account), Some(sole), "{account} at {as_of}");
            }
        }
    }

    /// `holdings_window_pair` must be exactly the two `compute_holdings` calls
    /// it replaces, on its shared single-replay path AND on the fallback it
    /// takes when the dates disagree about the sole-symbol map. The journal adds
    /// in-window buys, a sell and a return of capital to the sole-symbol shapes,
    /// so the chained `window_flow` reset is what the windowed gains rest on.
    #[test]
    fn window_pair_matches_two_independent_windowed_reports() {
        let mut txns = sole_symbol_journal();
        txns.extend([
            txn(
                11,
                "2025-10-20",
                vec![
                    buy("assets:broker:one", "AAPL", 5, 12000, true),
                    posting("assets:bank", vec![usd(-60_000)], &[]),
                ],
                &[],
            ),
            txn(
                12,
                "2025-11-20",
                vec![
                    sell("assets:broker:mixed", "VTI", 4),
                    posting("assets:bank", vec![usd(44_000)], &[]),
                ],
                &[],
            ),
            txn(
                13,
                "2025-12-05",
                vec![
                    posting("assets:broker:late", vec![usd(-900)], &[]),
                    posting("assets:bank", vec![usd(900)], &[]),
                ],
                &[],
            ),
        ]);
        let prices = [
            pd("2025-01-01", "AAPL", 9000, "$"),
            pd("2025-06-01", "AAPL", 11000, "$"),
            pd("2025-11-01", "AAPL", 13000, "$"),
            pd("2025-03-01", "VTI", 10000, "$"),
            pd("2025-10-01", "VTI", 10500, "$"),
            pd("2025-05-01", "GLD", 10000, "$"),
            pd("2025-12-01", "GLD", 9500, "$"),
        ];
        let db = PriceDb::build(&prices);
        let inputs = HoldingsInputs::with_db(&txns, Cow::Borrowed(&db), &[], &[]).unwrap();
        let ordered = journal_order(&txns);
        let declared = BTreeMap::new();
        let currencies = Currencies::from_declared(&txns, &declared);

        let (mut shared, mut fell_back) = (0, 0);
        for bounds in [
            // Every date agrees: one chained replay.
            ["2025-09-15", "2025-10-31", "2025-12-31"],
            ["2025-10-01", "2025-11-20", "2025-12-05"],
            ["2025-10-20", "2025-10-20", "2025-10-20"],
            // Nothing dated after `mid`: both later boundaries are frozen after
            // the last transaction, and the current window must still start
            // from zero flow rather than inherit the previous one's buys.
            ["2025-10-01", "2026-01-31", "2026-06-30"],
            ["2025-09-15", "2025-12-31", "2026-12-31"],
            // `late` is absent before 2025-09-10 and `Some(GLD)` after it: the
            // windows disagree, so each is reported on its own.
            ["2025-01-01", "2025-06-01", "2025-12-31"],
            ["2025-08-01", "2025-09-30", "2025-12-31"],
        ] {
            let [start, mid, end] = bounds;
            for value_in in [None, Some(Commodity("$".to_string()))] {
                let sc = HoldingsScope {
                    value_in,
                    ..scope(end, ScopeMode::Include, &[])
                };
                let facts =
                    sole_symbol_facts(&ordered, end, &scope_accounts(&sc), &declared, &currencies);
                if [start, mid]
                    .iter()
                    .all(|date| sole_symbols_at(&facts, date) == sole_symbols_at(&facts, end))
                {
                    shared += 1;
                } else {
                    fell_back += 1;
                }

                let (previous, current) =
                    holdings_window_pair(&inputs, &sc, bounds, &SoleFacts::new(&inputs, &sc, end))
                        .unwrap();
                let windowed = |as_of: &str, since: &str| {
                    let one = HoldingsScope {
                        as_of: as_of.to_string(),
                        gain_since: Some(since.to_string()),
                        ..sc.clone()
                    };
                    compute_holdings(&txns, &prices, &[], &[], &one).unwrap()
                };
                assert_eq!(previous, windowed(mid, start), "previous {bounds:?}");
                assert_eq!(current, windowed(end, mid), "current {bounds:?}");
            }
        }
        assert!(shared > 0 && fell_back > 0, "both paths exercised");
    }
}

/// [`holdings_flows`] and [`first_holding_date`]: the dated contributions a
/// benchmark comparison replays, and where an all-time chart begins.
#[cfg(test)]
mod flows_tests {
    use super::*;
    use crate::holdings::test_helpers::{amt, buy, pd, posting, scope, sell, txn, usd, with_cost};

    fn dollars(flows: &HoldingsFlows) -> Vec<(&str, f64)> {
        flows
            .flows
            .iter()
            .map(|flow| (flow.date.as_str(), flow.amount.floating_point()))
            .collect()
    }

    /// Buys at cost, a sell at its `@@` proceeds, a move between two in-scope
    /// accounts, and a two-sided split in one account.
    fn journal() -> Vec<Transaction> {
        vec![
            txn(
                1,
                "2025-01-10",
                vec![
                    buy("assets:broker:a", "VTI", 10, 10000, true),
                    posting("assets:broker:cash", vec![usd(-100_000)], &[]),
                ],
                &[],
            ),
            txn(
                2,
                "2025-03-01",
                vec![
                    buy("assets:broker:a", "VTI", 5, 12000, true),
                    posting("assets:broker:cash", vec![usd(-60_000)], &[]),
                ],
                &[],
            ),
            txn(
                3,
                "2025-04-01",
                vec![
                    sell("assets:broker:a", "VTI", 3),
                    posting("assets:broker:b", vec![amt("VTI", 3, 0)], &[]),
                ],
                &[],
            ),
            txn(
                4,
                "2025-05-01",
                vec![
                    sell("assets:broker:b", "VTI", 3),
                    posting("assets:broker:b", vec![amt("VTI", 6, 0)], &[]),
                ],
                &[],
            ),
            txn(
                5,
                "2025-06-01",
                vec![
                    posting(
                        "assets:broker:a",
                        vec![with_cost(amt("VTI", -4, 0), 50_000, false, "$")],
                        &[],
                    ),
                    posting("assets:broker:cash", vec![usd(50_000)], &[]),
                ],
                &[],
            ),
        ]
    }

    #[test]
    fn buys_are_positive_sells_negative_and_transfers_and_splits_are_not_flows() {
        let flows = holdings_flows(
            &journal(),
            &[pd("2025-01-01", "VTI", 10000, "$")],
            &[],
            &[],
            &scope("2025-12-31", ScopeMode::Include, &[]),
            None,
        )
        .unwrap();
        assert_eq!(
            dollars(&flows),
            vec![
                ("2025-01-10", 1000.0),
                ("2025-03-01", 600.0),
                ("2025-06-01", -500.0)
            ]
        );
        assert_eq!(flows.unvalued, 0);
    }

    #[test]
    fn only_flows_after_the_bound_and_up_to_as_of_are_reported() {
        let flows = holdings_flows(
            &journal(),
            &[pd("2025-01-01", "VTI", 10000, "$")],
            &[],
            &[],
            &scope("2025-05-31", ScopeMode::Include, &[]),
            Some("2025-01-10"),
        )
        .unwrap();
        assert_eq!(dollars(&flows), vec![("2025-03-01", 600.0)]);
    }

    /// Shares arriving from OUTSIDE the scope with no cost are money into the
    /// scope, valued at the market on the day; with no price they are counted
    /// as unvalued rather than guessed.
    #[test]
    fn a_bare_transfer_in_is_valued_at_market_or_counted_as_unvalued() {
        let txns = vec![
            txn(
                1,
                "2025-02-01",
                vec![
                    posting("assets:outside", vec![amt("VTI", -2, 0)], &[]),
                    posting("assets:broker:a", vec![amt("VTI", 2, 0)], &[]),
                ],
                &[],
            ),
            txn(
                2,
                "2025-02-02",
                vec![
                    posting("assets:outside", vec![amt("XYZ", -1, 0)], &[]),
                    posting("assets:broker:a", vec![amt("XYZ", 1, 0)], &[]),
                ],
                &[],
            ),
        ];
        let flows = holdings_flows(
            &txns,
            &[pd("2025-01-15", "VTI", 15000, "$")],
            &[],
            &[],
            &scope("2025-12-31", ScopeMode::Include, &["assets:broker"]),
            None,
        )
        .unwrap();
        assert_eq!(dollars(&flows), vec![("2025-02-01", 300.0)]);
        assert_eq!(flows.unvalued, 1);
    }

    #[test]
    fn same_day_flows_are_summed_into_one_entry() {
        let txns = vec![
            txn(
                1,
                "2025-02-01",
                vec![
                    buy("assets:broker:a", "VTI", 1, 10000, true),
                    posting("assets:cash", vec![usd(-10_000)], &[]),
                ],
                &[],
            ),
            txn(
                2,
                "2025-02-01",
                vec![
                    buy("assets:broker:a", "VXUS", 2, 7000, true),
                    posting("assets:cash", vec![usd(-14_000)], &[]),
                ],
                &[],
            ),
        ];
        let flows = holdings_flows(
            &txns,
            &[],
            &[],
            &[],
            &scope("2025-12-31", ScopeMode::Include, &["assets:broker"]),
            None,
        )
        .unwrap();
        assert_eq!(dollars(&flows), vec![("2025-02-01", 240.0)]);
    }

    /// `BND` is also the Brunei dollar's ISO code. A journal that buys and holds
    /// the bond ETF, and never spends or banks BND as money, holds a security:
    /// it is a row, it is valued, and it dates the chart's inception.
    #[test]
    fn a_bond_fund_sharing_a_currency_code_is_a_holding() {
        let txns = vec![txn(
            1,
            "2025-03-03",
            vec![
                buy("assets:broker:bnd", "BND", 10, 7200, true),
                posting("assets:broker:cash", vec![usd(-72_000)], &[]),
            ],
            &[],
        )];
        let prices = [pd("2025-06-30", "BND", 7400, "$")];
        let sc = scope("2025-06-30", ScopeMode::Include, &[]);
        let report = compute_holdings(&txns, &prices, &[], &[], &sc).unwrap();
        let symbols: Vec<&str> = report.holdings.iter().map(|h| h.symbol.as_str()).collect();
        assert_eq!(symbols, ["BND"]);
        assert_eq!(report.holdings[0].shares, Dec::new(10, 0));
        assert_eq!(report.totals.market_value, Dec::new(74_000, 2));
        assert_eq!(report.accounts, ["assets:broker:bnd"]);
        assert_eq!(
            first_holding_date(&txns, &[], &sc).as_deref(),
            Some("2025-03-03")
        );
    }

    #[test]
    fn first_holding_date_is_the_earliest_in_scope_security_movement() {
        let txns = journal();
        let everything = scope("2025-12-31", ScopeMode::Include, &[]);
        assert_eq!(
            first_holding_date(&txns, &[], &everything).as_deref(),
            Some("2025-01-10")
        );
        let only_b = scope("2025-12-31", ScopeMode::Include, &["assets:broker:b"]);
        assert_eq!(
            first_holding_date(&txns, &[], &only_b).as_deref(),
            Some("2025-04-01")
        );
        let too_early = scope("2024-12-31", ScopeMode::Include, &[]);
        assert_eq!(first_holding_date(&txns, &[], &too_early), None);
    }

    /// The three cases: an open position is held "today" (`as_of`)
    /// however recently it was bought; a sold-out one was last held on the
    /// day of the sale; and a position re-opened after a sale is open again.
    /// Equity/income legs and currencies never count, as in the report.
    #[test]
    fn last_held_is_as_of_while_open_else_the_closing_date() {
        let cash = |cents| posting("assets:broker:cash", vec![usd(cents)], &[]);
        let txns = vec![
            txn(
                1,
                "2026-09-01",
                vec![buy("assets:broker", "X", 5, 10_000, true), cash(-50_000)],
                &[],
            ),
            txn(
                2,
                "2026-08-01",
                vec![buy("assets:broker", "Y", 3, 10_000, true), cash(-30_000)],
                &[],
            ),
            txn(
                3,
                "2026-09-05",
                vec![sell("assets:broker", "Y", 3), cash(31_000)],
                &[],
            ),
            txn(
                4,
                "2026-07-01",
                vec![buy("assets:broker", "Z", 1, 10_000, true), cash(-10_000)],
                &[],
            ),
            txn(
                5,
                "2026-07-10",
                vec![sell("assets:broker", "Z", 1), cash(10_000)],
                &[],
            ),
            txn(
                6,
                "2026-10-01",
                vec![buy("assets:broker", "Z", 2, 10_000, true), cash(-20_000)],
                &[],
            ),
            // A gift booked against income moves no holding.
            txn(
                7,
                "2026-06-01",
                vec![
                    buy_no_cost_in("income:gifts", "W", 1),
                    buy_no_cost_in("equity:opening", "W", -1),
                ],
                &[],
            ),
        ];
        let today = scope("2026-11-13", ScopeMode::Include, &[]);
        let last = last_held_dates(&txns, &[], &today).unwrap();
        assert_eq!(
            last,
            BTreeMap::from([
                ("X".to_string(), "2026-11-13".to_string()),
                ("Y".to_string(), "2026-09-05".to_string()),
                ("Z".to_string(), "2026-11-13".to_string()),
            ])
        );
        // Before X was bought and before Y was sold, as of 2026-09-03.
        let earlier = scope("2026-09-03", ScopeMode::Include, &[]);
        let last = last_held_dates(&txns, &[], &earlier).unwrap();
        assert_eq!(last.get("Y").map(String::as_str), Some("2026-09-03"));
        assert_eq!(last.get("X").map(String::as_str), Some("2026-09-03"));
        assert_eq!(last.get("Z").map(String::as_str), Some("2026-07-10"));
    }

    /// A cost-less share posting into any account, for the income/equity case.
    fn buy_no_cost_in(account: &str, symbol: &str, qty: i128) -> crate::model::Posting {
        posting(account, vec![amt(symbol, qty, 0)], &[])
    }
}

/// The edges of "income-funded buys and in-kind fees are not
/// flows" — see [`symbol_flows`]. The headline cases (dividend, staking, coin
/// and share fees, benchmarks, Other tab) live in `tests/holdings_performance.rs`.
#[cfg(test)]
mod return_flows_tests {
    use super::*;
    use crate::holdings::test_helpers::{
        account_decl, amt, buy, pd, posting, scope, scope_since, txn, usd, with_cost,
    };
    use crate::model::PriceDirective;

    fn flows_of(
        txns: &[Transaction],
        prices: &[PriceDirective],
        accounts: &[AccountDeclaration],
        accounts_in_scope: &[&str],
    ) -> HoldingsFlows {
        holdings_flows(
            txns,
            prices,
            accounts,
            &[],
            &scope("2025-12-31", ScopeMode::Include, accounts_in_scope),
            None,
        )
        .unwrap()
    }

    fn dollars(flows: &HoldingsFlows) -> Vec<(&str, Dec)> {
        flows
            .flows
            .iter()
            .map(|flow| (flow.date.as_str(), flow.amount))
            .collect()
    }

    fn cents(value: i128) -> Dec {
        Dec::new(value, 2)
    }

    /// A $1,000 VTI position from cash, so later events have a pool to join.
    fn opening() -> Transaction {
        txn(
            1,
            "2025-01-10",
            vec![
                buy("assets:broker", "VTI", 10, 10_000, true),
                posting("assets:cash", vec![usd(-100_000)], &[]),
            ],
            &[],
        )
    }

    /// [`flows_of`] with `return_income` as the setting.
    fn flows_with(
        txns: &[Transaction],
        prices: &[PriceDirective],
        accounts: &[AccountDeclaration],
        return_income: ReturnIncome,
    ) -> HoldingsFlows {
        holdings_flows(
            txns,
            prices,
            accounts,
            &[],
            &HoldingsScope {
                return_income,
                ..scope("2025-12-31", ScopeMode::Include, &[])
            },
            None,
        )
        .unwrap()
    }

    /// A $100 VTI reinvestment credited to `income`.
    fn reinvested_into(income: &str) -> [Transaction; 2] {
        [
            opening(),
            txn(
                2,
                "2025-02-01",
                vec![
                    buy("assets:broker", "VTI", 1, 10_000, true),
                    posting(income, vec![usd(-10_000)], &[]),
                ],
                &[],
            ),
        ]
    }

    const MONEY_IN: [(&str, i128); 2] = [("2025-01-10", 100_000), ("2025-02-01", 10_000)];

    fn expect(flows: &HoldingsFlows, wanted: &[(&str, i128)]) {
        let wanted: Vec<(&str, Dec)> = wanted.iter().map(|(d, c)| (*d, cents(*c))).collect();
        assert_eq!(dollars(flows), wanted);
    }

    #[test]
    fn income_is_return_only_when_typed_income_and_named_by_a_filter() {
        let prices = [pd("2025-01-01", "VTI", 10_000, "$")];
        // `rewards` infers nothing from its name; its declared `type: R` and
        // the `dividend` in its name are what make the reinvestment return.
        let declared = [account_decl("rewards", &[("type", "R")])];
        let txns = reinvested_into("rewards:dividend:vti");
        expect(&flows_of(&txns, &prices, &declared, &[]), &MONEY_IN[..1]);
        // Undeclared, the same posting is a plain counter-leg: money in.
        expect(&flows_of(&txns, &prices, &[], &[]), &MONEY_IN);
        // Typed income but not named by a filter: still money in.
        let txns = reinvested_into("rewards:vti");
        expect(&flows_of(&txns, &prices, &declared, &[]), &MONEY_IN);
    }

    /// An RSU vest (or salary paid in shares) is compensation arriving from
    /// outside the portfolio: a flow, not a gain, even though it is income.
    #[test]
    fn an_rsu_vest_to_income_is_new_money_not_return() {
        let prices = [pd("2025-01-01", "VTI", 10_000, "$")];
        let txns = reinvested_into("income:rsu");
        expect(&flows_of(&txns, &prices, &[], &[]), &MONEY_IN);
        let txns = reinvested_into("income:salary");
        expect(&flows_of(&txns, &prices, &[], &[]), &MONEY_IN);
    }

    /// The setting replaces the default filters; none at all makes every
    /// income-funded buy a flow; matching ignores case.
    #[test]
    fn the_return_income_setting_chooses_the_accounts() {
        let prices = [pd("2025-01-01", "VTI", 10_000, "$")];
        let txns = reinvested_into("income:Distributions:VTI");
        expect(&flows_of(&txns, &prices, &[], &[]), &MONEY_IN);
        expect(
            &flows_with(&txns, &prices, &[], ReturnIncome::new(["distributions"])),
            &MONEY_IN[..1],
        );
        let txns = reinvested_into("income:dividends");
        expect(
            &flows_with(&txns, &prices, &[], ReturnIncome::none()),
            &MONEY_IN,
        );
        expect(
            &flows_with(&txns, &prices, &[], ReturnIncome::new([" DIVIDEND "])),
            &MONEY_IN[..1],
        );
    }

    #[test]
    fn income_in_another_currency_is_converted_and_unconvertible_income_exempts_all() {
        // €50 of dividend at $1.10 = $55 of a $100 reinvestment; the other $45
        // came from cash.
        let txns = [
            opening(),
            txn(
                2,
                "2025-02-01",
                vec![
                    buy("assets:broker", "VTI", 1, 10_000, true),
                    posting("income:dividends", vec![amt("€", -5_000, 2)], &[]),
                    posting("assets:cash", vec![usd(-4_500)], &[]),
                    posting("equity:conversion", vec![amt("€", 5_000, 2)], &[]),
                    posting("equity:conversion", vec![usd(-5_500)], &[]),
                ],
                &[],
            ),
            // £ has no rate to $: the income cannot be sized, and the journal
            // says income paid, so the whole arrival is return.
            txn(
                3,
                "2025-03-01",
                vec![
                    buy("assets:broker", "VTI", 1, 10_000, true),
                    posting("income:dividends", vec![amt("£", -8_000, 2)], &[]),
                ],
                &[],
            ),
        ];
        let prices = [
            pd("2025-01-01", "VTI", 10_000, "$"),
            pd("2025-01-01", "€", 110, "$"),
        ];
        assert_eq!(
            dollars(&flows_of(&txns, &prices, &[], &[])),
            vec![("2025-01-10", cents(100_000)), ("2025-02-01", cents(4_500))]
        );
    }

    #[test]
    fn one_income_leg_is_shared_across_symbols_and_never_exempts_more_than_arrived() {
        // $150 of income funds a $100 VTI and a $100 BND buy, matched in
        // symbol order: BND takes $100, VTI the remaining $50, so $50 of VTI
        // came from cash.
        let txns = [
            opening(),
            txn(
                2,
                "2025-02-01",
                vec![
                    buy("assets:broker", "VTI", 1, 10_000, true),
                    buy("assets:broker", "BND", 1, 10_000, true),
                    posting("income:dividends", vec![usd(-15_000)], &[]),
                    posting("assets:cash", vec![usd(-5_000)], &[]),
                ],
                &[],
            ),
            // $500 dividend, $100 of it reinvested, $400 to cash: no flow,
            // and the excess income exempts nothing else.
            txn(
                3,
                "2025-03-01",
                vec![
                    buy("assets:broker", "VTI", 1, 10_000, true),
                    posting("income:dividends", vec![usd(-50_000)], &[]),
                    posting("assets:cash", vec![usd(40_000)], &[]),
                ],
                &[],
            ),
        ];
        let prices = [
            pd("2025-01-01", "VTI", 10_000, "$"),
            pd("2025-01-01", "BND", 10_000, "$"),
        ];
        assert_eq!(
            dollars(&flows_of(&txns, &prices, &[], &[])),
            vec![("2025-01-10", cents(100_000)), ("2025-02-01", cents(5_000))]
        );
    }

    #[test]
    fn a_gain_booked_to_income_on_a_sale_changes_nothing() {
        // Income beside a DEPARTURE is not funding anything: the sale is the
        // same −$1,000 it always was.
        let txns = [
            opening(),
            txn(
                2,
                "2025-02-01",
                vec![
                    posting(
                        "assets:broker",
                        vec![with_cost(amt("VTI", -10, 0), 10_000, true, "$")],
                        &[],
                    ),
                    posting("assets:cash", vec![usd(120_000)], &[]),
                    posting("income:gains", vec![usd(-20_000)], &[]),
                ],
                &[],
            ),
        ];
        let prices = [pd("2025-01-01", "VTI", 10_000, "$")];
        assert_eq!(
            dollars(&flows_of(&txns, &prices, &[], &[])),
            vec![
                ("2025-01-10", cents(100_000)),
                ("2025-02-01", cents(-100_000))
            ]
        );
    }

    #[test]
    fn an_in_kind_reward_needs_no_price_and_counts_nothing_unvalued() {
        // 0.01 ETH credited in kind by `income:staking`, never priced: there is
        // nothing to value, because none of it is a flow.
        let txns = [txn(
            1,
            "2025-02-01",
            vec![
                posting("assets:crypto", vec![amt("ETH", 1, 2)], &[]),
                posting("income:staking", vec![amt("ETH", -1, 2)], &[]),
            ],
            &[],
        )];
        let flows = flows_of(&txns, &[], &[], &[]);
        assert!(flows.flows.is_empty(), "{flows:?}");
        assert_eq!(flows.unvalued, 0);
    }

    #[test]
    fn a_move_that_leaks_out_of_scope_is_a_withdrawal_and_keeps_its_basis_known() {
        // 10 VTI leave `assets:broker`; 8 arrive in `assets:broker2` (in
        // scope) and 2 in `assets:outside` (not). Nothing went to an expense,
        // so the 2 are a $200 withdrawal, and they take 20 % of the basis.
        let txns = [
            opening(),
            txn(
                2,
                "2025-02-01",
                vec![
                    posting("assets:broker2", vec![amt("VTI", 8, 0)], &[]),
                    posting("assets:outside", vec![amt("VTI", 2, 0)], &[]),
                    posting("assets:broker", vec![amt("VTI", -10, 0)], &[]),
                    // Not a split: cash moves too.
                    posting("assets:cash", vec![usd(-100)], &[]),
                    posting("assets:outside", vec![usd(100)], &[]),
                ],
                &[],
            ),
        ];
        let prices = [pd("2025-01-01", "VTI", 10_000, "$")];
        let in_scope = ["assets:broker", "assets:broker2", "assets:cash"];
        assert_eq!(
            dollars(&flows_of(&txns, &prices, &[], &in_scope)),
            vec![
                ("2025-01-10", cents(100_000)),
                ("2025-02-01", cents(-20_000))
            ]
        );
        let report = compute_holdings(
            &txns,
            &prices,
            &[],
            &[],
            &scope("2025-12-31", ScopeMode::Include, &in_scope),
        )
        .unwrap();
        let vti = &report.holdings[0];
        assert_eq!(vti.shares, Dec::new(8, 0));
        assert_eq!(vti.basis, Some(cents(80_000)));
        assert!(report.warnings.is_empty(), "{:?}", report.warnings);
    }

    #[test]
    fn a_windowed_gain_includes_a_reinvested_dividend() {
        // The windowed gain subtracts exactly the logged flows, so the $100
        // reinvestment is gain inside the window.
        let txns = [
            opening(),
            txn(
                2,
                "2025-02-01",
                vec![
                    buy("assets:broker", "VTI", 1, 10_000, true),
                    posting("income:dividends", vec![usd(-10_000)], &[]),
                ],
                &[],
            ),
        ];
        let prices = [pd("2025-01-01", "VTI", 10_000, "$")];
        let report = compute_holdings(
            &txns,
            &prices,
            &[],
            &[],
            &scope_since("2025-12-31", ScopeMode::Include, &[], "2025-01-31"),
        )
        .unwrap();
        assert_eq!(report.holdings[0].gain, Some(cents(10_000)));
        // All-time, value − basis: the reinvested $100 is basis.
        let all_time = compute_holdings(
            &txns,
            &prices,
            &[],
            &[],
            &scope("2025-12-31", ScopeMode::Include, &[]),
        )
        .unwrap();
        assert_eq!(all_time.holdings[0].gain, Some(cents(0)));
    }
}
