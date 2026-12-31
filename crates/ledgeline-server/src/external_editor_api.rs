//! The external editor, bound to Ledgeline's state: `E` opens the selected
//! entry's file in the user's own editor. The launch rules are the shell's
//! ([`ledgeline_shell::external_editor`]); this module only resolves what to
//! open.
//!
//! - `GET /api/external-editor` — [`EditorStatus`]: whether this copy can
//!   launch programs, whether the pref is on, the program found.
//! - `POST /api/external-editor/open` — exactly one of
//!   `{"transaction": <tindex>}` (that transaction's file and first line),
//!   `{"journalId": "<id>", "line": <n>}` (a file the journal reads; line 1
//!   when absent) or `{"projection": "<id>"}` (a scenario file, line 1).
//!   `200 {"file", "line"}` once the editor has started, `file` relative to
//!   the journal's directory for a message.
//!
//! The client never sends a path: every target is resolved against the files
//! the served snapshot already reads (or the scenario scan), so a request can
//! only ever open a book's own file.
//!
//! Unlike the rest of Ledgeline's API, the errors here are JSON
//! `{"error": "…"}`: the routes are shared with Ledgeline Invoicer and
//! Reporter, whose error bodies are JSON, and the one client
//! (`packages/ui/src/externalEditor/externalEditor.ts`) reads that shape.

use std::path::{Path, PathBuf};

use axum::Json;
use axum::extract::State;
use axum::extract::rejection::JsonRejection;
use axum::response::{IntoResponse, Response};
use ledgeline_core::model::Tindex;
use ledgeline_shell::external_editor::{self, EditorPrefs, EditorStatus, Environment, OpenError};
use serde::{Deserialize, Serialize};

use crate::AppState;
use crate::edit_api::json_body;
use crate::error::AppError;
use crate::reports_api::compute;
use crate::security::no_store_json;
use crate::ui_prefs;

/// What a failure needs to say it: needed by every `local_path` refusal.
const NEEDED_BY: &str = "opening a file in an external editor";

/// An [`AppError`] answered as `{"error": "…"}` with the same status.
pub(crate) struct EditorError(AppError);

impl From<AppError> for EditorError {
    fn from(error: AppError) -> Self {
        Self(error)
    }
}

impl IntoResponse for EditorError {
    fn into_response(self) -> Response {
        let status = self.0.status();
        let message = self.0.to_string();
        let internal = matches!(self.0, AppError::Internal(_));
        let mut response = no_store_json(serde_json::json!({ "error": message }));
        *response.status_mut() = status;
        if internal {
            // As `AppError` does: the shell's logging layer logs a 500's
            // sentence with the request it answered.
            response
                .extensions_mut()
                .insert(ledgeline_shell::logging::ErrorMessage(message));
        }
        response
    }
}

/// The `POST /api/external-editor/open` body: exactly one target.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct OpenRequest {
    transaction: Option<u32>,
    journal_id: Option<String>,
    line: Option<u32>,
    projection: Option<String>,
}

/// What the request names, once its shape is checked.
enum Target {
    Transaction(u32),
    Journal { id: String, line: u32 },
    Projection(String),
}

impl OpenRequest {
    fn target(self) -> Result<Target, AppError> {
        let refuse = |why: &str| Err(AppError::BadRequest(why.to_string()));
        match (self.transaction, self.journal_id, self.projection) {
            (Some(index), None, None) if self.line.is_none() => Ok(Target::Transaction(index)),
            (None, Some(id), None) => match self.line {
                Some(0) => refuse("line must be 1 or more"),
                line => Ok(Target::Journal {
                    id,
                    line: line.unwrap_or(1),
                }),
            },
            (None, None, Some(id)) if self.line.is_none() => Ok(Target::Projection(id)),
            _ => refuse(
                "name exactly one of transaction, journalId (with an optional line) or projection",
            ),
        }
    }
}

/// The `200` body: what was opened.
#[derive(Debug, Serialize)]
struct Opened {
    file: String,
    line: u32,
}

/// The editor preferences effective now and whether the session keeps them
/// in the browser. Reads `ui-prefs.toml` (the ledger's file never sets these
/// keys), so it runs off the async workers.
fn prefs(state: &AppState) -> (EditorPrefs, bool) {
    let wire = ui_prefs::current(state);
    (
        EditorPrefs::from_prefs(wire.prefs()),
        state.ui_prefs().is_browser(),
    )
}

/// `GET /api/external-editor`.
pub(crate) async fn status(State(state): State<AppState>) -> Result<Response, EditorError> {
    let Json(status) = compute(move || {
        let (prefs, in_browser) = prefs(&state);
        Ok::<EditorStatus, AppError>(external_editor::status(
            &prefs,
            in_browser,
            &Environment::current(),
        ))
    })
    .await?;
    Ok(no_store_json(status))
}

/// `POST /api/external-editor/open`. `400` for a bad body, `404` for a target
/// the books don't have, `409` when the editor isn't available, `500` when
/// it won't start.
pub(crate) async fn open(
    State(state): State<AppState>,
    payload: Result<Json<OpenRequest>, JsonRejection>,
) -> Result<Response, EditorError> {
    let target = json_body(payload)?.target()?;
    let Json(opened) = compute(move || open_blocking(&state, target)).await?;
    Ok(no_store_json(opened))
}

fn open_blocking(state: &AppState, target: Target) -> Result<Opened, AppError> {
    let (prefs, in_browser) = prefs(state);
    let launcher = external_editor::launcher(&prefs, in_browser, &Environment::current())
        .map_err(open_error)?;
    let (file, root, line) = resolve(state, target)?;
    launcher
        .outside_the_books(state.protected_books().holds(&file))
        .launch(&file, line)
        .map_err(open_error)?;
    Ok(Opened {
        file: relative_to(&file, root.as_deref()),
        line,
    })
}

/// Not available is the client's `409`; a program that won't start, ours.
fn open_error(error: OpenError) -> AppError {
    match error {
        OpenError::Unavailable(message) => AppError::Conflict(message),
        error @ OpenError::Spawn { .. } => AppError::Internal(error.to_string()),
    }
}

/// The local file a target names, the journal directory's local path (for
/// the message) and the line.
fn resolve(state: &AppState, target: Target) -> Result<(PathBuf, Option<PathBuf>, u32), AppError> {
    let snapshot = state.snapshot();
    let location = snapshot
        .storage()
        .ok_or_else(|| AppError::NotFound("no journal file is open".to_string()))?;
    let (path, line) = match target {
        Target::Transaction(index) => {
            let txn = snapshot
                .journal
                .transactions
                .iter()
                .find(|txn| txn.index == Tindex(index))
                .ok_or_else(|| AppError::NotFound(format!("no transaction with index {index}")))?;
            let path = location.path_of(&txn.source_file).ok_or_else(|| {
                AppError::NotFound(format!(
                    "transaction {index} is not in a file of this journal"
                ))
            })?;
            (path, txn.source_span.0.line.max(1))
        }
        Target::Journal { id, line } => {
            ledgeline_core::accounts::service::validate_journal_id(&id)?;
            let path = location
                .source_path(&snapshot.journal, &id)
                .ok_or_else(|| AppError::NotFound(format!("no journal file {id:?}")))?;
            (path, line)
        }
        Target::Projection(id) => (
            crate::projections_api::scenario_path(state, &snapshot, &location, &id)?,
            1,
        ),
    };
    let file = location.local_path(&path, NEEDED_BY)?;
    let root = location.local_path(&location.root_dir(), NEEDED_BY).ok();
    Ok((file, root, line))
}

/// `file` relative to `root` for a message, else its file name.
fn relative_to(file: &Path, root: Option<&Path>) -> String {
    // Forward slashes on every platform, like every other id on the wire.
    root.and_then(|root| file.strip_prefix(root).ok())
        .or_else(|| file.file_name().map(Path::new))
        .unwrap_or(file)
        .components()
        .map(|part| part.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(json: &str) -> Result<Target, AppError> {
        serde_json::from_str::<OpenRequest>(json)
            .map_err(|e| AppError::BadRequest(e.to_string()))?
            .target()
    }

    #[test]
    fn a_body_names_exactly_one_target() {
        assert!(matches!(
            request(r#"{"transaction": 3}"#),
            Ok(Target::Transaction(3))
        ));
        assert!(matches!(
            request(r#"{"journalId": "a.journal"}"#),
            Ok(Target::Journal { line: 1, .. })
        ));
        assert!(matches!(
            request(r#"{"journalId": "a.journal", "line": 9}"#),
            Ok(Target::Journal { line: 9, .. })
        ));
        assert!(matches!(
            request(r#"{"projection": "p.journal"}"#),
            Ok(Target::Projection(_))
        ));
        for bad in [
            "{}",
            r#"{"transaction": 1, "projection": "p.journal"}"#,
            r#"{"transaction": 1, "line": 2}"#,
            r#"{"journalId": "a.journal", "line": 0}"#,
            r#"{"path": "/etc/passwd"}"#,
        ] {
            assert!(
                matches!(request(bad), Err(AppError::BadRequest(_))),
                "{bad}"
            );
        }
    }

    #[test]
    fn the_file_is_named_relative_to_the_journal() {
        let root = Path::new("/books");
        assert_eq!(
            relative_to(&root.join("2026").join("a.journal"), Some(root)),
            "2026/a.journal",
            "forward slashes on every platform"
        );
        assert_eq!(
            relative_to(Path::new("/elsewhere/b.journal"), Some(root)),
            "b.journal"
        );
    }
}
