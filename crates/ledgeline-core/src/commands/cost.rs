//! Reports at cost: `-B`/`--cost`/`--value=cost` and `--value=transacted`,
//! a posting converted as hledger 2.0.99 converts it (`postingToCostWith`).
//!
//! Checked on hledger 2.0.99, 2026-12-20:
//!
//! - **After the query.** A report selects postings, and `cur:`/`amt:` keep
//!   their amounts, by what was written ([`kept_at_cost`] converts what
//!   they keep). Except with `-B`, a lot posting split across several lots
//!   (a sale from two lots): hledger converts its parts on reading, before
//!   merging them would lose their bases (`journalPrepareLotDetail`), so
//!   every query sees its cost ([`convert_split_postings`]). `cur:AAPL`
//!   leaves out such a sale of AAPL, and `cur:$` selects it.
//! - **What an amount costs.** `-B` takes its lot basis when it has one,
//!   else its transacted cost (`@`/`@@`), else leaves it
//!   ([`Amount::at_cost_basis`]); `--value=transacted` takes the transacted
//!   cost, a lot basis standing in where none is written
//!   ([`Amount::at_cost`]). Selling `-11 AAPL {} @ $60.5` from lots bought
//!   at $50 and $166.67 is `$-666.67` with `-B` (each lot's part at its
//!   basis, [`Posting::amounts_at_cost`]), `$-665.50` with
//!   `--value=transacted`.
//! - **Equity conversion postings** with no cost of their own are left out:
//!   the posting they stand for now carries its cost in the cost commodity.
//! - **Precision.** A converted amount has its cost's style and precision (a
//!   basis derived from a `{{total}}` shows eight places), which decides
//!   when a sum looks zero and how `print` writes it. Amounts of one
//!   commodity merge, at the larger precision.

use crate::model::{Amount, Journal, Posting};
use crate::report_options::{CostMode, ReportOptions};

use super::CommandError;
use super::balance::amounts::overflow;

/// With `-B` (and no `--lots`), each lot posting of `journal` split across
/// several lots given its amounts at cost, each lot's part at its basis.
pub(super) fn convert_split_postings(
    journal: &mut Journal,
    options: &ReportOptions,
) -> Result<(), CommandError> {
    if options.cost != Some(CostMode::Cost) || options.lots {
        return Ok(());
    }
    let split = journal
        .transactions
        .iter_mut()
        .flat_map(|txn| txn.postings.iter_mut())
        .filter(|posting| {
            posting
                .lot
                .as_deref()
                .is_some_and(|lot| lot.fragments.len() > 1)
        });
    for posting in split {
        let converted = posting
            .amounts_at_cost()
            .map(|amount| converted(amount, CostMode::Cost))
            .collect::<Result<Vec<_>, _>>()?;
        posting.amounts = merged(converted)?;
    }
    Ok(())
}

/// The amounts of `posting` a report at cost adds, one per commodity: those
/// `keeps` accepts (every one, amountless included, when there is no
/// `keeps`), at cost. `None` when `keeps` accepts none, or a report at cost
/// leaves `posting` out.
pub(super) fn kept_at_cost(
    posting: &Posting,
    mode: CostMode,
    keeps: Option<&dyn Fn(&Amount) -> bool>,
) -> Result<Option<Vec<Amount>>, CommandError> {
    let kept: Vec<&Amount> = posting
        .amounts
        .iter()
        .filter(|amount| keeps.is_none_or(|keeps| keeps(amount)))
        .collect();
    if keeps.is_some() && kept.is_empty() {
        return Ok(None);
    }
    if posting.lot_marks.conversion_posting && kept.iter().all(|amount| amount.cost.is_none()) {
        return Ok(None);
    }
    let converted = kept
        .into_iter()
        .map(|amount| converted(amount, mode))
        .collect::<Result<Vec<_>, _>>()?;
    merged(converted).map(Some)
}

/// `amount` at cost: in its cost's commodity and style, with no cost or
/// lot left; unchanged when it has no cost.
fn converted(amount: &Amount, mode: CostMode) -> Result<Amount, CommandError> {
    let lot = amount.lot_cost();
    let style = match (mode, lot, amount.cost.as_deref()) {
        (CostMode::Cost, Some(lot), _) | (CostMode::Transacted, Some(lot), None) => {
            &lot.basis.style
        }
        (_, _, Some(cost)) => &cost.amount.style,
        (_, None, None) => return Ok(amount.clone()),
    };
    let (commodity, quantity) = match mode {
        CostMode::Cost => amount.at_cost_basis(),
        CostMode::Transacted => amount.at_cost(),
    }
    .map_err(overflow)?;
    Ok(Amount {
        commodity: commodity.clone(),
        quantity,
        style: style.clone(),
        cost: None,
        lot: None,
        commodity_as_written: None,
    })
}

/// `amounts` with those of one commodity (and no cost) added together, in
/// first-seen order, at their largest precision.
pub(super) fn merged(amounts: Vec<Amount>) -> Result<Vec<Amount>, CommandError> {
    let mut out: Vec<Amount> = Vec::with_capacity(amounts.len());
    for amount in amounts {
        let same = out.iter_mut().find(|seen| {
            seen.commodity == amount.commodity && seen.cost.is_none() && amount.cost.is_none()
        });
        match same {
            Some(seen) => {
                seen.quantity = seen.quantity.add(amount.quantity).map_err(overflow)?;
                seen.style.precision = seen.style.precision.max(amount.style.precision);
            }
            None => out.push(amount),
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests;
