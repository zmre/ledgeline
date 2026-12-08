//! A vault that stages writes in memory (plan 57 §8, `propose_entries`):
//! Track's own writers (`reporter_core::track::log`) run over it exactly as
//! they would over the folder, but `replace` keeps the new bytes here. What
//! they would have written, and the bytes and revision each file had when
//! first read, become the proposal's diff; approval writes them for real
//! only if every file is still what was read.
//!
//! Reads go to the folder until a file is staged, then come from here.
//! Anything but a `replace` (create, delete, a new folder) is refused: an
//! entry only ever rewrites a file it read.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use ledgeline_core::vault::{
    Availability, Entry, LinkedOut, Revision, Vault, VaultError, VaultPath,
};

/// See the [module docs](self).
#[derive(Debug)]
pub(crate) struct Overlay {
    inner: Arc<dyn Vault>,
    staged: Mutex<Files>,
}

#[derive(Debug, Default)]
struct Files {
    /// Each file as first read from the folder: bytes and revision.
    read: BTreeMap<VaultPath, (Vec<u8>, Revision)>,
    /// Each file's staged bytes.
    written: BTreeMap<VaultPath, Vec<u8>>,
}

/// One staged file: what it held, and what it would hold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Change {
    pub(crate) path: VaultPath,
    pub(crate) before: Vec<u8>,
    pub(crate) revision: Revision,
    pub(crate) after: Vec<u8>,
}

fn refused(path: &VaultPath) -> VaultError {
    VaultError::Io {
        path: path.to_string(),
        source: io::Error::new(
            io::ErrorKind::PermissionDenied,
            "a staged entry only rewrites a file it read",
        ),
    }
}

impl Overlay {
    pub(crate) fn new(inner: Arc<dyn Vault>) -> Self {
        Self {
            inner,
            staged: Mutex::default(),
        }
    }

    fn files(&self) -> std::sync::MutexGuard<'_, Files> {
        self.staged.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Every file staged, with its bytes before and after.
    pub(crate) fn changes(&self) -> Vec<Change> {
        let files = self.files();
        files
            .written
            .iter()
            .filter_map(|(path, after)| {
                let (before, revision) = files.read.get(path)?;
                Some(Change {
                    path: path.clone(),
                    before: before.clone(),
                    revision: revision.clone(),
                    after: after.clone(),
                })
            })
            .collect()
    }

    /// `path` as it reads now: staged bytes, else the folder's (kept).
    fn current(
        &self,
        path: &VaultPath,
        cap: Option<u64>,
    ) -> Result<(Vec<u8>, Revision), VaultError> {
        if let Some(bytes) = self.files().written.get(path) {
            return Ok((bytes.clone(), Revision::of_bytes(bytes)));
        }
        if let Some(read) = self.files().read.get(path) {
            return Ok(read.clone());
        }
        let read = self.inner.read_pinned(path, cap)?;
        self.files().read.insert(path.clone(), read.clone());
        Ok(read)
    }
}

impl Vault for Overlay {
    fn root(&self) -> &Path {
        self.inner.root()
    }

    fn stat(&self, path: &VaultPath) -> Result<Option<Entry>, VaultError> {
        self.inner.stat(path)
    }

    fn list_dir(&self, dir: &VaultPath, cap: Option<usize>) -> Result<Vec<Entry>, VaultError> {
        self.inner.list_dir(dir, cap)
    }

    fn canonicalize(&self, path: &VaultPath) -> Result<VaultPath, VaultError> {
        self.inner.canonicalize(path)
    }

    fn follow_link_out(&self, path: &VaultPath) -> Result<Option<LinkedOut>, VaultError> {
        self.inner.follow_link_out(path)
    }

    fn read(&self, path: &VaultPath) -> Result<Vec<u8>, VaultError> {
        self.current(path, None).map(|(bytes, _)| bytes)
    }

    fn read_prefix(&self, path: &VaultPath, max_len: u64) -> Result<Vec<u8>, VaultError> {
        self.current(path, None).map(|(mut bytes, _)| {
            bytes.truncate(usize::try_from(max_len).unwrap_or(usize::MAX));
            bytes
        })
    }

    fn read_pinned(
        &self,
        path: &VaultPath,
        cap: Option<u64>,
    ) -> Result<(Vec<u8>, Revision), VaultError> {
        self.current(path, cap)
    }

    fn replace(
        &self,
        path: &VaultPath,
        bytes: &[u8],
        expected: &Revision,
    ) -> Result<Revision, VaultError> {
        let (_, now) = self.current(path, None)?;
        if !expected.matches(&now) {
            return Err(VaultError::Changed {
                path: path.to_string(),
            });
        }
        self.files().written.insert(path.clone(), bytes.to_vec());
        Ok(Revision::of_bytes(bytes))
    }

    fn write_atomic(&self, path: &VaultPath, _bytes: &[u8]) -> Result<Revision, VaultError> {
        Err(refused(path))
    }

    fn create_new(&self, path: &VaultPath, _bytes: &[u8]) -> Result<Revision, VaultError> {
        Err(refused(path))
    }

    fn create_dir_all(&self, path: &VaultPath) -> Result<(), VaultError> {
        Err(refused(path))
    }

    fn remove_file(&self, path: &VaultPath) -> Result<(), VaultError> {
        Err(refused(path))
    }

    fn availability(&self, path: &VaultPath) -> Availability {
        self.inner.availability(path)
    }

    fn home_dir(&self) -> Option<PathBuf> {
        self.inner.home_dir()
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
    use ledgeline_core::vault::MemVault;

    use super::*;

    #[test]
    fn writes_stay_here_and_reads_see_them() {
        let inner: Arc<dyn Vault> =
            Arc::new(MemVault::with_root("/books").with_file("a.journal", "one\n"));
        let overlay = Overlay::new(Arc::clone(&inner));
        let path = VaultPath::new("a.journal").expect("path");
        let (_, revision) = overlay.read_pinned(&path, None).expect("reads");
        overlay.replace(&path, b"two\n", &revision).expect("staged");
        assert_eq!(overlay.read(&path).expect("reads"), b"two\n");
        assert_eq!(
            inner.read(&path).expect("reads"),
            b"one\n",
            "nothing written"
        );
        let changes = overlay.changes();
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].before, b"one\n");
        assert_eq!(changes[0].after, b"two\n");
        assert!(
            changes[0]
                .revision
                .matches(&inner.read_pinned(&path, None).expect("reads").1)
        );
    }

    #[test]
    fn a_stale_revision_and_new_files_are_refused() {
        let inner: Arc<dyn Vault> =
            Arc::new(MemVault::with_root("/books").with_file("a.journal", "one\n"));
        let overlay = Overlay::new(inner);
        let path = VaultPath::new("a.journal").expect("path");
        assert!(matches!(
            overlay.replace(&path, b"x", &Revision::of_bytes(b"other")),
            Err(VaultError::Changed { .. })
        ));
        let new = VaultPath::new("b.journal").expect("path");
        assert!(overlay.create_new(&new, b"x").is_err());
        assert!(overlay.changes().is_empty());
    }
}
