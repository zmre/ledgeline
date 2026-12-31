//! "Fill in missing details": what the entries and accounts a journal holds
//! already gain from importing their file again.
//!
//! [`ledgeline_core::import::details`] says what one entry is missing. This
//! lines an export's entries up with the journal's for it, counts what was
//! found, and lists it a page at a time. `import_marks::plan` puts it in the
//! import's one save.

use ledgeline_core::accounts::tags::AccountChange;
use ledgeline_core::import::details::{self, Counts, Detail, DetailKind, Found, counted};
use ledgeline_core::model::{Journal, Transaction};
use ledgeline_core::reimport::IdIndex;
use serde::Serialize;

use crate::import_marks::{WireMarks, position_of};
use crate::qb_journal_api::{Classified, reported};
use crate::redact::Redactor;

/// What each of `held`, a place in `journal`'s transactions and the export's
/// entry for it, is missing. An entry that shares its id with another is left
/// out: nothing says which of the two the file means.
pub(crate) fn find(
    journal: &Journal,
    index: &IdIndex<'_>,
    held: &[(usize, &Classified)],
    editable: &dyn Fn(&Transaction) -> bool,
) -> Vec<Found> {
    held.iter()
        .filter(|(_, row)| index.get(&row.id).is_some_and(|(_, copies)| copies == 1))
        .filter_map(|&(position, row)| {
            let entry = &journal.transactions[position];
            let missing = details::missing(entry, &row.transaction, row.noted);
            (!missing.is_empty() || !missing.kept.is_empty()).then(|| Found {
                id: row.id.clone(),
                index: entry.index,
                editable: editable(entry),
                missing,
            })
        })
        .collect()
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
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireFoundEntry {
    index: u32,
    date: String,
    description: String,
    added: Vec<WireDetail>,
    /// What the file says and the entry, having something else there, doesn't
    /// get.
    kept: Vec<WireDetail>,
    editable: bool,
}

#[derive(Debug, Serialize)]
struct WireDetail {
    kind: DetailKind,
    text: String,
    /// The account of the line it is about; `null` for the entry.
    account: Option<String>,
}

pub(crate) fn wire_entry(
    journal: &Journal,
    found: &Found,
    redactor: &Redactor,
) -> Option<WireFoundEntry> {
    let entry = &journal.transactions[position_of(journal, found.index)?];
    let wire = |detail: &Detail| WireDetail {
        kind: detail.kind,
        text: reported(redactor, &detail.text),
        account: detail
            .posting
            .and_then(|at| entry.postings.get(at))
            .map(|posting| redactor.apply(&posting.account.0)),
    };
    Some(WireFoundEntry {
        index: found.index.0,
        date: entry.date.clone(),
        description: reported(redactor, &entry.description),
        added: found.missing.added.iter().map(wire).collect(),
        kept: found.missing.kept.iter().map(wire).collect(),
        editable: found.editable,
    })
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
