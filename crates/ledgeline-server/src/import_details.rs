//! "Fill in missing details": what the entries and accounts a journal holds
//! already gain from importing their file again.
//!
//! [`ledgeline_core::import::details`] says what one entry is missing. This
//! lines an export's entries up with the journal's for it, counts what was
//! found, and lists it a page at a time. `import_marks::plan` puts it in the
//! import's one save.

use std::collections::BTreeMap;

use ledgeline_core::accounts::tags::AccountChange;
use ledgeline_core::import::details::{self, Counts, Found, Listed, counted};
use ledgeline_core::model::{Journal, Transaction};
use ledgeline_core::reimport::IdIndex;
use serde::Serialize;

use crate::import_marks::{WireMarks, position_of};
use crate::qb_journal_api::{Classified, reported};
use crate::redact::Redactor;

/// What each of `held`, a place in `journal`'s transactions and the export's
/// entry for it, is missing. `told` has some of those entries as they are about to
/// be. An entry that shares its id with another is left out: nothing says which
/// of the two the file means.
///
/// Several of the export's can be of one entry: a split, and transfers in it.
pub(crate) fn find(
    journal: &Journal,
    index: &IdIndex<'_>,
    held: &[(usize, &Classified)],
    told: &BTreeMap<usize, Transaction>,
    editable: &dyn Fn(&Transaction) -> bool,
) -> Vec<Found> {
    let mut by_entry: BTreeMap<usize, Vec<&Classified>> = BTreeMap::new();
    for &(position, row) in held {
        let is_one = || index.get(&row.id).is_none_or(|(_, copies)| copies == 1);
        if row.part_of.is_some() || is_one() {
            by_entry.entry(position).or_default().push(row);
        }
    }
    by_entry
        .into_iter()
        .filter_map(|(position, rows)| {
            let entry = &journal.transactions[position];
            let now = told.get(&position).unwrap_or(entry);
            let (file, noted) = together(now, &rows);
            let missing = details::missing(now, &file, noted);
            (!missing.is_empty() || !missing.kept.is_empty()).then(|| Found {
                ids: rows.iter().map(|row| row.id.clone()).collect(),
                index: entry.index,
                editable: editable(entry),
                missing,
            })
        })
        .collect()
}

/// What `rows` say of `entry`, as one entry, and which of its lines has the note
/// of the whole.
fn together(entry: &Transaction, rows: &[&Classified]) -> (Transaction, Option<usize>) {
    let whole = rows.iter().find(|row| row.part_of.is_none());
    let (mut file, noted) = match whole {
        Some(row) => (row.transaction.clone(), row.noted),
        // It says nothing of the entry but what its transfers do.
        None => (silent(entry), None),
    };
    let lines = details::pair_postings(&file.postings, &entry.postings, true);
    for row in rows {
        let Some(part) = &row.part_of else { continue };
        // Without its line, somebody changed the entry since.
        let Some(at) = part.line.place_in(entry) else {
            continue;
        };
        let account = &entry.postings[at].account;
        let line = lines.iter().position(|line| *line == Some(at));
        // One line there can be several of the file's.
        let line = line.or_else(|| {
            let mut postings = file.postings.iter();
            postings.position(|posting| posting.account == *account)
        });
        if let Some(line) = line {
            details::say_side(&mut file, line, &row.transaction);
        }
    }
    (file, noted)
}

fn silent(entry: &Transaction) -> Transaction {
    let mut silent = entry.clone();
    silent.code.clear();
    silent.comment.clear();
    for posting in &mut silent.postings {
        posting.comment.clear();
    }
    silent
}

/// What filling in changes, or changed.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireFill {
    #[serde(flatten)]
    pub(crate) counts: Counts,
    /// Accounts that get a note or a tax tag.
    pub(crate) accounts: usize,
    /// Lines newly recorded as reconciled.
    pub(crate) marked: usize,
    /// What is recorded of what the source says is reconciled.
    #[serde(flatten)]
    pub(crate) marks: WireMarks,
}

impl WireFill {
    /// All of it in words, for the command line.
    pub(crate) fn sentences(&self, done: bool) -> Vec<String> {
        let verb = |did: &'static str, would: &'static str| if done { did } else { would };
        let accounts = counted(self.accounts, "account", "accounts").map(|accounts| {
            let verb = verb("added", "would be added");
            format!("a note or a tax tag {verb} to {accounts}")
        });
        let marked = counted(self.marked, "line", "lines")
            .map(|lines| format!("{lines} {} reconciled", verb("marked", "would be marked")));
        let mut said: Vec<String> = [self.counts.added(done), accounts, marked]
            .into_iter()
            .flatten()
            .collect();
        if said.is_empty() {
            said.push("nothing is missing from the entries you have".to_string());
        }
        said.extend(self.counts.left());
        said
    }
}

/// One line of the list: an entry, what it gets and what it doesn't.
pub(crate) fn wire_entry(journal: &Journal, found: &Found, redactor: &Redactor) -> Option<Listed> {
    let entry = &journal.transactions[position_of(journal, found.index)?];
    Some(found.listed(entry, &|text| reported(redactor, text)))
}

/// What an account gets.
#[derive(Debug, Serialize)]
pub(crate) struct WireFoundAccount {
    account: String,
    note: Option<String>,
    /// `tax: Schedule A`.
    tags: Vec<String>,
}

pub(crate) fn wire_account(change: &AccountChange, redactor: &Redactor) -> WireFoundAccount {
    WireFoundAccount {
        account: redactor.apply(&change.account),
        note: change.note.as_deref().map(|note| reported(redactor, note)),
        tags: change
            .add
            .iter()
            .map(|(name, value)| reported(redactor, &format!("{name}: {value}")))
            .collect(),
    }
}
