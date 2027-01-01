//! What a minus means on money that goes out of an investment account.
//!
//! The action says which way money goes, and its total has no sign: Quicken writes even
//! a purchase so. A minus then turns it round, which is how GnuCash reads it. But some
//! programs write a minus on all that goes out. What tells them apart, the surest first:
//!
//! 1. The other half of a transfer, and the purchases, whose way is known.
//! 2. The other withdrawals. Most of them take money out.
//! 3. The other fees. Most of them are no refunds.
//!
//! With none of these, a minus is of money that goes out: a file of nothing but refunds
//! is a rare one. [`crate::import::register_sums`] names a minus that it can't be sure
//! of.
//!
//! What has no minus goes the way its action says, whatever else the same two accounts
//! have of that amount. Only in a file that is known to write one for what goes out is
//! it money that comes back.

use std::collections::{HashMap, HashSet};

use super::{Action, Names, TRANSIT_DAYS, Target, action_of, worth_of};
use crate::decimal::Dec;
use crate::grouped_csv::day_number;
use crate::import::register_sums::digits;
use crate::qif::{QifRecord, RegisterKind};

/// A record that takes money out of an investment account, by its action.
struct Out {
    at: usize,
    action: Action,
    is_negative: bool,
    /// Whether the other half of the transfer says that it gives money back.
    half: Option<bool>,
}

/// How many say that a minus is of money that comes back, and how many that it is of
/// money that goes out.
type Votes = [usize; 2];

/// The days of each amount that one account has a transfer of.
type Days = HashMap<(i128, u32), Vec<i64>>;

/// The transfers in the registers that are no investment account's, by the two
/// accounts.
#[derive(Default)]
struct Transfers<'a>(HashMap<(&'a str, String), Days>);

impl<'a> Transfers<'a> {
    fn of(
        records: &[(&'a str, RegisterKind, &QifRecord)],
        dates: &[Option<String>],
        names: &Names,
    ) -> Self {
        let mut all = Self::default();
        for ((account, kind, record), date) in records.iter().zip(dates) {
            let day = date.as_deref().and_then(day_number);
            let Some(day) = day.filter(|_| *kind != RegisterKind::Investment) else {
                continue;
            };
            let splits = record.splits.iter().map(|s| (&s.category, s.amount));
            for (category, amount) in splits.chain([(&record.category, record.amount)]) {
                let target = names.target(category.as_deref(), account, false).0;
                if let (Target::Transfer(to), Some(amount)) = (target, amount) {
                    let days = all.0.entry((account, to)).or_default();
                    days.entry(digits(amount)).or_default().push(day);
                }
            }
        }
        all
    }

    /// How many days from `day` is the nearest transfer of `amount` that `from` has with
    /// `to`. `None` when there is none that can be the same.
    fn apart(&self, (from, to): (&str, &str), amount: Dec, day: i64) -> Option<i64> {
        let amounts = self.0.get(&(from, to.to_string()))?;
        let days = amounts.get(&digits(amount)).into_iter().flatten();
        let nearest = days.map(|other| (other - day).abs()).min();
        nearest.filter(|apart| *apart <= TRANSIT_DAYS)
    }
}

/// Which of `records` give money back to an investment account, though their action
/// says that they take it.
pub(super) fn given_back(
    records: &[(&str, RegisterKind, &QifRecord)],
    dates: &[Option<String>],
    names: &Names,
) -> HashSet<usize> {
    let outs = records.iter().enumerate().filter_map(|(at, record)| {
        let (_, RegisterKind::Investment, record) = record else {
            return None;
        };
        let (action, via_link) = action_of(record.action.as_deref()?);
        let worth = worth_of(record).ok()?.filter(|worth| !worth.is_zero())?;
        let is_out = matches!(action, Action::Buy | Action::TransferOut | Action::Expense);
        is_out.then_some((at, action, via_link, worth))
    });
    let outs: Vec<_> = outs.collect();
    if outs.iter().all(|(.., worth)| *worth > Dec::zero()) {
        return HashSet::new();
    }

    let transfers = Transfers::of(records, dates, names);
    let outs = outs.into_iter().map(|(at, action, via_link, worth)| {
        let (account, _, record) = records[at];
        let is_negative = worth < Dec::zero();
        let half = || {
            let target = names.target(record.category.as_deref(), account, false).0;
            let day = day_number(dates[at].as_deref()?)?;
            let Target::Transfer(other) = target else {
                return None;
            };
            // What a fee takes from the other account, a withdrawal puts there.
            let size = worth.abs().ok()?;
            let less = size.neg().ok()?;
            let (as_said, turned) = if via_link { (less, size) } else { (size, less) };
            let apart = |amount| transfers.apart((&other, account), amount, day);
            match (apart(as_said), apart(turned)) {
                // One with no minus is never turned round by a half alone.
                (Some(said), turned) if !is_negative => {
                    turned.is_none_or(|turned| said <= turned).then_some(false)
                }
                _ if !is_negative => None,
                (Some(said), Some(turned)) => (said != turned).then_some(turned < said),
                (said, turned) => said.or(turned).map(|_| turned.is_some()),
            }
        };
        Out {
            at,
            action,
            is_negative,
            half: half(),
        }
    });
    let outs: Vec<Out> = outs.collect();

    let mut votes = [Votes::default(); 3];
    for out in &outs {
        let sureness = match (out.half, out.action) {
            (Some(_), _) | (None, Action::Buy) => 0,
            (None, Action::TransferOut) => 1,
            _ => 2,
        };
        let is_out = out.is_negative != out.half.unwrap_or(false);
        votes[sureness][usize::from(is_out)] += 1;
    }
    let [[back, out], ..] = votes;
    let turns_unsigned = out > back;
    let is_out = votes.iter().find(|[back, out]| back != out);
    let is_out = is_out.is_none_or(|[back, out]| out > back);
    outs.into_iter()
        .filter(|out| {
            let is_back = if out.is_negative {
                !is_out
            } else {
                turns_unsigned
            };
            out.action != Action::Buy && out.half.unwrap_or(is_back)
        })
        .map(|out| out.at)
        .collect()
}
