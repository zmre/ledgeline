//! **Bank sync**: SimpleFIN accounts linked to
//! journal accounts, fetched on click or — when the user opts in — in the
//! background, and imported through the host's import pipeline.
//!
//! The runner never depends on one app: everything it needs from the app it
//! runs in comes through [`SyncHost`]. Ledgeline's server implements it (and
//! keeps the HTTP routes, the `ledgeline sync` CLI and the background timer);
//! Reporter can too.
//!
//! # Where things are
//!
//! - [`host`] — [`SyncHost`], what the runner needs from its app, and
//!   [`SyncError`];
//! - [`import`] — the headless import the host runs for it;
//! - [`client`] — the [`FeedProvider`] seam and the reqwest SimpleFIN client;
//! - [`secrets`] — the keychain behind [`SecretStore`];
//! - [`state`] — `sync-state.json`, the disposable machine memory (held
//!   rows, history, problems: what is purely this device's);
//! - [`device_id`], [`shared`] — this device's id, and the
//!   `.ledgeline-sync-<device>.toml` files every device shares through the
//!   books (times, requests, dedup state, claims);
//! - [`claims`] — the lock across devices: claim, settle, renew, finish;
//! - [`local_lock`] — OS locks on local files, between the apps on one
//!   device;
//! - [`fetched`] — fetched CSVs in the cache, and the optional keep folder;
//! - [`owner`] — Ledgeline's local heartbeat, so Reporter's auto sync idles;
//! - [`api`] — the entry points a host calls: auto sync and Sync now;
//! - [`auto`] — the pure planner and the scheduler's memory;
//! - [`engine`] — one run: fetch → normalize → split → stage → dry run →
//!   commit, plus the held-row actions;
//! - [`link`] — the wizard: remote accounts with suggestions, previews, the
//!   link itself and rules sharing;
//! - [`sources`] — `[[sync.source]]`: fetcher recipes, watched CSVs and Apple
//!   receipt emails, run after the bank links through the same import;
//! - [`wire`] — the wire shapes and the problem table.
//!
//! # Trust
//!
//! `ledgeline.toml` is untrusted (it travels with a cloned repository), so
//! the `[sync]` links read from it are mapping data only. The credential and
//! the server's host come from the keychain; every path a link names is
//! resolved inside the journal's folder before use, and a link that fails
//! that is skipped with a `setup` problem.
//!
//! # Locks
//!
//! The network is never touched under a lock. A run fetches first, then takes
//! [`SyncHost::import_writes`] around the stage, dry run and commit only —
//! the same lock the host's import screen takes — and `ledgeline.toml` is
//! written through [`SyncHost::edit_ledger_text`], the host's own pinned
//! writer and lock.

// `WireProblem` is the error of most functions here, and it is ~230 bytes.
// Every one of them runs once per request or per account, never in a loop
// that matters, and the problem is what the user ends up reading, so it is
// passed by value rather than boxed at every `?`.
#![allow(clippy::result_large_err)]

pub mod api;
pub mod auto;
pub mod claims;
pub mod client;
pub mod device_id;
pub mod engine;
pub mod fetched;
pub mod host;
pub mod import;
pub mod link;
pub mod local_lock;
pub mod owner;
pub mod secrets;
pub mod shared;
pub mod sources;
pub mod state;
pub mod wire;

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use ledgeline_core::feeds::FeedBatch;
use ledgeline_core::feeds::config::{self as feed_config, ConfigError, SyncConfig};
use ledgeline_core::feeds::simplefin::AccessUrl;
use ledgeline_core::reports::periods::iso_from_days;

pub use client::{AccountsQuery, FeedError, FeedProvider, SimpleFinClient, filter_batch};
pub use host::{Books, SyncError, SyncHost, SyncList, SyncReply, SyncSettings};
pub use secrets::{MemoryStore, SecretError, SecretStore, UnavailableStore};
use wire::{
    ConnectionState, Severity, WireConnection, WireLinkedAccount, WireProblem, WireProblemCount,
    WireQuota, WireSyncStatus,
};

/// The quota numbers every connection reports.
pub const QUOTA: WireQuota = WireQuota {
    auto_max: auto::AUTO_MAX,
    manual_warn: auto::MANUAL_WARN,
    manual_max: auto::MANUAL_MAX,
};

/// How long a balances-only fetch from connect/accounts may stand in for a
/// fresh one in the link preview.
const BATCH_FRESH_SECONDS: i64 = 10 * 60;

/// The wall clock, epoch seconds.
pub fn now_seconds() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| {
            i64::try_from(since.as_secs()).unwrap_or(i64::MAX)
        })
}

/// The UTC date of `epoch`, ISO.
pub fn iso_utc(epoch: i64) -> String {
    iso_from_days(epoch.div_euclid(86_400))
}

/// The local offset from UTC at `epoch`, seconds east.
pub fn local_offset(epoch: i64) -> i32 {
    use chrono::{Local, Offset, TimeZone};
    Local
        .timestamp_opt(epoch, 0)
        .single()
        .map_or(0, |time| time.offset().fix().local_minus_utc())
}

/// A file-name-safe slug: lowercase ASCII letters and digits, runs of
/// anything else as one `-`, at most 40 characters, never empty.
pub fn slug(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars().flat_map(char::to_lowercase) {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    let trimmed: String = out.trim_matches('-').chars().take(40).collect();
    let trimmed = trimmed.trim_end_matches('-').to_string();
    if trimmed.is_empty() {
        "account".to_string()
    } else {
        trimmed
    }
}

/// `text` with the credentials of any `scheme://user:pass@host` URL replaced
/// by `<redacted>` (a SimpleFIN access URL carries its password
/// in the userinfo). Bank sync never puts one in a message, so this is the
/// belt to that braces, run over every diagnostics report before it leaves.
pub fn scrub_credentials(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("://") {
        let (head, tail) = rest.split_at(at + 3);
        out.push_str(head);
        let authority_end = tail
            .find(|c: char| c == '/' || c == '?' || c == '#' || c.is_whitespace())
            .unwrap_or(tail.len());
        match tail[..authority_end].rfind('@') {
            Some(userinfo) => {
                out.push_str("<redacted>");
                rest = &tail[userinfo..];
            }
            None => rest = tail,
        }
    }
    out.push_str(rest);
    out
}

// ===========================================================================
// The per-state session
// ===========================================================================

/// A batch with transactions a link preview fetched, kept briefly so that
/// stepping back and forth in the wizard doesn't spend the day's quota.
/// (A balances-only batch from connect/accounts has no transactions to
/// preview, so it is never used for one.)
#[derive(Clone)]
pub struct CachedBatch {
    pub at: i64,
    /// The window's start, epoch seconds.
    pub start: i64,
    pub batch: FeedBatch,
}

/// Bank sync's per-host parts: the provider and secret store (both
/// swappable for tests), and the run's in-memory state.
pub struct SyncSession {
    provider: Arc<dyn FeedProvider>,
    secrets: Arc<dyn SecretStore>,
    /// Where fetcher sources' logins are read from (`ledgeline.fetcher` in
    /// the keychain), swappable for tests.
    fetcher_store: sources::FetcherStore,
    loopback_http: bool,
    auto: Arc<auto::SyncAuto>,
    /// One run at a time: two runs would count the quota twice and race on
    /// the same rows.
    run_lock: tokio::sync::Mutex<()>,
    running: AtomicBool,
    /// Read-modify-write of `sync-state.json` in this process (the file's
    /// OS lock keeps the other apps on this device out: [`state::update`]).
    state_lock: Mutex<()>,
    /// How long a claim settles before the run checks who won
    /// ([`claims::SETTLE`]; zero in tests).
    settle: std::time::Duration,
    batches: Mutex<HashMap<String, CachedBatch>>,
    /// Where `sync-state.json` goes instead of the cache directory: the fake
    /// bridge's private folder, so an e2e or docs-screenshot run never writes
    /// fake connections into the developer's real sync state.
    state_dir: Option<std::path::PathBuf>,
    /// Test hook (`test-fakes`): commits to report as a conflict, so the
    /// "edited mid-run → skipped, retried next time" path can be driven.
    #[cfg(feature = "test-fakes")]
    pub inject_conflicts: std::sync::atomic::AtomicUsize,
}

impl SyncSession {
    /// The real client and the keychain.
    pub fn new() -> Self {
        Self::with(
            Arc::new(SimpleFinClient::new(false)),
            secrets::default_store(),
            crate::auth::default_store(),
            false,
        )
    }

    fn with(
        provider: Arc<dyn FeedProvider>,
        secrets: Arc<dyn SecretStore>,
        fetcher_store: sources::FetcherStore,
        loopback_http: bool,
    ) -> Self {
        Self {
            provider,
            secrets,
            fetcher_store,
            loopback_http,
            auto: Arc::default(),
            run_lock: tokio::sync::Mutex::new(()),
            running: AtomicBool::new(false),
            state_lock: Mutex::new(()),
            settle: claims::SETTLE,
            batches: Mutex::default(),
            state_dir: None,
            #[cfg(feature = "test-fakes")]
            inject_conflicts: std::sync::atomic::AtomicUsize::new(0),
        }
    }

    /// This session with another provider.
    pub fn with_provider(&self, provider: Arc<dyn FeedProvider>) -> Self {
        Self::with(
            provider,
            Arc::clone(&self.secrets),
            Arc::clone(&self.fetcher_store),
            self.loopback_http,
        )
    }

    /// This session with another secret store.
    pub fn with_secrets(&self, secrets: Arc<dyn SecretStore>) -> Self {
        Self::with(
            Arc::clone(&self.provider),
            secrets,
            Arc::clone(&self.fetcher_store),
            self.loopback_http,
        )
    }

    /// This session reading fetcher logins from `store`.
    pub fn with_fetcher_store(&self, store: sources::FetcherStore) -> Self {
        Self::with(
            Arc::clone(&self.provider),
            Arc::clone(&self.secrets),
            store,
            self.loopback_http,
        )
    }

    /// This session allowing plain http to a loopback host (tests): the real
    /// client rebuilt to allow it, and setup tokens decoded with it.
    #[cfg(feature = "test-fakes")]
    pub fn with_loopback_http(&self) -> Self {
        Self::with(
            Arc::new(SimpleFinClient::new(true)),
            Arc::clone(&self.secrets),
            Arc::clone(&self.fetcher_store),
            true,
        )
    }

    /// This session keeping `sync-state.json` in `dir` (the fake bridge).
    #[cfg(feature = "test-fakes")]
    pub fn with_state_dir(&self, dir: std::path::PathBuf) -> Self {
        let mut session = Self::with(
            Arc::clone(&self.provider),
            Arc::clone(&self.secrets),
            Arc::clone(&self.fetcher_store),
            self.loopback_http,
        );
        session.state_dir = Some(dir);
        session
    }

    /// This session settling claims for `settle` instead of
    /// [`claims::SETTLE`] (tests use zero).
    #[must_use]
    pub fn with_settle(mut self, settle: std::time::Duration) -> Self {
        self.settle = settle;
        self
    }

    /// How long a claim settles.
    pub fn settle(&self) -> std::time::Duration {
        self.settle
    }

    pub fn provider(&self) -> &Arc<dyn FeedProvider> {
        &self.provider
    }

    pub fn secrets(&self) -> &Arc<dyn SecretStore> {
        &self.secrets
    }

    pub fn fetcher_store(&self) -> sources::FetcherStore {
        Arc::clone(&self.fetcher_store)
    }

    pub fn loopback_http(&self) -> bool {
        self.loopback_http
    }

    pub fn auto(&self) -> &auto::SyncAuto {
        &self.auto
    }

    pub fn auto_arc(&self) -> Arc<auto::SyncAuto> {
        Arc::clone(&self.auto)
    }

    pub fn run_lock(&self) -> &tokio::sync::Mutex<()> {
        &self.run_lock
    }

    pub fn set_running(&self, running: bool) {
        self.running.store(running, Ordering::SeqCst);
    }

    pub fn running(&self) -> bool {
        self.running.load(Ordering::SeqCst)
    }

    /// Keep a preview's batch (transactions from `start`).
    pub fn remember_batch(&self, connection: &str, at: i64, start: i64, batch: FeedBatch) {
        self.batches
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(connection.to_string(), CachedBatch { at, start, batch });
    }

    /// A preview batch fetched less than `BATCH_FRESH_SECONDS` before `now`
    /// that reaches back to `start` and holds every account in `accounts`.
    pub fn fresh_batch(
        &self,
        connection: &str,
        now: i64,
        start: i64,
        accounts: &[String],
    ) -> Option<FeedBatch> {
        self.batches
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(connection)
            .filter(|cached| now - cached.at < BATCH_FRESH_SECONDS && cached.start <= start)
            .filter(|cached| {
                accounts
                    .iter()
                    .all(|id| cached.batch.accounts.iter().any(|a| &a.id == id))
            })
            .map(|cached| cached.batch.clone())
    }

    /// Drop a connection's cached batch (its token changed or it went away).
    pub fn forget_batch(&self, connection: &str) {
        self.batches
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(connection);
    }
}

impl Default for SyncSession {
    fn default() -> Self {
        Self::new()
    }
}

// ===========================================================================
// State file, config and secrets, for every part of the module
// ===========================================================================

/// `sync-state.json`'s path for `state`.
fn state_path<H: SyncHost>(state: &H) -> Option<std::path::PathBuf> {
    let session = state.session();
    let cache = state.cache_dir();
    let dir = session.state_dir.as_deref().or(cache.as_deref());
    state::path_in(dir)
}

/// This device's view of the open books' device files: `None` with no
/// journal open, or no local data dir to keep the device id in (or one that
/// can't be written). Reads (and on first use makes) the device id.
pub fn device_store<H: SyncHost>(state: &H) -> Option<Arc<shared::DeviceStore>> {
    let location = state.books().storage()?;
    let session = state.session();
    // The fake bridge keeps its id in its private folder too.
    let data_dir = session.state_dir.clone().or_else(|| state.data_dir())?;
    let me = match device_id::load_or_create(&data_dir) {
        Ok(me) => me,
        Err(error) => {
            eprintln!(
                "ledgeline: the sync device id couldn't be read or made ({}); syncing \
                 without shared state",
                error.kind()
            );
            return None;
        }
    };
    let cache = session.state_dir.clone().or_else(|| state.cache_dir());
    Some(Arc::new(shared::DeviceStore::new(
        me,
        location,
        cache.as_deref(),
    )))
}

/// Erase what sync keeps in the cache folder `cache` about anybody's books:
/// its memory, and every CSV and API answer it fetched. All of it can be
/// fetched again. Each answer is whether there was something.
pub fn forget_all(cache: &std::path::Path) -> Vec<std::io::Result<bool>> {
    state::path_in(Some(cache))
        .into_iter()
        .chain([
            cache.join(import::IMPORT_DIR),
            fetched::fetched_root(cache),
            cache.join(sources::FETCHER_DIR),
        ])
        .map(|path| remove(&path))
        .collect()
}

/// Remove the file or folder at `path`, and answer whether there was one. Never
/// what a link leads to.
///
/// # Errors
/// It is still there.
pub fn remove(path: &std::path::Path) -> std::io::Result<bool> {
    let removed = std::fs::symlink_metadata(path).and_then(|found| {
        if found.is_dir() {
            std::fs::remove_dir_all(path)
        } else {
            std::fs::remove_file(path)
        }
    });
    match removed {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

/// Read `sync-state.json`.
pub fn read_state<H: SyncHost>(state: &H) -> state::SyncState {
    let _guard = state
        .session()
        .state_lock
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    state::load(state_path(state).as_deref())
}

/// Change `sync-state.json` with `change`, under the session's lock and the
/// file's own OS lock ([`state::update`]: Ledgeline and Reporter share it).
pub fn update_state<H: SyncHost, T>(
    state: &H,
    change: impl FnOnce(&mut state::SyncState) -> T,
) -> T {
    let _guard = state
        .session()
        .state_lock
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    state::update(state_path(state).as_deref(), change)
}

/// The `[sync]` tables of the open ledger's `ledgeline.toml`, and the
/// warnings for entries skipped.
///
/// # Errors
/// The file exists but can't be read safely.
pub fn read_config<H: SyncHost>(state: &H) -> Result<(SyncConfig, Vec<String>), SyncError> {
    Ok(state
        .ledger_text()?
        .map(|text| feed_config::parse(&text))
        .unwrap_or_default())
}

/// The download pages saved on the open ledger's `[[sync.manual]]` accounts,
/// as written. The desktop window hands one of these, and no
/// other bank page, to the system browser. An unreadable `ledgeline.toml` has
/// none.
#[must_use]
pub fn saved_download_pages<H: SyncHost>(state: &H) -> Vec<String> {
    read_config(state)
        .map(|(config, _)| {
            config
                .manual
                .into_iter()
                .filter_map(|manual| manual.download_url)
                .collect()
        })
        .unwrap_or_default()
}

/// Apply a `feeds::config` writer to the open ledger's `ledgeline.toml`,
/// creating the file if needed.
///
/// # Errors
/// [`SyncError::BadRequest`] for a writer's refusal; the file errors of
/// [`SyncHost::edit_ledger_text`].
pub fn write_config<H: SyncHost>(
    state: &H,
    edit: impl Fn(&str) -> Result<String, ConfigError>,
) -> Result<(), SyncError> {
    state.edit_ledger_text(|text| {
        edit(text).map_err(|error| SyncError::BadRequest(error.to_string()))
    })
}

/// The access URL kept for `connection`, if this machine has one.
///
/// # Errors
/// A `setup` problem when the store can't be read or holds something that
/// isn't an access URL.
pub fn access_for<H: SyncHost>(
    state: &H,
    connection: &str,
) -> Result<Option<AccessUrl>, WireProblem> {
    let session = state.session();
    match session.secrets().get(connection) {
        Ok(None) => Ok(None),
        Ok(Some(secret)) => AccessUrl::parse(&secret, session.loopback_http())
            .map(Some)
            .map_err(|_| WireProblem::damaged_key(connection)),
        Err(error) => Err(WireProblem::setup(error.to_string())),
    }
}

// ===========================================================================
// Status
// ===========================================================================

/// Everything `GET /api/sync/status` reports, at `now`.
pub fn status<H: SyncHost>(state: &H, now: i64) -> Result<WireSyncStatus, SyncError> {
    let session = state.session();
    let settings = state.sync_settings();
    let (config, warnings) = read_config(state)?;
    let memory = read_state(state);
    let available = session.secrets().check();
    let running = session.running();
    let snapshot = state.books();
    let ctx = link::Context::of(state, &snapshot);
    let dismissed = sources::dismissed_list(state);
    let is_dismissed = |kind: &str, id: &str| dismissed.contains(&sources::dismissed_key(kind, id));
    // Every device's files, merged: shared times, requests and claims.
    let store = device_store(state);
    let shared = store.as_ref().map(|store| store.merged(now));
    let held_elsewhere = |unit: ledgeline_core::feeds::devices::Unit<'_>| {
        let (store, merged) = (store.as_ref()?, shared.as_ref()?);
        claims::held_elsewhere(merged, unit, store.me(), now).map(wire::WireElsewhere::from)
    };

    let mut accounts: Vec<WireLinkedAccount> = config
        .accounts
        .iter()
        .map(|link| link::linked_account(state, &ctx, &config, &memory, link))
        .collect();
    let config_problems: Vec<WireProblem> = warnings
        .iter()
        .map(|warning| WireProblem::setup(format!("ledgeline.toml: {warning}")))
        .collect();
    let mut connections = Vec::new();
    for link in &config.connections {
        let remembered = memory.connections.get(&link.id);
        let access = access_for(state, &link.id);
        let connected = matches!(access, Ok(Some(_)));
        let host = match &access {
            Ok(Some(access)) => Some(access.host.clone()),
            _ => remembered.and_then(|c| c.host.clone()),
        };
        let mut problems: Vec<WireProblem> =
            remembered.map(|c| c.problems.clone()).unwrap_or_default();
        problems.extend(config_problems.iter().cloned());
        let elsewhere = memory.elsewhere(&link.id, connected) && access.is_ok();
        match &access {
            Err(problem) => problems.push(problem.clone()),
            Ok(None) if elsewhere => {}
            Ok(None) => problems.push(WireProblem::not_connected(&link.id)),
            Ok(Some(_)) => {}
        }
        // The connection's own problems only. An account's (held rows, a
        // rules file) show on that account's row, where its fix is; counting
        // them here put "Needs attention" on the connection with nothing
        // beside it to say what.
        let worst = problems.iter().map(|problem| problem.severity).max();
        let state_now = if elsewhere {
            ConnectionState::Elsewhere
        } else if !connected {
            ConnectionState::NotConnected
        } else if running {
            ConnectionState::Syncing
        } else if problems.iter().any(|p| p.severity == Severity::Error) {
            ConnectionState::Broken
        } else if worst >= Some(Severity::Warning) {
            ConnectionState::Attention
        } else {
            ConnectionState::Ok
        };
        let shared_success = shared
            .as_ref()
            .and_then(|merged| {
                merged.progress(ledgeline_core::feeds::devices::Unit::Connection(&link.id))
            })
            .and_then(|progress| progress.last_success.as_ref())
            .map(|success| success.at);
        connections.push(WireConnection {
            id: link.id.clone(),
            name: link.name.clone(),
            kind: link.kind.clone(),
            manage_url: wire::manage_url(host.as_deref()),
            host,
            connected,
            state: state_now,
            last_attempt: remembered.and_then(|c| c.last_attempt),
            last_success: shared_success.max(remembered.and_then(|c| c.last_success)),
            requests_today: remembered
                .map_or(0, |c| c.requests_on(&auto::utc_day(now)))
                .max(shared.as_ref().map_or(0, |merged| {
                    ledgeline_core::feeds::devices::requests_today(merged, &link.id, now)
                })),
            quota: QUOTA,
            problems,
            not_on_this_device: !connected && access.is_ok(),
            dismissed: is_dismissed("connection", &link.id),
            syncing_elsewhere: held_elsewhere(ledgeline_core::feeds::devices::Unit::Connection(
                &link.id,
            )),
        });
    }
    // A link to a connection this file doesn't list reads as not connected.
    for account in &mut accounts {
        if config.connection(&account.connection_id).is_none() {
            account
                .problems
                .push(WireProblem::not_connected(&account.connection_id));
        }
    }
    let unlinked = config
        .connections
        .iter()
        .flat_map(|connection| {
            link::unlinked_accounts(state, &ctx, &config, &memory, &connection.id)
        })
        .collect();
    // A connection this computer dismissed doesn't count its "not on this
    // computer" (nor do its accounts): the user said it's expected here.
    let quiet = |connection: &str, problem: &WireProblem| {
        is_dismissed("connection", connection)
            && matches!(
                problem.code,
                wire::ProblemCode::NotConnected | wire::ProblemCode::Elsewhere
            )
    };
    let mut problem_count = WireProblemCount::default();
    problem_count.add(
        connections
            .iter()
            .flat_map(|c| c.problems.iter().filter(|p| !quiet(&c.id, p))),
    );
    problem_count.add(
        accounts
            .iter()
            .flat_map(|a| a.problems.iter().filter(|p| !quiet(&a.connection_id, p))),
    );
    let sources = sources::statuses(state, &ctx, &config, &memory, &dismissed, |id| {
        held_elsewhere(ledgeline_core::feeds::devices::Unit::Source(id))
    });
    let next_auto = settings
        .auto_sync
        .then(|| engine::next_auto(state, now, &config, &memory, shared.as_ref(), &settings))
        .flatten();
    Ok(WireSyncStatus {
        auto_sync: settings.auto_sync,
        available: available.is_ok() && snapshot.storage().is_some(),
        unavailable_reason: available.err().map(|error| error.to_string()).or_else(|| {
            snapshot
                .storage()
                .is_none()
                .then(|| "No journal file is open.".to_string())
        }),
        running,
        last_run: session.auto().last_run(),
        next_auto,
        connections,
        accounts,
        unlinked,
        problem_count,
        sources,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs_are_safe_folder_names() {
        assert_eq!(
            slug("First Tech · Checking ••1234"),
            "first-tech-checking-1234"
        );
        assert_eq!(slug("../../etc"), "etc");
        assert_eq!(slug("   "), "account");
        assert_eq!(slug(&"x".repeat(100)).len(), 40);
    }

    #[test]
    fn credentials_in_urls_are_scrubbed() {
        assert_eq!(
            super::scrub_credentials(
                "GET https://user:p%40ss@beta-bridge.simplefin.org/simplefin/accounts failed; see http://x.org/a@b"
            ),
            "GET https://<redacted>@beta-bridge.simplefin.org/simplefin/accounts failed; see http://x.org/a@b"
        );
        assert_eq!(super::scrub_credentials("no urls here"), "no urls here");
        assert_eq!(super::scrub_credentials("a://@"), "a://<redacted>@");
    }

    #[test]
    fn iso_utc_reads_epochs() {
        assert_eq!(iso_utc(1_794_268_800), "2026-11-10");
    }
}
