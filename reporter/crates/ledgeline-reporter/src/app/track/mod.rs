//! The Track area's routes and the accounts editor's,
//! over `reporter_core::track` and `ledgeline_core::accounts::service`.
//!
//! | Route | Answers |
//! | --- | --- |
//! | `GET /api/track?today=` | every tracker with its Today card, goals, chips and units |
//! | `POST /api/track/log` | `{journal?, tracker, value?, date, tags, note}`: one entry, and its undo token |
//! | `POST /api/track/undo` | `{undo}`: take that entry out again (only while the file is as the entry left it) |
//! | `POST /api/track/quick` | `{line, today, log, date?, pick?, journal?}`: read a quick-log line (a tracker's, else a money line); with `log`, write it |
//! | `GET /api/track/favourites?today=` | the quick logger's slots: 1–5 pinned, 6–0 recent trackers and templates |
//! | `PUT /api/track/favourites` | `{pinned}`: the pinned favourites (trackers, money pairs, templates), saved per folder in `ui-prefs.toml` |
//! | `GET /api/track/templates` | full entry's data: the templates, every account with its starting commodity, and the commodities |
//! | `POST /api/track/entry` | `{journal?, date?, description, tags, note, rows, saveAs?, template?, today, log}`: read a full entry back; with `log`, write it (and its undo token) |
//! | `POST /api/track/template` | `{journal?, file, line, date, name}`: make an existing entry a template (`template:NAME`) |
//! | `PUT /api/track/goal` | `{journal?, tracker, period, amount?}`: set or remove a `~` goal |
//! | `POST /api/track/save-as-tracker` | `{journal?, account, kind, unit?}`: write `track:` (and `unit:`) |
//! | `POST /api/track/new` | the New tracker flow: the account directive, then an optional goal |
//! | `POST /api/track/commodity` | `{journal?, unit, near?}`: declare a unit's commodity |
//! | `GET /api/track/detail?tracker=&interval=` | the tracker detail: card, entries, rendered blocks, report text |
//! | `GET /api/track/folders` | folders a report may be saved into |
//! | `POST /api/track/save-report` | `{tracker, interval, folder, name?}`: write the detail as a `type: report` file |
//! | `GET /api/accounts?journal=&today=` | the accounts editor's listing ([`accounts`]) |
//! | `PUT /api/accounts[/{id}]`, `POST /api/accounts/rename`, `POST /api/accounts/file` | its writes |
//!
//! **Which books.** Track reads the folder's default journals: a hand-made
//! `[reporter] journal` in `ledgeline.toml`, else the only standalone
//! journal, else every standalone journal. A hand-made
//! `[reporter] journals` narrows that to the journals it lists, inside the
//! folder only; an entry it can't use is a warning in the list (the
//! Problems drawer), and when none is usable the usual journals apply. A
//! request names one with `journal` (root-relative); the first is the
//! default.
//!
//! **Writes.** Every entry, goal and directive is the user's own, so it may
//! write through a link out of the folder (`Outside::WriteThrough`); nothing
//! here writes automatically. Writes take one lock so two of the app's own
//! never race; the core's revision checks catch everyone else. A saved
//! report never overwrites a file and goes only where Reporter may write
//! ([`reporter_core::ReportRoot::may_write`]).
//!
//! **Undo** remembers where in its file each of the last [`UNDO_DEPTH`]
//! entries of this run went (after a date sort, the file as it was), in
//! memory. Undoing takes the entry out only when the file still holds exactly
//! what the entry left (over the revision just read); anything else since
//! then refuses, and the entry stays undoable until it is undone. Once protected
//! books are locked nothing in them can be undone: what is kept holds their text.
//!
//! **Live.** After every write (an entry, an undo, a goal, a directive) the
//! server announces the file at once on the `changed` stream, as the
//! watcher would, so an open report re-runs without waiting for the
//! watcher's quiet period. The watcher's own event follows; the
//! blocks it re-asks for are cached by their files' fingerprints.
//!
//! **Quick log** reads a line as a tracker's entry
//! ([`quick::parse_with`]) and, when that fails, as a money entry
//! ([`money::parse`]: `cash $5 coffee`). A picked favourite fixes the
//! tracker, or the money pair and its commodity; the logger's date chip is
//! the default date. A money word naming several accounts answers `ask`
//! (the candidates) rather than an error, so the logger can offer them. A line
//! several journals can take answers `which` (the journals) until `journal`
//! says: the wrong books are worse than a question. A pick names its journal.
//!
//! **Full entry** writes one transaction of several rows through
//! [`reporter_core::track::log_full`], with undo as a quick entry has. A
//! template is a transaction tagged `template:NAME`; its rows prefill full
//! entry, and the entry made from it goes to the template's file without
//! the tag. Templates are read from the books on every request (nothing is
//! stored or configured); a tie of names is a warning in the list's
//! `warnings`, which the Problems drawer shows.

pub(crate) mod accounts;
mod wire;

use std::ops::{Deref, Range};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use axum::extract::rejection::JsonRejection;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::routing::{get, post, put};
use axum::{Extension, Json, Router};
use ledgeline_core::edit::JournalEditor;
use ledgeline_core::parse::{ParsedJournal, parse_journal_in};
use ledgeline_core::vault::{Fingerprint, Vault, VaultError, VaultPath};
use ledgeline_shell::security::no_store_json;
use reporter_core::render::dates::Day;
use reporter_core::report::{Frontmatter, Report};
use reporter_core::track::goals::goals;
use reporter_core::track::money::{self, MoneyError, MoneyLog};
use reporter_core::track::number::Marks;
use reporter_core::track::report::{Interval, report_text};
use reporter_core::track::{
    EntryAt, FullEntry, GoalPeriod, Kind, LogOptions, LogRequest, Logged, Outside, Row, TagIndex,
    Template, Templates, TrackError, Trackers, Value, declared_commodities, entry_accounts,
    entry_commodities, quick, summary,
};
use reporter_core::{Inputs, InputsError};
use serde::Deserialize;

use super::api::{ApiError, ApiResult, blocking, body, open_folder};
use super::blocks::{self, Selector};
use super::folder::{OpenFolder, Wrote};
use super::{AppState, prefs};
use ledgeline_core::ui_prefs::{Favourite, Patch};
use wire::{WireTracker, name_places, wire_entry, wire_tracker, wire_value};

/// How many entries can be undone.
pub(crate) const UNDO_DEPTH: usize = 20;

/// How many recent entries the detail lists.
const RECENT: usize = 30;

/// How deep the save-as-report folder list looks, and how many it lists.
const FOLDER_DEPTH: usize = 4;
const FOLDER_LIMIT: usize = 200;

/// What Track keeps between requests: the write lock and the undo stack.
#[derive(Default)]
pub(crate) struct TrackState {
    writes: tokio::sync::Mutex<()>,
    undo: Mutex<Undos>,
}

#[derive(Default)]
struct Undos {
    next: u64,
    stack: Vec<Arc<Undo>>,
}

/// One entry that can be taken out again.
struct Undo {
    token: String,
    root: PathBuf,
    file: VaultPath,
    /// The content the entry left: undo applies only while the file holds it.
    after: Fingerprint,
    restore: Restore,
}

/// How an undo gets the bytes before an entry back.
enum Restore {
    /// The entry is these bytes of the file: take them out.
    Cut(Range<usize>),
    /// A date sort moved other entries too: the file as it was.
    Whole(Vec<u8>),
}

impl Restore {
    /// How to get `before` back from `after`: only for a write that is one
    /// insertion, or that `sorted` the file.
    fn of(before: Vec<u8>, after: &[u8], sorted: bool) -> Option<Self> {
        match insertion(&before, after) {
            Some(entry) => Some(Self::Cut(entry)),
            None => sorted.then_some(Self::Whole(before)),
        }
    }

    fn before(&self, after: &[u8]) -> Vec<u8> {
        match self {
            Self::Cut(entry) => [&after[..entry.start], &after[entry.end..]].concat(),
            Self::Whole(before) => before.clone(),
        }
    }
}

/// The routes (the token is checked around them, with the rest of `/api`).
pub(crate) fn routes(track: Arc<TrackState>) -> Router<AppState> {
    Router::new()
        .route("/api/track", get(list))
        .route("/api/track/log", post(log))
        .route("/api/track/undo", post(undo))
        .route("/api/track/quick", post(quick_log))
        .route("/api/track/favourites", get(favourites).put(set_favourites))
        .route("/api/track/templates", get(templates))
        .route("/api/track/entry", post(full_entry))
        .route("/api/track/template", post(mark_template))
        .route("/api/track/goal", put(set_goal))
        .route("/api/track/save-as-tracker", post(save_as_tracker))
        .route("/api/track/new", post(new_tracker))
        .route("/api/track/commodity", post(declare_commodity))
        .route("/api/track/detail", get(detail))
        .route("/api/track/folders", get(folders))
        .route("/api/track/save-report", post(save_report))
        .merge(accounts::routes())
        .layer(Extension(track))
}

impl From<TrackError> for ApiError {
    fn from(error: TrackError) -> Self {
        let status = match &error {
            TrackError::Unknown(_) => StatusCode::NOT_FOUND,
            TrackError::Changed => StatusCode::CONFLICT,
            TrackError::Write { .. } => StatusCode::INTERNAL_SERVER_ERROR,
            TrackError::Ambiguous { .. }
            | TrackError::Invalid(_)
            | TrackError::Outside(_)
            | TrackError::Journal(_)
            | TrackError::Edit(_)
            | TrackError::Time(_) => StatusCode::BAD_REQUEST,
        };
        Self::status(status, error.to_string())
    }
}

// ===========================================================================
// The books
// ===========================================================================

/// The journals Track reads (see the [module docs](self)).
pub(crate) fn track_journals(folder: &OpenFolder) -> Result<Vec<VaultPath>, ApiError> {
    track_books(folder).map(|(journals, _)| journals)
}

/// [`track_journals`] and what `[reporter] journals` left out (for the
/// Problems drawer, through the list's `warnings`).
pub(crate) fn track_books(folder: &OpenFolder) -> Result<(Vec<VaultPath>, Vec<String>), ApiError> {
    let root = folder.report_root();
    let mut warnings = Vec::new();
    if let Some(narrowed) = root.track_journals_setting() {
        warnings = narrowed.warnings;
        if !narrowed.journals.is_empty() {
            return Ok((narrowed.journals, warnings));
        }
        warnings.push(format!(
            "`[reporter] {}` in ledgeline.toml names no journal Track can read, so it reads the \
             folder's usual journals",
            reporter_core::root::TRACK_JOURNALS
        ));
    }
    let journals = match root.resolve_journals(&VaultPath::root(), &Frontmatter::default()) {
        Ok(journals) => journals.paths,
        Err(InputsError::NoJournal { .. }) if !root.standalone_journals().is_empty() => {
            root.standalone_journals().to_vec()
        }
        Err(error) => return Err(ApiError::status(StatusCode::CONFLICT, error.to_string())),
    };
    Ok((journals, warnings))
}

/// One of Track's journals: `name` (root-relative), else the first.
pub(crate) fn pick_journal(folder: &OpenFolder, name: Option<&str>) -> Result<VaultPath, ApiError> {
    let journals = track_journals(folder)?;
    match name.filter(|n| !n.is_empty()) {
        None => journals
            .into_iter()
            .next()
            .ok_or_else(|| ApiError::status(StatusCode::CONFLICT, "this folder has no journal")),
        Some(name) => journals
            .into_iter()
            .find(|j| j.as_str() == name)
            .ok_or_else(|| {
                ApiError::status(
                    StatusCode::NOT_FOUND,
                    format!("{name:?} is not one of this folder's journals"),
                )
            }),
    }
}

/// What to call each of a folder's journals beside the others: as few of its
/// last path parts as tell it apart, without the extension (`business`, or
/// `2026/business` beside `2025/business`).
pub(crate) struct Places(Vec<(VaultPath, String)>);

impl Places {
    pub(crate) fn new(journals: &[VaultPath]) -> Self {
        let parts = |journal: &VaultPath| -> Vec<String> {
            let path = journal.as_str();
            let folder = path.rfind('/').map_or(0, |at| at + 1);
            let stem = path[folder..]
                .rfind('.')
                .filter(|dot| *dot > 0)
                .map_or(path, |dot| &path[..folder + dot]);
            stem.split('/').map(str::to_string).collect()
        };
        let all: Vec<Vec<String>> = journals.iter().map(parts).collect();
        let named = journals.iter().zip(&all).map(|(journal, own)| {
            let name = (1..=own.len())
                .map(|count| &own[own.len() - count..])
                .find(|end| all.iter().filter(|other| other.ends_with(end)).count() == 1)
                .map_or_else(|| journal.to_string(), |end| end.join("/"));
            (journal.clone(), name)
        });
        Self(named.collect())
    }

    /// The journal at `path`'s name; `None` when it isn't one of them.
    pub(crate) fn of(&self, path: &str) -> Option<&str> {
        self.0
            .iter()
            .find(|(journal, _)| journal.as_str() == path)
            .map(|(_, name)| name.as_str())
    }
}

/// The one of `found` (what has a favourite's account) it is: the one in its
/// own journal. When the folder has that journal no more (it was renamed), the
/// only one there is. A favourite that names none is the first.
pub(crate) fn favourites_own<'a, T>(
    favourite: &Favourite,
    places: &Places,
    found: &'a [T],
    journal_of: impl Fn(&T) -> &str,
) -> Option<&'a T> {
    let Some(own) = favourite.journal.as_deref() else {
        return found.first();
    };
    match found.iter().find(|t| journal_of(t) == own) {
        None if places.of(own).is_none() && found.len() == 1 => found.first(),
        exact => exact,
    }
}

/// The folder's vault as entries are written through: following links out,
/// under Ledgeline's guards ([`super::storage::Storage::books`]).
pub(crate) fn books_vault(folder: &OpenFolder) -> Arc<dyn Vault> {
    folder.storage().books()
}

/// Tell the open report a file changed now, as the watcher would after its
/// quiet period (see the [module docs](self)): the pre-flights are
/// forgotten and the SPA hears `changed` with the file (root-relative; a
/// file outside the folder by its name).
fn announce(folder: &OpenFolder, file: &VaultPath, wrote: Wrote) {
    folder.announce_written(std::slice::from_ref(file), wrote);
}

pub(crate) fn parse_books(
    vault: &dyn Vault,
    main: &VaultPath,
) -> Result<ParsedJournal, TrackError> {
    parse_journal_in(vault, main, &Default::default())
        .map_err(|e| TrackError::Journal(e.to_string()))
}

/// One of Track's journals, parsed for a request that only reads.
enum ReadBooks {
    /// The parse the open report's blocks share, and where in it.
    Shared(Arc<Inputs>, usize),
    Own(Box<ParsedJournal>),
}

impl Deref for ReadBooks {
    type Target = ParsedJournal;

    fn deref(&self) -> &ParsedJournal {
        match self {
            Self::Shared(inputs, at) => &inputs.parsed()[*at],
            Self::Own(parsed) => parsed,
        }
    }
}

/// `journal` for a request that only reads (a list, a preview): the
/// pre-flight's parse while every file it read still holds what it did, so
/// typing doesn't parse the books again. The check is Track's own because the
/// watcher may not watch a file outside the folder, and says a change late.
/// Books a report refuses (an include that can't be read) may still do for
/// Track, so those are parsed here. A write parses for itself again.
fn read_books(folder: &OpenFolder, journal: &VaultPath) -> Result<ReadBooks, TrackError> {
    let shared = folder.preflighted(journal).or_else(|| {
        let inputs = folder.inputs(std::slice::from_ref(journal)).ok()?;
        Some((inputs, 0))
    });
    if let Some((inputs, at)) = shared
        && inputs.parsed().get(at).is_some()
        && unchanged(folder, &inputs)
    {
        return Ok(ReadBooks::Shared(inputs, at));
    }
    parse_books(&*books_vault(folder), journal).map(|parsed| ReadBooks::Own(Box::new(parsed)))
}

/// Whether every file `inputs` read still holds the bytes it read (one it
/// looked for and didn't find has an empty revision).
fn unchanged(folder: &OpenFolder, inputs: &Inputs) -> bool {
    // The vault that read them: it has been told which links out to follow.
    let vault = folder.report_root().vault();
    inputs.sources().iter().all(|source| {
        let now = vault
            .read_pinned(&source.path, None)
            .map(|(_, revision)| revision.token())
            .unwrap_or_default();
        now == source.revision
    })
}

fn parse(vault: &dyn Vault, main: &VaultPath) -> Result<ParsedJournal, ApiError> {
    Ok(parse_books(vault, main)?)
}

/// `today` from a request (`YYYY-MM-DD`), else the local date.
fn today_of(today: Option<&str>) -> Result<String, ApiError> {
    match today {
        None | Some("") => Ok(blocks::local_today()),
        Some(today) if today.len() == 10 && Day::parse(today).is_some() => Ok(today.to_string()),
        Some(_) => Err(ApiError::bad_request(
            "today must be a date written YYYY-MM-DD",
        )),
    }
}

/// Whether the user asked Ledgeline to keep files in date order.
fn auto_sort(state: &AppState) -> bool {
    prefs::current(state)
        .prefs()
        .get(prefs::AUTO_SORT_JOURNAL)
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false)
}

/// Every tracker of one journal, as the wire carries it.
fn trackers_of(
    journal_path: &VaultPath,
    parsed: &ParsedJournal,
    today: &str,
) -> (Vec<WireTracker>, Vec<String>) {
    let journal = &parsed.journal;
    let trackers = Trackers::read(journal);
    let tags = TagIndex::build(journal);
    let declared = declared_commodities(parsed);
    let list = trackers
        .list
        .iter()
        .map(|tracker| {
            let goals = goals(journal, tracker);
            let card = summary::card(journal, tracker, &goals, today);
            wire_tracker(
                journal_path,
                tracker,
                &goals,
                card.as_ref(),
                &tags.chips(tracker),
                &declared,
            )
        })
        .collect();
    let warnings = trackers
        .warnings
        .iter()
        .chain(&Templates::read(journal).warnings)
        .map(ToString::to_string)
        .collect();
    (list, warnings)
}

// ===========================================================================
// List
// ===========================================================================

#[derive(Deserialize)]
struct ListQuery {
    today: Option<String>,
}

async fn list(State(state): State<AppState>, Query(query): Query<ListQuery>) -> ApiResult {
    let folder = open_folder(&state)?;
    let today = today_of(query.today.as_deref())?;
    let sort = {
        let state = state.clone();
        blocking(move || Ok(auto_sort(&state))).await?
    };
    let body = blocking(move || {
        let (journals, mut warnings) = track_books(&folder)?;
        let mut trackers = Vec::new();
        for journal in &journals {
            match read_books(&folder, journal) {
                Ok(parsed) => {
                    let (list, w) = trackers_of(journal, &parsed, &today);
                    trackers.extend(list);
                    warnings.extend(w);
                }
                Err(error) => warnings.push(format!("{journal}: {error}")),
            }
        }
        name_places(&mut trackers, &Places::new(&journals));
        Ok(serde_json::json!({
            "journals": journals.iter().map(VaultPath::as_str).collect::<Vec<_>>(),
            "today": today,
            "autoSort": sort,
            "trackers": trackers,
            "warnings": warnings,
        }))
    })
    .await?;
    Ok(no_store_json(body))
}

// ===========================================================================
// Log, undo, quick log
// ===========================================================================

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TagBody {
    name: String,
    value: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct LogBody {
    journal: Option<String>,
    tracker: String,
    /// The value as typed (`3.1`, `3.1 mi`, `45m`, `9:00-10:30`); none (or
    /// empty) for a check.
    value: Option<String>,
    /// `YYYY-MM-DD`, `today`, `yesterday` or a weekday.
    date: Option<String>,
    #[serde(default)]
    tags: Vec<TagBody>,
    #[serde(default)]
    note: String,
    today: Option<String>,
}

async fn log(
    State(state): State<AppState>,
    Extension(track): Extension<Arc<TrackState>>,
    payload: Result<Json<LogBody>, JsonRejection>,
) -> ApiResult {
    let request = body(payload)?;
    let folder = open_folder(&state)?;
    let today = today_of(request.today.as_deref())?;
    let auto_sort = {
        let state = state.clone();
        blocking(move || Ok(auto_sort(&state))).await?
    };
    let _write = track.writes.lock().await;
    let track = Arc::clone(&track);
    let answer = blocking(move || {
        let main = pick_journal(&folder, request.journal.as_deref())?;
        let vault = books_vault(&folder);
        let parsed = parse(&*vault, &main)?;
        let trackers = Trackers::read(&parsed.journal);
        let tracker = trackers.find(&request.tracker)?;
        let value = match request.value.as_deref().map(str::trim) {
            None | Some("") if tracker.kind == Kind::Check => Value::Check,
            None | Some("") => {
                return Err(ApiError::bad_request(format!(
                    "{} needs a value",
                    tracker.account
                )));
            }
            Some(text) => quick::value(tracker, text)?,
        };
        let date = quick::date(request.date.as_deref().unwrap_or("today"), &today)
            .ok_or_else(|| ApiError::bad_request("that is not a date"))?;
        let log = LogRequest {
            tracker: tracker.account.clone(),
            value,
            date,
            tags: request
                .tags
                .into_iter()
                .map(|t| (t.name.trim().to_string(), t.value.trim().to_string()))
                .filter(|(name, _)| !name.is_empty())
                .collect(),
            note: request.note.trim().to_string(),
        };
        write_entry(&folder, &track, &vault, &main, &log, auto_sort)
    })
    .await?;
    Ok(no_store_json(answer))
}

/// Log `request`, keeping what undo needs, and answer with what was written.
fn write_entry(
    folder: &OpenFolder,
    track: &TrackState,
    vault: &Arc<dyn Vault>,
    main: &VaultPath,
    request: &LogRequest,
    auto_sort: bool,
) -> Result<serde_json::Value, ApiError> {
    let options = log_options(auto_sort);
    with_undo(folder, track, &request.date, || {
        reporter_core::track::log(Arc::clone(vault), main, request, &options)
    })
}

/// Log a money line's entry, keeping what undo needs, and answer as
/// [`write_entry`] does.
fn write_money(
    folder: &OpenFolder,
    track: &TrackState,
    vault: &Arc<dyn Vault>,
    main: &VaultPath,
    request: &MoneyLog,
    auto_sort: bool,
) -> Result<serde_json::Value, ApiError> {
    let options = log_options(auto_sort);
    with_undo(folder, track, &request.date, || {
        reporter_core::track::log_money(Arc::clone(vault), main, request, &options)
    })
}

/// A user's own entry: written through a link out of the folder.
fn log_options(auto_sort: bool) -> LogOptions {
    LogOptions {
        auto_sort,
        outside: Outside::WriteThrough,
    }
}

/// Run `write` (an entry), keep what undo needs, announce the file, and
/// answer with what was written. Undo goes by the bytes the write itself read
/// and wrote ([`Logged::write`], revision-checked), never a read of its own,
/// so an outside edit can't be taken for "before"; and only when the write
/// is exactly an insertion into them (or a date sort of them).
fn with_undo(
    folder: &OpenFolder,
    track: &TrackState,
    date: &str,
    write: impl FnOnce() -> Result<Logged, TrackError>,
) -> Result<serde_json::Value, ApiError> {
    let logged = write()?;
    let reporter_core::track::FileWrite {
        before,
        after,
        revision,
    } = logged.write;
    announce(
        folder,
        &logged.target.file,
        Wrote::Entries { before: &before },
    );
    let undo = Restore::of(before, &after, logged.moved > 0).map(|restore| {
        track.push_undo(
            folder.root().to_path_buf(),
            logged.target.file.clone(),
            revision.fingerprint,
            restore,
        )
    });
    Ok(serde_json::json!({
        "account": logged.account,
        "file": logged.target.file.as_str(),
        "why": logged.target.why.phrase(),
        "text": logged.text,
        "moved": logged.moved,
        "undeclaredCommodity": logged.undeclared_commodity,
        "undo": undo,
        "date": date,
    }))
}

/// The bytes of `after` that make it `before` with one insertion, if it is.
fn insertion(before: &[u8], after: &[u8]) -> Option<Range<usize>> {
    if after.len() <= before.len() {
        return None;
    }
    let prefix = before.iter().zip(after).take_while(|(a, b)| a == b).count();
    let suffix = before[prefix..]
        .iter()
        .rev()
        .zip(after[prefix..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    (prefix + suffix == before.len()).then(|| prefix..after.len() - suffix)
}

impl TrackState {
    fn push_undo(
        &self,
        root: PathBuf,
        file: VaultPath,
        after: Fingerprint,
        restore: Restore,
    ) -> String {
        let mut undos = self.undo.lock().unwrap_or_else(PoisonError::into_inner);
        undos.next += 1;
        let token = format!("u{}", undos.next);
        undos.stack.push(Arc::new(Undo {
            token: token.clone(),
            root,
            file,
            after,
            restore,
        }));
        let excess = undos.stack.len().saturating_sub(UNDO_DEPTH);
        undos.stack.drain(..excess);
        token
    }

    fn undo_of(&self, token: &str) -> Option<Arc<Undo>> {
        let undos = self.undo.lock().unwrap_or_else(PoisonError::into_inner);
        undos.stack.iter().find(|u| u.token == token).cloned()
    }

    fn forget_undo(&self, token: &str) {
        let mut undos = self.undo.lock().unwrap_or_else(PoisonError::into_inner);
        undos.stack.retain(|u| u.token != token);
    }

    /// Nothing can be undone any more. A token is never given out twice.
    #[cfg(any(feature = "server", test))]
    pub(crate) fn clear_undo(&self) {
        let mut undos = self.undo.lock().unwrap_or_else(PoisonError::into_inner);
        undos.stack.clear();
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UndoBody {
    undo: String,
}

async fn undo(
    State(state): State<AppState>,
    Extension(track): Extension<Arc<TrackState>>,
    payload: Result<Json<UndoBody>, JsonRejection>,
) -> ApiResult {
    let UndoBody { undo } = body(payload)?;
    let folder = open_folder(&state)?;
    let _write = track.writes.lock().await;
    let track = Arc::clone(&track);
    let file = blocking(move || {
        let entry = track.undo_of(&undo).ok_or_else(|| {
            ApiError::status(
                StatusCode::NOT_FOUND,
                "that entry can't be undone any more (only this session's last entries can)",
            )
        })?;
        if entry.root != folder.root() {
            return Err(ApiError::status(
                StatusCode::CONFLICT,
                "that entry was made in another folder",
            ));
        }
        let vault = books_vault(&folder);
        // The revision is the file's as it is now: an undo of a later entry
        // replaced the one this entry's write left.
        let (current, revision) = vault
            .read_pinned(&entry.file, None)
            .map_err(|e| ApiError::internal(format!("{}: {}", entry.file, e.kind())))?;
        if !entry.after.content_matches(&revision.fingerprint) {
            return Err(ApiError::status(
                StatusCode::CONFLICT,
                format!(
                    "{} changed since that entry was made, so it wasn't undone; remove it by hand",
                    entry.file
                ),
            ));
        }
        match vault.replace(&entry.file, &entry.restore.before(&current), &revision) {
            Ok(_) => {
                track.forget_undo(&undo);
                announce(&folder, &entry.file, Wrote::Entries { before: &current });
                Ok(entry.file.to_string())
            }
            Err(VaultError::Changed { .. }) => Err(ApiError::status(
                StatusCode::CONFLICT,
                format!("{} changed on disk; the entry wasn't undone", entry.file),
            )),
            Err(error) => Err(ApiError::internal(format!(
                "{} could not be written: {}",
                entry.file,
                error.kind()
            ))),
        }
    })
    .await?;
    Ok(no_store_json(serde_json::json!({ "file": file })))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct QuickBody {
    line: String,
    today: Option<String>,
    /// Write it (else only read it back).
    #[serde(default)]
    log: bool,
    /// The logger's date chip: a date word (`yesterday`, `mon`, `12-03`,
    /// ISO); the line's own date wins.
    date: Option<String>,
    /// A picked favourite: the tracker, or the money pair and commodity.
    pick: Option<PickBody>,
    /// The journal chosen when several could take the line (`which`).
    journal: Option<String>,
}

#[derive(Deserialize, Clone)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PickBody {
    account: String,
    from: Option<String>,
    commodity: Option<String>,
    /// The journal it is in: no other is asked.
    journal: Option<String>,
}

/// One journal's reading of a quick-log line.
enum Reading {
    Tracker(quick::QuickLog),
    Money(MoneyLog),
    /// A money word naming several accounts.
    Ask {
        word: String,
        candidates: Vec<String>,
    },
}

/// Read `request`'s line against one journal: as a tracker's entry, else
/// (no tracker picked) as a money line. A money line's own failure is the
/// answer only when the line looks like money (an amount with its
/// currency); else the tracker's is.
fn read_line(
    parsed: &ParsedJournal,
    trackers: &Trackers,
    request: &QuickBody,
    today: &str,
    date: Option<&str>,
) -> Result<Reading, ApiError> {
    let money_with = |fixed: money::Fixed<'_>| match money::parse(
        &request.line,
        &parsed.journal,
        trackers,
        today,
        fixed,
    ) {
        Ok(read) => Ok(Reading::Money(read)),
        Err(MoneyError::Ambiguous { word, candidates }) => Ok(Reading::Ask { word, candidates }),
        Err(MoneyError::Invalid(text)) => Err(text),
    };
    let pick = request.pick.as_ref();
    if let Some(pick) = pick.filter(|p| p.from.as_deref().is_some_and(|f| !f.trim().is_empty())) {
        let fixed = money::Fixed {
            pair: Some((
                pick.account.as_str(),
                pick.from.as_deref().unwrap_or_default(),
            )),
            commodity: pick.commodity.as_deref().filter(|c| !c.is_empty()),
            date,
        };
        return money_with(fixed).map_err(ApiError::bad_request);
    }
    let options = quick::Options {
        tracker: pick.map(|p| p.account.as_str()),
        date,
    };
    match quick::parse_with(&request.line, trackers, today, options) {
        Ok(read) => Ok(Reading::Tracker(read)),
        Err(error) if pick.is_some() => Err(error.into()),
        Err(error) => {
            let fixed = money::Fixed {
                date,
                ..money::Fixed::default()
            };
            match money_with(fixed) {
                Ok(reading) => Ok(reading),
                Err(text) if money::looks_like_money(&request.line, &parsed.journal) => {
                    Err(ApiError::bad_request(text))
                }
                Err(_) => Err(error.into()),
            }
        }
    }
}

async fn quick_log(
    State(state): State<AppState>,
    Extension(track): Extension<Arc<TrackState>>,
    payload: Result<Json<QuickBody>, JsonRejection>,
) -> ApiResult {
    let request = body(payload)?;
    let folder = open_folder(&state)?;
    let today = today_of(request.today.as_deref())?;
    let auto_sort = {
        let state = state.clone();
        blocking(move || Ok(auto_sort(&state))).await?
    };
    let _write = if request.log {
        Some(track.writes.lock().await)
    } else {
        None
    };
    let track = Arc::clone(&track);
    let answer = blocking(move || {
        let date = match request.date.as_deref().map(str::trim) {
            None | Some("") => None,
            Some(word) => Some(quick::date(word, &today).ok_or_else(|| {
                ApiError::bad_request(format!("`{word}` is not a date (yesterday, mon, 12-03)"))
            })?),
        };
        let vault = books_vault(&folder);
        let journals = track_journals(&folder)?;
        let places = Places::new(&journals);
        let own = request.pick.as_ref().and_then(|p| p.journal.as_deref());
        let asked = match own.filter(|j| !j.is_empty()) {
            Some(own) => vec![pick_journal(&folder, Some(own))?],
            None => journals.clone(),
        };
        let mut first_error: Option<ApiError> = None;
        let mut read = Vec::new();
        for main in asked {
            // For a log too: what it writes, it reads again itself.
            let parsed = match read_books(&folder, &main) {
                Ok(parsed) => parsed,
                // One that can't be read is no reason to refuse another's.
                Err(_) if !read.is_empty() => continue,
                Err(error) => return Err(error.into()),
            };
            let trackers = Trackers::read(&parsed.journal);
            match read_line(&parsed, &trackers, &request, &today, date.as_deref()) {
                Ok(reading) => read.push((main, parsed, trackers, reading)),
                // An unknown tracker or account may be another journal's.
                Err(error) => {
                    first_error.get_or_insert(error);
                }
            }
        }
        let chosen = read
            .iter()
            .position(|(main, ..)| request.journal.as_deref() == Some(main.as_str()));
        if read.len() > 1 && chosen.is_none() {
            let which: Vec<(&str, &str)> = read
                .iter()
                .map(|(main, ..)| (main.as_str(), places.of(main.as_str()).unwrap_or_default()))
                .collect();
            if request.log {
                let names: Vec<&str> = which.iter().map(|(_, name)| *name).collect();
                return Err(ApiError::bad_request(format!(
                    "this could go to {}; pick one",
                    names.join(" or ")
                )));
            }
            let which: Vec<_> = which
                .iter()
                .map(|(journal, name)| serde_json::json!({"journal": journal, "name": name}))
                .collect();
            return Ok(serde_json::json!({ "which": which }));
        }
        // Where it goes is worth saying once there is a choice of books.
        let place = |main: &VaultPath| {
            (journals.len() > 1)
                .then(|| places.of(main.as_str()))
                .flatten()
        };
        if let Some((main, parsed, trackers, reading)) =
            read.into_iter().nth(chosen.unwrap_or_default())
        {
            return match reading {
                Reading::Ask { word, candidates } => {
                    if request.log {
                        return Err(ApiError::bad_request(format!(
                            "`{word}` could be {}; pick one",
                            candidates.join(", ")
                        )));
                    }
                    Ok(serde_json::json!({
                        "ask": {"journal": main.as_str(), "word": word, "candidates": candidates},
                    }))
                }
                Reading::Tracker(read) => {
                    let tracker = trackers.get(&read.tracker).ok_or_else(|| {
                        ApiError::internal("the tracker read is not in the journal")
                    })?;
                    let preview = serde_json::json!({
                        "type": "tracker",
                        "journal": main.as_str(),
                        "place": place(&main),
                        "tracker": tracker.account,
                        "kind": tracker.kind.name(),
                        "unit": tracker.unit,
                        "value": wire_value(&read.value, tracker.unit.as_deref()),
                        "date": read.date,
                        "tags": tags_json(&read.tags),
                        "note": read.note,
                    });
                    if !request.log {
                        return Ok(serde_json::json!({ "preview": preview }));
                    }
                    let logged =
                        write_entry(&folder, &track, &vault, &main, &read.request(), auto_sort)?;
                    Ok(serde_json::json!({ "preview": preview, "logged": logged }))
                }
                Reading::Money(read) => {
                    let txn =
                        reporter_core::track::entry::money_transaction(&parsed.journal, &read)?;
                    let amount = txn
                        .postings
                        .first()
                        .and_then(|p| p.amounts.first())
                        .map(ledgeline_core::edit::render_amount)
                        .unwrap_or_default();
                    let preview = serde_json::json!({
                        "type": "money",
                        "journal": main.as_str(),
                        "place": place(&main),
                        "to": read.to,
                        "from": read.from,
                        "amount": amount,
                        "commodity": read.commodity,
                        "date": read.date,
                        "tags": tags_json(&read.tags),
                        "note": read.note,
                        "text": ledgeline_core::edit::format_transaction(&txn),
                    });
                    if !request.log {
                        return Ok(serde_json::json!({ "preview": preview }));
                    }
                    let logged = write_money(&folder, &track, &vault, &main, &read, auto_sort)?;
                    Ok(serde_json::json!({ "preview": preview, "logged": logged }))
                }
            };
        }
        Err(first_error.unwrap_or_else(|| ApiError::bad_request("type a tracker and a value")))
    })
    .await?;
    Ok(no_store_json(answer))
}

fn tags_json(tags: &[(String, String)]) -> Vec<serde_json::Value> {
    tags.iter()
        .map(|(n, v)| serde_json::json!({"name": n, "value": v}))
        .collect()
}

// ===========================================================================
// Favourites
// ===========================================================================

/// How many recent trackers follow the pinned favourites (slots 6–0).
const RECENT_SLOTS: usize = 5;

/// The pinned favourites, as saved for this folder.
pub(crate) fn pinned(state: &AppState) -> Vec<Favourite> {
    prefs::current(state)
        .prefs()
        .get("reporter")
        .and_then(|group| group.get("favourites"))
        .and_then(serde_json::Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|f| {
                    let text = |key: &str| f.get(key).and_then(serde_json::Value::as_str);
                    match text("template") {
                        Some(name) => Favourite::template(name).ok(),
                        None => Favourite::new(text("account")?, text("commodity"), text("from"))
                            .and_then(|f| f.in_journal(text("journal")))
                            .ok(),
                    }
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The logger's slots: the pinned favourites (1–5), then the trackers and
/// templates most recently used that aren't pinned (6–0). Each says which
/// journal and tracker (or template) it is, or that it isn't in the books
/// any more.
fn slots(folder: &OpenFolder, pinned: &[Favourite]) -> Result<Vec<serde_json::Value>, ApiError> {
    let mut trackers: Vec<(VaultPath, reporter_core::track::Tracker)> = Vec::new();
    let mut accounts: Vec<(VaultPath, Vec<String>)> = Vec::new();
    let mut templates: Vec<(VaultPath, Template)> = Vec::new();
    let journals = track_journals(folder)?;
    let places = Places::new(&journals);
    for journal in journals {
        let Ok(parsed) = read_books(folder, &journal) else {
            continue;
        };
        let read = Trackers::read(&parsed.journal);
        accounts.push((
            journal.clone(),
            money::money_accounts(&parsed.journal, &read),
        ));
        trackers.extend(read.list.into_iter().map(|t| (journal.clone(), t)));
        templates.extend(
            Templates::read(&parsed.journal)
                .list
                .into_iter()
                .map(|t| (journal.clone(), t)),
        );
    }
    let tracker_of = |favourite: &Favourite| {
        let same: Vec<&(VaultPath, reporter_core::track::Tracker)> = trackers
            .iter()
            .filter(|(_, t)| t.account == favourite.account)
            .collect();
        favourites_own(favourite, &places, &same, |(journal, _)| journal.as_str()).copied()
    };
    let slot = |key: usize, kind: &str, favourite: &Favourite| {
        if let Some(name) = &favourite.template {
            let journal = templates
                .iter()
                .find(|(_, t)| t.name == *name)
                .map(|(journal, _)| journal.as_str());
            return serde_json::json!({
                "key": key % 10,
                "kind": kind,
                "account": "",
                "from": null,
                "commodity": null,
                "template": name,
                "journal": journal,
                "place": null,
                "trackerKind": null,
                "missing": journal.is_none(),
            });
        }
        let tracker = tracker_of(favourite);
        // Every journal it could be in.
        let within: Vec<&VaultPath> = match &favourite.from {
            Some(from) => accounts
                .iter()
                .filter(|(_, list)| list.contains(&favourite.account) && list.contains(from))
                .map(|(journal, _)| journal)
                .collect(),
            None => trackers
                .iter()
                .filter(|(_, t)| t.account == favourite.account)
                .map(|(journal, _)| journal)
                .collect(),
        };
        let journal =
            favourites_own(favourite, &places, &within, |j| j.as_str()).map(|j| j.as_str());
        serde_json::json!({
            "key": key % 10,
            "kind": kind,
            "account": favourite.account,
            "from": favourite.from,
            "commodity": favourite.commodity,
            "template": null,
            "journal": journal.or(favourite.journal.as_deref()),
            "place": journal.filter(|_| within.len() > 1).and_then(|j| places.of(j)),
            "trackerKind": tracker.filter(|_| favourite.from.is_none()).map(|(_, t)| t.kind.name()),
            "missing": journal.is_none(),
        })
    };
    let mut out: Vec<serde_json::Value> = pinned
        .iter()
        .take(prefs::PINNED_SLOTS)
        .enumerate()
        .map(|(at, f)| slot(at + 1, "pinned", f))
        .collect();
    // The recents: (last used, name, favourite), trackers and templates alike.
    let pinned_trackers: Vec<(&VaultPath, &str)> = pinned
        .iter()
        .filter(|p| p.template.is_none() && p.from.is_none())
        .filter_map(tracker_of)
        .map(|(journal, t)| (journal, t.account.as_str()))
        .collect();
    let mut recent: Vec<(&str, &str, Favourite)> = trackers
        .iter()
        .filter(|(journal, t)| !pinned_trackers.contains(&(journal, t.account.as_str())))
        .filter_map(|(journal, t)| {
            let favourite = Favourite {
                account: t.account.clone(),
                commodity: t.unit.clone(),
                from: None,
                template: None,
                journal: Some(journal.to_string()),
            };
            Some((t.usage.last.as_deref()?, t.account.as_str(), favourite))
        })
        .chain(
            templates
                .iter()
                .filter(|(_, t)| !pinned.iter().any(|p| p.template.as_ref() == Some(&t.name)))
                .filter_map(|(_, t)| {
                    let favourite = Favourite::template(&t.name).ok()?;
                    Some((t.last_used.as_deref()?, t.name.as_str(), favourite))
                }),
        )
        .collect();
    // Latest first; ties by name.
    recent.sort_by(|a, b| b.0.cmp(a.0).then(a.1.cmp(b.1)));
    out.extend(
        recent
            .into_iter()
            .take(RECENT_SLOTS)
            .enumerate()
            .map(|(at, (_, _, favourite))| {
                slot(prefs::PINNED_SLOTS + at + 1, "recent", &favourite)
            }),
    );
    Ok(out)
}

async fn favourites(State(state): State<AppState>) -> ApiResult {
    let folder = open_folder(&state)?;
    let answer = blocking(move || {
        let pinned = pinned(&state);
        Ok(serde_json::json!({ "slots": slots(&folder, &pinned)? }))
    })
    .await?;
    Ok(no_store_json(answer))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FavouritesBody {
    pinned: serde_json::Value,
}

async fn set_favourites(
    State(state): State<AppState>,
    payload: Result<Json<FavouritesBody>, JsonRejection>,
) -> ApiResult {
    let FavouritesBody { pinned: list } = body(payload)?;
    let folder = open_folder(&state)?;
    let answer = blocking(move || {
        let patch = Patch::from_json(
            &prefs::SCHEMA,
            &serde_json::json!({ "reporter": { "favourites": list } }),
        )?;
        prefs::apply(&state, &patch)?;
        let pinned = pinned(&state);
        Ok(serde_json::json!({ "slots": slots(&folder, &pinned)? }))
    })
    .await?;
    Ok(no_store_json(answer))
}

// ===========================================================================
// Full entry and templates
// ===========================================================================

/// A template as the wire carries it: every text from the books, shown by
/// the client as text (F10).
fn wire_template(vault: &dyn Vault, journal: &VaultPath, template: &Template) -> serde_json::Value {
    let file = vault
        .vault_path(&template.file)
        .map(|p| p.to_string())
        .unwrap_or_else(|_| {
            template
                .file
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default()
        });
    serde_json::json!({
        "journal": journal.as_str(),
        "name": template.name,
        "date": template.date,
        "description": template.description,
        "tags": tags_json(&template.tags),
        "rows": template.rows.iter().map(|r| serde_json::json!({
            "account": r.account,
            "amount": r.amount.map(wire::plain),
            "commodity": r.commodity,
            "level": r.level,
            "real": r.real,
        })).collect::<Vec<_>>(),
        "file": file,
        "line": template.line,
        "lastUsed": template.last_used,
    })
}

/// Full entry's data: every journal's templates, its accounts with the
/// commodity a new row in each starts with (F2), and its commodities.
async fn templates(State(state): State<AppState>) -> ApiResult {
    let folder = open_folder(&state)?;
    let answer = blocking(move || {
        let vault = books_vault(&folder);
        let mut templates = Vec::new();
        let mut accounts = Vec::new();
        let mut commodities = Vec::new();
        let mut warnings = Vec::new();
        for journal in track_journals(&folder)? {
            match read_books(&folder, &journal) {
                Ok(parsed) => {
                    let declared = declared_commodities(&parsed);
                    commodities.push(serde_json::json!({
                        "journal": journal.as_str(),
                        "names": entry_commodities(&parsed.journal, &declared),
                    }));
                    let read = Templates::read(&parsed.journal);
                    templates.extend(
                        read.list
                            .iter()
                            .map(|t| wire_template(&*vault, &journal, t)),
                    );
                    warnings.extend(read.warnings.iter().map(ToString::to_string));
                    accounts.extend(entry_accounts(&parsed.journal).into_iter().map(|a| {
                        serde_json::json!({
                            "journal": journal.as_str(),
                            "account": a.account,
                            "unit": a.unit,
                        })
                    }));
                }
                Err(error) => warnings.push(format!("{journal}: {error}")),
            }
        }
        Ok(serde_json::json!({
            "templates": templates,
            "accounts": accounts,
            "commodities": commodities,
            "warnings": warnings,
        }))
    })
    .await?;
    Ok(no_store_json(answer))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RowBody {
    account: String,
    /// The amount as typed (`15`, `-4.50`); none or empty for the one real
    /// row left to balance.
    amount: Option<String>,
    commodity: Option<String>,
    #[serde(default)]
    level: bool,
    #[serde(default)]
    real: bool,
    #[serde(default)]
    comment: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct EntryBody {
    journal: Option<String>,
    /// A date word (`yesterday`, `mon`, `12-03`, ISO); today when none.
    date: Option<String>,
    #[serde(default)]
    description: String,
    #[serde(default)]
    tags: Vec<TagBody>,
    #[serde(default)]
    note: String,
    rows: Vec<RowBody>,
    /// Save the entry as a template by this name (F5).
    save_as: Option<String>,
    /// The template the entry was made from: it goes to that file (F3).
    template: Option<String>,
    today: Option<String>,
    /// Write it (else only read it back).
    #[serde(default)]
    log: bool,
}

/// The body as a [`FullEntry`], numbers read by the books' `marks` and
/// blanks dropped.
fn full_entry_of(request: &EntryBody, today: &str, marks: &Marks) -> Result<FullEntry, ApiError> {
    let date = quick::date(request.date.as_deref().unwrap_or("today"), today).ok_or_else(|| {
        ApiError::bad_request(format!(
            "`{}` is not a date (yesterday, mon, 12-03)",
            request.date.as_deref().unwrap_or_default()
        ))
    })?;
    let rows = request
        .rows
        .iter()
        .enumerate()
        .map(|(at, row)| {
            let commodity = row
                .commodity
                .as_deref()
                .map(str::trim)
                .filter(|c| !c.is_empty());
            let amount = match row.amount.as_deref().map(str::trim) {
                None | Some("") => None,
                Some(text) => Some(
                    marks
                        .of_commodity(commodity)
                        .read(text)
                        .map_err(|why| ApiError::bad_request(format!("row {}: {why}", at + 1)))?,
                ),
            };
            Ok(Row {
                account: row.account.trim().to_string(),
                amount,
                commodity: commodity.map(str::to_string),
                level: row.level,
                real: row.real,
                comment: row.comment.trim().to_string(),
            })
        })
        .collect::<Result<Vec<_>, ApiError>>()?;
    Ok(FullEntry {
        date,
        description: request.description.trim().to_string(),
        tags: request
            .tags
            .iter()
            .map(|t| (t.name.trim().to_string(), t.value.trim().to_string()))
            .filter(|(name, _)| !name.is_empty())
            .collect(),
        note: request.note.trim().to_string(),
        rows,
        save_as: request
            .save_as
            .as_deref()
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .map(str::to_string),
    })
}

/// Read a full entry back (the logger's preview, with the reason it can't
/// be written when it can't), and with `log` write it.
async fn full_entry(
    State(state): State<AppState>,
    Extension(track): Extension<Arc<TrackState>>,
    payload: Result<Json<EntryBody>, JsonRejection>,
) -> ApiResult {
    let request = body(payload)?;
    let folder = open_folder(&state)?;
    let today = today_of(request.today.as_deref())?;
    let auto_sort = {
        let state = state.clone();
        blocking(move || Ok(auto_sort(&state))).await?
    };
    let _write = if request.log {
        Some(track.writes.lock().await)
    } else {
        None
    };
    let track = Arc::clone(&track);
    let answer = blocking(move || {
        let main = pick_journal(&folder, request.journal.as_deref())?;
        let template = request.template.as_deref().filter(|t| !t.trim().is_empty());
        let vault = books_vault(&folder);
        let (entry, target, txn) = {
            let editor = JournalEditor::open_in(Arc::clone(&vault), main.clone())
                .map_err(TrackError::from)?;
            let entry = full_entry_of(&request, &today, &Marks::of(editor.journal()))?;
            let (target, txn) = reporter_core::track::plan_full(&editor, &entry, template)?;
            (entry, target, txn)
        };
        let preview = serde_json::json!({
            "journal": main.as_str(),
            "file": target.file.as_str(),
            "why": target.why.phrase(),
            "date": entry.date,
            "text": ledgeline_core::edit::format_transaction(&txn),
        });
        if !request.log {
            return Ok(serde_json::json!({ "preview": preview }));
        }
        let options = log_options(auto_sort);
        let logged = with_undo(&folder, &track, &entry.date, || {
            reporter_core::track::log_full(Arc::clone(&vault), &main, &entry, template, &options)
        })?;
        Ok(serde_json::json!({ "preview": preview, "logged": logged }))
    })
    .await?;
    Ok(no_store_json(answer))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct MarkBody {
    journal: Option<String>,
    /// The entry's file, root-relative, as the detail lists it.
    file: String,
    /// Its header's line.
    line: u32,
    /// Its date, checked against what is at that line now.
    date: String,
    /// Its note (the description) as the detail listed it, checked too when
    /// sent.
    #[serde(default)]
    note: Option<String>,
    name: String,
}

/// "Use as template…" (F5): `template:NAME` on an existing entry's header.
async fn mark_template(
    State(state): State<AppState>,
    Extension(track): Extension<Arc<TrackState>>,
    payload: Result<Json<MarkBody>, JsonRejection>,
) -> ApiResult {
    let request = body(payload)?;
    let folder = open_folder(&state)?;
    let _write = track.writes.lock().await;
    let answer = blocking(move || {
        let main = pick_journal(&folder, request.journal.as_deref())?;
        let file = VaultPath::new(&request.file).map_err(|_| {
            ApiError::bad_request(format!("{:?} is not a file of the books", request.file))
        })?;
        let at = EntryAt {
            file,
            line: request.line,
            date: request.date,
            description: request.note,
        };
        let marked = match reporter_core::track::mark_template(
            books_vault(&folder),
            &main,
            &at,
            &request.name,
            Outside::WriteThrough,
        ) {
            Err(TrackError::Changed) => {
                return Err(ApiError::status(
                    StatusCode::CONFLICT,
                    format!(
                        "the entry at {}:{} isn't the one listed any more; reload and try again",
                        at.file, at.line
                    ),
                ));
            }
            other => other?,
        };
        announce(&folder, &marked.file, Wrote::Anything);
        Ok(serde_json::json!({ "file": marked.file.as_str(), "name": marked.name }))
    })
    .await?;
    Ok(no_store_json(answer))
}

// ===========================================================================
// Goals, trackers, commodities
// ===========================================================================

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct GoalBody {
    journal: Option<String>,
    tracker: String,
    period: String,
    /// The goal per period; none to remove it.
    amount: Option<String>,
}

fn parse_period(text: &str) -> Result<GoalPeriod, ApiError> {
    GoalPeriod::parse(text).ok_or_else(|| {
        ApiError::bad_request(format!(
            "{text:?} is not a goal period (daily, weekly, monthly, quarterly, yearly, every weekday)"
        ))
    })
}

async fn set_goal(
    State(state): State<AppState>,
    Extension(track): Extension<Arc<TrackState>>,
    payload: Result<Json<GoalBody>, JsonRejection>,
) -> ApiResult {
    let request = body(payload)?;
    let folder = open_folder(&state)?;
    let _write = track.writes.lock().await;
    let answer = blocking(move || {
        let main = pick_journal(&folder, request.journal.as_deref())?;
        let period = parse_period(&request.period)?;
        let amount = match request.amount.as_deref().map(str::trim) {
            None | Some("") => None,
            Some(text) => {
                let trackers = Trackers::read(&read_books(&folder, &main)?.journal);
                let mark = trackers.find(&request.tracker)?.mark;
                Some(mark.read(text).map_err(ApiError::bad_request)?)
            }
        };
        let written = reporter_core::track::set_goal(
            books_vault(&folder),
            &main,
            &request.tracker,
            period,
            amount,
            Outside::WriteThrough,
        )?;
        if written.changed {
            announce(&folder, &written.file, Wrote::Anything);
        }
        Ok(serde_json::json!({
            "file": written.file.as_str(),
            "changed": written.changed,
            "warning": written.warning,
        }))
    })
    .await?;
    Ok(no_store_json(answer))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DeclareBody {
    journal: Option<String>,
    account: String,
    kind: String,
    unit: Option<String>,
}

fn parse_kind(text: &str) -> Result<Kind, ApiError> {
    Kind::parse(text).ok_or_else(|| {
        ApiError::bad_request(format!(
            "{text:?} is not a tracker kind (sum, level, check, duration, score, money)"
        ))
    })
}

fn declared_json(declared: &reporter_core::track::declare::Declared) -> serde_json::Value {
    serde_json::json!({
        "file": declared.file.as_str(),
        "line": declared.line,
        "added": declared.added,
        "changed": declared.changed,
        "missingCommodity": declared.missing_commodity,
    })
}

async fn save_as_tracker(
    State(state): State<AppState>,
    Extension(track): Extension<Arc<TrackState>>,
    payload: Result<Json<DeclareBody>, JsonRejection>,
) -> ApiResult {
    let request = body(payload)?;
    let folder = open_folder(&state)?;
    let _write = track.writes.lock().await;
    let answer = blocking(move || {
        let main = pick_journal(&folder, request.journal.as_deref())?;
        let declared = reporter_core::track::save_as_tracker(
            books_vault(&folder),
            &main,
            request.account.trim(),
            parse_kind(&request.kind)?,
            request.unit.as_deref(),
            Outside::WriteThrough,
        )?;
        if declared.changed {
            announce(&folder, &declared.file, Wrote::Anything);
        }
        Ok(declared_json(&declared))
    })
    .await?;
    Ok(no_store_json(answer))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct NewGoal {
    period: String,
    amount: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct NewBody {
    journal: Option<String>,
    account: String,
    kind: String,
    unit: Option<String>,
    goal: Option<NewGoal>,
}

/// The New tracker flow: the account directive (`track:`, `unit:`), then the
/// goal when one is asked for. The unit's commodity is the client's next
/// question (`missingCommodity`), answered through `/api/track/commodity`.
async fn new_tracker(
    State(state): State<AppState>,
    Extension(track): Extension<Arc<TrackState>>,
    payload: Result<Json<NewBody>, JsonRejection>,
) -> ApiResult {
    let request = body(payload)?;
    let folder = open_folder(&state)?;
    let _write = track.writes.lock().await;
    let answer = blocking(move || {
        let main = pick_journal(&folder, request.journal.as_deref())?;
        let kind = parse_kind(&request.kind)?;
        let account = request.account.trim();
        let vault = books_vault(&folder);
        let existing = Trackers::read(&parse(&*vault, &main)?.journal);
        // Checked before anything is written, so a bad goal writes nothing.
        let goal = request
            .goal
            .as_ref()
            .filter(|g| !g.amount.trim().is_empty())
            .map(|g| {
                Ok::<_, ApiError>((
                    parse_period(&g.period)?,
                    existing
                        .marks
                        .of_commodity(request.unit.as_deref().map(str::trim))
                        .read(&g.amount)
                        .map_err(ApiError::bad_request)?,
                ))
            })
            .transpose()?;
        if goal.is_some() && kind == Kind::Level {
            return Err(ApiError::bad_request(
                "a level has a target, not a per-period goal; set `target:` in Accounts",
            ));
        }
        if existing
            .get(account)
            .is_some_and(|t| matches!(t.source, reporter_core::track::Source::Declared))
        {
            return Err(ApiError::status(
                StatusCode::CONFLICT,
                format!("{account} is already a tracker"),
            ));
        }
        let declared = reporter_core::track::save_as_tracker(
            Arc::clone(&vault),
            &main,
            account,
            kind,
            request.unit.as_deref(),
            Outside::WriteThrough,
        )?;
        if declared.changed {
            announce(&folder, &declared.file, Wrote::Anything);
        }
        let goal = match goal {
            Some((period, amount)) => {
                match reporter_core::track::set_goal(
                    vault,
                    &main,
                    account,
                    period,
                    Some(amount),
                    Outside::WriteThrough,
                ) {
                    Ok(written) => {
                        if written.changed {
                            announce(&folder, &written.file, Wrote::Anything);
                        }
                        serde_json::json!({
                            "file": written.file.as_str(),
                            "warning": written.warning,
                        })
                    }
                    Err(error) => serde_json::json!({ "error": error.to_string() }),
                }
            }
            None => serde_json::Value::Null,
        };
        Ok(serde_json::json!({
            "journal": main.as_str(),
            "account": account,
            "declared": declared_json(&declared),
            "missingCommodity": declared.missing_commodity,
            "goal": goal,
        }))
    })
    .await?;
    Ok(no_store_json(answer))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CommodityBody {
    journal: Option<String>,
    unit: String,
    near: Option<String>,
}

async fn declare_commodity(
    State(state): State<AppState>,
    Extension(track): Extension<Arc<TrackState>>,
    payload: Result<Json<CommodityBody>, JsonRejection>,
) -> ApiResult {
    let request = body(payload)?;
    let folder = open_folder(&state)?;
    let _write = track.writes.lock().await;
    let answer = blocking(move || {
        let main = pick_journal(&folder, request.journal.as_deref())?;
        let declared = reporter_core::track::declare_commodity(
            books_vault(&folder),
            &main,
            &request.unit,
            request.near.as_deref(),
            Outside::WriteThrough,
        )?;
        if declared.changed {
            announce(&folder, &declared.file, Wrote::Anything);
        }
        Ok(serde_json::json!({
            "file": declared.file.as_str(),
            "line": declared.line,
            "changed": declared.changed,
        }))
    })
    .await?;
    Ok(no_store_json(answer))
}

// ===========================================================================
// Detail and Save as report
// ===========================================================================

#[derive(Deserialize)]
struct DetailQuery {
    journal: Option<String>,
    tracker: String,
    interval: Option<String>,
    today: Option<String>,
    width: Option<u32>,
}

/// `today` ([`today_of`]'s) as a day.
fn day_of(today: &str) -> Result<Day, ApiError> {
    Day::parse(today).ok_or_else(|| ApiError::bad_request("today must be a date"))
}

fn interval_of(text: Option<&str>) -> Result<Interval, ApiError> {
    match text {
        None | Some("") => Ok(Interval::Week),
        Some(text) => Interval::parse(text)
            .ok_or_else(|| ApiError::bad_request(format!("{text:?} is not D, W, M or Y"))),
    }
}

/// The `journal:` a report saved in folder `dir` names: the journal relative
/// to the report (Reporter's writers never write `/…`, which
/// depends on the folder opened), or none when it is outside the folder (the
/// default resolution finds it).
fn journal_entry(main: &VaultPath, dir: &VaultPath) -> Option<String> {
    (!main.is_outside())
        .then(|| reporter_core::edit::frontmatter::relative_entry(dir.as_str(), main.as_str()))
}

async fn detail(State(state): State<AppState>, Query(query): Query<DetailQuery>) -> ApiResult {
    let folder = open_folder(&state)?;
    let today = today_of(query.today.as_deref())?;
    let interval = interval_of(query.interval.as_deref())?;
    let engines = state.engines();
    let answer = blocking(move || {
        let main = pick_journal(&folder, query.journal.as_deref())?;
        let vault = books_vault(&folder);
        let parsed = read_books(&folder, &main)?;
        let journal = &parsed.journal;
        let trackers = Trackers::read(journal);
        let tracker = trackers.find(&query.tracker)?;
        let tracker_goals = goals(journal, tracker);
        let card = summary::card(journal, tracker, &tracker_goals, &today);
        let declared = declared_commodities(&parsed);
        let wire = wire_tracker(
            &main,
            tracker,
            &tracker_goals,
            card.as_ref(),
            &TagIndex::build(journal).chips(tracker),
            &declared,
        );
        let entries: Vec<serde_json::Value> = summary::recent(journal, tracker, RECENT)
            .iter()
            .map(|entry| wire_entry(&*vault, entry))
            .collect();
        let day = day_of(&today)?;
        let text = report_text(
            tracker,
            &tracker_goals,
            interval,
            day,
            journal_entry(&main, &VaultPath::root()).as_deref(),
        );
        // Rendered as if saved at the root (its `journal:` is relative to it).
        let report = Report::parse(&text);
        let path =
            VaultPath::new("track-detail.md").map_err(|e| ApiError::internal(e.to_string()))?;
        let rendered = blocks::render_report(
            &folder,
            &engines,
            &path,
            &report,
            query.width,
            &blocks::Sizes::default(),
            &Selector::All,
        )?;
        let titles = reporter_core::track::report::blocks(tracker, &tracker_goals, interval, day);
        let rendered_blocks: Vec<serde_json::Value> = rendered
            .blocks
            .iter()
            .zip(&titles)
            .map(|(block, titled)| {
                let mut value = serde_json::to_value(block).unwrap_or_default();
                if let Some(object) = value.as_object_mut() {
                    object.insert("title".to_string(), titled.title.clone().into());
                }
                value
            })
            .collect();
        Ok(serde_json::json!({
            "tracker": wire,
            "interval": interval.letter(),
            "entries": entries,
            "blocks": rendered_blocks,
            "notice": rendered.notice,
            "report": text,
            "name": report_name(&tracker.account),
        }))
    })
    .await?;
    Ok(no_store_json(answer))
}

/// A file name for a tracker's report: `fitness-run`.
fn report_name(account: &str) -> String {
    let slug: String = account
        .chars()
        .map(|c| {
            if c.is_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let slug = slug
        .split('-')
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    if slug.is_empty() {
        "tracker".to_string()
    } else {
        slug
    }
}

async fn folders(State(state): State<AppState>) -> ApiResult {
    let folder = open_folder(&state)?;
    let list = blocking(move || {
        let vault = folder.report_root().vault();
        let mut out = vec![String::new()];
        let mut queue = vec![(VaultPath::root(), 0usize)];
        while let Some((dir, depth)) = queue.pop() {
            if depth >= FOLDER_DEPTH || out.len() >= FOLDER_LIMIT {
                continue;
            }
            let Ok(entries) = vault.list_dir(&dir, Some(FOLDER_LIMIT)) else {
                continue;
            };
            let mut children: Vec<VaultPath> = entries
                .iter()
                .filter(|e| e.is_dir() && !e.name().starts_with('.'))
                .filter_map(|e| dir.child(e.name()).ok())
                .collect();
            children.sort();
            for child in children.into_iter().rev() {
                out.push(child.to_string());
                queue.push((child, depth + 1));
            }
        }
        out.sort();
        out.truncate(FOLDER_LIMIT);
        Ok(out)
    })
    .await?;
    Ok(no_store_json(serde_json::json!({ "folders": list })))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SaveReportBody {
    journal: Option<String>,
    tracker: String,
    interval: Option<String>,
    /// Root-relative; empty for the root.
    folder: String,
    /// The file's name without `.md` (default from the tracker).
    name: Option<String>,
}

/// The most names tried before giving up (`run.md`, `run-2.md`, …).
const NAME_TRIES: usize = 50;

async fn save_report(
    State(state): State<AppState>,
    Extension(track): Extension<Arc<TrackState>>,
    payload: Result<Json<SaveReportBody>, JsonRejection>,
) -> ApiResult {
    let request = body(payload)?;
    let folder = open_folder(&state)?;
    let interval = interval_of(request.interval.as_deref())?;
    let _write = track.writes.lock().await;
    let written = Arc::clone(&folder);
    let made = blocking(move || {
        let main = pick_journal(&folder, request.journal.as_deref())?;
        let vault = books_vault(&folder);
        let parsed = parse(&*vault, &main)?;
        let trackers = Trackers::read(&parsed.journal);
        let tracker = trackers.find(&request.tracker)?;
        let dir = match request.folder.trim().trim_matches('/') {
            "" => VaultPath::root(),
            name => VaultPath::new(name).map_err(|e| ApiError::bad_request(e.to_string()))?,
        };
        let text = report_text(
            tracker,
            &goals(&parsed.journal, tracker),
            interval,
            day_of(&blocks::local_today())?,
            journal_entry(&main, &dir).as_deref(),
        );
        if dir.as_str().split('/').any(|part| part.starts_with('.')) {
            return Err(ApiError::bad_request(
                "a report can't go into a hidden folder",
            ));
        }
        let name = report_name(request.name.as_deref().unwrap_or(&tracker.account));
        let root = folder.report_root();
        let store = root.vault();
        if !matches!(store.stat(&dir), Ok(Some(entry)) if entry.is_dir())
            && !dir.as_str().is_empty()
        {
            return Err(ApiError::bad_request(format!("{dir} is not a folder here")));
        }
        for n in 1..=NAME_TRIES {
            let file = if n == 1 {
                format!("{name}.md")
            } else {
                format!("{name}-{n}.md")
            };
            let path = dir
                .child(&file)
                .map_err(|e| ApiError::bad_request(e.to_string()))?;
            root.may_write(&path)
                .map_err(|e| ApiError::bad_request(e.to_string()))?;
            match store.create_new_shared(&path, text.as_bytes()) {
                Ok(_) => return Ok(path),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => {
                    return Err(ApiError::internal(format!(
                        "{path} could not be written: {}",
                        error.kind()
                    )));
                }
            }
        }
        Err(ApiError::status(
            StatusCode::CONFLICT,
            format!("{name}.md and {NAME_TRIES} numbered names are taken in that folder"),
        ))
    })
    .await?;
    // As a new report: the list and the watchers hear of it now.
    written.wrote(&[&made]).await;
    Ok(no_store_json(serde_json::json!({ "path": made.as_str() })))
}

#[cfg(test)]
mod tests;
