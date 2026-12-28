//! The opt-in check for a newer release: the shell's [`UpdateChecker`] held
//! in [`AppState`], with the answer Ledgeline and the Invoicer share in
//! `ui-prefs.toml` ([`ledgeline_shell::update_check`]).
//!
//! | Route | Answers |
//! | --- | --- |
//! | `GET /api/update` | the last check's status; never touches the network |
//! | `POST /api/update/check` | `{manual}`: one check now, then its status |
//!
//! The check is `409` when this install never checks, or when
//! `checkForUpdates` isn't `on` and the body isn't `manual` (Settings' Check
//! now). A failed fetch is a status, not an error.
//!
//! Only the desktop's boot and `--server` give the state a checker that can
//! ask GitHub; in the iOS app these answer `unavailable`.

use axum::extract::State;
use axum::extract::rejection::JsonRejection;
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use ledgeline_shell::security::no_store_json;
#[cfg(doc)]
use ledgeline_shell::update_check::UpdateChecker;
use ledgeline_shell::update_check::{CheckRequest, UpdatePrefs};

use super::api::{ApiError, ApiResult, blocking, body};
use super::{AppState, prefs};

/// The routes (merged into the token routes).
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/update", get(status))
        .route("/api/update/check", post(check))
}

/// The update preferences effective now, read off the async workers. The
/// folder's `ledgeline.toml` never sets them.
async fn update_prefs(state: &AppState) -> Result<UpdatePrefs, ApiError> {
    let state = state.clone();
    blocking(move || {
        Ok(UpdatePrefs::from_prefs(
            prefs::current(&state).prefs(),
            state.ui_prefs().is_browser(),
        ))
    })
    .await
}

async fn status(State(state): State<AppState>) -> ApiResult {
    let prefs = update_prefs(&state).await?;
    Ok(no_store_json(state.update().status(&prefs)))
}

async fn check(
    State(state): State<AppState>,
    payload: Result<Json<CheckRequest>, JsonRejection>,
) -> ApiResult {
    let request = body(payload)?;
    let prefs = update_prefs(&state).await?;
    let status = state
        .update()
        .check(&prefs, request.manual)
        .await
        .map_err(|refused| ApiError::status(StatusCode::CONFLICT, refused.to_string()))?;
    Ok(no_store_json(status))
}

/// The startup check: one request when `checkForUpdates` is `on` and this
/// install checks at all, else nothing. A failure is only logged.
#[cfg(any(feature = "server", test))]
pub(crate) async fn run_at_startup(state: AppState) {
    let Ok(prefs) = update_prefs(&state).await else {
        return;
    };
    if let Ok(status) = state.update().check(&prefs, false).await
        && let Some(error) = status.error
    {
        eprintln!(
            "{}: the update check failed: {error}",
            super::APP.log_prefix
        );
    }
}
