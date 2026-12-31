//! Posting aggregation — port of `web/src/lib/domain/aggregate.ts`.

use super::accounts::account_matches;
use super::mixed_amount::MixedAmount;
use crate::decimal::DecError;
use crate::model::{Posting, Status, Transaction};
use crate::scope::Entries;
use std::collections::BTreeMap;

/// Filters applied to a posting before it contributes to a total. Absent fields
/// mean "no constraint".
#[derive(Debug, Clone, Default)]
pub struct PostingFilter<'a> {
    /// Inclusive lower bound on the posting's effective date.
    pub from: Option<&'a str>,
    /// Inclusive upper bound on the posting's effective date.
    pub to: Option<&'a str>,
    /// Selected accounts (each matches itself + sub-accounts); empty/absent =
    /// all.
    pub accounts: Option<&'a [String]>,
    /// Required effective status.
    pub status: Option<Status>,
    /// Total each posting at its COST (hledger `-B`) rather than as written —
    /// see [`crate::model::Amount::at_cost`].
    ///
    /// Not a filter, but it belongs on the same struct because it changes what
    /// this one pass accumulates and nothing else; a parallel `account_totals`
    /// would be the same loop twice. It defaults to `false`, so every existing
    /// caller (all of which spread `..PostingFilter::default()`) is untouched.
    ///
    /// This is the only basis on which the accounting identity actually holds:
    /// transactions balance AT COST, so `10 AAPL @ $220.00` against
    /// `$-2,200.00` sums to zero here and to `10 AAPL - $2,200.00` without it.
    pub at_cost: bool,
}

/// A posting's effective date: its own `date:` tag, else the transaction's —
/// the date every report (and hledger) files a posting under. Shared so the
/// startup metrics select postings exactly as the income statement does.
#[must_use]
pub fn effective_date<'a>(txn: &'a Transaction, posting: &'a Posting) -> &'a str {
    posting.date.as_deref().unwrap_or(&txn.date)
}

/// One pass over all postings, summing per FULL account name.
///
/// The effective posting date is `posting.date ?? txn.date`; the effective
/// status falls back to the transaction's when the posting is unmarked (hledger
/// semantics). Zero commodities are dropped in a single final sweep.
///
/// # Errors
/// Returns [`DecError`] on decimal overflow.
pub fn account_totals<'t>(
    txns: impl Into<Entries<'t>>,
    filter: &PostingFilter,
) -> Result<BTreeMap<String, MixedAmount>, DecError> {
    let selected = match filter.accounts {
        Some(accounts) if !accounts.is_empty() => Some(accounts),
        _ => None,
    };
    let mut totals: BTreeMap<String, MixedAmount> = BTreeMap::new();
    for entry in txns.into() {
        let txn = entry.txn;
        for posting in entry.postings() {
            let date = effective_date(txn, posting);
            if filter.from.is_some_and(|from| date < from) {
                continue;
            }
            if filter.to.is_some_and(|to| date > to) {
                continue;
            }
            if let Some(want) = filter.status {
                let effective = if posting.status == Status::Unmarked {
                    txn.status
                } else {
                    posting.status
                };
                if effective != want {
                    continue;
                }
            }
            if let Some(sel) = selected
                && !sel.iter().any(|s| account_matches(s, &posting.account.0))
            {
                continue;
            }
            add_posting(&mut totals, posting, filter.at_cost)?;
        }
    }
    for ma in totals.values_mut() {
        ma.drop_zeros();
    }
    Ok(totals)
}

/// Add one posting's amounts into `totals[posting.account]`, as written or at
/// COST — the accumulation step of [`account_totals`], WITHOUT its zero sweep.
///
/// Shared so a caller walking the postings itself (the cumulative columns of
/// `balance_sheet::balance_sheet_columns`) sums exactly as `account_totals`
/// does: the account's slot is created even for a posting with no amounts, and
/// zeros are kept until the caller prunes a snapshot.
///
/// # Errors
/// Returns [`DecError`] on decimal overflow.
pub(crate) fn add_posting(
    totals: &mut BTreeMap<String, MixedAmount>,
    posting: &Posting,
    at_cost: bool,
) -> Result<(), DecError> {
    // Look the slot up before creating it: `entry` wants an owned key, and
    // cloning the account name for every posting was one heap allocation per
    // posting on a slot that almost always exists already.
    match totals.get_mut(&posting.account.0) {
        Some(entry) => accumulate_posting(entry, posting, at_cost),
        None => accumulate_posting(
            totals.entry(posting.account.0.clone()).or_default(),
            posting,
            at_cost,
        ),
    }
}

/// `map[key]`, made by `init` the first time, without copying `key` into a
/// `String` when the slot already exists — which, keyed by account or
/// commodity and walked per posting, it nearly always does. (A miss pays a
/// second lookup; `entry` would pay an allocation on every hit.)
pub(crate) fn slot_mut<'m, V>(
    map: &'m mut BTreeMap<String, V>,
    key: &str,
    init: impl FnOnce() -> V,
) -> &'m mut V {
    if !map.contains_key(key) {
        map.insert(key.to_string(), init());
    }
    map.get_mut(key).expect("inserted above")
}

/// [`add_posting`]'s accumulation into an account's existing slot.
fn accumulate_posting(
    entry: &mut MixedAmount,
    posting: &Posting,
    at_cost: bool,
) -> Result<(), DecError> {
    if at_cost {
        for amount in posting.amounts_at_cost() {
            let (commodity, quantity) = amount.at_cost_basis()?;
            entry.accumulate(commodity, quantity)?;
        }
    } else {
        for amount in &posting.amounts {
            entry.accumulate(&amount.commodity, amount.quantity)?;
        }
    }
    Ok(())
}

/// Add each account's total into itself and all ancestors (inclusive balances).
///
/// Accumulates in place. The old form read the ancestor's running total back
/// out, `ma_add`ed a fresh map and re-inserted it, cloning the accumulator once
/// per descendant (PERF-5f).
///
/// # Errors
/// Returns [`DecError`] on decimal overflow.
pub fn roll_up(
    totals: &BTreeMap<String, MixedAmount>,
) -> Result<BTreeMap<String, MixedAmount>, DecError> {
    let mut out: BTreeMap<String, MixedAmount> = BTreeMap::new();
    for (account, ma) in totals {
        let mut path = String::new();
        for segment in account.split(':') {
            if !path.is_empty() {
                path.push(':');
            }
            path.push_str(segment);
            out.entry(path.clone()).or_default().ma_add_assign(ma)?;
        }
    }
    Ok(out)
}

/// Keep only accounts with at most `depth` segments.
///
/// `depth == 0` selects nothing, which is "totals only": `hledger --depth 0`
/// likewise shows no per-account detail, collapsing everything into a single
/// `...` row and printing just the totals. Callers must therefore never derive a
/// total from this function's output — every report total here is summed from
/// the unclamped accounts, so `?depth=0` reports hledger's totals rather than
/// zeros (RPT-4).
#[must_use]
pub fn at_depth(
    rolled: &BTreeMap<String, MixedAmount>,
    depth: usize,
) -> BTreeMap<String, MixedAmount> {
    rolled
        .iter()
        .filter(|(account, _)| account.split(':').count() <= depth)
        .map(|(account, ma)| (account.clone(), ma.clone()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decimal::Dec;
    use crate::model::Commodity;

    fn rolled() -> BTreeMap<String, MixedAmount> {
        let mut totals = BTreeMap::new();
        totals.insert(
            "assets:bank:checking".to_string(),
            MixedAmount::single(Commodity("$".into()), Dec::new(1000, 2)),
        );
        roll_up(&totals).unwrap()
    }

    #[test]
    fn at_depth_keeps_accounts_up_to_the_limit() {
        assert_eq!(
            at_depth(&rolled(), 2).keys().collect::<Vec<_>>(),
            ["assets", "assets:bank"]
        );
        assert_eq!(at_depth(&rolled(), 3).len(), 3);
        assert_eq!(at_depth(&rolled(), 9).len(), 3);
    }

    /// `--depth 0` is "totals only" — no per-account rows. Report totals are
    /// summed from the unclamped accounts, so they survive this (RPT-4).
    #[test]
    fn at_depth_zero_selects_nothing() {
        assert!(at_depth(&rolled(), 0).is_empty());
    }
}
