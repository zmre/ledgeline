//! The storage seam: every read and write of the journal's own directory tree
//! goes through a [`Vault`].
//!
//! Ledgeline used to assume `std::fs` everywhere. That is right for the desktop
//! and wrong for everything else it is meant to run on: an iOS file provider
//! hands back *dataless* files that block on `open()` while they download and
//! wants coordinated writes, and tests want a journal that lives in memory. The
//! trait is the one place those differences are allowed to live. The design
//! mirrors `mbr-core::vault`, with three deliberate differences, each of which
//! keeps a guarantee Ledgeline already made:
//!
//! - **Conditional writes.** mbr writes unconditionally. Ledgeline's editor
//!   refuses to overwrite a file that changed since it was read (DL-3), so the
//!   write primitive here is [`Vault::replace`], which takes the [`Revision`]
//!   the caller read and fails with [`VaultError::Changed`] when the file is no
//!   longer it. [`Vault::create_new`] is the exclusive create. Only files the
//!   app owns outright use the unconditional [`Vault::write_atomic`].
//! - **Symlinks are reported by listings, and followed only on purpose.** mbr
//!   follows links everywhere. Here [`Vault::stat`] and [`Vault::list_dir`]
//!   describe the link itself ([`EntryKind::Symlink`]), writes never replace
//!   one (see [`crate::pinned`]), and [`Vault::canonicalize`] resolves a link
//!   only to somewhere INSIDE the root — exactly where an `include` target was
//!   always canonicalized. The main journal path itself is canonicalized once,
//!   when the desktop opens it.
//!
//! # Links out of the root (desktop only)
//!
//! hledger follows a symlink anywhere, and people keep books that way:
//! `include shared.journal` where `shared.journal -> ~/Dropbox/shared.journal`,
//! or `include books/2026.journal` where `books -> /Volumes/archive/books`. A
//! vault that **follows links out** ([`LocalVault::following_links_out`], which
//! is what [`LocalVault::for_journal`] — the desktop's "the user opened this
//! journal" constructor — builds) reads and conditionally rewrites such a file:
//!
//! - **Its identity stays the in-root spelling.** `shared.journal` is the
//!   [`VaultPath`], and its [`Vault::key`] is the link's own location. Nothing
//!   that reaches a client ever names the target, and every caller that turns a
//!   key back into a [`VaultPath`] keeps working. [`Vault::follow_link_out`] is
//!   the one place the target is resolved, and it says where it is.
//! - **Followed on purpose, then read and written through.**
//!   [`Vault::follow_link_out`] is the act of following: the parser calls it
//!   when it admits an `include`. From then on reads and [`Vault::replace`] of
//!   THAT path go to the target. A file the app reads by name — `ledgeline.toml`,
//!   `hledger.conf` — is never followed, so a dotfile manager's link there is
//!   still read-refused or write-refused exactly as the settings code says
//!   ([`crate::hledger_conf`] reads its link itself, as hledger does, and asks
//!   only [`Vault::follows_links_out`]).
//! - **Reads and [`Vault::replace`] go through to the target.** The read is
//!   pinned exactly as any other (`O_NOFOLLOW` on the resolved file, which has
//!   no link left in it), and the replace writes its temp file in the TARGET's
//!   own directory and renames it over the target — so the link survives, and
//!   the [`Revision`] check (content and `(dev, ino)`) is against the file that
//!   is really there. A link retargeted between the read and the write is a
//!   different inode: [`VaultError::Changed`], nothing written.
//! - **Never into a hidden location.** A link whose resolved target has a
//!   dot-named component — `~/.ssh/id_rsa`, `~/.aws/credentials`,
//!   `/x/.git/config` — is refused ([`VaultError::HiddenTarget`]), measured
//!   below the deepest directory the target shares with the root (see
//!   [`hidden_beyond`]), so books kept in `~/.finance` may still link to
//!   `~/.finance/shared/`.
//! - **Never into a system location.** A link whose resolved target is under
//!   `/etc`, `/usr`, `/var`, `/System`, `C:\Windows` and the like is refused
//!   ([`VaultError::SystemTarget`]; the list is [`system_location`]). Links are
//!   otherwise trusted — the user usually made them, to join separate books.
//! - **Creates never follow.** [`Vault::create_new`], [`Vault::write_atomic`]
//!   and [`Vault::remove_file`] behave exactly as before: a new file is never
//!   made through a link, and an app-owned file is never written through one.
//!
//! Every other vault — [`MemVault`], a plain [`LocalVault::new`], and the iOS
//! vaults in the FFI crate, which wrap one — keeps the old rule: a link out is
//! [`VaultError::OutsideRoot`]. On a phone the grant is a folder, and a target
//! outside it is not readable at all.
//! - **Revisions, not mtimes.** A [`Revision`] is the content
//!   [`Fingerprint`] plus an opaque identity (`(dev, ino)` on a
//!   [`LocalVault`]). A modification time never decides that a file changed.
//!
//! # Rules
//!
//! - **No platform `cfg` in core.** iCloud, file coordination and the dataless
//!   checks live in the FFI crate, which implements [`Vault`] (or wraps
//!   [`LocalVault`]). They are *injected*, never branched on here. The one
//!   platform-specific mapping, `EDEADLK` → [`VaultError::NotDownloaded`],
//!   needs no `cfg`: no other read returns it.
//! - **Containment at the boundary.** A [`VaultPath`] cannot name anything
//!   outside the vault lexically, so a value of that type is the proof that a
//!   path was checked — except an [outside](VaultPath#outside-paths) path,
//!   which only the parser builds (for an `include` with `..`, an absolute
//!   path or `~`, #157), and which every vault refuses unless it follows it on
//!   purpose, exactly as it follows a symlink out (the section above: the same
//!   guards, plus network and device paths refused by their text, and regular
//!   files only).
//! - **`local_path` for subprocesses.** `hledger -f` needs a real path.
//!   [`Vault::local_path`] returns one where it exists; a vault without one
//!   (iOS, [`MemVault`]) cannot run it, and callers say so.
//!
//! # Keys
//!
//! The parsed journal still records every source file as an absolute
//! [`PathBuf`] (`Transaction::source_file`, `Journal::source_files`). For a
//! vault those are [`Vault::key`] — the vault path under [`Vault::root`]. For a
//! [`LocalVault`] that is the canonical on-disk path, identical to the keys
//! before this seam existed; for any other vault it is an opaque identifier
//! that must only be turned back into a [`VaultPath`] ([`Vault::vault_path`]),
//! never opened.

mod local;
mod mem;
mod path;
mod stamp;

use std::borrow::Cow;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

pub use crate::edit::Fingerprint;
pub use crate::pinned::FileIdentity;
pub use local::{AvailabilityProbe, LocalVault};
pub use mem::MemVault;
pub use path::{VaultPath, VaultPathError, portability_error, portability_problem};
pub use stamp::{FolderDiff, FolderStamp, MAX_STAMPED_FILES};

/// What an [`Entry`] is. Never the kind of a symlink's target: a link is a
/// [`EntryKind::Symlink`], which every scan in this crate refuses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum EntryKind {
    File,
    Dir,
    Symlink,
    /// A FIFO, device or socket. Reading a FIFO with no writer blocks forever,
    /// so these are never opened.
    Other,
}

/// Whether a file's bytes are on this device.
///
/// A file provider can list a file whose content is still in the cloud: iOS
/// "dataless" files report their real size from `stat`, but reading them
/// blocks (or, with the reader's I/O policy, fails fast) until they download.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Availability {
    /// The bytes are local; reading will not wait on the network.
    #[default]
    Local,
    /// Listed, but the content has to be downloaded first. Reads return
    /// [`VaultError::NotDownloaded`]; [`Vault::request_download`] asks for it.
    NotDownloaded,
    /// The vault cannot tell cheaply.
    Unknown,
}

/// One directory entry, as listed or stat'ed — describing the entry itself,
/// never a symlink's target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub path: VaultPath,
    pub kind: EntryKind,
    /// Size in bytes (0 for directories on most backends).
    pub size: u64,
    /// Last modification time, [`SystemTime::UNIX_EPOCH`] when the backend
    /// cannot report one. **For ranking only, never for change detection** —
    /// see [`Revision`].
    pub modified: SystemTime,
    pub availability: Availability,
    /// The entry's identity (`(dev, ino)` on a [`LocalVault`]), when the
    /// backend has one. Lets a caller that scanned a file insist, at write
    /// time, that the name still holds the same file.
    pub identity: Option<FileIdentity>,
}

impl Entry {
    #[must_use]
    pub fn is_dir(&self) -> bool {
        self.kind == EntryKind::Dir
    }

    #[must_use]
    pub fn is_file(&self) -> bool {
        self.kind == EntryKind::File
    }

    /// The entry's own name (last path segment); empty for the root.
    #[must_use]
    pub fn name(&self) -> &str {
        self.path.file_name().unwrap_or("")
    }

    /// The modification time, or `None` for the epoch placeholder a backend
    /// reports when it has none.
    #[must_use]
    pub fn modified_time(&self) -> Option<SystemTime> {
        (self.modified != SystemTime::UNIX_EPOCH).then_some(self.modified)
    }
}

/// What a caller read, and what a conditional write insists on finding.
///
/// The content [`Fingerprint`] is always present; the identity is whatever the
/// backend can vouch for (`(dev, ino)` on a [`LocalVault`]). Two revisions
/// describe the same file when the fingerprints match and, if the *expected*
/// revision carries an identity, the identities match too — a file replaced by
/// a byte-identical copy under the same name is still "the same" for a backend
/// with no identity, which is the honest best it can do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Revision {
    pub fingerprint: Fingerprint,
    pub identity: Option<FileIdentity>,
}

impl Revision {
    /// The revision of `bytes` with no identity: what a caller holds for text
    /// it was handed rather than read.
    #[must_use]
    pub fn of_bytes(bytes: &[u8]) -> Self {
        Self {
            fingerprint: Fingerprint::of_bytes(bytes),
            identity: None,
        }
    }

    /// Whether `current` is still the file `self` describes. See the type docs.
    #[must_use]
    pub fn matches(&self, current: &Revision) -> bool {
        self.fingerprint.content_matches(&current.fingerprint)
            && (self.identity.is_none() || self.identity == current.identity)
    }

    /// The opaque, comparable token a client echoes back as an `If-Match`
    /// ([`Fingerprint::token`]).
    #[must_use]
    pub fn token(&self) -> String {
        self.fingerprint.token()
    }

    /// This revision as a [`crate::pinned::Pin`].
    #[must_use]
    pub fn to_pin(&self) -> crate::pinned::Pin {
        crate::pinned::Pin {
            identity: self.identity,
            fingerprint: Some(self.fingerprint.clone()),
        }
    }
}

/// Storage failures, classified so callers can map them without inspecting
/// `io::ErrorKind`s themselves.
#[derive(Debug, thiserror::Error)]
pub enum VaultError {
    #[error("not found: {path}")]
    NotFound { path: String },

    /// The file is listed but its content is not on this device (see
    /// [`Availability::NotDownloaded`]).
    #[error("not downloaded: {path}")]
    NotDownloaded { path: String },

    #[error("permission denied: {path}")]
    PermissionDenied { path: String },

    /// The path resolves (through a symlink) to somewhere outside the vault,
    /// and this vault does not follow it there. `path` names what the caller
    /// asked for, never the resolved target.
    #[error("outside the vault root: {path}")]
    OutsideRoot { path: String },

    /// The path leads, through a symlink, into a hidden location (a component
    /// named with a leading `.`), which no vault follows a link into — see the
    /// [module docs](self). `path` names what the caller asked for, never the
    /// resolved target.
    #[error("links into a hidden location: {path}")]
    HiddenTarget { path: String },

    /// The path leads, through a symlink, into a system location (`/etc`,
    /// `/usr`, `C:\Windows`, …; see [`system_location`]), which no vault
    /// follows a link into. `path` names what the caller asked for, never the
    /// resolved target.
    #[error("links into a system location: {path}")]
    SystemTarget { path: String },

    /// The path is, or leads through a symlink to, a network share or a
    /// device namespace (`\\server\share`, `//server/share`, `\\?\`,
    /// `\\.\`; see [`network_or_device`]), which no vault opens — on Windows
    /// merely resolving a UNC path sends the user's credentials to the server.
    /// `path` names what the caller asked for, never the resolved target.
    #[error("leads to a network or device path: {path}")]
    NetworkTarget { path: String },

    /// The vault (or this part of it) cannot be written.
    #[error("read-only: {path}")]
    ReadOnly { path: String },

    /// A conditional write found a file other than the one the caller read:
    /// different content, a different inode, a symlink, or nothing. Nothing
    /// was written.
    #[error("the file changed on disk since it was read; refusing to overwrite: {path}")]
    Changed { path: String },

    #[error(transparent)]
    InvalidPath(#[from] VaultPathError),

    #[error("{path}: {source}")]
    Io {
        path: String,
        #[source]
        source: io::Error,
    },
}

impl VaultError {
    /// Classifies an `io::Error` raised for `path`.
    ///
    /// `ErrorKind::Deadlock` is `EDEADLK`, which is what a read of a dataless
    /// file returns on Apple platforms when the reading thread has opted out of
    /// materializing it — so it means "not downloaded" wherever it occurs. The
    /// mapping needs no platform `cfg`: no other read returns it.
    pub fn from_io(path: impl fmt::Display, source: io::Error) -> Self {
        let path = path.to_string();
        match source.kind() {
            io::ErrorKind::NotFound => Self::NotFound { path },
            io::ErrorKind::PermissionDenied => Self::PermissionDenied { path },
            io::ErrorKind::Deadlock => Self::NotDownloaded { path },
            _ => Self::Io { path, source },
        }
    }

    /// Maps a [`crate::pinned::WriteError`] for `path`.
    pub fn from_write(path: impl fmt::Display, error: crate::pinned::WriteError) -> Self {
        match error {
            crate::pinned::WriteError::Changed => Self::Changed {
                path: path.to_string(),
            },
            crate::pinned::WriteError::Io(source) => Self::from_io(path, source),
        }
    }

    #[must_use]
    pub fn is_not_found(&self) -> bool {
        matches!(self, Self::NotFound { .. })
    }

    pub fn not_found(path: impl fmt::Display) -> Self {
        Self::NotFound {
            path: path.to_string(),
        }
    }

    /// The `io::ErrorKind` this error converts to (see the `From` impl), for a
    /// caller that already branches on kinds.
    #[must_use]
    pub fn kind(&self) -> io::ErrorKind {
        match self {
            Self::NotFound { .. } => io::ErrorKind::NotFound,
            Self::PermissionDenied { .. }
            | Self::OutsideRoot { .. }
            | Self::HiddenTarget { .. }
            | Self::SystemTarget { .. }
            | Self::NetworkTarget { .. }
            | Self::ReadOnly { .. } => io::ErrorKind::PermissionDenied,
            Self::NotDownloaded { .. } => io::ErrorKind::WouldBlock,
            Self::InvalidPath(_) => io::ErrorKind::InvalidInput,
            Self::Changed { .. } => io::ErrorKind::Other,
            Self::Io { source, .. } => source.kind(),
        }
    }

    /// A read refused because the name is a symlink or not a regular file —
    /// the shape [`crate::pinned::read_pinned`] reports as `InvalidInput`.
    #[must_use]
    pub fn is_not_regular_file(&self) -> bool {
        matches!(self, Self::Io { source, .. } if source.kind() == io::ErrorKind::InvalidInput)
    }
}

/// Kind-preserving, so handlers that answer with a status derived from
/// `io::ErrorKind` keep answering the same status.
impl From<VaultError> for io::Error {
    fn from(error: VaultError) -> Self {
        match error {
            VaultError::Io { source, .. } => source,
            other => io::Error::new(other.kind(), other),
        }
    }
}

/// A journal's storage.
///
/// Methods are synchronous: the desktop implementation is blocking `std::fs`,
/// and async callers already move journal I/O to `spawn_blocking`, which is
/// where a foreign implementation's blocking calls belong too.
pub trait Vault: Send + Sync + fmt::Debug {
    /// The namespace [`Vault::key`]s live under. For [`LocalVault`], the
    /// canonical directory; for any other vault, an identifier never opened.
    fn root(&self) -> &Path;

    /// The entry at `path`, **not** following a symlink there, or `None` when
    /// nothing is there.
    fn stat(&self, path: &VaultPath) -> Result<Option<Entry>, VaultError>;

    /// The immediate children of directory `dir`, in no particular order, each
    /// describing the entry itself (a symlink is [`EntryKind::Symlink`]).
    ///
    /// At most `cap` entries are returned when `cap` is `Some`, and the listing
    /// stops reading there — so one enormous directory cannot defeat a scan's
    /// entry budget by allocating. Which entries survive a cap is unspecified.
    /// Children that cannot be described (a name that is not UTF-8 or not a
    /// valid [`VaultPath`] segment) are skipped.
    fn list_dir(&self, dir: &VaultPath, cap: Option<usize>) -> Result<Vec<Entry>, VaultError>;

    /// The names in `dir` that [`Vault::list_dir`] skips because no
    /// [`VaultPath`] can hold them, for showing only. Another program (hledger)
    /// reading the folder does see them. Each with what it is, a symlink as
    /// itself. None on a vault that can't tell.
    fn unlisted_names(&self, _dir: &VaultPath) -> Vec<(String, EntryKind)> {
        Vec::new()
    }

    /// Resolves symlinks in `path` and returns where it really is inside the
    /// vault. [`VaultError::NotFound`] when it does not exist;
    /// [`VaultError::OutsideRoot`] when it resolves outside the vault — even on
    /// a vault that follows links out, because the answer is a [`VaultPath`]
    /// and the target has none. Ask [`Vault::follow_link_out`] next.
    fn canonicalize(&self, path: &VaultPath) -> Result<VaultPath, VaultError>;

    /// Where `path` really is when it leads, through a symlink in the tree, to
    /// somewhere OUTSIDE the root, and this vault follows it there — see the
    /// [module docs](self#links-out-of-the-root-desktop-only).
    ///
    /// **Asking is following**: once this returns `Ok(Some(_))` for `path`,
    /// reads and [`Vault::replace`] of `path` on this vault go to the target.
    /// Call it only for a file the caller means to read as part of the books
    /// (an admitted `include`), never to probe a settings file.
    ///
    /// The deepest existing ancestor is resolved when `path` itself does not
    /// exist yet, so a missing file under a directory link out still answers
    /// with the target it would have (and [`LinkedOut::entry`] is `None`).
    ///
    /// - `Ok(Some(_))`: it leads out, and reads and [`Vault::replace`] of
    ///   `path` go to [`LinkedOut::target`].
    /// - `Ok(None)`: it does not lead out at all; [`Vault::canonicalize`] is
    ///   the question to ask about it.
    ///
    /// The default — every vault but a [`LocalVault`] built to follow — answers
    /// [`VaultError::OutsideRoot`] for every path without looking: callers ask
    /// only about a path already known to be a link or to resolve outside, and
    /// for such a vault the answer to both is "refused", as it always was.
    ///
    /// # Errors
    /// [`VaultError::OutsideRoot`] when this vault does not follow links out;
    /// [`VaultError::HiddenTarget`] when it does, but the target is hidden.
    fn follow_link_out(&self, path: &VaultPath) -> Result<Option<LinkedOut>, VaultError> {
        Err(VaultError::OutsideRoot {
            path: path.to_string(),
        })
    }

    /// Whether this vault reads what a symlink in the tree leads to OUTSIDE
    /// the root — the desktop's capability ([`LocalVault::following_links_out`]).
    /// Unlike [`Vault::follow_link_out`], asking follows nothing.
    fn follows_links_out(&self) -> bool {
        false
    }

    /// The whole file, never through a symlink at `path` (refused as an
    /// [`VaultError::Io`] of kind `InvalidInput`) and never a non-regular file.
    fn read(&self, path: &VaultPath) -> Result<Vec<u8>, VaultError> {
        self.read_pinned(path, None).map(|(bytes, _)| bytes)
    }

    /// At most the first `max_len` bytes, opened as [`Vault::read`] opens.
    fn read_prefix(&self, path: &VaultPath, max_len: u64) -> Result<Vec<u8>, VaultError>;

    /// The whole file with the [`Revision`] describing exactly those bytes. A
    /// file longer than `cap` is refused (kind `FileTooLarge`) without reading
    /// more than `cap + 1` bytes of it.
    fn read_pinned(
        &self,
        path: &VaultPath,
        cap: Option<u64>,
    ) -> Result<(Vec<u8>, Revision), VaultError>;

    /// Atomically replaces `path` with `bytes` **if and only if** it is still
    /// the file `expected` describes; [`VaultError::Changed`] otherwise, with
    /// nothing written. Returns the revision of what is now there.
    fn replace(
        &self,
        path: &VaultPath,
        bytes: &[u8],
        expected: &Revision,
    ) -> Result<Revision, VaultError>;

    /// Atomically replaces (or creates) `path` with `bytes`, expecting nothing
    /// beyond "a regular file, or nothing" — a symlink there is refused, never
    /// followed. **For files the app owns outright**; a user's books go through
    /// [`Vault::replace`].
    fn write_atomic(&self, path: &VaultPath, bytes: &[u8]) -> Result<Revision, VaultError>;

    /// Creates a **new** file at `path`, failing (kind `AlreadyExists`) if
    /// anything — a file, a directory, a symlink — is already there. The
    /// refusal is decided at the create, not by a check made before it.
    fn create_new(&self, path: &VaultPath, bytes: &[u8]) -> Result<Revision, VaultError>;

    /// [`Vault::create_new`] for a file the user authors through Ledgeline (a
    /// rules file, a projection) rather than one the app owns: same exclusive
    /// create, but with the permissions an ordinary new file gets on this
    /// backend (on disk, `0666` less the umask) instead of owner-only. The
    /// default is [`Vault::create_new`], for backends with no permission bits.
    fn create_new_shared(&self, path: &VaultPath, bytes: &[u8]) -> Result<Revision, VaultError> {
        self.create_new(path, bytes)
    }

    /// Creates `path` and any missing ancestors as directories.
    fn create_dir_all(&self, path: &VaultPath) -> Result<(), VaultError>;

    /// Removes the file at `path` (a symlink is removed, not followed).
    fn remove_file(&self, path: &VaultPath) -> Result<(), VaultError>;

    /// Removes the **empty** directory at `path`; a directory with anything
    /// in it, a file or a symlink there is refused, never followed. The
    /// default refuses (kind `Unsupported`), so a vault that can't is safe:
    /// callers treat it as "leave the folder".
    fn remove_dir(&self, path: &VaultPath) -> Result<(), VaultError> {
        Err(VaultError::Io {
            path: path.to_string(),
            source: io::Error::new(
                io::ErrorKind::Unsupported,
                "this storage can't remove folders",
            ),
        })
    }

    /// Whether the file at `path` is on this device, decided without reading
    /// it. The default answers [`Availability::Local`] and does no I/O.
    fn availability(&self, _path: &VaultPath) -> Availability {
        Availability::Local
    }

    /// Asks for not-downloaded files to be fetched. Returns immediately; a
    /// no-op for vaults whose files are always local.
    fn request_download(&self, _paths: &[VaultPath]) {}

    /// A real filesystem path for `path`, when one exists — what `hledger -f`
    /// is handed. `None` means "only reachable through the vault".
    fn local_path(&self, _path: &VaultPath) -> Option<PathBuf> {
        None
    }

    /// The home directory an `include ~/…` expands against, as hledger
    /// expands it — `None` (the default) for a vault that cannot know one (a
    /// phone, an in-memory vault), where such an include is named
    /// home-relative ([`VaultPath#outside-paths`]) and cannot be read.
    fn home_dir(&self) -> Option<PathBuf> {
        None
    }

    /// The whole file as UTF-8. Invalid UTF-8 is an [`VaultError::Io`] of kind
    /// `InvalidData`, never a lossy decode.
    fn read_to_string(&self, path: &VaultPath) -> Result<String, VaultError> {
        let bytes = self.read(path)?;
        String::from_utf8(bytes).map_err(|e| VaultError::Io {
            path: path.to_string(),
            source: io::Error::new(io::ErrorKind::InvalidData, e),
        })
    }

    /// The key a parsed journal records for `path`: `path` under
    /// [`Vault::root`].
    fn key(&self, path: &VaultPath) -> PathBuf {
        path.to_native(self.root())
    }

    /// The vault path for a key — the inverse of [`Vault::key`]. Lexical: it
    /// does not resolve symlinks.
    ///
    /// A key outside the root (a file an `include` reached with `..`, an
    /// absolute path or `~`) comes back as the [outside](VaultPath#outside-paths)
    /// path that names it — never usable for I/O on a vault that did not
    /// follow it ([`Vault::follow_link_out`]).
    fn vault_path(&self, key: &Path) -> Result<VaultPath, VaultError> {
        VaultPath::from_absolute(self.root(), key).or_else(|e| match e {
            VaultPathError::NotUnderRoot { path, .. } => {
                VaultPath::reaching(self.root(), &lexically_normalize(&path))
                    .ok()
                    .filter(VaultPath::is_outside)
                    .ok_or_else(|| VaultError::OutsideRoot {
                        path: path.display().to_string(),
                    })
            }
            other => Err(VaultError::InvalidPath(other)),
        })
    }

    /// Whether `path` is an existing regular file (not a symlink). Errors read
    /// as `false`.
    fn is_file(&self, path: &VaultPath) -> bool {
        matches!(self.stat(path), Ok(Some(entry)) if entry.is_file())
    }

    /// Whether `path` is an existing directory (not a symlink to one). Errors
    /// read as `false`.
    fn is_dir(&self, path: &VaultPath) -> bool {
        matches!(self.stat(path), Ok(Some(entry)) if entry.is_dir())
    }
}

/// A path that leads, through a symlink in the tree, out of the vault's root,
/// as [`Vault::follow_link_out`] found it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkedOut {
    /// The canonical native path the link leads to. For the host's own use —
    /// the live-reload watcher watches its directory, the parser compares it to
    /// detect a cycle through two spellings of one file — and **never shown to
    /// a client**: a key, an id and an error all name the in-root spelling.
    pub target: PathBuf,
    /// The target described as [`Vault::stat`] describes an entry — its kind,
    /// size and identity — under the in-root path that was asked about. `None`
    /// when nothing is there (a missing file under a directory link out).
    pub entry: Option<Entry>,
}

/// The first hidden (dot-named) component of `target` below the deepest
/// directory it shares with `root` — what makes a link out of the root
/// unfollowable ([`VaultError::HiddenTarget`]). Both paths are canonical.
///
/// # Why "below the shared directory"
/// The point is to keep a link from reaching sideways into `~/.ssh`, `~/.aws`
/// or a repository's `.git/` — places that hold credentials and never hold
/// books. A component the journal folder itself already sits under is not such
/// a place: books kept in `~/.finance/books` that link to
/// `~/.finance/shared/x.journal` share `~/.finance`, and only `shared/x.journal`
/// is judged. The same books linking to `~/.finance/.git/config` are refused
/// (`.git`), as is anything under `~/.ssh` (`.ssh`, below the shared `~`).
/// This is the outside-the-root form of the parser's rule for an `include`
/// inside it, which is measured below the root for the same reason.
#[must_use]
pub fn hidden_beyond(root: &Path, target: &Path) -> Option<String> {
    let shared = root
        .components()
        .zip(target.components())
        .take_while(|(a, b)| a == b)
        .count();
    target.components().skip(shared).find_map(|component| {
        let name = component.as_os_str().to_string_lossy();
        name.starts_with('.').then(|| name.into_owned())
    })
}

/// Unix system directories a link out may not lead into, as canonical
/// prefixes. They hold configuration, credentials and system databases
/// (`/etc/master.passwd`, `/var/db`, `/private/var/root`), never books.
/// macOS spells several of them under `/private`, which is what a canonical
/// path shows.
const SYSTEM_DIRS: &[&str] = &[
    "/etc",
    "/private/etc",
    "/usr",
    "/bin",
    "/sbin",
    "/lib",
    "/lib64",
    "/boot",
    "/dev",
    "/proc",
    "/sys",
    "/root",
    "/run",
    "/var",
    "/private/var",
    "/System",
    "/Library",
    "/Network",
    "/cores",
];

/// Exceptions inside [`SYSTEM_DIRS`]: the per-user and shared temporary
/// folders (`$TMPDIR` on macOS is under `/var/folders`). Scratch space, not
/// secrets, and where a downloaded or unpacked set of books may well sit.
const SYSTEM_DIR_EXCEPTIONS: &[&str] = &[
    "/var/folders",
    "/private/var/folders",
    "/var/tmp",
    "/private/var/tmp",
];

/// Windows directories a link out may not lead into, compared without case
/// below the drive (`C:\Windows`, `D:\ProgramData`, …).
const WINDOWS_SYSTEM_DIRS: &[&str] = &[
    "windows",
    "program files",
    "program files (x86)",
    "programdata",
];

/// Whether `target`, a canonical path, lies in a system location a link out
/// of the journal folder may not lead into (see the [module docs](self)).
///
/// A deny list rather than an allow list on purpose: links are trusted —
/// the user usually made them, to join separate books — so anything not
/// plainly a system location is followed. Judged by path components, so
/// `/etcetera` is not `/etc`; on Windows the drive prefix (including a
/// verbatim `\\?\C:`) is skipped and the first component compared without case.
#[must_use]
pub fn system_location(target: &Path) -> bool {
    use std::path::Component;
    let under = |prefix: &str| target.starts_with(prefix);
    if SYSTEM_DIRS.iter().any(|dir| under(dir))
        && !SYSTEM_DIR_EXCEPTIONS.iter().any(|dir| under(dir))
    {
        return true;
    }
    let mut components = target.components();
    match components.next() {
        Some(Component::Prefix(_)) => {
            let _root = components.next();
            components.next().is_some_and(|first| {
                let name = first.as_os_str().to_string_lossy().to_lowercase();
                WINDOWS_SYSTEM_DIRS.contains(&name.as_str())
            })
        }
        _ => false,
    }
}

/// Whether `path` names a network share or a device namespace rather than a
/// file on a local disk: a UNC path (`\\server\share\…`, `//server/share/…`,
/// any mix of the two separators), the Win32 device and verbatim prefixes
/// (`\\?\…`, `\\.\…`, `\\?\UNC\…`), the NT object namespace (`\??\…`), and
/// the Unix automounter's host map (`/net/host/…`, which mounts a remote
/// share on first access).
///
/// Judged on the TEXT, before anything touches the filesystem, and the same
/// on every platform — an `include` must mean the same thing wherever the
/// books are opened, and on Windows merely resolving a UNC path sends the
/// user's NTLM credentials to whoever runs that server.
#[must_use]
pub fn network_or_device(path: &str) -> bool {
    let separator = |c: char| c == '/' || c == '\\';
    let mut chars = path.chars();
    let doubled = matches!(
        (chars.next(), chars.next()),
        (Some(a), Some(b)) if separator(a) && separator(b)
    );
    doubled || path.starts_with("\\??\\") || path == "/net" || path.starts_with("/net/")
}

/// [`network_or_device`] for a path the SYSTEM produced — a canonicalized
/// path, a resolved link hop or a link's target — rather than one a journal
/// wrote. Windows canonicalizes every local path to the verbatim form
/// `\\?\C:\…`, which is a file on a local disk; that one prefix is set
/// aside here, so a journal under `C:\Users\…` is not taken for a network
/// share. `\\?\UNC\…`, `\\.\…` and real UNC paths are still refused.
///
/// An `include` as written goes through the strict [`network_or_device`]: a
/// journal has no reason to spell a local file `\\?\C:\…`.
#[must_use]
pub fn network_or_device_resolved(path: &str) -> bool {
    network_or_device(strip_verbatim_disk(path))
}

/// `path` without a leading verbatim-disk prefix (`\\?\C:\` → `C:\`),
/// unchanged otherwise.
fn strip_verbatim_disk(path: &str) -> &str {
    let Some(rest) = path.strip_prefix(r"\\?\") else {
        return path;
    };
    let bytes = rest.as_bytes();
    let disk = bytes.len() >= 2
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes.len() == 2 || matches!(bytes[2], b'\\' | b'/'));
    if disk { rest } else { path }
}

/// `path` as a person would write it: without the `\\?\` that Windows'
/// `canonicalize` puts first, on a drive or a network share.
///
/// For text that names a file: a settings key, a message. It never asks
/// whether the plain form would open, so a path to open is
/// `dunce::simplified` instead.
#[must_use]
pub fn plain_path_text(path: &str) -> Cow<'_, str> {
    match path.strip_prefix(r"\\?\UNC\") {
        Some(share) => Cow::Owned(format!(r"\\{share}")),
        None => Cow::Borrowed(strip_verbatim_disk(path)),
    }
}

/// Every path a symlink on the way to `path` turns it into, in order: each
/// link's target made absolute, with the rest of the path still to resolve
/// appended, normalized, before it is itself resolved further. Directory
/// links part-way down count as well as a link at the end.
///
/// A link whose target is a network or device path
/// ([`network_or_device`]) ends the walk: that target is the last hop, as
/// written, and nothing is resolved through it.
///
/// For [`system_location`], which must judge the whole chain and not only
/// where it ends: on nix-darwin `/etc/hosts` is itself a link into
/// `/nix/store`, so a link to `/etc/hosts` canonicalizes to somewhere no
/// list names. Stops after 40 links (the kernel's own `ELOOP` bound), and at
/// the first component that cannot be read — what was seen so far is still
/// judged, and the read that follows reports the rest.
#[must_use]
pub fn link_hops(path: &Path) -> Vec<PathBuf> {
    use std::path::Component;
    const MAX_LINKS: usize = 40;
    let mut hops = Vec::new();
    let mut pending: Vec<std::ffi::OsString> = path
        .components()
        .rev()
        .map(|component| component.as_os_str().to_os_string())
        .collect();
    let mut resolved = PathBuf::new();
    while let Some(part) = pending.pop() {
        let next = resolved.join(&part);
        let Ok(metadata) = std::fs::symlink_metadata(&next) else {
            break;
        };
        if !metadata.file_type().is_symlink() {
            resolved = lexically_normalize(&next);
            continue;
        }
        if hops.len() == MAX_LINKS {
            break;
        }
        let Ok(target) = std::fs::read_link(&next) else {
            break;
        };
        // A network or device target is recorded and never resolved further:
        // on Windows even a `stat` of a UNC path authenticates to its server.
        if network_or_device_resolved(&target.to_string_lossy()) {
            hops.push(target);
            break;
        }
        let absolute = lexically_normalize(&resolved.join(&target));
        // Judged as the whole path it now names — the link's target plus
        // what is left to resolve — so macOS's `/var -> private/var` is
        // `/private/var/folders/…/books`, not the bare `/private/var`.
        hops.push(lexically_normalize(
            &pending
                .iter()
                .rev()
                .fold(absolute.clone(), |path, part| path.join(part)),
        ));
        // Resolve the link's target from the top, then the rest of the path.
        resolved = PathBuf::new();
        pending.extend(
            absolute
                .components()
                .rev()
                .filter(|component| !matches!(component, Component::CurDir))
                .map(|component| component.as_os_str().to_os_string()),
        );
    }
    hops
}

/// Places a native, absolute path inside `vault`, or `None` when it lands
/// nowhere in it.
///
/// Lexically first ([`Vault::vault_path`]). When that fails and the vault has a
/// real root ([`Vault::local_path`]), the path is resolved the way the desktop
/// always resolved one — the deepest existing ancestor canonicalized, the rest
/// re-appended — so `/tmp/books/a.journal` still lands in a vault rooted at
/// `/private/tmp/books`. A vault with no local path answers lexically only.
#[must_use]
pub fn place_native(vault: &dyn Vault, native: &Path) -> Option<VaultPath> {
    if !native.is_absolute() {
        return None;
    }
    let normalized = lexically_normalize(native);
    let inside = |path: &Path| vault.vault_path(path).ok().filter(|p| !p.is_outside());
    inside(&normalized).or_else(|| {
        vault.local_path(&VaultPath::root())?;
        inside(&canonicalize_deepest(&normalized))
    })
}

/// Collapse `.` and `..` components textually, without touching storage. A
/// `..` at a root is kept, so the result still fails any containment test.
pub(crate) fn lexically_normalize(path: &Path) -> PathBuf {
    use std::path::Component;
    path.components()
        .fold(PathBuf::new(), |mut out, component| {
            match component {
                Component::CurDir => {}
                Component::ParentDir => {
                    if !out.pop() {
                        out.push(Component::ParentDir);
                    }
                }
                other => out.push(other),
            }
            out
        })
}

/// Whether a `..` in `path` (absolute, as written) climbs out of a link to a
/// folder other than the one the link is in. The OS then goes to the parent of
/// what the link leads to, and [`lexically_normalize`] names another file.
/// A link that leads nowhere counts: nothing can be reached past it.
///
/// Reads the disk only at a `..`.
pub(crate) fn climbs_out_of_link(path: &Path) -> bool {
    use std::path::Component;
    let mut at = PathBuf::new();
    for component in path.components() {
        if component != Component::ParentDir {
            at.push(component);
            continue;
        }
        let is_link =
            std::fs::symlink_metadata(&at).is_ok_and(|entry| entry.file_type().is_symlink());
        if is_link {
            let above = |path: PathBuf| path.parent().map(Path::to_path_buf);
            let by_link = std::fs::canonicalize(&at).ok().and_then(above);
            let by_name = at.parent().and_then(|dir| std::fs::canonicalize(dir).ok());
            if by_link.is_none() || by_link != by_name {
                return true;
            }
        }
        at.pop();
    }
    false
}

/// The symlink-free form of an absolute native `path` whose tail may not exist
/// yet: the deepest existing ancestor canonicalized, the remaining components
/// re-appended. Never consults the process's working directory.
pub(crate) fn canonicalize_deepest(path: &Path) -> PathBuf {
    if let Ok(canonical) = std::fs::canonicalize(path) {
        return canonical;
    }
    let mut trailing: Vec<std::ffi::OsString> = Vec::new();
    let mut cursor = path.to_path_buf();
    while let (Some(name), Some(parent)) = (
        cursor.file_name().map(std::ffi::OsStr::to_os_string),
        cursor.parent().map(Path::to_path_buf),
    ) {
        trailing.push(name);
        if let Ok(canonical) = std::fs::canonicalize(&parent) {
            return trailing
                .iter()
                .rev()
                .fold(canonical, |resolved, part| resolved.join(part));
        }
        cursor = parent;
    }
    path.to_path_buf()
}

/// Canonicalizes `path` through `vault` when it exists; when it does not, its
/// deepest existing ancestor is canonicalized and the missing tail re-appended.
///
/// The vault form of the old `canonical_include`: a target that is not there
/// yet (a typo, or a file only the editor's overrides hold) still has its
/// directory's symlinks resolved, so a missing file under a directory link out
/// of the vault is [`VaultError::OutsideRoot`], not a lexical pass.
///
/// # Errors
/// [`VaultError::OutsideRoot`] when the path or an ancestor resolves outside
/// the vault; any other error canonicalizing an ancestor that exists.
pub fn canonicalize_existing_prefix(
    vault: &dyn Vault,
    path: &VaultPath,
) -> Result<VaultPath, VaultError> {
    let mut missing: Vec<String> = Vec::new();
    let mut cursor = path.clone();
    loop {
        match vault.canonicalize(&cursor) {
            Ok(canonical) => {
                return missing
                    .iter()
                    .rev()
                    .try_fold(canonical, |resolved, name| resolved.child(name))
                    .map_err(VaultError::from);
            }
            Err(VaultError::NotFound { .. }) => {
                let (Some(name), Some(parent)) = (cursor.file_name(), cursor.parent()) else {
                    // The root itself is missing: nothing to resolve against.
                    return Ok(path.clone());
                };
                missing.push(name.to_string());
                cursor = parent;
            }
            Err(other) => return Err(other),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Windows canonicalizes local paths to `\\?\C:\…`; those are local
    /// disks, while every other device or network spelling stays refused.
    #[test]
    fn a_resolved_verbatim_disk_path_is_local_but_network_spellings_are_not() {
        for local in [
            r"\\?\C:\Users\me\books\x.journal",
            r"\\?\d:/books/x.journal",
            r"\\?\C:",
            "/Users/me/books/x.journal",
            r"C:\books\x.journal",
        ] {
            assert!(!network_or_device_resolved(local), "{local}");
        }
        for refused in [
            r"\\?\UNC\server\share\x.journal",
            r"\\.\pipe\x",
            r"\\server\share\x.journal",
            "//server/share/x.journal",
            r"\\?\Volume{1234}\x.journal",
            "/net/host/x.journal",
        ] {
            assert!(network_or_device_resolved(refused), "{refused}");
        }
        // A journal that WRITES the verbatim form is still refused.
        assert!(network_or_device(r"\\?\C:\books\x.journal"));
    }

    #[test]
    fn system_locations_are_refused_and_everything_else_is_trusted() {
        let system = |path: &str| system_location(Path::new(path));
        for refused in [
            "/etc/hosts",
            "/private/etc/master.passwd",
            "/usr/share/dict/words",
            "/var/db/x",
            "/private/var/root/x",
            "/System/Library/x",
            "/Library/Keychains/System.keychain",
        ] {
            assert!(system(refused), "{refused}");
        }
        for followed in [
            "/Users/me/books/shared.journal",
            "/home/me/books/shared.journal",
            "/Users/me/Library/Mobile Documents/com~apple~CloudDocs/books/x.journal",
            "/private/var/folders/ab/T/books/x.journal",
            "/var/tmp/books/x.journal",
            "/private/tmp/books/x.journal",
            "/etcetera/x.journal",
            "/Volumes/Backup/books/x.journal",
        ] {
            assert!(!system(followed), "{followed}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn link_hops_records_every_link_on_the_way_including_directory_links() {
        let base = std::env::temp_dir().join(format!("ledgeline_link_hops_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("real/dir")).unwrap();
        std::fs::write(base.join("real/dir/f"), "x").unwrap();
        let base = base.canonicalize().unwrap();
        std::os::unix::fs::symlink(base.join("real"), base.join("dirlink")).unwrap();
        std::os::unix::fs::symlink("dirlink/dir/f", base.join("filelink")).unwrap();
        assert_eq!(
            link_hops(&base.join("filelink")),
            vec![base.join("dirlink/dir/f"), base.join("real/dir/f")]
        );
        assert!(link_hops(&base.join("real/dir/f")).is_empty());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[cfg(windows)]
    #[test]
    fn windows_system_folders_are_refused_on_any_drive_and_case() {
        let system = |path: &str| system_location(Path::new(path));
        assert!(system(r"C:\Windows\System32\config\SAM"));
        assert!(system(r"\\?\D:\program files\x.journal"));
        assert!(system(r"C:\ProgramData\x.journal"));
        assert!(!system(r"C:\Users\me\books\x.journal"));
    }

    #[test]
    fn io_errors_are_classified() {
        let nf = VaultError::from_io("a.journal", io::Error::from(io::ErrorKind::NotFound));
        assert!(nf.is_not_found());
        assert!(matches!(
            VaultError::from_io("a", io::Error::from(io::ErrorKind::PermissionDenied)),
            VaultError::PermissionDenied { .. }
        ));
        // EDEADLK: a dataless file read with materialization turned off.
        assert!(matches!(
            VaultError::from_io("a", io::Error::from(io::ErrorKind::Deadlock)),
            VaultError::NotDownloaded { .. }
        ));
        assert!(matches!(
            VaultError::from_io("a", io::Error::other("boom")),
            VaultError::Io { .. }
        ));
        let refused = VaultError::from_io("a", io::Error::from(io::ErrorKind::InvalidInput));
        assert!(refused.is_not_regular_file());
    }

    #[test]
    fn vault_errors_keep_their_io_kind() {
        let kind = |e: VaultError| io::Error::from(e).kind();
        assert_eq!(kind(VaultError::not_found("x")), io::ErrorKind::NotFound);
        assert_eq!(
            kind(VaultError::OutsideRoot { path: "x".into() }),
            io::ErrorKind::PermissionDenied
        );
        assert_eq!(
            kind(VaultError::NotDownloaded { path: "x".into() }),
            io::ErrorKind::WouldBlock
        );
        let original = io::Error::new(io::ErrorKind::StorageFull, "disk full");
        assert_eq!(
            kind(VaultError::from_io("x", original)),
            io::ErrorKind::StorageFull
        );
    }

    #[test]
    fn write_errors_map_changed_and_io() {
        assert!(matches!(
            VaultError::from_write("a", crate::pinned::WriteError::Changed),
            VaultError::Changed { .. }
        ));
        assert!(
            VaultError::from_write(
                "a",
                crate::pinned::WriteError::Io(io::Error::from(io::ErrorKind::NotFound))
            )
            .is_not_found()
        );
    }

    #[test]
    fn revisions_match_on_content_and_on_identity_when_expected() {
        let a = Revision::of_bytes(b"one");
        assert!(a.matches(&Revision::of_bytes(b"one")));
        assert!(!a.matches(&Revision::of_bytes(b"two")));
        let pinned = Revision {
            identity: Some(FileIdentity::from_raw((1, 7))),
            ..a.clone()
        };
        let same_inode = pinned.clone();
        let other_inode = Revision {
            identity: Some(FileIdentity::from_raw((1, 8))),
            ..a.clone()
        };
        assert!(pinned.matches(&same_inode));
        assert!(!pinned.matches(&other_inode), "a different inode changed");
        assert!(!pinned.matches(&a), "an identity was expected and is gone");
        assert!(
            a.matches(&other_inode),
            "no identity expected, none compared"
        );
        assert_eq!(a.token(), Fingerprint::of_bytes(b"one").token());
    }

    /// The hidden rule for a link out, pinned case by case: judged below the
    /// deepest directory the target shares with the root, never on it.
    #[test]
    fn hidden_is_judged_below_the_directory_the_target_shares_with_the_root() {
        let hidden = |root: &str, target: &str| hidden_beyond(Path::new(root), Path::new(target));
        // Credentials beside the books.
        assert_eq!(
            hidden("/home/u/books", "/home/u/.ssh/id_rsa").as_deref(),
            Some(".ssh")
        );
        assert_eq!(
            hidden("/home/u/books", "/home/u/.aws/credentials").as_deref(),
            Some(".aws")
        );
        assert_eq!(
            hidden("/home/u/books", "/x/.git/config").as_deref(),
            Some(".git")
        );
        // A dot-file at the end is hidden too.
        assert_eq!(
            hidden("/home/u/books", "/data/.env").as_deref(),
            Some(".env")
        );
        // Ordinary places.
        assert_eq!(hidden("/home/u/books", "/data/shared/x.journal"), None);
        assert_eq!(hidden("/home/u/books", "/home/u/Dropbox/x.journal"), None);
        // Books kept in a hidden folder: what the root already sits under does
        // not count, a hidden entry beside it still does.
        assert_eq!(
            hidden(
                "/home/u/.finance/books",
                "/home/u/.finance/shared/x.journal"
            ),
            None
        );
        assert_eq!(
            hidden("/home/u/.finance/books", "/home/u/.finance/.git/config").as_deref(),
            Some(".git")
        );
        assert_eq!(
            hidden("/home/u/.finance/books", "/home/u/.ssh/id_rsa").as_deref(),
            Some(".ssh")
        );
        // A directory link to an ancestor of the root shares all of it.
        assert_eq!(hidden("/home/u/.finance/books", "/home/u/.finance"), None);
        // Only a LEADING dot: `x.journal` and `a.b` are not hidden.
        assert_eq!(hidden("/home/u/books", "/data/a.b/x.journal"), None);
    }

    #[test]
    fn lexical_normalization_never_climbs_above_a_root() {
        assert_eq!(
            lexically_normalize(Path::new("/a/./b/../c")),
            PathBuf::from("/a/c")
        );
        assert_eq!(lexically_normalize(Path::new("/..")), PathBuf::from("/.."));
    }

    #[test]
    fn place_native_is_lexical_for_a_vault_without_a_local_path() {
        // `place_native` takes absolute paths only, and Windows calls nothing
        // absolute without a drive — `MemVault::DEFAULT_ROOT` included.
        let root = if cfg!(windows) {
            r"C:\ledgeline-mem-vault"
        } else {
            MemVault::DEFAULT_ROOT
        };
        let vault = MemVault::with_root(root).with_file("a/b.journal", "");
        let key = vault.key(&VaultPath::new("a/b.journal").unwrap());
        assert_eq!(
            place_native(&vault, &key),
            Some(VaultPath::new("a/b.journal").unwrap())
        );
        assert_eq!(
            place_native(&vault, &key.join("../../..").join("etc/passwd")),
            None
        );
        assert_eq!(place_native(&vault, Path::new("relative.journal")), None);
    }

    #[test]
    fn existing_prefix_canonicalization_keeps_the_missing_tail() {
        let vault = MemVault::new().with_file("a/b.journal", "");
        let p = |s: &str| VaultPath::new(s).unwrap();
        assert_eq!(
            canonicalize_existing_prefix(&vault, &p("a/missing/x.journal")).unwrap(),
            p("a/missing/x.journal")
        );
        assert_eq!(
            canonicalize_existing_prefix(&vault, &p("a/b.journal")).unwrap(),
            p("a/b.journal")
        );
    }
}
