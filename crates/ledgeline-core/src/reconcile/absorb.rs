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
use super::finish::{Books, Edits, apply, locks, still_pass, verify};
use super::periods::{PeriodState, check_periods};
use super::session::{ReconcileError, apart, named};
use super::{OUTSTANDING, RECONCILED, words};
use crate::assertions::{
    AssertionFailure, check_balance_assertions, effective_date, posting_order,
};
use crate::decimal::Dec;
use crate::edit::{EditOp, JournalEditor};
use crate::model::{Commodity, Journal, Tindex, Transaction};
use crate::reports::periods::add_days;
use std::collections::{BTreeMap, HashMap};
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

    /// Whether it says what its statement said, and hledger's check of it
    /// passes.
    fn holds(&self) -> bool {
        self.held == self.asserted
            && self.total.is_some()
            && self.total == self.checkpoint.statement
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
    let was = Closed::all(before)?;
    if was.is_empty() {
        return Ok(Vec::new());
    }
    let is = Closed::all(after)?;
    let mut found: Vec<Affected> = Vec::new();
    for old in &was {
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
        // Against what it asserts, so that asserting something else is one too.
        let book = new
            .held
            .sub(new.asserted)?
            .sub(old.held.sub(old.asserted)?)?;
        if !statement.is_zero() || !book.is_zero() {
            found.push(affected(statement, book, false));
        }
    }
    Ok(found)
}

/// What to ask before an import that puts `added` into `journal`, and changes
/// the periods in `affected` by its edits to what is there. One yes answers for
/// both, so both are in it, and an account that both reach is named once. `None`
/// when neither reaches a period that is already reconciled, and there is
/// nothing to ask.
#[must_use]
pub fn into_reconciled<'a>(
    journal: &Journal,
    added: impl IntoIterator<Item = &'a Transaction>,
    affected: &[Affected],
) -> Option<String> {
    let checkpoints = Checkpoints::find(journal);
    let mut entries = 0;
    let mut accounts: BTreeMap<String, String> = BTreeMap::new();
    // How much they move each balance check. One of the check's own day goes in
    // after it, and only the next one sees it.
    let mut moved: HashMap<(&str, &Commodity, &str), Option<Dec>> = HashMap::new();
    for txn in added {
        let mut reaches = false;
        for posting in &txn.postings {
            for amount in posting.amounts.iter().filter(|a| !a.quantity.is_zero()) {
                let account = posting.account.0.as_str();
                let date = effective_date(txn, posting);
                if checkpoints
                    .first_from(account, &amount.commodity, date)
                    .is_none()
                {
                    continue;
                }
                reaches = true;
                let next_day = add_days(date, 1);
                if let Some(next) = checkpoints.first_from(account, &amount.commodity, &next_day) {
                    let total = moved
                        .entry((&next.account.0, &next.commodity, &next.date))
                        .or_insert_with(|| Some(Dec::zero()));
                    *total = total.and_then(|total| total.add(amount.quantity).ok());
                }
                if let Some(newest) = checkpoints.latest(account, &amount.commodity) {
                    accounts.insert(newest.account.0.clone(), newest.date.clone());
                }
            }
        }
        entries += usize::from(reaches);
    }
    let (same, others): (Vec<&Affected>, Vec<&Affected>) = affected
        .iter()
        .partition(|one| accounts.contains_key(&one.account));
    let new = (entries > 0).then(|| {
        let (are, them) = if entries == 1 {
            ("is", "it")
        } else {
            ("are", "them")
        };
        let fails = same.iter().any(|one| !one.book.is_zero())
            || moved
                .values()
                .any(|total| total.is_none_or(|total| !total.is_zero()));
        format!(
            "{entries} of these entries {are} dated in a period you have already reconciled: {}. \
             Importing {them} changes what the books say about it, and {} until you have put it \
             right.",
            through(&accounts),
            consequence(fails),
        )
    });
    let changed = changed_in(&others, new.is_some());
    match (new, changed) {
        (Some(new), Some(changed)) => Some(format!("{new} {changed}")),
        (new, changed) => new.or(changed),
    }
}

/// The same for what isn't only new entries. `also`: it comes after that.
fn changed_in(affected: &[&Affected], also: bool) -> Option<String> {
    let accounts = affected
        .iter()
        .map(|one| (one.account.clone(), one.date.clone()))
        .collect();
    (!affected.is_empty()).then(|| {
        format!(
            "{} entries in a period you have already reconciled: {}, and {} until you have put it \
             right.",
            if also {
                "It also changes"
            } else {
                "This changes"
            },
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

/// `editor` holds a change, unsaved, to what the books said `before`. Make it
/// one that leaves every statement as it was: a line now dated in a reconciled
/// period, and not in it before, was not on that statement, and the balances
/// asserted from there on are what the books hold now.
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
            let txn = &journal.transactions[new];
            edits
                .entry(txn.index.0)
                .or_default()
                .extend(tag_aside(txn, posting, &on.date));
        }
    }
    let was = Closed::all(before)?;
    for new in Closed::all(&journal)? {
        let Some(old) = was.iter().find(|old| old.is(&new)) else {
            continue;
        };
        let moved = new.held.sub(old.held)?;
        if new.asserted == old.asserted && !moved.is_zero() {
            assert_instead(&journal, &new, new.asserted.add(moved)?, &mut edits)?;
        }
    }
    let edits = unlocked(&scratch, edits)?;
    apply(&mut scratch, &edits)?;
    verify(before, &scratch, None, None, books)?;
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
/// balances asserted from there on that are off because of them.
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
    for closed in Closed::all(&before)? {
        if closed.held == closed.asserted {
            continue;
        }
        let moved = moved_before(&before, &closed.checkpoint, &aside)?;
        if !moved.is_zero() {
            assert_instead(&before, &closed, closed.asserted.add(moved)?, &mut edits)?;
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
fn assert_instead(
    journal: &Journal,
    closed: &Closed,
    quantity: Dec,
    edits: &mut Edits,
) -> Result<(), ReconcileError> {
    let mut txn: Transaction = journal.transactions[closed.checkpoint.position].clone();
    let index = txn.index.0;
    if let Some(assertion) = &mut txn.postings[closed.posting].balance_assertion {
        let places = assertion.amount.style.precision;
        assertion.amount.quantity = quantity.rounded(places.max(quantity.normalized().places))?;
    }
    // One entry can close several statements; each is set on the last text.
    let ops = edits.entry(index).or_default();
    if let Some(EditOp::Replace(earlier)) = ops.first_mut() {
        earlier.postings[closed.posting]
            .balance_assertion
            .clone_from(&txn.postings[closed.posting].balance_assertion);
    } else {
        ops.insert(0, EditOp::Replace(Box::new(txn)));
    }
    Ok(())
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
