//! Lots the writers CREATE, in the least syntax that holds what they know
//! (plan 55 D9, §5.1).
//!
//! Hand-written lot syntax is never touched here: [`crate::edit`] writes a
//! parsed [`Lot`] back exactly as it was read. This module is for an entry
//! Ledgeline makes up itself — the lot editor (WP6), an importer, an opening
//! balance — and answers one question: given the units, an optional lot the
//! user described, an optional price and how the commodity tracks lots, what
//! is the simplest amount hledger 2 reads that way?
//!
//! The rules, each verified on hledger 2.0 with invented snippets:
//!
//! | Situation                                            | Written                             |
//! | ---------------------------------------------------- | ----------------------------------- |
//! | No lots at all                                       | `10 X @ $50` (a plain conversion)   |
//! | A buy of a commodity a `lots:` tag covers            | `10 X @ $50` (already a lot)        |
//! | A sale of a commodity a `lots:` tag covers           | `-4 X @ $70` (the method picks)     |
//! | A sale where lots come only from `{…}` annotations   | `-4 X {} @ $70`                     |
//! | A buy whose lot needs saying (no tag, other date, label) | `10 X {2025-06-01, "L1", $50}`  |
//! | A sale of one specific lot the user picked           | `-4 X {2025-06-01, $40} @ $70`      |
//!
//! The lot date is written only when it differs from the transaction date
//! (hledger's default), and the label only when there is one. A writer never
//! writes the gain leg of a sale: hledger infers it.
//!
//! # The balancing leg
//!
//! An amountless leg beside a lot does not always take the cost. hledger 2.0
//! gives an amountless **equity** leg (`type: E`, or an `equity:` name) the
//! UNITS — `-5 X`, a lot transfer — and any other account the cost. Ledgeline's
//! parser infers the cost either way, so an entry this module helps create
//! always writes its balancing amount out: [`with_explicit_balancing_leg`].
//! (Plan 55 §5.1 attributed the units case to a dated lot; on 2.0 it is the
//! equity account that decides, dated or not.)

use crate::decimal::{Dec, DecError};
use crate::edit::render_amount;
use crate::model::{
    Amount, AmountStyle, Commodity, Cost, CostKind, Lot, LotCost, LotNotation, PostingType,
    Transaction,
};
use std::borrow::Cow;
use thiserror::Error;

/// Why a lot could not be written.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum LotSpecError {
    /// The lot date is not an ISO calendar date.
    #[error("the lot date `{0}` is not a calendar date written YYYY-MM-DD")]
    BadDate(String),
    /// A label hledger could not read back: empty, multi-line, or quoted.
    #[error("a lot label must be one line of text with no double quotes")]
    BadLabel,
    /// The cost is not a plain, non-negative amount in a named commodity.
    #[error("a lot's cost must be a plain amount in a commodity, and not negative")]
    BadCost,
    /// The units carry a cost or lot already, or name no commodity.
    #[error("the units must be a plain amount in a commodity")]
    BadUnits,
    /// A quantity of zero neither acquires nor disposes of anything.
    #[error("a zero quantity neither acquires nor disposes of a lot")]
    ZeroQuantity,
    /// A buy's lot cost and price differ, which hledger 2's lots check refuses.
    #[error("the lot's cost {lot} and the price {price} differ; hledger 2 refuses that on a buy")]
    CostMismatch {
        /// The lot cost, rendered.
        lot: String,
        /// The price, rendered.
        price: String,
    },
    /// The amountless leg would have to hold several commodities.
    #[error("the balancing leg would need {0} commodities; write it out by hand")]
    MixedBalancingLeg(usize),
    /// Decimal overflow while summing the entry.
    #[error("an amount is too large to balance")]
    Overflow,
}

impl From<DecError> for LotSpecError {
    fn from(_: DecError) -> Self {
        Self::Overflow
    }
}

/// How a commodity's lots are tracked in the book a writer is adding to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LotTracking {
    /// No lots: `@` is a plain conversion, and nothing is selected on a sale.
    Off,
    /// Lots exist because entries annotate them (`{$50}`), but no `lots:` tag
    /// covers the commodity, so a sale must say `{}` to dispose of one.
    Annotated,
    /// A `lots:` tag on the commodity (or the account) covers it: a plain `@`
    /// buy is a lot, and a plain `@` sale lets the method choose.
    Tagged,
}

/// What a writer knows about one lot: every part optional.
///
/// On a buy it describes the new lot; on a sale it names the lot the user
/// picked. Pass no `LotSpec` at all for a sale the reduction method decides.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LotSpec {
    date: Option<String>,
    label: Option<String>,
    cost: Option<Amount>,
}

impl LotSpec {
    /// A lot with nothing said yet.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The lot's acquisition date, ISO `YYYY-MM-DD`.
    #[must_use]
    pub fn dated(self, date: impl Into<String>) -> Self {
        Self {
            date: Some(date.into()),
            ..self
        }
    }

    /// The lot's label.
    #[must_use]
    pub fn labelled(self, label: impl Into<String>) -> Self {
        Self {
            label: Some(label.into()),
            ..self
        }
    }

    /// The lot's per-unit cost basis.
    #[must_use]
    pub fn costing(self, unit_cost: Amount) -> Self {
        Self {
            cost: Some(unit_cost),
            ..self
        }
    }

    /// Refuse anything hledger would not read back as written.
    fn validate(&self) -> Result<(), LotSpecError> {
        if let Some(date) = &self.date
            && !crate::parse::is_iso_date(date)
        {
            return Err(LotSpecError::BadDate(date.clone()));
        }
        if let Some(label) = &self.label
            && (label.trim().is_empty()
                || label.trim() != label
                || label.contains('"')
                || label.chars().any(char::is_control))
        {
            return Err(LotSpecError::BadLabel);
        }
        match &self.cost {
            Some(cost) if !is_plain(cost) || cost.quantity.mantissa < 0 => {
                Err(LotSpecError::BadCost)
            }
            _ => Ok(()),
        }
    }
}

/// `units` as a writer should write them, in the least syntax that holds
/// `lot`, `price` and the transaction date (module docs). `units` is the plain
/// amount (`10 AAPL`, `-4 AAPL`); `price` is the per-unit `@` price.
///
/// # Errors
/// [`LotSpecError`] for a lot hledger would not read back as written, or a
/// buy whose lot cost and price disagree.
pub fn lot_amount(
    units: &Amount,
    lot: Option<&LotSpec>,
    price: Option<&Amount>,
    txn_date: &str,
    tracking: LotTracking,
) -> Result<Amount, LotSpecError> {
    if !is_plain(units) {
        return Err(LotSpecError::BadUnits);
    }
    if units.quantity.is_zero() {
        return Err(LotSpecError::ZeroQuantity);
    }
    if let Some(price) = price
        && (!is_plain(price) || price.quantity.mantissa < 0)
    {
        return Err(LotSpecError::BadCost);
    }
    if let Some(spec) = lot {
        spec.validate()?;
    }
    if units.quantity.mantissa > 0 {
        acquisition(units, lot, price, txn_date, tracking)
    } else {
        Ok(disposal(units, lot, price, tracking))
    }
}

/// [`lot_amount`], rendered as a journal line writes it.
///
/// # Errors
/// As [`lot_amount`].
pub fn render_lot_amount(
    units: &Amount,
    lot: Option<&LotSpec>,
    price: Option<&Amount>,
    txn_date: &str,
    tracking: LotTracking,
) -> Result<String, LotSpecError> {
    lot_amount(units, lot, price, txn_date, tracking).map(|amount| render_amount(&amount))
}

fn acquisition(
    units: &Amount,
    lot: Option<&LotSpec>,
    price: Option<&Amount>,
    txn_date: &str,
    tracking: LotTracking,
) -> Result<Amount, LotSpecError> {
    let Some(spec) = lot else {
        return Ok(priced(units, price));
    };
    let cost = match (&spec.cost, price) {
        (Some(cost), Some(price)) if !same_value(cost, price) => {
            return Err(LotSpecError::CostMismatch {
                lot: render_amount(cost),
                price: render_amount(price),
            });
        }
        (Some(cost), _) => Some(cost),
        (None, price) => price,
    };
    // hledger dates a lot with its transaction unless told otherwise.
    let date = spec.date.as_ref().filter(|date| *date != txn_date);
    let says_more = date.is_some() || spec.label.is_some();
    match cost {
        // A `lots:` tag already makes a plain `@` buy a lot dated today.
        Some(cost) if tracking == LotTracking::Tagged && !says_more => {
            Ok(priced(units, Some(cost)))
        }
        None if !says_more => Ok(units.clone()),
        cost => Ok(with_lot(
            units.clone(),
            date.cloned(),
            spec.label.clone(),
            cost,
        )),
    }
}

fn disposal(
    units: &Amount,
    lot: Option<&LotSpec>,
    price: Option<&Amount>,
    tracking: LotTracking,
) -> Amount {
    let sold = priced(units, price);
    match lot {
        // A specific lot: say which, in full — a selector's date is the
        // lot's, not a default.
        Some(spec) => with_lot(
            sold,
            spec.date.clone(),
            spec.label.clone(),
            spec.cost.as_ref(),
        ),
        // Without a tag, only `{}` makes a sale dispose of a lot.
        None if tracking == LotTracking::Annotated => with_lot(sold, None, None, None),
        None => sold,
    }
}

/// `units` with a per-unit `@ price`, or plain without one.
fn priced(units: &Amount, price: Option<&Amount>) -> Amount {
    Amount {
        cost: price.map(|price| {
            Box::new(Cost {
                kind: CostKind::Unit,
                amount: price.clone(),
            })
        }),
        ..units.clone()
    }
}

fn with_lot(
    amount: Amount,
    date: Option<String>,
    label: Option<String>,
    cost: Option<&Amount>,
) -> Amount {
    Amount {
        lot: Some(Box::new(Lot {
            date,
            label,
            cost: cost.map(unit_lot_cost),
            notation: LotNotation::Hledger,
        })),
        ..amount
    }
}

/// A `{COST}` part for `cost`, styled as [`crate::edit::render_amount`]
/// writes it: no digit groups, a decimal mark only when there are places.
fn unit_lot_cost(cost: &Amount) -> LotCost {
    let literal = AmountStyle {
        digit_groups: None,
        decimal_mark: (cost.quantity.places > 0).then(|| cost.style.decimal_mark.unwrap_or('.')),
        precision: cost.quantity.places,
        ..cost.style.clone()
    };
    LotCost {
        kind: CostKind::Unit,
        fixed: false,
        amount: cost.clone(),
        basis: cost.clone(),
        basis_literal_style: literal,
    }
}

/// A plain amount: a named commodity, no cost, no lot.
fn is_plain(amount: &Amount) -> bool {
    !amount.commodity.0.is_empty() && !amount.is_annotated()
}

fn same_value(a: &Amount, b: &Amount) -> bool {
    a.commodity == b.commodity && a.quantity == b.quantity
}

/// `txn` with its one amountless leg written out, when an amount in the same
/// balancing group carries a lot (module docs: hledger 2 would give an
/// amountless equity leg the units, while Ledgeline infers the cost).
///
/// The leg gets exactly what the parser would infer: minus the group's sum at
/// cost ([`Amount::at_cost`]), styled like the first amount that contributed
/// that commodity and written to at least its places. `txn` itself when there is nothing to fill: no lot, no
/// amountless leg, or two of them (which no parser can infer either).
///
/// # Errors
/// [`LotSpecError::MixedBalancingLeg`] when the leg would hold more than one
/// commodity (one line holds one amount), or [`LotSpecError::Overflow`].
pub fn with_explicit_balancing_leg(
    txn: &Transaction,
) -> Result<Cow<'_, Transaction>, LotSpecError> {
    let mut filled: Option<Transaction> = None;
    for ptype in [PostingType::Regular, PostingType::BalancedVirtual] {
        let group = || {
            txn.postings
                .iter()
                .enumerate()
                .filter(move |(_, p)| p.ptype == ptype)
        };
        let has_lot = group().any(|(_, p)| p.amounts.iter().any(|a| a.lot.is_some()));
        let mut elided = group()
            .filter(|(_, p)| p.amounts.is_empty())
            .map(|(at, _)| at);
        let (Some(leg), None) = (elided.next(), elided.next()) else {
            continue;
        };
        if !has_lot {
            continue;
        }
        let mut sums: Vec<(Commodity, Dec, AmountStyle)> = Vec::new();
        for amount in group().flat_map(|(_, p)| &p.amounts) {
            let (commodity, quantity) = amount.at_cost()?;
            match sums.iter_mut().find(|(c, _, _)| c == commodity) {
                Some((_, total, _)) => *total = total.add(quantity)?,
                None => sums.push((commodity.clone(), quantity, at_cost_style(amount).clone())),
            }
        }
        sums.retain(|(_, total, _)| !total.is_zero());
        let (commodity, total, style) = match sums.len() {
            0 => continue,
            1 => sums.remove(0),
            n => return Err(LotSpecError::MixedBalancingLeg(n)),
        };
        // A product drops trailing zeros (`10 × $50.00` is `$500`): written
        // at the cost's own places it reads `$-500.00`. Never fewer places.
        let quantity = total.neg()?;
        let quantity = if quantity.places < style.precision {
            quantity.rounded(style.precision)?
        } else {
            quantity
        };
        let txn = filled.get_or_insert_with(|| txn.clone());
        txn.postings[leg].amounts = vec![Amount {
            commodity_as_written: None,
            commodity,
            quantity,
            style,
            cost: None,
            lot: None,
        }];
    }
    Ok(filled.map_or(Cow::Borrowed(txn), Cow::Owned))
}

/// `txn`, about to be written over `existing` (or added, with `None`), with
/// every lot it carries settled for writing (plan 55 D9, WP6).
///
/// A client that edits lots (the SPA's lot editor) sends each lot as the user
/// left it: date, label and cost, every part optional. Here:
///
/// - a lot equal to one `existing` already writes, in the same commodity,
///   keeps that lot exactly as parsed: its notation, its literal, a lot
///   subaccount. An edit that leaves a hand-written lot alone never respells
///   it;
/// - any other lot is a lot the writer creates, so it is written in the least
///   syntax that holds it ([`lot_amount`]), with `journal` saying how the
///   commodity is tracked in the posting's account. A lot given as a total
///   (`{{$500}}`) is kept as given: a per-unit cost may not terminate.
///
/// When any lot was written anew, the amountless leg beside it is written out
/// too ([`with_explicit_balancing_leg`]).
///
/// # Errors
/// As [`lot_amount`] and [`with_explicit_balancing_leg`].
pub fn settle_lots<'t>(
    journal: &crate::model::Journal,
    existing: Option<&Transaction>,
    txn: &'t Transaction,
) -> Result<Cow<'t, Transaction>, LotSpecError> {
    if !txn
        .postings
        .iter()
        .any(|posting| posting.amounts.iter().any(|amount| amount.lot.is_some()))
    {
        return Ok(Cow::Borrowed(txn));
    }
    let written: Vec<&Amount> = existing
        .into_iter()
        .flat_map(|existing| &existing.postings)
        .filter(|posting| posting.generated.is_none() && !posting.elided)
        .flat_map(|posting| &posting.amounts)
        .filter(|amount| amount.lot.is_some())
        .collect();
    let tracking = crate::lots::Tracking::of(journal);
    let mut settled = txn.clone();
    let mut created = false;
    for posting in &mut settled.postings {
        let account = posting.account.0.clone();
        for amount in &mut posting.amounts {
            let Some(lot) = amount.lot.as_deref() else {
                continue;
            };
            if let Some(kept) = written.iter().find(|was| {
                was.commodity == amount.commodity
                    && was.lot.as_deref().is_some_and(|was| same_lot(was, lot))
            }) {
                amount.lot.clone_from(&kept.lot);
                continue;
            }
            created = true;
            if lot
                .cost
                .as_ref()
                .is_some_and(|cost| cost.kind == CostKind::Total)
            {
                continue;
            }
            let mut spec = LotSpec::new();
            if let Some(date) = &lot.date {
                spec = spec.dated(date.clone());
            }
            if let Some(label) = &lot.label {
                spec = spec.labelled(label.clone());
            }
            if let Some(cost) = &lot.cost {
                spec = spec.costing(cost.amount.clone());
            }
            let units = Amount {
                cost: None,
                lot: None,
                ..amount.clone()
            };
            let (price, total) = match amount.cost.as_deref() {
                Some(cost) if cost.kind == CostKind::Unit => (Some(&cost.amount), None),
                Some(cost) => (None, Some(cost.clone())),
                None => (None, None),
            };
            let mut written = lot_amount(
                &units,
                Some(&spec),
                price,
                &txn.date,
                tracking.get(&account, &amount.commodity),
            )?;
            if written.cost.is_none() {
                written.cost = total.map(Box::new);
            }
            *amount = written;
        }
    }
    if !created {
        return Ok(Cow::Owned(settled));
    }
    let filled = with_explicit_balancing_leg(&settled)?.into_owned();
    Ok(Cow::Owned(filled))
}

/// The same lot, as a person reads it: date, label and cost (unit or total,
/// by value). Spelling — notation, a Ledger `{=…}`, the literal — is not
/// compared: [`settle_lots`] keeps the file's.
fn same_lot(a: &Lot, b: &Lot) -> bool {
    a.date == b.date
        && a.label == b.label
        && match (&a.cost, &b.cost) {
            (None, None) => true,
            (Some(x), Some(y)) => x.kind == y.kind && same_value(&x.amount, &y.amount),
            _ => false,
        }
}

/// A lot as a client describes it (the edit wire's `lot`, plan 55 WP6), for
/// [`settle_lots`] to write: hledger notation, every part optional. A total
/// cost (`{{$500}}`) gets the per-unit basis hledger derives from it,
/// dividing by `units`' quantity.
///
/// # Errors
/// [`LotSpecError::BadDate`], [`LotSpecError::BadLabel`] or
/// [`LotSpecError::BadCost`] for a part hledger would not read back as
/// written; [`LotSpecError::ZeroQuantity`] for a total cost over no units.
pub fn described_lot(
    date: Option<String>,
    label: Option<String>,
    cost: Option<(CostKind, Amount)>,
    units: &Amount,
) -> Result<Lot, LotSpecError> {
    let spec = LotSpec {
        date,
        label,
        cost: cost.as_ref().map(|(_, amount)| amount.clone()),
    };
    spec.validate()?;
    let cost = match cost {
        None => None,
        Some((CostKind::Unit, amount)) => Some(unit_lot_cost(&amount)),
        Some((CostKind::Total, amount)) => {
            if units.quantity.is_zero() {
                return Err(LotSpecError::ZeroQuantity);
            }
            let (unit, exact) = amount
                .quantity
                .div(units.quantity.abs()?, crate::decimal::MAX_PARSE_PLACES)?;
            let precision = if exact {
                unit.places
            } else {
                8.max(amount.quantity.places)
            };
            let mut lot = unit_lot_cost(&amount);
            lot.kind = CostKind::Total;
            lot.basis = Amount {
                quantity: unit,
                style: AmountStyle {
                    precision,
                    ..amount.style.clone()
                },
                ..amount
            };
            Some(lot)
        }
    };
    Ok(Lot {
        date: spec.date,
        label: spec.label,
        cost,
        notation: LotNotation::Hledger,
    })
}

/// The style of the amount [`Amount::at_cost`] values `amount` in.
fn at_cost_style(amount: &Amount) -> &AmountStyle {
    match (&amount.cost, amount.lot_cost()) {
        (Some(cost), _) => &cost.amount.style,
        (None, Some(lot)) => &lot.amount.style,
        (None, None) => &amount.style,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{AccountName, CommoditySide, Posting, SourcePos, Status, Tindex};
    use std::path::PathBuf;

    fn style(side: CommoditySide, places: u32) -> AmountStyle {
        AmountStyle {
            side,
            spaced: side == CommoditySide::Right,
            decimal_mark: Some('.'),
            digit_groups: None,
            precision: places,
        }
    }

    fn x(quantity: i128) -> Amount {
        Amount {
            commodity_as_written: None,
            commodity: Commodity("X".into()),
            quantity: Dec::new(quantity, 0),
            style: style(CommoditySide::Right, 0),
            cost: None,
            lot: None,
        }
    }

    fn usd(mantissa: i128, places: u32) -> Amount {
        Amount {
            commodity_as_written: None,
            commodity: Commodity("$".into()),
            quantity: Dec::new(mantissa, places),
            style: style(CommoditySide::Left, places),
            cost: None,
            lot: None,
        }
    }

    const TODAY: &str = "2026-01-15";

    fn written(
        units: i128,
        lot: Option<&LotSpec>,
        price: Option<Amount>,
        tracking: LotTracking,
    ) -> String {
        render_lot_amount(&x(units), lot, price.as_ref(), TODAY, tracking).expect("renders")
    }

    // §5.1 row 1: without a tag or `{…}`, `@` is a plain conversion.
    #[test]
    fn no_lots_keeps_a_plain_conversion() {
        assert_eq!(
            written(10, None, Some(usd(50, 0)), LotTracking::Off),
            "10 X @ $50"
        );
        assert_eq!(
            written(-4, None, Some(usd(70, 0)), LotTracking::Off),
            "-4 X @ $70"
        );
        assert_eq!(written(10, None, None, LotTracking::Off), "10 X");
    }

    // §5.1 row 2: under a `lots:` tag an ordinary buy keeps `@`, even when the
    // writer knows the lot's cost and date — the date is the transaction's.
    #[test]
    fn a_tagged_buy_keeps_at() {
        let spec = LotSpec::new().costing(usd(50, 0)).dated(TODAY);
        assert_eq!(
            written(10, Some(&spec), None, LotTracking::Tagged),
            "10 X @ $50"
        );
        assert_eq!(
            written(10, Some(&spec), Some(usd(50, 0)), LotTracking::Tagged),
            "10 X @ $50"
        );
    }

    // §5.1 row 3: under a tag an ordinary sale keeps `@` and no gain leg.
    #[test]
    fn a_tagged_sale_keeps_at() {
        assert_eq!(
            written(-4, None, Some(usd(70, 0)), LotTracking::Tagged),
            "-4 X @ $70"
        );
    }

    // §5.1 row 4: with lots from `{…}` alone, a sale says `{}`; a tag makes it
    // unnecessary; a buy without a tag starts tracking with `{$C}`.
    #[test]
    fn annotations_alone_need_the_empty_selector() {
        assert_eq!(
            written(-4, None, Some(usd(70, 0)), LotTracking::Annotated),
            "-4 X {} @ $70"
        );
        let spec = LotSpec::new().costing(usd(50, 0));
        assert_eq!(
            written(10, Some(&spec), None, LotTracking::Off),
            "10 X {$50}"
        );
        assert_eq!(
            written(10, Some(&spec), None, LotTracking::Annotated),
            "10 X {$50}"
        );
    }

    // §5.1 row 5: the date only when it differs, the label only when there is
    // one.
    #[test]
    fn date_and_label_only_when_they_say_something() {
        let cost = || LotSpec::new().costing(usd(5000, 2));
        let off = LotTracking::Off;
        assert_eq!(
            written(10, Some(&cost().dated(TODAY)), None, off),
            "10 X {$50.00}"
        );
        assert_eq!(
            written(10, Some(&cost().dated("2025-06-01")), None, off),
            "10 X {2025-06-01, $50.00}"
        );
        assert_eq!(
            written(10, Some(&cost().labelled("L1")), None, off),
            "10 X {\"L1\", $50.00}"
        );
        assert_eq!(
            written(
                10,
                Some(&cost().dated("2025-06-01").labelled("L1")),
                None,
                LotTracking::Tagged
            ),
            "10 X {2025-06-01, \"L1\", $50.00}",
            "a tag does not make a dated, labelled lot sayable with `@`"
        );
        // The price stands in for an unstated lot cost.
        assert_eq!(
            written(
                10,
                Some(&LotSpec::new().labelled("L1")),
                Some(usd(50, 0)),
                off
            ),
            "10 X {\"L1\", $50}"
        );
    }

    // §5.1 row 7: a specific lot on a sale, in full.
    #[test]
    fn a_picked_lot_is_named_in_full() {
        let spec = LotSpec::new().dated("2025-06-01").costing(usd(40, 0));
        assert_eq!(
            written(-4, Some(&spec), Some(usd(70, 0)), LotTracking::Tagged),
            "-4 X {2025-06-01, $40} @ $70"
        );
        let same_day = LotSpec::new().dated(TODAY).costing(usd(40, 0));
        assert_eq!(
            written(
                -4,
                Some(&same_day),
                Some(usd(70, 0)),
                LotTracking::Annotated
            ),
            "-4 X {2026-01-15, $40} @ $70",
            "a selector's date is the lot's, never a default"
        );
    }

    #[test]
    fn what_hledger_would_not_read_back_is_refused() {
        let render = |lot: &LotSpec| {
            lot_amount(&x(10), Some(lot), None, TODAY, LotTracking::Off).expect_err("refused")
        };
        assert_eq!(
            render(&LotSpec::new().dated("2025/06/01")),
            LotSpecError::BadDate("2025/06/01".into())
        );
        for label in ["", " L1", "say \"hi\"", "two\nlines"] {
            assert_eq!(
                render(&LotSpec::new().labelled(label)),
                LotSpecError::BadLabel
            );
        }
        assert_eq!(
            render(&LotSpec::new().costing(usd(-5, 0))),
            LotSpecError::BadCost
        );
        assert!(matches!(
            lot_amount(
                &x(10),
                Some(&LotSpec::new().costing(usd(50, 0))),
                Some(&usd(55, 0)),
                TODAY,
                LotTracking::Off
            ),
            Err(LotSpecError::CostMismatch { .. })
        ));
        assert_eq!(
            lot_amount(&x(0), None, None, TODAY, LotTracking::Off),
            Err(LotSpecError::ZeroQuantity)
        );
    }

    fn posting(account: &str, amounts: Vec<Amount>) -> Posting {
        Posting {
            account_as_written: None,
            status: Status::Unmarked,
            ptype: PostingType::Regular,
            account: AccountName(account.into()),
            amounts,
            balance_assertion: None,
            date: None,
            date2: None,
            comment: String::new(),
            tags: vec![],
            generated: None,
            elided: false,
            lot: None,
        }
    }

    fn entry(postings: Vec<Posting>) -> Transaction {
        Transaction {
            account_prefix: None,
            index: Tindex(1),
            date: TODAY.into(),
            date2: None,
            status: Status::Unmarked,
            code: String::new(),
            description: "opening".into(),
            comment: String::new(),
            preceding_comment: String::new(),
            tags: vec![],
            postings,
            source_span: (
                SourcePos { line: 1, column: 1 },
                SourcePos { line: 1, column: 1 },
            ),
            source_file: PathBuf::new(),
        }
    }

    #[test]
    fn a_lot_entry_writes_its_balancing_leg() {
        let spec = LotSpec::new().dated("2025-06-01").costing(usd(4000, 2));
        let lot = lot_amount(&x(5), Some(&spec), None, TODAY, LotTracking::Off).expect("lot");
        let txn = entry(vec![
            posting("assets:broker", vec![lot]),
            posting("equity:opening", vec![]),
        ]);
        let filled = with_explicit_balancing_leg(&txn).expect("fills");
        assert_eq!(
            filled.postings[1]
                .amounts
                .iter()
                .map(render_amount)
                .collect::<Vec<_>>(),
            ["$-200.00"]
        );
    }

    #[test]
    fn an_entry_without_lots_or_elision_is_left_alone() {
        let plain = entry(vec![
            posting("assets:broker", vec![priced(&x(5), Some(&usd(40, 0)))]),
            posting("assets:cash", vec![]),
        ]);
        assert!(matches!(
            with_explicit_balancing_leg(&plain),
            Ok(Cow::Borrowed(_))
        ));
        let lot = lot_amount(
            &x(5),
            Some(&LotSpec::new().costing(usd(40, 0))),
            None,
            TODAY,
            LotTracking::Off,
        )
        .expect("lot");
        let explicit = entry(vec![
            posting("assets:broker", vec![lot]),
            posting("assets:cash", vec![usd(-200, 0)]),
        ]);
        assert!(matches!(
            with_explicit_balancing_leg(&explicit),
            Ok(Cow::Borrowed(_))
        ));
    }

    #[test]
    fn a_leg_that_needs_two_commodities_is_refused() {
        let lot = lot_amount(
            &x(5),
            Some(&LotSpec::new().costing(usd(40, 0))),
            None,
            TODAY,
            LotTracking::Off,
        )
        .expect("lot");
        let eur = Amount {
            commodity: Commodity("EUR".into()),
            ..usd(10, 0)
        };
        let txn = entry(vec![
            posting("assets:broker", vec![lot]),
            posting("assets:eur", vec![eur]),
            posting("equity:opening", vec![]),
        ]);
        assert_eq!(
            with_explicit_balancing_leg(&txn).map(|_| ()),
            Err(LotSpecError::MixedBalancingLeg(2))
        );
    }
}
