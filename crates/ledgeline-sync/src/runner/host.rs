//! [`SyncHost`]: what the sync runner needs from the app it runs in.
//!
//! The runner reads the books, writes CSVs and rules files beside them and
//! imports through the host's import pipeline, and none of that may depend on
//! one particular app. Ledgeline's server implements this trait for its
//! `AppState`; Reporter implements it for its own state. Everything else (the
//! SimpleFIN client, the keychain, `sync-state.json`, the planner and the
//! runner) lives in this crate.
//!
//! The trait is used as a generic bound (`H: SyncHost`), never as a trait
//! object: the editor guard is an associated type, and the blocking hook and
//! the `ledgeline.toml` writer take closures.

use std::future::Future;
use std::ops::DerefMut;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;

use ledgeline_core::hledger::Hledger;
use ledgeline_core::location::JournalLocation;
use ledgeline_core::{EditError, Journal, JournalEditor};

use super::SyncSession;
use super::import::{HeadlessImport, HeadlessPreview};
use super::wire::WireProblem;

/// What an app gives the sync runner. See the module docs.
///
/// Every method but [`SyncHost::blocking`] may block (file reads, the
/// editor's lock, hledger), so the runner only calls them from
/// [`SyncHost::blocking`] or from code already on a blocking thread, except
/// the cheap ones (`session`, `books`, `editing_enabled`, the two write
/// locks).
pub trait SyncHost: Clone + Send + Sync + 'static {
    /// The journal editor, locked: what [`SyncHost::lock_editor`] answers.
    /// `None` inside when no editor is bound (the books are read-only).
    type Editor<'a>: DerefMut<Target = Option<JournalEditor>>
    where
        Self: 'a;

    /// A private, empty folder for one hledger run, removed when dropped.
    type Scratch: AsRef<Path>;

    /// Bank sync's per-host session: the provider, the secret stores, the
    /// scheduler's memory, and the run's locks.
    fn session(&self) -> &SyncSession;

    /// The open books, read once: the journal as served, as written, and
    /// where it lives.
    fn books(&self) -> Books;

    /// Whether this host may write the books at all.
    fn editing_enabled(&self) -> bool;

    /// The app's cache folder (`sync-state.json`, the fetcher's cache), if
    /// it has one.
    fn cache_dir(&self) -> Option<PathBuf>;

    /// The local data dir every Ledgeline app on this device shares
    /// (`dirs::data_local_dir()/ledgeline`, `$LEDGELINE_DATA_DIR`, or the
    /// Windows portable zip's `data` folder), where the sync device id is
    /// kept. `None` turns the shared device files off: sync then runs on this
    /// device's own memory alone.
    fn data_dir(&self) -> Option<PathBuf>;

    /// A resolved hledger.
    ///
    /// # Errors
    /// None is usable here; the sentence says why and what to do.
    fn hledger(&self) -> Result<Hledger, SyncError>;

    /// A fresh [`SyncHost::Scratch`] folder.
    ///
    /// # Errors
    /// The folder could not be made.
    fn scratch(&self) -> std::io::Result<Self::Scratch>;

    /// Held around an import's stage, dry run and commit: the same lock the
    /// host's own import screen takes.
    fn import_writes(&self) -> &tokio::sync::Mutex<()>;

    /// Held around rules-file writes: the same lock the host's rules editor
    /// takes.
    fn rules_writes(&self) -> &tokio::sync::Mutex<()>;

    /// The effective sync settings for the open books.
    fn sync_settings(&self) -> SyncSettings;

    /// One of this device's per-ledger sync lists.
    fn sync_list(&self, list: SyncList) -> Vec<String>;

    /// The open books' `ledgeline.toml`, or `None` when there is none.
    ///
    /// # Errors
    /// The file exists but can't be read safely.
    fn ledger_text(&self) -> Result<Option<String>, SyncError>;

    /// Rewrite the open books' `ledgeline.toml` with `edit`, creating it
    /// under bank sync's header when missing.
    ///
    /// # Errors
    /// `edit`'s refusal, or the file's own errors.
    fn edit_ledger_text(
        &self,
        edit: impl Fn(&str) -> Result<String, SyncError>,
    ) -> Result<(), SyncError>;

    /// Lock the journal editor, recovering one a panic left half-edited.
    ///
    /// # Errors
    /// The editor was poisoned and could not be re-read.
    fn lock_editor(&self) -> Result<Self::Editor<'_>, SyncError>;

    /// The bound editor in `slot`.
    ///
    /// # Errors
    /// No editor is bound, in the host's own words.
    fn bound<'e>(
        &self,
        slot: &'e mut Option<JournalEditor>,
    ) -> Result<&'e mut JournalEditor, SyncError>;

    /// Save the editor in `slot` and publish its journal; on a failed save,
    /// re-read it from disk first.
    ///
    /// # Errors
    /// The save failed (or nothing is bound).
    fn save_and_publish(&self, slot: &mut Option<JournalEditor>) -> Result<(), SyncError>;

    /// Throw away any unsaved edit in `slot` by re-opening it from disk, and
    /// publish what it read.
    ///
    /// # Errors
    /// The file could not be re-read; the editor is unbound.
    fn resync_from_disk(&self, slot: &mut Option<JournalEditor>) -> Result<(), SyncError>;

    /// Re-read the books from disk after files changed under the editor;
    /// `None` when no editor is bound.
    fn reopen_editor(&self) -> Option<Result<(), EditError>>;

    /// `text` with the open journal's own absolute paths rewritten (files to
    /// their names, the folder away), as every message to a client is.
    fn redact_journal_paths(&self, text: &str) -> String;

    /// `text` with the folder `dir` rewritten away (`dir/x` → `x`).
    fn redact_dir(&self, text: &str, dir: &Path) -> String;

    /// Stage `csv` (a header-plus-rows CSV the runner wrote) for a headless
    /// import, under the display name `name`. Answers the stage id.
    ///
    /// # Errors
    /// The stage could not be written.
    fn stage_csv(&self, name: &str, csv: &str) -> Result<String, SyncError>;

    /// Stage a statement file exactly as the host's drop zone stages an
    /// upload: detected and converted, its first statement chosen. Answers
    /// the stage id.
    ///
    /// # Errors
    /// The file isn't a statement the host can read.
    fn stage_upload(&self, name: &str, bytes: &[u8]) -> Result<String, SyncError>;

    /// The host's import dry run for a staged import.
    ///
    /// # Errors
    /// The import's own refusal.
    fn dry_run(&self, import: &HeadlessImport) -> Result<HeadlessPreview, SyncError>;

    /// The host's import commit for a staged import: how many transactions
    /// it appended. The caller holds [`SyncHost::import_writes`].
    ///
    /// # Errors
    /// The import's own refusal; [`SyncError::Conflict`] when the books
    /// changed under it.
    fn commit(&self, import: &HeadlessImport) -> Result<usize, SyncError>;

    /// Run `job` on a blocking thread. The default spawns it on tokio's
    /// blocking pool; a host with its own scheduling for blocking work
    /// overrides it.
    ///
    /// A boxed future rather than `impl Future`: the job is a closure whose
    /// type names the calling function's lifetimes, and an opaque future
    /// over it trips rustc's higher-ranked `Send` check in every async
    /// caller a web framework needs to be `Send`.
    fn blocking<T, F>(&self, job: F) -> Blocking<T>
    where
        T: Send + 'static,
        F: FnOnce() -> Result<T, SyncError> + Send + 'static,
    {
        Box::pin(async move {
            tokio::task::spawn_blocking(job)
                .await
                .unwrap_or_else(|error| {
                    Err(SyncError::Internal(format!(
                        "the sync task failed: {error}"
                    )))
                })
        })
    }
}

/// What [`SyncHost::blocking`] answers.
pub type Blocking<T> = Pin<Box<dyn Future<Output = Result<T, SyncError>> + Send>>;

/// The open books as one read: the journal as served (auto postings applied:
/// balances), as written (ids, the transactions files hold), and its storage.
#[derive(Clone)]
pub struct Books {
    pub journal: Arc<Journal>,
    pub raw: Arc<Journal>,
    pub location: Option<Arc<JournalLocation>>,
}

impl Books {
    /// Where the books live, or `None` with no journal file open.
    #[must_use]
    pub fn storage(&self) -> Option<Arc<JournalLocation>> {
        self.location.clone()
    }
}

/// The sync settings in force for the open books.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncSettings {
    pub auto_sync: bool,
    /// Clamped to `3..=24` by the spec.
    pub every_hours: u32,
    /// `syncSourceDir`, "Keep fetched files in (optional)": a books folder
    /// each fetched CSV is also copied to, or `""` for none (the default).
    /// Checked by [`ledgeline_core::ui_prefs::check_rel_dir`]; still resolved
    /// inside the journal's folder before use.
    pub source_dir: String,
    /// `0` = keep forever.
    pub keep_days: u32,
    /// `manualRemindDays`: a manual account's row turns amber after this
    /// many days with no new transaction.
    pub remind_days: u32,
}

impl SyncSettings {
    /// The keep folder, when one is set.
    #[must_use]
    pub fn keep_dir(&self) -> Option<&str> {
        let dir = self.source_dir.trim_matches('/');
        (!dir.is_empty()).then_some(dir)
    }

    /// Where the import hand-off writes the CSVs it imports, books-relative:
    /// the keep folder, else [`super::api::LEGACY_IMPORT_DIR`] (the old
    /// default), until the import stages in the cache instead.
    #[must_use]
    pub fn import_dir(&self) -> &str {
        self.keep_dir().unwrap_or(super::api::LEGACY_IMPORT_DIR)
    }
}

/// This device's per-ledger lists the runner reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncList {
    /// `syncDismissed`: notices this device was told are expected here.
    Dismissed,
    /// `syncApproved`: fetcher recipes this device allowed to run.
    Approved,
}

/// A failed sync operation: the class of failure plus the sentence the user
/// reads. The classes are Ledgeline's server's own, one for one, so a host
/// maps them straight onto its responses; `Display` is the sentence.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SyncError {
    /// The request asked something that can't be answered. (`400`)
    #[error("{0}")]
    BadRequest(String),
    /// What it names doesn't exist. (`404`)
    #[error("{0}")]
    NotFound(String),
    /// The books changed under it: re-read and retry. (`409`)
    #[error("{0}")]
    Conflict(String),
    /// Writing (or a tool it needs) isn't available here. (`501`)
    #[error("{0}")]
    EditingDisabled(String),
    /// Not now: shutting down, or a tool is missing. (`503`)
    #[error("{0}")]
    Unavailable(String),
    /// A file it needs isn't downloaded to this device yet. (`503`, retry)
    #[error("{0}")]
    NotDownloaded(String),
    /// Something that can't fail for realistic data did. (`500`)
    #[error("{0}")]
    Internal(String),
}

/// A failure the wizard shows: an ordinary [`SyncError`], or a problem with
/// its fix (`422 {problem}` from Ledgeline's server).
#[derive(Debug)]
pub enum SyncReply {
    App(SyncError),
    Problem(Box<WireProblem>),
}

impl From<SyncError> for SyncReply {
    fn from(error: SyncError) -> Self {
        Self::App(error)
    }
}

impl From<WireProblem> for SyncReply {
    fn from(problem: WireProblem) -> Self {
        Self::Problem(Box::new(problem))
    }
}
