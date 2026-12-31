//! The assistant, shared by Ledgeline's apps: a chat
//! panel that answers hledger and app questions, reads the books through a small fixed set of tools,
//! and proposes changes the user approves.
//!
//! # Off means absent
//!
//! With no usable provider profile, `GET /api/ai/status` says so and the SPA
//! shows nothing about the assistant outside Settings.
//!
//! # Where things are
//!
//! - [`config`] — provider profiles in `ui-prefs.toml [ai]`, the ledger's
//!   `[ai]` override, local/hosted classification, data access tiers;
//! - [`provider`] — the [`ChatProvider`](provider::ChatProvider) seam over
//!   `genai`, and a scripted fake;
//! - [`discover`] — what a server says about its models;
//! - [`docs`] — the hledger and Ledgeline manuals, split and searched offline;
//! - [`session`] — a conversation: transcript, event log, cancel (memory only);
//! - [`agent`] — the loop: send, stream, dispatch tools, within limits;
//! - [`tools`] — the fixed tool catalog, each with its tier;
//! - [`datasets`] — tool results as typed tables with exact amounts;
//! - [`transform`] — deterministic dataset operations (filter, group, pivot…);
//! - [`verify`] — marks numbers in an answer that no tool supplied;
//! - [`proposal`] — typed edits staged on a copy of the books and checked;
//! - [`changeset`] — approval, and undo from kept pre-images;
//! - [`recipes`] — saved reports: a result's recipe, run again without the model;
//! - [`prompt`] — the system prompt, from the host's text;
//! - [`api`] — the `/api/ai/*` routes;
//! - [`host`] — what an app supplies: [`AssistantHost`].
//!
//! # Trust
//!
//! - Profiles come from the user's own global config only. The ledger's
//!   `ledgeline.toml` (untrusted: it travels with the books) may pick one of
//!   them or turn the assistant off, nothing more.
//! - API keys live in the OS keychain, never in a file, never in a response.
//! - The model never reaches the machine: there is no shell, no file system
//!   and no network tool. Every tool is a Rust function behind the same
//!   checks as the rest of the server.

pub(crate) mod agent;
pub(crate) mod api;
pub(crate) mod attach;
pub(crate) mod changeset;
pub mod config;
pub(crate) mod datasets;
pub(crate) mod discover;
pub mod docs;
pub mod error;
pub mod files;
pub mod host;
pub mod prompt;
pub(crate) mod proposal;
pub mod provider;
pub(crate) mod recipes;
pub mod session;
#[cfg(test)]
mod testing;
pub mod tools;
pub(crate) mod transform;
pub(crate) mod verify;

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use config::{AiConfig, LedgerAi, ProfileId};
use discover::Discovery;
use provider::{GenaiFactory, ProviderFactory};

use crate::error::AppError;

pub use api::routes;
pub use changeset::DIR as UNDO_DIR;
pub use error::AppError as AiError;
pub use host::{AssistantHost, Books, BooksSnapshot, Host, PromptText, Secrets};

/// The assistant's per-app state. The host keeps one and shares it across
/// its clones ([`AssistantHost::ai`]).
pub struct AiSession {
    /// Builds a model client for a profile: `genai` unless a test swaps it.
    factory: Arc<dyn ProviderFactory>,
    /// For [`discover`], with its short timeouts.
    discovery_http: provider::Http,
    /// In browser mode (the e2e harness) `ui-prefs.toml` is never touched,
    /// so `[ai]` is kept here for the life of the process instead.
    memory_global: Mutex<String>,
    /// The last discovery per profile, for status and the tool budget.
    discovered: Mutex<HashMap<ProfileId, Discovery>>,
    /// Open conversations, in memory only.
    sessions: session::Sessions,
    /// Saved-report runs: their datasets, apart from chats so a run
    /// never pushes a conversation out.
    reports: session::Sessions,
    /// Browser mode's saved reports file text (nothing is written then).
    recipes_memory: Mutex<String>,
    /// Held while the saved reports file is rewritten.
    recipes_lock: Mutex<()>,
    /// The model is a script: no discovery request is made.
    scripted: bool,
    /// The docs index, built on first use.
    docs: Mutex<Option<Arc<docs::DocIndex>>>,
    /// Nothing serves a model on this device's loopback (the iOS app), so
    /// loopback profiles are skipped and can't be saved or discovered.
    no_loopback: AtomicBool,
}

impl Default for AiSession {
    fn default() -> Self {
        Self {
            factory: Arc::new(GenaiFactory::new(provider::http_client())),
            discovery_http: discover::client(),
            memory_global: Mutex::default(),
            discovered: Mutex::default(),
            sessions: session::Sessions::default(),
            reports: session::Sessions::default(),
            recipes_memory: Mutex::default(),
            recipes_lock: Mutex::default(),
            scripted: false,
            docs: Mutex::default(),
            no_loopback: AtomicBool::new(false),
        }
    }
}

impl AiSession {
    /// A session whose every model is `provider`, which also skips
    /// discovery: the capabilities are a capable local model's.
    #[cfg(any(test, feature = "test-fakes"))]
    pub fn scripted(provider: Arc<provider::ScriptedProvider>) -> Self {
        Self {
            factory: Arc::new(provider::ScriptedFactory(provider)),
            scripted: true,
            ..Self::default()
        }
    }

    /// Whether loopback profiles are unusable here (the iOS app).
    pub fn no_loopback(&self) -> bool {
        self.no_loopback.load(Ordering::Relaxed)
    }

    pub fn set_no_loopback(&self, no_loopback: bool) {
        self.no_loopback.store(no_loopback, Ordering::Relaxed);
    }

    pub(crate) fn factory(&self) -> &Arc<dyn ProviderFactory> {
        &self.factory
    }

    /// End every conversation and forget what was read for them: the books
    /// they were about were closed.
    pub fn close_all(&self) {
        self.sessions.clear();
        self.reports.clear();
    }

    pub(crate) fn sessions(&self) -> &session::Sessions {
        &self.sessions
    }

    /// Saved-report runs, kept like conversations but never chatted with.
    pub(crate) fn reports(&self) -> &session::Sessions {
        &self.reports
    }

    pub(crate) fn recipes_memory(&self) -> std::sync::MutexGuard<'_, String> {
        self.recipes_memory
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn recipes_lock(&self) -> std::sync::MutexGuard<'_, ()> {
        self.recipes_lock
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// The docs index: the host's own docs, plus the manual of the hledger
    /// this machine would run, when there is one. Built once per session.
    /// Blocking (runs `hledger help`).
    pub(crate) fn docs(&self, host: &dyn AssistantHost) -> Arc<docs::DocIndex> {
        let mut cached = self.docs.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(index) = cached.as_ref() {
            return index.clone();
        }
        let manual = host
            .resolve_hledger()
            .ok()
            .and_then(|hledger| hledger.manual().ok())
            .filter(ledgeline_core::hledger::Output::success)
            .map(|output| output.stdout_lossy())
            // Only the man-page manual: a quick reference or topic list (what
            // `help` prints when a version changes its arguments) is not docs.
            .filter(|text| text.contains("HLEDGER(1)"))
            .map(|text| docs::split_hledger_manual(&text))
            .unwrap_or_default();
        let index = Arc::new(docs::DocIndex::new(
            manual
                .into_iter()
                .chain(host.app_docs())
                .chain(proposal::input::reference(host.prompt().docs))
                .collect(),
        ));
        *cached = Some(index.clone());
        index
    }

    pub(crate) fn discovered(&self, id: &ProfileId) -> Option<Discovery> {
        if self.scripted {
            return Some(Discovery {
                reachable: true,
                checked: true,
                capabilities: provider::Capabilities {
                    tools: true,
                    vision: true,
                    context_window: Some(32_768),
                },
                ..Discovery::default()
            });
        }
        self.discovered
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(id)
            .cloned()
    }

    fn remember(&self, id: ProfileId, discovery: Discovery) {
        self.discovered
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(id, discovery);
    }

    fn forget(&self, id: &ProfileId) {
        self.discovered
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(id);
    }
}

/// The global `[ai]` text: the file's, or the session's in browser mode.
/// Blocking (file I/O).
fn global_text(state: &Host) -> Result<String, AppError> {
    if state.is_browser() {
        return Ok(state
            .ai()
            .memory_global
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone());
    }
    Ok(state.global_settings_text()?.unwrap_or_default())
}

/// Rewrite the global `[ai]` text with `edit`. Blocking (file I/O).
fn edit_global(
    state: &Host,
    edit: impl Fn(&str) -> Result<String, AppError>,
) -> Result<(), AppError> {
    if state.is_browser() {
        let mut memory = state
            .ai()
            .memory_global
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        *memory = edit(&memory)?;
        return Ok(());
    }
    state.edit_global_settings_text(&edit)
}

/// The profiles, as configured, less any this device can't reach (see
/// [`AiConfig::without_loopback`]). Blocking.
pub(crate) fn load_config(state: &Host) -> Result<AiConfig, AppError> {
    let config = global_text(state).map(|text| AiConfig::from_global_text(&text))?;
    Ok(if state.ai().no_loopback() {
        config.without_loopback()
    } else {
        config
    })
}

/// Refuse an endpoint on loopback where nothing serves one (the iOS app).
pub(crate) fn reachable_here(state: &Host, url: &reqwest::Url) -> Result<(), AppError> {
    if state.ai().no_loopback() && config::is_loopback(url) {
        return Err(AppError::BadRequest(format!(
            "this server {}",
            config::LOOPBACK_ON_DEVICE
        )));
    }
    Ok(())
}

/// What the open ledger's `ledgeline.toml` says. An unusable file says
/// nothing. Blocking.
pub(crate) fn load_ledger(state: &Host) -> LedgerAi {
    state
        .ledger_settings_text()
        .map(|text| LedgerAi::from_ledger_text(&text))
        .unwrap_or_default()
}
