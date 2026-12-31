//! Writing off what is left between a statement and the books.
//!
//! Not every difference is worth finding. One entry of exactly that amount, on
//! the statement's last day, makes them agree and says plainly that nobody
//! knows why they didn't. It is an ordinary entry: it can be changed, deleted
//! or undone like any other, and nothing rewrites it later.

use super::absorb::{Touched, affected, settle};
use super::checkpoint::covers;
use super::finish::{Books, open, verify};
use super::session::{Ask, ReconcileError};
use super::words;
use crate::auto::known_accounts;
use crate::decimal::Dec;
use crate::edit::{InsertPosition, JournalEditor};
use crate::edit_wire::{AddRequest, AmountIn, PostingIn, StatusIn, WireDecIn, build_transaction};
use crate::model::{Journal, Transaction};
use crate::qif_import;
use crate::reports::account_types::is_category;
use crate::reports::{AccountType, account_decls_from, declared_types, resolve_account_type};
use std::collections::HashSet;
use std::sync::Arc;

/// What the entry is called.
pub const ADJUSTMENT: &str = "Balance adjustment";

/// The account it goes against in books that have none for it yet.
pub const ADJUSTMENTS: &str = "equity:balance adjustments";

/// A difference to write off.
#[derive(Debug, Clone)]
pub struct Adjust {
    pub ask: Ask,
    /// The date of the newest statement, when this one replaces it.
    pub reopen: Option<String>,
    /// The balance it shows, in the journal's sign.
    pub statement: Dec,
    /// The [`super::Row::id`]s that are on it.
    pub ticked: HashSet<String>,
    /// The [`super::Session::revision`] they were ticked in.
    pub revision: String,
    /// The other account.
    pub against: String,
}

/// The account to offer: the one the newest adjustment in `journal` used, else
/// the one these books keep for it, however they write its capitals. hledger
/// tells `Equity` from `equity`, so a new one follows the books' own.
#[must_use]
pub fn usual_account(journal: &Journal) -> String {
    let declared = declared_types(&account_decls_from(&journal.accounts));
    let holds_money = |account: &str| {
        let kind = resolve_account_type(account, &declared);
        is_category(kind, AccountType::Asset) || is_category(kind, AccountType::Liability)
    };
    let last = journal
        .transactions
        .iter()
        .filter(|txn| txn.description.trim().eq_ignore_ascii_case(ADJUSTMENT))
        .filter_map(|txn| {
            let against = txn
                .postings
                .iter()
                .find(|posting| posting.generated.is_none() && !holds_money(&posting.account.0))?;
            Some((txn.date.as_str(), &against.account.0))
        })
        .max_by(|(one, _), (other, _)| one.cmp(other));
    if let Some((_, account)) = last {
        return account.clone();
    }
    let known = known_accounts(journal);
    // Small letters sort last, so with both in the books it is those.
    let written = |name: &str| {
        known
            .iter()
            .filter(|known| known.eq_ignore_ascii_case(name))
            .max()
            .copied()
    };
    written(ADJUSTMENTS).map_or_else(
        || match written("equity") {
            Some(root) if root != "equity" => {
                let (_, name) = qif_import::ADJUSTMENTS
                    .split_once(':')
                    .unwrap_or(("", qif_import::ADJUSTMENTS));
                format!("{root}:{name}")
            }
            _ => ADJUSTMENTS.to_string(),
        },
        str::to_string,
    )
}

/// Add the entry that makes the statement and what is ticked agree, and return
/// it. `editor` then holds the edit, unsaved.
///
/// Redoing a statement leaves its closing entry in place until the new one is
/// written. The adjustment is recorded beside it as one that wasn't on it, so
/// hledger reads the books in the meantime.
///
/// # Errors
/// [`ReconcileError::Refused`] when it would change another reconciled
/// statement, or a balance the journal gives; `editor` is unchanged.
pub fn adjust(
    editor: &mut JournalEditor,
    adjust: &Adjust,
    books: Books,
) -> Result<Transaction, ReconcileError> {
    let session = open(editor, &adjust.ask, adjust.reopen.as_deref())?;
    if session.revision != adjust.revision {
        return Err(ReconcileError::Changed);
    }
    let refused = |why: String| Err(ReconcileError::Refused(why));
    let difference = session.difference(adjust.statement, &adjust.ticked)?;
    if difference.is_zero() {
        return refused("everything matches already".to_string());
    }
    let against = adjust.against.trim();
    // One that differs in its capitals alone is a slip, and would be a second
    // account of the same money.
    if covers(
        &session.account.to_lowercase(),
        session.inclusive,
        &against.to_lowercase(),
    ) {
        return refused(format!(
            "{} is the account you are reconciling, so choose another one",
            words::name(against)
        ));
    }
    let before = Arc::clone(editor.journal());
    let entry = build_transaction(
        &before,
        &request(
            &session.date,
            &session.commodity.0,
            &session.account,
            against,
            difference,
            Dec::zero().sub(difference)?,
        ),
    )
    .map_err(|error| ReconcileError::Refused(error.to_string()))?;
    let mut scratch = editor.clone();
    scratch.add_transaction(&entry, InsertPosition::DateOrdered)?;
    if let Some(other) = affected(&before, scratch.journal())?
        .into_iter()
        .find(|one| one.account != session.account || Some(&one.date) != adjust.reopen.as_ref())
    {
        return refused(format!(
            "{} is already reconciled through {}, so choose another account",
            words::name(&other.account),
            words::date(&other.date)
        ));
    }
    // Entries of one day keep the order they were added in.
    let at = scratch
        .journal()
        .transactions
        .iter()
        .rposition(|txn| txn.date == entry.date && txn.description == entry.description);
    let touched = Touched { old: None, new: at };
    settle(&mut scratch, &before, &[touched], books)?;
    verify(&before, &scratch, None, None, books)?;
    *editor = scratch;
    Ok(entry)
}

fn request(
    date: &str,
    commodity: &str,
    account: &str,
    against: &str,
    quantity: Dec,
    opposite: Dec,
) -> AddRequest {
    let posting = |account: &str, quantity: Dec| PostingIn {
        account: account.to_string(),
        status: None,
        amount: Some(AmountIn {
            commodity: commodity.to_string(),
            quantity: WireDecIn {
                mantissa: quantity.mantissa.to_string(),
                places: quantity.places,
            },
            cost: None,
            lot: None,
        }),
        comment: None,
        ptype: None,
        balance_assertion: None,
        generated: None,
        lot: None,
    };
    AddRequest {
        date: date.to_string(),
        date2: None,
        status: Some(StatusIn::Cleared),
        code: None,
        description: Some(ADJUSTMENT.to_string()),
        comment: None,
        postings: vec![posting(account, quantity), posting(against, opposite)],
        position: None,
        lots_as_sent: false,
    }
}
