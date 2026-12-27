//! The device files on disk: every `.ledgeline-sync-*.toml` in the books root
//! read through the vault and merged, and this device's own file written
//! atomically ([`ledgeline_core::feeds::devices`] holds the format, the merge
//! and the rules; this is the I/O around them).
//!
//! # One writer per file
//!
//! A device writes only its own file. Two Ledgeline apps on one device
//! (Ledgeline and Reporter) share the device id, and so the file: every
//! read-modify-write takes an OS lock on a small **local** lock file in the
//! cache dir first ([`DeviceStore::update`]). The lock is never taken on the
//! synced file itself, because OS locks don't work across Dropbox or iCloud.
//!
//! The same local lock folder holds one lock file per connection and source
//! ([`DeviceStore::unit_lock_paths`]): the device file's claims can't keep
//! two apps on one device apart (they share its id and its file), so the app
//! running a unit also holds that unit's OS lock for the whole run.
//!
//! # Nothing else in the books
//!
//! The device file is the one file sync state adds to the books. The lock,
//! the heartbeat and the fetched CSVs all live in the cache.
//!
//! # Seams for the import hand-off
//!
//! hledger's dedup state for a source is staged beside the CSV it imports:
//! [`dedup_seed`] gives the seed from every device's merged state, and
//! [`DeviceStore::record_commit`] takes back what hledger left after a
//! commit.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ledgeline_core::feeds::devices::{
    self, ConnectionState, Dedup, DeviceFile, DeviceId, Merged, Parsed, SourceState, SyncDate, Unit,
};
use ledgeline_core::location::JournalLocation;
use ledgeline_core::vault::VaultPath;
use sha2::{Digest, Sha256};

use super::import::DedupState;

/// The most entries read from the books root when looking for device files.
const MAX_ROOT_ENTRIES: usize = 20_000;

/// The folder under the cache dir that sync's local files go in.
pub const CACHE_FOLDER: &str = "sync";

/// Which books, as a key that is safe in a file name: 16 hex digits of the
/// SHA-256 of the books root's path. The cache's lock files, fetched CSVs and
/// heartbeats are filed under it.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BooksKey(String);

impl BooksKey {
    /// The key of the books `location` lives in (its root folder).
    #[must_use]
    pub fn of(location: &JournalLocation) -> Self {
        Self::of_root(&location.key(&location.root_dir()))
    }

    /// The key of the books whose root folder is `root`.
    #[must_use]
    pub fn of_root(root: &Path) -> Self {
        let digest = Sha256::digest(root.to_string_lossy().as_bytes());
        Self(
            digest
                .iter()
                .take(8)
                .map(|byte| format!("{byte:02x}"))
                .collect(),
        )
    }

    /// The key's text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// My own device file is there but doesn't parse: written by a newer
/// version (on this device, another app that shares the id), or damaged. It
/// is left exactly as it is, and the unit that wanted it is skipped.
#[derive(Debug, thiserror::Error)]
#[error(
    "This device's sync state file ({name}) can't be read ({why}). Was it written by a newer \
     Ledgeline? It was left as it is, so this was skipped."
)]
pub struct UnreadableMine {
    name: String,
    why: String,
}

/// The [`UnreadableMine`] inside `error`, when that is what it is.
#[must_use]
pub fn unreadable_mine(error: &io::Error) -> Option<&UnreadableMine> {
    error.get_ref()?.downcast_ref::<UnreadableMine>()
}

/// Every device file in the books, as read.
#[derive(Debug, Clone, Default)]
pub struct Snapshot {
    /// The files that parsed, conflict copies included.
    pub files: Vec<DeviceFile>,
    /// One line per file skipped or entry dropped, safe to log.
    pub warnings: Vec<String>,
}

impl Snapshot {
    /// Every file merged as of `now`.
    #[must_use]
    pub fn merged(&self, now: i64) -> Merged {
        devices::merge(&self.files, now)
    }
}

/// One books folder's device files, from this device's side.
#[derive(Debug, Clone)]
pub struct DeviceStore {
    me: DeviceId,
    location: Arc<JournalLocation>,
    books: BooksKey,
    /// `<cache>/sync/locks/<books>.lock`; `None` without a cache dir (the
    /// in-process run lock still serializes this app's own writes).
    lock_file: Option<PathBuf>,
    /// `<cache>/sync/locks/<books>/`: one lock file per connection or source,
    /// held for its whole run by whichever app on this device runs it
    /// ([`super::claims`]). `None` without a cache dir.
    unit_locks: Option<PathBuf>,
}

impl DeviceStore {
    /// `me`'s view of the books at `location`, locking under `cache_dir`.
    #[must_use]
    pub fn new(me: DeviceId, location: Arc<JournalLocation>, cache_dir: Option<&Path>) -> Self {
        let books = BooksKey::of(&location);
        let locks = cache_dir.map(|cache| cache.join(CACHE_FOLDER).join("locks"));
        let lock_file = locks
            .as_ref()
            .map(|locks| locks.join(format!("{}.lock", books.as_str())));
        let unit_locks = locks.map(|locks| locks.join(books.as_str()));
        Self {
            me,
            location,
            books,
            lock_file,
            unit_locks,
        }
    }

    /// The lock file for `unit` on this device, and the file beside it naming
    /// the app holding it: `<cache>/sync/locks/<books>/<kind>-<id>.lock` and
    /// `.holder`. `None` without a cache dir.
    #[must_use]
    pub fn unit_lock_paths(&self, unit: Unit<'_>) -> Option<(PathBuf, PathBuf)> {
        let (kind, id) = match unit {
            Unit::Connection(id) => ("connection", id),
            Unit::Source(id) => ("source", id),
        };
        // Ids are slugs already; anything else is spelled out in hex, so the
        // name is always one safe file name.
        let safe = !id.is_empty()
            && id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_');
        let name = if safe {
            format!("{kind}-{id}")
        } else {
            let hex: String = id.bytes().map(|byte| format!("{byte:02x}")).collect();
            format!("{kind}-x{hex}")
        };
        let dir = self.unit_locks.as_ref()?;
        Some((
            dir.join(format!("{name}.lock")),
            dir.join(format!("{name}.holder")),
        ))
    }

    /// This device.
    #[must_use]
    pub fn me(&self) -> &DeviceId {
        &self.me
    }

    /// The books' cache key.
    #[must_use]
    pub fn books(&self) -> &BooksKey {
        &self.books
    }

    /// The books.
    #[must_use]
    pub fn location(&self) -> &Arc<JournalLocation> {
        &self.location
    }

    /// My file's place in the vault.
    fn my_path(&self) -> io::Result<VaultPath> {
        self.location
            .root_dir()
            .child(&devices::file_name(&self.me))
            .map_err(io::Error::other)
    }

    /// Every device file in the books root, parsed. A file that won't parse
    /// (or can't be read) is skipped with a warning; the rest still count.
    #[must_use]
    pub fn read_all(&self) -> Snapshot {
        let vault = self.location.vault();
        let root = self.location.root_dir();
        let mut snapshot = Snapshot::default();
        let entries = match vault.list_dir(&root, Some(MAX_ROOT_ENTRIES)) {
            Ok(entries) => entries,
            Err(error) => {
                snapshot.warnings.push(format!(
                    "the books folder couldn't be listed for sync state ({})",
                    error.kind()
                ));
                return snapshot;
            }
        };
        let mut names: Vec<(String, VaultPath)> = entries
            .into_iter()
            .filter(|entry| entry.is_file())
            .filter_map(|entry| {
                let name = entry.path.file_name()?.to_string();
                devices::is_device_file(&name).then_some((name, entry.path))
            })
            .collect();
        names.sort();
        let cap = u64::try_from(devices::MAX_FILE_BYTES).unwrap_or(u64::MAX);
        for (name, path) in names {
            let text = match vault.read_pinned(&path, Some(cap)) {
                Ok((bytes, _)) => {
                    String::from_utf8(bytes).map_err(|_| "it isn't UTF-8 text".to_string())
                }
                Err(error) => Err(format!("it couldn't be read ({})", error.kind())),
            };
            match text.map(|text| devices::parse(&text).map_err(|error| error.to_string())) {
                Ok(Ok(Parsed { value, warnings })) => {
                    snapshot
                        .warnings
                        .extend(warnings.into_iter().map(|w| format!("{name}: {w}")));
                    snapshot.files.push(value);
                }
                Ok(Err(why)) | Err(why) => {
                    snapshot.warnings.push(format!("{name} was skipped: {why}"));
                }
            }
        }
        snapshot
    }

    /// Every device file merged as of `now`.
    #[must_use]
    pub fn merged(&self, now: i64) -> Merged {
        self.read_all().merged(now)
    }

    /// [`Self::merged`] with `kept` too: the import state of source `id` that
    /// my file couldn't be written with, held to the merge's own limits.
    #[must_use]
    pub fn merged_with(&self, id: &str, kept: &DedupState, now: i64) -> Merged {
        let mut mine = DeviceFile::new(self.me.clone(), now);
        mine.sources.entry(id.to_string()).or_default().dedup =
            dedup_from_hledger(kept.seen.as_deref(), kept.latest.as_deref()).value;
        let mut snapshot = self.read_all();
        snapshot.files.push(mine);
        snapshot.merged(now)
    }

    /// My own file as it is on disk: `None` when there is none yet.
    ///
    /// # Errors
    /// It couldn't be read, or it is there but doesn't parse as mine
    /// ([`UnreadableMine`]: a newer version's, or damaged). Never `None`
    /// then, so [`Self::update`] can't replace it with an empty file and
    /// lose this device's progress and dedup state.
    fn read_mine(&self) -> io::Result<Option<DeviceFile>> {
        let path = self.my_path()?;
        let cap = u64::try_from(devices::MAX_FILE_BYTES).unwrap_or(u64::MAX);
        let bytes = match self.location.vault().read_pinned(&path, Some(cap)) {
            Ok((bytes, _)) => bytes,
            Err(error) if error.is_not_found() => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        let unreadable = |why: String| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                UnreadableMine {
                    name: devices::file_name(&self.me),
                    why,
                },
            )
        };
        let text =
            String::from_utf8(bytes).map_err(|_| unreadable("it isn't UTF-8 text".into()))?;
        let file = devices::parse(&text)
            .map_err(|error| unreadable(error.to_string()))?
            .value;
        if file.device != self.me {
            return Err(unreadable("it names another device".into()));
        }
        Ok(Some(file))
    }

    /// Hold the local write lock for the books while `job` runs.
    fn locked<T>(&self, job: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
        let _guard = self
            .lock_file
            .as_deref()
            .map(super::local_lock::lock)
            .transpose()?;
        job()
        // The lock goes with the file handle.
    }

    /// Change my file with `change`, under the local write lock: read it
    /// fresh, apply, prune old request times, and write it atomically only
    /// when something changed. A missing file is created; one that is there
    /// but unreadable is never overwritten.
    ///
    /// # Errors
    /// The file couldn't be read or written, or it doesn't parse
    /// ([`UnreadableMine`], see [`unreadable_mine`]).
    pub fn update<T>(&self, now: i64, change: impl FnOnce(&mut DeviceFile) -> T) -> io::Result<T> {
        self.locked(|| {
            let before = self.read_mine()?;
            let mut file = before
                .clone()
                .unwrap_or_else(|| DeviceFile::new(self.me.clone(), now));
            let answer = change(&mut file);
            file.prune_requests(now);
            let unchanged = before.as_ref().is_some_and(|old| {
                DeviceFile {
                    updated: old.updated,
                    ..file.clone()
                } == *old
            });
            if !unchanged {
                file.updated = now;
                self.write(&file)?;
            }
            Ok(answer)
        })
    }

    /// Write `seed` as my file if I have none yet (the migration), under the
    /// local write lock. `seed` runs only when my file is missing, and
    /// nothing is written when it answers `None`. Answers whether it wrote.
    ///
    /// # Errors
    /// The file couldn't be read or written.
    pub fn create_if_missing(&self, seed: impl FnOnce() -> Option<DeviceFile>) -> io::Result<bool> {
        self.locked(|| {
            let path = self.my_path()?;
            if self.location.vault().stat(&path)?.is_some() {
                return Ok(false);
            }
            match seed() {
                Some(file) if file.device == self.me => {
                    self.write(&file)?;
                    Ok(true)
                }
                _ => Ok(false),
            }
        })
    }

    fn write(&self, file: &DeviceFile) -> io::Result<()> {
        let path = self.my_path()?;
        self.location
            .vault()
            .write_atomic(&path, devices::serialize(file).as_bytes())
            .map(|_| ())
            .map_err(io::Error::from)
    }

    /// Add what hledger left in the staging folder after a commit of
    /// `source` ([`DedupState`]: `.seen.<csv>` and `.latest.<csv>`, each
    /// when present) to my file. `seen` is added to mine, `latest` merges as
    /// newest. hledger keeps one of the two, and removes the other when the
    /// rules change from one kind of dedup to the other, so mine goes too.
    /// Times and claims are untouched (a run may commit several CSVs, and
    /// [`devices::DeviceFile::record_run`] closes it). Answers the lines it
    /// skipped, safe to log.
    ///
    /// # Errors
    /// My file couldn't be read or written.
    pub fn record_commit(
        &self,
        source: &str,
        state: &DedupState,
        now: i64,
    ) -> io::Result<Vec<String>> {
        let Parsed {
            value: dedup,
            warnings,
        } = dedup_from_hledger(state.seen.as_deref(), state.latest.as_deref());
        self.update(now, |file| {
            let mine = file.sources.entry(source.to_string()).or_default();
            mine.dedup.seen.extend(dedup.seen);
            mine.dedup.latest = mine.dedup.latest.max(dedup.latest);
            match (&state.seen, &state.latest) {
                (Some(_), None) => mine.dedup.latest = None,
                (None, Some(_)) => mine.dedup.seen.clear(),
                _ => {}
            }
        })?;
        Ok(warnings)
    }
}

/// What to stage as hledger's dedup state for `source` before its import:
/// every device's merged `seen` or `latest` (`merged`), as hledger's own
/// `.seen`/`.latest` text.
///
/// Never both. When the rules change from one kind of dedup to the other, the
/// device that imports next drops the old kind from its file, but another
/// device's file still has it. The one that reaches further is the one kept
/// up to date since: the import that changes over always brings a later row,
/// or one more on the newest date, and records it only in the new kind.
/// Whichever kind the rules use now, the importer goes by the one it is given.
#[must_use]
pub fn dedup_seed(merged: &Merged, source: &str) -> DedupState {
    let Some(state) = merged.sources.get(source) else {
        return DedupState::default();
    };
    let dedup = &state.dedup;
    match dedup.latest {
        Some(latest) if Some(latest) > devices::newest_seen(&dedup.seen) => DedupState {
            seen: None,
            latest: Some(devices::latest_text(latest.date, latest.count)),
        },
        _ => DedupState {
            seen: (!dedup.seen.is_empty()).then(|| devices::seen_text(&dedup.seen)),
            latest: None,
        },
    }
}

/// hledger's `.seen`/`.latest` texts, read back as dedup state.
#[must_use]
pub fn dedup_from_hledger(seen_text: Option<&str>, latest_text: Option<&str>) -> Parsed<Dedup> {
    let seen = seen_text.map(devices::parse_seen);
    let latest = latest_text.map(devices::parse_latest);
    let mut warnings = Vec::new();
    let seen = seen.map_or_else(Default::default, |parsed| {
        warnings.extend(parsed.warnings);
        parsed.value
    });
    let latest = latest.and_then(|parsed| {
        warnings.extend(parsed.warnings);
        parsed.value
    });
    Parsed {
        value: Dedup {
            seen,
            latest,
            files: Vec::new(),
        },
        warnings,
    }
}

// ===========================================================================
// Migration from sync-state.json and the old syncSourceDir dedup files
// ===========================================================================

/// What one connection's old `sync-state.json` entry said.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LegacyConnection {
    pub last_success: Option<i64>,
    /// Requests by UTC day, `YYYY-MM-DD`.
    pub requests: BTreeMap<String, u32>,
}

/// What one source's old state said: its last clean run from
/// `sync-state.json`, and hledger's import state from the two places it was
/// kept before the device files. Both are merged into the seed (rows seen in
/// either, the newer latest date).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LegacySource {
    pub last_success: Option<i64>,
    /// As `sync-state.json` kept it (`SourceState::dedup`).
    pub kept: DedupState,
    /// hledger's own `.seen.<id>.csv` and `.latest.<id>.csv`, from the books'
    /// old `<syncSourceDir>/sources/<id>/` folder (`imports/sync` when the
    /// setting is empty). Read only: they are left in the books.
    pub old_files: DedupState,
}

/// The old per-device state for one books folder, by connection and source id.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Legacy {
    pub connections: BTreeMap<String, LegacyConnection>,
    pub sources: BTreeMap<String, LegacySource>,
}

/// My first device file, seeded from `legacy` as of `now` (`offset` seconds
/// east of UTC turns a last success into the local date it fetched
/// through), or `None` when there is nothing worth writing.
#[must_use]
pub fn seed_from_legacy(
    me: &DeviceId,
    legacy: &Legacy,
    now: i64,
    offset: i32,
) -> Option<DeviceFile> {
    let local_date = |epoch: i64| SyncDate::of_epoch(epoch + i64::from(offset));
    let mut file = DeviceFile::new(me.clone(), now);
    for (id, old) in &legacy.connections {
        let mut state = ConnectionState::default();
        state.progress.last_success = old.last_success;
        state.progress.fetched_through = old.last_success.map(local_date);
        // One timestamp per request, spread over the day's first seconds:
        // only the day matters for the quota.
        state.requests = old
            .requests
            .iter()
            .filter_map(|(day, count)| Some((SyncDate::from_iso(day)?, *count)))
            .flat_map(|(day, count)| (0..i64::from(count)).map(move |n| day.days() * 86_400 + n))
            .collect();
        if state != ConnectionState::default() {
            file.connections.insert(id.clone(), state);
        }
    }
    for (id, old) in &legacy.sources {
        let parse =
            |state: &DedupState| dedup_from_hledger(state.seen.as_deref(), state.latest.as_deref());
        let Parsed {
            value: mut dedup, ..
        } = parse(&old.kept);
        let Parsed { value: files, .. } = parse(&old.old_files);
        dedup.seen.extend(files.seen);
        dedup.latest = dedup.latest.max(files.latest);
        let mut state = SourceState {
            dedup,
            ..SourceState::default()
        };
        state.progress.last_success = old.last_success;
        if state != SourceState::default() {
            file.sources.insert(id.clone(), state);
        }
    }
    file.prune_requests(now);
    (!file.connections.is_empty() || !file.sources.is_empty()).then_some(file)
}

#[cfg(test)]
#[path = "shared_tests.rs"]
pub(crate) mod tests;
