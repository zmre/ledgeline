//! The headless import's handles and answers, and hledger's dedup state.
//!
//! A headless import (bank sync, a watched folder) writes its CSV in a private
//! folder of its own, never in the books. hledger keeps its import state
//! (`.seen.NAME` for `dedup uid`, `.latest.NAME` by date) beside the data
//! file, keyed by its name, so the caller hands the state in as a
//! [`DedupState`] seed, written beside the CSV before the dry run, and gets
//! hledger's updated state back from the commit ([`HeadlessCommit::dedup`]).
//! Where the state is kept between runs is the caller's business.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// The largest statement file the import stages, in bytes. A watched folder's
/// file over it is refused before it is read. The same number as
/// [`crate::convert::MAX_INPUT_BYTES`], so a file staged is one the
/// converter will also accept.
pub const MAX_UPLOAD_BYTES: usize = 16 * 1024 * 1024;

/// The biggest `.seen.NAME` read back after a commit. It grows by one
/// `DATE ID` line per row ever imported, so years of a busy source reach
/// megabytes; the same bound the import's stage applies when it reads one.
pub const MAX_SEEN_BYTES: u64 = 64 * 1024 * 1024;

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
/// [`crate::feeds::devices`] converts to and from the device files.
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
    /// The private folder the CSV is written in: an private folder, never a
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
}
