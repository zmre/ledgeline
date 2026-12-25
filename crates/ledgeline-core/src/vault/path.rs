//! [`VaultPath`]: a normalized, root-relative path that cannot name anything
//! outside its vault.

use std::fmt;
use std::path::{Component, Path, PathBuf};

use thiserror::Error;

/// Why a string or native path is not a valid [`VaultPath`].
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum VaultPathError {
    /// A `..` would climb above the vault root.
    #[error("path escapes the vault root: {0:?}")]
    Escapes(String),
    /// The path is absolute: a leading `/` or `\`, a UNC share, a drive
    /// (`C:`), or a native path with a root or prefix component.
    #[error("path is absolute: {0:?}")]
    Absolute(String),
    /// The path contains a NUL byte, which no filesystem accepts and which
    /// truncates the path at the C boundary.
    #[error("path contains a NUL byte: {0:?}")]
    Nul(String),
    /// A segment is not a plain file name on this host — on Windows, a segment
    /// such as `Q:x` parses as a drive-relative prefix.
    #[error("path segment {segment:?} is not a plain file name: {path:?}")]
    InvalidSegment { path: String, segment: String },
    /// A native path component is not valid UTF-8. Vault paths are strings so
    /// that they mean the same thing on every platform and over every storage
    /// backend (Android SAF and sync libraries have no `OsStr`).
    #[error("path is not valid UTF-8: {0:?}")]
    NotUtf8(PathBuf),
    /// A segment Windows cannot hold as a file name — see
    /// [`portability_problem`]. Refused for every path on Windows, and on every
    /// platform for a file or folder about to be CREATED
    /// ([`VaultPath::check_portable_name`]), since books folders move between
    /// machines.
    #[error("{segment:?} cannot be used as a file or folder name: it {reason}")]
    NotPortable {
        path: String,
        segment: String,
        reason: String,
    },
    /// An absolute path handed to [`VaultPath::from_absolute`] is not under the
    /// given root.
    #[error("{path:?} is not under the vault root {root:?}")]
    NotUnderRoot { path: PathBuf, root: PathBuf },
}

/// A path inside a vault: root-relative, `/`-separated and normalized.
///
/// # Invariants
///
/// Every value of this type, however constructed, satisfies all of:
///
/// - it is either empty (the vault root itself) or a sequence of segments
///   joined by a single `/`, with no leading or trailing `/`;
/// - no segment is empty, `.` or `..`;
/// - no segment contains `/`, `\` or NUL;
/// - no segment is a bare drive designator (`C:`), on any platform;
/// - every segment is a single plain file-name component on the host
///   ([`std::path::Component::Normal`]), so [`VaultPath::to_native`] can only
///   ever produce a path *under* the root it is given.
///
/// Together these mean a `VaultPath` cannot name anything outside its vault
/// **lexically** — with one deliberate, separately-constructed exception.
///
/// # Outside paths
///
/// hledger reads `include ../shared/rules.journal`, `include /data/x.journal`
/// and `include ~/x.journal`, and books are kept that way (#157). The parser
/// names such a file with an **outside** path ([`VaultPath::is_outside`]),
/// which only [`VaultPath::reaching`] and [`VaultPath::from_spelling`] build —
/// never [`VaultPath::new`], [`VaultPath::from_absolute`] or any other
/// constructor that parses a caller's string, so a request path can still
/// never become one. Its spelling is one of:
///
/// - **`..`-relative** to the vault root (`../shared/rules.journal`): one or
///   more leading `..` segments, then plain segments — whenever the file shares
///   any directory with the root but the filesystem's own root;
/// - **absolute** (`/Volumes/x/y.journal`, `D:/books/y.journal` on Windows)
///   when it shares nothing else (another volume or drive);
/// - **home-relative** (`~/x.journal`) only on a vault that knows no home
///   directory (a phone), which cannot place it anywhere else.
///
/// An outside path is NOT a proof of containment: every [`super::Vault`]
/// refuses I/O on one ([`super::VaultError::OutsideRoot`]) unless it follows
/// it on purpose ([`super::Vault::follow_link_out`]) — the desktop vault, under
/// the same guards as a symlink out. It never [`VaultPath::starts_with`] an
/// inside path (the root included), so every "is it under the include root?"
/// test answers no for it.
///
/// Symlinks are a separate question, answered where untrusted
/// input enters: [`super::Vault::canonicalize`] resolves them and reports
/// [`super::VaultError::OutsideRoot`] for a link that leaves the vault. Reads
/// do not re-check, for the reason the desktop scanner never has: it reads
/// every file in the repository, and a `realpath` per read would cost more than
/// the read.
///
/// # Separators
///
/// Parsing treats both `/` and `\` as separators on every platform. A request
/// such as `a\..\..\etc` therefore normalizes (and is refused) identically on
/// Unix and Windows; the cost is that a Unix file whose name contains a
/// backslash is not addressable through a vault, which no portable repository
/// can contain anyway.
///
/// # Percent-encoding
///
/// None is decoded here. Every caller hands in plain text — an `include`
/// target as the journal wrote it, an id a directory scan produced — and
/// decoding again would turn a literal `%2e%2e` file name into a traversal.
#[derive(Clone, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct VaultPath {
    /// The `/`-separated spelling: root-relative inside the vault, or one of
    /// the outside forms (see [`VaultPath::is_outside`]).
    path: String,
    /// Whether this names a file OUTSIDE the vault root. Never set by
    /// [`VaultPath::new`] or any other constructor that parses a caller's
    /// string as a vault path — only by [`VaultPath::reaching`] and
    /// [`VaultPath::from_spelling`], which the parser and the phone's located
    /// files use.
    outside: bool,
}

impl VaultPath {
    /// The vault root itself (the empty path).
    pub fn root() -> Self {
        Self::inside(String::new())
    }

    /// Parses a root-relative path, normalizing it lexically.
    ///
    /// Accepts `/`- or `\`-separated input. `.` segments and repeated or
    /// trailing separators are dropped; `..` pops the previous segment and is
    /// refused when there is nothing left to pop. A leading separator, a UNC
    /// share or a drive designator is refused as [`VaultPathError::Absolute`]:
    /// the callers of this function (request paths, repo-relative paths) are
    /// relative by construction, so an absolute value is never a spelling of
    /// something inside the vault.
    pub fn new(path: &str) -> Result<Self, VaultPathError> {
        if path.contains('\0') {
            return Err(VaultPathError::Nul(path.to_string()));
        }
        if path.starts_with(['/', '\\']) {
            return Err(VaultPathError::Absolute(path.to_string()));
        }

        // Built in place: this runs per request and per resolved path, so it
        // allocates once and never per segment.
        let mut normalized = String::with_capacity(path.len());
        for segment in path.split(['/', '\\']) {
            match segment {
                "" | "." => {}
                ".." => {
                    if !pop_segment(&mut normalized) {
                        return Err(VaultPathError::Escapes(path.to_string()));
                    }
                }
                _ => {
                    check_segment(segment).map_err(|problem| problem.error(path, segment))?;
                    push_segment(&mut normalized, segment);
                }
            }
        }
        Ok(Self::inside(normalized))
    }

    /// Converts a root-relative **native** path into a vault path.
    ///
    /// `.` is dropped and `..` pops, as in [`Self::new`]; a root or prefix
    /// component, or a non-UTF-8 component, is refused.
    pub fn from_relative_native(path: &Path) -> Result<Self, VaultPathError> {
        let mut normalized = String::with_capacity(path.as_os_str().len());
        for component in path.components() {
            match component {
                Component::CurDir => {}
                Component::ParentDir => {
                    if !pop_segment(&mut normalized) {
                        return Err(VaultPathError::Escapes(path.display().to_string()));
                    }
                }
                Component::Normal(name) => {
                    let name = name
                        .to_str()
                        .ok_or_else(|| VaultPathError::NotUtf8(path.to_path_buf()))?;
                    // A native component can still hold a `\` on Unix, which
                    // would become a separator on the way back out.
                    if name.contains('\\') {
                        return Err(VaultPathError::InvalidSegment {
                            path: path.display().to_string(),
                            segment: name.to_string(),
                        });
                    }
                    check_segment(name)
                        .map_err(|problem| problem.error(&path.display().to_string(), name))?;
                    push_segment(&mut normalized, name);
                }
                Component::RootDir | Component::Prefix(_) => {
                    return Err(VaultPathError::Absolute(path.display().to_string()));
                }
            }
        }
        Ok(Self::inside(normalized))
    }

    /// Converts an absolute native path under `root` into a vault path.
    ///
    /// Containment is component-wise ([`Path::strip_prefix`]), never textual,
    /// and purely lexical: `root` and `path` must be spelled in the same base —
    /// both canonical, in the vault's case, which is what
    /// [`super::LocalVault`] guarantees for the paths it produces.
    pub fn from_absolute(root: &Path, path: &Path) -> Result<Self, VaultPathError> {
        let relative = path
            .strip_prefix(root)
            .map_err(|_| VaultPathError::NotUnderRoot {
                path: path.to_path_buf(),
                root: root.to_path_buf(),
            })?;
        Self::from_relative_native(relative)
    }

    /// The vault path that reaches `native` — an absolute, lexically
    /// normalized native path — from the vault `root`: an inside path when
    /// `native` is under `root` (exactly [`Self::from_absolute`]), else an
    /// [outside](Self#outside-paths) one: `..`-relative when the two share a
    /// directory below the filesystem's root, absolute otherwise. A relative
    /// `native` whose first component is `~` is the home-relative form, for a
    /// vault with no home directory to expand it against.
    ///
    /// Purely lexical, like [`Self::from_absolute`]: `root` and `native` must
    /// be spelled in the same base (the parser builds `native` from a key of
    /// the same vault, or from what a journal wrote).
    ///
    /// # Errors
    /// [`VaultPathError::NotUnderRoot`] for any other relative `native`, or an
    /// absolute one whose prefix is not a drive letter (a UNC share or a
    /// device namespace — see [`super::network_or_device`]);
    /// [`VaultPathError::Escapes`] when a home-relative path climbs above `~`;
    /// the segment errors of [`Self::new`] for a name no vault path can hold.
    pub fn reaching(root: &Path, native: &Path) -> Result<Self, VaultPathError> {
        // Windows: a canonical root is verbatim (`\\?\C:\…`) while a home
        // folder or a joined include is not; compare them in one spelling,
        // or a file beside the root reads as an absolute path.
        let (root, native) = (dunce::simplified(root), dunce::simplified(native));
        let not_under = || VaultPathError::NotUnderRoot {
            path: native.to_path_buf(),
            root: root.to_path_buf(),
        };
        let names = |components: &[Component<'_>]| -> Result<Vec<String>, VaultPathError> {
            components
                .iter()
                .map(|component| match component {
                    Component::Normal(name) => name
                        .to_str()
                        .map(str::to_string)
                        .ok_or_else(|| VaultPathError::NotUtf8(native.to_path_buf())),
                    Component::ParentDir => Ok("..".to_string()),
                    Component::CurDir => Ok(".".to_string()),
                    Component::RootDir | Component::Prefix(_) => Err(not_under()),
                })
                .collect()
        };
        let parts: Vec<Component<'_>> = native.components().collect();
        if let Some(Component::Normal(first)) = parts.first()
            && *first == "~"
        {
            let rest = names(&parts[1..])?;
            return Self::outside_from("~", rest.iter().map(String::as_str), &native.display());
        }
        if !native.is_absolute() {
            return Err(not_under());
        }
        if native.starts_with(root) {
            return Self::from_absolute(root, native);
        }
        let root_parts: Vec<Component<'_>> = root.components().collect();
        let shared = root_parts
            .iter()
            .zip(&parts)
            .take_while(|(a, b)| a == b)
            .count();
        let shared_names = root_parts[..shared]
            .iter()
            .filter(|component| matches!(component, Component::Normal(_)))
            .count();
        let shown = native.display();
        if shared_names > 0 {
            let ups = root_parts.len() - shared;
            let rest = names(&parts[shared..])?;
            return Self::outside_from(
                "",
                std::iter::repeat_n("..", ups).chain(rest.iter().map(String::as_str)),
                &shown,
            );
        }
        let (head, body) = match parts.as_slice() {
            [Component::RootDir, body @ ..] => ("/".to_string(), body),
            [Component::Prefix(prefix), Component::RootDir, body @ ..] => match prefix.kind() {
                std::path::Prefix::Disk(letter) | std::path::Prefix::VerbatimDisk(letter) => {
                    (format!("{}:/", char::from(letter)), body)
                }
                _ => return Err(not_under()),
            },
            _ => return Err(not_under()),
        };
        // `/..` is `/` (POSIX, and `C:\..` is `C:\`): a climb past the
        // filesystem's root stays there.
        let body: Vec<Component<'_>> = body
            .iter()
            .skip_while(|component| matches!(component, Component::ParentDir))
            .copied()
            .collect();
        let rest = names(&body)?;
        Self::outside_from(&head, rest.iter().map(String::as_str), &shown)
    }

    /// Parses a spelling [`Self::as_str`] produced — inside or
    /// [outside](Self#outside-paths) — back into a vault path: what a host
    /// that stored one (the phone's located files, keyed by the include's
    /// spelling) hands back. `../x`, `/x`, `C:/x` and `~/x` are outside;
    /// anything else is [`Self::new`]. (So a folder literally named `~` cannot
    /// be addressed this way; hledger itself reads `~/` as home.)
    ///
    /// # Errors
    /// As [`Self::new`]; [`VaultPathError::Absolute`] for a network or device
    /// path ([`super::network_or_device`]), which nothing may name.
    pub fn from_spelling(spelling: &str) -> Result<Self, VaultPathError> {
        if spelling.contains('\0') {
            return Err(VaultPathError::Nul(spelling.to_string()));
        }
        if super::network_or_device(spelling) {
            return Err(VaultPathError::Absolute(spelling.to_string()));
        }
        let mut parts = spelling.split(['/', '\\']);
        let bytes = spelling.as_bytes();
        let first = parts.clone().next().unwrap_or("");
        if first == "~" {
            parts.next();
            return Self::outside_from("~", parts, &spelling);
        }
        if spelling.starts_with(['/', '\\']) {
            return Self::outside_from("/", parts, &spelling);
        }
        if bytes.len() >= 3 && is_bare_drive(first) && matches!(bytes[2], b'/' | b'\\') {
            parts.next();
            return Self::outside_from(&format!("{first}/"), parts, &spelling);
        }
        if first == ".." {
            return Self::outside_from("", parts, &spelling);
        }
        Self::new(spelling)
    }

    /// An outside path under `head` (`""` for `..`-relative to the root, `/`,
    /// `X:/` or `~`), from `segments` normalized lexically: `.` dropped, `..`
    /// pops a name, and at the start of a root-relative path climbs one more
    /// level. A root-relative path that climbs nowhere is an inside one.
    fn outside_from<'a>(
        head: &str,
        segments: impl IntoIterator<Item = &'a str>,
        shown: &dyn fmt::Display,
    ) -> Result<Self, VaultPathError> {
        let mut ups = 0usize;
        let mut names: Vec<&str> = Vec::new();
        for segment in segments {
            match segment {
                "" | "." => {}
                ".." => {
                    if names.pop().is_none() {
                        if !head.is_empty() {
                            return Err(VaultPathError::Escapes(shown.to_string()));
                        }
                        ups += 1;
                    }
                }
                name => {
                    if name.contains('\\') {
                        return Err(VaultPathError::InvalidSegment {
                            path: shown.to_string(),
                            segment: name.to_string(),
                        });
                    }
                    check_segment(name)
                        .map_err(|problem| problem.error(&shown.to_string(), name))?;
                    names.push(name);
                }
            }
        }
        let path = match head {
            "" if ups == 0 => return Ok(Self::inside(names.join("/"))),
            "" => std::iter::repeat_n("..", ups)
                .chain(names.iter().copied())
                .collect::<Vec<_>>()
                .join("/"),
            "~" if names.is_empty() => "~".to_string(),
            "~" => format!("~/{}", names.join("/")),
            absolute => format!("{absolute}{}", names.join("/")),
        };
        Ok(Self {
            path,
            outside: true,
        })
    }

    /// An inside path from an already-normalized spelling.
    fn inside(path: String) -> Self {
        Self {
            path,
            outside: false,
        }
    }

    /// Whether this names a file OUTSIDE the vault root — see the
    /// [type docs](Self#outside-paths).
    pub fn is_outside(&self) -> bool {
        self.outside
    }

    /// An outside path's head (`""` for `..`-relative, `/`, `X:/` or `~`) and
    /// the rest of its spelling.
    fn outside_head(&self) -> (&str, &str) {
        let path = self.path.as_str();
        let bytes = path.as_bytes();
        if path == "~" {
            ("~", "")
        } else if let Some(rest) = path.strip_prefix("~/") {
            ("~", rest)
        } else if let Some(rest) = path.strip_prefix('/') {
            ("/", rest)
        } else if bytes.len() >= 3 && is_bare_drive(&path[..2]) && bytes[2] == b'/' {
            (&path[..3], &path[3..])
        } else {
            ("", path)
        }
    }

    /// How many leading `..` segments a `..`-relative outside path climbs.
    fn ups(&self) -> usize {
        if !self.outside {
            return 0;
        }
        self.segments()
            .take_while(|segment| *segment == "..")
            .count()
    }

    /// The path as a `/`-separated string; empty for the root. For an outside
    /// path, its spelling (`../shared/x.journal`).
    pub fn as_str(&self) -> &str {
        &self.path
    }

    /// Whether this is the vault root.
    pub fn is_root(&self) -> bool {
        !self.outside && self.path.is_empty()
    }

    /// The segments, outermost first. Empty for the root. An outside path's
    /// head is a segment too (`..`, `~`, `C:`), except a leading `/`.
    pub fn segments(&self) -> impl DoubleEndedIterator<Item = &str> {
        self.path.split('/').filter(|segment| !segment.is_empty())
    }

    /// The last segment, or `None` for the root — and for an outside path
    /// that ends at its head (`..`, `~`, `/`, `C:/`), which names no entry.
    pub fn file_name(&self) -> Option<&str> {
        if self.is_root() {
            return None;
        }
        let last = self.path.rsplit('/').next()?;
        if self.outside && (last.is_empty() || last == ".." || last == "~" || is_bare_drive(last)) {
            return None;
        }
        Some(last)
    }

    /// The final extension of [`Self::file_name`], as [`Path::extension`]
    /// defines it (`archive.tar.gz` → `gz`; `.hidden` → none).
    pub fn extension(&self) -> Option<&str> {
        Path::new(self.file_name()?)
            .extension()
            .and_then(|ext| ext.to_str())
    }

    /// The containing directory, or `None` for the root. An outside path's
    /// parent is outside too, and one that ends at its head has none here.
    pub fn parent(&self) -> Option<Self> {
        if self.is_root() {
            return None;
        }
        if self.outside {
            self.file_name()?;
            let idx = self.path.rfind('/')?;
            let head = &self.path[..idx];
            let path = if head.is_empty() {
                "/".to_string()
            } else if is_bare_drive(head) {
                format!("{head}/")
            } else {
                head.to_string()
            };
            return Some(Self {
                path,
                outside: true,
            });
        }
        Some(match self.path.rfind('/') {
            Some(idx) => Self::inside(self.path[..idx].to_string()),
            None => Self::root(),
        })
    }

    /// This path and each ancestor, innermost first, ending at the root (or,
    /// for an outside path, at its head).
    pub fn ancestors(&self) -> impl Iterator<Item = Self> {
        std::iter::successors(Some(self.clone()), Self::parent)
    }

    /// Appends a relative path (parsed with [`Self::new`], so it may hold
    /// several segments or `..`). A `..` may climb back out of `self` but never
    /// past the vault root — unless `self` is outside already, when the result
    /// is outside too, normalized the same way.
    pub fn join(&self, relative: &str) -> Result<Self, VaultPathError> {
        if relative.starts_with(['/', '\\']) {
            return Err(VaultPathError::Absolute(relative.to_string()));
        }
        if self.outside {
            let (head, rest) = self.outside_head();
            return Self::outside_from(
                head,
                rest.split('/').chain(relative.split(['/', '\\'])),
                &format!("{}/{relative}", self.path),
            );
        }
        if self.is_root() {
            return Self::new(relative);
        }
        Self::new(&format!("{}/{relative}", self.path))
    }

    /// Appends another vault path. Infallible: both sides already satisfy the
    /// invariants, and concatenating valid segments cannot break them. An
    /// outside `other` is returned as it is (it is not relative to `self`).
    pub fn join_path(&self, other: &Self) -> Self {
        if other.outside {
            return other.clone();
        }
        match (self.path.is_empty(), other.is_root()) {
            (_, true) => self.clone(),
            (true, false) => other.clone(),
            (false, false) => Self {
                path: self.joined(&other.path),
                outside: self.outside,
            },
        }
    }

    /// `self`'s spelling with `tail` appended after one separator.
    fn joined(&self, tail: &str) -> String {
        if self.path.ends_with('/') {
            format!("{}{tail}", self.path)
        } else {
            format!("{}/{tail}", self.path)
        }
    }

    /// Appends exactly one segment — a directory entry's own name. Unlike
    /// [`Self::join`], separators are refused rather than split on, so a Unix
    /// file called `a\b` cannot become the two segments `a/b`.
    pub fn child(&self, name: &str) -> Result<Self, VaultPathError> {
        let full = if self.path.is_empty() {
            name.to_string()
        } else {
            self.joined(name)
        };
        if name.contains('\0') {
            return Err(VaultPathError::Nul(full));
        }
        if name.contains(['/', '\\']) {
            return Err(VaultPathError::InvalidSegment {
                path: full,
                segment: name.to_string(),
            });
        }
        check_segment(name).map_err(|problem| problem.error(&full, name))?;
        Ok(Self {
            path: full,
            outside: self.outside,
        })
    }

    /// Refuse a final segment Windows could not create — `Chase: checking.rules`
    /// (on NTFS that writes an alternate data stream of a file called `Chase`),
    /// `a?.csv`, `notes.`, `CON.journal` — on **every** platform.
    ///
    /// Called where a file or folder is about to be created, never where one is
    /// read: a Mac folder that already holds `Re: notes.journal` keeps working
    /// there, but nothing Ledgeline creates can make a books folder that breaks
    /// when it is copied or synced to a Windows machine. The root is fine.
    ///
    /// # Errors
    /// [`VaultPathError::NotPortable`] naming the segment and why.
    pub fn check_portable_name(&self) -> Result<(), VaultPathError> {
        let Some(name) = self.file_name() else {
            return Ok(());
        };
        match portability_problem(name) {
            None => Ok(()),
            Some(reason) => Err(VaultPathError::NotPortable {
                path: self.path.clone(),
                segment: name.to_string(),
                reason,
            }),
        }
    }

    /// Whether `prefix` is this path or one of its ancestors (segment-wise:
    /// `a/bc` does not start with `a/b`). An inside path and an outside one
    /// never start with each other — so no outside path is under the root.
    pub fn starts_with(&self, prefix: &Self) -> bool {
        if self.outside != prefix.outside {
            return false;
        }
        if prefix.is_root() || self.path == prefix.path {
            return true;
        }
        // `../../x` is not below `..`: an outside prefix climbs exactly as far.
        if self.outside && self.ups() != prefix.ups() {
            return false;
        }
        self.path.starts_with(&prefix.path)
            && (prefix.path.ends_with('/')
                || self.path.as_bytes().get(prefix.path.len()) == Some(&b'/'))
    }

    /// The native path for this vault path under `root`.
    ///
    /// For an inside path, always `root` itself or a descendant of it: no
    /// segment can be a root, a prefix or a `..` (see the type's invariants),
    /// so appending the segments with the platform separator is exactly what
    /// pushing them one at a time would produce — built in one allocation,
    /// because every index key and every vault I/O goes through here.
    ///
    /// For an [outside](Self#outside-paths) path: the `..`-relative form
    /// joined to `root` and normalized lexically (the root is canonical, so
    /// that is where the kernel would land too); the absolute form as itself;
    /// the home-relative form as a RELATIVE path (`~/x.journal`), which no
    /// vault opens.
    pub fn to_native(&self, root: &Path) -> PathBuf {
        let native_spelling = |spelling: &str| {
            if std::path::MAIN_SEPARATOR == '/' {
                PathBuf::from(spelling)
            } else {
                PathBuf::from(spelling.replace('/', std::path::MAIN_SEPARATOR_STR))
            }
        };
        if self.outside {
            return match self.outside_head().0 {
                "" => super::lexically_normalize(&root.join(native_spelling(&self.path))),
                _ => native_spelling(&self.path),
            };
        }
        if self.is_root() {
            return root.to_path_buf();
        }
        let root = root.as_os_str();
        let mut native = std::ffi::OsString::with_capacity(root.len() + 1 + self.path.len());
        native.push(root);
        let ends_with_separator = root
            .as_encoded_bytes()
            .last()
            .is_some_and(|&b| b == b'/' || b == std::path::MAIN_SEPARATOR as u8);
        if !root.is_empty() && !ends_with_separator {
            native.push(std::path::MAIN_SEPARATOR_STR);
        }
        if std::path::MAIN_SEPARATOR == '/' {
            native.push(&self.path);
        } else {
            native.push(self.path.replace('/', std::path::MAIN_SEPARATOR_STR));
        }
        PathBuf::from(native)
    }
}

/// Appends one segment to a normalized path under construction.
fn push_segment(normalized: &mut String, segment: &str) {
    if !normalized.is_empty() {
        normalized.push('/');
    }
    normalized.push_str(segment);
}

/// Drops the last segment of a normalized path under construction; `false`
/// when there was none (a `..` at the root).
fn pop_segment(normalized: &mut String) -> bool {
    if normalized.is_empty() {
        return false;
    }
    let cut = normalized.rfind('/').unwrap_or(0);
    normalized.truncate(cut);
    true
}

/// What is wrong with a segment, before the error naming it is built — so the
/// hot path never formats a message it does not need.
enum SegmentProblem {
    Invalid,
    BareDrive,
    /// Only ever produced on Windows; see [`check_segment`].
    #[cfg_attr(not(windows), allow(dead_code))]
    NotPortable(String),
}

impl SegmentProblem {
    fn error(self, path: &str, segment: &str) -> VaultPathError {
        match self {
            Self::Invalid => VaultPathError::InvalidSegment {
                path: path.to_string(),
                segment: segment.to_string(),
            },
            Self::BareDrive => VaultPathError::Absolute(path.to_string()),
            Self::NotPortable(reason) => VaultPathError::NotPortable {
                path: path.to_string(),
                segment: segment.to_string(),
                reason,
            },
        }
    }
}

/// Validates one non-empty, non-`.`/`..` segment.
fn check_segment(segment: &str) -> Result<(), SegmentProblem> {
    if segment.is_empty() || segment == "." || segment == ".." {
        return Err(SegmentProblem::Invalid);
    }
    // A bare drive designator is refused on every platform, so `C:/Windows`
    // means the same thing (nothing) everywhere. Only the *bare* form: a Unix
    // note called `Q: what next.md` is an ordinary file name there.
    if is_bare_drive(segment) {
        return Err(SegmentProblem::BareDrive);
    }
    // On Windows such a name never names the file it spells: `a:b` is a
    // stream of `a`, `notes.` is `notes`, `NUL.journal` is the null device (and
    // `CON` would block reading the console). Elsewhere it is an ordinary name
    // that may already exist, so only a create refuses it there.
    #[cfg(windows)]
    if let Some(reason) = portability_problem(segment) {
        return Err(SegmentProblem::NotPortable(reason));
    }
    // What the host itself would parse the segment as. On Windows `Q:x` is a
    // drive-relative prefix and `PathBuf::push` would *replace* the root with
    // it; on Unix it is a plain name. Either way only a single `Normal`
    // component can be pushed under a root without leaving it. Once
    // separators, `.` and `..` are excluded, a drive letter is the only shape
    // any host parses as anything else, so the parse runs for those alone.
    let bytes = segment.as_bytes();
    if bytes.len() >= 2 && bytes[1] == b':' {
        let mut components = Path::new(segment).components();
        return match (components.next(), components.next()) {
            (Some(Component::Normal(name)), None) if name == segment => Ok(()),
            _ => Err(SegmentProblem::Invalid),
        };
    }
    Ok(())
}

/// The characters Windows refuses anywhere in a file name, besides `/`, `\`
/// and control characters.
const WINDOWS_FORBIDDEN: [char; 7] = [':', '*', '?', '"', '<', '>', '|'];

/// Windows' reserved device names, refused as a name's stem (`NUL`,
/// `nul.journal`, `Com1.tar.gz`), case-insensitively. The superscript digits
/// are on Microsoft's list too ("Naming Files, Paths, and Namespaces").
const WINDOWS_DEVICES: [&str; 30] = [
    "CON",
    "PRN",
    "AUX",
    "NUL",
    "COM0",
    "COM1",
    "COM2",
    "COM3",
    "COM4",
    "COM5",
    "COM6",
    "COM7",
    "COM8",
    "COM9",
    "COM\u{b9}",
    "COM\u{b2}",
    "COM\u{b3}",
    "LPT0",
    "LPT1",
    "LPT2",
    "LPT3",
    "LPT4",
    "LPT5",
    "LPT6",
    "LPT7",
    "LPT8",
    "LPT9",
    "LPT\u{b9}",
    "LPT\u{b2}",
    "LPT\u{b3}",
];

/// The first `/`-separated part of the relative `path` Windows could not
/// hold, as a [`VaultPathError::NotPortable`] whose message names it and says
/// why — for a create route to report instead of its generic "not a usable
/// id", which cannot say what is wrong with `What?.rules`.
#[must_use]
pub fn portability_error(path: &str) -> Option<VaultPathError> {
    path.split('/').find_map(|segment| {
        portability_problem(segment).map(|reason| VaultPathError::NotPortable {
            path: path.to_string(),
            segment: segment.to_string(),
            reason,
        })
    })
}

/// Why Windows could not hold `name` as a file or folder name, as the end of a
/// sentence beginning "it" — or `None` when it can. `/` and `\` are not
/// checked: they are separators, refused before a segment exists.
///
/// The rules are Microsoft's ("Naming Files, Paths, and Namespaces"): the
/// characters `: * ? " < > |`, control characters, a trailing `.` or space
/// (Win32 silently strips them, so `notes.` would name `notes`), and the
/// reserved device names with any extension.
#[must_use]
pub fn portability_problem(name: &str) -> Option<String> {
    if let Some(c) = name.chars().find(|c| WINDOWS_FORBIDDEN.contains(c)) {
        return Some(format!(
            "contains `{c}`, which Windows does not allow in a name"
        ));
    }
    if crate::text::has_ascii_control(name) {
        return Some("contains a control character".to_string());
    }
    if name.ends_with(['.', ' ']) && name != "." && name != ".." {
        return Some("ends in a dot or a space, which Windows drops from a name".to_string());
    }
    // `NUL.txt` and `NUL.tar.gz` are the device too; so is `NUL .txt`, whose
    // stem's trailing space Win32 strips as it does a name's.
    let stem = name.split('.').next().unwrap_or(name).trim_end_matches(' ');
    WINDOWS_DEVICES
        .iter()
        // ASCII-case-insensitive is exact here: `¹²³` have no case, and they
        // compare byte for byte.
        .any(|device| device.eq_ignore_ascii_case(stem))
        .then(|| format!("is `{stem}`, a name Windows reserves for a device"))
}

/// `C:` — an ASCII letter followed by a colon, and nothing else.
fn is_bare_drive(segment: &str) -> bool {
    let bytes = segment.as_bytes();
    bytes.len() == 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

impl fmt::Debug for VaultPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.outside {
            write!(f, "VaultPath(outside {:?})", self.path)
        } else {
            write!(f, "VaultPath({:?})", self.path)
        }
    }
}

impl fmt::Display for VaultPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.path)
    }
}

impl AsRef<str> for VaultPath {
    fn as_ref(&self) -> &str {
        &self.path
    }
}

impl serde::Serialize for VaultPath {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.path)
    }
}

impl TryFrom<&str> for VaultPath {
    type Error = VaultPathError;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl std::str::FromStr for VaultPath {
    type Err = VaultPathError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::new(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn vp(s: &str) -> VaultPath {
        VaultPath::new(s).unwrap_or_else(|e| panic!("{s:?}: {e}"))
    }

    #[cfg(unix)]
    #[test]
    fn reaching_names_inside_and_outside_paths() {
        let root = Path::new("/books/2026");
        let reach = |native: &str| VaultPath::reaching(root, Path::new(native)).unwrap();
        let inside = reach("/books/2026/q1.journal");
        assert!(!inside.is_outside());
        assert_eq!(inside, vp("q1.journal"));
        let shared = reach("/books/shared/rules.journal");
        assert!(shared.is_outside());
        assert_eq!(shared.as_str(), "../shared/rules.journal");
        assert_eq!(
            shared.to_native(root),
            Path::new("/books/shared/rules.journal")
        );
        // Nothing shared but `/`: absolute, as written.
        let volume = reach("/Volumes/x/y.journal");
        assert_eq!(volume.as_str(), "/Volumes/x/y.journal");
        assert_eq!(volume.to_native(root), Path::new("/Volumes/x/y.journal"));
        assert_eq!(reach("/../etc/hosts").as_str(), "/etc/hosts", "/.. is /");
        // Home-relative: a vault with no home keeps the spelling.
        let home = reach("~/fin/x.journal");
        assert!(home.is_outside());
        assert_eq!(home.as_str(), "~/fin/x.journal");
        assert!(!home.to_native(root).is_absolute(), "never opened");
        assert!(VaultPath::reaching(root, Path::new("~/../x")).is_err());
        assert!(VaultPath::reaching(root, Path::new("relative/x")).is_err());
    }

    #[test]
    fn an_outside_path_is_never_under_an_inside_one() {
        let shared = VaultPath::from_spelling("../shared/x.journal").unwrap();
        assert!(!shared.starts_with(&VaultPath::root()));
        assert!(!vp("shared/x.journal").starts_with(&shared));
        let dir = VaultPath::from_spelling("../shared").unwrap();
        assert!(shared.starts_with(&dir));
        let higher = VaultPath::from_spelling("../../shared/x.journal").unwrap();
        assert!(!higher.starts_with(&dir), "../.. is not below ..");
        // `new` never builds one: a request path stays a request path.
        assert!(VaultPath::new("../x").is_err());
    }

    #[test]
    fn outside_paths_walk_parents_joins_and_children() {
        let p = |s: &str| VaultPath::from_spelling(s).unwrap();
        let shared = p("../shared/x.journal");
        assert_eq!(shared.file_name(), Some("x.journal"));
        assert_eq!(shared.parent(), Some(p("../shared")));
        assert_eq!(p("../shared").parent(), Some(p("..")));
        assert_eq!(p("..").parent(), None, "ends at its head");
        assert_eq!(p("..").file_name(), None);
        assert_eq!(p("/x.journal").parent(), Some(p("/")));
        assert_eq!(p("/").file_name(), None);
        assert_eq!(p("~/x").parent(), Some(p("~")));
        assert_eq!(
            p("../shared").join("sub/y.journal").unwrap(),
            p("../shared/sub/y.journal")
        );
        assert_eq!(p("../shared").join("../../z").unwrap(), p("../../z"));
        assert!(
            p("/a").join("../../z").is_err(),
            "an absolute path never climbs past /"
        );
        assert_eq!(p("..").child("y.journal").unwrap(), p("../y.journal"));
        assert_eq!(p("/").child("y").unwrap().as_str(), "/y");
        assert_eq!(p("../shared/x.journal").ancestors().count(), 3);
        // Round trips through its spelling; a network path is never one.
        for spelling in ["../a/b", "/a/b", "~/a", "~", "C:/a/b", "a/b"] {
            assert_eq!(p(spelling).as_str(), spelling);
        }
        assert!(!p("a/b").is_outside());
        for refused in ["//server/share/x", r"\\?\C:\x", r"\\server\share"] {
            assert!(VaultPath::from_spelling(refused).is_err(), "{refused}");
        }
        assert_ne!(p("~/x"), vp("~/x"), "a folder named ~ is a different path");
    }

    #[test]
    fn normalizes_separators_dots_and_trailing_slashes() {
        assert_eq!(vp("a/b/c.md").as_str(), "a/b/c.md");
        assert_eq!(vp("./a//b/./c.md/").as_str(), "a/b/c.md");
        assert_eq!(vp("a\\b\\c.md").as_str(), "a/b/c.md");
        assert_eq!(vp("a/x/../b").as_str(), "a/b");
        assert_eq!(vp("").as_str(), "");
        assert_eq!(vp(".").as_str(), "");
        assert_eq!(vp("a/..").as_str(), "");
        assert!(vp("").is_root());
    }

    #[test]
    fn refuses_traversal_above_the_root() {
        for input in [
            "..",
            "../x",
            "a/../../x",
            "a/b/../../../etc/passwd",
            "..\\x",
            "a\\..\\..\\x",
            "docs/./../../x",
        ] {
            assert!(
                matches!(VaultPath::new(input), Err(VaultPathError::Escapes(_))),
                "{input:?} should escape"
            );
        }
    }

    #[test]
    fn refuses_absolute_unc_and_drive_forms_on_every_platform() {
        for input in [
            "/etc/passwd",
            "\\etc\\passwd",
            "//server/share/x",
            "\\\\server\\share\\x",
            "\\\\?\\C:\\x",
            "C:",
            "C:/Windows/system32",
            "C:\\Windows",
            "docs/C:/x",
            "z:",
        ] {
            assert!(
                matches!(VaultPath::new(input), Err(VaultPathError::Absolute(_))),
                "{input:?} should be absolute, got {:?}",
                VaultPath::new(input)
            );
        }
    }

    #[test]
    fn refuses_nul() {
        assert!(matches!(
            VaultPath::new("a\0b"),
            Err(VaultPathError::Nul(_))
        ));
    }

    /// Percent-encoded traversal is *not* decoded: `%2e%2e` is a literal file
    /// name, contained like any other.
    #[test]
    fn encoded_traversal_is_a_literal_name_that_stays_inside() {
        let p = vp("%2e%2e/%2e%2e/etc/passwd");
        assert_eq!(p.as_str(), "%2e%2e/%2e%2e/etc/passwd");
        let root = Path::new("/vault");
        assert!(p.to_native(root).starts_with(root));
        let p = vp("..%2f..%2fetc");
        assert_eq!(p.segments().count(), 1);
    }

    /// The decoded form of an encoded traversal is refused.
    #[test]
    fn decoded_traversal_is_refused() {
        assert!(VaultPath::new("../../etc/passwd").is_err());
        assert!(VaultPath::new("a/../../b").is_err());
    }

    /// `include` targets are what the parser feeds this most: a sibling, a
    /// subdirectory, a `./` spelling, and a climb back into the tree.
    #[test]
    fn include_shaped_targets() {
        let main_dir = VaultPath::root();
        assert_eq!(main_dir.join("2026.journal").unwrap(), vp("2026.journal"));
        assert_eq!(
            main_dir.join("./sub/a.journal").unwrap(),
            vp("sub/a.journal")
        );
        assert_eq!(vp("sub").join("../b.journal").unwrap(), vp("b.journal"));
        assert!(matches!(
            main_dir.join("../outside.journal"),
            Err(VaultPathError::Escapes(_))
        ));
        assert!(matches!(
            vp("sub").join("/etc/passwd"),
            Err(VaultPathError::Absolute(_))
        ));
    }

    /// A colon is an ordinary file-name character wherever the host says so.
    #[test]
    fn colon_names_follow_the_host() {
        let parsed = VaultPath::new("Q: what next.md");
        if cfg!(windows) {
            assert!(parsed.is_err());
        } else {
            assert_eq!(parsed.unwrap().as_str(), "Q: what next.md");
        }
        // Not drive-shaped anywhere — but a `:` is not portable either, so
        // on Windows this is refused too.
        let not_a_drive = VaultPath::new("Re: notes.md");
        if cfg!(windows) {
            assert!(not_a_drive.is_err());
        } else {
            assert_eq!(not_a_drive.unwrap().as_str(), "Re: notes.md");
        }
    }

    /// Every shape Windows refuses, refused by name on every platform.
    #[test]
    fn windows_invalid_names_are_not_portable_anywhere() {
        for name in [
            "Chase: checking.csv.rules",
            "a*.csv",
            "what?.journal",
            "say \"hi\".md",
            "<x>.csv",
            "a|b.rules",
            "tab\there",
            "del\u{7f}",
            "notes.",
            "notes ",
            "CON",
            "con.journal",
            "Nul.tar.gz",
            "aux",
            "PRN.csv",
            "COM1.rules",
            "lpt9",
            "COM\u{b9}.txt",
            "NUL .txt",
        ] {
            assert!(
                portability_problem(name).is_some(),
                "{name:?} should be refused"
            );
        }
        for name in [
            "chase checking.csv.rules",
            "CONTOSO.journal",
            "console.csv",
            "nullable.md",
            "COM10.csv",
            "LPT.journal",
            "2026-11-30.csv",
            "café ünïcode.journal",
            ".hidden",
            "a.b.c",
        ] {
            assert_eq!(portability_problem(name), None, "{name:?} should be fine");
        }
    }

    #[test]
    fn the_refusal_reads_as_a_sentence() {
        assert!(vp("import/x.csv").check_portable_name().is_ok());
        assert!(VaultPath::root().check_portable_name().is_ok());
        let message = match VaultPath::root().child("Chase: checking.csv.rules") {
            // On Windows the segment check refuses it already, with the same words.
            Err(error) => error.to_string(),
            Ok(path) => path.check_portable_name().unwrap_err().to_string(),
        };
        assert_eq!(
            message,
            "\"Chase: checking.csv.rules\" cannot be used as a file or folder name: it contains \
             `:`, which Windows does not allow in a name"
        );
        let device = match VaultPath::new("a/CON.journal") {
            Err(error) => error.to_string(),
            Ok(path) => path.check_portable_name().unwrap_err().to_string(),
        };
        assert!(
            device.contains("is `CON`, a name Windows reserves for a device"),
            "{device}"
        );
    }

    #[test]
    fn portability_error_names_the_offending_part() {
        assert_eq!(portability_error("import/2026/bank.csv.rules"), None);
        let error = portability_error("import/CON/bank.csv.rules").unwrap();
        assert!(
            matches!(&error, VaultPathError::NotPortable { segment, .. } if segment == "CON"),
            "{error:?}"
        );
        assert_eq!(
            portability_error("What?.rules").unwrap().to_string(),
            "\"What?.rules\" cannot be used as a file or folder name: it contains `?`, which \
             Windows does not allow in a name"
        );
    }

    /// A name that is only a problem on Windows parses everywhere else, so a
    /// Mac folder that already holds one keeps working; on Windows it never
    /// names the file it spells, so it is refused outright.
    #[test]
    fn non_portable_names_are_refused_for_every_path_only_on_windows() {
        for name in ["what?.journal", "notes.", "CON.journal", "a|b"] {
            let parsed = VaultPath::new(&format!("docs/{name}"));
            if cfg!(windows) {
                assert!(
                    matches!(parsed, Err(VaultPathError::NotPortable { .. })),
                    "{name:?}: {parsed:?}"
                );
            } else {
                assert_eq!(parsed.unwrap().file_name(), Some(name));
            }
        }
    }

    #[test]
    fn accessors() {
        let p = vp("docs/guide/archive.tar.gz");
        assert_eq!(p.file_name(), Some("archive.tar.gz"));
        assert_eq!(p.extension(), Some("gz"));
        assert_eq!(p.parent(), Some(vp("docs/guide")));
        assert_eq!(vp("top.md").parent(), Some(VaultPath::root()));
        assert_eq!(VaultPath::root().parent(), None);
        assert_eq!(VaultPath::root().file_name(), None);
        assert_eq!(vp(".hidden").extension(), None);
        let ancestors: Vec<String> = p.ancestors().map(|a| a.to_string()).collect();
        assert_eq!(
            ancestors,
            vec!["docs/guide/archive.tar.gz", "docs/guide", "docs", ""]
        );
    }

    #[test]
    fn child_appends_exactly_one_segment() {
        assert_eq!(vp("a").child("b.md").unwrap(), vp("a/b.md"));
        assert_eq!(VaultPath::root().child("b.md").unwrap(), vp("b.md"));
        for bad in ["", ".", "..", "x/y", "x\\y", "C:", "nul\0"] {
            assert!(vp("a").child(bad).is_err(), "{bad:?}");
        }
        assert_eq!(vp("a").join_path(&vp("b/c")), vp("a/b/c"));
        assert_eq!(VaultPath::root().join_path(&vp("b")), vp("b"));
        assert_eq!(vp("a").join_path(&VaultPath::root()), vp("a"));
    }

    #[test]
    fn starts_with_is_segment_wise() {
        assert!(vp("a/b/c").starts_with(&vp("a/b")));
        assert!(vp("a/b").starts_with(&vp("a/b")));
        assert!(vp("a/b").starts_with(&VaultPath::root()));
        assert!(!vp("a/bc").starts_with(&vp("a/b")));
        assert!(!vp("a").starts_with(&vp("a/b")));
    }

    #[test]
    fn join_normalizes_but_never_escapes() {
        assert_eq!(vp("a/b").join("c.md").unwrap(), vp("a/b/c.md"));
        assert_eq!(vp("a/b").join("../c.md").unwrap(), vp("a/c.md"));
        assert_eq!(VaultPath::root().join("x").unwrap(), vp("x"));
        assert!(vp("a").join("../../x").is_err());
        assert!(vp("a").join("/etc").is_err());
    }

    #[test]
    fn native_round_trip() {
        let root = std::env::temp_dir().join("vault-root");
        let p = vp("docs/sub dir/note.md");
        let native = p.to_native(&root);
        assert!(native.starts_with(&root));
        assert_eq!(VaultPath::from_absolute(&root, &native).unwrap(), p);
        let relative = native.strip_prefix(&root).unwrap();
        assert_eq!(VaultPath::from_relative_native(relative).unwrap(), p);
        assert_eq!(VaultPath::root().to_native(&root), root);
    }

    #[test]
    fn from_absolute_refuses_paths_outside_the_root() {
        let root = std::env::temp_dir().join("vault-root");
        let sibling = std::env::temp_dir().join("vault-root-other").join("x.md");
        assert!(matches!(
            VaultPath::from_absolute(&root, &sibling),
            Err(VaultPathError::NotUnderRoot { .. })
        ));
        let climbing = root.join("..").join("x.md");
        assert!(VaultPath::from_absolute(&root, &climbing).is_err());
    }

    #[test]
    fn from_relative_native_refuses_rooted_paths() {
        let absolute = std::env::temp_dir().join("x.md");
        assert!(matches!(
            VaultPath::from_relative_native(&absolute),
            Err(VaultPathError::Absolute(_))
        ));
        assert!(VaultPath::from_relative_native(Path::new("../x.md")).is_err());
        assert_eq!(
            VaultPath::from_relative_native(Path::new("./a/../b.md")).unwrap(),
            vp("b.md")
        );
    }

    #[test]
    fn serializes_as_its_string() {
        assert_eq!(serde_json::to_string(&vp("a/b.md")).unwrap(), "\"a/b.md\"");
    }

    /// Arbitrary path-ish input over an alphabet weighted towards the
    /// characters that matter: separators, dots, colons and drive letters.
    fn pathish() -> impl Strategy<Value = String> {
        proptest::collection::vec(
            prop_oneof![
                Just("/".to_string()),
                Just("\\".to_string()),
                Just(".".to_string()),
                Just("..".to_string()),
                Just(":".to_string()),
                Just("C:".to_string()),
                Just("%2e".to_string()),
                Just(" ".to_string()),
                "[a-zA-Z0-9_-]{1,6}",
                "\\PC{1,3}",
            ],
            0..12,
        )
        .prop_map(|parts| parts.concat())
    }

    proptest! {
        /// Normalization is idempotent: a parsed path re-parses to itself.
        #[test]
        fn prop_normalization_is_idempotent(input in pathish()) {
            if let Ok(p) = VaultPath::new(&input) {
                prop_assert_eq!(VaultPath::new(p.as_str()).unwrap(), p);
            }
        }

        /// Whatever is accepted stays under the root once made native, and has
        /// no component that could climb, re-root or re-prefix it.
        #[test]
        fn prop_never_escapes_the_root(input in pathish()) {
            let root = std::env::temp_dir().join("vault-prop-root");
            if let Ok(p) = VaultPath::new(&input) {
                let native = p.to_native(&root);
                prop_assert!(native.starts_with(&root), "{:?} -> {:?}", input, native);
                let relative = native.strip_prefix(&root).unwrap();
                prop_assert!(relative.components().all(|c| matches!(c, Component::Normal(_))));
                prop_assert_eq!(relative.components().count(), p.segments().count());
                // The string form never carries anything a later parse would
                // read as traversal or as absolute.
                prop_assert!(!p.as_str().starts_with('/'));
                prop_assert!(!p.as_str().contains('\\'));
                prop_assert!(p.segments().all(|s| s != ".." && s != "." && !s.is_empty()));
            }
        }

        /// `to_native` equals pushing the segments one at a time, under a root
        /// with and without a trailing separator.
        #[test]
        fn prop_to_native_matches_segment_pushes(input in pathish(), trailing in any::<bool>()) {
            let base = std::env::temp_dir().join("vault-prop-root");
            let root = if trailing {
                PathBuf::from(format!("{}{}", base.display(), std::path::MAIN_SEPARATOR))
            } else {
                base
            };
            if let Ok(p) = VaultPath::new(&input) {
                let mut pushed = root.clone();
                for segment in p.segments() {
                    pushed.push(segment);
                }
                prop_assert_eq!(p.to_native(&root), pushed);
            }
        }

        /// Native round trip: under any root, `to_native` then `from_absolute`
        /// is the identity.
        #[test]
        fn prop_round_trips_through_native(input in pathish()) {
            let root = std::env::temp_dir().join("vault-prop-root");
            if let Ok(p) = VaultPath::new(&input) {
                let native = p.to_native(&root);
                prop_assert_eq!(VaultPath::from_absolute(&root, &native).unwrap(), p);
            }
        }

        /// Any input carrying a `..` deeper than everything before it is
        /// refused, however it is separated.
        #[test]
        fn prop_rejects_leading_traversal(
            tail in "[a-z]{1,5}(/[a-z]{1,5}){0,3}",
            sep in prop_oneof![Just("/"), Just("\\")],
            depth in 1usize..4,
        ) {
            let input = format!("{}{tail}", format!("..{sep}").repeat(depth));
            prop_assert!(VaultPath::new(&input).is_err());
        }

        /// A `..` that only pops segments it was given is fine and lands on
        /// the lexical answer.
        #[test]
        fn prop_balanced_traversal_cancels(
            head in "[a-z]{1,5}(/[a-z]{1,5}){0,3}",
            name in "[a-z]{1,5}",
        ) {
            let depth = head.split('/').count();
            let input = format!("{head}/{}{name}", "../".repeat(depth));
            // `[a-z]` spells `con` and `aux`, device names Windows refuses
            // (elsewhere they are ordinary names, so this rejects nothing).
            prop_assume!(portability_error(&input).is_none() || cfg!(not(windows)));
            let parsed = VaultPath::new(&input).unwrap();
            prop_assert_eq!(parsed.as_str(), name.as_str());
        }

        /// Leading separators are absolute, never silently rooted inside.
        #[test]
        fn prop_rejects_absolute(
            tail in "[a-z]{0,5}(/[a-z]{1,5}){0,3}",
            lead in prop_oneof![Just("/"), Just("\\"), Just("//"), Just("\\\\")],
        ) {
            let absolute = format!("{lead}{tail}");
            prop_assert!(matches!(
                VaultPath::new(&absolute),
                Err(VaultPathError::Absolute(_))
            ));
        }

        /// `starts_with` agrees with `ancestors`.
        #[test]
        fn prop_ancestors_are_prefixes(input in "[a-z]{1,4}(/[a-z]{1,4}){0,5}") {
            // As in `prop_balanced_traversal_cancels`: Windows refuses `con`.
            prop_assume!(portability_error(&input).is_none() || cfg!(not(windows)));
            let p = VaultPath::new(&input).unwrap();
            for ancestor in p.ancestors() {
                prop_assert!(p.starts_with(&ancestor));
            }
        }
    }
}
