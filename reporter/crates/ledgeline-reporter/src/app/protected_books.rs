//! Books in a file with a password: [`AppState`] as the host the shell's
//! unlock page opens and closes books in ([`ledgeline_shell::locked_books`]).

use std::path::Path;
use std::sync::Arc;

use ledgeline_shell::locked_books::{BookDirs, BooksHost, ProtectedBooks};

use super::folder::Target;
use super::{AppState, Shared};

/// Protected books, and what it takes to open the folder one turns into.
pub(super) struct Protected {
    books: ProtectedBooks,
    /// MBR's server spawns its tasks here. `None` with
    /// [`ProtectedBooks::unavailable`].
    runtime: Option<tokio::runtime::Handle>,
}

impl Shared {
    fn protected(&self) -> &Protected {
        self.protected.get_or_init(|| Protected {
            books: ProtectedBooks::unavailable(),
            runtime: None,
        })
    }

    /// Where what is written about the open books goes, if not into them.
    pub(crate) fn book_dirs(&self) -> BookDirs {
        self.protected().books.book_dirs(&self.app_dirs)
    }

    /// See [`ProtectedBooks::check_room`].
    #[cfg(feature = "sync")]
    pub(crate) fn check_room(&self, bytes: u64, rewriting: &Path) -> Result<(), String> {
        self.protected().books.check_room(bytes, rewriting)
    }
}

impl AppState {
    /// See [`Shared::book_dirs`].
    #[cfg(feature = "ai")]
    pub(crate) fn book_dirs(&self) -> BookDirs {
        self.inner.book_dirs()
    }

    /// Open books in protected files too, through `books`, on `runtime`. For a
    /// state nothing has been opened in yet.
    #[cfg(any(feature = "server", test))]
    #[must_use]
    pub(crate) fn with_protected_books(
        self,
        books: ProtectedBooks,
        runtime: tokio::runtime::Handle,
    ) -> Self {
        #[cfg(feature = "sync")]
        self.sync().stage_with_the_books(&books);
        let track = Arc::clone(&self.inner.track);
        books.on_left(move || track.clear_undo());
        let protected = Protected {
            books,
            runtime: Some(runtime),
        };
        let set = self.inner.protected.set(protected).is_ok();
        debug_assert!(set, "set twice, or after something was opened");
        self
    }
}

impl BooksHost for AppState {
    fn protected(&self) -> &ProtectedBooks {
        &self.inner.protected().books
    }

    fn open_books(&self, main: &Path) -> Result<(), String> {
        let Some(runtime) = &self.inner.protected().runtime else {
            return Err("this app can't open them here".into());
        };
        let _entered = runtime.enter();
        self.open_on_disk(&Target::of(main)?).map(|_| ())
    }

    fn close_books(&self) -> Result<(), String> {
        #[cfg(feature = "sync")]
        let _writes = self.sync().wait_for_writes()?;
        self.close();
        Ok(())
    }

    fn has_books(&self) -> bool {
        self.folder().is_some()
    }
}
