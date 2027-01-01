//! Closing a statement, and taking one back.
//!
//! Both work on a copy of the editor and hand it over only when what would be
//! written has been shown to be true: the entries on the statement add up to
//! its figure, every other statement still says what it did, and no balance
//! check that passed before fails now, read as hledger reads the books. The
//! caller saves the result as one edit.

use super::checkpoint::{
    Checkpoint, CheckpointSpec, Checkpoints, OwnTag, covers, is_checkpoint, own_date, quantity_in,
};
use super::session::{Ask, Group, Locked, ReconcileError, Row, Session, apart, iso, named};
use super::{OUTSTANDING, RECONCILED, words};
use crate::assertions::{AssertionFailure, check_balance_assertions, effective_date};
use crate::decimal::Dec;
use crate::edit::{EditError, EditOp, JournalEditor};
use crate::model::{AccountName, Commodity, Journal, Status, Tindex, Transaction};
use crate::pipeline::processed;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

/// How these books are read and kept, which what is written has to survive.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Books {
    /// `=` rules are applied, as by `hledger --auto`.
    pub auto: bool,
    /// Edits keep the files in date order.
    pub sorted: bool,
}

/// A statement to close.
#[derive(Debug, Clone)]
pub struct Finish {
    pub ask: Ask,
    /// The date of the newest statement, when this one replaces it.
    pub reopen: Option<String>,
    /// The balance it shows, in the journal's sign: what is owed is negative.
    pub statement: Dec,
    /// The [`Row::id`]s that are on it.
    pub ticked: HashSet<String>,
    /// The [`Session::revision`] they were ticked in.
    pub revision: String,
    /// Give each ticked entry a `*`.
    pub mark_cleared: bool,
}

/// What closing a statement did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finished {
    pub account: String,
    pub commodity: Commodity,
    pub date: String,
    pub statement: Dec,
    /// How many entries are on it.
    pub ticked: usize,
    /// How many of those got a `*` now.
    pub marked: usize,
    /// How many dated by then are not on it.
    pub outstanding: usize,
}

/// Why each entry of `editor`'s journal can't be edited here, if it can't.
pub fn locks(editor: &JournalEditor) -> impl Fn(&Transaction) -> Option<Locked> {
    let journal = Arc::clone(editor.journal());
    let outside: RefCell<HashMap<PathBuf, bool>> = RefCell::default();
    move |txn| {
        if journal.is_from_csv(txn) {
            return Some(Locked::Csv);
        }
        let mut outside = outside.borrow_mut();
        let is_outside = match outside.get(&txn.source_file) {
            Some(&known) => known,
            None => {
                let found = editor.key_outside_folder(&txn.source_file);
                outside.insert(txn.source_file.clone(), found);
                found
            }
        };
        is_outside.then_some(Locked::OutsideFolder)
    }
}

/// The session for `ask` in `editor`'s journal. With `reopen`, the newest
/// statement (of that date) is opened again as it was left: its entries ticked,
/// and nothing written.
///
/// # Errors
/// [`ReconcileError`] when there is no such statement to reconcile.
pub fn open(
    editor: &JournalEditor,
    ask: &Ask,
    reopen: Option<&str>,
) -> Result<Session, ReconcileError> {
    let Some(reopen) = reopen else {
        return Session::of(editor.journal(), ask, &locks(editor));
    };
    let mut scratch = editor.clone();
    let removed = remove_in(&mut scratch, &ask.account, &ask.commodity, reopen)?;
    let mut session = reopened(&scratch, ask, &removed)?;
    // Where they are now, with the closing entry still there.
    for row in &mut session.rows {
        row.position += usize::from(row.position >= removed.position);
    }
    Ok(session)
}

fn reopened(
    scratch: &JournalEditor,
    ask: &Ask,
    removed: &Removed,
) -> Result<Session, ReconcileError> {
    let ask = Ask {
        inclusive: ask.inclusive.or(Some(removed.inclusive)),
        ..ask.clone()
    };
    let mut session = Session::of(scratch.journal(), &ask, &locks(scratch))?;
    for row in &mut session.rows {
        row.ticked = row.group != Group::After && removed.on.contains(&(row.position, row.posting));
    }
    Ok(session)
}

/// Close the statement `finish` describes. Everything is worked out again from
/// the journal, and nothing is changed unless the entries ticked come to the
/// statement's balance exactly. `editor` then holds the edit, unsaved.
///
/// # Errors
/// [`ReconcileError`]; `editor` is unchanged.
pub fn finish(
    editor: &mut JournalEditor,
    finish: &Finish,
    books: Books,
) -> Result<Finished, ReconcileError> {
    let mut scratch = editor.clone();
    // The books as they are, with the statement this one replaces.
    let before = Arc::clone(scratch.journal());
    let (session, replaced) = match &finish.reopen {
        None => {
            let session = Session::of(scratch.journal(), &finish.ask, &locks(&scratch))?;
            (session, None)
        }
        Some(date) => {
            let ask = &finish.ask;
            let removed = remove_in(&mut scratch, &ask.account, &ask.commodity, date)?;
            (reopened(&scratch, ask, &removed)?, Some(removed))
        }
    };
    if session.revision != finish.revision {
        return Err(ReconcileError::Changed);
    }
    let rows: HashSet<&str> = session.rows.iter().map(|row| row.id.as_str()).collect();
    if finish.ticked.iter().any(|id| !rows.contains(id.as_str())) {
        return Err(ReconcileError::Changed);
    }
    let ticked = |row: &Row| finish.ticked.contains(&row.id);
    let entry = |row: &Row| &scratch.journal().transactions[row.position];
    if let Some(after) = session
        .rows
        .iter()
        .find(|row| row.group == Group::After && ticked(row))
    {
        return Err(ReconcileError::DatedAfter(
            named(entry(after)),
            session.date.clone(),
        ));
    }
    let difference = session.difference(finish.statement, &finish.ticked)?;
    if !difference.is_zero() {
        return Err(ReconcileError::Difference(apart(
            scratch.journal(),
            &session.commodity,
            difference,
        )));
    }

    let edits = edits(&session, &scratch, finish)?;
    let spec = CheckpointSpec {
        account: AccountName(session.account.clone()),
        commodity: session.commodity.clone(),
        date: session.date.clone(),
        statement: finish.statement,
        only_tagged: false,
        inclusive: session.inclusive,
        computed: false,
    };
    apply(&mut scratch, &edits)?;
    scratch.add_checkpoint(&spec).map_err(|error| match error {
        EditError::CheckpointRefused { .. } => no_place(&session, &scratch, &spec),
        error => error.into(),
    })?;
    let taken = replaced.as_ref().map(|removed| &removed.key);
    verify(&before, &scratch, Some(&spec), taken, books)?;

    let due = |row: &&Row| matches!(row.group, Group::Current | Group::Waiting);
    let finished = Finished {
        ticked: session.rows.iter().filter(|row| ticked(row)).count(),
        marked: if finish.mark_cleared {
            session
                .rows
                .iter()
                .filter(|row| ticked(row) && row.status != Status::Cleared)
                .count()
        } else {
            0
        },
        outstanding: session
            .rows
            .iter()
            .filter(due)
            .filter(|row| !ticked(row))
            .count(),
        account: session.account,
        commodity: session.commodity,
        date: session.date,
        statement: finish.statement,
    };
    *editor = scratch;
    Ok(finished)
}

/// The edits that make the rule say what was ticked: a tag only where it says
/// otherwise, and a `*` on what was ticked.
fn edits(
    session: &Session,
    scratch: &JournalEditor,
    finish: &Finish,
) -> Result<Edits, ReconcileError> {
    let on = session.date.as_str();
    let mut edits = Edits::new();
    for row in session.rows.iter().filter(|row| row.group != Group::After) {
        let says = row.on;
        let ticked = finish.ticked.contains(&row.id);
        let set = |name: &str, value: Option<&str>| EditOp::SetPostingTag {
            posting: row.posting,
            name: name.to_string(),
            value: value.map(str::to_string),
        };
        let mut ops = Vec::new();
        if ticked && !says {
            if row.own == OwnTag::Outstanding {
                ops.push(set(OUTSTANDING, None));
            }
            ops.push(set(RECONCILED, Some(on)));
        } else if !ticked && says {
            if matches!(row.own, OwnTag::Reconciled(_)) {
                ops.push(set(RECONCILED, None));
            }
            ops.push(set(OUTSTANDING, Some(on)));
        }
        if ticked && finish.mark_cleared && row.status != Status::Cleared {
            ops.push(EditOp::SetPostingStatus {
                posting: row.posting,
                status: Status::Cleared,
            });
        }
        if ops.is_empty() {
            continue;
        }
        let txn = &scratch.journal().transactions[row.position];
        if let Some(why) = row.locked {
            return Err(ReconcileError::Locked {
                entry: named(txn),
                why,
            });
        }
        edits.entry(txn.index.0).or_default().extend(ops);
    }
    Ok(edits)
}

/// Edits by the transaction's [`Tindex`].
pub(super) type Edits = BTreeMap<u32, Vec<EditOp>>;

pub(super) fn apply(editor: &mut JournalEditor, edits: &Edits) -> Result<(), EditError> {
    let entries: Vec<_> = edits
        .iter()
        .map(|(&index, ops)| (Tindex(index), None, ops.as_slice()))
        .collect();
    editor.apply_entries(&entries)
}

/// Why the entry that closes the statement has nowhere to go.
fn no_place(session: &Session, scratch: &JournalEditor, spec: &CheckpointSpec) -> ReconcileError {
    if let Some(txn) = scratch.checkpoint_under_apply_account(spec) {
        return ReconcileError::Refused(format!(
            "{} is in a part of your file that starts with `apply account`, and Ledgeline can't \
             record a statement there",
            named(txn)
        ));
    }
    let account = words::name(&session.account);
    let date = words::date(&session.date);
    let transactions = &scratch.journal().transactions;
    let locks = locks(scratch);
    let last = transactions.iter().rev().find_map(|txn| {
        txn.postings
            .iter()
            .any(|posting| {
                covers(&session.account, session.inclusive, &posting.account.0)
                    && effective_date(txn, posting) <= session.date.as_str()
            })
            .then(|| (txn, locks(txn)))
    });
    ReconcileError::Refused(match last {
        Some((txn, Some(why))) => format!(
            "the balance of {account} is recorded after its last entry, {}, and {why}",
            named(txn)
        ),
        _ => format!(
            "an entry of {account} for {date} is written further down than later ones, so no \
             place in the file has its balance at the end of that day. Put your journal in date \
             order and try again"
        ),
    })
}

/// A statement taken back.
struct Removed {
    /// Which it was.
    key: Key,
    /// Where its closing entry was.
    position: usize,
    inclusive: bool,
    /// The lines that were on it, as they are now.
    on: HashSet<(usize, usize)>,
}

/// Take back the newest statement of `account`: delete the entry that closed
/// it, and the tags it left. An older check it had cleared is waiting again.
/// Entries stay `*`, because the bank did see them. `editor` then holds the
/// edit, unsaved.
///
/// # Errors
/// [`ReconcileError`]; `editor` is unchanged.
pub fn remove(
    editor: &mut JournalEditor,
    account: &str,
    commodity: &Commodity,
    date: &str,
    books: Books,
) -> Result<(), ReconcileError> {
    let mut scratch = editor.clone();
    let before = Arc::clone(scratch.journal());
    let removed = remove_in(&mut scratch, account, commodity, date)?;
    verify(&before, &scratch, None, Some(&removed.key), books)?;
    *editor = scratch;
    Ok(())
}

/// Only what the statement wrote is taken out: the tags with its own date, on
/// lines that move its commodity. Where one of those is also the other
/// currency's record, it stays.
fn remove_in(
    editor: &mut JournalEditor,
    account: &str,
    commodity: &Commodity,
    date: &str,
) -> Result<Removed, ReconcileError> {
    let date = iso(date)?;
    let journal = Arc::clone(editor.journal());
    let checkpoints = Checkpoints::find(&journal);
    let missing = || ReconcileError::NoSuchPeriod {
        account: account.to_string(),
        date: date.clone(),
    };
    let checkpoint = checkpoints
        .all()
        .iter()
        .rfind(|checkpoint| {
            checkpoint.account.0 == account
                && checkpoint.commodity == *commodity
                && checkpoint.date == date
        })
        .ok_or_else(missing)?;
    if let Some(newest) = checkpoints
        .latest(account, commodity)
        .filter(|newest| newest.date > checkpoint.date)
    {
        return Err(ReconcileError::NotNewest {
            account: account.to_string(),
            newest: newest.date.clone(),
        });
    }
    let closing = &journal.transactions[checkpoint.position];
    let only_closes = closing.postings.len() == 1
        && closing.postings[0]
            .amounts
            .iter()
            .all(|amount| amount.quantity.is_zero());
    if !only_closes {
        return Err(ReconcileError::Refused(format!(
            "{} records more than this statement, so delete it yourself if you want it gone",
            named(closing)
        )));
    }
    let locks = locks(editor);
    let locked = |txn: &Transaction| match locks(txn) {
        Some(why) => Err(ReconcileError::Locked {
            entry: named(txn),
            why,
        }),
        None => Ok(()),
    };
    locked(closing)?;
    let since = checkpoints
        .all()
        .iter()
        .rfind(|other| {
            other.position != checkpoint.position
                && other.commodity == *commodity
                && covers(&other.account.0, other.inclusive, account)
        })
        .map(|other| other.date.as_str());

    let mut edits = Edits::new();
    let mut on = HashSet::new();
    for (position, txn) in journal.transactions.iter().enumerate() {
        for (at, posting) in txn.postings.iter().enumerate() {
            if !covers(account, checkpoint.inclusive, &posting.account.0)
                || quantity_in(posting, commodity)?.is_zero()
            {
                continue;
            }
            if checkpoints.on_statement(txn, posting, commodity, &date) {
                on.insert((position - usize::from(position > checkpoint.position), at));
            }
            let set = |name: &str, value: Option<&str>| EditOp::SetPostingTag {
                posting: at,
                name: name.to_string(),
                value: value.map(str::to_string),
            };
            let day = effective_date(txn, posting);
            // The line has one tag, and another currency's statement may be
            // what it is for.
            let other = posting
                .amounts
                .iter()
                .filter(|amount| amount.commodity != *commodity && !amount.quantity.is_zero())
                .filter_map(|amount| {
                    checkpoints.first_from(&posting.account.0, &amount.commodity, day)
                })
                .min_by_key(|first| &first.date);
            // An earlier statement that would have the line, were it not
            // tagged.
            let left_off = checkpoints
                .first_from(&posting.account.0, commodity, day)
                .filter(|first| first.position != checkpoint.position && !first.only_tagged);
            let ops = match OwnTag::of(posting) {
                OwnTag::Outstanding
                    if own_date(posting, OUTSTANDING).as_deref() == Some(date.as_str()) =>
                {
                    let still = left_off
                        .into_iter()
                        .chain(other)
                        .map(|first| first.date.as_str())
                        .min();
                    if still == Some(date.as_str()) {
                        continue;
                    }
                    vec![set(OUTSTANDING, still)]
                }
                OwnTag::Reconciled(tagged)
                    if tagged == date
                        && other.is_none()
                        && since.is_none_or(|since| tagged.as_str() > since) =>
                {
                    // Left off the statement before, it is again.
                    let mut ops = vec![set(RECONCILED, None)];
                    if let Some(first) = left_off {
                        ops.push(set(OUTSTANDING, Some(&first.date)));
                    }
                    ops
                }
                _ => continue,
            };
            locked(txn)?;
            edits.entry(txn.index.0).or_default().extend(ops);
        }
    }
    let removed = Removed {
        key: key(checkpoint),
        position: checkpoint.position,
        inclusive: checkpoint.inclusive,
        on,
    };
    let closing = closing.index;
    drop(locks);
    if !edits.is_empty() {
        apply(editor, &edits)?;
    }
    editor.delete_checkpoint(closing)?;
    Ok(removed)
}

/// What a change may do that [`verify`] otherwise refuses.
#[derive(Debug, Clone, Default)]
pub(super) struct Leave {
    /// The statements that may add up to something else.
    pub restated: BTreeSet<Key>,
    /// A balance somebody wrote may fail, but not a statement's.
    pub wrong_balances: bool,
}

/// Refuse unless what `scratch` holds is true, against what the books said
/// `before`: `closed` is there and matches, every other statement but the one
/// `taken` back adds up to what it did, and no balance check fails that didn't.
pub(super) fn verify(
    before: &Arc<Journal>,
    scratch: &JournalEditor,
    closed: Option<&CheckpointSpec>,
    taken: Option<&Key>,
    books: Books,
) -> Result<(), ReconcileError> {
    verify_but(before, scratch, closed, taken, books, &Leave::default())
}

/// [`verify`], but for what `leave` allows.
pub(super) fn verify_but(
    before: &Arc<Journal>,
    scratch: &JournalEditor,
    closed: Option<&CheckpointSpec>,
    taken: Option<&Key>,
    books: Books,
    leave: &Leave,
) -> Result<(), ReconcileError> {
    holds(before, scratch.journal(), closed, taken, books, leave)?;
    if !books.sorted {
        return Ok(());
    }
    let mut sorted = scratch.clone();
    let files = sorted.dirty_sources();
    let moved = files
        .iter()
        .try_fold(0, |moved, file| {
            sorted
                .sort_sources(std::slice::from_ref(file))
                .map(|more| moved + more)
        })
        .unwrap_or(0);
    if moved == 0 {
        return Ok(());
    }
    holds(before, sorted.journal(), closed, taken, books, leave)
}

fn holds(
    before: &Arc<Journal>,
    after: &Arc<Journal>,
    closed: Option<&CheckpointSpec>,
    taken: Option<&Key>,
    books: Books,
    leave: &Leave,
) -> Result<(), ReconcileError> {
    let mut now = totals(after);
    if let Some(spec) = closed {
        let key = (
            spec.account.0.clone(),
            spec.commodity.0.clone(),
            spec.date.clone(),
            spec.inclusive,
        );
        let total = now.get_mut(&key).and_then(Vec::pop).flatten();
        if total != Some(spec.statement) {
            return Err(ReconcileError::Refused(
                "the entries would not have added up to your statement".to_string(),
            ));
        }
    }
    let mut were = totals(before);
    if let Some(taken) = taken
        && let Some(was) = were.get_mut(taken)
    {
        was.pop();
        if was.is_empty() {
            were.remove(taken);
        }
    }
    for (key, was) in were {
        let is = now.get(&key);
        // A change can take one out, and its caller looks for that.
        let gone = closed.is_none() && taken.is_none() && is.is_none();
        if !gone && is != Some(&was) && !leave.restated.contains(&key) {
            let (account, _, date, _) = key;
            return Err(ReconcileError::Refused(format!(
                "it would have changed what is on the {} statement of {}",
                words::name(&account),
                words::date(&date)
            )));
        }
    }
    still_pass_but(before, after, books, leave)
}

/// Refuse when a balance check that passed in `before` fails in `after`, read
/// as hledger reads the books.
pub(super) fn still_pass(
    before: &Arc<Journal>,
    after: &Arc<Journal>,
    books: Books,
) -> Result<(), ReconcileError> {
    still_pass_but(before, after, books, &Leave::default())
}

/// [`still_pass`], but for what `leave` allows.
fn still_pass_but(
    before: &Arc<Journal>,
    after: &Arc<Journal>,
    books: Books,
    leave: &Leave,
) -> Result<(), ReconcileError> {
    let failing = |journal: &Journal| {
        let mut failing = check_balance_assertions(journal)?;
        failing.retain(|one| {
            !leave.wrong_balances || is_checkpoint(&journal.transactions[one.transaction_index])
        });
        Ok::<_, ReconcileError>(failing)
    };
    let failed = counted(&failing(&processed(before, books.auto))?);
    let after_rules = failing(&processed(after, books.auto))?;
    let now = counted(&after_rules);
    let more = now
        .iter()
        .find(|(key, count)| **count > failed.get(*key).copied().unwrap_or(0));
    let Some((key, _)) = more else {
        return Ok(());
    };
    // With the rules off it passes, so it is what they add.
    if books.auto && counted(&failing(after)?).len() < now.len() {
        let (account, date, _) = key;
        return Err(ReconcileError::Refused(format!(
            "your automatic posting rules add to {}, so its balance on {} would be one thing with \
             them on and another with them off",
            words::name(account),
            words::date(date)
        )));
    }
    match after_rules.iter().find(|failure| which(failure) == *key) {
        Some(failure) => Err(ReconcileError::Balance(Box::new(failure.clone()))),
        None => Ok(()),
    }
}

/// Which statement: its account, commodity, date and whether it takes in
/// subaccounts.
pub type Key = (String, String, String, bool);

/// What each statement's entries add up to, by which statement it is.
fn totals(journal: &Journal) -> BTreeMap<Key, Vec<Option<Dec>>> {
    let checkpoints = Checkpoints::find(journal);
    let mut totals: BTreeMap<Key, Vec<Option<Dec>>> = BTreeMap::new();
    for (checkpoint, total) in checkpoints
        .all()
        .iter()
        .zip(checkpoints.statement_totals(journal))
    {
        totals.entry(key(checkpoint)).or_default().push(total);
    }
    totals
}

pub(super) fn key(checkpoint: &Checkpoint) -> Key {
    (
        checkpoint.account.0.clone(),
        checkpoint.commodity.0.clone(),
        checkpoint.date.clone(),
        checkpoint.inclusive,
    )
}

/// How many balance checks fail, by account, date and commodity.
fn counted(failures: &[AssertionFailure]) -> BTreeMap<(String, String, String), usize> {
    failures.iter().fold(BTreeMap::new(), |mut counted, one| {
        *counted.entry(which(one)).or_insert(0) += 1;
        counted
    })
}

fn which(failure: &AssertionFailure) -> (String, String, String) {
    (
        failure.account.0.clone(),
        failure.transaction_date.clone(),
        failure.commodity.0.clone(),
    )
}
