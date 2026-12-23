//! A balance report's cell arithmetic, as hledger 2.0.99 does it.
//!
//! A cell is a [`MixedAmount`]: quantities by commodity. hledger keeps an
//! amount's transacted cost apart in its sums, but strips costs before it
//! tests a row for zero or sorts by amount, and Reporter's table adds a
//! commodity's amounts together, so costs are left out here altogether.

use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap};

use crate::Dec;
use crate::hledger::json;
use crate::model::{AmountStyle, Commodity, CommoditySide, Journal};
use crate::report_options::{Calculation, ReportOptions};
use crate::reports::mixed_amount::MixedAmount;

use super::super::CommandError;

/// hledger's JSON writes a quantity with at most this many decimal places,
/// rounding half to even (an average of `0.0000000001` over two columns is
/// `0`, and of `0.0000000003` is `0.0000000002`; checked on 2.0.99,
/// 2026-12-19). A quotient that ends sooner is written as it is. Every
/// quantity written is rounded so: a sum of amounts worked out from a basis
/// that doesn't end (`{{$500}}` for 3 units) can leave a residue far below
/// it, which hledger, working to 255 places, writes as zero.
const JSON_PLACES: u32 = 10;

/// `-%` divides by this and multiplies by a hundred.
const PERCENT: &str = "%";

/// hledger's refusal when `-%` meets more than one commodity.
const PERCENT_COMMODITIES: &str = "Cannot calculate percentages if accounts have different \
     commodities (Hint: Try --cost, -V or similar flags.)";

/// What an amount can't be computed exactly in: a sum past this engine's
/// decimals (hledger's are unbounded).
pub(crate) fn overflow(_: crate::DecError) -> CommandError {
    CommandError::Unsupported("amounts too large to add exactly".to_string())
}

/// Each commodity's display style in the report.
pub(crate) struct Styles {
    styles: HashMap<String, AmountStyle>,
    /// `--count`: hledger leaves counts in their own style, whole numbers
    /// with their averages at one decimal place.
    counting: bool,
}

/// hledger's default amount style (`amountstyle`), a count's.
pub(crate) fn plain_style(precision: u32) -> AmountStyle {
    AmountStyle {
        side: CommoditySide::Left,
        spaced: false,
        decimal_mark: Some('.'),
        digit_groups: None,
        precision,
    }
}

/// A posting's `amounts` as one cell.
pub(crate) fn of<'a>(
    amounts: impl IntoIterator<Item = &'a crate::model::Amount>,
) -> Result<MixedAmount, CommandError> {
    let mut cell = MixedAmount::new();
    for amount in amounts {
        cell.accumulate(&amount.commodity, amount.quantity)
            .map_err(overflow)?;
    }
    Ok(cell)
}

/// The amounts of `posting` a report adds, as one cell with their
/// precisions: those positive `cur:` and `amt:` terms keep, at cost with
/// `-B` or `--value=transacted` ([`super::super::cost`]). `None` when the
/// terms keep none (an amountless posting included), or a report at cost
/// leaves the posting out.
pub(crate) fn kept(
    posting: &crate::model::Posting,
    options: &ReportOptions,
) -> Result<Option<(MixedAmount, Precisions)>, CommandError> {
    let query = &options.query;
    let filters = query.filters_amounts();
    let Some(mode) = options.cost else {
        return match as_written(posting, options) {
            Some(kept) => Ok(Some((of(kept.iter().copied())?, Precisions::of(kept)))),
            None => Ok(None),
        };
    };
    let keeps = |amount: &crate::model::Amount| query.keeps_amount(amount);
    let keeps: Option<&dyn Fn(&crate::model::Amount) -> bool> = filters.then_some(&keeps);
    match super::super::cost::kept_at_cost(posting, mode, keeps)? {
        Some(converted) => Ok(Some((of(&converted)?, Precisions::of(&converted)))),
        None => Ok(None),
    }
}

/// The amounts of `posting` that positive `cur:` and `amt:` terms keep, as
/// written; `None` when the terms keep none.
fn as_written<'a>(
    posting: &'a crate::model::Posting,
    options: &ReportOptions,
) -> Option<Vec<&'a crate::model::Amount>> {
    let query = &options.query;
    let filters = query.filters_amounts();
    let kept: Vec<&crate::model::Amount> = posting
        .amounts
        .iter()
        .filter(|amount| !filters || query.keeps_amount(amount))
        .collect();
    (!filters || !kept.is_empty()).then_some(kept)
}

/// What `posting` adds to a `--gain` report: each amount positive `cur:`
/// and `amt:` terms keep, less its cost basis (hledger's
/// `mixedAmountApplyGain`; see [`less_basis`]). `None` when the terms keep
/// no amount.
pub(super) fn gain(
    posting: &crate::model::Posting,
    options: &ReportOptions,
) -> Result<Option<(MixedAmount, Precisions)>, CommandError> {
    match as_written(posting, options) {
        Some(kept) => less_basis(posting, &kept).map(Some),
        None => Ok(None),
    }
}

/// `kept`, amounts of `posting`, less their cost basis, as one cell with
/// its precisions: a lot's basis, else the `@` cost (hledger's
/// `amountCostBasis`). A posting lot tracking split across several lots
/// counts each lot's part at its own basis (hledger sets each part's cost
/// to its basis before joining them, `journalPrepareLotDetail`). An amount
/// with neither is its own basis, so it leaves a zero in its commodity.
/// The basis keeps its price's precision, as in hledger.
pub(crate) fn less_basis(
    posting: &crate::model::Posting,
    kept: &[&crate::model::Amount],
) -> Result<(MixedAmount, Precisions), CommandError> {
    let split = posting
        .lot
        .as_deref()
        .is_some_and(|lot| lot.fragments.len() > 1);
    let bases: Vec<&crate::model::Amount> = if split && !kept.is_empty() {
        posting.amounts_at_cost().collect()
    } else {
        kept.to_vec()
    };
    let mut cell = of(kept.iter().copied())?;
    let mut precisions = Precisions::of(kept.iter().copied());
    for amount in bases {
        let (commodity, basis) = amount.at_cost_basis().map_err(overflow)?;
        let price = match (amount.lot_cost(), amount.cost.as_deref()) {
            (Some(lot), _) => &lot.basis,
            (None, Some(cost)) => &cost.amount,
            (None, None) => amount,
        };
        cell.accumulate(commodity, basis.neg().map_err(overflow)?)
            .map_err(overflow)?;
        precisions.raise(commodity, price.style.precision);
    }
    Ok((cell, precisions))
}

/// The display precision hledger carries with a sum, per commodity: the
/// largest of its amounts' own. An amount read from a file has the places
/// it was written with (journal styles don't round it); an auto posting's
/// multiplied amount keeps the matched amount's. Core's amounts carry the
/// same in their style.
#[derive(Debug, Clone, Default)]
pub(crate) struct Precisions(BTreeMap<Commodity, u32>);

impl Precisions {
    /// Those of `amounts`.
    pub(crate) fn of<'a>(amounts: impl IntoIterator<Item = &'a crate::model::Amount>) -> Self {
        let mut precisions = Self::default();
        for amount in amounts {
            precisions.raise(&amount.commodity, amount.style.precision);
        }
        precisions
    }

    /// The precision of `commodity`, if any amount of it was counted.
    pub(crate) fn get(&self, commodity: &Commodity) -> Option<u32> {
        self.0.get(commodity).copied()
    }

    /// `other`'s merged in: a sum's precision is its parts' largest.
    pub(crate) fn merge(&mut self, other: &Self) {
        for (commodity, precision) in &other.0 {
            self.raise(commodity, *precision);
        }
    }

    /// `commodity`'s raised to at least `precision`.
    pub(crate) fn raise(&mut self, commodity: &Commodity, precision: u32) {
        let entry = self.0.entry(commodity.clone()).or_insert(precision);
        *entry = (*entry).max(precision);
    }

    /// `commodity`'s raised to at least `other`'s for it, if `other` notes
    /// one.
    pub(crate) fn raise_from(&mut self, other: &Self, commodity: &Commodity) {
        if let Some(precision) = other.0.get(commodity) {
            self.raise(commodity, *precision);
        }
    }
}

/// Whether `amount` looks zero at `precisions` (hledger's
/// `mixedAmountLooksZero`): a quantity with more places than its precision
/// looks zero when it is at most half a unit of it. So a row adding up to
/// `$0.001`, written so, is shown, while an auto posting's `$1.00 * 0.001`
/// is hidden. Checked on hledger 2.0.99, 2026-12-19. A commodity with no
/// precision noted is compared exactly.
pub(crate) fn looks_zero(amount: &MixedAmount, precisions: &Precisions) -> bool {
    amount.iter().all(|(commodity, quantity)| {
        let shown = precisions
            .0
            .get(commodity)
            .copied()
            .unwrap_or(quantity.places);
        if quantity.places <= shown {
            return quantity.mantissa == 0;
        }
        10_i128
            .checked_pow(quantity.places - shown - 1)
            .and_then(|unit| unit.checked_mul(5))
            .is_none_or(|half| quantity.mantissa.unsigned_abs() <= half.unsigned_abs())
    })
}

/// What `--count` makes each posting's amount: the bare number 1.
pub(super) fn count_one() -> MixedAmount {
    MixedAmount::single(Commodity(String::new()), Dec::new(1, 0))
}

impl Styles {
    /// hledger's commodity styles for `journal` (a declared style, else the
    /// first written amount's with the most places any written amount
    /// uses), which its JSON gives every amount of the report. Checked on
    /// hledger 2.0.99, 2026-12-20: with `commodity $1,000.00`, `$0.001` is
    /// styled with two places; an undeclared `€1.00` then `€0.004` with
    /// three.
    pub(crate) fn of(journal: &Journal) -> Self {
        let styles = crate::lots::config::canonical_styles(journal)
            .into_iter()
            .map(|(commodity, style)| (commodity.0, style))
            .collect();
        Self {
            styles,
            counting: false,
        }
    }

    /// The styles of a report over `journal` with `options`: a count's
    /// own ([`Self::counting`]), else the journal's ([`Self::of`]).
    pub(in crate::commands) fn of_report(journal: &Journal, options: &ReportOptions) -> Self {
        if options.calculation == Calculation::Count {
            Self::counting()
        } else {
            Self::of(journal)
        }
    }

    /// A `--count` report's: none of the journal's.
    pub(super) fn counting() -> Self {
        Self {
            styles: HashMap::new(),
            counting: true,
        }
    }

    fn get(&self, commodity: &str) -> Option<AmountStyle> {
        if self.counting && commodity.is_empty() {
            return Some(plain_style(0));
        }
        if commodity == PERCENT && !self.styles.contains_key(PERCENT) {
            // hledger's `per`: one decimal place, after the number, spaced.
            return Some(AmountStyle {
                side: CommoditySide::Right,
                spaced: true,
                ..plain_style(1)
            });
        }
        self.styles.get(commodity).cloned()
    }

    /// `amount` in the shape of hledger's JSON, each commodity in its style,
    /// each quantity at most [`JSON_PLACES`] places.
    pub(crate) fn json(&self, amount: &MixedAmount) -> json::MixedAmount {
        amount
            .iter()
            .map(|(commodity, quantity)| json::Amount {
                commodity: commodity.0.clone(),
                quantity: quantity.rounded_even(JSON_PLACES),
                style: self.get(&commodity.0),
                cost: None,
            })
            .collect()
    }

    /// `amount` in the shape of hledger's JSON, each commodity in its style
    /// here; one with no style here in `fallback`'s, at the precision
    /// `precisions` notes for it. hledger leaves such an amount at its own
    /// precision, a sum at the largest of its parts' (`balance --budget`'s
    /// goals in a commodity only the rules use; checked on hledger 2.0.99,
    /// 2026-12-20).
    pub(super) fn json_or(
        &self,
        amount: &MixedAmount,
        fallback: &Self,
        precisions: &Precisions,
    ) -> json::MixedAmount {
        amount
            .iter()
            .map(|(commodity, quantity)| json::Amount {
                commodity: commodity.0.clone(),
                quantity: quantity.rounded_even(JSON_PLACES),
                style: self.get(&commodity.0).or_else(|| {
                    fallback.get(&commodity.0).map(|style| AmountStyle {
                        precision: precisions
                            .0
                            .get(commodity)
                            .copied()
                            .unwrap_or(style.precision),
                        ..style
                    })
                }),
                cost: None,
            })
            .collect()
    }

    /// A row's average for hledger's JSON: as [`Self::json`], but a
    /// count's average shows one decimal place.
    pub(super) fn json_average(&self, amount: &MixedAmount) -> json::MixedAmount {
        let mut shown = self.json(amount);
        if self.counting {
            for amount in shown.iter_mut().filter(|a| a.commodity.is_empty()) {
                amount.style = Some(plain_style(1));
            }
        }
        shown
    }
}

/// `other` added into `sum`, commodity by commodity. A commodity that sums
/// to zero stays, as in hledger's sums.
pub(crate) fn add(sum: &mut MixedAmount, other: &MixedAmount) -> Result<(), CommandError> {
    other
        .iter()
        .try_for_each(|(commodity, quantity)| sum.accumulate(commodity, *quantity))
        .map_err(overflow)
}

/// `amount` negated.
pub(crate) fn negate(amount: &MixedAmount) -> Result<MixedAmount, CommandError> {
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
