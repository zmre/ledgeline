//! Lot tracking's own routes.
//!
//! - `GET /api/lots/status`: whether the open book uses lots, which
//!   commodities a `lots:` tag tracks (and by which method), and — for a book
//!   that uses lots — whether the configured hledger reads them as Ledgeline
//!   does. hledger 1.x tracks no lots, so its reports on such a book differ
//!   (Ledgeline warns and keeps working). The SPA shows the one-time
//!   lots notice and the 1.x warning from it.
//! - `POST /api/lots/track`: the "track lots" action, which writes the
//!   `lots:` tag on a commodity's `commodity` directive (or removes it)
//!   through the bound editor ([`JournalEditor::set_commodity_lots`]).
//!
//! [`JournalEditor::set_commodity_lots`]: ledgeline_core::JournalEditor::set_commodity_lots

use axum::Json;
use axum::extract::State;
use axum::extract::rejection::JsonRejection;
use axum::response::Response;
use ledgeline_core::model::Commodity;
use serde::{Deserialize, Serialize};

use crate::AppState;
use crate::edit_api::{bound, json_body, lock_editor, redacted, resync_from_disk, save_change};
use crate::error::AppError;
use crate::prefs;
use crate::reports_api::compute;
use crate::security::no_store_json as no_store;
use crate::undo_api::Undoable;

/// One commodity a `lots:` tag tracks.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireTracked {
    commodity: String,
    /// The reduction method, as hledger spells it (`FIFO` for an empty tag).
    method: &'static str,
}

/// The configured hledger, as far as lots are concerned.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireLotsHledger {
    /// `MAJOR.MINOR`, as `--version` prints it.
    version: String,
    /// hledger 2 or later: it reads lots as Ledgeline does. 1.x does not.
    reads_lots: bool,
}

/// `GET /api/lots/status`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireLotsStatus {
    /// The book uses lots: a `lots:` tag or a lot annotation (`{…}`).
    uses_lots: bool,
    /// Commodities a `lots:` tag tracks, in declaration order.
    tracked: Vec<WireTracked>,
    /// The configured hledger, probed only for a book that uses lots; absent
    /// otherwise, and when none can be run.
    #[serde(skip_serializing_if = "Option::is_none")]
    hledger: Option<WireLotsHledger>,
    /// The book can be edited (the track action is offered).
    editable: bool,
    /// The reduction methods a `lots:` tag may name.
    methods: &'static [&'static str],
}

/// `GET /api/lots/status` (module docs).
pub(crate) async fn status(State(state): State<AppState>) -> Result<Response, AppError> {
    let snapshot = state.snapshot();
    let editable = state.editing_enabled();
    let Json(body) = compute(move || {
        let uses_lots = ledgeline_core::lots::uses_lots(&snapshot.raw);
        let tracked = ledgeline_core::lots::tracked_commodities(&snapshot.raw)
            .into_iter()
            .map(|(commodity, method)| WireTracked {
                commodity: commodity.0,
                method,
            })
            .collect();
        // Resolving hledger spawns it: only a book with lots asks.
        let hledger = uses_lots
            .then(|| crate::hledger::resolve(&prefs::load(state.app_dirs()), state.app_dirs()).ok())
            .flatten()
            .map(|hledger| WireLotsHledger {
                version: hledger.version().to_string(),
                reads_lots: hledger.version().major >= 2,
            });
        Ok(WireLotsStatus {
            uses_lots,
            tracked,
            hledger,
            editable,
            methods: &ledgeline_core::lots::METHODS,
        })
    })
    .await?;
    Ok(no_store(body))
}

/// `POST /api/lots/track`: `{commodity, method}`; a `null` method stops
/// tracking (removes the tag).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TrackRequest {
    commodity: String,
    #[serde(default)]
    method: Option<String>,
}

/// The answer: whether the file changed, and the method now in force.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TrackResponse {
    changed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    method: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    undo: Option<Undoable>,
}

/// `POST /api/lots/track` (module docs).
pub(crate) async fn track(
    State(state): State<AppState>,
    payload: Result<Json<TrackRequest>, JsonRejection>,
) -> Result<Json<TrackResponse>, AppError> {
    let request = json_body(payload)?;
    let commodity = request.commodity.trim();
    if commodity.is_empty() || commodity.chars().any(char::is_control) || commodity.len() > 128 {
        return Err(AppError::BadRequest(
            "a commodity is one line of at most 128 bytes".to_string(),
        ));
    }
    let commodity = Commodity(commodity.to_string());
    let response = redacted(
        &state,
        track_locked(&state, &commodity, request.method.as_deref()),
    )?;
    Ok(Json(response))
}

fn track_locked(
    state: &AppState,
    commodity: &Commodity,
    method: Option<&str>,
) -> Result<TrackResponse, AppError> {
    let mut guard = lock_editor(state)?;
    let editor = bound(&mut guard)?;
    let changed = match editor.set_commodity_lots(commodity, method) {
        Ok(changed) => changed,
        Err(error) => {
            resync_from_disk(state, &mut guard)?;
            return Err(error.into());
        }
    };
    let undo = if changed {
        let what = match method {
            Some(_) => format!("Lots tracked for {}", commodity.0),
            None => format!("Lots no longer tracked for {}", commodity.0),
        };
        save_change(state, &mut guard, what)?
    } else {
        None
    };
    let editor = bound(&mut guard)?;
    let method = ledgeline_core::lots::tracked_commodities(editor.journal())
        .into_iter()
        .find(|(tracked, _)| tracked == commodity)
        .map(|(_, method)| method);
    Ok(TrackResponse {
        changed,
        method,
        undo,
    })
}
