//! [`SyncHost`]: what the sync runner needs from the app it runs in.
//!
//! The runner reads the books, writes CSVs and rules files beside them and
//! imports through the core import pipeline (`ledgeline_core::import`), and
//! none of that may depend on one particular app. Ledgeline's server
//! implements this trait for its `AppState`; Reporter implements it for its
//! own state. Everything else (the SimpleFIN client, the keychain,
//! `sync-state.json`, the planner and the runner) lives in this crate.
//!
//! A `SyncHost` is an [`ImportHost`]: the books, hledger, the editor's lock,
//! save and publish, and the rest of what the import needs come from there,
//! so the runner and the host's own import screen share them.
//!
//! The trait is used as a generic bound (`H: SyncHost`), never as a trait
//! object: the scratch folder is an associated type, and the blocking hook and
//! the `ledgeline.toml` writer take closures.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;

use ledgeline_core::JournalEditor;
use ledgeline_core::import::ImportHost;

use super::SyncSession;
use super::wire::WireProblem;

/// What an app gives the sync runner. See the module docs.
///
/// Every method but [`SyncHost::blocking`] may block (file reads, the
/// editor's lock, hledger), so the runner only calls them, and the
/// [`ImportHost`] methods, from [`SyncHost::blocking`] or from code already on
/// a blocking thread, except the cheap ones (`session`, `books`,
/// `editing_enabled`, the two write locks).
pub trait SyncHost: ImportHost + Clone + Send + Sync + 'static {
    /// A private, empty folder for one hledger run, removed when dropped.
    type Scratch: AsRef<Path>;

    /// Bank sync's per-host session: the provider, the secret stores, the
    /// scheduler's memory, and the run's locks.
    fn session(&self) -> &SyncSession;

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

    /// The bound editor in `slot`.
    ///
    /// # Errors
    /// No editor is bound, in the host's own words.
    fn bound<'e>(
        &self,
        slot: &'e mut Option<JournalEditor>,
    ) -> Result<&'e mut JournalEditor, SyncError>;

    /// `text` with the open journal's own absolute paths rewritten (files to
    /// their names, the folder away), as every message to a client is.
    fn redact_journal_paths(&self, text: &str) -> String;

    /// `text` with the folder `dir` rewritten away (`dir/x` → `x`).
    fn redact_dir(&self, text: &str, dir: &Path) -> String;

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

/// The open books as one read: the import pipeline's own
/// ([`ledgeline_core::import::Books`]).
pub use ledgeline_core::import::Books;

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
    /// The settings in `prefs`, the effective UI preferences of the open
    /// books as `ledgeline_core::ui_prefs::current` answers them under
    /// Ledgeline's schema (`autoSync`, `autoSyncEveryHours`,
    /// `syncSourceDir`, `syncKeepSourceDays`, `manualRemindDays`): every app
    /// that syncs reads them through this one function.
    #[must_use]
    pub fn from_prefs(prefs: &serde_json::Value) -> Self {
        let whole = |key: &str, default: u32| {
            prefs
                .get(key)
                .and_then(serde_json::Value::as_u64)
                .and_then(|n| u32::try_from(n).ok())
                .unwrap_or(default)
        };
        Self {
            auto_sync: prefs
                .get("autoSync")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false),
            every_hours: whole("autoSyncEveryHours", 6),
            source_dir: prefs
                .get("syncSourceDir")
                .and_then(serde_json::Value::as_str)
                .unwrap_or(ledgeline_core::ui_prefs::ledgeline::DEFAULT_SYNC_SOURCE_DIR)
                .to_string(),
            keep_days: whole("syncKeepSourceDays", 0),
            remind_days: whole("manualRemindDays", 35),
        }
    }

    /// The keep folder, when one is set.
    #[must_use]
    pub fn keep_dir(&self) -> Option<&str> {
        let dir = self.source_dir.trim_matches('/');
        (!dir.is_empty()).then_some(dir)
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

impl SyncList {
    /// Its preference key.
    #[must_use]
    pub fn key(self) -> &'static str {
        match self {
            Self::Dismissed => ledgeline_core::ui_prefs::ledgeline::SYNC_DISMISSED,
            Self::Approved => ledgeline_core::ui_prefs::ledgeline::SYNC_APPROVED,
        }
    }

    /// Its entries in `prefs` (as [`SyncSettings::from_prefs`] reads them).
    #[must_use]
    pub fn read(self, prefs: &serde_json::Value) -> Vec<String> {
        prefs
            .get(self.key())
            .and_then(serde_json::Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(serde_json::Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default()
    }
}

/// A failed sync operation: the class of failure plus the sentence the user
/// reads. It is the import pipeline's own error
/// ([`ledgeline_core::import::ImportError`]), so an import step's refusal
/// reaches the runner unchanged, and a host maps the classes straight onto
/// its responses; `Display` is the sentence.
pub use ledgeline_core::import::ImportError as SyncError;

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

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn settings_default_when_unset() {
        let settings = SyncSettings::from_prefs(&json!({}));
        assert_eq!(
            settings,
            SyncSettings {
                auto_sync: false,
                every_hours: 6,
                source_dir: String::new(),
                keep_days: 0,
                remind_days: 35,
            }
        );
    }

    #[test]
    fn settings_and_lists_read_the_wire_keys() {
        let prefs = json!({
            "autoSync": true,
            "autoSyncEveryHours": 12,
            "syncSourceDir": "bank/",
            "syncKeepSourceDays": 30,
            "manualRemindDays": 10,
            "syncApproved": ["a", 3, "b"],
        });
        let settings = SyncSettings::from_prefs(&prefs);
        assert!(settings.auto_sync);
        assert_eq!(settings.every_hours, 12);
        assert_eq!(settings.keep_dir(), Some("bank"));
        assert_eq!((settings.keep_days, settings.remind_days), (30, 10));
        assert_eq!(SyncList::Approved.read(&prefs), ["a", "b"]);
        assert!(SyncList::Dismissed.read(&prefs).is_empty());
    }
}
