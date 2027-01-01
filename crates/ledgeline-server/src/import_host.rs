//! [`AppState`] as the import pipeline's host: each [`ImportHost`] method is
//! the one this crate's own screens use for the same job (the snapshot and its
//! view cache, the staging area, the editor and its publish, `ui_prefs`), so
//! an import run anywhere behaves as the import screen does.

use std::path::{Path, PathBuf};

use ledgeline_core::convert::{ConvertError, SourceFormat, Tabular};
use ledgeline_core::hledger::Hledger;
use ledgeline_core::hledger_conf::UserConfDirs;
use ledgeline_core::import::engine::{EnginePreference, ImpliedCosts};
use ledgeline_core::import::stage::StageArea;
use ledgeline_core::import::{
    Books, EditorGuard, ImportError, ImportHost, ReviewView, SpreadsheetReader,
};
use ledgeline_core::qb_journal::{QbJournal, QbJournalError};
use ledgeline_core::{EditError, JournalEditor};

use crate::{AppState, edit_api, import_api, ui_prefs, workbook_sandbox};

impl ImportHost for AppState {
    fn books(&self) -> Books {
        self.snapshot().books()
    }

    fn review_view(&self) -> Option<ReviewView> {
        Some(self.snapshot().review_view())
    }

    fn stages(&self) -> &StageArea {
        AppState::stages(self)
    }

    fn hledger(&self) -> Result<Hledger, ImportError> {
        Ok(import_api::resolve_hledger(self.app_dirs())?)
    }

    fn engine_preference(&self) -> EnginePreference {
        ui_prefs::import_engine(self)
    }

    fn implied_costs(&self) -> ImpliedCosts {
        ui_prefs::implied_costs(self)
    }

    fn hledger_conf_dirs(&self) -> &UserConfDirs {
        &self.app_dirs().hledger_conf
    }

    fn temp_dir(&self) -> PathBuf {
        self.book_dirs().temp_dir
    }

    fn auto_sort_journal(&self) -> bool {
        ui_prefs::auto_sort_journal(self)
    }

    fn auto_rules(&self) -> bool {
        self.snapshot().auto.in_force
    }

    fn lock_editor(&self) -> Result<EditorGuard<'_>, ImportError> {
        Ok(EditorGuard::new(edit_api::lock_editor(self)?))
    }

    fn save_and_publish(
        &self,
        slot: &mut Option<JournalEditor>,
    ) -> Result<Option<u64>, ImportError> {
        let kept = edit_api::save_change(self, slot, "Entries changed by an import".to_string())?;
        Ok(kept.map(|change| change.id))
    }

    fn forget_save(&self, id: u64) {
        self.undo.remove(id);
    }

    fn resync_from_disk(&self, slot: &mut Option<JournalEditor>) -> Result<(), ImportError> {
        Ok(edit_api::resync_from_disk(self, slot)?)
    }

    fn reopen_editor(&self) -> Option<Result<(), EditError>> {
        AppState::reopen_editor(self)
    }

    fn check_room(&self, bytes: u64, rewriting: &Path) -> Result<(), ImportError> {
        self.protected_books()
            .check_room(bytes, rewriting)
            .map_err(ImportError::BadRequest)
    }

    fn spreadsheets(&self) -> Option<&dyn SpreadsheetReader> {
        Some(&Sandboxed)
    }
}

/// The spreadsheet reader every Ledgeline host has: `calamine` run in the
/// resource-limited worker ([`workbook_sandbox`]).
struct Sandboxed;

impl SpreadsheetReader for Sandboxed {
    fn convert(
        &self,
        format: SourceFormat,
        bytes: &[u8],
        statement: usize,
    ) -> Result<Tabular, ConvertError> {
        workbook_sandbox::convert_statement(format, bytes, statement)
    }

    fn quickbooks(&self, bytes: &[u8]) -> Option<Result<QbJournal, QbJournalError>> {
        workbook_sandbox::qb_detect(bytes).then(|| workbook_sandbox::qb_parse(bytes))
    }
}
