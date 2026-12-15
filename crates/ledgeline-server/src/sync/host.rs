//! [`AppState`] as the sync runner's host: each [`SyncHost`] method is the
//! one this crate's own screens use for the same job (`ui_prefs`, the
//! redactor, the write locks), so a sync and the matching screen behave the
//! same. The books, the editor and hledger come from its `ImportHost` impl
//! (`crate::import_host`), which the import screen shares.

use std::path::{Path, PathBuf};

use ledgeline_core::JournalEditor;
use ledgeline_sync::runner::host::Blocking;
use ledgeline_sync::runner::{SyncError, SyncHost, SyncList, SyncSession, SyncSettings};

use crate::AppState;
use crate::error::AppError;
use crate::redact::Redactor;
use crate::{edit_api, stage, ui_prefs};

impl SyncHost for AppState {
    type Scratch = stage::Scratch;

    fn session(&self) -> &SyncSession {
        self.sync()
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

    fn bound<'e>(
        &self,
        slot: &'e mut Option<JournalEditor>,
    ) -> Result<&'e mut JournalEditor, SyncError> {
        Ok(edit_api::bound(slot)?)
    }

    fn redact_journal_paths(&self, text: &str) -> String {
        Redactor::for_journal(&self.snapshot().journal).apply(text)
    }

    fn redact_dir(&self, text: &str, dir: &Path) -> String {
        Redactor::default().hide_prefix(dir).apply(text)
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
