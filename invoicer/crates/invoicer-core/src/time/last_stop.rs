//! Where each person's timer last stopped, per set of books: what
//! *start where the last entry ended* (snap, `_`) and the resume hint go
//! by, since a timedot file records no end times.
//!
//! App state, per machine: a small TOML file ([`FILE`]) in the app's local
//! data folder (`AppDirs::data_dir`, never synced or roamed), keyed by the
//! books (their main journal's key, [`super::TimeBooks::ledger_id`]) and the
//! person. The Invoicer, its command line and Ledgeline Timer read and write
//! the same file, so a timer stopped in any of them is where the others snap
//! to. Never in the books folder and never in `ui-prefs.toml`.
//!
//! Like Reporter's last report it is best effort: a missing or unreadable
//! file reads as empty (and is replaced on the next write: it only ever
//! holds stop times), and a failed write is the caller's to log, never a
//! reason to fail the tracker write it follows. Writes are atomic (a temp
//! file renamed over), under an advisory lock on a sidecar file so two
//! processes stopping timers at once don't drop each other's entry. A host
//! with no data folder keeps the stops in memory for the process.
//!
//! The same folder holds the tracker's write lock ([`WRITE_LOCK`],
//! [`LastStops::exclusive`]): a tracker write in one app waits for one in
//! another on this machine, so neither saves over the other in the moment
//! between a file's revision check and its rename.
//!
//! The one place `invoicer_core` writes outside a [`Vault`]: this is the
//! app's own state, not the books.
//!
//! [`Vault`]: ledgeline_core::vault::Vault

use super::parse_moment;
use super::track::timestamp;
use ledgeline_core::time::timeclock::Moment;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

/// The file in the app's data folder.
pub const FILE: &str = "invoicer-last-stops.toml";

/// The tracker's write lock, beside [`FILE`].
pub const WRITE_LOCK: &str = "invoicer-tracker.lock";

/// How many stops are kept (most recent first): one per books and person.
pub const MAX_STOPS: usize = 100;

/// The first lines of the file.
const HEADER: &str = "# Ledgeline Invoicer: where each person's timer last stopped, per set of\n\
                      # books, on this computer, most recent first. The Invoicer, its command\n\
                      # line and Ledgeline Timer rewrite this file.\n\n";

/// A timer's last stop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LastStop {
    /// When it stopped.
    pub at: Moment,
    /// The account it was timing.
    pub account: String,
}

/// One stop: a `[[stop]]` table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Entry {
    books: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    person: Option<String>,
    account: String,
    at: String,
}

impl Entry {
    fn is_for(&self, books: &str, person: Option<&str>) -> bool {
        self.books == books && self.person.as_deref() == person
    }
}

/// The file: its `[[stop]]` tables, most recent first.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Stored {
    #[serde(default, rename = "stop")]
    stops: Vec<Entry>,
}

#[derive(Debug)]
enum Store {
    File(PathBuf),
    Memory(Mutex<Vec<Entry>>),
}

/// Each person's last stop, per set of books. See the [module docs](self).
#[derive(Debug)]
pub struct LastStops {
    store: Store,
    /// This process's half of [`Self::exclusive`].
    writing: Mutex<()>,
}

impl LastStops {
    /// [`FILE`] in `data_dir` (the app's local data folder), or memory for a
    /// host with none.
    #[must_use]
    pub fn in_dir(data_dir: Option<&Path>) -> Self {
        match data_dir {
            Some(dir) => Self::in_file(dir.join(FILE)),
            None => Self::in_memory(),
        }
    }

    /// The stops kept in `file`.
    #[must_use]
    pub fn in_file(file: PathBuf) -> Self {
        Self {
            store: Store::File(file),
            writing: Mutex::default(),
        }
    }

    /// The stops kept for this process only (the e2e harness's in-browser
    /// session, or a host with no data folder).
    #[must_use]
    pub fn in_memory() -> Self {
        Self {
            store: Store::Memory(Mutex::default()),
            writing: Mutex::default(),
        }
    }

    /// The file, when the stops are kept in one.
    #[must_use]
    pub fn file(&self) -> Option<&Path> {
        match &self.store {
            Store::File(file) => Some(file),
            Store::Memory(_) => None,
        }
    }

    /// Run `f` (a tracker write) holding the tracker's write lock: this
    /// process's, and the machine's ([`WRITE_LOCK`] beside the file) so the
    /// Invoicer, its command line and Ledgeline Timer write one at a time.
    /// Without a lock file (memory, or a folder that can't hold one) only
    /// this process waits; the write's revision check still guards the rest.
    pub fn exclusive<T>(&self, f: impl FnOnce() -> T) -> T {
        let _process = self.writing.lock().unwrap_or_else(PoisonError::into_inner);
        let _machine = self.file().and_then(|file| {
            let dir = file.parent()?;
            std::fs::create_dir_all(dir).ok()?;
            lock(&dir.join(WRITE_LOCK))
        });
        f()
    }

    /// Where `person`'s timer (`None`: time with no person) last stopped in
    /// the books keyed `books`, if anywhere known.
    #[must_use]
    pub fn get(&self, books: &str, person: Option<&str>) -> Option<LastStop> {
        let entries = match &self.store {
            Store::File(file) => read(file),
            Store::Memory(entries) => entries
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone(),
        };
        entries
            .into_iter()
            .find(|entry| entry.is_for(books, person))
            .and_then(|entry| {
                Some(LastStop {
                    at: parse_moment(&entry.at)?,
                    account: entry.account,
                })
            })
    }

    /// `person`'s timer stopped as `stop` says in the books keyed `books`.
    ///
    /// # Errors
    /// Why the file couldn't be written, in words naming it: for the caller
    /// to log (the tracker write it follows is done).
    pub fn record(&self, books: &str, person: Option<&str>, stop: &LastStop) -> Result<(), String> {
        let entry = Entry {
            books: books.to_string(),
            person: person.map(str::to_string),
            account: stop.account.clone(),
            at: timestamp(&stop.at),
        };
        match &self.store {
            Store::File(file) => record_in(file, entry).map_err(|error| {
                format!("the last stop wasn't kept in {}: {error}", file.display())
            }),
            Store::Memory(entries) => {
                let mut entries = entries.lock().unwrap_or_else(PoisonError::into_inner);
                *entries = updated(std::mem::take(&mut *entries), entry);
                Ok(())
            }
        }
    }
}

/// `entry` first, the same books' and person's older entry dropped, capped.
fn updated(entries: Vec<Entry>, entry: Entry) -> Vec<Entry> {
    let (books, person) = (entry.books.clone(), entry.person.clone());
    std::iter::once(entry)
        .chain(
            entries
                .into_iter()
                .filter(|e| !e.is_for(&books, person.as_deref())),
        )
        .take(MAX_STOPS)
        .collect()
}

fn read(file: &Path) -> Vec<Entry> {
    std::fs::read_to_string(file)
        .ok()
        .and_then(|text| toml::from_str::<Stored>(&text).ok())
        .map(|stored| stored.stops)
        .unwrap_or_default()
}

/// Read, update and write `file` under the sidecar lock.
fn record_in(file: &Path, entry: Entry) -> std::io::Result<()> {
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut sidecar = file.as_os_str().to_owned();
    sidecar.push(".lock");
    let _lock = lock(Path::new(&sidecar));
    let entries = updated(read(file), entry);
    let body = toml::to_string(&Stored { stops: entries }).map_err(std::io::Error::other)?;
    ledgeline_core::edit::atomic_write(file, format!("{HEADER}{body}").as_bytes())
}

/// An exclusive advisory lock on the file at `path`, held until dropped;
/// none where the platform or the folder can't give one (the write still
/// goes ahead: it is atomic either way, and only a simultaneous write in
/// another process could be lost).
fn lock(path: &Path) -> Option<std::fs::File> {
    let handle = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)
        .ok()?;
    handle.lock().ok()?;
    Some(handle)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stop(at: &str, account: &str) -> LastStop {
        LastStop {
            at: parse_moment(at).expect("moment"),
            account: account.to_string(),
        }
    }

    #[test]
    fn kept_per_books_and_person_across_instances() {
        let dir = tempfile::tempdir().expect("tempdir");
        let first = LastStops::in_dir(Some(&dir.path().join("data")));
        assert_eq!(first.get("/a/books.journal", Some("pat")), None);
        first
            .record(
                "/a/books.journal",
                Some("pat"),
                &stop("2026-11-26T10:00:00", "internal:admin"),
            )
            .expect("records");
        first
            .record(
                "/a/books.journal",
                None,
                &stop("2026-11-26T11:00:00", "internal:sales"),
            )
            .expect("records");
        first
            .record(
                "/b/books.journal",
                Some("pat"),
                &stop("2026-11-26T12:00:00", "clients:acme:advisory"),
            )
            .expect("records");
        first
            .record(
                "/a/books.journal",
                Some("pat"),
                &stop("2026-11-26T13:00:00", "clients:acme:tax-return"),
            )
            .expect("records");
        let again = LastStops::in_dir(Some(&dir.path().join("data")));
        assert_eq!(
            again.get("/a/books.journal", Some("pat")),
            Some(stop("2026-11-26T13:00:00", "clients:acme:tax-return"))
        );
        assert_eq!(
            again.get("/a/books.journal", None),
            Some(stop("2026-11-26T11:00:00", "internal:sales"))
        );
        assert_eq!(
            again.get("/b/books.journal", Some("pat")),
            Some(stop("2026-11-26T12:00:00", "clients:acme:advisory"))
        );
        assert_eq!(again.get("/b/books.journal", Some("sam")), None);
        let text = std::fs::read_to_string(dir.path().join("data").join(FILE)).expect("reads");
        assert!(text.starts_with("# Ledgeline Invoicer"), "{text}");
        assert!(
            text.contains(
                "[[stop]]\nbooks = \"/a/books.journal\"\nperson = \"pat\"\naccount = \
                 \"clients:acme:tax-return\"\nat = \"2026-11-26T13:00:00\"\n"
            ),
            "{text}"
        );
        assert_eq!(text.matches("[[stop]]").count(), 3, "{text}");
    }

    #[test]
    fn an_unreadable_file_reads_as_empty_and_is_replaced() {
        let dir = tempfile::tempdir().expect("tempdir");
        let file = dir.path().join(FILE);
        std::fs::write(&file, "not = [toml").expect("write");
        let stops = LastStops::in_file(file);
        assert_eq!(stops.get("/a", None), None);
        stops
            .record("/a", None, &stop("2026-11-26T10:00:00", "internal:admin"))
            .expect("records");
        assert_eq!(
            stops.get("/a", None),
            Some(stop("2026-11-26T10:00:00", "internal:admin"))
        );
    }

    #[test]
    fn keeps_the_most_recent_stops() {
        let entries = (0..MAX_STOPS + 5).fold(Vec::new(), |entries, i| {
            updated(
                entries,
                Entry {
                    books: format!("/b{i}"),
                    person: None,
                    account: "a".to_string(),
                    at: "2026-11-26T10:00:00".to_string(),
                },
            )
        });
        assert_eq!(entries.len(), MAX_STOPS);
        assert_eq!(entries[0].books, format!("/b{}", MAX_STOPS + 4));
    }

    #[test]
    fn memory_keeps_them_for_the_process() {
        let stops = LastStops::in_memory();
        assert_eq!(stops.file(), None);
        stops
            .record("/a", Some("pat"), &stop("2026-11-26T10:00:00", "x"))
            .expect("records");
        assert_eq!(
            stops.get("/a", Some("pat")).map(|s| s.account),
            Some("x".to_string())
        );
        assert_eq!(stops.get("/a", None), None);
    }

    #[test]
    fn two_writers_at_once_keep_both_entries() {
        let dir = tempfile::tempdir().expect("tempdir");
        let file = dir.path().join(FILE);
        std::thread::scope(|scope| {
            for writer in 0..8 {
                let file = file.clone();
                scope.spawn(move || {
                    let stops = LastStops::in_file(file);
                    for round in 0..5 {
                        stops
                            .record(
                                &format!("/books{writer}"),
                                None,
                                &stop(&format!("2026-11-26T10:0{round}:00"), "a"),
                            )
                            .expect("records");
                    }
                });
            }
        });
        let stops = LastStops::in_file(file);
        for writer in 0..8 {
            assert_eq!(
                stops.get(&format!("/books{writer}"), None).map(|s| s.at),
                Some(Moment::new("2026-11-26", 10 * 3600 + 4 * 60)),
                "writer {writer}"
            );
        }
    }
}
