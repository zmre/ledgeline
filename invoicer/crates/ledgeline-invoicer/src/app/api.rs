//! The invoicer API under `/api` (ARCHITECTURE §6.2). Every route needs
//! the bearer token ([`ledgeline_shell::security::protect`], applied by the
//! caller), and every body is marked `no-store`.
//!
//! The API serves what the shell needs plus the read-only views the CLI
//! already has, in the CLI's `--json` shapes (`invoicer_core::views`):
//!
//! | Route                       | Answers                                        |
//! |-----------------------------|------------------------------------------------|
//! | `GET /api/version`          | The app, its version, and whether it can check for updates (`updateCheck`). |
//! | `GET /api/update`, `POST /api/update/check` | The opt-in update check: the last result; one check now. |
//! | `GET /api/external-editor`, `POST /api/external-editor/open` | The external editor: its status, for Settings; open a file of the books in it ([`super::external_editor`]). |
//! | `GET /api/books`            | The open books: journal, basis, counts.        |
//! | `GET /api/dashboard`, `POST /api/ledgeline/open` | The receivables dashboard; the books in Ledgeline ([`super::dashboard`]). |
//! | `GET /api/invoices`         | `list --json` (`status`, `customer`, `type`, `open`, `overdue`, `from`, `to`, `aged`, `q`, `sort`, `dir`, `today`). |
//! | `GET /api/invoices/{num}`   | `show --json` (`today`).                       |
//! | `DELETE /api/invoices/{num}` | Delete a draft, releasing its time ([`super::editor`]). |
//! | `GET /api/invoices/{num}/books` | The Books panel: what the journal holds. |
//! | `POST /api/preview`         | An invoice rendered from unsaved text.    |
//! | `/api/templates…`           | The templates, and starters not copied in; the template editor: [`super::templates`]. |
//! | `GET /api/invoices/{num}/pdf` | Sending it: where a PDF goes, kept PDFs, the portal, `sent_hash`. |
//! | `POST /api/invoices/{num}/pdf` | Export its PDF ([`super::pdf`]).         |
//! | `POST /api/invoices/{num}/send` | Mark it sent (book it), `sent_via`.    |
//! | `POST /api/invoices/{num}/portal` | Open its customer's billing portal.  |
//! | `POST /api/invoices/{num}/template` | Use a template: write `template:`, copy a starter in ([`super::edits`]). |
//! | `POST /api/invoices/{num}/recalc` | Rewrite its amounts; a sent one is re-booked too ([`super::edits`]). |
//! | `POST /api/invoices/{num}/company` | Update from company: its `invoicer_*` keys from the company note; a sent one is re-booked too ([`super::edits`]). |
//! | `POST /api/pdf/share`, `/api/pdf/copy` | Share… or Copy file an exported PDF. |
//! | `POST /api/pdf/open`        | Open an exported PDF in the default viewer.    |
//! | `GET /api/events`           | Change events (server-sent events), see [`events`]. |
//! | `GET`/`POST /api/customers`, `GET`/`PUT /api/customers/{*key}` | Customers: list, create, show, edit ([`super::customers`]). |
//! | `GET`/`POST /api/catalog`, `PUT /api/catalog/{*path}`; `GET`/`POST /api/snippets`, `PUT`/`DELETE /api/snippets/{*path}` | The catalog and snippets editors ([`super::library`]). |
//! | `GET /api/files`, `POST /api/files/pick`, `/api/files/open` | Files in the books folder for contracts: list, the open dialog, open one ([`super::files`]). |
//! | `GET`/`PATCH /api/ui-prefs`, `POST /api/ui-prefs/pin` | The shared theme, scale and payment matching, and keeping one for these books (Ledgeline's shapes). |
//! | `GET`/`PUT /api/settings`, `POST /api/settings/check` | The Settings page: `[invoicer]`, read and saved ([`super::settings`]). |
//! | `POST /api/session`         | The cookie MBR's pages need ([`super::mbr`]).  |
//! | the invoice editor's routes | Form, compute, save, new, void, rebook…: [`super::editor`]. |
//! | `/api/time/…`               | Time tracking: [`super::time`].      |
//! | `GET /api/timer`, `POST /api/timer/open` | Ledgeline Timer, the macOS menu bar timer: whether it can open here; open it with its panel showing ([`super::timer`]). |
//!
//! Every route answers errors in one envelope ([`ApiError`]):
//! `{"error": "…", "code": "…"}` with a status, plus any detail the case
//! has (`revision`, `problems`, …). A route that names no case of its own
//! answers the status's code: `bad-request` (400, a bad parameter),
//! `not-found` (404, an unknown invoice), `conflict` (409, e.g. no books
//! open), `invalid` (422, a fixable problem in the files, such as a page
//! template that can't render), `unavailable` (503), `internal` (500 and
//! the rest). The editor's, library's and templates' routes
//! ([`super::editor`], [`super::library`], [`super::templates`]) name more
//! cases; see their module docs. The books bridge's errors carry
//! [`invoicer_core::books::BooksError::code`] ([`super::pdf::books_error`]).

use std::sync::Arc;

use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use invoicer_core::doc::{DocType, Status};
use invoicer_core::index::ListFilter;
use invoicer_core::table::books::is_iso_date;
use invoicer_core::views::{self, ListQuery};
use ledgeline_core::ui_prefs::{Patch, Pin, UiPrefsError};
use ledgeline_shell::security::no_store_json;
use ledgeline_shell::update_check::{CheckRequest, UpdatePrefs};
use serde::Deserialize;
use serde_json::{Value, json};

use super::books::OpenBooks;
use super::edits;
use super::mbr::MbrGate;
use super::pdf;
use super::preview::{self, PreviewError, PreviewRequest};
use super::{AppState, prefs};

/// The API routes (state still to be supplied).
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/version", get(version))
        .route("/api/books", get(books))
        .route("/api/invoices", get(invoices))
        .route(
            "/api/invoices/{number}",
            get(invoice).delete(super::editor::delete_draft),
        )
        .route("/api/invoices/{number}/books", get(invoice_books))
        .route("/api/preview", post(preview))
        .route(
            "/api/invoices/{number}/pdf",
            get(pdf::delivery).post(pdf::export),
        )
        .route("/api/invoices/{number}/send", post(pdf::send))
        .route("/api/invoices/{number}/portal", post(pdf::open_portal))
        .route("/api/invoices/{number}/template", post(edits::use_template))
        .route("/api/invoices/{number}/recalc", post(edits::recalc))
        .route(
            "/api/invoices/{number}/company",
            post(edits::update_company),
        )
        .route("/api/pdf/share", post(pdf::share))
        .route("/api/pdf/copy", post(pdf::copy_file))
        .route("/api/pdf/open", post(pdf::open_pdf))
        .route("/api/events", get(events))
        .merge(super::customers::routes())
        .merge(super::dashboard::routes())
        .merge(super::library::routes())
        .merge(super::templates::routes())
        .merge(super::files::routes())
        .route("/api/ui-prefs", get(ui_prefs).patch(patch_ui_prefs))
        .route("/api/ui-prefs/pin", post(pin_ui_pref))
        // The update check shared with Ledgeline. `409` unless the
        // install checks and `checkForUpdates` is `on` or it's Check now.
        .route("/api/update", get(update_status))
        .route("/api/update/check", post(update_check))
        // The external editor shared with Ledgeline and Reporter: its
        // status, for Settings, and `Shift+E`'s open.
        .merge(super::external_editor::routes())
        .merge(super::settings::routes())
        .route("/api/session", post(session))
        // The invoice editor: its own table, merged.
        .merge(super::editor::routes())
        // Time tracking.
        .merge(super::time::routes())
        // Ledgeline Timer, the macOS menu bar timer (available only in the
        // macOS window).
        .merge(super::timer::routes())
}

/// An API failure, the one envelope every route under `/api` answers with:
/// `{"error": "…", "code": "…"}` plus any `detail` (`revision`,
/// `problems`, `customers`, …) merged in, with its status, `no-store`.
///
/// `code` is the stable name the SPA branches on. A route that names no
/// case gets the status's ([`code_for`]), so the same status always comes
/// back with the same code unless the route says more.
#[derive(Debug)]
pub(crate) struct ApiError {
    pub(crate) status: StatusCode,
    pub(crate) code: &'static str,
    pub(crate) message: String,
    detail: Vec<(&'static str, Value)>,
}

/// The code a status answers with when the route names no case of its own.
pub(crate) fn code_for(status: StatusCode) -> &'static str {
    match status {
        StatusCode::BAD_REQUEST => "bad-request",
        StatusCode::NOT_FOUND => "not-found",
        StatusCode::CONFLICT => "conflict",
        StatusCode::UNPROCESSABLE_ENTITY => "invalid",
        StatusCode::SERVICE_UNAVAILABLE => "unavailable",
        _ => "internal",
    }
}

impl ApiError {
    /// A failure with its own code.
    pub(crate) fn new(status: StatusCode, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status,
            code,
            message: message.into(),
            detail: Vec::new(),
        }
    }

    /// A failure with the status's code ([`code_for`]).
    pub(crate) fn status(status: StatusCode, message: impl Into<String>) -> Self {
        Self::new(status, code_for(status), message)
    }

    pub(crate) fn bad_request(message: impl Into<String>) -> Self {
        Self::status(StatusCode::BAD_REQUEST, message)
    }

    pub(crate) fn not_found(message: impl Into<String>) -> Self {
        Self::status(StatusCode::NOT_FOUND, message)
    }

    pub(crate) fn internal(message: impl Into<String>) -> Self {
        Self::status(StatusCode::INTERNAL_SERVER_ERROR, message)
    }

    /// `key: value` merged into the body (`revision`, `problems`, …).
    pub(crate) fn with(mut self, key: &'static str, value: Value) -> Self {
        self.detail.push((key, value));
        self
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let mut body = json!({ "error": self.message, "code": self.code });
        for (key, value) in self.detail {
            body[key] = value;
        }
        let mut response = no_store_json(body);
        *response.status_mut() = self.status;
        response
    }
}

impl From<UiPrefsError> for ApiError {
    fn from(error: UiPrefsError) -> Self {
        match error {
            UiPrefsError::BadRequest(m) => Self::status(StatusCode::BAD_REQUEST, m),
            UiPrefsError::Conflict(m) => Self::status(StatusCode::CONFLICT, m),
            UiPrefsError::Internal(m) => Self::internal(m),
        }
    }
}

impl From<PreviewError> for ApiError {
    fn from(error: PreviewError) -> Self {
        let (status, message) = error.status_and_message();
        Self::status(status, message)
    }
}

pub(crate) type ApiResult = Result<Response, ApiError>;

/// The cloud provider a books folder syncs with, when its location gives it
/// away (MBR's rule for its "Downloading" page): iCloud Drive's `Mobile
/// Documents` on iOS and macOS, the File Provider folders macOS names after
/// the provider. A third-party provider on iOS lives in an anonymous
/// container: `None`, and the notice just says "Downloading".
fn cloud_provider(root: &std::path::Path) -> Option<&'static str> {
    root.components().find_map(|component| {
        let name = component.as_os_str().to_str()?;
        match name {
            "Mobile Documents" => Some("iCloud"),
            _ if name == "Dropbox" || name.starts_with("Dropbox-") => Some("Dropbox"),
            _ if name.starts_with("GoogleDrive-") => Some("Google Drive"),
            _ if name.starts_with("OneDrive-") => Some("OneDrive"),
            _ if name.starts_with("Box-") => Some("Box"),
            _ => None,
        }
    })
}

/// `503` `downloading` while notes of the books are not on the device yet:
/// a document the index doesn't have could hold the number a
/// new invoice would take, and a Send needs the company's and the
/// customer's notes. `what` names the action for the message. Their
/// downloads are already requested; the SPA's notice says so.
pub(crate) fn wait_for_downloads(books: &OpenBooks, what: &str) -> Result<(), ApiError> {
    let notes = books.downloading_notes();
    let count = match notes.len() {
        0 => return Ok(()),
        1 => "a note".to_string(),
        n => format!("{n} notes"),
    };
    Err(still_downloading(
        &notes,
        &format!("{count} of these books are still downloading; {what} once they're here"),
    ))
}

/// [`wait_for_downloads`] for the time book: `503` `downloading` while a
/// time file is not on the device, rather than the roll-up's "does not
/// parse" (which names the file by its full local path).
pub(crate) fn wait_for_time_downloads(books: &OpenBooks) -> Result<(), ApiError> {
    let files: Vec<_> = books
        .downloading()
        .into_iter()
        .filter(|path| books.is_time_file(&books.vault().key(path)))
        .collect();
    if files.is_empty() {
        return Ok(());
    }
    Err(still_downloading(
        &files,
        "the time files are still downloading; the time book opens once they're here",
    ))
}

fn still_downloading(paths: &[ledgeline_core::vault::VaultPath], message: &str) -> ApiError {
    ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "downloading", message).with(
        "downloading",
        Value::Array(paths.iter().map(|p| Value::String(p.to_string())).collect()),
    )
}

/// Run `f` over the open books on the blocking pool (it locks the session
/// and may read files), answering its JSON with `status`: the one helper
/// every route that reads the books uses. `409` when no books are open.
pub(crate) async fn with_books<F>(state: &AppState, status: StatusCode, f: F) -> ApiResult
where
    F: FnOnce(&OpenBooks) -> Result<Value, ApiError> + Send + 'static,
{
    let books = state.open_books()?;
    let state = state.clone();
    blocking(status, move || {
        // The shared preference may have changed (here, or in Ledgeline):
        // read it each time, so every figure follows it.
        let matching = super::prefs::receivable_matching(&state);
        books.session().set_matching(matching);
        f(&books)
    })
    .await
}

/// `409`: no books are open. When the books were asked for but couldn't
/// open (a problem in `ledgeline.toml`, say), `problem` says why, so every
/// page can, and `GET /api/settings` still answers.
pub(crate) fn no_books(unopened: Option<&super::Unopened>) -> ApiError {
    match unopened {
        Some(unopened) => ApiError::status(
            StatusCode::CONFLICT,
            format!("the books couldn't open: {}", unopened.problem),
        )
        .with("problem", Value::String(unopened.problem.clone())),
        None => ApiError::status(
            StatusCode::CONFLICT,
            "no books are open; choose File → Open, or File → Open Sample Books to try the app",
        ),
    }
}

/// Run `f` on the blocking pool, answering its JSON with `status`.
pub(crate) async fn blocking<F>(status: StatusCode, f: F) -> ApiResult
where
    F: FnOnce() -> Result<Value, ApiError> + Send + 'static,
{
    match tokio::task::spawn_blocking(f).await {
        Ok(result) => result.map(|value| {
            let mut response = no_store_json(value);
            *response.status_mut() = status;
            response
        }),
        Err(error) => Err(ApiError::internal(format!("the request failed: {error}"))),
    }
}

/// A request body, or `400` saying why it doesn't read.
pub(crate) fn body<T>(payload: Result<Json<T>, JsonRejection>) -> Result<T, ApiError> {
    payload
        .map(|Json(body)| body)
        .map_err(|e| ApiError::bad_request(e.body_text()))
}

pub(crate) fn to_value(value: impl serde::Serialize) -> Result<Value, ApiError> {
    serde_json::to_value(value).map_err(|e| ApiError::internal(e.to_string()))
}

/// `?today=` (YYYY-MM-DD), else the local date (as the CLI).
pub(crate) fn today(given: Option<&str>) -> Result<String, ApiError> {
    match given {
        Some(date) if is_iso_date(date) => Ok(date.to_string()),
        Some(date) => Err(ApiError::bad_request(format!(
            "today={date}: not a date (YYYY-MM-DD)"
        ))),
        None => Ok(local_today()),
    }
}

/// Today's local date (`YYYY-MM-DD`), as the CLI reads it.
pub(crate) fn local_today() -> String {
    chrono::Local::now().format("%Y-%m-%d").to_string()
}

async fn version(State(state): State<AppState>) -> Response {
    let available = state.update().is_available() && !state.ui_prefs().is_browser();
    no_store_json(json!({
        "app": "ledgeline-invoicer",
        "version": env!("CARGO_PKG_VERSION"),
        "updateCheck": if available { "available" } else { "unavailable" },
    }))
}

/// `GET /api/books`'s query.
#[derive(Debug, Default, Deserialize)]
struct BooksParams {
    /// For "overdue" (YYYY-MM-DD); the local date by default.
    today: Option<String>,
}

/// `GET /api/books`: the journal's file name (never its full path), the
/// books' name as Ledgeline shows it (`ledgeline_core::title`: the main
/// file's leading comment, else its folder's name), the basis, and the
/// counts the sidebar shows: invoices (all, drafts, open, overdue on
/// `today`), customers, catalog items, snippets and templates; and the next number
/// with what it follows (`nextNumberAfter`, `nextNumberSource`).
async fn books(State(state): State<AppState>, Query(params): Query<BooksParams>) -> ApiResult {
    let today = today(params.today.as_deref())?;
    with_books(&state, StatusCode::OK, move |books| {
        let session = books.session();
        let next = session
            .explain_next_number()
            .map_err(|e| ApiError::status(StatusCode::CONFLICT, e.to_string()))?;
        let index = session.index();
        let states = Some(session.book_states());
        let invoices: Vec<_> = index
            .docs()
            .filter(|d| d.header.doc_type.unwrap_or(DocType::Invoice) == DocType::Invoice)
            .collect();
        let catalog_items: usize = index.catalogs().map(|c| c.items.len()).sum();
        Ok(json!({
            "journal": books.journal().file_name().map(|n| n.to_string_lossy().into_owned()),
            "title": ledgeline_core::title::journal_title(session.journal()),
            "basis": to_value(session.basis())?,
            "documents": index.docs().count(),
            "invoices": {
                "all": invoices.len(),
                "drafts": invoices.iter().filter(|d| d.header.status == Some(Status::Draft)).count(),
                "open": invoices.iter().filter(|d| views::open_on(states, d, &today)).count(),
                "overdue": invoices.iter().filter(|d| views::overdue_in(states, d, &today)).count(),
            },
            "customers": index.customers().len(),
            "catalog": catalog_items,
            "snippets": invoicer_core::snippets::snippets(index.site()).len(),
            // What the templates page lists: the books' own, and the
            // starters not copied in.
            "templates": super::templates::count_in(&session),
            "nextNumber": next.number.to_string(),
            // What it follows, and where that is: `document`, `books`
            // (booked in the journal, no file) or `start`.
            "nextNumberAfter": next.after,
            "nextNumberSource": next.source.as_str(),
            // Files listed but not downloaded yet (the iOS app): the
            // books open without them, so the SPA says they're coming.
            "downloading": books
                .downloading()
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>(),
            "downloadingFrom": cloud_provider(books.vault().root()),
        }))
    })
    .await
}

/// `GET /api/invoices`' query: the invoice list's URL contract
/// (with `paid_from`/`paid_to` and `commodity`), plus `type`, `open`,
/// `overdue` and `today`. A blank value is no
/// filter, so the SPA can pass its URL through as it is.
#[derive(Debug, Default, Deserialize)]
struct ListParams {
    /// `draft`, `sent`, `paid`, `void`, `open` or `overdue` (or any other
    /// `status:` value, `estimate-open`).
    status: Option<String>,
    /// A customer's name, title or `[[link]]`.
    customer: Option<String>,
    #[serde(rename = "type")]
    doc_type: Option<String>,
    #[serde(default)]
    open: bool,
    #[serde(default)]
    overdue: bool,
    /// Dated on or after (YYYY-MM-DD).
    from: Option<String>,
    /// Dated on or before.
    to: Option<String>,
    /// Money received on or after (YYYY-MM-DD).
    paid_from: Option<String>,
    /// Money received on or before.
    paid_to: Option<String>,
    /// Open and this many days past due: `current`, `31-60`, `91+`.
    aged: Option<String>,
    /// Number, customer, reference or total holding this text.
    q: Option<String>,
    /// Only this commodity (`$`): the dashboard's figures are per commodity.
    commodity: Option<String>,
    /// `number`, `customer`, `date`, `due`, `total` or `status`.
    sort: Option<String>,
    /// `asc` (the default) or `desc`.
    dir: Option<String>,
    today: Option<String>,
}

/// A query value, `None` when absent or blank.
pub(crate) fn given(value: Option<&String>) -> Option<&str> {
    value.map(|v| v.trim()).filter(|v| !v.is_empty())
}

/// `?dir=`: `asc` (the default) or `desc`.
pub(crate) fn sort_dir(value: Option<&String>) -> Result<views::SortDir, ApiError> {
    given(value).map_or(Ok(views::SortDir::Asc), |d| {
        views::SortDir::parse(d).ok_or_else(|| bad("dir", d))
    })
}

impl ListParams {
    /// The query these parameters ask for, or why they don't read.
    fn query(&self) -> Result<ListQuery, ApiError> {
        let date = |name: &str, value: Option<&String>| -> Result<Option<String>, ApiError> {
            given(value)
                .map(|d| {
                    if is_iso_date(d) {
                        Ok(d.to_string())
                    } else {
                        Err(ApiError::bad_request(format!(
                            "{name}={d}: not a date (YYYY-MM-DD)"
                        )))
                    }
                })
                .transpose()
        };
        let mut query = ListQuery {
            filter: ListFilter {
                doc_type: given(self.doc_type.as_ref())
                    .map(|t| DocType::parse(t).ok_or_else(|| bad("type", t)))
                    .transpose()?,
                status: None,
                customer: given(self.customer.as_ref()).map(str::to_string),
            },
            open: self.open,
            overdue: self.overdue,
            from: date("from", self.from.as_ref())?,
            to: date("to", self.to.as_ref())?,
            paid_from: date("paid_from", self.paid_from.as_ref())?,
            paid_to: date("paid_to", self.paid_to.as_ref())?,
            aged: given(self.aged.as_ref())
                .map(|a| views::Aged::parse(a).ok_or_else(|| bad("aged", a)))
                .transpose()?,
            text: given(self.q.as_ref()).map(str::to_string),
            commodity: given(self.commodity.as_ref()).map(str::to_string),
            sort: given(self.sort.as_ref())
                .map(|s| views::InvoiceSort::parse(s).ok_or_else(|| bad("sort", s)))
                .transpose()?,
            dir: sort_dir(self.dir.as_ref())?,
            ..ListQuery::default()
        };
        if let Some(status) = given(self.status.as_ref()) {
            query = match views::ListStatus::parse(status) {
                Some(wanted) => query.with_status(wanted),
                None => {
                    query.filter.status =
                        Some(Status::parse(status).ok_or_else(|| bad("status", status))?);
                    query
                }
            };
        }
        Ok(query)
    }
}

/// `GET /api/invoices`: `list --json`, filtered and sorted by the query
/// ([`ListParams`]).
async fn invoices(State(state): State<AppState>, Query(params): Query<ListParams>) -> ApiResult {
    let today = today(params.today.as_deref())?;
    let mut query = params.query()?;
    with_books(&state, StatusCode::OK, move |books| {
        let session = books.session();
        // The dashboard links a customer by the books' name.
        if let Some(name) = &query.filter.customer {
            query.filter.customer = Some(views::customer_filter_name(session.index(), name));
        }
        let problems = views::document_problems(&session);
        to_value(views::list(
            session.index(),
            Some(session.book_states()),
            &problems,
            &query,
            &today,
        ))
    })
    .await
}

pub(crate) fn bad(what: &str, value: &str) -> ApiError {
    ApiError::bad_request(format!("{what}={value}: not a {what}"))
}

#[derive(Debug, Default, Deserialize)]
struct TodayParam {
    today: Option<String>,
}

/// `GET /api/invoices/{number}`: `show --json`, by number or path.
async fn invoice(
    State(state): State<AppState>,
    Path(number): Path<String>,
    Query(params): Query<TodayParam>,
) -> ApiResult {
    let today = today(params.today.as_deref())?;
    with_books(&state, StatusCode::OK, move |books| {
        let session = books.session();
        let doc = session
            .find(&number)
            .map_err(|e| ApiError::status(StatusCode::NOT_FOUND, e.to_string()))?;
        let mut problems = views::document_problems(&session);
        if let Some(number) = doc.number() {
            problems.extend(views::books_problems(&session, Some(&[number.to_string()])));
        }
        let detail = views::show(&session, doc, &problems, &today)
            .map_err(|e| ApiError::status(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        to_value(detail)
    })
    .await
}

/// `GET /api/invoices/{number}/books`: the Books panel (what the journal
/// holds under the invoice's number), by number or path.
async fn invoice_books(State(state): State<AppState>, Path(number): Path<String>) -> ApiResult {
    with_books(&state, StatusCode::OK, move |books| {
        let session = books.session();
        let doc = session
            .find(&number)
            .map_err(|e| ApiError::status(StatusCode::NOT_FOUND, e.to_string()))?;
        to_value(views::invoice_books(&session, doc))
    })
    .await
}

/// `POST /api/preview`: render an invoice (unsaved text, or the saved file)
/// through its template or another ([`preview`]). Writes nothing.
async fn preview(
    State(state): State<AppState>,
    payload: Result<Json<PreviewRequest>, JsonRejection>,
) -> ApiResult {
    let Json(request) = payload.map_err(|e| ApiError::bad_request(e.body_text()))?;
    let books = state.open_books()?;
    let rendered = tokio::task::spawn_blocking(move || preview::render(&books, request))
        .await
        .map_err(|e| {
            ApiError::status(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("the request failed: {e}"),
            )
        })??;
    let mut response = no_store_json(to_value(&rendered)?);
    if let Ok(timing) =
        axum::http::HeaderValue::from_str(&format!("render;dur={:.2}", rendered.render_ms))
    {
        response.headers_mut().insert("server-timing", timing);
    }
    Ok(response)
}

/// `GET /api/events`: a stream of server-sent events, so the SPA shows a
/// change made outside it (an editor, a bank import) within about a second:
/// `ready`, then `changed` (`{"paths": [...]}`) after each settled change was
/// re-read and reconciled ([`ledgeline_shell::events`], shared with
/// Reporter), and `prefs` when this computer's `ui-prefs.toml` changed (the
/// desktop window watches it; Ledgeline Timer and Ledgeline save it too). It
/// ends when the books are swapped (File → Open), and the SPA reconnects.
/// `409` with no books.
async fn events(State(state): State<AppState>) -> Result<Response, ApiError> {
    let books = state.open_books()?;
    let receiver = books.subscribe();
    let prefs = books.subscribe_prefs();
    // The stream must not keep the books alive past File → Open.
    drop(books);
    Ok(ledgeline_shell::events::response_with_prefs(
        receiver, prefs,
    ))
}

/// The update preferences effective now (`ui-prefs.toml` only: the books'
/// `ledgeline.toml` never sets them), read off the async workers.
async fn update_prefs(state: &AppState) -> Result<UpdatePrefs, ApiError> {
    let state = state.clone();
    tokio::task::spawn_blocking(move || {
        UpdatePrefs::from_prefs(
            prefs::current(&state).prefs(),
            state.ui_prefs().is_browser(),
        )
    })
    .await
    .map_err(|error| ApiError::internal(format!("the request failed: {error}")))
}

/// `GET /api/update`: the last update check's result. Never
/// touches the network.
async fn update_status(State(state): State<AppState>) -> ApiResult {
    let prefs = update_prefs(&state).await?;
    Ok(no_store_json(state.update().status(&prefs)))
}

/// `POST /api/update/check` `{"manual": bool}`: one check now, answering
/// the status after it (a failed fetch is `state: "failed"`). `409` when
/// this install doesn't check, or `checkForUpdates` isn't `on` and the body
/// isn't `manual` (Settings' Check now).
async fn update_check(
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

/// The startup update check: one request when
/// `checkForUpdates` is `on` and this install checks at all, else nothing.
/// A failure is only logged.
#[cfg(any(feature = "server", test))]
pub(crate) async fn run_update_check(state: AppState) {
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

/// `GET /api/ui-prefs`: the effective theme and scale. Reads only.
async fn ui_prefs(State(state): State<AppState>) -> ApiResult {
    blocking(StatusCode::OK, move || to_value(prefs::current(&state))).await
}

/// `PATCH /api/ui-prefs`: save the named keys, as Ledgeline does (in the
/// books' `ledgeline.toml` when it already sets that key, else in the
/// shared `ui-prefs.toml`).
async fn patch_ui_prefs(
    State(state): State<AppState>,
    payload: Result<Json<Value>, JsonRejection>,
) -> ApiResult {
    let Json(body) = payload.map_err(|e| ApiError::bad_request(e.body_text()))?;
    let patch = Patch::from_json(&prefs::SCHEMA, &body)?;
    blocking(StatusCode::OK, move || {
        let saved = prefs::apply(&state, &patch)?;
        follow_matching(&state);
        to_value(saved)
    })
    .await
}

/// The payment matching may have been among the preferences just saved.
fn follow_matching(state: &AppState) {
    if let Some(books) = state.books() {
        books.follow_matching();
    }
}

/// `POST /api/ui-prefs/pin`: `{key, pinned}`, keep one of the shared keys
/// (the theme, the scale, the payment matcher's three) for the open books
/// in their `ledgeline.toml [ui]`, creating the file if needed, or stop
/// keeping it; Ledgeline's route, answering the effective values after.
async fn pin_ui_pref(
    State(state): State<AppState>,
    payload: Result<Json<Value>, JsonRejection>,
) -> ApiResult {
    let Json(body) = payload.map_err(|e| ApiError::bad_request(e.body_text()))?;
    let pin = Pin::from_json(&prefs::SCHEMA, &body)?;
    blocking(StatusCode::OK, move || {
        let saved = prefs::pin(&state, pin)?;
        follow_matching(&state);
        to_value(saved)
    })
    .await
}

/// `POST /api/session`: the cookie MBR's pages need.
async fn session(Extension(gate): Extension<Arc<MbrGate>>) -> Response {
    gate.session_response()
}

#[cfg(test)]
mod cloud_tests {
    use super::cloud_provider;
    use std::path::Path;

    #[test]
    fn the_provider_is_told_from_the_folders_location() {
        let at = |p: &str| cloud_provider(Path::new(p));
        assert_eq!(
            at("/private/var/mobile/Library/Mobile Documents/com~apple~CloudDocs/Books"),
            Some("iCloud")
        );
        assert_eq!(
            at("/Users/me/Library/CloudStorage/Dropbox-Personal/Books"),
            Some("Dropbox")
        );
        assert_eq!(at("/Users/me/Documents/Books"), None);
        assert_eq!(
            at("/private/var/mobile/Containers/Shared/AppGroup/X/File Provider Storage/Books"),
            None
        );
    }
}
