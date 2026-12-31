//! One synced journal of the open folder as the sync runner's host
//! ([`ImportHost`] and [`SyncHost`]), modelled on Ledgeline's
//! (`crates/ledgeline-server/src/sync/host.rs` and `import_host.rs`):
//!
//! - **Settings** are read exactly as Ledgeline reads them: Ledgeline's schema
//!   over the global `ui-prefs.toml` and the `ledgeline.toml` beside the
//!   journal, the per-device lists keyed by the journal's path, so
//!   `autoSync`, `syncDismissed` and `syncApproved` are the very values
//!   Ledgeline uses for these books.
//! - **Folders** are Ledgeline's ([`AppDirs`], [`BookDirs`]): the device id, the
//!   device files' local lock, the heartbeat and the fetched-CSV cache are
//!   shared with it.
//! - **Writes** go through this host's own [`JournalEditor`] over the journal,
//!   re-read whenever a file changed on disk, and are published the way
//!   Track's entries are ([`OpenFolder::announce_written`]): the pre-flights
//!   are forgotten and the open report hears `changed` at once. The watcher's
//!   own event follows; the assistant's editor re-reads the changed file.
//! - **No setup here.** `ledgeline.toml` is never written (the link wizard is
//!   Ledgeline's), and there is no spreadsheet reader: a watched spreadsheet
//!   is left for Ledgeline ("spreadsheets import in Ledgeline").

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

use ledgeline_core::hledger::Hledger;
use ledgeline_core::hledger_conf::UserConfDirs;
use ledgeline_core::import::engine::{self, EnginePreference, ImpliedCosts};
use ledgeline_core::import::stage::{Scratch, StageArea};
use ledgeline_core::import::{Books, EditorGuard, ImportError, ImportHost};
use ledgeline_core::location::JournalLocation;
use ledgeline_core::model::Journal;
use ledgeline_core::ui_prefs::{self as prefs, LedgerSlot, UiPrefsError};
use ledgeline_core::vault::VaultPath;
use ledgeline_core::{EditError, JournalEditor};
use ledgeline_shell::AppDirs;
use ledgeline_shell::locked_books::BookDirs;
use ledgeline_sync::runner::{SyncError, SyncHost, SyncList, SyncSession, SyncSettings};
use reporter_core::redact::Redactor;

use super::Common;
use crate::app::Shared;
use crate::app::folder::{OpenFolder, Wrote};

/// What Reporter answers the link wizard's writes with: it has no wizard,
/// and no setting of sync's but the one toggle.
pub(crate) const SET_UP_IN_LEDGELINE: &str =
    "bank sync and imports are set up in Ledgeline; Reporter only runs them";

/// One synced journal, as the runner's host. Cheap to clone.
#[derive(Clone)]
pub(crate) struct BooksHost(Arc<Inner>);

struct Inner {
    /// The app, for its settings session (weak: the app keeps the hosts).
    app: Weak<Shared>,
    app_dirs: AppDirs,
    folder: Arc<OpenFolder>,
    location: Arc<JournalLocation>,
    session: SyncSession,
    common: Arc<Common>,
    editor: Mutex<Option<JournalEditor>>,
    served: Mutex<Option<Served>>,
}

/// The journal as served: as written, and with auto postings applied.
#[derive(Clone)]
struct Served {
    raw: Arc<Journal>,
    journal: Arc<Journal>,
}

impl BooksHost {
    pub(super) fn new(
        app: Weak<Shared>,
        app_dirs: AppDirs,
        folder: Arc<OpenFolder>,
        location: Arc<JournalLocation>,
        session: SyncSession,
        common: Arc<Common>,
    ) -> Self {
        Self(Arc::new(Inner {
            app,
            app_dirs,
            folder,
            location,
            session,
            common,
            editor: Mutex::new(None),
            served: Mutex::new(None),
        }))
    }

    /// Where what sync writes about these books goes. `None` once the app has
    /// another folder open, or none: a run that is still going then has no
    /// place to write, least of all beside what it says of other books.
    fn book_dirs(&self) -> Option<BookDirs> {
        let app = self.0.app.upgrade()?;
        let open = app.folder.load_full()?;
        Arc::ptr_eq(&open, &self.0.folder).then(|| app.book_dirs())
    }

    /// The journal, inside the open folder's vault.
    pub(crate) fn main(&self) -> &VaultPath {
        self.0.location.main()
    }

    /// `f` over a settings context for these books: Ledgeline's schema, the
    /// app's session and global file, the `ledgeline.toml` beside the
    /// journal, and the journal's key for the per-device lists (Ledgeline's
    /// own spelling of all four). `None` once the app is gone.
    fn with_prefs<T>(&self, f: impl FnOnce(&prefs::Context<'_>) -> T) -> Option<T> {
        let shared = self.0.app.upgrade()?;
        let location = &self.0.location;
        Some(ledgeline_context(&shared, location, f))
    }

    /// The effective preferences under Ledgeline's schema (`{}` once the app
    /// is gone, which reads as the defaults).
    fn prefs(&self) -> serde_json::Value {
        self.with_prefs(prefs::current)
            .map(|wire| wire.prefs().clone())
            .unwrap_or_default()
    }

    /// Bind `slot` to the journal, re-read when a file changed on disk, and
    /// serve what it holds.
    fn refresh(&self, slot: &mut Option<JournalEditor>) -> Result<(), EditError> {
        let current = slot
            .as_ref()
            .is_some_and(|editor| editor.changed_sources().is_empty());
        if !current {
            *slot = None;
            *slot = Some(JournalEditor::open_in(
                Arc::clone(self.0.location.vault()),
                self.main().clone(),
            )?);
        }
        self.publish(slot);
        Ok(())
    }

    /// Serve what `slot` holds (or nothing).
    fn publish(&self, slot: &Option<JournalEditor>) {
        let mut served = self.0.served.lock().unwrap_or_else(PoisonError::into_inner);
        *served = slot.as_ref().map(|editor| {
            let raw = Arc::clone(editor.journal());
            match served.as_ref() {
                Some(was) if Arc::ptr_eq(&was.raw, &raw) => was.clone(),
                _ => Served {
                    journal: ledgeline_core::pipeline::processed(&raw, true),
                    raw,
                },
            }
        });
    }

    /// The editor, locked; a lock a panic poisoned drops its half-edited
    /// editor so the next refresh re-reads the file.
    fn editor(&self) -> MutexGuard<'_, Option<JournalEditor>> {
        match self.0.editor.lock() {
            Ok(guard) => guard,
            Err(poisoned) => {
                let mut guard = poisoned.into_inner();
                *guard = None;
                self.0.editor.clear_poison();
                guard
            }
        }
    }

    /// Read the journal now, off the async workers, so [`ImportHost::books`]
    /// (which the runner calls from them) has it at hand.
    pub(crate) fn prime(&self) {
        let mut slot = self.editor();
        if self.refresh(&mut slot).is_err() {
            *slot = None;
            self.publish(&slot);
        }
    }
}

/// [`BooksHost::with_prefs`]'s context, for `location`'s books.
pub(super) fn ledgeline_context<T>(
    shared: &Shared,
    location: &JournalLocation,
    f: impl FnOnce(&prefs::Context<'_>) -> T,
) -> T {
    f(&prefs::Context {
        schema: &prefs::ledgeline::SCHEMA,
        session: &shared.prefs,
        global_file: shared.app_dirs.config_file(prefs::GLOBAL_FILE),
        ledger: LedgerSlot::beside(Arc::clone(location.vault()), &location.root_dir()),
        // The main journal's key in its vault (its absolute path): the table
        // Ledgeline keeps these books' per-device lists under.
        ledger_id: Some(location.key(location.main()).to_string_lossy().into_owned()),
    })
}

/// A settings failure as an import step's.
pub(crate) fn prefs_failure(error: UiPrefsError) -> ImportError {
    match error {
        UiPrefsError::BadRequest(m) => ImportError::BadRequest(m),
        UiPrefsError::Conflict(m) => ImportError::Conflict(m),
        UiPrefsError::Internal(m) => ImportError::Internal(m),
    }
}

impl ImportHost for BooksHost {
    fn books(&self) -> Books {
        // Never wait for the editor: the caller may hold it (a commit), and
        // then what it last served is current.
        if let Ok(mut slot) = self.0.editor.try_lock()
            && self.refresh(&mut slot).is_err()
        {
            *slot = None;
            self.publish(&slot);
        }
        let served = self
            .0
            .served
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let (raw, journal) = match served {
            Some(served) => (served.raw, served.journal),
            None => {
                let empty = Arc::new(
                    ledgeline_core::parse_journal("", "").expect("an empty journal parses"),
                );
                (Arc::clone(&empty), empty)
            }
        };
        Books {
            journal,
            raw,
            location: Some(Arc::clone(&self.0.location)),
        }
    }

    fn stages(&self) -> &StageArea {
        &self.0.common.stages
    }

    fn hledger(&self) -> Result<Hledger, ImportError> {
        // Reporter's own hledger: `$LEDGELINE_HLEDGER`, the one beside the
        // binary, then `PATH`.
        Hledger::resolve(crate::app::blocks::candidates())
            .map_err(|error| ImportError::Unavailable(format!("hledger isn't available: {error}")))
    }

    fn engine_preference(&self) -> EnginePreference {
        EnginePreference::from_pref(
            self.prefs()
                .get(engine::ENGINE_PREF)
                .and_then(serde_json::Value::as_str),
        )
    }

    fn implied_costs(&self) -> ImpliedCosts {
        ImpliedCosts::from_pref(
            self.prefs()
                .get(engine::EXPLICIT_COSTS_PREF)
                .and_then(serde_json::Value::as_bool),
        )
    }

    fn hledger_conf_dirs(&self) -> &UserConfDirs {
        &self.0.app_dirs.hledger_conf
    }

    fn check_room(&self, bytes: u64, rewriting: &Path) -> Result<(), ImportError> {
        match self.0.app.upgrade() {
            Some(app) => app
                .check_room(bytes, rewriting)
                .map_err(ImportError::BadRequest),
            None => Ok(()),
        }
    }

    fn temp_dir(&self) -> PathBuf {
        self.book_dirs()
            .map_or_else(|| self.0.app_dirs.temp_dir.clone(), |dirs| dirs.temp_dir)
    }

    fn auto_sort_journal(&self) -> bool {
        self.prefs()
            .get("autoSortJournal")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false)
    }

    fn lock_editor(&self) -> Result<EditorGuard<'_>, ImportError> {
        let mut slot = self.editor();
        self.refresh(&mut slot)?;
        Ok(EditorGuard::new(slot))
    }

    fn save_and_publish(
        &self,
        slot: &mut Option<JournalEditor>,
    ) -> Result<Option<u64>, ImportError> {
        let editor = ledgeline_core::import::bound(slot)?;
        let written = editor.dirty_sources();
        if let Err(error) = editor.save() {
            self.resync_from_disk(slot)?;
            return Err(error.into());
        }
        self.publish(slot);
        self.0.folder.announce_written(&written, Wrote::Anything);
        // Nothing is kept here to undo.
        Ok(None)
    }

    fn resync_from_disk(&self, slot: &mut Option<JournalEditor>) -> Result<(), ImportError> {
        // `reopen`, not `open`: the real path stays pinned, so a symlink
        // swapped in since the read is refused rather than followed.
        let Some(reopened) = slot.as_ref().map(JournalEditor::reopen) else {
            return Ok(());
        };
        match reopened {
            Ok(reopened) => {
                *slot = Some(reopened);
                self.publish(slot);
                Ok(())
            }
            Err(error) => {
                *slot = None;
                self.publish(slot);
                Err(ImportError::Internal(format!(
                    "the import was NOT saved, and the journal couldn't be read again: {error}"
                )))
            }
        }
    }

    fn reopen_editor(&self) -> Option<Result<(), EditError>> {
        let mut slot = self.editor();
        let editor = slot.as_ref()?;
        let changed = editor.changed_sources();
        match editor.reopen() {
            Ok(reopened) => {
                *slot = Some(reopened);
                self.publish(&slot);
                self.0.folder.announce_written(&changed, Wrote::Anything);
                Some(Ok(()))
            }
            Err(error) => {
                *slot = None;
                self.publish(&slot);
                Some(Err(error))
            }
        }
    }
}

impl SyncHost for BooksHost {
    type Scratch = Scratch;

    fn session(&self) -> &SyncSession {
        &self.0.session
    }

    fn editing_enabled(&self) -> bool {
        true
    }

    fn cache_dir(&self) -> Option<PathBuf> {
        self.book_dirs()?.cache_dir
    }

    fn data_dir(&self) -> Option<PathBuf> {
        self.0.app_dirs.data_dir.clone()
    }

    fn scratch(&self) -> std::io::Result<Scratch> {
        self.0.common.stages.scratch()
    }

    fn import_writes(&self) -> &tokio::sync::Mutex<()> {
        &self.0.common.import_writes
    }

    fn rules_writes(&self) -> &tokio::sync::Mutex<()> {
        &self.0.common.rules_writes
    }

    fn sync_settings(&self) -> SyncSettings {
        SyncSettings::from_prefs(&self.prefs())
    }

    fn sync_list(&self, list: SyncList) -> Vec<String> {
        list.read(&self.prefs())
    }

    fn ledger_text(&self) -> Result<Option<String>, SyncError> {
        self.with_prefs(prefs::ledger_text)
            .unwrap_or(Ok(None))
            .map_err(prefs_failure)
    }

    fn edit_ledger_text(
        &self,
        _edit: impl Fn(&str) -> Result<String, SyncError>,
    ) -> Result<(), SyncError> {
        Err(SyncError::BadRequest(SET_UP_IN_LEDGELINE.to_string()))
    }

    fn bound<'e>(
        &self,
        slot: &'e mut Option<JournalEditor>,
    ) -> Result<&'e mut JournalEditor, SyncError> {
        ledgeline_core::import::bound(slot)
    }

    fn redact_journal_paths(&self, text: &str) -> String {
        let redactor = Redactor::default().hide_prefix(self.0.folder.root());
        match std::env::home_dir() {
            Some(home) => redactor.hide_home(&home),
            None => redactor,
        }
        .apply(text)
    }

    fn redact_dir(&self, text: &str, dir: &Path) -> String {
        Redactor::default().hide_prefix(dir).apply(text)
    }
}
