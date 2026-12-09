//! Where the assistant's API keys live: the OS keychain, under the very
//! items Ledgeline uses (service `ledgeline.sync`, account
//! `ledgeline.sync.<item>`), so a hosted profile's key saved in one app works
//! in the other. Profiles themselves are the shared global `[ai]` settings.
//!
//! In browser mode (e2e) keys stay in memory. A build without `keychain`
//! has no store and says so; there is no plaintext fallback.
//!
//! The keyring code mirrors Ledgeline's `sync::secrets::KeyringStore`
//! (ledgeline-server), which Reporter can't depend on: one for the owner to
//! move into `ledgeline-shell`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use ledgeline_assistant::Secrets;

/// Ledgeline's keychain service: every item is stored under it.
const SERVICE: &str = "ledgeline.sync";

/// What a machine with no secure store is told.
const NO_SECURE_STORAGE: &str = "No secure storage available on this computer, so the \
     assistant can't keep an API key. On Linux, start a Secret Service such as GNOME Keyring or \
     KWallet, then try again.";

/// The account name an item is stored under (Ledgeline's `item_name`).
fn account(item: &str) -> String {
    format!("{SERVICE}.{item}")
}

/// The store for this process: memory in browser mode, else the keychain.
pub(crate) fn store(browser: bool) -> Arc<dyn Secrets> {
    static MEMORY: OnceLock<Arc<MemoryStore>> = OnceLock::new();
    // Tests never reach the real keychain.
    if browser || cfg!(test) {
        return MEMORY
            .get_or_init(|| Arc::new(MemoryStore::default()))
            .clone();
    }
    #[cfg(feature = "keychain")]
    {
        static KEYCHAIN: OnceLock<Arc<keyring::KeyringStore>> = OnceLock::new();
        KEYCHAIN.get_or_init(Default::default).clone()
    }
    #[cfg(not(feature = "keychain"))]
    {
        Arc::new(Unavailable)
    }
}

/// Keys in memory, for e2e: gone when the process exits.
#[derive(Default)]
pub(crate) struct MemoryStore {
    items: Mutex<HashMap<String, String>>,
}

impl Secrets for MemoryStore {
    fn check(&self) -> Result<(), String> {
        Ok(())
    }
    fn get(&self, item: &str) -> Result<Option<String>, String> {
        Ok(self
            .items
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&account(item))
            .cloned())
    }
    fn set(&self, item: &str, secret: &str) -> Result<(), String> {
        self.items
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(account(item), secret.to_string());
        Ok(())
    }
    fn delete(&self, item: &str) -> Result<(), String> {
        self.items
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&account(item));
        Ok(())
    }
}

/// No secure store in this build.
#[cfg(not(feature = "keychain"))]
struct Unavailable;

#[cfg(not(feature = "keychain"))]
impl Secrets for Unavailable {
    fn check(&self) -> Result<(), String> {
        Err(NO_SECURE_STORAGE.to_string())
    }
    fn get(&self, _item: &str) -> Result<Option<String>, String> {
        Err(NO_SECURE_STORAGE.to_string())
    }
    fn set(&self, _item: &str, _secret: &str) -> Result<(), String> {
        Err(NO_SECURE_STORAGE.to_string())
    }
    fn delete(&self, _item: &str) -> Result<(), String> {
        Ok(())
    }
}

#[cfg(feature = "keychain")]
mod keyring {
    use std::sync::{Arc, Mutex, PoisonError};

    use super::{NO_SECURE_STORAGE, SERVICE, Secrets, account};

    /// The OS keychain through `keyring-core` and the platform's store.
    #[derive(Default)]
    pub(crate) struct KeyringStore {
        /// Opened on first use; dropped on a platform failure so a store
        /// that wasn't running a minute ago is tried again.
        store: Mutex<Option<Arc<keyring_core::CredentialStore>>>,
    }

    fn open_native_store() -> keyring_core::Result<Arc<keyring_core::CredentialStore>> {
        #[cfg(target_os = "macos")]
        {
            Ok(apple_native_keyring_store::keychain::Store::new()?)
        }
        #[cfg(target_os = "linux")]
        {
            Ok(zbus_secret_service_keyring_store::Store::new()?)
        }
        #[cfg(windows)]
        {
            Ok(windows_native_keyring_store::Store::new()?)
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
        {
            Err(keyring_core::Error::NoDefaultStore)
        }
    }

    fn is_unavailable(error: &keyring_core::Error) -> bool {
        matches!(
            error,
            keyring_core::Error::NoStorageAccess(_)
                | keyring_core::Error::PlatformFailure(_)
                | keyring_core::Error::NoDefaultStore
        )
    }

    fn message(error: &keyring_core::Error) -> String {
        if is_unavailable(error) {
            NO_SECURE_STORAGE.to_string()
        } else {
            format!("The keychain refused: {error}")
        }
    }

    impl KeyringStore {
        fn run<T>(
            &self,
            item: &str,
            op: impl FnOnce(&keyring_core::Entry) -> keyring_core::Result<T>,
        ) -> Result<keyring_core::Result<T>, String> {
            let store = {
                let mut slot = self.store.lock().unwrap_or_else(PoisonError::into_inner);
                match slot.as_ref() {
                    Some(store) => Arc::clone(store),
                    None => {
                        let store = open_native_store().map_err(|e| message(&e))?;
                        *slot = Some(Arc::clone(&store));
                        store
                    }
                }
            };
            let entry = keyring_core::Entry::new_in_store(&store, SERVICE, &account(item))
                .map_err(|e| message(&e))?;
            let result = op(&entry);
            if let Err(error) = &result
                && is_unavailable(error)
            {
                *self.store.lock().unwrap_or_else(PoisonError::into_inner) = None;
            }
            Ok(result)
        }
    }

    impl Secrets for KeyringStore {
        fn check(&self) -> Result<(), String> {
            match self.run("probe", keyring_core::Entry::get_password)? {
                Ok(_) | Err(keyring_core::Error::NoEntry) => Ok(()),
                Err(error) => Err(message(&error)),
            }
        }
        fn get(&self, item: &str) -> Result<Option<String>, String> {
            match self.run(item, keyring_core::Entry::get_password)? {
                Ok(secret) => Ok(Some(secret)),
                Err(keyring_core::Error::NoEntry) => Ok(None),
                Err(error) => Err(message(&error)),
            }
        }
        fn set(&self, item: &str, secret: &str) -> Result<(), String> {
            self.run(item, |entry| entry.set_password(secret))?
                .map_err(|e| message(&e))
        }
        fn delete(&self, item: &str) -> Result<(), String> {
            match self.run(item, keyring_core::Entry::delete_credential)? {
                Ok(()) | Err(keyring_core::Error::NoEntry) => Ok(()),
                Err(error) => Err(message(&error)),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn items_are_ledgelines() {
        assert_eq!(account("ai.openai"), "ledgeline.sync.ai.openai");
    }

    #[test]
    fn memory_keeps_and_forgets() {
        let store = MemoryStore::default();
        store.set("ai.x", "k").expect("set");
        assert_eq!(store.get("ai.x").expect("get").as_deref(), Some("k"));
        store.delete("ai.x").expect("delete");
        assert_eq!(store.get("ai.x").expect("get"), None);
    }
}
