//! The lot-aware stages hledger 2 runs before and during transaction
//! balancing (`journalInferPostingsTransactedCost`,
//! `journalCheckAcquireBasis`, `transactionTagGainPostings`, and the lot rules
//! in `Hledger.Data.Balancing`). The parser has already balanced every entry
//! the hledger 1 way; for an entry that involves lots, its amountless legs are
//! inferred again here, with a disposal's gain postings set aside, so they
//! read as hledger 2 reads them.

use super::classify::autosplit_fees;
use super::config::{Config, Direction};
use super::work::{
    Basis, LotError, Result, Sum, Work, WorkTxn, div, fail, show_amount, transacted_value,
    unit_cost,
};
use crate::decimal::Dec;
use crate::model::{Amount, AmountStyle, Commodity, Cost, CostKind, LotRole, PostingType};

/// Every pre-balancing stage, then balancing.
pub(crate) fn prebalance(cfg: &Config, t: &mut WorkTxn) -> Result<()> {
    super::conversion::tag_costs_and_equity(cfg, t)?;
    infer_transacted_cost(cfg, t);
    check_acquire_basis(cfg, t)?;
    tag_gain_postings(cfg, t);
    rebalance(cfg, t)
}

/// [`prebalance`] as hledger 2 runs it with `--ignore-lots`: every stage but
/// the acquire-basis check, which only runs when lots are checked.
pub(crate) fn prebalance_ignoring_lots(cfg: &Config, t: &mut WorkTxn) -> Result<()> {
    super::conversion::tag_costs_and_equity(cfg, t)?;
    infer_transacted_cost(cfg, t);
    tag_gain_postings(cfg, t);
    rebalance(cfg, t)
}

/// An entry with no lots that holds equity conversion postings: hledger
/// matches them with the posting they stand for on every read, before
/// balancing, so that posting's cost is left out and the entry balances in
/// each commodity (an amountless leg takes `$-135`, not `$-270, €100`,
/// opposite `€100 @ $1.35`, `€-100`, `$135`). Whether the stage matched a
/// pair: when it did not, the parser's balancing stands.
///
/// Checked on hledger 2.0.99, 2026-12-20 (`print -x`, `print -O json`);
/// hledger 1.52 infers that leg at cost, then refuses the entry.
pub(crate) fn prebalance_conversions(cfg: &Config, t: &mut WorkTxn) -> Result<bool> {
    super::conversion::tag_costs_and_equity(cfg, t)?;
    if !t
        .postings
        .iter()
        .any(|w| w.posting.lot_marks.conversion_posting)
    {
        return Ok(false);
    }
    rebalance(cfg, t)?;
    Ok(true)
}

/// `journalInferPostingsTransactedCost`: an acquire-shaped amount with a lot
/// cost and no `@` gets the basis as its `@`, unless the entry looks like a
/// transfer.
fn infer_transacted_cost(cfg: &Config, t: &mut WorkTxn) {
    let equity_counterpart = t.postings.iter().any(|q| {
        cfg.is_equity(q.account()) && !q.amounts().iter().any(|amount| amount.lot.is_some())
    });
    if equity_counterpart {
        return;
    }
    let snapshot: Vec<(String, Vec<Amount>)> = t
        .postings
        .iter()
        .map(|q| (q.account().to_string(), q.amounts().to_vec()))
        .collect();
    for (at, work) in t.postings.iter_mut().enumerate() {
        let sign = cfg
            .account_type(work.account())
            .and_then(|_| cfg.direction(work.account()))
            .map_or(1, Direction::sign);
        let account = work.account().to_string();
        for amount in &mut work.posting.amounts {
            let needs = amount.cost.is_none()
                && amount.lot_cost().is_some()
                && amount.quantity.mantissa.signum() * sign > 0
                && !transfer_from_counterpart(&snapshot, at, &account, amount)
                && !transfer_group_shape(&snapshot, &account, &amount.commodity);
            if needs && let Some(cost) = Basis::of_amount(amount).and_then(|b| b.cost) {
                amount.cost = Some(Box::new(Cost {
                    kind: CostKind::Unit,
                    amount: super::calc::restyle(cfg, &cost),
                    inferred: false,
                }));
            }
        }
    }
}

/// Another posting has an explicit amount of the opposite quantity in this
/// commodity, in another account, or unpriced in the same account.
fn transfer_from_counterpart(
    postings: &[(String, Vec<Amount>)],
    _at: usize,
    account: &str,
    amount: &Amount,
) -> bool {
    postings.iter().any(|(other, amounts)| {
        amounts.iter().any(|q| {
            q.commodity == amount.commodity
                && amount.quantity.neg().is_ok_and(|neg| q.quantity == neg)
                && (other != account || q.cost.is_none())
        })
    })
}

/// The entry's unpriced amounts in `commodity` sum to matching non-zero
/// outflow and inflow totals, with an outflow in another account.
fn transfer_group_shape(
    postings: &[(String, Vec<Amount>)],
    account: &str,
    commodity: &Commodity,
) -> bool {
    let mut negative = Dec::zero();
    let mut positive = Dec::zero();
    let mut elsewhere = false;
    for (other, amounts) in postings {
        for q in amounts
            .iter()
            .filter(|q| &q.commodity == commodity && q.cost.is_none())
        {
            if q.quantity.mantissa < 0 {
                negative = negative.sub(q.quantity).unwrap_or(negative);
                elsewhere |= other != account;
            } else if q.quantity.mantissa > 0 {
                positive = positive.add(q.quantity).unwrap_or(positive);
            }
        }
    }
    negative.mantissa > 0 && negative == positive && elsewhere
}

/// `journalCheckAcquireBasis`: an acquisition's written basis and price must
/// agree, at the basis' written precision; when they agree only there, the
/// exact price replaces the basis.
fn check_acquire_basis(cfg: &Config, t: &mut WorkTxn) -> Result<()> {
    for work in &mut t.postings {
        if !work.is_real() {
            continue;
        }
        let Some(direction) = cfg.direction(work.account()) else {
            continue;
        };
        for amount in &mut work.posting.amounts {
            let (Some(cost), Some(lot)) = (amount.cost.as_deref(), amount.lot.as_deref()) else {
                continue;
            };
            let Some(basis) = Basis::of_amount(amount).and_then(|b| b.cost) else {
                continue;
            };
            if !direction.is_inflow(amount) {
                continue;
            }
            let transacted = unit_cost(amount.quantity, cost)?;
            if basis.quantity == transacted.quantity {
                continue;
            }
            if transacted.quantity.rounded_even(basis.quantity.places) == basis.quantity {
                let mut basis_lot = lot.clone();
                if let Some(lot_cost) = basis_lot.cost.as_mut() {
                    lot_cost.basis = Amount {
                        style: lot_cost.basis.style.clone(),
                        ..transacted.clone()
                    };
                    lot_cost.basis_literal_style = transacted.style.clone();
                }
                amount.lot = Some(Box::new(basis_lot));
                continue;
            }
            return fail(format!(
                "This acquire posting's cost basis ({}) differs from its transacted cost ({}).\n\
                 Options:\n  - drop {{}} or {{{{}}}} so basis is inferred from the transacted cost\n  \
                 - drop @ or @@ so transacted cost is inferred from the basis\n  - use \
                 {{{{TotalCost}}}} or write the per-unit basis at higher precision\n  - if the \
                 difference is real (gift, NSO, RSU, etc.), fund it via a separate posting",
                show_amount(&basis),
                show_amount(&transacted)
            ));
        }
    }
    Ok(())
}

/// Does this posting look like a lot disposal (or transfer source)?
pub(crate) fn has_dispose_shape(cfg: &Config, account: &str, amounts: &[Amount]) -> bool {
    let direction = cfg.direction_or_long(account);
    amounts.iter().any(|amount| {
        direction.is_outflow(amount)
            && (amount.lot.is_some()
                || (cfg.is_lotful(&amount.commodity) && !cfg.uses_no_lots(account)))
    })
}

/// `transactionTagGainPostings`: in a disposal, the user-written gain
/// postings (a Gain-typed account, or failing that the heuristic) are tagged
/// `gain`, so balancing sets them aside.
pub(crate) fn tag_gain_postings(cfg: &Config, t: &mut WorkTxn) {
    let real: Vec<usize> = (0..t.postings.len())
        .filter(|&at| t.postings[at].is_real())
        .collect();
    if real.iter().any(|&at| t.postings[at].is(LotRole::Gain)) {
        return;
    }
    let disposal = real.iter().any(|&at| {
        let work = &t.postings[at];
        has_dispose_shape(cfg, work.account(), work.amounts())
    });
    if !disposal {
        return;
    }
    let gain_typed = |at: &usize| {
        cfg.account_type(t.postings[*at].account()) == Some(super::config::AcctType::Gain)
    };
    let typed: Vec<usize> = real.iter().copied().filter(gain_typed).collect();
    if !typed.is_empty() {
        for at in typed {
            t.postings[at].role = Some(LotRole::Gain);
        }
        return;
    }
    // With equity conversion postings the whole entry nets to zero, gain
    // included, so an expense (a fee) can't be told from a loss: expense
    // postings are not candidates there.
    let has_cost_postings = t.has_cost_postings();
    let candidate = |at: usize| {
        let work = &t.postings[at];
        let ty = cfg.account_type(work.account());
        work.has_amount()
            && ty.is_none_or(|ty| !(ty.is_asset() || ty.is_liability() || ty.is_equity()))
            && !work
                .amounts()
                .iter()
                .any(|amount| amount.lot.is_some() || cfg.is_lotful(&amount.commodity))
            && !(has_cost_postings && ty == Some(super::config::AcctType::Expense))
    };
    let candidates: Vec<usize> = real.iter().copied().filter(|&at| candidate(at)).collect();
    if candidates.is_empty() || !real.iter().all(|&at| t.postings[at].has_amount()) {
        return;
    }
    let sum_of = |postings: &mut dyn Iterator<Item = usize>| {
        let mut sum = Sum::default();
        for at in postings {
            let work = &t.postings[at];
            for amount in work.amounts() {
                if let Ok(value) = balancing_value(work, amount) {
                    let _ = sum.add(&value);
                }
            }
        }
        sum
    };
    let residual = sum_of(&mut real.iter().copied().filter(|at| !candidates.contains(at)));
    let ok = if has_cost_postings {
        sum_of(&mut real.iter().copied()).is_zero()
    } else {
        residual.is_zero() || priceless_close(cfg, t, &real, &residual)
    };
    if ok {
        for at in candidates {
            t.postings[at].role = Some(LotRole::Gain);
        }
    }
}

/// The residual is one lot commodity net closed and one other commodity net
/// received (an unpriced sale, whose cost the balancer will infer).
fn priceless_close(cfg: &Config, t: &WorkTxn, real: &[usize], residual: &Sum) -> bool {
    let shaped: Vec<usize> = real
        .iter()
        .copied()
        .filter(|&at| {
            let work = &t.postings[at];
            has_dispose_shape(cfg, work.account(), work.amounts())
        })
        .collect();
    let disposed: Vec<&Commodity> = shaped
        .iter()
        .flat_map(|&at| t.postings[at].amounts())
        .map(|amount| &amount.commodity)
        .collect();
    let (lot, other): (Vec<&Amount>, Vec<&Amount>) =
        residual.nonzero().into_iter().partition(|amount| {
            cfg.is_lotful(&amount.commodity) || disposed.contains(&&amount.commodity)
        });
    match (lot.as_slice(), other.as_slice()) {
        ([closed], [other]) => {
            shaped.iter().any(|&at| {
                cfg.direction_or_long(t.postings[at].account())
                    .is_outflow(closed)
            }) && other.quantity.mantissa.signum() == -closed.quantity.mantissa.signum()
        }
        _ => false,
    }
}

/// Infer the entry's amountless legs again, hledger 2's way: first trying
/// the transfer fee split, then as written.
///
/// A balance assignment keeps the amount [`crate::assignments`] computed:
/// hledger balances an entry holding one with that amount in place.
fn rebalance(cfg: &Config, t: &mut WorkTxn) -> Result<()> {
    for work in &mut t.postings {
        if !work.written_has_amount()
            && !work.posting.is_balance_assignment()
            && work.posting.ptype != PostingType::Virtual
        {
            work.posting.amounts.clear();
        }
    }
    if cfg.any_lotful() {
        let mut split = t.clone();
        autosplit_fees(cfg, &mut split);
        if split.postings.len() != t.postings.len() && balance_helper(cfg, &mut split).is_ok() {
            *t = split;
            return Ok(());
        }
    }
    balance_helper(cfg, t)
}

/// `isSetAsideGainPosting`: is this a gain posting balancing leaves out? Not
/// when equity conversion postings stand for a cost: the entry then balances
/// in each commodity with its gain included.
fn set_aside(t: &WorkTxn, w: &Work) -> bool {
    w.is(LotRole::Gain) && !t.has_cost_postings()
}

/// hledger's `postingBalancingAmount`, for one of `w`'s amounts: at
/// transacted cost, unless equity conversion postings represent that cost.
pub(crate) fn balancing_value(w: &Work, amount: &Amount) -> Result<Amount> {
    if w.posting.lot_marks.cost_posting {
        Ok(Amount {
            cost: None,
            commodity_as_written: None,
            ..amount.clone()
        })
    } else {
        transacted_value(amount)
    }
}

/// Infer costs and amounts, then check the entry balances.
fn balance_helper(cfg: &Config, t: &mut WorkTxn) -> Result<()> {
    for group in [PostingType::Regular, PostingType::BalancedVirtual] {
        infer_costs(cfg, t, group)?;
    }
    for group in [PostingType::Regular, PostingType::BalancedVirtual] {
        infer_amounts(cfg, t, group)?;
    }
    for group in [PostingType::Regular, PostingType::BalancedVirtual] {
        check_balanced(cfg, t, group)?;
    }
    Ok(())
}

/// The indices of `group`'s postings that balancing counts.
fn counted(t: &WorkTxn, group: PostingType) -> Vec<usize> {
    (0..t.postings.len())
        .filter(|&at| t.postings[at].posting.ptype == group && !set_aside(t, &t.postings[at]))
        .collect()
}

/// Does a posting amount in `commodity` carry a cost basis?
fn has_lot_posting(t: &WorkTxn, postings: &[usize], commodity: &Commodity) -> bool {
    postings.iter().any(|&at| {
        t.postings[at]
            .amounts()
            .iter()
            .any(|amount| &amount.commodity == commodity && amount.lot.is_some())
    })
}

/// Lot-related, and appearing with both signs.
fn lot_related_both_signs(
    cfg: &Config,
    t: &WorkTxn,
    postings: &[usize],
    commodity: &Commodity,
) -> bool {
    let amounts = || {
        postings
            .iter()
            .flat_map(|&at| t.postings[at].amounts())
            .filter(|amount| &amount.commodity == commodity)
    };
    (has_lot_posting(t, postings, commodity) || cfg.is_lotful(commodity))
        && amounts().any(|amount| amount.quantity.mantissa > 0)
        && amounts().any(|amount| amount.quantity.mantissa < 0)
}

/// `lotMismatchCommodities`: lot-related commodities, both signs, whose
/// residual is not one posting's amount.
pub(crate) fn lot_mismatch(
    cfg: &Config,
    t: &WorkTxn,
    postings: &[usize],
) -> Result<Vec<Commodity>> {
    let sum = raw_sum(t, postings)?;
    let amounts = sum.nonzero();
    let [a, b] = amounts.as_slice() else {
        return Ok(Vec::new());
    };
    if a.cost.is_some()
        || b.cost.is_some()
        || a.quantity.mantissa.signum() == b.quantity.mantissa.signum()
    {
        return Ok(Vec::new());
    }
    Ok([a, b]
        .into_iter()
        .filter(|residual| {
            lot_related_both_signs(cfg, t, postings, &residual.commodity)
                && !postings.iter().any(|&at| {
                    t.postings[at].amounts().iter().any(|x| {
                        x.commodity == residual.commodity && x.quantity == residual.quantity
                    })
                })
        })
        .map(|residual| residual.commodity.clone())
        .collect())
}

/// The postings' amounts summed as written (hledger's `sumPostings`).
fn raw_sum(t: &WorkTxn, postings: &[usize]) -> Result<Sum> {
    let mut sum = Sum::default();
    for &at in postings {
        for amount in t.postings[at].amounts() {
            sum.add(amount)?;
        }
    }
    Ok(sum)
}

/// `costInferrerFor`: two unpriced commodities left over, with opposite
/// signs, get a conversion cost, on the lot side when one side is a lot.
fn infer_costs(cfg: &Config, t: &mut WorkTxn, group: PostingType) -> Result<()> {
    let postings = counted(t, group);
    // An amountless posting's "missing" amount spoils the sum: no costs are
    // inferred until every posting has an amount (verified on 2.0).
    if postings.iter().any(|&at| !t.postings[at].has_amount()) {
        return Ok(());
    }
    let sum = raw_sum(t, &postings)?;
    let residual: Vec<Amount> = sum.nonzero().into_iter().cloned().collect();
    let [a, b] = residual.as_slice() else {
        return Ok(());
    };
    if a.cost.is_some()
        || b.cost.is_some()
        || a.quantity.mantissa.signum() == b.quantity.mantissa.signum()
        || !lot_mismatch(cfg, t, &postings)?.is_empty()
    {
        return Ok(());
    }
    let commodities: Vec<Commodity> = postings
        .iter()
        .flat_map(|&at| t.postings[at].amounts())
        .map(|amount| amount.commodity.clone())
        .collect();
    let prefer =
        |quality: &dyn Fn(&Commodity) -> bool| match (quality(&a.commodity), quality(&b.commodity))
        {
            (true, false) => Some((a.clone(), b.clone())),
            (false, true) => Some((b.clone(), a.clone())),
            _ => None,
        };
    let Some((from, to)) = prefer(&|c| has_lot_posting(t, &postings, c))
        .or_else(|| prefer(&|c| cfg.is_lotful(c)))
        .or_else(|| {
            commodities.iter().find_map(|c| {
                if c == &a.commodity {
                    Some((a.clone(), b.clone()))
                } else if c == &b.commodity {
                    Some((b.clone(), a.clone()))
                } else {
                    None
                }
            })
        })
    else {
        return Ok(());
    };
    let targeted = lot_related_both_signs(cfg, t, &postings, &from.commodity)
        && postings
            .iter()
            .filter(|&&at| match t.postings[at].amounts() {
                [single] => single.commodity == from.commodity && single.quantity == from.quantity,
                _ => false,
            })
            .count()
            == 1;
    let from_count = commodities.iter().filter(|c| **c == from.commodity).count();
    // A total cost is stored as its magnitude (the model's convention; the
    // amount's sign applies, as hledger's `TotalCost (negate toamount)` has
    // it).
    let negated_to = Amount {
        quantity: to.quantity.abs()?,
        cost: None,
        lot: None,
        ..to.clone()
    };
    let price = if targeted || from_count == 1 {
        Cost {
            kind: CostKind::Total,
            amount: negated_to,
            inferred: false,
        }
    } else {
        let (unit, exact) = div(to.quantity, from.quantity)?;
        let unit = unit.neg()?;
        let precision = from
            .style
            .precision
            .saturating_add(to.style.precision)
            .max(2);
        let full = if exact {
            unit.normalized().places
        } else {
            super::work::MAX_DISPLAY_PRECISION
        };
        Cost {
            kind: CostKind::Unit,
            amount: Amount {
                quantity: unit,
                style: AmountStyle {
                    precision: precision.max(full),
                    ..to.style.clone()
                },
                cost: None,
                lot: None,
                ..to.clone()
            },
            inferred: false,
        }
    };
    for &at in &postings {
        let work = &mut t.postings[at];
        if let [single] = work.posting.amounts.as_mut_slice()
            && single.commodity == from.commodity
            && (!targeted || single.quantity == from.quantity)
        {
            single.cost = Some(Box::new(price.clone()));
        }
    }
    Ok(())
}

/// `transactionInferBalancingAmount`: the one amountless posting of the
/// group takes the negated sum of the others at transacted cost.
fn infer_amounts(cfg: &Config, t: &mut WorkTxn, group: PostingType) -> Result<()> {
    let postings = counted(t, group);
    let amountless: Vec<usize> = postings
        .iter()
        .copied()
        .filter(|&at| !t.postings[at].has_amount())
        .collect();
    match amountless.as_slice() {
        [] => Ok(()),
        [at] => {
            let mut sum = Sum::default();
            for &other in postings.iter().filter(|&&other| other != *at) {
                for amount in t.postings[other].amounts() {
                    sum.add(&balancing_value(&t.postings[other], amount)?)?;
                }
            }
            let all = sum.all();
            let any_nonzero = all.iter().any(|amount| !amount.quantity.is_zero());
            let inferred: Vec<Amount> = all
                .into_iter()
                .filter(|amount| !any_nonzero || !amount.quantity.is_zero())
                .map(|amount| {
                    let style = cfg.style(&amount.commodity).map_or_else(
                        || amount.style.clone(),
                        |canonical| AmountStyle {
                            precision: amount.style.precision,
                            ..canonical.clone()
                        },
                    );
                    Ok(Amount {
                        quantity: amount.quantity.neg()?,
                        style,
                        ..amount.clone()
                    })
                })
                .collect::<Result<_>>()?;
            t.postings[*at].posting.amounts = inferred;
            Ok(())
        }
        _ => fail(
            "This transaction is unbalanced.\nThere can't be more than one real posting with no \
             amount.\n(Remember to put two or more spaces between account and amount.)",
        ),
    }
}

/// `transactionCheckBalanced`, for one group.
fn check_balanced(cfg: &Config, t: &WorkTxn, group: PostingType) -> Result<()> {
    let postings = counted(t, group);
    let mut sum = Sum::default();
    for &at in &postings {
        for amount in t.postings[at].amounts() {
            let value = balancing_value(&t.postings[at], amount)?;
            sum.add(&Amount { lot: None, ..value })?;
        }
    }
    let unbalanced: Vec<&Amount> = sum
        .nonzero()
        .into_iter()
        .filter(|amount| {
            !looks_zero(
                amount.quantity,
                local_precision(t, &amount.commodity, amount),
            )
        })
        .collect();
    if unbalanced.is_empty() {
        return Ok(());
    }
    let which = if group == PostingType::Regular {
        "real"
    } else {
        "balanced virtual"
    };
    let shown: Vec<String> = unbalanced
        .iter()
        .map(|amount| {
            show_amount(&Amount {
                style: AmountStyle {
                    precision: local_precision(t, &amount.commodity, amount),
                    ..amount.style.clone()
                },
                ..(*amount).clone()
            })
        })
        .collect();
    let gain_note = if t.postings.iter().any(|w| set_aside(t, w)) {
        "  (excluding gain postings)"
    } else {
        ""
    };
    let commodities: std::collections::BTreeSet<&Commodity> = t
        .postings
        .iter()
        .flat_map(|w| w.amounts())
        .map(|amount| &amount.commodity)
        .collect();
    let multi = if commodities.len() > 1 {
        "multi-commodity "
    } else {
        ""
    };
    let mismatch = lot_mismatch(cfg, t, &postings)?;
    let note = if mismatch.is_empty() {
        String::new()
    } else {
        format!(
            "\nNote, {} is a lot-tracked commodity being transferred between accounts,\nso no \
             balancing conversion cost was inferred; its quantities are expected\nto add up. If \
             the difference is a fee, you can either\n- record the fee expense in the \
             lot-tracked commodity, with posting(s)\n  adding up to the missing quantity\n- or \
             split the sending posting into a transfer part and fee part(s)\n  matching the fee \
             expense(s).",
            mismatch
                .iter()
                .map(|c| c.0.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        )
    };
    Err(LotError(format!(
        "This {multi}transaction is unbalanced.\nThe {which} postings' sum should be 0 but is {}{gain_note}{note}",
        shown.join(", ")
    )))
}

/// The entry's precision for a commodity: the most decimal places its
/// posting amounts use (costs not counted), else the residual's own.
fn local_precision(t: &WorkTxn, commodity: &Commodity, residual: &Amount) -> u32 {
    t.postings
        .iter()
        .flat_map(|w| &w.written)
        .filter(|amount| &amount.commodity == commodity)
        .map(|amount| amount.style.precision)
        .max()
        .unwrap_or(residual.style.precision)
}

/// hledger's `amountLooksZero` at `precision`.
pub(crate) fn looks_zero(residual: Dec, precision: u32) -> bool {
    let Some(extra) = residual.places.checked_sub(precision + 1) else {
        return residual.mantissa == 0;
    };
    i128::checked_pow(10, extra)
        .and_then(|scale| scale.checked_mul(5))
        .is_none_or(|threshold| residual.mantissa.unsigned_abs() <= threshold.unsigned_abs())
}
