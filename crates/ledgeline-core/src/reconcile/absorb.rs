//! Changing what a reconciled period holds without making its statement false.
//!
//! A check written in March and entered in May belongs in March, but March is
//! reconciled: its entry asserts what the books held, and hledger refuses the
//! whole journal once they hold something else. When the late entry was not on
//! the statement there is an honest way to say so. Its line is tagged
//! `outstanding:`, and the balances asserted from that day on move by its
//! amount. The statement's own figure never moves.
//!
//! [`affected`] tells which periods a change reaches, before it is saved.

use super::checkpoint::{Checkpoint, Checkpoints, OwnTag, covers, quantity_in};
use super::finish::{self, Books, Edits, Leave, apply, locks, still_pass, verify_but};
use super::periods::{PeriodState, check_periods};
use super::session::{ReconcileError, apart, named};
use super::{OUTSTANDING, RECONCILED, words};
use crate::assertions::{
    AssertionFailure, check_balance_assertions, effective_date, posting_order,
};
use crate::decimal::{Dec, DecError};
use crate::edit::{EditOp, JournalEditor};
use crate::model::{Commodity, Journal, Tindex, Transaction};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

/// A reconciled period that a change reaches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Affected {
    pub account: String,
    pub commodity: Commodity,
    /// The statement's date.
    pub date: String,
    /// How much more the entries on the statement would come to than the figure
    /// it showed. Not zero: the period would no longer match.
    pub statement: Dec,
    /// How much more the books would hold at the end of it. Not zero: hledger
    /// would refuse the journal.
    pub book: Dec,
    /// The change takes out the entry that closed it, or the figure in it.
    pub removed: bool,
    /// It is the account's newest statement, so it can be reopened.
    pub newest: bool,
}

/// What each checkpoint of a journal says and is checked against.
struct Closed {
    checkpoint: Checkpoint,
    /// What its statement's entries add up to.
    total: Option<Dec>,
    /// The book balance it asserts, and what hledger finds there.
    asserted: Dec,
    held: Dec,
    posting: usize,
}

impl Closed {
    fn all(journal: &Journal) -> Result<Vec<Self>, ReconcileError> {
        let checkpoints = Checkpoints::find(journal);
        if checkpoints.all().is_empty() {
            return Ok(Vec::new());
        }
        let failures: Vec<AssertionFailure> = check_balance_assertions(journal)?;
        let mut all = Vec::with_capacity(checkpoints.all().len());
        for (checkpoint, total) in checkpoints
            .all()
            .iter()
            .zip(checkpoints.statement_totals(journal))
        {
            let postings = &journal.transactions[checkpoint.position].postings;
            let Some((posting, asserted)) =
                postings.iter().enumerate().find_map(|(at, posting)| {
                    let assertion = posting.balance_assertion.as_ref()?;
                    (posting.account == checkpoint.account
                        && assertion.amount.commodity == checkpoint.commodity)
                        .then_some((at, assertion.amount.quantity))
                })
            else {
                continue;
            };
            let held = failures
                .iter()
                .find(|failure| {
                    failure.transaction_index == checkpoint.position
                        && failure.account == checkpoint.account
                        && failure.commodity == checkpoint.commodity
                })
                .map_or(asserted, |failure| failure.calculated);
            all.push(Self {
                checkpoint: checkpoint.clone(),
                total,
                asserted,
                held,
                posting,
            });
        }
        Ok(all)
    }

    /// Whether hledger's check of it passes.
    fn passes(&self) -> bool {
        self.held == self.asserted
    }

    /// Whether its entries add up to its statement.
    fn matches(&self) -> bool {
        self.total.is_some() && self.total == self.checkpoint.statement
    }

    /// Whether it says what its statement said, too.
    fn holds(&self) -> bool {
        self.passes() && self.matches()
    }

    fn is(&self, other: &Self) -> bool {
        let (a, b) = (&self.checkpoint, &other.checkpoint);
        a.account == b.account
            && a.commodity == b.commodity
            && a.date == b.date
            && a.inclusive == b.inclusive
    }
}

/// The reconciled periods that differ between `before` and `after` a change,
/// the first of each account. Later ones carry the same difference. One that
/// matches its statement afterwards is not among them: whatever the change is,
/// it put the period right.
///
/// # Errors
/// [`ReconcileError::Edit`] when a sum overflows.
pub fn affected(before: &Journal, after: &Journal) -> Result<Vec<Affected>, ReconcileError> {
    changed_from(&Closed::all(before)?, after)
}

fn changed_from(was: &[Closed], after: &Journal) -> Result<Vec<Affected>, ReconcileError> {
    if was.is_empty() {
        return Ok(Vec::new());
    }
    let is = Closed::all(after)?;
    let mut found: Vec<Affected> = Vec::new();
    for old in was {
        let checkpoint = &old.checkpoint;
        if found
            .iter()
            .any(|a| a.account == checkpoint.account.0 && a.commodity == checkpoint.commodity)
        {
            continue;
        }
        let newest = !was.iter().any(|other| {
            let other = &other.checkpoint;
            other.account == checkpoint.account
                && other.commodity == checkpoint.commodity
                && other.date > checkpoint.date
        });
        let affected = |statement, book, removed| Affected {
            account: checkpoint.account.0.clone(),
            commodity: checkpoint.commodity.clone(),
            date: checkpoint.date.clone(),
            statement,
            book,
            removed,
            newest,
        };
        let Some(new) = is.iter().find(|new| new.is(old)) else {
            found.push(affected(Dec::zero(), Dec::zero(), true));
            continue;
        };
        if new.holds() {
            continue;
        }
        // Another figure is as much a change as another entry.
        let (said, says) = (checkpoint.statement, new.checkpoint.statement);
        if said.is_some() && says.is_none() {
            found.push(affected(Dec::zero(), Dec::zero(), true));
            continue;
        }
        let moved = |from: Option<Dec>, to: Option<Dec>| match (from, to) {
            (Some(from), Some(to)) => to.sub(from),
            _ => Ok(Dec::zero()),
        };
        let statement = moved(old.total, new.total)?.sub(moved(said, says)?)?;
        // Nothing refuses a check that passes, whatever it did before. Another
        // is against what it asserts, so that asserting something else is a
        // change too.
        let book = if new.passes() {
            Dec::zero()
        } else {
            let was = old.held.sub(old.asserted)?;
            new.held.sub(new.asserted)?.sub(was)?
        };
        if !statement.is_zero() || !book.is_zero() {
            found.push(affected(statement, book, false));
        }
    }
    Ok(found)
}

/// [`affected`], of the statements a person reconciled. An import puts the
/// others right by itself ([`super::keep`]). One in `restated` that changed by
/// what is given there, and nothing else, isn't among them. Nor is one whose
/// balance check failed before, when what is on it stays the same.
///
/// # Errors
/// As [`affected`].
pub fn affected_by_import(
    before: &Journal,
    after: &Journal,
    restated: &Restated,
) -> Result<Vec<Affected>, ReconcileError> {
    let is = Closed::all(after)?;
    let as_given = |old: &Closed| {
        let added = restated.get(&finish::key(&old.checkpoint));
        let added = added.copied().unwrap_or_else(Dec::zero);
        let new = is.iter().find(|new| new.is(old));
        new.is_some_and(|new| {
            let total = old.total.and_then(|total| total.add(added).ok());
            total == new.total
                && old.checkpoint.statement == new.checkpoint.statement
                && old.passes() == new.passes()
        })
    };
    let mut was = Closed::all(before)?;
    was.retain(|closed| !closed.checkpoint.computed && !as_given(closed));
    changed_from(&was, after)
}

/// Whether `after` a change a period no longer matches that did `before`, or
/// hledger's check of one fails that passed.
///
/// # Errors
/// As [`affected`].
fn breaks(before: &Journal, after: &Journal) -> Result<bool, ReconcileError> {
    let mut was = Closed::all(before)?;
    was.retain(Closed::passes);
    if was.is_empty() {
        return Ok(false);
    }
    let fails = |new: &Closed| !new.passes() && was.iter().any(|old| old.is(new));
    if Closed::all(after)?.iter().any(fails) {
        return Ok(true);
    }
    was.retain(Closed::holds);
    Ok(!changed_from(&was, after)?.is_empty())
}

/// What to ask before an import that changes the periods in `affected`. `None`
/// when there are none, and nothing to ask. New entries alone change none: they
/// weren't on those statements, and are tagged so.
#[must_use]
pub fn into_reconciled(affected: &[Affected]) -> Option<String> {
    let accounts = affected
        .iter()
        .map(|one| (one.account.clone(), one.date.clone()))
        .collect();
    (!affected.is_empty()).then(|| {
        format!(
            "This changes entries in a period you have already reconciled: {}, and {} until you \
             have put it right.",
            through(&accounts),
            consequence(affected.iter().any(|one| !one.book.is_zero())),
        )
    })
}

/// What becomes of a reconciled period that changes: hledger refuses the
/// journal when a balance check `fails`, and only then.
fn consequence(fails: bool) -> &'static str {
    if fails {
        "hledger won't read the journal"
    } else {
        "it won't match its statement"
    }
}

/// `checking through Mar 31, 2026 and visa through Mar 28, 2026`
fn through(accounts: &BTreeMap<String, String>) -> String {
    let mut named: Vec<String> = accounts
        .iter()
        .map(|(account, date)| format!("{} through {}", words::name(account), words::date(date)))
        .collect();
    match named.pop() {
        Some(last) if !named.is_empty() => format!("{} and {last}", named.join(", ")),
        Some(only) => only,
        None => String::new(),
    }
}

/// A transaction a change touched: where it was before, and where it is after.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Touched {
    pub old: Option<usize>,
    pub new: Option<usize>,
}

/// A line an import adds to an account, on a statement unless it is tagged.
#[derive(Debug, Clone, Copy)]
pub(super) struct NewLine<'a> {
    pub account: &'a str,
    /// The statement's place among the checkpoints.
    pub on: usize,
    pub quantity: Dec,
}

/// How much more the entries on a statement come to, by which one it is.
pub type Restated = BTreeMap<finish::Key, Dec>;

/// Which statements new lines put right.
#[derive(Debug, Clone, Default)]
pub(super) struct Completed {
    /// Those that didn't match, and do with the lines that are on them: they
    /// were missing them.
    pub statements: BTreeSet<usize>,
    /// These, and later ones the same lines are on too, with what they add.
    pub restated: BTreeMap<usize, Dec>,
}

/// Find which of `checkpoints`, whose entries come to `totals`, match once
/// they have `lines`. One whose lines would make another statement wrong isn't
/// among them.
///
/// # Errors
/// [`DecError`] when a sum overflows.
pub(super) fn completed(
    checkpoints: &[Checkpoint],
    totals: &[Option<Dec>],
    lines: &[NewLine<'_>],
) -> Result<Completed, DecError> {
    let mut found = Completed::default();
    let mut totals = totals.to_vec();
    for (at, checkpoint) in checkpoints.iter().enumerate() {
        let ours: Vec<&NewLine<'_>> = lines.iter().filter(|line| line.on == at).collect();
        let (Some(said), Some(total)) = (checkpoint.statement, totals[at]) else {
            continue;
        };
        if ours.is_empty() || total == said {
            continue;
        }
        let with = |total: Dec, other: &Checkpoint| {
            ours.iter()
                .filter(|line| covers(&other.account.0, other.inclusive, line.account))
                .try_fold(total, |sum, line| sum.add(line.quantity))
        };
        if with(total, checkpoint)? != said {
            continue;
        }
        let others: Vec<usize> = (0..checkpoints.len())
            .filter(|&other| {
                let (is, other) = (other == at, &checkpoints[other]);
                !is && other.commodity == checkpoint.commodity
                    && other.date >= checkpoint.date
                    && ours
                        .iter()
                        .any(|line| covers(&other.account.0, other.inclusive, line.account))
            })
            .collect();
        let matches = |&other: &usize| {
            totals[other].is_some() && totals[other] == checkpoints[other].statement
        };
        if others.iter().any(matches) {
            continue;
        }
        for other in others.into_iter().chain([at]) {
            totals[other] = totals[other]
                .map(|total| with(total, &checkpoints[other]))
                .transpose()?;
            let added = found.restated.entry(other).or_insert_with(Dec::zero);
            *added = with(*added, &checkpoints[other])?;
        }
        found.statements.insert(at);
    }
    Ok(found)
}

/// [`settle`] for the entries at `added`, which an import put in `editor`. The
/// ones a statement was missing are on it: they aren't tagged, and only its
/// balance check moves, to what the books hold, also when it failed before.
///
/// With `unattended` nobody is there to correct a balance they wrote, so one
/// that fails afterwards is no reason to refuse.
///
/// # Errors
/// As [`settle`]. `editor` is unchanged.
pub fn settle_added(
    editor: &mut JournalEditor,
    before: &Arc<Journal>,
    added: &HashSet<usize>,
    unattended: bool,
    books: Books,
) -> Result<(), ReconcileError> {
    let old = Checkpoints::find(before);
    if old.all().is_empty() {
        return Ok(());
    }
    let journal = Arc::clone(editor.journal());
    let checkpoints = Checkpoints::find(&journal);
    let mut lines: Vec<NewLine<'_>> = Vec::new();
    for &position in added {
        for (on, postings) in on_statements(&journal, &checkpoints, position) {
            let at = checkpoints.all().iter().position(|it| on.is(it));
            for posting in postings {
                lines.extend(at.map(|at| NewLine {
                    account: &journal.transactions[position].postings[posting].account.0,
                    on: at,
                    quantity: on.quantity,
                }));
            }
        }
    }
    if lines.is_empty() && !breaks(before, &journal)? {
        return Ok(());
    }
    let same = old.all().len() == checkpoints.all().len();
    let completed = if same {
        completed(checkpoints.all(), &old.statement_totals(before), &lines)?
    } else {
        Completed::default()
    };
    let touched: Vec<Touched> = added
        .iter()
        .map(|&position| Touched {
            old: None,
            new: Some(position),
        })
        .collect();
    let leave = Leave {
        restated: completed
            .restated
            .keys()
            .map(|&at| finish::key(&checkpoints.all()[at]))
            .collect(),
        wrong_balances: unattended,
    };
    let complete: Vec<&Checkpoint> = completed
        .statements
        .iter()
        .map(|&at| &checkpoints.all()[at])
        .collect();
    settle_but(editor, before, &touched, books, &complete, &leave)
}

/// `editor` holds a change, unsaved, to what the books said `before`. Make it
/// one that leaves every statement as it was: a line now dated in a reconciled
/// period, and not in it before, was not on that statement, and the balances
/// asserted from there on are what the books hold now. One that was wrong
/// already stays as it is, unless the change makes its statement match again.
///
/// # Errors
/// [`ReconcileError::Refused`] when it changes what was on a statement. That
/// can only be put right by reconciling it again. `editor` is unchanged.
pub fn settle(
    editor: &mut JournalEditor,
    before: &Arc<Journal>,
    touched: &[Touched],
    books: Books,
) -> Result<(), ReconcileError> {
    settle_but(editor, before, touched, books, &[], &Leave::default())
}

/// [`settle`], where the lines on the statements in `complete` are on them,
/// and with what `leave` allows.
fn settle_but(
    editor: &mut JournalEditor,
    before: &Arc<Journal>,
    touched: &[Touched],
    books: Books,
    complete: &[&Checkpoint],
    leave: &Leave,
) -> Result<(), ReconcileError> {
    let old = Checkpoints::find(before);
    if old.all().is_empty() {
        return Ok(());
    }
    let mut scratch = editor.clone();
    let journal = Arc::clone(scratch.journal());
    let checkpoints = Checkpoints::find(&journal);
    let mut edits = Edits::new();
    for touched in touched {
        let Some(new) = touched.new else { continue };
        let mut had = touched
            .old
            .map(|at| on_statements(before, &old, at))
            .unwrap_or_default();
        for (posting, on) in on_statements(&journal, &checkpoints, new)
            .into_iter()
            .flat_map(|(key, postings)| postings.into_iter().map(move |at| (at, key.clone())))
        {
            // The same amount on the same statement as before: it is that one.
            if had.get_mut(&on).is_some_and(|had| had.pop().is_some()) {
                continue;
            }
            if complete.iter().any(|statement| on.is(statement)) {
                continue;
            }
            let txn = &journal.transactions[new];
            edits
                .entry(txn.index.0)
                .or_default()
                .extend(tag_aside(txn, posting, &on.date));
        }
    }
    let was = Closed::all(before)?;
    let mut leave = leave.clone();
    // What is on a statement now says whether it matches again.
    let changes = !complete.is_empty() || touched.iter().any(|touched| touched.old.is_some());
    if changes {
        let tags = unlocked(&scratch, std::mem::take(&mut edits))?;
        apply(&mut scratch, &tags)?;
    }
    let journal = Arc::clone(scratch.journal());
    for new in Closed::all(&journal)? {
        let Some(old) = was.iter().find(|old| old.is(&new)) else {
            continue;
        };
        let again = changes && !old.matches() && new.matches();
        if again {
            leave.restated.insert(finish::key(&new.checkpoint));
        }
        if (again || old.passes()) && new.asserted == old.asserted && !new.passes() {
            assert_instead(&journal, &new, new.held, &mut edits);
        }
    }
    let edits = unlocked(&scratch, edits)?;
    apply(&mut scratch, &edits)?;
    verify_but(before, &scratch, None, None, books, &leave)?;
    for new in Closed::all(scratch.journal())? {
        let old = was.iter().find(|old| old.is(&new));
        if old.is_some_and(|old| old.checkpoint.statement != new.checkpoint.statement)
            && !new.holds()
        {
            return Err(ReconcileError::Refused(format!(
                "it changes the balance on the {} statement of {}, and the entries on it don't \
                 come to that",
                words::name(&new.checkpoint.account.0),
                words::date(&new.checkpoint.date)
            )));
        }
    }
    if let Some(gone) = was.iter().find(|old| {
        !Checkpoints::find(scratch.journal())
            .all()
            .iter()
            .any(|new| key(new) == key(&old.checkpoint))
    }) {
        return Err(ReconcileError::Refused(format!(
            "it takes out the entry that closed the {} statement of {}. Remove that \
             reconciliation instead",
            words::name(&gone.checkpoint.account.0),
            words::date(&gone.checkpoint.date)
        )));
    }
    *editor = scratch;
    Ok(())
}

fn key(checkpoint: &Checkpoint) -> (&str, &str, &str, bool) {
    (
        &checkpoint.account.0,
        &checkpoint.commodity.0,
        &checkpoint.date,
        checkpoint.inclusive,
    )
}

/// An amount on a statement.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct OnStatement {
    account: String,
    commodity: String,
    date: String,
    quantity: Dec,
}

impl OnStatement {
    /// Whether it is the statement `checkpoint` closes.
    fn is(&self, checkpoint: &Checkpoint) -> bool {
        self.account == checkpoint.account.0
            && self.commodity == checkpoint.commodity.0
            && self.date == checkpoint.date
    }
}

/// The postings of the transaction at `position` that are on their account's
/// statement only because of their date, by which one and how much.
fn on_statements(
    journal: &Journal,
    checkpoints: &Checkpoints,
    position: usize,
) -> BTreeMap<OnStatement, Vec<usize>> {
    let txn = &journal.transactions[position];
    let mut on: BTreeMap<OnStatement, Vec<usize>> = BTreeMap::new();
    for (at, posting) in txn.postings.iter().enumerate() {
        for amount in &posting.amounts {
            if amount.quantity.is_zero() {
                continue;
            }
            let first = match OwnTag::of(posting) {
                OwnTag::Outstanding => continue,
                OwnTag::Reconciled(date) => {
                    checkpoints.first_from(&posting.account.0, &amount.commodity, &date)
                }
                OwnTag::None => checkpoints
                    .first_from(
                        &posting.account.0,
                        &amount.commodity,
                        effective_date(txn, posting),
                    )
                    .filter(|first| !first.only_tagged),
            };
            if let Some(first) = first {
                on.entry(OnStatement {
                    account: first.account.0.clone(),
                    commodity: first.commodity.0.clone(),
                    date: first.date.clone(),
                    quantity: amount.quantity,
                })
                .or_default()
                .push(at);
            }
        }
    }
    on
}

/// Entries already in the books that a reconciled period no longer matches
/// because of: they weren't on that statement. Tag them so, and move the
/// balances asserted from there on that are off because of them. A statement
/// that matches then asserts what the books hold.
///
/// # Errors
/// [`ReconcileError::Refused`] when that isn't all that is wrong with the
/// period, so that it would still not match, or when an entry was there when
/// it was reconciled. `editor` is unchanged.
pub fn set_aside(
    editor: &mut JournalEditor,
    entries: &[Tindex],
    books: Books,
) -> Result<(), ReconcileError> {
    let mut scratch = editor.clone();
    let before = Arc::clone(scratch.journal());
    let checkpoints = Checkpoints::find(&before);
    let periods = check_periods(&before, &checkpoints);
    let mut edits = Edits::new();
    let mut aside: HashMap<(usize, usize), Vec<&Commodity>> = HashMap::new();
    let mut fixed: Vec<usize> = Vec::new();
    for &index in entries {
        let position = before
            .transactions
            .iter()
            .position(|txn| txn.index == index)
            .ok_or(crate::EditError::TransactionNotFound(index.0))?;
        for (on, postings) in on_statements(&before, &checkpoints, position) {
            let period = checkpoints.all().iter().position(|checkpoint| {
                checkpoint.account.0 == on.account
                    && checkpoint.commodity.0 == on.commodity
                    && checkpoint.date == on.date
            });
            let Some(period) = period else { continue };
            // The other side of a transfer may have been on its statement.
            if !matches!(periods[period].state, PeriodState::Off(_)) {
                continue;
            }
            fixed.push(period);
            for posting in postings {
                aside
                    .entry((position, posting))
                    .or_default()
                    .push(&checkpoints.all()[period].commodity);
                let txn = &before.transactions[position];
                edits
                    .entry(txn.index.0)
                    .or_default()
                    .extend(tag_aside(txn, posting, &on.date));
            }
        }
    }
    if fixed.is_empty() {
        return Err(ReconcileError::Refused(
            "none of these entries is why a reconciled statement no longer matches".to_string(),
        ));
    }
    let tags = unlocked(&scratch, edits)?;
    apply(&mut scratch, &tags)?;
    let mut edits = Edits::new();
    for (was, closed) in Closed::all(&before)?
        .iter()
        .zip(Closed::all(scratch.journal())?)
    {
        if closed.passes() {
            continue;
        }
        if !was.matches() && closed.matches() {
            assert_instead(&before, &closed, closed.held, &mut edits);
            continue;
        }
        let moved = moved_before(&before, &closed.checkpoint, &aside)?;
        if !moved.is_zero() {
            assert_instead(&before, &closed, closed.asserted.add(moved)?, &mut edits);
        }
    }
    let edits = unlocked(&scratch, edits)?;
    apply(&mut scratch, &edits)?;

    // Matching again, all of it, and nothing that was right made wrong.
    let after = Arc::clone(scratch.journal());
    let checkpoints = Checkpoints::find(&after);
    let now = check_periods(&after, &checkpoints);
    for (at, period) in now.iter().enumerate() {
        let must_match = fixed.contains(&at) || periods[at].state == PeriodState::Matches;
        if !must_match || period.state == PeriodState::Matches {
            continue;
        }
        let checkpoint = period.checkpoint;
        let statement = format!(
            "the {} statement of {}",
            words::name(&checkpoint.account.0),
            words::date(&checkpoint.date)
        );
        return Err(ReconcileError::Refused(match period.state {
            PeriodState::Off(off) => format!(
                "{statement} would still be off by {}, so something else changed too",
                apart(&after, &checkpoint.commodity, off)
            ),
            _ => format!("{statement} has no balance to check it against"),
        }));
    }
    let closed = Closed::all(&after)?;
    if let Some(broken) = closed.iter().find(|closed| {
        closed.held != closed.asserted
            && fixed
                .iter()
                .any(|&at| key(&checkpoints.all()[at]) == key(&closed.checkpoint))
    }) {
        return Err(ReconcileError::Refused(format!(
            "the balance of {} at the end of {} would still be off by {}, so something else \
             changed too",
            words::name(&broken.checkpoint.account.0),
            words::date(&broken.checkpoint.date),
            apart(
                &after,
                &broken.checkpoint.commodity,
                broken.held.sub(broken.asserted)?
            )
        )));
    }
    still_pass(&before, &after, books)?;
    *editor = scratch;
    Ok(())
}

/// The edits that say a posting was not on the statement of `date`.
fn tag_aside(txn: &Transaction, posting: usize, date: &str) -> Vec<EditOp> {
    let set = |name: &str, value: Option<&str>| EditOp::SetPostingTag {
        posting,
        name: name.to_string(),
        value: value.map(str::to_string),
    };
    let tagged = matches!(OwnTag::of(&txn.postings[posting]), OwnTag::Reconciled(_));
    tagged
        .then(|| set(RECONCILED, None))
        .into_iter()
        .chain([set(OUTSTANDING, Some(date))])
        .collect()
}

/// How much the postings in `aside` moved what `checkpoint`'s balance check
/// finds: those hledger reads before it.
fn moved_before(
    journal: &Journal,
    checkpoint: &Checkpoint,
    aside: &HashMap<(usize, usize), Vec<&Commodity>>,
) -> Result<Dec, ReconcileError> {
    let mut moved = Dec::zero();
    for at in posting_order(journal) {
        let (position, posting) = (at.position as usize, at.posting as usize);
        if position == checkpoint.position {
            break;
        }
        let counted = aside
            .get(&(position, posting))
            .is_some_and(|commodities| commodities.contains(&&checkpoint.commodity));
        let line = &journal.transactions[position].postings[posting];
        if counted && covers(&checkpoint.account.0, checkpoint.inclusive, &line.account.0) {
            moved = moved.add(quantity_in(line, &checkpoint.commodity)?)?;
        }
    }
    Ok(moved)
}

/// The edit that makes `closed` assert `quantity`.
fn assert_instead(journal: &Journal, closed: &Closed, quantity: Dec, edits: &mut Edits) {
    let index = journal.transactions[closed.checkpoint.position].index.0;
    edits
        .entry(index)
        .or_default()
        .push(EditOp::SetAssertedQuantity {
            posting: closed.posting,
            quantity,
        });
}

/// `edits`, unless one is to an entry that can't be edited here.
fn unlocked(editor: &JournalEditor, edits: Edits) -> Result<Edits, ReconcileError> {
    let locks = locks(editor);
    for txn in &editor.journal().transactions {
        if edits.contains_key(&txn.index.0)
            && let Some(why) = locks(txn)
        {
            return Err(ReconcileError::Locked {
                entry: named(txn),
                why,
            });
        }
    }
    drop(locks);
    Ok(edits)
}
