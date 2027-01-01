//! Native (non-hledger) WRITE endpoints — the wiring of the journal
//! write path ([`ledgeline_core::edit::JournalEditor`]) into axum.
//!
//! These routes mutate the on-disk journal file, each serializing on the shared
//! editor mutex ([`AppState::editor`]) and, on success, rebuilding + republishing
//! the read snapshot so `GET /transactions` and the `/api/*` reports reflect the
//! change immediately:
//! - `POST   /api/transactions`         — add a transaction from a native body.
//! - `DELETE /api/transactions/{index}` — delete the transaction with that
//!   `tindex`.
//! - `PUT    /api/transactions/{index}` — full, in-place replace of that
//!   transaction (the edit popup); body is the [`AddRequest`] shape (with
//!   optional transaction/posting `comment`s so the replace round-trips them).
//! - `PATCH  /api/transactions/{index}` — surgical partial edit (inline edits):
//!   `{ "description"?, "status"?, "postings"?: [{ "index", "account" }] }`, each
//!   touching only its own field on disk.
//!
//! The last three take `?fingerprint=<token>`: the text the client last read at
//! that index (`GET /api/review/item/{index}` answers it). An index is only a
//! place, and an entry added above moves another one into it, so a token that
//! no longer fits is a `409` and nothing is written, and a request without one
//! is a `400`. It is compared under the same lock the write is made under.
//!
//! # JSON contract (native, camelCase, mirroring the SPA)
//! An amount's exact quantity uses the same `Dec` shape as the report endpoints:
//! `{ "mantissa": "<base-10 string>", "places": <number> }` (string mantissa so a
//! large computed value never loses precision through a JS number).
//!
//! `POST /api/transactions` request:
//! ```json
//! {
//!   "date": "2026-07-20",
//!   "date2": "2026-07-22",               // optional: secondary date (DATE=DATE2)
//!   "status": "cleared",                 // optional: cleared|pending|unmarked
//!   "code": "INV-9",                     // optional
//!   "description": "Safeway | groceries",// optional
//!   "comment": "category:food",          // optional: rides the header (carries tags)
//!   "position": "append",                // optional: append|dateOrdered (default dateOrdered)
//!   "postings": [
//!     { "account": "expenses:food:groceries",
//!       "status": "pending",             // optional per-posting: cleared|pending|unmarked
//!       "amount": { "commodity": "$", "quantity": { "mantissa": "5624", "places": 2 } } },
//!     { "account": "liabilities:cc:visa" } // no amount ⇒ the elided/inferred leg
//!   ]
//! }
//! ```
//! A posting `amount` may also carry a `cost`:
//! `{ "kind": "unit"|"total", "amount": { "commodity": "$", "quantity": <Dec> } }`.
//!
//! A posting may also carry `type` and `balanceAssertion`:
//! ```json
//! { "account": "assets:cash",
//!   "type": "regular",                   // regular|virtual|balancedVirtual (default regular)
//!   "amount": { "commodity": "$", "quantity": { "mantissa": "-100", "places": 2 } },
//!   "balanceAssertion": {                // the `= AMOUNT` reconciliation anchor
//!     "amount": { "commodity": "$", "quantity": { "mantissa": "9900", "places": 2 } },
//!     "total": false,                    // true ⇒ `==` (this commodity ONLY)
//!     "inclusive": false                 // true ⇒ `=*` (include subaccounts)
//!   } }
//! ```
//! Both are OPTIONAL but NOT defaulted-away on a replace: a `PUT` that omits
//! them writes a posting that genuinely has neither. That is DL-2 — these
//! fields did not exist, so every `PUT` erased balance assertions and rewrote
//! `[balanced-virtual]` and `(virtual)` postings as real ones, with a `200`.
//! Any client doing a read-modify-write must echo them back, as the SPA does.
//!
//! # Amount style inference (correctness-critical)
//! The editor renders each amount through its [`AmountStyle`] and then re-parses
//! to validate the round-trip, so a wrong decimal mark (e.g. rendering a EUR
//! amount with `.` when the journal uses `,`) is a silent value corruption the
//! guard would reject. We therefore INFER each amount's style from the journal:
//! the commodity's declared canonical style if present, else the style of the
//! first existing amount in that commodity, else a sensible default (a symbol-only
//! commodity like `$` on the left/unspaced, an alphabetic code like `EUR` on the
//! right/spaced, `.` decimal mark). This makes the formatted amount match the
//! journal's conventions AND pass the editor's round-trip / decimal-mark guard.
//!
//! # `EditError` → HTTP
//! `ExternalChange` → `409`, `Unbalanced`/`Unsupported`/`ParseInvalidAfterEdit`/
//! `RoundTripMismatch` → `400`, `TransactionNotFound` → `404`, `Io`/`Parse`/
//! `Decimal`/`Internal` → `500`. A `409` means the file changed under us; the
//! client should re-fetch and retry.
//!
//! Every one of those bodies goes out through [`redacted`] first, which rewrites
//! the journal's own absolute paths down to bare file names (SEC-15). A parse
//! failure renders as `{source_name}:{line}: …`, and `source_name` is the
//! absolute path the editor was opened with — see [`redacted`] for what is
//! redacted, what deliberately is not, and why.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::MutexGuard;

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use ledgeline_core::edit::{EditOp, Fingerprint, InsertPosition, SavedChange};
use ledgeline_core::model::{
    Amount, CostKind, Journal, Posting, PostingType, Status, Tindex, Transaction,
};
use ledgeline_core::periodic::MAX_ACCOUNT_BYTES;
use ledgeline_core::reconcile::{self, CheckpointSpec, KeepError};
use ledgeline_core::{EditError, JournalEditor};
use serde::{Deserialize, Serialize};

use crate::AppState;
// `editing_disabled` lives in `error` rather than here because the rules-file
// `PUT` answers with the identical sentence, and the SPA matches on the words.
use crate::error::{AppError, editing_disabled};
use crate::redact::Redactor;
use crate::reports_api::WireDec;
use crate::undo_api::{UndoLog, Undoable, counted, describe_edit, named};
// The request wire, its checks and builders live in `ledgeline-core`, shared
// with the import's review step; re-exported for this crate's other routes.
pub(crate) use ledgeline_core::edit_wire::{
    AddRequest, MAX_DESCRIPTION_BYTES, NONE, StatusIn, TAB, WireDecIn, build_transaction,
    check_text, dec_from_wire, infer_style, refuse_generated,
};
use ledgeline_core::edit_wire::{generated_conflict, lots_generated_conflict, stale};

// ===========================================================================
// Request body
// ===========================================================================

/// Which text of the entry a change is for: the one the client read.
#[derive(Deserialize)]
pub(crate) struct AsRead {
    fingerprint: Option<String>,
}

/// The `PATCH /api/transactions/{index}` request body: a surgical partial edit
/// applying an optional new `description` and/or any number of per-posting
/// account changes. Fields left out are unchanged.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PatchRequest {
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    status: Option<StatusIn>,
    #[serde(default)]
    postings: Vec<PostingPatch>,
}

/// One entry of a [`PatchRequest`]: set posting `index`'s account to `account`.
///
/// `index` is the posting's 0-based position in the transaction AS SERVED
/// (`/api/journal/rows`), which with `--auto` in force includes generated
/// postings; [`written_positions`] maps it to the file's.
#[derive(Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
struct PostingPatch {
    index: usize,
    account: String,
}

// ===========================================================================
// Response body
// ===========================================================================

// The RESPONSE decimal is `reports_api::WireDec` (imported above), not a local
// copy. This module used to carry a byte-identical `WireDecOut` + `wire_dec_out`
// pair (DRY-4); sharing the one type is what keeps the read and write wires from
// ever describing a decimal differently.

/// A serialized cost annotation.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct NativeCost {
    kind: &'static str,
    amount: NativeAmount,
}

/// A serialized single-commodity amount (with any cost).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct NativeAmount {
    commodity: String,
    quantity: WireDec,
    #[serde(skip_serializing_if = "Option::is_none")]
    cost: Option<Box<NativeCost>>,
}

/// A serialized balance assertion (the `= AMOUNT` anchor), in the same shape
/// [`BalanceAssertionIn`] accepts so the response round-trips back as a request.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct NativeBalanceAssertion {
    amount: NativeAmount,
    inclusive: bool,
    total: bool,
}

/// A serialized posting: account plus its (possibly inferred) amounts.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct NativePosting {
    account: String,
    amounts: Vec<NativeAmount>,
    status: &'static str,
    #[serde(rename = "type")]
    ptype: &'static str,
    /// Absent when the posting has no assertion — so the response says exactly
    /// what landed in the file, and a client can echo it straight back.
    #[serde(skip_serializing_if = "Option::is_none")]
    balance_assertion: Option<NativeBalanceAssertion>,
}

/// A serialized transaction as it landed in the journal after the reparse (its
/// `index` is the reassigned file-order `tindex`, its elided leg now filled in).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct NativeTransaction {
    index: u32,
    date: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    date2: Option<String>,
    status: &'static str,
    code: String,
    description: String,
    postings: Vec<NativePosting>,
}

/// The `POST /api/transactions` 201 response: the added transaction + its index.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AddResponse {
    index: u32,
    transaction: NativeTransaction,
    /// The change to undo; absent when nothing was written.
    #[serde(skip_serializing_if = "Option::is_none")]
    undo: Option<Undoable>,
}

/// The `DELETE /api/transactions/{index}` 200 response.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DeleteResponse {
    deleted_index: u32,
    remaining: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    undo: Option<Undoable>,
}

// ===========================================================================
// Handlers
// ===========================================================================

/// Unwrap a JSON request body, turning a malformed/absent one into the `400`
/// all three body-taking handlers used to spell out identically.
///
/// The message text is part of the contract: `native.ts` surfaces it verbatim
/// as a `ValidationError`, and `tests/error_surface.rs` pins it.
pub(crate) fn json_body<T>(payload: Result<Json<T>, JsonRejection>) -> Result<T, AppError> {
    payload
        .map(|Json(body)| body)
        .map_err(|rejection| AppError::BadRequest(format!("invalid request body: {rejection}")))
}

/// `POST /api/transactions` — add a transaction from a native JSON body.
///
/// Builds a [`Transaction`] (inferring each amount's style from the journal),
/// adds it through the editor, saves atomically, republishes the snapshot, and
/// returns `201` with the added transaction.
pub(crate) async fn add_transaction(
    State(state): State<AppState>,
    payload: Result<Json<AddRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<AddResponse>), AppError> {
    let request = json_body(payload)?;
    // All editing work is synchronous and holds the std mutex only inside this
    // call — never across an `.await` — so the guard never crosses a yield point.
    let response = redacted(&state, add_transaction_locked(&state, &request))?;
    Ok((StatusCode::CREATED, Json(response)))
}

/// `DELETE /api/transactions/{index}` — delete the transaction with that
/// `tindex`, save, republish, and return `200`.
pub(crate) async fn delete_transaction(
    State(state): State<AppState>,
    Path(index): Path<u32>,
    Query(read): Query<AsRead>,
) -> Result<Json<DeleteResponse>, AppError> {
    let response = redacted(&state, delete_transaction_locked(&state, index, &read))?;
    Ok(Json(response))
}

/// `PUT /api/transactions/{index}` — full, in-place replace of the transaction
/// with that `tindex` (the edit popup's save).
///
/// Builds a [`Transaction`] from the (comment-carrying) [`AddRequest`] body,
/// replaces the addressed transaction in place through the editor, saves, and
/// republishes; returns `200` with the updated transaction.
pub(crate) async fn replace_transaction(
    State(state): State<AppState>,
    Path(index): Path<u32>,
    Query(read): Query<AsRead>,
    payload: Result<Json<AddRequest>, JsonRejection>,
) -> Result<Json<AddResponse>, AppError> {
    let request = json_body(payload)?;
    let response = redacted(
        &state,
        replace_transaction_locked(&state, index, &read, &request),
    )?;
    Ok(Json(response))
}

/// `PATCH /api/transactions/{index}` — surgical partial edit (inline edits):
/// apply an optional new description and/or per-posting account changes, each
/// touching only its own field on disk.
///
/// Saves + republishes only when at least one change was requested, then returns
/// `200` with the (possibly unchanged) transaction.
pub(crate) async fn patch_transaction(
    State(state): State<AppState>,
    Path(index): Path<u32>,
    Query(read): Query<AsRead>,
    payload: Result<Json<PatchRequest>, JsonRejection>,
) -> Result<Json<AddResponse>, AppError> {
    let request = json_body(payload)?;
    let response = redacted(
        &state,
        patch_transaction_locked(&state, index, &read, &request),
    )?;
    Ok(Json(response))
}

// ===========================================================================
// Locked, synchronous edit logic (no `.await` while the mutex is held)
// ===========================================================================

/// The bound editor inside a held guard, or the `501` that says this server has
/// none. Every locked operation below starts (and, after `save_and_publish`,
/// resumes) with this, so the "editing disabled" answer is written once.
///
/// `pub(crate)`: `qb_journal_api`'s commit route makes its own bulk
/// `add_transactions` call through the same bound editor before its own single
/// `save_and_publish`, exactly the pattern this module's own multi-step patches
/// already use.
pub(crate) fn bound(slot: &mut Option<JournalEditor>) -> Result<&mut JournalEditor, AppError> {
    slot.as_mut().ok_or_else(editing_disabled)
}

/// `index` in `editor`, when its text is still what the client read.
pub(crate) fn current(
    editor: &JournalEditor,
    index: u32,
    fingerprint: &str,
) -> Result<Tindex, AppError> {
    match text_at(editor, index)? {
        token if token != fingerprint => Err(stale(index).into()),
        _ => Ok(Tindex(index)),
    }
}

/// The fingerprint token of the entry at `index`, a `404` when there is none.
fn text_at(editor: &JournalEditor, index: u32) -> Result<String, AppError> {
    editor
        .transaction_fingerprint(Tindex(index))
        .as_ref()
        .map(Fingerprint::token)
        .ok_or_else(|| EditError::TransactionNotFound(index).into())
}

/// [`current`] for the routes that take the token as a query.
fn as_read(editor: &JournalEditor, index: u32, read: &AsRead) -> Result<Tindex, AppError> {
    let Some(fingerprint) = &read.fingerprint else {
        text_at(editor, index)?;
        return Err(AppError::BadRequest(format!(
            "say which text of transaction #{index} this is for: ?fingerprint=, from \
             /api/review/item/{index}"
        )));
    };
    current(editor, index, fingerprint)
}

// ===========================================================================
// Path redaction (SEC-15)
// ===========================================================================

/// Run one edit and redact the journal's own absolute paths out of whatever it
/// failed with.
///
/// SEC-15. `EditError` renders through [`ParseError`]'s `Located` variant as
/// `{source_name}:{line}: {message}` — and `source_name` is the ABSOLUTE path
/// the editor was opened with, because that is what `JournalEditor::open` was
/// handed. So an edit that failed and could not be re-synced answered a `500`
/// naming exactly where the user keeps their money, and
/// [`EditError::ParseInvalidAfterEdit`] did the same in a `400`.
///
/// The rule the rest of the `/api` surface already holds to is that no response
/// body discloses an absolute path — `import_endpoints.rs` pins it for
/// `/api/import/*` and `tests/prefs.rs` for `/api/prefs`. This is the write
/// path holding to the same rule.
///
/// # What is NOT redacted, and why
///
/// The offending LINE of journal text. It is the single most useful thing in a
/// "your journal will not parse" message, and it is not a disclosure worth the
/// loss: anyone who can reach this endpoint holds the access token, and the
/// token already buys them `GET /transactions` — the whole journal, every line
/// of it. The absolute path is different in kind. It is not journal data at all;
/// it is a fact about the host that this API otherwise never states.
///
/// The mechanism is [`Redactor::for_journal`]: every source file down to its
/// bare name, the main file's directory away entirely. It is applied at the four
/// handler boundaries rather than at each `?`, so no future failure inside the
/// locked operations can bypass it (SEC-15). The redaction is built only on the
/// error path, so a successful edit pays nothing for it.
pub(crate) fn redacted<T>(state: &AppState, outcome: Result<T, AppError>) -> Result<T, AppError> {
    outcome.map_err(|error| {
        AppError::from(Redactor::for_journal(&state.snapshot().journal).redact_error(error.into()))
    })
}

fn add_transaction_locked(state: &AppState, request: &AddRequest) -> Result<AddResponse, AppError> {
    refuse_generated(request)?;
    let mut guard = lock_editor(state)?;
    let editor = bound(&mut guard)?;

    let transaction = build_transaction(editor.journal(), request)?;
    let transaction = if request.lots_as_sent {
        settled(editor.journal(), None, &transaction)?
    } else {
        transaction
    };
    let position = request.insert_position();
    // Compute where the row will land BEFORE mutating (the reparse reassigns every
    // later tindex); this mirrors the editor's own `insertion_point` so we can
    // return the added transaction afterwards.
    let insert_pos = insertion_index(editor.journal(), &transaction, position);

    editor.add_transaction(&transaction, position)?;
    let undo = save_change(state, &mut guard, named("Added", &transaction))?;

    let editor = bound(&mut guard)?;
    let added = editor
        .journal()
        .transactions
        .get(insert_pos)
        .ok_or_else(|| {
            AppError::Internal("could not locate the added transaction after saving".to_string())
        })?;
    Ok(AddResponse {
        index: added.index.0,
        transaction: native_transaction(added),
        undo,
    })
}

fn delete_transaction_locked(
    state: &AppState,
    index: u32,
    read: &AsRead,
) -> Result<DeleteResponse, AppError> {
    let mut guard = lock_editor(state)?;
    let editor = bound(&mut guard)?;
    let tindex = as_read(editor, index, read)?;
    let what = find_transaction(editor, index).map(|txn| named("Deleted", txn));
    editor.delete_transaction(tindex)?;
    let undo = save_change(state, &mut guard, what.unwrap_or_default())?;

    Ok(DeleteResponse {
        deleted_index: index,
        remaining: bound(&mut guard)?.transaction_count(),
        undo,
    })
}

fn replace_transaction_locked(
    state: &AppState,
    index: u32,
    read: &AsRead,
    request: &AddRequest,
) -> Result<AddResponse, AppError> {
    refuse_generated(request)?;
    let mut guard = lock_editor(state)?;
    let editor = bound(&mut guard)?;
    as_read(editor, index, read)?;

    let transaction = build_transaction(editor.journal(), request)?;
    let before = find_transaction(editor, index).cloned();
    let redated = before
        .as_ref()
        .is_some_and(|old| old.date != transaction.date);
    if request.lots_as_sent {
        editor.replace_transaction_with_lots(Tindex(index), &transaction)?;
    } else {
        editor.replace_transaction(Tindex(index), &transaction)?;
    }
    // An in-place replace adds/removes no transactions and reorders none, so the
    // target keeps its `tindex` — unless a new date puts it back in order.
    let index = if redated {
        keep_sorted(state, editor, &[Tindex(index)])
            .first()
            .map_or(index, |moved| moved.0)
    } else {
        index
    };
    let what = describe(state, editor, before.as_ref(), index);
    let undo = save_change(state, &mut guard, what)?;

    let updated = find_transaction(bound(&mut guard)?, index).ok_or_else(|| {
        AppError::Internal("could not locate the replaced transaction after saving".to_string())
    })?;
    Ok(AddResponse {
        index: updated.index.0,
        transaction: native_transaction(updated),
        undo,
    })
}

fn patch_transaction_locked(
    state: &AppState,
    index: u32,
    read: &AsRead,
    request: &PatchRequest,
) -> Result<AddResponse, AppError> {
    let mut guard = lock_editor(state)?;
    let editor = bound(&mut guard)?;
    as_read(editor, index, read)?;
    if let Some(description) = &request.description {
        check_text("a description", description, MAX_DESCRIPTION_BYTES, TAB)?;
    }
    for posting in &request.postings {
        check_text("an account name", &posting.account, MAX_ACCOUNT_BYTES, NONE)?;
    }

    let request = &PatchRequest {
        description: request.description.clone(),
        status: request.status,
        postings: written_positions(state, editor, index, &request.postings)?,
    };
    let changed =
        request.description.is_some() || request.status.is_some() || !request.postings.is_empty();
    let mut undo = None;
    if changed {
        let before = find_transaction(editor, index).cloned();
        // The surgical ops mutate the editor one at a time; if a later one fails
        // after an earlier one committed to memory, re-sync from disk so the
        // in-memory editor and the served snapshot never diverge from the file.
        if let Err(error) = apply_patch(editor, index, request) {
            resync_from_disk(state, &mut guard)?;
            return Err(error.into());
        }
        let what = describe(state, editor, before.as_ref(), index);
        undo = save_change(state, &mut guard, what)?;
    }

    let updated =
        find_transaction(bound(&mut guard)?, index).ok_or(EditError::TransactionNotFound(index))?;
    Ok(AddResponse {
        index: updated.index.0,
        transaction: native_transaction(updated),
        undo,
    })
}

/// What the edit pending in `editor` did to transaction `index`
/// ([`describe_edit`]).
pub(crate) fn describe(
    state: &AppState,
    editor: &JournalEditor,
    before: Option<&Transaction>,
    index: u32,
) -> String {
    let snapshot = state.snapshot();
    let classes = snapshot.view.classes(&snapshot.journal);
    describe_edit(editor, before, Tindex(index), &classes)
}

/// `transaction` with its lots settled for writing
/// ([`ledgeline_core::lot_writer::settle_lots`]), a `400` for a lot that
/// cannot be written.
pub(crate) fn settled(
    journal: &Journal,
    existing: Option<&Transaction>,
    transaction: &Transaction,
) -> Result<Transaction, AppError> {
    ledgeline_core::lot_writer::settle_lots(journal, existing, transaction)
        .map(std::borrow::Cow::into_owned)
        .map_err(|error| AppError::BadRequest(error.to_string()))
}

/// `postings`' positions, which address the transaction AS SERVED, mapped to
/// the positions its file writes (what the editor counts lines by).
///
/// With `--auto` in force the served transaction holds generated postings the
/// file does not ([`ledgeline_core::auto::apply_in`]), each inserted below the
/// posting its rule matched. A served position is therefore the written one
/// plus the generated postings above it, and a position that lands ON a
/// generated posting is refused with a `409` naming its rule. With `--auto` off the two coincide and nothing moves.
///
/// The mapping is recomputed here, under the editor lock, from the editor's
/// own transaction and the rules it parsed — never read from the snapshot —
/// so it describes exactly the file the edit is about to touch.
fn written_positions(
    state: &AppState,
    editor: &JournalEditor,
    index: u32,
    postings: &[PostingPatch],
) -> Result<Vec<PostingPatch>, AppError> {
    let journal = editor.journal();
    let snapshot = state.snapshot();
    // hledger 2's lot tracking can generate postings too (a gain leg, a
    // transfer fee's split): when the snapshot was built from
    // the editor's own journal, its served entry says where they sit.
    let served = std::sync::Arc::ptr_eq(&snapshot.raw, journal)
        .then(|| {
            snapshot
                .journal
                .transactions
                .iter()
                .find(|txn| txn.index == Tindex(index))
        })
        .flatten()
        .filter(|txn| {
            txn.postings
                .iter()
                .any(|posting| posting.generated.is_some())
        });
    let applied = match (served, find_transaction(editor, index)) {
        (_, None) => return Ok(postings.to_vec()),
        (Some(served), _) if !postings.is_empty() => served.clone(),
        (None, Some(txn)) if snapshot.auto.in_force && !postings.is_empty() => {
            ledgeline_core::auto::apply_in(journal, txn)
                .map_err(|error| AppError::Internal(error.to_string()))?
        }
        // Nothing to map: a missing transaction is the editor's own `404`.
        _ => return Ok(postings.to_vec()),
    };
    postings
        .iter()
        .map(|patch| {
            if let Some(origin) = applied
                .postings
                .get(patch.index)
                .and_then(|posting| posting.generated.as_ref())
            {
                return Err(match origin.rule() {
                    Some(rule) => generated_conflict(Some(rule.query.as_str())).into(),
                    None => lots_generated_conflict().into(),
                });
            }
            let above = applied
                .postings
                .iter()
                .take(patch.index)
                .filter(|posting| posting.generated.is_some())
                .count();
            Ok(PostingPatch {
                index: patch.index - above,
                account: patch.account.clone(),
            })
        })
        .collect()
}

/// One entry an import writes over: the transaction to overwrite, what to
/// write over it, and a label naming it in an error.
pub(crate) struct Replacement {
    pub(crate) index: Tindex,
    pub(crate) transaction: Transaction,
    pub(crate) label: String,
}

/// Everything one import writes, addressed to the journal it was worked out
/// against.
#[derive(Default)]
pub(crate) struct ImportWrite {
    /// Accounts to declare, and tags for the ones declared already.
    pub(crate) declarations: crate::qb_accounts_api::DeclareBatch,
    /// Tags to set on entries the journal holds.
    pub(crate) tags: Vec<(Tindex, Vec<EditOp>)>,
    pub(crate) replacements: Vec<Replacement>,
    /// The export's id of each of `replacements` that is a newer version of what
    /// it replaces.
    pub(crate) replaced_ids: Vec<String>,
    /// Entries that are in one of `replacements` now.
    pub(crate) removals: Vec<Tindex>,
    pub(crate) additions: Vec<Transaction>,
    /// Names each of `additions` in an error. May be shorter.
    pub(crate) labels: Vec<String>,
    /// The entries that close a reconciled period.
    pub(crate) checkpoints: Vec<CheckpointSpec>,
    /// The statements `additions` make match, and later ones they are on too.
    pub(crate) restated: reconcile::Restated,
}

impl ImportWrite {
    pub(crate) fn is_empty(&self) -> bool {
        self.declarations.is_empty()
            && self.tags.is_empty()
            && self.replacements.is_empty()
            && self.removals.is_empty()
            && self.additions.is_empty()
            && self.checkpoints.is_empty()
    }
}

/// Works out what an import writes to the journal the editor holds, with no
/// balance check for the accounts named.
pub(crate) type PlanImport<'a> =
    dyn FnMut(&JournalEditor, &BTreeSet<String>) -> Result<ImportWrite, AppError> + 'a;

/// What [`write_import`] wrote.
pub(crate) struct ImportWritten {
    /// The files it changed.
    pub(crate) touched: Vec<std::path::PathBuf>,
    /// How many transactions the `autoSortJournal` preference moved.
    pub(crate) sorted: usize,
    /// How many entries it added, or wrote over the transfers in them.
    imported: usize,
    pub(crate) replaced_ids: Vec<String>,
    pub(crate) declared: crate::qb_accounts_api::WireQbDeclared,
    /// [`ImportWrite::restated`].
    restated: reconcile::Restated,
}

/// Write an import in one edit and one save: it all lands, or no file changes.
///
/// `plan` works out what to write against the journal the editor holds, after
/// `edits` (a review's edits to entries already there) are in. It goes in as:
/// account declarations, tags on existing entries, replacements, the entries those
/// make needless out, additions, then the entries that close a reconciled period, which need everything else in place to know what
/// the books hold. The ones of earlier periods that it adds entries before are
/// corrected first ([`reconcile::keep`]). A multi-year import has thousands of
/// additions, so they are one bulk edit ([`JournalEditor::add_transactions`]),
/// not one reparse each.
///
/// With `autoSortJournal` on, the files this changed are then put in date
/// order, as [`keep_sorted`] does. The rows are placed in order already, but
/// only a file that was in order before stays in order that way.
///
/// # A balance check that can't pass
///
/// hledger refuses a whole journal over one failing check, so one that can't be
/// shown to pass is not written. `plan` is then asked again, with the accounts
/// it was for: how else to record what is reconciled is its decision.
///
/// One that was there already, passed, and wouldn't now stops the import.
///
/// # Naming which one failed
///
/// A failure that belongs to one addition is reported under its label: an
/// [`EditError`] names a line or a mismatch, never which of several thousand
/// transactions it was. One that belongs to none of them says how many there
/// were instead.
///
/// # A period that is already reconciled
///
/// New entries go in beside it, marked as not on its statement. One that
/// changes an entry on a statement a person reconciled is refused without
/// `into_reconciled`, with [`AppError::IntoReconciled`], which says what it
/// would change.
///
/// On any failure the editor is re-synced from disk, so what it holds and what
/// is served never diverge from the files.
pub(crate) fn write_import(
    state: &AppState,
    into_reconciled: bool,
    edits: &[crate::review_api::BatchEditIn],
    position: InsertPosition,
    plan: &mut PlanImport<'_>,
) -> Result<ImportWritten, AppError> {
    let mut guard = lock_editor(state)?;
    let mut refused = BTreeSet::new();
    let written = loop {
        let editor = bound(&mut guard)?;
        match apply_or_ask(
            state,
            editor,
            into_reconciled,
            edits,
            position,
            plan,
            &refused,
        ) {
            Ok(written) => break written,
            Err(ImportFailure::Checkpoints(accounts))
                if accounts.iter().any(|account| !refused.contains(account)) =>
            {
                resync_from_disk(state, &mut guard)?;
                refused.extend(accounts);
            }
            Err(failure) => {
                resync_from_disk(state, &mut guard)?;
                return Err(failure.into());
            }
        }
    };
    if !written.touched.is_empty() {
        let updated = written.replaced_ids.len() + edits.len();
        let what = if written.imported > 0 {
            counted(written.imported, "transaction", "imported")
        } else {
            counted(updated.max(1), "transaction", "updated by an import")
        };
        save_change(state, &mut guard, what)?;
    }
    Ok(written)
}

/// Refuse what [`write_import`] would refuse, and ask what it would ask, having
/// made the edit on a copy. Nothing is written.
///
/// # Errors
/// As [`write_import`].
pub(crate) fn try_import(
    state: &AppState,
    into_reconciled: bool,
    position: InsertPosition,
    plan: &mut PlanImport<'_>,
) -> Result<(), AppError> {
    let held = bound(&mut *lock_editor(state)?)?.clone();
    let mut refused = BTreeSet::new();
    loop {
        let mut editor = held.clone();
        match apply_or_ask(
            state,
            &mut editor,
            into_reconciled,
            &[],
            position,
            plan,
            &refused,
        ) {
            Ok(_) => return Ok(()),
            Err(ImportFailure::Checkpoints(accounts))
                if accounts.iter().any(|account| !refused.contains(account)) =>
            {
                refused.extend(accounts);
            }
            Err(failure) => return Err(failure.into()),
        }
    }
}

/// [`apply_import`], and an error with the question to ask first, unless it may
/// go `into_reconciled` periods.
fn apply_or_ask(
    state: &AppState,
    editor: &mut JournalEditor,
    into_reconciled: bool,
    edits: &[crate::review_api::BatchEditIn],
    position: InsertPosition,
    plan: &mut PlanImport<'_>,
    refused: &BTreeSet<String>,
) -> Result<ImportWritten, ImportFailure> {
    let before = (!into_reconciled).then(|| Arc::clone(editor.journal()));
    let written = apply_import(state, editor, edits, position, plan, refused)?;
    if let Some(before) = before {
        ask_first(&before, editor, &written.restated)?;
    }
    Ok(written)
}

/// An error with the question to ask, when a statement a person reconciled
/// `before` no longer matches what `editor` holds. The entries of `restated`
/// are what those were missing.
fn ask_first(
    before: &Journal,
    editor: &JournalEditor,
    restated: &reconcile::Restated,
) -> Result<(), ImportFailure> {
    let affected = reconcile::affected_by_import(before, editor.journal(), restated)
        .map_err(AppError::from)?;
    match reconcile::into_reconciled(&affected) {
        Some(question) => Err(AppError::IntoReconciled(question).into()),
        None => Ok(()),
    }
}

/// Why [`apply_import`] stopped.
enum ImportFailure {
    /// These accounts' balance checks can't be shown to pass.
    Checkpoints(Vec<String>),
    Other(AppError),
}

impl From<AppError> for ImportFailure {
    fn from(error: AppError) -> Self {
        Self::Other(error)
    }
}

impl From<ImportFailure> for AppError {
    fn from(failure: ImportFailure) -> Self {
        match failure {
            ImportFailure::Checkpoints(accounts) => {
                EditError::CheckpointRefused { accounts }.into()
            }
            ImportFailure::Other(error) => error,
        }
    }
}

/// [`write_import`]'s edit, in memory. Its own function so the borrow of the
/// editor ends before the caller re-syncs the slot that lends it.
fn apply_import(
    state: &AppState,
    editor: &mut JournalEditor,
    edits: &[crate::review_api::BatchEditIn],
    position: InsertPosition,
    plan: &mut PlanImport<'_>,
    refused: &BTreeSet<String>,
) -> Result<ImportWritten, ImportFailure> {
    let before = reconcile::keep::Standing::of(editor.journal())
        .map_err(|error| AppError::from(EditError::from(error)))?;
    // While every index these name still means what it meant when the client
    // read it.
    if !edits.is_empty() {
        crate::review_api::apply_edits(editor, edits).map_err(AppError::from)?;
    }
    let write = plan(editor, refused)?;
    let declared = crate::qb_accounts_api::apply_declarations(editor, write.declarations)?;
    apply_tags(editor, &write.tags)
        .map_err(|error| labeled(error, "changing the entries you have".to_string()))?;
    apply_replacements(editor, &write.replacements, &write.removals).map_err(
        |(label, error)| {
            // An entry the journal has stops adding up with these: say which.
            let replaced = write.replacements.iter();
            let gone = replaced.clone().map(|replacement| replacement.index);
            let gone: Vec<Tindex> = gone.chain(write.removals.iter().copied()).collect();
            let new = replaced.map(|replacement| &replacement.transaction);
            if let EditError::Unbalanced(_) = error
                && let Ok(with) = editor.read_with(&gone, new.chain(&write.additions))
                && let Err(why) = before.still_adds_up(&with)
            {
                return AppError::BadRequest(why.to_string());
            }
            labeled(error, format!("transaction {label}"))
        },
    )?;
    editor
        .delete_transactions(&write.removals)
        .map_err(|error| labeled(error, "joining a transfer".to_string()))?;
    apply_additions(editor, &write.additions, position).map_err(|(index, error)| {
        // As above.
        if let (None, EditError::Unbalanced(_)) = (index, &error)
            && let Ok(with) = editor.read_with(&[], &write.additions)
            && let Err(why) = before.still_adds_up(&with)
        {
            return AppError::BadRequest(why.to_string());
        }
        let context = match index {
            Some(index) => {
                let label = write
                    .labels
                    .get(index)
                    .map_or_else(|| format!("#{}", index + 1), Clone::clone);
                format!(
                    "transaction {label} ({} of {})",
                    index + 1,
                    write.additions.len()
                )
            }
            None => format!("batch of {} transactions", write.additions.len()),
        };
        labeled(error, context)
    })?;
    let kept = |result: Result<(), KeepError>| {
        result.map_err(|error| match error {
            KeepError::Edit(error) => labeled(error, "correcting a reconciled period".to_string()),
            other => AppError::BadRequest(other.to_string()),
        })
    };
    kept(before.keep(editor))?;
    let checked = |result: Result<(), EditError>| {
        result.map_err(|error| match error {
            EditError::CheckpointRefused { accounts } => ImportFailure::Checkpoints(accounts),
            other => ImportFailure::Other(labeled(other, "closing a reconciled period".into())),
        })
    };
    checked(editor.add_checkpoints(&write.checkpoints))?;
    let sorted = if crate::ui_prefs::auto_sort_journal(state) {
        sort_changed(editor)
    } else {
        0
    };
    if sorted > 0 {
        // An entry with a line on another day can be on the other side of a balance now.
        kept(before.keep(editor))?;
        checked(editor.verify_checkpoints(&write.checkpoints))?;
    }
    kept(before.still_passes(editor.journal()))?;
    Ok(ImportWritten {
        touched: editor
            .dirty_files()
            .into_iter()
            .map(std::path::Path::to_path_buf)
            .collect(),
        sorted,
        imported: write.additions.len() + write.replacements.len() - write.replaced_ids.len(),
        replaced_ids: write.replaced_ids,
        declared,
        restated: write.restated,
    })
}

/// Set `tags` on entries the journal holds, in one edit.
fn apply_tags(editor: &mut JournalEditor, tags: &[(Tindex, Vec<EditOp>)]) -> Result<(), EditError> {
    if tags.is_empty() {
        return Ok(());
    }
    let indices: Vec<Tindex> = tags.iter().map(|(index, _)| *index).collect();
    let edits = editor
        .transaction_fingerprints(&indices)
        .into_iter()
        .zip(tags)
        .map(|(fingerprint, (index, ops))| {
            let fingerprint = fingerprint.ok_or(EditError::TransactionNotFound(index.0))?;
            Ok((*index, fingerprint, ops.clone()))
        })
        .collect::<Result<Vec<_>, EditError>>()?;
    editor.apply_batch(&edits)
}

/// Put each file `editor` has changed in date order, and return how many
/// transactions moved. Best effort, one file at a time: a file the sort refuses
/// is left as it is, and the ordering report then offers the manual sort, which
/// says why. A file outside the journal's folder is never reordered.
fn sort_changed(editor: &mut JournalEditor) -> usize {
    editor
        .dirty_sources()
        .iter()
        .map(|file| {
            editor
                .sort_sources(std::slice::from_ref(file))
                .unwrap_or_else(|error| {
                    eprintln!("ledgeline: a file could not be re-sorted after an import: {error}");
                    0
                })
        })
        .sum()
}

/// Make each of `replacements`, in one edit, and name the one that can't be made
/// by its label. What `removals` hold is in those, so it goes in the same edit:
/// counted twice, it would make balances wrong that are right afterwards.
fn apply_replacements(
    editor: &mut JournalEditor,
    replacements: &[Replacement],
    removals: &[Tindex],
) -> Result<(), (String, EditError)> {
    let mut tags: Vec<(Tindex, Vec<EditOp>)> = replacements
        .iter()
        .map(|replacement| {
            // An update the export asks for is the app's write, not the user's
            // edit: never into a shared file outside the books (#157).
            if let Some(file) = editor.outside_folder_source(replacement.index) {
                return Err((
                    replacement.label.clone(),
                    EditError::OutsideFolder {
                        file: file.to_string(),
                    },
                ));
            }
            // A replacement is built whole from the export, every amount
            // explicit; a leg the journal leaves blank stays blank.
            let transaction = editor
                .with_elisions_restored(replacement.index, &replacement.transaction)
                .into_owned();
            Ok((
                replacement.index,
                vec![EditOp::Replace(Box::new(transaction))],
            ))
        })
        .collect::<Result<_, _>>()?;
    let journal = editor.journal();
    let emptied = removals.iter().filter_map(|&index| {
        let position = crate::import_marks::position_of(journal, index)?;
        let emptied = emptied(journal.transactions[position].clone());
        Some((index, vec![EditOp::Replace(Box::new(emptied))]))
    });
    tags.extend(emptied);
    apply_tags(editor, &tags).map_err(|error| match error {
        EditError::BulkTransaction { index, source } if index < replacements.len() => {
            (replacements[index].label.clone(), *source)
        }
        error => (format!("batch of {}", replacements.len()), error),
    })
}

/// `transaction` with nothing in its lines.
fn emptied(mut transaction: Transaction) -> Transaction {
    for posting in &mut transaction.postings {
        posting.balance_assertion = None;
        for amount in &mut posting.amounts {
            amount.quantity.mantissa = 0;
        }
    }
    transaction
}

/// Call the core bulk [`JournalEditor::add_transactions`] once and unwrap its
/// error into `(attributable index, underlying EditError)` — `Some` when the
/// core reports [`ledgeline_core::EditError::BulkTransaction`] (a failure
/// pinned on one specific input transaction), `None` otherwise (a whole-batch
/// failure not attributable to one row). Separate for the same
/// borrow-checking reason as [`apply_statuses`]: the mutable borrow of the
/// editor has to end before the caller can re-sync the slot that lends it.
fn apply_additions(
    editor: &mut JournalEditor,
    transactions: &[Transaction],
    position: InsertPosition,
) -> Result<(), (Option<usize>, EditError)> {
    if transactions.is_empty() {
        return Ok(());
    }
    editor
        .add_transactions(transactions, position)
        .map_err(|error| match error {
            EditError::BulkTransaction { index, source } => (Some(index), *source),
            other => (None, other),
        })
}

/// [`EditError`] converted through the canonical [`AppError`] mapping, with
/// `context` prepended to its message — same status code (a `RoundTripMismatch`
/// is still the client's `400` to act on, not a `500`), strictly more for a
/// person to act on.
fn labeled(error: EditError, context: String) -> AppError {
    let message = format!("{context}: {error}");
    AppError::from(error).with_message(message)
}

/// The transaction with `tindex` `index` in the editor's current journal.
/// With `autoSortJournal` on, put the files `editor` has changed back in date
/// order before they are saved, and return where each of `indices` is now (a
/// sort renumbers the transactions after the first one it moves). With it
/// off, `indices` as they were.
///
/// For an edit that changed a date: the edit popup and a review batch's
/// `setDate`. Best effort, like an import's sort: should the sort refuse, the
/// editor is left as the edit made it, the refusal is logged, and the edit
/// is saved unsorted.
pub(crate) fn keep_sorted(
    state: &AppState,
    editor: &mut JournalEditor,
    indices: &[Tindex],
) -> Vec<Tindex> {
    if !crate::ui_prefs::auto_sort_journal(state) {
        return indices.to_vec();
    }
    let changed = editor.dirty_sources();
    editor
        .sort_sources_following(&changed, indices)
        .map(|(_, followed)| followed)
        .unwrap_or_else(|error| {
            eprintln!("ledgeline: the journal could not be re-sorted after an edit: {error}");
            indices.to_vec()
        })
}

pub(crate) fn find_transaction(editor: &JournalEditor, index: u32) -> Option<&Transaction> {
    editor
        .journal()
        .transactions
        .iter()
        .find(|txn| txn.index == Tindex(index))
}

/// Apply a [`PatchRequest`]'s surgical edits to `editor` in order (description
/// first, then each posting-account change), stopping at the first error.
fn apply_patch(
    editor: &mut JournalEditor,
    index: u32,
    request: &PatchRequest,
) -> Result<(), EditError> {
    if let Some(description) = &request.description {
        editor.set_description(Tindex(index), description)?;
    }
    if let Some(status) = request.status {
        editor.set_status(Tindex(index), status.into())?;
    }
    for posting in &request.postings {
        editor.set_posting_account(Tindex(index), posting.index, &posting.account)?;
    }
    Ok(())
}

/// [`save_change`] for a caller with nothing to say about what it changed.
///
/// `pub(crate)`: shared with `qb_journal_api`'s commit route, which needs the
/// same discard-and-resync behavior after a save that did not land.
pub(crate) fn save_and_publish(
    state: &AppState,
    slot: &mut Option<JournalEditor>,
) -> Result<(), AppError> {
    save_change(state, slot, "Journal changed".to_string()).map(drop)
}

/// Save the editor's pending edit, republish the read snapshot, and keep what
/// the save changed so it can be undone ([`crate::undo_api`]), described as
/// `what`. Answers the change to undo, or `None` when no file's text changed.
///
/// The one place an edit is written, so every edit can be undone.
///
/// On success the snapshot is rebuilt from the edited journal. On ANY save
/// failure (notably [`EditError::ExternalChange`]) the in-memory edit is
/// unpersisted, so we [`resync_from_disk`] — discarding that edit, re-syncing the
/// rope/fingerprint, and publishing the on-disk state — so the editor and the
/// served snapshot stay consistent with the file. The original save error is
/// then returned (a `409` tells the client to re-fetch/retry), UNLESS the
/// re-sync itself failed, in which case its `500` wins: that is the more serious
/// condition and the one the user has to act on.
pub(crate) fn save_change(
    state: &AppState,
    slot: &mut Option<JournalEditor>,
    what: String,
) -> Result<Option<Undoable>, AppError> {
    save_keeping(state, slot, |log, journal, change| {
        log.record(journal, what, change)
    })
}

/// [`save_change`] for a further save of the same action: undoing `onto` takes
/// this one back too.
pub(crate) fn save_more(
    state: &AppState,
    slot: &mut Option<JournalEditor>,
    onto: &Undoable,
) -> Result<Option<Undoable>, AppError> {
    save_keeping(state, slot, |log, journal, change| {
        log.extend(onto, journal, change)
    })
}

fn save_keeping(
    state: &AppState,
    slot: &mut Option<JournalEditor>,
    keep: impl FnOnce(&UndoLog, &std::path::Path, SavedChange) -> Undoable,
) -> Result<Option<Undoable>, AppError> {
    let editor = bound(slot)?;
    let change = editor.pending_change();
    match editor.save() {
        Ok(()) => {
            state.replace_journal(editor.journal());
            Ok(change.map(|change| keep(&state.undo, editor.path(), change)))
        }
        Err(error) => {
            resync_from_disk(state, slot)?;
            Err(error.into())
        }
    }
}

/// Discard any un-saved in-memory edit by re-opening the editor from disk, then
/// republish the snapshot from it — so the editor and the served snapshot both
/// track the on-disk file. Used after a save failure and after a partial
/// (multi-op) edit fails midway.
///
/// DL-5. The re-open MUST be allowed to fail loudly. This used to swallow the
/// error and publish `editor.journal()` regardless — which, when the file had
/// been deleted or made unparseable, published the in-memory journal *still
/// carrying the edit that had just failed to write*. The user got a `409`,
/// re-fetched, and saw their change served back as though it had been saved,
/// while the file on disk had never contained it.
///
/// So on failure we publish NOTHING (the last known-good snapshot stays served)
/// and unbind the editor rather than keep one whose rope holds an unpersisted
/// edit — a later save against it is how that phantom would reach the file.
/// This mirrors [`AppState::reopen_editor`], which unbinds on the same failure.
///
/// `pub(crate)`: `qb_journal_api`'s commit route makes its own bulk
/// `add_transactions` call the same way [`apply_statuses`]/[`apply_patch`]
/// make theirs. The bulk core method itself already guarantees `self` is left
/// completely unchanged on any failure — unlike the per-op loops
/// [`apply_statuses`]/[`apply_patch`] run, there is no "transaction 3 of 5
/// already committed to memory" partial state to discard — but calling this
/// anyway on the failure path keeps the same belt-and-braces symmetry every
/// other locked operation in this module has, at the cost of one redundant
/// (no-op, since nothing changed) re-read from disk.
pub(crate) fn resync_from_disk(
    state: &AppState,
    slot: &mut Option<JournalEditor>,
) -> Result<(), AppError> {
    // `reopen`, not `open`: the real path stays pinned, so a symlink swapped in
    // since load is refused rather than followed.
    let Some(reopened) = slot.as_ref().map(JournalEditor::reopen) else {
        // Nothing bound, so there is no un-saved edit to discard and nothing new
        // to publish; the caller's own error stands.
        return Ok(());
    };
    match reopened {
        Ok(reopened) => {
            state.replace_journal(reopened.journal());
            *slot = Some(reopened);
            Ok(())
        }
        Err(error) => {
            *slot = None;
            Err(resync_failed(&error))
        }
    }
}

/// The `500` for DL-5's failure branch: the edit did not reach the file AND the
/// file could not be re-read afterwards, so the server can neither apply nor
/// re-sync. Says both halves plainly, because the dangerous reading of a bare
/// `409` here is "it saved after all".
fn resync_failed(error: &EditError) -> AppError {
    AppError::Internal(format!(
        "your change was NOT saved, and the journal file could not be re-read afterwards to \
         re-sync ({error}). The served data is the last state that was successfully read; \
         editing is disabled until the file is readable again and the journal is re-opened."
    ))
}

/// Lock the editor mutex, recovering from poisoning by re-reading the file.
///
/// SEC-11. A poisoned mutex means some earlier request panicked *while holding
/// the editor*, so the [`JournalEditor`] behind it may be half-mutated: the
/// surgical ops in [`apply_patch`] commit to the in-memory rope one at a time, so
/// a panic between two of them leaves a rope matching no file that ever existed.
/// Taking the inner value and carrying on — what this used to do — edits the
/// user's journal from that state.
///
/// Recovery is therefore the same one [`resync_from_disk`] already performs after
/// a failed save: drop the suspect editor and re-open from disk. The poison flag
/// is cleared only once the editor behind it is trustworthy again, and only while
/// still holding the guard, so no other thread can observe the un-recovered
/// state. If the re-open FAILS we unbind the editor rather than hand back a
/// half-mutated one, and the caller gets a 500 — never a silent edit against
/// corrupt state.
///
/// `pub(crate)`: `qb_journal_api`'s commit route locks the same editor mutex,
/// through the same recovery path, rather than growing a second one.
pub(crate) fn lock_editor(
    state: &AppState,
) -> Result<MutexGuard<'_, Option<JournalEditor>>, AppError> {
    let mutex = state.editor();
    let mut guard = match mutex.lock() {
        Ok(guard) => return Ok(guard),
        Err(poisoned) => poisoned.into_inner(),
    };
    let reopened = guard.as_ref().map(JournalEditor::reopen);
    match reopened {
        // No editor was bound, so there is nothing half-mutated to discard; the
        // caller's own `editing_disabled` 501 remains the right answer.
        None => {}
        Some(Ok(editor)) => {
            state.replace_journal(editor.journal());
            *guard = Some(editor);
        }
        Some(Err(_)) => {
            *guard = None;
            mutex.clear_poison();
            return Err(editor_poisoned());
        }
    }
    mutex.clear_poison();
    Ok(guard)
}

/// The `500` returned when a prior panic poisoned the editor and the file could
/// not be re-read to recover a trustworthy one (SEC-11).
fn editor_poisoned() -> AppError {
    AppError::Internal(
        "the editor was left in an indeterminate state by an earlier failure and the journal file \
         could not be re-read to recover; no edit was applied"
            .to_string(),
    )
}

/// The 0-based file-order position the new transaction will occupy after the
/// reparse — mirrors [`JournalEditor`]'s placement so we can fetch the added row
/// back out. `Append` lands at the end. `DateOrdered` lands right after its
/// predecessor (the latest transaction dated `<=` the new one, last such in file
/// order ⇒ `predecessor + 1`); with no predecessor it lands AT the earliest
/// transaction's position (inserted just before it); an empty journal lands at 0.
pub(crate) fn insertion_index(
    journal: &Journal,
    txn: &Transaction,
    position: InsertPosition,
) -> usize {
    let transactions = &journal.transactions;
    let len = transactions.len();
    match position {
        InsertPosition::Append => len,
        InsertPosition::DateOrdered => transactions
            .iter()
            .enumerate()
            .filter(|(_, existing)| existing.date.as_str() <= txn.date.as_str())
            .max_by(|(_, a), (_, b)| a.date.cmp(&b.date))
            .map_or_else(
                || {
                    transactions
                        .iter()
                        .enumerate()
                        .min_by(|(_, a), (_, b)| a.date.cmp(&b.date))
                        .map_or(len, |(earliest, _)| earliest)
                },
                |(predecessor, _)| predecessor + 1,
            ),
    }
}

// ===========================================================================
// Free-text caps
// ===========================================================================

// Byte caps on the transaction fields a client writes as text. Far above
// anything a person types or a bank exports, so a transaction read from the
// journal and echoed back by the edit popup always fits; small enough that a
// hostile body cannot turn one header into megabytes of journal. The account
// cap is the one the budget rules' posting lines already use.

// ===========================================================================
// Build a `core::Transaction` from the request (with inferred styles)
// ===========================================================================

// ===========================================================================
// Amount-style inference
// ===========================================================================

// ===========================================================================
// core -> native response mapping
// ===========================================================================

fn native_transaction(txn: &Transaction) -> NativeTransaction {
    NativeTransaction {
        index: txn.index.0,
        date: txn.date.clone(),
        date2: txn.date2.clone(),
        status: status_str(txn.status),
        code: txn.code.clone(),
        description: txn.description.clone(),
        postings: txn.postings.iter().map(native_posting).collect(),
    }
}

fn native_posting(posting: &Posting) -> NativePosting {
    NativePosting {
        account: posting.account.0.clone(),
        amounts: posting.amounts.iter().map(native_amount).collect(),
        status: status_str(posting.status),
        ptype: ptype_str(posting.ptype),
        balance_assertion: posting.balance_assertion.as_ref().map(|assertion| {
            NativeBalanceAssertion {
                amount: native_amount(&assertion.amount),
                inclusive: assertion.inclusive,
                total: assertion.total,
            }
        }),
    }
}

fn native_amount(amount: &Amount) -> NativeAmount {
    NativeAmount {
        commodity: amount.commodity.0.clone(),
        quantity: amount.quantity.into(),
        cost: amount.cost.as_ref().map(|cost| {
            Box::new(NativeCost {
                kind: costkind_str(cost.kind),
                amount: native_amount(&cost.amount),
            })
        }),
    }
}

/// The wire spelling of a clearing status.
///
/// Delegated to the engine so that the import screen's `idMatches` and this
/// screen's transaction rows cannot come to spell `pending` two ways.
fn status_str(status: Status) -> &'static str {
    ledgeline_core::reimport::status_word(status)
}

fn ptype_str(ptype: PostingType) -> &'static str {
    match ptype {
        PostingType::Regular => "regular",
        PostingType::Virtual => "virtual",
        PostingType::BalancedVirtual => "balancedVirtual",
    }
}

fn costkind_str(kind: CostKind) -> &'static str {
    match kind {
        CostKind::Unit => "unit",
        CostKind::Total => "total",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ledgeline_core::Dec;
    use ledgeline_core::model::{AccountName, AmountStyle, Commodity, CommoditySide, SourcePos};
    use std::panic::AssertUnwindSafe;

    const ONE_TXN: &str = "\
2024-01-01 * A
    expenses:a  $1.00
    assets:bank
";

    /// Panic while holding the editor guard, exactly as a mid-edit panic would.
    fn poison_editor(state: &AppState) {
        let result = std::panic::catch_unwind(AssertUnwindSafe(|| {
            let _guard = state.editor().lock().expect("not yet poisoned");
            panic!("simulated mid-edit panic");
        }));
        assert!(result.is_err(), "the closure must have panicked");
        assert!(state.editor().is_poisoned(), "the mutex must be poisoned");
    }

    /// SEC-11: after a panic left the mutex poisoned, `lock_editor` must NOT hand
    /// back the possibly half-mutated editor. It re-opens from disk — so the
    /// editor is once again a faithful view of the file — and clears the poison
    /// so later requests take the normal path.
    #[test]
    fn poisoned_editor_is_recovered_by_reopening_from_disk() {
        let dir = std::env::temp_dir().join("ledgeline-poison-tests");
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join(format!("poison-{}.journal", std::process::id()));
        std::fs::write(&path, ONE_TXN).expect("write journal");

        let state = AppState::from_journal_path(&path).expect("editor opens");
        poison_editor(&state);

        // Recovery succeeds, yields a usable editor, and clears the poison.
        let guard = lock_editor(&state).expect("poisoned lock must recover");
        assert!(guard.is_some(), "an editor must still be bound");
        assert_eq!(guard.as_ref().unwrap().journal().transactions.len(), 1);
        drop(guard);
        assert!(
            !state.editor().is_poisoned(),
            "the poison flag must be cleared once the editor is trustworthy again"
        );

        // The normal (unpoisoned) path still works afterwards.
        assert!(lock_editor(&state).is_ok());
        let _ = std::fs::remove_file(&path);
    }

    /// SEC-11, the failure branch: if the file cannot be re-read there is no
    /// trustworthy editor to hand back, so the request must fail with a 500 and
    /// the editor must be UNBOUND rather than left half-mutated.
    #[test]
    fn poisoned_editor_that_cannot_reopen_is_unbound_and_errors() {
        let dir = std::env::temp_dir().join("ledgeline-poison-tests");
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join(format!("poison-gone-{}.journal", std::process::id()));
        std::fs::write(&path, ONE_TXN).expect("write journal");

        let state = AppState::from_journal_path(&path).expect("editor opens");
        poison_editor(&state);
        // The file disappears before recovery can re-read it.
        std::fs::remove_file(&path).expect("remove journal");

        match lock_editor(&state) {
            Ok(_) => panic!("recovery must fail once the journal file is gone"),
            Err(error) => assert_eq!(error.status(), StatusCode::INTERNAL_SERVER_ERROR),
        }

        // The suspect editor was dropped rather than served.
        let guard = lock_editor(&state).expect("no longer poisoned");
        assert!(
            guard.is_none(),
            "the un-recoverable editor must have been unbound, not kept"
        );
    }

    // -----------------------------------------------------------------------
    // add_transactions: naming which one failed
    // -----------------------------------------------------------------------

    fn dollar_style() -> AmountStyle {
        AmountStyle {
            side: CommoditySide::Left,
            spaced: false,
            decimal_mark: Some('.'),
            digit_groups: None,
            precision: 2,
        }
    }

    fn dollars(mantissa: i128, places: u32) -> Amount {
        Amount {
            commodity_as_written: None,
            commodity: Commodity("$".into()),
            quantity: Dec::new(mantissa, places),
            style: dollar_style(),
            cost: None,
            lot: None,
        }
    }

    fn leg(account: &str, amount: Option<Amount>) -> Posting {
        Posting {
            account_as_written: None,
            status: Status::Unmarked,
            ptype: PostingType::Regular,
            account: AccountName(account.into()),
            amounts: amount.into_iter().collect(),
            balance_assertion: None,
            date: None,
            date2: None,
            comment: String::new(),
            tags: vec![],
            generated: None,
            elided: false,
            lot: None,
            lot_marks: ledgeline_core::model::LotMarks::default(),
        }
    }

    fn cash_txn(date: &str, description: &str, postings: Vec<Posting>) -> Transaction {
        Transaction {
            account_prefix: None,
            index: Tindex(1),
            date: date.into(),
            date2: None,
            status: Status::Unmarked,
            code: String::new(),
            description: description.into(),
            comment: String::new(),
            preceding_comment: String::new(),
            tags: vec![],
            postings,
            source_span: (
                SourcePos { line: 1, column: 1 },
                SourcePos { line: 1, column: 1 },
            ),
            source_file: std::path::PathBuf::new(),
        }
    }

    /// A batch's second transaction is deliberately unbalanced (two real,
    /// disagreeing amounts and no elided leg to absorb the difference) — a
    /// controlled, immediate `EditError::Unbalanced` that needs no formatting
    /// or reparse to trigger, so the test proves the LABELING wiring rather
    /// than any particular `EditError` variant's own trigger condition.
    #[test]
    fn add_transactions_names_which_one_failed_and_writes_nothing() {
        let dir = std::env::temp_dir().join("ledgeline-add-transactions-tests");
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join(format!("labels-{}.journal", std::process::id()));
        std::fs::write(&path, ONE_TXN).expect("write journal");
        let before = std::fs::read_to_string(&path).expect("journal readable");

        let state = AppState::from_journal_path(&path).expect("editor opens");

        let good = cash_txn(
            "2024-02-01",
            "Good",
            vec![
                leg("expenses:a", Some(dollars(500, 2))),
                leg("assets:bank", None),
            ],
        );
        let bad = cash_txn(
            "2024-02-02",
            "Bad",
            vec![
                leg("expenses:b", Some(dollars(500, 2))),
                leg("assets:bank", Some(dollars(-100, 2))),
            ],
        );
        let labels = vec![
            "QB-100 — 2024-02-01 Good".to_string(),
            "QB-200 — 2024-02-02 Bad".to_string(),
        ];

        let error = write_import(&state, false, &[], InsertPosition::Append, &mut |_, _| {
            Ok(ImportWrite {
                additions: vec![good.clone(), bad.clone()],
                labels: labels.clone(),
                ..ImportWrite::default()
            })
        })
        .err()
        .expect("the second transaction does not balance");
        let message = error.to_string();
        assert!(
            message.contains("QB-200"),
            "names the transaction that actually failed: {message}"
        );
        assert!(
            !message.contains("QB-100"),
            "does not name the one that was fine: {message}"
        );
        assert!(
            message.contains("2 of 2"),
            "names its position too: {message}"
        );

        assert_eq!(
            std::fs::read_to_string(&path).expect("journal still readable"),
            before,
            "a partial failure writes nothing at all, not even the transaction that was fine"
        );

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn add_transactions_falls_back_to_a_position_when_no_label_was_given() {
        let dir = std::env::temp_dir().join("ledgeline-add-transactions-tests");
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join(format!("no-labels-{}.journal", std::process::id()));
        std::fs::write(&path, ONE_TXN).expect("write journal");

        let state = AppState::from_journal_path(&path).expect("editor opens");
        let bad = cash_txn(
            "2024-02-02",
            "Bad",
            vec![
                leg("expenses:b", Some(dollars(500, 2))),
                leg("assets:bank", Some(dollars(-100, 2))),
            ],
        );

        let error = write_import(&state, false, &[], InsertPosition::Append, &mut |_, _| {
            Ok(ImportWrite {
                additions: vec![bad.clone()],
                ..ImportWrite::default()
            })
        })
        .err()
        .expect("unbalanced");
        assert!(
            error.to_string().contains('#'),
            "falls back to a plain position rather than panicking on a short labels slice: {error}"
        );

        let _ = std::fs::remove_file(&path);
    }
}
