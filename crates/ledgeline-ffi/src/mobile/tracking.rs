//! [`TrackingVault`]: what the app's vault could not serve, remembered.
//!
//! The parser and the editor turn a storage failure into their own error
//! (a parse error naming the file, an `io::Error` carrying only its kind), so
//! by the time [`LedgelineApp::open`](crate::mobile::LedgelineApp::open) or
//! [`refresh`](crate::mobile::LedgelineApp::refresh) (or the invoicer's
//! `InvoicerApp`, over the `transport` feature) sees a failure, *which* file was
//! not downloaded is gone. This decorator sits between the server and the
//! real vault and keeps that answer:
//!
//! - every [`VaultError::NotDownloaded`] is recorded, and its download is
//!   requested at once ([`Vault::request_download`] is idempotent and returns
//!   immediately), so the `503` the client gets is truthful when it says the
//!   download was asked for;
//! - every read that found nothing is recorded too, which is how a file
//!   opened on its own tells "its `include`s are outside the grant" apart from
//!   any other failure;
//! - every link out the vault refused to follow ([`Vault::follow_link_out`]
//!   answering [`VaultError::OutsideRoot`]) is recorded, which is how an open
//!   finds the includes to ask the user to locate ([`super::locate`]).

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use ledgeline_core::vault::{
    Availability, Entry, LinkedOut, Revision, Vault, VaultError, VaultPath,
};

/// See the [module docs](self).
#[derive(Debug)]
pub struct TrackingVault {
    inner: Arc<dyn Vault>,
    seen: Mutex<Seen>,
}

#[derive(Debug, Default)]
struct Seen {
    not_downloaded: BTreeSet<VaultPath>,
    missing: BTreeSet<VaultPath>,
    refused_links: BTreeSet<VaultPath>,
    /// Folders outside the grant a listing was refused for: the base of a
    /// glob include that leaves the folder (`include ../shared/*.journal`).
    refused_folders: BTreeSet<VaultPath>,
    /// Paths [`Vault::canonicalize`] found nothing at, or that
    /// [`Vault::follow_link_out`] followed: what the parser asks about an
    /// `include` before reading it, and nothing else does on the way to a
    /// read.
    includes: BTreeSet<VaultPath>,
}

impl TrackingVault {
    #[must_use]
    pub fn new(inner: Arc<dyn Vault>) -> Self {
        Self {
            inner,
            seen: Mutex::default(),
        }
    }

    fn seen(&self) -> std::sync::MutexGuard<'_, Seen> {
        self.seen.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The not-downloaded paths recorded since the last call, cleared.
    pub fn take_not_downloaded(&self) -> Vec<VaultPath> {
        std::mem::take(&mut self.seen().not_downloaded)
            .into_iter()
            .collect()
    }

    /// The paths a read found missing since the last call, cleared.
    pub fn take_missing(&self) -> Vec<VaultPath> {
        std::mem::take(&mut self.seen().missing)
            .into_iter()
            .collect()
    }

    /// The paths a read found missing AND that were first resolved as an
    /// `include` is ([`Vault::canonicalize`] found nothing there, or
    /// [`Vault::follow_link_out`] followed it — a located file since
    /// removed) since the last call, cleared along with every other missing
    /// path. A missing
    /// note, template or settings file the app reads by name is not one: only
    /// an include is something to ask the user to locate.
    pub fn take_missing_includes(&self) -> Vec<VaultPath> {
        let mut seen = self.seen();
        let missing = std::mem::take(&mut seen.missing);
        let includes = std::mem::take(&mut seen.includes);
        missing.intersection(&includes).cloned().collect()
    }

    /// The paths whose link out of the folder was refused since the last
    /// call, cleared. Candidates only: a vault that follows nothing refuses
    /// every path it is asked about, so the caller judges each one
    /// ([`crate::CoordinatedVault::locate_item`]).
    pub fn take_refused_links(&self) -> Vec<VaultPath> {
        std::mem::take(&mut self.seen().refused_links)
            .into_iter()
            .collect()
    }

    /// The folders outside the grant whose listing was refused since the last
    /// call, cleared: a glob include's base, to be located as a folder
    /// ([`crate::CoordinatedVault::locate_folder`]).
    pub fn take_refused_folders(&self) -> Vec<VaultPath> {
        std::mem::take(&mut self.seen().refused_folders)
            .into_iter()
            .collect()
    }

    /// Clear every record.
    pub fn reset(&self) {
        *self.seen() = Seen::default();
    }

    /// Record what a read's result says about `path`, and pass it through.
    fn note<T>(&self, path: &VaultPath, result: Result<T, VaultError>) -> Result<T, VaultError> {
        match &result {
            Err(VaultError::NotDownloaded { .. }) => {
                let fresh = self.seen().not_downloaded.insert(path.clone());
                if fresh {
                    self.inner.request_download(std::slice::from_ref(path));
                }
            }
            Err(error) if error.is_not_found() => {
                self.seen().missing.insert(path.clone());
            }
            _ => {}
        }
        result
    }
}

impl Vault for TrackingVault {
    fn root(&self) -> &Path {
        self.inner.root()
    }

    fn stat(&self, path: &VaultPath) -> Result<Option<Entry>, VaultError> {
        self.inner.stat(path)
    }

    fn list_dir(&self, dir: &VaultPath, cap: Option<usize>) -> Result<Vec<Entry>, VaultError> {
        let listed = self.inner.list_dir(dir, cap);
        if dir.is_outside() && matches!(&listed, Err(VaultError::OutsideRoot { .. })) {
            self.seen().refused_folders.insert(dir.clone());
        }
        listed
    }

    fn home_dir(&self) -> Option<PathBuf> {
        self.inner.home_dir()
    }

    fn canonicalize(&self, path: &VaultPath) -> Result<VaultPath, VaultError> {
        let resolved = self.inner.canonicalize(path);
        if matches!(&resolved, Err(error) if error.is_not_found()) {
            self.seen().includes.insert(path.clone());
        }
        resolved
    }

    fn follow_link_out(&self, path: &VaultPath) -> Result<Option<LinkedOut>, VaultError> {
        let followed = self.inner.follow_link_out(path);
        match &followed {
            Err(VaultError::OutsideRoot { .. }) => {
                self.seen().refused_links.insert(path.clone());
            }
            Ok(Some(_)) => {
                self.seen().includes.insert(path.clone());
            }
            _ => {}
        }
        followed
    }

    fn read(&self, path: &VaultPath) -> Result<Vec<u8>, VaultError> {
        self.note(path, self.inner.read(path))
    }

    fn read_prefix(&self, path: &VaultPath, max_len: u64) -> Result<Vec<u8>, VaultError> {
        self.note(path, self.inner.read_prefix(path, max_len))
    }

    fn read_pinned(
        &self,
        path: &VaultPath,
        cap: Option<u64>,
    ) -> Result<(Vec<u8>, Revision), VaultError> {
        self.note(path, self.inner.read_pinned(path, cap))
    }

    fn replace(
        &self,
        path: &VaultPath,
        bytes: &[u8],
        expected: &Revision,
    ) -> Result<Revision, VaultError> {
        self.note(path, self.inner.replace(path, bytes, expected))
    }

    fn write_atomic(&self, path: &VaultPath, bytes: &[u8]) -> Result<Revision, VaultError> {
        self.note(path, self.inner.write_atomic(path, bytes))
    }

    fn create_new(&self, path: &VaultPath, bytes: &[u8]) -> Result<Revision, VaultError> {
        self.inner.create_new(path, bytes)
    }

    fn create_new_shared(&self, path: &VaultPath, bytes: &[u8]) -> Result<Revision, VaultError> {
        self.inner.create_new_shared(path, bytes)
    }

    fn create_dir_all(&self, path: &VaultPath) -> Result<(), VaultError> {
        self.inner.create_dir_all(path)
    }

    fn remove_file(&self, path: &VaultPath) -> Result<(), VaultError> {
        self.inner.remove_file(path)
    }

    fn availability(&self, path: &VaultPath) -> Availability {
        self.inner.availability(path)
    }

    fn request_download(&self, paths: &[VaultPath]) {
        self.inner.request_download(paths);
    }

    fn local_path(&self, path: &VaultPath) -> Option<PathBuf> {
        self.inner.local_path(path)
    }

    fn key(&self, path: &VaultPath) -> PathBuf {
        self.inner.key(path)
    }

    fn vault_path(&self, key: &Path) -> Result<VaultPath, VaultError> {
        self.inner.vault_path(key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ledgeline_core::vault::MemVault;

    #[test]
    fn not_downloaded_reads_are_recorded_once_and_downloaded() {
        let mem = Arc::new(
            MemVault::new()
                .with_file("a.journal", "a")
                .with_file("b.journal", "b"),
        );
        mem.set_availability("b.journal", Availability::NotDownloaded);
        let vault = TrackingVault::new(Arc::clone(&mem) as Arc<dyn Vault>);
        let p = |s: &str| VaultPath::new(s).unwrap();

        assert!(vault.read(&p("a.journal")).is_ok());
        assert!(vault.read(&p("b.journal")).is_err());
        // MemVault "downloads" on request; evicted again, the second refusal
        // is recorded but not re-requested until the record is taken.
        mem.set_availability("b.journal", Availability::NotDownloaded);
        assert!(vault.read_pinned(&p("b.journal"), None).is_err());
        assert!(vault.read(&p("gone.journal")).is_err());

        assert_eq!(mem.download_requests(), vec![p("b.journal")]);
        assert_eq!(vault.take_not_downloaded(), vec![p("b.journal")]);
        assert!(vault.take_not_downloaded().is_empty(), "taking clears");
        assert_eq!(vault.take_missing(), vec![p("gone.journal")]);
    }

    /// Only a missing read the parser first resolved as an include counts as
    /// a missing include; a file read by name (settings, a note) does not.
    #[test]
    fn a_missing_include_is_one_resolved_before_it_was_read() {
        let vault = TrackingVault::new(Arc::new(MemVault::new()) as Arc<dyn Vault>);
        let p = |s: &str| VaultPath::new(s).unwrap();
        assert!(vault.canonicalize(&p("include.journal")).is_err());
        assert!(vault.read(&p("include.journal")).is_err());
        assert!(vault.read(&p("ledgeline.toml")).is_err());
        assert_eq!(vault.take_missing_includes(), vec![p("include.journal")]);
        assert!(vault.take_missing().is_empty(), "taken together");
        // A refused link out is recorded as a candidate (MemVault follows
        // none, so every path it is asked about is refused).
        assert!(vault.follow_link_out(&p("shared.journal")).is_err());
        assert_eq!(vault.take_refused_links(), vec![p("shared.journal")]);
    }
}
