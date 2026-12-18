//! The working form of a transaction while lot tracking runs over it, and the
//! amount arithmetic hledger's lot code does (`Hledger.Data.Amount`).

use crate::decimal::{Dec, DecError};
use crate::model::{
    Amount, AmountStyle, Commodity, Cost, CostKind, Lot, LotCost, LotNotation, LotRole, Posting,
    PostingType, Transaction,
};

/// The display precision hledger gives a non-terminating quotient
/// (`defaultMaxDisplayPrecision`).
pub(crate) const MAX_DISPLAY_PRECISION: u32 = 8;

/// The places a non-terminating quotient (a cost derived from a total, an
/// AVERAGE pool's cost) is kept at. hledger keeps 255 and its JSON shows ten
/// (`crate::wire`); twenty keeps the error of a gain computed from it far
/// below that, within `i128`.
pub(crate) const QUOTIENT_PLACES: u32 = 20;

/// A lot-tracking error: hledger 2 refuses the journal with this message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LotError(pub(crate) String);

impl From<DecError> for LotError {
    fn from(error: DecError) -> Self {
        Self(format!("lot arithmetic failed: {error}"))
    }
}

pub(crate) type Result<T> = std::result::Result<T, LotError>;

/// `Err(LotError)` from anything printable.
pub(crate) fn fail<T>(message: impl Into<String>) -> Result<T> {
    Err(LotError(message.into()))
}

/// A cost basis, every part optional (hledger's `CostBasis`): a lot name, a
/// partial selector, or an annotation as written.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct Basis {
    pub(crate) date: Option<String>,
    pub(crate) label: Option<String>,
    /// The per-unit cost, styled as it will be shown.
    pub(crate) cost: Option<Amount>,
    /// The cost was restyled as a lot name's (`styleLotCbCost`) rather than
    /// rewritten by an AVERAGE pool update. hledger compares merged lots'
    /// costs with their styles, so two equal costs of different lineage do
    /// not agree; see `merge_amounts`.
    pub(crate) styled: bool,
}

impl Basis {
    /// The basis an amount's lot annotation states (`{{TOTAL}}` as its
    /// derived per-unit cost, in the literal's own style).
    pub(crate) fn of(lot: &Lot) -> Self {
        Self {
            date: lot.date.clone(),
            label: lot.label.clone(),
            cost: lot.cost.as_ref().map(|cost| Amount {
                style: cost.basis_literal_style.clone(),
                ..cost.basis.clone()
            }),
            styled: false,
        }
    }

    /// The basis of `amount`'s lot annotation, with a `{{TOTAL}}` divided by
    /// the amount's quantity at [`QUOTIENT_PLACES`] (the parser keeps ten).
    pub(crate) fn of_amount(amount: &Amount) -> Option<Self> {
        let lot = amount.lot.as_deref()?;
        let mut basis = Self::of(lot);
        if let (Some(cost), Some(written)) = (basis.cost.as_mut(), lot.cost.as_ref())
            && written.kind == CostKind::Total
            && !amount.quantity.is_zero()
            && let (Ok(total), Ok(quantity)) =
                (written.amount.quantity.abs(), amount.quantity.abs())
            && let Ok((unit, _)) = div(total, quantity)
        {
            cost.quantity = unit;
        }
        Some(basis)
    }

    /// No part at all: `{}`.
    pub(crate) fn is_wildcard(&self) -> bool {
        self.date.is_none() && self.label.is_none() && self.cost.is_none()
    }

    /// As a model lot annotation, in hledger's notation.
    pub(crate) fn to_lot(&self) -> Lot {
        Lot {
            date: self.date.clone(),
            label: self.label.clone(),
            cost: self.cost.as_ref().map(|cost| LotCost {
                kind: CostKind::Unit,
                fixed: false,
                amount: cost.clone(),
                basis: cost.clone(),
                basis_literal_style: cost.style.clone(),
            }),
            notation: LotNotation::Hledger,
        }
    }

    /// hledger's `showLotName`: `{2026-01-15, "L", $50}`. The cost is shown
    /// without digit group marks (`$1500`, not `$1,500`), so a lone mark is
    /// always the decimal mark and the name reads back the same anywhere
    /// (hledger #2882).
    pub(crate) fn name(&self) -> String {
        let parts: Vec<String> = [
            self.date.clone(),
            self.label.as_ref().map(|label| format!("\"{label}\"")),
            self.cost.as_ref().map(show_amount_ungrouped),
        ]
        .into_iter()
        .flatten()
        .collect();
        format!("{{{}}}", parts.join(", "))
    }
}

/// One posting while lot tracking runs.
#[derive(Debug, Clone)]
pub(crate) struct Work {
    /// The posting, with `account` the base account (never a lot subaccount)
    /// and `amounts` as processed so far.
    pub(crate) posting: Posting,
    /// The amounts as the file wrote them; empty for an amountless posting.
    pub(crate) written: Vec<Amount>,
    /// The classification (hledger's `_ptype` tag).
    pub(crate) role: Option<LotRole>,
    /// The fee part of an auto-split transfer (`_feesplit-posting`).
    pub(crate) feesplit: bool,
    /// Lot tracking added this posting (`_generated-posting`).
    pub(crate) generated: bool,
    /// For a lot fragment: its lot's [`Basis::styled`].
    pub(crate) basis_styled: Option<bool>,
    /// One of several per-lot fragments of the written posting at this
    /// index (`_lotsplit-posting`, with `poriginal` naming the posting).
    pub(crate) split_of: Option<usize>,
    /// The written posting this one came from (its index), for merging.
    pub(crate) origin: usize,
    /// A synthetic zero posting carrying a moved balance assertion
    /// (`_lot-parent-assertion`).
    pub(crate) parent_assertion: bool,
    /// The lot subaccount after lot calculation.
    pub(crate) lot_account: Option<String>,
    /// The posting was written with its lot as a subaccount name.
    pub(crate) explicit_lot_account: bool,
}

impl Work {
    pub(crate) fn new(posting: &Posting, origin: usize) -> Self {
        let written = if posting.elided {
            Vec::new()
        } else {
            posting.amounts.clone()
        };
        let explicit_lot_account = written.iter().any(|amount| {
            amount
                .lot
                .as_deref()
                .is_some_and(|lot| lot.notation == LotNotation::Subaccount)
        });
        Self {
            posting: posting.clone(),
            written,
            role: None,
            feesplit: false,
            generated: false,
            basis_styled: None,
            split_of: None,
            origin,
            parent_assertion: false,
            lot_account: None,
            explicit_lot_account,
        }
    }

    pub(crate) fn amounts(&self) -> &[Amount] {
        &self.posting.amounts
    }

    pub(crate) fn account(&self) -> &str {
        &self.posting.account.0
    }

    /// hledger's `isReal`.
    pub(crate) fn is_real(&self) -> bool {
        self.posting.ptype == PostingType::Regular
    }

    /// The posting has an amount now (written or inferred).
    pub(crate) fn has_amount(&self) -> bool {
        !self.posting.amounts.is_empty()
    }

    /// The file wrote an amount (hledger's `hasAmount (originalPosting p)`).
    pub(crate) fn written_has_amount(&self) -> bool {
        !self.written.is_empty()
    }

    pub(crate) fn has_cost_basis(&self) -> bool {
        self.amounts().iter().any(|amount| amount.lot.is_some())
    }

    /// The balancer copied a basis into a posting the file wrote no amount
    /// for (hledger's `hasBalancerCopiedBasis`).
    pub(crate) fn has_balancer_copied_basis(&self) -> bool {
        !self.written_has_amount() && self.has_cost_basis()
    }

    pub(crate) fn is(&self, role: LotRole) -> bool {
        self.role == Some(role)
    }
}

/// A transaction while lot tracking runs.
#[derive(Debug, Clone)]
pub(crate) struct WorkTxn {
    /// The transaction as parsed (postings untouched).
    pub(crate) txn: Transaction,
    pub(crate) postings: Vec<Work>,
}

impl WorkTxn {
    /// `transactionHasCostPostings`: do equity conversion postings stand for
    /// some posting's cost?
    pub(crate) fn has_cost_postings(&self) -> bool {
        self.postings
            .iter()
            .any(|w| w.posting.lot_marks.cost_posting)
    }

    pub(crate) fn new(txn: &Transaction) -> Self {
        Self {
            postings: txn
                .postings
                .iter()
                .enumerate()
                .map(|(at, posting)| Work::new(posting, at))
                .collect(),
            txn: txn.clone(),
        }
    }
}

/// `quantity × unit`, normalised (hledger's `multiplyQuantities`).
pub(crate) fn mul(quantity: Dec, unit: Dec) -> Result<Dec> {
    Ok(quantity.mul(unit)?)
}

/// `numerator / denominator`, exact when it terminates within
/// [`QUOTIENT_PLACES`], else rounded there; and whether it was exact.
///
/// Scales only the operand that needs it, and when the scaled numerator
/// would leave `i128` (a long repeating cost times a quantity), keeps fewer
/// places rather than failing: never fewer than ten, what hledger's JSON
/// shows.
pub(crate) fn div(numerator: Dec, denominator: Dec) -> Result<(Dec, bool)> {
    if denominator.is_zero() {
        return Ok((numerator, true));
    }
    let numerator = numerator.normalized();
    let denominator = denominator.normalized();
    for places in (10..=QUOTIENT_PLACES).rev() {
        if let Some(result) = divide_at(numerator, denominator, places) {
            return Ok(result);
        }
    }
    Ok(numerator.div(denominator, 10)?)
}

/// `n / d` at `places`, half to even; `None` on overflow.
fn divide_at(n: Dec, d: Dec, places: u32) -> Option<(Dec, bool)> {
    // n.m·10^-p ÷ d.m·10^-q = (n.m·10^(q+k-p) ÷ d.m)·10^-k
    let shift = i64::from(d.places) + i64::from(places) - i64::from(n.places);
    let pow = |e: i64| 10i128.checked_pow(u32::try_from(e).ok()?);
    let (num, den) = if shift >= 0 {
        (n.mantissa.checked_mul(pow(shift)?)?, d.mantissa)
    } else {
        (n.mantissa, d.mantissa.checked_mul(pow(-shift)?)?)
    };
    let quotient = num / den;
    let remainder = num % den;
    if remainder == 0 {
        return Some((Dec::new(quotient, places).normalized(), true));
    }
    let twice = remainder.unsigned_abs().checked_mul(2)?;
    let away = match twice.cmp(&den.unsigned_abs()) {
        std::cmp::Ordering::Greater => true,
        std::cmp::Ordering::Less => false,
        std::cmp::Ordering::Equal => quotient % 2 != 0,
    };
    let negative = (num < 0) != (den < 0);
    let rounded = match (away, negative) {
        (false, _) => quotient,
        (true, false) => quotient + 1,
        (true, true) => quotient - 1,
    };
    Some((Dec::new(rounded, places), false))
}

/// hledger's `divideAmountAndUpdatePrecision`: the amount divided by `n`,
/// shown with the quotient's own digits, at most eight.
pub(crate) fn divide_amount(amount: &Amount, n: Dec) -> Result<Amount> {
    let (quantity, _) = div(amount.quantity, n)?;
    let quantity = quantity.normalized();
    Ok(Amount {
        quantity,
        style: AmountStyle {
            precision: quantity.places.min(MAX_DISPLAY_PRECISION),
            ..amount.style.clone()
        },
        cost: None,
        lot: None,
        commodity_as_written: None,
        commodity: amount.commodity.clone(),
    })
}

/// A cost's per-unit form for an amount of `quantity` (hledger's
/// `amountCostToUnitCost`).
pub(crate) fn unit_cost(quantity: Dec, cost: &Cost) -> Result<Amount> {
    match cost.kind {
        CostKind::Unit => Ok(cost.amount.clone()),
        CostKind::Total => {
            // A total carries the amount's sign in hledger; Ledgeline stores
            // its magnitude, so divide by the magnitude.
            divide_amount(&cost.amount, quantity.abs()?)
        }
    }
}

/// The value an amount contributes to its transaction's balance (hledger's
/// `amountCost`): its transacted cost when it has one, else itself, lot
/// annotation included (a lot basis is not a cost; an inferred leg copies it).
pub(crate) fn transacted_value(amount: &Amount) -> Result<Amount> {
    match amount.cost.as_deref() {
        None => Ok(Amount {
            commodity_as_written: None,
            ..amount.clone()
        }),
        Some(cost) => {
            let quantity = match cost.kind {
                CostKind::Unit => mul(amount.quantity, cost.amount.quantity)?,
                CostKind::Total => {
                    let magnitude = cost.amount.quantity.abs()?;
                    if amount.quantity.mantissa < 0 {
                        magnitude.neg()?
                    } else {
                        magnitude
                    }
                }
            };
            // The product shows all its digits (hledger's `amountCost`).
            let mut value = plain(&cost.amount, quantity);
            value.style.precision = value.style.precision.max(quantity.places);
            Ok(value)
        }
    }
}

/// `amount`'s commodity and style with a new quantity, and no cost or lot.
pub(crate) fn plain(amount: &Amount, quantity: Dec) -> Amount {
    Amount {
        commodity: amount.commodity.clone(),
        quantity,
        style: amount.style.clone(),
        cost: None,
        lot: None,
        commodity_as_written: None,
    }
}

/// An amount with the quantity replaced and the display precision reset to
/// the quantity's own digits (hledger's `amountSetQuantity`, whose
/// NaturalPrecision shows every digit).
pub(crate) fn with_quantity(amount: &Amount, quantity: Dec) -> Amount {
    Amount {
        quantity,
        style: AmountStyle {
            precision: quantity.places,
            ..amount.style.clone()
        },
        ..amount.clone()
    }
}

/// hledger's `amountRoundedQuantity`: the quantity at its display precision.
pub(crate) fn rounded_quantity(amount: &Amount) -> Dec {
    amount.quantity.rounded_even(amount.style.precision)
}

/// hledger's `lotCostsMatch`: same commodity, and equal exactly, or one
/// equals the other at its display precision or at its own written places.
pub(crate) fn costs_match(x: &Amount, y: &Amount) -> bool {
    x.commodity == y.commodity
        && (x.quantity == y.quantity
            || x.quantity == rounded_quantity(y)
            || rounded_quantity(x) == y.quantity
            || x.quantity == y.quantity.rounded_even(x.quantity.places)
            || x.quantity.rounded_even(y.quantity.places) == y.quantity)
}

/// A sum of amounts, one per commodity and transacted cost, in hledger's
/// `MixedAmount` order: by commodity, then by cost commodity (no cost first),
/// a total cost before unit costs. A cost basis is not part of the key: the
/// first amount's basis stays.
#[derive(Debug, Clone, Default)]
pub(crate) struct Sum {
    entries: std::collections::BTreeMap<SumKey, Amount>,
}

/// [`Sum`]'s key.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct SumKey {
    commodity: Commodity,
    cost_commodity: Option<Commodity>,
    /// `None` without a cost, `Some(None)` for a total, `Some(Some(q))` for a
    /// unit cost of `q`.
    cost: Option<Option<Dec>>,
}

impl Sum {
    pub(crate) fn add(&mut self, amount: &Amount) -> Result<()> {
        let key = SumKey {
            commodity: amount.commodity.clone(),
            cost_commodity: amount
                .cost
                .as_ref()
                .map(|cost| cost.amount.commodity.clone()),
            cost: amount.cost.as_ref().map(|cost| match cost.kind {
                CostKind::Total => None,
                CostKind::Unit => Some(cost.amount.quantity.normalized()),
            }),
        };
        match self.entries.get_mut(&key) {
            Some(have) => {
                have.quantity = have.quantity.add(amount.quantity)?;
                have.style.precision = have.style.precision.max(amount.style.precision);
                if let (Some(sum), Some(more)) = (have.cost.as_deref_mut(), amount.cost.as_deref())
                    && sum.kind == CostKind::Total
                {
                    sum.amount.quantity = sum.amount.quantity.add(more.amount.quantity)?;
                }
            }
            None => {
                self.entries.insert(key, amount.clone());
            }
        }
        Ok(())
    }

    /// Every amount, in key order.
    pub(crate) fn all(&self) -> Vec<&Amount> {
        self.entries.values().collect()
    }

    /// The non-zero amounts (hledger's `amounts`), or every amount when all
    /// are zero.
    pub(crate) fn nonzero(&self) -> Vec<&Amount> {
        let nonzero: Vec<&Amount> = self
            .entries
            .values()
            .filter(|amount| !amount.quantity.is_zero())
            .collect();
        nonzero
    }

    /// Is every amount exactly zero?
    pub(crate) fn is_zero(&self) -> bool {
        self.entries
            .values()
            .all(|amount| amount.quantity.is_zero())
    }
}

/// An amount as hledger shows it in a lot name or message: the commodity on
/// its side, the quantity at exactly its display precision (half to even),
/// with its digit groups and decimal mark, and a minus after a left symbol
/// (`$-50`).
pub(crate) fn show_amount(amount: &Amount) -> String {
    show_amount_styled(amount, &amount.style)
}

/// [`show_amount`] without digit group marks, as hledger shows a lot's cost
/// in its name and its `{}` annotation (hledger #2882).
pub(crate) fn show_amount_ungrouped(amount: &Amount) -> String {
    let style = AmountStyle {
        digit_groups: None,
        ..amount.style.clone()
    };
    show_amount_styled(amount, &style)
}

fn show_amount_styled(amount: &Amount, style: &AmountStyle) -> String {
    let number = show_quantity(amount.quantity, style);
    let symbol = quoted_symbol(&amount.commodity.0);
    if symbol.is_empty() {
        return number;
    }
    let space = if style.spaced { " " } else { "" };
    match style.side {
        crate::model::CommoditySide::Left => format!("{symbol}{space}{number}"),
        crate::model::CommoditySide::Right => format!("{number}{space}{symbol}"),
    }
}

/// A quantity at exactly `style`'s precision.
pub(crate) fn show_quantity(quantity: Dec, style: &AmountStyle) -> String {
    let rounded = quantity.rounded_even(style.precision);
    let places = style.precision as usize;
    let padded = rounded.rounded(style.precision).unwrap_or(rounded);
    let digits = format!(
        "{:0>width$}",
        padded.mantissa.unsigned_abs(),
        width = places + 1
    );
    let (int_digits, frac_digits) = digits.split_at(digits.len() - places);
    let int_part = style.digit_groups.as_deref().map_or_else(
        || int_digits.to_string(),
        |groups| crate::display::group_digits(int_digits, groups),
    );
    let sign = if padded.mantissa < 0 { "-" } else { "" };
    if frac_digits.is_empty() {
        format!("{sign}{int_part}")
    } else {
        format!(
            "{sign}{int_part}{}{frac_digits}",
            style.decimal_mark.unwrap_or('.')
        )
    }
}

/// A commodity symbol, quoted when hledger would quote it.
fn quoted_symbol(symbol: &str) -> String {
    if symbol.is_empty() || symbol.chars().all(crate::parse::is_commodity_char) {
        symbol.to_string()
    } else {
        format!("\"{symbol}\"")
    }
}
