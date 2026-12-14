//! The entry points a host calls to sync one journal: [`auto_sync`] for its
//! background timer and [`sync_now`] for its button, each answering a
//! [`SyncSummary`]. Ledgeline's server uses them (its routes with a narrower
//! request go through [`run`]); Reporter will too, with [`App::Reporter`]
//! for the claims and [`ledgeline_in_charge`] to keep its auto sync idle
//! while Ledgeline has the books open.
//!
//! Every run starts with [`prepare`]: this device's view of the device files
//! (made on first use, and seeded from `sync-state.json` the first time), and
//! the sweep of fetched CSVs older than [`fetched::KEEP_DAYS`].

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use ledgeline_core::feeds::config::SyncConfig;
use ledgeline_core::feeds::devices::App;

use super::auto::Mode;
use super::claims::Clock;
use super::engine::{self, Request, Sources};
use super::shared::{self, DeviceStore, Legacy, LegacyConnection, LegacySource};
use super::sources::{self, SourceProblemCode};
use super::wire::{Outcome, ProblemCode, WireSyncRun};
use super::{SyncHost, fetched, owner};

/// The folder fetched CSVs went in before `syncSourceDir` became the
/// optional keep folder: its default then. The import hand-off still stages
/// there while the keep folder is empty, and the migration reads old dedup
/// files from it.
pub const LEGACY_IMPORT_DIR: &str = "imports/sync";

/// What one run shares with every unit in it.
#[derive(Clone)]
pub struct RunCtx {
    /// This device's view of the device files; `None` without them.
    pub store: Option<Arc<DeviceStore>>,
    /// The run's clock.
    pub clock: Clock,
    /// The app the claims name.
    pub app: App,
    /// How long a claim settles.
    pub settle: Duration,
}

impl RunCtx {
    /// No device files: units run on this device's memory alone.
    #[must_use]
    pub fn local(now: i64, app: App) -> Self {
        Self {
            store: None,
            clock: Clock::starting(now),
            app,
            settle: Duration::ZERO,
        }
    }
}

/// Set a run up at `now`: the device store (migrated on first use) and the
/// cache sweep. Blocking file I/O, so it runs on the host's blocking pool.
pub async fn prepare<H: SyncHost>(state: &H, now: i64, app: App, config: &SyncConfig) -> RunCtx {
    let worker = state.clone();
    let config = config.clone();
    let store = state
        .blocking(move || {
            if let Some(cache) = worker.cache_dir() {
                fetched::sweep(&cache, now);
            }
            let store = super::device_store(&worker);
            if let Some(store) = &store {
                migrate(&worker, store, &config, now);
            }
            Ok(store)
        })
        .await
        .ok()
        .flatten();
    RunCtx {
        store,
        clock: Clock::starting(now),
        app,
        settle: state.session().settle(),
    }
}

/// Seed my device file from `sync-state.json` and the old
/// `<syncSourceDir>/sources/<id>/` dedup files, once: only when I have no
/// file in these books yet, and only for what this device ran before (its
/// own `sync-state.json` entries). Reads the old files, never deletes them.
pub fn migrate<H: SyncHost>(state: &H, store: &DeviceStore, config: &SyncConfig, now: i64) {
    let wrote = store.create_if_missing(|| {
        let legacy = legacy_state(state, store, config);
        shared::seed_from_legacy(store.me(), &legacy, now, super::local_offset(now))
    });
    if let Err(error) = wrote {
        eprintln!(
            "ledgeline: the sync state couldn't be moved into the books ({})",
            error.kind()
        );
    }
}

/// What `sync-state.json` and the old dedup files say about these books.
fn legacy_state<H: SyncHost>(state: &H, store: &DeviceStore, config: &SyncConfig) -> Legacy {
    let memory = super::read_state(state);
    let settings = state.sync_settings();
    let connections = config
        .connections
        .iter()
        .filter_map(|link| {
            let old = memory.connections.get(&link.id)?;
            Some((
                link.id.clone(),
                LegacyConnection {
                    last_success: old.last_success,
                    requests: old.requests.clone(),
                },
            ))
        })
        .collect();
    let mut dirs: Vec<&str> = vec![settings.source_dir.trim_matches('/'), LEGACY_IMPORT_DIR];
    dirs.retain(|dir| !dir.is_empty());
    dirs.dedup();
    let sources = config
        .sources
        .iter()
        .filter_map(|source| {
            // Only a source this device has run: another device's old dedup
            // files are its own to move.
            let old = sources::state_key(state, &source.id)
                .and_then(|key| memory.sources.get(&key).cloned())?;
            let clean = old
                .problem
                .as_ref()
                .is_none_or(|problem| !problem.fails_run());
            let read = |kind: &str| {
                dirs.iter().find_map(|dir| {
                    let path = format!(
                        "{dir}/{}/{}/.{kind}.{}.csv",
                        sources::SOURCES_FOLDER,
                        source.id,
                        source.id
                    );
                    read_books_text(store, &path)
                })
            };
            Some((
                source.id.clone(),
                LegacySource {
                    last_success: old.last_run.filter(|_| clean),
                    seen_text: read("seen"),
                    latest_text: read("latest"),
                },
            ))
        })
        .collect();
    Legacy {
        connections,
        sources,
    }
}

/// A books-relative text file, read through the vault, if it is there.
fn read_books_text(store: &DeviceStore, relative: &str) -> Option<String> {
    let location = store.location();
    let path = location.root_dir().join(relative).ok()?;
    let cap = u64::try_from(ledgeline_core::feeds::devices::MAX_FILE_BYTES).unwrap_or(u64::MAX);
    let (bytes, _) = location.vault().read_pinned(&path, Some(cap)).ok()?;
    String::from_utf8(bytes).ok()
}

// ===========================================================================
// Entry points
// ===========================================================================

/// What a run did, for a host's toast or status line.
#[derive(Debug, Clone)]
pub struct SyncSummary {
    /// Transactions appended, bank links and sources together.
    pub imported: usize,
    /// Units skipped because another device was running them
    /// (`connection.<id>`, `source.<id>`).
    pub elsewhere: Vec<String>,
    /// Units that need a person ("2 need attention — open Ledgeline"): held
    /// rows, a revoked or unpaid connection, a fetcher refused its login or
    /// not allowed on this device (`account.<key>`, `connection.<id>`,
    /// `source.<id>`).
    pub needs_person: Vec<String>,
    /// The run itself, as `POST /api/sync/now` answers it.
    pub run: WireSyncRun,
}

/// What `run` did, summarized.
#[must_use]
pub fn summarize(run: WireSyncRun) -> SyncSummary {
    let imported = run.accounts.iter().map(|a| a.added).sum::<usize>()
        + run
            .sources
            .iter()
            .filter_map(|s| s.last_result.as_ref())
            .map(|r| r.imported)
            .sum::<usize>();
    let elsewhere = run
        .syncing_elsewhere
        .iter()
        .map(|unit| format!("{}.{}", unit.kind, unit.id))
        .collect();
    let person_problem = |code: ProblemCode| {
        matches!(
            code,
            ProblemCode::Revoked | ProblemCode::Payment | ProblemCode::TokenUsed
        )
    };
    let mut needs_person: Vec<String> = run
        .accounts
        .iter()
        .filter(|account| {
            account.held > 0
                || (account.outcome == Outcome::Failed
                    && account
                        .problem
                        .as_ref()
                        .is_some_and(|p| person_problem(p.code)))
        })
        .map(|account| format!("account.{}", account.key))
        .chain(
            run.sources
                .iter()
                .filter(|source| {
                    source.problem.as_ref().is_some_and(|p| {
                        matches!(
                            p.code,
                            SourceProblemCode::NeedsLogin | SourceProblemCode::NeedsApproval
                        )
                    })
                })
                .map(|source| format!("source.{}", source.id)),
        )
        .collect();
    if run.problems.iter().any(|p| person_problem(p.code)) && needs_person.is_empty() {
        needs_person.push("connection".to_string());
    }
    needs_person.sort();
    needs_person.dedup();
    SyncSummary {
        imported,
        elsewhere,
        needs_person,
        run,
    }
}

/// One run of `request` at `now`, summarized. Never fails: every outcome is
/// in the answer.
pub async fn run<H: SyncHost>(state: &H, now: i64, request: &Request) -> SyncSummary {
    summarize(engine::run(state, now, request).await)
}

/// The background schedule's tick for the open journal at `now`, with
/// `app`'s name on its claims: `None` when auto sync is off. A unit runs only
/// when it is due across every device and no other device holds it.
pub async fn auto_sync<H: SyncHost>(state: &H, app: App, now: i64) -> Option<SyncSummary> {
    let reader = state.clone();
    let settings = state
        .blocking(move || Ok(reader.sync_settings()))
        .await
        .ok()?;
    if !settings.auto_sync {
        return None;
    }
    Some(
        run(
            state,
            now,
            &Request {
                mode: Mode::Auto,
                connection: None,
                accounts: Vec::new(),
                reuse_preview: false,
                sources: Sources::All,
                app,
            },
        )
        .await,
    )
}

/// **Sync now** for the open journal at `now`: every connection and source,
/// whatever the schedule says, but never one another device holds.
pub async fn sync_now<H: SyncHost>(state: &H, app: App, now: i64) -> SyncSummary {
    run(
        state,
        now,
        &Request {
            mode: Mode::Manual,
            connection: None,
            accounts: Vec::new(),
            reuse_preview: false,
            sources: Sources::All,
            app,
        },
    )
    .await
}

/// Whether Ledgeline has the open journal's books open on this device (its
/// heartbeat is fresh at `now`): Reporter's auto sync stays idle while it
/// does. False with no journal or no cache dir.
pub fn ledgeline_in_charge<H: SyncHost>(state: &H, now: i64) -> bool {
    let Some(location) = state.books().storage() else {
        return false;
    };
    state.cache_dir().is_some_and(|cache| {
        owner::ledgeline_in_charge(&cache, &shared::BooksKey::of(&location), now)
    })
}

/// Write Ledgeline's heartbeat for the open books at `now` (every
/// [`owner::BEAT_EVERY`] while they are open). Answers the books it beat
/// for, so the caller can stop that one when the books change or it quits.
pub fn beat<H: SyncHost>(state: &H, now: i64) -> Option<shared::BooksKey> {
    let location = state.books().storage()?;
    let cache = state.cache_dir()?;
    let books = shared::BooksKey::of(&location);
    owner::beat(&cache, &books, now).ok()?;
    Some(books)
}

/// Remove Ledgeline's heartbeat for `books` from the cache at `cache`.
pub fn stop_beating(cache: &Path, books: &shared::BooksKey) {
    owner::stop(cache, books);
}
