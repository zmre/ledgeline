//! Taking a saved change back.
//!
//! [`JournalEditor::pending_change`] describes what the next save will do to
//! each file: where its text differs, what was there before, and what the file
//! is on either side. That is all [`JournalEditor::undo_change`] needs to put
//! the earlier text back, byte for byte, and only over the text the save
//! wrote: a file anything else has touched since is refused, never merged.
//!
//! Only the changed region is held, not the file, so remembering several
//! changes to a large journal costs what the changes do.

use super::{EditError, Fingerprint, JournalEditor, VaultPath, file_changed_externally};
use ropey::Rope;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use thiserror::Error;

/// Everything one change wrote, in the order its saves landed (one save,
/// unless [`SavedChange::join`] added more).
#[derive(Debug, Clone)]
pub struct SavedChange {
    saves: Vec<Vec<FileChange>>,
}

/// One file's part in a save.
#[derive(Debug, Clone)]
struct FileChange {
    path: VaultPath,
    /// The whole file before and after, for telling whether it still is what
    /// was written and whether what is put back is what was there.
    before: Fingerprint,
    after: Fingerprint,
    /// Where the texts part, in bytes.
    start: usize,
    /// What was there before.
    removed: String,
    /// How many bytes stand there after.
    inserted: usize,
}

/// Why a change could not be undone. Nothing was changed.
#[derive(Debug, Error)]
pub enum UndoError {
    /// The file is no longer what the change wrote.
    #[error("{file} has changed since, so this can no longer be undone")]
    ChangedSince {
        /// The file, by its place in the journal's folder.
        file: String,
    },
    /// The file is no longer part of the journal.
    #[error("{file} is no longer part of this journal, so this can no longer be undone")]
    Gone {
        /// The file, by its place in the journal's folder.
        file: String,
    },
    /// The restored text was refused, or a file could not be read.
    #[error(transparent)]
    Edit(#[from] EditError),
}

impl SavedChange {
    /// This change followed by `later`, undone together.
    #[must_use]
    pub fn join(mut self, later: Self) -> Self {
        self.saves.extend(later.saves);
        self
    }

    /// Whether this change and `other` wrote to a common file.
    #[must_use]
    pub fn shares_a_file_with(&self, other: &Self) -> bool {
        self.files()
            .any(|file| other.files().any(|theirs| theirs.path == file.path))
    }

    fn files(&self) -> impl Iterator<Item = &FileChange> {
        self.saves.iter().flatten()
    }
}

impl FileChange {
    /// How `before` became `after`; `None` when they are the same text.
    fn between(path: &VaultPath, before: &str, after: &str) -> Option<Self> {
        if before == after {
            return None;
        }
        let start = common_prefix(before, after);
        let end = common_suffix(&before[start..], &after[start..]);
        Some(Self {
            path: path.clone(),
            before: Fingerprint::of_bytes(before.as_bytes()),
            after: Fingerprint::of_bytes(after.as_bytes()),
            start,
            removed: before[start..before.len() - end].to_string(),
            inserted: after.len() - end - start,
        })
    }

    /// `text`, which must be what the change wrote, as it was before.
    fn reversed(&self, text: &str) -> Result<String, UndoError> {
        let changed = || UndoError::ChangedSince {
            file: self.path.to_string(),
        };
        if !Fingerprint::of_bytes(text.as_bytes()).content_matches(&self.after) {
            return Err(changed());
        }
        let (Some(head), Some(tail)) = (
            text.get(..self.start),
            text.get(self.start + self.inserted..),
        ) else {
            return Err(changed());
        };
        let restored = [head, &self.removed, tail].concat();
        if !Fingerprint::of_bytes(restored.as_bytes()).content_matches(&self.before) {
            return Err(EditError::Internal(format!(
                "the earlier text of {} could not be put back",
                self.path
            ))
            .into());
        }
        Ok(restored)
    }
}

/// The length of the longest common start of `a` and `b` that ends between
/// characters.
fn common_prefix(a: &str, b: &str) -> usize {
    let same = a.bytes().zip(b.bytes()).take_while(|(a, b)| a == b).count();
    (0..=same)
        .rev()
        .find(|at| a.is_char_boundary(*at) && b.is_char_boundary(*at))
        .unwrap_or(0)
}

/// The length of the longest common end of `a` and `b` that starts between
/// characters.
fn common_suffix(a: &str, b: &str) -> usize {
    let same = a
        .bytes()
        .rev()
        .zip(b.bytes().rev())
        .take_while(|(a, b)| a == b)
        .count();
    (0..=same)
        .rev()
        .find(|len| a.is_char_boundary(a.len() - len) && b.is_char_boundary(b.len() - len))
        .unwrap_or(0)
}

impl JournalEditor {
    /// What saving the pending edits will change, for undoing it afterwards;
    /// `None` when no file's text differs from what was last read or written.
    /// Call it before [`save`](Self::save), and keep it only if that succeeds.
    #[must_use]
    pub fn pending_change(&self) -> Option<SavedChange> {
        let mut files: Vec<FileChange> = self
            .files
            .values()
            .filter(|file| file.dirty)
            .filter_map(|file| {
                FileChange::between(&file.path, &file.saved.to_string(), &file.rope.to_string())
            })
            .collect();
        files.sort_by(|a, b| a.path.cmp(&b.path));
        (!files.is_empty()).then(|| SavedChange { saves: vec![files] })
    }

    /// Put every file `change` wrote back to its earlier text, in memory;
    /// [`save`](Self::save) writes it as any other edit. All or nothing: one
    /// file that is no longer what `change` wrote, on disk or here, refuses
    /// the whole undo.
    ///
    /// Answers the transaction now standing where the change was: the one it
    /// changed or deleted. `None` when undoing took transactions away, or when
    /// no transaction stands there.
    ///
    /// # Errors
    /// [`UndoError::ChangedSince`] or [`UndoError::Gone`] naming the file;
    /// [`EditError::ExternalChange`] when a file on disk isn't the one this
    /// editor read, whatever its text says (reopen and try again);
    /// [`EditError::ParseInvalidAfterEdit`] when the rest of the journal has
    /// come to depend on the change. `self` is unchanged on any of them.
    pub fn undo_change(
        &mut self,
        change: &SavedChange,
    ) -> Result<Option<super::Tindex>, UndoError> {
        let mut restored: HashMap<PathBuf, String> = HashMap::new();
        let mut first = None;
        for file in change.saves.iter().flatten().rev() {
            let key = self.undo_buffer(&file.path)?;
            let text = match restored.get(&key) {
                Some(text) => file.reversed(text)?,
                None => file.reversed(&self.rope_for(&key)?.to_string())?,
            };
            first = Some((key.clone(), file.start, file.removed.len()));
            restored.insert(key, text);
        }
        let mut texts = self.rope_texts();
        for (key, text) in &restored {
            texts.insert(self.vault_path_of(key)?, text.clone());
        }
        let journal = self.reparse(&texts)?;
        // Fewer transactions than before: the undo took one away.
        let first = first.filter(|_| journal.transactions.len() >= self.transaction_count());
        let shown = first.and_then(|(key, start, len)| {
            let lines = |upto: usize| {
                let head = &restored.get(&key)?.as_bytes()[..upto];
                u32::try_from(head.iter().filter(|byte| **byte == b'\n').count() + 1).ok()
            };
            let (from, to) = (lines(start)?, lines(start + len.saturating_sub(1))?);
            journal
                .transactions
                .iter()
                .find(|txn| {
                    txn.source_file == key
                        && txn.source_span.0.line <= to
                        && txn.source_span.1.line > from
                })
                .map(|txn| txn.index)
        });
        for (key, text) in &restored {
            if let Some(file) = self.files.get_mut(key) {
                file.rope = Rope::from_str(text);
                file.dirty = true;
            }
        }
        self.journal = Arc::new(journal);
        Ok(shown)
    }

    /// The buffer for `path`, which must still be one of the journal's files
    /// and be on disk what this editor read.
    fn undo_buffer(&mut self, path: &VaultPath) -> Result<PathBuf, UndoError> {
        if !self.sources.iter().any(|(source, _)| source == path) {
            return Err(UndoError::Gone {
                file: path.to_string(),
            });
        }
        let key = self.buffer(path)?;
        let file = self.files.get(&key).ok_or_else(|| self.no_buffer(&key))?;
        if file_changed_externally(&*self.vault, path, &file.revision)? {
            return Err(EditError::ExternalChange.into());
        }
        Ok(key)
    }
}
