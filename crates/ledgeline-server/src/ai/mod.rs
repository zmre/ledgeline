//! Ledgeline as the assistant's host.
//!
//! The assistant itself (providers, the agent loop, tools, proposals, the
//! `/api/ai/*` routes) is the shared `ledgeline-assistant` crate. This module
//! is what Ledgeline supplies to it: [`LedgelineHost`] over [`AppState`],
//! Ledgeline's prompt text ([`prompt`]) and its embedded docs ([`docs`]).
//!
//! Ledgeline offers every built-in tool (`tools::catalog`), including
//! `ledgeline_report`, which reads Ledgeline's own `/api/reports/*` routes
//! in-process through [`AssistantHost::internal_router`], and one of its own:
//! `propose_import_files` ([`import_files`]), which proposes new fetcher
//! recipes and rules files.

pub(crate) mod docs;
mod import_files;
pub(crate) mod prompt;
#[cfg(test)]
mod tests;

use std::sync::{Arc, MutexGuard};

use axum::extract::FromRef;
use ledgeline_assistant::docs::Section;
use ledgeline_assistant::tools::Tool;
use ledgeline_assistant::{AiError, AssistantHost, Books, BooksSnapshot, Host, PromptText};
use ledgeline_core::JournalEditor;
use ledgeline_core::hledger::Hledger;

use crate::error::AppError;
use crate::redact::Redactor;
use crate::sync::SecretStore;
use ledgeline_shell::locked_books::BookDirs;

use crate::AppState;

pub(crate) use ledgeline_assistant::AiSession;
#[cfg(feature = "test-fakes")]
pub(crate) use ledgeline_assistant::provider;

/// `/api/ai/*`, on Ledgeline's state.
pub(crate) fn routes() -> axum::Router<AppState> {
    ledgeline_assistant::routes()
}

/// Ledgeline, as the assistant sees it.
pub(crate) struct LedgelineHost(AppState);

impl FromRef<AppState> for Host {
    fn from_ref(state: &AppState) -> Self {
        Host::new(Arc::new(LedgelineHost(state.clone())))
    }
}

/// Ledgeline's error as the assistant's: same class, same sentence.
fn to_ai(error: AppError) -> AiError {
    match error {
        AppError::BadRequest(message)
        | AppError::Unconvertible(message)
        | AppError::Filter(message) => AiError::BadRequest(message),
        AppError::NotFound(message) => AiError::NotFound(message),
        // Nothing the assistant does imports, so it never gets the question.
        AppError::Conflict(message) | AppError::IntoReconciled(message) => {
            AiError::Conflict(message)
        }
        AppError::EditingDisabled(message) => AiError::EditingDisabled(message),
        AppError::Unavailable(message) => AiError::Unavailable(message),
        AppError::NotDownloaded(message) => AiError::NotDownloaded(message),
        AppError::Internal(message) => AiError::Internal(message),
    }
}

/// The assistant's error as Ledgeline's, for an edit callback handed to
/// Ledgeline's settings writer.
fn from_ai(error: AiError) -> AppError {
    match error {
        AiError::BadRequest(message) => AppError::BadRequest(message),
        AiError::NotFound(message) => AppError::NotFound(message),
        AiError::Conflict(message) => AppError::Conflict(message),
        AiError::EditingDisabled(message) => AppError::EditingDisabled(message),
        AiError::Unavailable(message) => AppError::Unavailable(message),
        AiError::NotDownloaded(message) => AppError::NotDownloaded(message),
        AiError::Internal(message) => AppError::Internal(message),
    }
}

/// Bank sync's keychain, which also keeps the assistant's API keys.
struct Keychain(Arc<dyn SecretStore>);

impl ledgeline_assistant::Secrets for Keychain {
    fn check(&self) -> Result<(), String> {
        self.0.check().map_err(|error| error.to_string())
    }
    fn get(&self, item: &str) -> Result<Option<String>, String> {
        self.0.get(item).map_err(|error| error.to_string())
    }
    fn set(&self, item: &str, secret: &str) -> Result<(), String> {
        self.0.set(item, secret).map_err(|error| error.to_string())
    }
    fn delete(&self, item: &str) -> Result<(), String> {
        self.0.delete(item).map_err(|error| error.to_string())
    }
}

impl AssistantHost for LedgelineHost {
    fn ai(&self) -> &AiSession {
        self.0.ai()
    }

    fn book_dirs(&self) -> BookDirs {
        self.0.book_dirs()
    }

    fn prompt(&self) -> &'static PromptText {
        &prompt::LEDGELINE_PROMPT
    }

    fn tools(&self) -> Vec<Arc<dyn Tool>> {
        let mut tools = ledgeline_assistant::tools::catalog();
        tools.push(Arc::new(import_files::ProposeImportFiles));
        tools
    }

    fn app_docs(&self) -> Vec<Section> {
        docs::ledgeline_sections()
    }

    fn blocking_slots(&self) -> &'static tokio::sync::Semaphore {
        crate::reports_api::report_slots()
    }

    fn internal_router(&self) -> axum::Router {
        crate::router_with_state(self.0.clone())
    }

    fn is_browser(&self) -> bool {
        self.0.ui_prefs().is_browser()
    }

    fn global_settings_text(&self) -> Result<Option<String>, AiError> {
        crate::ui_prefs::global_text(&self.0).map_err(to_ai)
    }

    fn edit_global_settings_text(
        &self,
        edit: &dyn Fn(&str) -> Result<String, AiError>,
    ) -> Result<(), AiError> {
        crate::ui_prefs::edit_global_text(&self.0, |text| edit(text).map_err(from_ai))
            .map_err(to_ai)
    }

    fn ledger_settings_text(&self) -> Option<String> {
        crate::ui_prefs::ledger_text(&self.0).ok().flatten()
    }

    fn auto_sort_journal(&self) -> bool {
        crate::ui_prefs::auto_sort_journal(&self.0)
    }

    fn secrets(&self) -> Arc<dyn ledgeline_assistant::Secrets> {
        Arc::new(Keychain(self.0.sync().secrets().clone()))
    }

    fn snapshot(&self) -> BooksSnapshot {
        let snapshot = self.0.snapshot();
        BooksSnapshot {
            journal: snapshot.journal.clone(),
            raw: snapshot.raw.clone(),
            location: snapshot.storage().map(|location| {
                Arc::new(Books::new(
                    location.vault().clone(),
                    location.main().clone(),
                ))
            }),
        }
    }

    fn redact(&self, text: &str) -> String {
        Redactor::for_journal(&self.0.snapshot().journal).apply(text)
    }

    fn resolve_hledger(&self) -> Result<Hledger, AiError> {
        crate::import_api::resolve_hledger(self.0.app_dirs()).map_err(to_ai)
    }

    fn engine_preference(&self) -> ledgeline_core::import::engine::EnginePreference {
        crate::ui_prefs::import_engine(&self.0)
    }

    fn compare_engines(&self) -> bool {
        cfg!(debug_assertions)
    }

    fn engine_difference(&self, report: &str) {
        eprintln!("ledgeline: shadow: {report}");
    }

    fn lock_editor(&self) -> Result<MutexGuard<'_, Option<JournalEditor>>, AiError> {
        crate::edit_api::lock_editor(&self.0).map_err(to_ai)
    }

    fn editing_disabled(&self) -> AiError {
        to_ai(crate::error::editing_disabled())
    }

    fn save_and_publish(&self, slot: &mut Option<JournalEditor>) -> Result<(), AiError> {
        crate::edit_api::save_change(&self.0, slot, "Assistant's change".to_string())
            .map(drop)
            .map_err(to_ai)
    }

    fn resync_from_disk(&self, slot: &mut Option<JournalEditor>) -> Result<(), AiError> {
        crate::edit_api::resync_from_disk(&self.0, slot).map_err(to_ai)
    }
}
