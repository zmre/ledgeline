//! Where a bank connection's credential lives (plan 43 §3.6): the OS keychain,
//! one item per connection, keyed `ledgeline.sync.<connection id>`.
//!
//! The item holds the SimpleFIN **access URL**, credentials and host included.
//! Keeping the host in the keychain rather than in `ledgeline.toml` is the
//! point: that file travels with a cloned repository, and a hostile one must
//! never be able to send a stored credential to a server of its choosing.
//!
//! Three stores sit behind [`SecretStore`]:
//!
//! - [`KeyringStore`] — the real one, through `keyring-core` and the
//!   platform's native store (the `keychain` feature, on by default for the
//!   desktop builds);
//! - [`MemoryStore`] — a map in memory, for tests and the e2e fake bridge;
//! - [`UnavailableStore`] — what a build without a keychain gets. Connecting is
//!   refused with a `setup` problem. **There is no plaintext fallback**, on any
//!   platform.
//!
//! The secret is handled as a plain `String` only at this boundary; callers
//! parse it straight into an `AccessUrl`, whose `Debug`/`Display` redact it.
//! Nothing here logs, formats or returns the value in an error.

use std::collections::HashMap;
#[cfg(feature = "keychain")]
use std::sync::Arc;
use std::sync::{Mutex, PoisonError};

/// The keychain service name every item is stored under.
pub(crate) const SERVICE: &str = "ledgeline.sync";

/// Why the store could not answer. Never carries the secret.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SecretError {
    /// There is no secure store on this machine (no keychain, no Secret
    /// Service running, or a build without one).
    #[error("{0}")]
    Unavailable(String),
    /// The store is there but refused or failed this operation.
    #[error("{0}")]
    Failed(String),
}

/// The sentence a missing keychain is reported with, in the wizard and in
/// `setup` problems.
pub(crate) const NO_SECURE_STORAGE: &str = "No secure storage available on this computer, so \
     Ledgeline can't keep a bank connection. On Linux, start a Secret Service such as GNOME \
     Keyring or KWallet, then try again.";

/// A place to keep one secret per connection.
///
/// Blocking: the macOS Keychain and the Secret Service are synchronous calls
/// that may wait on the user (an unlock prompt). Callers run them on the
/// blocking pool, never on an async worker.
pub trait SecretStore: Send + Sync {
    /// Whether the store can be used at all. Probed before a claim, so a
    /// one-time setup token is never spent on a machine that cannot keep the
    /// access URL it is exchanged for.
    ///
    /// # Errors
    /// [`SecretError::Unavailable`] with a sentence for the user.
    fn check(&self) -> Result<(), SecretError>;

    /// The secret for `connection`, or `None` when there is none on this
    /// machine.
    ///
    /// # Errors
    /// [`SecretError`] when the store could not be read.
    fn get(&self, connection: &str) -> Result<Option<String>, SecretError>;

    /// Store (or replace) the secret for `connection`.
    ///
    /// # Errors
    /// [`SecretError`] when the store refused.
    fn set(&self, connection: &str, secret: &str) -> Result<(), SecretError>;

    /// Remove the secret for `connection`. Removing one that is not there is
    /// not an error.
    ///
    /// # Errors
    /// [`SecretError`] when the store refused.
    fn delete(&self, connection: &str) -> Result<(), SecretError>;
}

/// The account name an item is stored under: the connection id, which
/// `feeds::config` restricts to `[A-Za-z0-9_-]{1,64}`.
pub(crate) fn item_name(connection: &str) -> String {
    format!("{SERVICE}.{connection}")
}

/// Secrets in memory, for tests and the fake bridge. Lost when the process
/// exits, which is exactly what a test wants.
#[derive(Default)]
pub struct MemoryStore {
    items: Mutex<HashMap<String, String>>,
}

impl MemoryStore {
    /// An empty store.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether an item exists for `connection` (tests check removal).
    #[must_use]
    pub fn contains(&self, connection: &str) -> bool {
        self.items
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains_key(&item_name(connection))
    }
}

impl SecretStore for MemoryStore {
    fn check(&self) -> Result<(), SecretError> {
        Ok(())
    }

    fn get(&self, connection: &str) -> Result<Option<String>, SecretError> {
        Ok(self
            .items
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&item_name(connection))
            .cloned())
    }

    fn set(&self, connection: &str, secret: &str) -> Result<(), SecretError> {
        self.items
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(item_name(connection), secret.to_string());
        Ok(())
    }

    fn delete(&self, connection: &str) -> Result<(), SecretError> {
        self.items
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&item_name(connection));
        Ok(())
    }
}

/// A store that never works: a build with no keychain.
#[derive(Default)]
pub struct UnavailableStore;

impl SecretStore for UnavailableStore {
    fn check(&self) -> Result<(), SecretError> {
        Err(SecretError::Unavailable(NO_SECURE_STORAGE.to_string()))
    }

    fn get(&self, _connection: &str) -> Result<Option<String>, SecretError> {
        Ok(None)
    }

    fn set(&self, _connection: &str, _secret: &str) -> Result<(), SecretError> {
        self.check()
    }

    fn delete(&self, _connection: &str) -> Result<(), SecretError> {
        Ok(())
    }
}

/// The OS keychain, through `keyring-core` and the platform's native store.
///
/// On macOS the item is a generic password in the login keychain, which does
/// not sync through iCloud: a second Mac opening the same ledger reads "Not
/// connected on this computer" and needs its own setup token. That is the
/// safer default, and the plan accepts it.
///
/// # Items written by keyring 3
///
/// Until 2026-11 this went through the `keyring` 3 crate. Its items are the
/// very items the keyring 4 stores look up; nothing is copied or renamed:
///
/// - macOS: a generic password in the login keychain (legacy keychain API),
///   service `ledgeline.sync`, account `ledgeline.sync.<id>`, in both.
/// - Windows: a generic credential with target name `<account>.<service>` and
///   a UTF-16LE blob, in both.
/// - Linux: keyring 3 wrote attributes `service`, `username`, `target=default`
///   and `application=rust-keyring`; keyring 4 searches on `service` and
///   `username` only, so it finds the old item and updates it in place. Items
///   it creates lack `target`, which keyring 3's fallback search (default
///   collection, no `target`) still finds, so a downgrade reads them.
/// - iOS: a generic password, service and account as above. keyring 3 wrote
///   it with no access-control object; keyring 4's protected store attaches
///   one ("when unlocked", the class the old item already had) on write.
///   Reads, in-place updates and deletes work on either kind of item, both
///   ways (checked 2026-11-30 in the iOS 27 simulator).
///
/// The macOS case was checked live the same day (keyring 3.6.3 and keyring 4
/// writing, reading and deleting each other's throwaway item). The
/// `legacy_items_*` tests below pin the service and account names, which are
/// the whole of the contract.
#[cfg(feature = "keychain")]
#[derive(Default)]
pub struct KeyringStore {
    /// The native store, opened on first use. Only a store that opened is
    /// kept, and a platform failure drops it: a Secret Service that was not
    /// running a minute ago may be now.
    store: Mutex<Option<Arc<keyring_core::CredentialStore>>>,
}

#[cfg(feature = "keychain")]
impl KeyringStore {
    /// A keychain over a given store (tests hand in `keyring_core::mock`).
    #[cfg(test)]
    fn with_store(store: Arc<keyring_core::CredentialStore>) -> Self {
        Self {
            store: Mutex::new(Some(store)),
        }
    }

    fn store(&self) -> Result<Arc<keyring_core::CredentialStore>, SecretError> {
        let mut slot = self.store.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(store) = slot.as_ref() {
            return Ok(Arc::clone(store));
        }
        let store = open_native_store().map_err(keyring_error)?;
        *slot = Some(Arc::clone(&store));
        Ok(store)
    }

    /// Run one operation on `connection`'s item. The outer error is "could
    /// not even build the entry"; the inner one is the store's answer.
    fn run<T>(
        &self,
        connection: &str,
        op: impl FnOnce(&keyring_core::Entry) -> keyring_core::Result<T>,
    ) -> Result<keyring_core::Result<T>, SecretError> {
        let entry =
            keyring_core::Entry::new_in_store(&self.store()?, SERVICE, &item_name(connection))
                .map_err(keyring_error)?;
        let result = op(&entry);
        if let Err(error) = &result
            && is_unavailable(error)
        {
            // Reconnect next time (the Secret Service store holds one D-Bus
            // connection for its lifetime).
            *self.store.lock().unwrap_or_else(PoisonError::into_inner) = None;
        }
        Ok(result)
    }
}

/// The platform's native store: the one keyring 3 picked by default.
#[cfg(feature = "keychain")]
fn open_native_store() -> keyring_core::Result<Arc<keyring_core::CredentialStore>> {
    #[cfg(target_os = "macos")]
    {
        Ok(apple_native_keyring_store::keychain::Store::new()?)
    }
    #[cfg(target_os = "ios")]
    {
        Ok(apple_native_keyring_store::protected::Store::new()?)
    }
    #[cfg(target_os = "linux")]
    {
        Ok(zbus_secret_service_keyring_store::Store::new()?)
    }
    #[cfg(windows)]
    {
        Ok(windows_native_keyring_store::Store::new()?)
    }
    #[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "linux", windows)))]
    {
        Err(keyring_core::Error::NoDefaultStore)
    }
}

#[cfg(feature = "keychain")]
fn is_unavailable(error: &keyring_core::Error) -> bool {
    matches!(
        error,
        keyring_core::Error::NoStorageAccess(_)
            | keyring_core::Error::PlatformFailure(_)
            | keyring_core::Error::NoDefaultStore
    )
}

/// The keyring error as ours. Its `Display` never includes the secret; the
/// variants that mean "no store here" become [`SecretError::Unavailable`].
#[cfg(feature = "keychain")]
fn keyring_error(error: keyring_core::Error) -> SecretError {
    if is_unavailable(&error) {
        SecretError::Unavailable(NO_SECURE_STORAGE.to_string())
    } else {
        SecretError::Failed(format!("The keychain refused: {error}"))
    }
}

#[cfg(feature = "keychain")]
impl SecretStore for KeyringStore {
    fn check(&self) -> Result<(), SecretError> {
        // A read of an item that is not there is the cheapest question that
        // reaches the store: `NoEntry` means it answered.
        match self.run("probe", keyring_core::Entry::get_password)? {
            Ok(_) | Err(keyring_core::Error::NoEntry) => Ok(()),
            Err(error) => Err(keyring_error(error)),
        }
    }

    fn get(&self, connection: &str) -> Result<Option<String>, SecretError> {
        match self.run(connection, keyring_core::Entry::get_password)? {
            Ok(secret) => Ok(Some(secret)),
            Err(keyring_core::Error::NoEntry) => Ok(None),
            Err(error) => Err(keyring_error(error)),
        }
    }

    fn set(&self, connection: &str, secret: &str) -> Result<(), SecretError> {
        self.run(connection, |entry| entry.set_password(secret))?
            .map_err(keyring_error)
    }

    fn delete(&self, connection: &str) -> Result<(), SecretError> {
        match self.run(connection, keyring_core::Entry::delete_credential)? {
            Ok(()) | Err(keyring_core::Error::NoEntry) => Ok(()),
            Err(error) => Err(keyring_error(error)),
        }
    }
}

/// The store a fresh `AppState` uses: the keychain when this build has one.
pub(crate) fn default_store() -> std::sync::Arc<dyn SecretStore> {
    #[cfg(feature = "keychain")]
    {
        std::sync::Arc::new(KeyringStore::default())
    }
    #[cfg(not(feature = "keychain"))]
    {
        std::sync::Arc::new(UnavailableStore)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_memory_store_round_trips_and_deletes() {
        let store = MemoryStore::new();
        assert_eq!(store.get("c1"), Ok(None));
        store.set("c1", "https://u:p@h/x").expect("set");
        assert_eq!(store.get("c1"), Ok(Some("https://u:p@h/x".to_string())));
        assert!(store.contains("c1"));
        store.delete("c1").expect("delete");
        assert!(!store.contains("c1"));
        store.delete("c1").expect("deleting nothing is fine");
    }

    #[test]
    fn the_unavailable_store_refuses_to_keep_anything() {
        let store = UnavailableStore;
        assert!(matches!(store.check(), Err(SecretError::Unavailable(_))));
        assert!(store.set("c1", "secret").is_err());
        assert_eq!(store.get("c1"), Ok(None));
    }

    #[test]
    fn items_are_named_after_the_connection() {
        assert_eq!(item_name("4f6c-1"), "ledgeline.sync.4f6c-1");
    }

    #[cfg(feature = "keychain")]
    fn mock() -> Arc<keyring_core::CredentialStore> {
        keyring_core::mock::Store::new().expect("mock store")
    }

    /// An item exactly as keyring 3 named it: service `ledgeline.sync`,
    /// account `ledgeline.sync.<id>`. Every native store maps that pair to
    /// the same OS item it did under keyring 3, so pinning the pair here is
    /// what keeps existing bank connections and AI keys visible.
    #[cfg(feature = "keychain")]
    fn legacy_entry(
        store: &Arc<keyring_core::CredentialStore>,
        account: &str,
    ) -> keyring_core::Entry {
        keyring_core::Entry::new_in_store(store, "ledgeline.sync", account).expect("entry")
    }

    #[cfg(feature = "keychain")]
    #[test]
    fn legacy_items_are_read_updated_and_deleted_in_place() {
        let raw = mock();
        legacy_entry(&raw, "ledgeline.sync.c1")
            .set_password("https://old:old@bridge.example.invalid/simplefin")
            .expect("seed");
        legacy_entry(&raw, "ledgeline.sync.ai-local")
            .set_password("sk-fake-old")
            .expect("seed");
        let store = KeyringStore::with_store(Arc::clone(&raw));

        assert_eq!(store.check(), Ok(()));
        assert_eq!(
            store.get("c1").expect("get").as_deref(),
            Some("https://old:old@bridge.example.invalid/simplefin")
        );
        assert_eq!(
            store.get("ai-local").expect("get").as_deref(),
            Some("sk-fake-old")
        );

        // An update lands on the same item, so a downgrade reads it too.
        store
            .set("c1", "https://new:new@bridge.example.invalid/simplefin")
            .expect("set");
        assert_eq!(
            legacy_entry(&raw, "ledgeline.sync.c1")
                .get_password()
                .expect("get"),
            "https://new:new@bridge.example.invalid/simplefin"
        );

        store.delete("c1").expect("delete");
        assert!(matches!(
            legacy_entry(&raw, "ledgeline.sync.c1").get_password(),
            Err(keyring_core::Error::NoEntry)
        ));
        assert_eq!(store.get("c1"), Ok(None));
        store.delete("c1").expect("deleting nothing is fine");
        // The other item was not touched.
        assert_eq!(
            store.get("ai-local").expect("get").as_deref(),
            Some("sk-fake-old")
        );
    }

    #[cfg(feature = "keychain")]
    #[test]
    fn a_store_failure_reads_as_unavailable_and_reconnects() {
        let raw = mock();
        let store = KeyringStore::with_store(Arc::clone(&raw));
        let entry = legacy_entry(&raw, "ledgeline.sync.c1");
        let cred: &keyring_core::mock::Cred =
            entry.as_any().downcast_ref().expect("a mock credential");
        cred.set_error(keyring_core::Error::NoStorageAccess(Box::new(
            std::io::Error::other("locked"),
        )));
        assert!(matches!(store.get("c1"), Err(SecretError::Unavailable(_))));
        // The failed store was dropped; the next call opens the native one,
        // so only check the slot, not the OS.
        assert!(store.store.lock().expect("lock").is_none());

        let store = KeyringStore::with_store(Arc::clone(&raw));
        cred.set_error(keyring_core::Error::Invalid("user".into(), "bad".into()));
        assert!(matches!(store.set("c1", "x"), Err(SecretError::Failed(_))));
        assert!(
            store.store.lock().expect("lock").is_some(),
            "kept on a refusal"
        );
    }

    /// The real keychain, by hand on a Mac: `cargo test -p ledgeline
    /// keychain_round_trip -- --ignored`. It writes and removes one item.
    #[cfg(feature = "keychain")]
    #[test]
    #[ignore = "touches the real OS keychain; run by hand"]
    fn keychain_round_trip() {
        let store = KeyringStore::default();
        store.check().expect("a keychain is available");
        let id = "ledgeline-test-roundtrip";
        store
            .set(id, "https://demo:demo@example.invalid/simplefin")
            .expect("set");
        assert_eq!(
            store.get(id).expect("get").as_deref(),
            Some("https://demo:demo@example.invalid/simplefin")
        );
        store.delete(id).expect("delete");
        assert_eq!(store.get(id).expect("get after delete"), None);
    }
}
