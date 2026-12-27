//! The headless import: one staged CSV through the import pipeline every host
//! shares (`ledgeline_core::import`: stage, dry run, commit), with the very
//! request the import screen sends, so a synced row lands exactly as the same
//! CSV imported by hand would. Nothing here re-implements the import; the
//! functions below run the core pipeline against the host, which supplies the
//! books, the editor and hledger as an [`ImportHost`].
//!
//! Running hledger needs `ledgeline-core`'s `process` feature (this crate's
//! `process`); without it the dry run answers that this build can't.
//!
//! # A private folder, and hledger's dedup state handed in and out
//!
//! A sync import's CSV is never written into the books. It goes in an
//! [`ImportDir`]: a private folder of this run's own in the device's cache,
//! removed when the run ends. hledger keeps its import state (`.seen.NAME`
//! for `dedup uid`, `.latest.NAME` by date) beside the data file, keyed by
//! its name, so the caller hands the state in as a [`DedupState`] seed, which
//! is written beside the CSV before the dry run, and gets hledger's updated
//! state back from the commit ([`HeadlessCommit::dedup`]). Where the state is
//! kept between runs is the caller's business.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

// The import's handles and answers live with the pipeline in
// `ledgeline_core::import`; re-exported so this module stays the runner's one
// door to the import.
use ledgeline_core::import::{ImportHost, pipeline};

use super::SyncError;

pub use ledgeline_core::import::{
    DedupState, HeadlessCommit, HeadlessImport, HeadlessPreview, MAX_ID_BYTES, MAX_ID_COMPONENTS,
    MAX_SEEN_BYTES, MAX_UPLOAD_BYTES, ends_with_suffix, latest_name, quoted, resolve_rules,
    seen_name, unresolved, validate_relative_id,
};

/// Stage `csv` (a header-plus-rows CSV the runner wrote) under the display
/// name `name`. Answers the stage id.
///
/// # Errors
/// The stage could not be written.
pub fn stage_csv(state: &dyn ImportHost, name: &str, csv: &str) -> Result<String, SyncError> {
    pipeline::stage_csv(state, name, csv)
}

/// Stage a statement file as the import screen's drop zone stages an upload:
/// detected and converted, its first statement chosen. A spreadsheet needs the
/// host's spreadsheet reader; a whole-book export is refused. Answers the
/// stage id.
///
/// # Errors
/// The file isn't a statement the host can read.
pub fn stage_upload(state: &dyn ImportHost, name: &str, bytes: &[u8]) -> Result<String, SyncError> {
    pipeline::stage_upload(state, name, bytes)
}

/// The import's dry run for a staged import, its CSV in `import.csv_dir`
/// (never the books) with `import.seed` written beside it first.
///
/// # Errors
/// The import's own refusal.
pub fn dry_run(
    state: &dyn ImportHost,
    import: &HeadlessImport,
) -> Result<HeadlessPreview, SyncError> {
    pipeline::headless_dry_run(state, import)
}

/// The import's commit for a staged import: how many transactions it
/// appended, and hledger's import state beside the CSV afterwards. The caller
/// holds the host's `import_writes`.
///
/// # Errors
/// The import's own refusal; [`SyncError::Conflict`] when the books changed
/// under it.
pub fn commit(
    state: &dyn ImportHost,
    import: &HeadlessImport,
) -> Result<HeadlessCommit, SyncError> {
    pipeline::headless_commit(state, import)
}

/// The rows of a staged import that dedup by date, with hledger's `.latest`
/// text `latest`, counts as imported already, as `.seen` lines. `None` when
/// the native engine can't read the statement with these rules.
#[must_use]
pub fn imported_by_date(
    state: &dyn ImportHost,
    import: &HeadlessImport,
    latest: &str,
) -> Option<String> {
    pipeline::headless_imported_by_date(state, import, latest)
}

/// The folder under the cache that sync imports' private run folders go in.
pub const IMPORT_DIR: &str = "sync-import";

/// A private folder for one sync run's CSVs, inside the cache, removed when
/// dropped. Nothing a sync imports is written into the books but the journal.
#[derive(Debug)]
pub struct ImportDir(PathBuf);

impl ImportDir {
    /// A fresh, empty folder under `cache_dir/`[`IMPORT_DIR`], readable by
    /// this user only.
    ///
    /// # Errors
    /// The folder could not be made.
    pub fn create(cache_dir: &Path) -> std::io::Result<Self> {
        static RUNS: AtomicU64 = AtomicU64::new(0);
        let parent = cache_dir.join(IMPORT_DIR);
        std::fs::create_dir_all(&parent)?;
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_nanos());
        let mut attempt = 0;
        loop {
            let run = RUNS.fetch_add(1, Ordering::Relaxed);
            let dir = parent.join(format!("{}-{nanos:x}-{run}", std::process::id()));
            match create_private_dir(&dir) {
                Ok(()) => return Ok(Self(dir)),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists && attempt < 8 => {
                    attempt += 1;
                }
                Err(error) => return Err(error),
            }
        }
    }

    /// The folder.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for ImportDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(unix)]
fn create_private_dir(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new().mode(0o700).create(path)
}

#[cfg(not(unix))]
fn create_private_dir(path: &Path) -> std::io::Result<()> {
    std::fs::create_dir(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn import_dirs_are_private_distinct_and_removed_when_dropped() {
        let cache = tempfile::tempdir().expect("temp dir");
        let first = ImportDir::create(cache.path()).expect("first");
        let second = ImportDir::create(cache.path()).expect("second");
        assert_ne!(first.path(), second.path());
        assert!(first.path().starts_with(cache.path().join(IMPORT_DIR)));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(first.path())
                .expect("meta")
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o700);
        }
        std::fs::write(first.path().join("a.csv"), "x").expect("write");
        let path = first.path().to_path_buf();
        drop(first);
        assert!(!path.exists());
        assert!(second.path().is_dir());
    }
}
