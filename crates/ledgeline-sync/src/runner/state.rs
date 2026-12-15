//! `sync-state.json` ("Machine state is not config").
//!
//! What a sync remembers between runs and relaunches, on this device only:
//! per connection, when it last tried and a pause after a quota warning;
//! per linked account, its last ten outcomes, its held rows, and the balance
//! check; per sync source, its last run, result and problem, a fetcher's
//! runs per UTC day, and a fingerprint of a watch's files.
//!
//! It lives in the app's **cache** directory, never beside the journal, and
//! it is **disposable**: losing it costs one extra fetch and an empty history.
//! So it is never a reason to fail. A missing, unreadable or corrupt file
//! reads as empty; a write is atomic (temp file, then rename) and its failure
//! is logged, not raised. Every app on the device shares the file, so a
//! read-modify-write holds an OS lock on `sync-state.json.lock` beside it
//! ([`update`]).
//!
//! Bank data in here is the minimum the UI needs: held rows (date, amount,
//! payee) and balances. No credential, no raw response.
//!
//! # What moved to the device files
//!
//! A connection's last success and its request counts are shared between
//! devices now, in the books' `.ledgeline-sync-<device>.toml`
//! ([`super::shared`]). They are still *read* here, so the first run with
//! device files can seed this device's file from them
//! ([`super::shared::seed_from_legacy`]), but never written again.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use ledgeline_core::feeds::dupes::Held;
use serde::{Deserialize, Serialize};

use super::wire::{WireBankBalance, WireHistory, WireProblem};

/// The file's name in the cache directory.
pub const FILE_NAME: &str = "sync-state.json";

/// The format version; anything else reads as empty.
const VERSION: u32 = 1;

/// How many outcomes an account keeps.
pub const HISTORY_LEN: usize = 10;

/// How many UTC days of request counts are kept (today and two before, for
/// a clock that moved).
const REQUEST_DAYS_KEPT: usize = 3;

/// The whole file.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncState {
    #[serde(default)]
    pub version: u32,
    /// By connection id.
    #[serde(default)]
    pub connections: BTreeMap<String, ConnState>,
    /// By account key (`AccountLink::key`).
    #[serde(default)]
    pub accounts: BTreeMap<String, AccountState>,
    /// Connection ids this computer has held an access key for. Kept through
    /// **Disconnect…**, so a key that goes missing here reads as "Not
    /// connected on this computer", while a connection set up only on another
    /// computer reads as "runs on another computer". Lost with the cache
    /// file, which only makes a missing key read as the quieter of the two.
    #[serde(default)]
    pub connected_here: std::collections::BTreeSet<String>,
    /// By [`super::sources::state_key`]: the open ledger and the source id.
    #[serde(default)]
    pub sources: BTreeMap<String, super::sources::SourceState>,
}

impl SyncState {
    /// Whether `connection` is linked here only because another computer
    /// set it up: no access key now (`connected` false) and never one here.
    pub fn elsewhere(&self, connection: &str, connected: bool) -> bool {
        !connected && !self.connected_here.contains(connection)
    }
}

/// One connection's memory.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnState {
    /// Requests made, by UTC date (`YYYY-MM-DD`). Read for the migration and
    /// counted in memory when there are no device files; never written (the
    /// device file holds them).
    #[serde(default, skip_serializing)]
    pub requests: BTreeMap<String, u32>,
    #[serde(default)]
    pub last_attempt: Option<i64>,
    /// Read for the migration and kept in memory when there are no device
    /// files; never written (the device file holds it).
    #[serde(default, skip_serializing)]
    pub last_success: Option<i64>,
    /// After a quota warning, no auto run before this (the next UTC midnight).
    #[serde(default)]
    pub quota_until: Option<i64>,
    /// The first of an unbroken run of network failures, for "since…".
    #[serde(default)]
    pub failing_since: Option<i64>,
    /// The connection-level problems from the last attempt.
    #[serde(default)]
    pub problems: Vec<WireProblem>,
    /// The last response's error list, sanitized, for the diagnostics report.
    #[serde(default)]
    pub last_errlist: Vec<String>,
    /// The field names the last response used, values left out, for the
    /// diagnostics report.
    #[serde(default)]
    pub field_names: Vec<String>,
    /// The last outcomes, newest last, for the diagnostics report.
    #[serde(default)]
    pub log: Vec<LogEntry>,
    /// The provider's host, from the access URL (display only; the keychain
    /// stays the source of truth).
    #[serde(default)]
    pub host: Option<String>,
    /// Every account the provider listed last time, for the "not linked"
    /// rows and the wizard.
    #[serde(default)]
    pub remote: Vec<RemoteSummary>,
}

/// One account the provider listed: what the Accounts tab shows of an
/// account that isn't linked yet. Balances only, no transactions.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteSummary {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub org: Option<String>,
    #[serde(default)]
    pub org_url: Option<String>,
    /// Decimal text, or `""` when unknown.
    #[serde(default)]
    pub balance: String,
    #[serde(default)]
    pub balance_date: Option<i64>,
    /// `USD`, or `?` for a custom currency.
    #[serde(default)]
    pub currency: String,
    /// A custom currency's URL, kept to fetch its symbol from the
    /// connection's own host.
    #[serde(default)]
    pub currency_url: Option<String>,
    /// The earliest posted date seen for it, ISO.
    #[serde(default)]
    pub oldest: Option<String>,
}

/// One line of a connection's diagnostic log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LogEntry {
    pub at: i64,
    /// `ok`, or a problem code.
    pub code: String,
    pub detail: String,
}

/// One linked account's memory.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountState {
    #[serde(default)]
    pub last_success: Option<i64>,
    /// The newest posted date seen in a fetch.
    #[serde(default)]
    pub data_through: Option<String>,
    #[serde(default)]
    pub last_added: usize,
    /// When a sync last brought a row this journal didn't have.
    #[serde(default)]
    pub last_new_data: Option<i64>,
    #[serde(default)]
    pub bank_balance: Option<WireBankBalance>,
    #[serde(default)]
    pub ledger_balance: Option<String>,
    #[serde(default)]
    pub balance_diff: Option<String>,
    /// Possible duplicates waiting for the user, oldest first. The row id is
    /// the stable `heldId`.
    #[serde(default)]
    pub held: Vec<Held>,
    #[serde(default)]
    pub history: Vec<WireHistory>,
    /// The account's problems from the last attempt.
    #[serde(default)]
    pub problems: Vec<WireProblem>,
    /// The first of an unbroken run of `act.failed`.
    #[serde(default)]
    pub failing_since: Option<i64>,
}

impl ConnState {
    /// Requests made on `utc_day`.
    pub fn requests_on(&self, utc_day: &str) -> u32 {
        self.requests.get(utc_day).copied().unwrap_or(0)
    }

    /// Count one more request on `utc_day`, forgetting old days.
    pub fn count_request(&mut self, utc_day: &str) {
        *self.requests.entry(utc_day.to_string()).or_insert(0) += 1;
        while self.requests.len() > REQUEST_DAYS_KEPT {
            let Some(oldest) = self.requests.keys().next().cloned() else {
                break;
            };
            self.requests.remove(&oldest);
        }
    }

    /// Add a diagnostic log line, keeping the last [`HISTORY_LEN`].
    pub fn log(&mut self, at: i64, code: &str, detail: &str) {
        self.log.push(LogEntry {
            at,
            code: code.to_string(),
            detail: super::wire::clip(detail),
        });
        let excess = self.log.len().saturating_sub(HISTORY_LEN);
        self.log.drain(..excess);
    }
}

impl AccountState {
    /// Add an outcome, keeping the last [`HISTORY_LEN`].
    pub fn record(&mut self, entry: WireHistory) {
        self.history.push(entry);
        let excess = self.history.len().saturating_sub(HISTORY_LEN);
        self.history.drain(..excess);
    }

    /// Merge newly held rows in, by row id: one already waiting keeps its
    /// place, and a row the journal now has by id is no longer held.
    pub fn hold(&mut self, new: Vec<Held>, known: &std::collections::HashSet<String>) {
        self.held.retain(|held| !known.contains(&held.row.id));
        for held in new {
            if !self.held.iter().any(|kept| kept.row.id == held.row.id) {
                self.held.push(held);
            }
        }
    }
}

/// Where the file is, when the app has a cache directory.
pub fn path_in(cache_dir: Option<&Path>) -> Option<PathBuf> {
    cache_dir.map(|dir| dir.join(FILE_NAME))
}

/// Read the state, or an empty one for any trouble at all.
pub fn load(path: Option<&Path>) -> SyncState {
    path.and_then(|path| std::fs::read(path).ok())
        .and_then(|bytes| serde_json::from_slice::<SyncState>(&bytes).ok())
        .filter(|state| state.version == VERSION)
        .unwrap_or_else(|| SyncState {
            version: VERSION,
            ..SyncState::default()
        })
}

/// `sync-state.json.lock` beside the file at `path`: the OS lock every app
/// on this device takes around a read-modify-write of it.
fn lock_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".lock");
    path.with_file_name(name)
}

/// Change the state at `path` with `change`: load, change and save under the
/// file's OS lock, so Ledgeline and Reporter (separate processes sharing
/// the cache dir) never lose each other's writes. A lock that can't be taken
/// is logged and the change made anyway: the file is disposable.
pub fn update<T>(path: Option<&Path>, change: impl FnOnce(&mut SyncState) -> T) -> T {
    let _lock = path.and_then(|path| {
        super::local_lock::lock(&lock_path(path))
            .inspect_err(|error| {
                eprintln!(
                    "ledgeline: could not lock the bank sync state: {}",
                    error.kind()
                );
            })
            .ok()
    });
    let mut current = load(path);
    let answer = change(&mut current);
    save(path, &current);
    answer
}

/// Write the state atomically: a temp file beside it, then a rename. A
/// failure is logged and otherwise ignored (the file is disposable).
pub fn save(path: Option<&Path>, state: &SyncState) {
    let Some(path) = path else {
        return;
    };
    let written = (|| -> std::io::Result<()> {
        let dir = path
            .parent()
            .ok_or_else(|| std::io::Error::other("no parent"))?;
        std::fs::create_dir_all(dir)?;
        let bytes = serde_json::to_vec_pretty(&SyncState {
            version: VERSION,
            ..state.clone()
        })
        .map_err(std::io::Error::other)?;
        let temp = dir.join(format!(".{FILE_NAME}.{}.tmp", std::process::id()));
        std::fs::write(&temp, bytes)?;
        ledgeline_core::pinned::rename_replacing(&temp, path)
    })();
    if let Err(error) = written {
        eprintln!(
            "ledgeline: could not save the bank sync state: {}",
            error.kind()
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runner::wire::Outcome;

    /// Ledgeline and Reporter: two processes, one cache dir, each with its
    /// own in-process lock (none here), interleaving read-modify-writes.
    #[test]
    fn two_apps_updating_at_once_never_lose_a_write() {
        let dir = tempfile::tempdir().expect("dir");
        let path = dir.path().join(FILE_NAME);
        std::thread::scope(|scope| {
            for app in ["ledgeline", "reporter"] {
                let path = &path;
                scope.spawn(move || {
                    for n in 0..40 {
                        update(Some(path), |state| {
                            state.connected_here.insert(format!("{app}-{n}"));
                        });
                    }
                });
            }
        });
        assert_eq!(load(Some(&path)).connected_here.len(), 80);
        assert!(lock_path(&path).ends_with("sync-state.json.lock"));
    }

    #[test]
    fn a_missing_or_corrupt_file_reads_as_empty() {
        let dir = tempfile::tempdir().expect("dir");
        let path = dir.path().join(FILE_NAME);
        assert_eq!(load(Some(&path)).connections.len(), 0);
        std::fs::write(&path, b"{not json").expect("write");
        assert_eq!(
            load(Some(&path)),
            SyncState {
                version: 1,
                ..SyncState::default()
            }
        );
        std::fs::write(&path, br#"{"version": 99, "connections": {"c": {}}}"#).expect("write");
        assert!(
            load(Some(&path)).connections.is_empty(),
            "another version is ignored"
        );
        assert_eq!(load(None).version, 1);
    }

    #[test]
    fn it_round_trips_atomically_but_leaves_shared_state_to_the_device_file() {
        let dir = tempfile::tempdir().expect("dir");
        let path = dir.path().join("nested").join(FILE_NAME);
        let mut state = load(Some(&path));
        let conn = state.connections.entry("c1".into()).or_default();
        conn.count_request("2026-11-14");
        conn.count_request("2026-11-14");
        conn.last_success = Some(5);
        conn.last_attempt = Some(6);
        save(Some(&path), &state);
        let reloaded = load(Some(&path));
        assert_eq!(reloaded.connections["c1"].requests_on("2026-11-14"), 0);
        assert_eq!(reloaded.connections["c1"].last_success, None);
        assert_eq!(reloaded.connections["c1"].last_attempt, Some(6));
        let leftovers: Vec<_> = std::fs::read_dir(path.parent().expect("parent"))
            .expect("list")
            .flatten()
            .filter(|entry| entry.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty());
    }

    #[test]
    fn an_old_file_still_reads_its_requests_and_last_success() {
        let dir = tempfile::tempdir().expect("dir");
        let path = dir.path().join(FILE_NAME);
        std::fs::write(
            &path,
            br#"{"version": 1, "connections": {"c1": {"requests": {"2026-11-14": 3}, "lastSuccess": 42}}}"#,
        )
        .expect("write");
        let old = load(Some(&path));
        assert_eq!(old.connections["c1"].requests_on("2026-11-14"), 3);
        assert_eq!(old.connections["c1"].last_success, Some(42));
    }

    #[test]
    fn request_days_and_history_are_bounded() {
        let mut conn = ConnState::default();
        for day in 1..=5 {
            conn.count_request(&format!("2026-11-0{day}"));
        }
        assert_eq!(conn.requests.len(), 3);
        assert!(conn.requests.contains_key("2026-11-05"));
        let mut account = AccountState::default();
        for at in 0..15 {
            account.record(WireHistory {
                at,
                outcome: Outcome::NothingNew,
                added: 0,
                held: 0,
            });
        }
        assert_eq!(account.history.len(), HISTORY_LEN);
        assert_eq!(account.history[0].at, 5);
    }
}
