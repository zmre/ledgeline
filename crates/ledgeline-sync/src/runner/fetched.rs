//! Fetched and converted CSVs: kept in the local cache for [`KEEP_DAYS`]
//! (`<cache>/sync/fetched/<books>/<unit>/<stamp>.csv`), swept at the start of
//! each run, and, when the user asked for it ("Keep fetched files in…",
//! the `syncSourceDir` setting), also copied into that books folder.
//!
//! The keep folder is the only place in the books sync puts a CSV of its own
//! accord, and watches skip it ([`watch_skips`]) so a glob can't re-import
//! what sync wrote.

use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use ledgeline_core::location::JournalLocation;
use ledgeline_core::vault::{self, VaultPath};

use super::shared::{BooksKey, CACHE_FOLDER};

/// How long a fetched CSV stays in the cache.
pub const KEEP_DAYS: i64 = 30;

/// The most files one sweep looks at, so a cache that grew huge can't stall a
/// run.
const MAX_SWEPT: usize = 100_000;

/// `<cache>/sync/fetched`: every books folder's fetched CSVs.
#[must_use]
pub fn fetched_root(cache: &Path) -> PathBuf {
    cache.join(CACHE_FOLDER).join("fetched")
}

/// `<cache>/sync/fetched/<books>`.
#[must_use]
pub fn fetched_dir(cache: &Path, books: &BooksKey) -> PathBuf {
    fetched_root(cache).join(books.as_str())
}

/// `2026-11-14T0712` for `now`, `offset` seconds east of UTC.
#[must_use]
pub fn stamp(now: i64, offset: i32) -> String {
    let local = now + i64::from(offset);
    let minutes = local.rem_euclid(86_400) / 60;
    format!(
        "{}T{:02}{:02}",
        ledgeline_core::reports::periods::iso_from_days(local.div_euclid(86_400)),
        minutes / 60,
        minutes % 60
    )
}

/// The first of `<stamp>.csv`, `<stamp>-2.csv`, … that `taken` says is free.
fn free_name(stamp: &str, taken: impl Fn(&str) -> bool) -> Option<String> {
    (1..1000)
        .map(|n| {
            if n == 1 {
                format!("{stamp}.csv")
            } else {
                format!("{stamp}-{n}.csv")
            }
        })
        .find(|name| !taken(name))
}

/// `<cache>/sync/fetched/<books>/<unit>`.
fn unit_dir(cache: &Path, books: &BooksKey, unit: &str) -> PathBuf {
    unit.split('/')
        .filter(|part| !part.is_empty() && *part != "." && *part != "..")
        .fold(fetched_dir(cache, books), |dir, part| dir.join(part))
}

/// The CSVs of `unit` still in the cache, newest first.
#[must_use]
pub fn kept_in_cache(cache: &Path, books: &BooksKey, unit: &str) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(unit_dir(cache, books, unit)) else {
        return Vec::new();
    };
    let mut files: Vec<(SystemTime, PathBuf)> = entries
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
        .filter_map(|entry| Some((entry.metadata().ok()?.modified().ok()?, entry.path())))
        .collect();
    files.sort_by(|a, b| b.cmp(a));
    files.into_iter().map(|(_, path)| path).collect()
}

/// Keep `bytes` in the cache as `<books>/<unit>/<stamp>.csv` (`unit` is a
/// slug: `sources/<id>`, `<connection>/<account>`). Answers the file.
///
/// # Errors
/// The folder or file couldn't be written.
pub fn keep_in_cache(
    cache: &Path,
    books: &BooksKey,
    unit: &str,
    bytes: &[u8],
    now: i64,
    offset: i32,
) -> io::Result<PathBuf> {
    let dir = unit_dir(cache, books, unit);
    std::fs::create_dir_all(&dir)?;
    let name = free_name(&stamp(now, offset), |name| dir.join(name).exists())
        .ok_or_else(|| io::Error::other("too many fetches this minute"))?;
    let path = dir.join(name);
    std::fs::write(&path, bytes)?;
    Ok(path)
}

/// Delete fetched CSVs whose modification time is more than [`KEEP_DAYS`]
/// before `now`, and the folders that leaves empty. Answers how many files
/// went. Never fails: a file that can't be removed is left for next time.
pub fn sweep(cache: &Path, now: i64) -> usize {
    let cutoff = u64::try_from(now - KEEP_DAYS * 86_400).map_or(SystemTime::UNIX_EPOCH, |secs| {
        SystemTime::UNIX_EPOCH + Duration::from_secs(secs)
    });
    let mut removed = 0;
    let mut seen = 0;
    sweep_dir(&fetched_root(cache), cutoff, &mut removed, &mut seen, 0);
    removed
}

fn sweep_dir(dir: &Path, cutoff: SystemTime, removed: &mut usize, seen: &mut usize, depth: u8) {
    // <books>/<connection>/<account>/<file> is the deepest sync writes.
    if depth > 4 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        *seen += 1;
        if *seen > MAX_SWEPT {
            return;
        }
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        if kind.is_dir() {
            sweep_dir(&path, cutoff, removed, seen, depth + 1);
            // Only removes it when empty.
            let _ = std::fs::remove_dir(&path);
        } else if kind.is_file()
            && entry
                .metadata()
                .and_then(|meta| meta.modified())
                .is_ok_and(|modified| modified < cutoff)
            && std::fs::remove_file(&path).is_ok()
        {
            *removed += 1;
        }
    }
}

/// The keep folder `keep_dir` (books-relative, already checked as text)
/// resolved inside the books BEFORE anything is created, so a symlink out
/// of them is refused rather than followed. `None` when it isn't inside.
#[must_use]
pub fn resolve_keep_dir(location: &JournalLocation, keep_dir: &str) -> Option<VaultPath> {
    let keep_dir = keep_dir.trim_matches('/');
    if keep_dir.is_empty() {
        return None;
    }
    let vault = location.vault();
    let root = location.root_dir();
    root.join(keep_dir)
        .ok()
        .and_then(|dir| vault::canonicalize_existing_prefix(&**vault, &dir).ok())
        .filter(|dir| dir.starts_with(&root) && *dir != root)
}

/// Copy `bytes` into the keep folder as `<keep_dir>/<unit>/<stamp>.csv`,
/// never over an existing file. Answers the books-relative path written.
///
/// # Errors
/// A sentence for the run's warnings: the folder isn't inside the books, or
/// the file couldn't be written.
pub fn copy_to_keep_folder(
    location: &JournalLocation,
    keep_dir: &str,
    unit: &str,
    bytes: &[u8],
    now: i64,
    offset: i32,
) -> Result<String, String> {
    let outside = || {
        format!("The folder {keep_dir:?} for keeping fetched files isn't inside the books folder.")
    };
    let base = resolve_keep_dir(location, keep_dir).ok_or_else(outside)?;
    let vault = location.vault();
    let dir = base
        .join(unit)
        .ok()
        .and_then(|dir| vault::canonicalize_existing_prefix(&**vault, &dir).ok())
        .filter(|dir| dir.starts_with(&base))
        .ok_or_else(outside)?;
    vault.create_dir_all(&dir).map_err(|error| {
        format!(
            "The folder for keeping fetched files couldn't be made ({}).",
            error.kind()
        )
    })?;
    let stamp = stamp(now, offset);
    for _ in 0..3 {
        let name = free_name(&stamp, |name| {
            dir.child(name).is_ok_and(|path| vault.is_file(&path))
        })
        .ok_or_else(|| "Too many fetches this minute to keep them all.".to_string())?;
        let path = dir.child(&name).map_err(|error| error.to_string())?;
        match vault.create_new_shared(&path, bytes) {
            Ok(_) => {
                let root = location.root_dir();
                return Ok(path
                    .segments()
                    .skip(root.segments().count())
                    .collect::<Vec<_>>()
                    .join("/"));
            }
            // Someone took the name between the look and the create.
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => {
                return Err(format!(
                    "A fetched file couldn't be kept in {keep_dir:?} ({}).",
                    error.kind()
                ));
            }
        }
    }
    Err("A fetched file couldn't be given a free name to keep it.".to_string())
}

/// The folders, resolved in the books, a watch must not read: the keep folder
/// and the folder the import hand-off writes its CSVs to (the same folder
/// when the keep folder is set).
#[must_use]
pub fn watch_skips(location: &JournalLocation, dirs: &[&str]) -> Vec<VaultPath> {
    let mut skips: Vec<VaultPath> = dirs
        .iter()
        .filter_map(|dir| resolve_keep_dir(location, dir))
        .collect();
    skips.sort_by(|a, b| a.as_str().cmp(b.as_str()));
    skips.dedup();
    skips
}

/// Whether `path` lies in one of `skips`.
#[must_use]
pub fn skipped(path: &VaultPath, skips: &[VaultPath]) -> bool {
    skips.iter().any(|dir| path.starts_with(dir))
}

#[cfg(test)]
#[path = "fetched_tests.rs"]
mod tests;
