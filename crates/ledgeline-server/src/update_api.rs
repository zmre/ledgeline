//! The opt-in update check (plan 53), bound to Ledgeline's state: the
//! shell's [`UpdateChecker`] held in [`AppState`], the preferences read per
//! call, and three routes.
//!
//! - `GET /api/app` — `{version, updateCheck: "available" | "unavailable"}`,
//!   the SPA's capability (U6).
//! - `GET /api/update` — the last check's status; never touches the network.
//! - `POST /api/update/check` `{"manual": bool}` — run one check now. `409`
//!   unless the install checks at all and `checkForUpdates` is `on` or the
//!   user asked (`manual`, Settings › Check now, U2).
//!
//! The startup check ([`run_update_check`]) is spawned by the desktop app and
//! `--server`, never on iOS, and does nothing unless the pref is `on`.

use axum::Json;
use axum::extract::State;
use axum::extract::rejection::JsonRejection;
use axum::response::Response;
use ledgeline_shell::update_check::{CheckRequest, UpdatePrefs};
use serde::Serialize;

use crate::AppState;
use crate::edit_api::json_body;
use crate::error::AppError;
use crate::reports_api::compute;
use crate::security::no_store_json;
use crate::ui_prefs;

/// The update preferences effective now. Reads `ui-prefs.toml` (the ledger's
/// file never sets these keys), so it runs off the async workers.
async fn prefs(state: &AppState) -> Result<UpdatePrefs, AppError> {
    let state = state.clone();
    let Json(prefs) = compute(move || {
        let wire = ui_prefs::current(&state);
        Ok(UpdatePrefs::from_prefs(
            wire.prefs(),
            state.ui_prefs().is_browser(),
        ))
    })
    .await?;
    Ok(prefs)
}

/// The `GET /api/app` body.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AppInfo {
    version: &'static str,
    update_check: &'static str,
}

/// `GET /api/app` — this build's version, and whether it can check for
/// updates (not nix, iOS, the env switch or browser-kept preferences).
pub(crate) async fn app(State(state): State<AppState>) -> Response {
    let available = state.update().is_available() && !state.ui_prefs().is_browser();
    no_store_json(AppInfo {
        version: env!("CARGO_PKG_VERSION"),
        update_check: if available {
            "available"
        } else {
            "unavailable"
        },
    })
}

/// `GET /api/update` — the last check's status against today's prefs.
pub(crate) async fn status(State(state): State<AppState>) -> Result<Response, AppError> {
    let prefs = prefs(&state).await?;
    Ok(no_store_json(state.update().status(&prefs)))
}

/// `POST /api/update/check` — one check now; answers the status after it (a
/// failed fetch is `state: "failed"`, not an error). `400` for a bad body;
/// `409` when the install doesn't check or the pref isn't `on` and the body
/// isn't `manual`.
pub(crate) async fn check(
    State(state): State<AppState>,
    payload: Result<Json<CheckRequest>, JsonRejection>,
) -> Result<Response, AppError> {
    let request = json_body(payload)?;
    let prefs = prefs(&state).await?;
    let status = state
        .update()
        .check(&prefs, request.manual)
        .await
        .map_err(|refused| AppError::Conflict(refused.to_string()))?;
    Ok(no_store_json(status))
}

/// The startup check (U7): one request if the pref is `on`, else nothing.
/// A failure is only logged; the SPA reads the outcome from `GET /api/update`.
pub async fn run_update_check(state: AppState) {
    let Ok(prefs) = prefs(&state).await else {
        return;
    };
    if let Ok(status) = state.update().check(&prefs, false).await
        && let Some(error) = status.error
    {
        eprintln!("ledgeline: the update check failed: {error}");
    }
}
