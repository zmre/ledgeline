//! The editor's file side: Revision-checked writes of an edited report, the
//! cleanup after one, and new report files.
//!
//! # Rules
//!
//! - **A report is replaced only if it is still the file that was read**
//!   ([`Vault::replace`] with the read's [`Revision`]); a concurrent edit
//!   wins ([`StoreError::Changed`]).
//! - **User edits may write through a link out of the folder**, as
//!   Ledgeline's own edits and Track's entries do ([`Outside::WriteThrough`]);
//!   an automatic write passes [`Outside::Refuse`]. New files are never
//!   created outside the folder or through a link out of it.
//! - **Snapshot files** an edit stopped linking (a rewritten or deleted
//!   block's `<stem>.snapshots/lr-<id>.svg`) are deleted, under the snapshot
//!   writer's own rules: only `lr-*.svg` regular files in the report's own
//!   folder, never through a link; the folder goes once empty.
//! - **Args files are never deleted by an edit.** One an edit stopped using
//!   (`@x.args` words that were in the old text and aren't in the new) is
//!   reported in [`Saved::args_unused`] when Reporter can show that nothing
//!   else names it: the file is a regular file inside the folder (no link
//!   anywhere on its way), the folder's scan was complete, and no other file
//!   in the folder (reports, journals, notes, scripts…) contains its file
//!   name. The user deletes it, or not, with [`remove_unused_args`], which
//!   checks all of that again.

use std::collections::BTreeSet;

use ledgeline_core::dirscan::list_books_files;
use ledgeline_core::vault::{EntryKind, Revision, Vault, VaultError, VaultPath};
use thiserror::Error;

use super::{EditError, Edited, linked_snapshot_files};
use crate::grammar::ArgsPath;
use crate::report::Report;
use crate::root::{MAX_REPORT_BYTES, ReportRoot, WriteRefused};
use crate::snapshot::snapshots_folder;
use crate::snapshot::store::snapshot_file_id;
pub use crate::track::Outside;

/// Files larger than this are not searched for an args file's name; one
/// with a text extension then keeps the args file (it can't be shown not
/// to name it).
const MAX_SEARCHED_BYTES: u64 = 2 << 20;

/// Extensions of files that may name an args file in text.
const TEXT_EXTENSIONS: &[&str] = &[
    "md",
    "markdown",
    "txt",
    "args",
    "journal",
    "j",
    "hledger",
    "ledger",
    "timedot",
    "timeclock",
    "toml",
    "json",
    "yaml",
    "yml",
    "sh",
    "zsh",
    "bash",
    "fish",
    "nu",
    "ps1",
    "bat",
    "cmd",
    "just",
    "mk",
    "conf",
    "csv",
    "rules",
    "html",
    "py",
    "rs",
    "ts",
    "js",
];

/// Why an editor write stopped.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum StoreError {
    /// The edit itself was refused.
    #[error(transparent)]
    Edit(#[from] EditError),
    /// The report changed on disk after it was read.
    #[error("{0} changed on disk since it was opened; reload it and try again")]
    Changed(String),
    /// Reporter may not write there.
    #[error(transparent)]
    Refused(#[from] WriteRefused),
    /// A file already has that name.
    #[error("{0} already exists")]
    Exists(String),
    /// An args file can't be deleted: it is gone, not a file, or something
    /// still names it.
    #[error("{0} was kept: {1}")]
    InUse(String, String),
    /// Not a report path.
    #[error("{0}: {1}")]
    BadPath(String, &'static str),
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
    match error {
        VaultError::Changed { .. } => StoreError::Changed(path.to_string()),
        other => StoreError::Io {
            path: path.to_string(),
            message: std::io::Error::from(other.kind()).to_string(),
        },
    }
}

/// A report read for editing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Opened {
    /// Its text.
    pub text: String,
    /// The revision read (its [`Revision::token`] goes to the client).
    pub revision: Revision,
}

/// Read the report at `path` with its revision.
///
/// # Errors
/// [`StoreError::Io`] when it can't be read as UTF-8 text.
pub fn open(root: &ReportRoot, path: &VaultPath) -> Result<Opened, StoreError> {
    let (bytes, revision) = root
        .vault()
        .read_pinned(path, Some(MAX_REPORT_BYTES))
        .map_err(|e| io(path, &e))?;
    let text = String::from_utf8(bytes).map_err(|_| StoreError::Io {
        path: path.to_string(),
        message: "it is not UTF-8 text".to_string(),
    })?;
    Ok(Opened { text, revision })
}

/// What a write did.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Saved {
    /// The report's new revision.
    pub revision: Option<Revision>,
    /// The block the edit was about, in the new text.
    pub id: Option<String>,
    /// Snapshot files deleted.
    pub snapshots_removed: Vec<VaultPath>,
    /// Args files the edit stopped using that nothing else in the folder
    /// names. Never deleted here: the user may ([`remove_unused_args`]).
    pub args_unused: Vec<VaultPath>,
}

/// Write `edited` over the report at `path`, read as `opened`, then clean up
/// what the edit stopped using. The simple wrapper over the text writers:
///
/// ```ignore
/// let opened = store::open(&root, &path)?;
/// let edited = edit::rewrite_block_edit(&opened.text, id, body)?;
/// store::save(&root, &path, &opened, &edited, Outside::WriteThrough)?;
/// ```
///
/// Nothing is written when the text is unchanged.
///
/// # Errors
/// [`StoreError::Changed`] when the file changed since `opened` (nothing is
/// written); [`StoreError::Refused`] outside the folder (or through a link
/// out with [`Outside::Refuse`]); [`StoreError::Io`].
pub fn save(
    root: &ReportRoot,
    path: &VaultPath,
    opened: &Opened,
    edited: &Edited,
    outside: Outside,
) -> Result<Saved, StoreError> {
    if path.is_outside() {
        return Err(WriteRefused::Outside(path.to_string()).into());
    }
    if outside == Outside::Refuse {
        root.may_write(path)?;
    }
    let mut saved = Saved {
        id: edited.id.clone(),
        ..Saved::default()
    };
    if edited.text == opened.text {
        saved.revision = Some(opened.revision.clone());
        return Ok(saved);
    }
    let revision = root
        .vault()
        .replace(path, edited.text.as_bytes(), &opened.revision)
        .map_err(|e| io(path, &e))?;
    saved.revision = Some(revision);
    let old = Report::parse(&opened.text);
    let new = Report::parse(&edited.text);
    saved.snapshots_removed = remove_snapshot_files(root, path, &old, &new);
    let report_dir = path.parent().unwrap_or_default().to_string();
    let dropped: Vec<String> = args_used(&old, &report_dir)
        .difference(&args_used(&new, &report_dir))
        .cloned()
        .collect();
    saved.args_unused = dropped
        .iter()
        .filter_map(|args| unused_args_file(root, args).ok())
        .collect();
    Ok(saved)
}

/// Delete the args file at `args` (root-relative), the user's explicit
/// action after a save reported it unused: only an `.args` regular file
/// inside the folder, never through a link, that nothing else in the folder
/// names (checked again now, as [`save`] checks it).
///
/// # Errors
/// [`StoreError::BadPath`] for a path that isn't an args file;
/// [`StoreError::Refused`] outside the folder or through a link;
/// [`StoreError::InUse`] when it is gone, not a file, or still named (with
/// the reason); [`StoreError::Io`].
pub fn remove_unused_args(root: &ReportRoot, args: &str) -> Result<VaultPath, StoreError> {
    let normal = ArgsPath::resolve(args.trim_start_matches('/'), "")
        .map_err(|_| StoreError::BadPath(args.to_string(), "not an args file in the folder"))?;
    let file = VaultPath::new(normal.as_str())
        .map_err(|_| StoreError::BadPath(args.to_string(), "not an args file in the folder"))?;
    if file.is_outside() {
        return Err(WriteRefused::Outside(file.to_string()).into());
    }
    root.may_write(&file)?;
    let file = unused_args_file(root, file.as_str())
        .map_err(|why| StoreError::InUse(file.to_string(), why))?;
    root.vault().remove_file(&file).map_err(|e| io(&file, &e))?;
    Ok(file)
}

/// Rewrite block `id` of the report at `path` with `body`, Revision-checked:
/// [`super::rewrite_block_edit`] then [`save`].
///
/// # Errors
/// As [`save`], and [`StoreError::Edit`].
pub fn save_block(
    root: &ReportRoot,
    path: &VaultPath,
    opened: &Opened,
    id: &str,
    body: &str,
    outside: Outside,
) -> Result<Saved, StoreError> {
    let edited = super::rewrite_block_edit(&opened.text, id, body)?;
    save(root, path, opened, &edited, outside)
}

/// The args files a report's blocks use, root-relative.
#[must_use]
pub fn args_used(report: &Report, report_dir: &str) -> BTreeSet<String> {
    report
        .blocks
        .iter()
        .flat_map(|b| shlex::split(&b.body.source).unwrap_or_default())
        .filter_map(|w| {
            let raw = w.strip_prefix('@')?.to_string();
            ArgsPath::resolve(&raw, report_dir)
                .ok()
                .map(|p| p.as_str().to_string())
        })
        .collect()
}

/// The args file at `args` when nothing in the folder names it, or why it
/// must stay.
fn unused_args_file(root: &ReportRoot, args: &str) -> Result<VaultPath, String> {
    let vault = root.vault();
    let file = VaultPath::new(args).map_err(|e| e.to_string())?;
    root.may_write(&file).map_err(|e| e.to_string())?;
    match vault.stat(&file) {
        Ok(Some(entry)) if entry.kind == EntryKind::File => {}
        Ok(Some(_)) => return Err("it is not a regular file".to_string()),
        Ok(None) => return Err("it is already gone".to_string()),
        Err(e) => return Err(std::io::Error::from(e.kind()).to_string()),
    }
    let name = file.file_name().unwrap_or(args).to_string();
    let (files, truncated) = list_books_files(
        vault,
        VaultPath::root(),
        |_| true,
        crate::root::SCAN_DEPTH,
        crate::root::SCAN_FILES,
    );
    if truncated {
        return Err("the folder is too big to check that nothing else uses it".to_string());
    }
    for (id, size) in files {
        if id == file.as_str() {
            continue;
        }
        let text_like = id
            .rsplit_once('.')
            .is_some_and(|(_, ext)| TEXT_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()))
            || !id.rsplit('/').next().unwrap_or("").contains('.');
        if size > MAX_SEARCHED_BYTES {
            if text_like {
                return Err(format!("{id} is too big to check"));
            }
            continue;
        }
        let Ok(path) = VaultPath::new(&id) else {
            continue;
        };
        let Ok((bytes, _)) = vault.read_pinned(&path, Some(MAX_SEARCHED_BYTES)) else {
            if text_like {
                return Err(format!("{id} couldn't be read to check"));
            }
            continue;
        };
        if bytes
            .windows(name.len())
            .any(|window| window == name.as_bytes())
        {
            return Err(format!("{id} names it"));
        }
    }
    Ok(file)
}

/// Delete the snapshot files `old` linked and `new` doesn't.
fn remove_snapshot_files(
    root: &ReportRoot,
    path: &VaultPath,
    old: &Report,
    new: &Report,
) -> Vec<VaultPath> {
    let Some(folder) = snapshots_folder(path) else {
        return Vec::new();
    };
    let vault = root.vault();
    if !matches!(vault.stat(&folder), Ok(Some(e)) if e.kind == EntryKind::Dir)
        || root.may_write(&folder).is_err()
    {
        return Vec::new();
    }
    let keep = linked_snapshot_files(new);
    let mut removed = Vec::new();
    for id in linked_snapshot_files(old).difference(&keep) {
        let Ok(file) = folder.child(&format!("{id}.svg")) else {
            continue;
        };
        let ours = file.file_name().and_then(snapshot_file_id).is_some();
        let regular = matches!(vault.stat(&file), Ok(Some(e)) if e.kind == EntryKind::File);
        if ours && regular && root.may_write(&file).is_ok() && vault.remove_file(&file).is_ok() {
            removed.push(file);
        }
    }
    if !removed.is_empty() && vault.list_dir(&folder, Some(1)).is_ok_and(|e| e.is_empty()) {
        let _ = vault.remove_dir(&folder);
    }
    removed
}

/// Create a new report at `dir/name` (root-relative), inside the folder and
/// never through a link; when the name is taken, `name-2.md`, `name-3.md`…
/// Returns the path and revision.
///
/// # Errors
/// [`StoreError::BadPath`] for a name that isn't a plain `.md` file name,
/// [`StoreError::Refused`], [`StoreError::Exists`] after 99 tries,
/// [`StoreError::Io`].
pub fn create(
    root: &ReportRoot,
    dir: &VaultPath,
    name: &str,
    text: &str,
) -> Result<(VaultPath, Revision), StoreError> {
    if name.contains(['/', '\\']) || name.starts_with('.') || !name.ends_with(".md") {
        return Err(StoreError::BadPath(
            name.to_string(),
            "a report's file name must be a plain name ending in .md",
        ));
    }
    if dir.is_outside() {
        return Err(WriteRefused::Outside(dir.to_string()).into());
    }
    let vault = root.vault();
    if !dir.as_str().is_empty() {
        root.may_write(dir)?;
        vault.create_dir_all(dir).map_err(|e| io(dir, &e))?;
    }
    let stem = name.trim_end_matches(".md");
    for n in 1..100 {
        let candidate = if n == 1 {
            name.to_string()
        } else {
            format!("{stem}-{n}.md")
        };
        let path = dir.child(&candidate).map_err(|e| StoreError::Io {
            path: candidate.clone(),
            message: e.to_string(),
        })?;
        root.may_write(&path)?;
        match vault.create_new_shared(&path, text.as_bytes()) {
            Ok(revision) => return Ok((path, revision)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(io(&path, &e)),
        }
    }
    Err(StoreError::Exists(
        dir.child(name).map(|p| p.to_string()).unwrap_or_default(),
    ))
}

/// Duplicate the report at `path` beside it, as `<stem> copy` (titled
/// "<title> (copy)"), snapshots left out.
///
/// # Errors
/// As [`open`] and [`create`], and [`StoreError::Edit`].
pub fn duplicate(root: &ReportRoot, path: &VaultPath) -> Result<(VaultPath, Revision), StoreError> {
    let opened = open(root, path)?;
    let report = Report::parse(&opened.text);
    let stem = path
        .file_name()
        .and_then(|n| n.strip_suffix(".md"))
        .unwrap_or("report")
        .to_string();
    let title = report
        .frontmatter
        .title
        .clone()
        .filter(|t| !t.trim().is_empty())
        .unwrap_or_else(|| stem.clone());
    let text = super::create::duplicate_text(&opened.text, &format!("{title} (copy)"))?;
    create(
        root,
        &path.parent().unwrap_or_default(),
        &format!("{stem}-copy.md"),
        &text,
    )
}

/// A report renamed or moved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Moved {
    /// Where it is now.
    pub path: VaultPath,
    /// Its revision there.
    pub revision: Revision,
    /// Snapshot files it linked by its old name, now deleted (the snapshots
    /// are made again by the next refresh, `R`, or save).
    pub snapshots_removed: Vec<VaultPath>,
    /// Paths rewritten so they still name the same files (`old → new`).
    pub rewritten: Vec<String>,
    /// Paths left as written, with why (the app shows them).
    pub skipped: Vec<String>,
    /// A block's text changed with its paths: its id, and so its snapshot,
    /// is new (the old region was left out; refresh to write it again).
    pub blocks_changed: bool,
}

/// Whether `a` and `b` name one file (both stat with the same identity).
fn same_file(vault: &dyn Vault, a: &VaultPath, b: &VaultPath) -> bool {
    let stat = |p: &VaultPath| vault.stat(p).ok().flatten();
    match (stat(a), stat(b)) {
        (Some(x), Some(y)) => match (x.identity, y.identity) {
            (Some(x), Some(y)) => x == y,
            // No file identity (Windows): two names that differ only in case
            // and both exist are one file on a disk that ignores case, which
            // NTFS and APFS do by default.
            _ => a.as_str() != b.as_str() && a.as_str().to_lowercase() == b.as_str().to_lowercase(),
        },
        _ => false,
    }
}

/// A rename that changes only the case of the name on a disk that ignores
/// case: `to` can't be created beside `from`, so the new text goes to a free
/// temporary name first, then `from` (still the revision read) is removed,
/// `to` created, and the temporary file removed. If `to` can't be created
/// the report is put back under its old name (the temporary copy stays if
/// even that fails, so the text is never lost).
fn rename_case_only(
    root: &ReportRoot,
    from: &VaultPath,
    opened: &Opened,
    to: &VaultPath,
    text: &str,
) -> Result<Revision, StoreError> {
    let vault = root.vault();
    let dir = to.parent().unwrap_or_default();
    let name = to.file_name().unwrap_or_default();
    let stem = name.strip_suffix(".md").unwrap_or(name);
    let mut temp = None;
    for n in 1..=99 {
        let candidate = dir
            .child(&format!("{stem}.renaming-{n}.md"))
            .map_err(|_| StoreError::BadPath(to.to_string(), "not a report path"))?;
        root.may_write(&candidate)?;
        match vault.create_new_shared(&candidate, text.as_bytes()) {
            Ok(_) => {
                temp = Some(candidate);
                break;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(io(&candidate, &e)),
        }
    }
    let temp = temp.ok_or_else(|| StoreError::Exists(to.to_string()))?;
    let clean = |error: StoreError| {
        let _ = vault.remove_file(&temp);
        error
    };
    let (_, current) = vault
        .read_pinned(from, Some(MAX_REPORT_BYTES))
        .map_err(|e| clean(io(from, &e)))?;
    if current.token() != opened.revision.token() {
        return Err(clean(StoreError::Changed(from.to_string())));
    }
    vault.remove_file(from).map_err(|e| clean(io(from, &e)))?;
    match vault.create_new_shared(to, text.as_bytes()) {
        Ok(revision) => {
            let _ = vault.remove_file(&temp);
            Ok(revision)
        }
        Err(e) => {
            if vault
                .create_new_shared(from, opened.text.as_bytes())
                .is_ok()
            {
                let _ = vault.remove_file(&temp);
            }
            Err(io(to, &e))
        }
    }
}

/// Rename or move the report at `from` (read as `opened`) to `to`, all or
/// nothing (plan 58 B):
///
/// - `to` must be a plain `.md` name in a folder inside the root (not hidden,
///   never through a link), and free: nothing is overwritten.
/// - Every path written relative to the report (`journal:`, `@args` words,
///   template `file=`, prose links and images) is rewritten so it still
///   names the same file ([`super::relocate`]); root-based paths stay.
/// - Snapshot regions that link files named after the old report are left
///   out of the moved text, and those files are deleted once the move is done.
/// - The new file is created first; the old one is removed only if it is
///   still the revision read, else the new one is removed again. A rename
///   that changes only the name's case goes through a temporary name on a
///   disk that ignores case ([`rename_case_only`]).
/// - A report that is a symlink is refused: rename the file it points to.
///
/// # Errors
/// [`StoreError::BadPath`], [`StoreError::Exists`], [`StoreError::Changed`],
/// [`StoreError::Refused`], [`StoreError::Io`],
/// [`StoreError::Edit`].
pub fn rename(
    root: &ReportRoot,
    from: &VaultPath,
    opened: &Opened,
    to: &VaultPath,
) -> Result<Moved, StoreError> {
    let name = to.file_name().unwrap_or_default();
    if name.starts_with('.') || !name.ends_with(".md") || name == ".md" {
        return Err(StoreError::BadPath(
            to.to_string(),
            "a report's file name must be a plain name ending in .md",
        ));
    }
    if to.is_outside() || from.is_outside() {
        return Err(WriteRefused::Outside(to.to_string()).into());
    }
    if to
        .as_str()
        .split('/')
        .any(|part| part.starts_with('.') || part.is_empty())
    {
        return Err(StoreError::BadPath(
            to.to_string(),
            "a report can't go into a hidden folder",
        ));
    }
    if to == from {
        return Err(StoreError::BadPath(
            to.to_string(),
            "that is the report's own name",
        ));
    }
    root.may_write(from)?;
    root.may_write(to)?;
    let vault = root.vault();
    // Moving a link would leave its target as it was and the report a copy.
    if matches!(vault.stat(from), Ok(Some(entry)) if entry.kind == EntryKind::Symlink) {
        return Err(StoreError::BadPath(
            from.to_string(),
            "this report is a link; rename the file it points to instead",
        ));
    }
    let from_dir = from.parent().unwrap_or_default();
    let to_dir = to.parent().unwrap_or_default();
    let report = Report::parse(&opened.text);
    let linked = linked_snapshot_files(&report);
    let text = if linked.is_empty() {
        opened.text.clone()
    } else {
        crate::report::strip_snapshots(&opened.text).into_owned()
    };
    let relocated = super::relocate::relocate(&text, &from_dir, &to_dir)?;
    let text = relocated.text;
    // Still the file that was read?
    let (_, current) = vault
        .read_pinned(from, Some(MAX_REPORT_BYTES))
        .map_err(|e| io(from, &e))?;
    if current.token() != opened.revision.token() {
        return Err(StoreError::Changed(from.to_string()));
    }
    if !to_dir.as_str().is_empty() {
        root.may_write(&to_dir)?;
        vault.create_dir_all(&to_dir).map_err(|e| io(&to_dir, &e))?;
    }
    let revision = match vault.create_new_shared(to, text.as_bytes()) {
        Ok(revision) => {
            let undo = |error: StoreError| {
                let _ = vault.remove_file(to);
                error
            };
            let (_, current) = vault
                .read_pinned(from, Some(MAX_REPORT_BYTES))
                .map_err(|e| undo(io(from, &e)))?;
            if current.token() != opened.revision.token() {
                return Err(undo(StoreError::Changed(from.to_string())));
            }
            vault.remove_file(from).map_err(|e| undo(io(from, &e)))?;
            revision
        }
        // `report.md` → `Report.md` on a case-insensitive disk: `to` is the
        // report itself.
        Err(e)
            if e.kind() == std::io::ErrorKind::AlreadyExists
                && from.as_str().to_lowercase() == to.as_str().to_lowercase()
                && same_file(vault, from, to) =>
        {
            rename_case_only(root, from, opened, to, &text)?
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            return Err(StoreError::Exists(to.to_string()));
        }
        Err(e) => return Err(io(to, &e)),
    };
    let snapshots_removed = if linked.is_empty() {
        Vec::new()
    } else {
        remove_snapshot_files(root, from, &report, &Report::parse(""))
    };
    Ok(Moved {
        path: to.clone(),
        revision,
        snapshots_removed,
        rewritten: relocated.rewritten,
        skipped: relocated.skipped,
        blocks_changed: relocated.blocks_changed,
    })
}
