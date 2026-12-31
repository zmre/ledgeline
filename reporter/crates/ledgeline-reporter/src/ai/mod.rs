//! Reporter as the assistant's host. The assistant itself
//! (providers, the agent loop, the shared tools, proposals, `/api/ai/*`) is
//! the `ledgeline-assistant` crate; this module is what Reporter supplies:
//!
//! | Module | What it is |
//! | --- | --- |
//! | here | [`Assistant`] (kept in `AppState`), [`ReporterHost`] |
//! | [`prompt`] | Reporter's prompt text (versioned) |
//! | [`docs`] | Reporter's manual for `search_docs`, built from the registries |
//! | [`tools`] | the tool list: shared book tools, and Reporter's own |
//! | [`keychain`] | API keys in the OS keychain, under Ledgeline's items |
//! | [`overlay`] | a vault that stages writes in memory (tracker entries) |
//!
//! **The books** are the folder's main journal: the journal the folder was
//! opened by, else the one a report with no `journal:` reads
//! (`[reporter] journal`, else the only standalone journal). Reporter keeps
//! one `JournalEditor` over it for the assistant, re-read whenever a file
//! changed on disk. With no single main journal the book tools say "no books
//! are open" and proposals can't be approved.
//!
//! **hledger** is reached only through the validator (`run_source`):
//! Ledgeline's raw `hledger` tool is left out, and so is `ledgeline_report`
//! (it reads Ledgeline's own routes).

pub(crate) mod docs;
pub(crate) mod keychain;
pub(crate) mod overlay;
pub(crate) mod prompt;
#[cfg(test)]
mod tests;
pub(crate) mod tools;

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use axum::extract::FromRef;
use ledgeline_assistant::docs::Section;
use ledgeline_assistant::tools::Tool;
use ledgeline_assistant::{
    AiError, AiSession, AssistantHost, Books, BooksSnapshot, Host, PromptText,
};
use ledgeline_core::hledger::Hledger;
use ledgeline_core::model::Journal;
use ledgeline_core::ui_prefs::{self as prefs, LedgerSlot, UiPrefsError};
use ledgeline_core::vault::{Vault, VaultPath};
use ledgeline_core::{EditError, JournalEditor};
use ledgeline_shell::locked_books::BookDirs;
use reporter_core::redact::Redactor;
use reporter_core::report::Frontmatter;

use crate::app::AppState;

/// The environment variable naming a scripted-model file (e2e), as in
/// Ledgeline: honoured only by a build with `test-fakes`.
pub(crate) const AI_FAKE_ENV: &str = "LEDGELINE_AI_FAKE";

/// The assistant's blocking jobs at once (staging, books reads, hledger
/// through the engine, which has its own limit of four).
static BLOCKING_SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);

/// `/api/ai/*`, on Reporter's state.
pub(crate) fn routes() -> axum::Router<AppState> {
    ledgeline_assistant::routes()
}

/// The assistant's state, one per process: its session (chats, profiles
/// discovered), and the editor over the open folder's main journal.
pub(crate) struct Assistant {
    session: AiSession,
    editor: Mutex<Option<JournalEditor>>,
    /// The journal as served, with auto postings applied, for the raw
    /// journal it was made from.
    served: Mutex<Option<Served>>,
}

#[derive(Clone)]
struct Served {
    raw: Arc<Journal>,
    journal: Arc<Journal>,
    books: Arc<Books>,
}

impl Assistant {
    /// The assistant with a real model client, or, with `test-fakes` and
    /// [`AI_FAKE_ENV`] set, a scripted one (no request leaves the process).
    pub(crate) fn from_env() -> Self {
        #[cfg(test)]
        if let Some(session) = tests::NEXT_SESSION.with(std::cell::RefCell::take) {
            return Self::with_session(session);
        }
        Self::with_session(session_from_env())
    }

    fn with_session(session: AiSession) -> Self {
        Self {
            session,
            editor: Mutex::new(None),
            served: Mutex::new(None),
        }
    }

    /// End every chat and forget the books they were about: they were closed.
    pub(crate) fn close_all(&self) {
        self.session.close_all();
        *self.editor.lock().unwrap_or_else(PoisonError::into_inner) = None;
        *self.served.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }
}

/// [`Assistant::from_env`]'s session.
fn session_from_env() -> AiSession {
    let Some(path) = std::env::var_os(AI_FAKE_ENV).filter(|p| !p.is_empty()) else {
        return AiSession::default();
    };
    #[cfg(feature = "test-fakes")]
    {
        use ledgeline_assistant::provider::ScriptedProvider;
        let path = std::path::PathBuf::from(path);
        let script = std::fs::read_to_string(&path)
            .map_err(|error| error.to_string())
            .and_then(|text| serde_json::from_str(&text).map_err(|error| error.to_string()))
            .and_then(|json| ScriptedProvider::from_script(&json));
        let provider = script.unwrap_or_else(|error| {
            eprintln!(
                "{}: {AI_FAKE_ENV} script {} is unusable ({error}); the assistant will answer \
                 that its script has ended",
                crate::app::APP.log_prefix,
                path.display()
            );
            ScriptedProvider::new([])
        });
        AiSession::scripted(Arc::new(provider))
    }
    #[cfg(not(feature = "test-fakes"))]
    {
        let _ = path;
        eprintln!(
            "{}: {AI_FAKE_ENV} is ignored: this build has no test fakes",
            crate::app::APP.log_prefix
        );
        AiSession::default()
    }
}

/// Reporter, as the assistant sees it.
pub(crate) struct ReporterHost(AppState);

impl FromRef<AppState> for Host {
    fn from_ref(state: &AppState) -> Self {
        Host::new(Arc::new(ReporterHost(state.clone())))
    }
}

/// Where the open folder's books are: the folder's vault (following links
/// out, as Ledgeline does) and the main journal in it.
fn books_of(state: &AppState) -> Option<(Arc<dyn Vault>, VaultPath)> {
    let folder = state.folder()?;
    let root = folder.root().to_path_buf();
    let main = match folder.journal() {
        Some(journal) => VaultPath::from_absolute(&root, journal).ok()?,
        None => {
            let journals = folder
                .report_root()
                .resolve_journals(&VaultPath::root(), &Frontmatter::default())
                .ok()?;
            match journals.paths.as_slice() {
                [only] => only.clone(),
                _ => return None,
            }
        }
    };
    Some((folder.storage().books(), main))
}

/// Why the journal couldn't be `done` ("read", "saved").
fn edit_error(done: &str, error: &EditError) -> AiError {
    match error {
        EditError::ExternalChange => {
            AiError::Conflict("the journal changed on disk; try again".to_string())
        }
        other => AiError::Conflict(format!("the journal could not be {done}: {other}")),
    }
}

impl ReporterHost {
    fn assistant(&self) -> &Assistant {
        self.0.assistant()
    }

    /// Bind `slot` to the open folder's main journal, re-read when a file
    /// changed on disk or the folder changed.
    fn refresh(&self, slot: &mut Option<JournalEditor>) -> Result<(), AiError> {
        let Some((vault, main)) = books_of(&self.0) else {
            *slot = None;
            return Ok(());
        };
        let current = slot.as_ref().is_some_and(|editor| {
            editor.vault().root() == vault.root()
                && *editor.main() == main
                && editor.changed_sources().is_empty()
        });
        if !current {
            *slot = None;
            *slot = Some(JournalEditor::open_in(vault, main).map_err(|e| edit_error("read", &e))?);
        }
        self.publish(slot);
        Ok(())
    }

    /// Serve what `slot` holds (or nothing).
    fn publish(&self, slot: &Option<JournalEditor>) {
        let mut served = self
            .assistant()
            .served
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        *served = slot.as_ref().map(|editor| {
            let raw = Arc::clone(editor.journal());
            match served.as_ref() {
                Some(was) if Arc::ptr_eq(&was.raw, &raw) => was.clone(),
                _ => Served {
                    journal: ledgeline_core::pipeline::processed(&raw, true),
                    raw,
                    books: Arc::new(Books::new(
                        Arc::clone(editor.vault()),
                        editor.main().clone(),
                    )),
                },
            }
        });
    }

    /// A settings context: Reporter's schema, the global file, and the
    /// open folder's `ledgeline.toml` (read only).
    fn settings<T>(&self, schema: &prefs::Schema, f: impl FnOnce(&prefs::Context<'_>) -> T) -> T {
        let folder = self.0.folder();
        let (ledger, ledger_id) = match (&folder, books_of(&self.0)) {
            (Some(folder), books) => (
                LedgerSlot::beside(folder.storage().settings(), &VaultPath::root()),
                Some(
                    books
                        .map(|(vault, main)| vault.key(&main))
                        .unwrap_or_else(|| folder.root().to_path_buf())
                        .display()
                        .to_string(),
                ),
            ),
            (None, _) => (LedgerSlot::NoLedger, None),
        };
        f(&prefs::Context {
            schema,
            session: self.0.ui_prefs(),
            global_file: self.0.app_dirs().config_file(prefs::GLOBAL_FILE),
            ledger,
            ledger_id,
        })
    }
}

/// A settings error, or the assistant's own from inside an edit.
enum SettingsError {
    Prefs(UiPrefsError),
    Ai(AiError),
}

impl From<UiPrefsError> for SettingsError {
    fn from(error: UiPrefsError) -> Self {
        Self::Prefs(error)
    }
}

fn prefs_error(error: UiPrefsError) -> AiError {
    match error {
        UiPrefsError::BadRequest(m) => AiError::BadRequest(m),
        UiPrefsError::Conflict(m) => AiError::Conflict(m),
        UiPrefsError::Internal(m) => AiError::Internal(m),
    }
}

impl AssistantHost for ReporterHost {
    fn ai(&self) -> &AiSession {
        &self.assistant().session
    }

    fn book_dirs(&self) -> BookDirs {
        self.0.book_dirs()
    }

    fn prompt(&self) -> &'static PromptText {
        &prompt::REPORTER_PROMPT
    }

    fn tools(&self) -> Vec<Arc<dyn Tool>> {
        tools::catalog(&self.0)
    }

    fn app_docs(&self) -> Vec<Section> {
        docs::sections()
    }

    fn blocking_slots(&self) -> &'static tokio::sync::Semaphore {
        &BLOCKING_SLOTS
    }

    fn internal_router(&self) -> axum::Router {
        // Reporter has no `/api/reports/*`: `ledgeline_report` is left out.
        axum::Router::new()
    }

    fn extra_facts(&self) -> String {
        tools::read::facts(&self.0, &self.snapshot())
    }

    fn is_browser(&self) -> bool {
        self.0.ui_prefs().is_browser()
    }

    fn global_settings_text(&self) -> Result<Option<String>, AiError> {
        self.settings(&crate::app::prefs::SCHEMA, prefs::global_text)
            .map_err(prefs_error)
    }

    fn edit_global_settings_text(
        &self,
        edit: &dyn Fn(&str) -> Result<String, AiError>,
    ) -> Result<(), AiError> {
        self.settings(&crate::app::prefs::SCHEMA, |ctx| {
            prefs::edit_global_text(ctx, |text| edit(text).map_err(SettingsError::Ai))
        })
        .map_err(|error| match error {
            SettingsError::Prefs(error) => prefs_error(error),
            SettingsError::Ai(error) => error,
        })
    }

    fn ledger_settings_text(&self) -> Option<String> {
        self.settings(&crate::app::prefs::SCHEMA, prefs::ledger_text)
            .ok()
            .flatten()
    }

    fn auto_sort_journal(&self) -> bool {
        // Ledgeline's setting, read the same way (the folder's own
        // `ledgeline.toml` pin over the global file).
        self.settings(&prefs::ledgeline::SCHEMA, prefs::current)
            .prefs()
            .get("autoSortJournal")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false)
    }

    fn secrets(&self) -> Arc<dyn ledgeline_assistant::Secrets> {
        keychain::store(self.is_browser())
    }

    fn snapshot(&self) -> BooksSnapshot {
        // Never wait for the editor: a caller may hold it (an approval), and
        // then what it last served is current.
        if let Ok(mut slot) = self.assistant().editor.try_lock()
            && self.refresh(&mut slot).is_err()
        {
            *slot = None;
            self.publish(&slot);
        }
        let served = self
            .assistant()
            .served
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        match served {
            Some(served) => BooksSnapshot {
                journal: served.journal,
                raw: served.raw,
                location: Some(served.books),
            },
            None => {
                let empty = Arc::new(
                    ledgeline_core::parse_journal("", "").expect("an empty journal parses"),
                );
                BooksSnapshot {
                    journal: Arc::clone(&empty),
                    raw: empty,
                    location: None,
                }
            }
        }
    }

    fn redact(&self, text: &str) -> String {
        let Some(folder) = self.0.folder() else {
            return text.to_string();
        };
        let redactor = Redactor::default().hide_prefix(folder.root());
        let redactor = match std::env::home_dir() {
            Some(home) => redactor.hide_home(&home),
            None => redactor,
        };
        redactor.apply(text)
    }

    fn resolve_hledger(&self) -> Result<Hledger, AiError> {
        // The assistant's own hledger runs (a proposal's before/after
        // `hledger check`, on a scratch copy that still holds every
        // `include`) pass the same pre-flight as a report: books that reach
        // CSV data or a rules file, or anything else it refuses, get no
        // hledger at all.
        if let (Some(folder), Some((_, main))) = (self.0.folder(), books_of(&self.0)) {
            folder
                .inputs(std::slice::from_ref(&main))
                .map_err(|error| {
                    AiError::Unavailable(format!(
                        "hledger won't run on these books: {}",
                        self.redact(&error.to_string())
                    ))
                })?;
        }
        Hledger::resolve(crate::app::blocks::candidates())
            .map_err(|error| AiError::Unavailable(format!("hledger isn't available: {error}")))
    }

    fn lock_editor(&self) -> Result<MutexGuard<'_, Option<JournalEditor>>, AiError> {
        let mut slot = self
            .assistant()
            .editor
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        self.refresh(&mut slot)?;
        Ok(slot)
    }

    fn editing_disabled(&self) -> AiError {
        AiError::EditingDisabled(
            "no single journal is open for this folder: open a journal, or name one in \
             ledgeline.toml's [reporter] journal"
                .to_string(),
        )
    }

    fn save_and_publish(&self, slot: &mut Option<JournalEditor>) -> Result<(), AiError> {
        let Some(editor) = slot.as_mut() else {
            return Err(self.editing_disabled());
        };
        if let Err(error) = editor.save() {
            let _ = self.resync_from_disk(slot);
            return Err(edit_error("saved", &error));
        }
        self.publish(slot);
        if let Some(folder) = self.0.folder() {
            folder.forget_inputs();
        }
        Ok(())
    }

    fn resync_from_disk(&self, slot: &mut Option<JournalEditor>) -> Result<(), AiError> {
        *slot = None;
        let refreshed = self.refresh(slot);
        if let Some(folder) = self.0.folder() {
            // Blocks re-run over what was just written.
            folder.forget_inputs();
        }
        refreshed
    }
}
