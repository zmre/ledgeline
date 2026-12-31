//! Whether everything in a whole-book export is in the books: what
//! [`ledgeline_core::import::audit`] finds, asked before an import of the text
//! it would write and again afterwards of the files as they were saved.

use std::collections::{BTreeMap, HashSet};

use ledgeline_core::import::audit::{self, Check, Entries, Known};
use ledgeline_core::model::Journal;
use ledgeline_core::qb_journal::{QbJournal, SourceRole};
use ledgeline_core::reimport::IdIndex;
use ledgeline_core::{Dec, JournalEditor};
use serde::Serialize;

use crate::AppState;
use crate::edit_api::lock_editor;
use crate::error::AppError;
use crate::import_marks::money;
use crate::import_transfers::Join;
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
    check
}

/// The comparison with what an import of `built` would write, and with
/// `journal`'s own copy of each entry it would leave alone. `filled` says which of
/// those get everything the export says about them.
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
) -> Result<Option<Check>, AppError> {
    if parsed.raw.is_none() {
        return Ok(None);
    }
    let (matched, others): (Vec<&Classified>, Vec<&Classified>) =
        built.iter().partition(|row| row.same.is_some());
    let (new, held): (Vec<&Classified>, Vec<&Classified>) = others
        .into_iter()
        .partition(|row| writes(row) || row.is_added());
    let filled = held.iter().copied().filter(|row| filled(row));
    let text = staged_text(new.into_iter().chain(filled))?;
    let earlier: HashSet<&str> = held.iter().map(|row| row.id.as_str()).collect();
    let in_books = held.iter().filter_map(|row| Some(index.get(&row.id)?.0));
    let mut entries = Entries::new(text.current().transactions.iter().chain(in_books));
    for row in &matched {
        if let Some(same) = &row.same {
            entries.know_as(&row.id, &journal.transactions[same.position_in(journal)?]);
        }
    }
    for row in &held {
        if let Some(Join::Into(id)) = &row.join
            && let Some((entry, _)) = index.get(id)
        {
            entries.know_as(&row.id, entry);
        }
    }
    let known = Known {
        earlier,
        matched: matched.iter().map(|row| row.id.as_str()).collect(),
        ..Known::default()
    };
    Ok(audit::check(parsed, &entries, &known))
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
    let entries = Entries::new(&reopened.journal().transactions);
    let known = Known {
        earlier,
        edited: edited.clone(),
        matched: matched.clone(),
    };
    Ok(audit::check(parsed, &entries, &known))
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
