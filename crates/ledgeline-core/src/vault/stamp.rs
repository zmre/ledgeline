//! What a folder looks like now, for apps that get no change events (iOS):
//! two looks, compared, say which files moved in between.
//!
//! A [`FolderStamp`] lists every file a watcher would report, each with its
//! size, modification time, identity (`dev`, `ino`) and whether it is
//! downloaded. It costs one listing per folder and reads no file, so a file
//! rewritten with the same size and time looks unchanged: whoever needs to
//! be sure compares contents too.

use std::collections::BTreeMap;
use std::time::SystemTime;

use super::{Availability, Entry, EntryKind, FileIdentity, Vault, VaultPath};

/// The most files a stamp lists. A books folder holds hundreds; past this
/// the rest are not followed, rather than a refresh walking someone's whole
/// drive.
pub const MAX_STAMPED_FILES: usize = 50_000;

/// One file as a listing describes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Stamp {
    size: u64,
    modified: SystemTime,
    identity: Option<FileIdentity>,
    not_downloaded: bool,
}

impl Stamp {
    fn of(entry: &Entry) -> Self {
        Self {
            size: entry.size,
            modified: entry.modified,
            identity: entry.identity,
            not_downloaded: entry.availability == Availability::NotDownloaded,
        }
    }
}

/// A folder as last looked at: its files (hidden ones skipped) and, apart,
/// the one hidden folder its page settings live in. See the
/// [module docs](self).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FolderStamp {
    files: BTreeMap<VaultPath, Stamp>,
    settings: BTreeMap<VaultPath, Stamp>,
    truncated: bool,
}

/// What moved between two [`FolderStamp`]s.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FolderDiff {
    /// Files added, changed or removed (hidden ones aside), and downloaded
    /// now: what can be applied.
    pub changed: Vec<VaultPath>,
    /// Every file listed but not downloaded now, changed or not, the
    /// settings folder's included.
    pub not_downloaded: Vec<VaultPath>,
    /// What moved in the settings folder, downloaded or not.
    pub settings: Vec<VaultPath>,
}

impl FolderStamp {
    /// List `vault` now. `settings_dir` is the hidden folder to list too
    /// (`.mbr`), whole; folders named in `skip` are passed over at any depth.
    /// Folders that can't be listed are skipped: their files count as
    /// removed.
    #[must_use]
    pub fn take(vault: &dyn Vault, settings_dir: &str, skip: &[&str]) -> Self {
        let mut budget = MAX_STAMPED_FILES;
        // The settings first: a huge folder must not crowd them out.
        let settings = VaultPath::new(settings_dir)
            .map(|dir| walk(vault, dir, true, skip, &mut budget))
            .unwrap_or_default();
        let files = walk(vault, VaultPath::root(), false, skip, &mut budget);
        Self {
            files,
            settings,
            truncated: budget == 0,
        }
    }

    /// Whether the folder had more than [`MAX_STAMPED_FILES`] files, the rest
    /// of them left out.
    #[must_use]
    pub fn truncated(&self) -> bool {
        self.truncated
    }

    /// Every file listed but not downloaded, the settings folder's included.
    pub fn not_downloaded(&self) -> impl Iterator<Item = &VaultPath> {
        self.files
            .iter()
            .chain(&self.settings)
            .filter(|(_, stamp)| stamp.not_downloaded)
            .map(|(path, _)| path)
    }

    /// What moved from `self` to `now`.
    #[must_use]
    pub fn diff(&self, now: &Self) -> FolderDiff {
        FolderDiff {
            changed: moved(&self.files, &now.files)
                .filter(|path| !now.files.get(*path).is_some_and(|s| s.not_downloaded))
                .cloned()
                .collect(),
            not_downloaded: now.not_downloaded().cloned().collect(),
            settings: moved(&self.settings, &now.settings).cloned().collect(),
        }
    }
}

/// The paths whose stamp is not the same in both: added or changed ones
/// first, then removed ones.
fn moved<'a>(
    before: &'a BTreeMap<VaultPath, Stamp>,
    now: &'a BTreeMap<VaultPath, Stamp>,
) -> impl Iterator<Item = &'a VaultPath> {
    now.iter()
        .filter(|(path, stamp)| before.get(*path) != Some(stamp))
        .map(|(path, _)| path)
        .chain(before.keys().filter(|path| !now.contains_key(*path)))
}

/// Every file under `dir`, stamped, at most `budget` of them. Hidden
/// entries are skipped unless `hidden`; symbolic links are not followed, as
/// a watcher does not follow them.
fn walk(
    vault: &dyn Vault,
    dir: VaultPath,
    hidden: bool,
    skip: &[&str],
    budget: &mut usize,
) -> BTreeMap<VaultPath, Stamp> {
    let mut files = BTreeMap::new();
    let mut pending = vec![dir];
    while let Some(dir) = pending.pop() {
        if *budget == 0 {
            break;
        }
        let Ok(entries) = vault.list_dir(&dir, Some(*budget)) else {
            continue;
        };
        for entry in entries {
            let name = entry.path.file_name();
            if !hidden && name.is_some_and(|n| n.starts_with('.')) {
                continue;
            }
            match entry.kind {
                EntryKind::Dir if name.is_some_and(|n| skip.contains(&n)) => {}
                EntryKind::Dir => pending.push(entry.path),
                EntryKind::File if *budget > 0 => {
                    *budget -= 1;
                    files.insert(entry.path.clone(), Stamp::of(&entry));
                }
                EntryKind::File | EntryKind::Symlink | EntryKind::Other => {}
            }
        }
    }
    files
}

#[cfg(test)]
mod tests {
    use super::super::MemVault;
    use super::*;

    fn vp(s: &str) -> VaultPath {
        VaultPath::new(s).unwrap()
    }

    fn take(vault: &MemVault) -> FolderStamp {
        FolderStamp::take(vault, ".mbr", &["target"])
    }

    #[test]
    fn a_stamp_lists_what_a_watcher_would_see() {
        let vault = MemVault::new()
            .with_file("books.journal", "x")
            .with_file("invoices/105.md", "y")
            .with_file("web/target/out.md", "built")
            .with_file(".git/index", "z")
            .with_file("invoices/.105.md.swp", "w")
            .with_file(".mbr/config.toml", "v");
        let stamp = take(&vault);
        let files: Vec<&str> = stamp.files.keys().map(VaultPath::as_str).collect();
        assert_eq!(files, vec!["books.journal", "invoices/105.md"]);
        let settings: Vec<&str> = stamp.settings.keys().map(VaultPath::as_str).collect();
        assert_eq!(settings, vec![".mbr/config.toml"]);
        assert!(!stamp.truncated());
    }

    #[test]
    fn the_diff_is_what_moved_and_skips_what_is_not_downloaded() {
        let vault = MemVault::new()
            .with_file("books.journal", "x")
            .with_file("invoices/105.md", "y")
            .with_file("invoices/106.md", "y");
        let before = take(&vault);
        assert_eq!(before.diff(&before), FolderDiff::default(), "nothing moved");

        vault
            .write_atomic(&vp("invoices/105.md"), b"longer")
            .unwrap();
        vault.remove_file(&vp("invoices/106.md")).unwrap();
        vault.write_atomic(&vp("invoices/107.md"), b"new").unwrap();
        vault.set_availability("books.journal", Availability::NotDownloaded);
        let now = take(&vault);
        let diff = before.diff(&now);
        assert_eq!(
            diff.changed,
            vec![
                vp("invoices/105.md"),
                vp("invoices/107.md"),
                vp("invoices/106.md")
            ]
        );
        assert_eq!(diff.not_downloaded, vec![vp("books.journal")]);
        assert!(diff.settings.is_empty());

        // Downloaded since: a change, applied by the next refresh.
        vault.set_availability("books.journal", Availability::Local);
        let later = take(&vault);
        assert_eq!(now.diff(&later).changed, vec![vp("books.journal")]);

        vault.create_dir_all(&vp(".mbr")).unwrap();
        vault
            .write_atomic(&vp(".mbr/config.toml"), b"theme = 'x'")
            .unwrap();
        let configured = take(&vault);
        let diff = later.diff(&configured);
        assert_eq!(diff.settings, vec![vp(".mbr/config.toml")]);
        assert!(diff.changed.is_empty(), "hidden: not the books' change");
    }
}
