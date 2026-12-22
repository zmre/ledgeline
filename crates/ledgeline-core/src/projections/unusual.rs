//! Projected amounts that are far from what an account actually did.
//!
//! An extra zero typed on a projected mortgage payment moves every chart on
//! the Projections tab, and nothing in the table says which rule did it. This
//! module compares each recurring rule's monthly rate with the journal's own
//! recent months and reports the accounts where the two disagree by a wide
//! margin ([`Unusual`]), so the table can point at the rule.
//!
//! # The rules
//!
//! - **History** is the whole calendar months before the cutoff, at most
//!   [`HISTORY_MONTHS`] of them, and never a partial first month of the
//!   journal ([`RecentFlows`]). With fewer than [`MIN_HISTORY_MONTHS`] there is
//!   too little to judge, and nothing is reported. A closing entry, an opening
//!   balance and any other equity-settled entry are not flows, and are left
//!   out of it.
//! - **Each account is averaged over its own months**: the whole months since
//!   a flow first reached it or an account under it, within that history. A
//!   lease signed four months ago is read over its four months, not over a
//!   year it was mostly not paid in. Its first month counts whole, as the
//!   books hold all of it. An account is read over at least one cycle of the
//!   least frequent rule on it (a year for a yearly rule, a quarter for a
//!   quarterly one), since a single bill since the books began would
//!   otherwise be a year's spending read over a few months. Under
//!   [`MIN_HISTORY_MONTHS`] of its own, an account is new and is not judged.
//! - **What is checked** is every account an active, recurring FLOW line
//!   names, and every counter-account such a line states explicitly. Never an
//!   inferred default counter, a one-off, an asset row, an `=` rule or growth.
//!   Revenue (gains included), expense, liability and non-cash asset accounts
//!   are checked, by resolved TYPE ([`AccountTypes`]); cash, equity and
//!   untyped accounts are not.
//! - **A rule reads at its nominal rate**: its base amount times the number of
//!   times it fires in a year, over twelve ([`fires_per_year`]), whatever day
//!   it is phased on (`every 2 weeks` is always 26). A rule that ends soon
//!   still reads as its rate: the check is for a wrong amount, not for a plan
//!   that changes.
//! - **Only lines that run together add up.** Of the lines on one account in
//!   one commodity, those running on one day count: the cutoff, or the
//!   earliest day one of them starts when none runs at the cutoff. A step
//!   change counts one segment, whether its segments share a `; line:` tag or
//!   are plain hledger blocks one after the other, and two copies running at
//!   once still add up.
//! - **An account reads its whole subtree**, on both sides: the rules on it
//!   and under it, against the postings to it and under it.
//! - **Directions are compared apart.** An account's positive and negative
//!   flows are each compared with the same direction of its history, so a
//!   card's payments are measured against its past payments, not against a
//!   net change its charges cancel.
//! - **Only revenue and expense run backwards.** A rule the other way to all
//!   of an income or expense account's history ([`UnusualKind::Reversed`]) has
//!   its sign wrong. On an asset or a liability it is the normal next step:
//!   paying back a loan only ever borrowed on, withdrawing from savings only
//!   ever paid into. Those are still checked for high, low and doubled.
//! - **A rule twice over is doubled.** A copied rule, or a seeded rule left in
//!   beside a hand-written one, reads about twice the history: too little for
//!   [`UnusualKind::High`], so it is caught by its shape instead, two or more
//!   rules that EACH move most of the account's usual figure on their own
//!   ([`UnusualKind::Doubled`]).
//! - **Every comparison is exact.** Figures are fractions over their month
//!   counts ([`PerMonth`]) and the thresholds are cross-multiplied, so nothing
//!   is divided, and nothing rounded, until a figure is shown.
//!
//! # Each line's rate
//!
//! The same nominal rate, line by line, is what the list shows beside a rule
//! that is not monthly ([`LineRate`], [`line_rates`]): only the engine can
//! expand `every 2 weeks` or `every 15th day of month`, and a figure a person
//! reads should be the one the check judged.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Bound;

use crate::decimal::{Dec, DecError};
use crate::model::{AmountStyle, Commodity, PeriodKind, PeriodSpec, Posting, Transaction};
use crate::reports::ReportError;
use crate::reports::account_types::{AccountType, AccountTypes};
use crate::reports::budget::forecast_occurrences;
use crate::reports::cash_flow_statement::is_closing_entry;
use crate::reports::insights::is_bookkeeping_only;
use crate::reports::periods::{add_months, clamped_date, months_between, parts};

use super::{LineRole, Scenario, ScenarioLine, in_subtree};

/// The most whole months of history an account's usual figure is averaged
/// over: a year, so a yearly bill is in it once.
const HISTORY_MONTHS: u32 = 12;

/// The fewest whole months of history worth judging by. Under this, one odd
/// month would set an account's "usual" figure, so nothing is reported.
const MIN_HISTORY_MONTHS: u32 = 3;

/// The months after the cutoff a rule must be active in to be checked, and
/// the year its nominal frequency is counted over.
const RATE_MONTHS: u32 = 12;

/// A projected monthly figure at least this many times the usual one is
/// [`UnusualKind::High`]: an extra zero is ten times, a monthly rule carrying
/// a yearly amount twelve, and a real raise or a new lease rarely triples.
const HIGH_RATIO: Dec = Dec::new(3, 0);

/// A projected monthly figure at most the usual one divided by this (a third)
/// is [`UnusualKind::Low`]: the mirror of [`HIGH_RATIO`], which a dropped digit
/// (a tenth) or a yearly rule carrying a monthly amount (a twelfth) crosses.
const LOW_RATIO_DIVISOR: Dec = Dec::new(3, 0);

/// The least part of an account's usual figure one rule must move on its own,
/// beside another doing the same, for the account to be
/// [`UnusualKind::Doubled`]: three quarters.
///
/// A copy moves all of the usual figure twice, and a seeded rule left beside
/// the hand-written one it estimates moves about all of it each. Rules that
/// split an account between them (groceries and dining on `expenses:food`)
/// cannot both reach three quarters while together they are about the whole,
/// and a rule beside a small top-up is one rule, not two.
const DOUBLED_SHARE: Dec = Dec::new(75, 2);

/// The fewest rules that must each move [`DOUBLED_SHARE`] of an account's
/// usual figure for it to be [`UnusualKind::Doubled`]: a rule and its copy.
const DOUBLED_RULES: usize = 2;

/// The smallest gap worth reporting, as a fraction of the journal's monthly
/// expense outflow in the commodity: 1%. Below it a figure can be ten times off
/// and still not matter to the plan (a $2 account projected at $20).
const MATERIALITY: Dec = Dec::new(1, 2);

// ===========================================================================
// The verdict
// ===========================================================================

/// How a projected flow departs from the account's recent history.
///
/// Ordered as the wire lists them for one account and commodity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum UnusualKind {
    /// At least three times the usual monthly figure.
    High,
    /// At most a third of it.
    Low,
    /// The opposite way to everything the account did over those months:
    /// income written with an expense's sign, or the reverse. Only on a
    /// revenue (gain included) or expense account.
    Reversed,
    /// Under three times the usual figure, but made of two or more rules
    /// that each move at least three quarters of it on their own: a rule
    /// copied, or a seeded rule beside a hand-written one.
    Doubled,
}

impl UnusualKind {
    /// The wire spelling.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::High => "high",
            Self::Low => "low",
            Self::Reversed => "reversed",
            Self::Doubled => "doubled",
        }
    }
}

/// One account whose projected monthly flow is far from its recent history.
///
/// Both figures are MONTHLY, carry the journal's own sign, and are one
/// direction of the account's flows (its positive amounts, or its negative
/// ones), never their net. They are rounded to the commodity's display
/// precision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unusual {
    /// The account checked: one a recurring line or its explicit counter
    /// names, read with its subaccounts.
    pub account: String,
    pub commodity: Commodity,
    pub kind: UnusualKind,
    /// What the scenario's recurring lines move through `account` per month,
    /// at their nominal frequency.
    pub projected: Dec,
    /// The account's monthly average over `months`, in `projected`'s direction;
    /// the opposite direction for [`UnusualKind::Reversed`].
    pub usual: Dec,
    /// The whole months of history averaged: the account's own, since a flow
    /// first reached its subtree, and never fewer than a cycle of its least
    /// frequent rule nor more than the journal's window.
    pub months: u32,
    /// The rules ([`ScenarioLine::group`]) whose lines make up `projected`,
    /// sorted: every one of them, for [`UnusualKind::Doubled`] too, not only
    /// the rules that each reach three quarters of `usual`.
    pub groups: Vec<String>,
}

// ===========================================================================
// History: the real side
// ===========================================================================

/// Which sign of an account's flows a figure is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Direction {
    Positive,
    Negative,
}

impl Direction {
    /// The direction of a non-zero quantity; `None` for zero, which moves
    /// nothing either way.
    fn of(quantity: Dec) -> Option<Self> {
        match quantity.mantissa.signum() {
            1 => Some(Self::Positive),
            -1 => Some(Self::Negative),
            _ => None,
        }
    }

    const fn opposite(self) -> Self {
        match self {
            Self::Positive => Self::Negative,
            Self::Negative => Self::Positive,
        }
    }
}

/// One commodity's flows through an account, summed by sign.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Sides {
    positive: Dec,
    negative: Dec,
}

impl Sides {
    const ZERO: Self = Self {
        positive: Dec::zero(),
        negative: Dec::zero(),
    };

    fn get(self, direction: Direction) -> Dec {
        match direction {
            Direction::Positive => self.positive,
            Direction::Negative => self.negative,
        }
    }

    /// Add one amount to the side its sign picks.
    fn add(&mut self, quantity: Dec) -> Result<(), DecError> {
        match Direction::of(quantity) {
            Some(Direction::Positive) => self.positive = self.positive.add(quantity)?,
            Some(Direction::Negative) => self.negative = self.negative.add(quantity)?,
            None => {}
        }
        Ok(())
    }

    fn absorb(&mut self, other: Self) -> Result<(), DecError> {
        self.positive = self.positive.add(other.positive)?;
        self.negative = self.negative.add(other.negative)?;
        Ok(())
    }
}

/// What the real journal did over the whole months before a cutoff: every
/// account's flows, split by sign, read once per journal and cutoff.
///
/// An edit re-runs the projection on every keystroke, so this is what a cached
/// real side keeps ([`super::RealSide`]) and the full scan ([`super::project`])
/// builds from the same transactions. An account's subtree is rolled up when
/// it is asked for, never stored.
///
/// # What is read
///
/// - **The window** is `[from, to)`: `to` is the first day of the cutoff's
///   month (the cutoff itself on a monthly projection); `from` is
///   [`HISTORY_MONTHS`] before it, or the first WHOLE month of the journal if
///   that is later. A journal whose first posting is on the 3rd starts the
///   month after, so a partial month never drags an average down; one whose
///   first posting is on the 1st starts that day.
/// - **Postings, not transactions**: each posting by its own date (a
///   `; date:` tag included), each amount as written, no valuation. Virtual
///   postings count, as hledger counts them.
/// - **Closing entries are left out** ([`is_closing_entry`]): a year-end close
///   moves a year of income and expense into equity in one day, which is not
///   a flow, and would otherwise read as a month of the opposite sign.
/// - **So are opening entries**, and every other entry settled against equity
///   with no revenue or expense leg ([`is_bookkeeping_only`]): an opening
///   balance, an `equity:adjustment` reconcile, a conversion pair written with
///   its equity legs. An account brought onto the books with $50,000 in it
///   holds a balance, not a month's contribution, and read as a flow it would
///   make the contributions actually planned look a tenth of usual.
/// - **Each account's first flow**, before `to` and in the window or older,
///   with the same entries left out and a posting that moves nothing not
///   counted: where an account's own months start ([`RecentFlows::months_of`]).
///   The window's flows are its own, because an account has none before it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RecentFlows {
    /// Whole months in the window.
    months: u32,
    /// Account as posted → commodity → its flows in the window. Empty under
    /// [`MIN_HISTORY_MONTHS`].
    flows: BTreeMap<String, BTreeMap<Commodity, Sides>>,
    /// Account as posted → the month of its first flow, counted from the
    /// window's first (0 for one before the window). Empty under
    /// [`MIN_HISTORY_MONTHS`].
    first: BTreeMap<String, u32>,
    /// The places each commodity is shown with ([`display_places`]).
    places: BTreeMap<Commodity, u32>,
}

/// The places each commodity is shown with, as the journal styles it: a
/// `commodity` directive's precision (the last one wins), else the most places
/// any amount of it is WRITTEN with. An elided amount was inferred and a
/// generated posting was never written, so neither says anything about style;
/// counting them would show `$1,868.7500` because a conversion's inferred leg
/// carries the rate's four places.
fn display_places(
    styles: &[(Commodity, AmountStyle)],
    txns: &[Transaction],
) -> BTreeMap<Commodity, u32> {
    let declared: BTreeMap<&Commodity, u32> = styles
        .iter()
        .map(|(commodity, style)| (commodity, style.precision))
        .collect();
    let mut places: BTreeMap<Commodity, u32> = declared
        .iter()
        .map(|(commodity, precision)| ((*commodity).clone(), *precision))
        .collect();
    for amount in txns
        .iter()
        .flat_map(|txn| &txn.postings)
        .filter(|posting| !posting.elided && posting.generated.is_none())
        .flat_map(|posting| &posting.amounts)
        .filter(|amount| !declared.contains_key(&amount.commodity))
    {
        let shown = places.entry(amount.commodity.clone()).or_insert(0);
        *shown = (*shown).max(amount.style.precision);
    }
    places
}

/// The values `map` holds for `root` and every account under it.
///
/// A range scan: every name under `root` sorts contiguously after it, and
/// [`in_subtree`] steps over the siblings that merely share its letters
/// (`expenses:rent-old` beside `expenses:rent`).
fn subtree_of<'m, 'r, V>(
    map: &'m BTreeMap<String, V>,
    root: &'r str,
) -> impl Iterator<Item = &'m V> + 'r
where
    'm: 'r,
{
    map.range::<str, _>((Bound::Included(root), Bound::Unbounded))
        .take_while(move |(account, _)| account.starts_with(root))
        .filter(move |(account, _)| in_subtree(account, root))
        .map(|(_, value)| value)
}

/// The date a posting counts on: its own, else its transaction's.
fn posting_date<'a>(txn: &'a Transaction, posting: &'a Posting) -> &'a str {
    posting.date.as_deref().unwrap_or(&txn.date)
}

/// The first day of `date`'s month.
fn month_start(date: &str) -> String {
    let (year, month, _) = parts(date);
    clamped_date(year, month, 1)
}

impl RecentFlows {
    /// Read the window before `cutoff` off `txns` (in any order), under the
    /// journal's declared commodity `styles`.
    ///
    /// # Errors
    /// [`ReportError`] on decimal overflow.
    pub(crate) fn scan(
        txns: &[Transaction],
        cutoff: &str,
        types: &AccountTypes,
        styles: &[(Commodity, AmountStyle)],
    ) -> Result<Self, ReportError> {
        let places = display_places(styles, txns);
        let first = txns
            .iter()
            .flat_map(|txn| {
                txn.postings
                    .iter()
                    .map(move |posting| posting_date(txn, posting))
            })
            .min();
        let to = month_start(cutoff);
        let months = first.map_or(0, |first| {
            let (year, month, day) = parts(first);
            let first_whole = if day == 1 {
                clamped_date(year, month, 1)
            } else {
                clamped_date(year, month + 1, 1)
            };
            let from = first_whole.max(add_months(&to, -i64::from(HISTORY_MONTHS)));
            u32::try_from(months_between(&from, &to)).unwrap_or(0)
        });
        if months < MIN_HISTORY_MONTHS {
            return Ok(Self {
                months,
                flows: BTreeMap::new(),
                first: BTreeMap::new(),
                places,
            });
        }
        let from = add_months(&to, -i64::from(months));
        let (from, to) = (from.as_str(), to.as_str());

        // Keyed by borrowed names while summing, owned once at the end so the
        // maps can outlive the journal (the real-side cache).
        let mut flows: BTreeMap<&str, BTreeMap<Commodity, Sides>> = BTreeMap::new();
        // Each account's earliest flow before `to`, in the window or older.
        let mut first: BTreeMap<&str, &str> = BTreeMap::new();
        for txn in txns {
            let mut before = txn
                .postings
                .iter()
                .filter(|posting| posting_date(txn, posting) < to)
                .peekable();
            if before.peek().is_none()
                || is_closing_entry(txn, types)
                || is_bookkeeping_only(txn, types)
            {
                continue;
            }
            for posting in before {
                let date = posting_date(txn, posting);
                if posting
                    .amounts
                    .iter()
                    .any(|amount| !amount.quantity.is_zero())
                {
                    first
                        .entry(posting.account.0.as_str())
                        .and_modify(|seen| *seen = (*seen).min(date))
                        .or_insert(date);
                }
                if date < from {
                    continue;
                }
                let account = flows.entry(posting.account.0.as_str()).or_default();
                for amount in &posting.amounts {
                    account
                        .entry(amount.commodity.clone())
                        .or_insert(Sides::ZERO)
                        .add(amount.quantity)?;
                }
            }
        }
        Ok(Self {
            months,
            flows: flows
                .into_iter()
                .map(|(account, sides)| (account.to_string(), sides))
                .collect(),
            first: first
                .into_iter()
                .map(|(account, date)| {
                    let offset = months_between(from, &month_start(date)).max(0);
                    (account.to_string(), u32::try_from(offset).unwrap_or(0))
                })
                .collect(),
            places,
        })
    }

    /// The places `commodity` is shown with ([`display_places`]), else
    /// `fallback` for one the journal neither declares nor writes.
    fn places_or(&self, commodity: &Commodity, fallback: u32) -> u32 {
        self.places.get(commodity).copied().unwrap_or(fallback)
    }

    /// `root`'s flows with every subaccount's, per commodity.
    fn subtree(&self, root: &str) -> Result<BTreeMap<&Commodity, Sides>, DecError> {
        let mut total: BTreeMap<&Commodity, Sides> = BTreeMap::new();
        for by_commodity in subtree_of(&self.flows, root) {
            for (commodity, sides) in by_commodity {
                total
                    .entry(commodity)
                    .or_insert(Sides::ZERO)
                    .absorb(*sides)?;
            }
        }
        Ok(total)
    }

    /// The whole months `root`'s usual figure is averaged over: those since
    /// the first month a flow reached its subtree, at least `floor`, and
    /// never more than the window. 0 when none ever did.
    fn months_of(&self, root: &str, floor: u32) -> u32 {
        subtree_of(&self.first, root).min().map_or(0, |&offset| {
            self.months
                .saturating_sub(offset)
                .max(floor)
                .min(self.months)
        })
    }

    /// Per commodity, the positive postings to expense-typed accounts: the
    /// window's spending, which [`MATERIALITY`] is a fraction of.
    fn spending(&self, types: &AccountTypes) -> Result<BTreeMap<&Commodity, Dec>, DecError> {
        let mut total: BTreeMap<&Commodity, Dec> = BTreeMap::new();
        for (_, by_commodity) in self
            .flows
            .iter()
            .filter(|(account, _)| types.is_type(account, AccountType::Expense))
        {
            for (commodity, sides) in by_commodity {
                let sum = total.entry(commodity).or_insert(Dec::zero());
                *sum = sum.add(sides.positive)?;
            }
        }
        Ok(total)
    }
}

// ===========================================================================
// Exact monthly figures
// ===========================================================================

/// A monthly figure as the exact fraction `total / months`.
///
/// A projected rate is a year's flow over twelve and a usual figure a window's
/// over its months; holding both as fractions lets every threshold be
/// cross-multiplied, so a ratio of exactly three is three.
#[derive(Debug, Clone, Copy)]
struct PerMonth {
    total: Dec,
    months: u32,
}

/// A month count as a decimal factor.
fn count(months: u32) -> Dec {
    Dec::new(i128::from(months), 0)
}

impl PerMonth {
    const NOTHING: Self = Self {
        total: Dec::zero(),
        months: 1,
    };

    fn is_zero(self) -> bool {
        self.total.is_zero()
    }

    /// `|self| ≥ factor × |other|`.
    fn at_least(self, factor: Dec, other: Self) -> Result<bool, DecError> {
        let left = self.total.abs()?.mul(count(other.months))?;
        let right = other.total.abs()?.mul(factor)?.mul(count(self.months))?;
        Ok(left >= right)
    }

    /// `self − other`, over the product of the two month counts.
    fn minus(self, other: Self) -> Result<Self, DecError> {
        Ok(Self {
            total: self
                .total
                .mul(count(other.months))?
                .sub(other.total.mul(count(self.months))?)?,
            months: self
                .months
                .checked_mul(other.months)
                .ok_or(DecError::Overflow)?,
        })
    }

    /// The figure at exactly `places` decimals, rounded half to even.
    fn shown(self, places: u32) -> Result<Dec, DecError> {
        let (quotient, _) = self.total.div(count(self.months), places)?;
        quotient.rounded(places)
    }
}

/// The verdict on one direction of one account in one commodity, and the
/// history figure it is measured against; `None` when nothing looks wrong.
///
/// - No history this way but some the other way: the rule runs backwards
///   ([`UnusualKind::Reversed`]), measured against the other way.
/// - No history either way: a new account, which has nothing to be unusual
///   against.
/// - Otherwise the ratio decides; failing both ratios, `shares` (each rule's
///   own part of `projected`) can still make it [`UnusualKind::Doubled`]. A
///   figure that is three times its history AND made of two copies is
///   [`UnusualKind::High`]: the bigger fault is the one named. Only a gap of
///   at least `materiality` is reported, whichever kind it is.
fn verdict(
    projected: PerMonth,
    shares: &[PerMonth],
    usual: PerMonth,
    opposite: PerMonth,
    materiality: PerMonth,
) -> Result<Option<(UnusualKind, PerMonth)>, DecError> {
    let one = Dec::new(1, 0);
    if usual.is_zero() {
        let reversed = !opposite.is_zero() && projected.at_least(one, materiality)?;
        return Ok(reversed.then_some((UnusualKind::Reversed, opposite)));
    }
    let kind = if projected.at_least(HIGH_RATIO, usual)? {
        UnusualKind::High
    } else if usual.at_least(LOW_RATIO_DIVISOR, projected)? {
        UnusualKind::Low
    } else if is_doubled(shares, usual)? {
        UnusualKind::Doubled
    } else {
        return Ok(None);
    };
    let material = projected.minus(usual)?.at_least(one, materiality)?;
    Ok(material.then_some((kind, usual)))
}

/// Whether at least [`DOUBLED_RULES`] of `shares`, one per rule, each move
/// [`DOUBLED_SHARE`] of `usual` or more, exactly ([`PerMonth::at_least`]).
fn is_doubled(shares: &[PerMonth], usual: PerMonth) -> Result<bool, DecError> {
    let whole = shares.iter().try_fold(0_usize, |whole, share| {
        Ok::<_, DecError>(whole + usize::from(share.at_least(DOUBLED_SHARE, usual)?))
    })?;
    Ok(whole >= DOUBLED_RULES)
}

// ===========================================================================
// The scenario side
// ===========================================================================

/// Whether `line` is a recurring flow: a flow row whose period actually
/// repeats. A single-date rule (`~ 2027-03-01`, the table's one-off) and
/// `~ 2027-03` are [`PeriodKind::Once`]; a period this engine cannot
/// enumerate fires never; an asset row states a balance, not a flow.
fn is_recurring_flow(line: &ScenarioLine) -> bool {
    line.role == LineRole::Flow
        && matches!(
            line.period.kind,
            PeriodKind::Every { .. } | PeriodKind::Anchored { .. } | PeriodKind::Annual { .. }
        )
}

/// The later of `period`'s `from` and `cutoff`: where it starts mattering.
fn effective_start<'a>(period: &'a PeriodSpec, cutoff: &'a str) -> &'a str {
    period
        .start
        .as_deref()
        .filter(|from| *from > cutoff)
        .unwrap_or(cutoff)
}

/// Whether `period`'s bounds meet `[cutoff, horizon)`; its `to` is exclusive.
fn active_within(period: &PeriodSpec, cutoff: &str, horizon: &str) -> bool {
    let end = period
        .end
        .as_deref()
        .filter(|to| *to < horizon)
        .unwrap_or(horizon);
    effective_start(period, cutoff) < end
}

/// Whether `period` is running on `cutoff` itself.
fn runs_at(period: &PeriodSpec, cutoff: &str) -> bool {
    period.start.as_deref().is_none_or(|from| from <= cutoff)
        && period.end.as_deref().is_none_or(|to| to > cutoff)
}

/// The lines whose rates count: recurring flows active in `[cutoff, horizon)`,
/// one segment per [`ScenarioLine::id`], and of the lines on one account in
/// one commodity only those that run together.
///
/// The segments of a step change follow one another in time; adding them up
/// would read a raise as a doubling. Two passes keep one:
///
/// 1. **By id.** Segments a save tied together share an id across groups. The
///    segment that counts is the one running at the cutoff, else the earliest
///    to start (file order breaks a tie).
/// 2. **By account and commodity.** A raise written as plain hledger, one
///    block `to` a date and another `from` it, has no shared id. Each line's
///    account and commodity is read on ONE day: the cutoff when any of its
///    lines runs then, else the earliest day one of them starts. Only the
///    lines running that day count. Lines that never run at once cannot add
///    up to a doubling, and one added later in the year is not in the
///    history it is compared with either.
///
/// Lines running at once all count: the principal and interest legs of one
/// rule, two rules splitting an account, and a rule beside its copy, which is
/// what [`UnusualKind::Doubled`] is for.
fn counted_lines<'a>(
    lines: &'a [ScenarioLine],
    cutoff: &str,
    horizon: &str,
) -> Vec<&'a ScenarioLine> {
    let eligible: Vec<&ScenarioLine> = lines
        .iter()
        .filter(|line| is_recurring_flow(line) && active_within(&line.period, cutoff, horizon))
        .collect();
    let mut ranked: Vec<(&str, bool, &str, usize, &str)> = eligible
        .iter()
        .enumerate()
        .map(|(position, line)| {
            (
                line.id.as_str(),
                !runs_at(&line.period, cutoff),
                effective_start(&line.period, cutoff),
                position,
                line.group.as_str(),
            )
        })
        .collect();
    ranked.sort_unstable();
    let mut segment: BTreeMap<&str, &str> = BTreeMap::new();
    for (id, _, _, _, group) in ranked {
        segment.entry(id).or_insert(group);
    }
    let one_per_id: Vec<&ScenarioLine> = eligible
        .into_iter()
        .filter(|line| segment.get(line.id.as_str()) == Some(&line.group.as_str()))
        .collect();
    // Every eligible line runs from its effective start (its `to` is past
    // it), and one running at the cutoff starts there: so the earliest start
    // is the cutoff exactly when a line runs then.
    let mut reference: BTreeMap<(&str, &Commodity), &str> = BTreeMap::new();
    for line in &one_per_id {
        let start = effective_start(&line.period, cutoff);
        reference
            .entry((line.account.0.as_str(), &line.amount.commodity))
            .and_modify(|day| *day = (*day).min(start))
            .or_insert(start);
    }
    one_per_id
        .into_iter()
        .filter(|line| {
            reference
                .get(&(line.account.0.as_str(), &line.amount.commodity))
                .is_some_and(|day| runs_at(&line.period, day))
        })
        .collect()
}

/// How many times `period` fires in a year, whatever day it is phased on.
///
/// The forecast's own expansion ([`forecast_occurrences`], phased as the
/// forecast phases it) of the period with its `to` dropped, from the later of
/// `cutoff` and its `from`: so a loan ending in three months still reads at
/// its monthly rate.
///
/// The year is counted from the FIRST FIRING on or after that start: the
/// firings after it, up to and including its anniversary. A year from any
/// other day holds the firings of a fortnightly rule phased a day after it
/// twice over, its first and its anniversary, and would read `every 2 weeks`
/// as 27 and `weekly` as 53; counted from a firing, every phase reads 26 and
/// 52 (and `monthly` 12, `yearly` 1), a leap year included. A period with no
/// firing in the year after its start reads 0.
fn fires_per_year(period: &PeriodSpec, cutoff: &str) -> Result<usize, ReportError> {
    let unbounded = PeriodSpec {
        end: None,
        ..period.clone()
    };
    let year_from = |from: &str| {
        forecast_occurrences(from, &add_months(from, i64::from(RATE_MONTHS)), &unbounded)
    };
    let Some(first) = year_from(effective_start(period, cutoff))?
        .into_iter()
        .min()
    else {
        return Ok(0);
    };
    Ok(year_from(&first)?
        .into_iter()
        .filter(|date| *date > first)
        .count())
}

/// What one counted line moves through one account in a year: its base
/// amount times [`fires_per_year`], negated on its explicit counter.
#[derive(Debug, Clone, Copy)]
struct Contribution<'a> {
    account: &'a str,
    commodity: &'a Commodity,
    per_year: Dec,
    /// Its line's [`fires_per_year`], for [`cycle_months`].
    fires: u32,
    group: &'a str,
}

/// The whole months one cycle of a rule firing `fires` times a year takes: a
/// year for a yearly rule, a quarter for a quarterly one, a month for one
/// firing monthly or more often.
fn cycle_months(fires: u32) -> u32 {
    RATE_MONTHS.div_ceil(fires.max(1))
}

/// `line`'s nominal year: the times its period fires ([`fires_per_year`]) and
/// its base amount times that. Growth is ignored: the base amount is what was
/// typed. The one figure both the check and [`line_rates`] read.
fn nominal_year(line: &ScenarioLine, cutoff: &str) -> Result<(u32, Dec), ReportError> {
    // A year holds at most 366 days, so a count past `u32` cannot happen.
    let fires = u32::try_from(fires_per_year(&line.period, cutoff)?).unwrap_or(u32::MAX);
    Ok((fires, line.amount.quantity.mul(count(fires))?))
}

/// `line`'s contributions: to its own account, and the opposite to its
/// counter-account when it states one, at its [`nominal_year`]. A line that
/// never fires contributes nothing.
fn contributions_of<'a>(
    line: &'a ScenarioLine,
    cutoff: &str,
) -> Result<Vec<Contribution<'a>>, ReportError> {
    let (fires, per_year) = nominal_year(line, cutoff)?;
    if per_year.is_zero() {
        return Ok(Vec::new());
    }
    let own = Contribution {
        account: &line.account.0,
        commodity: &line.amount.commodity,
        per_year,
        fires,
        group: &line.group,
    };
    let counter = line
        .counter
        .as_ref()
        .map(|counter| {
            Ok::<_, DecError>(Contribution {
                account: &counter.0,
                per_year: per_year.neg()?,
                ..own
            })
        })
        .transpose()?;
    Ok(std::iter::once(own).chain(counter).collect())
}

/// Whether an account is one the check runs on, by its resolved type.
///
/// Cash is where every rule's money lands, so its history is the whole
/// household; equity (conversion included) is bookkeeping, not a flow; an
/// untyped account has no meaning to measure against.
fn is_checked_account(types: &AccountTypes, account: &str) -> bool {
    match types.resolve(account) {
        Some(
            AccountType::Asset
            | AccountType::Liability
            | AccountType::Revenue
            | AccountType::Gain
            | AccountType::Expense,
        ) => true,
        Some(AccountType::Cash | AccountType::Equity | AccountType::Conversion) | None => false,
    }
}

/// One direction of what the scenario moves through an account, rule by rule.
#[derive(Debug, Clone)]
struct Planned<'a> {
    /// Every counted line's contribution summed: the account's figure.
    per_year: Dec,
    /// Each rule's ([`ScenarioLine::group`]) own part of `per_year`, which
    /// [`UnusualKind::Doubled`] reads. Every part has `per_year`'s sign: a
    /// contribution is filed under its own direction, so a rule's lines in the
    /// other direction are in the other [`Planned`].
    by_group: BTreeMap<&'a str, Dec>,
}

/// Per commodity and direction, the contributions to `root` and under it.
fn planned_in<'a>(
    root: &str,
    contributions: &[Contribution<'a>],
) -> Result<BTreeMap<(&'a Commodity, Direction), Planned<'a>>, DecError> {
    let mut planned: BTreeMap<(&Commodity, Direction), Planned> = BTreeMap::new();
    for contribution in contributions
        .iter()
        .filter(|contribution| in_subtree(contribution.account, root))
    {
        let Some(direction) = Direction::of(contribution.per_year) else {
            continue;
        };
        let entry = planned
            .entry((contribution.commodity, direction))
            .or_insert_with(|| Planned {
                per_year: Dec::zero(),
                by_group: BTreeMap::new(),
            });
        entry.per_year = entry.per_year.add(contribution.per_year)?;
        let share = entry
            .by_group
            .entry(contribution.group)
            .or_insert(Dec::zero());
        *share = share.add(contribution.per_year)?;
    }
    Ok(planned)
}

/// The smallest monthly gap worth reporting in each commodity.
struct Materiality<'a> {
    /// [`RecentFlows::spending`].
    spending: BTreeMap<&'a Commodity, Dec>,
    months: u32,
    /// Per commodity, the positive per-year contributions to expense accounts:
    /// what the scenario itself plans to spend.
    planned: BTreeMap<&'a Commodity, Dec>,
}

impl<'a> Materiality<'a> {
    fn new(
        recent: &'a RecentFlows,
        contributions: &[Contribution<'a>],
        types: &AccountTypes,
    ) -> Result<Self, DecError> {
        let mut planned: BTreeMap<&Commodity, Dec> = BTreeMap::new();
        for contribution in contributions.iter().filter(|contribution| {
            contribution.per_year.mantissa > 0
                && types.is_type(contribution.account, AccountType::Expense)
        }) {
            let sum = planned.entry(contribution.commodity).or_insert(Dec::zero());
            *sum = sum.add(contribution.per_year)?;
        }
        Ok(Self {
            spending: recent.spending(types)?,
            months: recent.months,
            planned,
        })
    }

    /// [`MATERIALITY`] of the window's monthly spending in `commodity`, or of
    /// the scenario's when the journal spent none in it.
    fn of(&self, commodity: &Commodity) -> Result<PerMonth, DecError> {
        let nonzero = |sum: Option<&Dec>| sum.copied().filter(|sum| !sum.is_zero());
        if let Some(spent) = nonzero(self.spending.get(commodity)) {
            return Ok(PerMonth {
                total: spent.mul(MATERIALITY)?,
                months: self.months,
            });
        }
        nonzero(self.planned.get(commodity)).map_or(Ok(PerMonth::NOTHING), |planned| {
            Ok(PerMonth {
                total: planned.mul(MATERIALITY)?,
                months: RATE_MONTHS,
            })
        })
    }
}

/// Every account whose projected monthly flow is far from its recent
/// history, sorted by account, then commodity, then kind.
///
/// `scenario` is read as the engine reads it ([`Scenario::active`]): a
/// disabled entry never reaches a number. `cutoff` is the projection's first
/// day, and `recent` must have been scanned for it.
///
/// # Errors
/// [`ReportError`] on decimal overflow or period math.
pub(crate) fn unusual_amounts(
    scenario: &Scenario,
    recent: &RecentFlows,
    types: &AccountTypes,
    cutoff: &str,
) -> Result<Vec<Unusual>, ReportError> {
    if recent.months < MIN_HISTORY_MONTHS {
        return Ok(Vec::new());
    }
    let scenario = super::forecast::active(scenario);
    let horizon = add_months(cutoff, i64::from(RATE_MONTHS));
    let contributions: Vec<Contribution> = counted_lines(&scenario.lines, cutoff, &horizon)
        .into_iter()
        .map(|line| contributions_of(line, cutoff))
        .collect::<Result<Vec<_>, _>>()?
        .concat();
    let checked: BTreeSet<&str> = contributions
        .iter()
        .map(|contribution| contribution.account)
        .filter(|account| is_checked_account(types, account))
        .collect();
    let materiality = Materiality::new(recent, &contributions, types)?;

    let mut found = Vec::new();
    for account in checked {
        // A yearly rule's account is read over a year at least, whatever its
        // own months: one bill since the books began would otherwise be its
        // whole history.
        let floor = contributions
            .iter()
            .filter(|contribution| in_subtree(contribution.account, account))
            .map(|contribution| cycle_months(contribution.fires))
            .max()
            .unwrap_or(1);
        let months = recent.months_of(account, floor);
        if months < MIN_HISTORY_MONTHS {
            continue;
        }
        let history = recent.subtree(account)?;
        // A flow the other way is a wrong sign only where flows run one way.
        let reversible = types.is_type(account, AccountType::Revenue)
            || types.is_type(account, AccountType::Expense);
        for ((commodity, direction), planned) in planned_in(account, &contributions)? {
            let sides = history.get(commodity).copied().unwrap_or(Sides::ZERO);
            let projected = PerMonth {
                total: planned.per_year,
                months: RATE_MONTHS,
            };
            let past = |direction| PerMonth {
                total: sides.get(direction),
                months,
            };
            let shares: Vec<PerMonth> = planned
                .by_group
                .values()
                .map(|&total| PerMonth {
                    total,
                    months: RATE_MONTHS,
                })
                .collect();
            // With no other way to compare against, `verdict` never says
            // reversed.
            let opposite = if reversible {
                past(direction.opposite())
            } else {
                PerMonth::NOTHING
            };
            let Some((kind, usual)) = verdict(
                projected,
                &shares,
                past(direction),
                opposite,
                materiality.of(commodity)?,
            )?
            else {
                continue;
            };
            let places = recent.places_or(commodity, planned.per_year.places);
            found.push(Unusual {
                account: account.to_string(),
                commodity: commodity.clone(),
                kind,
                projected: projected.shown(places)?,
                usual: usual.shown(places)?,
                months,
                groups: planned.by_group.into_keys().map(str::to_string).collect(),
            });
        }
    }
    // Stable: two verdicts of one kind on one account and commodity keep
    // their direction order, positive first.
    found.sort_by(|a, b| {
        a.account
            .cmp(&b.account)
            .then_with(|| a.commodity.cmp(&b.commodity))
            .then(a.kind.cmp(&b.kind))
    });
    Ok(found)
}

// ===========================================================================
// Each line's rate
// ===========================================================================

/// One recurring line's nominal rate: how many times its period fires in a
/// year, and what that comes to a month.
///
/// What the list shows beside a rule that is not monthly (`every 2 weeks`
/// `$4,000.00` reads `≈ $8,666.67/mo`), because the client cannot expand
/// `every 2 weeks` or `every 15th day of month` itself; and the rate the
/// unusual-amount check compares, so the figure shown is the one judged.
///
/// # Which line
///
/// `(group, line)` names one line for every scenario Ledgeline reads or
/// writes itself: a file's untagged posting gets the positional id
/// `<group>:<posting>` (an explicit posting holds exactly one amount, so one
/// line), a save writes a `; line:` tag only to tie a step change's segments
/// together, and those sit in different rules, and the table gives a copied
/// rule's lines fresh ids. Nothing ENFORCES it: a hand-written `~` block that
/// states one `; line:` tag on two of its postings, or a client that sends two
/// lines of one rule under one id, gets one entry per line, in scenario
/// order, sharing the pair.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineRate {
    /// The line's rule ([`ScenarioLine::group`]).
    pub group: String,
    /// The line ([`ScenarioLine::id`]).
    pub line: String,
    /// The times its period fires in the twelve months after it starts
    /// mattering (the cutoff, or its own `from` if later), its `to` ignored
    /// and its first day not counted: `weekly` 52, `every 2 weeks` 26,
    /// `monthly` 12, `quarterly` 4, `yearly` 1. Never zero.
    pub fires_per_year: u32,
    /// The base amount (growth ignored) times `fires_per_year`, over twelve,
    /// in the line's own commodity and sign, rounded half to even to the
    /// commodity's display places.
    pub per_month: Dec,
}

/// Every recurring flow line's [`LineRate`], in scenario order.
///
/// - **Which lines**: each [`is_recurring_flow`] line of the scenario as the
///   engine reads it ([`Scenario::active`]), so never a disabled entry, a
///   one-off, an asset row or an `=` rule (which is not a line at all). Not
///   only the lines the check counts ([`counted_lines`]): a rule that ended
///   before `cutoff`, or starts years after it, still has its rate, and each
///   segment of a step change has its own.
/// - **The rate** is the [`nominal_year`] from `cutoff`, exact until the one
///   rounding ([`PerMonth::shown`]) to the places `recent` shows the commodity
///   with, else the amount's own precision for a commodity the journal never
///   writes.
/// - **A period that never fires** gives no entry: there is no month of it to
///   show. A recurring kind always fires, so this is a guard.
///
/// No history is read, only `recent`'s display places, which it has whatever
/// its months: so a backtest and a journal with under [`MIN_HISTORY_MONTHS`]
/// have every rate.
///
/// # Errors
/// [`ReportError`] on decimal overflow or period math.
pub(crate) fn line_rates(
    scenario: &Scenario,
    recent: &RecentFlows,
    cutoff: &str,
) -> Result<Vec<LineRate>, ReportError> {
    super::forecast::active(scenario)
        .lines
        .iter()
        .filter(|line| is_recurring_flow(line))
        .map(|line| line_rate(line, recent, cutoff))
        .filter_map(Result::transpose)
        .collect()
}

/// One line's [`LineRate`], `None` when its period never fires.
fn line_rate(
    line: &ScenarioLine,
    recent: &RecentFlows,
    cutoff: &str,
) -> Result<Option<LineRate>, ReportError> {
    let (fires, per_year) = nominal_year(line, cutoff)?;
    if fires == 0 {
        return Ok(None);
    }
    let places = recent.places_or(&line.amount.commodity, line.amount.style.precision);
    let per_month = PerMonth {
        total: per_year,
        months: RATE_MONTHS,
    }
    .shown(places)?;
    Ok(Some(LineRate {
        group: line.group.clone(),
        line: line.id.clone(),
        fires_per_year: fires,
        per_month,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse::parse_period_spec;
    use crate::projections::serialize::scenario_from_text;
    use crate::reports::{account_decls, declared_types};

    /// The first projected day of every test below: a whole year of
    /// [`household`] history sits before it.
    const CUTOFF: &str = "2026-10-01";

    const DECLARATIONS: &str = "\
commodity $1,000.00
commodity 1,000.00 EUR

account assets:checking        ; type: C
account assets:broker          ; type: A
account liabilities:mortgage   ; type: L
account liabilities:card       ; type: L
account equity:opening         ; type: E
account equity:retained        ; type: E
account income:salary          ; type: R
account income:freelance       ; type: R
account expenses:housing       ; type: X
account expenses:food          ; type: X
account expenses:insurance     ; type: X
account expenses:stamps        ; type: X
account expenses:travel        ; type: X
";

    /// One transaction; a posting with an empty amount is the elided one.
    fn txn(date: &str, description: &str, postings: &[(&str, &str)]) -> String {
        let lines: String = postings
            .iter()
            .map(|(account, amount)| format!("    {account}  {amount}\n"))
            .collect();
        format!("\n{date} {description}\n{lines}")
    }

    /// `count` months from `first` (a month start) of the same household:
    /// rent and utilities under `expenses:housing`, groceries on a card the
    /// checking account pays off, a mortgage payment, a salary, $2 of stamps,
    /// and (when March is in range) one yearly insurance bill. Opens with a
    /// balance on `first` itself.
    ///
    /// Monthly spending is $3,002 over a full year, so the materiality floor
    /// is $30.02.
    fn household_from(first: &str, count: i64) -> String {
        let mut text = String::from(DECLARATIONS);
        text.push_str(&txn(
            first,
            "opening",
            &[("assets:checking", "$10,000.00"), ("equity:opening", "")],
        ));
        for month in 0..count {
            let on = |day: u32| format!("{}-{day:02}", &add_months(first, month)[..7]);
            let paid = |account: &'static str, amount: &'static str| {
                [(account, amount), ("assets:checking", "")]
            };
            text.push_str(&txn(
                &on(1),
                "rent",
                &paid("expenses:housing:rent", "$2,000.00"),
            ));
            text.push_str(&txn(
                &on(5),
                "power",
                &paid("expenses:housing:utilities", "$300.00"),
            ));
            text.push_str(&txn(
                &on(10),
                "groceries",
                &[("expenses:food", "$600.00"), ("liabilities:card", "")],
            ));
            text.push_str(&txn(
                &on(15),
                "mortgage",
                &paid("liabilities:mortgage", "$1,850.00"),
            ));
            text.push_str(&txn(
                &on(20),
                "card payment",
                &paid("liabilities:card", "$600.00"),
            ));
            text.push_str(&txn(
                &on(25),
                "salary",
                &paid("income:salary", "$-5,000.00"),
            ));
            text.push_str(&txn(&on(28), "stamps", &paid("expenses:stamps", "$2.00")));
            if on(1).ends_with("-03-01") {
                text.push_str(&txn(
                    &on(2),
                    "insurance",
                    &paid("expenses:insurance", "$1,200.00"),
                ));
            }
        }
        text
    }

    /// The household's year before [`CUTOFF`]: 2025-10 through 2026-09.
    fn household() -> String {
        household_from("2025-10-01", 12)
    }

    /// The scenario, the history before `cutoff` and the declared types, as a
    /// run reads them.
    fn read_at(
        journal: &str,
        scenario: &str,
        cutoff: &str,
    ) -> (Scenario, RecentFlows, AccountTypes) {
        let journal = crate::parse_journal(journal, "main.journal").expect("journal parses");
        let declared = declared_types(&account_decls(&journal));
        let types = AccountTypes::from_declared(declared.clone());
        let scenario =
            scenario_from_text(scenario, "s.journal", "case", &declared).expect("scenario reads");
        let recent = RecentFlows::scan(
            &journal.transactions,
            cutoff,
            &types,
            &journal.commodity_styles,
        )
        .expect("scan");
        (scenario, recent, types)
    }

    fn check_at(journal: &str, scenario: &str, cutoff: &str) -> Vec<Unusual> {
        let (scenario, recent, types) = read_at(journal, scenario, cutoff);
        unusual_amounts(&scenario, &recent, &types, cutoff).expect("check")
    }

    fn check(scenario: &str) -> Vec<Unusual> {
        check_at(&household(), scenario, CUTOFF)
    }

    /// A decimal as written: `-1850.00`.
    fn plain(value: Dec) -> String {
        let digits = format!(
            "{:0>width$}",
            value.mantissa.unsigned_abs(),
            width = value.places as usize + 1
        );
        let (whole, fraction) = digits.split_at(digits.len() - value.places as usize);
        let sign = if value.mantissa < 0 { "-" } else { "" };
        if fraction.is_empty() {
            format!("{sign}{whole}")
        } else {
            format!("{sign}{whole}.{fraction}")
        }
    }

    /// Each verdict as one line: `account commodity kind projected vs usual
    /// over months [groups]`.
    fn lines(found: &[Unusual]) -> Vec<String> {
        found
            .iter()
            .map(|unusual| {
                format!(
                    "{} {} {} {} vs {} over {} [{}]",
                    unusual.account,
                    unusual.commodity.0,
                    unusual.kind.as_str(),
                    plain(unusual.projected),
                    plain(unusual.usual),
                    unusual.months,
                    unusual.groups.join(", ")
                )
            })
            .collect()
    }

    /// A one-posting rule paid from checking.
    fn rule(period: &str, account: &str, amount: &str) -> String {
        format!("\n~ {period}  rule\n    {account}  {amount}\n    assets:checking\n")
    }

    #[test]
    fn an_extra_zero_on_a_monthly_mortgage_is_high() {
        let found = check(&rule("monthly", "liabilities:mortgage", "$18,500.00"));
        assert_eq!(
            lines(&found),
            ["liabilities:mortgage $ high 18500.00 vs 1850.00 over 12 [rule:0]"]
        );
        // Ten times, at the journal's own precision, in the wire's shape.
        assert_eq!(found[0].projected, Dec::new(1_850_000, 2));
        assert_eq!(found[0].projected.places, 2);
        assert_eq!(found[0].usual.mantissa, 185_000);
    }

    #[test]
    fn a_dropped_digit_is_low() {
        assert_eq!(
            lines(&check(&rule("monthly", "liabilities:mortgage", "$185.00"))),
            ["liabilities:mortgage $ low 185.00 vs 1850.00 over 12 [rule:0]"]
        );
    }

    #[test]
    fn the_right_amount_is_not_flagged() {
        assert!(check(&rule("monthly", "liabilities:mortgage", "$1,850.00")).is_empty());
        // A real raise or a new lease is not three times.
        assert!(check(&rule("monthly", "liabilities:mortgage", "$5,500.00")).is_empty());
        assert!(check(&rule("monthly", "liabilities:mortgage", "$620.00")).is_empty());
    }

    #[test]
    fn the_thresholds_are_inclusive_and_exact() {
        // Exactly three times, and exactly a third.
        assert_eq!(
            lines(&check(&rule(
                "monthly",
                "liabilities:mortgage",
                "$5,550.00"
            ))),
            ["liabilities:mortgage $ high 5550.00 vs 1850.00 over 12 [rule:0]"]
        );
        assert_eq!(
            lines(&check(&rule("monthly", "liabilities:mortgage", "$616.67"))),
            Vec::<String>::new(),
            "a cent over a third is not low"
        );
        assert_eq!(
            lines(&check(&rule("monthly", "expenses:food", "$200.00"))),
            ["expenses:food $ low 200.00 vs 600.00 over 12 [rule:0]"]
        );
    }

    #[test]
    fn a_yearly_amount_on_a_monthly_rule_is_high() {
        // The bill was first paid in March, so a monthly rule reads the
        // account's own seven months since: $1,200 over seven, and the rule
        // is seven times that. (A yearly rule reads it over a whole year.)
        assert_eq!(
            lines(&check(&rule("monthly", "expenses:insurance", "$1,200.00"))),
            ["expenses:insurance $ high 1200.00 vs 171.43 over 7 [rule:0]"]
        );
    }

    #[test]
    fn a_yearly_rule_is_divided_by_twelve() {
        assert!(check(&rule("yearly", "expenses:insurance", "$1,200.00")).is_empty());
        assert_eq!(
            lines(&check(&rule("yearly", "expenses:insurance", "$12,000.00"))),
            ["expenses:insurance $ high 1000.00 vs 100.00 over 12 [rule:0]"]
        );
        // A monthly amount on a yearly rule reads as a twelfth of it.
        assert_eq!(
            lines(&check(&rule("yearly", "expenses:food", "$600.00"))),
            ["expenses:food $ low 50.00 vs 600.00 over 12 [rule:0]"]
        );
    }

    #[test]
    fn income_written_positive_is_reversed() {
        assert_eq!(
            lines(&check(&rule("monthly", "income:salary", "$5,000.00"))),
            ["income:salary $ reversed 5000.00 vs -5000.00 over 12 [rule:0]"]
        );
        assert!(check(&rule("monthly", "income:salary", "$-5,000.00")).is_empty());
    }

    #[test]
    fn a_closing_entry_does_not_hide_a_reversal() {
        // A year-end close puts a positive posting on income: were it a flow,
        // a positive salary rule would compare with it and pass.
        let journal = format!(
            "{}{}",
            household(),
            txn(
                "2025-12-31",
                "close the year",
                &[("income:salary", "$15,000.00"), ("equity:retained", "")],
            )
        );
        assert_eq!(
            lines(&check_at(
                &journal,
                &rule("monthly", "income:salary", "$5,000.00"),
                CUTOFF
            )),
            ["income:salary $ reversed 5000.00 vs -5000.00 over 12 [rule:0]"]
        );
    }

    #[test]
    fn a_card_payment_is_compared_with_past_payments_not_the_net() {
        // The card's charges and payments net to zero every month; its
        // payments alone are $600.
        let scenario = "
~ monthly  card payment
    liabilities:card   $650.00
    assets:checking

~ monthly  groceries
    expenses:food      $600.00
    liabilities:card
";
        assert!(check(scenario).is_empty());
        // The card is checked through the groceries rule's explicit counter
        // too: ten times the groceries is ten times the charges.
        let tenfold = scenario.replace("$600.00", "$6,000.00");
        assert_eq!(
            lines(&check(&tenfold)),
            [
                "expenses:food $ high 6000.00 vs 600.00 over 12 [rule:1]",
                "liabilities:card $ high -6000.00 vs -600.00 over 12 [rule:1]",
            ]
        );
    }

    #[test]
    fn two_rules_on_one_account_are_summed() {
        // Either alone is far from $600; together they are $600.
        let scenario = format!(
            "{}{}",
            rule("monthly", "expenses:food", "$50.00"),
            rule("monthly", "expenses:food", "$550.00")
        );
        assert!(check(&scenario).is_empty());
        assert_eq!(
            lines(&check(&rule("monthly", "expenses:food", "$50.00"))),
            ["expenses:food $ low 50.00 vs 600.00 over 12 [rule:0]"]
        );
    }

    #[test]
    fn a_step_change_counts_the_segment_running_at_the_cutoff() {
        // A fourfold raise in January: the segments together would read as five
        // times the salary, the raise alone as four.
        let scenario = "
~ monthly to 2027-01-01  salary
    income:salary     $-5,000.00  ; line: salary
    assets:checking

~ monthly from 2027-01-01  salary
    income:salary    $-20,000.00  ; line: salary
    assets:checking
";
        assert!(check(scenario).is_empty());
    }

    #[test]
    fn a_step_change_with_no_segment_running_counts_the_earliest() {
        let scenario = "
~ monthly from 2027-03-01  salary
    income:salary    $-50,000.00  ; line: salary
    assets:checking

~ monthly from 2026-12-01 to 2027-03-01  salary
    income:salary     $-5,000.00  ; line: salary
    assets:checking
";
        assert!(check(scenario).is_empty());
        // Turned round, the earliest segment is the wrong one.
        let wrong = scenario
            .replace("$-50,000.00", "$-0.00")
            .replace("$-5,000.00", "$-50,000.00");
        assert_eq!(
            lines(&check(&wrong)),
            ["income:salary $ high -50000.00 vs -5000.00 over 12 [rule:1]"]
        );
    }

    #[test]
    fn distinct_lines_of_one_rule_all_count() {
        // Principal and interest: two lines, two ids, one rule.
        let scenario = "
~ monthly  mortgage
    liabilities:mortgage   $1,000.00
    liabilities:mortgage     $850.00
    assets:checking
";
        assert!(check(scenario).is_empty());
    }

    #[test]
    fn a_loan_that_ends_soon_reads_at_its_monthly_rate() {
        assert!(
            check(&rule(
                "monthly to 2027-01-01",
                "liabilities:mortgage",
                "$1,850.00"
            ))
            .is_empty()
        );
        // A rule that ended before the cutoff is not checked at all.
        assert!(
            check(&rule(
                "monthly to 2026-06-01",
                "liabilities:mortgage",
                "$18,500.00"
            ))
            .is_empty()
        );
        // One that starts after the year ahead is not either.
        assert!(
            check(&rule(
                "monthly from 2027-11-01",
                "liabilities:mortgage",
                "$18,500.00"
            ))
            .is_empty()
        );
    }

    #[test]
    fn a_disabled_rule_is_ignored() {
        let scenario = "
; ~ monthly  mortgage
;     liabilities:mortgage  $18,500.00
;     assets:checking
";
        assert!(check(scenario).is_empty());
    }

    #[test]
    fn a_one_off_is_ignored() {
        assert!(check(&rule("2026-11-15", "liabilities:mortgage", "$18,500.00")).is_empty());
        assert!(check(&rule("2026-11", "liabilities:mortgage", "$18,500.00")).is_empty());
    }

    #[test]
    fn an_asset_row_is_ignored() {
        // A $5,000 a month contribution to a broker the journal never paid.
        let journal = format!(
            "{}{}",
            household(),
            txn(
                "2026-02-03",
                "invest",
                &[("assets:broker", "$500.00"), ("assets:checking", "")],
            )
        );
        let asset = "
~ monthly  invest
    assets:broker   $5,000.00  ; growth: 7%/yr
    assets:checking
";
        assert!(check_at(&journal, asset, CUTOFF).is_empty());
        // The same as a plain flow is checked: a non-cash asset, first paid
        // into in February, so over its own eight months.
        let flow = asset.replace("  ; growth: 7%/yr", "");
        assert_eq!(
            lines(&check_at(&journal, &flow, CUTOFF)),
            ["assets:broker $ high 5000.00 vs 62.50 over 8 [rule:0]"]
        );
    }

    #[test]
    fn cash_equity_and_untyped_accounts_are_not_checked() {
        let scenario = "
~ monthly  odd
    (assets:checking)   $90,000.00
    (equity:opening)    $90,000.00
    (misc:thing)        $90,000.00
";
        let journal = format!(
            "{}{}",
            household(),
            txn(
                "2026-02-03",
                "odd",
                &[("misc:thing", "$1.00"), ("assets:checking", "")]
            )
        );
        assert!(check_at(&journal, scenario, CUTOFF).is_empty());
    }

    #[test]
    fn a_new_account_has_nothing_to_be_unusual_against() {
        assert!(check(&rule("monthly", "expenses:travel", "$90,000.00")).is_empty());
    }

    #[test]
    fn under_three_months_of_history_judges_nothing() {
        let tenfold = rule("monthly", "liabilities:mortgage", "$18,500.00");
        // From the 15th of July: August and September are the only whole
        // months.
        let short = format!(
            "{}{}",
            household_from("2026-08-01", 2),
            txn(
                "2026-07-15",
                "first",
                &[("expenses:food", "$10.00"), ("assets:checking", "")],
            )
        );
        assert!(check_at(&short, &tenfold, CUTOFF).is_empty());
        // From July 1st, July is whole: three months is enough.
        let three = household_from("2026-07-01", 3);
        assert_eq!(
            lines(&check_at(&three, &tenfold, CUTOFF)),
            ["liabilities:mortgage $ high 18500.00 vs 1850.00 over 3 [rule:0]"]
        );
    }

    #[test]
    fn a_partial_first_month_is_left_out() {
        // The journal starts on May 20th with a payment that would move the
        // average; June is its first whole month.
        let journal = format!(
            "{}{}",
            household_from("2026-06-01", 4),
            txn(
                "2026-05-20",
                "first",
                &[
                    ("liabilities:mortgage", "$50,000.00"),
                    ("assets:checking", "")
                ],
            )
        );
        assert_eq!(
            lines(&check_at(
                &journal,
                &rule("monthly", "liabilities:mortgage", "$18,500.00"),
                CUTOFF
            )),
            ["liabilities:mortgage $ high 18500.00 vs 1850.00 over 4 [rule:0]"]
        );
    }

    #[test]
    fn history_is_at_most_a_year_of_whole_months() {
        // Two years of history; only the last twelve months are averaged, so
        // the mortgage's older payments at a different figure do not count.
        let older = household_from("2024-10-01", 12).replace("$1,850.00", "$185.00");
        let journal = format!("{older}{}", household().trim_start_matches(DECLARATIONS));
        assert_eq!(
            lines(&check_at(
                &journal,
                &rule("monthly", "liabilities:mortgage", "$18,500.00"),
                CUTOFF
            )),
            ["liabilities:mortgage $ high 18500.00 vs 1850.00 over 12 [rule:0]"]
        );
    }

    #[test]
    fn a_tiny_account_below_materiality_is_not_flagged() {
        // $20 of stamps is ten times $2, and $18 short of the $30.02 floor.
        assert!(check(&rule("monthly", "expenses:stamps", "$20.00")).is_empty());
        // $40 is over it.
        assert_eq!(
            lines(&check(&rule("monthly", "expenses:stamps", "$40.00"))),
            ["expenses:stamps $ high 40.00 vs 2.00 over 12 [rule:0]"]
        );
    }

    #[test]
    fn materiality_falls_back_to_the_scenarios_own_spending() {
        // EUR: two of freelance income a month, and no EUR spending at all.
        let journal = (0..12).fold(household(), |text, month| {
            let date = add_months("2025-10-03", month);
            text + &txn(
                &date,
                "freelance",
                &[("income:freelance", "-2.00 EUR"), ("assets:checking", "")],
            )
        });
        let tenfold = rule("monthly", "income:freelance", "-20.00 EUR");
        // No floor at all: ten times is ten times.
        assert_eq!(
            lines(&check_at(&journal, &tenfold, CUTOFF)),
            ["income:freelance EUR high -20.00 vs -2.00 over 12 [rule:0]"]
        );
        // The scenario plans 5,000 EUR of travel a month: a 50 EUR floor.
        let with_travel = format!(
            "{tenfold}{}",
            rule("monthly", "expenses:travel", "5,000.00 EUR")
        );
        assert!(check_at(&journal, &with_travel, CUTOFF).is_empty());
    }

    #[test]
    fn nested_accounts_read_their_subtrees() {
        // Rent and utilities are booked under expenses:housing; the scenario
        // has rent on its own account and the rest on the parent.
        let scenario = format!(
            "{}{}",
            rule("monthly", "expenses:housing:rent", "$2,000.00"),
            rule("monthly", "expenses:housing", "$300.00")
        );
        assert!(check(&scenario).is_empty());
        let tenfold = scenario.replace("$2,000.00", "$20,000.00");
        assert_eq!(
            lines(&check(&tenfold)),
            [
                "expenses:housing $ high 20300.00 vs 2300.00 over 12 [rule:0, rule:1]",
                "expenses:housing:rent $ high 20000.00 vs 2000.00 over 12 [rule:0]",
            ]
        );
    }

    #[test]
    fn a_sibling_sharing_the_letters_is_not_in_the_subtree() {
        let journal = (0..12).fold(household(), |text, month| {
            text + &txn(
                &add_months("2025-10-06", month),
                "old storage",
                &[
                    ("expenses:housing-old", "$5,000.00"),
                    ("assets:checking", ""),
                ],
            )
        });
        assert_eq!(
            lines(&check_at(
                &journal,
                &rule("monthly", "expenses:housing", "$23,000.00"),
                CUTOFF
            )),
            ["expenses:housing $ high 23000.00 vs 2300.00 over 12 [rule:0]"]
        );
    }

    #[test]
    fn a_posting_counts_on_its_own_date() {
        // Paid in September, booked on the 5th of October: after the cutoff.
        // And one dated in September, booked as of August.
        let journal = format!(
            "{}{}{}",
            household(),
            txn(
                "2026-09-30",
                "late",
                &[
                    ("expenses:food", "$7,200.00  ; date: 2026-10-05"),
                    ("liabilities:card", "")
                ],
            ),
            txn(
                "2026-09-30",
                "early",
                &[
                    ("expenses:food", "$7,200.00  ; date: 2025-08-31"),
                    ("liabilities:card", "")
                ],
            )
        );
        let found = check_at(
            &journal,
            &rule("monthly", "expenses:food", "$6,000.00"),
            CUTOFF,
        );
        assert_eq!(
            lines(&found),
            ["expenses:food $ high 6000.00 vs 600.00 over 12 [rule:0]"]
        );
    }

    #[test]
    fn an_average_is_rounded_to_the_journals_precision() {
        // Seven whole months: $1,850 a month over seven is still $1,850, but
        // one $1,000 extra payment spreads to $142.857….
        let journal = format!(
            "{}{}",
            household_from("2026-03-01", 7),
            txn(
                "2026-04-16",
                "extra",
                &[
                    ("liabilities:mortgage", "$1,000.00"),
                    ("assets:checking", "")
                ],
            )
        );
        assert_eq!(
            lines(&check_at(
                &journal,
                &rule("monthly", "liabilities:mortgage", "$185.00"),
                CUTOFF
            )),
            ["liabilities:mortgage $ low 185.00 vs 1992.86 over 7 [rule:0]"]
        );
    }

    #[test]
    fn verdicts_are_sorted_by_account_commodity_and_kind() {
        let scenario = format!(
            "{}{}{}",
            rule("monthly", "liabilities:mortgage", "$185.00"),
            rule("monthly", "expenses:food", "$6,000.00"),
            rule("monthly", "income:salary", "$5,000.00"),
        );
        assert_eq!(
            lines(&check(&scenario)),
            [
                "expenses:food $ high 6000.00 vs 600.00 over 12 [rule:1]",
                "income:salary $ reversed 5000.00 vs -5000.00 over 12 [rule:2]",
                "liabilities:mortgage $ low 185.00 vs 1850.00 over 12 [rule:0]",
            ]
        );
    }

    #[test]
    fn a_rule_reads_at_its_nominal_frequency() {
        let fires = |raw: &str| fires_per_year(&parse_period_spec(raw), CUTOFF).expect("fires");
        assert_eq!(fires("monthly"), 12);
        assert_eq!(fires("weekly"), 52);
        assert_eq!(fires("every 2 weeks"), 26);
        assert_eq!(fires("quarterly"), 4);
        assert_eq!(fires("yearly"), 1);
        assert_eq!(fires("every 15th day of month"), 12);
        assert_eq!(fires("every 12/25"), 1);
        // Bounds: `from` after the cutoff is the start, `to` is dropped.
        assert_eq!(fires("monthly from 2027-02-01"), 12);
        assert_eq!(fires("monthly to 2026-12-01"), 12);
        assert_eq!(fires("monthly from 2026-01-31"), 12);
        assert_eq!(fires("every 2 weeks from 2027-02-01 to 2027-03-01"), 26);
    }

    #[test]
    fn a_rules_count_does_not_depend_on_its_phase() {
        let fires = |raw: &str, cutoff: &str| {
            fires_per_year(&parse_period_spec(raw), cutoff).expect("fires")
        };
        // Phased by their own `from` to fire the day after the cutoff (a
        // Thursday): that firing and its anniversary both fall in the year
        // after the cutoff, and are one year's firings, not two.
        assert_eq!(fires("every 2 weeks from 2026-09-18", CUTOFF), 26);
        assert_eq!(fires("weekly from 2026-09-25", CUTOFF), 52);
        // Every other phase reads the same.
        for from in ["2026-09-19", "2026-09-24", "2026-09-30", "2026-10-01"] {
            assert_eq!(
                fires(&format!("every 2 weeks from {from}"), CUTOFF),
                26,
                "{from}"
            );
            assert_eq!(fires(&format!("weekly from {from}"), CUTOFF), 52, "{from}");
        }
        // A year with a February 29th in it, phased a day and two days after
        // its cutoff, is still 26 and 52.
        for from in ["2027-09-18", "2027-09-19"] {
            assert_eq!(
                fires(&format!("every 2 weeks from {from}"), "2027-10-01"),
                26,
                "{from}"
            );
        }
        assert_eq!(fires("weekly from 2027-09-25", "2027-10-01"), 52);
        assert_eq!(fires("monthly from 2026-09-02", CUTOFF), 12);
    }

    #[test]
    fn a_fortnightly_rule_is_compared_at_26_a_year() {
        // $276.92 every two weeks is $599.99 a month: the household's $600.
        assert!(check(&rule("every 2 weeks", "expenses:food", "$276.92")).is_empty());
        // Ten times that is 26 × $2,769.20 / 12, not 27 ×.
        assert_eq!(
            lines(&check(&rule("every 2 weeks", "expenses:food", "$2,769.20"))),
            ["expenses:food $ high 5999.93 vs 600.00 over 12 [rule:0]"]
        );
    }

    #[test]
    fn a_mid_month_cutoff_reads_the_whole_months_before_it() {
        // A weekly projection's cutoff is a Monday; the history still ends at
        // the start of its month.
        let tenfold = rule("monthly", "liabilities:mortgage", "$18,500.00");
        assert_eq!(
            lines(&check_at(&household(), &tenfold, "2026-10-12")),
            ["liabilities:mortgage $ high 18500.00 vs 1850.00 over 12 [rule:0]"]
        );
    }

    #[test]
    fn figures_are_shown_at_the_journals_own_precision() {
        let journal = crate::parse_journal(
            "\
commodity $1,000.00

2026-01-05 written to more places than declared
    expenses:food   $1.005
    assets:checking

2026-01-06 a conversion: the CHF leg is inferred at the rate's places
    assets:wise     100.00 EUR @ 1.0850 CHF
    assets:chf

2026-01-07 CHF as written
    expenses:food   12.50 CHF
    assets:chf
",
            "main.journal",
        )
        .expect("journal parses");
        let places = display_places(&journal.commodity_styles, &journal.transactions);
        let at = |symbol: &str| places.get(&Commodity(symbol.to_string())).copied();
        // Declared: the directive's, whatever an amount was written with.
        assert_eq!(at("$"), Some(2));
        // Undeclared: the most places written, never an inferred leg's four.
        assert_eq!(at("CHF"), Some(2));
        assert_eq!(at("EUR"), Some(2));
    }

    #[test]
    fn an_empty_journal_judges_nothing() {
        let tenfold = rule("monthly", "liabilities:mortgage", "$18,500.00");
        assert!(check_at(DECLARATIONS, &tenfold, CUTOFF).is_empty());
    }

    /// `rule` `times` times over: rules `rule:0` to `rule:<times − 1>`.
    fn copies(times: usize, period: &str, account: &str, amount: &str) -> String {
        rule(period, account, amount).repeat(times)
    }

    #[test]
    fn a_copied_rule_is_doubled() {
        // Twice the $600 of groceries: too little for high, two whole rules.
        assert_eq!(
            lines(&check(&copies(2, "monthly", "expenses:food", "$600.00"))),
            ["expenses:food $ doubled 1200.00 vs 600.00 over 12 [rule:0, rule:1]"]
        );
        // A seeded yearly bill left in beside the monthly one written by hand:
        // different periods, each the whole $100 a month.
        let seeded = format!(
            "{}{}",
            rule("yearly", "expenses:insurance", "$1,200.00"),
            rule("monthly", "expenses:insurance", "$100.00")
        );
        assert_eq!(
            lines(&check(&seeded)),
            ["expenses:insurance $ doubled 200.00 vs 100.00 over 12 [rule:0, rule:1]"]
        );
    }

    #[test]
    fn a_copied_rule_is_doubled_on_its_counter_too() {
        // The card is checked through each copy's explicit counter: its
        // charges, the negative side, are doubled with the groceries.
        let groceries = "
~ monthly  groceries
    expenses:food      $600.00
    liabilities:card
";
        assert_eq!(
            lines(&check(&groceries.repeat(2))),
            [
                "expenses:food $ doubled 1200.00 vs 600.00 over 12 [rule:0, rule:1]",
                "liabilities:card $ doubled -1200.00 vs -600.00 over 12 [rule:0, rule:1]",
            ]
        );
    }

    #[test]
    fn three_copies_are_high_not_doubled() {
        assert_eq!(
            lines(&check(&copies(3, "monthly", "expenses:food", "$600.00"))),
            ["expenses:food $ high 1800.00 vs 600.00 over 12 [rule:0, rule:1, rule:2]"]
        );
    }

    #[test]
    fn a_rule_beside_a_smaller_one_is_not_doubled() {
        // $600 and $300: one and a half times, and only one rule is whole.
        let scenario = format!(
            "{}{}",
            rule("monthly", "expenses:food", "$600.00"),
            rule("monthly", "expenses:food", "$300.00")
        );
        assert!(check(&scenario).is_empty());
    }

    #[test]
    fn rules_that_split_an_account_are_not_doubled() {
        // Groceries and dining, $400 and $200: together the $600 history.
        let scenario = format!(
            "{}{}",
            rule("monthly", "expenses:food", "$400.00"),
            rule("monthly", "expenses:food", "$200.00")
        );
        assert!(check(&scenario).is_empty());
    }

    #[test]
    fn the_doubled_share_is_inclusive_and_exact() {
        // Each exactly three quarters of $600 is doubled; a cent under is not.
        assert_eq!(
            lines(&check(&copies(2, "monthly", "expenses:food", "$450.00"))),
            ["expenses:food $ doubled 900.00 vs 600.00 over 12 [rule:0, rule:1]"]
        );
        let short = format!(
            "{}{}",
            rule("monthly", "expenses:food", "$450.00"),
            rule("monthly", "expenses:food", "$449.99")
        );
        assert!(check(&short).is_empty());
        // Three quarters of a yearly bill, fortnightly: 26 × $34.62 is
        // $900.12 a year, $75.01 a month, over the $75 three quarters of $100.
        let fortnightly = format!(
            "{}{}",
            rule("every 2 weeks", "expenses:insurance", "$34.62"),
            rule("yearly", "expenses:insurance", "$1,200.00")
        );
        assert_eq!(
            lines(&check(&fortnightly)),
            ["expenses:insurance $ doubled 175.01 vs 100.00 over 12 [rule:0, rule:1]"]
        );
        // 26 × $34.61 is $899.86: $74.99 a month, under it.
        assert!(check(&fortnightly.replace("$34.62", "$34.61")).is_empty());
    }

    #[test]
    fn a_step_change_is_not_doubled() {
        // Two segments of one row in two rules: one counts, so there is one
        // rule, not two at the whole $600.
        let scenario = "
~ monthly to 2027-01-01  groceries
    expenses:food   $600.00  ; line: food
    assets:checking

~ monthly from 2027-01-01  groceries
    expenses:food   $600.00  ; line: food
    assets:checking
";
        assert!(check(scenario).is_empty());
    }

    #[test]
    fn two_lines_of_one_rule_are_not_doubled() {
        // Twice the history, but in one rule: one group, not two.
        let scenario = "
~ monthly  groceries
    expenses:food   $600.00
    expenses:food   $600.00
    assets:checking
";
        assert!(check(scenario).is_empty());
    }

    #[test]
    fn a_doubled_pair_below_materiality_is_not_flagged() {
        // $2 of stamps twice is $2 over the history, under the $30.02 floor.
        assert!(check(&copies(2, "monthly", "expenses:stamps", "$2.00")).is_empty());
    }

    #[test]
    fn a_seeded_parent_beside_its_written_children_is_doubled() {
        // A parent estimate left in beside the rent and utilities written for
        // it: the parent reads its whole subtree, $4,600 against $2,300, and
        // two of its three rules each move most of that. Every contributing
        // rule is named; the children are each in line.
        let scenario = format!(
            "{}{}{}",
            rule("monthly", "expenses:housing", "$2,300.00"),
            rule("monthly", "expenses:housing:rent", "$2,000.00"),
            rule("monthly", "expenses:housing:utilities", "$300.00")
        );
        assert_eq!(
            lines(&check(&scenario)),
            ["expenses:housing $ doubled 4600.00 vs 2300.00 over 12 [rule:0, rule:1, rule:2]"]
        );
        // Rules on two children are two checked accounts, and an unnamed
        // parent is not checked: copies on one child flag that child alone.
        assert_eq!(
            lines(&check(&copies(
                2,
                "monthly",
                "expenses:housing:rent",
                "$2,000.00"
            ))),
            ["expenses:housing:rent $ doubled 4000.00 vs 2000.00 over 12 [rule:0, rule:1]"]
        );
    }

    /// Each rate as one line: `group line fires× per_month`.
    fn rates_at(journal: &str, scenario: &str, cutoff: &str) -> Vec<String> {
        let (scenario, recent, _) = read_at(journal, scenario, cutoff);
        line_rates(&scenario, &recent, cutoff)
            .expect("rates")
            .iter()
            .map(|rate| {
                format!(
                    "{} {} {}x {}",
                    rate.group,
                    rate.line,
                    rate.fires_per_year,
                    plain(rate.per_month)
                )
            })
            .collect()
    }

    fn rates(scenario: &str) -> Vec<String> {
        rates_at(&household(), scenario, CUTOFF)
    }

    #[test]
    fn every_recurring_line_has_its_rate_in_scenario_order() {
        let scenario = [
            rule("every 2 weeks", "income:salary", "$-4000"),
            rule("monthly", "expenses:housing:rent", "$2,000.00"),
            rule("yearly", "expenses:insurance", "$1,200.00"),
            rule("quarterly", "expenses:travel", "$900.00"),
            rule("weekly", "expenses:food", "$150.00"),
            rule(
                "every 15th day of month",
                "liabilities:mortgage",
                "$1,850.00",
            ),
        ]
        .concat();
        assert_eq!(
            rates(&scenario),
            [
                // In its own sign, at the journal's two places though written
                // with none: 26 × $4,000 / 12.
                "rule:0 rule:0:0 26x -8666.67",
                "rule:1 rule:1:0 12x 2000.00",
                "rule:2 rule:2:0 1x 100.00",
                "rule:3 rule:3:0 4x 300.00",
                "rule:4 rule:4:0 52x 650.00",
                "rule:5 rule:5:0 12x 1850.00",
            ]
        );
    }

    #[test]
    fn every_line_of_a_rule_has_its_own_rate() {
        let scenario = "
~ every 2 weeks  mortgage
    liabilities:mortgage   $600.00  ; line: principal
    expenses:housing       $250.00
    assets:checking
";
        assert_eq!(
            rates(scenario),
            ["rule:0 principal 26x 1300.00", "rule:0 rule:0:1 26x 541.67"]
        );
    }

    #[test]
    fn a_rate_ignores_growth_and_the_rules_bounds() {
        let scenario = [
            // Ended before the cutoff, and starting years after it: each still
            // has its nominal rate, which the check would not count.
            rule("monthly to 2026-06-01", "expenses:food", "$600.00"),
            rule("every 2 weeks from 2030-01-01", "expenses:food", "$300.00"),
            "
~ monthly  rent
    expenses:housing:rent   $2,000.00  ; growth: 5%/yr
    assets:checking
"
            .to_string(),
        ]
        .concat();
        assert_eq!(
            rates(&scenario),
            [
                "rule:0 rule:0:0 12x 600.00",
                "rule:1 rule:1:0 26x 650.00",
                "rule:2 rule:2:0 12x 2000.00",
            ]
        );
    }

    #[test]
    fn each_segment_of_a_step_change_has_its_own_rate() {
        let scenario = "
~ monthly to 2027-01-01  salary
    income:salary     $-5,000.00  ; line: salary
    assets:checking

~ every 2 weeks from 2027-01-01  salary
    income:salary     $-3,000.00  ; line: salary
    assets:checking
";
        assert_eq!(
            rates(scenario),
            ["rule:0 salary 12x -5000.00", "rule:1 salary 26x -6500.00"]
        );
    }

    #[test]
    fn one_offs_asset_rows_auto_rules_and_disabled_entries_have_no_rate() {
        let scenario = "
~ 2026-11-15  a dated one-off
    expenses:travel   $900.00
    assets:checking

~ 2026-11  a one-off month
    expenses:travel   $900.00
    assets:checking

~ monthly  invest
    assets:broker   $500.00  ; growth: 7%/yr
    assets:checking

= expenses:food
    (expenses:food:tip)   *0.1

; ~ monthly  paused
;     expenses:food   $600.00
;     assets:checking

~ monthly  groceries
    expenses:food   $600.00
    assets:checking
";
        // Only the groceries: the fourth active `~` block, a dated one-off
        // being one too.
        assert_eq!(rates(scenario), ["rule:3 rule:3:0 12x 600.00"]);
        assert!(rates("").is_empty());
    }

    #[test]
    fn a_rate_is_rounded_half_to_even() {
        // $0.30 a year is $0.025 a month: half to even is $0.02, where half
        // away from zero would be $0.03. $0.42 is $0.035, and $0.04 either way.
        let scenario = format!(
            "{}{}",
            rule("yearly", "expenses:stamps", "$0.30"),
            rule("yearly", "expenses:stamps", "$-0.30")
        );
        assert_eq!(
            rates(&scenario),
            ["rule:0 rule:0:0 1x 0.02", "rule:1 rule:1:0 1x -0.02"]
        );
        assert_eq!(
            rates(&rule("yearly", "expenses:stamps", "$0.42")),
            ["rule:0 rule:0:0 1x 0.04"]
        );
    }

    #[test]
    fn a_commodity_the_journal_never_writes_keeps_the_amounts_precision() {
        // 26 × 10 / 12 is 21.666…: shown at the places the rule wrote.
        assert_eq!(
            rates(&rule("every 2 weeks", "expenses:travel", "10 XYZ")),
            ["rule:0 rule:0:0 26x 22"]
        );
        assert_eq!(
            rates(&rule("every 2 weeks", "expenses:travel", "10.000 XYZ")),
            ["rule:0 rule:0:0 26x 21.667"]
        );
    }

    #[test]
    fn rates_need_no_history() {
        // Declarations alone: nothing to judge by, every rate still there, at
        // the declared places.
        let fortnightly = rule("every 2 weeks", "expenses:food", "$4000");
        assert_eq!(
            rates_at(DECLARATIONS, &fortnightly, CUTOFF),
            ["rule:0 rule:0:0 26x 8666.67"]
        );
    }

    #[test]
    fn a_line_tag_stated_twice_in_one_rule_gives_two_rates_with_one_key() {
        // Nothing refuses a hand-written block whose two postings state one
        // `line:` tag: each is still its own line with its own rate, and the
        // two share `(group, line)`.
        let scenario = "
~ monthly  insurance
    expenses:insurance   $100.00  ; line: cover
    expenses:insurance    $40.00  ; line: cover
    assets:checking
";
        assert_eq!(
            rates(scenario),
            ["rule:0 cover 12x 100.00", "rule:0 cover 12x 40.00"]
        );
    }

    #[test]
    fn an_untagged_raise_counts_the_segment_running_at_the_cutoff() {
        // A raise written as plain hledger: two blocks, no `line:` tags. They
        // never run at once, so they are not summed.
        let rent = format!(
            "{}{}",
            rule(
                "monthly to 2027-01-01",
                "expenses:housing:rent",
                "$2,000.00"
            ),
            rule(
                "monthly from 2027-01-01",
                "expenses:housing:rent",
                "$2,100.00"
            )
        );
        assert!(check(&rent).is_empty());
        // The fourfold salary raise with its tags taken out.
        let salary = "
~ monthly to 2027-01-01  salary
    income:salary     $-5,000.00
    assets:checking

~ monthly from 2027-01-01  salary
    income:salary    $-20,000.00
    assets:checking
";
        assert!(check(salary).is_empty());
    }

    #[test]
    fn an_untagged_raise_after_the_cutoff_counts_the_earliest_segment() {
        let scenario = format!(
            "{}{}",
            rule(
                "monthly from 2026-12-01 to 2027-03-01",
                "expenses:housing:rent",
                "$2,000.00"
            ),
            rule(
                "monthly from 2027-03-01",
                "expenses:housing:rent",
                "$2,100.00"
            )
        );
        assert!(check(&scenario).is_empty());
        // The earliest is the one judged: an extra zero on it is high, alone.
        assert_eq!(
            lines(&check(&scenario.replace("$2,000.00", "$20,000.00"))),
            ["expenses:housing:rent $ high 20000.00 vs 2000.00 over 12 [rule:0]"]
        );
    }

    #[test]
    fn concurrent_copies_beside_a_later_segment_are_still_doubled() {
        // Two copies running now: still doubled.
        let copies = format!(
            "{}{}",
            rule("monthly", "expenses:housing:rent", "$2,000.00"),
            rule(
                "monthly to 2027-01-01",
                "expenses:housing:rent",
                "$2,000.00"
            ),
        );
        let doubled =
            ["expenses:housing:rent $ doubled 4000.00 vs 2000.00 over 12 [rule:0, rule:1]"];
        assert_eq!(lines(&check(&copies)), doubled);
        // The second raised in January: the raise does not run beside them,
        // so it is not summed with them.
        let raised = format!(
            "{copies}{}",
            rule(
                "monthly from 2027-01-01",
                "expenses:housing:rent",
                "$2,100.00"
            )
        );
        assert_eq!(lines(&check(&raised)), doubled);
    }

    #[test]
    fn a_line_in_another_commodity_is_read_on_its_own_day() {
        // A EUR rule starting in January beside a $ rule running now on the
        // same account: the $ rule's day is not the one the EUR rule is read
        // on, so it counts.
        let scenario = format!(
            "{}{}",
            rule("monthly", "expenses:food", "$600.00"),
            rule("monthly from 2027-01-01", "expenses:food", "600.00 EUR")
        );
        assert!(check(&scenario).is_empty());
        let journal = (0..12).fold(household(), |text, month| {
            text + &txn(
                &add_months("2025-10-04", month),
                "eur groceries",
                &[("expenses:food", "60.00 EUR"), ("assets:checking", "")],
            )
        });
        // Ten times the EUR groceries, starting later, is still checked.
        assert_eq!(
            lines(&check_at(&journal, &scenario, CUTOFF)),
            ["expenses:food EUR high 600.00 vs 60.00 over 12 [rule:1]"]
        );
    }

    /// `count` monthly postings of `amount` to `account` from checking, on
    /// `first` and the same day of each month after it.
    fn monthly(first: &str, count: i64, account: &str, amount: &str) -> String {
        (0..count)
            .map(|month| {
                txn(
                    &add_months(first, month),
                    "paid",
                    &[(account, amount), ("assets:checking", "")],
                )
            })
            .collect()
    }

    #[test]
    fn an_opening_entry_is_not_a_flow() {
        // An old broker account brought onto the books in February, beside a
        // year of $500 contributions: the $50,000 is a balance, not a month's
        // contribution.
        let opening = txn(
            "2026-02-01",
            "opening balance",
            &[("assets:broker", "$50,000.00"), ("equity:opening", "")],
        );
        let contributions = monthly("2025-10-03", 12, "assets:broker", "$500.00");
        let contribution = rule("monthly", "assets:broker", "$500.00");
        let journal = format!("{}{contributions}{opening}", household());
        assert!(check_at(&journal, &contribution, CUTOFF).is_empty());
        // With no contributions at all, the account has no flows to judge by.
        let alone = format!("{}{opening}", household());
        assert!(check_at(&alone, &contribution, CUTOFF).is_empty());
        // Nor does an opening entry start an account's history: opened with
        // the books, paid into from June, it has four months of $500.
        let late = format!(
            "{}{}{}",
            household(),
            txn(
                "2025-10-01",
                "opening balance",
                &[("assets:broker", "$50,000.00"), ("equity:opening", "")],
            ),
            monthly("2026-06-03", 4, "assets:broker", "$500.00")
        );
        assert!(check_at(&late, &contribution, CUTOFF).is_empty());
        // An entry against equity that also spends is not bookkeeping: a
        // purchase paid partly out of the owner's pocket is an expense.
        let fees = (0..12).fold(household(), |text, month| {
            text + &txn(
                &add_months("2025-10-07", month),
                "paid partly by the owner",
                &[
                    ("expenses:stamps", "$300.00"),
                    ("assets:checking", "$-100.00"),
                    ("equity:opening", ""),
                ],
            )
        });
        assert_eq!(
            lines(&check_at(
                &fees,
                &rule("monthly", "expenses:stamps", "$30.20"),
                CUTOFF
            )),
            ["expenses:stamps $ low 30.20 vs 302.00 over 12 [rule:0]"]
        );
    }

    #[test]
    fn a_balance_sheet_account_is_never_reversed() {
        let types = "
account liabilities:carloan  ; type: L
account assets:car           ; type: A
";
        // A car loan taken out in May, nothing paid back yet: a payment is the
        // other way to all its history, which is what a loan does.
        let loan = format!(
            "{}{types}{}",
            household(),
            txn(
                "2026-05-04",
                "new car",
                &[
                    ("assets:car", "$30,000.00"),
                    ("liabilities:carloan", "$-30,000.00")
                ],
            )
        );
        let payment = rule("monthly", "liabilities:carloan", "$600.00");
        assert!(check_at(&loan, &payment, CUTOFF).is_empty());
        // Contributions in history, a withdrawal planned: normal for an asset.
        let invested = format!(
            "{}{}",
            household(),
            monthly("2025-10-03", 12, "assets:broker", "$500.00")
        );
        let withdrawal = rule("monthly", "assets:broker", "$-500.00");
        assert!(check_at(&invested, &withdrawal, CUTOFF).is_empty());
        // Still high on the way it has gone: ten times the contributions.
        assert_eq!(
            lines(&check_at(
                &invested,
                &rule("monthly", "assets:broker", "$5,000.00"),
                CUTOFF
            )),
            ["assets:broker $ high 5000.00 vs 500.00 over 12 [rule:0]"]
        );
        // An expense written with income's sign still is reversed.
        assert_eq!(
            lines(&check(&rule("monthly", "expenses:food", "$-600.00"))),
            ["expenses:food $ reversed -600.00 vs 600.00 over 12 [rule:0]"]
        );
    }

    #[test]
    fn a_new_account_is_averaged_over_its_own_months() {
        // A lease signed in June, paid on the 15th: four months of $1,500 in
        // a year-old journal. Its first month counts whole.
        let journal = format!(
            "{}{}",
            household(),
            monthly("2026-06-15", 4, "expenses:housing:lease", "$1,500.00")
        );
        let lease = |amount: &str| rule("monthly", "expenses:housing:lease", amount);
        assert!(check_at(&journal, &lease("$1,500.00"), CUTOFF).is_empty());
        assert_eq!(
            lines(&check_at(&journal, &lease("$15,000.00"), CUTOFF)),
            ["expenses:housing:lease $ high 15000.00 vs 1500.00 over 4 [rule:0]"]
        );
        // The parent reads its whole subtree, which the rent has been in all
        // year: $2,300 a month, and $6,000 of lease over twelve months.
        assert_eq!(
            lines(&check_at(
                &journal,
                &rule("monthly", "expenses:housing", "$28,000.00"),
                CUTOFF
            )),
            ["expenses:housing $ high 28000.00 vs 2800.00 over 12 [rule:0]"]
        );
    }

    #[test]
    fn a_new_account_under_three_months_old_is_not_judged() {
        let journal = format!(
            "{}{}",
            household(),
            monthly("2026-08-15", 2, "expenses:housing:lease", "$1,500.00")
        );
        let tenfold = rule("monthly", "expenses:housing:lease", "$15,000.00");
        assert!(check_at(&journal, &tenfold, CUTOFF).is_empty());
    }

    #[test]
    fn a_yearly_rule_reads_a_whole_year_of_its_account() {
        // Pet insurance first paid in July, once a year. Read over the three
        // months since, a yearly rule's $50 a month would be a quarter of the
        // $200 a month: a yearly rule's account is read over a year instead.
        let journal = format!(
            "{}{}",
            household(),
            monthly("2026-07-02", 1, "expenses:insurance:pet", "$600.00")
        );
        let yearly = rule("yearly", "expenses:insurance:pet", "$600.00");
        assert!(check_at(&journal, &yearly, CUTOFF).is_empty());
        // The same amount on a monthly rule reads the account's own three
        // months, and is still three times them.
        assert_eq!(
            lines(&check_at(
                &journal,
                &rule("monthly", "expenses:insurance:pet", "$600.00"),
                CUTOFF
            )),
            ["expenses:insurance:pet $ high 600.00 vs 200.00 over 3 [rule:0]"]
        );
    }

    #[test]
    fn an_accounts_months_never_reach_past_the_window() {
        // Paid into for two years, read over the last twelve months.
        let journal = format!(
            "{}{}",
            household(),
            monthly("2024-10-03", 24, "assets:broker", "$500.00")
        );
        assert_eq!(
            lines(&check_at(
                &journal,
                &rule("monthly", "assets:broker", "$5,000.00"),
                CUTOFF
            )),
            ["assets:broker $ high 5000.00 vs 500.00 over 12 [rule:0]"]
        );
    }
}
