//! What an app supplies to host the assistant.
//!
//! The assistant never reaches into its host's internals. Everything it
//! needs from the app comes through [`AssistantHost`]: the prompt text, the
//! tool catalog, the app's docs, the open books, the editor, the settings
//! files and the keychain. A host implements the trait once, wraps itself in
//! a [`Host`], and merges [`routes`](crate::routes) into its router with
//! `Host: FromRef<AppState>`.
//!
//! Hosts own the policy; the assistant owns the mechanism. Where a host
//! may lack a capability (an editor, hledger, in-process report routes),
//! the method answers with the error the user should see.

use std::path::{Path, PathBuf};
use std::sync::{Arc, MutexGuard};

use ledgeline_core::hledger::Hledger;
use ledgeline_core::vault::{Vault, VaultPath};
use ledgeline_core::{Journal, JournalEditor};
use ledgeline_shell::locked_books::BookDirs;

use crate::AiSession;
use crate::config::Tier;
use crate::docs::Section;
use crate::error::AppError;
use crate::tools::Tool;

/// An app that hosts the assistant. Blocking methods are called from the
/// blocking pool, never from an async task directly.
pub trait AssistantHost: Send + Sync + 'static {
    // -- The app ----------------------------------------------------------

    /// The assistant's per-app state: sessions, discovery, saved reports.
    /// The host keeps one for its lifetime and shares it across clones.
    fn ai(&self) -> &AiSession;

    /// Where the undo history, saved reports and temp folders (scratch trees
    /// for proposal checks) of the open books go. Ask each time: other books
    /// may be open.
    fn book_dirs(&self) -> BookDirs;

    /// The host's system prompt text. The assistant assembles it with the
    /// tier, the tools offered and the books' facts.
    fn prompt(&self) -> &'static PromptText;

    /// The tools this app offers. Usually [`tools::catalog`](crate::tools::catalog),
    /// plus or minus the app's own.
    fn tools(&self) -> Vec<Arc<dyn Tool>>;

    /// The app's own manual, for `search_docs` and `read_doc`. The hledger
    /// manual is added by the assistant when hledger can run.
    fn app_docs(&self) -> Vec<Section>;

    /// The semaphore bounding the host's blocking work. The assistant's
    /// blocking jobs take a permit from it, so they share the host's budget.
    fn blocking_slots(&self) -> &'static tokio::sync::Semaphore;

    /// The host's own routes, unauthenticated, for the `ledgeline_report`
    /// tool's in-process `GET`s. A host without them answers 404 to every
    /// request (an empty router) and should leave that tool out.
    fn internal_router(&self) -> axum::Router;

    /// More facts about the open books for the system prompt, as `- …`
    /// lines after the shared ones (read tier and up; no amounts). None by
    /// default.
    fn extra_facts(&self) -> String {
        String::new()
    }

    // -- Settings -----------------------------------------------------------

    /// Browser mode: no settings file is read or written. The assistant
    /// keeps its `[ai]` profiles and saved reports in memory instead.
    fn is_browser(&self) -> bool;

    /// The global settings file's text (`ui-prefs.toml`), `None` when there
    /// is none. Holds the `[ai]` profiles. Blocking.
    fn global_settings_text(&self) -> Result<Option<String>, AppError>;

    /// Rewrite the global settings file with `edit`. Blocking.
    fn edit_global_settings_text(
        &self,
        edit: &dyn Fn(&str) -> Result<String, AppError>,
    ) -> Result<(), AppError>;

    /// The open books' own settings text (`ledgeline.toml`), if any. It may
    /// pick a profile or turn the assistant off. Blocking.
    fn ledger_settings_text(&self) -> Option<String>;

    /// Whether an approved proposal re-sorts the files it changed by date.
    fn auto_sort_journal(&self) -> bool;

    /// Where API keys are kept (the OS keychain).
    fn secrets(&self) -> Arc<dyn Secrets>;

    // -- The books ----------------------------------------------------------

    /// The books being served, read in one go so the journal and its
    /// storage always belong together.
    fn snapshot(&self) -> BooksSnapshot;

    /// `text` with the books' absolute paths rewritten to bare names.
    fn redact(&self, text: &str) -> String;

    /// The hledger this app would run, or why there is none.
    fn resolve_hledger(&self) -> Result<Hledger, AppError>;

    /// Which engine the assistant asks where both could answer: the native
    /// one (core's rules reader for a rules file it proposes, core's report
    /// engine for the `hledger` tool's reports) unless the user set the
    /// hidden `engine = "hledger"` preference, for comparing the two by hand.
    fn engine_preference(&self) -> ledgeline_core::import::engine::EnginePreference {
        ledgeline_core::import::engine::EnginePreference::Native
    }

    /// Whether a report the native engine answers is asked of hledger too
    /// (where hledger runs), each difference going to
    /// [`Self::engine_difference`]. For working on the native engine: the
    /// apps say yes in debug builds only.
    fn compare_engines(&self) -> bool {
        false
    }

    /// Note where the native engine and hledger answered one request
    /// differently ([`Self::compare_engines`]).
    fn engine_difference(&self, _report: &str) {}

    /// Lock the books' editor. `None` inside means editing is off.
    fn lock_editor(&self) -> Result<MutexGuard<'_, Option<JournalEditor>>, AppError>;

    /// The error for a host with no editor bound.
    fn editing_disabled(&self) -> AppError;

    /// Save the editor's changes and serve the saved journal. On failure the
    /// editor is reloaded from disk.
    fn save_and_publish(&self, slot: &mut Option<JournalEditor>) -> Result<(), AppError>;

    /// Drop unsaved edits: reload the editor from disk and serve that.
    fn resync_from_disk(&self, slot: &mut Option<JournalEditor>) -> Result<(), AppError>;
}

/// The editor in `slot`, or the host's "editing is off" error.
pub(crate) fn bound<'s>(
    host: &dyn AssistantHost,
    slot: &'s mut Option<JournalEditor>,
) -> Result<&'s mut JournalEditor, AppError> {
    slot.as_mut().ok_or_else(|| host.editing_disabled())
}

/// The host's prompt text. `version` is bumped when the meaning changes, so
/// eval results can be tied to the prompt they were measured with.
pub struct PromptText {
    pub version: u32,
    /// The app's name as the model and the user read it (`Ledgeline`): it
    /// fills `{app}` in the shared tools' descriptions and messages.
    pub app: &'static str,
    /// The id of the app's own manual (`ledgeline`): `search_docs` offers it
    /// by this name (`{docs}`), and its sections' ids start with it.
    pub docs: &'static str,
    /// Who the assistant is and the rules it keeps.
    pub base: &'static str,
    /// What the session's tier allows.
    pub tier: fn(Tier) -> &'static str,
    /// How to use the tools at a tier (only when tools are offered).
    pub guidance: fn(Tier) -> &'static str,
    /// Added when no hledger tool is offered (a device that can't run it).
    pub no_hledger: &'static str,
}

impl PromptText {
    /// `text` with `{app}` and `{docs}` filled in for this host.
    #[must_use]
    pub fn fill(&self, text: &str) -> String {
        text.replace("{app}", self.app).replace("{docs}", self.docs)
    }
}

/// The open books, as served.
#[derive(Clone)]
pub struct BooksSnapshot {
    /// The journal every read serves (generated postings applied).
    pub journal: Arc<Journal>,
    /// The journal as its files spell it.
    pub raw: Arc<Journal>,
    /// Where it lives, `None` with no books open.
    pub location: Option<Arc<Books>>,
}

impl BooksSnapshot {
    /// Where the books live.
    #[must_use]
    pub fn storage(&self) -> Option<Arc<Books>> {
        self.location.clone()
    }
}

/// Where the open books live: their vault and main file.
#[derive(Debug, Clone)]
pub struct Books {
    vault: Arc<dyn Vault>,
    main: VaultPath,
}

impl Books {
    #[must_use]
    pub fn new(vault: Arc<dyn Vault>, main: VaultPath) -> Self {
        Self { vault, main }
    }

    /// The vault every read and write of the books goes through.
    #[must_use]
    pub fn vault(&self) -> &Arc<dyn Vault> {
        &self.vault
    }

    /// The main journal file.
    #[must_use]
    pub fn main(&self) -> &VaultPath {
        &self.main
    }

    /// The main journal's folder: the root every tool is confined to.
    #[must_use]
    pub fn root_dir(&self) -> VaultPath {
        self.main.parent().unwrap_or_default()
    }

    /// The key the parse records for `path`.
    #[must_use]
    pub fn key(&self, path: &VaultPath) -> PathBuf {
        self.vault.key(path)
    }

    /// The vault path for a key the parse recorded, or `None` for a key
    /// outside this vault.
    #[must_use]
    pub fn path_of(&self, key: &Path) -> Option<VaultPath> {
        self.vault.vault_path(key).ok()
    }

    /// A real file system path for `path` (to hand to hledger), or `None`
    /// when the books aren't on a local file system.
    #[must_use]
    pub fn local_path(&self, path: &VaultPath) -> Option<PathBuf> {
        self.vault.local_path(path)
    }
}

/// A keychain for API keys, by item name. Errors are sentences for the user.
pub trait Secrets: Send + Sync {
    /// Whether the store can be used at all.
    ///
    /// # Errors
    /// Why not.
    fn check(&self) -> Result<(), String>;
    /// The secret kept under `item`, if any.
    ///
    /// # Errors
    /// The store could not be read.
    fn get(&self, item: &str) -> Result<Option<String>, String>;
    /// Keep `secret` under `item`.
    ///
    /// # Errors
    /// The store refused.
    fn set(&self, item: &str, secret: &str) -> Result<(), String>;
    /// Remove `item`; removing one that isn't there is not an error.
    ///
    /// # Errors
    /// The store refused.
    fn delete(&self, item: &str) -> Result<(), String>;
}

/// A host, as the routes and tools hold it: cheap to clone.
#[derive(Clone)]
pub struct Host(Arc<dyn AssistantHost>);

impl Host {
    #[must_use]
    pub fn new(host: Arc<dyn AssistantHost>) -> Self {
        Self(host)
    }
}

impl std::ops::Deref for Host {
    type Target = dyn AssistantHost;

    fn deref(&self) -> &Self::Target {
        &*self.0
    }
}
