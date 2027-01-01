//! Whether everything in a whole-book export is in the books: what
//! [`ledgeline_core::import::audit`] finds, asked before an import of the text
//! it would write and again afterwards of the files as they were saved.

use std::collections::{BTreeMap, HashMap, HashSet};

use ledgeline_core::import::audit::{self, Check, Entries, Known};
use ledgeline_core::import::register_sums;
use ledgeline_core::model::{Journal, Tindex};
use ledgeline_core::qb_journal::{QbJournal, SourceRole};
use ledgeline_core::reimport::IdIndex;
use ledgeline_core::{Dec, JournalEditor};
use serde::Serialize;

use crate::AppState;
use crate::edit_api::lock_editor;
use crate::error::AppError;
use crate::import_marks::{money, place_of, position_of, told};
use crate::import_transfers::{Join, source_accounts};
use crate::qb_journal_api::{Classified, commodity_for, reported, staged_text};
use crate::redact::Redactor;

/// `check`, with the user's text fit to send.
pub(crate) fn wire(mut check: Check, redactor: &Redactor) -> Check {
    for missing in &mut check.missing {
        for text in [&mut missing.text, &mut missing.payee, &mut missing.date] {
            *text = reported(redactor, text);
        }
    }
    for left in &mut check.left_out {
        left.lines.example = reported(redactor, &left.lines.example);
    }
    for sum in &mut check.balances {
        for name in &mut sum.names {
            *name = redactor.apply(name);
        }
        for text in [&mut sum.account, &mut sum.message] {
            *text = redactor.apply(text);
        }
        for odd in &mut sum.records {
            for text in [&mut odd.payee, &mut odd.date] {
                *text = reported(redactor, text);
            }
        }
    }
    check
}

/// Everything [`audit`] and [`register_sums`] find. `saved` says whether `entries`
/// are in the books or about to be, and `journal` how amounts are written.
///
/// # Errors
/// `500` when a sum overflows.
fn checked(
    parsed: &QbJournal,
    entries: &Entries<'_>,
    known: &Known<'_>,
    saved: bool,
    journal: &Journal,
) -> Result<Option<Check>, AppError> {
    let Some(check) = audit::check(parsed, entries, known) else {
        return Ok(None);
    };
    let commodity = commodity_for(journal);
    let written = |amount: Dec| money(journal, &commodity, amount);
    let balances = register_sums::compare(parsed, entries, known, saved, &commodity, &written)
        .map_err(|_| AppError::Internal("a balance is too large".to_string()))?;
    Ok(Some(Check { balances, ..check }))
}

/// The comparison with what an import of `built` would write, and with
/// `journal`'s own copy of each entry it would leave alone. `filled` says which of
/// those get everything the export says about them, and `resolve` which account
/// of the journal each of the export's is.
///
/// # Errors
/// `500` when an entry can't be read back from its own text.
pub(crate) fn before(
    parsed: &QbJournal,
    journal: &Journal,
    index: &IdIndex<'_>,
    built: &[Classified],
    writes: impl Fn(&Classified) -> bool,
    filled: impl Fn(&Classified) -> bool,
    resolve: impl Fn(&str) -> Option<String>,
) -> Result<Option<Check>, AppError> {
    if parsed.raw.is_none() {
        return Ok(None);
    }
    let (matched, others): (Vec<&Classified>, Vec<&Classified>) =
        built.iter().partition(|row| row.same.is_some());
    let (new, held): (Vec<&Classified>, Vec<&Classified>) = others
        .into_iter()
        .partition(|row| writes(row) || row.is_added());
    let filled: Vec<&Classified> = held.iter().copied().filter(|row| filled(row)).collect();
    // What is about to be written again is in the text, and not as it was.
    let updated = new.iter().filter(|row| !row.is_added());
    let rewritten = updated.chain(&filled);
    let rewritten: HashSet<usize> = rewritten
        .filter_map(|row| place_of(journal, index, row))
        .collect();
    let text = staged_text(new.into_iter().chain(filled))?;
    let earlier: HashSet<&str> = held.iter().map(|row| row.id.as_str()).collect();
    let places = held.iter();
    let places: Vec<(usize, &Classified)> = places
        .filter_map(|row| Some((place_of(journal, index, row)?, *row)))
        .collect();
    let told = told(journal, &places);
    let entry_at = |position: usize| {
        let entry = &journal.transactions[position];
        told.get(&position).unwrap_or(entry)
    };
    let in_books = held.iter().filter_map(|row| {
        let (entry, _) = index.get(&row.id)?;
        let position = position_of(journal, entry.index)?;
        (!rewritten.contains(&position)).then(|| entry_at(position))
    });
    // A split goes over the transfers in it.
    let sides = built.iter().filter(|row| row.is_added());
    let sides = sides.filter_map(|row| match &row.join {
        Some(Join::Over(sides)) => Some(sides),
        _ => None,
    });
    let gone: HashSet<Tindex> = sides.flatten().map(|side| side.entry.index).collect();
    let stays = (0..journal.transactions.len()).filter(|at| {
        let entry = &journal.transactions[*at];
        !gone.contains(&entry.index) && !rewritten.contains(at)
    });
    let mut entries =
        Entries::new(text.current().transactions.iter().chain(in_books)).among(stays.map(entry_at));
    for row in &matched {
        if let Some(same) = &row.same {
            entries.know_as(&row.id, &journal.transactions[same.position_in(journal)?]);
        }
    }
    for &(position, row) in &places {
        if row.join == Some(Join::Into) || row.part_of.is_some() {
            entries.know_as(&row.id, entry_at(position));
        }
    }
    let known = Known {
        earlier,
        matched: matched.iter().map(|row| row.id.as_str()).collect(),
        names: names(parsed, &resolve),
        parts: parts(parsed, journal, &resolve),
        accounts: accounts(parsed, &resolve),
        ..Known::default()
    };
    checked(parsed, &entries, &known, false, journal)
}

/// The journal's account for each name in the export.
fn names(parsed: &QbJournal, resolve: impl Fn(&str) -> Option<String>) -> HashMap<&str, String> {
    let names = parsed.sources.keys();
    names
        .filter_map(|name| Some((name.as_str(), resolve(name)?)))
        .collect()
}

/// The journal's account for each that the export has records of.
fn accounts(parsed: &QbJournal, resolve: impl Fn(&str) -> Option<String>) -> HashMap<&str, String> {
    let names = parsed.places.iter().map(|place| place.account.as_str());
    let names: HashSet<&str> = names.collect();
    let known = names.into_iter();
    known
        .filter_map(|name| Some((name, resolve(name)?)))
        .collect()
}

/// The accounts of `journal` that are a part of one that the export has records of,
/// and no account that the source has a name for.
fn parts<'a>(
    parsed: &QbJournal,
    journal: &'a Journal,
    resolve: impl Fn(&str) -> Option<String>,
) -> HashMap<&'a str, String> {
    let wholes: HashSet<String> = accounts(parsed, &resolve).into_values().collect();
    let sources = source_accounts(parsed, journal, &resolve);
    let lines = journal.transactions.iter().flat_map(|txn| &txn.postings);
    let used: HashSet<&str> = lines.map(|line| line.account.0.as_str()).collect();
    let part = |account: &'a str| {
        let above = |name: &&'a str| name.rsplit_once(':').map(|(above, _)| above);
        let mut names = std::iter::successors(Some(account), above);
        let source = names.find(|name| sources.contains(*name))?;
        (source != account && wholes.contains(source)).then(|| (account, source.to_string()))
    };
    used.into_iter().filter_map(part).collect()
}

/// The comparison with the journal's files, read again from where they are
/// kept. `written` are the ids of the entries the import wrote, `edited` those the
/// user changed as they reviewed them, and `matched` those it left out because
/// the journal had an entry of its own.
///
/// # Errors
/// When the files can't be read again. What was written is in them all the
/// same.
pub(crate) fn after(
    state: &AppState,
    parsed: &QbJournal,
    written: &HashSet<&str>,
    edited: &HashSet<&str>,
    matched: &HashSet<&str>,
    resolve: impl Fn(&str) -> Option<String>,
) -> Result<Option<Check>, AppError> {
    if parsed.raw.is_none() {
        return Ok(None);
    }
    let reopened = {
        let slot = lock_editor(state)?;
        slot.as_ref().map(JournalEditor::reopen).transpose()
    }
    .map_err(AppError::from)?;
    let Some(reopened) = reopened else {
        return Ok(None);
    };
    let ids = parsed.places.iter().map(|place| place.id.as_str());
    let earlier: HashSet<&str> = ids.filter(|id| !written.contains(id)).collect();
    let journal = reopened.journal();
    let entries = Entries::new(&journal.transactions).among(&journal.transactions);
    let known = Known {
        earlier,
        edited: edited.clone(),
        matched: matched.clone(),
        names: names(parsed, &resolve),
        parts: parts(parsed, journal, &resolve),
        accounts: accounts(parsed, &resolve),
    };
    checked(parsed, &entries, &known, true, journal)
}

/// What one of the export's accounts comes to in the journal, to compare with
/// what the other program says.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireBalance {
    /// What the export calls it. Several when the user made them one account.
    names: Vec<String>,
    /// The journal's account.
    account: String,
    /// Everything in it, whatever its date, as the journal writes amounts.
    balance: String,
    /// It holds shares as well, which are accounts of their own: `balance` is
    /// its cash.
    cash_only: bool,
}

/// The balance of each account the export holds, now that `journal` has it.
///
/// # Errors
/// `500` when a total overflows.
pub(crate) fn balances(
    journal: &Journal,
    parsed: &QbJournal,
    resolve: impl Fn(&str) -> Option<String>,
    redactor: &Redactor,
) -> Result<Vec<WireBalance>, AppError> {
    let mut names: BTreeMap<String, Vec<&str>> = BTreeMap::new();
    let accounts = parsed
        .sources
        .iter()
        .filter(|(_, source)| source.role == SourceRole::Account);
    for (name, _) in accounts {
        if let Some(account) = resolve(name) {
            names.entry(account).or_default().push(name);
        }
    }
    let commodity = commodity_for(journal);
    let mut totals: BTreeMap<&str, Dec> = names
        .keys()
        .map(|account| (account.as_str(), Dec::zero()))
        .collect();
    let mut holdings: HashSet<&str> = HashSet::new();
    for posting in journal.transactions.iter().flat_map(|txn| &txn.postings) {
        let account = posting.account.0.as_str();
        if let Some(total) = totals.get_mut(account) {
            for amount in posting.amounts.iter().filter(|a| a.commodity == commodity) {
                *total = total
                    .add(amount.quantity)
                    .map_err(|_| AppError::Internal("a balance is too large".to_string()))?;
            }
        } else if posting.amounts.iter().any(|a| a.commodity != commodity)
            && let Some((above, _)) = names
                .iter()
                .find(|(above, _)| is_under(account, above.as_str()))
        {
            holdings.insert(above);
        }
    }
    Ok(names
        .iter()
        .map(|(account, names)| WireBalance {
            names: names.iter().map(|name| redactor.apply(name)).collect(),
            account: redactor.apply(account),
            balance: money(journal, &commodity, totals[account.as_str()]),
            cash_only: holdings.contains(account.as_str()),
        })
        .collect())
}

fn is_under(account: &str, above: &str) -> bool {
    account
        .strip_prefix(above)
        .is_some_and(|rest| rest.starts_with(':'))
}

#[cfg(test)]
#[path = "import_arrival_tests.rs"]
mod tests;
