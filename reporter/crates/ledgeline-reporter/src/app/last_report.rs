//! The report viewed last in each folder, so opening that folder again (or
//! starting the app on it) reopens the report.
//!
//! App state, per machine: a small TOML file in the app's local data folder
//! ([`AppDirs::data_dir`], which is never synced or roamed), keyed by the
//! folder's path. Never in the folder and never in `ui-prefs.toml`. Like the
//! recents it is best-effort: a missing or unreadable file reads as empty
//! (and is replaced on the next write — it only ever holds report paths), and
//! a failed write is logged, never an error for the request.
//!
//! The e2e harness's in-browser session ([`prefs::IN_BROWSER_ENV`]) keeps it
//! in memory, and [`OFF_ENV`] turns it off, so a shared test server doesn't
//! reopen one test's report in the next.
//!
//! [`prefs::IN_BROWSER_ENV`]: super::prefs::IN_BROWSER_ENV

use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use ledgeline_shell::AppDirs;
use serde::{Deserialize, Serialize};

use super::APP;

/// The file in [`AppDirs::data_dir`].
pub(crate) const FILE: &str = "reporter-last-reports.toml";

/// How many folders are remembered (most recent first).
pub(crate) const MAX_FOLDERS: usize = 50;

/// Set (non-empty) to remember nothing: the e2e servers.
pub(crate) const OFF_ENV: &str = "LEDGELINE_REPORTER_NO_REOPEN";

/// One folder's last report: a `[[folder]]` table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Entry {
    #[serde(rename = "path")]
    folder: String,
    report: String,
}

/// The file: its `[[folder]]` tables, most recent first.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Stored {
    #[serde(default, rename = "folder")]
    folders: Vec<Entry>,
}

/// The first lines of the file.
const HEADER: &str = "# Ledgeline Reporter: the report viewed last in each folder, on this\n\
                      # computer, most recent first. The app rewrites this file.\n\n";

enum Store {
    File(PathBuf),
    Memory(Vec<Entry>),
    Off,
}

/// Each folder's last viewed report.
pub(crate) struct LastReports {
    store: Mutex<Store>,
}

impl LastReports {
    /// The store for this run: off with [`OFF_ENV`], in memory for the
    /// in-browser session, else the file in `dirs`' data folder (off when
    /// there is none).
    pub(crate) fn new(dirs: &AppDirs, in_browser: bool) -> Self {
        let off = std::env::var_os(OFF_ENV).is_some_and(|v| !v.is_empty());
        let store = match (&dirs.data_dir, off, in_browser) {
            (_, true, _) => Store::Off,
            (_, false, true) => Store::Memory(Vec::new()),
            (Some(dir), false, false) => Store::File(dir.join(FILE)),
            (None, false, false) => Store::Off,
        };
        Self::with(store)
    }

    /// A store kept in `file`.
    #[cfg(test)]
    pub(crate) fn in_file(file: PathBuf) -> Self {
        Self::with(Store::File(file))
    }

    fn with(store: Store) -> Self {
        Self {
            store: Mutex::new(store),
        }
    }

    /// The report viewed last in `folder`, if one was.
    pub(crate) fn get(&self, folder: &Path) -> Option<String> {
        let key = key(folder);
        let store = self.store.lock().unwrap_or_else(PoisonError::into_inner);
        let entries = match &*store {
            Store::File(file) => read(file),
            Store::Memory(entries) => entries.clone(),
            Store::Off => Vec::new(),
        };
        entries
            .into_iter()
            .find(|e| e.folder == key)
            .map(|e| e.report)
    }

    /// `report` is the one viewed last in `folder`.
    pub(crate) fn set(&self, folder: &Path, report: &str) {
        let entry = Entry {
            folder: key(folder),
            report: report.to_string(),
        };
        let mut store = self.store.lock().unwrap_or_else(PoisonError::into_inner);
        match &mut *store {
            Store::File(file) => {
                let entries = updated(read(file), entry);
                if let Err(error) = write(file, &entries) {
                    eprintln!(
                        "{}: the last report wasn't remembered ({}): {error}",
                        APP.log_prefix,
                        file.display()
                    );
                }
            }
            Store::Memory(entries) => *entries = updated(std::mem::take(entries), entry),
            Store::Off => {}
        }
    }
}

/// The key for `folder`: its path as text.
fn key(folder: &Path) -> String {
    folder.to_string_lossy().into_owned()
}

/// `entry` first, the folder's older entry dropped, capped.
fn updated(entries: Vec<Entry>, entry: Entry) -> Vec<Entry> {
    std::iter::once(entry.clone())
        .chain(entries.into_iter().filter(|e| e.folder != entry.folder))
        .take(MAX_FOLDERS)
        .collect()
}

fn read(file: &Path) -> Vec<Entry> {
    std::fs::read_to_string(file)
        .ok()
        .and_then(|text| toml::from_str::<Stored>(&text).ok())
        .map(|stored| stored.folders)
        .unwrap_or_default()
}

fn write(file: &Path, entries: &[Entry]) -> std::io::Result<()> {
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let body = toml::to_string(&Stored {
        folders: entries.to_vec(),
    })
    .map_err(std::io::Error::other)?;
    ledgeline_core::edit::atomic_write(file, format!("{HEADER}{body}").as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remembers_per_folder_across_instances() {
        let dir = tempfile::tempdir().expect("tempdir");
        let file = dir.path().join("state").join(FILE);
        let first = LastReports::in_file(file.clone());
        assert_eq!(first.get(Path::new("/books")), None);
        first.set(Path::new("/books"), "reports/a.md");
        first.set(Path::new("/other"), "b.md");
        first.set(Path::new("/books"), "reports/c.md");
        let again = LastReports::in_file(file);
        assert_eq!(
            again.get(Path::new("/books")).as_deref(),
            Some("reports/c.md")
        );
        assert_eq!(again.get(Path::new("/other")).as_deref(), Some("b.md"));
        let text = std::fs::read_to_string(dir.path().join("state").join(FILE)).expect("read");
        assert!(
            text.contains("[[folder]]\npath = \"/books\"\nreport = \"reports/c.md\"\n"),
            "{text}"
        );
    }

    #[test]
    fn an_unreadable_file_reads_as_empty_and_is_replaced() {
        let dir = tempfile::tempdir().expect("tempdir");
        let file = dir.path().join(FILE);
        std::fs::write(&file, "not = [toml").expect("write");
        let store = LastReports::in_file(file);
        assert_eq!(store.get(Path::new("/books")), None);
        store.set(Path::new("/books"), "a.md");
        assert_eq!(store.get(Path::new("/books")).as_deref(), Some("a.md"));
    }

    #[test]
    fn keeps_the_most_recent_folders() {
        let entries = (0..MAX_FOLDERS + 5).fold(Vec::new(), |entries, i| {
            updated(
                entries,
                Entry {
                    folder: format!("/f{i}"),
                    report: "a.md".to_string(),
                },
            )
        });
        assert_eq!(entries.len(), MAX_FOLDERS);
        assert_eq!(entries[0].folder, format!("/f{}", MAX_FOLDERS + 4));
    }

    #[test]
    fn memory_and_off() {
        let memory = LastReports::with(Store::Memory(Vec::new()));
        memory.set(Path::new("/books"), "a.md");
        assert_eq!(memory.get(Path::new("/books")).as_deref(), Some("a.md"));
        let off = LastReports::with(Store::Off);
        off.set(Path::new("/books"), "a.md");
        assert_eq!(off.get(Path::new("/books")), None);
    }
}
