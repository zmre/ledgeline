//! The block editor and report creation: thin routes
//! over `reporter_core::edit`. Every write is Revision-checked: the client
//! echoes the `revision` token it read, and a report changed since answers
//! `409`. The watcher sees each write and sends `changed`, as for any edit.
//!
//! | Route | Answers |
//! | --- | --- |
//! | `GET /api/editor/schema` | commands, flags, display types and their options, period presets |
//! | `GET /api/editor/report?path=` | the report's text, revision token, blocks and sections |
//! | `PUT /api/editor/report` | `{path, text, revision}`: the source view saves the whole text |
//! | `POST /api/editor/inspect` | `{path, body}`: the body's source, displays, warnings, form, error, id |
//! | `POST /api/editor/source` | `{form}`: the source a builder form makes, and the validator's error |
//! | `POST /api/editor/preview` | `{path, id?, body, width?}`: the block rendered as it would be saved |
//! | `POST /api/editor/thumbnails` | `{path, id?, body, width?}`: the block's data in every display type |
//! | `PUT /api/editor/block` | `{path, id, body, revision}`: save one block (and its snapshot) |
//! | `POST /api/editor/block` | `{path, after?, body, placement?, revision}`: add a block |
//! | `POST /api/editor/block/delete` | `{path, id, revision}` |
//! | `POST /api/editor/block/move` | `{path, id, direction, revision}` or `{path, from, to, revision}` (sections) |
//! | `GET /api/editor/new?path=` | presets, the gallery, starters and tracker blocks for the books |
//! | `POST /api/editor/new` | `{kind: preset\|gallery\|starter, id, title?, folder?, path?}`: a new report |
//! | `POST /api/editor/duplicate` | `{path}`: a copy beside it |
//! | `GET /api/editor/trackers?path=` | one-click blocks, one per tracker |
//! | `GET /api/editor/ready?path=` | `{blocks, tags}`: ready-made blocks of the books' spending, and the tags to group it by |
//! | `GET /api/editor/pivots?path=` | `--pivot` choices: hledger's fields and the books' tags |
//! | `POST /api/editor/snapshots` | `{path}`: run every block and embed its snapshot (`R`) |
//! | `POST /api/editor/args/delete` | `{path}`: delete an args file a save reported `unused` (checked again) |
//!
//! A save never deletes an args file: its answer lists the ones it stopped
//! using that nothing else in the folder names (`unused`), and the user
//! deletes them, or not, with `args/delete`.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use axum::extract::rejection::JsonRejection;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use ledgeline_core::model::Journal;
use ledgeline_core::suggest::is_app_tag;
use ledgeline_core::vault::{Revision, VaultPath};
use ledgeline_shell::security::no_store_json;
use reporter_core::blocks::{KINDS, KindId};
use reporter_core::edit::create::{
    self, Found, Preset, file_name_for, gallery_copy, preset_text, starter_text, starters,
    tracker_blocks,
};
use reporter_core::edit::frontmatter::relative_entry;
use reporter_core::edit::ready::{Spending, ready_blocks};
use reporter_core::edit::source::{self, SourceForm};
use reporter_core::edit::store::{self, Opened, Outside, Saved, StoreError};
use reporter_core::edit::{self, Direction, EditError, Edited, Placement};
use reporter_core::grammar::{hashed_id, normalise};
use reporter_core::report::{SnapshotImages, SnapshotMode};
use reporter_core::snapshot::{self, Outcome, Request, resolve_images};
use reporter_core::track::{Source, TagIndex, Tracker};
use reporter_core::{BlockBody, DataTable, Inputs, RenderContext, Report, ThemeMode, render_block};
use serde::Deserialize;
use serde_json::{Value, json};

use super::api::{ApiError, ApiResult, blocking, body, open_folder};
use super::blocks::{self, Engines, Selector, WIDTH_RANGE, local_today, render_report};
use super::folder::OpenFolder;
use super::{AppState, prefs};

/// The editor's routes (merged into the token routes).
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/editor/schema", get(schema))
        .route(
            "/api/editor/report",
            get(report_source).put(save_report_source),
        )
        .route("/api/editor/inspect", post(inspect))
        .route("/api/editor/source", post(build_source))
        .route("/api/editor/preview", post(preview))
        .route("/api/editor/thumbnails", post(thumbnails))
        .route("/api/editor/block", post(add_block).put(save_block))
        .route("/api/editor/block/delete", post(delete_block))
        .route("/api/editor/block/move", post(move_block))
        .route("/api/editor/new", get(new_options).post(new_report))
        .route("/api/editor/duplicate", post(duplicate))
        .route("/api/editor/trackers", get(trackers))
        .route("/api/editor/ready", get(ready))
        .route("/api/editor/pivots", get(pivots))
        .route("/api/editor/snapshots", post(refresh_snapshots))
        .route("/api/editor/args/delete", post(delete_args))
        .merge(super::authoring::routes())
}

// ---- errors and shared steps ------------------------------------------------
// `pub(super)` so the layout editor's routes (layout.rs)
// share these steps.

pub(super) fn store_error(error: StoreError) -> ApiError {
    match error {
        StoreError::Changed(_) | StoreError::Exists(_) | StoreError::InUse(..) => {
            ApiError::status(StatusCode::CONFLICT, error.to_string())
        }
        StoreError::Edit(EditError::NoBlock(_)) => {
            ApiError::status(StatusCode::NOT_FOUND, error.to_string())
        }
        StoreError::Refused(_) => ApiError::status(StatusCode::FORBIDDEN, error.to_string()),
        StoreError::Io { .. } => ApiError::internal(error.to_string()),
        StoreError::Edit(_) | StoreError::BadPath(..) => ApiError::bad_request(error.to_string()),
    }
}

/// Why a report's snapshots weren't written.
#[derive(Debug)]
pub(super) enum EmbedFailure {
    /// The report couldn't be opened.
    Open(StoreError),
    /// Its snapshot markers are malformed.
    Markers(snapshot::EmbedError),
    /// The new text or its images couldn't be written.
    Write(snapshot::store::StoreError),
}

impl std::fmt::Display for EmbedFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Open(error) => error.fmt(f),
            Self::Markers(error) => error.fmt(f),
            Self::Write(error) => error.fmt(f),
        }
    }
}

fn embed_error(failure: EmbedFailure) -> ApiError {
    use snapshot::store::StoreError as SnapshotError;
    match failure {
        EmbedFailure::Open(error) => store_error(error),
        EmbedFailure::Write(SnapshotError::Changed(_)) => {
            ApiError::status(StatusCode::CONFLICT, failure.to_string())
        }
        EmbedFailure::Write(SnapshotError::Refused(_)) => {
            ApiError::status(StatusCode::FORBIDDEN, failure.to_string())
        }
        EmbedFailure::Write(SnapshotError::Io { .. }) => ApiError::internal(failure.to_string()),
        EmbedFailure::Markers(_) | EmbedFailure::Write(SnapshotError::InTheWay { .. }) => {
            ApiError::bad_request(failure.to_string())
        }
    }
}

pub(super) fn edit_error(error: EditError) -> ApiError {
    store_error(StoreError::Edit(error))
}

/// The report at `path`, read now, if it is still the revision the client
/// read (`token`), or differs from it only where snapshot writes write (an
/// auto snapshot, Refresh snapshots: decisions 2026-12-09); else `409`.
/// Edits made from the answer find their block by id in the current text.
pub(super) fn opened(
    folder: &OpenFolder,
    path: &VaultPath,
    token: &str,
) -> Result<Opened, ApiError> {
    opened_from(folder, path, token).map(|(opened, _)| opened)
}

/// [`opened`], and the text the client read when it was not the current one
/// (the save was rebased over a snapshot write): a whole-text save carries
/// the draft over with [`edit::rebase::rebase_text`].
pub(super) fn opened_from(
    folder: &OpenFolder,
    path: &VaultPath,
    token: &str,
) -> Result<(Opened, Option<Arc<str>>), ApiError> {
    let opened = store::open(folder.report_root(), path).map_err(store_error)?;
    if opened.revision.token() == token {
        return Ok((opened, None));
    }
    match folder.served().recall(path, token) {
        Some(base) if edit::rebase::differs_only_in_snapshots(&base, &opened.text) => {
            Ok((opened, Some(base)))
        }
        _ => Err(store_error(StoreError::Changed(path.to_string()))),
    }
}

/// Hand `opened` to an editor: remembered, so a later save can tell a
/// snapshot write from a conflict.
pub(super) fn served(folder: &OpenFolder, path: &VaultPath, opened: &Opened) -> String {
    let token = opened.revision.token();
    folder.served().remember(path, &token, &opened.text);
    token
}

fn served_revision(folder: &OpenFolder, path: &VaultPath, opened: Opened) -> Revision {
    served(folder, path, &opened);
    opened.revision
}

/// Write an edit and answer what it did.
pub(super) fn write(
    folder: &OpenFolder,
    path: &VaultPath,
    opened: &Opened,
    edited: &Edited,
) -> Result<Saved, ApiError> {
    let saved = store::save(
        folder.report_root(),
        path,
        opened,
        edited,
        Outside::WriteThrough,
    )
    .map_err(store_error)?;
    // An editor that stays open continues from the written revision.
    if let Some(revision) = &saved.revision {
        folder
            .served()
            .remember(path, &revision.token(), &edited.text);
    }
    Ok(saved)
}

pub(super) fn saved_json(path: &VaultPath, saved: &Saved, snapshot: Option<String>) -> Value {
    json!({
        "path": path.to_string(),
        "id": saved.id,
        "revision": saved.revision.as_ref().map(ledgeline_core::vault::Revision::token),
        "snapshotsRemoved": saved.snapshots_removed.iter().map(ToString::to_string).collect::<Vec<_>>(),
        "unused": saved.args_unused.iter().map(ToString::to_string).collect::<Vec<_>>(),
        "snapshot": snapshot,
    })
}

/// After a write the route made itself: MBR and every listener learn of it
/// now, not when the watcher settles.
pub(super) async fn announce((folder, path): &(Arc<OpenFolder>, VaultPath), written: bool) {
    if written {
        folder.wrote(&[path]).await;
    }
}

// ---- reading ----------------------------------------------------------------

async fn schema() -> ApiResult {
    Ok(no_store_json(json!(source::schema())))
}

#[derive(Deserialize)]
struct PathQuery {
    path: Option<String>,
}

async fn report_source(State(state): State<AppState>, Query(query): Query<PathQuery>) -> ApiResult {
    let folder = open_folder(&state)?;
    let path = blocks::report_path(query.path.as_deref().unwrap_or_default())?;
    blocking(move || {
        let opened = store::open(folder.report_root(), &path).map_err(store_error)?;
        let revision = served(&folder, &path, &opened);
        let report = Report::parse(&opened.text);
        let blocks: Vec<Value> = report
            .blocks
            .iter()
            .map(|b| {
                json!({
                    "id": b.id,
                    "ordinal": b.ordinal,
                    "section": b.section,
                    "line": b.line,
                    "body": b.body_text,
                    "nested": b.nested,
                    "snapshot": report.snapshot(&b.id).is_some(),
                })
            })
            .collect();
        Ok(no_store_json(json!({
            "path": path.to_string(),
            "text": opened.text,
            "revision": revision,
            "blocks": blocks,
            "sections": report.sections.len(),
            "gridTemplate": report.frontmatter.grid_template,
            "style": report.frontmatter.style,
        })))
    })
    .await
}

#[derive(Deserialize)]
struct SourceBody {
    path: String,
    text: String,
    revision: String,
}

async fn save_report_source(
    State(state): State<AppState>,
    payload: Result<Json<SourceBody>, JsonRejection>,
) -> ApiResult {
    let SourceBody {
        path,
        text,
        revision,
    } = body(payload)?;
    let folder = open_folder(&state)?;
    let path = blocks::report_path(&path)?;
    let written = (Arc::clone(&folder), path.clone());
    let answer = blocking(move || {
        let (opened, base) = opened_from(&folder, &path, &revision)?;
        // After a snapshot write: the user's text, with the new snapshots
        // wherever the user left the old ones as they were.
        let text = match base {
            Some(base) => edit::rebase::rebase_text(&base, &text, &opened.text)
                .ok_or_else(|| store_error(StoreError::Changed(path.to_string())))?,
            None => text,
        };
        let edited = Edited { text, id: None };
        let saved = write(&folder, &path, &opened, &edited)?;
        Ok(no_store_json(saved_json(&path, &saved, None)))
    })
    .await;
    announce(&written, answer.is_ok()).await;
    answer
}

#[derive(Deserialize)]
struct InspectBody {
    path: String,
    body: String,
}

async fn inspect(
    State(state): State<AppState>,
    payload: Result<Json<InspectBody>, JsonRejection>,
) -> ApiResult {
    let InspectBody { path, body: text } = body(payload)?;
    let folder = open_folder(&state)?;
    let path = blocks::report_path(&path)?;
    blocking(move || {
        let parsed = BlockBody::parse(&text);
        let read = source::read(&parsed.source, &folder.report_root().args(&path));
        let displays: Vec<Value> = parsed
            .displays
            .iter()
            .map(|d| {
                json!({
                    "type": d.kind.map_or(d.type_name.as_str(), |k| k.name),
                    "known": d.kind.is_some(),
                    "line": d.line,
                    "options": d.options.iter().map(|o| json!({"key": o.key, "value": o.value})).collect::<Vec<_>>(),
                })
            })
            .collect();
        let id = parsed
            .explicit_id
            .clone()
            .unwrap_or_else(|| hashed_id(&normalise(&text)));
        Ok(no_store_json(json!({
            "source": parsed.source,
            "displays": displays,
            "warnings": parsed.warnings.iter().map(ToString::to_string).collect::<Vec<_>>(),
            "form": read.form,
            "error": read.error,
            "id": id,
        })))
    })
    .await
}

#[derive(Deserialize)]
struct BuildBody {
    form: SourceForm,
}

async fn build_source(payload: Result<Json<BuildBody>, JsonRejection>) -> ApiResult {
    let BuildBody { form } = body(payload)?;
    Ok(no_store_json(json!(source::build(&form))))
}

#[derive(Deserialize)]
struct PreviewBody {
    path: String,
    id: Option<String>,
    body: String,
    width: Option<u32>,
}

/// The report's text with `body` in block `id` (or appended), and the
/// block's id there.
fn with_body(text: &str, id: Option<&str>, body: &str) -> Result<Edited, ApiError> {
    match id {
        Some(id) => edit::rewrite_block_edit(text, id, body),
        None => edit::insert_block(text, None, body, Placement::Inline),
    }
    .map_err(edit_error)
}

async fn preview(
    State(state): State<AppState>,
    payload: Result<Json<PreviewBody>, JsonRejection>,
) -> ApiResult {
    let PreviewBody {
        path,
        id,
        body: text,
        width,
    } = body(payload)?;
    let folder = open_folder(&state)?;
    let path = blocks::report_path(&path)?;
    let engines = state.engines();
    blocking(move || {
        let opened = store::open(folder.report_root(), &path).map_err(store_error)?;
        let edited = with_body(&opened.text, id.as_deref(), &text)?;
        let report = Report::parse(&edited.text);
        let id = edited
            .id
            .ok_or_else(|| ApiError::internal("the block has no id"))?;
        let mut rendered = render_report(
            &folder,
            &engines,
            &path,
            &report,
            width,
            &blocks::Sizes::default(),
            &Selector::Id(id),
        )?;
        let block = rendered
            .blocks
            .pop()
            .ok_or_else(|| ApiError::internal("no block was rendered"))?;
        Ok(no_store_json(json!(block)))
    })
    .await
}

/// A block's table and the context to draw it with.
fn table_for(
    folder: &OpenFolder,
    engines: &Engines,
    path: &VaultPath,
    report: &Report,
    id: &str,
    theme: ThemeMode,
    width: Option<u32>,
) -> Result<(DataTable, RenderContext), String> {
    let root = folder.report_root();
    let block = report.block(id).ok_or("the block is gone")?;
    let journals = root
        .resolve_journals(path, &report.frontmatter)
        .map_err(|e| e.to_string())?;
    let inputs = folder.inputs(&journals.paths).map_err(|e| e.to_string())?;
    let spec = block
        .body
        .data_spec(&root.args(path))
        .map_err(|e| e.to_string())?;
    let table = engines.run(&spec, &inputs)?;
    let (hints, _) = inputs.account_hints();
    let ctx = RenderContext {
        width: width
            .unwrap_or(reporter_core::render::DEFAULT_WIDTH)
            .clamp(WIDTH_RANGE.0, WIDTH_RANGE.1),
        templates: root.block_templates(path, &block.body),
        theme,
        today: Some(local_today()),
        hints,
        ..RenderContext::new(block.id.clone())
    };
    Ok((table, ctx))
}

/// Thumbnails keep at most this much HTML (a table's first rows show).
const MAX_THUMB_HTML: usize = 16 * 1024;

async fn thumbnails(
    State(state): State<AppState>,
    payload: Result<Json<PreviewBody>, JsonRejection>,
) -> ApiResult {
    let PreviewBody {
        path,
        id,
        body: text,
        width,
    } = body(payload)?;
    let folder = open_folder(&state)?;
    let path = blocks::report_path(&path)?;
    let engines = state.engines();
    blocking(move || {
        let opened = store::open(folder.report_root(), &path).map_err(store_error)?;
        let edited = with_body(&opened.text, id.as_deref(), &text)?;
        let report = Report::parse(&edited.text);
        let id = edited
            .id
            .ok_or_else(|| ApiError::internal("the block has no id"))?;
        let (table, ctx) = match table_for(
            &folder,
            &engines,
            &path,
            &report,
            &id,
            ThemeMode::Live,
            Some(width.unwrap_or(240)),
        ) {
            Ok(found) => found,
            Err(error) => return Ok(no_store_json(json!({"error": error, "kinds": []}))),
        };
        let source = report
            .block(&id)
            .map(|b| b.body.source.clone())
            .unwrap_or_default();
        let kinds: Vec<Value> = KINDS
            .iter()
            .filter(|k| k.id != KindId::Template)
            .map(|kind| {
                let body = BlockBody::parse(&format!("{source}\n\n{}\n", kind.name));
                let ctx = RenderContext {
                    id: format!("{id}-thumb-{}", kind.name.to_ascii_lowercase()),
                    ..ctx.clone()
                };
                let render = render_block(&body, &table, &ctx);
                let html: String = render
                    .parts
                    .iter()
                    .filter_map(|p| p.html.as_deref())
                    .collect();
                let warnings: Vec<String> = render
                    .parts
                    .iter()
                    .flat_map(|p| &p.warnings)
                    .map(ToString::to_string)
                    .collect();
                json!({
                    "kind": kind.name,
                    "svg": render.svg,
                    "html": (!html.is_empty() && html.len() <= MAX_THUMB_HTML).then_some(html),
                    "warnings": warnings,
                })
            })
            .collect();
        Ok(no_store_json(json!({"error": null, "kinds": kinds})))
    })
    .await
}

// ---- writing blocks ---------------------------------------------------------

#[derive(Deserialize)]
struct SaveBlockBody {
    path: String,
    id: String,
    body: String,
    revision: String,
}

async fn save_block(
    State(state): State<AppState>,
    payload: Result<Json<SaveBlockBody>, JsonRejection>,
) -> ApiResult {
    let SaveBlockBody {
        path,
        id,
        body: text,
        revision,
    } = body(payload)?;
    let folder = open_folder(&state)?;
    let path = blocks::report_path(&path)?;
    let engines = state.engines();
    let written = (Arc::clone(&folder), path.clone());
    let answer = blocking(move || {
        let prefs = snapshot_prefs(&state);
        let opened = opened(&folder, &path, &revision)?;
        let had_snapshot = Report::parse(&opened.text).snapshot(&id).is_some();
        let edited = edit::rewrite_block_edit(&opened.text, &id, &text).map_err(edit_error)?;
        let mut saved = write(&folder, &path, &opened, &edited)?;
        let note = if had_snapshot || wants_snapshots(&edited.text, prefs.mode.as_deref()) {
            let new_id = saved.id.clone();
            refresh_snapshot(
                &folder,
                &engines,
                &path,
                new_id.as_deref(),
                prefs.images,
                &mut saved,
            )
        } else {
            None
        };
        Ok(no_store_json(saved_json(&path, &saved, note)))
    })
    .await;
    announce(&written, answer.is_ok()).await;
    answer
}

/// The snapshot keys of the global UI prefs, read once per request.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct SnapshotPrefs {
    /// `reporter.snapshots` (`off`, `on-save`, `auto`).
    pub mode: Option<String>,
    /// `reporter.snapshot-images`: the last fallback before `inline`, after
    /// the report's frontmatter and a hand-made `ledgeline.toml`.
    pub images: Option<SnapshotImages>,
}

/// The snapshot keys from the UI prefs.
pub(crate) fn snapshot_prefs(state: &AppState) -> SnapshotPrefs {
    let current = prefs::current(state);
    let all = current.prefs();
    let read = |key: &str| {
        all.get(format!("reporter.{key}"))
            .or_else(|| all.get("reporter").and_then(|r| r.get(key)))
            .and_then(Value::as_str)
            .map(str::to_string)
    };
    SnapshotPrefs {
        mode: read("snapshots"),
        images: match read("snapshot-images").as_deref() {
            Some("inline") => Some(SnapshotImages::Inline),
            Some("files") => Some(SnapshotImages::Files),
            _ => None,
        },
    }
}

/// Whether saves write snapshots: the report's `snapshots:`, else the pref.
pub(super) fn wants_snapshots(text: &str, pref: Option<&str>) -> bool {
    match Report::parse(text).frontmatter.snapshots {
        Some(mode) => mode != SnapshotMode::Off,
        None => matches!(pref, Some("on-save" | "auto")),
    }
}

/// Run the saved block and embed its snapshot region (only that block's),
/// Revision-checked like the CLI's `embed`. A failure is a note: the block
/// itself is saved.
fn refresh_snapshot(
    folder: &OpenFolder,
    engines: &Engines,
    path: &VaultPath,
    id: Option<&str>,
    images: Option<SnapshotImages>,
    saved: &mut Saved,
) -> Option<String> {
    let id = id?;
    embed_blocks(folder, engines, path, Some(id), images, saved)
        .err()
        .map(|why| format!("the block is saved, but its snapshot isn't: {why}"))
}

/// Run block `only` (or every block) and embed the snapshots, as the CLI's
/// `embed` does; the report's new revision goes into `saved`. `images`: the
/// UI pref's image mode, used when the report and the folder don't say.
/// Whether the report or an image file of it changed.
pub(super) fn embed_blocks(
    folder: &OpenFolder,
    engines: &Engines,
    path: &VaultPath,
    only: Option<&str>,
    images: Option<SnapshotImages>,
    saved: &mut Saved,
) -> Result<bool, EmbedFailure> {
    let root = folder.report_root();
    let opened = store::open(root, path).map_err(EmbedFailure::Open)?;
    let report = Report::parse(&opened.text);
    let mut outcomes = BTreeMap::new();
    for block in report
        .blocks
        .iter()
        .filter(|b| only.is_none_or(|id| b.id == id))
    {
        let outcome = match table_for(
            folder,
            engines,
            path,
            &report,
            &block.id,
            ThemeMode::Snapshot,
            None,
        ) {
            Ok((table, ctx)) => Outcome::rendered(render_block(&block.body, &table, &ctx), table),
            Err(error) => Outcome::Failed(error),
        };
        outcomes.insert(block.id.clone(), outcome);
    }
    let stem = snapshot::store::report_stem(path).unwrap_or_default();
    let now = || {
        chrono::Local::now()
            .format("%Y-%m-%dT%H:%M:%S%:z")
            .to_string()
    };
    let embedded = snapshot::embed(
        &report,
        &outcomes,
        &Request {
            images: resolve_images(&report, root, images),
            report_stem: &stem,
            now: &now,
        },
    )
    .map_err(EmbedFailure::Markers)?;
    let mut changes = snapshot::Changes::default();
    snapshot::write(root, path, &opened.revision, &embedded, false, &mut changes)
        .map_err(EmbedFailure::Write)?;
    if embedded.changed {
        saved.revision = store::open(root, path)
            .ok()
            .map(|o| served_revision(folder, path, o));
    }
    Ok(!changes.is_empty())
}

#[derive(Deserialize)]
struct SnapshotsBody {
    path: String,
}

async fn refresh_snapshots(
    State(state): State<AppState>,
    payload: Result<Json<SnapshotsBody>, JsonRejection>,
) -> ApiResult {
    let SnapshotsBody { path } = body(payload)?;
    let folder = open_folder(&state)?;
    let path = blocks::report_path(&path)?;
    let engines = state.engines();
    let written = (Arc::clone(&folder), path.clone());
    let (changed, answer) = blocking(move || {
        let images = snapshot_prefs(&state).images;
        let mut saved = Saved::default();
        let changed = embed_blocks(&folder, &engines, &path, None, images, &mut saved)
            .map_err(embed_error)?;
        let answer = no_store_json(json!({
            "path": path.to_string(),
            "changed": changed,
            "revision": saved.revision.as_ref().map(ledgeline_core::vault::Revision::token),
        }));
        Ok((changed, answer))
    })
    .await?;
    announce(&written, changed).await;
    Ok(answer)
}

#[derive(Deserialize)]
struct ArgsDeleteBody {
    path: String,
}

/// The user's Delete on a save's "no longer used" notice: the args file goes
/// only if it is still an `.args` regular file inside the folder, reached
/// through no link, that nothing in the folder names (`409` with the reason
/// otherwise).
async fn delete_args(
    State(state): State<AppState>,
    payload: Result<Json<ArgsDeleteBody>, JsonRejection>,
) -> ApiResult {
    let ArgsDeleteBody { path } = body(payload)?;
    let folder = open_folder(&state)?;
    let removed = blocking({
        let folder = Arc::clone(&folder);
        move || store::remove_unused_args(folder.report_root(), &path).map_err(store_error)
    })
    .await?;
    folder.wrote(&[&removed]).await;
    Ok(no_store_json(json!({ "removed": removed.to_string() })))
}

#[derive(Deserialize)]
struct AddBlockBody {
    path: String,
    after: Option<String>,
    body: String,
    placement: Option<String>,
    revision: String,
}

async fn add_block(
    State(state): State<AppState>,
    payload: Result<Json<AddBlockBody>, JsonRejection>,
) -> ApiResult {
    let AddBlockBody {
        path,
        after,
        body: text,
        placement,
        revision,
    } = body(payload)?;
    let placement = match placement.as_deref() {
        None | Some("auto") => Placement::Auto,
        Some("inline") => Placement::Inline,
        Some("section") => Placement::Section,
        Some(other) => {
            return Err(ApiError::bad_request(format!(
                "placement `{other}`: expected auto, inline or section"
            )));
        }
    };
    let folder = open_folder(&state)?;
    let path = blocks::report_path(&path)?;
    let written = (Arc::clone(&folder), path.clone());
    let answer = blocking(move || {
        let opened = opened(&folder, &path, &revision)?;
        let edited = edit::insert_block(&opened.text, after.as_deref(), &text, placement)
            .map_err(edit_error)?;
        let saved = write(&folder, &path, &opened, &edited)?;
        Ok(no_store_json(saved_json(&path, &saved, None)))
    })
    .await;
    announce(&written, answer.is_ok()).await;
    answer
}

#[derive(Deserialize)]
struct BlockRef {
    path: String,
    id: Option<String>,
    direction: Option<String>,
    from: Option<usize>,
    to: Option<usize>,
    revision: String,
}

async fn delete_block(
    State(state): State<AppState>,
    payload: Result<Json<BlockRef>, JsonRejection>,
) -> ApiResult {
    let BlockRef {
        path, id, revision, ..
    } = body(payload)?;
    let id = id.ok_or_else(|| ApiError::bad_request("name the block: `id`"))?;
    let folder = open_folder(&state)?;
    let path = blocks::report_path(&path)?;
    let written = (Arc::clone(&folder), path.clone());
    let answer = blocking(move || {
        let opened = opened(&folder, &path, &revision)?;
        let edited = edit::delete_block(&opened.text, &id).map_err(edit_error)?;
        let saved = write(&folder, &path, &opened, &edited)?;
        Ok(no_store_json(saved_json(&path, &saved, None)))
    })
    .await;
    announce(&written, answer.is_ok()).await;
    answer
}

async fn move_block(
    State(state): State<AppState>,
    payload: Result<Json<BlockRef>, JsonRejection>,
) -> ApiResult {
    let BlockRef {
        path,
        id,
        direction,
        from,
        to,
        revision,
    } = body(payload)?;
    let folder = open_folder(&state)?;
    let path = blocks::report_path(&path)?;
    let written = (Arc::clone(&folder), path.clone());
    let answer = blocking(move || {
        let opened = opened(&folder, &path, &revision)?;
        let edited = match (id, direction.as_deref(), from, to) {
            (Some(id), Some("up"), _, _) => edit::move_block(&opened.text, &id, Direction::Up),
            (Some(id), Some("down"), _, _) => edit::move_block(&opened.text, &id, Direction::Down),
            (_, _, Some(from), Some(to)) => edit::move_section(&opened.text, from, to),
            _ => {
                return Err(ApiError::bad_request(
                    "say what moves: `id` and `direction` (up or down), or sections `from` and `to`",
                ));
            }
        }
        .map_err(edit_error)?;
        let saved = write(&folder, &path, &opened, &edited)?;
        Ok(no_store_json(saved_json(&path, &saved, None)))
    })
    .await;
    announce(&written, answer.is_ok()).await;
    answer
}

// ---- new reports --------------------------------------------------------------

/// The books a new report (or the report at `context`) reads, and the
/// first journal inside the folder (what `journal:` names).
fn books(folder: &OpenFolder, context: Option<&VaultPath>) -> (Found, Option<VaultPath>) {
    let (found, first, _) = books_and_tags(folder, context);
    (found, first)
}

/// What the journals of `inputs` hold between them.
fn found_in(inputs: &Inputs) -> Found {
    let mut all = Found::default();
    let mut trackers: BTreeMap<String, Tracker> = BTreeMap::new();
    let mut repos = BTreeSet::new();
    for parsed in inputs.parsed() {
        let found = Found::read(&parsed.journal);
        all.expenses = all.expenses.or(found.expenses);
        all.income = all.income.or(found.income);
        all.money |= found.money;
        repos.extend(found.repos);
        for tracker in found.trackers {
            // An account in two journals: what a `track:` tag says beats what
            // its postings suggest, then the journal that uses it more.
            let rank = |t: &Tracker| (!matches!(t.source, Source::Inferred(_)), t.usage.postings);
            match trackers.get(&tracker.account) {
                Some(kept) if rank(kept) >= rank(&tracker) => {}
                _ => {
                    trackers.insert(tracker.account.clone(), tracker);
                }
            }
        }
    }
    all.trackers = trackers.into_values().collect();
    all.repos = repos.into_iter().collect();
    all
}

/// hledger's own `--pivot` fields, offered before the books' tags.
const PIVOT_FIELDS: &[&str] = &[
    "payee",
    "description",
    "code",
    "status",
    "acct",
    "note",
    "cur",
];

/// The journals a new report (or the report at `context`) reads.
fn journals(folder: &OpenFolder, context: Option<&VaultPath>) -> Vec<VaultPath> {
    let root = folder.report_root();
    context
        .and_then(|path| {
            let report = root.load(path).ok()?;
            root.resolve_journals(path, &report.frontmatter).ok()
        })
        .map(|j| j.paths)
        .or_else(|| {
            let local = folder.journal()?;
            let relative = local.strip_prefix(folder.root()).ok()?;
            VaultPath::new(&relative.to_string_lossy().replace('\\', "/"))
                .ok()
                .map(|p| vec![p])
        })
        .or_else(|| {
            let scratch = VaultPath::new("new.md").ok()?;
            root.resolve_journals(&scratch, &reporter_core::report::Frontmatter::default())
                .ok()
                .map(|j| j.paths)
        })
        .unwrap_or_default()
}

/// [`books`], and the tag names the books use (most used first), for the
/// builder's pivot field ("pivot from the tag index").
pub(super) fn books_and_tags(
    folder: &OpenFolder,
    context: Option<&VaultPath>,
) -> (Found, Option<VaultPath>, Vec<String>) {
    let journals = journals(folder, context);
    let parsed = folder.inputs(&journals).ok();
    let found = parsed.as_deref().map(found_in).unwrap_or_default();
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for journal in parsed.iter().flat_map(|inputs| inputs.parsed()) {
        for (_, tags) in TagIndex::build(&journal.journal).accounts() {
            for name in tags.names.iter().filter(|tag| !is_app_tag(&tag.name)) {
                *counts.entry(name.name.clone()).or_default() += name.count;
            }
        }
    }
    let mut tags: Vec<(String, usize)> = counts.into_iter().collect();
    tags.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let first = journals.into_iter().find(|j| !j.is_outside());
    (
        found,
        first,
        tags.into_iter().map(|(name, _)| name).collect(),
    )
}

async fn pivots(State(state): State<AppState>, Query(query): Query<PathQuery>) -> ApiResult {
    let folder = open_folder(&state)?;
    let context = query.path.as_deref().map(blocks::report_path).transpose()?;
    blocking(move || {
        let (_, _, tags) = books_and_tags(&folder, context.as_ref());
        Ok(no_store_json(json!({"fields": PIVOT_FIELDS, "tags": tags})))
    })
    .await
}

async fn new_options(State(state): State<AppState>, Query(query): Query<PathQuery>) -> ApiResult {
    let folder = open_folder(&state)?;
    let context = query.path.as_deref().map(blocks::report_path).transpose()?;
    blocking(move || {
        let (found, journal) = books(&folder, context.as_ref());
        let presets: Vec<Value> = Preset::ALL
            .iter()
            .map(|p| json!({"id": p.id(), "label": p.label(), "grid": p.grid_template()}))
            .collect();
        Ok(no_store_json(json!({
            "presets": presets,
            "gallery": create::GALLERY,
            "starters": starters(&found),
            "trackers": tracker_blocks(&found),
            "journal": journal.map(|j| j.to_string()),
        })))
    })
    .await
}

#[derive(Deserialize)]
struct NewBody {
    kind: String,
    id: String,
    title: Option<String>,
    folder: Option<String>,
    path: Option<String>,
    /// The journals the New report dialog ticked
    /// (root-relative); written relative to the report. `[]` writes none.
    journals: Option<Vec<String>>,
    /// The file name the dialog shows (from the title, editable).
    name: Option<String>,
}

/// A report file name as the dialog sends it: `.md` added when missing, and
/// a `.MD`/`.Md` extension written `.md` (the folder lists `*.md` only).
fn report_file_name(name: &str) -> String {
    let name = name.trim();
    if name.len() >= 3 && name.is_char_boundary(name.len() - 3) {
        let (stem, extension) = name.split_at(name.len() - 3);
        if extension.eq_ignore_ascii_case(".md") {
            return format!("{stem}.md");
        }
    }
    format!("{name}.md")
}

/// A title as one line: line breaks and other control characters become
/// spaces, runs of whitespace one space, the ends trimmed. A title is one
/// `title:` line in the frontmatter and one heading on screen.
fn one_line_title(title: &str) -> String {
    title
        .split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

async fn new_report(
    State(state): State<AppState>,
    payload: Result<Json<NewBody>, JsonRejection>,
) -> ApiResult {
    let NewBody {
        kind,
        id,
        title,
        folder: dir,
        path,
        journals: picked,
        name: file_name,
    } = body(payload)?;
    let picked = picked
        .as_deref()
        .map(super::authoring::chosen)
        .transpose()?;
    let folder = open_folder(&state)?;
    let context = path.as_deref().map(blocks::report_path).transpose()?;
    let dir = match dir.as_deref().map(|d| d.trim_matches('/')) {
        Some("") => VaultPath::root(),
        Some(d) => {
            VaultPath::new(d).map_err(|e| ApiError::bad_request(format!("folder {d}: {e}")))?
        }
        None => context
            .as_ref()
            .and_then(VaultPath::parent)
            .unwrap_or_default(),
    };
    let written = Arc::clone(&folder);
    let answer = blocking(move || {
        let (found, journal) = match &picked {
            // The books the author ticked.
            Some(paths) => {
                let found = folder
                    .inputs(paths)
                    .ok()
                    .map(|inputs| found_in(&inputs))
                    .unwrap_or_default();
                (found, None)
            }
            None => books(&folder, context.as_ref()),
        };
        let entry = journal.map(|j| relative_entry(dir.as_str(), j.as_str()));
        let (text, name) = match kind.as_str() {
            "preset" => {
                let preset = Preset::from_id(&id)
                    .ok_or_else(|| ApiError::bad_request(format!("no preset `{id}`")))?;
                let title = title
                    .map(|t| one_line_title(&t))
                    .filter(|t| !t.is_empty())
                    .unwrap_or_else(|| "New report".to_string());
                (
                    preset_text(preset, &title, entry.as_deref(), &found),
                    file_name_for(&title),
                )
            }
            "gallery" => {
                let sample = create::sample(&id)
                    .ok_or_else(|| ApiError::bad_request(format!("no gallery report `{id}`")))?;
                (
                    gallery_copy(sample, entry.as_deref()).map_err(edit_error)?,
                    format!("{}.md", sample.id),
                )
            }
            "starter" => {
                let text = starter_text(&id, entry.as_deref(), &found).ok_or_else(|| {
                    ApiError::bad_request(format!("no starter `{id}` for these books"))
                })?;
                (text, format!("{id}.md"))
            }
            other => {
                return Err(ApiError::bad_request(format!(
                    "kind `{other}`: expected preset, gallery or starter"
                )));
            }
        };
        let text = match &picked {
            Some(paths) => reporter_core::edit::journal::set_entries(
                &text,
                &reporter_core::edit::journal::entries_for(&dir, paths),
            )
            .map_err(edit_error)?,
            None => text,
        };
        let name = file_name
            .as_deref()
            .filter(|n| !n.trim().is_empty())
            .map_or(name, report_file_name);
        let (made, revision) =
            store::create(folder.report_root(), &dir, &name, &text).map_err(store_error)?;
        Ok((
            made.clone(),
            no_store_json(json!({"path": made.to_string(), "revision": revision.token()})),
        ))
    })
    .await;
    match answer {
        Ok((made, response)) => {
            written.wrote(&[&made]).await;
            Ok(response)
        }
        Err(error) => Err(error),
    }
}

#[derive(Deserialize)]
struct DuplicateBody {
    path: String,
}

async fn duplicate(
    State(state): State<AppState>,
    payload: Result<Json<DuplicateBody>, JsonRejection>,
) -> ApiResult {
    let DuplicateBody { path } = body(payload)?;
    let folder = open_folder(&state)?;
    let path = blocks::report_path(&path)?;
    let written = Arc::clone(&folder);
    let (made, response) = blocking(move || {
        let (made, revision) =
            store::duplicate(folder.report_root(), &path).map_err(store_error)?;
        Ok((
            made.clone(),
            no_store_json(json!({"path": made.to_string(), "revision": revision.token()})),
        ))
    })
    .await?;
    // As a new report: the list and the watchers hear of it now.
    written.wrote(&[&made]).await;
    Ok(response)
}

async fn trackers(State(state): State<AppState>, Query(query): Query<PathQuery>) -> ApiResult {
    let folder = open_folder(&state)?;
    let context = query.path.as_deref().map(blocks::report_path).transpose()?;
    blocking(move || {
        let (found, _) = books(&folder, context.as_ref());
        Ok(no_store_json(json!(tracker_blocks(&found))))
    })
    .await
}

async fn ready(State(state): State<AppState>, Query(query): Query<PathQuery>) -> ApiResult {
    let folder = open_folder(&state)?;
    let context = query.path.as_deref().map(blocks::report_path).transpose()?;
    blocking(move || {
        let inputs = folder.inputs(&journals(&folder, context.as_ref())).ok();
        let books: Vec<&Journal> = inputs
            .iter()
            .flat_map(|inputs| inputs.parsed())
            .map(|parsed| &parsed.journal)
            .collect();
        Ok(no_store_json(json!(ready_blocks(&Spending::read(&books)))))
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_names_end_in_lower_case_md() {
        assert_eq!(report_file_name("q1"), "q1.md");
        assert_eq!(report_file_name(" q1.md "), "q1.md");
        assert_eq!(report_file_name("Q1.MD"), "Q1.md");
        assert_eq!(report_file_name("Q1.Md"), "Q1.md");
        assert_eq!(report_file_name("notes.txt"), "notes.txt.md");
        assert_eq!(report_file_name("é"), "é.md");
    }

    #[test]
    fn titles_are_one_line() {
        assert_eq!(one_line_title("Two\nlines"), "Two lines");
        assert_eq!(one_line_title("  a \r\n\t b\u{7}c "), "a b c");
        assert_eq!(one_line_title("\n"), "");
    }

    #[test]
    fn saves_write_snapshots_by_frontmatter_then_pref() {
        let on = "---\ntype: report\nsnapshots: on-save\n---\n";
        let off = "---\ntype: report\nsnapshots: off\n---\n";
        let none = "---\ntype: report\n---\n";
        assert!(wants_snapshots(on, None));
        assert!(!wants_snapshots(off, Some("auto")));
        assert!(wants_snapshots(none, Some("on-save")));
        assert!(!wants_snapshots(none, Some("off")));
        assert!(!wants_snapshots(none, None));
    }
}

#[cfg(test)]
#[path = "editor_tests.rs"]
mod router_tests;
