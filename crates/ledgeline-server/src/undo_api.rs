//! Taking a change to the journal back.
//!
//! Every edit is written by [`edit_api::save_change`], which keeps what the
//! save changed in this state's [`UndoLog`]: the last [`KEPT`] changes, in
//! memory only, so they are gone when the app quits. Undoing one puts each
//! file it wrote back to its earlier text through the same editor and the same
//! save as any edit, and only while that file is still exactly what the change
//! wrote ([`JournalEditor::undo_change`]); otherwise nothing is touched and the
//! answer says which file moved on.
//!
//! - `GET  /api/edit/undo` — `{changes: [{id, what}]}`, newest first.
//! - `POST /api/edit/undo` `{id}` — `{generation, what, index?, next?}`:
//!   `index` is the entry the undo brought back or restored, `next` the change
//!   the next undo would take back. `404` for a change no longer kept, `409`
//!   when a file has changed since.
//!
//! An undo is not itself a change to undo.
//!
//! [`edit_api::save_change`]: crate::edit_api::save_change

use crate::edit_api::{bound, json_body, lock_editor, redacted, resync_from_disk};
use crate::error::AppError;
use crate::{AppState, generation_of};
use axum::Json;
use axum::extract::State;
use axum::extract::rejection::JsonRejection;
use ledgeline_core::JournalEditor;
use ledgeline_core::edit::{EditError, SavedChange, UndoError};
use ledgeline_core::model::{Posting, Status, Tindex, Transaction};
use ledgeline_core::reports::AccountType;
use ledgeline_core::review::{REVIEWED_TAG, payee_of};
use ledgeline_core::view::Classes;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::UNIX_EPOCH;

/// How many changes are kept.
pub(crate) const KEPT: usize = 20;

/// A change that can be undone, as a client sees it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Undoable {
    pub(crate) id: u64,
    /// What the change did, for people: "Deleted Corner Shop".
    pub(crate) what: String,
}

/// The last [`KEPT`] changes, oldest first. Shared by every clone of an
/// [`AppState`].
#[derive(Debug, Default)]
pub(crate) struct UndoLog(Mutex<VecDeque<Entry>>);

#[derive(Debug, Clone)]
struct Entry {
    shown: Undoable,
    /// The journal the change was made to: with another one open, this is not
    /// there to undo.
    journal: PathBuf,
    change: SavedChange,
}

impl UndoLog {
    fn with<T>(&self, act: impl FnOnce(&mut VecDeque<Entry>) -> T) -> T {
        act(&mut self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// Keep `change`, dropping the oldest past [`KEPT`].
    pub(crate) fn record(&self, journal: &Path, what: String, change: SavedChange) -> Undoable {
        self.with(|entries| {
            let id = entries.back().map_or(0, |last| last.shown.id) + 1;
            let shown = Undoable {
                // Never one an earlier run of the server gave out, so a page
                // left open across a restart can't undo a change it never saw.
                id: id.max(first_id()),
                what,
            };
            entries.push_back(Entry {
                shown: shown.clone(),
                journal: journal.to_path_buf(),
                change,
            });
            while entries.len() > KEPT {
                entries.pop_front();
            }
            shown
        })
    }

    /// Add a later save to `onto`, so one undo takes back both; a new change
    /// when `onto` is no longer kept.
    pub(crate) fn extend(&self, onto: &Undoable, journal: &Path, change: SavedChange) -> Undoable {
        let change =
            self.with(
                |entries| match entries.iter_mut().find(|entry| entry.shown.id == onto.id) {
                    Some(entry) => {
                        entry.change = entry.change.clone().join(change);
                        None
                    }
                    None => Some(change),
                },
            );
        match change {
            None => onto.clone(),
            Some(change) => self.record(journal, onto.what.clone(), change),
        }
    }

    /// Forget them all: each holds what was in the files it changed.
    pub(crate) fn clear(&self) {
        self.with(VecDeque::clear);
    }

    /// What can be undone in `journal`, newest first.
    fn list(&self, journal: &Path) -> Vec<Undoable> {
        self.with(|entries| {
            entries
                .iter()
                .rev()
                .filter(|entry| entry.journal == journal)
                .map(|entry| entry.shown.clone())
                .collect()
        })
    }

    /// The change `id` made to `journal`, and the newest one since that wrote
    /// to one of the same files.
    fn find(&self, journal: &Path, id: u64) -> Option<(Entry, Option<Undoable>)> {
        self.with(|entries| {
            let at = entries
                .iter()
                .position(|entry| entry.shown.id == id && entry.journal == journal)?;
            let entry = entries[at].clone();
            let later = entries
                .iter()
                .skip(at + 1)
                .rev()
                .find(|later| later.change.shares_a_file_with(&entry.change))
                .map(|later| later.shown.clone());
            Some((entry, later))
        })
    }

    pub(crate) fn remove(&self, id: u64) {
        self.with(|entries| entries.retain(|entry| entry.shown.id != id));
    }

    /// Forget `entry` and every change to the files it wrote: something else
    /// has written to them, and each undo needs the one after it first.
    fn abandon(&self, entry: &Entry) {
        self.with(|entries| {
            entries.retain(|other| !other.change.shares_a_file_with(&entry.change));
        });
    }
}

/// The first id this run gives out: the time it started, in milliseconds.
fn first_id() -> u64 {
    static FIRST: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *FIRST.get_or_init(|| {
        UNIX_EPOCH
            .elapsed()
            .ok()
            .and_then(|since| u64::try_from(since.as_millis()).ok())
            .unwrap_or(1)
    })
}

/// `GET /api/edit/undo`'s answer.
#[derive(Serialize)]
pub(crate) struct UndoList {
    changes: Vec<Undoable>,
}

/// `GET /api/edit/undo`.
pub(crate) async fn list(State(state): State<AppState>) -> Result<Json<UndoList>, AppError> {
    let mut guard = lock_editor(&state)?;
    let editor = bound(&mut guard)?;
    Ok(Json(UndoList {
        changes: state.undo.list(editor.path()),
    }))
}

#[derive(Deserialize)]
pub(crate) struct UndoIn {
    id: u64,
}

/// `POST /api/edit/undo`'s answer.
#[derive(Serialize)]
pub(crate) struct Undone {
    generation: String,
    /// What was taken back.
    what: String,
    /// The entry as it is again; absent when undoing took one away.
    #[serde(skip_serializing_if = "Option::is_none")]
    index: Option<u32>,
    /// What the next undo would take back.
    #[serde(skip_serializing_if = "Option::is_none")]
    next: Option<Undoable>,
}

/// `POST /api/edit/undo`.
pub(crate) async fn undo(
    State(state): State<AppState>,
    payload: Result<Json<UndoIn>, JsonRejection>,
) -> Result<Json<Undone>, AppError> {
    let request = json_body(payload)?;
    redacted(&state, undo_locked(&state, request.id)).map(Json)
}

fn undo_locked(state: &AppState, id: u64) -> Result<Undone, AppError> {
    let mut guard = lock_editor(state)?;
    let journal = bound(&mut guard)?.path().to_path_buf();
    let (entry, later) = state
        .undo
        .find(&journal, id)
        .ok_or_else(|| AppError::NotFound("that change can no longer be undone".to_string()))?;
    let mut undone = bound(&mut guard)?.undo_change(&entry.change);
    if matches!(undone, Err(UndoError::Edit(EditError::ExternalChange))) {
        // A file was written since it was read. It may still say what the
        // change left there (another program saving the same text), which only
        // reading it again can tell.
        resync_from_disk(state, &mut guard)?;
        undone = bound(&mut guard)?.undo_change(&entry.change);
    }
    let index = match undone {
        Ok(index) => index,
        Err(error) => return Err(refused(state, &entry, later, error)),
    };
    if let Err(error) = bound(&mut guard)?.save() {
        resync_from_disk(state, &mut guard)?;
        return Err(error.into());
    }
    let editor = bound(&mut guard)?;
    state.replace_journal(editor.journal());
    state.undo.remove(id);
    Ok(Undone {
        generation: generation_of(&state.snapshot().etag).to_string(),
        what: entry.shown.what,
        index: index.map(|index| index.0),
        next: state.undo.list(&journal).into_iter().next(),
    })
}

/// Why `entry` could not be undone, forgetting it when it never can be.
fn refused(state: &AppState, entry: &Entry, later: Option<Undoable>, error: UndoError) -> AppError {
    match (error, later) {
        (UndoError::ChangedSince { .. }, Some(later)) => AppError::Conflict(format!(
            "undo the later change to the same file first: {}",
            later.what
        )),
        (error @ (UndoError::ChangedSince { .. } | UndoError::Gone { .. }), _) => {
            state.undo.abandon(entry);
            AppError::Conflict(error.to_string())
        }
        (UndoError::Edit(error), _) => error.into(),
    }
}

/// What an edit of one transaction did, for [`Undoable::what`]: the change
/// itself when it is one thing ("Category changed to groceries"), else whose
/// entry it was.
pub(crate) fn describe_edit(
    editor: &JournalEditor,
    before: Option<&Transaction>,
    index: Tindex,
    classes: &Classes,
) -> String {
    let after = editor
        .journal()
        .transactions
        .iter()
        .find(|txn| txn.index == index);
    match (before, after) {
        (Some(before), Some(after)) => {
            one_thing(before, after, classes).unwrap_or_else(|| named("Edited", after))
        }
        (_, Some(txn)) | (Some(txn), None) => named("Edited", txn),
        (None, None) => "Edited an entry".to_string(),
    }
}

/// `verb` and whose transaction it was: "Added Corner Shop".
pub(crate) fn named(verb: &str, txn: &Transaction) -> String {
    match payee_of(&txn.description) {
        "" => format!("{verb} the entry of {}", txn.date),
        payee => format!("{verb} {payee}"),
    }
}

/// `count` of `thing`: "1 transaction changed", "6 transactions changed".
pub(crate) fn counted(count: usize, thing: &str, done: &str) -> String {
    let plural = if count == 1 { "" } else { "s" };
    format!("{count} {thing}{plural} {done}")
}

fn one_thing(before: &Transaction, after: &Transaction, classes: &Classes) -> Option<String> {
    let rest = |posting: &Posting| {
        let mut posting = posting.clone();
        posting.account.0.clear();
        posting.account_as_written = None;
        posting
    };
    let same_apart_from_accounts = before.date == after.date
        && before.date2 == after.date2
        && before.code == after.code
        && before.postings.len() == after.postings.len()
        && before
            .postings
            .iter()
            .zip(&after.postings)
            .all(|(a, b)| rest(a) == rest(b));
    if !same_apart_from_accounts {
        return None;
    }
    let moved: Vec<&str> = before
        .postings
        .iter()
        .zip(&after.postings)
        .filter(|(a, b)| a.account != b.account)
        .map(|(_, b)| b.account.0.as_str())
        .collect();
    let renamed = before.description != after.description;
    let restatused = before.status != after.status;
    let name = |description: &str| match payee_of(description) {
        "" => "Name removed".to_string(),
        payee => format!("Renamed to {payee}"),
    };
    match (renamed, moved.as_slice(), restatused) {
        (true, [], false) => Some(name(&after.description)),
        (true, [account], false) => Some(format!(
            "{}, {} changed to {}",
            name(&after.description),
            kind_of(account, classes).to_lowercase(),
            leaf(account)
        )),
        (false, [account], false) => Some(format!(
            "{} changed to {}",
            kind_of(account, classes),
            leaf(account)
        )),
        (false, [], true) => Some(
            match after.status {
                Status::Cleared => "Marked cleared",
                Status::Pending => "Marked pending",
                Status::Unmarked => "Status mark removed",
            }
            .to_string(),
        ),
        (false, [], false) => reviewed(before, after),
        _ => None,
    }
}

/// The words for a change to the `reviewed` tag, when that is what changed.
fn reviewed(before: &Transaction, after: &Transaction) -> Option<String> {
    let is = |txn: &Transaction| txn.tags.iter().any(|(name, _)| name == REVIEWED_TAG);
    match (is(before), is(after)) {
        (false, true) => Some("Marked reviewed".to_string()),
        (true, false) => Some("No longer marked reviewed".to_string()),
        _ => None,
    }
}

/// Whether `account` is what the Journal calls a category.
fn kind_of(account: &str, classes: &Classes) -> &'static str {
    let category = classes.is_type(account, AccountType::Expense)
        || classes.is_type(account, AccountType::Revenue);
    if category { "Category" } else { "Account" }
}

fn leaf(account: &str) -> &str {
    account.rsplit(':').next().unwrap_or(account)
}
