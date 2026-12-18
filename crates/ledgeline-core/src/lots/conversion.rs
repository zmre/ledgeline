//! Equity conversion postings in a lot entry: hledger's
//! `transactionTagCostsAndEquityAndMaybeInferCosts` (Transaction.hs), in the
//! form hledger runs on every read, before balancing, without
//! `--infer-costs`.
//!
//! Each adjacent pair of postings to a conversion account (type `V`) is
//! matched with the posting it stands for: first one with a cost matching
//! both conversion amounts, else one with no cost matching one of them
//! (preferring a possible lot posting, and only when no other candidate has
//! the same amount). The matched posting is a cost posting
//! ([`LotMarks::cost_posting`](crate::model::LotMarks)): balancing ignores
//! its cost, so the entry balances in each commodity, and a disposal's gain
//! posting counts instead of being set aside. The pair is marked as
//! conversion postings.
//!
//! A disposal's conversion postings record the units at their cost basis,
//! not the sale price; so a costful posting also matches when a conversion
//! amount equals its basis, or, when its basis is not known yet (`{}`, or a
//! negative amount of a lotful commodity with no basis written), any amount
//! in its cost's commodity. Lot calculation then checks them against the
//! real basis ([`super::gain`]).

use super::config::Config;
use super::work::{LotError, Result, Work, WorkTxn, show_amount, transacted_value};
use crate::model::Amount;

/// Mark the entry's conversion postings and the postings they stand for.
pub(crate) fn tag_costs_and_equity(cfg: &Config, t: &mut WorkTxn) -> Result<()> {
    if !t.postings.iter().any(|w| cfg.is_conversion(w.account())) {
        return Ok(());
    }
    let (pairs, mut costful, costless) = partition(cfg, &t.postings);
    for (n1, n2) in pairs {
        let ca1 = conversion_amount(&t.postings[n1])?;
        let ca2 = conversion_amount(&t.postings[n2])?;
        let matched = costful
            .iter()
            .copied()
            .find(|&n| costful_matches(cfg, &t.postings[n], &ca1, &ca2));
        let chosen = if let Some(np) = matched {
            // Taken, so a later identical group matches the next one
            // (hledger #2441).
            costful.retain(|&n| n != np);
            Some(np)
        } else {
            costless_match(cfg, &t.postings, &costless, &ca1, &ca2)
        };
        if let Some(np) = chosen {
            t.postings[np].posting.lot_marks.cost_posting = true;
            t.postings[n1].posting.lot_marks.conversion_posting = true;
            t.postings[n2].posting.lot_marks.conversion_posting = true;
        }
    }
    Ok(())
}

/// `partitionAndCheckConversionPostings` (without its adjacency check):
/// the adjacent conversion pairs, the costful other postings and the
/// costless ones, each in posting order. A conversion posting not followed
/// by another is dropped, and the posting after it counts as costless, as
/// in hledger.
fn partition(cfg: &Config, postings: &[Work]) -> (Vec<(usize, usize)>, Vec<usize>, Vec<usize>) {
    let mut pairs = Vec::new();
    let mut costful = Vec::new();
    let mut costless = Vec::new();
    let mut pending: Option<usize> = None;
    for (n, w) in postings.iter().enumerate() {
        let conversion = cfg.is_conversion(w.account());
        match pending.take() {
            Some(first) if conversion => pairs.push((first, n)),
            Some(_) => costless.push(n),
            None if conversion => pending = Some(n),
            None if single(w).is_some_and(|a| a.cost.is_some()) => costful.push(n),
            None => costless.push(n),
        }
    }
    (pairs, costful, costless)
}

/// The posting's one amount as written (hledger's `postingSingleAmount`,
/// before balancing has filled in an amountless posting).
fn single(w: &Work) -> Option<&Amount> {
    match w.written.as_slice() {
        [amount] => Some(amount),
        _ => None,
    }
}

/// `conversionPostingAmountNoCost`.
fn conversion_amount(w: &Work) -> Result<Amount> {
    let line = format!(
        "\n    {}  {}",
        w.account(),
        w.written
            .iter()
            .map(show_amount)
            .collect::<Vec<_>>()
            .join(", ")
    );
    match single(w) {
        Some(amount) if amount.cost.is_none() => Ok(amount.clone()),
        Some(_) => Err(LotError(format!(
            "Conversion postings must not have a cost:{line}"
        ))),
        None => Err(LotError(format!(
            "Conversion postings must have a single-commodity amount:{line}"
        ))),
    }
}

/// `costfulPostingIfMatchesBothAmounts`: one conversion amount balances the
/// posting's amount, and the other matches its cost.
fn costful_matches(cfg: &Config, w: &Work, ca1: &Amount, ca2: &Amount) -> bool {
    let Some(amount) = single(w).filter(|a| a.cost.is_some()) else {
        return false;
    };
    (balances(ca1, amount) && cost_matches(cfg, w, ca2, amount))
        || (balances(ca2, amount) && cost_matches(cfg, w, ca1, amount))
}

/// The costless candidates: postings whose one amount balances a conversion
/// amount, possible lot postings first; the first is taken unless another
/// candidate has the same amount.
fn costless_match(
    cfg: &Config,
    postings: &[Work],
    costless: &[usize],
    ca1: &Amount,
    ca2: &Amount,
) -> Option<usize> {
    let mut candidates: Vec<(usize, &Amount)> = costless
        .iter()
        .filter_map(|&n| {
            single(&postings[n])
                .filter(|a| balances(ca1, a) || balances(ca2, a))
                .map(|a| (n, a))
        })
        .collect();
    // (before lot classification, so a shape check: `journalLotsApplyTo`)
    candidates.sort_by_key(|(n, a)| !lots_apply_to(cfg, postings[*n].account(), a));
    let ((first, amount), rest) = candidates.split_first()?;
    (!rest.iter().any(|(_, other)| amounts_match(amount, other))).then_some(*first)
}

/// `journalLotsApplyTo`: could amounts of this commodity in this account be
/// lot-tracked?
fn lots_apply_to(cfg: &Config, account: &str, amount: &Amount) -> bool {
    cfg.is_lotful(&amount.commodity) && !cfg.uses_no_lots(account)
}

/// Does the conversion amount `c` balance `amount` (`amountsMatch (-c) a`)?
fn balances(c: &Amount, amount: &Amount) -> bool {
    c.quantity.neg().is_ok_and(|neg| {
        amounts_match(
            &Amount {
                quantity: neg,
                ..c.clone()
            },
            amount,
        )
    })
}

/// hledger's `amountsMatch`: the same commodity, and the difference looks
/// zero at the first amount's display precision.
fn amounts_match(a: &Amount, b: &Amount) -> bool {
    a.commodity == b.commodity
        && a.quantity
            .sub(b.quantity)
            .is_ok_and(|difference| super::balance::looks_zero(difference, a.style.precision))
}

/// Does a conversion amount match the costful `amount`'s cost: its
/// transacted cost, its cost basis, or (the basis not known yet) any amount
/// in the cost's commodity?
fn cost_matches(cfg: &Config, w: &Work, c: &Amount, amount: &Amount) -> bool {
    let Ok(cost) = transacted_value(amount) else {
        return false;
    };
    if amounts_match(c, &cost) {
        return true;
    }
    let basis = super::work::Basis::of_amount(amount).and_then(|basis| basis.cost);
    if let Some(unit) = &basis
        && let Ok(quantity) = amount.quantity.mul(unit.quantity)
        && amounts_match(
            c,
            &Amount {
                quantity,
                ..unit.clone()
            },
        )
    {
        return true;
    }
    let unspecified = match amount.lot.as_deref() {
        Some(_) => basis.is_none(),
        None => amount.quantity.mantissa < 0 && lots_apply_to(cfg, w.account(), amount),
    };
    unspecified && c.commodity == cost.commodity
}
