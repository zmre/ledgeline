//! Renaming an account everywhere: every written posting under the old name,
//! and the `account` directives that declare it.
//!
//! One implementation, shared by the accounts editor's Rename (a user action,
//! [`rename_account`]) and the assistant's `rename_account` bulk edit, which
//! builds its proposal from the same pieces ([`posting_ops`], [`redeclare`],
//! [`declaration_line_edits`]).
//!
//! # What moves, and what does not
//!
//! - Every posting a file writes to `from`, or to an account below it, moves
//!   to `to` plus the same suffix (`expenses:coffee:beans` →
//!   `expenses:dining:coffee:beans`). Postings an `=` rule generates are not
//!   in any file and are not touched.
//! - A declaration the rename empties is renamed in place, keeping its
//!   comment; when its new name is declared already, it is removed instead.
//!   A declaration still used by something the rename leaves (a `~` budget
//!   line, an `=` rule) stays, and its new name is declared beside it with
//!   the same `type:`.
//! - Periodic (`~`) and `=` rule postings are never rewritten: they are
//!   counted ([`RenameSummary::left_behind`]) so the caller can say so.
//!
//! # Where it writes
//!
//! A rename is the user's own edit of what their files hold, so rewriting an
//! existing line writes through to a file outside the books' folder, as every
//! user edit does ([`JournalEditor::is_outside_folder`]). What the rename ADDS
//! — a new declaration — goes through [`JournalEditor::append_directives`],
//! which only ever appends to the main file.

use super::check_name;
use crate::edit::{EditError, EditOp, JournalEditor, LineEdit};
use crate::model::{Journal, Posting, Tindex, Transaction};
use crate::vault::VaultPath;
use std::collections::BTreeSet;
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use thiserror::Error;

/// Whether `account` is `prefix` or below it.
#[must_use]
pub fn under(account: &str, prefix: &str) -> bool {
    account == prefix
        || (account.len() > prefix.len()
            && account.starts_with(prefix)
            && account.as_bytes()[prefix.len()] == b':')
}

/// The written postings of `txn` (generated ones are not in the file), with
/// their positions as the editor counts them.
pub fn written(txn: &Transaction) -> impl Iterator<Item = (usize, &Posting)> {
    txn.postings
        .iter()
        .filter(|p| p.generated.is_none())
        .enumerate()
}

/// How many postings name an account `wanted` accepts: in transactions
/// (leaving out those in `skip`), periodic transactions (budgets, forecasts)
/// and auto-posting rules.
pub fn postings_naming(books: &Journal, wanted: impl Fn(&str) -> bool, skip: &[u32]) -> usize {
    let transactions = books
        .transactions
        .iter()
        .filter(|t| !skip.contains(&t.index.0))
        .flat_map(|t| t.postings.iter().filter(|p| p.generated.is_none()))
        .filter(|p| wanted(&p.account.0))
        .count();
    transactions + rule_postings_naming(books, wanted)
}

/// How many periodic (`~`) and `=` rule postings name an account `wanted`
/// accepts: what a rename leaves as written.
fn rule_postings_naming(books: &Journal, wanted: impl Fn(&str) -> bool) -> usize {
    let periodic = books
        .periodic_transactions
        .iter()
        .flat_map(|t| t.postings.iter())
        .filter(|p| wanted(&p.account.0))
        .count();
    let rules = books
        .auto_rules
        .iter()
        .flat_map(|r| r.postings.iter())
        .filter(|p| wanted(&p.account))
        .count();
    periodic + rules
}

/// The name an `account` directive line declares, and where it sits in the
/// line: after `account` and its spaces, up to two spaces, a tab or the end.
#[must_use]
pub fn declared_name(line: &str) -> Option<(usize, &str)> {
    let rest = line.strip_prefix("account")?;
    let start = rest.len() - rest.trim_start_matches([' ', '\t']).len();
    if start == 0 {
        return None;
    }
    let tail = &rest[start..];
    let end = [tail.find("  "), tail.find('\t')]
        .into_iter()
        .flatten()
        .min()
        .unwrap_or(tail.len());
    let name = tail[..end].trim_end();
    (!name.is_empty()).then_some(("account".len() + start, name))
}

/// Line `line` (1-based) of `text`, without its line ending.
#[must_use]
pub fn line_of(text: &str, line: usize) -> Option<&str> {
    text.split('\n')
        .nth(line.checked_sub(1)?)
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
}

/// `account` renamed from `from` to `to`, when it is `from` or below it.
#[must_use]
pub fn renamed(account: &str, from: &str, to: &str) -> Option<String> {
    under(account, from).then(|| format!("{to}{}", &account[from.len()..]))
}

/// The editor operations that move `txn`'s written postings under `from` to
/// `to`. Empty when it has none.
#[must_use]
pub fn posting_ops(txn: &Transaction, from: &str, to: &str) -> Vec<EditOp> {
    written(txn)
        .filter_map(|(position, p)| {
            renamed(&p.account.0, from, to).map(|account| EditOp::SetPostingAccount {
                posting: position,
                account,
            })
        })
        .collect()
}

/// One `account` directive line a rename changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeclarationChange {
    /// Delete the directive for `account` at `line` of the file the parse
    /// recorded as `key`, and the indented comments under it.
    Undeclare {
        key: PathBuf,
        line: usize,
        account: String,
    },
    /// Rename the directive at `line` of `key` from `from` to `to` in place,
    /// keeping its comment.
    Redeclare {
        key: PathBuf,
        line: usize,
        from: String,
        to: String,
    },
}

impl DeclarationChange {
    /// The file the parse recorded the directive in.
    #[must_use]
    pub fn key(&self) -> &PathBuf {
        match self {
            Self::Undeclare { key, .. } | Self::Redeclare { key, .. } => key,
        }
    }
}

/// The declarations a rename changes: lines to rewrite or delete, and new
/// `account` directives to add.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Redeclaration {
    pub changes: Vec<DeclarationChange>,
    /// New directives, one per line, each ending in `\n`.
    pub directives: String,
}

/// The declarations a rename from `from` to `to` changes, once the
/// transactions in `renamed` have had their postings moved. A declared account
/// the rename empties is renamed in place (or, when its new name is in
/// `declared` already, removed: a merge). Every declaration of an account is
/// renamed, a later duplicate as well. One still used elsewhere stays, and its new
/// name is declared beside it, typed the same. When nothing at all is left
/// under `from`, its unused declarations move too — so an account nothing
/// posts to is renamed by its declarations alone.
#[must_use]
pub fn redeclare(
    books: &Journal,
    declared: &BTreeSet<String>,
    (from, to): (&str, &str),
    renamed_txns: &[u32],
) -> Redeclaration {
    let vacated = postings_naming(books, |a| under(a, from), renamed_txns) == 0;
    let mut seen = BTreeSet::new();
    let mut out = Redeclaration::default();
    for decl in books.accounts.iter().filter(|d| under(&d.name.0, from)) {
        let name = &decl.name.0;
        let target = format!("{to}{}", &name[from.len()..]);
        let moved = books
            .transactions
            .iter()
            .filter(|t| renamed_txns.contains(&t.index.0))
            .any(|t| written(t).any(|(_, p)| p.account.0 == *name));
        if !moved && !vacated {
            continue;
        }
        let line = decl.position.line as usize;
        let key = decl.source_file.clone();
        if postings_naming(books, |a| a == name, renamed_txns) == 0 {
            // Every declaration of the name is renamed in place, a later
            // duplicate too (it may carry `closed:` or other tags); only a
            // merge into a name declared already removes it.
            seen.insert(target.clone());
            out.changes.push(if declared.contains(&target) {
                DeclarationChange::Undeclare {
                    key,
                    line,
                    account: name.clone(),
                }
            } else {
                DeclarationChange::Redeclare {
                    key,
                    line,
                    from: name.clone(),
                    to: target,
                }
            });
        } else if !declared.contains(&target) && seen.insert(target.clone()) {
            let kind = decl
                .tags
                .iter()
                .find(|(key, _)| key == "type")
                .map(|(_, value)| value.trim())
                .filter(|value| !value.is_empty());
            out.directives.push_str(&match kind {
                Some(kind) => format!("account {target}  ; type: {kind}\n"),
                None => format!("account {target}\n"),
            });
        }
    }
    out
}

/// The line edits `change` makes to `text` (the file it names, as read).
///
/// # Errors
/// A message when the line no longer declares the account it should.
pub fn declaration_line_edits(
    text: &str,
    change: &DeclarationChange,
) -> Result<Vec<LineEdit>, String> {
    match change {
        DeclarationChange::Undeclare { line, account, .. } => {
            let line = *line;
            let current = line_of(text, line).unwrap_or_default();
            if declared_name(current).map(|(_, name)| name) != Some(account.as_str()) {
                return Err(format!(
                    "line {line} no longer declares {account}; read the file again"
                ));
            }
            let mut found = vec![LineEdit {
                line,
                expected: current.to_string(),
                replacement: None,
            }];
            // The indented comments under a directive are its own.
            let mut next = line + 1;
            while let Some(comment) = line_of(text, next)
                .filter(|l| l.starts_with([' ', '\t']) && l.trim_start().starts_with([';', '#']))
            {
                found.push(LineEdit {
                    line: next,
                    expected: comment.to_string(),
                    replacement: None,
                });
                next += 1;
            }
            Ok(found)
        }
        DeclarationChange::Redeclare { line, from, to, .. } => {
            let line = *line;
            let current = line_of(text, line).unwrap_or_default();
            let (at, name) = declared_name(current)
                .filter(|(_, name)| name == from)
                .ok_or_else(|| {
                    format!("line {line} no longer declares {from}; read the file again")
                })?;
            Ok(vec![LineEdit {
                line,
                expected: current.to_string(),
                replacement: Some(format!(
                    "{}{to}{}",
                    &current[..at],
                    &current[at + name.len()..]
                )),
            }])
        }
    }
}

/// A token for "the books as this editor knows them": every source file and
/// the fingerprint of the bytes last read or written. Equal tokens mean no file
/// changed in between.
#[must_use]
pub fn base_token(editor: &JournalEditor) -> String {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    for (path, fingerprint) in editor.source_fingerprints() {
        path.as_str().hash(&mut hasher);
        fingerprint
            .map(crate::edit::Fingerprint::token)
            .hash(&mut hasher);
    }
    format!("{:016x}", hasher.finish())
}

/// What [`rename_account`] changed, for a preview and for the answer to an
/// applied rename.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RenameSummary {
    /// Transactions with at least one posting moved.
    pub transactions: usize,
    /// Postings moved.
    pub postings: usize,
    /// `account` directives renamed in place or removed.
    pub declarations: usize,
    /// `account` directives added (an old name still in use keeps its own).
    pub added: usize,
    /// Every file changed, with how many transactions and directive lines in
    /// it changed, in path order.
    pub files: Vec<(VaultPath, usize)>,
    /// `~` and `=` rule postings that still name the old account (or one below
    /// it). Never rewritten.
    pub left_behind: usize,
    /// `to`, or an account below it, already exists: the rename merges into it.
    pub merge: bool,
    /// The changed files outside the books' folder. The user's own edit writes
    /// through to them; the caller says so before it does.
    pub outside: Vec<VaultPath>,
}

/// Why a rename was refused.
#[derive(Debug, Error)]
pub enum RenameError {
    /// The request itself: a bad name, the same name, a rename into itself, an
    /// account the books don't have.
    #[error("{0}")]
    Invalid(String),
    /// The editor refused a step; nothing of it is kept by a caller that
    /// renamed on a clone.
    #[error(transparent)]
    Edit(#[from] EditError),
}

/// Rename `from` (and every account below it) to `to` in `editor`, in memory:
/// the caller previews the summary, or saves the editor. On error `editor` may
/// hold part of the rename, so run it on a clone.
///
/// # Errors
/// [`RenameError::Invalid`] for a request that can't be a rename;
/// [`RenameError::Edit`] when a step would break the journal.
pub fn rename_account(
    editor: &mut JournalEditor,
    from: &str,
    to: &str,
) -> Result<RenameSummary, RenameError> {
    let invalid = |message: String| Err(RenameError::Invalid(message));
    for name in [from, to] {
        if let Err(error) = check_name(name) {
            return invalid(error.to_string());
        }
    }
    if from == to {
        return invalid("the new name is the same as the old one".to_string());
    }
    if under(to, from) {
        // `a` to `a:b` would rename `a:b` to `a:b:b` as well.
        return invalid(format!(
            "{to} is under {from}; rename it to a sibling or a parent instead"
        ));
    }
    let books = editor.journal().clone();
    let known = crate::wire::journal_to_accountnames(&books);
    if !known.iter().any(|a| under(a, from)) {
        return invalid(format!("the books have no account {from}"));
    }
    let merge = known.iter().any(|a| under(a, to));

    let mut batch: Vec<(Tindex, Vec<EditOp>)> = Vec::new();
    let mut postings = 0;
    for txn in &books.transactions {
        let ops = posting_ops(txn, from, to);
        if !ops.is_empty() {
            postings += ops.len();
            batch.push((txn.index, ops));
        }
    }
    let renamed_txns: Vec<u32> = batch.iter().map(|(index, _)| index.0).collect();
    let declared: BTreeSet<String> = books.accounts.iter().map(|d| d.name.0.clone()).collect();
    let redeclaration = redeclare(&books, &declared, (from, to), &renamed_txns);

    let mut counts: Vec<(VaultPath, usize)> = Vec::new();
    let mut count = |path: VaultPath| match counts.iter_mut().find(|(p, _)| *p == path) {
        Some((_, n)) => *n += 1,
        None => counts.push((path, 1)),
    };

    // Directive lines first: their line numbers are the files' as read.
    let mut by_file: Vec<(VaultPath, Vec<LineEdit>)> = Vec::new();
    for change in &redeclaration.changes {
        let path = editor.source_path(change.key()).ok_or_else(|| {
            RenameError::Invalid("a declaration's file isn't one of the books'".to_string())
        })?;
        let text = editor.source_text(&path)?;
        let edits = declaration_line_edits(&text, change).map_err(RenameError::Invalid)?;
        count(path.clone());
        match by_file.iter_mut().find(|(p, _)| *p == path) {
            Some((_, list)) => list.extend(edits),
            None => by_file.push((path, edits)),
        }
    }
    for (path, edits) in &by_file {
        editor.edit_lines(path, edits)?;
    }
    editor.append_directives(&redeclaration.directives)?;
    let added = redeclaration.directives.lines().count();
    if added > 0 {
        for _ in 0..added {
            count(editor.main().clone());
        }
    }

    for (index, _) in &batch {
        if let Some(path) = books
            .transactions
            .iter()
            .find(|t| t.index == *index)
            .and_then(|t| editor.source_path(&t.source_file))
        {
            count(path);
        }
    }
    if !batch.is_empty() {
        let indices: Vec<Tindex> = batch.iter().map(|(index, _)| *index).collect();
        let fingerprints = editor.transaction_fingerprints(&indices);
        let entries = batch
            .into_iter()
            .zip(fingerprints)
            .map(|((index, ops), fingerprint)| {
                fingerprint
                    .map(|fingerprint| (index, fingerprint, ops))
                    .ok_or(EditError::TransactionNotFound(index.0))
            })
            .collect::<Result<Vec<_>, _>>()?;
        editor.apply_batch(&entries)?;
    }

    counts.sort_by(|a, b| a.0.cmp(&b.0));
    let outside = counts
        .iter()
        .map(|(path, _)| path)
        .filter(|path| editor.is_outside_folder(path))
        .cloned()
        .collect();
    Ok(RenameSummary {
        transactions: renamed_txns.len(),
        postings,
        declarations: redeclaration.changes.len(),
        added,
        files: counts,
        left_behind: rule_postings_naming(&books, |a| under(a, from)),
        merge,
        outside,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Files written under a fresh temp folder; the editor opens the first.
    struct Books {
        dir: tempfile::TempDir,
        editor: JournalEditor,
    }

    fn editor_over(files: &[(&str, &str)]) -> Books {
        let dir = tempfile::TempDir::new().expect("temp dir");
        for (name, text) in files {
            let path = dir.path().join(name);
            std::fs::create_dir_all(path.parent().expect("parent")).expect("dirs");
            std::fs::write(path, text).expect("write");
        }
        let editor = JournalEditor::open(dir.path().join(files[0].0)).expect("opens");
        Books { dir, editor }
    }

    fn text(editor: &mut JournalEditor, books: &tempfile::TempDir, name: &str) -> String {
        let key = books.path().join(name).canonicalize().expect("canonical");
        let path = editor.source_path(&key).expect("a source");
        editor.source_text(&path).expect("text")
    }

    #[test]
    fn under_is_a_whole_segment_prefix() {
        assert!(under("a:b", "a"));
        assert!(under("a", "a"));
        assert!(!under("ab", "a"));
        assert!(!under("a", "a:b"));
    }

    #[test]
    fn a_declared_name_is_read_up_to_its_comment() {
        assert_eq!(
            declared_name("account assets:bank  ; type: A"),
            Some((8, "assets:bank"))
        );
        assert_eq!(declared_name("account  my bank\t; x"), Some((9, "my bank")));
        assert_eq!(declared_name("accounts x"), None);
        assert_eq!(declared_name("account"), None);
    }

    #[test]
    fn a_subtree_moves_postings_and_declarations() {
        let Books { dir, mut editor } = editor_over(&[(
            "main.journal",
            "account expenses:coffee  ; type: X, daily\n\
             account expenses:coffee:beans\n\
             \n\
             2026-01-02 cafe\n    expenses:coffee        $3\n    assets:cash\n\
             \n\
             2026-01-03 beans\n    expenses:coffee:beans  $9\n    assets:cash\n",
        )]);
        let summary =
            rename_account(&mut editor, "expenses:coffee", "expenses:dining:coffee").expect("ok");
        assert_eq!(summary.transactions, 2);
        assert_eq!(summary.postings, 2);
        assert_eq!(summary.declarations, 2);
        assert_eq!(summary.added, 0);
        assert!(!summary.merge);
        assert_eq!(summary.left_behind, 0);
        assert_eq!(summary.files.len(), 1);
        assert_eq!(summary.files[0].1, 4);
        let after = text(&mut editor, &dir, "main.journal");
        assert!(after.contains("account expenses:dining:coffee  ; type: X, daily\n"));
        assert!(after.contains("account expenses:dining:coffee:beans\n"));
        assert!(after.contains("    expenses:dining:coffee        $3\n"));
        assert!(after.contains("    expenses:dining:coffee:beans  $9\n"));
        assert!(!after.contains("expenses:coffee"));
    }

    #[test]
    fn a_declaration_only_account_is_renamed_in_place() {
        let Books { dir, mut editor } = editor_over(&[(
            "main.journal",
            "account assets:old  ; type: A\n\n2026-01-01 x\n    assets:cash  $1\n    equity:open\n",
        )]);
        let summary = rename_account(&mut editor, "assets:old", "assets:new").expect("ok");
        assert_eq!((summary.transactions, summary.declarations), (0, 1));
        assert!(
            text(&mut editor, &dir, "main.journal").starts_with("account assets:new  ; type: A\n")
        );
    }

    #[test]
    fn a_merge_into_a_declared_account_removes_the_old_declaration() {
        let Books { dir, mut editor } = editor_over(&[(
            "main.journal",
            "account expenses:a\n    ; about a\naccount expenses:b\n\n\
             2026-01-01 x\n    expenses:a  $1\n    assets:cash\n",
        )]);
        let summary = rename_account(&mut editor, "expenses:a", "expenses:b").expect("ok");
        assert!(summary.merge);
        assert_eq!(summary.declarations, 1);
        let after = text(&mut editor, &dir, "main.journal");
        assert!(!after.contains("account expenses:a"));
        assert!(!after.contains("about a"));
        assert!(after.contains("    expenses:b  $1\n"));
    }

    #[test]
    fn a_later_duplicate_declaration_is_renamed_too() {
        let Books { dir, mut editor } = editor_over(&[(
            "main.journal",
            "account expenses:a  ; type: X\n\n\
             2026-01-01 x\n    expenses:a  $1\n    assets:cash\n\n\
             account expenses:a  ; closed: 2026-06-30\n",
        )]);
        let summary = rename_account(&mut editor, "expenses:a", "expenses:b").expect("ok");
        assert!(!summary.merge);
        assert_eq!((summary.declarations, summary.added), (2, 0));
        let after = text(&mut editor, &dir, "main.journal");
        assert!(after.contains("account expenses:b  ; type: X\n"));
        assert!(after.contains("account expenses:b  ; closed: 2026-06-30\n"));
        assert!(!after.contains("expenses:a"));
    }

    #[test]
    fn budget_lines_are_left_and_the_new_name_is_declared_beside_the_old() {
        let Books { dir, mut editor } = editor_over(&[(
            "main.journal",
            "account expenses:a  ; type: X\n\n\
             ~ monthly\n    expenses:a  $10\n    assets:cash\n\n\
             2026-01-01 x\n    expenses:a  $1\n    assets:cash\n",
        )]);
        let summary = rename_account(&mut editor, "expenses:a", "expenses:z").expect("ok");
        assert_eq!(summary.left_behind, 1);
        assert_eq!((summary.declarations, summary.added), (0, 1));
        let after = text(&mut editor, &dir, "main.journal");
        assert!(after.contains("account expenses:a  ; type: X\n"));
        assert!(after.contains("account expenses:z  ; type: X\n"));
        assert!(after.contains("    expenses:z  $1\n"));
    }

    #[test]
    fn refuses_what_is_not_a_rename() {
        let Books { dir: _dir, editor } = editor_over(&[(
            "main.journal",
            "2026-01-01 x\n    expenses:a  $1\n    assets:cash\n",
        )]);
        for (from, to) in [
            ("expenses:a", "expenses:a"),
            ("expenses:a", "expenses:a:b"),
            ("expenses:none", "expenses:b"),
            ("expenses:a", "bad  name"),
        ] {
            assert!(
                matches!(
                    rename_account(&mut editor.clone(), from, to),
                    Err(RenameError::Invalid(_))
                ),
                "{from} → {to}"
            );
        }
    }

    #[test]
    fn rewrites_reach_an_outside_file_but_additions_stay_in_the_main_file() {
        // `../shared.journal` is outside the books' folder (`books/`).
        let Books { dir, mut editor } = editor_over(&[
            (
                "books/main.journal",
                "include ../shared.journal\n\n~ monthly\n    expenses:a  $5\n    assets:cash\n",
            ),
            (
                "shared.journal",
                "account expenses:a  ; type: X\n\n2026-01-01 x\n    expenses:a  $1\n    assets:cash\n",
            ),
        ]);
        let summary = rename_account(&mut editor, "expenses:a", "expenses:z").expect("ok");
        assert_eq!(summary.outside.len(), 1);
        assert!(summary.outside[0].as_str().ends_with("shared.journal"));
        assert!(text(&mut editor, &dir, "shared.journal").contains("    expenses:z  $1\n"));
        // The old declaration still serves the budget line; the new one is
        // added to the main file, inside the folder.
        assert!(
            text(&mut editor, &dir, "shared.journal").contains("account expenses:a  ; type: X")
        );
        assert!(
            text(&mut editor, &dir, "books/main.journal")
                .contains("account expenses:z  ; type: X\n")
        );
    }

    #[test]
    fn the_base_token_moves_with_a_save() {
        // `_dir`, not `_`: the folder must outlive the save.
        let Books {
            dir: _dir,
            mut editor,
        } = editor_over(&[(
            "main.journal",
            "2026-01-01 x\n    expenses:a  $1\n    assets:cash\n",
        )]);
        let before = base_token(&editor);
        assert_eq!(before, base_token(&editor.clone()));
        rename_account(&mut editor, "expenses:a", "expenses:b").expect("ok");
        editor.save().expect("saves");
        assert_ne!(before, base_token(&editor));
    }
}
