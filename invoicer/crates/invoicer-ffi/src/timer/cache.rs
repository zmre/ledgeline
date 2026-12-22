//! What the Timer keeps between calls, so a refresh or a key press with
//! nothing changed reads little: the opened books (with their name, from
//! the main journal's head) and the account picker's candidates. Each is
//! kept with the stamps of the files it was read from, and read again once
//! one differs; the watcher's looks and the Timer's own writes drop them
//! too, which covers a file changing while it was being read.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use super::lock;

/// A file as it was: its size, modification time and identity (`None` when
/// it isn't there).
#[derive(Debug, Clone, PartialEq, Eq)]
struct Stamp(Option<(u64, Option<SystemTime>, u64)>);

impl Stamp {
    fn of(path: &Path) -> Self {
        Self(
            std::fs::metadata(path)
                .ok()
                .map(|meta| (meta.len(), meta.modified().ok(), identity(&meta))),
        )
    }
}

#[cfg(unix)]
fn identity(meta: &std::fs::Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt as _;
    meta.ino()
}

#[cfg(not(unix))]
fn identity(_: &std::fs::Metadata) -> u64 {
    0
}

/// Files, as a value was read from them.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(super) struct Stamps(Vec<(PathBuf, Stamp)>);

impl Stamps {
    /// `paths` as they are now.
    pub(super) fn of(paths: impl IntoIterator<Item = PathBuf>) -> Self {
        Self(
            paths
                .into_iter()
                .map(|path| {
                    let stamp = Stamp::of(&path);
                    (path, stamp)
                })
                .collect(),
        )
    }

    /// Whether every file is as it was.
    fn current(&self) -> bool {
        self.0.iter().all(|(path, stamp)| Stamp::of(path) == *stamp)
    }
}

/// A value read from files, kept for `key` while they are as they were.
struct Kept<T> {
    key: String,
    stamps: Stamps,
    value: Arc<T>,
}

/// One kept value ([module docs](self)).
pub(super) struct Cache<T>(Mutex<Option<Kept<T>>>);

impl<T> Default for Cache<T> {
    fn default() -> Self {
        Self(Mutex::new(None))
    }
}

impl<T> Cache<T> {
    /// The value kept for `key` while its files are unchanged, else
    /// `read`'s: the value, and the files it was read from (kept when it
    /// reads).
    pub(super) fn get_or_read<E>(
        &self,
        key: &str,
        read: impl FnOnce() -> Result<(T, Stamps), E>,
    ) -> Result<Arc<T>, E> {
        if let Some(kept) = lock(&self.0)
            .as_ref()
            .filter(|kept| kept.key == key && kept.stamps.current())
        {
            return Ok(Arc::clone(&kept.value));
        }
        let (value, stamps) = read()?;
        let value = Arc::new(value);
        *lock(&self.0) = Some(Kept {
            key: key.to_string(),
            stamps,
            value: Arc::clone(&value),
        });
        Ok(value)
    }

    /// Read it again next time.
    pub(super) fn clear(&self) {
        *lock(&self.0) = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn a_value_is_kept_while_its_files_are_unchanged() {
        let dir = tempfile::tempdir().expect("tempdir");
        let file = dir.path().join("main.journal");
        std::fs::write(&file, "; Books\n").expect("write");
        let cache: Cache<String> = Cache::default();
        let reads = Cell::new(0);
        let read = || {
            reads.set(reads.get() + 1);
            let stamps = Stamps::of([file.clone()]);
            std::fs::read_to_string(&file).map(|text| (text, stamps))
        };
        assert_eq!(*cache.get_or_read("a", read).expect("reads"), "; Books\n");
        assert_eq!(*cache.get_or_read("a", read).expect("kept"), "; Books\n");
        assert_eq!(reads.get(), 1, "kept, not read again");
        // Another key, a changed file, a cleared cache: read again.
        cache.get_or_read("b", read).expect("reads");
        assert_eq!(reads.get(), 2);
        std::fs::write(&file, "; Other books, longer\n").expect("write");
        assert_eq!(
            *cache.get_or_read("b", read).expect("reads"),
            "; Other books, longer\n"
        );
        assert_eq!(reads.get(), 3);
        cache.clear();
        cache.get_or_read("b", read).expect("reads");
        assert_eq!(reads.get(), 4);
        // A file that goes away counts as changed.
        std::fs::remove_file(&file).expect("remove");
        assert!(cache.get_or_read("b", read).is_err());
        assert_eq!(reads.get(), 5);
    }
}
