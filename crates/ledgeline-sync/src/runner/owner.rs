//! "Ledgeline is in charge": while Ledgeline has the books open it writes a
//! local heartbeat every [`BEAT_EVERY`] to `<cache>/sync-owner/<books>.json`
//! (`{"pid": …, "at": …}`) and removes it on a clean shutdown. Another app on
//! the same device (Reporter) checks [`ledgeline_in_charge`] and keeps its
//! *auto* sync idle while the heartbeat is fresh; its Sync now still runs,
//! and each unit's local OS lock ([`super::claims`], step 0) keeps the two
//! from running one unit at once. The device files' claims can't: both apps
//! share the device id, and so the file.
//!
//! The heartbeat is local (the cache), never in the books: it is about this
//! device only.

use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::shared::BooksKey;

/// How often Ledgeline writes its heartbeat.
pub const BEAT_EVERY: Duration = Duration::from_secs(60);

/// A heartbeat younger than this is fresh: three missed beats and Ledgeline
/// is presumed gone.
pub const FRESH_SECS: i64 = 3 * 60;

/// How far in the future a heartbeat may claim to be (another app's clock
/// read a moment later) before it is ignored.
const SKEW_SECS: i64 = 60;

/// The folder under the cache dir the heartbeats go in.
pub const OWNER_FOLDER: &str = "sync-owner";

/// One heartbeat.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Heartbeat {
    /// The process that wrote it.
    pub pid: u32,
    /// When, epoch seconds.
    pub at: i64,
}

/// `<cache>/sync-owner/<books>.json`.
#[must_use]
pub fn heartbeat_path(cache: &Path, books: &BooksKey) -> PathBuf {
    cache
        .join(OWNER_FOLDER)
        .join(format!("{}.json", books.as_str()))
}

/// Write this process's heartbeat for `books` at `now`.
///
/// # Errors
/// The folder or file couldn't be written.
pub fn beat(cache: &Path, books: &BooksKey, now: i64) -> io::Result<()> {
    let path = heartbeat_path(cache, books);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let body = serde_json::to_vec(&Heartbeat {
        pid: std::process::id(),
        at: now,
    })
    .map_err(io::Error::other)?;
    ledgeline_core::edit::atomic_write(&path, &body)
}

/// Remove this process's heartbeat for `books` (a clean shutdown, or the
/// books closed). Another process's is left alone.
pub fn stop(cache: &Path, books: &BooksKey) {
    let path = heartbeat_path(cache, books);
    if read(&path).is_some_and(|beat| beat.pid == std::process::id()) {
        let _ = std::fs::remove_file(path);
    }
}

fn read(path: &Path) -> Option<Heartbeat> {
    std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
}

/// Whether Ledgeline has `books` open on this device: its heartbeat is under
/// [`FRESH_SECS`] old at `now`. For a host that isn't Ledgeline (Reporter),
/// whose auto sync stays idle while this holds.
#[must_use]
pub fn ledgeline_in_charge(cache: &Path, books: &BooksKey, now: i64) -> bool {
    read(&heartbeat_path(cache, books)).is_some_and(|beat| {
        let age = now - beat.at;
        (-SKEW_SECS..FRESH_SECS).contains(&age)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn books() -> BooksKey {
        BooksKey::of_root(Path::new("/books/home"))
    }

    #[test]
    fn a_fresh_heartbeat_means_ledgeline_is_in_charge() {
        let dir = tempfile::tempdir().expect("dir");
        let now = 1_800_000_000;
        assert!(!ledgeline_in_charge(dir.path(), &books(), now), "none yet");
        beat(dir.path(), &books(), now).expect("beat");
        assert!(ledgeline_in_charge(dir.path(), &books(), now));
        assert!(ledgeline_in_charge(
            dir.path(),
            &books(),
            now + FRESH_SECS - 1
        ));
        assert!(!ledgeline_in_charge(dir.path(), &books(), now + FRESH_SECS));
        assert!(
            ledgeline_in_charge(dir.path(), &books(), now - 30),
            "a clock a little behind"
        );
        assert!(
            !ledgeline_in_charge(dir.path(), &books(), now - 3_600),
            "far in the future"
        );
        let other = BooksKey::of_root(Path::new("/books/other"));
        assert!(!ledgeline_in_charge(dir.path(), &other, now), "per books");
    }

    #[test]
    fn stopping_removes_only_our_own_heartbeat() {
        let dir = tempfile::tempdir().expect("dir");
        let now = 1_800_000_000;
        beat(dir.path(), &books(), now).expect("beat");
        stop(dir.path(), &books());
        assert!(!heartbeat_path(dir.path(), &books()).exists());
        let path = heartbeat_path(dir.path(), &books());
        std::fs::write(&path, br#"{"pid": 1, "at": 1800000000}"#).expect("write");
        stop(dir.path(), &books());
        assert!(path.exists(), "another process's heartbeat stays");
        std::fs::write(&path, b"garbage").expect("write");
        assert!(!ledgeline_in_charge(dir.path(), &books(), now));
    }
}
