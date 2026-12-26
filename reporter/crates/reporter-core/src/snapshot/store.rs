//! Writing snapshots through the vault: the report itself
//! (Revision-conditional), `files` mode's SVG files, the cleanup that
//! follows every update, and orphan folders.
//!
//! # Rules
//!
//! - **Every write and delete goes through [`ReportRoot`]'s vault** and is
//!   asked of [`ReportRoot::may_write`] first: nothing outside the folder,
//!   nothing through a link out of it. A symlink where a snapshot file or
//!   folder would be is refused, never followed.
//! - **The report is replaced only if it is still the file that was read**
//!   ([`Vault::replace`] with the read's [`Revision`]); a concurrent edit
//!   wins and the caller is told to run again ([`StoreError::Changed`]).
//! - **A file is written only when its bytes change.**
//! - **Cleanup on every update**: in the report's own `<stem>.snapshots/`,
//!   each regular file named `lr-<id>.svg` that the new text doesn't link is
//!   deleted; nothing else there is touched; the folder is removed once
//!   empty.
//! - **Orphans** ([`orphan_folders`]): a `<stem>.snapshots/` holding
//!   snapshot files with no `<stem>.md` beside it. A renamed report may only
//!   have moved, so they are listed and removed only on request
//!   ([`prune_folder`]: the same `lr-*.svg`-only deletion).

use std::collections::BTreeSet;

use ledgeline_core::dirscan::list_books_files;
use ledgeline_core::vault::{EntryKind, Revision, Vault, VaultError, VaultPath};
use thiserror::Error;

use super::{Embedded, FOLDER_SUFFIX, MAX_SVG_BYTES};
use crate::report::{Report, SnapshotImages};
use crate::root::{ReportRoot, SCAN_DEPTH, SCAN_FILES, WriteRefused};

/// What an update did (or, dry, would do).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Changes {
    /// The report's text was (would be) replaced.
    pub report: bool,
    /// SVG files written.
    pub written: Vec<VaultPath>,
    /// SVG files deleted.
    pub removed: Vec<VaultPath>,
    /// The snapshots folder, removed once empty.
    pub folder_removed: Option<VaultPath>,
}

impl Changes {
    /// Nothing changed.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        !self.report
            && self.written.is_empty()
            && self.removed.is_empty()
            && self.folder_removed.is_none()
    }
}

/// Why an update stopped.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum StoreError {
    /// The report changed on disk after it was read.
    #[error("{0} changed on disk while its snapshots were made; it was not written, try again")]
    Changed(String),
    /// [`ReportRoot::may_write`] refused.
    #[error(transparent)]
    Refused(#[from] WriteRefused),
    /// Something is in the way (a link or a file where a folder goes).
    #[error("{path}: {why}; snapshots are not written through it")]
    InTheWay {
        /// Root-relative.
        path: String,
        /// What is there.
        why: &'static str,
    },
    /// The vault failed.
    #[error("{path}: {message}")]
    Io {
        /// Root-relative.
        path: String,
        /// Why.
        message: String,
    },
}

fn io(path: &VaultPath, error: &VaultError) -> StoreError {
    StoreError::Io {
        path: path.to_string(),
        message: std::io::Error::from(error.kind()).to_string(),
    }
}

/// The image mode for a report: frontmatter `snapshot-images:`, else
/// `ledgeline.toml [reporter] snapshot-images`, else `fallback` (the app's
/// global UI preference, `reporter.snapshot-images`; the CLI has none),
/// else `inline`.
#[must_use]
pub fn resolve_images(
    report: &Report,
    root: &ReportRoot,
    fallback: Option<SnapshotImages>,
) -> SnapshotImages {
    report
        .frontmatter
        .snapshot_images
        .or_else(|| root.snapshot_images_setting())
        .or(fallback)
        .unwrap_or(SnapshotImages::Inline)
}

/// The report's file name without its extension (`health` for
/// `reports/health.md`).
#[must_use]
pub fn report_stem(report: &VaultPath) -> Option<String> {
    let name = report.file_name()?;
    let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
    (!stem.is_empty()).then(|| stem.to_string())
}

/// The report's `<stem>.snapshots/` folder, beside it.
#[must_use]
pub fn snapshots_folder(report: &VaultPath) -> Option<VaultPath> {
    let stem = report_stem(report)?;
    report
        .parent()
        .unwrap_or_default()
        .child(&format!("{stem}{FOLDER_SUFFIX}"))
        .ok()
}

/// Whether `name` is a snapshot file Reporter owns: `lr-<id>.svg`, the id
/// in block-id characters. Its id, if so.
#[must_use]
pub fn snapshot_file_id(name: &str) -> Option<&str> {
    let id = name.strip_suffix(".svg")?;
    let rest = id.strip_prefix("lr-")?;
    (!rest.is_empty()
        && rest
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'))
    .then_some(id)
}

/// Write `embedded` for the report at `path`, read at `revision`: SVG files
/// first (only those whose bytes change), then the report (only if it
/// changed, and only if it is still `revision`), then the cleanup. `dry`
/// does nothing and says what would change.
///
/// `changes` is given each change as it is made, so it is right after an error
/// too: the images are written before the report, and the cleanup comes last.
///
/// # Errors
/// [`StoreError::Changed`] when the report changed on disk (nothing after
/// that step is done); [`StoreError::Refused`] / [`StoreError::InTheWay`]
/// for a path Reporter may not write; [`StoreError::Io`].
pub fn write(
    root: &ReportRoot,
    path: &VaultPath,
    revision: &Revision,
    embedded: &Embedded,
    dry: bool,
    changes: &mut Changes,
) -> Result<(), StoreError> {
    let vault = root.vault();
    root.may_write(path)?;
    let folder = snapshots_folder(path);
    if !embedded.files.is_empty() {
        let folder = folder.as_ref().ok_or_else(|| StoreError::InTheWay {
            path: path.to_string(),
            why: "the report has no file name to name a folder after",
        })?;
        root.may_write(folder)?;
        let present = folder_state(vault, folder)?;
        let mut created = present;
        for (id, svg) in &embedded.files {
            let file = folder
                .child(&format!("{id}.svg"))
                .map_err(|e| StoreError::Io {
                    path: folder.to_string(),
                    message: e.to_string(),
                })?;
            root.may_write(&file)?;
            let existing = match same_bytes(vault, &file, svg.as_bytes())? {
                Some(true) => continue,
                Some(false) => true,
                None => false,
            };
            if !dry {
                if !created {
                    vault.create_dir_all(folder).map_err(|e| io(folder, &e))?;
                    created = true;
                }
                // A new file gets ordinary permissions (it is the user's to
                // commit and share); a replaced one keeps its own.
                let written = if existing {
                    vault.write_atomic(&file, svg.as_bytes())
                } else {
                    vault.create_new_shared(&file, svg.as_bytes())
                };
                written.map_err(|e| io(&file, &e))?;
            }
            changes.written.push(file);
        }
    }
    if embedded.changed {
        if !dry {
            vault
                .replace(path, embedded.text.as_bytes(), revision)
                .map_err(|e| match e {
                    VaultError::Changed { .. } => StoreError::Changed(path.to_string()),
                    other => io(path, &other),
                })?;
        }
        changes.report = true;
    }
    if let Some(folder) = folder {
        clean(root, &folder, &embedded.referenced, dry, changes)?;
    }
    Ok(())
}

/// Delete every orphan snapshot file (`lr-*.svg`) in `folder` and the
/// folder once empty. Only for a folder [`orphan_folders`] listed. `changes`
/// is as for [`write`].
///
/// # Errors
/// As [`write`]'s cleanup.
pub fn prune_folder(
    root: &ReportRoot,
    folder: &VaultPath,
    dry: bool,
    changes: &mut Changes,
) -> Result<(), StoreError> {
    if !folder
        .file_name()
        .is_some_and(|name| name.ends_with(FOLDER_SUFFIX))
    {
        return Err(StoreError::InTheWay {
            path: folder.to_string(),
            why: "not a snapshots folder",
        });
    }
    clean(root, folder, &BTreeSet::new(), dry, changes)
}

/// `<stem>.snapshots/` folders holding snapshot files with no `<stem>.md`
/// beside them, sorted; and whether the scan's budget cut it short. Links
/// are never followed (the same walk as report discovery).
#[must_use]
pub fn orphan_folders(root: &ReportRoot) -> (Vec<VaultPath>, bool) {
    let (files, truncated) = list_books_files(
        root.vault(),
        VaultPath::root(),
        |name| snapshot_file_id(name).is_some(),
        SCAN_DEPTH,
        SCAN_FILES,
    );
    let folders: BTreeSet<VaultPath> = files
        .iter()
        .filter_map(|(id, _)| VaultPath::new(id).ok()?.parent())
        .collect();
    let orphans = folders
        .into_iter()
        .filter(|folder| {
            let Some(stem) = folder
                .file_name()
                .and_then(|n| n.strip_suffix(FOLDER_SUFFIX))
                .filter(|s| !s.is_empty())
            else {
                return false;
            };
            let report = folder
                .parent()
                .unwrap_or_default()
                .child(&format!("{stem}.md"));
            !report.is_ok_and(|report| root.vault().is_file(&report))
        })
        .collect();
    (orphans, truncated)
}

/// Whether the folder exists (as a real folder). A link or a file there is
/// in the way.
fn folder_state(vault: &dyn Vault, folder: &VaultPath) -> Result<bool, StoreError> {
    match vault.stat(folder).map_err(|e| io(folder, &e))? {
        None => Ok(false),
        Some(entry) if entry.kind == EntryKind::Dir => Ok(true),
        Some(entry) => Err(StoreError::InTheWay {
            path: folder.to_string(),
            why: if entry.kind == EntryKind::Symlink {
                "a link is where the snapshots folder goes"
            } else {
                "a file is where the snapshots folder goes"
            },
        }),
    }
}

/// Whether `file` already holds `bytes` (`None`: there is no file). A link
/// or anything but a regular file there is in the way.
fn same_bytes(
    vault: &dyn Vault,
    file: &VaultPath,
    bytes: &[u8],
) -> Result<Option<bool>, StoreError> {
    match vault.stat(file).map_err(|e| io(file, &e))? {
        None => Ok(None),
        Some(entry) if entry.kind == EntryKind::File => {
            let cap = u64::try_from(MAX_SVG_BYTES * 2).unwrap_or(u64::MAX);
            match vault.read_pinned(file, Some(cap)) {
                Ok((old, _)) => Ok(Some(old == bytes)),
                Err(e) if e.kind() == std::io::ErrorKind::FileTooLarge => Ok(Some(false)),
                Err(e) => Err(io(file, &e)),
            }
        }
        Some(_) => Err(StoreError::InTheWay {
            path: file.to_string(),
            why: "something other than a file is where the snapshot goes",
        }),
    }
}

/// The cleanup: unlinked `lr-*.svg` regular files out, then the folder if
/// that left it empty.
fn clean(
    root: &ReportRoot,
    folder: &VaultPath,
    keep: &BTreeSet<String>,
    dry: bool,
    changes: &mut Changes,
) -> Result<(), StoreError> {
    let vault = root.vault();
    // A link (or a file) named like the folder is not ours to clean.
    match vault.stat(folder).map_err(|e| io(folder, &e))? {
        Some(entry) if entry.kind == EntryKind::Dir => {}
        _ => return Ok(()),
    }
    root.may_write(folder)?;
    let entries = vault
        .list_dir(folder, Some(10_000))
        .map_err(|e| io(folder, &e))?;
    let mut left = 0usize;
    for entry in &entries {
        let ours = entry.kind == EntryKind::File
            && snapshot_file_id(entry.name()).is_some_and(|id| !keep.contains(id));
        if !ours {
            left += 1;
            continue;
        }
        root.may_write(&entry.path)?;
        if !dry {
            vault
                .remove_file(&entry.path)
                .map_err(|e| io(&entry.path, &e))?;
        }
        changes.removed.push(entry.path.clone());
    }
    changes.removed.sort();
    // Written files are in the folder too (a dry run hasn't made them).
    if left == 0 && changes.written.is_empty() {
        if !dry {
            // A vault that can't remove folders leaves an empty one.
            if vault.remove_dir(folder).is_err() {
                return Ok(());
            }
        }
        changes.folder_removed = Some(folder.clone());
    }
    Ok(())
}
