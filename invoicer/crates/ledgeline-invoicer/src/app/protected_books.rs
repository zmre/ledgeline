//! Books in a file with a password: [`AppState`] as the host the shell's
//! unlock page opens and closes books in ([`ledgeline_shell::locked_books`]).

use std::path::Path;
use std::sync::Arc;

use ledgeline_shell::locked_books::{BooksHost, ProtectedBooks};

use super::books::{OpenBooks, OpenFailure};
use super::{AppState, Unopened};

/// Protected books, and what it takes to open the folder one turns into.
#[derive(Clone)]
pub(super) struct Protected {
    books: ProtectedBooks,
    /// MBR's server spawns its tasks here. `None` with
    /// [`ProtectedBooks::unavailable`].
    runtime: Option<tokio::runtime::Handle>,
    /// See [`OpenBooks::open`].
    gui: bool,
}

impl Protected {
    pub(super) fn unavailable() -> Self {
        Self {
            books: ProtectedBooks::unavailable(),
            runtime: None,
            gui: false,
        }
    }
}

impl AppState {
    /// Open books in protected files too, through `books`: on `runtime`, for
    /// the window (`gui`) or `--server`.
    #[cfg(any(feature = "server", test))]
    #[must_use]
    pub(crate) fn with_protected_books(
        mut self,
        books: ProtectedBooks,
        runtime: tokio::runtime::Handle,
        gui: bool,
    ) -> Self {
        self.protected = Protected {
            books,
            runtime: Some(runtime),
            gui,
        };
        self
    }
}

/// Open the books at `journal` on `runtime` (MBR spawns on it), and reconcile.
///
/// # Errors
/// See [`OpenBooks::open`].
pub(super) fn open(
    runtime: &tokio::runtime::Handle,
    journal: &Path,
    app_dirs: &ledgeline_shell::AppDirs,
    gui: bool,
) -> Result<Arc<OpenBooks>, OpenFailure> {
    let _entered = runtime.enter();
    let books = OpenBooks::open(journal, gui)?;
    books.use_matching(app_dirs);
    books.install_starters();
    books.reconcile_all();
    Ok(Arc::new(books))
}

impl BooksHost for AppState {
    fn protected(&self) -> &ProtectedBooks {
        &self.protected.books
    }

    fn open_books(&self, main: &Path) -> Result<(), String> {
        let Some(runtime) = &self.protected.runtime else {
            return Err("this app can't open them here".into());
        };
        match open(runtime, main, self.app_dirs(), self.protected.gui) {
            Ok(books) => {
                self.replace_books(books);
                Ok(())
            }
            // They are unlocked, and stay so: the Settings page shows what is
            // wrong in their `ledgeline.toml`.
            Err(OpenFailure {
                in_settings: Some(problem),
                ..
            }) => {
                self.set_unopened(Unopened {
                    journal: main.to_path_buf(),
                    problem,
                });
                Ok(())
            }
            Err(failure) => Err(failure.message),
        }
    }

    fn close_books(&self) -> Result<(), String> {
        if let Some(books) = self.books() {
            // Until nothing is being saved: each save is short.
            let _time = books.time_writes();
            let _session = books.session();
            self.inner.books.store(None);
        }
        self.inner.unopened.store(None);
        Ok(())
    }

    fn has_books(&self) -> bool {
        self.books().is_some() || self.unopened().is_some()
    }
}
