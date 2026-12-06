//! Files a journal includes that are OUTSIDE the folder the app was granted,
//! and the user's answer to "where is it?" — a file or folder they located
//! with the system picker.
//!
//! # Why
//!
//! On the desktop a symlink out of the journal folder is followed, as hledger
//! follows it ([`ledgeline_core::vault`]'s "links out of the root"). A phone
//! only reads what the user granted: the folder (or one file) picked in the
//! document picker. `include shared.journal`, where `shared.journal` links to
//! `~/Dropbox/shared.journal` on the Mac, cannot be read there — and iCloud
//! Drive may not sync the link at all, so the include is simply missing.
//!
//! The fix is the user's: **Locate…** each such include, once, in the picker.
//! The app keeps the pick as a security-scoped bookmark on the saved books and
//! hands this crate a map from the include's IN-FOLDER name to where the pick
//! lives ([`CoordinatedVault::with_located`](crate::CoordinatedVault::with_located)).
//!
//! # What is reported ([`LocateItem`])
//!
//! A [`LocateItem`] names the unit the user locates, always by its name inside
//! the granted folder — never by where a link leads:
//!
//! - **A link out of the folder** ([`unreachable_link`]): `shared.journal ->
//!   /Users/me/Dropbox/shared.journal` is the file `shared.journal`; a
//!   directory link `archive -> /Volumes/x/archive` on the way to
//!   `archive/2026.journal` is the FOLDER `archive`, so one pick serves every
//!   file under it. Decided from the link itself (`lstat`/`readlink`, which the
//!   grant allows) — never by reading the target, which the sandbox refuses
//!   (`EPERM`) or which does not exist on this device (`ENOENT`: a Mac path).
//! - **A broken link**, wherever it points: the same, since nothing can be
//!   read through it.
//! - **A missing include** ([`missing_unit`]): the shallowest missing part of
//!   its path — the file itself when its folder is here, else the first
//!   missing folder (a folder link iCloud did not sync, most likely).
//!
//! The only thing a [`LocateItem`] says about a link's target is its last
//! component ([`LocateItem::hint`]), what `readlink` already shows, so the app
//! can say which file to look for.
//!
//! # How a located file is served
//!
//! See [`CoordinatedVault`](crate::CoordinatedVault)'s "Located files": every
//! read, [`Vault::replace`](ledgeline_core::vault::Vault::replace), availability
//! check and download request for the in-folder name (or anything below a
//! located folder) goes to the located place, through the same coordinated,
//! dataless-aware vault the folder itself uses.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ledgeline_core::vault::{Vault, VaultError, VaultPath};

use crate::coordinated_vault::CoordinatedVault;
use crate::coordinator::FileCoordinator;

/// Whether the user is asked for a file or a folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(target_vendor = "apple", derive(uniffi::Enum))]
pub enum LocateKind {
    File,
    Folder,
}

/// One include the device cannot read because it is outside the granted
/// folder. See the [module docs](self).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(target_vendor = "apple", derive(uniffi::Record))]
pub struct LocateItem {
    /// The in-folder name, relative to the granted folder (`shared.journal`,
    /// `archive`) — or, for an include that leaves the folder by a path, that
    /// path as the journal names it from the folder (`../shared/rules.journal`,
    /// `/Users/me/shared.journal`, `~/books/x.journal`): the key the app stores
    /// the pick under and passes back.
    pub path: String,
    pub kind: LocateKind,
    /// The last component of where the link pointed (`shared.journal` for
    /// `-> /Users/me/Dropbox/shared.journal`), when there is a link: which
    /// file to look for. Never more of the target than that.
    pub hint: Option<String>,
}

/// The most links one in-folder path may pass through before giving up, the
/// kernel's own `ELOOP` bound.
const MAX_LINKS: usize = 40;

/// The first symlink on the way to `path` (below `root`, which is canonical)
/// that leads OUTSIDE `root` or nowhere, as the unit to locate: a link at the
/// end of `path` is a [`LocateKind::File`], one part-way down a
/// [`LocateKind::Folder`]. `None` when every link on the way stays inside and
/// resolves, or when a component is simply missing ([`missing_unit`] is the
/// question then).
///
/// Links are judged without reading their targets: `readlink` for the hint,
/// and a `realpath` whose failure — the sandbox's `EPERM`, a Mac path's
/// `ENOENT` on a phone, a dangling link — means "not readable from here". A
/// link that resolves inside the folder is walked through, so a chain that
/// leaves it later is still found. The unit keeps the in-folder spelling as
/// written (the parser's lexical name, which is also the key a pick is stored
/// under).
#[must_use]
pub fn unreachable_link(root: &Path, path: &VaultPath) -> Option<LocateItem> {
    let segments: Vec<&str> = path.segments().collect();
    let mut dir = root.to_path_buf();
    let mut links = 0;
    for (at, segment) in segments.iter().enumerate() {
        let native = dir.join(segment);
        let metadata = std::fs::symlink_metadata(&native).ok()?;
        if !metadata.file_type().is_symlink() {
            dir = native;
            continue;
        }
        links += 1;
        if links > MAX_LINKS {
            return None;
        }
        match std::fs::canonicalize(&native) {
            Ok(real) if real.starts_with(root) => dir = real,
            _ => {
                let hint = std::fs::read_link(&native).ok().and_then(|target| {
                    target
                        .file_name()
                        .and_then(|name| name.to_str())
                        .map(str::to_string)
                });
                return Some(LocateItem {
                    path: segments[..=at].join("/"),
                    kind: if at + 1 == segments.len() {
                        LocateKind::File
                    } else {
                        LocateKind::Folder
                    },
                    hint,
                });
            }
        }
    }
    None
}

/// The unit to locate for `path`, an include that read as missing: its
/// shallowest missing component under `root` — the file itself when its
/// folder is here ([`LocateKind::File`]), else the first folder that is not
/// ([`LocateKind::Folder`]: most likely a folder link that did not sync, and
/// one pick then serves every file under it). The path itself when nothing
/// is missing after all.
#[must_use]
pub fn missing_unit(root: &Path, path: &VaultPath) -> LocateItem {
    let segments: Vec<&str> = path.segments().collect();
    let missing = (1..=segments.len())
        .find(|&depth| std::fs::symlink_metadata(root.join(segments[..depth].join("/"))).is_err())
        .unwrap_or(segments.len());
    LocateItem {
        path: segments[..missing].join("/"),
        kind: if missing == segments.len() {
            LocateKind::File
        } else {
            LocateKind::Folder
        },
        hint: None,
    }
}

/// One located include: the in-folder name `at`, served from `vault` (a
/// [`CoordinatedVault`] over the located file's folder, or the located folder
/// itself) at `base` (the file's name there, or the root).
#[derive(Debug)]
pub(crate) struct Mapping {
    pub(crate) at: VaultPath,
    pub(crate) kind: LocateKind,
    pub(crate) vault: CoordinatedVault,
    pub(crate) base: VaultPath,
    /// The located place, canonical where it can be resolved: what
    /// [`Vault::follow_link_out`] reports and [`Vault::local_path`] answers.
    pub(crate) target: PathBuf,
    /// Whether the target sits in a hidden location (see
    /// [`ledgeline_core::vault::hidden_beyond`]): refused, as a link there is.
    pub(crate) hidden: bool,
}

impl Mapping {
    /// The located vault's path for `path`, which is `at` or below it.
    pub(crate) fn inner_path(&self, path: &VaultPath) -> Option<VaultPath> {
        rebase(path, &self.at, &self.base)
    }

    /// The in-folder path for `inner`, a path in the located vault.
    pub(crate) fn outer_path(&self, inner: &VaultPath) -> Option<VaultPath> {
        rebase(inner, &self.base, &self.at)
    }

    /// The native location of `path` (at or below `at`).
    pub(crate) fn native(&self, path: &VaultPath) -> Option<PathBuf> {
        self.inner_path(path)
            .map(|inner| inner.to_native(self.vault.root()))
    }
}

/// A located entry that cannot be used, named by its in-folder path only.
fn unusable(at: &VaultPath, why: &str) -> VaultError {
    VaultError::Io {
        path: at.to_string(),
        source: std::io::Error::new(std::io::ErrorKind::InvalidInput, why.to_string()),
    }
}

/// `path` (which must start with `from`) with `from` replaced by `to`.
fn rebase(path: &VaultPath, from: &VaultPath, to: &VaultPath) -> Option<VaultPath> {
    if !path.starts_with(from) {
        return None;
    }
    path.segments()
        .skip(from.segments().count())
        .try_fold(to.clone(), |built, segment| built.child(segment).ok())
}

/// The located includes of one vault, most specific first, so a file located
/// inside a located folder wins over the folder.
#[derive(Debug, Default)]
pub(crate) struct Located {
    mappings: Vec<Mapping>,
}

impl Located {
    /// Build the mappings from the app's map of in-folder name → native path,
    /// each served by a [`CoordinatedVault`] with the same `coordinator`
    /// (writes and downloads coordinated, as in the folder itself).
    ///
    /// A target that is a directory is a located folder; anything else
    /// (including one that cannot be stat'ed — a file since deleted, whose
    /// reads then fail and ask for it again) a located file.
    ///
    /// # Errors
    /// [`VaultError::InvalidPath`] for a name that is not a vault path;
    /// [`VaultError::Io`] (`InvalidInput`) for the folder itself, a relative
    /// target, or one with no usable file name.
    pub(crate) fn new(
        root: &Path,
        located: &HashMap<String, String>,
        coordinator: Option<&Arc<dyn FileCoordinator>>,
        icloud_placeholders: bool,
    ) -> Result<Self, VaultError> {
        let mut mappings = located
            .iter()
            .map(|(at, native)| {
                // The include's spelling: an in-folder name, or a path out of
                // the folder (`../shared/x.journal`, `/Users/me/x.journal`).
                let at = VaultPath::from_spelling(at)?;
                let given = PathBuf::from(native);
                let target = std::fs::canonicalize(&given).unwrap_or(given);
                if at.is_root() || !target.is_absolute() {
                    return Err(unusable(&at, "not a file or folder inside the books"));
                }
                let folder = std::fs::metadata(&target).is_ok_and(|m| m.is_dir());
                let (vault_root, base) = if folder {
                    (target.clone(), VaultPath::root())
                } else {
                    let (Some(parent), Some(name)) =
                        (target.parent(), target.file_name().and_then(|n| n.to_str()))
                    else {
                        return Err(unusable(&at, "the located file has no usable name"));
                    };
                    (parent.to_path_buf(), VaultPath::root().child(name)?)
                };
                let vault = CoordinatedVault::new(vault_root, coordinator.cloned())
                    .with_icloud_placeholders(icloud_placeholders);
                Ok(Mapping {
                    hidden: ledgeline_core::vault::hidden_beyond(root, &target).is_some(),
                    at,
                    kind: if folder {
                        LocateKind::Folder
                    } else {
                        LocateKind::File
                    },
                    vault,
                    base,
                    target,
                })
            })
            .collect::<Result<Vec<_>, VaultError>>()?;
        mappings.sort_by(|a, b| {
            b.at.segments()
                .count()
                .cmp(&a.at.segments().count())
                .then_with(|| a.at.cmp(&b.at))
        });
        Ok(Self { mappings })
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.mappings.is_empty()
    }

    /// The mapping that names `path` lexically: a located file `at == path`,
    /// or a located folder at or above it. Whether it is in force is the
    /// vault's question ([`CoordinatedVault`] asks whether the in-folder name
    /// holds something of its own).
    pub(crate) fn lookup(&self, path: &VaultPath) -> Option<&Mapping> {
        self.mappings.iter().find(|m| match m.kind {
            LocateKind::File => *path == m.at,
            LocateKind::Folder => path.starts_with(&m.at),
        })
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn vp(s: &str) -> VaultPath {
        VaultPath::new(s).unwrap()
    }

    struct Tree {
        _dir: tempfile::TempDir,
        root: PathBuf,
        outside: PathBuf,
    }

    /// `books/` (the grant) beside `outside/`, both canonical.
    fn tree() -> Tree {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().canonicalize().unwrap();
        let root = base.join("books");
        let outside = base.join("outside");
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::create_dir_all(outside.join("archive")).unwrap();
        std::fs::write(root.join("main.journal"), "").unwrap();
        std::fs::write(outside.join("x.journal"), "").unwrap();
        Tree {
            _dir: dir,
            root,
            outside,
        }
    }

    /// Every kind of link that cannot be read from the folder is found, by
    /// its in-folder name, and only its target's last component is told.
    #[test]
    fn links_out_and_broken_links_are_found_by_their_in_folder_name() {
        let t = tree();
        let link =
            |name: &str, to: &Path| std::os::unix::fs::symlink(to, t.root.join(name)).unwrap();
        link("shared.journal", &t.outside.join("x.journal"));
        link("archive", &t.outside.join("archive"));
        link(
            "gone.journal",
            Path::new("/Users/someone/Dropbox/2026.journal"),
        );
        link("alias", &t.root.join("sub"));
        std::os::unix::fs::symlink(t.outside.join("x.journal"), t.root.join("sub/deep.journal"))
            .unwrap();
        link("inside.journal", &t.root.join("main.journal"));
        link("broken.journal", &t.root.join("not-synced.journal"));

        let found = |p: &str| unreachable_link(&t.root, &vp(p));
        assert_eq!(
            found("shared.journal"),
            Some(LocateItem {
                path: "shared.journal".into(),
                kind: LocateKind::File,
                hint: Some("x.journal".into()),
            })
        );
        assert_eq!(
            found("archive/2026/q1.journal"),
            Some(LocateItem {
                path: "archive".into(),
                kind: LocateKind::Folder,
                hint: Some("archive".into()),
            })
        );
        assert_eq!(
            found("gone.journal").map(|i| (i.kind, i.hint)),
            Some((LocateKind::File, Some("2026.journal".into()))),
            "a dangling link (a Mac path on a phone) is locatable"
        );
        assert_eq!(
            found("alias/deep.journal").map(|i| i.path),
            Some("alias/deep.journal".into()),
            "an in-folder link is walked through, the spelling kept"
        );
        assert_eq!(
            found("broken.journal").map(|i| (i.kind, i.hint)),
            Some((LocateKind::File, Some("not-synced.journal".into()))),
            "a broken link inside the folder too: its target did not arrive"
        );
        assert_eq!(found("inside.journal"), None);
        assert_eq!(found("main.journal"), None);
        assert_eq!(found("missing.journal"), None, "missing is not a link");
    }

    #[test]
    fn a_missing_include_is_its_shallowest_missing_part() {
        let t = tree();
        let unit = |p: &str| missing_unit(&t.root, &vp(p));
        assert_eq!(
            unit("sub/2026.journal"),
            LocateItem {
                path: "sub/2026.journal".into(),
                kind: LocateKind::File,
                hint: None,
            }
        );
        assert_eq!(
            (
                unit("archive/2026/q1.journal").path,
                unit("archive/2026/q1.journal").kind
            ),
            ("archive".to_string(), LocateKind::Folder)
        );
    }

    #[test]
    fn mappings_pick_file_or_folder_and_the_most_specific_wins() {
        let t = tree();
        let located = Located::new(
            &t.root,
            &HashMap::from([
                (
                    "archive".to_string(),
                    t.outside.join("archive").display().to_string(),
                ),
                (
                    "archive/special.journal".to_string(),
                    t.outside.join("x.journal").display().to_string(),
                ),
            ]),
            None,
            false,
        )
        .unwrap();
        let special = located.lookup(&vp("archive/special.journal")).unwrap();
        assert_eq!(special.kind, LocateKind::File);
        assert_eq!(
            special.inner_path(&vp("archive/special.journal")),
            Some(vp("x.journal"))
        );
        let folder = located.lookup(&vp("archive/2026/q1.journal")).unwrap();
        assert_eq!(folder.kind, LocateKind::Folder);
        assert_eq!(
            folder.native(&vp("archive/2026/q1.journal")),
            Some(t.outside.join("archive/2026/q1.journal"))
        );
        assert_eq!(folder.outer_path(&vp("2026")), Some(vp("archive/2026")));
        assert!(located.lookup(&vp("archived.journal")).is_none());
        assert!(
            Located::new(
                &t.root,
                &HashMap::from([(String::new(), "/x".into())]),
                None,
                false
            )
            .is_err(),
            "the folder itself is never located elsewhere"
        );
    }
}
