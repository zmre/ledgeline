//! Where the assistant's API keys live: the OS keychain, under the very
//! items Ledgeline uses (service `ledgeline.sync`, account
//! `ledgeline.sync.<item>`), so a hosted profile's key saved in one app works
//! in the other. Profiles themselves are the shared global `[ai]` settings.
//!
//! The store is bank sync's own ([`ledgeline_sync::runner::secrets`]), the
//! one Ledgeline keeps both bank connections and assistant keys in; this
//! module only adapts it to the assistant's [`Secrets`] and words a missing
//! keychain for the assistant.
//!
//! In browser mode (e2e) and in tests keys stay in memory. A build without
//! `keychain` has no store and says so; there is no plaintext fallback.

use std::sync::{Arc, OnceLock};

use ledgeline_assistant::Secrets;
use ledgeline_sync::runner::secrets::{self, SecretError, SecretStore};

/// What a machine with no secure store is told.
const NO_SECURE_STORAGE: &str = "No secure storage available on this computer, so the \
     assistant can't keep an API key. On Linux, start a Secret Service such as GNOME Keyring or \
     KWallet, then try again.";

/// The store for this process: memory in browser mode, else the keychain.
pub(crate) fn store(browser: bool) -> Arc<dyn Secrets> {
    static MEMORY: OnceLock<Arc<Keychain>> = OnceLock::new();
    static KEYCHAIN: OnceLock<Arc<Keychain>> = OnceLock::new();
    // Tests never reach the real keychain.
    let slot = if browser || cfg!(test) {
        MEMORY.get_or_init(|| Arc::new(Keychain(Arc::new(secrets::MemoryStore::new()))))
    } else {
        KEYCHAIN.get_or_init(|| Arc::new(Keychain(secrets::default_store())))
    };
    Arc::clone(slot) as Arc<dyn Secrets>
}

/// Bank sync's store as the assistant's.
struct Keychain(Arc<dyn SecretStore>);

/// The sentence for `error`: a missing keychain in the assistant's words,
/// anything else as the store said it.
fn message(error: &SecretError) -> String {
    match error {
        SecretError::Unavailable(_) => NO_SECURE_STORAGE.to_string(),
        other => other.to_string(),
    }
}

impl Secrets for Keychain {
    fn check(&self) -> Result<(), String> {
        self.0.check().map_err(|e| message(&e))
    }
    fn get(&self, item: &str) -> Result<Option<String>, String> {
        self.0.get(item).map_err(|e| message(&e))
    }
    fn set(&self, item: &str, secret: &str) -> Result<(), String> {
        self.0.set(item, secret).map_err(|e| message(&e))
    }
    fn delete(&self, item: &str) -> Result<(), String> {
        self.0.delete(item).map_err(|e| message(&e))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn items_are_ledgelines() {
        assert_eq!(secrets::item_name("ai.openai"), "ledgeline.sync.ai.openai");
    }

    #[test]
    fn memory_keeps_and_forgets() {
        let store = Keychain(Arc::new(secrets::MemoryStore::new()));
        store.set("ai.x", "k").expect("set");
        assert_eq!(store.get("ai.x").expect("get").as_deref(), Some("k"));
        store.delete("ai.x").expect("delete");
        assert_eq!(store.get("ai.x").expect("get"), None);
    }

    #[test]
    fn a_missing_keychain_is_said_for_the_assistant() {
        let store = Keychain(Arc::new(secrets::UnavailableStore));
        assert_eq!(store.check(), Err(NO_SECURE_STORAGE.to_string()));
    }
}
