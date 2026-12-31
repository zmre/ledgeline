//! Engines run a validated [`DataSpec`] over pre-flighted [`Inputs`] and
//! answer a [`DataTable`].
//!
//! - [`HledgerEngine`] (feature `hledger`, desktop v1) runs the hledger
//!   binary through `ledgeline_core::hledger`'s runner: argv only, scrubbed
//!   environment, `--no-conf`, the root as working directory, a 30 s timeout,
//!   an 8 MB output cap and at most [`MAX_CONCURRENT`] processes at once.
//! - [`crate::NativeEngine`] computes Reporter's own report commands, and
//!   hledger's, in core with no process. `HledgerEngine` asks its own native
//!   engine first, and runs hledger for what that one can't answer.
//!
//! What hledger answers is cached ([`ResultCache`]) by the canonical argv,
//! every source file's content fingerprint (from the pre-flight parse) and
//! today's date, so an edit to any journal or include — or midnight, for
//! relative periods — is a miss, and nothing else is. Native results are not
//! cached: each run reads the already parsed journals again.

#[cfg(feature = "hledger")]
mod hledger;

use std::collections::{HashMap, VecDeque};
use std::ffi::OsString;
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};

use ledgeline_core::hledger::HledgerError;
use thiserror::Error;

#[cfg(feature = "hledger")]
pub use hledger::{HledgerEngine, MAX_OUTPUT_BYTES, TIMEOUT, run_found};

use crate::root::{Inputs, SourceStamp};
use crate::spec::DataSpec;
use crate::table::{DataTable, MAX_CELLS, TableError};

/// The most hledger processes one engine runs at once.
pub const MAX_CONCURRENT: usize = 4;

/// How many results an engine keeps.
pub const CACHE_ENTRIES: usize = 256;

/// The most of hledger's stderr a message carries.
const MAX_STDERR_CHARS: usize = 2_000;

/// Runs a data spec.
pub trait Engine {
    /// The table for `spec` over `inputs`.
    ///
    /// # Errors
    /// [`EngineError`]: the spec can't run here, the engine failed, or the
    /// result is too big to show.
    fn run(&self, spec: &DataSpec, inputs: &Inputs) -> Result<DataTable, EngineError>;
}

/// Why a block has no table.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum EngineError {
    /// A Reporter report command that can't answer: a flag it doesn't
    /// take, books it can't read (no receivable account), a bad setting.
    #[error("{0}")]
    Command(String),
    /// An hledger report the native engine can't compute yet: the desktop
    /// asks hledger instead; where hledger can't run (iOS) the block says
    /// why.
    #[error("`{command}` can't be computed without hledger yet: {reason}")]
    NeedsHledger {
        /// The command as a canonical source line.
        command: String,
        /// What isn't computed natively (a command, flag or query term).
        reason: String,
    },
    /// hledger couldn't be found or run, timed out, or wrote too much.
    #[error("{}", hledger_message(.0))]
    Hledger(HledgerError),
    /// hledger ran and failed; its stderr, redacted and trimmed.
    #[error("hledger failed: {stderr}")]
    Failed {
        /// What it said.
        stderr: String,
    },
    /// hledger's output wasn't the JSON expected.
    #[error(transparent)]
    Decode(#[from] TableError),
    /// More than [`MAX_CELLS`] cells.
    #[error(
        "the result has {cells} cells, more than the {limit} a report block can show; narrow the \
         period (-b/-e/-p), use a longer interval (-W, -M or -Y instead of -D), or limit the \
         accounts (a query, --depth)"
    )]
    TooManyCells {
        /// How many it had.
        cells: usize,
        /// [`MAX_CELLS`].
        limit: usize,
    },
    /// The inputs have no local files (a vault without them can't feed
    /// hledger).
    #[error("these books have no local files for hledger to read")]
    NoLocalFiles,
}

/// hledger's error, worded for Reporter. `Disabled` names this app, not
/// Ledgeline (core's message is Ledgeline's).
fn hledger_message(error: &HledgerError) -> String {
    match error {
        HledgerError::Disabled => "this build of Ledgeline Reporter cannot run hledger (it was \
                                   built without the reporter-core `hledger` feature)"
            .to_string(),
        HledgerError::NotFound => "hledger was not found; install hledger 1.40 or later, or set \
                                   LEDGELINE_HLEDGER to its path"
            .to_string(),
        other => other.to_string(),
    }
}

impl EngineError {
    /// hledger's stderr made safe to show: paths redacted, trimmed, capped.
    #[must_use]
    pub fn failed(stderr: &str, inputs: &Inputs) -> Self {
        let redacted = inputs.redactor().apply(stderr.trim());
        let stderr = match redacted.char_indices().nth(MAX_STDERR_CHARS) {
            Some((cut, _)) => format!("{}…", &redacted[..cut]),
            None => redacted,
        };
        Self::Failed { stderr }
    }
}

/// Refuse a table past [`MAX_CELLS`].
///
/// # Errors
/// [`EngineError::TooManyCells`].
pub fn check_cells(table: DataTable) -> Result<DataTable, EngineError> {
    let cells = table.cell_count();
    if cells > MAX_CELLS {
        Err(EngineError::TooManyCells {
            cells,
            limit: MAX_CELLS,
        })
    } else {
        Ok(table)
    }
}

/// What a cached result is keyed on.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CacheKey {
    /// The exact argv (the journals' paths included).
    pub argv: Vec<OsString>,
    /// Every source file read, with its content fingerprint.
    pub sources: Vec<SourceStamp>,
    /// The day it was computed (relative periods move at midnight).
    pub today: String,
}

/// A bounded, thread-safe result cache: the oldest entry goes first once
/// [`CACHE_ENTRIES`] are held. Hits and misses are counted.
#[derive(Debug, Default)]
pub struct ResultCache {
    inner: Mutex<CacheInner>,
}

#[derive(Debug, Default)]
struct CacheInner {
    tables: HashMap<CacheKey, DataTable>,
    order: VecDeque<CacheKey>,
    hits: u64,
    misses: u64,
}

/// Cache counters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CacheStats {
    /// Lookups answered from the cache.
    pub hits: u64,
    /// Lookups that weren't.
    pub misses: u64,
    /// Entries held.
    pub entries: usize,
}

impl ResultCache {
    fn lock(&self) -> MutexGuard<'_, CacheInner> {
        // A panic mid-insert leaves at worst a missing entry: keep going.
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The cached table for `key`, counting a hit or a miss.
    pub fn get(&self, key: &CacheKey) -> Option<DataTable> {
        let mut inner = self.lock();
        let found = inner.tables.get(key).cloned();
        if found.is_some() {
            inner.hits += 1;
        } else {
            inner.misses += 1;
        }
        found
    }

    /// Keep `table` for `key`.
    pub fn insert(&self, key: CacheKey, table: DataTable) {
        let mut inner = self.lock();
        if inner.tables.insert(key.clone(), table).is_none() {
            inner.order.push_back(key);
        }
        while inner.order.len() > CACHE_ENTRIES {
            if let Some(oldest) = inner.order.pop_front() {
                inner.tables.remove(&oldest);
            }
        }
    }

    /// The counters.
    pub fn stats(&self) -> CacheStats {
        let inner = self.lock();
        CacheStats {
            hits: inner.hits,
            misses: inner.misses,
            entries: inner.tables.len(),
        }
    }
}

/// A counting semaphore: at most `max` holders of a [`Permit`] at once.
#[derive(Debug)]
pub struct Limiter {
    max: usize,
    busy: Mutex<usize>,
    freed: Condvar,
}

/// One slot of a [`Limiter`], released on drop.
#[derive(Debug)]
pub struct Permit<'a>(&'a Limiter);

impl Limiter {
    /// A limiter of `max` slots (at least one).
    #[must_use]
    pub fn new(max: usize) -> Self {
        Self {
            max: max.max(1),
            busy: Mutex::new(0),
            freed: Condvar::new(),
        }
    }

    /// Wait for a slot.
    pub fn acquire(&self) -> Permit<'_> {
        let busy = self.busy.lock().unwrap_or_else(PoisonError::into_inner);
        let mut busy = self
            .freed
            .wait_while(busy, |busy| *busy >= self.max)
            .unwrap_or_else(PoisonError::into_inner);
        *busy += 1;
        Permit(self)
    }

    /// Slots in use now.
    pub fn in_use(&self) -> usize {
        *self.busy.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Drop for Permit<'_> {
    fn drop(&mut self) {
        let mut busy = self.0.busy.lock().unwrap_or_else(PoisonError::into_inner);
        *busy = busy.saturating_sub(1);
        self.0.freed.notify_one();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use crate::table::{Show, Styles, TableKind};

    fn empty_table() -> DataTable {
        DataTable {
            kind: TableKind::Balance,
            title: None,
            row_header: "Account".into(),
            fields: Vec::new(),
            columns: Vec::new(),
            rows: Vec::new(),
            sections: Vec::new(),
            totals: None,
            show: Show::default(),
            styles: Styles::default(),
            converted: None,
        }
    }

    fn key(n: usize) -> CacheKey {
        CacheKey {
            argv: vec![OsString::from(n.to_string())],
            sources: Vec::new(),
            today: "2026-12-07".into(),
        }
    }

    #[test]
    fn the_cache_counts_and_evicts_the_oldest() {
        let cache = ResultCache::default();
        assert!(cache.get(&key(0)).is_none());
        for n in 0..=CACHE_ENTRIES {
            cache.insert(key(n), empty_table());
        }
        assert!(cache.get(&key(0)).is_none(), "the oldest went");
        assert!(cache.get(&key(CACHE_ENTRIES)).is_some());
        let stats = cache.stats();
        assert_eq!(
            (stats.hits, stats.misses, stats.entries),
            (1, 2, CACHE_ENTRIES)
        );
    }

    #[test]
    fn the_limiter_never_exceeds_its_slots() {
        let limiter = Arc::new(Limiter::new(2));
        let peak = Arc::new(AtomicUsize::new(0));
        let threads: Vec<_> = (0..8)
            .map(|_| {
                let (limiter, peak) = (Arc::clone(&limiter), Arc::clone(&peak));
                std::thread::spawn(move || {
                    let _permit = limiter.acquire();
                    peak.fetch_max(limiter.in_use(), Ordering::SeqCst);
                    std::thread::sleep(std::time::Duration::from_millis(5));
                })
            })
            .collect();
        for thread in threads {
            thread.join().expect("joins");
        }
        assert!(peak.load(Ordering::SeqCst) <= 2);
        assert_eq!(limiter.in_use(), 0);
    }

    #[test]
    fn disabled_names_reporter() {
        let text = EngineError::Hledger(HledgerError::Disabled).to_string();
        assert!(text.contains("Ledgeline Reporter"), "{text}");
        assert!(!text.contains("external-tools"), "{text}");
    }

    #[test]
    fn the_cell_cap_asks_to_narrow() {
        let mut table = empty_table();
        table.columns = vec![
            crate::table::Column {
                label: "x".into(),
                period: None,
                unsummed: false
            };
            MAX_CELLS
        ];
        table.rows = vec![crate::table::Row {
            name: "a".into(),
            label: "a".into(),
            depth: None,
            section: None,
            fields: Vec::new(),
            detail: None,
            cells: Vec::new(),
            total: None,
            average: None,
        }];
        assert!(check_cells(table.clone()).is_ok());
        table.rows.push(table.rows[0].clone());
        let error = check_cells(table).expect_err("over the cap");
        assert!(error.to_string().contains("narrow the period"), "{error}");
    }
}
