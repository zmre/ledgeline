//! The headless import the runner asks its host for: one staged CSV through
//! the host's own import pipeline (stage, dry run, commit), with the very
//! request the host's import screen sends, so a synced row lands exactly as
//! the same CSV imported by hand would. Nothing here re-implements the
//! import; [`super::SyncHost`]'s `stage_csv`, `stage_upload`, `dry_run` and
//! `commit` run it.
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
pub use ledgeline_core::import::{
    DedupState, HeadlessCommit, HeadlessImport, HeadlessPreview, MAX_ID_BYTES, MAX_ID_COMPONENTS,
    MAX_SEEN_BYTES, MAX_UPLOAD_BYTES, ends_with_suffix, latest_name, quoted, resolve_rules,
    seen_name, unresolved, validate_relative_id,
};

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
