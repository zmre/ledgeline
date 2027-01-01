//! The external editor: "Edit markdown" (`E`) opens the report in the
//! user's own editor instead of the source view, when Settings turns it on.
//! The launch rules are the shell's ([`ledgeline_shell::external_editor`]).
//!
//! | Route | Answers |
//! | --- | --- |
//! | `GET /api/external-editor` | `{supported, enabled, available, program, problem}` |
//! | `POST /api/external-editor/open` | `{path, block?}`: the report, at the block's opening fence (else line 1) |
//!
//! The report is resolved as `GET /api/editor/report` resolves it: a
//! markdown path inside the open folder. The open answers `{file, line}`
//! once the editor has started; `409` when it isn't available, `404` for a
//! report the folder doesn't have, `500` when the program won't start.

use axum::extract::State;
use axum::extract::rejection::JsonRejection;
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use ledgeline_shell::external_editor::{self, EditorPrefs, Environment, OpenError};
use ledgeline_shell::locked_books::BooksHost as _;
use ledgeline_shell::security::no_store_json;
use reporter_core::Report;
use reporter_core::edit::store;
use serde::Deserialize;
use serde_json::json;

use super::api::{ApiError, ApiResult, blocking, body, open_folder};
use super::{AppState, blocks, prefs};

/// The routes (merged into the token routes).
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/external-editor", get(status))
        .route("/api/external-editor/open", post(open))
}

/// The editor preferences effective now and whether the session keeps them
/// in the browser. Reads `ui-prefs.toml`, so it runs off the async workers.
fn editor_prefs(state: &AppState) -> (EditorPrefs, bool) {
    let wire = prefs::current(state);
    (
        EditorPrefs::from_prefs(wire.prefs()),
        state.ui_prefs().is_browser(),
    )
}

async fn status(State(state): State<AppState>) -> ApiResult {
    blocking(move || {
        let (prefs, in_browser) = editor_prefs(&state);
        Ok(no_store_json(external_editor::status(
            &prefs,
            in_browser,
            &Environment::current(),
        )))
    })
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OpenBody {
    path: String,
    #[serde(default)]
    block: Option<String>,
}

/// Not available is the client's `409`; a program that won't start, ours.
fn open_error(error: OpenError) -> ApiError {
    match error {
        OpenError::Unavailable(message) => ApiError::status(StatusCode::CONFLICT, message),
        error @ OpenError::Spawn { .. } => ApiError::internal(error.to_string()),
    }
}

async fn open(
    State(state): State<AppState>,
    payload: Result<Json<OpenBody>, JsonRejection>,
) -> ApiResult {
    let OpenBody { path, block } = body(payload)?;
    let path = blocks::report_path(&path)?;
    blocking(move || {
        let (prefs, in_browser) = editor_prefs(&state);
        let launcher = external_editor::launcher(&prefs, in_browser, &Environment::current())
            .map_err(open_error)?;
        let folder = open_folder(&state)?;
        let missing = || ApiError::status(StatusCode::NOT_FOUND, format!("no report {path}"));
        let opened = store::open(folder.report_root(), &path).map_err(|_| missing())?;
        let file = folder
            .report_root()
            .vault()
            .local_path(&path)
            .ok_or_else(missing)?;
        // A block that is no longer in the text (edited since the page read
        // it) opens at the top rather than refusing.
        let line = block
            .and_then(|id| {
                Report::parse(&opened.text)
                    .blocks
                    .into_iter()
                    .find(|b| b.id == id)
                    .map(|b| b.line)
            })
            .and_then(|line| u32::try_from(line).ok())
            .unwrap_or(1)
            .max(1);
        launcher
            .outside_the_books(state.protected().holds(&file))
            .launch(&file, line)
            .map_err(open_error)?;
        Ok(no_store_json(
            json!({"file": path.to_string(), "line": line}),
        ))
    })
    .await
}
