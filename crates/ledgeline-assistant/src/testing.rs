//! A bare host for the crate's own tests: empty books, no editor, no
//! hledger, no settings files, no keychain. [`books_host`] opens real books
//! from a folder, with an hledger and the engine preference of the test's
//! choosing.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use ledgeline_core::hledger::Hledger;
use ledgeline_core::import::engine::EnginePreference;
use ledgeline_core::vault::{LocalVault, Vault, VaultPath};
use ledgeline_core::{Journal, JournalEditor};
use ledgeline_shell::AppDirs;
use ledgeline_shell::locked_books::BookDirs;

use crate::docs::Section;
use crate::error::AppError;
use crate::tools::Tool;
use crate::{AiSession, AssistantHost, Books, BooksSnapshot, Host, PromptText, Secrets};

pub(crate) struct TestHost {
    ai: AiSession,
    dirs: AppDirs,
    journal: Arc<Journal>,
    location: Option<Arc<Books>>,
    /// The hledger binary to resolve, `None` for none.
    hledger: Option<PathBuf>,
    engine: EnginePreference,
    editor: Mutex<Option<JournalEditor>>,
    /// Where engine differences go when the host compares engines; `None`
    /// for a host that doesn't.
    differences: Option<Differences>,
}

/// The engine differences a comparing host ([`comparing_books_host`]) was
/// told of.
pub(crate) type Differences = Arc<Mutex<Vec<String>>>;

static PROMPT: PromptText = PromptText {
    version: 0,
    app: "Testapp",
    docs: "testapp",
    base: "test",
    tier: |_| "",
    guidance: |_| "",
    no_hledger: "",
};

struct NoSecrets;

impl Secrets for NoSecrets {
    fn check(&self) -> Result<(), String> {
        Err("no keychain in tests".to_string())
    }
    fn get(&self, _: &str) -> Result<Option<String>, String> {
        Ok(None)
    }
    fn set(&self, _: &str, _: &str) -> Result<(), String> {
        Err("no keychain in tests".to_string())
    }
    fn delete(&self, _: &str) -> Result<(), String> {
        Ok(())
    }
}

/// A host over an empty journal.
pub(crate) fn host() -> Host {
    Host::new(Arc::new(TestHost {
        ai: AiSession::default(),
        dirs: AppDirs::under(std::env::temp_dir().join("ledgeline-assistant-tests")),
        journal: Arc::new(ledgeline_core::parse_journal("", "").expect("empty journal")),
        location: None,
        hledger: None,
        engine: EnginePreference::Native,
        editor: Mutex::new(None),
        differences: None,
    }))
}

/// A host over the books whose main journal is `main` (a file on disk),
/// parsed as a host parses them: each `include` read through the folder's
/// vault. `hledger` is the binary it resolves, if any.
pub(crate) fn books_host(main: &Path, hledger: Option<PathBuf>, engine: EnginePreference) -> Host {
    books_host_with(main, hledger, engine, None)
}

/// [`books_host`] with the native engine preferred, on a host that compares
/// the engines as a debug build does, and the differences it is told of.
pub(crate) fn comparing_books_host(main: &Path, hledger: Option<PathBuf>) -> (Host, Differences) {
    let differences = Differences::default();
    let host = books_host_with(
        main,
        hledger,
        EnginePreference::Native,
        Some(differences.clone()),
    );
    (host, differences)
}

fn books_host_with(
    main: &Path,
    hledger: Option<PathBuf>,
    engine: EnginePreference,
    differences: Option<Differences>,
) -> Host {
    let folder = main.parent().expect("the journal is in a folder");
    let vault: Arc<dyn Vault> = Arc::new(LocalVault::new(folder));
    let name = main
        .file_name()
        .and_then(|name| name.to_str())
        .expect("a file name");
    let main = VaultPath::new(name).expect("a vault path");
    let parsed = ledgeline_core::parse::parse_journal_in(&*vault, &main, &HashMap::new())
        .unwrap_or_else(|error| panic!("the books parse: {error}"));
    Host::new(Arc::new(TestHost {
        ai: AiSession::default(),
        dirs: AppDirs::under(folder.join(".app")),
        journal: Arc::new(parsed.journal),
        location: Some(Arc::new(Books::new(vault, main))),
        hledger,
        engine,
        editor: Mutex::new(None),
        differences,
    }))
}

/// A read-tier chat session on a scripted model that never answers, for
/// calling tools directly.
pub(crate) fn session() -> Arc<crate::session::ChatSession> {
    use crate::config::{Profile, ProfileId, ProfileInput};
    let profile = Profile::check(
        ProfileId::parse("t").expect("id"),
        &ProfileInput {
            name: "T".into(),
            kind: "openai-compatible".into(),
            url: Some("http://127.0.0.1:1/v1".into()),
            model: "m".into(),
            access: Some("read".into()),
            ..ProfileInput::default()
        },
    )
    .expect("profile");
    Arc::new(crate::session::ChatSession::new(
        profile,
        crate::provider::Capabilities::default(),
        Arc::new(crate::provider::ScriptedProvider::default()),
    ))
}

impl AssistantHost for TestHost {
    fn ai(&self) -> &AiSession {
        &self.ai
    }
    fn book_dirs(&self) -> BookDirs {
        BookDirs::of_app(&self.dirs)
    }
    fn prompt(&self) -> &'static PromptText {
        &PROMPT
    }
    fn tools(&self) -> Vec<Arc<dyn Tool>> {
        crate::tools::catalog()
    }
    fn app_docs(&self) -> Vec<Section> {
        Vec::new()
    }
    fn blocking_slots(&self) -> &'static tokio::sync::Semaphore {
        static SLOTS: OnceLock<tokio::sync::Semaphore> = OnceLock::new();
        SLOTS.get_or_init(|| tokio::sync::Semaphore::new(4))
    }
    fn internal_router(&self) -> axum::Router {
        axum::Router::new()
    }
    fn is_browser(&self) -> bool {
        true
    }
    fn global_settings_text(&self) -> Result<Option<String>, AppError> {
        Ok(None)
    }
    fn edit_global_settings_text(
        &self,
        _: &dyn Fn(&str) -> Result<String, AppError>,
    ) -> Result<(), AppError> {
        Err(AppError::Unavailable("no settings in tests".to_string()))
    }
    fn ledger_settings_text(&self) -> Option<String> {
        None
    }
    fn auto_sort_journal(&self) -> bool {
        false
    }
    fn secrets(&self) -> Arc<dyn Secrets> {
        Arc::new(NoSecrets)
    }
    fn snapshot(&self) -> BooksSnapshot {
        BooksSnapshot {
            journal: self.journal.clone(),
            raw: self.journal.clone(),
            location: self.location.clone(),
        }
    }
    fn redact(&self, text: &str) -> String {
        text.to_string()
    }
    fn resolve_hledger(&self) -> Result<Hledger, AppError> {
        let none = |why: String| AppError::BadRequest(why);
        let path = self
            .hledger
            .clone()
            .ok_or_else(|| none("no hledger in tests".to_string()))?;
        Hledger::resolve([path]).map_err(|error| none(error.to_string()))
    }
    fn engine_preference(&self) -> EnginePreference {
        self.engine
    }
    fn compare_engines(&self) -> bool {
        self.differences.is_some()
    }
    fn engine_difference(&self, report: &str) {
        if let Some(differences) = &self.differences {
            differences
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(report.to_string());
        }
    }
    fn lock_editor(&self) -> Result<MutexGuard<'_, Option<JournalEditor>>, AppError> {
        Ok(self.editor.lock().unwrap_or_else(PoisonError::into_inner))
    }
    fn editing_disabled(&self) -> AppError {
        AppError::EditingDisabled("editing is not enabled".to_string())
    }
    fn save_and_publish(&self, _: &mut Option<JournalEditor>) -> Result<(), AppError> {
        Err(self.editing_disabled())
    }
    fn resync_from_disk(&self, _: &mut Option<JournalEditor>) -> Result<(), AppError> {
        Ok(())
    }
}
