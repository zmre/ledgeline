//! What an import does with the lines its source marks reconciled.
//!
//! [`ledgeline_core::reconcile::plan_flags_with`] decides what to write. This lines
//! an export's entries up with the journal's for it, and says the result in
//! words, the same ones for the preview, the commit and the command line.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

use ledgeline_core::accrual::tag_value;
use ledgeline_core::assertions::effective_date;
use ledgeline_core::edit::{EditOp, format_transaction, render_amount};
use ledgeline_core::edit_wire::infer_style;
use ledgeline_core::import::details::{Found, both, pair_postings, with_side};
use ledgeline_core::journal_text;
use ledgeline_core::model::{Amount, Commodity, Journal, Posting, Tindex, Transaction};
use ledgeline_core::qb_journal::{ImportSource, QbJournal, SourceRole};
use ledgeline_core::reconcile::checkpoint::names_its_statement;
use ledgeline_core::reconcile::{
    AccountFlags, CheckpointSpec, Checkpoints, FlaggedEntry, HeldLines, NoCheckpoint, OUTSTANDING,
    Place, RECONCILED, Restated, plan_flags_with, set_tag, words::date as readable_date,
};
use ledgeline_core::reimport::{ID_TAG, IdIndex, RowClassification};
use ledgeline_core::{Dec, JournalEditor};
use serde::Serialize;

use crate::Snapshot;
use crate::edit_api::{ImportWrite, Replacement};
use crate::error::AppError;
use crate::import_details;
use crate::import_transfers::{Join, Side};
use crate::import_typed::{Typed, as_typed};
use crate::qb_journal_api::{Classified, UpdateScope, replaced_lines, replacement_for};
use crate::redact::Redactor;

/// What an export says about reconciling, besides its lines.
#[derive(Debug, Clone)]
pub(crate) struct Marks {
    source: ImportSource,
    /// Each journal account the export's accounts map to.
    fed: BTreeMap<String, Fed>,
    /// The export's own complaints: marks with no line, by account.
    unplaced: Vec<String>,
}

/// What the export calls one journal account.
#[derive(Debug, Clone, Default)]
struct Fed {
    names: BTreeSet<String>,
    no_checkpoint: Option<NoCheckpoint>,
    /// Reconciled records of these accounts that can't be read.
    left_out: usize,
}

impl Marks {
    /// What `parsed` says. A source that doesn't mark lines reconciled says
    /// nothing, but what it adds can still fall in a period that is closed.
    /// `renamed` is `parsed` with the names its lines are looked up
    /// under ([`ledgeline_core::qb_import::under_earlier_names`]), and
    /// `resolve` the journal account each is.
    pub(crate) fn of(
        parsed: &QbJournal,
        renamed: &QbJournal,
        resolve: impl Fn(&str) -> Option<String>,
    ) -> Self {
        let mut accounts: HashMap<&str, Option<String>> = HashMap::new();
        let mut money: BTreeMap<String, Fed> = BTreeMap::new();
        let mut holdings: BTreeMap<String, Fed> = BTreeMap::new();
        let named = parsed.transactions.iter().flat_map(|txn| &txn.postings);
        let looked_up = renamed.transactions.iter().flat_map(|txn| &txn.postings);
        let mut seen = BTreeSet::new();
        for (posting, looked_up) in named.zip(looked_up) {
            let role = parsed
                .sources
                .get(&posting.account)
                .map(|source| source.role);
            let is_account = matches!(role, Some(SourceRole::Account | SourceRole::TransferTarget));
            if !(is_account || posting.reconciled)
                || !seen.insert((posting.account.as_str(), looked_up.account.as_str()))
            {
                continue;
            }
            let account = accounts
                .entry(&looked_up.account)
                .or_insert_with(|| resolve(&looked_up.account));
            let Some(account) = account else { continue };
            // What an investment account holds is not an account of its own.
            let into = if role == Some(SourceRole::Derived) {
                &mut holdings
            } else {
                &mut money
            };
            into.entry(account.clone())
                .or_default()
                .names
                .insert(posting.account.clone());
        }
        for fed in money.values_mut() {
            if fed.names.len() > 1 {
                let names = fed.names.iter().cloned().collect();
                fed.no_checkpoint = Some(NoCheckpoint::SeveralSources(names));
            }
            let unread = parsed.problems.iter().filter(|problem| problem.reconciled);
            fed.left_out = unread
                .filter(|problem| {
                    let account = problem.account.as_ref();
                    account.is_some_and(|name| fed.names.contains(name))
                })
                .count();
        }
        for (account, fed) in holdings {
            money.entry(account).or_insert(Fed {
                no_checkpoint: Some(NoCheckpoint::Units),
                ..fed
            });
        }
        Self {
            source: parsed.source,
            fed: money,
            unplaced: unplaced(parsed),
        }
    }

    fn tags_only(&self, refused: &BTreeSet<String>) -> BTreeMap<String, NoCheckpoint> {
        let known = self
            .fed
            .iter()
            .filter_map(|(account, fed)| Some((account.clone(), fed.no_checkpoint.clone()?)));
        refused
            .iter()
            .map(|account| (account.clone(), NoCheckpoint::CannotPass))
            .chain(known)
            .collect()
    }

    fn wire(&self, journal: &Journal, flags: &AccountFlags, redactor: &Redactor) -> WireReconciled {
        let fed = self.fed.get(&flags.account.0);
        let sources: Vec<String> = fed.map_or_else(
            || vec![flags.account.0.clone()],
            |fed| fed.names.iter().cloned().collect(),
        );
        let balance = flags
            .balance
            .map(|balance| money(journal, &flags.commodity, balance));
        let message = self.message(flags, &sources, balance.as_deref());
        WireReconciled {
            account: redactor.apply(&flags.account.0),
            sources: sources.iter().map(|name| redactor.apply(name)).collect(),
            through: flags.through.clone(),
            balance,
            checkpoint: flags.no_checkpoint.is_none() && flags.through.is_some(),
            recorded: flags.recorded,
            unrecorded: flags.unrecorded,
            corrects: flags.corrects.first().map(|check| check.date.clone()),
            message: redactor.apply(&message),
        }
    }

    /// One account's result, in a sentence or a few.
    fn message(&self, flags: &AccountFlags, sources: &[String], balance: Option<&str>) -> String {
        let name = sources.join(" and ");
        let file = file_name(self.source);
        let through = flags.through.as_deref().map(readable_date);
        let left_out = self.fed.get(&flags.account.0).map_or(0, |fed| fed.left_out);
        let mut said = Vec::new();
        match (&flags.no_checkpoint, &through, balance) {
            (Some(NoCheckpoint::NotRecorded), ..) => said.push(format!(
                "{name}: {} reconciled in {file}, and in the journal already without saying so. \
                 Fill in missing details to mark {}.",
                counted(flags.unrecorded, "entry is", "entries are"),
                if flags.unrecorded == 1 { "it" } else { "them" }
            )),
            (Some(NoCheckpoint::Units), Some(through), _) => said.push(format!(
                "{name}: {} reconciled in {file} through {through}. Shares are marked but have \
                 no balance check.",
                counted(flags.recorded, "line is", "lines are")
            )),
            (_, Some(through), Some(balance)) => said.push(format!(
                "{name}: reconciled in {file} through {through}, balance {balance}. Does that \
                 match your last statement?"
            )),
            _ => {}
        }
        if left_out > 0 {
            said.push(format!(
                "The balance leaves out {} that can't be read.",
                counted(left_out, "reconciled record", "reconciled records")
            ));
        }
        match &flags.no_checkpoint {
            Some(NoCheckpoint::SeveralSources(_)) => said.push(format!(
                "They are one account in the journal ({}), so the reconciled entries are marked \
                 and no balance check is added.",
                flags.account.0
            )),
            Some(NoCheckpoint::AlreadyReconciled { through }) if flags.recorded > 0 => {
                said.push(format!(
                    "The journal is reconciled through {} already, so the entries are marked and \
                     no balance check is added.",
                    readable_date(through)
                ));
            }
            Some(NoCheckpoint::CannotPass) => said.push(
                "A balance check for that day can't be shown to pass, so the reconciled entries \
                 are marked and none is added."
                    .to_string(),
            ),
            _ => {}
        }
        if flags.unrecorded > 0 && flags.no_checkpoint != Some(NoCheckpoint::NotRecorded) {
            said.push(format!(
                "{} not marked, because Ledgeline doesn't change the file.",
                counted(flags.unrecorded, "entry is", "entries are")
            ));
        }
        for (nth, corrected) in flags.corrects.iter().enumerate() {
            let about = match nth {
                0 if said.is_empty() => format!("{name}: this"),
                0 => "This".to_string(),
                _ => "This also".to_string(),
            };
            said.push(corrected.message(&about));
        }
        said.join(" ")
    }
}

/// What `planned` comes to, ready to send: the accounts it has something to say
/// about, and the marks that aren't kept. `marks` is `None` for a source that
/// doesn't say what is reconciled; the journal can have marks all the same.
pub(crate) fn report(
    marks: Option<&Marks>,
    journal: &Journal,
    planned: &PlannedMarks,
    redactor: &Redactor,
) -> WireMarks {
    let mut notes = marks.map_or_else(Vec::new, |marks| marks.unplaced.clone());
    if planned.unmatched > 0 {
        notes.push(format!(
            "{} not marked reconciled: the journal's copy has another amount or account.",
            counted(planned.unmatched, "line is", "lines are")
        ));
    }
    if let Some((date, description)) = &planned.first_dropped {
        let one = planned.dropped == 1;
        notes.push(format!(
            "{} no longer marked reconciled: the file has another amount for {}. {} in {} \
             {description}.",
            counted(planned.dropped, "line is", "lines are"),
            if one { "it" } else { "them" },
            if one { "It is" } else { "The first is" },
            readable_date(date)
        ));
    }
    let accounts = marks.map_or_else(Vec::new, |marks| {
        let accounts = planned.accounts.iter();
        accounts
            .map(|account| marks.wire(journal, account, redactor))
            .collect()
    });
    WireMarks {
        reconciled: accounts,
        reconciled_notes: notes.iter().map(|note| redactor.apply(note)).collect(),
    }
}

/// How many of `existing`'s reconciled lines aren't after `incoming` replaces
/// them, and `flags` don't say that they are.
fn dropped_marks(
    checkpoints: &Checkpoints,
    existing: &Transaction,
    incoming: &[Posting],
    flags: &[Option<bool>],
) -> usize {
    let lines = replaced_lines(&existing.postings, incoming);
    let kept = |was: usize| {
        lines.iter().enumerate().any(|(at, line)| {
            let is_reconciled = || flags.get(at).copied().flatten() == Some(true);
            line.is_some_and(|(from, same)| from == was && (same || is_reconciled()))
        })
    };
    let was_reconciled = |line: &Posting| {
        tag_value(&line.tags, RECONCILED).is_some()
            || closed_by(checkpoints, existing, line).is_some()
    };
    let lines = existing.postings.iter().enumerate();
    lines
        .filter(|(at, line)| was_reconciled(line) && !kept(*at))
        .count()
}

/// The date of the first statement that `line` of `entry` could be on, when it
/// is on it.
fn closed_by(checkpoints: &Checkpoints, entry: &Transaction, line: &Posting) -> Option<String> {
    let date = effective_date(entry, line);
    line.amounts.iter().find_map(|amount| {
        let first = checkpoints.first_from(&line.account.0, &amount.commodity, date)?;
        checkpoints
            .on_statement(entry, line, &amount.commodity, &first.date)
            .then(|| first.date.clone())
    })
}

/// Say that each line of `written` is on no statement that would be on a closed
/// one only for its date. Nobody has seen it there: it is new to the entry, or
/// was somewhere else, or had another amount in `existing`, and `flags` don't
/// say that it is reconciled.
fn keep_off_closed_statements(
    checkpoints: &Checkpoints,
    existing: &Transaction,
    written: &mut Transaction,
    flags: &[Option<bool>],
) {
    let was_there = |from: Option<(usize, bool)>| {
        from.is_some_and(|(from, same)| {
            same && closed_by(checkpoints, existing, &existing.postings[from]).is_some()
        })
    };
    let lines = replaced_lines(&existing.postings, &written.postings);
    let new: Vec<(usize, String)> = lines
        .into_iter()
        .enumerate()
        .filter(|(at, from)| flags.get(*at).copied().flatten() != Some(true) && !was_there(*from))
        .filter_map(|(at, _)| {
            let line = &written.postings[at];
            let closed = closed_by(checkpoints, written, line)?;
            (!names_its_statement(line)).then_some((at, closed))
        })
        .collect();
    for (at, closed) in new {
        set_tag(&mut written.postings[at], OUTSTANDING, Some(&closed));
    }
}

/// The marks with no line to go on, one sentence per account.
fn unplaced(parsed: &QbJournal) -> Vec<String> {
    let mut by_account: BTreeMap<&str, (usize, usize, &str)> = BTreeMap::new();
    for mark in &parsed.unplaced_marks {
        by_account
            .entry(&mark.account)
            .or_insert((0, mark.line, &mark.date))
            .0 += 1;
    }
    by_account
        .into_iter()
        .map(|(account, (count, line, date))| {
            format!(
                "{account}: {} reconciled but moved nothing in this account, so there is no line \
                 to mark. {}: line {line}, {}.",
                counted(count, "record is", "records are"),
                if count == 1 { "It is" } else { "The first is" },
                readable_date(date)
            )
        })
        .collect()
}

/// What the source is called in a sentence.
fn file_name(source: ImportSource) -> &'static str {
    match source {
        ImportSource::Qif => "the QIF file",
        other => other.label(),
    }
}

fn counted(count: usize, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}

/// `quantity` of `commodity`, as `journal` writes it.
pub(crate) fn money(journal: &Journal, commodity: &Commodity, quantity: Dec) -> String {
    let style = infer_style(journal, commodity, quantity.places);
    render_amount(&Amount {
        quantity: quantity
            .rounded(style.precision.max(quantity.normalized().places))
            .unwrap_or(quantity),
        style,
        commodity: commodity.clone(),
        cost: None,
        lot: None,
        commodity_as_written: None,
    })
}

/// The reconciled part of a preview or a commit.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireMarks {
    /// Each account the export says is reconciled and the import has something
    /// to write, or to say, about. Empty while accounts are unmapped.
    reconciled: Vec<WireReconciled>,
    /// Reconciled marks that are not kept, and why.
    reconciled_notes: Vec<String>,
}

impl WireMarks {
    /// All of it in words, one entry per account, then the notes.
    pub(crate) fn sentences(self) -> Vec<String> {
        self.reconciled
            .into_iter()
            .map(|account| account.message)
            .chain(self.reconciled_notes)
            .collect()
    }
}

/// What an import does with one account's reconciled marks.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireReconciled {
    /// The journal's account.
    account: String,
    /// What the export calls it.
    sources: Vec<String>,
    /// The date of its last reconciled line.
    through: Option<String>,
    /// What is reconciled by then, added up, written as the journal writes it.
    balance: Option<String>,
    /// Whether a balance check for that day is written.
    checkpoint: bool,
    /// How many lines are newly marked reconciled.
    recorded: usize,
    /// How many are reconciled in the export and not in the journal afterwards.
    unrecorded: usize,
    /// The day of the first balance check in the journal that is corrected for
    /// what the import adds before it.
    corrects: Option<String>,
    /// All of this in words.
    message: String,
}

/// What [`plan`] works out, besides what to write.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct PlannedMarks {
    pub(crate) accounts: Vec<AccountFlags>,
    /// Reconciled lines of entries the journal holds with another amount or
    /// account.
    unmatched: usize,
    /// Lines the journal has as reconciled and that an update gives another
    /// amount, so they aren't any more.
    dropped: usize,
    /// The date and the description of the first entry with one.
    first_dropped: Option<(String, String)>,
    /// What the entries the journal holds are missing, when they are to get it.
    pub(crate) found: Vec<Found>,
}

impl PlannedMarks {
    /// How many lines of entries the journal had already are newly recorded as
    /// reconciled.
    pub(crate) fn recorded_held(&self) -> usize {
        let held = self.accounts.iter().map(|account| account.recorded_held);
        held.sum()
    }
}

/// `flags`, which are about `from`, for the same lines in `to`: the line with
/// the same account and amount, or `None`. With `moved` a line may also have
/// gone to another account.
pub(crate) fn carried_flags(
    from: &[Posting],
    flags: &[Option<bool>],
    to: &[Posting],
    moved: bool,
) -> Vec<Option<bool>> {
    let mut carried: Vec<Option<bool>> = vec![None; to.len()];
    let pairs = pair_postings(from, to, moved);
    for (was, now) in pairs.into_iter().enumerate() {
        if let Some(now) = now {
            carried[now] = flags.get(was).copied().flatten();
        }
    }
    carried
}

/// Add `flags`, which are about `from`, to those `known` of the same lines in
/// `to` that `is_free` says can get one. The others keep what they have.
fn add_flags(
    known: &mut [Option<bool>],
    is_free: impl Fn(Option<bool>) -> bool,
    (from, flags): (&[Posting], &[Option<bool>]),
    to: &[Posting],
) {
    let free: Vec<usize> = (0..to.len()).filter(|&at| is_free(known[at])).collect();
    let lines: Vec<Posting> = free.iter().map(|&at| to[at].clone()).collect();
    for (at, flag) in free
        .into_iter()
        .zip(carried_flags(from, flags, &lines, false))
    {
        known[at] = flag.or(known[at]);
    }
}

/// Work out everything an import of `rows` writes to `journal`: the entries
/// `scope` covers, and what records the source's reconciled marks. With `fill`
/// the entries it holds also get what they are missing of what the source says.
/// A new entry that is one the journal has already isn't added: that one gets
/// its id. Each account in `refused` gets no balance check.
///
/// # Errors
/// `409` when the entry that a new one is isn't there any more, or can't be
/// given the id; `500` when a total overflows.
#[expect(
    clippy::too_many_arguments,
    reason = "each is a different thing to know"
)]
pub(crate) fn plan(
    journal: &Journal,
    index: &IdIndex<'_>,
    rows: &[Classified],
    scope: &UpdateScope,
    fill: bool,
    marks: Option<&Marks>,
    editable: &dyn Fn(&Transaction) -> bool,
    refused: &BTreeSet<String>,
) -> Result<(ImportWrite, PlannedMarks), AppError> {
    let mut additions: Vec<(Transaction, &Classified)> = Vec::new();
    let mut replacements: Vec<(Replacement, Cow<'_, Classified>)> = Vec::new();
    let mut held: Vec<(usize, &Classified)> = Vec::new();
    let mut removed: Vec<usize> = Vec::new();
    let mut named: Vec<(Tindex, &str)> = Vec::new();
    for row in rows {
        if let Some(same) = &row.same {
            let position = same.position_in(journal)?;
            let typed = &journal.transactions[position];
            let elsewhere = same.fit.elsewhere.iter();
            named.extend(elsewhere.filter_map(|there| Some((there.index, there.id.as_deref()?))));
            match as_typed(row, typed, &same.fit).ok_or_else(crate::import_similar::changed)? {
                Typed::Named => {
                    held.push((position, row));
                    named.extend(same.fit.ids.iter().map(|id| (typed.index, id.as_str())));
                }
                Typed::Written(row) => {
                    let (replacement, others) = joined(journal, &row)?;
                    replacements.push((replacement, Cow::Owned(*row)));
                    removed.extend(others);
                }
            }
            continue;
        }
        match &row.join {
            Some(Join::Into) => {
                let position = place_of(journal, index, row);
                let position = position.filter(|&at| {
                    let line = row.part_of.as_ref().map(|part| &part.line);
                    line.is_some_and(|line| line.place_in(&journal.transactions[at]).is_some())
                });
                held.push((position.ok_or_else(|| other_side_changed(row))?, row));
                continue;
            }
            Some(Join::Over(_)) => {
                let (replacement, others) = joined(journal, row)?;
                replacements.push((replacement, Cow::Borrowed(row)));
                removed.extend(others);
                continue;
            }
            None => {}
        }
        if row.classification == RowClassification::New {
            additions.push((row.transaction.clone(), row));
            continue;
        }
        let replacement = scope
            .writes(row)
            .then(|| replacement_for(index, row))
            .flatten();
        if let Some(replacement) = replacement {
            replacements.push((replacement, Cow::Borrowed(row)));
        } else if marks.is_some() || fill {
            held.extend(place_of(journal, index, row).map(|position| (position, row)));
        }
    }

    // What is written over them has all that they are to get.
    let replaced = replacements.iter();
    let replaced = replaced.filter_map(|(what, _)| position_of(journal, what.index));
    let replaced: BTreeSet<usize> = replaced.chain(removed.iter().copied()).collect();
    held.retain(|(position, _)| !replaced.contains(position));

    let mut planned = PlannedMarks::default();
    let mut tags: BTreeMap<u32, Vec<EditOp>> = BTreeMap::new();
    let mut checkpoints: Vec<CheckpointSpec> = Vec::new();
    let mut restated = Restated::new();
    let told = told(journal, &held);
    for (&position, entry) in &told {
        let was = &journal.transactions[position];
        let lines = was.postings.iter().zip(&entry.postings).enumerate();
        let ops = lines
            .filter(|(_, (was, now))| was.comment != now.comment)
            .map(|(posting, (_, now))| EditOp::SetPostingComment {
                posting,
                comment: Some(now.comment.clone()),
            });
        tags.entry(was.index.0).or_default().extend(ops);
    }
    if fill {
        planned.found = import_details::find(journal, index, &held, &told, editable);
        for entry in planned.found.iter().filter(|entry| entry.is_filled()) {
            let ops = tags.entry(entry.index.0).or_default();
            ops.extend(entry.missing.ops.iter().cloned());
        }
    }
    let gains_id = |row: &Classified| row.same.is_some() || row.join.is_some();
    for &(position, row) in held.iter().filter(|(_, row)| gains_id(row)) {
        let entry = &journal.transactions[position];
        if !editable(entry) {
            return Err(crate::import_similar::changed());
        }
        add_id(tags.entry(entry.index.0).or_default(), &row.id);
    }
    for (index, id) in named {
        add_id(tags.entry(index.0).or_default(), id);
    }
    let is_apart = rows.iter().any(|row| !row.reconciled_in.is_empty());
    let closed = if replacements.is_empty() && !is_apart {
        Checkpoints::default()
    } else {
        Checkpoints::find(journal)
    };
    for (replacement, row) in &mut replacements {
        let written = &mut replacement.transaction;
        let dropped = position_of(journal, replacement.index).map_or(0, |position| {
            let existing = match &row.join {
                Some(Join::Over(sides)) => all_of(&closed, sides, &written.postings),
                _ => None,
            };
            let existing = existing
                .as_ref()
                .unwrap_or_else(|| &journal.transactions[position]);
            keep_off_closed_statements(&closed, existing, written, &row.flags);
            dropped_marks(&closed, existing, &written.postings, &row.flags)
        });
        if dropped > 0 {
            planned.dropped += dropped;
            planned
                .first_dropped
                .get_or_insert_with(|| (written.date.clone(), written.description.clone()));
        }
    }
    if let Some(marks) = marks {
        let new = additions.iter().map(|(transaction, row)| FlaggedEntry {
            transaction,
            flags: row.flags.clone(),
            place: Place::New,
        });
        let rewritten = replacements.iter().map(|(replacement, row)| FlaggedEntry {
            transaction: &replacement.transaction,
            flags: row.flags.clone(),
            place: Place::Replaces {
                position: position_of(journal, replacement.index).unwrap_or(usize::MAX),
            },
        });
        let claims = |flags: &[Option<bool>]| flags.iter().filter(|f| **f == Some(true)).count();
        // One entry can be both sides of a transfer, or a split's several.
        let mut flags: BTreeMap<usize, Vec<Option<bool>>> = BTreeMap::new();
        for &(position, row) in &held {
            let entry = &journal.transactions[position];
            let postings = &entry.postings;
            let known = flags
                .entry(position)
                .or_insert_with(|| vec![None; postings.len()]);
            let before = claims(known);
            let mut flags = row.flags.clone();
            let mut wanted = claims(&flags);
            let part = row.part_of.as_ref();
            if let Some(line) = part.and_then(|part| part.line.place_in(entry))
                && let Some(own) = own_line(row, &postings[line])
                && let Some(flag) = flags.get_mut(own).and_then(Option::take)
            {
                // What is several of the file's lines is reconciled if they all
                // are.
                if known[line] == Some(true) && flag {
                    wanted -= 1;
                }
                known[line] = Some(known[line].unwrap_or(true) && flag);
            }
            // A line that has one is another entry's.
            let own = (&*row.transaction.postings, &*flags);
            add_flags(known, |flag| flag.is_none(), own, postings);
            planned.unmatched += (before + wanted).saturating_sub(claims(known));
        }
        // What is there twice is reconciled on the line of the one that is its own. An
        // earlier file can have paired them another way: then the line that is reconciled
        // already is the one meant, or both are, when each is the other's.
        let reconciled = |position: usize, line: &Posting| {
            let entry = &journal.transactions[position];
            let lines = entry.postings.iter().enumerate();
            let like = lines.filter(|(_, own)| crate::import_transfers::is_like(own, line));
            let closed = &closed;
            let there = like.filter(move |(_, own)| {
                let first = own.amounts.first();
                first.is_some_and(|amount| closed.is_reconciled(entry, own, &amount.commodity))
            });
            there.map(|(at, _)| at).collect::<Vec<_>>()
        };
        let apart = rows.iter().filter(|row| !row.reconciled_in.is_empty());
        let apart: Vec<(Option<usize>, Option<usize>, &Posting)> = apart
            .flat_map(|row| {
                let own = place_of(journal, index, row);
                let others = row.reconciled_in.iter();
                others.map(move |(other, line)| (own, position_of(journal, *other), line))
            })
            .collect();
        let both: HashSet<_> = apart.iter().map(|(own, other, _)| (*own, *other)).collect();
        for &(own, other, line) in &apart {
            // Another of the file's lines can have that one.
            let mut there = own.map_or_else(Vec::new, |at| reconciled(at, line));
            let known = own.and_then(|at| flags.get_mut(&at));
            there.retain(|&at| known.as_ref().is_none_or(|known| known[at] != Some(true)));
            if let Some(&at) = there.first() {
                if let Some(known) = known {
                    known[at] = Some(true);
                }
                continue;
            }
            let is_each_others = both.contains(&(other, own));
            let is_taken = |at: usize| is_each_others && !reconciled(at, line).is_empty();
            // The other of the two when there is no line left in one.
            let places = if other.is_some_and(is_taken) {
                [own, other]
            } else {
                [other, own]
            };
            let places = places.into_iter().flatten();
            let known = places
                .filter(|at| !replaced.contains(at))
                .find(|&position| {
                    let postings = &journal.transactions[position].postings;
                    let known = flags.entry(position);
                    let known = known.or_insert_with(|| vec![None; postings.len()]);
                    let before = claims(known);
                    let reconciled = (std::slice::from_ref(line), &[Some(true)][..]);
                    add_flags(known, |flag| flag != Some(true), reconciled, postings);
                    claims(known) > before
                });
            planned.unmatched += usize::from(known.is_none());
        }
        let known_at: Vec<usize> = flags.keys().copied().collect();
        let known = flags.into_iter().map(|(position, flags)| {
            // Its lines are on the days they are about to be on.
            let transaction = told.get(&position);
            let transaction = transaction.unwrap_or(&journal.transactions[position]);
            FlaggedEntry {
                transaction,
                flags,
                place: Place::Held {
                    position,
                    editable: editable(transaction),
                    joined: told.contains_key(&position),
                },
            }
        });
        // What they hold goes, as what a replaced entry holds does.
        let emptied: Vec<Transaction> = removed
            .iter()
            .map(|&position| Transaction {
                postings: Vec::new(),
                ..journal.transactions[position].clone()
            })
            .collect();
        let gone = removed.iter().zip(&emptied);
        let gone = gone.map(|(&position, transaction)| FlaggedEntry {
            transaction,
            flags: Vec::new(),
            place: Place::Replaces { position },
        });
        let entries: Vec<FlaggedEntry<'_>> =
            new.chain(rewritten).chain(known).chain(gone).collect();
        let held_lines = if fill {
            HeldLines::Record
        } else {
            HeldLines::Leave
        };
        let plan = plan_flags_with(journal, &entries, &marks.tags_only(refused), held_lines)
            .map_err(|error| AppError::Internal(error.to_string()))?;
        drop(entries);
        for tag in &plan.tags {
            let after_new = tag.entry.checked_sub(additions.len());
            match after_new {
                None => tag.apply(&mut additions[tag.entry].0.postings[tag.posting]),
                Some(at) if at < replacements.len() => {
                    tag.apply(&mut replacements[at].0.transaction.postings[tag.posting]);
                }
                Some(at) => {
                    let position = known_at[at - replacements.len()];
                    let index = journal.transactions[position].index;
                    tags.entry(index.0).or_default().extend(tag.ops());
                }
            }
        }
        checkpoints = plan.checkpoints;
        restated = plan.restated;
        planned.accounts = plan.accounts;
    }

    // The source's own id, date and description of each, so a write failure
    // names the one entry it happened on rather than an index into a batch that
    // can run into the thousands.
    let labels = additions
        .iter()
        .map(|(transaction, row)| {
            format!(
                "{} — {} {}",
                row.id, transaction.date, transaction.description
            )
        })
        .collect();
    Ok((
        ImportWrite {
            // Its caller's: marks are about entries.
            declarations: crate::qb_accounts_api::DeclareBatch::default(),
            tags: tags
                .into_iter()
                .map(|(index, ops)| (Tindex(index), ops))
                .collect(),
            replaced_ids: replacements
                .iter()
                .filter(|(_, row)| row.join.is_none())
                .map(|(_, row)| row.id.clone())
                .collect(),
            removals: removed
                .iter()
                .map(|&position| journal.transactions[position].index)
                .collect(),
            replacements: replacements.into_iter().map(|(what, _)| what).collect(),
            additions: additions.into_iter().map(|(what, _)| what).collect(),
            labels,
            checkpoints,
            restated,
        },
        planned,
    ))
}

/// The line of `row` that is `line` of the journal's entry.
fn own_line(row: &Classified, line: &Posting) -> Option<usize> {
    let mut postings = row.transaction.postings.iter();
    postings.position(|posting| posting.account == line.account)
}

/// Each entry of `held` that gets the other side of a transfer, by its place,
/// with what that says on its line.
pub(crate) fn told(
    journal: &Journal,
    held: &[(usize, &Classified)],
) -> BTreeMap<usize, Transaction> {
    let mut told: BTreeMap<usize, Transaction> = BTreeMap::new();
    let joined = held.iter().filter(|(_, row)| row.join == Some(Join::Into));
    let is_other_day = |(position, row): &(usize, &Classified)| {
        journal.transactions[*position].date != row.transaction.date
    };
    let checked = joined
        .clone()
        .any(is_other_day)
        .then(|| checked_days(journal));
    for &(position, row) in held {
        if let (Some(Join::Into), Some(part)) = (&row.join, &row.part_of)
            && let Some(line) = part.line.place_in(&journal.transactions[position])
        {
            let entry = told
                .entry(position)
                .or_insert_with(|| journal.transactions[position].clone());
            entry.postings[line].comment = with_side(entry, line, &row.transaction);
            if let Some(checked) = &checked {
                give_day(entry, line, &row.transaction.date, checked);
            }
        }
    }
    told
}

/// The days on which something is said of what each account comes to, and whether that
/// is with all that is under it.
type CheckedDays<'a> = HashMap<(&'a str, bool), BTreeSet<&'a str>>;

fn checked_days(journal: &Journal) -> CheckedDays<'_> {
    let mut days: CheckedDays<'_> = HashMap::new();
    for txn in &journal.transactions {
        for line in &txn.postings {
            if let Some(check) = &line.balance_assertion {
                let of = days.entry((&line.account.0, check.inclusive)).or_default();
                of.insert(effective_date(txn, line));
            }
        }
    }
    days
}

/// Give `line` of `entry` the day that its account's own register has, unless it has
/// one, or a balance check between the two would be wrong then.
fn give_day(entry: &mut Transaction, line: usize, date: &str, checked: &CheckedDays<'_>) {
    let posting = &entry.postings[line];
    let between = (entry.date.as_str().min(date))..=(entry.date.as_str().max(date));
    let account = posting.account.0.as_str();
    let above = account.match_indices(':').map(|(end, _)| &account[..end]);
    let with_all_under = above.chain([account]).map(|account| (account, true));
    let is_checked = with_all_under.chain([(account, false)]).any(|of| {
        let days = checked.get(&of);
        days.is_some_and(|days| days.iter().any(|day| between.contains(day)))
    });
    if posting.date.is_some() || entry.date == date || is_checked {
        return;
    }
    let day = format!("date:{date}");
    let posting = &mut entry.postings[line];
    posting.comment = both(&posting.comment, &day);
    (posting.date, posting.date2) = journal_text::posting_dates(&posting.comment, &entry.date);
}

/// Where the journal's entry for `row` is.
pub(crate) fn place_of(journal: &Journal, index: &IdIndex<'_>, row: &Classified) -> Option<usize> {
    let id = row.part_of.as_ref().map_or(&row.id, |part| &part.id);
    position_of(journal, index.get(id)?.0.index)
}

/// `sides` as one entry: what `lines` replace. Where one of `lines` is several
/// of theirs added up, and those are on one statement, they are one line here.
fn all_of(checkpoints: &Checkpoints, sides: &[Side], lines: &[Posting]) -> Option<Transaction> {
    let mut all = sides.first()?.entry.clone();
    let mut postings: Vec<Posting> = Vec::new();
    // Each is on its own entry's day, which says which statement it is on.
    let dated = sides.iter().flat_map(|side| {
        let is_other_day = side.entry.date != all.date;
        side.entry.postings.iter().map(move |posting| {
            let day = is_other_day.then(|| side.entry.date.clone());
            Posting {
                date: posting.date.clone().or(day),
                ..posting.clone()
            }
        })
    });
    for posting in dated {
        let posting = &posting;
        let closed = |line: &Posting| closed_by(checkpoints, &all, line);
        let is_a_line = pair_postings(std::slice::from_ref(posting), lines, false) != [None];
        let same = postings.iter_mut().find(|other| {
            !is_a_line && other.account == posting.account && closed(other) == closed(posting)
        });
        let sum = |line: &Posting| {
            let ([a], [b]) = (line.amounts.as_slice(), posting.amounts.as_slice()) else {
                return None;
            };
            (a.commodity == b.commodity)
                .then(|| a.quantity.add(b.quantity).ok())
                .flatten()
        };
        match same.and_then(|line| sum(line).map(|sum| (line, sum))) {
            Some((line, sum)) => line.amounts[0].quantity = sum,
            None => postings.push(posting.clone()),
        }
    }
    all.postings = postings;
    Some(all)
}

/// `row` over the first of the entries it is joined with, and the places of the
/// others.
///
/// # Errors
/// `409` when one of them isn't as it was when they were joined.
fn joined(journal: &Journal, row: &Classified) -> Result<(Replacement, Vec<usize>), AppError> {
    let sides = match &row.join {
        Some(Join::Over(sides)) => sides.as_slice(),
        _ => &[],
    };
    let places = sides
        .iter()
        .map(|side| place_of_copy(journal, &side.entry))
        .collect::<Option<Vec<usize>>>()
        .ok_or_else(|| other_side_changed(row))?;
    let (&first, others) = places
        .split_first()
        .ok_or_else(|| AppError::Internal("a transfer was joined with nothing".to_string()))?;
    let written = &row.transaction;
    let replacement = Replacement {
        index: journal.transactions[first].index,
        label: format!("{} — {} {}", row.id, written.date, written.description),
        transaction: written.clone(),
    };
    Ok((replacement, others.to_vec()))
}

/// Where `entry` is, if the journal still has it as it was.
fn place_of_copy(journal: &Journal, entry: &Transaction) -> Option<usize> {
    let text = format_transaction(entry);
    let is_it = |at: &usize| {
        let now = &journal.transactions[*at];
        now.date == entry.date && format_transaction(now) == text
    };
    position_of(journal, entry.index)
        .filter(is_it)
        .or_else(|| (0..journal.transactions.len()).find(is_it))
}

fn other_side_changed(row: &Classified) -> AppError {
    AppError::Conflict(format!(
        "The other side of {} {} is in your journal, and it has changed since the file was read, \
         so nothing was written. If you changed it in this review, undo that. Otherwise import \
         the file again.",
        readable_date(&row.transaction.date),
        row.transaction.description
    ))
}

/// Give the entry `ops` are for the id `id`: in the comment they write, when they
/// write one, since that is the whole of it.
fn add_id(ops: &mut Vec<EditOp>, id: &str) {
    let written = ops.iter_mut().find_map(|op| match op {
        EditOp::SetHeaderComment(comment) => Some(comment),
        _ => None,
    });
    match written {
        Some(comment) => comment.push_str(&format!(", {ID_TAG}:{id}")),
        None => ops.push(EditOp::AddTxnTagValue {
            name: ID_TAG.to_string(),
            value: id.to_string(),
        }),
    }
}

/// A `Tindex` is its 1-based place in the file order; the scan is the backstop.
pub(crate) fn position_of(journal: &Journal, index: Tindex) -> Option<usize> {
    let transactions = &journal.transactions;
    (index.0 as usize)
        .checked_sub(1)
        .filter(|&at| transactions.get(at).is_some_and(|txn| txn.index == index))
        .or_else(|| transactions.iter().position(|txn| txn.index == index))
}

/// Which entries of the journal `editor` holds an import may put a tag on: none
/// made from CSV data, and none in a file outside the journal's folder.
pub(crate) fn editable_in(editor: &JournalEditor) -> impl Fn(&Transaction) -> bool + '_ {
    let journal = editor.journal();
    by_file(move |txn| {
        !journal.is_from_csv(txn) && editor.outside_folder_source(txn.index).is_none()
    })
}

/// [`editable_in`], for a preview, which has no editor.
pub(crate) fn editable_from(snapshot: &Snapshot) -> impl Fn(&Transaction) -> bool + '_ {
    let in_folder = in_folder(snapshot);
    by_file(move |txn| in_folder(&txn.source_file) && !snapshot.raw.is_from_csv(txn))
}

/// Whether a file of the journal is in its folder, so that an import may write
/// to it.
pub(crate) fn in_folder(snapshot: &Snapshot) -> impl Fn(&Path) -> bool + '_ {
    let storage = snapshot.storage();
    move |source_file| {
        storage.as_ref().is_none_or(|location| {
            location.path_of(source_file).is_some_and(|file| {
                file.starts_with(&location.root_dir())
                    && !matches!(location.vault().follow_link_out(&file), Ok(Some(_)))
            })
        })
    }
}

/// `test`, asked once per file: the answer is the same for all its entries.
fn by_file(test: impl Fn(&Transaction) -> bool) -> impl Fn(&Transaction) -> bool {
    let known: std::cell::RefCell<HashMap<PathBuf, bool>> = std::cell::RefCell::default();
    move |txn| {
        if let Some(&answer) = known.borrow().get(&txn.source_file) {
            return answer;
        }
        let answer = test(txn);
        known.borrow_mut().insert(txn.source_file.clone(), answer);
        answer
    }
}
