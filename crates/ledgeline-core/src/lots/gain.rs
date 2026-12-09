//! Realised gains: hledger 2.0's `journalAddOrCheckGainPostings`. A priced
//! disposal with no gain posting gets one (generated, to the Gain account); a
//! written gain amount is checked against the calculated gain at the entry's
//! precision, then made exact; one amountless gain posting is filled in.

use super::config::{AcctType, Config};
use super::work::{Result, Work, WorkTxn, fail, show_amount, transacted_value};
use crate::decimal::Dec;
use crate::model::{
    AccountName, Amount, AmountStyle, Commodity, LotRole, Posting, PostingType, Status,
};
use std::collections::BTreeMap;

/// The disposal gain, as amounts by commodity (`postingDisposalGain` summed).
fn disposal_gain(t: &WorkTxn) -> Result<BTreeMap<Commodity, Amount>> {
    let mut gain: BTreeMap<Commodity, Amount> = BTreeMap::new();
    for w in &t.postings {
        if w.is(LotRole::Acquire) || !w.has_amount() {
            continue;
        }
        for amount in w.amounts() {
            let (Some(basis), Some(_)) = (amount.lot_cost(), amount.cost.as_deref()) else {
                continue;
            };
            let basis_cost = super::work::Basis::of_amount(amount)
                .and_then(|b| b.cost)
                .unwrap_or_else(|| basis.basis.clone());
            let basis_value = amount.quantity.mul(basis_cost.quantity)?;
            let transacted = transacted_value(amount)?;
            if transacted.commodity != basis_cost.commodity {
                add(&mut gain, &basis_cost, basis_value)?;
                add(&mut gain, &transacted, transacted.quantity.neg()?)?;
            } else {
                add(
                    &mut gain,
                    &basis_cost,
                    basis_value.sub(transacted.quantity)?,
                )?;
            }
        }
    }
    Ok(gain)
}

fn add(sum: &mut BTreeMap<Commodity, Amount>, like: &Amount, quantity: Dec) -> Result<()> {
    match sum.get_mut(&like.commodity) {
        Some(have) => have.quantity = have.quantity.add(quantity)?,
        None => {
            sum.insert(
                like.commodity.clone(),
                Amount {
                    quantity,
                    cost: None,
                    lot: None,
                    commodity_as_written: None,
                    ..like.clone()
                },
            );
        }
    }
    Ok(())
}

/// The entry's precision for each commodity: the most places its explicit
/// postings' amounts use.
fn local_precisions(t: &WorkTxn) -> BTreeMap<Commodity, u32> {
    let mut places = BTreeMap::new();
    for w in t
        .postings
        .iter()
        .filter(|w| w.written_has_amount() || w.posting.balance_assertion.is_some())
    {
        for amount in w.amounts() {
            let entry = places.entry(amount.commodity.clone()).or_insert(0);
            *entry = (*entry).max(amount.style.precision);
        }
    }
    places
}

/// `setLocalGainPrecision`: the entry's precision for the commodity when it
/// is at least one, else two places for a non-integer, else none.
fn local_style(precisions: &BTreeMap<Commodity, u32>, amount: &Amount) -> Amount {
    let precision = match precisions.get(&amount.commodity) {
        Some(&n) if n >= 1 => n,
        _ => {
            let two = amount.quantity.rounded_even(2);
            if two.rounded_even(0) == two { 0 } else { 2 }
        }
    };
    Amount {
        style: AmountStyle {
            precision,
            ..amount.style.clone()
        },
        ..amount.clone()
    }
}

fn negated(amounts: &BTreeMap<Commodity, Amount>) -> Result<Vec<Amount>> {
    amounts
        .values()
        .map(|amount| {
            Ok(Amount {
                quantity: amount.quantity.neg()?,
                ..amount.clone()
            })
        })
        .collect()
}

/// Add or check the entry's gain posting(s).
pub(crate) fn add_or_check(cfg: &Config, t: &mut WorkTxn) -> Result<()> {
    let gain_typed =
        |w: &Work| w.is_real() && cfg.account_type(w.account()) == Some(AcctType::Gain);
    let is_gain = |w: &Work| w.is_real() && (w.is(LotRole::Gain) || gain_typed(w));
    if t.postings.iter().any(|w| w.is(LotRole::Gain)) {
        let amountless: Vec<usize> = (0..t.postings.len())
            .filter(|&at| is_gain(&t.postings[at]) && !t.postings[at].has_amount())
            .collect();
        return match amountless.as_slice() {
            [] => check(t, &is_gain),
            [at] => fill(t, *at, &is_gain),
            _ => fail(
                "This disposal has more than one amountless gain posting.\nAt most one gain \
                 posting can have its amount inferred.",
            ),
        };
    }
    let priced_dispose = t
        .postings
        .iter()
        .any(|w| w.is(LotRole::Dispose) && w.amounts().iter().any(|a| a.cost.is_some()));
    if !priced_dispose {
        return Ok(());
    }
    if t.postings
        .iter()
        .any(|w| gain_typed(w) && !w.written_has_amount())
    {
        return fail(
            "This disposal has an amountless gain posting, which can't be inferred here.\nWrite the \
             amount explicitly, or omit the posting entirely\n(hledger will then infer the \
             realised gain from the cost basis).",
        );
    }
    if t.postings.iter().any(&gain_typed) {
        return check(t, &is_gain);
    }
    let gain = disposal_gain(t)?;
    if gain.values().all(|amount| amount.quantity.is_zero()) {
        return Ok(());
    }
    let precisions = local_precisions(t);
    let amounts: Vec<Amount> = negated(&gain)?
        .iter()
        .map(|amount| local_style(&precisions, amount))
        .collect();
    let mut posting = Work::new(
        &Posting {
            status: Status::Unmarked,
            ptype: PostingType::Regular,
            account: AccountName::from(cfg.gain_account.clone()),
            account_as_written: None,
            amounts,
            balance_assertion: None,
            date: None,
            date2: None,
            comment: String::new(),
            tags: Vec::new(),
            generated: None,
            elided: false,
            lot: None,
        },
        t.postings.len(),
    );
    posting.role = Some(LotRole::Gain);
    posting.generated = true;
    posting.written = Vec::new();
    t.postings.push(posting);
    Ok(())
}

/// Fill the one amountless gain posting with the gain less the written ones.
fn fill(t: &mut WorkTxn, at: usize, is_gain: &dyn Fn(&Work) -> bool) -> Result<()> {
    let mut sum = disposal_gain(t)?;
    for w in t.postings.iter().filter(|w| is_gain(w) && w.has_amount()) {
        for amount in w.amounts() {
            add(&mut sum, amount, amount.quantity)?;
        }
    }
    let precisions = local_precisions(t);
    t.postings[at].posting.amounts = negated(&sum)?
        .iter()
        .filter(|amount| !amount.quantity.is_zero() || sum.len() == 1)
        .map(|amount| local_style(&precisions, amount))
        .collect();
    Ok(())
}

/// Check the written gain against the calculated one; within the entry's
/// precision, make it exact.
fn check(t: &mut WorkTxn, is_gain: &dyn Fn(&Work) -> bool) -> Result<()> {
    let gain = disposal_gain(t)?;
    let mut diff = gain.clone();
    let mut written: BTreeMap<Commodity, Amount> = BTreeMap::new();
    for w in t.postings.iter().filter(|w| is_gain(w)) {
        for amount in w.amounts() {
            add(&mut diff, amount, amount.quantity)?;
            add(&mut written, amount, amount.quantity)?;
        }
    }
    let precisions = local_precisions(t);
    let looks_zero = diff.values().all(|amount| {
        let styled = local_style(&precisions, amount);
        super::balance::looks_zero(amount.quantity, styled.style.precision)
    });
    if !looks_zero {
        let show = |amounts: Vec<Amount>| {
            if amounts.is_empty() {
                "0".to_string()
            } else {
                amounts
                    .iter()
                    .map(|amount| show_amount(&local_style(&precisions, amount)))
                    .collect::<Vec<_>>()
                    .join(", ")
            }
        };
        return fail(format!(
            "This disposal's realised gain amount is wrong.\n  written:    {}\n  calculated: {}",
            show(written.into_values().collect()),
            show(negated(&gain)?)
        ));
    }
    for (commodity, amount) in diff {
        if amount.quantity.is_zero() {
            continue;
        }
        let target = t
            .postings
            .iter()
            .rposition(|w| is_gain(w) && w.amounts().iter().any(|a| a.commodity == commodity))
            .or_else(|| t.postings.iter().rposition(is_gain));
        if let Some(at) = target {
            let posting = &mut t.postings[at].posting;
            match posting
                .amounts
                .iter_mut()
                .find(|a| a.commodity == commodity)
            {
                Some(have) => have.quantity = have.quantity.sub(amount.quantity)?,
                None => posting.amounts.push(Amount {
                    quantity: amount.quantity.neg()?,
                    ..amount.clone()
                }),
            }
        }
    }
    Ok(())
}
