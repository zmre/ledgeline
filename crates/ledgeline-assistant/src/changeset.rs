//! Approving a proposal, and undoing it.
//!
//! # Approve
//!
//! Under the editor's lock: the books must be exactly as they were when the
//! proposal was staged (else it is staged again and the user reviews it
//! again); the same edits are applied to the real editor; every changed file
//! must come out byte for byte as staged; then the normal conditional save.
//!
//! # Undo
//!
//! Every applied changeset keeps, per file, the bytes before and a revision
//! of the bytes after, in the app's config folder (never the books folder), or
//! for protected books inside the protected file ([`BookDirs`]).
//! The last [`KEEP`] are kept, across restarts, and fewer in a protected file
//! that is nearly full. Undo restores a file only if
//! it still holds exactly what the changeset wrote; if anything changed it
//! since, undo stops and says which files, rather than clobbering newer work.
//! There is no git.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use ledgeline_core::vault::{Revision, VaultPath};
use ledgeline_shell::locked_books::BookDirs;
use serde::{Deserialize, Serialize};

use super::files::FileProposal;
use super::proposal::{self, EditInput, ProposalInput, StageError, Staged};
use crate::Host;
use crate::error::AppError;

/// Changesets kept for undo.
pub(crate) const KEEP: usize = 50;

/// The folder they are kept in.
pub const DIR: &str = "ai-changesets";

/// One file a changeset wrote.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct FileRecord {
    /// The file's place in the books' vault.
    pub(crate) path: String,
    /// For display: relative to the books folder.
    pub(crate) id: String,
    pub(crate) before: String,
    /// The content token of the bytes the changeset wrote.
    pub(crate) after: String,
    /// The changeset created the file (a host proposal's new report): undo
    /// removes it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) created: bool,
}

/// An applied changeset, as kept on disk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Record {
    pub(crate) id: String,
    pub(crate) title: String,
    /// RFC 3339.
    pub(crate) applied_at: String,
    /// The books it applies to (the main journal's key).
    pub(crate) ledger: String,
    pub(crate) files: Vec<FileRecord>,
    #[serde(default)]
    pub(crate) undone: bool,
}

fn content_token(bytes: &[u8]) -> String {
    Revision::of_bytes(bytes).fingerprint.token()
}

fn store_dir(dirs: &BookDirs) -> Result<PathBuf, AppError> {
    dirs.state_file(DIR).ok_or_else(|| {
        AppError::Unavailable("there is no folder to keep undo history in".to_string())
    })
}

/// The open books' key (the main journal's): what changesets and saved
/// reports are tagged with.
pub(crate) fn ledger_key(state: &Host) -> Result<String, AppError> {
    let location = state
        .snapshot()
        .storage()
        .ok_or_else(|| AppError::Conflict("no books are open".to_string()))?;
    let key = state.book_dirs().key_of(&location.key(location.main()));
    Ok(key.to_string_lossy().into_owned())
}

/// Drop the oldest records in `dir`, `but` one, while `bytes` more would leave
/// protected books nearly full.
///
/// # Errors
/// Even with none, there wouldn't be room left to save the journal.
fn make_room(dirs: &BookDirs, dir: &Path, bytes: u64, but: &str) -> Result<(), AppError> {
    let mut names = record_names(dir);
    names.sort();
    for name in names {
        if !dirs.would_be_low(bytes) {
            return Ok(());
        }
        if name != but {
            let _ = std::fs::remove_file(dir.join(name));
        }
    }
    if dirs.could_still_save(bytes) {
        return Ok(());
    }
    Err(AppError::Conflict(
        "this protected file is nearly full".to_string(),
    ))
}

/// Write `record` (owner-only) and drop all but the newest [`KEEP`].
fn save_record(dirs: &BookDirs, record: &Record) -> Result<(), AppError> {
    let dir = &store_dir(dirs)?;
    std::fs::create_dir_all(dir)
        .map_err(|_| AppError::Internal("the undo history could not be saved".to_string()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    }
    let bytes = serde_json::to_vec(record)
        .map_err(|_| AppError::Internal("the undo record could not be written".to_string()))?;
    let name = format!("{}.json", record.id);
    let size = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
    make_room(dirs, dir, size, &name)?;
    let path = dir.join(name);
    ledgeline_core::edit::atomic_write(&path, &bytes)
        .map_err(|_| AppError::Internal("the undo history could not be saved".to_string()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    let mut names = record_names(dir);
    names.sort();
    let excess = names.len().saturating_sub(KEEP);
    for name in names.into_iter().take(excess) {
        let _ = std::fs::remove_file(dir.join(name));
    }
    Ok(())
}

fn record_names(dir: &Path) -> Vec<String> {
    std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .filter_map(|entry| entry.file_name().into_string().ok())
                .filter(|name| name.ends_with(".json") && valid_id(name.trim_end_matches(".json")))
                .collect()
        })
        .unwrap_or_default()
}

/// Ids are `YYYYMMDDTHHMMSS-<8 hex>`: sortable, and never a path.
fn valid_id(id: &str) -> bool {
    id.len() == 24 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

fn new_id() -> String {
    let mut bytes = [0u8; 4];
    let _ = getrandom::fill(&mut bytes);
    format!(
        "{}-{}",
        chrono::Local::now().format("%Y%m%dT%H%M%S"),
        bytes.iter().map(|b| format!("{b:02x}")).collect::<String>()
    )
}

/// The changesets kept for the open books, newest first.
pub(crate) fn history(state: &Host) -> Result<Vec<Record>, AppError> {
    let Ok(dir) = store_dir(&state.book_dirs()) else {
        return Ok(Vec::new());
    };
    let ledger = ledger_key(state)?;
    let mut names = record_names(&dir);
    names.sort();
    Ok(names
        .into_iter()
        .rev()
        .filter_map(|name| std::fs::read(dir.join(name)).ok())
        .filter_map(|bytes| serde_json::from_slice::<Record>(&bytes).ok())
        .filter(|record| record.ledger == ledger)
        .collect())
}

/// What an approval did.
pub(crate) enum Approved {
    /// Written; the changeset, and why it couldn't be kept for undo when it
    /// couldn't (the write stands either way).
    Applied(Record, Option<String>),
    /// The books changed since staging; here is the proposal staged again
    /// (with its host part, for a file proposal).
    Restaged(Staged, Option<Arc<FileProposal>>),
}

/// Apply `staged` (the edits it selected from `input`) to the books.
/// Blocking.
pub(crate) fn approve(
    state: &Host,
    input: &ProposalInput,
    staged: &Staged,
) -> Result<Approved, AppError> {
    if !staged.approvable() {
        return Err(AppError::Conflict(
            "a check failed, so this proposal can't be approved; send it back or discard it"
                .to_string(),
        ));
    }
    let edits: Vec<&EditInput> = staged.selection.iter().map(|&i| &input.edits[i]).collect();
    let ledger = ledger_key(state)?;
    let dirs = state.book_dirs();
    // Before anything is written: there is a place for the undo record.
    store_dir(&dirs)?;
    let mut guard = state.lock_editor()?;
    let editor = crate::host::bound(&**state, &mut guard)?;
    if proposal::base_token(editor) != staged.base {
        drop(guard);
        let again = proposal::stage(state, input, Some(&staged.selection)).map_err(|error| {
            match error {
                StageError::Edits(message) => AppError::Conflict(format!(
                    "the books changed since this was checked, and it no longer applies: {message}"
                )),
                StageError::Unavailable(message) => AppError::Unavailable(message),
            }
        })?;
        return Ok(Approved::Restaged(again, None));
    }
    let keep_sorted = state.auto_sort_journal();
    if let Err(message) = proposal::apply_and_sort(editor, &edits, keep_sorted) {
        state.resync_from_disk(&mut guard)?;
        return Err(AppError::Conflict(message));
    }
    // Belt and braces: the real edit must be exactly what was reviewed.
    let editor = crate::host::bound(&**state, &mut guard)?;
    let mut dirty: Vec<String> = editor
        .dirty_sources()
        .iter()
        .map(|p| p.as_str().to_string())
        .collect();
    let mut reviewed: Vec<String> = staged
        .files
        .iter()
        .map(|f| f.path.as_str().to_string())
        .collect();
    dirty.sort();
    reviewed.sort();
    let identical = dirty == reviewed
        && staged
            .files
            .iter()
            .all(|file| editor.file_text(&file.path).as_deref() == Some(file.after.as_str()));
    if !identical {
        state.resync_from_disk(&mut guard)?;
        return Err(AppError::Internal(
            "the change came out differently from what was reviewed; nothing was saved".to_string(),
        ));
    }
    state.save_and_publish(&mut guard)?;
    drop(guard);
    let record = Record {
        id: new_id(),
        title: input.title.chars().take(200).collect(),
        applied_at: chrono::Local::now().to_rfc3339(),
        ledger,
        files: staged
            .files
            .iter()
            .map(|file| FileRecord {
                path: file.path.as_str().to_string(),
                id: file.id.clone(),
                before: file.before.clone(),
                after: content_token(file.after.as_bytes()),
                created: false,
            })
            .collect(),
        undone: false,
    };
    // The change is written. If the history can't be saved, say so, but the
    // write stands (an `Err` here would leave the proposal open, inviting a
    // second approval of a change already made); the user can still edit it
    // back by hand.
    let unkept = save_record(&dirs, &record)
        .err()
        .map(|error| format!("The change was written, but it can't be undone from here: {error}"));
    Ok(Approved::Applied(record, unkept))
}

/// Apply a host proposal's files: each must still be exactly
/// what was staged (a new one still absent), else the host stages it again
/// for the user to review. All or none. Blocking.
pub(crate) fn approve_files(
    state: &Host,
    input: &ProposalInput,
    staged: &Staged,
    files: &FileProposal,
) -> Result<Approved, AppError> {
    if !staged.approvable() {
        return Err(AppError::Conflict(
            "a check failed, so this proposal can't be approved; send it back or discard it"
                .to_string(),
        ));
    }
    let ledger = ledger_key(state)?;
    let dirs = state.book_dirs();
    // Before anything is written: there is a place for the undo record.
    store_dir(&dirs)?;
    let location = state
        .snapshot()
        .storage()
        .ok_or_else(|| AppError::Conflict("no books are open".to_string()))?;
    let vault = location.vault().clone();
    // The editor's lock keeps every other write to the books out meanwhile.
    let mut guard = state.lock_editor()?;
    let still = staged.files.iter().zip(&files.bases).all(|(file, base)| {
        match (base, vault.read_pinned(&file.path, Some(64 * 1024 * 1024))) {
            (Some(base), Ok((_, now))) => base.matches(&now),
            (None, Err(error)) => error.is_not_found(),
            _ => false,
        }
    });
    if !still {
        drop(guard);
        let (_, again, host_part) = super::files::stage(
            &**state,
            &files.stager,
            Some(&staged.selection),
        )
        .map_err(|message| {
            AppError::Conflict(format!(
                "the files changed since this was checked, and it no longer applies: {message}"
            ))
        })?;
        return Ok(Approved::Restaged(again, Some(Arc::new(host_part))));
    }
    let mut written: Vec<(&VaultPath, Option<&str>, ledgeline_core::vault::Revision)> = Vec::new();
    for (file, base) in staged.files.iter().zip(&files.bases) {
        let result = match base {
            Some(base) => vault.replace(&file.path, file.after.as_bytes(), base),
            None => file
                .path
                .parent()
                .filter(|parent| !parent.as_str().is_empty())
                .map_or(Ok(()), |parent| vault.create_dir_all(&parent))
                .and_then(|()| vault.create_new_shared(&file.path, file.after.as_bytes())),
        };
        match result {
            Ok(now) => written.push((&file.path, base.as_ref().map(|_| file.before.as_str()), now)),
            Err(error) => {
                // Put back what was already written, newest first.
                for (path, before, now) in written.into_iter().rev() {
                    let _ = match before {
                        Some(before) => vault.replace(path, before.as_bytes(), &now).map(|_| ()),
                        None => vault.remove_file(path),
                    };
                }
                state.resync_from_disk(&mut guard)?;
                return Err(AppError::Conflict(format!(
                    "{} could not be written ({}), so nothing was changed",
                    file.id,
                    std::io::Error::from(error.kind())
                )));
            }
        }
    }
    // The books' editor reads what was written (tracker entries).
    state.resync_from_disk(&mut guard)?;
    drop(guard);
    let record = Record {
        id: new_id(),
        title: input.title.chars().take(200).collect(),
        applied_at: chrono::Local::now().to_rfc3339(),
        ledger,
        files: staged
            .files
            .iter()
            .zip(&files.bases)
            .map(|(file, base)| FileRecord {
                path: file.path.as_str().to_string(),
                id: file.id.clone(),
                before: file.before.clone(),
                after: content_token(file.after.as_bytes()),
                created: base.is_none(),
            })
            .collect(),
        undone: false,
    };
    let unkept = save_record(&dirs, &record)
        .err()
        .map(|error| format!("The change was written, but it can't be undone from here: {error}"));
    Ok(Approved::Applied(record, unkept))
}

/// Undo changeset `id`: restore every file it wrote, if each still holds
/// exactly what it wrote. Blocking.
pub(crate) fn undo(state: &Host, id: &str) -> Result<Record, AppError> {
    if !valid_id(id) {
        return Err(AppError::NotFound("no such change".to_string()));
    }
    let dirs = state.book_dirs();
    let dir = store_dir(&dirs)?;
    let bytes = std::fs::read(dir.join(format!("{id}.json")))
        .map_err(|_| AppError::NotFound("no such change".to_string()))?;
    let mut record: Record = serde_json::from_slice(&bytes)
        .map_err(|_| AppError::Internal("the undo record could not be read".to_string()))?;
    if record.ledger != ledger_key(state)? {
        return Err(AppError::Conflict(
            "that change was made to other books".to_string(),
        ));
    }
    if record.undone {
        return Err(AppError::Conflict(
            "that change was already undone".to_string(),
        ));
    }
    let location = state
        .snapshot()
        .storage()
        .ok_or_else(|| AppError::Conflict("no books are open".to_string()))?;
    let vault = location.vault().clone();
    let mut guard = state.lock_editor()?;
    // Read every file first; refuse the whole undo if any changed since.
    let mut current = Vec::new();
    let mut changed = Vec::new();
    for file in &record.files {
        let path = VaultPath::new(&file.path)
            .map_err(|_| AppError::Internal("a bad path in the undo record".to_string()))?;
        match vault.read_pinned(&path, Some(64 * 1024 * 1024)) {
            Ok((bytes, revision)) if content_token(&bytes) == file.after => {
                current.push((path, revision, bytes))
            }
            _ => changed.push(file.id.clone()),
        }
    }
    if !changed.is_empty() {
        return Err(AppError::Conflict(format!(
            "{} changed since this change was made, so undoing it would lose newer work: {}",
            if changed.len() == 1 {
                "a file"
            } else {
                "some files"
            },
            changed.join(", ")
        )));
    }
    // All or nothing: a file that fails part-way puts back the ones already
    // restored, so the books never hold half a change (a retry would refuse
    // them as "changed since", and they'd stay half undone).
    let mut restored: Vec<(&VaultPath, Revision, &[u8])> = Vec::new();
    for ((path, revision, after), file) in current.iter().zip(&record.files) {
        let undone = if file.created {
            // What the changeset created goes again. Put back on failure by
            // creating it anew (`now` is then unused).
            vault.remove_file(path).map(|()| revision.clone())
        } else {
            vault.replace(path, file.before.as_bytes(), revision)
        };
        match undone {
            Ok(now) => restored.push((path, now, after.as_slice())),
            Err(_) => {
                let created = |path: &VaultPath| {
                    record
                        .files
                        .iter()
                        .any(|f| f.created && f.path == path.as_str())
                };
                let stuck: Vec<&str> = restored
                    .into_iter()
                    .filter(|(path, now, after)| {
                        if created(path) {
                            vault.create_new_shared(path, after).is_err()
                        } else {
                            vault.replace(path, after, now).is_err()
                        }
                    })
                    .map(|(path, _, _)| path.as_str())
                    .collect();
                state.resync_from_disk(&mut guard)?;
                return Err(AppError::Conflict(if stuck.is_empty() {
                    format!(
                        "{} changed while undoing, so nothing was undone; reload and check it",
                        file.id
                    )
                } else {
                    format!(
                        "{} changed while undoing, and these files are already undone and \
                         could not be put back: {}; reload and check them",
                        file.id,
                        stuck.join(", ")
                    )
                }));
            }
        }
    }
    state.resync_from_disk(&mut guard)?;
    drop(guard);
    record.undone = true;
    if save_record(&dirs, &record).is_err() {
        // It is undone all the same, and must not be offered again.
        let _ = std::fs::remove_file(dir.join(format!("{id}.json")));
    }
    Ok(record)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_sort_by_time_and_are_never_paths() {
        let id = new_id();
        assert!(valid_id(&id), "{id}");
        assert!(!valid_id("../../../etc/passwd....."));
        assert!(!valid_id("20261127T120000-abcd/../x"));
    }

    #[test]
    fn only_the_newest_are_kept() {
        let root = tempfile::tempdir().expect("dir");
        let dirs = BookDirs::of_app(&ledgeline_shell::AppDirs::under(root.path()));
        for n in 0..(KEEP + 3) {
            save_record(&dirs, &record(n)).expect("saved");
        }
        let mut names = record_names(&store_dir(&dirs).expect("a folder"));
        names.sort();
        assert_eq!(names.len(), KEEP);
        assert_eq!(
            names[0], "20261127T000003-0000abcd.json",
            "the oldest went first"
        );
    }

    fn record(n: usize) -> Record {
        Record {
            id: format!("20261127T{n:06}-0000abcd"),
            title: "t".into(),
            applied_at: String::new(),
            ledger: "l".into(),
            files: vec![],
            undone: false,
        }
    }

    /// The books come first in a file that can't grow.
    #[cfg(unix)]
    #[test]
    fn a_nearly_full_protected_file_keeps_only_the_newest_undo() {
        use ledgeline_shell::locked_books::testing::book_dirs_in;
        let volume = tempfile::tempdir().expect("dir");
        let roomy = book_dirs_in(volume.path(), |_| 0);
        for n in 0..3 {
            save_record(&roomy, &record(n)).expect("saved");
        }
        let kept = || record_names(&store_dir(&roomy).expect("a folder"));
        assert_eq!(kept().len(), 3);

        // Room for the journal once more, but not three times.
        let low = book_dirs_in(volume.path(), |left| left / 2);
        save_record(&low, &record(3)).expect("saved");
        assert_eq!(kept(), ["20261127T000003-0000abcd.json"]);

        let full = book_dirs_in(volume.path(), |left| left.saturating_mul(2));
        assert!(save_record(&full, &record(4)).is_err());
        assert_eq!(kept(), Vec::<String>::new());
    }
}
