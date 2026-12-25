//! Finding EVERY include an open could not read because it is outside the
//! granted folder, so the app can ask for all of them at once
//! ([`MobileError::NeedsLocate`]).
//!
//! # Why a probe
//!
//! The parser stops at the first include it cannot read, so a failed open
//! knows about one. Asking the user to locate one file, reopening, and asking
//! for the next would turn three links into three round trips through the
//! picker. Instead, once the first failure is known to be one the user can
//! fix ([`CoordinatedVault::locate_item`]), the journal is parsed again with
//! every include found so far standing in as an EMPTY file ([`ProbeVault`]),
//! which lets the parse reach the next one. That reuses the parser's own idea
//! of what is included (relative placement, `include` inside includes,
//! formats) rather than a second, drifting include scanner.
//!
//! The probe stops at the first parse that succeeds, fails for any other
//! reason (an empty stand-in can change what later lines mean — an
//! `account` or `commodity` it declared — so such a failure ends the search
//! rather than being reported), finds a file not downloaded, or after
//! [`MAX_PROBES`] parses. What it found is reported either way; anything it
//! missed is found on the next open, after these are located.
//!
//! Probes only run after an open (or refresh) already failed, never on the
//! way to a successful one.
//!
//! A link out of the folder that a glob matches never fails an open: the parse
//! reports it and reads on. One it met is asked for along with the rest when
//! another include did fail.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ledgeline_core::edit::JournalEditor;
use ledgeline_core::vault::{
    Availability, Entry, LinkedOut, Revision, Vault, VaultError, VaultPath,
};

use crate::CoordinatedVault;
use crate::located::{LocateItem, LocateKind};

use super::tracking::TrackingVault;

/// The most re-parses one search makes. A journal with more includes outside
/// its folder than this gets the rest asked for on the next open.
pub const MAX_PROBES: usize = 16;

/// Where a stand-in "is", for the parser's cycle check: a path no real file
/// has, so no two stand-ins (and no real file) compare equal.
const STAND_IN_ROOT: &str = "/ledgeline-unreachable";

/// Every include outside the folder the parse of `main` in `tracking` could
/// not read, as the units to locate, sorted by path. Empty when the failure
/// was not about such an include.
///
/// `tracking` holds what the failed parse recorded (it is read, then cleared);
/// `locator` is the folder's vault, which judges each recorded path.
#[must_use]
pub fn unreachable_includes(
    tracking: &Arc<TrackingVault>,
    locator: &CoordinatedVault,
    main: &VaultPath,
) -> Vec<LocateItem> {
    let mut found = BTreeMap::new();
    let mut fresh = record(tracking, locator, main, &mut found);
    let mut probes = 0;
    while fresh && probes < MAX_PROBES {
        probes += 1;
        tracking.reset();
        let probe = Arc::new(ProbeVault {
            inner: Arc::clone(tracking) as Arc<dyn Vault>,
            stand_ins: found.values().cloned().collect(),
        });
        let parsed = JournalEditor::open_in(probe, main.clone());
        if parsed.is_ok() || !tracking.take_not_downloaded().is_empty() {
            break;
        }
        fresh = record(tracking, locator, main, &mut found);
    }
    tracking.reset();
    found.into_values().collect()
}

/// Add what `tracking` recorded to `found` (by in-folder path); whether
/// anything new was added.
fn record(
    tracking: &TrackingVault,
    locator: &CoordinatedVault,
    main: &VaultPath,
    found: &mut BTreeMap<String, LocateItem>,
) -> bool {
    // Folders first: a glob's base is refused as a link too, and is one
    // folder to locate, not a file.
    let folders = tracking
        .take_refused_folders()
        .into_iter()
        .filter_map(|dir| locator.locate_folder(&dir));
    let refused = tracking
        .take_refused_links()
        .into_iter()
        .filter_map(|path| locator.locate_item(&path, false));
    let missing = tracking
        .take_missing_includes()
        .into_iter()
        .filter(|path| path != main)
        .filter_map(|path| locator.locate_item(&path, true));
    let mut fresh = false;
    for item in folders.chain(refused).chain(missing).collect::<Vec<_>>() {
        if !found.contains_key(&item.path) {
            found.insert(item.path.clone(), item);
            fresh = true;
        }
    }
    fresh
}

/// The message for [`MobileError::NeedsLocate`](super::MobileError::NeedsLocate).
#[must_use]
pub fn needs_locate_message(items: &[LocateItem]) -> String {
    let names: Vec<&str> = items.iter().map(|item| item.path.as_str()).collect();
    let (what, them) = match items {
        [one] if one.kind == LocateKind::Folder => ("a folder", "it"),
        [_] => ("a file", "it"),
        _ => ("files", "each one"),
    };
    format!(
        "This journal includes {what} outside the folder this device can read: {}. Locate \
         {them} to read the journal here.",
        names.join(", ")
    )
}

/// The vault a probe parses through: `inner`, except that every path at or
/// below a stand-in reads as an empty file reached through a link out of the
/// folder — admitted by the parser, read as nothing, its errors concealed.
#[derive(Debug)]
struct ProbeVault {
    inner: Arc<dyn Vault>,
    stand_ins: Vec<LocateItem>,
}

impl ProbeVault {
    fn stands_in(&self, path: &VaultPath) -> bool {
        self.stand_ins.iter().any(|item| {
            VaultPath::from_spelling(&item.path).is_ok_and(|at| match item.kind {
                LocateKind::File => *path == at,
                LocateKind::Folder => path.starts_with(&at),
            })
        })
    }

    fn outside(path: &VaultPath) -> VaultError {
        VaultError::OutsideRoot {
            path: path.to_string(),
        }
    }
}

impl Vault for ProbeVault {
    fn root(&self) -> &Path {
        self.inner.root()
    }

    fn stat(&self, path: &VaultPath) -> Result<Option<Entry>, VaultError> {
        self.inner.stat(path)
    }

    fn list_dir(&self, dir: &VaultPath, cap: Option<usize>) -> Result<Vec<Entry>, VaultError> {
        self.inner.list_dir(dir, cap)
    }

    fn canonicalize(&self, path: &VaultPath) -> Result<VaultPath, VaultError> {
        if self.stands_in(path) {
            return Err(Self::outside(path));
        }
        self.inner.canonicalize(path)
    }

    fn follow_link_out(&self, path: &VaultPath) -> Result<Option<LinkedOut>, VaultError> {
        if self.stands_in(path) {
            // Never a real place: an outside spelling's `..` or leading `/`
            // is kept as text, so no stand-in can resolve onto another.
            let name = path
                .as_str()
                .trim_start_matches('/')
                .replace("..", "%2E%2E");
            return Ok(Some(LinkedOut {
                target: PathBuf::from(STAND_IN_ROOT).join(name),
                entry: None,
            }));
        }
        self.inner.follow_link_out(path)
    }

    fn read_prefix(&self, path: &VaultPath, max_len: u64) -> Result<Vec<u8>, VaultError> {
        if self.stands_in(path) {
            return Ok(Vec::new());
        }
        self.inner.read_prefix(path, max_len)
    }

    fn read(&self, path: &VaultPath) -> Result<Vec<u8>, VaultError> {
        if self.stands_in(path) {
            return Ok(Vec::new());
        }
        self.inner.read(path)
    }

    fn read_pinned(
        &self,
        path: &VaultPath,
        cap: Option<u64>,
    ) -> Result<(Vec<u8>, Revision), VaultError> {
        if self.stands_in(path) {
            return Ok((Vec::new(), Revision::of_bytes(b"")));
        }
        self.inner.read_pinned(path, cap)
    }

    /// A probe never writes: it only parses.
    fn replace(
        &self,
        path: &VaultPath,
        _bytes: &[u8],
        _expected: &Revision,
    ) -> Result<Revision, VaultError> {
        Err(read_only(path))
    }

    fn write_atomic(&self, path: &VaultPath, _bytes: &[u8]) -> Result<Revision, VaultError> {
        Err(read_only(path))
    }

    fn create_new(&self, path: &VaultPath, _bytes: &[u8]) -> Result<Revision, VaultError> {
        Err(read_only(path))
    }

    fn create_dir_all(&self, path: &VaultPath) -> Result<(), VaultError> {
        Err(read_only(path))
    }

    fn remove_file(&self, path: &VaultPath) -> Result<(), VaultError> {
        Err(read_only(path))
    }

    fn availability(&self, path: &VaultPath) -> Availability {
        if self.stands_in(path) {
            return Availability::Local;
        }
        self.inner.availability(path)
    }

    fn request_download(&self, paths: &[VaultPath]) {
        self.inner.request_download(paths);
    }

    fn local_path(&self, path: &VaultPath) -> Option<PathBuf> {
        if self.stands_in(path) {
            return None;
        }
        self.inner.local_path(path)
    }

    fn key(&self, path: &VaultPath) -> PathBuf {
        self.inner.key(path)
    }

    fn vault_path(&self, key: &Path) -> Result<VaultPath, VaultError> {
        self.inner.vault_path(key)
    }

    fn home_dir(&self) -> Option<PathBuf> {
        self.inner.home_dir()
    }
}

fn read_only(path: &VaultPath) -> VaultError {
    VaultError::ReadOnly {
        path: path.to_string(),
    }
}
