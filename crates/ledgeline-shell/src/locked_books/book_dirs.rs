//! Where an app keeps what it writes for itself about the open books: undo
//! history, bank sync's memory, statements waiting to be imported.
//!
//! For ordinary books that is the app's own folders ([`AppDirs`]). Protected
//! books are to leave nothing readable behind once they are locked, so for them
//! it is [`PRIVATE_DIR`], inside the protected file. When that can't be used
//! there is no other place: an app then goes without, as it does on a computer
//! with no cache folder.

use std::io;
use std::path::{Path, PathBuf};

use super::{canonical, space};
use crate::AppDirs;

/// The folder in a protected file. Hidden, so no scan for journals, notes or
/// reports looks in it.
pub const PRIVATE_DIR: &str = ".ledgeline-private";
const STATE: &str = "state";
const CACHE: &str = "cache";
const TEMP: &str = "tmp";

/// See the module docs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BookDirs {
    /// What must last: undo history, saved reports.
    pub state_dir: Option<PathBuf>,
    /// What can be made again.
    pub cache_dir: Option<PathBuf>,
    /// The parent of temporary folders. In protected books it may not exist:
    /// making a folder in it then fails, which is meant.
    pub temp_dir: PathBuf,
    protected: Option<Protected>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Protected {
    /// The folder the file was unlocked as.
    folder: PathBuf,
    /// The size of the largest journal in it.
    largest: u64,
}

impl BookDirs {
    /// For ordinary books: the app's own.
    #[must_use]
    pub fn of_app(dirs: &AppDirs) -> Self {
        Self {
            state_dir: dirs.config_dir.clone(),
            cache_dir: dirs.cache_dir.clone(),
            temp_dir: dirs.temp_dir.clone(),
            protected: None,
        }
    }

    /// For the protected books unlocked as `folder`.
    pub(super) fn in_books(folder: &Path, largest: u64) -> Self {
        let private = folder.join(PRIVATE_DIR);
        // Nothing is made where a folder was before it was locked.
        let usable = folder.is_dir() && own_dir(&private).is_ok();
        let kept = |name: &str| {
            let dir = private.join(name);
            (usable && own_dir(&dir).is_ok()).then_some(dir)
        };
        Self {
            state_dir: kept(STATE),
            cache_dir: kept(CACHE),
            // A name nothing can be made under, if it isn't a folder of ours.
            temp_dir: kept(TEMP).unwrap_or_else(|| private.join("unusable").join(TEMP)),
            protected: Some(Protected {
                folder: folder.to_path_buf(),
                largest,
            }),
        }
    }

    /// The file `name` in [`Self::state_dir`].
    #[must_use]
    pub fn state_file(&self, name: &str) -> Option<PathBuf> {
        self.state_dir.as_ref().map(|dir| dir.join(name))
    }

    /// What to call the books at `journal` in a file kept here. A protected
    /// file is unlocked as another folder when one of that name is there
    /// already, so its journals go by their place in it.
    #[must_use]
    pub fn key_of(&self, journal: &Path) -> PathBuf {
        self.protected
            .as_ref()
            .and_then(|books| {
                journal
                    .strip_prefix(&books.folder)
                    .ok()
                    .map(Path::to_path_buf)
                    .or_else(|| {
                        canonical(journal)
                            .strip_prefix(&books.folder)
                            .ok()
                            .map(Path::to_path_buf)
                    })
            })
            .unwrap_or_else(|| journal.to_path_buf())
    }

    /// Whether protected books would be nearly full with `bytes` more in them.
    /// Never for ordinary ones.
    #[must_use]
    pub fn would_be_low(&self, bytes: u64) -> bool {
        self.room_after(bytes)
            .is_some_and(|(left, largest)| space::is_low(left, largest))
    }

    /// Whether protected books with `bytes` more in them still have room to
    /// save the largest journal.
    #[must_use]
    pub fn could_still_save(&self, bytes: u64) -> bool {
        self.room_after(bytes)
            .is_none_or(|(left, largest)| left > largest)
    }

    /// What would be left, and the size of the largest journal.
    fn room_after(&self, bytes: u64) -> Option<(u64, u64)> {
        let books = self.protected.as_ref()?;
        let left = space::room(&books.folder)?;
        Some((left.saturating_sub(bytes), books.largest))
    }
}

/// Make `dir`, readable by this user only, unless it is there. A link is
/// refused: what goes in must stay in the protected file.
fn own_dir(dir: &Path) -> io::Result<()> {
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut new = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut new, 0o700);
    match new.create(dir) {
        Err(error) if error.kind() != io::ErrorKind::AlreadyExists => {
            // A folder that can only be read is reported as such, there or not.
            if std::fs::symlink_metadata(dir).is_ok_and(|found| found.is_dir()) {
                Ok(())
            } else {
                Err(error)
            }
        }
        _ if std::fs::symlink_metadata(dir)?.is_dir() => Ok(()),
        _ => Err(io::Error::other("something else has its name")),
    }
}

/// Remove what apps that crashed left in the protected books at `folder`: every
/// temporary file. For when no other app has them open.
pub(super) fn sweep(folder: &Path) {
    let dirs = BookDirs::in_books(folder, 0);
    // Not through a link: `in_books` made sure of it.
    if dirs.temp_dir.is_dir() {
        let _ = std::fs::remove_dir_all(&dirs.temp_dir);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordinary_books_use_the_apps_own_folders() {
        let app = AppDirs::under("/app");
        let dirs = BookDirs::of_app(&app);
        assert_eq!(dirs.state_dir, app.config_dir);
        assert_eq!(dirs.cache_dir, app.cache_dir);
        assert_eq!(dirs.temp_dir, app.temp_dir);
        let journal = Path::new("/books/main.journal");
        assert_eq!(dirs.key_of(journal), journal);
        assert!(!dirs.would_be_low(u64::MAX) && dirs.could_still_save(u64::MAX));
    }

    #[test]
    fn protected_books_keep_everything_inside() {
        let volume = tempfile::tempdir().expect("a folder");
        let root = canonical(volume.path());
        let dirs = BookDirs::in_books(&root, 0);
        let inside = root.join(PRIVATE_DIR);
        for dir in [
            dirs.state_dir.clone().expect("a state folder"),
            dirs.cache_dir.clone().expect("a cache folder"),
            dirs.temp_dir.clone(),
        ] {
            assert!(dir.is_dir() && dir.starts_with(&inside), "{dir:?}");
        }
        assert_eq!(
            dirs.key_of(&root.join("Books/main.journal")),
            Path::new("Books/main.journal")
        );
    }

    /// After a lock, or a disk pulled out, there is nowhere to write: not
    /// outside, and not in a folder made where the books were.
    #[test]
    fn books_that_are_gone_leave_nowhere_to_write() {
        let parent = tempfile::tempdir().expect("a folder");
        let gone = parent.path().join("Our Books");
        let dirs = BookDirs::in_books(&gone, 0);
        assert_eq!((&dirs.state_dir, &dirs.cache_dir), (&None, &None));
        assert!(dirs.temp_dir.starts_with(&gone) && std::fs::create_dir(&dirs.temp_dir).is_err());
        assert!(!gone.exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_link_in_the_books_leads_nothing_out_of_them() {
        let outside = tempfile::tempdir().expect("a folder");
        let precious = outside.path().join(TEMP).join("precious");
        std::fs::create_dir_all(&precious).expect("a folder");
        let volume = tempfile::tempdir().expect("a folder");
        let link = volume.path().join(PRIVATE_DIR);
        std::os::unix::fs::symlink(outside.path(), &link).expect("a link");

        let dirs = BookDirs::in_books(volume.path(), 0);
        assert_eq!((&dirs.state_dir, &dirs.cache_dir), (&None, &None));
        assert!(std::fs::create_dir(dirs.temp_dir.join("x")).is_err());
        sweep(volume.path());
        assert!(precious.is_dir());

        // One further in, too.
        std::fs::remove_file(&link).expect("removed");
        std::fs::create_dir(&link).expect("a folder");
        std::os::unix::fs::symlink(outside.path().join(TEMP), link.join(TEMP)).expect("a link");
        let dirs = BookDirs::in_books(volume.path(), 0);
        assert!(dirs.state_dir.is_some());
        assert!(std::fs::create_dir(dirs.temp_dir.join("x")).is_err());
        sweep(volume.path());
        assert!(precious.is_dir());
    }
}
