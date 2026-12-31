//! What an import does with the lines its source marks reconciled.
//!
//! [`ledgeline_core::reconcile::plan_flags`] decides what to write. This lines
//! an export's entries up with the journal's for it, and says the result in
//! words, the same ones for the preview, the commit and the command line.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;

use ledgeline_core::edit::{EditOp, render_amount};
use ledgeline_core::edit_wire::infer_style;
use ledgeline_core::model::{Amount, Commodity, Journal, Posting, Tindex, Transaction};
use ledgeline_core::qb_journal::{ImportSource, QbJournal, SourceRole};
use ledgeline_core::reconcile::{
    AccountFlags, CheckpointSpec, FlaggedEntry, NoCheckpoint, Place, plan_flags,
};
use ledgeline_core::reimport::{IdIndex, RowClassification};
use ledgeline_core::{Dec, JournalEditor};
use serde::Serialize;

use crate::Snapshot;
use crate::edit_api::{ImportWrite, Replacement};
use crate::error::AppError;
use crate::qb_journal_api::{Classified, UpdateScope, replacement_for};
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
    /// What `parsed` says, or `None` for a source that doesn't mark lines
    /// reconciled. `renamed` is `parsed` with the names its lines are looked up
    /// under ([`ledgeline_core::qb_import::under_earlier_names`]), and
    /// `resolve` the journal account each is.
    pub(crate) fn of(
        parsed: &QbJournal,
        renamed: &QbJournal,
        resolve: impl Fn(&str) -> Option<String>,
    ) -> Option<Self> {
        if !parsed.source.marks_reconciled() {
            return None;
        }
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
        Some(Self {
            source: parsed.source,
            fed: money,
            unplaced: unplaced(parsed),
        })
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

    /// The accounts `planned` has something to say about, ready to send.
    pub(crate) fn report(
        &self,
        journal: &Journal,
        planned: &PlannedMarks,
        redactor: &Redactor,
    ) -> WireMarks {
        let mut notes = self.unplaced.clone();
        if planned.unmatched > 0 {
            notes.push(format!(
                "{} not marked reconciled: the journal's copy has another amount or account.",
                counted(planned.unmatched, "line is", "lines are")
            ));
        }
        WireMarks {
            reconciled: planned
                .accounts
                .iter()
                .map(|account| self.wire(journal, account, redactor))
                .collect(),
            reconciled_notes: notes.iter().map(|note| redactor.apply(note)).collect(),
        }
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
            breaks: flags.breaks.clone(),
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
                 Importing again doesn't add it.",
                counted(flags.unrecorded, "entry is", "entries are")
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
        if let Some(date) = &flags.breaks {
            let about = if said.is_empty() {
                format!("{name}: this")
            } else {
                "This".to_string()
            };
            said.push(format!(
                "{about} adds entries from before {date}, which the journal says is reconciled. \
                 The balance check of that day will fail, and hledger won't read the journal \
                 until it is corrected.",
                date = readable_date(date)
            ));
        }
        said.join(" ")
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

/// `2026-01-12` as `Jan 12, 2026`; anything else as it is.
fn readable_date(iso: &str) -> String {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let mut parts = iso.splitn(3, '-');
    let read = || {
        let (year, month, day) = (parts.next()?, parts.next()?, parts.next()?);
        let month = MONTHS.get(month.parse::<usize>().ok()?.checked_sub(1)?)?;
        Some(format!("{month} {}, {year}", day.parse::<u8>().ok()?))
    };
    let read: Option<String> = { read }();
    read.unwrap_or_else(|| iso.to_string())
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
    /// The day of an existing balance check that the import makes fail.
    breaks: Option<String>,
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
    let same_amounts = |a: &Posting, b: &Posting| {
        a.amounts.len() == b.amounts.len()
            && a.amounts
                .iter()
                .zip(&b.amounts)
                .all(|(a, b)| a.commodity == b.commodity && a.quantity == b.quantity)
    };
    let mut left: Vec<Option<&Posting>> = from.iter().map(Some).collect();
    let mut carried: Vec<Option<bool>> = vec![None; to.len()];
    let mut open = vec![true; to.len()];
    let mut pair = |matches: &dyn Fn(&Posting, &Posting) -> bool| {
        for (at, posting) in to.iter().enumerate() {
            if !open[at] {
                continue;
            }
            let was = left
                .iter()
                .position(|was| was.is_some_and(|was| matches(was, posting)));
            if let Some(was) = was {
                left[was] = None;
                open[at] = false;
                carried[at] = flags.get(was).copied().flatten();
            }
        }
    };
    pair(&|was, now| was.account == now.account && same_amounts(was, now));
    if moved {
        pair(&same_amounts);
    }
    carried
}

/// Work out everything an import of `rows` writes to `journal`: the entries
/// `scope` covers, and what records the source's reconciled marks. Each
/// account in `refused` gets no balance check.
///
/// # Errors
/// `500` when a total overflows.
pub(crate) fn plan(
    journal: &Journal,
    index: &IdIndex<'_>,
    rows: &[Classified],
    scope: &UpdateScope,
    marks: Option<&Marks>,
    editable: &dyn Fn(&Transaction) -> bool,
    refused: &BTreeSet<String>,
) -> Result<(ImportWrite, PlannedMarks), AppError> {
    let mut additions: Vec<(Transaction, &Classified)> = Vec::new();
    let mut replacements: Vec<(Replacement, &Classified)> = Vec::new();
    let mut held: Vec<(usize, &Classified)> = Vec::new();
    for row in rows {
        if row.classification == RowClassification::New {
            additions.push((row.transaction.clone(), row));
            continue;
        }
        let replacement = scope
            .writes(row)
            .then(|| replacement_for(index, &row.id, &row.transaction))
            .flatten();
        if let Some(replacement) = replacement {
            replacements.push((replacement, row));
        } else if marks.is_some()
            && let Some((existing, _)) = index.get(&row.id)
        {
            held.extend(position_of(journal, existing.index).map(|position| (position, row)));
        }
    }

    let mut planned = PlannedMarks::default();
    let mut tags: BTreeMap<u32, Vec<EditOp>> = BTreeMap::new();
    let mut checkpoints: Vec<CheckpointSpec> = Vec::new();
    if let Some(marks) = marks {
        let new = additions.iter().map(|(transaction, row)| FlaggedEntry {
            transaction,
            flags: row.flags.clone(),
            place: Place::New,
        });
        let replaced = replacements.iter().map(|(replacement, row)| FlaggedEntry {
            transaction: &replacement.transaction,
            flags: row.flags.clone(),
            place: Place::Replaces {
                position: position_of(journal, replacement.index).unwrap_or(usize::MAX),
            },
        });
        let known = held.iter().map(|&(position, row)| {
            let transaction = &journal.transactions[position];
            let postings = &transaction.postings;
            FlaggedEntry {
                transaction,
                flags: carried_flags(&row.transaction.postings, &row.flags, postings, false),
                place: Place::Held {
                    position,
                    editable: editable(transaction),
                },
            }
        });
        let entries: Vec<FlaggedEntry<'_>> = new.chain(replaced).chain(known).collect();
        let claims = |flags: &[Option<bool>]| flags.iter().filter(|f| **f == Some(true)).count();
        planned.unmatched = held
            .iter()
            .zip(&entries[additions.len() + replacements.len()..])
            .map(|((_, row), entry)| claims(&row.flags) - claims(&entry.flags))
            .sum();
        let plan = plan_flags(journal, &entries, &marks.tags_only(refused))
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
                    let (position, _) = held[at - replacements.len()];
                    let index = journal.transactions[position].index;
                    tags.entry(index.0).or_default().extend(tag.ops());
                }
            }
        }
        checkpoints = plan.checkpoints;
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
            replaced_ids: replacements.iter().map(|(_, row)| row.id.clone()).collect(),
            replacements: replacements.into_iter().map(|(what, _)| what).collect(),
            additions: additions.into_iter().map(|(what, _)| what).collect(),
            labels,
            checkpoints,
        },
        planned,
    ))
}

/// A `Tindex` is its 1-based place in the file order; the scan is the backstop.
fn position_of(journal: &Journal, index: Tindex) -> Option<usize> {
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
    let storage = snapshot.storage();
    by_file(move |txn| {
        let in_folder = storage.as_ref().is_none_or(|location| {
            location.path_of(&txn.source_file).is_some_and(|file| {
                file.starts_with(&location.root_dir())
                    && !matches!(location.vault().follow_link_out(&file), Ok(Some(_)))
            })
        });
        in_folder && !snapshot.raw.is_from_csv(txn)
    })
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
