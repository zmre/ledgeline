//! The HTTP surface for the **account list editor** — `GET /api/accounts`,
//! `PUT /api/accounts/{*journalId}`, `PUT /api/accounts` (one save across
//! several files, all or nothing), `POST /api/accounts/rename` and
//! `POST /api/accounts/file`.
//!
//! The wire shapes and the work behind each route are
//! [`ledgeline_core::accounts::service`], shared with Ledgeline Reporter;
//! see it for the write path (handles by membership,
//! fingerprint revisions, span splice, verify, whole-journal re-parse, one
//! pinned replace) and why no absolute path is ever echoed. This module is
//! Ledgeline's state around it: the journal snapshot, the editing switch,
//! the journal write mutex shared with imports, aliases and budget, the
//! bound editor a rename stages on, and re-reading the journal after a
//! write.

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, Query, State};
use axum::response::Response;
use ledgeline_core::accounts::service::{
    self, Books, ServiceError, WireRename, WireSaveAccounts, WireSaveMany,
};
use serde::Deserialize;

use crate::AppState;
use crate::accrual_api::server_today;
use crate::edit_api::{bound, json_body, lock_editor, redacted, save_change};
use crate::error::{AppError, editing_disabled};
use crate::reports_api::compute;
use crate::security::no_store_json as no_store;

/// `GET /api/accounts`'s query: the client's date, for "this year" and "this
/// month" (the server's own when absent).
#[derive(Deserialize)]
pub(crate) struct ListQuery {
    today: Option<String>,
}

impl From<ServiceError> for AppError {
    fn from(error: ServiceError) -> Self {
        match error {
            ServiceError::BadRequest(m) => Self::BadRequest(m),
            ServiceError::NotFound(m) => Self::NotFound(m),
            ServiceError::Conflict(m) => Self::Conflict(m),
            ServiceError::Internal(m) => Self::Internal(m),
            ServiceError::Unreadable { error, message } => {
                Self::unless_not_downloaded(&error, Self::Internal(message))
            }
            ServiceError::Edit(error) => Self::from(error),
        }
    }
}

/// `GET /api/accounts` — every account the open journal declares, and an
/// overview of every account it knows.
pub(crate) async fn index(
    State(state): State<AppState>,
    Query(query): Query<ListQuery>,
) -> Result<Response, AppError> {
    let today = match query.today {
        Some(today) if ledgeline_core::accrual::is_iso_date(&today) => today,
        Some(_) => {
            return Err(AppError::BadRequest(
                "today must be a date written YYYY-MM-DD".to_string(),
            ));
        }
        None => server_today(),
    };
    let editable = state.editing_enabled();
    let Json(body) = compute(move || {
        let snapshot = state.snapshot();
        let journal = &snapshot.journal;
        Ok(match snapshot.storage() {
            Some(location) => service::listing(
                Books {
                    vault: &**location.vault(),
                    main: location.main(),
                },
                journal,
                editable,
                &today,
            ),
            // A journal with no backing file has no files to list or create.
            None => service::WireAccounts {
                editable,
                can_create_file: false,
                create_file_name: ledgeline_core::new_ledger::ACCOUNTS_FILE,
                files: Vec::new(),
                accounts: ledgeline_core::accounts::overview::overview(journal, &today)
                    .into_iter()
                    .map(service::WireAccountInfo::from)
                    .collect(),
            },
        })
    })
    .await?;
    Ok(no_store(body))
}

/// `PUT /api/accounts` — several files' account lines, written all or nothing.
pub(crate) async fn save_many(
    State(state): State<AppState>,
    payload: Result<Json<WireSaveMany>, JsonRejection>,
) -> Result<Response, AppError> {
    let request = json_body(payload)?;
    service::check_save_many(&request)?;
    if !state.editing_enabled() {
        return Err(editing_disabled());
    }
    let guard = state.clone();
    let _write = guard.import_writes().lock().await;
    let Json(body) = compute(move || {
        let snapshot = state.snapshot();
        let location = snapshot
            .storage()
            .ok_or_else(|| AppError::BadRequest("no journal is open".to_string()))?;
        let books = Books {
            vault: &**location.vault(),
            main: location.main(),
        };
        let saved = service::save_files(books, &snapshot.journal, &request)?;
        if saved.written {
            reopen(&state);
        }
        Ok(saved.body)
    })
    .await?;
    Ok(no_store(body))
}

/// `POST /api/accounts/rename` — preview, or apply, renaming an account (and
/// its subaccounts) in every posting and declaration. Staged on a clone of
/// the bound editor; an applied one replaces the editor and saves every file
/// it changed in one pass.
pub(crate) async fn rename(
    State(state): State<AppState>,
    payload: Result<Json<WireRename>, JsonRejection>,
) -> Result<Response, AppError> {
    let request = json_body(payload)?;
    if !state.editing_enabled() {
        return Err(editing_disabled());
    }
    let guard = state.clone();
    let _write = guard.import_writes().lock().await;
    let Json(body) = compute(move || {
        let outcome = (|| {
            let mut guard = lock_editor(&state)?;
            let editor = bound(&mut guard)?;
            let snapshot = state.snapshot();
            let location = snapshot
                .storage()
                .ok_or_else(|| AppError::BadRequest("no journal is open".to_string()))?;
            let books = Books {
                vault: &**location.vault(),
                main: location.main(),
            };
            let staged = service::stage_rename(books, &snapshot.journal, editor, &request)?;
            if !request.apply {
                return Ok(staged.body);
            }
            *editor = staged.editor.clone();
            save_change(
                &state,
                &mut guard,
                format!("Account {} renamed to {}", request.from, request.to),
            )?;
            Ok(staged.applied(bound(&mut guard)?))
        })();
        redacted(&state, outcome)
    })
    .await?;
    Ok(no_store(body))
}

/// `PUT /api/accounts/{*journalId}` — rewrite one file's account lines.
pub(crate) async fn save(
    State(state): State<AppState>,
    Path(id): Path<String>,
    payload: Result<Json<WireSaveAccounts>, JsonRejection>,
) -> Result<Response, AppError> {
    // Shape first, before any filesystem call, so the route is decided on
    // syntax and is never an existence oracle.
    service::validate_journal_id(&id)?;
    let request = json_body(payload)?;
    service::check_save(&request)?;
    if !state.editing_enabled() {
        return Err(editing_disabled());
    }
    // The journal write mutex, shared with imports, aliases and budget: any of
    // them can name the same file. Held across the `.await`, which is why it
    // is a tokio mutex.
    let guard = state.clone();
    let _write = guard.import_writes().lock().await;
    let Json(body) = compute(move || {
        let snapshot = state.snapshot();
        let location = snapshot
            .storage()
            .ok_or_else(|| AppError::NotFound(format!("no journal file called {id:?}")))?;
        let books = Books {
            vault: &**location.vault(),
            main: location.main(),
        };
        let saved = service::save_file(books, &snapshot.journal, &id, &request)?;
        if saved.written {
            reopen(&state);
        }
        Ok(saved.body)
    })
    .await?;
    Ok(no_store(body))
}

/// `POST /api/accounts/file` — create `accounts.journal` and `include` it.
pub(crate) async fn create_file(State(state): State<AppState>) -> Result<Response, AppError> {
    if !state.editing_enabled() {
        return Err(editing_disabled());
    }
    let guard = state.clone();
    let _write = guard.import_writes().lock().await;
    let Json(body) = compute(move || {
        let snapshot = state.snapshot();
        let location = snapshot
            .storage()
            .ok_or_else(|| AppError::BadRequest("no journal is open".to_string()))?;
        let books = Books {
            vault: &**location.vault(),
            main: location.main(),
        };
        let created = service::create_file(books, &snapshot.journal)?;
        reopen(&state);
        Ok(created)
    })
    .await?;
    Ok(no_store(body))
}

/// The journal changed underneath the editor, so re-open it — otherwise the
/// next edit sees a stale fingerprint and reports a conflict the user did
/// not cause. Logged rather than returned: the write landed, and the file
/// watcher will retry.
fn reopen(state: &AppState) {
    if let Some(Err(error)) = state.reopen_editor() {
        eprintln!("ledgeline: the journal could not be re-read after an account edit: {error}");
    }
}
