//! [`AppState`] as the sync runner's host: each [`SyncHost`] method is the
//! one this crate's own screens use for the same job (the editor and its
//! publish, the import pipeline, `ui_prefs`, the redactor), so a sync and
//! the matching screen behave the same.

use std::path::{Path, PathBuf};
use std::sync::MutexGuard;

use ledgeline_core::hledger::Hledger;
use ledgeline_core::{EditError, JournalEditor};
use ledgeline_sync::runner::host::Blocking;
use ledgeline_sync::runner::import::{HeadlessCommit, HeadlessImport, HeadlessPreview};
use ledgeline_sync::runner::{Books, SyncError, SyncHost, SyncList, SyncSession, SyncSettings};

use crate::AppState;
use crate::error::AppError;
use crate::redact::Redactor;
use crate::{edit_api, import_api, stage, ui_prefs};

impl SyncHost for AppState {
    type Editor<'a> = MutexGuard<'a, Option<JournalEditor>>;
    type Scratch = stage::Scratch;

    fn session(&self) -> &SyncSession {
        self.sync()
    }

    fn books(&self) -> Books {
        let snapshot = self.snapshot();
        Books {
            journal: snapshot.journal.clone(),
            raw: snapshot.raw.clone(),
            location: snapshot.storage(),
        }
    }

    fn editing_enabled(&self) -> bool {
        AppState::editing_enabled(self)
    }

    fn cache_dir(&self) -> Option<PathBuf> {
        self.app_dirs().cache_dir.clone()
    }

    fn data_dir(&self) -> Option<PathBuf> {
        self.app_dirs().data_dir.clone()
    }

    fn hledger(&self) -> Result<Hledger, SyncError> {
        Ok(import_api::resolve_hledger(self.app_dirs())?)
    }

    fn scratch(&self) -> std::io::Result<stage::Scratch> {
        self.stages().scratch()
    }

    fn import_writes(&self) -> &tokio::sync::Mutex<()> {
        AppState::import_writes(self)
    }

    fn rules_writes(&self) -> &tokio::sync::Mutex<()> {
        AppState::rules_writes(self)
    }

    fn sync_settings(&self) -> SyncSettings {
        ui_prefs::sync_settings(self)
    }

    fn sync_list(&self, list: SyncList) -> Vec<String> {
        pref_list(
            self,
            match list {
                SyncList::Dismissed => ui_prefs::SYNC_DISMISSED,
                SyncList::Approved => ui_prefs::SYNC_APPROVED,
            },
        )
    }

    fn ledger_text(&self) -> Result<Option<String>, SyncError> {
        Ok(ui_prefs::ledger_text(self)?)
    }

    fn edit_ledger_text(
        &self,
        edit: impl Fn(&str) -> Result<String, SyncError>,
    ) -> Result<(), SyncError> {
        Ok(ui_prefs::edit_ledger_text(self, |text| {
            edit(text).map_err(AppError::from)
        })?)
    }

    fn lock_editor(&self) -> Result<MutexGuard<'_, Option<JournalEditor>>, SyncError> {
        Ok(edit_api::lock_editor(self)?)
    }

    fn bound<'e>(
        &self,
        slot: &'e mut Option<JournalEditor>,
    ) -> Result<&'e mut JournalEditor, SyncError> {
        Ok(edit_api::bound(slot)?)
    }

    fn save_and_publish(&self, slot: &mut Option<JournalEditor>) -> Result<(), SyncError> {
        Ok(edit_api::save_and_publish(self, slot)?)
    }

    fn resync_from_disk(&self, slot: &mut Option<JournalEditor>) -> Result<(), SyncError> {
        Ok(edit_api::resync_from_disk(self, slot)?)
    }

    fn reopen_editor(&self) -> Option<Result<(), EditError>> {
        AppState::reopen_editor(self)
    }

    fn redact_journal_paths(&self, text: &str) -> String {
        Redactor::for_journal(&self.snapshot().journal).apply(text)
    }

    fn redact_dir(&self, text: &str, dir: &Path) -> String {
        Redactor::default().hide_prefix(dir).apply(text)
    }

    fn stage_csv(&self, name: &str, csv: &str) -> Result<String, SyncError> {
        Ok(import_api::stage_headless(self, name, csv)?)
    }

    fn stage_upload(&self, name: &str, bytes: &[u8]) -> Result<String, SyncError> {
        Ok(import_api::stage_headless_upload(self, name, bytes)?)
    }

    fn dry_run(&self, import: &HeadlessImport) -> Result<HeadlessPreview, SyncError> {
        Ok(import_api::headless_dry_run(self, import)?)
    }

    fn commit(&self, import: &HeadlessImport) -> Result<HeadlessCommit, SyncError> {
        Ok(import_api::headless_commit(self, import)?)
    }

    /// This crate's blocking pool, so a sync shares the report slots every
    /// other blocking request takes.
    fn blocking<T, F>(&self, job: F) -> Blocking<T>
    where
        T: Send + 'static,
        F: FnOnce() -> Result<T, SyncError> + Send + 'static,
    {
        Box::pin(async move {
            crate::reports_api::compute(move || job().map_err(AppError::from))
                .await
                .map(|axum::Json(value)| value)
                .map_err(SyncError::from)
        })
    }
}

/// A list preference's entries, for the open ledger.
pub(crate) fn pref_list(state: &AppState, key: &str) -> Vec<String> {
    ui_prefs::current(state)
        .prefs()
        .get(key)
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
