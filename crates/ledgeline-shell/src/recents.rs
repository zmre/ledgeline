//! Recently-opened journals: a tiny persistent list so the CLI can default to
//! the last journal you used and the desktop GUI can offer a File → "Open
//! Recent" submenu.
//!
//! # What an entry is: an opaque [`RecentLocation`]
//!
//! The store holds TOKENS, not paths. On the desktop a token is the journal's
//! canonical absolute path, and the path-shaped helpers here ([`record`],
//! [`list`], [`most_recent`]) read and write it that way. A sandboxed host
//! cannot reopen a file from a path at all — iOS hands back access only through
//! a security-scoped bookmark — so there a token is whatever id the host keeps
//! its bookmark under, written and read with [`record_location`] /
//! [`locations`] and resolved by the host itself.
//!
//! The file format did not change to make room for that: it is still a JSON
//! array of strings, most-recent-first, so a `recent.json` written before
//! tokens existed (an array of path strings) loads unchanged, and one written
//! now loads in an older build.
//!
//! The list lives in `recent.json` under the injected
//! [`AppDirs::config_dir`] (on the desktop `$LEDGELINE_CONFIG_DIR` or
//! `dirs::config_dir()/ledgeline`), deduplicated on the token (for a path, the
//! *canonicalized* path) and capped at [`MAX_RECENTS`]. The store is
//! intentionally forgiving: a missing file reads back as an empty list and a
//! write failure is logged but never fatal, so nothing here can break startup.
//!
//! # Books in a protected file
//!
//! For books in a file that needs a password ([`crate::locked_books`]) the entry
//! is that file, not the journal inside it: the journal's path exists only while
//! the books are unlocked, and may be another one next time. [`record`] takes
//! either. [`entries`] and [`last`] answer with both kinds, told apart by
//! [`Recent`]; [`list`] and [`most_recent`] with the journals only, for a caller
//! that can only open one of those.
//!
//! # Portable mode: entries without a drive letter
//!
//! In [portable mode](crate::app_dirs) the store travels on a USB stick that
//! may be `E:` on one PC and `F:` on the next. A journal on the same drive as
//! the portable folder is therefore stored drive-relative (`\Books\home.journal`)
//! and read back on whatever drive the folder is on now ([`stored_token`],
//! [`resolved_path`]). Journals on other drives keep their full path.
//!
//! # Why this file is security-relevant
//! [`most_recent`] chooses the journal `ledgeline` opens — and then *writes* —
//! when invoked with no arguments, so whatever can write `recent.json` chooses
//! that file. Three properties follow:
//!
//! - Entries are checked to be **regular files** ([`is_regular_file`]), not
//!   merely to exist. `exists()` is also true for a directory, a device node or a
//!   FIFO, and a FIFO planted here would hang the app at startup instead of
//!   failing cleanly.
//! - The store is written **atomically and owner-only** via
//!   [`ledgeline_core::edit::atomic_write`], so a crash mid-write cannot leave a
//!   truncated `recent.json`, and a fresh store is not group- or world-writable.
//! - A store that is present but **unreadable is moved aside, never silently
//!   replaced** ([`record_in`]), so a parse failure cannot erase the user's
//!   history beyond recovery.

use crate::app_dirs::AppDirs;
use crate::locked_books::{has_protected_name, is_protected_file};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Maximum number of entries retained on disk (the GUI shows a shorter slice).
pub const MAX_RECENTS: usize = 10;
/// File name of the recents store within the config directory.
const RECENT_FILE: &str = "recent.json";

/// One remembered journal, as an opaque token.
///
/// On the desktop the token is a canonical absolute path
/// ([`from_path`](Self::from_path) / [`to_path`](Self::to_path)); on iOS it is
/// the id of a security-scoped bookmark the host stores and resolves. The store
/// never interprets it beyond equality. Serialized as a bare JSON string, which
/// is what keeps the file format identical to the path-only one before it.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct RecentLocation(String);

impl RecentLocation {
    /// Wrap a host-chosen token (a bookmark id) as-is.
    #[must_use]
    pub fn new(token: impl Into<String>) -> Self {
        Self(token.into())
    }

    /// The desktop token for `path`: canonicalized to an absolute path for a
    /// stable dedup key, falling back to a plain absolute path (then the input)
    /// if the file cannot be resolved.
    ///
    /// `None` for a path that is not valid UTF-8, which a JSON string cannot
    /// hold. (Before tokens such a path made the whole store fail to
    /// serialize; now it is simply not remembered.)
    #[must_use]
    pub fn from_path(path: &Path) -> Option<Self> {
        canonicalize(path)
            .into_os_string()
            .into_string()
            .ok()
            .map(Self)
    }

    /// The token as stored.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The desktop reading of the token: the path it names. Meaningless for a
    /// bookmark id, which a host resolves itself.
    #[must_use]
    pub fn to_path(&self) -> PathBuf {
        PathBuf::from(&self.0)
    }
}

/// A remembered entry that is still there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Recent {
    /// A journal, to open as it is.
    Journal(PathBuf),
    /// A file that may need a password before there is a journal to open. It may
    /// be unlocked already.
    Protected(PathBuf),
}

impl Recent {
    /// The file, for a label.
    #[must_use]
    pub fn path(&self) -> &Path {
        match self {
            Self::Journal(path) | Self::Protected(path) => path,
        }
    }

    /// What `path` is now, or `None` if it isn't something that can be opened.
    fn at(path: PathBuf) -> Option<Self> {
        if has_protected_name(&path) {
            is_protected_file(&path).then_some(Self::Protected(path))
        } else {
            is_regular_file(&path).then_some(Self::Journal(path))
        }
    }

    fn journal(self) -> Option<PathBuf> {
        match self {
            Self::Journal(path) => Some(path),
            Self::Protected(_) => None,
        }
    }
}

/// Record `location` as the most-recently-opened journal: move it to the front
/// (deduplicating an earlier copy) and cap the list. Best-effort — any I/O
/// error is logged, never propagated.
pub fn record_location(dirs: &AppDirs, location: RecentLocation) {
    if let Some(file) = dirs.config_file(RECENT_FILE) {
        record_in(&file, location);
    }
}

/// Every stored token, most-recent-first, unfiltered: a host whose tokens are
/// not paths decides for itself which ones still resolve.
#[must_use]
pub fn locations(dirs: &AppDirs) -> Vec<RecentLocation> {
    dirs.config_file(RECENT_FILE)
        .map(|file| read_raw(&file))
        .unwrap_or_default()
}

/// Record the journal or protected file at `path` (the desktop form of
/// [`record_location`]): canonicalize it so another spelling of the same file dedupes to one entry.
pub fn record(dirs: &AppDirs, path: impl AsRef<Path>) {
    match RecentLocation::from_path(path.as_ref()) {
        Some(location) => record_location(dirs, stored_token(dirs, location)),
        None => eprintln!(
            "ledgeline: not remembering {} in recents: the path is not valid UTF-8",
            path.as_ref().display()
        ),
    }
}

/// Everything recently opened that is still there, most-recent-first: journals
/// and protected files.
#[must_use]
pub fn entries(dirs: &AppDirs) -> Vec<Recent> {
    dirs.config_file(RECENT_FILE)
        .map(|file| usable_entries(&file, portable_drive(dirs)).collect())
        .unwrap_or_default()
}

/// The first of [`entries`], looking no further than it has to (as
/// [`most_recent`]): the books an app starts on.
#[must_use]
pub fn last(dirs: &AppDirs) -> Option<Recent> {
    dirs.config_file(RECENT_FILE)
        .and_then(|file| usable_entries(&file, portable_drive(dirs)).next())
}

/// The books opened last, when they were on a drive that isn't there now: one
/// that was pulled out, or is locked. `None` when they are where they were, or
/// were deleted from a disk that is there.
#[must_use]
pub fn away(dirs: &AppDirs) -> Option<PathBuf> {
    let file = dirs.config_file(RECENT_FILE)?;
    let first = read_raw(&file).into_iter().next()?;
    let path = resolved_path(&first, portable_drive(dirs));
    drive_is_away(&path).then_some(path)
}

/// Whether `path` is on a drive that comes and goes, and it has gone.
fn drive_is_away(path: &Path) -> bool {
    let drive = if cfg!(windows) {
        lettered_drive_of(path)
    } else {
        attached_drive_of(path)
    };
    drive.is_some_and(|drive| !drive.exists())
}

/// The drive `path` is on, on Windows: `E:\`. A share is none: asking one that
/// doesn't answer can take long.
fn lettered_drive_of(path: &Path) -> Option<PathBuf> {
    let (drive, _) = path.to_str().and_then(drive_and_rest)?;
    Some(PathBuf::from(format!("{drive}:\\")))
}

/// The drive `path` is on, if it is where macOS and Linux put those that come
/// and go: `/Volumes/Backup`, `/media/ann/Backup`.
fn attached_drive_of(path: &Path) -> Option<PathBuf> {
    const DRIVES: [(&str, usize); 4] = [
        ("/Volumes", 1),
        ("/run/media", 2),
        ("/media", 2),
        ("/mnt", 1),
    ];
    let (all, below) = DRIVES.iter().find(|(all, _)| path.starts_with(all))?;
    let rest = path.strip_prefix(all).ok()?;
    // The journal is further down than the drive.
    (rest.components().count() > *below)
        .then(|| Path::new(all).join(rest.iter().take(*below).collect::<PathBuf>()))
}

/// The recently-opened journals that still exist on disk, most-recent-first.
/// Not protected files: see [`entries`].
#[must_use]
pub fn list(dirs: &AppDirs) -> Vec<PathBuf> {
    dirs.config_file(RECENT_FILE)
        .map(|file| list_in(&file, portable_drive(dirs)))
        .unwrap_or_default()
}

/// The most-recently-opened journal that is still a usable file, if any (the
/// CLI's default when no journal is given).
///
/// Filtering is lazy, so this stats only as far as the first usable entry rather
/// than all [`MAX_RECENTS`] of them — one `stat` on the startup path instead of
/// ten, which matters when a stale entry points at an unresponsive network mount.
#[must_use]
pub fn most_recent(dirs: &AppDirs) -> Option<PathBuf> {
    dirs.config_file(RECENT_FILE)
        .and_then(|file| usable_entries(&file, portable_drive(dirs)).find_map(Recent::journal))
}

/// The drive letter of portable mode's `data` folder, uppercase; `None` for an
/// installed app, or a portable folder on a share with no drive letter.
fn portable_drive(dirs: &AppDirs) -> Option<char> {
    dirs.portable
        .as_ref()
        .and_then(|root| root.to_str())
        .and_then(drive_and_rest)
        .map(|(drive, _)| drive)
}

/// `X:\rest` (optionally behind the `\\?\` prefix `canonicalize` adds on
/// Windows) split into the uppercase drive letter and `\rest`. Works on the
/// string, so it means the same on every platform the tests run on.
fn drive_and_rest(path: &str) -> Option<(char, &str)> {
    let path = path.strip_prefix(r"\\?\").unwrap_or(path);
    let mut chars = path.chars();
    let drive = chars.next().filter(char::is_ascii_alphabetic)?;
    let rest = chars.as_str().strip_prefix(':')?;
    rest.starts_with('\\')
        .then(|| (drive.to_ascii_uppercase(), rest))
}

/// The token to store for `location`: drive-relative when portable mode is on
/// and the journal is on the portable folder's drive, else `location` as is.
fn stored_token(dirs: &AppDirs, location: RecentLocation) -> RecentLocation {
    portable_drive(dirs)
        .and_then(|portable| {
            drive_and_rest(location.as_str())
                .filter(|(drive, _)| *drive == portable)
                .map(|(_, rest)| RecentLocation::new(rest))
        })
        .unwrap_or(location)
}

/// The path a stored token names: a drive-relative one (`\Books\…`, never a
/// `\\server` share) on the portable folder's current drive.
fn resolved_path(location: &RecentLocation, drive: Option<char>) -> PathBuf {
    let token = location.as_str();
    match drive {
        Some(drive) if token.starts_with('\\') && !token.starts_with(r"\\") => {
            PathBuf::from(format!("{drive}:{token}"))
        }
        _ => location.to_path(),
    }
}

/// A concise, human-readable label for a recent-journal menu entry: the path with
/// the user's home directory collapsed to `~` when applicable.
///
/// The home directory is read here for DISPLAY only — it decides no location,
/// so it is not part of [`AppDirs`].
#[cfg(feature = "gui")]
#[must_use]
pub fn display_label(path: &Path) -> String {
    label_under(path, dirs::home_dir().as_deref())
}

/// [`display_label`] with the home directory passed in, for tests.
///
/// Both sides go through `dunce::simplified` first: a recent entry is
/// canonicalized, which on Windows spells it `\\?\C:\Users\…`, while the home
/// directory is plain `C:\Users\…` — and `strip_prefix` compares prefix
/// components, so the two would never match and every label would show the
/// verbatim form. Elsewhere `simplified` is the identity.
#[cfg(feature = "gui")]
fn label_under(path: &Path, home: Option<&Path>) -> String {
    let path = dunce::simplified(path);
    if let Some(home) = home
        && let Ok(relative) = path.strip_prefix(dunce::simplified(home))
    {
        return format!("~/{}", relative.display());
    }
    path.display().to_string()
}

/// Canonicalize to an absolute path for stable dedup keys, falling back to a
/// plain absolute path (then the input) if the file cannot be resolved.
fn canonicalize(path: &Path) -> PathBuf {
    std::fs::canonicalize(path)
        .or_else(|_| std::path::absolute(path))
        .unwrap_or_else(|_| path.to_path_buf())
}

/// What the store at a given path currently holds.
enum Stored {
    /// No file there — an empty list, and nothing to preserve.
    Missing,
    /// A well-formed list (possibly empty).
    Entries(Vec<RecentLocation>),
    /// Present, but unreadable or not a JSON array of strings. Distinguished
    /// from [`Missing`](Self::Missing) precisely so it is never silently
    /// overwritten.
    Corrupt,
}

/// Move `entry` to the front of the store at `file`, deduped and capped.
///
/// If the existing store is unreadable it is moved aside rather than overwritten:
/// reading a corrupt file as "no history" and then writing a fresh one-entry list
/// over it would destroy a history we had merely failed to *parse*.
fn record_in(file: &Path, entry: RecentLocation) {
    let existing = match read_stored(file) {
        Stored::Entries(entries) => entries,
        Stored::Missing => Vec::new(),
        Stored::Corrupt => {
            set_corrupt_aside(file);
            Vec::new()
        }
    };
    let entries: Vec<RecentLocation> = std::iter::once(entry.clone())
        .chain(existing.into_iter().filter(|old| old != &entry))
        .take(MAX_RECENTS)
        .collect();
    write_raw(file, &entries);
}

/// Read the store at `file`, keeping only entries that are usable journals.
fn list_in(file: &Path, drive: Option<char>) -> Vec<PathBuf> {
    usable_entries(file, drive)
        .filter_map(Recent::journal)
        .collect()
}

/// The stored entries, read as paths, that can be opened — filtered
/// **lazily** so a caller that needs only the first ([`most_recent`]) does not
/// stat the whole list.
/// `drive` resolves portable mode's drive-relative entries.
fn usable_entries(file: &Path, drive: Option<char>) -> impl Iterator<Item = Recent> {
    read_raw(file)
        .into_iter()
        .filter_map(move |location| Recent::at(resolved_path(&location, drive)))
}

/// Whether `path` is something that can actually be opened as a journal.
///
/// `Path::exists` was not enough: it is equally true for a directory, a device
/// node, a unix socket, or a FIFO — and since [`most_recent`] picks the file the
/// app opens with no arguments, a FIFO here would block startup forever rather
/// than fail. Symlinks are followed, so a symlinked journal still qualifies.
///
/// Known residual cost, unchanged by this fix: this is a blocking `stat`, so an
/// entry on an unresponsive network mount can still stall startup. Bounding that
/// needs a watchdog thread, which is more machinery than a recents list warrants;
/// [`most_recent`]'s laziness reduces the exposure to the first entry only.
fn is_regular_file(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|meta| meta.is_file())
}

/// Read the raw stored list, treating anything unreadable as empty. Callers that
/// need to tell "missing" from "corrupt" use [`read_stored`].
fn read_raw(file: &Path) -> Vec<RecentLocation> {
    match read_stored(file) {
        Stored::Entries(entries) => entries,
        Stored::Missing | Stored::Corrupt => Vec::new(),
    }
}

/// Classify the store at `file`.
fn read_stored(file: &Path) -> Stored {
    let Ok(text) = std::fs::read_to_string(file) else {
        // Absent, unreadable, or not UTF-8. Only a genuine absence is safe to
        // treat as "no history"; anything else is content we failed to read.
        return if file.exists() {
            Stored::Corrupt
        } else {
            Stored::Missing
        };
    };
    serde_json::from_str::<Vec<RecentLocation>>(&text).map_or(Stored::Corrupt, Stored::Entries)
}

/// Rename an unreadable store to `recent.json.corrupt` so its bytes survive for
/// recovery and the next write starts from a clean file.
fn set_corrupt_aside(file: &Path) {
    let aside = file.with_extension("json.corrupt");
    match ledgeline_core::pinned::rename_replacing(file, &aside) {
        Ok(()) => eprintln!(
            "ledgeline: recents file {} was unreadable; kept a copy at {} and started a new list",
            file.display(),
            aside.display()
        ),
        Err(error) => eprintln!(
            "ledgeline: could not set aside unreadable recents {}: {error}",
            file.display()
        ),
    }
}

/// Persist `entries` as pretty JSON, creating the config directory if needed.
///
/// Written through [`ledgeline_core::edit::atomic_write`] (temp file, `fsync`,
/// `rename`) rather than `fs::write`, so a crash or a full disk mid-write leaves
/// the previous store intact instead of a truncated file that would read back as
/// corrupt. A store created here is owner-only. Any failure is logged and
/// swallowed so a write error can never abort the app.
fn write_raw(file: &Path, entries: &[RecentLocation]) {
    if let Some(parent) = file.parent()
        && let Err(error) = std::fs::create_dir_all(parent)
    {
        eprintln!(
            "ledgeline: could not create config dir {}: {error}",
            parent.display()
        );
        return;
    }
    match serde_json::to_string_pretty(entries) {
        Ok(json) => {
            if let Err(error) = ledgeline_core::edit::atomic_write(file, json.as_bytes()) {
                eprintln!(
                    "ledgeline: could not write recents {}: {error}",
                    file.display()
                );
            }
        }
        Err(error) => eprintln!("ledgeline: could not serialize recents: {error}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    /// Each system's rule on every one of them: only Windows would run its own.
    #[test]
    fn the_drive_books_are_on() {
        let lettered = |path: &str| lettered_drive_of(Path::new(path));
        let drive = Some(PathBuf::from(r"E:\"));
        assert_eq!(lettered(r"E:\Books\main.journal"), drive);
        assert_eq!(lettered(r"\\?\e:\Our Books.dmg"), drive);
        assert_eq!(lettered(r"\\server\books\main.journal"), None);
        assert_eq!(lettered(r"\\?\UNC\server\books\main.journal"), None);
        assert_eq!(lettered("main.journal"), None);

        let attached = |path: &str| attached_drive_of(Path::new(path));
        assert_eq!(
            attached("/Volumes/Backup/b/main.journal"),
            Some("/Volumes/Backup".into())
        );
        assert_eq!(
            attached("/run/media/ann/Backup/main.journal"),
            Some("/run/media/ann/Backup".into())
        );
        assert_eq!(attached("/media/ann/main.journal"), None);
        assert_eq!(attached("/Volumes/main.journal"), None);
        assert_eq!(attached("/home/ann/main.journal"), None);
    }

    /// Only the last books, and only when their whole drive is gone.
    #[cfg(not(windows))]
    #[test]
    fn books_on_a_drive_that_is_gone_are_away() {
        assert!(drive_is_away(Path::new(
            "/Volumes/No Such Drive 61A9/b/main.journal"
        )));
        assert!(drive_is_away(Path::new(
            "/media/ann/No Such Drive 61A9/Our Books.dmg"
        )));
        assert!(!drive_is_away(Path::new("/Volumes/main.journal")));
        assert!(!drive_is_away(Path::new("/no/such/folder/main.journal")));

        let root = tempfile::tempdir().expect("a scratch folder");
        let dirs = AppDirs::under(root.path());
        assert_eq!(away(&dirs), None);
        let gone = Path::new("/Volumes/No Such Drive 61A9/main.journal");
        record_location(&dirs, RecentLocation::new(gone.display().to_string()));
        assert_eq!(away(&dirs), Some(gone.to_path_buf()));
        let here = root.path().join("main.journal");
        std::fs::write(&here, "").expect("a journal");
        record(&dirs, &here);
        assert_eq!(away(&dirs), None);
    }

    #[cfg(feature = "gui")]
    #[test]
    fn labels_collapse_the_home_directory() {
        let home = Path::new("/Users/me");
        assert_eq!(
            label_under(Path::new("/Users/me/books/main.journal"), Some(home)),
            "~/books/main.journal"
        );
        assert_eq!(
            label_under(Path::new("/srv/books/main.journal"), Some(home)),
            "/srv/books/main.journal"
        );
        assert_eq!(label_under(Path::new("/a.journal"), None), "/a.journal");
    }

    /// A canonical (verbatim) recent entry still collapses against a plain
    /// home directory, and is shown without the `\\?\` prefix.
    #[cfg(all(feature = "gui", windows))]
    #[test]
    fn verbatim_entries_collapse_against_a_plain_home() {
        let home = Path::new(r"C:\Users\me");
        assert_eq!(
            label_under(Path::new(r"\\?\C:\Users\me\books\main.journal"), Some(home)),
            r"~/books\main.journal"
        );
        assert_eq!(
            label_under(Path::new(r"\\?\D:\books\main.journal"), Some(home)),
            r"D:\books\main.journal"
        );
    }

    /// The desktop token for `path`.
    fn loc(path: &Path) -> RecentLocation {
        RecentLocation::from_path(path).expect("UTF-8 test path")
    }

    /// The stored tokens, read back as paths.
    fn raw_paths(store: &Path) -> Vec<PathBuf> {
        read_raw(store)
            .iter()
            .map(RecentLocation::to_path)
            .collect()
    }

    /// Write raw path entries, as an older build (or a hand edit) would.
    fn write_paths(store: &Path, paths: &[PathBuf]) {
        let entries: Vec<RecentLocation> = paths
            .iter()
            .map(|p| RecentLocation::new(p.to_str().expect("UTF-8")))
            .collect();
        write_raw(store, &entries);
    }

    /// Create an empty file at `dir/name` and return its path (so `canonicalize`
    /// during `record_in` resolves an existing file).
    fn touch(dir: &Path, name: &str) -> PathBuf {
        let path = dir.join(name);
        fs::write(&path, "").expect("write temp journal");
        path
    }

    #[test]
    fn record_moves_to_front_and_dedupes() {
        let dir = TempDir::new().expect("temp dir");
        let store = dir.path().join("recent.json");
        let a = touch(dir.path(), "a.journal");
        let b = touch(dir.path(), "b.journal");
        let c = touch(dir.path(), "c.journal");

        record_in(&store, loc(&a));
        record_in(&store, loc(&b));
        record_in(&store, loc(&c));
        // Most-recent-first.
        assert_eq!(
            raw_paths(&store),
            vec![canonicalize(&c), canonicalize(&b), canonicalize(&a)]
        );

        // Re-recording an older entry moves it to the front without duplicating.
        record_in(&store, loc(&a));
        assert_eq!(
            raw_paths(&store),
            vec![canonicalize(&a), canonicalize(&c), canonicalize(&b)]
        );

        // A different spelling of the same file dedupes to one canonical entry.
        record_in(&store, loc(&dir.path().join("./b.journal")));
        let entries = raw_paths(&store);
        assert_eq!(entries.first(), Some(&canonicalize(&b)));
        assert_eq!(
            entries.iter().filter(|p| **p == canonicalize(&b)).count(),
            1,
            "the same file must appear only once"
        );
    }

    #[test]
    fn record_caps_at_max() {
        let dir = TempDir::new().expect("temp dir");
        let store = dir.path().join("recent.json");
        let total = MAX_RECENTS + 3;
        let paths: Vec<PathBuf> = (0..total)
            .map(|i| touch(dir.path(), &format!("j{i}.journal")))
            .collect();
        for path in &paths {
            record_in(&store, loc(path));
        }

        let entries = raw_paths(&store);
        assert_eq!(entries.len(), MAX_RECENTS, "capped at MAX_RECENTS");
        // The last-recorded is at the front; the oldest few were dropped.
        assert_eq!(entries.first(), Some(&canonicalize(paths.last().unwrap())));
        assert!(
            !entries.contains(&canonicalize(&paths[0])),
            "the oldest entry is evicted once the cap is exceeded"
        );
    }

    #[test]
    fn list_skips_missing_paths() {
        let dir = TempDir::new().expect("temp dir");
        let store = dir.path().join("recent.json");
        let present = touch(dir.path(), "present.journal");
        let missing = dir.path().join("gone.journal"); // never created

        write_paths(
            &store,
            &[canonicalize(&present), missing, canonicalize(&present)],
        );
        // `list_in` keeps only entries that still exist on disk.
        assert_eq!(list_in(&store, None), vec![canonicalize(&present); 2]);
    }

    #[test]
    fn missing_or_corrupt_store_reads_empty() {
        let dir = TempDir::new().expect("temp dir");
        let store = dir.path().join("recent.json");
        // Missing file.
        assert!(raw_paths(&store).is_empty());
        // Corrupt / non-array content.
        fs::write(&store, "{ not valid json ]").expect("write garbage");
        assert!(raw_paths(&store).is_empty());
    }

    /// SEC-10 / DL-6: entries must be regular FILES. `exists()` is also true for
    /// a directory, and for a FIFO — which `most_recent()` would hand to the
    /// journal reader, hanging startup instead of failing.
    #[test]
    fn list_skips_entries_that_are_not_regular_files() {
        let dir = TempDir::new().expect("temp dir");
        let store = dir.path().join("recent.json");
        let journal = touch(dir.path(), "real.journal");
        let subdir = dir.path().join("a-directory");
        fs::create_dir(&subdir).expect("create dir");

        write_paths(&store, &[canonicalize(&subdir), canonicalize(&journal)]);

        assert!(subdir.exists(), "the decoy really is present on disk");
        assert_eq!(
            list_in(&store, None),
            vec![canonicalize(&journal)],
            "a directory must not be offered as a recent journal"
        );
        assert_eq!(
            usable_entries(&store, None).next(),
            Some(Recent::Journal(canonicalize(&journal))),
            "most_recent's lazy filter must skip past it too"
        );
    }

    /// The corrupt-store path must not erase history beyond recovery: the bytes
    /// are moved aside so they can be recovered by hand.
    #[test]
    fn a_corrupt_store_is_preserved_rather_than_erased() {
        let dir = TempDir::new().expect("temp dir");
        let store = dir.path().join("recent.json");
        let journal = touch(dir.path(), "j.journal");
        fs::write(&store, "{ not valid json ]").expect("write garbage");

        record_in(&store, loc(&journal));

        let aside = store.with_extension("json.corrupt");
        assert_eq!(
            fs::read_to_string(&aside).expect("the unreadable bytes are kept"),
            "{ not valid json ]"
        );
        assert_eq!(
            raw_paths(&store),
            vec![canonicalize(&journal)],
            "and the store recovers rather than staying broken"
        );
    }

    /// An absent store is NOT corrupt — recording into a fresh config dir must
    /// not leave a stray `.corrupt` file behind.
    #[test]
    fn a_missing_store_is_not_treated_as_corrupt() {
        let dir = TempDir::new().expect("temp dir");
        let store = dir.path().join("recent.json");
        let journal = touch(dir.path(), "j.journal");

        record_in(&store, loc(&journal));

        assert!(!store.with_extension("json.corrupt").exists());
        assert_eq!(raw_paths(&store), vec![canonicalize(&journal)]);
    }

    /// `write_raw` goes through the hardened atomic write, so the store lands
    /// complete and owner-only, and no temp file is left in the config dir.
    #[test]
    fn the_store_is_written_atomically_and_owner_only() {
        let dir = TempDir::new().expect("temp dir");
        let store = dir.path().join("recent.json");
        let journal = touch(dir.path(), "j.journal");

        record_in(&store, loc(&journal));

        let leftovers: Vec<PathBuf> = fs::read_dir(dir.path())
            .expect("read config dir")
            .filter_map(|entry| entry.ok().map(|e| e.path()))
            .filter(|p| p.to_string_lossy().contains(".ledgeline-"))
            .collect();
        assert!(
            leftovers.is_empty(),
            "temp files left behind: {leftovers:?}"
        );

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&store).expect("stat").permissions().mode() & 0o777;
            assert_eq!(
                mode & !0o600,
                0,
                "a freshly created recents store must not be wider than 0600, got {mode:o}"
            );
        }
    }

    #[test]
    fn record_creates_missing_config_dir() {
        let dir = TempDir::new().expect("temp dir");
        // Nested, not-yet-existing directory: `write_raw` must create it.
        let store = dir.path().join("nested").join("deeper").join("recent.json");
        let journal = touch(dir.path(), "j.journal");
        record_in(&store, loc(&journal));
        assert_eq!(raw_paths(&store), vec![canonicalize(&journal)]);
    }

    /// A `recent.json` written before tokens existed — an array of absolute
    /// path strings — must load unchanged, and a store written now must still
    /// be that shape so an older build can read it.
    #[test]
    fn the_file_format_is_the_path_array_it_always_was() {
        let dir = TempDir::new().expect("temp dir");
        let store = dir.path().join("recent.json");
        let journal = touch(dir.path(), "old.journal");
        let canonical = canonicalize(&journal);
        let legacy = serde_json::to_string_pretty(&vec![canonical.clone()]).expect("json");
        fs::write(&store, &legacy).expect("write legacy store");

        assert_eq!(list_in(&store, None), vec![canonical.clone()]);

        let other = touch(dir.path(), "new.journal");
        record_in(&store, loc(&other));
        let reread: Vec<PathBuf> =
            serde_json::from_str(&fs::read_to_string(&store).expect("read")).expect("old shape");
        assert_eq!(reread, vec![canonicalize(&other), canonical]);
    }

    /// A host token that is not a path (an iOS bookmark id) round-trips and
    /// dedupes like any other, and is never offered as a desktop path.
    #[test]
    fn an_opaque_token_round_trips_and_is_not_a_usable_path() {
        let dir = TempDir::new().expect("temp dir");
        let store = dir.path().join("recent.json");
        let bookmark = RecentLocation::new("bookmark:6F1C-77A2");
        record_in(&store, bookmark.clone());
        record_in(&store, RecentLocation::new("bookmark:other"));
        record_in(&store, bookmark.clone());

        assert_eq!(
            read_raw(&store),
            vec![bookmark, RecentLocation::new("bookmark:other")]
        );
        assert!(
            list_in(&store, None).is_empty(),
            "a bookmark id is not a file"
        );
    }

    /// A protected file is remembered as itself, a folder-shaped one too, and is
    /// never handed to a caller that would read it as a journal.
    #[test]
    fn a_protected_file_is_kept_and_told_apart_from_a_journal() {
        let dir = TempDir::new().expect("temp dir");
        let dirs = AppDirs::under(dir.path());
        let journal = touch(dir.path(), "main.journal");
        let locked = touch(dir.path(), "Our Books.dmg");
        let bundle = dir.path().join("Old Books.sparsebundle");
        fs::create_dir(&bundle).expect("create bundle");
        for path in [&journal, &bundle, &locked] {
            record(&dirs, path);
        }

        let locked = Recent::Protected(canonicalize(&locked));
        assert_eq!(
            entries(&dirs),
            [
                locked.clone(),
                Recent::Protected(canonicalize(&bundle)),
                Recent::Journal(canonicalize(&journal)),
            ]
        );
        assert_eq!(last(&dirs), Some(locked.clone()));
        assert_eq!(list(&dirs), [canonicalize(&journal)]);
        assert_eq!(most_recent(&dirs), Some(canonicalize(&journal)));

        // Away on a drive that isn't plugged in: passed over, not forgotten.
        fs::remove_file(locked.path()).expect("unplug");
        assert_eq!(entries(&dirs).len(), 2);
        assert_eq!(locations(&dirs).len(), 3);
    }

    /// The public entry points read the injected config dir, not the
    /// environment.
    #[test]
    fn the_store_lives_in_the_injected_config_dir() {
        let dir = TempDir::new().expect("temp dir");
        let dirs = AppDirs::under(dir.path());
        let journal = touch(dir.path(), "j.journal");
        record(&dirs, &journal);
        assert!(dir.path().join("config").join("recent.json").is_file());
        assert_eq!(most_recent(&dirs), Some(canonicalize(&journal)));
        assert_eq!(locations(&dirs), vec![loc(&journal)]);

        let no_config = AppDirs {
            config_dir: None,
            ..AppDirs::under(dir.path())
        };
        record(&no_config, &journal);
        assert!(list(&no_config).is_empty());
    }

    /// Portable mode with its `data` folder at `root`.
    fn portable_on(root: &str) -> AppDirs {
        AppDirs {
            portable: Some(PathBuf::from(root)),
            ..AppDirs::under("/x")
        }
    }

    #[test]
    fn drive_letters_are_read_with_or_without_the_verbatim_prefix() {
        assert_eq!(
            drive_and_rest(r"e:\Books\a.journal"),
            Some(('E', r"\Books\a.journal"))
        );
        assert_eq!(
            drive_and_rest(r"\\?\E:\Books\a.journal"),
            Some(('E', r"\Books\a.journal"))
        );
        assert_eq!(drive_and_rest(r"\\server\share\a.journal"), None);
        assert_eq!(drive_and_rest("/Users/me/a.journal"), None);
        assert_eq!(drive_and_rest("E:relative"), None);
    }

    #[test]
    fn portable_mode_stores_journals_on_its_own_drive_without_the_letter() {
        let dirs = portable_on(r"E:\Ledgeline\data");
        let same = RecentLocation::new(r"\\?\E:\Books\home.journal");
        assert_eq!(stored_token(&dirs, same).as_str(), r"\Books\home.journal");
        let other = RecentLocation::new(r"\\?\C:\Users\me\home.journal");
        assert_eq!(stored_token(&dirs, other.clone()), other);
    }

    #[test]
    fn an_installed_app_or_a_share_keeps_full_paths() {
        let location = RecentLocation::new(r"E:\Books\home.journal");
        assert_eq!(
            stored_token(&AppDirs::under("/x"), location.clone()),
            location
        );
        let on_share = portable_on(r"\\server\tools\Ledgeline\data");
        assert_eq!(stored_token(&on_share, location.clone()), location);
    }

    #[test]
    fn drive_relative_entries_resolve_on_the_current_drive() {
        let entry = RecentLocation::new(r"\Books\home.journal");
        assert_eq!(
            resolved_path(&entry, Some('F')),
            PathBuf::from(r"F:\Books\home.journal")
        );
        assert_eq!(
            resolved_path(&entry, None),
            PathBuf::from(r"\Books\home.journal")
        );
        let share = RecentLocation::new(r"\\server\share\a.journal");
        assert_eq!(resolved_path(&share, Some('F')), share.to_path());
        let full = RecentLocation::new(r"C:\Books\a.journal");
        assert_eq!(resolved_path(&full, Some('F')), full.to_path());
    }

    #[test]
    fn a_unix_path_is_never_rewritten() {
        let dirs = portable_on(r"E:\Ledgeline\data");
        let unix = RecentLocation::new("/Users/me/home.journal");
        assert_eq!(stored_token(&dirs, unix.clone()), unix);
        assert_eq!(resolved_path(&unix, Some('E')), unix.to_path());
    }
}
