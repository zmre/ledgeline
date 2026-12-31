//! Books in a file with a password: [`AppState`] as the host the shell's unlock
//! page opens and closes books in ([`ledgeline_shell::locked_books`]).

use std::path::Path;
use std::sync::{Arc, PoisonError};

use ledgeline_shell::locked_books::{BooksHost, ProtectedBooks, wait_for_writes};

use crate::{AppState, Snapshot};

impl AppState {
    /// Open books in protected files too, through `protected`.
    #[must_use]
    pub fn with_protected_books(mut self, protected: ProtectedBooks) -> Self {
        self.protected = protected;
        self
    }

    /// See the field's docs.
    #[must_use]
    pub fn protected_books(&self) -> &ProtectedBooks {
        &self.protected
    }
}

impl BooksHost for AppState {
    fn protected(&self) -> &ProtectedBooks {
        &self.protected
    }

    fn open_books(&self, main: &Path) -> Result<(), String> {
        self.rebind_editor(main).map_err(|error| error.to_string())
    }

    fn close_books(&self) -> Result<(), String> {
        let _writes = wait_for_writes([&*self.import_writes, &*self.rules_writes])?;
        let empty = ledgeline_core::parse_journal("", "").map_err(|error| error.to_string())?;
        {
            let mut editor = self.editor.lock().unwrap_or_else(PoisonError::into_inner);
            *editor = None;
            self.inner.store(Arc::new(Snapshot::from_journal(
                Arc::new(empty),
                None,
                &self.app_dirs.hledger_conf,
                &self.book_cache,
            )));
        }
        self.editor.clear_poison();
        self.set_reload_problem(None);
        self.stages.clear();
        self.qb_stages.clear();
        #[cfg(feature = "ai")]
        self.ai.close_all();
        Ok(())
    }

    fn has_books(&self) -> bool {
        self.location().is_some()
    }
}
