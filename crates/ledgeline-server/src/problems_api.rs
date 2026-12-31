//! The two writes behind the Problems drawer's "hide this" controls. Reading
//! the list is `GET /api/diagnostics` ([`crate::journal_api::diagnostics`]);
//! what hides a finding is [`ledgeline_core::view::suppress`].
//!
//! | Route | Does |
//! |---|---|
//! | `POST /api/diagnostics/ignore` | add a rule (or `ignore`) to a transaction's `problems:` tag |
//! | `POST /api/books/ignore-problems-through` | set or clear `[books] ignore-problems-through` |

use crate::edit_api::{bound, json_body, lock_editor, redacted, save_change};
use crate::error::AppError;
use crate::reports_api::compute;
use crate::undo_api::{Undoable, named};
use crate::{AppState, generation_of};
use axum::Json;
use axum::extract::State;
use axum::extract::rejection::JsonRejection;
use ledgeline_core::accrual::is_iso_date;
use ledgeline_core::accrual::ops::Books;
use ledgeline_core::edit::EditOp;
use ledgeline_core::model::Tindex;
use ledgeline_core::projections::is_generated;
use ledgeline_core::view::suppress::{Ignored, PROBLEMS_TAG, is_rule_id};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// `{tindex, rule, generation}`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct IgnoreIn {
    /// The transaction, by its 1-based index.
    tindex: u32,
    /// The rule to hide, or `null` for every rule (`problems: ignore`).
    #[serde(default)]
    rule: Option<String>,
    /// The generation the client listed the finding from.
    generation: String,
}

/// `{generation, value}`: the new snapshot's generation and the tag's value
/// as written (unchanged when it already hid the rule).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct IgnoreBody {
    generation: String,
    value: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    undo: Option<Undoable>,
}

/// `POST /api/diagnostics/ignore` — hide `rule` (or, for `null`, every rule)
/// on one transaction by merging it into the header's `problems:` tag: the
/// rules already named stay, and a tag that already hides it is left alone.
/// The merge happens here, under the editor lock, against the text on disk,
/// so two quick clicks can't drop each other's rule.
///
/// - `200` `{generation, value}`.
/// - `409` when the journal moved since `generation` (the finding the client
///   saw may be gone or moved).
/// - `404` for no such transaction; `400` for a malformed rule id or a
///   forecast transaction (re-made from its rule on every read, so it has no
///   header to tag); `501` when editing is disabled.
pub(crate) async fn ignore(
    State(state): State<AppState>,
    payload: Result<Json<IgnoreIn>, JsonRejection>,
) -> Result<Json<IgnoreBody>, AppError> {
    let request = json_body(payload)?;
    if let Some(rule) = &request.rule
        && !is_rule_id(rule)
    {
        return Err(AppError::BadRequest(format!(
            "{rule:?} is not a rule id (lowercase letters, digits and hyphens)"
        )));
    }
    redacted(&state, ignore_locked(&state, &request)).map(Json)
}

fn ignore_locked(state: &AppState, request: &IgnoreIn) -> Result<IgnoreBody, AppError> {
    let mut guard = lock_editor(state)?;
    let editor = bound(&mut guard)?;
    if request.generation != generation_of(&state.snapshot().etag) {
        return Err(AppError::Conflict(
            "the journal changed since the problems were listed; refresh and try again".to_string(),
        ));
    }
    let index = Tindex(request.tindex);
    let txn = editor
        .journal()
        .transactions
        .iter()
        .find(|txn| txn.index == index)
        .ok_or_else(|| AppError::NotFound(format!("no transaction with index {}", index.0)))?;
    if is_generated(txn) {
        return Err(AppError::BadRequest(
            "a forecast transaction is re-made from its rule; hide its problems on the rule's \
             own entries instead"
                .to_string(),
        ));
    }
    let what = named("Problems hidden on", txn);
    let current = Ignored::of_tags(&txn.tags);
    let occurrences = txn
        .tags
        .iter()
        .filter(|(name, _)| name == PROBLEMS_TAG)
        .count();
    let Some(value) = Ignored::adding(current.as_ref(), request.rule.as_deref()) else {
        // Already hidden: nothing to write.
        let value = txn
            .tags
            .iter()
            .find(|(name, _)| name == PROBLEMS_TAG)
            .map(|(_, value)| value.trim().to_string())
            .unwrap_or_default();
        return Ok(IgnoreBody {
            generation: generation_of(&state.snapshot().etag).to_string(),
            value,
            undo: None,
        });
    };
    let set = EditOp::SetTxnTag {
        name: PROBLEMS_TAG.to_string(),
        value: Some(value.clone()),
    };
    // Several `problems:` tags merge on read; written back, they become one.
    let ops = if occurrences > 1 {
        vec![
            EditOp::SetTxnTag {
                name: PROBLEMS_TAG.to_string(),
                value: None,
            },
            set,
        ]
    } else {
        vec![set]
    };
    let fingerprint = editor
        .transaction_fingerprints(&[index])
        .into_iter()
        .next()
        .flatten()
        .ok_or_else(|| AppError::NotFound(format!("no transaction with index {}", index.0)))?;
    editor
        .apply_batch(&[(index, fingerprint, ops)])
        .map_err(|error| match error {
            ledgeline_core::edit::EditError::BulkTransaction { source, .. } => {
                AppError::from(*source)
            }
            other => AppError::from(other),
        })?;
    let undo = save_change(state, &mut guard, what)?;
    Ok(IgnoreBody {
        generation: generation_of(&state.snapshot().etag).to_string(),
        value,
        undo,
    })
}

/// `{date}`: `YYYY-MM-DD`, or `null` to clear the cutoff.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ThroughIn {
    date: Option<String>,
}

/// `{generation, through}`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ThroughBody {
    generation: String,
    through: Option<String>,
}

/// `POST /api/books/ignore-problems-through` — set or clear the Problems
/// cutoff, `[books] ignore-problems-through` in `ledgeline.toml` (creating
/// the file, as the user asked for it). Independent of `closed-through`.
///
/// `200` `{generation, through}`; `400` for a date that isn't one; `409` when
/// there is no backing file or `ledgeline.toml` can't be written safely.
pub(crate) async fn ignore_through(
    State(state): State<AppState>,
    payload: Result<Json<ThroughIn>, JsonRejection>,
) -> Result<Json<ThroughBody>, AppError> {
    let request = json_body(payload)?;
    if let Some(date) = &request.date
        && !is_iso_date(date)
    {
        return Err(AppError::BadRequest(format!(
            "`{date}` is not a date (YYYY-MM-DD)"
        )));
    }
    let task_state = state.clone();
    compute(move || {
        let state = task_state;
        let location = state
            .snapshot()
            .storage()
            .ok_or_else(|| AppError::Conflict("this journal has no backing file".to_string()))?;
        Books::open_in(Arc::clone(location.vault()), location.main().clone())
            .set_ignore_problems_through(request.date.as_deref())
            .map_err(|error| AppError::Conflict(error.to_string()))?;
        state.republish();
        let snapshot = state.snapshot();
        Ok(ThroughBody {
            generation: generation_of(&snapshot.etag).to_string(),
            through: snapshot
                .view
                .accrual(&snapshot.journal)
                .config
                .ignore_problems_through
                .clone(),
        })
    })
    .await
}
