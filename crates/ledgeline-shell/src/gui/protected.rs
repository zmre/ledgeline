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
    open_off_the_loop(app, move || {
        let page = state.protected().ask_for(&state, &file);
        done(file, page);
    });
}

/// Open books with `open`, on a thread of its own, and have it send the event
/// loop what came of it. The window's own thread must not wait for that: another
/// open or a lock may be waiting for a program that is slow or stuck.
pub fn open_off_the_loop(app: &AppIdentity, open: impl FnOnce() + Send + 'static) {
    let spawned = std::thread::Builder::new()
        .name("open-books".to_string())
        .spawn(open);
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
    use std::sync::mpsc;

    use super::*;
    use crate::AppDirs;
    use crate::locked_books::testing::FakeWorld;

    const APP: AppIdentity = AppIdentity {
        name: "Ledgeline",
        bundle_id: "com.zmre.ledgeline",
        log_prefix: "ledgeline",
        token_env: "LEDGELINE_TOKEN",
        token_global: "__LEDGELINE_TOKEN__",
        embedded_global: "__LEDGELINE_EMBEDDED__",
        spa_base: "/",
        spa_frame_src: None,
    };

    /// One open waits for a program. The window goes on, and the next open has
    /// its turn after it.
    #[test]
    fn the_window_never_waits_for_an_open() {
        let scratch = tempfile::tempdir().expect("a scratch folder");
        let world = FakeWorld::new(scratch.path());
        let books = world.protected("Ledgeline", &AppDirs::under(scratch.path().join("app")));
        let (go_on, waiting) = mpsc::channel::<()>();
        let (say, said) = mpsc::channel();
        let open = |which: &'static str, wait: Option<mpsc::Receiver<()>>| {
            let (books, say) = (books.clone(), say.clone());
            open_off_the_loop(&APP, move || {
                let journal = Path::new("/nowhere/main.journal");
                let opened = books.open_journal(journal, |_| -> Result<(), String> {
                    say.send("started").expect("heard");
                    wait.map_or(Ok(()), |wait| wait.recv().map_err(|e| e.to_string()))
                });
                opened.expect("opened");
                say.send(which).expect("heard");
            });
        };
        open("first", Some(waiting));
        assert_eq!(said.recv(), Ok("started"));
        open("second", None);
        go_on.send(()).expect("heard");
        let rest: Vec<_> = said.iter().take(3).collect();
        assert_eq!(rest, ["first", "started", "second"]);
    }

    #[test]
    fn the_page_is_told_to_lock_by_name() {
        assert_eq!(
            LOCK_BOOKS_SCRIPT,
            "window.dispatchEvent(new CustomEvent('ledgeline:lock-books'))"
        );
    }
}
