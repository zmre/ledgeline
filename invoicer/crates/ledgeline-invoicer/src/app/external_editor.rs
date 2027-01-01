//! The external editor: `Shift+E` opens the file behind what's on screen
//! (an invoice, a customer, a catalog item, a template, a time file…) in
//! the user's own editor, when Settings turns it on. The launch rules are
//! the shell's ([`ledgeline_shell::external_editor`]), shared with
//! Ledgeline and Reporter.
//!
//! | Route | Answers |
//! | --- | --- |
//! | `GET /api/external-editor` | `{supported, enabled, available, program, problem}` |
//! | `POST /api/external-editor/open` | `{path, line?}`: a file in the books folder, at `line` (default 1) |
//!
//! `path` is relative to the books folder, `/`-separated, and names an
//! existing regular file inside it: no `..` or `.` parts, no empty or
//! hidden parts, no control characters, and no symlink that leads out of
//! the folder (the vault resolves it). The open answers `{file, line}`
//! once the editor has started (not waited on); `409` when it isn't
//! available or no books are open, `400` for a body or path that doesn't
//! read, `404` for a file the books don't have, `500` when the program
//! won't start.

use axum::extract::State;
use axum::extract::rejection::JsonRejection;
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use ledgeline_core::vault::{Vault, VaultPath};
use ledgeline_shell::external_editor::{self, EditorPrefs, Environment, OpenError};
use ledgeline_shell::locked_books::BooksHost as _;
use serde::Deserialize;
use serde_json::json;

use super::api::{ApiError, ApiResult, blocking, body};
use super::{AppState, prefs};

/// The routes (merged into the token routes).
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/external-editor", get(status))
        .route("/api/external-editor/open", post(open))
}

/// The editor preferences effective now and whether the session keeps them
/// in the browser. Reads `ui-prefs.toml`, so it runs off the async workers.
fn editor_prefs(state: &AppState) -> (EditorPrefs, bool) {
    (
        EditorPrefs::from_prefs(prefs::current(state).prefs()),
        state.ui_prefs().is_browser(),
    )
}

/// `GET /api/external-editor`: whether the editor Settings names could run.
async fn status(State(state): State<AppState>) -> ApiResult {
    blocking(StatusCode::OK, move || {
        let (prefs, in_browser) = editor_prefs(&state);
        super::api::to_value(external_editor::status(
            &prefs,
            in_browser,
            &Environment::current(),
        ))
    })
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OpenBody {
    path: String,
    #[serde(default)]
    line: Option<u32>,
}

/// Not available is the client's `409`; a program that won't start, ours.
fn open_error(error: OpenError) -> ApiError {
    match error {
        OpenError::Unavailable(message) => ApiError::status(StatusCode::CONFLICT, message),
        error @ OpenError::Spawn { .. } => ApiError::internal(error.to_string()),
    }
}

/// `path` as a file path inside the books folder, or `400` saying why not.
/// Strict on purpose: the client only ever sends paths the API gave it, so
/// anything that needs normalizing is refused rather than tidied.
fn requested_path(path: &str) -> Result<VaultPath, ApiError> {
    let bad = |why: &str| ApiError::bad_request(format!("path {path:?}: {why}"));
    if path.is_empty() {
        return Err(bad("empty"));
    }
    if path.chars().any(char::is_control) {
        return Err(bad("has a control character"));
    }
    if path.contains('\\') {
        return Err(bad("use / between folders"));
    }
    if path.starts_with('/') {
        return Err(bad("not relative to the books folder"));
    }
    for part in path.split('/') {
        match part {
            "" | "." | ".." => return Err(bad("has an empty, . or .. part")),
            hidden if hidden.starts_with('.') => return Err(bad("in a hidden folder")),
            _ => {}
        }
    }
    VaultPath::new(path).map_err(|e| bad(&e.to_string()))
}

/// The real file `path` names in `vault`: symlinks resolved by the vault
/// (one leading out is refused), a regular file, not hidden once resolved,
/// with a local path the editor can open.
fn local_file(vault: &dyn Vault, path: &VaultPath) -> Result<std::path::PathBuf, ApiError> {
    let missing = || ApiError::not_found(format!("{path} isn't a file in the books folder"));
    let real = vault.canonicalize(path).map_err(|_| missing())?;
    if real.segments().any(|s| s.starts_with('.')) || !vault.is_file(&real) {
        return Err(missing());
    }
    vault.local_path(&real).ok_or_else(missing)
}

/// `POST /api/external-editor/open`.
async fn open(
    State(state): State<AppState>,
    payload: Result<Json<OpenBody>, JsonRejection>,
) -> ApiResult {
    let OpenBody { path, line } = body(payload)?;
    let line = match line {
        None => 1,
        Some(0) => return Err(ApiError::bad_request("line: lines start at 1")),
        Some(n) => n,
    };
    let path = requested_path(&path)?;
    blocking(StatusCode::OK, move || {
        let (prefs, in_browser) = editor_prefs(&state);
        let launcher = external_editor::launcher(&prefs, in_browser, &Environment::current())
            .map_err(open_error)?;
        let books = state.open_books()?;
        let file = local_file(&**books.vault(), &path)?;
        launcher
            .outside_the_books(state.protected().holds(&file))
            .launch(&file, line)
            .map_err(open_error)?;
        Ok(json!({"file": path.to_string(), "line": line}))
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::requested_path;

    #[test]
    fn only_plain_relative_paths_read() {
        for good in [
            "books.journal",
            "invoices/2026-11-17 Customer X Invoice 108.md",
        ] {
            assert_eq!(requested_path(good).expect(good).as_str(), good);
        }
        for bad in [
            "",
            "/etc/passwd",
            "../outside.md",
            "invoices/../books.journal",
            "./books.journal",
            "invoices//x.md",
            "invoices/",
            ".git/config",
            "invoices/.hidden/x.md",
            "invoices\\x.md",
            "C:/x.md",
            "a\u{0}b",
            "a\nb",
            "a\u{7f}b",
        ] {
            let error = requested_path(bad).expect_err(bad);
            assert_eq!(error.status, axum::http::StatusCode::BAD_REQUEST, "{bad:?}");
        }
    }
}
