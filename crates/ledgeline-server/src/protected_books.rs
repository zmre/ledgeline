//! Books in a file with a password: [`AppState`] as the host the shell's unlock
//! page opens and closes books in ([`ledgeline_shell::locked_books`]).

use std::path::Path;
use std::sync::{Arc, PoisonError};

use ledgeline_core::import::stage::StageArea;
use ledgeline_shell::locked_books::{BookDirs, BooksHost, ProtectedBooks, wait_for_writes};

use crate::{AppState, Snapshot};

impl AppState {
    /// Open books in protected files too, through `protected`.
    #[must_use]
    pub fn with_protected_books(mut self, protected: ProtectedBooks) -> Self {
        self.protected = protected;
        self.stage_with_the_books();
        self
    }

    /// Where what is written about the open books goes, if not into them.
    #[must_use]
    pub fn book_dirs(&self) -> BookDirs {
        self.protected.book_dirs(&self.app_dirs)
    }

    /// Stage imports in [`Self::book_dirs`], with nothing staged yet, and put
    /// them away when the books are left. The changes that can be undone and the
    /// reports the Custom tab offered hold what was in the books, so they go once
    /// those are locked.
    pub(crate) fn stage_with_the_books(&mut self) {
        let (protected, app_dirs) = (self.protected.clone(), Arc::clone(&self.app_dirs));
        self.stages = Arc::new(StageArea::following(move || {
            protected.book_dirs(&app_dirs).temp_dir
        }));
        let (stages, qb_stages) = (Arc::downgrade(&self.stages), Arc::clone(&self.qb_stages));
        let undo = Arc::clone(&self.undo);
        self.protected.on_leaving(move || {
            if let Some(stages) = stages.upgrade() {
                stages.clear();
            }
            qb_stages.clear();
        });
        let custom_report = Arc::clone(&self.custom_report);
        self.protected.on_left(move || {
            undo.clear();
            custom_report.clear();
        });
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
        self.leave_the_wizard();
        #[cfg(feature = "ai")]
        self.ai.close_all();
        Ok(())
    }

    fn has_books(&self) -> bool {
        self.location().is_some()
    }
}
