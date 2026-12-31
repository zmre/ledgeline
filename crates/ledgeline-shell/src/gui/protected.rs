//! The window's side of books in a protected file ([`crate::locked_books`]):
//! what the apps' File menus and event loops share.

use std::path::{Path, PathBuf};

use crate::AppIdentity;
use crate::locked_books::{BooksHost, PROTECTED_EXTENSIONS, Page};

/// Where the unlock page is, under the SPA's own base.
pub const UNLOCK_PATH: &str = "unlock";

/// What File → Lock Books runs in the page. The page does the locking: it is
/// the one that knows of anything unsaved (`packages/ui/src/lockedBooks`, whose
/// test pins the same name).
pub const LOCK_BOOKS_SCRIPT: &str = "window.dispatchEvent(new CustomEvent('ledgeline:lock-books'))";

/// The endings a File → Open dialog lets through beside an app's own. None
/// where the apps can't open such a file.
pub const PROTECTED_FILE_ENDINGS: &[&str] = if cfg!(target_os = "macos") {
    &PROTECTED_EXTENSIONS
} else {
    &[]
};

/// Open the protected `file` in `state` on a thread of its own, or have the
/// unlock page ask for its password. `done` hears which page to show, or why
/// neither.
pub fn open_protected<S>(
    app: &'static AppIdentity,
    state: S,
    file: PathBuf,
    done: impl FnOnce(PathBuf, Result<Page, String>) + Send + 'static,
) where
    S: BooksHost + 'static,
{
    let spawned = std::thread::Builder::new()
        .name("open-protected-books".to_string())
        .spawn(move || {
            let page = state.protected().ask_for(&state, &file);
            done(file, page);
        });
    if let Err(error) = spawned {
        eprintln!("{}: no thread to open books on: {error}", app.log_prefix);
    }
}

/// Say that `file` couldn't be opened. What was open stays.
pub fn show_protected_error(app: &AppIdentity, file: &Path, message: &str) {
    let name = file
        .file_name()
        .unwrap_or(file.as_os_str())
        .to_string_lossy();
    eprintln!(
        "{}: could not open {}: {message}",
        app.log_prefix,
        file.display()
    );
    super::show_error(
        "Couldn't open these books",
        format!("{name} couldn't be opened.\n\n{message}"),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_is_told_to_lock_by_name() {
        assert_eq!(
            LOCK_BOOKS_SCRIPT,
            "window.dispatchEvent(new CustomEvent('ledgeline:lock-books'))"
        );
    }
}
