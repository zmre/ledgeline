//! Whether each reconciled period still says what its statement said.
//!
//! hledger checks what the books hold ([`crate::assertions`]). This checks the
//! other half: that the postings on the statement still add up to the figure
//! it showed. It counts everything through the end of the statement's day,
//! where hledger stops at the checkpoint's place in the file, so an entry of
//! that same day added further down is noticed too.

use super::checkpoint::{Checkpoint, Checkpoints, covers, quantity_in};
use super::words;
use crate::assertions::effective_date;
use crate::decimal::Dec;
use crate::feeds::dupes::{WINDOW_DAYS, tokens};
use crate::model::{Journal, Posting, Status, Transaction};
use crate::reimport::{ID_TAG, ids_of};
use crate::reports::periods::days_between;
use crate::reports::subscriptions::payee_of;
use std::collections::BTreeMap;

/// Whether a period's postings add up to its statement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PeriodState {
    Matches,
    /// They come to this much more than the statement (less, when negative).
    Off(Dec),
    /// The checkpoint's `statement:` is not a number, or the sum overflows.
    Unknown,
}

/// One checkpoint, checked.
#[derive(Debug, Clone)]
pub struct Period<'c> {
    pub checkpoint: &'c Checkpoint,
    pub state: PeriodState,
    /// What changed is in this period, and not one before it that every later
    /// statement carries along.
    pub changed_here: bool,
}

/// Every period of `journal`, in the order of [`Checkpoints::all`].
#[must_use]
pub fn check_periods<'c>(journal: &Journal, checkpoints: &'c Checkpoints) -> Vec<Period<'c>> {
    let states: Vec<PeriodState> = checkpoints
        .all()
        .iter()
        .zip(checkpoints.statement_totals(journal))
        .map(|(checkpoint, total)| {
            let off = total
                .zip(checkpoint.statement)
                .and_then(|(total, statement)| total.sub(statement).ok());
            match off {
                Some(off) if off.mantissa == 0 => PeriodState::Matches,
                Some(off) => PeriodState::Off(off),
                None => PeriodState::Unknown,
            }
        })
        .collect();
    checkpoints
        .all()
        .iter()
        .enumerate()
        .map(|(at, checkpoint)| Period {
            checkpoint,
            state: states[at],
            changed_here: states[at] != PeriodState::Matches
                && checkpoints
                    .before(at)
                    .is_none_or(|before| states[before] != states[at]),
        })
        .collect()
}

/// An entry that may be why a period no longer matches. Nothing of what the
/// books said before is kept, so this is always a likely cause and never a
/// known one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cause {
    /// Its place in [`Journal::transactions`], and the posting's in it.
    pub position: usize,
    pub posting: usize,
    pub quantity: Dec,
    /// It carries no `*`, so finishing the reconciliation didn't see it.
    pub uncleared: bool,
    /// Another entry it looks like a copy of.
    pub like: Option<usize>,
    /// Alone, it is exactly the amount the period is off by.
    pub whole: bool,
}

/// The most causes named for one period.
const MAX_CAUSES: usize = 5;

/// What may have made the period of `checkpoints.all()[at]` differ by `off`:
/// the entries in it that are not cleared, or look like a copy of another. One
/// that is exactly `off` is given alone. Nothing, when most of the period
/// isn't cleared and so not being cleared says nothing.
#[must_use]
pub fn causes(journal: &Journal, checkpoints: &Checkpoints, at: usize, off: Dec) -> Vec<Cause> {
    let checkpoint = &checkpoints.all()[at];
    let since = checkpoints
        .before(at)
        .map(|before| checkpoints.all()[before].date.as_str());
    let lines: Vec<Line<'_>> = lines(journal, checkpoints, checkpoint)
        .filter(|line| {
            line.on
                .as_deref()
                .is_some_and(|on| on <= checkpoint.date.as_str() && since.is_none_or(|s| on > s))
        })
        .collect();
    let uncleared = lines.iter().filter(|line| line.uncleared()).count();
    let telling = uncleared * 2 < lines.len();
    let copies = copies(&lines);
    let found: Vec<Cause> = lines
        .iter()
        .zip(copies)
        .filter(|(line, like)| like.is_some() || line.uncleared())
        .map(|(line, like)| Cause {
            position: line.position,
            posting: line.at,
            quantity: line.quantity,
            uncleared: line.uncleared(),
            like: like.map(|at| lines[at].position),
            whole: line.quantity == off,
        })
        .collect();
    let whole: Vec<Cause> = found.iter().copied().filter(|cause| cause.whole).collect();
    let mut chosen = if !whole.is_empty() {
        whole
    } else if telling {
        found
    } else {
        Vec::new()
    };
    // A copy says more than a missing mark.
    chosen.sort_by_key(|cause| cause.like.is_none());
    chosen.truncate(MAX_CAUSES);
    chosen
}

/// A posting that moves the checkpoint's commodity in the account it covers.
pub(crate) struct Line<'j> {
    pub position: usize,
    pub at: usize,
    pub txn: &'j Transaction,
    pub posting: &'j Posting,
    pub quantity: Dec,
    /// The day it counts on.
    pub date: &'j str,
    /// The first statement it is on.
    pub on: Option<String>,
}

impl Line<'_> {
    pub(crate) fn uncleared(&self) -> bool {
        status(self.txn, self.posting) != Status::Cleared
    }
}

/// What hledger counts `posting` as: its own mark, else the entry's.
pub(crate) fn status(txn: &Transaction, posting: &Posting) -> Status {
    match posting.status {
        Status::Unmarked => txn.status,
        own => own,
    }
}

fn lines<'j>(
    journal: &'j Journal,
    checkpoints: &'j Checkpoints,
    checkpoint: &'j Checkpoint,
) -> impl Iterator<Item = Line<'j>> {
    journal
        .transactions
        .iter()
        .enumerate()
        .flat_map(|(position, txn)| {
            txn.postings
                .iter()
                .enumerate()
                .map(move |(at, posting)| (position, txn, at, posting))
        })
        .filter(|(_, _, _, posting)| {
            posting.generated.is_none()
                && covers(
                    &checkpoint.account.0,
                    checkpoint.inclusive,
                    &posting.account.0,
                )
        })
        .filter_map(move |(position, txn, at, posting)| {
            let quantity = quantity_in(posting, &checkpoint.commodity).ok()?;
            (quantity.mantissa != 0).then(|| Line {
                position,
                at,
                txn,
                posting,
                quantity,
                date: effective_date(txn, posting),
                on: checkpoints.on_from(txn, posting, &checkpoint.commodity),
            })
        })
}

/// For each of `lines`, the earlier one it looks like a copy of
/// ([`looks_alike`]). Each is taken for the original of one copy only, so two
/// coffees a day apart and a third don't all blame each other.
fn copies(lines: &[Line<'_>]) -> Vec<Option<usize>> {
    let mut by_quantity: BTreeMap<Dec, Vec<usize>> = BTreeMap::new();
    for (at, line) in lines.iter().enumerate() {
        by_quantity.entry(line.quantity).or_default().push(at);
    }
    let mut like = vec![None; lines.len()];
    let mut taken = vec![false; lines.len()];
    for mut same in by_quantity.into_values().filter(|same| same.len() > 1) {
        same.sort_by_key(|&at| (lines[at].date, lines[at].position));
        for (i, &copy) in same.iter().enumerate() {
            let original = same[..i]
                .iter()
                .rev()
                .copied()
                .take_while(|&at| {
                    days_between(lines[at].date, lines[copy].date).abs() <= WINDOW_DAYS
                })
                .find(|&at| !taken[at] && looks_alike(&lines[at], &lines[copy]));
            if let Some(original) = original {
                taken[original] = true;
                taken[copy] = true;
                like[copy] = Some(original);
            }
        }
    }
    like
}

/// Whether two lines of the same amount look like one payment entered twice:
/// within three days, a word of the payee in common, and not both from the
/// bank's own list, which has each payment once.
pub(crate) fn looks_alike(a: &Line<'_>, b: &Line<'_>) -> bool {
    a.position != b.position
        && days_between(a.date, b.date).abs() <= WINDOW_DAYS
        && (ids_of(a.txn, ID_TAG).is_empty() || ids_of(b.txn, ID_TAG).is_empty())
        && !tokens(payee_of(&a.txn.description)).is_disjoint(&tokens(payee_of(&b.txn.description)))
}

/// What the problem list says of `period`, as of `today`, or `None` when it matches or only
/// carries an earlier period's change.
pub(crate) fn describe(
    journal: &Journal,
    checkpoints: &Checkpoints,
    at: usize,
    period: &Period<'_>,
    today: &str,
) -> Option<String> {
    if !period.changed_here {
        return None;
    }
    let checkpoint = period.checkpoint;
    let day = words::day(&checkpoint.date, today);
    let account = words::name(&checkpoint.account.0);
    let off = match period.state {
        PeriodState::Matches => return None,
        PeriodState::Unknown => {
            return Some(format!(
                "{day}: this entry has no statement balance Ledgeline can read, so it can't tell \
                 whether your {account} statement still matches."
            ));
        }
        PeriodState::Off(off) => off,
    };
    let money = words::Money::of(journal, &checkpoint.commodity);
    let size = if off.mantissa < 0 {
        Dec::zero().sub(off).unwrap_or(off)
    } else {
        off
    };
    let mut message = format!(
        "{day} no longer matches your {account} statement. It's off by {} since you reconciled it.",
        money.show(size)
    );
    if let [cause] = causes(journal, checkpoints, at, off)[..]
        && cause.whole
    {
        let named = |position: usize| {
            let txn = &journal.transactions[position];
            format!("“{}” on {}", txn.description, words::day(&txn.date, today))
        };
        let why = match cause.like {
            Some(like) => format!("looks like a copy of {}", named(like)),
            None => "isn't cleared, so it may be new".to_string(),
        };
        message.push_str(&format!(" {} {why}.", named(cause.position)));
    }
    Some(message)
}
