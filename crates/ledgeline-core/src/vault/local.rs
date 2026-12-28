//! [`LocalVault`]: a vault that is a directory on the local filesystem.
//!
//! The desktop's storage, and a thin layer over [`crate::pinned`], which it
//! does not change: every read opens the final component `O_NOFOLLOW` and
//! insists on a regular file, every conditional write goes through
//! [`pinned::replace`] (directory descriptor, temp file created `O_EXCL`,
//! owner and mode carried forward from the replaced file's `fstat`, `fsync`,
//! re-hash through the descriptor, `renameat`, directory `fsync`), and every
//! create through [`pinned::create_new_pinned`].
//!
//! # Following links out of the root
//!
//! A vault built with [`LocalVault::following_links_out`] (the desktop's,
//! from [`LocalVault::for_journal`]) also reads and conditionally replaces a
//! file reached through a symlink that leaves the root — the rules are in the
//! [vault module docs](super#links-out-of-the-root-desktop-only). The mechanism
//! is one substitution: before a read or a [`Vault::replace`] of a path this
//! vault has FOLLOWED ([`Vault::follow_link_out`] returned it), the native
//! path is resolved, and when it lands outside the root (and is not hidden)
//! the I/O is done on the resolved target instead. The target is canonical, so the
//! `O_NOFOLLOW` open and the directory-descriptor rename above apply to it
//! unchanged — the temp file is made beside the target, and the link is never
//! replaced. Everything else (`stat`, listings, creates, `write_atomic`,
//! removal) still acts on the link itself.
//!
//! # Outside paths
//!
//! An [outside](VaultPath#outside-paths) path — what the parser names a file
//! an `include` reached with `..`, an absolute path or `~` — is treated as a
//! link out that is already there: followed only on a vault that follows
//! links out, only once [`Vault::follow_link_out`] admitted it (or, for a
//! listing, a folder above it), and under the same guards (network, hidden,
//! system at every hop, regular files only). Every other operation on one —
//! a create, an app-owned write, a removal, `canonicalize` — is refused with
//! [`VaultError::OutsideRoot`] on every vault: nothing is ever created
//! outside the folder.
//!
//! The resolve and the open are two steps, so a directory on the target's path
//! swapped for a link in between is followed. That needs write access to the
//! target's own directories, which is the user's, and the final component is
//! still opened `O_NOFOLLOW`; the [`Revision`] identity check still refuses a
//! replace onto a file other than the one read.

use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::SystemTime;

use super::{Entry, EntryKind, FileIdentity, Revision, Vault, VaultError, VaultPath};
use crate::pinned;

/// Classifies a file's [`Availability`](super::Availability) from the metadata
/// a `stat` or listing already fetched — see
/// [`LocalVault::with_availability_probe`].
pub type AvailabilityProbe = fn(&fs::Metadata) -> super::Availability;

/// A journal directory on the local filesystem.
#[derive(Debug, Clone)]
pub struct LocalVault {
    /// Canonicalized at construction — see [`LocalVault::new`].
    root: PathBuf,
    /// How a file's availability is decided; `None` reports every file
    /// [`Availability::Local`](super::Availability::Local) with no I/O.
    probe: Option<AvailabilityProbe>,
    /// Whether a path that leads out of the root through a symlink is followed
    /// — see [`LocalVault::following_links_out`]. Off unless asked for.
    follow_links_out: bool,
    /// The paths [`Vault::follow_link_out`] has followed out: the only ones a
    /// read or a [`Vault::replace`] goes through a link for. Shared by clones,
    /// so the editor's vault and every handle on it agree. Grows with the
    /// journal's includes, which are bounded by the parser's file budget.
    followed: Arc<Mutex<HashSet<VaultPath>>>,
    /// The home directory a `~/` include expands against
    /// ([`Vault::home_dir`]): the user's, on a vault that follows links out,
    /// unless a test pinned another ([`LocalVault::with_home_dir`]).
    home: Option<PathBuf>,
}

impl LocalVault {
    /// A vault rooted at `root`, **canonicalized** when it exists.
    ///
    /// Canonical because every path this vault produces is relativized against
    /// it: on macOS a temp dir (`/var/…`) differs from its canonical spelling
    /// (`/private/var/…`), which would make every canonicalized child look like
    /// it is outside the root. Falls back to the path as given when it cannot
    /// be canonicalized (it does not exist); every operation then fails with
    /// the real error rather than here.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        let root = root.into();
        Self {
            root: fs::canonicalize(&root).unwrap_or(root),
            probe: None,
            follow_links_out: false,
            followed: Arc::default(),
            home: None,
        }
    }

    /// Follow a symlink in the tree that leads OUT of the root, for reads and
    /// [`Vault::replace`] — the desktop's capability, and only the desktop's
    /// (see the [vault module docs](super#links-out-of-the-root-desktop-only)).
    ///
    /// Only for a path [`Vault::follow_link_out`] has followed: the parser
    /// does that when it admits an `include`, so a journal file is read and
    /// written through its link, while a file the app reads by name
    /// (`ledgeline.toml`, say) is still refused at a link, as it always was —
    /// dotfile managers link those into read-only places, and the settings
    /// code says so rather than failing to write.
    ///
    /// Off by default because whether it is right depends on who opened the
    /// folder, not on the folder: on the desktop the user named the journal
    /// and hledger itself follows its links, so Ledgeline does too. A vault the
    /// host builds over a granted folder (iOS wraps a plain [`LocalVault::new`])
    /// must not reach past the grant, and a scratch vault has no reason to.
    ///
    /// Such a vault also knows the user's home directory, which a `~/`
    /// include expands against ([`Vault::home_dir`]), as hledger expands it.
    #[must_use]
    pub fn following_links_out(mut self) -> Self {
        self.follow_links_out = true;
        if self.home.is_none() {
            self.home = std::env::home_dir().filter(|home| home.is_absolute());
        }
        self
    }

    /// Expand `~/` includes against `home` instead of the user's home
    /// directory — for tests, which must never read the real one.
    #[must_use]
    pub fn with_home_dir(mut self, home: impl Into<PathBuf>) -> Self {
        self.home = Some(home.into());
        self
    }

    /// Classify every file this vault describes with `probe`, which sees the
    /// metadata the `stat` or listing already fetched — so a host that can
    /// tell a not-downloaded file from its metadata (Apple's `SF_DATALESS` in
    /// `st_flags`) pays no extra call per file. [`Vault::availability`] then
    /// stats the file (without following a link) and asks the probe;
    /// [`Availability::Unknown`](super::Availability::Unknown) when it cannot
    /// be stat'ed.
    ///
    /// The platform knowledge stays with the caller: core has no `cfg` for it
    /// (see the [module docs](super)).
    #[must_use]
    pub fn with_availability_probe(mut self, probe: AvailabilityProbe) -> Self {
        self.probe = Some(probe);
        self
    }

    /// The vault for the journal at `main`: rooted at the directory of `main`'s
    /// canonical path, with `main`'s own name as the vault path. This is the
    /// "resolve the journal path once, at open" step — a symlinked journal is
    /// opened (and later written) through its real path.
    ///
    /// **It follows links out of the root** ([`Self::following_links_out`]).
    /// This constructor is how a journal the user named by its local path is
    /// opened — a command-line argument, Finder's Open With, File → Open, Open
    /// Recent, the reopen of the last journal at launch, the export command, the
    /// invoicer's desktop open — so it reads the journal the way hledger reads
    /// it. Nothing on a phone comes through here: the FFI builds its vault over
    /// the granted folder with [`Self::new`].
    ///
    /// A `main` that cannot be canonicalized (it does not exist yet) roots at
    /// its parent as written, so a failure surfaces as the read's own error.
    ///
    /// # Errors
    /// [`VaultError::InvalidPath`] when `main` has no file name, or its name is
    /// not a valid vault path segment.
    pub fn for_journal(main: &Path) -> Result<(Self, VaultPath), VaultError> {
        let resolved = fs::canonicalize(main).unwrap_or_else(|_| main.to_path_buf());
        let name = resolved
            .file_name()
            .and_then(std::ffi::OsStr::to_str)
            .ok_or_else(|| {
                VaultError::InvalidPath(super::VaultPathError::NotUtf8(resolved.clone()))
            })?;
        let main_path = VaultPath::root().child(name)?;
        let parent = resolved.parent().unwrap_or_else(|| Path::new(""));
        Ok((Self::new(parent).following_links_out(), main_path))
    }

    /// The native path for `path`.
    #[must_use]
    pub fn native(&self, path: &VaultPath) -> PathBuf {
        path.to_native(&self.root)
    }

    fn entry(&self, path: VaultPath, metadata: &fs::Metadata) -> Entry {
        let kind = kind_of(metadata.file_type());
        Entry {
            path,
            kind,
            size: metadata.len(),
            modified: metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH),
            availability: match (kind, self.probe) {
                (EntryKind::File, Some(probe)) => probe(metadata),
                _ => super::Availability::Local,
            },
            identity: FileIdentity::of(metadata),
        }
    }

    /// Where `path` leads when that is outside the root and this vault
    /// follows it there: the canonical target, its deepest existing ancestor
    /// resolved when the tail is missing. `Ok(None)` when an inside path stays
    /// inside (or cannot be resolved at all — the I/O then reports why). An
    /// [outside](VaultPath#outside-paths) path always answers with its target,
    /// even one that turns out to be back inside the root.
    ///
    /// The guards, in order — each before anything further is resolved:
    /// a network or device path, as written or at any symlink on the way
    /// ([`super::network_or_device`]; resolving one may already authenticate
    /// to its server); a hidden location ([`super::hidden_beyond`], judged on
    /// the target and, for an outside path, on its own spelling too); a system
    /// location at the target or at any hop ([`super::system_location`],
    /// [`super::link_hops`]).
    fn link_out_target(&self, path: &VaultPath) -> Result<Option<PathBuf>, VaultError> {
        if !self.follow_links_out {
            return Err(VaultError::OutsideRoot {
                path: path.to_string(),
            });
        }
        let native = self.native(path);
        if path.is_outside() && !native.is_absolute() {
            // A home-relative spelling: no home to expand it against.
            return Err(VaultError::OutsideRoot {
                path: path.to_string(),
            });
        }
        let refused = |guard: fn(String) -> VaultError| Err(guard(path.to_string()));
        let hops = super::link_hops(&native);
        if super::network_or_device_resolved(&native.to_string_lossy())
            || hops
                .iter()
                .any(|hop| super::network_or_device_resolved(&hop.to_string_lossy()))
        {
            return refused(|path| VaultError::NetworkTarget { path });
        }
        let target = super::canonicalize_deepest(&native);
        if !target.is_absolute() {
            return Ok(None);
        }
        if !path.is_outside() && target.starts_with(&self.root) {
            return Ok(None);
        }
        if super::hidden_beyond(&self.root, &target).is_some()
            || (path.is_outside() && super::hidden_beyond(&self.root, &native).is_some())
        {
            return refused(|path| VaultError::HiddenTarget { path });
        }
        if super::system_location(&target)
            || super::system_location(&native)
            || hops.iter().any(|hop| super::system_location(hop))
        {
            return refused(|path| VaultError::SystemTarget { path });
        }
        Ok(Some(target))
    }

    /// Whether [`Vault::follow_link_out`] admitted `path` itself.
    fn is_followed(&self, path: &VaultPath) -> bool {
        self.follow_links_out
            && self
                .followed
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .contains(path)
    }

    /// Whether `path`, an outside path, may be described or listed: it, or a
    /// folder above it, was admitted ([`Vault::follow_link_out`]), and it still
    /// passes the guards. What a glob over `../shared/*.journal` walks.
    fn outside_listable(&self, path: &VaultPath) -> Result<PathBuf, VaultError> {
        if !path.ancestors().any(|ancestor| self.is_followed(&ancestor)) {
            return Err(VaultError::OutsideRoot {
                path: path.to_string(),
            });
        }
        self.link_out_target(path)?;
        Ok(self.native(path))
    }

    /// The native path a read or a [`Vault::replace`] of `path` opens: the
    /// link-out target when `path` was followed out and still leads out, else
    /// `path` itself. Resolved afresh every time, so the guards are applied to
    /// wherever the link points NOW. An outside path that was not followed is
    /// [`VaultError::OutsideRoot`].
    fn io_path(&self, path: &VaultPath) -> Result<PathBuf, VaultError> {
        if !self.is_followed(path) {
            if path.is_outside() {
                return Err(VaultError::OutsideRoot {
                    path: path.to_string(),
                });
            }
            return Ok(self.native(path));
        }
        match self.link_out_target(path) {
            Ok(Some(target)) => Ok(target),
            Err(
                refused @ (VaultError::HiddenTarget { .. }
                | VaultError::SystemTarget { .. }
                | VaultError::NetworkTarget { .. }),
            ) => Err(refused),
            _ if path.is_outside() => Err(VaultError::OutsideRoot {
                path: path.to_string(),
            }),
            Ok(None) | Err(_) => Ok(self.native(path)),
        }
    }

    /// [`VaultError::OutsideRoot`] for an outside path: what every operation
    /// that is not a followed read, replace or listing answers for one.
    fn inside_only(path: &VaultPath) -> Result<(), VaultError> {
        if path.is_outside() {
            return Err(VaultError::OutsideRoot {
                path: path.to_string(),
            });
        }
        Ok(())
    }

    fn revision(pin: &pinned::Pin, bytes: &[u8]) -> Revision {
        Revision {
            fingerprint: pin
                .fingerprint
                .clone()
                .unwrap_or_else(|| super::Fingerprint::of_bytes(bytes)),
            identity: pin.identity,
        }
    }
}

fn kind_of(file_type: fs::FileType) -> EntryKind {
    if file_type.is_symlink() {
        EntryKind::Symlink
    } else if file_type.is_dir() {
        EntryKind::Dir
    } else if file_type.is_file() {
        EntryKind::File
    } else {
        EntryKind::Other
    }
}

impl Vault for LocalVault {
    fn root(&self) -> &Path {
        &self.root
    }

    fn stat(&self, path: &VaultPath) -> Result<Option<Entry>, VaultError> {
        let native = if path.is_outside() {
            self.outside_listable(path)?
        } else {
            self.native(path)
        };
        match fs::symlink_metadata(native) {
            Ok(metadata) => Ok(Some(self.entry(path.clone(), &metadata))),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(VaultError::from_io(path, e)),
        }
    }

    fn list_dir(&self, dir: &VaultPath, cap: Option<usize>) -> Result<Vec<Entry>, VaultError> {
        let native = if dir.is_outside() {
            self.outside_listable(dir)?
        } else {
            self.native(dir)
        };
        let entries = fs::read_dir(&native).map_err(|e| VaultError::from_io(dir, e))?;
        Ok(entries
            .filter_map(Result::ok)
            .take(cap.unwrap_or(usize::MAX))
            .filter_map(|entry| {
                let name = entry.file_name();
                let path = dir.child(name.to_str()?).ok()?;
                // `DirEntry::metadata` does not traverse a symlink, so a link is
                // described as itself. An entry that vanished mid-listing is
                // dropped rather than reported.
                let metadata = entry.metadata().ok()?;
                Some(self.entry(path, &metadata))
            })
            .collect())
    }

    fn unlisted_names(&self, dir: &VaultPath) -> Vec<(String, EntryKind)> {
        let native = if dir.is_outside() {
            self.outside_listable(dir).ok()
        } else {
            Some(self.native(dir))
        };
        let Some(entries) = native.and_then(|native| fs::read_dir(native).ok()) else {
            return Vec::new();
        };
        entries
            .filter_map(Result::ok)
            .filter(|entry| {
                let name = entry.file_name();
                name.to_str().is_none_or(|name| dir.child(name).is_err())
            })
            .filter_map(|entry| {
                let name = entry.file_name().to_string_lossy().into_owned();
                Some((name, kind_of(entry.file_type().ok()?)))
            })
            .collect()
    }

    fn canonicalize(&self, path: &VaultPath) -> Result<VaultPath, VaultError> {
        Self::inside_only(path)?;
        // Never resolve through a link to a network share: on Windows that
        // alone authenticates to its server.
        if super::link_hops(&self.native(path))
            .iter()
            .any(|hop| super::network_or_device_resolved(&hop.to_string_lossy()))
        {
            return Err(VaultError::NetworkTarget {
                path: path.to_string(),
            });
        }
        let canonical =
            fs::canonicalize(self.native(path)).map_err(|e| VaultError::from_io(path, e))?;
        VaultPath::from_absolute(&self.root, &canonical).map_err(|_| VaultError::OutsideRoot {
            path: path.to_string(),
        })
    }

    fn follow_link_out(&self, path: &VaultPath) -> Result<Option<super::LinkedOut>, VaultError> {
        let Some(target) = self.link_out_target(path)? else {
            return Ok(None);
        };
        // `symlink_metadata` on a canonical path: there is no link left in it
        // to follow, so this describes the target itself.
        let entry = fs::symlink_metadata(&target)
            .ok()
            .map(|metadata| self.entry(path.clone(), &metadata));
        // Only a regular file or a folder is ever followed: a FIFO with no
        // writer would hang a read, and a device is not a file at all. Judged
        // from the `lstat` above, before anything opens it.
        if entry
            .as_ref()
            .is_some_and(|entry| entry.kind == EntryKind::Other)
        {
            return Err(VaultError::Io {
                path: path.to_string(),
                source: io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "the path is not a regular file",
                ),
            });
        }
        self.followed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(path.clone());
        Ok(Some(super::LinkedOut { target, entry }))
    }

    fn follows_links_out(&self) -> bool {
        self.follow_links_out
    }

    fn read_prefix(&self, path: &VaultPath, max_len: u64) -> Result<Vec<u8>, VaultError> {
        pinned::read_prefix(&self.io_path(path)?, max_len).map_err(|e| VaultError::from_io(path, e))
    }

    fn read(&self, path: &VaultPath) -> Result<Vec<u8>, VaultError> {
        pinned::read_capped(&self.io_path(path)?, u64::MAX)
            .map(|(bytes, _)| bytes)
            .map_err(|e| VaultError::from_io(path, e))
    }

    fn read_pinned(
        &self,
        path: &VaultPath,
        cap: Option<u64>,
    ) -> Result<(Vec<u8>, Revision), VaultError> {
        let (bytes, pin) =
            pinned::read_pinned_capped(&self.io_path(path)?, cap.unwrap_or(u64::MAX))
                .map_err(|e| VaultError::from_io(path, e))?;
        let revision = Self::revision(&pin, &bytes);
        Ok((bytes, revision))
    }

    fn replace(
        &self,
        path: &VaultPath,
        bytes: &[u8],
        expected: &Revision,
    ) -> Result<Revision, VaultError> {
        // Through a link out, the target is replaced in its own directory and
        // the link is left alone (see the module docs).
        let written = pinned::replace(&self.io_path(path)?, bytes, &expected.to_pin())
            .map_err(|e| VaultError::from_write(path, e))?;
        Ok(Self::revision(&written, bytes))
    }

    fn write_atomic(&self, path: &VaultPath, bytes: &[u8]) -> Result<Revision, VaultError> {
        Self::inside_only(path)?;
        let written = pinned::replace(&self.native(path), bytes, &pinned::Pin::none())
            .map_err(|e| VaultError::from_write(path, e))?;
        Ok(Self::revision(&written, bytes))
    }

    fn create_new(&self, path: &VaultPath, bytes: &[u8]) -> Result<Revision, VaultError> {
        Self::inside_only(path)?;
        // Whatever route named it: nothing Ledgeline creates may break the
        // folder on Windows. See `VaultPath::check_portable_name`.
        path.check_portable_name()?;
        let created = pinned::create_new_pinned(&self.native(path), bytes)
            .map_err(|e| VaultError::from_io(path, e))?;
        Ok(Self::revision(&created, bytes))
    }

    fn create_new_shared(&self, path: &VaultPath, bytes: &[u8]) -> Result<Revision, VaultError> {
        Self::inside_only(path)?;
        path.check_portable_name()?;
        let created = pinned::create_new_shared_pinned(&self.native(path), bytes)
            .map_err(|e| VaultError::from_io(path, e))?;
        Ok(Self::revision(&created, bytes))
    }

    fn create_dir_all(&self, path: &VaultPath) -> Result<(), VaultError> {
        Self::inside_only(path)?;
        fs::create_dir_all(self.native(path)).map_err(|e| VaultError::from_io(path, e))
    }

    fn remove_file(&self, path: &VaultPath) -> Result<(), VaultError> {
        Self::inside_only(path)?;
        fs::remove_file(self.native(path)).map_err(|e| VaultError::from_io(path, e))
    }

    fn remove_dir(&self, path: &VaultPath) -> Result<(), VaultError> {
        Self::inside_only(path)?;
        let native = self.native(path);
        // `remove_dir` on a symlink to a folder fails (`ENOTDIR`) on Unix,
        // but on Windows it removes a directory junction's target listing;
        // judge the entry itself first.
        match fs::symlink_metadata(&native) {
            Ok(metadata) if metadata.is_dir() => {
                fs::remove_dir(native).map_err(|e| VaultError::from_io(path, e))
            }
            Ok(_) => Err(VaultError::from_io(
                path,
                io::Error::new(io::ErrorKind::NotADirectory, "not a folder"),
            )),
            Err(e) => Err(VaultError::from_io(path, e)),
        }
    }

    fn availability(&self, path: &VaultPath) -> super::Availability {
        if path.is_outside() && !self.is_followed(path) {
            return super::Availability::Unknown;
        }
        match self.probe {
            None => super::Availability::Local,
            Some(probe) => fs::symlink_metadata(self.native(path))
                .map_or(super::Availability::Unknown, |metadata| probe(&metadata)),
        }
    }

    fn local_path(&self, path: &VaultPath) -> Option<PathBuf> {
        if path.is_outside() && !self.follow_links_out {
            return None;
        }
        Some(self.native(path)).filter(|native| native.is_absolute() || !path.is_outside())
    }

    fn home_dir(&self) -> Option<PathBuf> {
        self.home.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use crate::vault::canonicalize_existing_prefix;
    use crate::vault::{Availability, place_native};

    fn vp(s: &str) -> VaultPath {
        VaultPath::new(s).unwrap()
    }

    /// A scratch directory removed on drop. Core has no `tempfile`; this is the
    /// same pattern `pinned.rs`' tests use.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "ledgeline-vault-{tag}-{}-{}",
                std::process::id(),
                SystemTime::now()
                    .duration_since(SystemTime::UNIX_EPOCH)
                    .map_or(0, |d| d.as_nanos())
            ));
            fs::create_dir_all(&dir).expect("create scratch dir");
            Self(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn fixture(tag: &str) -> (Scratch, LocalVault) {
        let dir = Scratch::new(tag);
        fs::create_dir_all(dir.path().join("sub")).unwrap();
        fs::write(dir.path().join("main.journal"), "include sub/a.journal\n").unwrap();
        fs::write(dir.path().join("sub/a.journal"), "; a\n").unwrap();
        let vault = LocalVault::new(dir.path());
        (dir, vault)
    }

    /// An injected probe decides file availability from the metadata the
    /// stat or listing already has; directories are never asked about, and
    /// without a probe everything is local with no I/O.
    #[test]
    fn an_injected_probe_classifies_files_and_only_files() {
        fn all_remote(_: &fs::Metadata) -> Availability {
            Availability::NotDownloaded
        }
        let (_dir, plain) = fixture("probe");
        let probed = plain.clone().with_availability_probe(all_remote);

        assert_eq!(plain.availability(&vp("main.journal")), Availability::Local);
        assert_eq!(
            probed.availability(&vp("main.journal")),
            Availability::NotDownloaded
        );
        assert_eq!(
            probed.availability(&vp("missing.journal")),
            Availability::Unknown
        );
        let stat = |v: &LocalVault, p: &str| v.stat(&vp(p)).unwrap().unwrap().availability;
        assert_eq!(stat(&probed, "main.journal"), Availability::NotDownloaded);
        assert_eq!(stat(&probed, "sub"), Availability::Local);
        assert_eq!(stat(&plain, "main.journal"), Availability::Local);
        let listed: Vec<(String, Availability)> = probed
            .list_dir(&VaultPath::root(), None)
            .unwrap()
            .into_iter()
            .map(|e| (e.name().to_string(), e.availability))
            .collect();
        assert!(listed.contains(&("main.journal".to_string(), Availability::NotDownloaded)));
        assert!(listed.contains(&("sub".to_string(), Availability::Local)));
    }

    #[test]
    fn root_is_canonical() {
        let (dir, vault) = fixture("root");
        assert_eq!(vault.root(), fs::canonicalize(dir.path()).unwrap());
    }

    #[test]
    fn for_journal_resolves_the_main_file_once() {
        let (dir, _vault) = fixture("for-journal");
        let (vault, main) = LocalVault::for_journal(&dir.path().join("main.journal")).unwrap();
        assert_eq!(main, vp("main.journal"));
        assert_eq!(vault.root(), fs::canonicalize(dir.path()).unwrap());
        assert_eq!(
            vault.key(&main),
            fs::canonicalize(dir.path().join("main.journal")).unwrap()
        );
    }

    #[test]
    fn stat_reports_kind_size_identity_and_absence() {
        let (_dir, vault) = fixture("stat");
        let a = vault.stat(&vp("sub/a.journal")).unwrap().unwrap();
        assert!(a.is_file());
        assert_eq!(a.size, 4);
        assert_eq!(a.availability, Availability::Local);
        // `FileIdentity::of` is `(dev, ino)`, which only Unix has.
        assert_eq!(a.identity.is_some(), cfg!(unix));
        assert!(vault.stat(&vp("sub")).unwrap().unwrap().is_dir());
        assert!(vault.is_dir(&VaultPath::root()));
        assert_eq!(vault.stat(&vp("missing")).unwrap(), None);
        assert!(vault.is_file(&vp("main.journal")));
    }

    #[test]
    fn list_dir_lists_children_and_honours_a_cap() {
        let (_dir, vault) = fixture("list");
        let mut names: Vec<(String, EntryKind)> = vault
            .list_dir(&VaultPath::root(), None)
            .unwrap()
            .into_iter()
            .map(|e| (e.path.to_string(), e.kind))
            .collect();
        names.sort();
        assert_eq!(
            names,
            vec![
                ("main.journal".to_string(), EntryKind::File),
                ("sub".to_string(), EntryKind::Dir),
            ]
        );
        assert_eq!(
            vault.list_dir(&VaultPath::root(), Some(1)).unwrap().len(),
            1
        );
        assert!(
            vault
                .list_dir(&vp("missing"), None)
                .unwrap_err()
                .is_not_found()
        );
    }

    #[test]
    fn reads_whole_files_prefixes_and_revisions() {
        let (_dir, vault) = fixture("read");
        assert_eq!(vault.read(&vp("sub/a.journal")).unwrap(), b"; a\n");
        assert_eq!(vault.read_prefix(&vp("sub/a.journal"), 2).unwrap(), b"; ");
        let (bytes, revision) = vault.read_pinned(&vp("sub/a.journal"), None).unwrap();
        assert_eq!(bytes, b"; a\n");
        assert!(Revision::of_bytes(b"; a\n").matches(&revision));
        assert_eq!(revision.identity.is_some(), cfg!(unix));
        let too_big = vault
            .read_pinned(&vp("sub/a.journal"), Some(3))
            .unwrap_err();
        assert_eq!(too_big.kind(), io::ErrorKind::FileTooLarge);
        assert!(vault.read(&vp("missing")).unwrap_err().is_not_found());
    }

    #[test]
    fn replace_is_conditional_on_the_revision_read() {
        let (dir, vault) = fixture("replace");
        let path = vp("sub/a.journal");
        let (_, revision) = vault.read_pinned(&path, None).unwrap();
        let written = vault.replace(&path, b"; b\n", &revision).unwrap();
        assert_eq!(
            fs::read(dir.path().join("sub/a.journal")).unwrap(),
            b"; b\n"
        );
        // The OLD revision no longer describes the file.
        assert!(matches!(
            vault.replace(&path, b"; c\n", &revision),
            Err(VaultError::Changed { .. })
        ));
        // The one `replace` handed back does.
        vault.replace(&path, b"; c\n", &written).unwrap();
        // A change behind our back.
        fs::write(dir.path().join("sub/a.journal"), "; external\n").unwrap();
        assert!(matches!(
            vault.replace(&path, b"; d\n", &written),
            Err(VaultError::Changed { .. })
        ));
        assert_eq!(
            fs::read(dir.path().join("sub/a.journal")).unwrap(),
            b"; external\n"
        );
    }

    #[test]
    fn a_name_windows_cannot_hold_is_never_created() {
        let (dir, vault) = fixture("portable");
        for name in ["Chase: checking.csv.rules", "CON.journal", "notes."] {
            // On Windows no such `VaultPath` can even be built.
            let path = match vp("sub").child(name) {
                Ok(path) => path,
                Err(_) if cfg!(windows) => continue,
                Err(error) => panic!("{name:?} parses everywhere else: {error}"),
            };
            for created in [
                vault.create_new(&path, b"x"),
                vault.create_new_shared(&path, b"x"),
            ] {
                let error = created.unwrap_err();
                assert_eq!(
                    error.kind(),
                    io::ErrorKind::InvalidInput,
                    "{name:?}: {error}"
                );
            }
            assert!(!dir.path().join("sub").join(name).exists(), "{name:?}");
        }
    }

    #[test]
    fn create_new_is_exclusive_and_write_atomic_is_not() {
        let (dir, vault) = fixture("create");
        let created = vault.create_new(&vp("sub/new.journal"), b"x").unwrap();
        assert_eq!(created.identity.is_some(), cfg!(unix));
        let again = vault.create_new(&vp("sub/new.journal"), b"y").unwrap_err();
        assert_eq!(again.kind(), io::ErrorKind::AlreadyExists);
        vault.write_atomic(&vp("sub/new.journal"), b"z").unwrap();
        assert_eq!(fs::read(dir.path().join("sub/new.journal")).unwrap(), b"z");
        vault.create_dir_all(&vp("deep/er")).unwrap();
        vault.write_atomic(&vp("deep/er/f"), b"f").unwrap();
        vault.remove_file(&vp("deep/er/f")).unwrap();
        assert_eq!(vault.stat(&vp("deep/er/f")).unwrap(), None);
    }

    #[test]
    fn remove_dir_takes_only_an_empty_folder_and_never_a_link() {
        let (dir, vault) = fixture("rmdir");
        vault.create_dir_all(&vp("snaps")).unwrap();
        vault.write_atomic(&vp("snaps/a.svg"), b"a").unwrap();
        assert!(vault.remove_dir(&vp("snaps")).is_err(), "not empty");
        assert!(vault.remove_dir(&vp("snaps/a.svg")).is_err(), "a file");
        vault.remove_file(&vp("snaps/a.svg")).unwrap();
        vault.remove_dir(&vp("snaps")).unwrap();
        assert!(!dir.path().join("snaps").exists());
        #[cfg(unix)]
        {
            let target = tempfile::tempdir().unwrap();
            std::os::unix::fs::symlink(target.path(), dir.path().join("link")).unwrap();
            assert!(vault.remove_dir(&vp("link")).is_err(), "a link");
            assert!(target.path().is_dir());
        }
    }

    #[cfg(unix)]
    #[test]
    fn create_new_is_owner_only_and_create_new_shared_follows_the_umask() {
        use std::os::unix::fs::PermissionsExt;
        let (dir, vault) = fixture("modes");
        let mode = |name: &str| {
            fs::metadata(dir.path().join(name))
                .unwrap()
                .permissions()
                .mode()
                & 0o777
        };
        vault.create_new(&vp("private.rules"), b"x").unwrap();
        assert_eq!(mode("private.rules"), 0o600);
        vault.create_new_shared(&vp("shared.rules"), b"x").unwrap();
        // Whatever the umask is, the same as any ordinary new file gets.
        fs::write(dir.path().join("ordinary"), b"x").unwrap();
        assert_eq!(mode("shared.rules"), mode("ordinary"));
        let again = vault
            .create_new_shared(&vp("shared.rules"), b"y")
            .unwrap_err();
        assert_eq!(again.kind(), io::ErrorKind::AlreadyExists);
    }

    #[test]
    fn local_paths_and_keys_are_the_native_paths() {
        let (_dir, vault) = fixture("keys");
        let native = vault.root().join("sub").join("a.journal");
        assert_eq!(vault.local_path(&vp("sub/a.journal")), Some(native.clone()));
        assert_eq!(vault.key(&vp("sub/a.journal")), native);
        assert_eq!(vault.vault_path(&native).unwrap(), vp("sub/a.journal"));
        assert_eq!(place_native(&vault, &native), Some(vp("sub/a.journal")));
        // A key outside the root is an OUTSIDE path, which a vault that does
        // not follow it refuses to read, list or write.
        let outside = vault.root().parent().unwrap().join("elsewhere.journal");
        let named = vault.vault_path(&outside).unwrap();
        assert!(named.is_outside());
        assert_eq!(named.as_str(), "../elsewhere.journal");
        assert_eq!(vault.key(&named), outside);
        assert!(matches!(
            vault.read(&named),
            Err(VaultError::OutsideRoot { .. })
        ));
        assert!(matches!(
            vault.stat(&named),
            Err(VaultError::OutsideRoot { .. })
        ));
        assert!(matches!(
            vault.create_new(&named, b"x"),
            Err(VaultError::OutsideRoot { .. })
        ));
        assert_eq!(place_native(&vault, &outside), None, "never placed inside");
    }

    #[cfg(unix)]
    mod symlinks {
        use super::*;
        use std::os::unix::fs::symlink;

        fn with_links(tag: &str) -> (Scratch, Scratch, LocalVault) {
            let (dir, vault) = fixture(tag);
            let outside = Scratch::new(&format!("{tag}-outside"));
            fs::write(outside.path().join("secret.journal"), "secret").unwrap();
            symlink(
                outside.path().join("secret.journal"),
                dir.path().join("leak.journal"),
            )
            .unwrap();
            symlink(outside.path(), dir.path().join("leakdir")).unwrap();
            symlink(
                dir.path().join("sub/a.journal"),
                dir.path().join("alias.journal"),
            )
            .unwrap();
            (dir, outside, vault)
        }

        #[test]
        fn stat_and_list_describe_the_link_itself() {
            let (_dir, _outside, vault) = with_links("links-stat");
            let entry = vault.stat(&vp("alias.journal")).unwrap().unwrap();
            assert_eq!(entry.kind, EntryKind::Symlink);
            assert!(!vault.is_file(&vp("alias.journal")));
            let listed = vault.list_dir(&VaultPath::root(), None).unwrap();
            let kind = |name: &str| listed.iter().find(|e| e.name() == name).map(|e| e.kind);
            assert_eq!(kind("leak.journal"), Some(EntryKind::Symlink));
            assert_eq!(kind("leakdir"), Some(EntryKind::Symlink));
        }

        #[test]
        fn reads_and_writes_refuse_a_link_at_the_final_component() {
            let (dir, outside, vault) = with_links("links-rw");
            let err = vault.read(&vp("alias.journal")).unwrap_err();
            assert!(err.is_not_regular_file(), "{err:?}");
            let err = vault.read_pinned(&vp("leak.journal"), None).unwrap_err();
            assert!(err.is_not_regular_file(), "{err:?}");
            assert!(vault.write_atomic(&vp("leak.journal"), b"x").is_err());
            let expected = Revision::of_bytes(b"secret");
            assert!(matches!(
                vault.replace(&vp("leak.journal"), b"x", &expected),
                Err(VaultError::Changed { .. })
            ));
            assert_eq!(
                fs::read(outside.path().join("secret.journal")).unwrap(),
                b"secret"
            );
            assert!(vault.create_new(&vp("alias.journal"), b"x").is_err());
            drop(dir);
        }

        #[test]
        fn canonicalize_resolves_inside_and_refuses_outside() {
            let (_dir, _outside, vault) = with_links("links-canon");
            assert_eq!(
                vault.canonicalize(&vp("alias.journal")).unwrap(),
                vp("sub/a.journal")
            );
            assert!(matches!(
                vault.canonicalize(&vp("leak.journal")),
                Err(VaultError::OutsideRoot { .. })
            ));
            assert!(matches!(
                canonicalize_existing_prefix(&vault, &vp("leakdir/new.journal")),
                Err(VaultError::OutsideRoot { .. })
            ));
            // The outside path is never named in the error.
            let err = vault.canonicalize(&vp("leak.journal")).unwrap_err();
            assert_eq!(err.to_string(), "outside the vault root: leak.journal");
        }

        /// The desktop's vault: a link out is read and replaced through, and
        /// everything that is not a read or a conditional replace still acts
        /// on the link itself.
        #[test]
        fn a_following_vault_reads_and_replaces_through_a_link_out() {
            let (dir, outside, strict) = with_links("follow-rw");
            let vault = strict.clone().following_links_out();
            let leak = vp("leak.journal");
            let through_dir = vp("leakdir/secret.journal");
            // Not followed until asked: a file read by name stays refused.
            assert!(vault.read(&leak).unwrap_err().is_not_regular_file());
            assert!(vault.follow_link_out(&leak).unwrap().is_some());
            assert!(vault.follow_link_out(&through_dir).unwrap().is_some());
            // A clone shares what was followed.
            let vault = vault.clone();
            let (bytes, read) = vault.read_pinned(&leak, None).unwrap();
            assert_eq!(bytes, b"secret");
            assert_eq!(vault.read(&leak).unwrap(), b"secret");
            assert_eq!(vault.read_prefix(&leak, 3).unwrap(), b"sec");
            assert_eq!(vault.read(&through_dir).unwrap(), b"secret");

            let written = vault.replace(&leak, b"edited", &read).unwrap();
            assert_eq!(
                fs::read(outside.path().join("secret.journal")).unwrap(),
                b"edited"
            );
            assert!(
                fs::symlink_metadata(dir.path().join("leak.journal"))
                    .unwrap()
                    .file_type()
                    .is_symlink(),
                "the link survives the replace"
            );
            // Still conditional: the old revision no longer matches.
            assert!(matches!(
                vault.replace(&leak, b"again", &read),
                Err(VaultError::Changed { .. })
            ));
            vault.replace(&leak, b"again", &written).unwrap();

            // Never through a link: creates, app-owned writes, stat, removal.
            assert!(vault.write_atomic(&leak, b"x").is_err());
            assert!(vault.create_new(&leak, b"x").is_err());
            assert_eq!(vault.stat(&leak).unwrap().unwrap().kind, EntryKind::Symlink);
            assert!(matches!(
                vault.canonicalize(&leak),
                Err(VaultError::OutsideRoot { .. })
            ));
            vault.remove_file(&leak).unwrap();
            assert!(
                outside.path().join("secret.journal").exists(),
                "only the link went"
            );

            // An in-root link at the final component is still refused: its
            // in-root target is what a caller reads.
            assert!(
                vault
                    .read(&vp("alias.journal"))
                    .unwrap_err()
                    .is_not_regular_file()
            );
            // The plain vault refuses a link out at the name (containment of
            // a link in a parent is the caller's `canonicalize`).
            assert!(strict.read(&leak).is_err());
        }

        #[test]
        fn follow_link_out_describes_the_target_under_the_in_root_name() {
            let (_dir, outside, strict) = with_links("follow-describe");
            let vault = strict.clone().following_links_out();
            let linked = vault.follow_link_out(&vp("leak.journal")).unwrap().unwrap();
            assert_eq!(
                linked.target,
                fs::canonicalize(outside.path().join("secret.journal")).unwrap()
            );
            let entry = linked.entry.unwrap();
            assert_eq!(entry.path, vp("leak.journal"));
            assert_eq!(entry.kind, EntryKind::File);
            assert_eq!(entry.size, 6);
            // A missing file under a directory link out: the target it would
            // have, and nothing there.
            let missing = vault
                .follow_link_out(&vp("leakdir/new.journal"))
                .unwrap()
                .unwrap();
            assert!(missing.entry.is_none());
            assert!(missing.target.ends_with("new.journal"));
            // Not out at all.
            assert_eq!(vault.follow_link_out(&vp("alias.journal")).unwrap(), None);
            assert_eq!(vault.follow_link_out(&vp("main.journal")).unwrap(), None);
            // A vault that does not follow says so for everything.
            assert!(matches!(
                strict.follow_link_out(&vp("leak.journal")),
                Err(VaultError::OutsideRoot { .. })
            ));
        }

        #[test]
        fn a_following_vault_never_follows_a_link_into_a_hidden_location() {
            let (dir, _vault) = fixture("follow-hidden");
            let holder = Scratch::new("follow-hidden-holder");
            fs::create_dir_all(holder.path().join(".ssh")).unwrap();
            fs::write(holder.path().join(".ssh/id_rsa"), "key").unwrap();
            symlink(holder.path().join(".ssh/id_rsa"), dir.path().join("key")).unwrap();
            symlink(holder.path().join(".ssh"), dir.path().join("ssh")).unwrap();
            let vault = LocalVault::new(dir.path()).following_links_out();
            for path in ["key", "ssh/id_rsa"] {
                let refused = vault.follow_link_out(&vp(path)).unwrap_err();
                assert!(
                    matches!(refused, VaultError::HiddenTarget { .. }),
                    "{refused}"
                );
                assert_eq!(
                    refused.to_string(),
                    format!("links into a hidden location: {path}")
                );
            }
            // Never followed, so a read is refused at the link.
            assert!(vault.read(&vp("key")).unwrap_err().is_not_regular_file());

            // The rule is applied to wherever a followed link points NOW: one
            // retargeted into a hidden place after it was followed is refused
            // at the next read and replace, and nothing is written there.
            fs::write(holder.path().join("plain.journal"), "plain").unwrap();
            let moving = dir.path().join("moving.journal");
            symlink(holder.path().join("plain.journal"), &moving).unwrap();
            let (_, read) = {
                assert!(
                    vault
                        .follow_link_out(&vp("moving.journal"))
                        .unwrap()
                        .is_some()
                );
                vault.read_pinned(&vp("moving.journal"), None).unwrap()
            };
            fs::remove_file(&moving).unwrap();
            symlink(holder.path().join(".ssh/id_rsa"), &moving).unwrap();
            assert!(matches!(
                vault.read(&vp("moving.journal")),
                Err(VaultError::HiddenTarget { .. })
            ));
            assert!(matches!(
                vault.replace(&vp("moving.journal"), b"x", &read),
                Err(VaultError::HiddenTarget { .. })
            ));
            assert_eq!(fs::read(holder.path().join(".ssh/id_rsa")).unwrap(), b"key");
        }

        #[test]
        fn for_journal_follows_and_new_does_not() {
            let (dir, _outside, _strict) = with_links("follow-ctor");
            let (desktop, _) = LocalVault::for_journal(&dir.path().join("main.journal")).unwrap();
            assert!(
                desktop
                    .follow_link_out(&vp("leak.journal"))
                    .unwrap()
                    .is_some()
            );
            let plain = LocalVault::new(dir.path());
            assert!(plain.follow_link_out(&vp("leak.journal")).is_err());
        }

        #[test]
        fn a_symlinked_journal_is_opened_through_its_real_path() {
            let (dir, _vault) = fixture("links-main");
            let holder = Scratch::new("links-main-holder");
            let link = holder.path().join("books.journal");
            symlink(dir.path().join("main.journal"), &link).unwrap();
            let (vault, main) = LocalVault::for_journal(&link).unwrap();
            assert_eq!(main, vp("main.journal"));
            assert_eq!(vault.root(), fs::canonicalize(dir.path()).unwrap());
        }
    }
}
