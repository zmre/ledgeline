//! The IMAP password: one OS keychain item per configured account, service
//! [`SERVICE`], account = the config's account name. The same keyring 4
//! stores as ledgeline-server's bank sync (`sync::secrets`). **There is no
//! plaintext fallback**: no keychain, no fetch.
//!
//! The password is a [`Password`], whose `Debug` is redacted; nothing here
//! logs it or puts it in an error.

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex, PoisonError};

/// The keychain service every item is stored under.
pub const SERVICE: &str = "ledgeline.apple-email-import";

/// An IMAP password. `Debug` never shows it.
#[derive(Clone, PartialEq, Eq)]
pub struct Password(String);

impl Password {
    #[must_use]
    pub fn new(secret: impl Into<String>) -> Self {
        Password(secret.into())
    }

    /// The secret itself, for the IMAP `LOGIN` and the keychain only.
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Password {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Password(<redacted>)")
    }
}

/// Why the store could not answer. Never carries the secret.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SecretError {
    #[error(
        "no secure storage on this computer (on Linux, start a Secret Service such as GNOME Keyring or KWallet)"
    )]
    Unavailable,
    #[error("the keychain refused: {0}")]
    Failed(String),
}

/// One secret per account name.
pub trait SecretStore {
    /// # Errors
    /// The store could not be read.
    fn get(&self, account: &str) -> Result<Option<Password>, SecretError>;
    /// # Errors
    /// The store refused.
    fn set(&self, account: &str, password: &Password) -> Result<(), SecretError>;
}

/// Secrets in memory, for tests.
#[derive(Default)]
pub struct MemoryStore {
    items: Mutex<HashMap<String, Password>>,
}

impl SecretStore for MemoryStore {
    fn get(&self, account: &str) -> Result<Option<Password>, SecretError> {
        Ok(self
            .items
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(account)
            .cloned())
    }

    fn set(&self, account: &str, password: &Password) -> Result<(), SecretError> {
        self.items
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(account.to_string(), password.clone());
        Ok(())
    }
}

/// The OS keychain through `keyring-core` and the platform's native store.
pub struct KeyringStore {
    store: Arc<keyring_core::CredentialStore>,
}

impl KeyringStore {
    /// The platform's native store.
    ///
    /// # Errors
    /// [`SecretError::Unavailable`] when there is none.
    pub fn open() -> Result<Self, SecretError> {
        open_native_store()
            .map(|store| KeyringStore { store })
            .map_err(keyring_error)
    }

    /// A keychain over a given store (tests hand in `keyring_core::mock`).
    #[must_use]
    pub fn with_store(store: Arc<keyring_core::CredentialStore>) -> Self {
        KeyringStore { store }
    }

    fn entry(&self, account: &str) -> Result<keyring_core::Entry, SecretError> {
        keyring_core::Entry::new_in_store(&self.store, SERVICE, account).map_err(keyring_error)
    }
}

impl SecretStore for KeyringStore {
    fn get(&self, account: &str) -> Result<Option<Password>, SecretError> {
        match self.entry(account)?.get_password() {
            Ok(secret) => Ok(Some(Password(secret))),
            Err(keyring_core::Error::NoEntry) => Ok(None),
            Err(error) => Err(keyring_error(error)),
        }
    }

    fn set(&self, account: &str, password: &Password) -> Result<(), SecretError> {
        self.entry(account)?
            .set_password(password.expose())
            .map_err(keyring_error)
    }
}

/// The platform's native store, as in ledgeline-server.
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

/// The keyring error as ours. Its `Display` never includes the secret.
fn keyring_error(error: keyring_core::Error) -> SecretError {
    match error {
        keyring_core::Error::NoStorageAccess(_)
        | keyring_core::Error::PlatformFailure(_)
        | keyring_core::Error::NoDefaultStore => SecretError::Unavailable,
        other => SecretError::Failed(other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passwords_never_debug_print() {
        let password = Password::new("hunter2");
        assert_eq!(format!("{password:?}"), "Password(<redacted>)");
    }

    #[test]
    fn items_use_the_service_and_the_account_name() {
        let raw: Arc<keyring_core::CredentialStore> =
            keyring_core::mock::Store::new().expect("mock store");
        let store = KeyringStore::with_store(Arc::clone(&raw));
        assert_eq!(store.get("proton"), Ok(None));
        store
            .set("proton", &Password::new("bridge-pw"))
            .expect("set");
        let entry =
            keyring_core::Entry::new_in_store(&raw, "ledgeline.apple-email-import", "proton")
                .expect("entry");
        assert_eq!(entry.get_password().expect("get"), "bridge-pw");
        assert_eq!(store.get("proton"), Ok(Some(Password::new("bridge-pw"))));
        assert_eq!(store.get("gmail"), Ok(None));
    }

    #[test]
    fn the_memory_store_round_trips() {
        let store = MemoryStore::default();
        store.set("a", &Password::new("x")).expect("set");
        assert_eq!(store.get("a"), Ok(Some(Password::new("x"))));
        assert_eq!(store.get("b"), Ok(None));
    }
}
