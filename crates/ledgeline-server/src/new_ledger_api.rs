//! File → New: the routes the SPA's new-ledger wizard calls.
//!
//! # Who does what
//!
//! The wizard runs in the SPA, but two of its steps are things a web page must
//! not be able to do on its own: choose a folder anywhere on disk, and switch
//! which journal the app has open. Both belong to the native shell, which
//! plugs into this module through [`DesktopHost`] ([`AppState::with_desktop`]).
//!
//! 1. `POST /api/new-ledger/folder` asks the host to show the system folder
//!    picker and waits for the answer. The chosen path is kept HERE, under a
//!    random one-time id; the client gets the id and the folder's own name
//!    (`Books`), never the path. So the client cannot name a directory to write
//!    into — it can only point at the one the user just picked.
//!
//!    On a Mac the picker takes a file with a password too
//!    ([`ledgeline_shell::locked_books`]). One that is locked is answered with
//!    what the unlock page asks, and `POST /api/new-ledger/unlock` with the
//!    password then gives the id. The file stays unlocked while it is the
//!    choice: `POST /api/new-ledger/leave`, another choice, or other books being
//!    opened locks it again.
//! 2. `POST /api/new-ledger` renders the files ([`ledgeline_core::new_ledger`]),
//!    writes them into that folder (exclusive creates; a folder holding
//!    anything but dotfiles is refused), binds the editor to the new
//!    `main.journal` — so the very next request is served from it — and tells
//!    the host, which re-points its file watcher, records the journal in Open
//!    Recent and refreshes that menu. The SPA then navigates itself: to the
//!    journal, or into the import flow with a file it is still holding.
//! 3. `POST /api/new-ledger/sample` does the same with a fresh copy of the
//!    sample books (`ledgeline_core::sample_books`, the folder Ledgeline
//!    Invoicer's sample opens too), written into the app's cache folder.
//!
//! Without a host — the headless `--server`, a browser — every route that
//! writes or picks answers `501`, and the wizard says the desktop app is
//! needed. `GET /api/new-ledger` and the template listing work everywhere.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use axum::Json;
use axum::body::Bytes;
use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::Response;
use ledgeline_core::new_ledger::{
    self, ACCOUNTS_FILE, Currency, DecimalMark, LedgerKind, MAIN_FILE, NewLedger, NewLedgerError,
    SymbolSide, TemplateAccount,
};
use ledgeline_core::vault::LocalVault;
use ledgeline_shell::app_dirs::SAMPLE_DIR;
use ledgeline_shell::locked_books::{
    NoPlace, Outcome, Password, PlaceForNew, Status, StillLocked, password_in,
};
use serde::{Deserialize, Serialize};

use crate::AppState;
use crate::edit_api::json_body;
use crate::error::AppError;
use crate::security::no_store_json;

/// The household journal the sample books are built on
/// (`fixtures/sample.journal`, which a test pins), and the saved projection
/// scenario written beside it.
pub use ledgeline_core::{SAMPLE_JOURNAL, SAMPLE_PROJECTION, SAMPLE_PROJECTION_FILE};

/// What the native shell does for the server: the wizard's folder picker and
/// journal hand-off, opening Ledgeline Invoicer on the open books (the
/// Invoices page, [`crate::invoicer_api`]), and picking and opening a Reporter
/// report (the Custom report, [`crate::custom_report`]). Implemented by the
/// desktop GUI; a fake in the tests.
pub trait DesktopHost: Send + Sync {
    /// Show the system folder picker and block until the user picks a folder
    /// (`Some`), or a protected file where those can be opened, or cancels
    /// (`None`). Called on a blocking thread.
    fn pick_folder(&self) -> Option<PathBuf>;

    /// The server has just bound its editor to the journal at `main` (a
    /// canonical path): watch it, remember it as the most recent journal, and
    /// update any menu that lists journals. Must not reload the page — the SPA
    /// navigates itself once the request that caused this returns.
    fn journal_opened(&self, main: &Path);

    /// Whether [`Self::open_invoicer`] can work here: a desktop the shell
    /// knows how to start Ledgeline Invoicer on. Says nothing about whether
    /// it is installed; opening it finds that out.
    fn can_open_invoicer(&self) -> bool;

    /// Open Ledgeline Invoicer on the books whose main journal is `journal`
    /// (an absolute path, the open books', never a request's). Called on a
    /// blocking thread.
    ///
    /// # Errors
    /// A sentence for the user: it isn't installed, or couldn't be started.
    fn open_invoicer(&self, journal: &Path) -> Result<(), String>;

    /// Show the system file picker for a report, starting in `folder`, and
    /// block until the user picks a file (`Some`) or cancels (`None`). Called
    /// on a blocking thread.
    fn pick_report(&self, folder: Option<&Path>) -> Option<PathBuf> {
        let _ = folder;
        None
    }

    /// Whether [`Self::open_reporter`] can work here, as
    /// [`Self::can_open_invoicer`].
    fn can_open_reporter(&self) -> bool {
        false
    }

    /// Open Ledgeline Reporter on `books` (the open books' main journal, or a
    /// report's own folder) at `report`: absolute paths this server chose,
    /// never a request's. Called on a blocking thread.
    ///
    /// # Errors
    /// A sentence for the user: it isn't installed, or couldn't be started.
    fn open_reporter(&self, books: &Path, report: Option<&Path>) -> Result<(), String> {
        let _ = (books, report);
        Err("Ledgeline Reporter can't be opened from here".to_string())
    }
}

/// The host plus the place it last picked.
pub(crate) struct Desktop {
    host: Arc<dyn DesktopHost>,
    /// One slot: there is one wizard, and picking again replaces the choice.
    slot: Mutex<Slot>,
}

#[derive(Default)]
struct Slot {
    /// Changes with each choice, so that a picker or an unlocking that took a
    /// while doesn't bring back one that was left.
    turn: u64,
    choice: Option<Choice>,
}

/// What the user picked most recently.
enum Choice {
    Folder(PickedFolder),
    /// A protected file, waiting for its password.
    Locked(StillLocked),
}

impl Desktop {
    pub(crate) fn new(host: Arc<dyn DesktopHost>) -> Self {
        Self {
            host,
            slot: Mutex::default(),
        }
    }

    /// The native shell itself.
    pub(crate) fn host(&self) -> &Arc<dyn DesktopHost> {
        &self.host
    }

    fn slot(&self) -> std::sync::MutexGuard<'_, Slot> {
        self.slot.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What to choose next with, once that takes a while: see [`Self::choose_next`].
    fn turn(&self) -> u64 {
        self.slot().turn
    }

    /// Replace the choice of `turn`, unless it has been left since.
    fn choose_next(&self, turn: u64, choice: Option<Choice>) -> Result<(), AppError> {
        let before = {
            let mut slot = self.slot();
            if slot.turn != turn {
                return Err(expired());
            }
            slot.turn += 1;
            std::mem::replace(&mut slot.choice, choice)
        };
        // Out of the lock, as in `let_go`.
        drop(before);
        Ok(())
    }

    /// Forget the choice. A protected file that was unlocked for it is locked
    /// again.
    pub(crate) fn let_go(&self) {
        let before = {
            let mut slot = self.slot();
            slot.turn += 1;
            slot.choice.take()
        };
        // Out of the lock: this may let a protected file be locked.
        drop(before);
    }

    /// The protected file that waits for its password, and its turn.
    fn still_locked(&self) -> Result<(u64, StillLocked), AppError> {
        let slot = self.slot();
        match &slot.choice {
            Some(Choice::Locked(asked)) => Ok((slot.turn, asked.clone())),
            _ => Err(AppError::NotFound("there is nothing to unlock".to_string())),
        }
    }

    /// The folder `id` names.
    fn picked(&self, id: &str) -> Result<PickedFolder, AppError> {
        match &self.slot().choice {
            Some(Choice::Folder(folder)) if folder.id == id => Ok(folder.clone()),
            _ => Err(expired()),
        }
    }
}

fn expired() -> AppError {
    AppError::Conflict("that folder choice has expired; choose the folder again".to_string())
}

#[derive(Clone)]
struct PickedFolder {
    /// One-time.
    id: String,
    path: PathBuf,
    /// When it is in a protected file. Holding it keeps that unlocked.
    place: Option<PlaceForNew>,
}

// ===========================================================================
// Wire types
// ===========================================================================

/// `GET /api/new-ledger`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireStatus {
    /// Whether this server can pick a folder and open a journal — the desktop
    /// app. `false` in a browser on the headless server.
    desktop: bool,
    /// Whether a journal is open, so the wizard can offer to go back to it.
    journal_open: bool,
    /// Whether the picker takes a protected file too.
    protected_files: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TemplateQuery {
    kind: WireKind,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
enum WireKind {
    Individual,
    Business,
    Empty,
}

impl From<WireKind> for LedgerKind {
    fn from(kind: WireKind) -> Self {
        match kind {
            WireKind::Individual => Self::Individual,
            WireKind::Business => Self::Business,
            WireKind::Empty => Self::Empty,
        }
    }
}

/// One tag on one account, as `{name, value}`; `value` is `""` for a
/// value-less tag such as `clearing:`.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct WireTag {
    name: String,
    value: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct WireAccount {
    name: String,
    tags: Vec<WireTag>,
}

impl From<TemplateAccount> for WireAccount {
    fn from(account: TemplateAccount) -> Self {
        Self {
            name: account.name,
            tags: account
                .tags
                .into_iter()
                .map(|(name, value)| WireTag { name, value })
                .collect(),
        }
    }
}

impl From<WireAccount> for TemplateAccount {
    fn from(account: WireAccount) -> Self {
        Self {
            name: account.name,
            tags: account
                .tags
                .into_iter()
                .map(|tag| (tag.name, tag.value))
                .collect(),
        }
    }
}

/// `GET /api/new-ledger/template?kind=…`.
#[derive(Serialize)]
struct WireTemplate {
    accounts: Vec<WireAccount>,
}

/// `POST /api/new-ledger/folder`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WirePicked {
    /// `null` when the user cancelled the picker, or has a password to give first.
    folder: Option<WireFolder>,
    /// What the unlock page asks about the protected file the user picked.
    #[serde(skip_serializing_if = "Option::is_none")]
    locked: Option<Status>,
}

/// `POST /api/new-ledger/unlock`: as the unlock page's own routes answer, and the
/// folder once it is unlocked.
#[derive(Serialize)]
struct WireUnlocked {
    #[serde(flatten)]
    outcome: Outcome,
    status: Status,
    folder: Option<WireFolder>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireFolder {
    /// The one-time handle `POST /api/new-ledger` names the folder by.
    id: String,
    /// The folder's own name, or the protected file's — never a path.
    name: String,
    /// Whether it holds nothing but dotfiles, so the ledger can be written.
    empty: bool,
    protected: Option<WireProtected>,
    /// Why nothing can be saved in it, for the user.
    problem: Option<String>,
}

/// The protected file a folder is in.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireProtected {
    name: String,
    has_password: bool,
    /// Whether it is all of the file: `inside` can name a folder in it.
    top: bool,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
enum WireSide {
    Left,
    Right,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
enum WireMark {
    Period,
    Comma,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireCurrency {
    commodity: String,
    side: WireSide,
    spaced: bool,
    decimals: u8,
    decimal_mark: WireMark,
}

impl From<WireCurrency> for Currency {
    fn from(currency: WireCurrency) -> Self {
        Self {
            commodity: currency.commodity,
            side: match currency.side {
                WireSide::Left => SymbolSide::Left,
                WireSide::Right => SymbolSide::Right,
            },
            spaced: currency.spaced,
            decimals: currency.decimals,
            decimal_mark: match currency.decimal_mark {
                WireMark::Period => DecimalMark::Period,
                WireMark::Comma => DecimalMark::Comma,
            },
        }
    }
}

/// `POST /api/new-ledger`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireCreate {
    folder_id: String,
    /// A folder to make at the top of a protected file, by its own name.
    #[serde(default)]
    inside: Option<String>,
    /// How many bytes there are in the export that is imported next.
    #[serde(default)]
    importing: u64,
    title: String,
    currency: WireCurrency,
    accounts: Vec<WireAccount>,
}

/// What `POST /api/new-ledger` and `/sample` wrote and opened. File NAMES,
/// relative to the folder; never a path.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireCreated {
    folder: String,
    files: Vec<String>,
}

// ===========================================================================
// Handlers
// ===========================================================================

/// `GET /api/new-ledger` — can this server create a ledger, and is one open?
pub(crate) async fn status(State(state): State<AppState>) -> Response {
    no_store_json(WireStatus {
        desktop: state.desktop().is_some(),
        journal_open: state.snapshot().storage().is_some(),
        protected_files: state.desktop().is_some() && state.protected_books().can_unlock_files(),
    })
}

/// `GET /api/new-ledger/template?kind=individual|business|empty` — the chart
/// of accounts the review step lists.
pub(crate) async fn template(
    query: Result<Query<TemplateQuery>, QueryRejection>,
) -> Result<Response, AppError> {
    let Query(query) =
        query.map_err(|rejection| AppError::BadRequest(format!("invalid query: {rejection}")))?;
    Ok(no_store_json(WireTemplate {
        accounts: new_ledger::chart(query.kind.into())
            .into_iter()
            .map(WireAccount::from)
            .collect(),
    }))
}

/// `POST /api/new-ledger/folder` — show the native folder picker.
pub(crate) async fn pick_folder(State(state): State<AppState>) -> Result<Response, AppError> {
    let desktop = state.desktop().ok_or_else(needs_desktop)?;
    let host = Arc::clone(&desktop.host);
    let turn = desktop.turn();
    // Its own blocking thread, not a report slot: the picker waits on a
    // person, and must not hold up anyone's report while it does.
    let chosen = tokio::task::spawn_blocking(move || host.pick_folder())
        .await
        .map_err(|error| AppError::Internal(format!("the folder picker failed: {error}")))?;
    let Some(path) = chosen else {
        desktop.choose_next(turn, None)?;
        return Ok(no_store_json(WirePicked {
            folder: None,
            locked: None,
        }));
    };
    let body = off_the_workers(state, "reading that folder", move |state, desktop| {
        choose(state, desktop, turn, &path)
    })
    .await?;
    Ok(no_store_json(body))
}

/// `GET /api/new-ledger/unlock` — what the unlock page asks about the protected
/// file that was picked.
pub(crate) async fn locked(State(state): State<AppState>) -> Result<Response, AppError> {
    let body = off_the_workers(state, "looking at that file", |state, desktop| {
        let (_, asked) = desktop.still_locked()?;
        Ok(state.protected_books().status_for_new(&asked))
    })
    .await?;
    Ok(no_store_json(body))
}

/// `POST /api/new-ledger/unlock` `{"password": "…"}` — unlock the protected file
/// that was picked. `password` may be missing: try again.
pub(crate) async fn unlock(
    State(state): State<AppState>,
    body: Bytes,
) -> Result<Response, AppError> {
    let password = match password_in(body) {
        Ok(password) => password,
        Err(refused) => return Ok(refused),
    };
    let body = off_the_workers(state, "unlocking that file", move |state, desktop| {
        unlock_choice(state, desktop, password.as_ref())
    })
    .await?;
    Ok(no_store_json(body))
}

/// `POST /api/new-ledger/leave` — the wizard was left. A protected file that was
/// unlocked for it is locked again.
pub(crate) async fn leave(State(state): State<AppState>) -> Result<StatusCode, AppError> {
    state.desktop().ok_or_else(needs_desktop)?.let_go();
    Ok(StatusCode::NO_CONTENT)
}

/// Do `work` where it may wait for a program.
async fn off_the_workers<T: Send + 'static>(
    state: AppState,
    what: &'static str,
    work: impl FnOnce(&AppState, &Desktop) -> Result<T, AppError> + Send + 'static,
) -> Result<T, AppError> {
    tokio::task::spawn_blocking(move || {
        let desktop = state.desktop().ok_or_else(needs_desktop)?;
        work(&state, desktop)
    })
    .await
    .map_err(|error| AppError::Internal(format!("{what} failed: {error}")))?
}

/// `POST /api/new-ledger` — write a new ledger into the picked folder and open it.
pub(crate) async fn create(
    State(state): State<AppState>,
    payload: Result<Json<WireCreate>, JsonRejection>,
) -> Result<Response, AppError> {
    let request = json_body(payload)?;
    state.desktop().ok_or_else(needs_desktop)?;
    // The journal write mutex: no import or edit may land in the journal being
    // swapped out from under it.
    let guard = state.clone();
    let _write = guard.import_writes().lock().await;
    let body = tokio::task::spawn_blocking(move || create_ledger(&state, request))
        .await
        .map_err(|error| AppError::Internal(format!("creating the ledger failed: {error}")))??;
    Ok(no_store_json(body))
}

/// `POST /api/new-ledger/sample` — open a fresh copy of the sample journal.
pub(crate) async fn sample(State(state): State<AppState>) -> Result<Response, AppError> {
    state.desktop().ok_or_else(needs_desktop)?;
    let guard = state.clone();
    let _write = guard.import_writes().lock().await;
    let body = tokio::task::spawn_blocking(move || open_sample(&state))
        .await
        .map_err(|error| AppError::Internal(format!("opening the sample failed: {error}")))??;
    Ok(no_store_json(body))
}

// ===========================================================================
// The work
// ===========================================================================

/// Take `path`, which the user picked in `turn`, for the new books. When it can't
/// be, the choice before it stays: the page still shows that one.
fn choose(
    state: &AppState,
    desktop: &Desktop,
    turn: u64,
    path: &Path,
) -> Result<WirePicked, AppError> {
    let place = match state.protected_books().place_for_new(path) {
        Ok(place) => place,
        Err(NoPlace::StillLocked(asked)) => {
            let status = state.protected_books().status_for_new(&asked);
            desktop.choose_next(turn, Some(Choice::Locked(asked)))?;
            return Ok(WirePicked {
                folder: None,
                locked: Some(status),
            });
        }
        Err(NoPlace::Refused(why)) => return Err(AppError::BadRequest(why)),
    };
    let (picked, folder) = pick(path, place)?;
    desktop.choose_next(turn, Some(Choice::Folder(picked)))?;
    Ok(WirePicked {
        folder: Some(folder),
        locked: None,
    })
}

fn unlock_choice(
    state: &AppState,
    desktop: &Desktop,
    password: Option<&Password>,
) -> Result<WireUnlocked, AppError> {
    let (turn, asked) = desktop.still_locked()?;
    let protected = state.protected_books();
    match protected.unlock_for_new(&asked, password) {
        Ok(place) => {
            let at = place.folder().to_path_buf();
            let (picked, folder) = pick(&at, Some(place))?;
            desktop.choose_next(turn, Some(Choice::Folder(picked)))?;
            Ok(WireUnlocked {
                outcome: Outcome::Ok,
                status: Status::default(),
                folder: Some(folder),
            })
        }
        Err((outcome, asked)) => {
            let status = protected.status_for_new(&asked);
            desktop.choose_next(turn, Some(Choice::Locked(asked)))?;
            Ok(WireUnlocked {
                outcome,
                status,
                folder: None,
            })
        }
    }
}

/// The folder at `path`, or `place` in a protected file, under a new id.
fn pick(path: &Path, place: Option<PlaceForNew>) -> Result<(PickedFolder, WireFolder), AppError> {
    let path = place.as_ref().map_or_else(
        || path.canonicalize().unwrap_or_else(|_| path.to_path_buf()),
        |place| place.folder().to_path_buf(),
    );
    let empty = new_ledger::folder_is_empty(&LocalVault::new(&path)).map_err(|error| {
        AppError::BadRequest(format!("that folder can't be read: {}", quiet(&error)))
    })?;
    let protected = place.as_ref().map(|place| WireProtected {
        name: place.name(),
        has_password: place.has_password(),
        top: place.is_top(),
    });
    let folder = WireFolder {
        id: one_time_id()?,
        name: match &protected {
            Some(file) if file.top => file.name.clone(),
            _ => folder_name(&path),
        },
        empty,
        protected,
        problem: place.as_ref().and_then(|place| place.check(0).err()),
    };
    let id = folder.id.clone();
    Ok((PickedFolder { id, path, place }, folder))
}

/// The one folder `name` names in a protected file, or `None` for the top of it.
fn folder_inside(name: &str) -> Result<Option<&str>, AppError> {
    let name = name.trim();
    if name.starts_with('.') || name.contains(['/', '\\', ':']) || name.contains(char::is_control) {
        return Err(AppError::BadRequest(
            "a folder's name can't start with a dot, or have a slash or a colon in it".to_string(),
        ));
    }
    Ok(Some(name).filter(|name| !name.is_empty()))
}

/// Make sure there is a folder at `path`. Answers whether it is a new one.
fn make_folder(path: &Path) -> Result<bool, AppError> {
    match std::fs::create_dir(path) {
        Ok(()) => Ok(true),
        // Not a link: it could lead out of the protected file.
        Err(_) if std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir()) => Ok(false),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            Err(refused(NewLedgerError::FolderNotEmpty))
        }
        Err(error) => Err(AppError::Internal(format!(
            "the folder could not be made ({}); nothing was written",
            error.kind()
        ))),
    }
}

/// An export is copied into the books while it is imported, and what becomes of
/// it takes about as much again.
const ROOM_FOR_AN_IMPORT: u64 = 2;

fn create_ledger(state: &AppState, request: WireCreate) -> Result<WireCreated, AppError> {
    let desktop = state.desktop().ok_or_else(needs_desktop)?;
    // The folder the id names. Looked up, not taken: a refusal below (a bad
    // name, a folder that has filled up since) leaves the choice in place so
    // the user can fix the answer and try again. It is spent only once a
    // ledger is written, so an id is good for exactly one.
    let PickedFolder { path, place, .. } = desktop.picked(&request.folder_id)?;
    let inside = match (&place, request.inside.as_deref()) {
        (Some(place), Some(name)) if place.is_top() => folder_inside(name)?,
        _ => None,
    };
    let ledger = NewLedger {
        title: request.title,
        currency: request.currency.into(),
        accounts: request
            .accounts
            .into_iter()
            .map(TemplateAccount::from)
            .collect(),
    };
    let files = new_ledger::render(&ledger).map_err(refused)?;
    if let Some(place) = &place {
        let written = files.main.len() + files.accounts.len();
        let needed =
            (written as u64).saturating_add(request.importing.saturating_mul(ROOM_FOR_AN_IMPORT));
        place.check(needed).map_err(AppError::Conflict)?;
    }
    let folder = inside.map_or_else(|| path.clone(), |name| path.join(name));
    let is_new = inside.is_some() && make_folder(&folder)?;
    let vault = LocalVault::new(&folder);
    new_ledger::write_ledger(&vault, &files).map_err(|error| {
        if is_new {
            let _ = std::fs::remove_dir(&folder);
        }
        refused(error)
    })?;
    desktop.let_go();
    // `place` is held until the open books hold the file themselves.
    open(state, desktop, &vault.native(&vault_main()?))?;
    let folder = match &place {
        Some(place) if folder == place.folder() && place.is_top() => place.name(),
        _ => folder_name(&folder),
    };
    Ok(WireCreated {
        folder,
        files: vec![MAIN_FILE.to_string(), ACCOUNTS_FILE.to_string()],
    })
}

fn open_sample(state: &AppState) -> Result<WireCreated, AppError> {
    use ledgeline_core::sample_books::{self, SampleError};
    let desktop = state.desktop().ok_or_else(needs_desktop)?;
    // Shared with Ledgeline Invoicer's File → Open Sample Books.
    let dir = state.app_dirs().sample_books_dir();
    // The app's own copy, so it is simply rewritten: "Try with sample data"
    // always starts from the pristine sample books, moved up to this month.
    // This month is the local one: the day Recognition's due set is read as
    // of (`accrual_api::server_today`), and the date the Invoicer moves the
    // same sample by. A UTC month would put the sample a month ahead of both
    // for the hours around midnight at a month's end. The messages carry no
    // path.
    let today = crate::accrual_api::server_today();
    let main = sample_books::write(&dir, &today).map_err(|error| match error {
        SampleError::NotASample => AppError::Conflict(error.to_string()),
        SampleError::BadDate(_) | SampleError::Failed(_) => AppError::Internal(error.to_string()),
    })?;
    open(state, desktop, &dir.join(main))?;
    let files = sample_books::files_for(&today)
        .map_err(|error| AppError::Internal(error.to_string()))?
        .into_iter()
        .map(|(path, _)| path)
        .collect();
    Ok(WireCreated {
        folder: SAMPLE_DIR.to_string(),
        files,
    })
}

/// Bind the editor to `main` and tell the host. The editor first, so the
/// host is never told about a journal that failed to open.
fn open(state: &AppState, desktop: &Desktop, main: &Path) -> Result<(), AppError> {
    let main = main.canonicalize().unwrap_or_else(|_| main.to_path_buf());
    let opened = state
        .protected_books()
        .open_journal(&main, |main| state.rebind_editor(main));
    opened.map_err(|error| {
        // The parse error names the file by its full path; say what happened
        // without it.
        eprintln!("ledgeline: could not open {}: {error}", main.display());
        AppError::Internal(
            "the new journal was written but could not be opened; open it with File \u{2192} Open"
                .to_string(),
        )
    })?;
    desktop.host.journal_opened(&main);
    Ok(())
}

fn vault_main() -> Result<ledgeline_core::vault::VaultPath, AppError> {
    ledgeline_core::vault::VaultPath::root()
        .child(MAIN_FILE)
        .map_err(|error| AppError::Internal(error.to_string()))
}

/// A user-facing refusal for a [`NewLedgerError`], with no path in it.
fn refused(error: NewLedgerError) -> AppError {
    match error {
        NewLedgerError::Io(_) => AppError::Internal(format!(
            "the new ledger could not be written ({}); nothing was left behind",
            quiet(&error)
        )),
        NewLedgerError::FolderNotEmpty => AppError::Conflict(error.to_string()),
        NewLedgerError::Unreadable(_) => AppError::Internal(error.to_string()),
        _ => AppError::BadRequest(error.to_string()),
    }
}

/// An I/O failure described by its kind alone: a [`ledgeline_core::vault::VaultError`]'s
/// text can carry the folder's path.
fn quiet(error: &NewLedgerError) -> String {
    match error {
        NewLedgerError::Io(io) => io.kind().to_string(),
        other => other.to_string(),
    }
}

fn folder_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || "the folder".to_string(),
        |name| name.to_string_lossy().into_owned(),
    )
}

pub(crate) fn one_time_id() -> Result<String, AppError> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes)
        .map_err(|error| AppError::Internal(format!("no randomness for an id: {error}")))?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn needs_desktop() -> AppError {
    AppError::EditingDisabled(
        "creating a new ledger needs the Ledgeline desktop app, which can show a folder picker"
            .to_string(),
    )
}

/// The environment variable naming a file with the path the folder picker
/// answers with: a browser test's stand-in for the desktop window. Honoured only
/// by a build with the `test-fakes` feature.
pub const PICKS_FAKE_ENV: &str = "LEDGELINE_PICKS_FAKE";

#[cfg(feature = "test-fakes")]
struct PicksFromAFile(PathBuf);

#[cfg(feature = "test-fakes")]
impl DesktopHost for PicksFromAFile {
    fn pick_folder(&self) -> Option<PathBuf> {
        let picked = std::fs::read_to_string(&self.0).ok()?;
        Some(PathBuf::from(picked.trim()))
    }

    fn journal_opened(&self, _main: &Path) {}

    fn can_open_invoicer(&self) -> bool {
        false
    }

    fn open_invoicer(&self, _journal: &Path) -> Result<(), String> {
        Err("there is no desktop here".to_string())
    }
}

impl AppState {
    /// Apply [`PICKS_FAKE_ENV`]. Without `test-fakes`, say so and change nothing.
    #[must_use]
    pub fn with_picks_fake_from_env(self) -> Self {
        let Some(file) = std::env::var_os(PICKS_FAKE_ENV).filter(|file| !file.is_empty()) else {
            return self;
        };
        #[cfg(feature = "test-fakes")]
        {
            self.with_desktop(Arc::new(PicksFromAFile(PathBuf::from(file))))
        }
        #[cfg(not(feature = "test-fakes"))]
        {
            let _ = file;
            eprintln!(
                "ledgeline: {PICKS_FAKE_ENV} is ignored: this build has no test fakes (build with \
                 --features test-fakes)"
            );
            self
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_name_is_the_last_component_only() {
        assert_eq!(folder_name(Path::new("/Users/me/Books")), "Books");
        assert_eq!(folder_name(Path::new("/")), "the folder");
    }

    #[test]
    fn a_folder_inside_is_one_name() {
        let inside = |name| folder_inside(name).ok();
        assert_eq!(inside(" Shop "), Some(Some("Shop")));
        assert_eq!(inside("  "), Some(None));
        for name in ["..", ".git", "a/b", "/a", "C:", "a\\b", "a\nb"] {
            assert_eq!(inside(name), None, "{name:?}");
        }
    }

    #[test]
    fn one_time_ids_are_unique_hex() {
        let a = one_time_id().unwrap();
        let b = one_time_id().unwrap();
        assert_eq!(a.len(), 32);
        assert!(a.chars().all(|ch| ch.is_ascii_hexdigit()));
        assert_ne!(a, b);
    }
}
