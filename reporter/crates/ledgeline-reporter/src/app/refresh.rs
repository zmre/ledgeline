//! Refresh without a watcher: the iOS app gets no change events, so on
//! foreground, on pull-to-refresh and after its own writes it asks
//! [`refresh`] to look for itself. What it finds goes through
//! [`OpenFolder::apply_changes`], where the desktop watcher's bursts go, so
//! MBR, the pre-flights and `GET /api/events` all behave as on the desktop.
//!
//! **How changes are found.** Two [`FolderStamp`]s compared (one listing per
//! folder, no file read), then the contents of the journals read so far: an
//! edit that kept a file's size and time is still seen, and so is one in a
//! file outside the folder.
//!
//! **Not downloaded.** A report or journal listed but not on the device is
//! never applied (reading it would fail): its download is requested, the
//! refresh says [`RefreshKind::Pending`], and its arrival is a change the
//! next refresh applies. Until then only the blocks that read it say so.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use ledgeline_core::vault::{FolderDiff, FolderStamp, MAX_STAMPED_FILES, Vault, VaultPath};

use super::APP;
use super::folder::{IGNORED_DIRS, MBR_DIR, OpenFolder};
use super::vault::is_markdown;

/// The books' settings file.
const SETTINGS_FILE: &str = "ledgeline.toml";

/// The folder's state between refreshes.
pub(crate) struct RefreshState {
    /// The folder at the last look.
    stamp: Mutex<FolderStamp>,
    /// The needed files not downloaded at the last look.
    pending: Mutex<Vec<VaultPath>>,
    /// Refreshes run one at a time, or two would apply the same change.
    running: tokio::sync::Mutex<()>,
}

/// What a refresh did, in the terms the app acts on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefreshKind {
    /// Nothing changed.
    Unchanged,
    /// Something changed and was applied: the SPA has had its `changed`
    /// event, and an open report redraws the blocks that moved.
    Reloaded,
    /// A file the reports need is listed but not on the device: its download
    /// was requested. Refresh again shortly.
    Pending,
    /// The folder couldn't be looked at ([`Refreshed::problem`]).
    Failed,
}

/// The result of a refresh.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refreshed {
    pub kind: RefreshKind,
    /// The changed files applied, relative to the folder.
    pub changed: Vec<String>,
    /// The needed files not on the device (their download requested),
    /// relative to the folder.
    pub not_downloaded: Vec<String>,
    /// Why nothing was looked at, for [`RefreshKind::Failed`].
    pub problem: Option<String>,
}

impl RefreshState {
    /// Start from `stamp`, taken just before `folder` opened, so a change
    /// made meanwhile is found by the first refresh. Asks for what it needs.
    pub(crate) fn new(folder: &OpenFolder, stamp: FolderStamp) -> Self {
        let needed = needed(folder, stamp.not_downloaded());
        request(folder, &needed);
        Self {
            stamp: Mutex::new(stamp),
            pending: Mutex::new(needed),
            running: tokio::sync::Mutex::new(()),
        }
    }

    /// The needed files not downloaded at the last look.
    pub(crate) fn pending(&self) -> Vec<String> {
        names(&self.pending.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// Look at the folder: the absolute paths that moved, and the needed
    /// files still to be downloaded. Blocks.
    fn look(&self, folder: &OpenFolder) -> (Vec<PathBuf>, Vec<VaultPath>) {
        let now = stamp(folder.report_root().vault());
        let diff = {
            let mut last = self.stamp.lock().unwrap_or_else(PoisonError::into_inner);
            let diff = last.diff(&now);
            *last = now;
            diff
        };
        let needed = needed(folder, diff.not_downloaded.iter());
        request(folder, &needed);
        *self.pending.lock().unwrap_or_else(PoisonError::into_inner) = needed.clone();
        (moved(folder, &diff), needed)
    }
}

/// The folder as it is now.
pub(crate) fn stamp(vault: &dyn Vault) -> FolderStamp {
    let stamp = FolderStamp::take(vault, MBR_DIR, IGNORED_DIRS);
    if stamp.truncated() {
        eprintln!(
            "{}: refresh: more than {MAX_STAMPED_FILES} files in the folder; the rest are not \
             followed",
            APP.log_prefix
        );
    }
    stamp
}

/// Of the files not downloaded, those that keep the folder from opening:
/// MBR's settings and templates, read before anything else.
pub(crate) fn blocking(stamp: &FolderStamp) -> Vec<VaultPath> {
    stamp
        .not_downloaded()
        .filter(|path| in_mbr(path))
        .cloned()
        .collect()
}

/// Find what changed in `folder` since the last look and apply it. Must run
/// inside the tokio runtime.
pub(crate) async fn refresh(folder: &Arc<OpenFolder>, state: &Arc<RefreshState>) -> Refreshed {
    let _running = state.running.lock().await;
    let looked = {
        let folder = Arc::clone(folder);
        let state = Arc::clone(state);
        tokio::task::spawn_blocking(move || state.look(&folder)).await
    };
    let (changed, needed) = match looked {
        Ok(looked) => looked,
        Err(error) => {
            return Refreshed {
                kind: RefreshKind::Failed,
                changed: Vec::new(),
                not_downloaded: Vec::new(),
                problem: Some(format!("the refresh failed: {error}")),
            };
        }
    };
    if !changed.is_empty() {
        folder.apply_changes(&changed).await;
    }
    Refreshed {
        kind: if !needed.is_empty() {
            RefreshKind::Pending
        } else if changed.is_empty() {
            RefreshKind::Unchanged
        } else {
            RefreshKind::Reloaded
        },
        changed: changed.iter().map(|path| folder.shown(path)).collect(),
        not_downloaded: names(&needed),
        problem: None,
    }
}

/// The absolute paths `diff` says to apply, and those of the journals read
/// so far whose contents changed.
fn moved(folder: &OpenFolder, diff: &FolderDiff) -> Vec<PathBuf> {
    let vault = folder.report_root().vault();
    let settings = diff
        .settings
        .iter()
        .filter(|path| !diff.not_downloaded.contains(path));
    let mut moved: Vec<PathBuf> = diff
        .changed
        .iter()
        .chain(settings)
        .chain(&folder.rewritten_sources())
        .map(|path| vault.key(path))
        .collect();
    moved.sort();
    moved.dedup();
    moved
}

/// Of the files `not_downloaded`, those the reports read: notes, journals,
/// the files they include, CSV data with a rules file and the rules files
/// (either of which a journal not read yet may include), `ledgeline.toml` and
/// MBR's `.mbr/`. The rest (a picture, a PDF) the system downloads when it is
/// opened.
fn needed<'a>(
    folder: &OpenFolder,
    not_downloaded: impl Iterator<Item = &'a VaultPath>,
) -> Vec<VaultPath> {
    let sources = folder.sources();
    let vault = folder.report_root().vault();
    not_downloaded
        .filter(|path| {
            is_markdown(path.as_str())
                || path
                    .file_name()
                    .is_some_and(reporter_core::root::is_journal_name)
                || is_convertible(vault, path)
                || path.as_str() == SETTINGS_FILE
                || in_mbr(path)
                || sources.contains(path)
        })
        .cloned()
        .collect()
}

/// Whether hledger could make transactions of `path`: a rules file, or a file
/// with one beside it (`x.csv.rules`).
fn is_convertible(vault: &dyn Vault, path: &VaultPath) -> bool {
    let is_rules = |path: &VaultPath| {
        Path::new(path.as_str())
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("rules"))
    };
    is_rules(path)
        || VaultPath::from_spelling(&format!("{path}.rules"))
            .is_ok_and(|rules| matches!(vault.stat(&rules), Ok(Some(_))))
}

fn in_mbr(path: &VaultPath) -> bool {
    path.as_str()
        .strip_prefix(MBR_DIR)
        .is_some_and(|rest| rest.starts_with('/'))
}

fn request(folder: &OpenFolder, paths: &[VaultPath]) {
    if !paths.is_empty() {
        folder.report_root().vault().request_download(paths);
    }
}

fn names(paths: &[VaultPath]) -> Vec<String> {
    paths.iter().map(ToString::to_string).collect()
}
