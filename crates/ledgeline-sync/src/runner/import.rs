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

use ledgeline_core::rules::{Discovery, RulesPath};
use serde::{Deserialize, Serialize};

use super::SyncError;

/// The largest statement file the import stages, in bytes. A watched folder's
/// file over it is refused before it is read. The same number as
/// [`ledgeline_core::convert::MAX_INPUT_BYTES`], so a file staged is one the
/// converter will also accept.
pub const MAX_UPLOAD_BYTES: usize = 16 * 1024 * 1024;

/// The biggest `.seen.NAME` read back after a commit. It grows by one
/// `DATE ID` line per row ever imported, so years of a busy source reach
/// megabytes; the same bound the import's stage applies when it reads one.
pub const MAX_SEEN_BYTES: u64 = 64 * 1024 * 1024;

/// The folder under the cache that sync imports' private run folders go in.
pub const IMPORT_DIR: &str = "sync-import";

/// The name hledger keeps an import's `.latest` dates under, beside `name`.
#[must_use]
pub fn latest_name(name: &str) -> String {
    format!(".latest.{name}")
}

/// The name hledger keeps `dedup uid`'s seen keys under, beside `name`.
#[must_use]
pub fn seen_name(name: &str) -> String {
    format!(".seen.{name}")
}

/// hledger's import state for one data file, as text: `.seen.NAME` (one
/// `DATE ID` line per row `dedup uid` has imported) and `.latest.NAME` (the
/// newest date, once per row on it). `None` is "no such file".
///
/// Verbatim: the import refuses a `.latest` it can't read rather than treat
/// every row as new, so a damaged seed stops the import with a conflict.
/// [`ledgeline_core::feeds::devices`] converts to and from the device files.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DedupState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seen: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest: Option<String>,
}

impl DedupState {
    /// Whether it holds no state at all.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.seen.is_none() && self.latest.is_none()
    }

    /// Write this state beside `dir/name`, as hledger would have left it:
    /// each file that is `Some` written, each `None` removed.
    ///
    /// # Errors
    /// A file could not be written or removed.
    pub fn write_beside(&self, dir: &Path, name: &str) -> std::io::Result<()> {
        for (file, text) in [
            (seen_name(name), &self.seen),
            (latest_name(name), &self.latest),
        ] {
            let path = dir.join(file);
            match text {
                Some(text) => std::fs::write(&path, text)?,
                None => match std::fs::remove_file(&path) {
                    Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                        return Err(error);
                    }
                    _ => {}
                },
            }
        }
        Ok(())
    }

    /// The state hledger left beside `dir/name`.
    ///
    /// # Errors
    /// A file exists but could not be read, isn't UTF-8, or is over
    /// [`MAX_SEEN_BYTES`].
    pub fn read_beside(dir: &Path, name: &str) -> std::io::Result<Self> {
        let read = |file: String| -> std::io::Result<Option<String>> {
            let path = dir.join(file);
            match std::fs::metadata(&path) {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
                Err(error) => return Err(error),
                Ok(meta) if meta.len() > MAX_SEEN_BYTES => {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        "hledger's import state is too large to keep",
                    ));
                }
                Ok(_) => {}
            }
            std::fs::read_to_string(path).map(Some)
        };
        Ok(Self {
            seen: read(seen_name(name))?,
            latest: read(latest_name(name))?,
        })
    }
}

/// One headless import of a staged CSV.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeadlessImport {
    pub stage_id: String,
    pub rules_id: String,
    pub journal_id: String,
    /// The private folder the CSV is written in: an [`ImportDir`], never a
    /// folder in the books.
    pub csv_dir: PathBuf,
    /// The CSV's bare file name in [`csv_dir`](Self::csv_dir) (`<id>.csv`):
    /// what hledger keys its dedup state by, so it is stable per source.
    pub csv_name: String,
    /// hledger's state to start from, written beside the CSV before the dry
    /// run (and again, unchanged, before the commit). `None` leaves whatever
    /// the folder holds: nothing in a fresh one, or what an earlier commit
    /// into the same folder left.
    pub seed: Option<DedupState>,
}

/// What a headless dry run proposed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HeadlessPreview {
    /// hledger's proposal: the entries the commit would append, and how many.
    Proposed { count: usize, entries: String },
    /// hledger refused (most often the rules file); its stderr, redacted.
    Failed { stderr: String },
}

/// What a headless commit did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeadlessCommit {
    /// How many transactions it appended.
    pub added: usize,
    /// hledger's import state beside the CSV after the commit: the seed plus
    /// what this import recorded. The caller keeps it for the next run.
    pub dedup: DedupState,
}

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

// ===========================================================================
// Handles: shape, then resolution
// ===========================================================================

/// Longest client-supplied relative handle accepted, in bytes. `PATH_MAX` on
/// macOS; a handle longer than the platform's own limit cannot name a file that
/// exists. Same number, and the same argument, as Ledgeline's
/// `rules_api::MAX_ID_BYTES`.
pub const MAX_ID_BYTES: usize = 1024;

/// How many `/`-separated components a handle may have. Matches
/// `rules_api::MAX_ID_COMPONENTS`, which is the discovery scan's depth plus the
/// file name — a cap below that would refuse a handle the scan itself produced.
pub const MAX_ID_COMPONENTS: usize = 9;

/// The caller's own string, escaped and clipped, ready for an error body.
///
/// `{:?}` escapes control characters, so a NUL or an ANSI escape sequence in a
/// hostile handle reaches a terminal or a dialog as `\u{0}` rather than as
/// itself. Byte-for-byte the argument Ledgeline's `rules_api::quoted` makes.
pub fn quoted(value: &str) -> String {
    /// Long enough for any real handle, short enough that a hostile one cannot
    /// make a response large.
    const MAX_QUOTED_CHARS: usize = 120;
    let clipped: String = value.chars().take(MAX_QUOTED_CHARS).collect();
    if clipped.len() < value.len() {
        format!("{clipped:?}…")
    } else {
        format!("{clipped:?}")
    }
}

/// Reject a relative handle that could not name a file inside the journal
/// directory — on SHAPE alone, before anything touches the filesystem.
///
/// Refused: empty; over [`MAX_ID_BYTES`]; more than [`MAX_ID_COMPONENTS`]
/// components; a leading `/`; a `\` anywhere (a Windows separator, which would
/// make `..\` a traversal on one platform and a filename on another); an empty,
/// `.` or `..` component; a `:` (a Windows drive letter, and an NTFS/macOS
/// alternate data stream); any ASCII control character; and anything not ending
/// in `suffix` when one is required.
///
/// **This is not what provides confinement.** For `rulesId` and `journalId` that
/// is set membership; for `csvPath` it is the import's `resolve_destination`. This layer
/// exists so that a bug in one of those is not the only thing standing between a
/// caller's string and a path.
pub fn validate_relative_id(id: &str, what: &str, suffix: Option<&str>) -> Result<(), SyncError> {
    let components: Vec<&str> = id.split('/').collect();
    let well_formed = !id.is_empty()
        && id.len() <= MAX_ID_BYTES
        && !id.starts_with('/')
        && !id.contains('\\')
        && !id.contains(':')
        && !ledgeline_core::text::has_ascii_control(id)
        && components.len() <= MAX_ID_COMPONENTS
        && components
            .iter()
            .all(|part| !part.is_empty() && *part != "." && *part != "..")
        && suffix.is_none_or(|suffix| ends_with_suffix(id, suffix));
    if well_formed {
        return Ok(());
    }
    let requirement = suffix.map_or_else(String::new, |suffix| {
        format!(", and it must end in `{suffix}`")
    });
    Err(SyncError::BadRequest(format!(
        "{} is not a usable {what}: it is a path relative to the journal directory, \
         forward-slash separated, at most {MAX_ID_COMPONENTS} plain components and \
         {MAX_ID_BYTES} bytes{requirement}",
        quoted(id)
    )))
}

/// Does `id` end in `suffix`, matched ASCII-case-insensitively?
///
/// Compared as BYTES: slicing a `&str` at a fixed offset from the end could land
/// mid-code-point and panic, while `[u8]` has no such hazard and every suffix
/// here is pure ASCII.
pub fn ends_with_suffix(id: &str, suffix: &str) -> bool {
    let (bytes, suffix) = (id.as_bytes(), suffix.as_bytes());
    bytes.len() > suffix.len() && bytes[bytes.len() - suffix.len()..].eq_ignore_ascii_case(suffix)
}

/// The `404` every resolution failure returns.
///
/// **Identical for every cause**, so the route cannot be used to tell "not
/// there" from "not a regular file" from "outside the root". It names the
/// caller's own handle and nothing else.
pub fn unresolved(what: &str, id: &str) -> SyncError {
    SyncError::NotFound(format!(
        "no {what} {} is available beside this journal",
        quoted(id)
    ))
}

/// Resolve a `rulesId` through the discovery scan — the only id → rules-file
/// resolution in this codebase, by exact string equality against a set scanned
/// in this request.
pub fn resolve_rules(discovery: &Discovery, id: &str) -> Result<RulesPath, SyncError> {
    validate_relative_id(id, "rules file id", Some(".rules"))?;
    discovery
        .resolve(id)
        .map(|found| found.path().clone())
        .ok_or_else(|| unresolved("rules file", id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dedup_state_round_trips_beside_a_csv_and_none_removes() {
        let dir = tempfile::tempdir().expect("temp dir");
        let state = DedupState {
            seen: Some("2026-08-01 u1\n2026-08-02 u2\n".into()),
            latest: Some("2026-08-02\n2026-08-02\n".into()),
        };
        state.write_beside(dir.path(), "inbox.csv").expect("write");
        assert!(dir.path().join(".seen.inbox.csv").is_file());
        assert!(dir.path().join(".latest.inbox.csv").is_file());
        assert_eq!(
            DedupState::read_beside(dir.path(), "inbox.csv").expect("read"),
            state
        );

        let seen_only = DedupState {
            seen: Some("2026-08-01 u1\n".into()),
            latest: None,
        };
        seen_only
            .write_beside(dir.path(), "inbox.csv")
            .expect("write");
        assert!(!dir.path().join(".latest.inbox.csv").exists());
        assert_eq!(
            DedupState::read_beside(dir.path(), "inbox.csv").expect("read"),
            seen_only
        );
        assert!(
            DedupState::read_beside(dir.path(), "other.csv")
                .expect("read")
                .is_empty()
        );
    }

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
