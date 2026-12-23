//! hledger's `--infer-equity` (`journalInferEquityFromCosts`, Journal.hs):
//! every cost gets a pair of equity conversion postings, so an entry that
//! exchanges one commodity for another sums to zero in each.
//!
//! Checked on hledger 2.0.99, 2026-12-20 (`print --infer-equity -O json`):
//!
//! - **Which postings.** One with a cost, unless equity conversion postings
//!   written in the entry already stand for it (a cost posting): then it is
//!   left alone. It becomes a cost posting itself.
//! - **The pair.** Right after the posting, one pair per commodity and
//!   cost commodity, in the order its amounts name them: the amount removed
//!   (`€-100`) and what it cost (`$135.00`), in `CONVERSION:€-$`, the two
//!   symbols sorted. The cost is the cost basis where lot tracking knows it
//!   (a disposal converts at what its units cost, the gain posting keeping
//!   the rest), else the transacted cost. A posting split across several
//!   lots gets one pair, its lots' parts summed.
//! - **The account.** The first account declared `type: V`, else the first
//!   by name of type Conversion, else `equity:conversion`.
//! - **Rounding.** Each amount is rounded to its commodity's precision in
//!   the entry's written amounts (`9.216 FUND @ Rs1801.215277778` beside
//!   `Rs-16600.00` converts `Rs16600.00`), half to even.
//! - **Not with `-B`.** hledger drops the flag then.
//!
//! hledger runs this after lot tracking and the balance assertion checks.

use std::collections::BTreeMap;
use std::sync::Arc;

use crate::lots::config::AcctType;
use crate::model::{
    Amount, AmountStyle, Commodity, CostKind, Generated, Journal, LotMarks, Posting, PostingType,
    Transaction,
};
use crate::report_options::{CostMode, ReportOptions};

use super::CommandError;

/// hledger's conversion account when no account has type Conversion.
const CONVERSION: &str = "equity:conversion";

/// `journal` with `--infer-equity`'s conversion postings, when the flag is
/// given and `-B` is not.
///
/// # Errors
/// [`CommandError::Invalid`] on decimal overflow.
pub(super) fn add_conversion_postings(
    journal: &mut Journal,
    options: &ReportOptions,
) -> Result<(), CommandError> {
    if !options.infer_equity || options.cost == Some(CostMode::Cost) {
        return Ok(());
    }
    let types = super::load::account_types(journal);
    let base = super::load::account_for_type(journal, &types, AcctType::Conversion, CONVERSION);
    for txn in &mut journal.transactions {
        txn.postings = with_conversion_postings(txn, &base)?;
    }
    Ok(())
}

/// `transactionInferEquityPostings`: `txn`'s postings, each costful one
/// tagged and followed by its conversion pairs.
fn with_conversion_postings(txn: &Transaction, base: &str) -> Result<Vec<Posting>, CommandError> {
    let styles = local_styles(txn);
    let mut out = Vec::with_capacity(txn.postings.len());
    for posting in &txn.postings {
        let costful: Vec<&Amount> = if posting.lot_marks.cost_posting {
            Vec::new()
        } else {
            posting
                .amounts_at_cost()
                .filter(|amount| amount.cost.is_some())
                .collect()
        };
        if costful.is_empty() {
            out.push(posting.clone());
            continue;
        }
        let mut tagged = posting.clone();
        tagged.lot_marks.cost_posting = true;
        out.push(tagged);
        let mut pairs: Vec<(&Commodity, &Commodity)> = Vec::new();
        for amount in &costful {
            let pair = (&amount.commodity, cost_commodity(amount));
            if !pairs.contains(&pair) {
                pairs.push(pair);
            }
        }
        for pair in pairs {
            let these: Vec<&Amount> = costful
                .iter()
                .copied()
                .filter(|amount| (&amount.commodity, cost_commodity(amount)) == pair)
                .collect();
            let account = pair_account(base, pair);
            let removed = sum(these.iter().map(|amount| {
                Ok(Amount {
                    cost: None,
                    lot: None,
                    ..(*amount).clone()
                })
            }))?;
            let removed = Amount {
                quantity: removed.quantity.neg().map_err(overflow)?,
                ..removed
            };
            let paid = sum(these.iter().map(|amount| cost_basis(amount)))?;
            for amount in [removed, paid] {
                out.push(conversion_posting(
                    posting,
                    &account,
                    round(amount, &styles),
                ));
            }
        }
    }
    Ok(out)
}

/// The commodity of an amount's transacted cost (`commodity (amountCost a)`).
fn cost_commodity(amount: &Amount) -> &Commodity {
    amount
        .cost
        .as_deref()
        .map_or(&amount.commodity, |cost| &cost.amount.commodity)
}

/// `BASE:A-B`, the pair's two symbols (inner spaces collapsed) sorted.
fn pair_account(base: &str, (a, b): (&Commodity, &Commodity)) -> String {
    let squeeze = |c: &Commodity| c.0.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut names = [squeeze(a), squeeze(b)];
    names.sort();
    format!("{base}:{}-{}", names[0], names[1])
}

/// `amountCostBasis`: the units at their lot basis when lot tracking knows
/// it, else at their transacted cost, in the price's style.
fn cost_basis(amount: &Amount) -> Result<Amount, CommandError> {
    let (commodity, quantity) = amount.at_cost_basis().map_err(overflow)?;
    let (price, kind) = match (amount.lot_cost(), amount.cost.as_deref()) {
        (Some(lot), _) => (&lot.basis, CostKind::Unit),
        (None, Some(cost)) => (&cost.amount, cost.kind),
        (None, None) => (amount, CostKind::Unit),
    };
    let mut style = price.style.clone();
    if amount.lot_cost().is_none() && kind == CostKind::Unit {
        style.precision = price.product_precision(quantity);
    }
    Ok(Amount {
        commodity: commodity.clone(),
        quantity,
        style,
        cost: None,
        lot: None,
        ..price.clone()
    })
}

/// The amounts summed (all in one commodity), in the first one's style at
/// the largest precision among them.
fn sum(
    amounts: impl Iterator<Item = Result<Amount, CommandError>>,
) -> Result<Amount, CommandError> {
    let mut total: Option<Amount> = None;
    for amount in amounts {
        let amount = amount?;
        total = Some(match total {
            None => amount,
            Some(mut so_far) => {
                so_far.quantity = so_far.quantity.add(amount.quantity).map_err(overflow)?;
                so_far.style.precision = so_far.style.precision.max(amount.style.precision);
                so_far
            }
        });
    }
    total.ok_or_else(|| CommandError::Invalid("a conversion pair with no amounts".to_string()))
}

/// `transactionCommodityStyles`: each commodity's style in the entry's
/// written posting amounts (costs aside), at the largest precision.
fn local_styles(txn: &Transaction) -> BTreeMap<Commodity, AmountStyle> {
    let mut styles: BTreeMap<Commodity, AmountStyle> = BTreeMap::new();
    let written = txn
        .postings
        .iter()
        .filter(|posting| posting.generated.is_none() && !posting.elided)
        .flat_map(|posting| &posting.amounts);
    for amount in written {
        styles
            .entry(amount.commodity.clone())
            .and_modify(|style| style.precision = style.precision.max(amount.style.precision))
            .or_insert_with(|| amount.style.clone());
    }
    styles
}

/// `amount` rounded (half to even) to its commodity's precision in the
/// entry, and in that style; as it is when the entry writes none.
fn round(amount: Amount, styles: &BTreeMap<Commodity, AmountStyle>) -> Amount {
    match styles.get(&amount.commodity) {
        Some(style) => Amount {
            quantity: amount.quantity.rounded_even(style.precision),
            style: style.clone(),
            ..amount
        },
        None => amount,
    }
}

/// A generated conversion posting beside `costful`, on its dates and status.
fn conversion_posting(costful: &Posting, account: &str, amount: Amount) -> Posting {
    Posting {
        status: costful.status,
        ptype: PostingType::Regular,
        account: crate::model::AccountName(account.to_string()),
        account_as_written: None,
        amounts: vec![amount],
        balance_assertion: None,
        date: costful.date.clone(),
        date2: costful.date2.clone(),
        comment: String::new(),
        tags: Vec::new(),
        generated: Some(Arc::new(Generated::Conversion)),
        elided: false,
        lot: None,
        lot_marks: LotMarks {
            conversion_posting: true,
            ..LotMarks::default()
        },
    }
}

fn overflow(error: crate::decimal::DecError) -> CommandError {
    CommandError::Invalid(format!("--infer-equity: {error}"))
}
