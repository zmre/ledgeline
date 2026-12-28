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
//!   comment; when its new name is declared already, it is removed instead
//!   (a merge), and what it said moves onto the new name's declaration: the
//!   tags that one lacks (those on its indented `;` lines and `alias`
//!   subdirectives too: the parser reads them as hledger does), and its
//!   comment text. A merge whose tag values disagree (`type: A` into
//!   `type: L`) is refused; comment text that can't go onto the directive's
//!   line, and a subdirective hledger ignores (`note …`, a `#` comment), are
//!   listed as dropped. A declaration with `alias NAME` (or another
//!   subdirective) lines under it is kept instead (its other tags still
//!   move), with a warning.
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
use crate::model::{AccountDeclaration, Journal, Posting, Tindex, Transaction};
use crate::vault::VaultPath;
use std::collections::{BTreeSet, HashSet};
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

/// How many postings name an account `wanted` accepts: in transactions,
/// periodic transactions (budgets, forecasts) and auto-posting rules.
pub fn postings_naming(books: &Journal, wanted: impl Fn(&str) -> bool) -> usize {
    let transactions = books
        .transactions
        .iter()
        .flat_map(written)
        .filter(|(_, p)| wanted(&p.account.0))
        .count();
    transactions + rule_accounts(books).filter(|a| wanted(a)).count()
}

/// The account of every periodic (`~`) and `=` rule posting: what a rename
/// leaves as written.
fn rule_accounts(books: &Journal) -> impl Iterator<Item = &str> {
    let periodic = books
        .periodic_transactions
        .iter()
        .flat_map(|t| t.postings.iter())
        .map(|p| p.account.0.as_str());
    let rules = books
        .auto_rules
        .iter()
        .flat_map(|r| r.postings.iter())
        .map(|p| p.account.as_str());
    periodic.chain(rules)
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

/// Whether an `account` subdirective (trimmed) is `alias NAME`.
fn is_alias_subdirective(line: &str) -> bool {
    line.strip_prefix("alias")
        .is_some_and(|rest| rest.starts_with([' ', '\t']))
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
    /// recorded as `key`, and the indented lines under it (its comment lines
    /// and subdirectives).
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
    /// A merge's target: add `tags` (each `(name, value)`) and `notes` (free
    /// comment text) to the comment on the directive for `account` at `line`
    /// of `key`, carried from the declarations merged into it.
    Enrich {
        key: PathBuf,
        line: usize,
        account: String,
        tags: Vec<(String, String)>,
        notes: Vec<String>,
    },
}

impl DeclarationChange {
    /// The file the parse recorded the directive in.
    #[must_use]
    pub fn key(&self) -> &PathBuf {
        match self {
            Self::Undeclare { key, .. }
            | Self::Redeclare { key, .. }
            | Self::Enrich { key, .. } => key,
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
    /// Why a merge can't be made: a tag the two declarations give different
    /// values (`type:`), one sentence each. A caller refuses the rename.
    pub conflicts: Vec<String>,
    /// Tags carried onto a merge's target declaration, `account: name: value`.
    pub carried: Vec<String>,
    /// Comment text of a merged declaration that doesn't fit on the target's
    /// directive line, and the subdirectives hledger ignored under it:
    /// deleted with the declaration. A preview lists it.
    pub dropped: Vec<String>,
    /// What a caller tells the user but does not refuse for, one sentence
    /// each: a merged declaration kept because `alias` (or other
    /// subdirective) lines sit under it.
    pub warnings: Vec<String>,
}

/// The longest directive line a merge writes (the editor takes 500).
const MAX_ENRICHED_LINE: usize = 480;

/// What a merge carries onto one target declaration.
#[derive(Debug, Default)]
struct Carry {
    key: PathBuf,
    line: usize,
    tags: Vec<(String, String)>,
    notes: Vec<String>,
}

/// Whether two values of tag `name` say the same: `type:` by the type they
/// name (`X` and `Expense` agree), any other tag as written.
fn same_tag_value(name: &str, a: &str, b: &str) -> bool {
    let (a, b) = (a.trim(), b.trim());
    if name.eq_ignore_ascii_case("type") {
        use crate::reports::account_types::parse_account_type_tag;
        if let (Some(x), Some(y)) = (parse_account_type_tag(a), parse_account_type_tag(b)) {
            return x == y;
        }
    }
    a == b
}

/// Whether a merge leaves `decl` in its file: it has a subdirective under it
/// (`alias NAME`, `note …`) the editor won't delete.
fn keeps_declaration(decl: &AccountDeclaration) -> bool {
    decl.subdirectives
        .iter()
        .any(|l| !l.starts_with([';', '#']))
}

/// The accounts under `from` whose own declaration the rename takes away,
/// renamed or merged, of those `emptied` accepts. Renaming `a:b` up to `a`
/// frees the name `a:b` for `a:b:b`, which so doesn't merge into it.
fn leaving<'a>(
    books: &'a Journal,
    declared: &BTreeSet<String>,
    (from, to): (&str, &str),
    emptied: impl Fn(&str) -> bool,
) -> HashSet<&'a str> {
    let mut under_from: Vec<&AccountDeclaration> = books
        .accounts
        .iter()
        .filter(|d| under(&d.name.0, from) && emptied(&d.name.0))
        .collect();
    // A new name that is itself under `from` is shorter than the old one, so
    // shortest first settles each before the names that would take it.
    under_from.sort_by_key(|d| d.name.0.len());
    under_from
        .into_iter()
        .fold(HashSet::new(), |mut leaving, decl| {
            let name = decl.name.0.as_str();
            let merges = renamed(name, from, to)
                .is_some_and(|to| declared.contains(&to) && !leaving.contains(to.as_str()));
            if !(merges && decl.directives().any(keeps_declaration)) {
                leaving.insert(name);
            }
            leaving
        })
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
    let renamed_txns: HashSet<u32> = renamed_txns.iter().copied().collect();
    // The accounts under `from` the renamed transactions post to, and those
    // anything else still names.
    let mut moved: HashSet<&str> = HashSet::new();
    let mut still_named: HashSet<&str> = rule_accounts(books).filter(|a| under(a, from)).collect();
    for txn in &books.transactions {
        let accounts = if renamed_txns.contains(&txn.index.0) {
            &mut moved
        } else {
            &mut still_named
        };
        accounts.extend(
            written(txn)
                .map(|(_, p)| p.account.0.as_str())
                .filter(|a| under(a, from)),
        );
    }
    let vacated = still_named.is_empty();
    let leaving = leaving(books, declared, (from, to), |name| {
        !still_named.contains(name) && (vacated || moved.contains(name))
    });
    let taken = |target: &str| declared.contains(target) && !leaving.contains(target);
    let mut seen = BTreeSet::new();
    let mut out = Redeclaration::default();
    let mut carries: Vec<(String, Carry)> = Vec::new();
    // Every directive: an account declared twice has both lines renamed.
    for decl in books
        .accounts
        .iter()
        .filter(|d| under(&d.name.0, from))
        .flat_map(AccountDeclaration::directives)
    {
        let name = &decl.name.0;
        let target = format!("{to}{}", &name[from.len()..]);
        if !vacated && !moved.contains(name.as_str()) {
            continue;
        }
        let line = decl.position.line as usize;
        let key = decl.source_file.clone();
        if !still_named.contains(name.as_str()) {
            // Every declaration of the name is renamed in place, a later
            // duplicate too (it may carry `closed:` or other tags); only a
            // merge into a name declared already removes it, and carries
            // what it said onto the target's declaration.
            seen.insert(target.clone());
            if taken(&target) {
                // An `alias NAME` line under the directive keeps it: deleting
                // it would leave the alias to whoever reads the file next, so
                // the declaration stays (its alias still names it) and the
                // rename says so. So does any other subdirective the editor
                // won't delete (`note …`). What else it says still moves.
                let alias = decl.subdirectives.iter().any(|l| is_alias_subdirective(l));
                let keep = keeps_declaration(decl);
                carry(
                    books,
                    decl,
                    &target,
                    !keep,
                    &mut carries,
                    &mut out.conflicts,
                );
                if keep {
                    let lines = if alias { "alias" } else { "subdirective" };
                    out.warnings.push(format!(
                        "{name} keeps its declaration because it has {lines} lines under it; \
                         remove it by hand if you no longer need it."
                    ));
                    continue;
                }
                // Its indented comments after the comment lines go with it.
                // hledger ignored them; a preview lists each as dropped.
                out.dropped.extend(decl.subdirectives.iter().cloned());
                out.changes.push(DeclarationChange::Undeclare {
                    key,
                    line,
                    account: name.clone(),
                });
            } else {
                out.changes.push(DeclarationChange::Redeclare {
                    key,
                    line,
                    from: name.clone(),
                    to: target,
                });
            }
        } else if !taken(&target) && seen.insert(target.clone()) {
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
    for (account, mut carry) in carries {
        if carry.tags.is_empty() && carry.notes.is_empty() {
            continue;
        }
        // What the target's line holds already, roughly: its name and comment.
        let held = books
            .accounts
            .iter()
            .find(|d| d.name.0 == account)
            .map_or(0, |d| d.comment.lines().next().unwrap_or("").len());
        let size = |carry: &Carry| {
            "account   ; ".len()
                + account.len()
                + held
                + carry
                    .tags
                    .iter()
                    .map(|(n, v)| n.len() + v.len() + 4)
                    .chain(carry.notes.iter().map(|n| n.len() + 2))
                    .sum::<usize>()
        };
        while size(&carry) > MAX_ENRICHED_LINE {
            let Some(note) = carry.notes.pop() else {
                break;
            };
            out.dropped.insert(0, note);
        }
        if size(&carry) > MAX_ENRICHED_LINE {
            out.conflicts.push(format!(
                "the tags merged into {account} don't fit on its directive's line; merge them by hand"
            ));
            continue;
        }
        out.carried.extend(
            carry
                .tags
                .iter()
                .map(|(name, value)| format!("{account}: {name}: {value}")),
        );
        out.changes.push(DeclarationChange::Enrich {
            key: carry.key,
            line: carry.line,
            account,
            tags: carry.tags,
            notes: carry.notes,
        });
    }
    out
}

/// Gather what `decl` (merged into `target`, a declared account) says that
/// the target's declarations don't: its tags (a different value is a
/// conflict), and its comment's free text. Its aliases only when `aliases`:
/// a declaration the merge keeps keeps its own.
fn carry(
    books: &Journal,
    decl: &crate::model::AccountDeclaration,
    target: &str,
    aliases: bool,
    carries: &mut Vec<(String, Carry)>,
    conflicts: &mut Vec<String>,
) {
    let targets: Vec<&crate::model::AccountDeclaration> = books
        .accounts
        .iter()
        .filter(|d| d.name.0 == target)
        .collect();
    let Some(first) = targets.first() else {
        return;
    };
    let at = match carries.iter().position(|(account, _)| account == target) {
        Some(at) => at,
        None => {
            carries.push((
                target.to_string(),
                Carry {
                    key: first.source_file.clone(),
                    line: first.position.line as usize,
                    ..Carry::default()
                },
            ));
            carries.len() - 1
        }
    };
    let carry = &mut carries[at].1;
    // Its tags: those on the directive's line and its comment lines, and its
    // aliases (an `alias NAME` subdirective's among them).
    let mut tags: Vec<(String, String)> = decl.tags.clone();
    tags.extend(
        decl.aliases
            .iter()
            .map(|a| ("alias".to_string(), a.clone())),
    );
    if !aliases {
        tags.retain(|(name, _)| name != "alias");
    }
    let targets_tags: Vec<(String, String)> = targets
        .iter()
        .flat_map(|d| {
            d.tags
                .iter()
                .cloned()
                .chain(d.aliases.iter().map(|a| ("alias".to_string(), a.clone())))
        })
        .collect();
    let has = |name: &str, value: &str, carry: &Carry| {
        targets_tags
            .iter()
            .chain(carry.tags.iter())
            .any(|(n, v)| n == name && same_tag_value(name, v, value))
    };
    for (name, value) in &tags {
        if has(name, value, carry) {
            continue;
        }
        // An alias is one of several; any other tag has one value.
        if name != "alias" {
            let other = targets_tags
                .iter()
                .chain(carry.tags.iter())
                .find(|(n, _)| n == name);
            if let Some((_, theirs)) = other {
                conflicts.push(format!(
                    "{} can't merge into {target}: its {name}: is {}, and {target}'s is {}",
                    decl.name.0,
                    value.trim(),
                    theirs.trim()
                ));
                continue;
            }
        }
        carry.tags.push((name.clone(), value.trim().to_string()));
    }
    for line in decl.comment.lines() {
        for text in crate::edit::free_text(line) {
            if !carry.notes.iter().any(|n| n == text) {
                carry.notes.push(text.to_string());
            }
        }
    }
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
            // The indented lines under a directive (its comment lines and
            // subdirectives) are its own.
            let mut next = line + 1;
            while let Some(comment) =
                line_of(text, next).filter(|l| crate::parse::account_block_line(l))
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
        DeclarationChange::Enrich {
            line,
            account,
            tags,
            notes,
            ..
        } => {
            let line = *line;
            let current = line_of(text, line).unwrap_or_default();
            if declared_name(current).map(|(_, name)| name) != Some(account.as_str()) {
                return Err(format!(
                    "line {line} no longer declares {account}; read the file again"
                ));
            }
            let (head, comment) = match super::tags::comment_start(current) {
                Some(at) => (&current[..=at], current[at + 1..].trim_end()),
                None => (current.trim_end(), ""),
            };
            let mut parts: Vec<String> = Vec::new();
            if !comment.trim().is_empty() {
                parts.push(comment.trim().to_string());
            }
            // The notes, then the tags, after what the line says already.
            let existing = crate::edit::free_text(comment);
            let notes: Vec<&String> = notes
                .iter()
                .filter(|n| !existing.contains(&n.as_str()))
                .collect();
            let mut added: Vec<String> = notes.iter().map(|n| (*n).clone()).collect();
            added.extend(tags.iter().map(|(name, value)| {
                if value.is_empty() {
                    format!("{name}:")
                } else {
                    format!("{name}: {value}")
                }
            }));
            if added.is_empty() {
                return Ok(Vec::new());
            }
            parts.extend(added);
            let joined = parts.join(", ");
            let replacement = if head.ends_with(';') {
                format!("{head} {joined}")
            } else {
                format!("{head}  ; {joined}")
            };
            Ok(vec![LineEdit {
                line,
                expected: current.to_string(),
                replacement: Some(replacement),
            }])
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
    /// Tags a merge carries onto the target's declaration, `account: name: value`.
    pub carried: Vec<String>,
    /// Comment text of a merged declaration that goes with it (too long to
    /// carry onto the target's directive line), and subdirectives hledger
    /// ignored under it.
    pub dropped: Vec<String>,
    /// Said but not refused: a merged declaration kept because it has
    /// `alias` (or other subdirective) lines under it
    /// ([`Redeclaration::warnings`]).
    pub warnings: Vec<String>,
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
    let mut renamed_files: Vec<&PathBuf> = Vec::new();
    let mut postings = 0;
    for txn in &books.transactions {
        let ops = posting_ops(txn, from, to);
        if !ops.is_empty() {
            postings += ops.len();
            batch.push((txn.index, ops));
            renamed_files.push(&txn.source_file);
        }
    }
    let renamed_txns: Vec<u32> = batch.iter().map(|(index, _)| index.0).collect();
    let declared: BTreeSet<String> = books.accounts.iter().map(|d| d.name.0.clone()).collect();
    let redeclaration = redeclare(&books, &declared, (from, to), &renamed_txns);
    if !redeclaration.conflicts.is_empty() {
        return invalid(redeclaration.conflicts.join("; "));
    }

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

    for file in renamed_files {
        if let Some(path) = editor.source_path(file) {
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
        declarations: redeclaration
            .changes
            .iter()
            .filter(|c| !matches!(c, DeclarationChange::Enrich { .. }))
            .count(),
        added,
        files: counts,
        left_behind: rule_accounts(&books).filter(|a| under(a, from)).count(),
        merge,
        carried: redeclaration.carried,
        dropped: redeclaration.dropped,
        warnings: redeclaration.warnings,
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
        assert!(summary.dropped.is_empty());
        let after = text(&mut editor, &dir, "main.journal");
        assert!(!after.contains("account expenses:a"));
        // Its comment moves onto the target's line.
        assert!(after.contains("account expenses:b  ; about a\n"), "{after}");
        assert!(after.contains("    expenses:b  $1\n"));
    }

    #[test]
    fn a_merge_carries_the_tags_the_target_lacks() {
        let Books { dir, mut editor } = editor_over(&[(
            "main.journal",
            "account expenses:a  ; type: X, kpi: food, daily\n    ; alias: groceries\n\
             account expenses:b  ; type: Expense, note b\n\n\
             2026-01-01 x\n    expenses:a  $1\n    assets:cash\n",
        )]);
        let summary = rename_account(&mut editor, "expenses:a", "expenses:b").expect("ok");
        assert!(summary.merge);
        // `type: X` and `type: Expense` agree; kpi and the alias are new.
        assert_eq!(
            summary.carried,
            ["expenses:b: kpi: food", "expenses:b: alias: groceries"]
        );
        let after = text(&mut editor, &dir, "main.journal");
        assert!(
            after.contains(
                "account expenses:b  ; type: Expense, note b, daily, kpi: food, alias: groceries\n"
            ),
            "{after}"
        );
        assert!(!after.contains("expenses:a"), "{after}");
        assert!(!after.contains("    ; alias"), "{after}");
        // The books read the carried tags on the target.
        let decl = editor
            .journal()
            .accounts
            .iter()
            .find(|d| d.name.0 == "expenses:b")
            .expect("declared");
        assert!(decl.tags.contains(&("kpi".to_string(), "food".to_string())));
        assert!(
            decl.aliases.contains(&"groceries".to_string()),
            "{:?}",
            decl.aliases
        );
    }

    #[test]
    fn a_merge_whose_tags_disagree_is_refused() {
        let Books { dir, editor } = editor_over(&[(
            "main.journal",
            "account assets:a  ; type: A\naccount liabilities:b  ; type: L\n\n\
             2026-01-01 x\n    assets:a  $1\n    equity:open\n",
        )]);
        let error = rename_account(&mut editor.clone(), "assets:a", "liabilities:b").unwrap_err();
        let message = error.to_string();
        assert!(message.contains("type: is A"), "{message}");
        assert!(message.contains("liabilities:b's is L"), "{message}");
        // Nothing written.
        let mut editor = editor;
        assert!(text(&mut editor, &dir, "main.journal").contains("account assets:a  ; type: A"));
    }

    #[test]
    fn a_tag_on_an_indented_line_counts_and_alias_lines_keep_the_declaration() {
        // hledger reads tags on the directive's indented `;` lines too.
        let Books { dir: _dir, editor } = editor_over(&[(
            "main.journal",
            "account assets:a\n    ; type: A\naccount liabilities:b  ; type: L\n\n\
             2026-01-01 x\n    assets:a  $1\n    equity:open\n",
        )]);
        let error = rename_account(&mut editor.clone(), "assets:a", "liabilities:b").unwrap_err();
        assert!(error.to_string().contains("type: is A"), "{error}");

        // An `alias` line under it keeps the declaration, alias and all, with
        // a warning; its other tags still move onto the target.
        let journal = "account expenses:a\n    ; budget: monthly\n    alias groceries\n    note weekly shop\n\
                       account expenses:b\n\n\
                       2026-01-01 x\n    expenses:a  $1\n    assets:cash\n";
        let Books { dir, mut editor } = editor_over(&[("main.journal", journal)]);
        let summary = rename_account(&mut editor, "expenses:a", "expenses:b").expect("ok");
        assert!(summary.merge);
        assert_eq!(summary.declarations, 0);
        assert_eq!(
            summary.warnings,
            [
                "expenses:a keeps its declaration because it has alias lines under it; remove \
              it by hand if you no longer need it."
                    .to_string()
            ]
        );
        assert_eq!(summary.carried, ["expenses:b: budget: monthly".to_string()]);
        assert!(summary.dropped.is_empty());
        let after = text(&mut editor, &dir, "main.journal");
        assert!(
            after.starts_with(
                "account expenses:a\n    ; budget: monthly\n    alias groceries\n    note weekly shop\n\
                 account expenses:b  ; budget: monthly\n\n"
            ),
            "{after}"
        );
        assert!(after.contains("    expenses:b  $1\n"), "{after}");
    }

    #[test]
    fn a_note_line_keeps_the_declaration_too() {
        // The editor never deletes a subdirective line, so a `note` keeps the
        // declaration as an alias does, with a warning; nothing is left
        // dangling and the journal still parses.
        let Books { dir, mut editor } = editor_over(&[(
            "main.journal",
            "account expenses:a\n    ; budget: monthly\n    note weekly shop\n\
             account expenses:b\n\n\
             2026-01-01 x\n    expenses:a  $1\n    assets:cash\n",
        )]);
        let summary = rename_account(&mut editor, "expenses:a", "expenses:b").expect("ok");
        assert_eq!(
            summary.warnings,
            [
                "expenses:a keeps its declaration because it has subdirective lines under it; \
              remove it by hand if you no longer need it."
                    .to_string()
            ]
        );
        assert!(summary.dropped.is_empty());
        let after = text(&mut editor, &dir, "main.journal");
        assert!(
            after.starts_with(
                "account expenses:a\n    ; budget: monthly\n    note weekly shop\n\
                 account expenses:b  ; budget: monthly\n\n"
            ),
            "{after}"
        );
        crate::parse_journal(&after, "main.journal").expect("parses");
    }

    #[test]
    fn a_tag_below_a_hash_comment_is_not_the_accounts() {
        // hledger: an indented `#` line ends the comment, so `type: A` after
        // it is not a tag of assets:a and the merge has nothing to refuse.
        let Books { dir, mut editor } = editor_over(&[(
            "main.journal",
            "account assets:a\n    # old\n    ; type: A\naccount liabilities:b  ; type: L\n\n\
             2026-01-01 x\n    assets:a  $1\n    equity:open\n",
        )]);
        let summary = rename_account(&mut editor, "assets:a", "liabilities:b").expect("ok");
        assert_eq!(
            summary.dropped,
            ["# old".to_string(), "; type: A".to_string()]
        );
        let after = text(&mut editor, &dir, "main.journal");
        assert!(
            after.starts_with("account liabilities:b  ; type: L\n\n"),
            "{after}"
        );
    }

    #[test]
    fn comment_text_too_long_for_the_line_is_listed_as_dropped() {
        let long = "x".repeat(300);
        let longer = "y".repeat(300);
        let journal = format!(
            "account expenses:a  ; {long}\n    ; {longer}\naccount expenses:b\n\n\
             2026-01-01 x\n    expenses:a  $1\n    assets:cash\n"
        );
        let Books { dir, mut editor } = editor_over(&[("main.journal", &journal)]);
        let summary = rename_account(&mut editor, "expenses:a", "expenses:b").expect("ok");
        assert_eq!(summary.dropped, std::slice::from_ref(&longer));
        let after = text(&mut editor, &dir, "main.journal");
        assert!(
            after.contains(&format!("account expenses:b  ; {long}\n")),
            "{after}"
        );
        assert!(!after.contains(&longer));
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
    fn a_rename_up_a_level_keeps_every_declaration() {
        // `a:b:b` becomes `a:b`, whose own declaration has moved to `a`: that
        // is no merge, so nothing is removed, carried or refused.
        let mut books = editor_over(&[(
            "main.journal",
            "account a:b  ; type: A\naccount a:b:b  ; type: L\n\n\
             2026-01-01 x\n    a:b:b  $1\n    a:b  $-1\n",
        )]);
        let summary = rename_account(&mut books.editor, "a:b", "a").expect("renames");
        assert_eq!(summary.declarations, 2);
        assert!(summary.carried.is_empty(), "{:?}", summary.carried);
        assert_eq!(
            text(&mut books.editor, &books.dir, "main.journal"),
            "account a  ; type: A\naccount a:b  ; type: L\n\n\
             2026-01-01 x\n    a:b  $1\n    a  $-1\n"
        );

        // A budget line still names `a:b:b`, so it stays declared and the
        // name its postings moved to is declared again.
        let mut books = editor_over(&[(
            "main.journal",
            "account a:b\naccount a:b:b\n\n~ monthly\n    a:b:b  $5\n    e\n\n\
             2026-01-01 x\n    a:b:b  $1\n    a:b  $-1\n",
        )]);
        rename_account(&mut books.editor, "a:b", "a").expect("renames");
        let after = text(&mut books.editor, &books.dir, "main.journal");
        for line in ["account a\n", "account a:b\n", "account a:b:b\n"] {
            assert_eq!(after.matches(line).count(), 1, "{line}: {after}");
        }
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
