//! `/api/sync/sources/*`: the routes over `[[sync.source]]`, the fetcher
//! recipes, watched CSV folders and Apple receipt emails that
//! [`ledgeline_sync::runner::sources`] runs.

use std::sync::Arc;

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, Query, State};
use axum::response::{IntoResponse, Response};
use ledgeline_core::feeds::config::{self as feed_config, SourceKind, SourceLink};
use ledgeline_core::feeds::watch;
use ledgeline_sync::runner::auto::Mode;
use ledgeline_sync::runner::slug;
use ledgeline_sync::runner::sources::{
    SourceStatus, approval_key, approved_list, commented_out_ids, dismissed_key, dismissed_list,
    load_recipe, state_key,
};
use serde::Deserialize;

use super::{
    SyncReply, blocking, engine, now_seconds, read_config, update_state, writable, write_config,
};
use crate::AppState;
use crate::edit_api::json_body;
use crate::error::AppError;
use crate::rules_api::{read_document, replace_document};

/// The rules file for Apple receipt CSVs, as the crate ships it.
const APPLE_RULES: &str = ledgeline_apple_email_import::EXAMPLE_RULES;

/// `{"ok": true}`, for the routes with nothing else to say.
fn ok() -> Response {
    Json(serde_json::json!({ "ok": true })).into_response()
}

/// The status of source `id` as `GET /api/sync/status` reports it.
fn one_status(state: &AppState, id: &str) -> Result<SourceStatus, AppError> {
    super::status(state, now_seconds())?
        .sources
        .into_iter()
        .find(|source| source.id == id)
        .ok_or_else(|| AppError::NotFound(format!("no sync source {id:?}")))
}

fn kind_of(text: &str) -> Result<SourceKind, AppError> {
    SourceKind::parse(text).ok_or_else(|| {
        AppError::BadRequest(format!(
            "{text:?} isn't a source kind (fetcher, csv or apple-email)"
        ))
    })
}

/// `""` and absent both mean "none".
fn non_empty(text: Option<String>) -> Option<String> {
    text.map(|t| t.trim().to_string()).filter(|t| !t.is_empty())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct CreateBody {
    kind: String,
    label: String,
    #[serde(default)]
    recipe: Option<String>,
    #[serde(default)]
    watch: Option<String>,
    rules: String,
    target: String,
    #[serde(default)]
    enabled: Option<bool>,
}

/// `POST /api/sync/sources`: add a source. Its id is the label's slug, made
/// unique among this ledger's sources.
pub(crate) async fn create_route(
    State(state): State<AppState>,
    payload: Result<Json<CreateBody>, JsonRejection>,
) -> Result<Response, SyncReply> {
    writable(&state)?;
    let body = json_body(payload)?;
    let worker = state.clone();
    let answer = blocking(move || {
        let kind = kind_of(&body.kind)?;
        let label = ledgeline_core::feeds::sanitize(&body.label);
        if label.is_empty() {
            return Err(AppError::BadRequest("a source needs a name".to_string()));
        }
        let (config, _) = read_config(&worker)?;
        let base = slug(&label);
        let id = (1..1000)
            .map(|n| {
                if n == 1 {
                    base.clone()
                } else {
                    format!("{base}-{n}")
                }
            })
            .find(|id| config.source(id).is_none())
            .ok_or_else(|| AppError::Conflict("too many sources with this name".to_string()))?;
        let source = SourceLink {
            id: id.clone(),
            kind,
            label,
            recipe: non_empty(body.recipe),
            watch: non_empty(body.watch),
            rules: body.rules.trim().to_string(),
            target: body.target.trim().to_string(),
            enabled: body.enabled.unwrap_or(true),
            currency: None,
        };
        write_config(&worker, |text| feed_config::upsert_source(text, &source))?;
        approve_as_saved(&worker, &source)?;
        one_status(&worker, &id)
    })
    .await?;
    Ok(Json(answer).into_response())
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct PatchBody {
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    label: Option<String>,
    #[serde(default)]
    recipe: Option<String>,
    #[serde(default)]
    watch: Option<String>,
    #[serde(default)]
    rules: Option<String>,
    #[serde(default)]
    target: Option<String>,
    #[serde(default)]
    enabled: Option<bool>,
}

/// `PATCH /api/sync/sources/{id}`: change some of a source's fields. An
/// empty `recipe` or `watch` removes it.
pub(crate) async fn patch_route(
    State(state): State<AppState>,
    Path(id): Path<String>,
    payload: Result<Json<PatchBody>, JsonRejection>,
) -> Result<Response, SyncReply> {
    writable(&state)?;
    let patch = json_body(payload)?;
    let worker = state.clone();
    let answer = blocking(move || {
        let (config, _) = read_config(&worker)?;
        let mut source = config
            .source(&id)
            .cloned()
            .ok_or_else(|| AppError::NotFound(format!("no sync source {id:?}")))?;
        let chose_what_runs = patch.kind.is_some() || patch.recipe.is_some();
        if let Some(kind) = &patch.kind {
            source.kind = kind_of(kind)?;
        }
        if let Some(label) = &patch.label {
            let label = ledgeline_core::feeds::sanitize(label);
            if label.is_empty() {
                return Err(AppError::BadRequest("a source needs a name".to_string()));
            }
            source.label = label;
        }
        if patch.recipe.is_some() {
            source.recipe = non_empty(patch.recipe);
        }
        if patch.watch.is_some() {
            source.watch = non_empty(patch.watch);
        }
        if let Some(rules) = patch.rules {
            source.rules = rules.trim().to_string();
        }
        if let Some(target) = patch.target {
            source.target = target.trim().to_string();
        }
        if let Some(enabled) = patch.enabled {
            source.enabled = enabled;
        }
        write_config(&worker, |text| feed_config::upsert_source(text, &source))?;
        // Only when this edit chose what runs: renaming or pausing a fetcher
        // someone else added doesn't vouch for its recipe.
        if chose_what_runs {
            approve_as_saved(&worker, &source)?;
        }
        one_status(&worker, &id)
    })
    .await?;
    Ok(Json(answer).into_response())
}

/// `DELETE /api/sync/sources/{id}`: stop importing from it. Its folder of
/// imported data (and hledger's dedup state there) stays.
pub(crate) async fn delete_route(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Response, SyncReply> {
    writable(&state)?;
    let worker = state.clone();
    blocking(move || {
        let (config, _) = read_config(&worker)?;
        if config.source(&id).is_none() {
            return Err(AppError::NotFound(format!("no sync source {id:?}")));
        }
        write_config(&worker, |text| feed_config::remove_source(text, &id))?;
        if let Some(key) = state_key(&worker, &id) {
            update_state(&worker, |memory| {
                memory.sources.remove(&key);
            });
        }
        // A source added again under this id is a new question.
        let mut approved = approved_list(&worker);
        let before = approved.len();
        approved.retain(|entry| !is_approval_of(entry, &id));
        if approved.len() != before {
            save_approved(&worker, approved)?;
        }
        Ok(())
    })
    .await?;
    Ok(ok())
}

/// `POST /api/sync/sources/{id}/run`: run this one source now, as **Sync
/// now** would (a disabled one too: it was asked for by name).
pub(crate) async fn run_route(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Response, SyncReply> {
    writable(&state)?;
    let reader = state.clone();
    let wanted = id.clone();
    blocking(move || {
        read_config(&reader)?
            .0
            .source(&wanted)
            .map(|_| ())
            .ok_or_else(|| AppError::NotFound(format!("no sync source {wanted:?}")))
    })
    .await?;
    let ran = engine::run(
        &state,
        now_seconds(),
        &engine::Request {
            mode: Mode::Manual,
            connection: None,
            accounts: Vec::new(),
            reuse_preview: false,
            sources: engine::Sources::Only(id.clone()),
            app: ledgeline_core::feeds::devices::App::Ledgeline,
        },
    )
    .await;
    let answer = match ran.sources.into_iter().find(|source| source.id == id) {
        Some(status) => status,
        None => {
            let worker = state.clone();
            blocking(move || one_status(&worker, &id)).await?
        }
    };
    Ok(Json(answer).into_response())
}

#[derive(Deserialize)]
pub(crate) struct FilesQuery {
    kind: String,
}

/// `GET /api/sync/sources/files?kind=largs|rules|csv|eml`: the journal-relative
/// files of that kind a source's setup may pick, sorted.
pub(crate) async fn files_route(
    State(state): State<AppState>,
    Query(query): Query<FilesQuery>,
) -> Result<Response, SyncReply> {
    let worker = state.clone();
    let files = blocking(move || {
        let snapshot = worker.snapshot();
        let Some(location) = snapshot.storage() else {
            return Ok(Vec::new());
        };
        let pick = match query.kind.as_str() {
            "largs" => watch::PickKind::Recipe,
            "csv" => watch::PickKind::Csv,
            "eml" => watch::PickKind::Email,
            "rules" => {
                let discovery = ledgeline_core::rules::discover_in(
                    Arc::clone(location.vault()),
                    location.main(),
                );
                return Ok(discovery.files.iter().map(|file| file.id.clone()).collect());
            }
            other => {
                return Err(AppError::BadRequest(format!(
                    "{other:?} isn't a file kind (largs, rules, csv or eml)"
                )));
            }
        };
        Ok(watch::candidates(
            &**location.vault(),
            location.main(),
            pick,
        ))
    })
    .await?;
    Ok(Json(files).into_response())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct AppleRulesBody {
    path: String,
}

/// `POST /api/sync/sources/apple-rules` `{path}`: write the bundled Apple
/// receipts rules file at `path` (journal-relative, `*.rules`, in a folder
/// that exists) unless something is already there. Answers `{path}`, the file
/// written or already present.
pub(crate) async fn apple_rules_route(
    State(state): State<AppState>,
    payload: Result<Json<AppleRulesBody>, JsonRejection>,
) -> Result<Response, SyncReply> {
    writable(&state)?;
    let body = json_body(payload)?;
    let worker = state.clone();
    let path = blocking(move || {
        let path = body.path.trim().to_string();
        feed_config::check_books_path("path", &path, false).map_err(AppError::BadRequest)?;
        let snapshot = worker.snapshot();
        let location = snapshot
            .storage()
            .ok_or_else(|| AppError::BadRequest("No journal file is open.".to_string()))?;
        let discovery =
            ledgeline_core::rules::discover_in(Arc::clone(location.vault()), location.main());
        if discovery.resolve(&path).is_some() {
            return Ok(path);
        }
        let refused = |why: &str| AppError::BadRequest(format!("{path:?} {why}"));
        let new = discovery.resolve_new(&path).map_err(|refusal| {
            use ledgeline_core::rules::CreateRefusal;
            match refusal {
                CreateRefusal::Exists => refused("already exists but isn't a rules file"),
                CreateRefusal::DirectoryMissing => {
                    refused("is in a folder that doesn't exist; create the folder first")
                }
                _ => refused("isn't a place for a rules file (a `.rules` name inside the books)"),
            }
        })?;
        match new
            .vault()
            .create_new_shared(new.vault_path(), APPLE_RULES.as_bytes())
        {
            Ok(_) => Ok(path),
            // Lost a race with another writer: something is there now.
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(path),
            Err(error) => Err(AppError::Internal(format!(
                "the rules file couldn't be written: {}",
                error.kind()
            ))),
        }
    })
    .await?;
    Ok(Json(serde_json::json!({ "path": path })).into_response())
}

/// Whether `entry` of `syncApproved` is source `id`'s.
fn is_approval_of(entry: &str, id: &str) -> bool {
    entry
        .strip_prefix(id)
        .is_some_and(|rest| rest.starts_with(':'))
}

/// Replace this ledger's `syncApproved` with `list`.
fn save_approved(state: &AppState, list: Vec<String>) -> Result<(), AppError> {
    let patch = crate::ui_prefs::Patch::from_json(
        crate::ui_prefs::SCHEMA,
        &serde_json::json!({ crate::ui_prefs::SYNC_APPROVED: list }),
    )
    .map_err(AppError::from)?;
    crate::ui_prefs::apply(state, &patch)?;
    Ok(())
}

/// Approve source `id` at `fingerprint` on this computer, in place of any
/// earlier approval of it.
fn approve(state: &AppState, id: &str, fingerprint: &str) -> Result<(), AppError> {
    let mut list = approved_list(state);
    list.retain(|entry| !is_approval_of(entry, id));
    list.push(approval_key(id, fingerprint));
    save_approved(state, list)
}

/// A fetcher saved through this computer's own UI runs here: approve its
/// recipe as it is now. A recipe that can't be read yet stays unapproved
/// (its status says what is wrong first).
fn approve_as_saved(state: &AppState, source: &SourceLink) -> Result<(), AppError> {
    if source.kind != SourceKind::Fetcher {
        return Ok(());
    }
    let Some(location) = state.snapshot().storage() else {
        return Ok(());
    };
    match load_recipe(&location, source) {
        Ok(loaded) => approve(state, &source.id, &loaded.fingerprint),
        Err(_) => Ok(()),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ApproveBody {
    /// The fingerprint the user was shown (`problem.fingerprint`).
    fingerprint: String,
}

/// `POST /api/sync/sources/{id}/approve` `{fingerprint}`: allow a fetcher
/// to run on this computer. Saved to the global `ui-prefs.toml`
/// (`syncApproved`, per ledger), never to the shared `ledgeline.toml`.
/// Refused (409) when the recipe no longer matches `fingerprint`: what is
/// approved is what the user saw. Answers the source's status.
pub(crate) async fn approve_route(
    State(state): State<AppState>,
    Path(id): Path<String>,
    payload: Result<Json<ApproveBody>, JsonRejection>,
) -> Result<Response, SyncReply> {
    let body = json_body(payload)?;
    let worker = state.clone();
    let answer = blocking(move || {
        let (config, _) = read_config(&worker)?;
        let source = config
            .source(&id)
            .cloned()
            .ok_or_else(|| AppError::NotFound(format!("no sync source {id:?}")))?;
        if source.kind != SourceKind::Fetcher {
            return Err(AppError::BadRequest(
                "only a fetcher needs approval to run".to_string(),
            ));
        }
        let location = worker
            .snapshot()
            .storage()
            .ok_or_else(|| AppError::BadRequest("No journal file is open.".to_string()))?;
        let loaded = load_recipe(&location, &source)
            .map_err(|problem| AppError::Conflict(problem.message))?;
        if loaded.fingerprint != body.fingerprint.trim() {
            return Err(AppError::Conflict(
                "The recipe changed after it was shown; look at it again before allowing it."
                    .to_string(),
            ));
        }
        approve(&worker, &id, &loaded.fingerprint)?;
        one_status(&worker, &id)
    })
    .await?;
    Ok(Json(answer).into_response())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct UseIdsBody {
    /// The rules file the user was asked about (`idOffer.revision`).
    revision: String,
}

/// `POST /api/sync/sources/{id}/use-ids` `{revision}`: turn on the `dedup uid`
/// line that is commented out in a fetcher's rules file, as its status offers
/// to (`idOffer`). Changes that line and nothing else. Refused (409) when the
/// rules file is no longer the one at `revision`, or a sync is running: one
/// that began by date must not finish by id. Answers the source's status.
pub(crate) async fn use_ids_route(
    State(state): State<AppState>,
    Path(id): Path<String>,
    payload: Result<Json<UseIdsBody>, JsonRejection>,
) -> Result<Response, SyncReply> {
    writable(&state)?;
    let body = json_body(payload)?;
    let guard = state.clone();
    let _no_sync = guard.sync().run_lock().try_lock().map_err(|_| {
        AppError::Conflict(
            "A sync is running, so nothing was changed. Try again when it's done.".to_string(),
        )
    })?;
    let _write = guard.rules_writes().lock().await;
    let answer = blocking(move || {
        let (config, _) = read_config(&state)?;
        let source = config
            .source(&id)
            .ok_or_else(|| AppError::NotFound(format!("no sync source {id:?}")))?;
        if source.kind != SourceKind::Fetcher {
            return Err(AppError::BadRequest(
                "only a fetcher's rules are changed to go by id here".to_string(),
            ));
        }
        let location = state
            .snapshot()
            .storage()
            .ok_or_else(|| AppError::BadRequest("No journal file is open.".to_string()))?;
        let discovery =
            ledgeline_core::rules::discover_in(Arc::clone(location.vault()), location.main());
        let found = discovery.resolve(&source.rules).ok_or_else(|| {
            AppError::NotFound(format!("no rules file {:?} in these books", source.rules))
        })?;
        let (text, fingerprint) = read_document(found, &source.rules)?;
        if fingerprint.token() != body.revision {
            return Err(AppError::Conflict(format!(
                "{:?} changed after this was offered, so nothing was written. Look at it, then \
                 try again.",
                source.rules
            )));
        }
        let by_id = commented_out_ids(found.path(), &text).ok_or_else(|| {
            AppError::Conflict(format!(
                "{:?} has no commented-out `dedup uid` line to turn on.",
                source.rules
            ))
        })?;
        replace_document(found, &source.rules, &by_id.text, fingerprint)?;
        one_status(&state, &id)
    })
    .await?;
    Ok(Json(answer).into_response())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct DismissBody {
    kind: String,
    id: String,
    dismissed: bool,
}

/// `POST /api/sync/dismiss` `{kind: "connection"|"source", id, dismissed}`:
/// stop (or resume) mentioning a connection or source on this computer.
/// Saved to the global `ui-prefs.toml` (`syncDismissed`, per ledger), never
/// to the shared `ledgeline.toml`.
pub(crate) async fn dismiss_route(
    State(state): State<AppState>,
    payload: Result<Json<DismissBody>, JsonRejection>,
) -> Result<Response, SyncReply> {
    let body = json_body(payload)?;
    let worker = state.clone();
    blocking(move || {
        if !matches!(body.kind.as_str(), "connection" | "source") {
            return Err(AppError::BadRequest(
                "`kind` is \"connection\" or \"source\"".to_string(),
            ));
        }
        let safe = (1..=64).contains(&body.id.len())
            && body
                .id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'));
        if !safe {
            return Err(AppError::BadRequest(format!("{:?} isn't an id", body.id)));
        }
        let entry = dismissed_key(&body.kind, &body.id);
        let mut list = dismissed_list(&worker);
        list.retain(|item| *item != entry);
        if body.dismissed {
            list.push(entry);
        }
        let patch = crate::ui_prefs::Patch::from_json(
            crate::ui_prefs::SCHEMA,
            &serde_json::json!({ crate::ui_prefs::SYNC_DISMISSED: list }),
        )
        .map_err(AppError::from)?;
        crate::ui_prefs::apply(&worker, &patch)?;
        Ok(())
    })
    .await?;
    Ok(ok())
}

/// The `/api/sync/sources/*` and `/api/sync/dismiss` routes.
pub(crate) fn routes() -> axum::Router<AppState> {
    use axum::routing::{get, post};
    axum::Router::new()
        .route("/api/sync/sources", post(create_route))
        .route("/api/sync/sources/files", get(files_route))
        .route("/api/sync/sources/apple-rules", post(apple_rules_route))
        .route(
            "/api/sync/sources/{id}",
            axum::routing::patch(patch_route).delete(delete_route),
        )
        .route("/api/sync/sources/{id}/run", post(run_route))
        .route("/api/sync/sources/{id}/approve", post(approve_route))
        .route("/api/sync/sources/{id}/use-ids", post(use_ids_route))
        .route("/api/sync/dismiss", post(dismiss_route))
}
