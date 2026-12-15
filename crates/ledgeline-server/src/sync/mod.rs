//! **Bank sync**'s HTTP surface: the `/api/sync/*` routes, the `ledgeline
//! sync` CLI ([`cli`]) and the background timer, over the engine in
//! `ledgeline-sync` ([`ledgeline_sync::runner`]), which this crate hosts by
//! implementing [`SyncHost`] for [`AppState`] ([`host`]).
//!
//! # Where things are
//!
//! - `ledgeline_sync::runner` — the SimpleFIN client, the keychain,
//!   `sync-state.json`, the planner, the runner, the link wizard, the
//!   `[[sync.source]]` sources and the wire shapes;
//! - [`host`] — `AppState` as the runner's host;
//! - [`source_routes`] — `/api/sync/sources/*`;
//! - [`cli`] — `ledgeline sync …`, the same engine without a window.
//!
//! # Trust
//!
//! `ledgeline.toml` is untrusted (it travels with a cloned repository), so
//! the `[sync]` links read from it are mapping data only. The credential and
//! the server's host come from the keychain; every path a link names is
//! resolved inside the journal's folder before use, and a link that fails
//! that is skipped with a `setup` problem.

// `WireProblem` is the error of most functions here, and it is ~230 bytes.
// Every one of them runs once per request, never in a loop that matters, and
// the problem is what the user ends up reading, so it is passed by value
// rather than boxed at every `?`.
#![allow(clippy::result_large_err)]

pub(crate) mod cli;
pub(crate) mod host;
pub(crate) mod source_routes;

use axum::Json;
use axum::body::Body;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use ledgeline_core::feeds::config as feed_config;
use serde::Deserialize;

use crate::AppState;
use crate::edit_api::json_body;
use crate::error::AppError;
use crate::reports_api::compute;

use ledgeline_core::feeds::devices::App;
use ledgeline_sync::runner::owner;
use ledgeline_sync::runner::shared::BooksKey;
pub use ledgeline_sync::runner::{
    AccountsQuery, FeedError, FeedProvider, MemoryStore, SecretError, SecretStore, SimpleFinClient,
    UnavailableStore, filter_batch,
};
pub(crate) use ledgeline_sync::runner::{
    SyncSession, api, auto, engine, link, local_offset, now_seconds, read_config, status,
    update_state, wire, write_config,
};
use wire::WireProblem;

/// The download pages saved on the open ledger's `[[sync.manual]]` accounts,
/// as written. The desktop window hands one of these, and no
/// other bank page, to the system browser. An unreadable `ledgeline.toml` has
/// none.
#[must_use]
pub fn saved_download_pages(state: &AppState) -> Vec<String> {
    read_config(state)
        .map(|(config, _)| {
            config
                .manual
                .into_iter()
                .filter_map(|manual| manual.download_url)
                .collect()
        })
        .unwrap_or_default()
}

/// The background task: a jittered first check, then a run every
/// [`auto::WAKE_EVERY`] of wall-clock time (each a cheap local check unless
/// something is due), or straight away on [`auto::SyncAuto::wake`]. Each run
/// re-reads the settings, so turning auto-sync off needs nothing cancelled.
///
/// Beside it, Ledgeline's heartbeat for the open books ([`heartbeat`]), so
/// Reporter on this device keeps its own auto sync idle.
pub(crate) async fn run_forever(state: AppState) {
    let auto = state.sync().auto_arc();
    let mut seed = [0u8; 8];
    let seed = getrandom::fill(&mut seed).map_or(0, |()| u64::from_le_bytes(seed));
    let schedule = async {
        tokio::select! {
            () = tokio::time::sleep(auto::first_delay(seed)) => {}
            () = auto.wake.notified() => {}
        }
        loop {
            api::auto_sync(&state, App::Ledgeline, now_seconds()).await;
            tokio::select! {
                () = tokio::time::sleep(auto::WAKE_EVERY) => {}
                () = auto.wake.notified() => {}
            }
        }
    };
    tokio::join!(schedule, heartbeat(state.clone()));
}

/// Write Ledgeline's local heartbeat for the open books every
/// [`owner::BEAT_EVERY`], following File → Open; the books' heartbeat is
/// removed when they close or the task ends (a clean shutdown drops it).
async fn heartbeat(state: AppState) {
    /// Removes the heartbeat it names when dropped.
    struct Beating(Option<(std::path::PathBuf, BooksKey)>);
    impl Drop for Beating {
        fn drop(&mut self) {
            if let Some((cache, books)) = self.0.take() {
                api::stop_beating(&cache, &books);
            }
        }
    }
    let mut beating = Beating(None);
    loop {
        let worker = state.clone();
        let beat = tokio::task::spawn_blocking(move || {
            api::beat(&worker, now_seconds()).zip(worker.app_dirs().cache_dir.clone())
        })
        .await
        .ok()
        .flatten();
        let now = beat.map(|(books, cache)| (cache, books));
        if beating.0 != now {
            // Other books (or none) now: the old ones' heartbeat goes.
            drop(std::mem::replace(&mut beating, Beating(now)));
        }
        tokio::time::sleep(owner::BEAT_EVERY).await;
    }
}

// ===========================================================================
// Replies
// ===========================================================================

/// A sync route's failure: an ordinary [`AppError`], a problem the wizard
/// shows (`422 {problem}`), or a write on a read-only server (`403`).
pub(crate) enum SyncReply {
    App(AppError),
    Problem(Box<WireProblem>),
    Forbidden,
}

impl From<AppError> for SyncReply {
    fn from(error: AppError) -> Self {
        Self::App(error)
    }
}

impl From<WireProblem> for SyncReply {
    fn from(problem: WireProblem) -> Self {
        Self::Problem(Box::new(problem))
    }
}

impl From<ledgeline_sync::runner::SyncReply> for SyncReply {
    fn from(reply: ledgeline_sync::runner::SyncReply) -> Self {
        match reply {
            ledgeline_sync::runner::SyncReply::App(error) => Self::App(error.into()),
            ledgeline_sync::runner::SyncReply::Problem(problem) => Self::Problem(problem),
        }
    }
}

impl From<ledgeline_sync::runner::SyncError> for SyncReply {
    fn from(error: ledgeline_sync::runner::SyncError) -> Self {
        Self::App(error.into())
    }
}

impl IntoResponse for SyncReply {
    fn into_response(self) -> Response {
        match self {
            Self::App(error) => error.into_response(),
            Self::Problem(problem) => (
                StatusCode::UNPROCESSABLE_ENTITY,
                Json(serde_json::json!({ "problem": problem })),
            )
                .into_response(),
            Self::Forbidden => (
                StatusCode::FORBIDDEN,
                "this ledger is open read-only, so bank sync can't change it",
            )
                .into_response(),
        }
    }
}

/// `403` unless this server may write.
fn writable(state: &AppState) -> Result<(), SyncReply> {
    if state.editing_enabled() {
        Ok(())
    } else {
        Err(SyncReply::Forbidden)
    }
}

/// Run `job` on the blocking pool.
/// The job may fail with this crate's error or the runner's.
async fn blocking<T: Send + 'static, E: Into<AppError>>(
    job: impl FnOnce() -> Result<T, E> + Send + 'static,
) -> Result<T, AppError> {
    compute(move || job().map_err(Into::into))
        .await
        .map(|Json(value)| value)
}

// ===========================================================================
// Routes
// ===========================================================================

/// `GET /api/sync/status`.
pub(crate) async fn status_route(State(state): State<AppState>) -> Result<Response, SyncReply> {
    let reader = state.clone();
    let body = blocking(move || status(&reader, now_seconds())).await?;
    Ok(Json(body).into_response())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ConnectBody {
    setup_token: String,
    #[serde(default)]
    name: Option<String>,
}

/// `POST /api/sync/connect`.
pub(crate) async fn connect_route(
    State(state): State<AppState>,
    payload: Result<Json<ConnectBody>, JsonRejection>,
) -> Result<Response, SyncReply> {
    writable(&state)?;
    let body = json_body(payload)?;
    let answer = link::connect(&state, &body.setup_token, body.name.as_deref(), None).await?;
    Ok(Json(answer).into_response())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct TokenBody {
    setup_token: String,
}

/// `POST /api/sync/connections/{id}/token`.
pub(crate) async fn token_route(
    State(state): State<AppState>,
    Path(id): Path<String>,
    payload: Result<Json<TokenBody>, JsonRejection>,
) -> Result<Response, SyncReply> {
    writable(&state)?;
    let body = json_body(payload)?;
    let answer = link::connect(&state, &body.setup_token, None, Some(&id)).await?;
    Ok(Json(answer).into_response())
}

/// `GET /api/sync/connections/{id}/accounts`.
pub(crate) async fn accounts_route(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Response, SyncReply> {
    let accounts = link::remote_accounts(&state, &id).await?;
    Ok(Json(serde_json::json!({ "accounts": accounts })).into_response())
}

/// `DELETE /api/sync/connections/{id}`: remove this computer's keychain item
/// ("Removes the access key from this Mac"). `ledgeline.toml` is
/// shared by every computer that opens the ledger, so the
/// `[[sync.connection]]` entry stays while any account still links to it;
/// those accounts read as not connected until **Connect on this computer…**
/// stores a token again under the same id, which keeps their `id:` prefixes.
/// An entry with no linked accounts left is removed.
pub(crate) async fn disconnect_route(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Response, SyncReply> {
    writable(&state)?;
    let worker = state.clone();
    let body = blocking(move || {
        let (config, _) = read_config(&worker)?;
        if config.connection(&id).is_none() {
            return Err(AppError::NotFound(format!("no connection {id:?}")));
        }
        worker
            .sync()
            .secrets()
            .delete(&id)
            .map_err(|error| AppError::Conflict(error.to_string()))?;
        if !config
            .accounts
            .iter()
            .any(|account| account.connection == id)
        {
            write_config(&worker, |text| feed_config::remove_connection(text, &id))?;
        }
        worker.sync().forget_batch(&id);
        update_state(&worker, |memory| {
            memory.connections.remove(&id);
        });
        Ok(status(&worker, now_seconds())?)
    })
    .await?;
    Ok(Json(body).into_response())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct RenameBody {
    name: String,
}

/// `PATCH /api/sync/connections/{id}` `{name}`: rename.
pub(crate) async fn rename_route(
    State(state): State<AppState>,
    Path(id): Path<String>,
    payload: Result<Json<RenameBody>, JsonRejection>,
) -> Result<Response, SyncReply> {
    writable(&state)?;
    let body = json_body(payload)?;
    let worker = state.clone();
    let answer = blocking(move || {
        let (config, _) = read_config(&worker)?;
        let mut connection = config
            .connection(&id)
            .cloned()
            .ok_or_else(|| AppError::NotFound(format!("no connection {id:?}")))?;
        let name = ledgeline_core::feeds::sanitize(&body.name);
        if name.is_empty() {
            return Err(AppError::BadRequest(
                "a connection needs a name".to_string(),
            ));
        }
        connection.name = name;
        write_config(&worker, |text| {
            feed_config::upsert_connection(text, &connection)
        })?;
        Ok(status(&worker, now_seconds())?)
    })
    .await?;
    Ok(Json(answer).into_response())
}

/// `GET /api/sync/connections/{id}/diagnostics`: a redacted text report.
pub(crate) async fn diagnostics_route(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Response, SyncReply> {
    let worker = state.clone();
    let text = blocking(move || engine::diagnostics(&worker, &id)).await?;
    Ok(Response::builder()
        .status(StatusCode::OK)
        .header(
            header::CONTENT_TYPE,
            HeaderValue::from_static("text/plain; charset=utf-8"),
        )
        .body(Body::from(text))
        .unwrap_or_else(|error| crate::error::response_build_failed(&error)))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ShareBody {
    manual_rules_id: String,
    #[allow(dead_code)]
    #[serde(default)]
    journal_account: Option<String>,
}

/// `POST /api/sync/share/preview`.
pub(crate) async fn share_preview_route(
    State(state): State<AppState>,
    payload: Result<Json<ShareBody>, JsonRejection>,
) -> Result<Response, SyncReply> {
    let body = json_body(payload)?;
    let worker = state.clone();
    let preview = blocking(move || link::share_preview(&worker, &body.manual_rules_id)).await?;
    Ok(Json(preview).into_response())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct LinksBody {
    links: Vec<link::LinkRequest>,
}

/// `POST /api/sync/link/preview`.
pub(crate) async fn link_preview_route(
    State(state): State<AppState>,
    payload: Result<Json<LinksBody>, JsonRejection>,
) -> Result<Response, SyncReply> {
    let body = json_body(payload)?;
    let accounts = link::preview(&state, body.links).await?;
    Ok(Json(serde_json::json!({ "accounts": accounts })).into_response())
}

/// `POST /api/sync/link`.
pub(crate) async fn link_route(
    State(state): State<AppState>,
    payload: Result<Json<LinksBody>, JsonRejection>,
) -> Result<Response, SyncReply> {
    writable(&state)?;
    let body = json_body(payload)?;
    let run = link::link(&state, body.links).await?;
    Ok(Json(run).into_response())
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct NowBody {
    #[serde(default)]
    connection_id: Option<String>,
    #[serde(default)]
    account_key: Option<String>,
}

/// `POST /api/sync/now`.
pub(crate) async fn now_route(
    State(state): State<AppState>,
    payload: Result<Json<NowBody>, JsonRejection>,
) -> Result<Response, SyncReply> {
    writable(&state)?;
    let body = json_body(payload)?;
    let summary = api::run(
        &state,
        now_seconds(),
        &engine::Request {
            mode: auto::Mode::Manual,
            sources: if body.connection_id.is_none() && body.account_key.is_none() {
                engine::Sources::All
            } else {
                engine::Sources::None
            },
            connection: body.connection_id,
            accounts: body.account_key.into_iter().collect(),
            reuse_preview: false,
            app: App::Ledgeline,
        },
    )
    .await;
    Ok(Json(summary.run).into_response())
}

/// `PATCH /api/sync/accounts/{key}`.
pub(crate) async fn account_patch_route(
    State(state): State<AppState>,
    Path(key): Path<String>,
    payload: Result<Json<link::AccountPatch>, JsonRejection>,
) -> Result<Response, SyncReply> {
    writable(&state)?;
    let patch = json_body(payload)?;
    let worker = state.clone();
    let answer = blocking(move || {
        link::patch_account(&worker, &key, &patch)?;
        status(&worker, now_seconds())
    })
    .await?;
    Ok(Json(answer).into_response())
}

/// `DELETE /api/sync/accounts/{key}`: stop syncing. The journal and the
/// account's history stay.
pub(crate) async fn account_delete_route(
    State(state): State<AppState>,
    Path(key): Path<String>,
) -> Result<Response, SyncReply> {
    writable(&state)?;
    let worker = state.clone();
    let answer = blocking(move || {
        let (config, _) = read_config(&worker)?;
        let link = config
            .account(&key)
            .cloned()
            .ok_or_else(|| AppError::NotFound(format!("no linked account {key:?}")))?;
        write_config(&worker, |text| {
            feed_config::remove_account(text, &link.connection, &link.remote_id)
        })?;
        status(&worker, now_seconds())
    })
    .await?;
    Ok(Json(answer).into_response())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct HeldBody {
    action: engine::HeldAction,
}

/// `POST /api/sync/held/{key}/{heldId}`.
pub(crate) async fn held_route(
    State(state): State<AppState>,
    Path((key, held_id)): Path<(String, String)>,
    payload: Result<Json<HeldBody>, JsonRejection>,
) -> Result<Response, SyncReply> {
    writable(&state)?;
    let body = json_body(payload)?;
    engine::resolve_held(&state, now_seconds(), &key, &held_id, body.action).await?;
    let worker = state.clone();
    let answer = blocking(move || status(&worker, now_seconds())).await?;
    Ok(Json(answer).into_response())
}

/// `GET /api/sync/manual`.
pub(crate) async fn manual_route(State(state): State<AppState>) -> Result<Response, SyncReply> {
    let worker = state.clone();
    let accounts = blocking(move || link::manual_accounts(&worker, now_seconds())).await?;
    Ok(Json(serde_json::json!({ "accounts": accounts })).into_response())
}

/// `PUT /api/sync/manual`.
pub(crate) async fn manual_put_route(
    State(state): State<AppState>,
    payload: Result<Json<wire::WireManualAccount>, JsonRejection>,
) -> Result<Response, SyncReply> {
    writable(&state)?;
    let body = json_body(payload)?;
    let worker = state.clone();
    let accounts = blocking(move || {
        let manual = feed_config::ManualAccount {
            account: body.account,
            download_url: body.download_url.filter(|url| !url.trim().is_empty()),
            nudge: body.nudge,
        };
        write_config(&worker, |text| feed_config::upsert_manual(text, &manual))?;
        link::manual_accounts(&worker, now_seconds())
    })
    .await?;
    Ok(Json(serde_json::json!({ "accounts": accounts })).into_response())
}

/// Every `/api/sync/*` route.
pub(crate) fn routes() -> axum::Router<AppState> {
    use axum::routing::{get, post};
    axum::Router::new()
        .route("/api/sync/status", get(status_route))
        .route("/api/sync/connect", post(connect_route))
        .route("/api/sync/connections/{id}/token", post(token_route))
        .route("/api/sync/connections/{id}/accounts", get(accounts_route))
        .route(
            "/api/sync/connections/{id}",
            axum::routing::delete(disconnect_route).patch(rename_route),
        )
        .route(
            "/api/sync/connections/{id}/diagnostics",
            get(diagnostics_route),
        )
        .route("/api/sync/share/preview", post(share_preview_route))
        .route("/api/sync/link/preview", post(link_preview_route))
        .route("/api/sync/link", post(link_route))
        .route("/api/sync/now", post(now_route))
        .route(
            "/api/sync/accounts/{key}",
            axum::routing::patch(account_patch_route).delete(account_delete_route),
        )
        .route("/api/sync/held/{key}/{held_id}", post(held_route))
        .route("/api/sync/manual", get(manual_route).put(manual_put_route))
        .merge(source_routes::routes())
}
