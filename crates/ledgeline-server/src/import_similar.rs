//! "Probably the same": entries of an export that look like ones the journal
//! has from somewhere else, listed before the import adds them a second time.
//!
//! [`ledgeline_core::import::lookalikes`] finds them. Leaving a real entry out
//! is worse than adding one twice, so only two kinds of entry are looked at:
//! one with no id, which somebody typed, and one whose ids are another source's,
//! such as the bank's. What an earlier file of the same app wrote has its own
//! id, and is another entry however alike it is: next month's coffee.
//!
//! A person sees the list, and says which are the same. Each of those isn't
//! added: the journal's entry gets its `id:` instead, as bank sync does for a
//! duplicate, so the next import knows it and can fill in what it is missing.
//! Only what the request names is left out.

use std::collections::{HashMap, HashSet};

use ledgeline_core::edit_wire::BatchEditIn;
use ledgeline_core::import::lookalikes::{self, Same};
use ledgeline_core::model::{Journal, Tindex, Transaction};
use ledgeline_core::qb_journal::ImportSource;
use ledgeline_core::reconcile::checkpoint::is_checkpoint;
use ledgeline_core::reimport::{self, RowClassification};
use ledgeline_core::reports::account_types::AccountType;
use serde::{Deserialize, Serialize};

use crate::Snapshot;
use crate::error::AppError;
use crate::import_marks::editable_from;
use crate::qb_journal_api::{Classified, reported};
use crate::redact::Redactor;

/// A new entry of the export, and the entry of the journal it looks like, by
/// their places in each.
pub(crate) struct Similar {
    row: usize,
    position: usize,
    /// The line of each that moves the same amount.
    legs: (usize, usize),
    same: Vec<Same>,
}

/// The entry of the journal that a new one is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SameAs {
    pub(crate) index: Tindex,
    /// Its date and description when it was found, to know it by. `None` when
    /// the import changes them itself.
    known_by: Option<(String, String)>,
}

impl SameAs {
    /// Where it is in `journal`.
    ///
    /// # Errors
    /// `409` when another entry is there by now.
    pub(crate) fn position_in(&self, journal: &Journal) -> Result<usize, AppError> {
        crate::import_marks::position_of(journal, self.index)
            .filter(|&at| {
                let entry = &journal.transactions[at];
                self.known_by.as_ref().is_none_or(|(date, description)| {
                    *date == entry.date && *description == entry.description
                })
            })
            .ok_or_else(changed)
    }
}

/// `409`: the list is of other books than there are now.
pub(crate) fn changed() -> AppError {
    AppError::Conflict(
        "The journal has changed since the entries that are probably the same were listed, so \
         nothing was written. Look at the list again."
            .to_string(),
    )
}

/// The new entries among `built`, of `source`, that look like one the journal
/// has from somewhere else and that can be given an id.
pub(crate) fn find(
    snapshot: &Snapshot,
    source: ImportSource,
    built: &[Classified],
) -> Vec<Similar> {
    let journal = &snapshot.raw;
    let new: Vec<usize> = (0..built.len())
        .filter(|&at| {
            built[at].classification == RowClassification::New && built[at].join.is_none()
        })
        .collect();
    let dates = || built.iter().map(|row| row.transaction.date.as_str());
    let (Some(first), Some(last), false) = (dates().min(), dates().max(), new.is_empty()) else {
        return Vec::new();
    };
    let editable = editable_from(snapshot);
    let held: Vec<usize> = (0..journal.transactions.len())
        .filter(|&at| {
            let entry = &journal.transactions[at];
            // The export doesn't have what is dated before or after all of it.
            (first..=last).contains(&entry.date.as_str())
                && !is_checkpoint(entry)
                && !reimport::ids_of(entry, reimport::ID_TAG)
                    .iter()
                    .any(|id| source.can_have_made(id))
                && editable(entry)
        })
        .collect();
    let new_entries: Vec<&Transaction> = new.iter().map(|&at| &built[at].transaction).collect();
    let held_entries: Vec<&Transaction> =
        held.iter().map(|&at| &journal.transactions[at]).collect();
    let classes = snapshot.classes();
    lookalikes::find(&new_entries, &held_entries, &|account| {
        classes.is_type(account, AccountType::Asset)
            || classes.is_type(account, AccountType::Liability)
    })
    .into_iter()
    .map(|pair| Similar {
        row: new[pair.new],
        position: held[pair.held],
        legs: pair.legs,
        same: pair.same,
    })
    .collect()
}

/// Take each of `found` as the same: what an import does unless the user says
/// that one isn't.
pub(crate) fn mark_all(journal: &Journal, built: &mut [Classified], found: &[Similar]) {
    for pair in found {
        let entry = &journal.transactions[pair.position];
        built[pair.row].same = Some(SameAs {
            index: entry.index,
            known_by: Some((entry.date.clone(), entry.description.clone())),
        });
    }
}

/// A new entry that the user was shown beside one of the journal's, and says is
/// the same.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct WireSame {
    /// The new entry's.
    id: String,
    /// The journal's entry, as the list has it.
    index: u32,
}

/// Mark each of `built` that `said` names, and return what was left out for
/// that. One that was `edited` in the review is wanted, so it is added.
/// `journal_edits` are made in the same save.
///
/// # Errors
/// `409` when a pair isn't one [`find`] makes: the user saw another list.
pub(crate) fn mark(
    said: &[WireSame],
    snapshot: &Snapshot,
    source: ImportSource,
    built: &mut [Classified],
    edited: &HashSet<&str>,
    journal_edits: &[BatchEditIn],
) -> Result<Vec<Similar>, AppError> {
    if said.is_empty() {
        return Ok(Vec::new());
    }
    let mut said: HashMap<&str, u32> = said
        .iter()
        .map(|same| (same.id.as_str(), same.index))
        .collect();
    let journal = &snapshot.raw;
    let mut left_out = Vec::new();
    for pair in find(snapshot, source, built) {
        let row = &mut built[pair.row];
        let entry = &journal.transactions[pair.position];
        let Some(index) = said.remove(row.id.as_str()) else {
            continue;
        };
        if index != entry.index.0 {
            return Err(changed());
        }
        if edited.contains(row.id.as_str()) {
            continue;
        }
        let is_changed = journal_edits.iter().any(|edit| edit.index == index);
        row.same = Some(SameAs {
            index: entry.index,
            known_by: (!is_changed).then(|| (entry.date.clone(), entry.description.clone())),
        });
        left_out.push(pair);
    }
    if said.is_empty() {
        Ok(left_out)
    } else {
        Err(changed())
    }
}

/// One line of the list: a new entry, and the one it looks like.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireSimilar {
    id: String,
    date: String,
    description: String,
    amount: String,
    /// The account both move.
    account: String,
    existing: WireExisting,
    same: Vec<Same>,
}

#[derive(Debug, Serialize)]
struct WireExisting {
    /// Its place in the journal the list was made of.
    index: u32,
    date: String,
    description: String,
    amount: String,
}

pub(crate) fn wire(
    journal: &Journal,
    built: &[Classified],
    pair: &Similar,
    redactor: &Redactor,
) -> WireSimilar {
    let row = &built[pair.row];
    let (entry, held) = (&row.transaction, &journal.transactions[pair.position]);
    let amount = |entry: &Transaction, leg: usize| -> String {
        let amounts = entry.postings[leg].amounts.iter();
        let amounts: Vec<String> = amounts.map(ledgeline_core::edit::render_amount).collect();
        amounts.join(", ")
    };
    WireSimilar {
        id: reported(redactor, &row.id),
        date: entry.date.clone(),
        description: reported(redactor, &entry.description),
        amount: amount(entry, pair.legs.0),
        account: redactor.apply(&entry.postings[pair.legs.0].account.0),
        existing: WireExisting {
            index: held.index.0,
            date: held.date.clone(),
            description: reported(redactor, &held.description),
            amount: amount(held, pair.legs.1),
        },
        same: pair.same.clone(),
    }
}
