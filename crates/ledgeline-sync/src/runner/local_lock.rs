//! OS file locks on small **local** lock files in the cache dir, shared by
//! every Ledgeline app on this device (Ledgeline and Reporter are separate
//! processes, so an in-process mutex can't keep them apart). Never taken on
//! a file in the books: OS locks don't work across Dropbox or iCloud.
//!
//! The lock goes with the returned handle: dropping it unlocks, and so does
//! the process ending, however it ends.

use std::fs::File;
use std::io;
use std::path::Path;

/// Open (making it and its folder if needed) the lock file at `path`.
fn open(path: &Path) -> io::Result<File> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)
}

/// Lock `path` exclusively, waiting for whoever holds it.
///
/// # Errors
/// The lock file couldn't be made or locked.
pub fn lock(path: &Path) -> io::Result<File> {
    let file = open(path)?;
    file.lock()?;
    Ok(file)
}

/// Lock `path` exclusively if nobody holds it: `None` when someone does.
///
/// # Errors
/// The lock file couldn't be made or locked.
pub fn try_lock(path: &Path) -> io::Result<Option<File>> {
    let file = open(path)?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(std::fs::TryLockError::Error(error)) => Err(error),
    }
}
