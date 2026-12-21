//! Equity conversion postings in an entry: hledger's
//! `transactionTagCostsAndEquityAndMaybeInferCosts` (Transaction.hs), which
//! hledger runs on every read, before balancing, and with `--infer-costs`
//! once more after balancing and lot classification, to add costs.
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
//!
//! With `--infer-costs` ([`infer_costs_from_equity`]) the amounts are the
//! balanced ones, and a posting with no cost matching one conversion amount
//! gets the other as its `@@` cost: lot acquisitions and disposals first,
//! then the rest in order, each taken once, with no uniqueness rule. A
//! disposal's cost is its sale price, the conversion amount plus the
//! entry's gain postings, when that can be told. Checked on hledger 2.0.99,
//! 2026-12-20 (`print --infer-costs -O json`): the cost keeps the
//! conversion amount's sign (`-10 AAPL @@ $-1000`, shown `@@ $1000`).

use super::config::Config;
use super::work::{LotError, Result, Work, WorkTxn, show_amount, transacted_value};
use crate::model::{Amount, Cost, CostKind, LotRole};

/// Which of hledger's two passes is matching conversion postings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pass {
    /// Every read, before balancing: amounts as written; mark, add nothing.
    Tag,
    /// `--infer-costs`, after balancing: balanced amounts; a matched posting
    /// with no cost gets one.
    AddCosts,
}

/// Mark the entry's conversion postings and the postings they stand for.
pub(crate) fn tag_costs_and_equity(cfg: &Config, t: &mut WorkTxn) -> Result<()> {
    match_conversions(cfg, t, Pass::Tag)
}

/// `--infer-costs`: [`tag_costs_and_equity`] on the balanced entry, giving
/// the posting a conversion pair stands for, when it has no cost, the
/// other conversion amount as its total cost. Whether a cost was added.
pub(crate) fn infer_costs_from_equity(cfg: &Config, t: &mut WorkTxn) -> Result<bool> {
    let before = costs(t);
    match_conversions(cfg, t, Pass::AddCosts)?;
    Ok(costs(t) != before)
}

/// How many of the entry's postings have a cost.
fn costs(t: &WorkTxn) -> usize {
    t.postings
        .iter()
        .filter(|w| w.amounts().iter().any(|a| a.cost.is_some()))
        .count()
}

fn match_conversions(cfg: &Config, t: &mut WorkTxn, pass: Pass) -> Result<()> {
    if !t.postings.iter().any(|w| cfg.is_conversion(w.account())) {
        return Ok(());
    }
    let (pairs, mut costful, mut costless) = partition(cfg, &t.postings, pass);
    for (n1, n2) in pairs {
        let ca1 = conversion_amount(&t.postings[n1], pass)?;
        let ca2 = conversion_amount(&t.postings[n2], pass)?;
        let matched = costful
            .iter()
            .copied()
            .find(|&n| costful_matches(cfg, &t.postings[n], pass, &ca1, &ca2));
        let chosen = if let Some(np) = matched {
            // Taken, so a later identical group matches the next one
            // (hledger #2441).
            costful.retain(|&n| n != np);
            Some(np)
        } else if pass == Pass::AddCosts {
            costless_with_cost(t, &costless, &ca1, &ca2).map(|(np, cost)| {
                costless.retain(|&n| n != np);
                add_cost(&mut t.postings[np], cost);
                np
            })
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
fn partition(
    cfg: &Config,
    postings: &[Work],
    pass: Pass,
) -> (Vec<(usize, usize)>, Vec<usize>, Vec<usize>) {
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
            None if single(w, pass).is_some_and(|a| a.cost.is_some()) => costful.push(n),
            None => costless.push(n),
        }
    }
    (pairs, costful, costless)
}

/// The posting's one amount (hledger's `postingSingleAmount`): as written
/// before balancing, which has not filled in an amountless posting yet;
/// as balanced after it.
fn single(w: &Work, pass: Pass) -> Option<&Amount> {
    let amounts = match pass {
        Pass::Tag => w.written.as_slice(),
        Pass::AddCosts => w.amounts(),
    };
    match amounts {
        [amount] => Some(amount),
        _ => None,
    }
}

/// `conversionPostingAmountNoCost`.
fn conversion_amount(w: &Work, pass: Pass) -> Result<Amount> {
    let line = format!(
        "\n    {}  {}",
        w.account(),
        w.written
            .iter()
            .map(show_amount)
            .collect::<Vec<_>>()
            .join(", ")
    );
    match single(w, pass) {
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
fn costful_matches(cfg: &Config, w: &Work, pass: Pass, ca1: &Amount, ca2: &Amount) -> bool {
    let Some(amount) = single(w, pass).filter(|a| a.cost.is_some()) else {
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
            single(&postings[n], Pass::Tag)
                .filter(|a| balances(ca1, a) || balances(ca2, a))
                .map(|a| (n, a))
        })
        .collect();
    // (before lot classification, so a shape check: `journalLotsApplyTo`)
    candidates.sort_by_key(|(n, a)| !lots_apply_to(cfg, postings[*n].account(), a));
    let ((first, amount), rest) = candidates.split_first()?;
    (!rest.iter().any(|(_, other)| amounts_match(amount, other))).then_some(*first)
}

/// `addCostIfMatchesOneAmount` over the costless postings: the first whose
/// one amount balances a conversion amount and that can take the other as
/// its cost, lot acquisitions and disposals first; with that cost.
fn costless_with_cost(
    t: &WorkTxn,
    costless: &[usize],
    ca1: &Amount,
    ca2: &Amount,
) -> Option<(usize, Amount)> {
    let mut candidates: Vec<(usize, Amount)> = costless
        .iter()
        .filter_map(|&n| {
            let w = &t.postings[n];
            let amount = single(w, Pass::AddCosts)?;
            let other = if balances(ca1, amount) {
                ca2
            } else if balances(ca2, amount) {
                ca1
            } else {
                return None;
            };
            let cost = if w.is(LotRole::Dispose) {
                disposal_price(t, other)?
            } else {
                other.clone()
            };
            Some((n, cost))
        })
        .collect();
    candidates.sort_by_key(|(n, _)| {
        let w = &t.postings[*n];
        !(w.is(LotRole::Acquire) || w.is(LotRole::Dispose))
    });
    candidates.into_iter().next()
}

/// `disposalPrice`: a disposal's conversion amount records the units at
/// their cost basis, so its sale price is that plus the entry's gain
/// postings (negative for a profit). Known when there are none, or when
/// this is the entry's one disposal and every gain amount is in the
/// conversion amount's commodity.
fn disposal_price(t: &WorkTxn, c: &Amount) -> Option<Amount> {
    let real: Vec<&Work> = t.postings.iter().filter(|w| w.is_real()).collect();
    let gains: Vec<&Work> = real
        .iter()
        .copied()
        .filter(|w| w.is(LotRole::Gain))
        .collect();
    if gains.is_empty() {
        return Some(c.clone());
    }
    if real.iter().filter(|w| w.is(LotRole::Dispose)).count() != 1 {
        return None;
    }
    let quantity = gains.iter().try_fold(c.quantity, |sum, w| {
        let gain = single(w, Pass::AddCosts).filter(|a| a.commodity == c.commodity)?;
        sum.add(gain.quantity).ok()
    })?;
    Some(Amount {
        quantity,
        ..c.clone()
    })
}

/// Give `w`'s one amount `cost` as its total cost, as if the file wrote it
/// (so `print` shows it, as hledger's does).
fn add_cost(w: &mut Work, cost: Amount) {
    let cost = Some(Box::new(Cost {
        kind: CostKind::Total,
        amount: cost,
        inferred: false,
    }));
    if let [amount] = w.posting.amounts.as_mut_slice() {
        amount.cost.clone_from(&cost);
    }
    if let [written] = w.written.as_mut_slice() {
        written.cost = cost;
    }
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
