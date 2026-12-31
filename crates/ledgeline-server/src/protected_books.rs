//! Books in a file with a password: [`AppState`] as the host the shell's unlock
//! page opens and closes books in ([`ledgeline_shell::locked_books`]).

use std::path::Path;
use std::sync::{Arc, PoisonError};
use std::time::{Duration, Instant};

use ledgeline_shell::locked_books::{BooksHost, ProtectedBooks};
use tokio::sync::{Mutex, MutexGuard};

use crate::{AppState, Snapshot};

/// How long an import or a bank sync may take to finish when the books are
/// locked.
const LAST_WRITE: Duration = Duration::from_secs(5);
const BETWEEN_TRIES: Duration = Duration::from_millis(50);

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
        let started = Instant::now();
        let _import = wait_for(&self.import_writes, started)?;
        let _rules = wait_for(&self.rules_writes, started)?;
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

/// `writes`, once nothing is being written. For a blocking thread.
fn wait_for(writes: &Mutex<()>, started: Instant) -> Result<MutexGuard<'_, ()>, String> {
    loop {
        if let Ok(guard) = writes.try_lock() {
            return Ok(guard);
        }
        if started.elapsed() >= LAST_WRITE {
            return Err(
                "Something is still being saved in these books, an import perhaps. Try again \
                 when it has finished."
                    .into(),
            );
        }
        std::thread::sleep(BETWEEN_TRIES);
    }
}
