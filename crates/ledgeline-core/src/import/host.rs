//! [`ImportHost`]: what the import pipeline needs from the app it runs in.
//!
//! The pipeline reads the open books, stages files in the app's temp area,
//! runs the app's hledger, and writes through the app's journal editor, which
//! must publish what it saved so every screen sees it. None of that may depend
//! on one particular app: Ledgeline's server implements this trait for its
//! `AppState`, and bank sync's `SyncHost` (Ledgeline's or Reporter's) extends
//! it.
//!
//! Object-safe on purpose: the pipeline takes `&dyn ImportHost`, so its
//! thousands of lines are compiled once rather than once per host.

use std::ops::DerefMut;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::convert::{ConvertError, SourceFormat, Tabular};
use crate::hledger::Hledger;
use crate::hledger_conf::UserConfDirs;
use crate::location::JournalLocation;
use crate::model::{Journal, Status, Tindex};
use crate::qb_journal::{QbJournal, QbJournalError};
use crate::review::ReviewIndex;
use crate::view::Classes;
use crate::view::wire::DeclaredStyles;
use crate::{EditError, JournalEditor};

use super::ImportError;
use super::stage::StageArea;

/// The journal editor, locked: what [`ImportHost::lock_editor`] answers.
/// `None` inside when no editor is bound (the books are read-only). Unlocked
/// when dropped.
///
/// A newtype over the host's own guard (a `MutexGuard`, say) that derefs to
/// the editor slot and nothing else, so `guard.as_mut()` is the slot's.
pub struct EditorGuard<'a>(Box<dyn DerefMut<Target = Option<JournalEditor>> + 'a>);

impl<'a> EditorGuard<'a> {
    /// Wrap the host's guard.
    pub fn new(guard: impl DerefMut<Target = Option<JournalEditor>> + 'a) -> Self {
        Self(Box::new(guard))
    }
}

impl std::ops::Deref for EditorGuard<'_> {
    type Target = Option<JournalEditor>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl DerefMut for EditorGuard<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

/// What an app gives the import pipeline. See the module docs.
///
/// Every method may block (file reads, the editor's lock, resolving hledger),
/// so the pipeline is only ever run on a thread that may block.
pub trait ImportHost: Send + Sync {
    /// The open books, read once: the journal as served, as written, and
    /// where it lives.
    fn books(&self) -> Books;

    /// The open journal's review view (account classes, declared styles, the
    /// review index), which the dry run's review rows are judged against.
    /// `None` leaves the rows out: a host with no review screen (a headless
    /// import reads only the count and the entries) need not build one.
    fn review_view(&self) -> Option<ReviewView> {
        None
    }

    /// The staging area every staged statement lives in, shared by every
    /// import this host runs.
    fn stages(&self) -> &StageArea;

    /// A resolved hledger.
    ///
    /// # Errors
    /// None is usable here; the sentence says why and what to do.
    fn hledger(&self) -> Result<Hledger, ImportError>;

    /// Which engine imports prefer: the native one unless the user set the
    /// hidden `engine = "hledger"` override
    /// ([`super::engine::ENGINE_PREF`]).
    fn engine_preference(&self) -> super::engine::EnginePreference {
        super::engine::EnginePreference::Native
    }

    /// How an imported entry balanced by two commodities is written
    /// ([`super::engine::EXPLICIT_COSTS_PREF`]).
    fn implied_costs(&self) -> super::engine::ImpliedCosts {
        super::engine::ImpliedCosts::Explicit
    }

    /// Where the user-level `hledger.conf` may live, below the books' own.
    fn hledger_conf_dirs(&self) -> &UserConfDirs;

    /// The host's temp folder, which the staging area lives under: hidden
    /// from every message hledger's output reaches a client in.
    fn temp_dir(&self) -> PathBuf;

    /// Whether a commit puts the journal back in date order afterwards (the
    /// `autoSortJournal` preference).
    fn auto_sort_journal(&self) -> bool;

    /// Whether the books are read with their automatic posting rules on.
    fn auto_rules(&self) -> bool {
        false
    }

    /// Lock the journal editor, recovering one a panic left half-edited.
    ///
    /// # Errors
    /// The editor was poisoned and could not be re-read.
    fn lock_editor(&self) -> Result<EditorGuard<'_>, ImportError>;

    /// Save the editor in `slot` and publish its journal; on a failed save,
    /// re-read it from disk first. Answers what
    /// [`forget_save`](Self::forget_save) takes, when the host keeps the change
    /// so a person can undo it.
    ///
    /// # Errors
    /// The save failed (or nothing is bound).
    fn save_and_publish(
        &self,
        slot: &mut Option<JournalEditor>,
    ) -> Result<Option<u64>, ImportError>;

    /// The pipeline has put back what the save `id` changed, so there is
    /// nothing of it left to undo.
    fn forget_save(&self, _id: u64) {}

    /// Throw away any unsaved edit in `slot` by re-opening it from disk, and
    /// publish what it read.
    ///
    /// # Errors
    /// The file could not be re-read; the editor is unbound.
    fn resync_from_disk(&self, slot: &mut Option<JournalEditor>) -> Result<(), ImportError>;

    /// Re-read the books from disk after files changed under the editor (an
    /// import's append); `None` when no editor is bound.
    fn reopen_editor(&self) -> Option<Result<(), EditError>>;

    /// Whether `bytes` more fit beside the journal at `rewriting`, which is
    /// written anew. Asked before a commit writes anything. The default is for
    /// a host that has nothing to add to what the disk itself says.
    ///
    /// # Errors
    /// They don't; the sentence says so.
    fn check_room(&self, _bytes: u64, _rewriting: &Path) -> Result<(), ImportError> {
        Ok(())
    }

    /// The host's spreadsheet reader, for `.xlsx`/`.xls`/`.ods` statements
    /// (and QuickBooks workbook exports). `None` (the default) means this
    /// host can't read one: staging such a file is refused with
    /// [`SPREADSHEETS_UNSUPPORTED`], while CSV, OFX and the rest still work.
    fn spreadsheets(&self) -> Option<&dyn SpreadsheetReader> {
        None
    }
}

/// The refusal a host without a [`SpreadsheetReader`] answers for a
/// spreadsheet statement.
pub const SPREADSHEETS_UNSUPPORTED: &str = "spreadsheets import in Ledgeline";

/// Reads spreadsheet statements for a host. Ledgeline's runs the reader in a
/// resource-limited child process, since a workbook is a zip a hostile file
/// can make enormous; a host may also run [`crate::convert`] in process.
pub trait SpreadsheetReader: Send + Sync {
    /// [`crate::convert::convert_statement`] for a spreadsheet `format`.
    ///
    /// # Errors
    /// The workbook can't be read as a statement.
    fn convert(
        &self,
        format: SourceFormat,
        bytes: &[u8],
        statement: usize,
    ) -> Result<Tabular, ConvertError>;

    /// Whether `bytes` are a QuickBooks Journal report, and if so its parse
    /// ([`crate::qb_journal::detect`] and [`crate::qb_journal::parse`]).
    fn quickbooks(&self, bytes: &[u8]) -> Option<Result<QbJournal, QbJournalError>>;
}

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

/// The open journal with what its review rows are judged against: its
/// account classes decide "unknown", its declared styles render amounts, and
/// its review index gives the precedent suggestions come from.
#[derive(Clone)]
pub struct ReviewView {
    pub journal: Arc<Journal>,
    pub classes: Arc<Classes>,
    pub declared: Arc<DeclaredStyles>,
    pub review: Arc<ReviewIndex>,
}

/// The bound editor in `slot`, or [`super::editing_disabled`].
///
/// # Errors
/// No editor is bound.
pub fn bound(slot: &mut Option<JournalEditor>) -> Result<&mut JournalEditor, ImportError> {
    slot.as_mut().ok_or_else(super::editing_disabled)
}

/// Set statuses through `host`'s editor, as one save: `choose` is handed the
/// journal the editor holds at the moment of the write, under its lock, and
/// answers each `(index, status)` to set. Answers how many were set.
///
/// A callback rather than a list because a [`Tindex`] is a file-order index
/// over the whole tree, and an import has just appended to one of its files:
/// every index taken before the append may now name a different transaction.
/// Resolved against the journal under the lock, a stale index is
/// unrepresentable rather than merely avoided.
///
/// # Errors
/// No editor is bound, a status could not be set (the editor is re-read from
/// disk, so nothing half-applied is kept), or the save failed.
pub fn set_statuses(
    host: &dyn ImportHost,
    choose: &dyn Fn(&Journal) -> Vec<(Tindex, Status)>,
) -> Result<usize, ImportError> {
    let mut guard = host.lock_editor()?;
    let editor = bound(&mut guard)?;
    let changes = choose(editor.journal());
    if changes.is_empty() {
        return Ok(0);
    }
    if let Err(error) = apply_statuses(editor, &changes) {
        host.resync_from_disk(&mut guard)?;
        return Err(error.into());
    }
    host.save_and_publish(&mut guard)?;
    Ok(changes.len())
}

/// Apply each `(index, status)` to `editor` in order, stopping at the first
/// error. Separate from [`set_statuses`] so the editor's mutable borrow ends
/// before the caller re-syncs the slot that lends it.
fn apply_statuses(
    editor: &mut JournalEditor,
    changes: &[(Tindex, Status)],
) -> Result<(), EditError> {
    changes
        .iter()
        .try_for_each(|(index, status)| editor.set_status(*index, *status))
}
