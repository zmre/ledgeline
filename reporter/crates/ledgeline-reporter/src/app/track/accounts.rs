//! The accounts editor's routes in Reporter (plan 57 §6.1, R5): the same
//! wire shapes and work as Ledgeline's Settings → Accounts
//! ([`ledgeline_core::accounts::service`]), over the journal a request names
//! (`?journal=`, one of Track's journals; the first by default).
//!
//! | Route | Answers |
//! | --- | --- |
//! | `GET /api/accounts?journal=&today=` | the declaring files and every account's overview |
//! | `PUT /api/accounts?journal=` | several files' edits, all or nothing |
//! | `PUT /api/accounts/{*journalId}?journal=` | one file's edits |
//! | `POST /api/accounts/rename?journal=` | preview, or apply against the preview's `base` |
//! | `POST /api/accounts/file?journal=` | create `accounts.journal` and include it |
//!
//! Every write is the user's own and may write through a link out of the
//! folder, as in Ledgeline. Writes share Track's lock.

use std::sync::Arc;

use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{get, post, put};
use axum::{Extension, Json, Router};
use ledgeline_core::accounts::service::{
    self, Books, ServiceError, WireRename, WireSaveAccounts, WireSaveMany,
};
use ledgeline_core::edit::JournalEditor;
use ledgeline_shell::security::no_store_json;
use serde::Deserialize;

use super::{TrackState, books_vault, parse, pick_journal, today_of};
use crate::app::AppState;
use crate::app::api::{ApiError, ApiResult, blocking, body, open_folder};

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/accounts", get(index).put(save_many))
        .route("/api/accounts/rename", post(rename))
        .route("/api/accounts/file", post(create_file))
        .route("/api/accounts/{*id}", put(save))
}

impl From<ServiceError> for ApiError {
    fn from(error: ServiceError) -> Self {
        match error {
            ServiceError::BadRequest(m) => Self::bad_request(m),
            ServiceError::NotFound(m) => Self::status(StatusCode::NOT_FOUND, m),
            ServiceError::Conflict(m) => Self::status(StatusCode::CONFLICT, m),
            ServiceError::Internal(m) | ServiceError::Unreadable { message: m, .. } => {
                Self::internal(m)
            }
            ServiceError::Edit(error) => Self::bad_request(error.to_string()),
        }
    }
}

#[derive(Deserialize)]
struct BooksQuery {
    journal: Option<String>,
    today: Option<String>,
}

async fn index(State(state): State<AppState>, Query(query): Query<BooksQuery>) -> ApiResult {
    let folder = open_folder(&state)?;
    let today = today_of(query.today.as_deref())?;
    let body = blocking(move || {
        let main = pick_journal(&folder, query.journal.as_deref())?;
        let vault = books_vault(&folder);
        let parsed = parse(&*vault, &main)?;
        let books = Books {
            vault: &*vault,
            main: &main,
        };
        let mut listing =
            serde_json::to_value(service::listing(books, &parsed.journal, true, &today))
                .map_err(|e| ApiError::internal(e.to_string()))?;
        if let Some(object) = listing.as_object_mut() {
            object.insert("journal".to_string(), main.as_str().into());
        }
        Ok(listing)
    })
    .await?;
    Ok(no_store_json(body))
}

async fn save_many(
    State(state): State<AppState>,
    Extension(track): Extension<Arc<TrackState>>,
    Query(query): Query<BooksQuery>,
    payload: Result<Json<WireSaveMany>, JsonRejection>,
) -> ApiResult {
    let request = body(payload)?;
    service::check_save_many(&request)?;
    let folder = open_folder(&state)?;
    let _write = track.writes.lock().await;
    let body = blocking(move || {
        let main = pick_journal(&folder, query.journal.as_deref())?;
        let vault = books_vault(&folder);
        let parsed = parse(&*vault, &main)?;
        let books = Books {
            vault: &*vault,
            main: &main,
        };
        Ok(service::save_files(books, &parsed.journal, &request)?.body)
    })
    .await?;
    Ok(no_store_json(body))
}

async fn save(
    State(state): State<AppState>,
    Extension(track): Extension<Arc<TrackState>>,
    Path(id): Path<String>,
    Query(query): Query<BooksQuery>,
    payload: Result<Json<WireSaveAccounts>, JsonRejection>,
) -> ApiResult {
    service::validate_journal_id(&id)?;
    let request = body(payload)?;
    service::check_save(&request)?;
    let folder = open_folder(&state)?;
    let _write = track.writes.lock().await;
    let body = blocking(move || {
        let main = pick_journal(&folder, query.journal.as_deref())?;
        let vault = books_vault(&folder);
        let parsed = parse(&*vault, &main)?;
        let books = Books {
            vault: &*vault,
            main: &main,
        };
        Ok(service::save_file(books, &parsed.journal, &id, &request)?.body)
    })
    .await?;
    Ok(no_store_json(body))
}

async fn rename(
    State(state): State<AppState>,
    Extension(track): Extension<Arc<TrackState>>,
    Query(query): Query<BooksQuery>,
    payload: Result<Json<WireRename>, JsonRejection>,
) -> ApiResult {
    let request = body(payload)?;
    let folder = open_folder(&state)?;
    let _write = track.writes.lock().await;
    let body = blocking(move || {
        let main = pick_journal(&folder, query.journal.as_deref())?;
        let vault = books_vault(&folder);
        let editor = JournalEditor::open_in(Arc::clone(&vault), main.clone())
            .map_err(|e| ApiError::from(ServiceError::Edit(e)))?;
        let books = Books {
            vault: &*vault,
            main: &main,
        };
        let journal = Arc::clone(editor.journal());
        let mut staged = service::stage_rename(books, &journal, &editor, &request)?;
        if !request.apply {
            return Ok(staged.body);
        }
        staged.editor.save().map_err(|e| match e {
            ledgeline_core::EditError::ExternalChange => ApiError::status(
                StatusCode::CONFLICT,
                "a file changed on disk since the rename was previewed, so nothing was written",
            ),
            other => ApiError::from(ServiceError::Edit(other)),
        })?;
        let saved = staged.editor.clone();
        Ok(staged.applied(&saved))
    })
    .await?;
    Ok(no_store_json(body))
}

async fn create_file(
    State(state): State<AppState>,
    Extension(track): Extension<Arc<TrackState>>,
    Query(query): Query<BooksQuery>,
) -> ApiResult {
    let folder = open_folder(&state)?;
    let _write = track.writes.lock().await;
    let body = blocking(move || {
        let main = pick_journal(&folder, query.journal.as_deref())?;
        let vault = books_vault(&folder);
        let parsed = parse(&*vault, &main)?;
        let books = Books {
            vault: &*vault,
            main: &main,
        };
        Ok(service::create_file(books, &parsed.journal)?)
    })
    .await?;
    Ok(no_store_json(body))
}
