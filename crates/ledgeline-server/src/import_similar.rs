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
//!
//! The list also has the transfers that [`crate::import_transfers`] can't show to
//! be one with an entry of an earlier file. Those are added unless the person
//! says that they are the same: one written twice is there to see, and one left
//! out is not. So is a new entry that does more than one somebody typed: a
//! paycheck, where only its transfer to savings was.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashSet};

use ledgeline_core::edit_wire::BatchEditIn;
use ledgeline_core::import::lookalikes::{self, Same};
use ledgeline_core::model::{Journal, Tindex, Transaction};
use ledgeline_core::qb_journal::ImportSource;
use ledgeline_core::reconcile::checkpoint::is_checkpoint;
use ledgeline_core::reconcile::words::date as readable_date;
use ledgeline_core::reimport::{self, RowClassification};
use ledgeline_core::reports::account_types::AccountType;
use serde::{Deserialize, Serialize};

use crate::Snapshot;
use crate::error::AppError;
use crate::import_marks::editable_from;
use crate::import_transfers::{self, Join, Known, Line, Maybe};
use crate::import_typed::{Books, Fit};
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
    /// It is the other side of a transfer, if they are the same.
    maybe: Option<Maybe>,
    /// The two are of one account's register, as far as anyone can tell.
    is_own: bool,
    /// What becomes of the journal's, if they are the same.
    fit: Fit,
}

impl Similar {
    /// Whether the new entry is left out unless the person says otherwise. Nothing
    /// that a person wrote is changed by that, but for the id it gets.
    pub(crate) fn is_left_out(&self) -> bool {
        self.is_own && self.fit.is_only_an_id()
    }
}

/// The entry of the journal that a new one is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SameAs {
    pub(crate) index: Tindex,
    /// Its date and description when it was found, to know it by. `None` when
    /// the import changes them itself.
    known_by: Option<(String, String)>,
    /// The line that is alike.
    line: Line,
    /// What becomes of it.
    pub(crate) fit: Fit,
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
                self.line.place_in(entry).is_some()
                    && self.fit.is_still_so(journal)
                    && self.known_by.as_ref().is_none_or(|(date, description)| {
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
/// has from somewhere else and that can be given an id, and those that can be
/// the other side of a transfer it has. In the order of `built`.
pub(crate) fn find(
    snapshot: &Snapshot,
    source: ImportSource,
    built: &[Classified],
    known: &Known,
) -> Vec<Similar> {
    let transfers = built.iter().enumerate().flat_map(|(row, entry)| {
        entry.maybe.iter().map(move |maybe| Similar {
            row,
            position: maybe.position,
            legs: maybe.legs,
            same: vec![Same::Transfer],
            maybe: Some(maybe.clone()),
            is_own: false,
            fit: Fit::default(),
        })
    });
    let journal = &snapshot.raw;
    let own = find_alike(snapshot, source, built, known, Of::Register, &[]);
    let others = find_alike(snapshot, source, built, known, Of::Any, &own);
    // One can look the same in two ways. What it is as a whole says more.
    let is_new = |pair: &Similar| {
        let mut own = own.iter();
        // Nor is one that has a line of it by itself.
        let has = |own: &Similar| own.fit.has_elsewhere(&journal.transactions[pair.position]);
        !own.any(|own| own.row == pair.row && (own.position == pair.position || has(own)))
    };
    let transfers: Vec<Similar> = transfers.filter(is_new).collect();
    let is_new = |pair: &Similar| {
        let mut known = transfers.iter();
        !known.any(|known| (known.row, known.position) == (pair.row, pair.position))
    };
    let others: Vec<Similar> = others.into_iter().filter(is_new).collect();
    let mut found: Vec<Similar> = own.into_iter().chain(transfers).chain(others).collect();
    found.sort_by_key(|pair| pair.row);
    found
}

/// Which lines of a new entry are compared.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Of {
    /// That of the account whose register it is in.
    Register,
    /// Any, for an entry with a line for another account's register. Another entry
    /// with the same amount there can be a transfer in it, or be all of it.
    Any,
}

/// Those of [`find`] that are from somewhere else, but for what is in `found`.
fn find_alike(
    snapshot: &Snapshot,
    source: ImportSource,
    built: &[Classified],
    known: &Known,
    of: Of,
    found: &[Similar],
) -> Vec<Similar> {
    let journal = &snapshot.raw;
    let new: Vec<usize> = (0..built.len())
        .filter(|&at| {
            let row = &built[at];
            row.classification == RowClassification::New
                && !matches!(row.join, Some(Join::Into))
                && (of == Of::Register || row.around.is_some())
                && !found.iter().any(|pair| pair.row == at)
        })
        .collect();
    let dates = || built.iter().map(|row| row.transaction.date.as_str());
    let (Some(first), Some(last), false) = (dates().min(), dates().max(), new.is_empty()) else {
        return Vec::new();
    };
    let editable = editable_from(snapshot);
    // What one of `found` is, and the entries that have lines of it.
    let is_one: HashSet<usize> = found
        .iter()
        .flat_map(|pair| {
            let others = pair.fit.elsewhere_in(journal);
            others.chain([pair.position])
        })
        .collect();
    let held: Vec<usize> = (0..journal.transactions.len())
        .filter(|&at| {
            let entry = &journal.transactions[at];
            // The export doesn't have what is dated before or after all of it.
            (first..=last).contains(&entry.date.as_str())
                && !is_checkpoint(entry)
                && !is_one.contains(&at)
                && (known.typed.contains_key(&at)
                    || !reimport::ids_of(entry, reimport::ID_TAG)
                        .iter()
                        .any(|id| source.can_have_made(id)))
                && editable(entry)
        })
        .collect();
    let new_entries: Vec<Cow<'_, Transaction>> = new
        .iter()
        .map(|&at| {
            let row = &built[at];
            let mut entry = Cow::Borrowed(&row.transaction);
            if let (Of::Register, Some(around)) = (of, &row.around) {
                let lines = entry.to_mut().postings.iter_mut().enumerate();
                for (_, line) in lines.filter(|(line, _)| Some(*line) != around.own_line) {
                    line.amounts.clear();
                }
            }
            entry
        })
        .collect();
    let new_entries: Vec<&Transaction> = new_entries.iter().map(AsRef::as_ref).collect();
    // A line that is another file's transfer already isn't what one of this
    // file moved.
    let held_entries: Vec<Cow<'_, Transaction>> = held
        .iter()
        .map(|&at| {
            let mut entry = Cow::Borrowed(&journal.transactions[at]);
            for &line in known.typed.get(&at).into_iter().flatten() {
                entry.to_mut().postings[line].amounts.clear();
            }
            entry
        })
        .collect();
    let held_entries: Vec<&Transaction> = held_entries.iter().map(AsRef::as_ref).collect();
    let classes = snapshot.classes();
    let pairs = lookalikes::find(&new_entries, &held_entries, &|account| {
        classes.is_type(account, AccountType::Asset)
            || classes.is_type(account, AccountType::Liability)
    });
    let books = Books {
        journal,
        known,
        classes: &classes,
    };
    // An entry is one of the file's, with all its lines.
    let paired = pairs.iter().map(|pair| held[pair.held]);
    let paired = paired.chain(is_one.iter().copied());
    let lines =
        |at: usize| (0..journal.transactions[at].postings.len()).map(move |line| (at, line));
    let mut taken: HashSet<(usize, usize)> = paired.flat_map(lines).collect();
    pairs
        .into_iter()
        .map(|pair| {
            let (row, position) = (new[pair.new], held[pair.held]);
            Similar {
                row,
                position,
                legs: pair.legs,
                same: pair.same,
                maybe: None,
                is_own: of == Of::Register,
                fit: books.fit((row, &built[row]), position, &mut taken),
            }
        })
        .collect()
}

/// Take each of `found` that is left out as the same: what an import does unless
/// the user says otherwise.
pub(crate) fn mark_all(journal: &Journal, built: &mut [Classified], found: &[Similar]) {
    for pair in found.iter().filter(|pair| pair.is_left_out()) {
        let entry = &journal.transactions[pair.position];
        built[pair.row].same = Some(SameAs {
            index: entry.index,
            known_by: Some((entry.date.clone(), entry.description.clone())),
            line: Line::of(entry, pair.legs.1),
            fit: pair.fit.clone(),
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
/// `409` when a pair isn't one [`find`] makes: the user saw another list. `400`
/// when one can't be joined.
pub(crate) fn mark(
    said: &[WireSame],
    snapshot: &Snapshot,
    source: ImportSource,
    built: &mut [Classified],
    known: &Known,
    edited: &HashSet<&str>,
    journal_edits: &[BatchEditIn],
) -> Result<Vec<Similar>, AppError> {
    if said.is_empty() {
        return Ok(Vec::new());
    }
    let mut said: HashSet<(&str, u32)> = said
        .iter()
        .map(|same| (same.id.as_str(), same.index))
        .collect();
    let mut transfers: BTreeMap<usize, Vec<Maybe>> = BTreeMap::new();
    let journal = &snapshot.raw;
    let mut left_out = Vec::new();
    for pair in find(snapshot, source, built, known) {
        let entry = &journal.transactions[pair.position];
        let index = entry.index.0;
        let id = built[pair.row].id.as_str();
        if !said.remove(&(id, index)) || edited.contains(id) {
            continue;
        }
        if let Some(maybe) = &pair.maybe {
            transfers.entry(pair.row).or_default().push(maybe.clone());
            left_out.push(pair);
            continue;
        }
        let is_changed = journal_edits.iter().any(|edit| edit.index == index);
        built[pair.row].same = Some(SameAs {
            index: entry.index,
            known_by: (!is_changed).then(|| (entry.date.clone(), entry.description.clone())),
            line: Line::of(entry, pair.legs.1),
            fit: pair.fit.clone(),
        });
        left_out.push(pair);
    }
    if !said.is_empty() {
        return Err(changed());
    }
    // The lines that something else of the file is, and the entries that are one
    // of its by themselves: nothing can take the place of those.
    let whole = left_out.iter().filter(|pair| pair.maybe.is_none());
    let mut taken: HashSet<(usize, usize)> = whole
        .clone()
        .flat_map(|pair| {
            let entry = &journal.transactions[pair.position];
            let lines = pair.fit.lines_in(entry).chain([pair.legs.1]);
            lines.map(|line| (pair.position, line))
        })
        .collect();
    let whole: HashSet<(usize, usize)> = whole.map(|pair| (pair.row, pair.position)).collect();
    for (at, said) in transfers {
        let is_whole = |maybe: &Maybe| {
            let mut others = whole.iter().filter(|(row, _)| *row != at);
            maybe.replaces() && others.any(|(_, position)| *position == maybe.position)
        };
        let row = &mut built[at];
        // A transfer by itself is both its lines.
        let mut is_new = |maybe: &Maybe| {
            let at = maybe.position;
            let is_by_itself = journal.transactions[at].postings.len() == 2;
            let other = is_by_itself.then(|| (at, 1 - maybe.legs.1));
            let is_free = other.is_none_or(|other| taken.insert(other));
            taken.insert((at, maybe.legs.1)) && is_free
        };
        let is_twice = said.iter().any(|maybe| is_whole(maybe) || !is_new(maybe));
        // A split can be what somebody typed and take transfers over. A transfer
        // can't be two things.
        let is_two = row.same.is_some() && said.iter().any(|maybe| !maybe.replaces());
        if is_twice || is_two {
            let entry = &row.transaction;
            return Err(AppError::BadRequest(format!(
                "{} {} and another entry can't both be the same. Say which one of them is, and \
                 add the other.",
                readable_date(&entry.date),
                entry.description
            )));
        }
        import_transfers::join_as_said(row, journal, &said)?;
    }
    Ok(left_out)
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
    /// The new entry takes the place of the journal's if they are the same.
    replaces: bool,
    /// The new entry is left out unless the person says that it isn't the same.
    left_out: bool,
    /// What saying that they are the same does.
    if_same: String,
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
    let if_same = match &pair.maybe {
        Some(maybe) if maybe.replaces() => {
            "The file's takes the place of yours, and keeps what yours says.".to_string()
        }
        _ => pair.fit.describe(row, held, journal),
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
        replaces: pair.maybe.as_ref().is_some_and(Maybe::replaces),
        left_out: pair.is_left_out(),
        if_same: redactor.apply(&if_same),
    }
}
