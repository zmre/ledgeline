//! "Probably the same": entries of an export that look like ones the journal
//! has from somewhere else, listed before the import adds them a second time.
//!
//! [`ledgeline_core::import::lookalikes`] finds them. A person says which are
//! the same, and each of those isn't added: the journal's entry gets its `id:`
//! instead, as bank sync does for a duplicate, so the next import knows it and
//! can fill in what it is missing.

use std::collections::{BTreeSet, HashSet};

use ledgeline_core::import::lookalikes::{self, Same};
use ledgeline_core::model::{Journal, Transaction};
use ledgeline_core::reconcile::checkpoint::is_checkpoint;
use ledgeline_core::reimport::{self, RowClassification};
use ledgeline_core::reports::account_types::AccountType;
use ledgeline_core::view::Classes;
use serde::{Deserialize, Serialize};

use crate::error::AppError;
use crate::qb_journal_api::{Classified, reported};
use crate::redact::Redactor;

/// A new entry of the export, and the entry of the journal it looks like, by
/// their places in each.
pub(crate) struct Similar {
    pub(crate) row: usize,
    position: usize,
    /// The line of each that moves the same account.
    legs: (usize, usize),
    same: Vec<Same>,
}

/// The new entries among `built` that look like one of `journal`'s that the
/// export doesn't have itself.
pub(crate) fn find(journal: &Journal, classes: &Classes, built: &[Classified]) -> Vec<Similar> {
    let new: Vec<usize> = (0..built.len())
        .filter(|&at| built[at].classification == RowClassification::New)
        .collect();
    if new.is_empty() {
        return Vec::new();
    }
    let ids: BTreeSet<&str> = built.iter().map(|row| row.id.as_str()).collect();
    let held: Vec<usize> = (0..journal.transactions.len())
        .filter(|&at| {
            let entry = &journal.transactions[at];
            let known = reimport::ids_of(entry, reimport::ID_TAG);
            !is_checkpoint(entry) && !known.iter().any(|id| ids.contains(id))
        })
        .collect();
    let new_entries: Vec<&Transaction> = new.iter().map(|&at| &built[at].transaction).collect();
    let held_entries: Vec<&Transaction> =
        held.iter().map(|&at| &journal.transactions[at]).collect();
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

/// What the user said about the list [`find`] made.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct WireSame {
    /// How long it was. Another length means that the journal has changed under
    /// it, so what was said is about something else.
    count: usize,
    /// The ids that are not the same after all, and are added.
    #[serde(default)]
    except: BTreeSet<String>,
}

impl WireSame {
    /// Mark each of `built` that is the same as an entry of the journal, and say
    /// how many are. One that was `edited` in the review is wanted, so it is
    /// added.
    ///
    /// # Errors
    /// `409` when the list isn't the one that was shown.
    pub(crate) fn mark(
        &self,
        journal: &Journal,
        classes: &Classes,
        built: &mut [Classified],
        edited: &HashSet<&str>,
    ) -> Result<usize, AppError> {
        let found = find(journal, classes, built);
        if found.len() != self.count {
            return Err(AppError::Conflict(
                "The journal has changed since the entries that are probably the same were \
                 listed, so nothing was written. Look at the list again."
                    .to_string(),
            ));
        }
        let mut same = 0;
        for pair in found {
            let row = &mut built[pair.row];
            if !self.except.contains(&row.id) && !edited.contains(row.id.as_str()) {
                row.same = Some(journal.transactions[pair.position].index);
                same += 1;
            }
        }
        Ok(same)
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
