//! Reporter's API. Every body is `no-store` JSON; errors are
//! `{"error": "…", "code": "…"}` with a status.
//!
//! | Route | Auth | Answers |
//! | --- | --- | --- |
//! | `GET /api/version` | token | the app, its version, what the desktop can do, whether it can check for updates |
//! | `GET /api/update`, `POST /api/update/check` | token | the check for a newer release ([`super::update`]) |
//! | `POST /api/session` | token | the cookie report pages need ([`super::mbr`]) |
//! | `GET /api/folder` | token | the open folder's reports, or `{open: false}` |
//! | `GET /api/report?path=` | token | one report: journals, blocks, warnings |
//! | `PUT /api/view` | token | `{path, view}`: the view a report shows in (memory only) |
//! | `GET /api/events` | token | change events, server-sent ([`ledgeline_shell::events`]) |
//! | `GET`/`PATCH /api/ui-prefs` | token | theme, scale, `[reporter]` ([`super::prefs`]) |
//! | `POST /api/open` | token | `{path?}`: open a folder, a journal or a protected file (no path: the dialog); `{unlock: true}` when the unlock page asks for its password first |
//! | `POST /api/export/pdf` | token | `{path, to?}`: the report as PDF (desktop) |
//! | `POST /api/export/xlsx?name=` | token | the workbook's bytes, saved where the user picks (desktop) |
//! | `POST /api/companion/ledgeline` | token | `{path?}`: the books in Ledgeline (desktop) |
//! | `POST /api/blocks/render` | token or cookie | `{path, id? \| ordinal?, width?}`: one block |
//! | `POST /api/blocks/render-all` | token or cookie | `{path, width?, widths?}`: every block (`widths`: each its own, by ordinal) |
//! | `/api/editor/*` | token | the block editor and new reports ([`super::editor`]) |
//! | `/api/track/*`, `/api/accounts*` | token | Track and the accounts editor ([`super::track`]) |
//! | `/api/sync/status`, `POST /api/sync/now` | token | Sync now and its status ([`super::sync`]) |
//! | `GET /api/external-editor`, `POST /api/external-editor/open` | token | the external editor's status; `{path, block?}` opens a report in it ([`super::external_editor`]) |
//! | `/api/samples`, `/api/samples/open` | token | the sample folders; `{id}` writes one as of today and opens it ([`super::samples`]) |
//!
//! The two render routes take the page's session cookie because the widget
//! calls them from report pages, which never see the token. They are
//! JSON-only (`Content-Type: application/json`), and the cookie is
//! `SameSite=Strict`, so another site can't make a page call them.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::extract::rejection::JsonRejection;
use axum::extract::{DefaultBodyLimit, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Extension, Json, Router};
use ledgeline_core::ui_prefs::{Patch, UiPrefsError};
use ledgeline_shell::locked_books::{BooksHost as _, Page, is_protected_file};
use ledgeline_shell::security::no_store_json;
use serde::Deserialize;
use serde_json::{Value, json};

use super::blocks::{self, Missing, Selector};
use super::folder::{OpenFolder, Target};
use super::mbr::MbrGate;
use super::native::{PrintJob, answer};
use super::vault::View;
use super::{APP, AppState, prefs};

/// An API error: a status and a sentence.
#[derive(Debug)]
pub(crate) struct ApiError {
    status: StatusCode,
    message: String,
}

impl ApiError {
    pub(crate) fn status(status: StatusCode, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
        }
    }

    pub(crate) fn bad_request(message: impl Into<String>) -> Self {
        Self::status(StatusCode::BAD_REQUEST, message)
    }

    pub(crate) fn internal(message: impl Into<String>) -> Self {
        Self::status(StatusCode::INTERNAL_SERVER_ERROR, message)
    }

    fn unavailable(message: impl Into<String>) -> Self {
        Self::status(StatusCode::SERVICE_UNAVAILABLE, message)
    }

    /// Why, in words.
    pub(crate) fn into_message(self) -> String {
        self.message
    }

    fn code(&self) -> &'static str {
        match self.status {
            StatusCode::BAD_REQUEST => "bad-request",
            StatusCode::UNAUTHORIZED => "unauthorized",
            StatusCode::NOT_FOUND => "not-found",
            StatusCode::CONFLICT => "conflict",
            StatusCode::FORBIDDEN => "forbidden",
            StatusCode::SERVICE_UNAVAILABLE => "unavailable",
            _ => "internal",
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let mut response = no_store_json(json!({"error": self.message, "code": self.code()}));
        *response.status_mut() = self.status;
        response
    }
}

impl From<Missing> for ApiError {
    fn from(missing: Missing) -> Self {
        Self::status(StatusCode::NOT_FOUND, missing.to_string())
    }
}

impl From<UiPrefsError> for ApiError {
    fn from(error: UiPrefsError) -> Self {
        match error {
            UiPrefsError::BadRequest(m) => Self::bad_request(m),
            UiPrefsError::Conflict(m) => Self::status(StatusCode::CONFLICT, m),
            UiPrefsError::Internal(m) => Self::internal(m),
        }
    }
}

pub(crate) type ApiResult = Result<Response, ApiError>;

/// The routes that need the token (state still to be supplied).
pub(crate) fn token_routes(track: Arc<super::track::TrackState>) -> Router<AppState> {
    Router::new()
        .route("/api/version", get(version))
        .route("/api/session", post(session))
        .route("/api/folder", get(folder))
        .route("/api/report", get(report))
        .route("/api/view", put(set_view))
        .route(
            "/api/folder/last-report",
            get(last_report).put(set_last_report),
        )
        .route("/api/events", get(events))
        .route("/api/ui-prefs", get(ui_prefs).patch(patch_ui_prefs))
        .route("/api/open", post(open))
        .route("/api/export/pdf", post(export_pdf))
        // Excel saved through the same dialog and folder as PDF.
        .route(
            "/api/export/xlsx",
            post(export_xlsx).layer(DefaultBodyLimit::max(MAX_XLSX_BYTES)),
        )
        .route("/api/companion/ledgeline", post(open_in_ledgeline))
        // The block editor and report creation.
        .merge(super::editor::routes())
        // The dashboard layout editor.
        .merge(super::layout::routes())
        // Track's routes and the accounts editor's.
        .merge(super::track::routes(track))
        // Open sample…
        .merge(super::samples::routes())
        // "Edit markdown" in the user's own editor: the POST starts a
        // program, so it is token-only like everything here.
        .merge(super::external_editor::routes())
        // The opt-in update check.
        .merge(super::update::routes())
}

/// The routes report pages call with their session cookie.
pub(crate) fn page_routes() -> Router<AppState> {
    Router::new()
        .route("/api/blocks/render", post(render_one))
        .route("/api/blocks/render-all", post(render_all))
}

/// The open folder, or `409`.
pub(crate) fn open_folder(state: &AppState) -> Result<Arc<OpenFolder>, ApiError> {
    state.folder().ok_or_else(|| {
        ApiError::status(
            StatusCode::CONFLICT,
            "no folder is open: open a folder of reports, or a journal",
        )
    })
}

/// Run `f` on the blocking pool.
pub(crate) async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, ApiError> + Send + 'static,
) -> Result<T, ApiError> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| ApiError::internal(format!("the request failed: {e}")))?
}

/// A JSON body, or `400` saying what is wrong with it.
pub(crate) fn body<T>(payload: Result<Json<T>, JsonRejection>) -> Result<T, ApiError> {
    payload
        .map(|Json(body)| body)
        .map_err(|e| ApiError::bad_request(e.body_text()))
}

async fn version(State(state): State<AppState>) -> Response {
    let capabilities = state.native().map(|n| n.capabilities()).unwrap_or_default();
    let update = state.update().is_available() && !state.ui_prefs().is_browser();
    no_store_json(json!({
        "app": "ledgeline-reporter",
        "version": env!("CARGO_PKG_VERSION"),
        "capabilities": capabilities,
        "updateCheck": if update { "available" } else { "unavailable" },
    }))
}

async fn session(Extension(gate): Extension<Arc<MbrGate>>) -> Response {
    gate.session_response()
}

async fn folder(State(state): State<AppState>) -> ApiResult {
    let Some(folder) = state.folder() else {
        return Ok(no_store_json(json!({"open": false})));
    };
    let listing = blocking(move || Ok(blocks::listing(&folder))).await?;
    Ok(no_store_json(listing))
}

/// Whether `path` is one of `folder`'s reports.
fn is_report(folder: &OpenFolder, path: &str) -> bool {
    blocks::report_path(path).is_ok_and(|path| blocks::load(folder, &path).is_ok())
}

/// `GET /api/folder/last-report`: `{"path": …}`, the report viewed last in
/// the open folder on this machine, or `null` (none, or it is gone).
async fn last_report(State(state): State<AppState>) -> ApiResult {
    let folder = open_folder(&state)?;
    let path = blocking(move || {
        Ok(state
            .last_reports()
            .get(folder.root())
            .filter(|path| is_report(&folder, path)))
    })
    .await?;
    Ok(no_store_json(json!({ "path": path })))
}

#[derive(Deserialize)]
struct LastReportBody {
    path: String,
}

/// `PUT /api/folder/last-report`: the report being viewed, to reopen next
/// time. Kept in the app's own state, never in the folder. A path that isn't
/// one of the folder's reports is `400`.
async fn set_last_report(
    State(state): State<AppState>,
    payload: Result<Json<LastReportBody>, JsonRejection>,
) -> ApiResult {
    let LastReportBody { path } = body(payload)?;
    let folder = open_folder(&state)?;
    blocking(move || {
        if !is_report(&folder, &path) {
            return Err(ApiError::bad_request(format!(
                "{path} is not one of the folder's reports"
            )));
        }
        state.last_reports().set(folder.root(), &path);
        Ok(())
    })
    .await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

#[derive(Deserialize)]
struct ReportQuery {
    path: String,
}

async fn report(State(state): State<AppState>, Query(query): Query<ReportQuery>) -> ApiResult {
    let folder = open_folder(&state)?;
    let path = blocks::report_path(&query.path)?;
    let info = blocking(move || Ok(blocks::info(&folder, &path)?)).await?;
    Ok(no_store_json(info))
}

#[derive(Deserialize)]
struct ViewBody {
    path: String,
    view: Option<View>,
}

async fn set_view(
    State(state): State<AppState>,
    payload: Result<Json<ViewBody>, JsonRejection>,
) -> ApiResult {
    let ViewBody { path, view } = body(payload)?;
    let folder = open_folder(&state)?;
    let path = blocks::report_path(&path)?;
    folder.views().set(path.as_str(), view);
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn events(State(state): State<AppState>) -> ApiResult {
    let folder = open_folder(&state)?;
    let receiver = folder.subscribe();
    // The stream must not keep the folder alive past File → Open.
    drop(folder);
    Ok(ledgeline_shell::events::response(receiver))
}

async fn ui_prefs(State(state): State<AppState>) -> ApiResult {
    let prefs = blocking(move || Ok(prefs::current(&state))).await?;
    Ok(no_store_json(prefs))
}

async fn patch_ui_prefs(
    State(state): State<AppState>,
    payload: Result<Json<Value>, JsonRejection>,
) -> ApiResult {
    let body = body(payload)?;
    let patch = Patch::from_json(&prefs::SCHEMA, &body)?;
    let before = state.theme();
    // Turning on "Keep dashboards updated" syncs now.
    #[cfg(feature = "sync")]
    let woke = patch.sets_any(&[prefs::AUTO_SYNC]);
    let applied = {
        let state = state.clone();
        blocking(move || {
            let applied = prefs::apply(&state, &patch)?;
            state.set_theme(prefs::theme(&state));
            Ok(applied)
        })
        .await?
    };
    #[cfg(feature = "sync")]
    if woke {
        state.sync().wake();
    }
    // A new theme: the pages are rebuilt with it (MD7) and reload.
    if state.theme() != before
        && let Some(folder) = state.folder()
    {
        folder.rebuild_mbr().await;
    }
    Ok(no_store_json(applied))
}

#[derive(Deserialize, Default)]
struct OpenBody {
    path: Option<String>,
}

async fn open(
    State(state): State<AppState>,
    payload: Result<Json<OpenBody>, JsonRejection>,
) -> ApiResult {
    let OpenBody { path } = body(payload)?;
    let path = match path {
        Some(path) => PathBuf::from(path),
        None => {
            let native = state
                .native()
                .filter(|n| n.capabilities().dialogs)
                .ok_or_else(|| {
                    ApiError::unavailable("choosing a folder needs the desktop app; pass a path")
                })?;
            match blocking(move || native.pick_folder().map_err(ApiError::unavailable)).await? {
                Some(path) => path,
                None => return Ok(no_store_json(json!({"cancelled": true}))),
            }
        }
    };
    let opened = {
        let state = state.clone();
        blocking(move || open_path(&state, &path).map_err(ApiError::bad_request)).await?
    };
    let Some(opened) = opened else {
        return Ok(no_store_json(json!({"unlock": true})));
    };
    let listing = blocking(move || Ok(blocks::listing(&opened))).await?;
    Ok(no_store_json(listing))
}

/// Open `path`: a folder, a journal or a protected file. `None` when the unlock
/// page has something to ask first.
fn open_path(state: &AppState, path: &Path) -> Result<Option<Arc<OpenFolder>>, String> {
    if !is_protected_file(path) {
        return state.open(&Target::of(path)?).map(Some);
    }
    match state.protected().ask_for(state, path)? {
        Page::Unlock => Ok(None),
        Page::Books => Ok(state.folder()),
    }
}

/// The most per-block widths read (a report's blocks are capped well below).
const MAX_BLOCK_WIDTHS: usize = 1000;

#[derive(Deserialize)]
struct RenderBody {
    path: String,
    id: Option<String>,
    ordinal: Option<usize>,
    width: Option<u32>,
    /// `render-all`: each block's width, by ordinal (a dashboard's differ).
    #[serde(default)]
    widths: Vec<u32>,
    /// `render-all`: a `fill=yes` block's height, by ordinal (0: its own).
    #[serde(default)]
    heights: Vec<u32>,
}

/// The gate's check for the page routes.
fn let_in(gate: &MbrGate, headers: &HeaderMap) -> Result<(), ApiError> {
    if gate.allows(headers) {
        Ok(())
    } else {
        Err(ApiError::status(
            StatusCode::UNAUTHORIZED,
            "this needs the app's token or a report page's session",
        ))
    }
}

async fn render_one(
    State(state): State<AppState>,
    Extension(gate): Extension<Arc<MbrGate>>,
    headers: HeaderMap,
    payload: Result<Json<RenderBody>, JsonRejection>,
) -> ApiResult {
    let_in(&gate, &headers)?;
    let RenderBody {
        path,
        id,
        ordinal,
        width,
        ..
    } = body(payload)?;
    let selector = match (id, ordinal) {
        (Some(id), _) => Selector::Id(id),
        (None, Some(n)) => Selector::Ordinal(n),
        (None, None) => return Err(ApiError::bad_request("name the block: `id` or `ordinal`")),
    };
    let folder = open_folder(&state)?;
    let path = blocks::report_path(&path)?;
    let engines = state.engines();
    let mut rendered = blocking(move || {
        Ok(blocks::render(
            &folder,
            &engines,
            &path,
            width,
            &blocks::Sizes::default(),
            &selector,
        )?)
    })
    .await?;
    let block = rendered
        .blocks
        .pop()
        .ok_or_else(|| ApiError::internal("no block was rendered"))?;
    Ok(no_store_json(block))
}

async fn render_all(
    State(state): State<AppState>,
    Extension(gate): Extension<Arc<MbrGate>>,
    headers: HeaderMap,
    payload: Result<Json<RenderBody>, JsonRejection>,
) -> ApiResult {
    let_in(&gate, &headers)?;
    let RenderBody {
        path,
        width,
        mut widths,
        mut heights,
        ..
    } = body(payload)?;
    widths.truncate(MAX_BLOCK_WIDTHS);
    heights.truncate(MAX_BLOCK_WIDTHS);
    let sizes = blocks::Sizes { widths, heights };
    let folder = open_folder(&state)?;
    let path = blocks::report_path(&path)?;
    let engines = state.engines();
    let rendered = blocking(move || {
        Ok(blocks::render(
            &folder,
            &engines,
            &path,
            width,
            &sizes,
            &Selector::All,
        )?)
    })
    .await?;
    Ok(no_store_json(rendered))
}

#[derive(Deserialize)]
struct CompanionBody {
    path: Option<String>,
}

async fn open_in_ledgeline(
    State(state): State<AppState>,
    payload: Result<Json<CompanionBody>, JsonRejection>,
) -> ApiResult {
    let CompanionBody { path } = body(payload)?;
    let native = state
        .native()
        .filter(|n| n.capabilities().open_ledgeline)
        .ok_or_else(|| ApiError::unavailable("opening Ledgeline needs the desktop app"))?;
    let folder = open_folder(&state)?;
    let journal = blocking(move || {
        let report = path.as_deref().map(blocks::report_path).transpose()?;
        companion_journal(&folder, report.as_ref()).ok_or_else(|| {
            ApiError::status(
                StatusCode::CONFLICT,
                "no journal to open: this folder has no one main journal",
            )
        })
    })
    .await?;
    blocking(move || {
        native
            .open_in_ledgeline(&journal)
            .map_err(ApiError::internal)
    })
    .await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// The journal "Open in Ledgeline" opens: the report's first journal, else
/// the journal the folder was opened by, else the folder's only standalone
/// journal. A local path the server resolved, never one a request named.
fn companion_journal(
    folder: &OpenFolder,
    report: Option<&ledgeline_core::vault::VaultPath>,
) -> Option<PathBuf> {
    let root = folder.report_root();
    let from_report = report.and_then(|path| {
        let report = root.load(path).ok()?;
        let journals = root.resolve_journals(path, &report.frontmatter).ok()?;
        let first = journals.paths.first()?;
        root.vault().local_path(first)
    });
    from_report
        .or_else(|| folder.journal().map(Path::to_path_buf))
        .or_else(|| match &*root.standalone_journals() {
            [only] => root.vault().local_path(only),
            _ => None,
        })
}

#[derive(Deserialize)]
struct ExportBody {
    path: String,
    to: Option<String>,
}

async fn export_pdf(
    State(state): State<AppState>,
    Extension(gate): Extension<Arc<MbrGate>>,
    headers: HeaderMap,
    payload: Result<Json<ExportBody>, JsonRejection>,
) -> ApiResult {
    let ExportBody { path, to } = body(payload)?;
    let folder = open_folder(&state)?;
    let report = blocks::report_path(&path)?;
    let native = state
        .native()
        .filter(|n| n.capabilities().pdf)
        .ok_or_else(|| {
            ApiError::unavailable("PDF export needs the desktop app (a webview to print with)")
        })?;
    let origin = gate
        .origin(&headers)
        .ok_or_else(|| ApiError::bad_request("the request names no host"))?;
    let output = match to {
        Some(to) => checked_output(Path::new(&to))?,
        None => {
            let caps = native.capabilities();
            if !caps.dialogs && !caps.share {
                return Err(ApiError::bad_request("say where to save it: `to`"));
            }
            let name = format!(
                "{}.pdf",
                report
                    .as_str()
                    .rsplit('/')
                    .next()
                    .and_then(|n| n.rsplit_once('.').map(|(s, _)| s))
                    .unwrap_or("report")
            );
            let start = folder.export_dir();
            let dialog = Arc::clone(&native);
            match blocking(move || {
                dialog
                    .save_as(&start, &name, ("PDF", "pdf"))
                    .map_err(ApiError::unavailable)
            })
            .await?
            {
                Some(output) => output,
                None => return Ok(no_store_json(json!({"cancelled": true}))),
            }
        }
    };
    let printed = export_report(
        &folder,
        &gate,
        native.as_ref(),
        &origin,
        &report,
        output.clone(),
    )
    .await
    .map_err(ApiError::internal)?;
    if hand_over(&folder, native.as_ref(), &output).await? {
        return Ok(no_store_json(
            json!({"shared": true, "warnings": printed.warnings}),
        ));
    }
    Ok(no_store_json(json!({
        "saved": output.display().to_string(),
        "bytes": printed.bytes,
        "warnings": printed.warnings,
    })))
}

/// An export was written to `output`: remember where, or where exports are
/// shared ([`super::native::Capabilities::share`]), show the share sheet for
/// it. Whether it was shared.
async fn hand_over(
    folder: &OpenFolder,
    native: &dyn super::native::Native,
    output: &Path,
) -> Result<bool, ApiError> {
    if !native.capabilities().share {
        folder.exported_to(output);
        return Ok(false);
    }
    let (sender, receiver) = tokio::sync::oneshot::channel();
    native.submit(super::native::NativeRequest::Share(
        output.to_path_buf(),
        sender,
    ));
    answer(receiver).await.map_err(ApiError::internal)?;
    Ok(true)
}

/// The largest workbook the SPA may hand over.
const MAX_XLSX_BYTES: usize = 64 << 20;

#[derive(Deserialize)]
struct XlsxQuery {
    /// The file name the dialog suggests (`health.xlsx`).
    name: Option<String>,
}

/// A suggested file name: its last path segment, `.xlsx`, no control
/// characters; `report.xlsx` when nothing is left.
fn xlsx_name(name: Option<&str>) -> String {
    let base: String = name
        .unwrap_or_default()
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or_default()
        .chars()
        .filter(|c| !c.is_control())
        .collect();
    let stem = base
        .trim()
        .trim_end_matches(".xlsx")
        .trim_start_matches('.')
        .to_string();
    if stem.is_empty() {
        "report.xlsx".to_string()
    } else {
        format!("{stem}.xlsx")
    }
}

/// Excel goes through the desktop's save dialog, starting where
/// PDF does (the last export folder, else the books folder), not the
/// browser's Downloads; on iOS, to the share sheet. Without the desktop (`--server`) this is `503` and
/// the SPA downloads the workbook instead.
async fn export_xlsx(
    State(state): State<AppState>,
    Query(query): Query<XlsxQuery>,
    bytes: axum::body::Bytes,
) -> ApiResult {
    let folder = open_folder(&state)?;
    let native = state
        .native()
        .filter(|n| n.capabilities().dialogs || n.capabilities().share)
        .ok_or_else(|| ApiError::unavailable("saving needs the desktop app"))?;
    let name = xlsx_name(query.name.as_deref());
    let start = folder.export_dir();
    let dialog = Arc::clone(&native);
    let chosen = blocking(move || {
        dialog
            .save_as(&start, &name, ("Excel workbook", "xlsx"))
            .map_err(ApiError::unavailable)
    })
    .await?;
    let Some(output) = chosen else {
        return Ok(no_store_json(json!({"cancelled": true})));
    };
    let written = output.clone();
    blocking(move || {
        std::fs::write(&written, &bytes)
            .map_err(|e| ApiError::internal(format!("{}: {e}", written.display())))
    })
    .await?;
    if hand_over(&folder, native.as_ref(), &output).await? {
        return Ok(no_store_json(json!({"shared": true})));
    }
    Ok(no_store_json(
        json!({"saved": output.display().to_string()}),
    ))
}

/// A PDF's destination from a request: absolute, `.pdf`, its folder there.
fn checked_output(to: &Path) -> Result<PathBuf, ApiError> {
    let is_pdf = to
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("pdf"));
    if !to.is_absolute() || !is_pdf {
        return Err(ApiError::bad_request(
            "`to` must be an absolute path ending in .pdf",
        ));
    }
    if !to.parent().is_some_and(Path::is_dir) {
        return Err(ApiError::bad_request("`to`'s folder doesn't exist"));
    }
    Ok(to.to_path_buf())
}

/// Print the report at `report` to `output` through `native`, in the
/// document view: a one-time export link to its page on `origin`, then
/// MBR's webview export, which waits for the page's ready signal (the
/// widget renders every block before it, see `reporter/web/widget`).
pub(crate) async fn export_report(
    folder: &Arc<OpenFolder>,
    gate: &MbrGate,
    native: &dyn super::native::Native,
    origin: &str,
    report: &ledgeline_core::vault::VaultPath,
    output: PathBuf,
) -> Result<super::native::Printed, String> {
    let url = blocks::page_url(report.as_str());
    let link = gate
        .export_link(&url)
        .ok_or_else(|| "report pages are off".to_string())?;
    let pdf = super::folder::mbr_config(folder.root())
        .map(|c| c.pdf)
        .map_err(|e| format!("MBR configuration: {e}"))?;
    // The document view for the print (sections stacked, page breaks
    // between them), seen by MBR's read alone: the user's pick stays.
    let _pin = folder.views().printing(report.as_str(), View::Document);
    let (sender, receiver) = tokio::sync::oneshot::channel();
    native.submit(super::native::NativeRequest::Print(
        PrintJob {
            url: format!("{origin}{link}"),
            output,
            pdf,
        },
        sender,
    ));
    let printed = answer(receiver).await;
    if let Ok(printed) = &printed {
        for warning in &printed.warnings {
            eprintln!("{}: PDF: {warning}", APP.log_prefix);
        }
    }
    printed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workbook_names_are_plain_xlsx_names() {
        assert_eq!(xlsx_name(Some("health.xlsx")), "health.xlsx");
        assert_eq!(xlsx_name(Some("../../etc/x")), "x.xlsx");
        assert_eq!(xlsx_name(Some(".xlsx")), "report.xlsx");
        assert_eq!(xlsx_name(None), "report.xlsx");
    }

    #[test]
    fn pdf_destinations_are_absolute_pdfs_in_a_folder_that_exists() {
        let dir = tempfile::tempdir().expect("tempdir");
        let ok = dir.path().join("x.pdf");
        assert_eq!(checked_output(&ok).expect("fine"), ok);
        assert!(checked_output(Path::new("x.pdf")).is_err());
        assert!(checked_output(&dir.path().join("x.txt")).is_err());
        assert!(checked_output(&dir.path().join("missing/x.pdf")).is_err());
    }
}
