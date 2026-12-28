//! The entry points a host calls to sync one journal: [`auto_sync`] for its
//! background timer and [`sync_now`] for its button, each answering a
//! [`SyncSummary`]. Ledgeline's server uses them (its routes with a narrower
//! request go through [`run`]); Reporter will too, with [`App::Reporter`]
//! for the claims and [`ledgeline_in_charge`] to keep its auto sync idle
//! while Ledgeline has the books open.
//!
//! Every run starts with [`prepare`]: this device's view of the device files
//! (made on first use, and seeded the first time from `sync-state.json` and
//! the books' old per-source import state files, see [`migrate`]), and
//! the sweep of fetched CSVs older than [`fetched::KEEP_DAYS`].

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use ledgeline_core::feeds::config::SyncConfig;
use ledgeline_core::feeds::devices::App;
use ledgeline_core::import::{MAX_SEEN_BYTES, SPREADSHEETS_UNSUPPORTED};

use super::auto::Mode;
use super::claims::Clock;
use super::engine::{self, Request, Sources};
use super::import::DedupState;
use super::shared::{self, DeviceStore, Legacy, LegacyConnection, LegacySource};
use super::sources::{self, SourceProblemCode};
use super::wire::{Outcome, ProblemCode, WireSyncRun};
use super::{SyncHost, fetched, owner};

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

/// Set a run up on `clock` (started before the wait for the run lock): the
/// device store (migrated on first use) and the cache sweep. Blocking file
/// I/O, so it runs on the host's blocking pool.
pub async fn prepare<H: SyncHost>(
    state: &H,
    clock: Clock,
    app: App,
    config: &SyncConfig,
) -> RunCtx {
    let now = clock.now();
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
        clock,
        app,
        settle: state.session().settle(),
    }
}

/// Seed my device file from the state kept before device files, once: only
/// when I have no file in these books yet. From `sync-state.json`, what this
/// device ran before (last successes, today's requests, a source's import
/// state); from the books, each source's hledger import state in the old
/// `<syncSourceDir>/sources/<id>/.seen.<id>.csv` and `.latest.<id>.csv`
/// (`imports/sync` when `syncSourceDir` is empty). Both are only read: neither
/// `sync-state.json` nor the old files are changed or removed.
pub fn migrate<H: SyncHost>(state: &H, store: &DeviceStore, config: &SyncConfig, now: i64) {
    let wrote = store.create_if_missing(|| {
        let legacy = legacy_state(state, config);
        shared::seed_from_legacy(store.me(), &legacy, now, super::local_offset(now))
    });
    if let Err(error) = wrote {
        eprintln!(
            "ledgeline: the sync state couldn't be moved into the books ({})",
            error.kind()
        );
    }
}

/// `syncSourceDir`'s default before device files: where each source's
/// hledger import state was kept, under `sources/<id>/`.
const OLD_SOURCE_DIR: &str = "imports/sync";

/// hledger's import state for source `id` in the books' old
/// `<source_dir>/sources/<id>/` folder, read through the vault and never
/// changed. Missing or unreadable files read as none.
fn old_dedup_files<H: SyncHost>(state: &H, source_dir: &str, id: &str) -> DedupState {
    let Some(location) = state.books().storage() else {
        return DedupState::default();
    };
    let vault = location.vault();
    let root = location.root_dir();
    let dir = match source_dir.trim_matches('/') {
        "" => OLD_SOURCE_DIR,
        dir => dir,
    };
    let read = |name: String| {
        let path = root
            .join(&format!("{dir}/{}/{id}/{name}", sources::SOURCES_FOLDER))
            .ok()?;
        let (bytes, _) = vault.read_pinned(&path, Some(MAX_SEEN_BYTES)).ok()?;
        String::from_utf8(bytes).ok()
    };
    DedupState {
        seen: read(format!(".seen.{id}.csv")),
        latest: read(format!(".latest.{id}.csv")),
    }
}

/// What `sync-state.json` and the books' old import state files say about
/// these books.
fn legacy_state<H: SyncHost>(state: &H, config: &SyncConfig) -> Legacy {
    let memory = super::read_state(state);
    let source_dir = state.sync_settings().source_dir;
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
    let sources = config
        .sources
        .iter()
        .filter_map(|source| {
            // What this device remembers of its own runs, and the import
            // state in the books (whichever device's runs left it).
            let old = sources::state_key(state, &source.id)
                .and_then(|key| memory.sources.get(&key).cloned());
            let old_files = old_dedup_files(state, &source_dir, &source.id);
            if old.is_none() && old_files == DedupState::default() {
                return None;
            }
            let old = old.unwrap_or_default();
            let clean = old
                .problem
                .as_ref()
                .is_none_or(|problem| !problem.fails_run());
            Some((
                source.id.clone(),
                LegacySource {
                    last_success: old.last_run.filter(|_| clean && !old.retry),
                    kept: old.dedup.unwrap_or_default(),
                    old_files,
                },
            ))
        })
        .collect();
    Legacy {
        connections,
        sources,
    }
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
    /// not allowed on this device, a watched spreadsheet a host without a
    /// spreadsheet reader left for Ledgeline (`account.<key>`,
    /// `connection.<id>`, `source.<id>`).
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
                    source_needs_person(source.problem.as_ref(), source.last_result.as_ref())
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

/// A connection's problem only a person can fix: revoked, unpaid, a spent
/// setup token.
fn person_problem(code: ProblemCode) -> bool {
    matches!(
        code,
        ProblemCode::Revoked | ProblemCode::Payment | ProblemCode::TokenUsed
    )
}

/// Whether a source with `problem` and `result` needs a person: a fetcher
/// refused its login or not allowed on this device, or a watched spreadsheet
/// this host can't read ([`SPREADSHEETS_UNSUPPORTED`]) left for Ledgeline.
fn source_needs_person(
    problem: Option<&sources::SourceProblem>,
    result: Option<&sources::LastResult>,
) -> bool {
    problem.is_some_and(|p| {
        matches!(
            p.code,
            SourceProblemCode::NeedsLogin | SourceProblemCode::NeedsApproval
        )
    }) || result.is_some_and(|result| {
        result
            .warnings
            .iter()
            .any(|warning| warning.contains(SPREADSHEETS_UNSUPPORTED))
    })
}

/// What needs a person in the open journal's books now, named as
/// [`SyncSummary::needs_person`] names them, from what the last runs on this
/// device left in `sync-state.json` (every app's: Ledgeline and Reporter
/// share it). So it clears when a later run, in either app, fixes it, with
/// no run of the caller's own. Blocking.
pub fn needs_person<H: SyncHost>(state: &H) -> Vec<String> {
    let Ok((config, _)) = super::read_config(state) else {
        return Vec::new();
    };
    let memory = super::read_state(state);
    let accounts = config.accounts.iter().filter_map(|link| {
        let key = link.key();
        let account = memory.accounts.get(&key)?;
        (!account.held.is_empty() || account.problems.iter().any(|p| person_problem(p.code)))
            .then(|| format!("account.{key}"))
    });
    let connections = config.connections.iter().filter_map(|link| {
        let connection = memory.connections.get(&link.id)?;
        connection
            .problems
            .iter()
            .any(|p| person_problem(p.code))
            .then(|| format!("connection.{}", link.id))
    });
    let sources = config.sources.iter().filter_map(|source| {
        let key = sources::state_key(state, &source.id)?;
        let old = memory.sources.get(&key)?;
        source_needs_person(old.problem.as_ref(), old.last_result.as_ref())
            .then(|| format!("source.{}", source.id))
    });
    let mut needs: Vec<String> = accounts.chain(connections).chain(sources).collect();
    needs.sort();
    needs.dedup();
    needs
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runner::sources::{LastResult, SourceStatus};

    fn source(id: &str, warnings: &[&str]) -> SourceStatus {
        SourceStatus {
            id: id.to_string(),
            kind: "csv",
            label: id.to_string(),
            recipe: None,
            watch: Some("inbox/".to_string()),
            rules: "imports/a.rules".to_string(),
            target: "main.journal".to_string(),
            enabled: true,
            last_run: None,
            last_result: Some(LastResult {
                imported: 1,
                files: 1,
                warnings: warnings.iter().map(ToString::to_string).collect(),
            }),
            problem: None,
            dismissed: false,
            syncing_elsewhere: None,
            id_offer: None,
        }
    }

    fn run_of(sources: Vec<SourceStatus>) -> WireSyncRun {
        WireSyncRun {
            ok: true,
            requests_today: 0,
            quota_warning: false,
            accounts: Vec::new(),
            problems: Vec::new(),
            sources,
            syncing_elsewhere: Vec::new(),
        }
    }

    #[test]
    fn a_spreadsheet_left_for_ledgeline_needs_a_person() {
        let summary = summarize(run_of(vec![
            source(
                "box",
                &[&format!(
                    "may.xlsx wasn't imported: {SPREADSHEETS_UNSUPPORTED}"
                )],
            ),
            source("plain", &["one row had no date"]),
        ]));
        assert_eq!(summary.imported, 2);
        assert_eq!(summary.needs_person, vec!["source.box".to_string()]);
    }
}
