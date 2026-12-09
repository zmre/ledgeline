//! Per-lot holdings from a lot-processed journal (plan 55 WP5): every lot
//! still held on a date, with its cost basis, and the gains realised by
//! disposals — what hledger 2's `holdings --lots` reports (its units, unit
//! cost, total cost and RGain columns), read off [`Posting::lot`]'s fragments
//! rather than recomputed, so it can never disagree with the lot selection.
//!
//! Valuing the lots (price, value, unrealised gain) is the caller's: it has
//! the price database and the valuation commodity.

use crate::decimal::Dec;
use crate::model::{Amount, Commodity, Journal, LotRole, Posting, Transaction};
use std::collections::BTreeMap;

/// One lot held in one account on a date.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeldLot {
    /// The account holding it (without the lot subaccount).
    pub account: String,
    /// Its lot subaccount, as `hledger bal --lots` names it.
    pub lot_account: String,
    /// The lot's commodity.
    pub commodity: Commodity,
    /// The lot's acquisition date.
    pub date: String,
    /// The lot's label, if it has one.
    pub label: Option<String>,
    /// Units held: positive for a long lot, negative for a short one.
    pub units: Dec,
    /// The per-unit cost basis. Under an AVERAGE method, the pool's average
    /// as of the date.
    pub unit_cost: Amount,
    /// `units × unit_cost`, in the cost's commodity.
    pub cost: Dec,
    /// The gain realised so far by disposals from this lot (positive is a
    /// profit; hledger's per-lot RGain), when any was.
    pub realised: Option<Amount>,
}

/// Gains realised by disposals in one account, in one cost commodity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RealisedGain {
    /// The account the lots were disposed of from.
    pub account: String,
    /// The disposed commodity.
    pub commodity: Commodity,
    /// The realised gain (positive is a profit), in `gain.commodity`.
    pub gain: Amount,
}

/// [`held_lots`] and [`realised_gains`] together.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LotReport {
    /// Lots held, by account then lot.
    pub lots: Vec<HeldLot>,
    /// Realised gains, by account then commodity.
    pub realised: Vec<RealisedGain>,
}

/// Does any posting carry lot fragments (has lot tracking run over these
/// transactions, and found lots)?
#[must_use]
pub fn has_lots(txns: &[Transaction]) -> bool {
    txns.iter().flat_map(|txn| &txn.postings).any(|posting| {
        posting
            .lot
            .as_deref()
            .is_some_and(|lot| !lot.fragments.is_empty())
    })
}

/// The date a posting counts on.
fn date_of<'a>(txn: &'a Transaction, posting: &'a Posting) -> &'a str {
    posting.date.as_deref().unwrap_or(&txn.date)
}

/// Per lot subaccount: units and their total cost, plus the lot's identity.
struct Running {
    account: String,
    commodity: Commodity,
    date: String,
    label: Option<String>,
    units: Dec,
    cost: Dec,
    /// The cost commodity and display style.
    unit: Amount,
    /// A lot of an AVERAGE pool (its name carries no cost).
    pooled: bool,
    /// Gains realised by disposals from it.
    realised: Option<Amount>,
}

/// Every lot held on `as_of` (inclusive), from `txns`' lot fragments.
///
/// # Errors
/// [`crate::decimal::DecError`] on overflow.
pub fn held_lots(journal: &Journal, as_of: &str) -> Result<Vec<HeldLot>, crate::decimal::DecError> {
    held_lots_with(
        &super::config::Config::from_parts(
            &journal.transactions,
            &journal.accounts,
            &journal.commodity_tags,
        ),
        &journal.transactions,
        as_of,
    )
}

/// [`held_lots`] over a lot-processed journal's transactions, with its lot
/// configuration already built (the Holdings page builds it once per report
/// and asks for many dates).
///
/// # Errors
/// [`crate::decimal::DecError`] on overflow.
pub(crate) fn held_lots_with(
    cfg: &super::config::Config,
    txns: &[Transaction],
    as_of: &str,
) -> Result<Vec<HeldLot>, crate::decimal::DecError> {
    let mut lots: BTreeMap<(String, Commodity), Running> = BTreeMap::new();
    for txn in txns {
        for posting in &txn.postings {
            if date_of(txn, posting) > as_of {
                continue;
            }
            let Some(lot) = posting.lot.as_deref() else {
                continue;
            };
            for fragment in &lot.fragments {
                let amount = &fragment.amount;
                let Some(basis) = amount.lot.as_deref() else {
                    continue;
                };
                let Some(cost) = basis.cost.as_ref().map(|cost| &cost.basis) else {
                    continue;
                };
                let key = (fragment.account.clone(), amount.commodity.clone());
                let entry = lots.entry(key).or_insert_with(|| Running {
                    account: posting.account.to_string(),
                    commodity: amount.commodity.clone(),
                    date: basis.date.clone().unwrap_or_else(|| txn.date.clone()),
                    label: basis.label.clone(),
                    units: Dec::zero(),
                    cost: Dec::zero(),
                    unit: cost.clone(),
                    pooled: lot_name_has_no_cost(&fragment.account),
                    realised: None,
                });
                entry.units = entry.units.add(amount.quantity)?;
                entry.cost = entry.cost.add(amount.quantity.mul(cost.quantity)?)?;
                if lot.role == LotRole::Dispose
                    && let Some(profit) = fragment_profit(amount)?
                {
                    let sum = entry.realised.get_or_insert_with(|| Amount {
                        quantity: Dec::zero(),
                        ..profit.clone()
                    });
                    sum.quantity = sum.quantity.add(profit.quantity)?;
                }
            }
        }
    }
    // An AVERAGE pool's lots all carry the pool's average cost: its units'
    // total cost (acquisitions at their cost, disposals and transfers at the
    // average then) over its units (hledger's `journalAveragePoolTotals`). An
    // AVERAGE pool is one account's lots; an AVERAGEALL pool every account's
    // of the same direction.
    let pool_of = |lot: &Running| -> String {
        let (method, _) = cfg.method(&lot.account, &lot.commodity);
        if method.is_global() {
            format!("{:?}", cfg.direction_or_long(&lot.account))
        } else {
            lot.account.clone()
        }
    };
    let mut pools: BTreeMap<(String, Commodity), (Dec, Dec)> = BTreeMap::new();
    for lot in lots.values().filter(|lot| lot.pooled) {
        let entry = pools
            .entry((pool_of(lot), lot.commodity.clone()))
            .or_insert((Dec::zero(), Dec::zero()));
        entry.0 = entry.0.add(lot.units)?;
        entry.1 = entry.1.add(lot.cost)?;
    }
    let mut held = Vec::new();
    for ((lot_account, _), lot) in lots {
        if lot.units.is_zero() {
            continue;
        }
        let quotient = |n: Dec, d: Dec| {
            super::work::div(n, d)
                .map(|(q, _)| q.normalized())
                .map_err(|_| crate::decimal::DecError::Overflow)
        };
        let unit = if lot.pooled
            && let Some((units, cost)) = pools.get(&(pool_of(&lot), lot.commodity.clone()))
            && !units.is_zero()
        {
            quotient(*cost, *units)?
        } else {
            quotient(lot.cost, lot.units)?
        };
        let unit_cost = Amount {
            quantity: unit,
            ..lot.unit.clone()
        };
        held.push(HeldLot {
            account: lot.account,
            lot_account,
            commodity: lot.commodity,
            date: lot.date,
            label: lot.label,
            cost: lot.units.mul(unit)?,
            units: lot.units,
            unit_cost,
            realised: lot.realised,
        });
    }
    held.sort_by(|a, b| {
        (&a.account, &a.commodity, &a.date, &a.label).cmp(&(
            &b.account,
            &b.commodity,
            &b.date,
            &b.label,
        ))
    });
    Ok(held)
}

/// The profit a disposed lot fragment realised, `quantity × (basis −
/// price)` negated, in the basis commodity; `None` without a price (an in-kind
/// disposal realises nothing) or with a price in another commodity.
fn fragment_profit(amount: &Amount) -> Result<Option<Amount>, crate::decimal::DecError> {
    let (Some(basis), Some(_)) = (amount.lot_cost(), amount.cost.as_deref()) else {
        return Ok(None);
    };
    let (price_commodity, proceeds) = amount.at_cost()?;
    if price_commodity != &basis.basis.commodity {
        return Ok(None);
    }
    let at_basis = amount.quantity.mul(basis.basis.quantity)?;
    Ok(Some(Amount {
        quantity: proceeds.sub(at_basis)?.neg()?,
        cost: None,
        lot: None,
        commodity_as_written: None,
        ..basis.basis.clone()
    }))
}

/// Whether a lot subaccount's name (`acct:{2026-01-15}` or
/// `acct:{2026-01-15, "L"}`) leaves the cost out, as an AVERAGE pool's do.
fn lot_name_has_no_cost(lot_account: &str) -> bool {
    let Some(start) = lot_account.rfind(":{") else {
        return false;
    };
    let inner = lot_account[start + 2..].trim_end_matches('}');
    let rest = inner.get(10..).unwrap_or("").trim();
    let rest = rest.strip_prefix(',').unwrap_or(rest).trim();
    rest.is_empty()
        || (rest.starts_with('"') && rest.ends_with('"') && rest.matches('"').count() == 2)
}

/// The gains realised by disposals dated after `since` (when given) and on or
/// before `as_of`: per disposed lot fragment with a transacted price,
/// `quantity × (basis − price)`, negated so a profit is positive (hledger's
/// RGain).
///
/// # Errors
/// [`crate::decimal::DecError`] on overflow.
pub fn realised_gains(
    txns: &[Transaction],
    since: Option<&str>,
    as_of: &str,
) -> Result<Vec<RealisedGain>, crate::decimal::DecError> {
    let mut gains: BTreeMap<(String, Commodity, Commodity), Amount> = BTreeMap::new();
    for txn in txns {
        for posting in &txn.postings {
            let date = date_of(txn, posting);
            if date > as_of || since.is_some_and(|since| date <= since) {
                continue;
            }
            let Some(lot) = posting
                .lot
                .as_deref()
                .filter(|lot| lot.role == LotRole::Dispose)
            else {
                continue;
            };
            for fragment in &lot.fragments {
                let amount = &fragment.amount;
                let Some(profit) = fragment_profit(amount)? else {
                    continue;
                };
                let key = (
                    posting.account.to_string(),
                    amount.commodity.clone(),
                    profit.commodity.clone(),
                );
                let entry = gains.entry(key).or_insert_with(|| Amount {
                    quantity: Dec::zero(),
                    ..profit.clone()
                });
                entry.quantity = entry.quantity.add(profit.quantity)?;
            }
        }
    }
    Ok(gains
        .into_iter()
        .map(|((account, commodity, _), gain)| RealisedGain {
            account,
            commodity,
            gain,
        })
        .collect())
}

/// [`held_lots`] on `as_of` and every gain realised up to it.
///
/// # Errors
/// [`crate::decimal::DecError`] on overflow.
pub fn lot_report(journal: &Journal, as_of: &str) -> Result<LotReport, crate::decimal::DecError> {
    Ok(LotReport {
        lots: held_lots(journal, as_of)?,
        realised: realised_gains(&journal.transactions, None, as_of)?,
    })
}
