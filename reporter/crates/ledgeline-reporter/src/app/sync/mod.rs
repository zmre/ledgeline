//! **Sync** in Reporter: the same auto sync and Sync now as Ledgeline, over
//! `ledgeline-sync`'s runner, so the dashboards stay current while someone
//! keeps the books in Ledgeline elsewhere. There is no sync setup here; the
//! one setting is Ledgeline's own `autoSync` ("Keep dashboards updated").
//!
//! | Route | Answers |
//! | --- | --- |
//! | `GET /api/sync/status` | [`WireStatus`]: last synced, running, syncing elsewhere, needs a person |
//! | `POST /api/sync/now` | [`WireRun`]: Sync now over every synced journal |
//!
//! **Which books.** Every journal Reporter reads from the open folder (the
//! journal it was opened by, else Track's journals: `[reporter] journal`,
//! else the standalone journals) whose `ledgeline.toml` has `[sync]`
//! connections, linked accounts or sources. One journal per folder of
//! journals: two standalone journals beside one `ledgeline.toml` share its
//! `[sync]`, and the first is the one synced. Each journal has its own host
//! ([`host::BooksHost`]) and session, kept while the folder stays open.
//!
//! **The runner loop** ([`run_forever`]) is Ledgeline's timer: a jittered first
//! check, then one every [`auto::WAKE_EVERY`], or at once when the toggle is
//! turned on. Each tick runs [`api::auto_sync`] for each journal unless
//! Ledgeline has those books open on this device (its heartbeat is fresh,
//! [`api::ledgeline_in_charge`]); auto sync itself does nothing while
//! `autoSync` is off. **Sync now** runs regardless of Ledgeline: each unit's
//! local OS lock in the cache keeps the two from running the same unit at
//! once (the device files' claims can't, as both apps share this device's
//! id and file), and the one that finds it busy skips it as syncing
//! elsewhere.
//!
//! **Needing a person.** Reporter never asks for anything: a fetcher not
//! allowed on this device, a refused login, held rows and a watched
//! spreadsheet are counted and the SPA says "open Ledgeline". A run answers
//! its own ([`api::SyncSummary::needs_person`]); the status counts what is
//! in `sync-state.json` now ([`api::needs_person`]), which Ledgeline's runs
//! update too, so the count clears once the thing is fixed, whichever app
//! ran last and whether or not Reporter ran at all.

pub(crate) mod host;
#[cfg(test)]
mod tests;

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use axum::Router;
use axum::extract::State;
use axum::routing::{get, post};
use ledgeline_core::feeds::config as feed_config;
use ledgeline_core::feeds::devices::{App, Unit};
use ledgeline_core::import::stage::StageArea;
use ledgeline_core::location::JournalLocation;
use ledgeline_core::vault::VaultPath;
use ledgeline_shell::AppDirs;
use ledgeline_shell::locked_books::{BooksHost as _, ProtectedBooks};
use ledgeline_shell::security::no_store_json;
use ledgeline_sync::runner::sources::SourceProblemCode;
use ledgeline_sync::runner::wire::{ProblemCode, Severity, WireUnitElsewhere};
use ledgeline_sync::runner::{
    SyncHost, SyncSession, api, auto, claims, device_store, now_seconds, read_config,
};
use serde::Serialize;

use super::api::{ApiError, ApiResult};
use super::folder::OpenFolder;
use super::{APP, AppState};
use host::BooksHost;

/// Makes each journal's [`SyncSession`]: the real client and the keychain;
/// in browser mode (e2e) secrets in memory; tests swap it.
pub(crate) type Sessions = Arc<dyn Fn() -> SyncSession + Send + Sync>;

/// What every journal's host shares: the staging area and the two write
/// locks the runner takes.
pub(crate) struct Common {
    pub(crate) stages: StageArea,
    pub(crate) import_writes: tokio::sync::Mutex<()>,
    pub(crate) rules_writes: tokio::sync::Mutex<()>,
}

/// Sync's part of the app state.
pub(crate) struct SyncState {
    /// Where to stage: see [`Self::stage_with_the_books`].
    #[cfg_attr(not(any(feature = "server", test)), allow(dead_code))]
    protected: Arc<OnceLock<ProtectedBooks>>,
    common: Arc<Common>,
    sessions: Mutex<Sessions>,
    /// The open folder's synced journals, kept while it stays open.
    books: Mutex<Option<Hosts>>,
    /// Turning the toggle on wakes the loop.
    wake: tokio::sync::Notify,
}

/// The hosts for one open folder.
struct Hosts {
    folder: Arc<OpenFolder>,
    hosts: Vec<BooksHost>,
}

impl SyncState {
    /// Sync's state for an app with these folders.
    pub(crate) fn new(app_dirs: &AppDirs, browser: bool) -> Self {
        let protected = Arc::new(OnceLock::<ProtectedBooks>::new());
        let (books, dirs) = (Arc::clone(&protected), app_dirs.clone());
        let temp_dir = move || match books.get() {
            Some(books) => books.book_dirs(&dirs).temp_dir,
            None => dirs.temp_dir.clone(),
        };
        Self {
            protected,
            common: Arc::new(Common {
                stages: StageArea::following(temp_dir),
                import_writes: tokio::sync::Mutex::new(()),
                rules_writes: tokio::sync::Mutex::new(()),
            }),
            sessions: Mutex::new(default_sessions(browser)),
            books: Mutex::new(None),
            wake: tokio::sync::Notify::new(),
        }
    }

    /// Stage imports where [`ProtectedBooks::book_dirs`] says, and put them away
    /// when the books are left.
    #[cfg(any(feature = "server", test))]
    pub(crate) fn stage_with_the_books(&self, books: &ProtectedBooks) {
        let common = Arc::downgrade(&self.common);
        books.on_leaving(move || {
            if let Some(common) = common.upgrade() {
                common.stages.clear();
            }
        });
        let _ = self.protected.set(books.clone());
    }

    /// Make sessions with `sessions` from now on (tests).
    #[cfg(test)]
    pub(crate) fn set_sessions(&self, sessions: Sessions) {
        *self.sessions.lock().unwrap_or_else(PoisonError::into_inner) = sessions;
        self.forget();
    }

    /// Remove the statements staged for an import from the temp folder, for
    /// good: called as the process ends.
    pub(crate) fn close_staging(&self) {
        self.common.stages.close();
    }

    /// Everything that is written to the books here, once nothing is being
    /// written. For a blocking thread.
    ///
    /// # Errors
    /// What to tell the user when something is still being saved.
    pub(super) fn wait_for_writes(&self) -> Result<Vec<tokio::sync::MutexGuard<'_, ()>>, String> {
        ledgeline_shell::locked_books::wait_for_writes([
            &self.common.import_writes,
            &self.common.rules_writes,
        ])
    }

    /// Forget the books: they were closed.
    pub(super) fn close(&self) {
        self.forget();
        self.common.stages.clear();
    }

    /// Drop the hosts (File → Open: they hold the old folder).
    pub(crate) fn forget(&self) {
        *self.books.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }

    /// Wake the loop now (the toggle was turned on).
    pub(crate) fn wake(&self) {
        self.wake.notify_one();
    }
}

/// The real client and keychain, or in browser mode (e2e) secrets and
/// fetcher logins in memory, so a run over a fixture never reads the
/// developer's keychain.
fn default_sessions(browser: bool) -> Sessions {
    if browser {
        Arc::new(|| {
            SyncSession::new()
                .with_secrets(Arc::new(ledgeline_sync::runner::MemoryStore::new()))
                .with_fetcher_store(Arc::new(ledgeline_sync::auth::MemoryStore::new()))
        })
    } else {
        Arc::new(SyncSession::new)
    }
}

// ===========================================================================
// Which books
// ===========================================================================

/// The hosts for the open folder's synced journals (see the module docs).
/// Blocking: reads each candidate's `ledgeline.toml`.
pub(crate) fn hosts(state: &AppState) -> Vec<BooksHost> {
    let sync = state.sync();
    let Some(folder) = state.folder() else {
        sync.forget();
        return Vec::new();
    };
    let wanted = synced_journals(state, &folder);
    let sessions = Arc::clone(&*sync.sessions.lock().unwrap_or_else(PoisonError::into_inner));
    let mut books = sync.books.lock().unwrap_or_else(PoisonError::into_inner);
    let kept: Vec<BooksHost> = match books.take() {
        Some(was) if Arc::ptr_eq(&was.folder, &folder) => was.hosts,
        _ => Vec::new(),
    };
    let hosts: Vec<BooksHost> = wanted
        .into_iter()
        .map(|location| {
            kept.iter()
                .find(|host| host.main() == location.main())
                .cloned()
                .unwrap_or_else(|| {
                    BooksHost::new(
                        Arc::downgrade(&state.inner),
                        state.app_dirs().clone(),
                        Arc::clone(&folder),
                        location,
                        sessions(),
                        Arc::clone(&sync.common),
                    )
                })
        })
        .collect();
    *books = Some(Hosts {
        folder,
        hosts: hosts.clone(),
    });
    hosts
}

/// The journals Reporter reads from `folder` whose `ledgeline.toml` has
/// `[sync]`, one per folder of journals.
fn synced_journals(state: &AppState, folder: &OpenFolder) -> Vec<Arc<JournalLocation>> {
    let opened = folder
        .journal()
        .and_then(|journal| VaultPath::from_absolute(folder.root(), journal).ok());
    let candidates = match opened {
        Some(journal) => vec![journal],
        None => super::track::track_journals(folder).unwrap_or_default(),
    };
    let vault = super::track::books_vault(folder);
    let mut dirs = BTreeSet::new();
    candidates
        .into_iter()
        .filter_map(|main| {
            let location = Arc::new(JournalLocation::new(Arc::clone(&vault), main));
            (dirs.insert(location.root_dir()) && has_sync(state, &location)).then_some(location)
        })
        .collect()
}

/// Whether the `ledgeline.toml` beside `location`'s journal links anything
/// sync runs: a connection, an account or a source.
fn has_sync(state: &AppState, location: &JournalLocation) -> bool {
    host::ledgeline_context(
        &state.inner,
        location,
        ledgeline_core::ui_prefs::ledger_text,
    )
    .ok()
    .flatten()
    .is_some_and(|text| {
        let (config, _) = feed_config::parse(&text);
        !(config.connections.is_empty() && config.accounts.is_empty() && config.sources.is_empty())
    })
}

/// [`hosts`], off the async workers, each with its journal read.
async fn hosts_primed(state: &AppState) -> Vec<BooksHost> {
    let state = state.clone();
    tokio::task::spawn_blocking(move || {
        let hosts = hosts(&state);
        hosts.iter().for_each(BooksHost::prime);
        hosts
    })
    .await
    .unwrap_or_default()
}

// ===========================================================================
// Runs
// ===========================================================================

/// One tick of the loop at `now`: auto sync for every synced journal
/// Ledgeline isn't keeping on this device. Answers the runs that happened.
pub(crate) async fn auto_tick(state: &AppState, now: i64) -> Vec<api::SyncSummary> {
    let mut summaries = Vec::new();
    for host in hosts_primed(state).await {
        let checker = host.clone();
        let in_charge = host
            .blocking(move || Ok(api::ledgeline_in_charge(&checker, now)))
            .await
            .unwrap_or(true);
        if in_charge {
            continue;
        }
        if let Some(summary) = api::auto_sync(&host, App::Reporter, now).await {
            summaries.push(summary);
        }
    }
    summaries
}

/// Sync now at `now` over every synced journal, Ledgeline open or not.
pub(crate) async fn sync_now(state: &AppState, now: i64) -> Vec<api::SyncSummary> {
    let mut summaries = Vec::new();
    for host in hosts_primed(state).await {
        summaries.push(api::sync_now(&host, App::Reporter, now).await);
    }
    summaries
}

/// The background task (see the module docs). Each tick re-reads the
/// settings, so turning auto sync off needs nothing cancelled. Never
/// spawned in browser mode (the e2e harness), as Ledgeline's isn't.
pub(crate) async fn run_forever(state: AppState) {
    let seed = u64::from(std::process::id()) ^ now_seconds().unsigned_abs();
    let wake = || state.sync().wake.notified();
    tokio::select! {
        () = tokio::time::sleep(auto::first_delay(seed)) => {}
        () = wake() => {}
    }
    loop {
        // Not to the end if the books are locked meanwhile.
        state
            .protected()
            .unless_left(auto_tick(&state, now_seconds()))
            .await;
        tokio::select! {
            () = tokio::time::sleep(auto::WAKE_EVERY) => {}
            () = wake() => {}
        }
    }
}

/// Remove the staged statements of runs that crashed or were killed. Not in
/// browser mode: the e2e harness must not delete anything from the real temp
/// folder.
#[cfg(feature = "server")]
pub(crate) fn sweep_abandoned(state: &AppState) {
    if !state.ui_prefs().is_browser() {
        ledgeline_core::import::stage::sweep_abandoned(&state.app_dirs().temp_dir);
    }
}

/// Start [`run_forever`] on the current runtime, unless the browser keeps
/// the settings (e2e), where nothing runs in the background.
pub(crate) fn spawn(state: &AppState, runtime: &tokio::runtime::Handle) {
    if state.ui_prefs().is_browser() {
        return;
    }
    runtime.spawn(run_forever(state.clone()));
}

// ===========================================================================
// The wire
// ===========================================================================

/// `GET /api/sync/status`. Ledgeline's names where they overlap (`autoSync`,
/// `running`, `lastRun`, `syncingElsewhere`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireStatus {
    /// The open folder has books with `[sync]`: the Sync now button shows.
    pub available: bool,
    /// Auto sync is on for them (the first journal's effective `autoSync`).
    pub auto_sync: bool,
    /// A run is going in this app now.
    pub running: bool,
    /// The newest successful run on any device, epoch seconds.
    pub last_run: Option<i64>,
    /// Another device is running one of their units now.
    pub syncing_elsewhere: bool,
    /// Ledgeline has these books open on this device: Reporter's auto sync
    /// waits for it.
    pub ledgeline_in_charge: bool,
    /// What needs a person, in Ledgeline, as the last runs on this device
    /// (either app's) left it.
    pub needs_person: usize,
}

/// `POST /api/sync/now`: the runs summarized as one.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireRun {
    /// Every run went through without an error.
    pub ok: bool,
    /// Transactions appended.
    pub imported: usize,
    /// The units that need a person (`source.<id>`, `account.<key>`,
    /// `connection.<id>`).
    pub needs_person: Vec<String>,
    /// The units skipped because another device was running them
    /// (Ledgeline's shape).
    pub syncing_elsewhere: Vec<WireUnitElsewhere>,
    /// What failed, one sentence each.
    pub problems: Vec<String>,
}

impl WireRun {
    fn of(summaries: &[api::SyncSummary]) -> Self {
        let mut needs_person: Vec<String> = summaries
            .iter()
            .flat_map(|s| s.needs_person.iter().cloned())
            .collect();
        needs_person.sort();
        needs_person.dedup();
        let mut problems: Vec<String> = summaries.iter().flat_map(failures).collect();
        problems.sort();
        problems.dedup();
        Self {
            ok: summaries.iter().all(|s| s.run.ok),
            imported: summaries.iter().map(|s| s.imported).sum(),
            needs_person,
            syncing_elsewhere: summaries
                .iter()
                .flat_map(|s| s.run.syncing_elsewhere.iter().cloned())
                .collect(),
            problems,
        }
    }
}

/// The failures in a run a person can't simply fix in Ledgeline's
/// "needs attention" list: errors, missing files, a source outside the
/// folder. Quiet outcomes (another device, not set up here) are left out.
fn failures(summary: &api::SyncSummary) -> Vec<String> {
    let loud = |code: ProblemCode| {
        !matches!(
            code,
            ProblemCode::Revoked
                | ProblemCode::Payment
                | ProblemCode::TokenUsed
                | ProblemCode::NotConnected
                | ProblemCode::Elsewhere
                | ProblemCode::Held
        )
    };
    let run = &summary.run;
    run.problems
        .iter()
        .chain(run.accounts.iter().filter_map(|a| a.problem.as_ref()))
        .filter(|p| p.severity == Severity::Error && loud(p.code))
        .map(|p| p.message.clone())
        .chain(
            run.sources
                .iter()
                .filter_map(|s| s.problem.as_ref())
                .filter(|p| {
                    matches!(
                        p.code,
                        SourceProblemCode::Error
                            | SourceProblemCode::MissingFile
                            | SourceProblemCode::OutsideFolder
                    )
                })
                .map(|p| p.message.clone()),
        )
        .collect()
}

/// The status at `now` across every synced journal. Blocking.
pub(crate) fn status(state: &AppState, now: i64) -> WireStatus {
    let hosts = hosts(state);
    let Some(first) = hosts.first() else {
        return WireStatus::default();
    };
    let mut status = WireStatus {
        available: true,
        auto_sync: first.sync_settings().auto_sync,
        ..WireStatus::default()
    };
    let mut needs_person = BTreeSet::new();
    for host in &hosts {
        needs_person.extend(api::needs_person(host));
        status.running |= host.session().running();
        status.ledgeline_in_charge |= api::ledgeline_in_charge(host, now);
        let Some(store) = device_store(host) else {
            continue;
        };
        let merged = store.merged(now);
        let newest = merged
            .connections
            .values()
            .map(|c| &c.progress)
            .chain(merged.sources.values().map(|s| &s.progress))
            .filter_map(|progress| progress.last_success.as_ref().map(|s| s.at))
            .max();
        status.last_run = status.last_run.max(newest);
        let config = read_config(host).map(|(c, _)| c).unwrap_or_default();
        let units = config
            .connections
            .iter()
            .map(|c| Unit::Connection(&c.id))
            .chain(config.sources.iter().map(|s| Unit::Source(&s.id)));
        status.syncing_elsewhere |= units
            .into_iter()
            .any(|unit| claims::held_elsewhere(&merged, unit, store.me(), now).is_some());
    }
    status.needs_person = needs_person.len();
    status
}

// ===========================================================================
// Routes
// ===========================================================================

/// `/api/sync/*`, behind the token.
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/sync/status", get(get_status))
        .route("/api/sync/now", post(post_now))
}

async fn get_status(State(state): State<AppState>) -> ApiResult {
    let status = super::api::blocking(move || Ok(status(&state, now_seconds()))).await?;
    Ok(no_store_json(status))
}

async fn post_now(State(state): State<AppState>) -> ApiResult {
    if state.folder().is_none() {
        return Err(ApiError::status(
            axum::http::StatusCode::CONFLICT,
            "no folder is open: open a folder of reports, or a journal",
        ));
    }
    let summaries = sync_now(&state, now_seconds()).await;
    if summaries.is_empty() {
        return Err(ApiError::status(
            axum::http::StatusCode::CONFLICT,
            "these books have no sync set up: set it up in Ledgeline",
        ));
    }
    let run = WireRun::of(&summaries);
    if !run.problems.is_empty() {
        eprintln!("{}: sync: {}", APP.log_prefix, run.problems.join("; "));
    }
    Ok(no_store_json(run))
}
