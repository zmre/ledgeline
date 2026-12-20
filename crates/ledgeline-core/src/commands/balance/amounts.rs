//! A balance report's cell arithmetic, as hledger 2.0.99 does it.
//!
//! A cell is a [`MixedAmount`]: quantities by commodity. hledger keeps an
//! amount's transacted cost apart in its sums, but strips costs before it
//! tests a row for zero or sorts by amount, and Reporter's table adds a
//! commodity's amounts together, so costs are left out here altogether.

use std::cmp::Ordering;
use std::collections::HashMap;

use crate::Dec;
use crate::hledger::json;
use crate::model::{AmountStyle, Commodity, CommoditySide, Journal};
use crate::reports::mixed_amount::MixedAmount;

use super::super::CommandError;

/// hledger's JSON writes a quantity with at most this many decimal places,
/// rounding half to even (an average of `0.0000000001` over two columns is
/// `0`, and of `0.0000000003` is `0.0000000002`; checked on 2.0.99,
/// 2026-12-19). A quotient that ends sooner is written as it is.
const JSON_PLACES: u32 = 10;

/// `-%` divides by this and multiplies by a hundred.
const PERCENT: &str = "%";

/// hledger's refusal when `-%` meets more than one commodity.
const PERCENT_COMMODITIES: &str = "Cannot calculate percentages if accounts have different \
     commodities (Hint: Try --cost, -V or similar flags.)";

/// What an amount can't be computed exactly in: a sum past this engine's
/// decimals (hledger's are unbounded).
fn overflow(_: crate::DecError) -> CommandError {
    CommandError::Unsupported("amounts too large to add exactly".to_string())
}

/// Each commodity's display style, as the journal settled it: the style of
/// its amounts (every amount of a commodity carries the same one).
pub(super) struct Styles(HashMap<String, AmountStyle>);

impl Styles {
    /// The styles of `journal`'s posting amounts, then of its `commodity`
    /// directives for a commodity no posting uses.
    pub(super) fn of(journal: &Journal) -> Self {
        let mut styles = HashMap::new();
        let amounts = journal
            .transactions
            .iter()
            .flat_map(|txn| &txn.postings)
            .flat_map(|posting| &posting.amounts);
        for amount in amounts {
            styles
                .entry(amount.commodity.0.clone())
                .or_insert_with(|| amount.style.clone());
        }
        for (commodity, style) in &journal.commodity_styles {
            styles
                .entry(commodity.0.clone())
                .or_insert_with(|| style.clone());
        }
        Self(styles)
    }

    fn get(&self, commodity: &str) -> Option<AmountStyle> {
        if commodity == PERCENT && !self.0.contains_key(PERCENT) {
            // hledger's `per`: one decimal place, after the number, spaced.
            return Some(AmountStyle {
                side: CommoditySide::Right,
                spaced: true,
                decimal_mark: None,
                digit_groups: None,
                precision: 1,
            });
        }
        self.0.get(commodity).cloned()
    }

    /// Whether `amount` shows as zero at its commodities' display
    /// precisions (hledger's `mixedAmountLooksZero`): a quantity with more
    /// decimal places than its commodity shows looks zero when it is at
    /// most half a displayed unit (`$0.005` at two places does).
    pub(super) fn looks_zero(&self, amount: &MixedAmount) -> bool {
        amount.iter().all(|(commodity, quantity)| {
            let shown = self
                .0
                .get(&commodity.0)
                .map_or(quantity.places, |style| style.precision);
            if quantity.places <= shown {
                return quantity.mantissa == 0;
            }
            10_i128
                .checked_pow(quantity.places - shown - 1)
                .and_then(|unit| unit.checked_mul(5))
                .is_none_or(|half| quantity.mantissa.unsigned_abs() <= half.unsigned_abs())
        })
    }

    /// `amount` in the shape of hledger's JSON, each commodity in its style.
    pub(super) fn json(&self, amount: &MixedAmount) -> json::MixedAmount {
        amount
            .iter()
            .map(|(commodity, quantity)| json::Amount {
                commodity: commodity.0.clone(),
                quantity: *quantity,
                style: self.get(&commodity.0),
                cost: None,
            })
            .collect()
    }
}

/// `other` added into `sum`, commodity by commodity. A commodity that sums
/// to zero stays, as in hledger's sums.
pub(super) fn add(sum: &mut MixedAmount, other: &MixedAmount) -> Result<(), CommandError> {
    other
        .iter()
        .try_for_each(|(commodity, quantity)| sum.accumulate(commodity, *quantity))
        .map_err(overflow)
}

/// `amount` negated.
pub(super) fn negate(amount: &MixedAmount) -> Result<MixedAmount, CommandError> {
    amount.ma_neg().map_err(overflow)
}

/// The sum of `cells`.
pub(super) fn sum<'a>(
    cells: impl IntoIterator<Item = &'a MixedAmount>,
) -> Result<MixedAmount, CommandError> {
    cells
        .into_iter()
        .try_fold(MixedAmount::new(), |mut total, cell| {
            add(&mut total, cell)?;
            Ok(total)
        })
}

/// hledger's order on amounts (`maCompare`): commodity by commodity in
/// symbol order, a missing one as zero, the first that differs deciding.
pub(super) fn compare(a: &MixedAmount, b: &MixedAmount) -> Ordering {
    let mut commodities: Vec<&Commodity> = a.iter().map(|(c, _)| c).collect();
    commodities.extend(b.iter().map(|(c, _)| c));
    commodities.sort();
    commodities.dedup();
    commodities
        .into_iter()
        .map(|commodity| {
            let quantity = |amount: &MixedAmount| amount.get(commodity).unwrap_or(Dec::zero());
            quantity(a).cmp(&quantity(b))
        })
        .find(|ordering| ordering.is_ne())
        .unwrap_or(Ordering::Equal)
}

/// `amount` divided by `count`, as hledger writes an average (unchanged
/// when there is nothing to divide by).
pub(super) fn divide(amount: &MixedAmount, count: usize) -> Result<MixedAmount, CommandError> {
    let Ok(divisor) = i128::try_from(count) else {
        return Err(CommandError::Unsupported(
            "a report with too many columns".to_string(),
        ));
    };
    if divisor == 0 {
        return Ok(amount.clone());
    }
    let mut quotient = MixedAmount::new();
    for (commodity, quantity) in amount.iter() {
        let (value, _) = quantity
            .div(Dec::new(divisor, 0), JSON_PLACES)
            .map_err(overflow)?;
        quotient.accumulate(commodity, value).map_err(overflow)?;
    }
    Ok(quotient)
}

/// `amount` as a percentage of `whole` (hledger's `perdivide`): the sign of
/// `amount`, the size of `whole`, in the `%` commodity; zero when either is
/// zero. Each must hold at most one commodity that isn't exactly zero, the
/// same one, or hledger refuses the report.
pub(super) fn percent(
    amount: &MixedAmount,
    whole: &MixedAmount,
) -> Result<MixedAmount, CommandError> {
    let value = match (single_commodity(amount)?, single_commodity(whole)?) {
        (Some((a, _)), Some((b, _))) if a != b => {
            return Err(CommandError::Invalid(PERCENT_COMMODITIES.to_string()));
        }
        (Some((_, part)), Some((_, of))) => {
            let hundredfold = part.mul(Dec::new(100, 0)).map_err(overflow)?;
            let (value, _) = hundredfold
                .div(of.abs().map_err(overflow)?, JSON_PLACES)
                .map_err(overflow)?;
            value
        }
        _ => Dec::zero(),
    };
    let mut cell = MixedAmount::new();
    cell.accumulate(&Commodity(PERCENT.to_string()), value)
        .map_err(overflow)?;
    Ok(cell)
}

/// `amount`'s one commodity that isn't exactly zero, if any (hledger's
/// `unifyMixedAmount`).
fn single_commodity(amount: &MixedAmount) -> Result<Option<(&Commodity, Dec)>, CommandError> {
    let mut nonzero = amount.iter().filter(|(_, quantity)| !quantity.is_zero());
    match (nonzero.next(), nonzero.next()) {
        (None, _) => Ok(None),
        (Some((commodity, quantity)), None) => Ok(Some((commodity, *quantity))),
        (Some(_), Some(_)) => Err(CommandError::Invalid(PERCENT_COMMODITIES.to_string())),
    }
}
