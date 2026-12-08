//! The Track area's routes (plan 57 §6) and the accounts editor's (§6.1),
//! over `reporter_core::track` and `ledgeline_core::accounts::service`.
//!
//! | Route | Answers |
//! | --- | --- |
//! | `GET /api/track?today=` | every tracker with its Today card, goals, chips and units |
//! | `POST /api/track/log` | `{journal?, tracker, value?, date, tags, note}`: one entry, and its undo token |
//! | `POST /api/track/undo` | `{undo}`: take that entry out again (only while the file is as the entry left it) |
//! | `POST /api/track/quick` | `{line, today, log}`: read a quick-log line; with `log`, write it |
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
//! journal, else every standalone journal (plan 57 §1). A request names one
//! with `journal` (root-relative); the first is the default.
//!
//! **Writes.** Every entry, goal and directive is the user's own, so it may
//! write through a link out of the folder (`Outside::WriteThrough`); nothing
//! here writes automatically. Writes take one lock so two of the app's own
//! never race; the core's revision checks catch everyone else. A saved
//! report never overwrites a file and goes only where Reporter may write
//! ([`reporter_core::ReportRoot::may_write`]).
//!
//! **Undo** keeps the file's bytes from before the entry and after it, in
//! memory, for the last [`UNDO_DEPTH`] entries of this run. Undoing puts the
//! "before" bytes back only when the file still holds exactly the "after"
//! bytes (revision-checked at the write); anything else since then refuses.

pub(crate) mod accounts;
mod wire;

use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use axum::extract::rejection::JsonRejection;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::routing::{get, post, put};
use axum::{Extension, Json, Router};
use ledgeline_core::Dec;
use ledgeline_core::edit::JournalEditor;
use ledgeline_core::parse::{ParsedJournal, parse_journal_in};
use ledgeline_core::vault::{LocalVault, Revision, Vault, VaultError, VaultPath};
use ledgeline_shell::security::no_store_json;
use reporter_core::InputsError;
use reporter_core::render::dates::Day;
use reporter_core::report::{Frontmatter, Report};
use reporter_core::track::goals::goals;
use reporter_core::track::report::{Interval, report_text};
use reporter_core::track::{
    GoalPeriod, Kind, LogOptions, LogRequest, Outside, TagIndex, TrackError, Trackers, Value,
    declared_commodities, quick, summary,
};
use serde::Deserialize;

use super::api::{ApiError, ApiResult, blocking, body, open_folder};
use super::blocks::{self, Selector};
use super::folder::OpenFolder;
use super::{AppState, prefs};
use wire::{WireTracker, wire_entry, wire_tracker, wire_value};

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
    stack: Vec<Undo>,
}

/// One entry that can be taken out again.
struct Undo {
    token: String,
    root: PathBuf,
    file: VaultPath,
    before: Vec<u8>,
    after: Vec<u8>,
    after_revision: Revision,
}

/// The routes (the token is checked around them, with the rest of `/api`).
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/track", get(list))
        .route("/api/track/log", post(log))
        .route("/api/track/undo", post(undo))
        .route("/api/track/quick", post(quick_log))
        .route("/api/track/goal", put(set_goal))
        .route("/api/track/save-as-tracker", post(save_as_tracker))
        .route("/api/track/new", post(new_tracker))
        .route("/api/track/commodity", post(declare_commodity))
        .route("/api/track/detail", get(detail))
        .route("/api/track/folders", get(folders))
        .route("/api/track/save-report", post(save_report))
        .merge(accounts::routes())
        .layer(Extension(Arc::new(TrackState::default())))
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
    let root = folder.report_root();
    match root.resolve_journals(&VaultPath::root(), &Frontmatter::default()) {
        Ok(journals) => Ok(journals.paths),
        Err(InputsError::NoJournal { .. }) if !root.standalone_journals().is_empty() => {
            Ok(root.standalone_journals().to_vec())
        }
        Err(error) => Err(ApiError::status(StatusCode::CONFLICT, error.to_string())),
    }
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

/// The folder's vault as entries are written through: following links out,
/// under Ledgeline's guards. A fresh one per request (asking a vault to
/// follow a link is remembered by it).
pub(crate) fn books_vault(folder: &OpenFolder) -> Arc<dyn Vault> {
    Arc::new(LocalVault::new(folder.root()).following_links_out())
}

fn parse_books(vault: &dyn Vault, main: &VaultPath) -> Result<ParsedJournal, TrackError> {
    parse_journal_in(vault, main, &Default::default())
        .map_err(|e| TrackError::Journal(e.to_string()))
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
    let warnings = trackers.warnings.iter().map(ToString::to_string).collect();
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
        let journals = track_journals(&folder)?;
        let vault = books_vault(&folder);
        let mut trackers = Vec::new();
        let mut warnings = Vec::new();
        for journal in &journals {
            match parse_books(&*vault, journal) {
                Ok(parsed) => {
                    let (list, w) = trackers_of(journal, &parsed, &today);
                    trackers.extend(list);
                    warnings.extend(w);
                }
                Err(error) => warnings.push(format!("{journal}: {error}")),
            }
        }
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
    let options = LogOptions {
        auto_sort,
        outside: Outside::WriteThrough,
    };
    // The target's bytes before, for undo. The entry is revision-checked
    // against its own read; undo keeps these only when the write turns out
    // to be exactly an insertion into them (or a date sort of them).
    let target = {
        let editor =
            JournalEditor::open_in(Arc::clone(vault), main.clone()).map_err(TrackError::from)?;
        let tracker = Trackers::read(editor.journal())
            .find(&request.tracker)?
            .clone();
        reporter_core::track::entry::target(&editor, &tracker, &request.value)?
    };
    let before = vault.read(&target.file).ok();
    let logged = reporter_core::track::log(Arc::clone(vault), main, request, &options)?;
    let undo = match (before, vault.read_pinned(&logged.target.file, None)) {
        (Some(before), Ok((after, after_revision)))
            if logged.target.file == target.file
                && (logged.moved > 0 || is_insertion(&before, &after)) =>
        {
            Some(track.push_undo(
                folder.root().to_path_buf(),
                logged.target.file.clone(),
                before,
                after,
                after_revision,
            ))
        }
        _ => None,
    };
    Ok(serde_json::json!({
        "account": logged.account,
        "file": logged.target.file.as_str(),
        "why": why_word(logged.target.why),
        "text": logged.text,
        "moved": logged.moved,
        "undeclaredCommodity": logged.undeclared_commodity,
        "undo": undo,
        "date": request.date,
    }))
}

/// Whether `after` is `before` with bytes inserted at one place.
fn is_insertion(before: &[u8], after: &[u8]) -> bool {
    if after.len() <= before.len() {
        return false;
    }
    let prefix = before.iter().zip(after).take_while(|(a, b)| a == b).count();
    let suffix = before[prefix..]
        .iter()
        .rev()
        .zip(after[prefix..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    prefix + suffix == before.len()
}

fn why_word(why: reporter_core::track::entry::Why) -> &'static str {
    use reporter_core::track::entry::Why;
    match why {
        Why::FileTag => "its file: tag",
        Why::LatestPosting => "its latest entry",
        Why::Declaration => "its account directive",
        Why::Main => "the main journal",
    }
}

impl TrackState {
    fn push_undo(
        &self,
        root: PathBuf,
        file: VaultPath,
        before: Vec<u8>,
        after: Vec<u8>,
        after_revision: Revision,
    ) -> String {
        let mut undos = self.undo.lock().unwrap_or_else(PoisonError::into_inner);
        undos.next += 1;
        let token = format!("u{}", undos.next);
        undos.stack.push(Undo {
            token: token.clone(),
            root,
            file,
            before,
            after,
            after_revision,
        });
        let excess = undos.stack.len().saturating_sub(UNDO_DEPTH);
        undos.stack.drain(..excess);
        token
    }

    fn take_undo(&self, token: &str) -> Option<Undo> {
        let mut undos = self.undo.lock().unwrap_or_else(PoisonError::into_inner);
        let at = undos.stack.iter().position(|u| u.token == token)?;
        Some(undos.stack.remove(at))
    }

    fn put_back(&self, undo: Undo) {
        let mut undos = self.undo.lock().unwrap_or_else(PoisonError::into_inner);
        undos.stack.push(undo);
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
        let entry = track.take_undo(&undo).ok_or_else(|| {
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
        let current = vault
            .read(&entry.file)
            .map_err(|e| ApiError::internal(format!("{}: {}", entry.file, e.kind())))?;
        if current != entry.after {
            let file = entry.file.to_string();
            track.put_back(entry);
            return Err(ApiError::status(
                StatusCode::CONFLICT,
                format!("{file} changed since that entry was made, so it wasn't undone; remove it by hand"),
            ));
        }
        match vault.replace(&entry.file, &entry.before, &entry.after_revision) {
            Ok(_) => Ok(entry.file.to_string()),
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
        let vault = books_vault(&folder);
        let mut first_error: Option<ApiError> = None;
        for main in track_journals(&folder)? {
            let parsed = parse(&*vault, &main)?;
            let trackers = Trackers::read(&parsed.journal);
            let read = match quick::parse(&request.line, &trackers, &today) {
                Ok(read) => read,
                Err(error) => {
                    // An unknown tracker may be another journal's.
                    let unknown = matches!(error, TrackError::Unknown(_));
                    if first_error.is_none() || !unknown {
                        first_error = Some(error.into());
                    }
                    continue;
                }
            };
            let tracker = trackers.get(&read.tracker).ok_or_else(|| {
                ApiError::internal("the tracker read is not in the journal")
            })?;
            let preview = serde_json::json!({
                "journal": main.as_str(),
                "tracker": tracker.account,
                "kind": tracker.kind.name(),
                "unit": tracker.unit,
                "value": wire_value(&read.value, tracker.unit.as_deref()),
                "date": read.date,
                "tags": read.tags.iter().map(|(n, v)| serde_json::json!({"name": n, "value": v})).collect::<Vec<_>>(),
                "note": read.note,
            });
            if !request.log {
                return Ok(serde_json::json!({ "preview": preview }));
            }
            let logged = write_entry(&folder, &track, &vault, &main, &read.request(), auto_sort)?;
            return Ok(serde_json::json!({ "preview": preview, "logged": logged }));
        }
        Err(first_error.unwrap_or_else(|| ApiError::bad_request("type a tracker and a value")))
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

fn parse_amount(text: &str) -> Result<Dec, ApiError> {
    Dec::parse(text.trim(), '.')
        .map_err(|_| ApiError::bad_request(format!("{text:?} is not a number")))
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
            Some(text) => Some(parse_amount(text)?),
        };
        let written = reporter_core::track::set_goal(
            books_vault(&folder),
            &main,
            &request.tracker,
            period,
            amount,
            Outside::WriteThrough,
        )?;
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
        // Checked before anything is written, so a bad goal writes nothing.
        let goal = request
            .goal
            .as_ref()
            .filter(|g| !g.amount.trim().is_empty())
            .map(|g| Ok::<_, ApiError>((parse_period(&g.period)?, parse_amount(&g.amount)?)))
            .transpose()?;
        if goal.is_some() && kind == Kind::Level {
            return Err(ApiError::bad_request(
                "a level has a target, not a per-period goal; set `target:` in Accounts",
            ));
        }
        let vault = books_vault(&folder);
        let existing = Trackers::read(&parse(&*vault, &main)?.journal);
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
                    Ok(written) => serde_json::json!({
                        "file": written.file.as_str(),
                        "warning": written.warning,
                    }),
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

fn interval_of(text: Option<&str>) -> Result<Interval, ApiError> {
    match text {
        None | Some("") => Ok(Interval::Week),
        Some(text) => Interval::parse(text)
            .ok_or_else(|| ApiError::bad_request(format!("{text:?} is not D, W, M or Y"))),
    }
}

/// The `journal:` a report saved in folder `dir` names: the journal relative
/// to the report (plan 58 B: Reporter's writers never write `/…`, which
/// depends on the folder opened), or none when it is outside the folder (the
/// default resolution finds it). MERGE SEAM (B)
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
        let parsed = parse(&*vault, &main)?;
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
        let text = report_text(
            tracker,
            &tracker_goals,
            interval,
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
            &Selector::All,
        )?;
        let titles = reporter_core::track::report::blocks(tracker, &tracker_goals, interval);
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
    let answer = blocking(move || {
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
                Ok(_) => return Ok(serde_json::json!({ "path": path.as_str() })),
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
    Ok(no_store_json(answer))
}

#[cfg(test)]
mod tests;
