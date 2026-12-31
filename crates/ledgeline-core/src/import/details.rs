//! What an entry imported before is missing of what its file says: a note, a
//! check number, a class.
//!
//! Earlier versions read less of a file than this one does, and a file read
//! again adds nothing on its own: its entries are known by their `id:` and left
//! alone. [`missing`] works out what each could gain, and [`Missing::ops`]
//! writes it.
//!
//! Only what is empty is filled. A date, a payee, a category or an amount is
//! never looked at, and text that is there and isn't the file's is a person's:
//! it stays, and the file's is reported as [`Missing::kept`]. Once filled an
//! entry says everything its file does, so asking again finds nothing.

use super::audit::Written;
use crate::edit::EditOp;
use crate::model::{Posting, Transaction};
use crate::parse::tag_name_span;
use crate::reimport::ID_TAG;
use serde::Serialize;

/// What kind of thing a [`Detail`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum DetailKind {
    Note,
    CheckNumber,
    /// A `class:` tag.
    Class,
    /// Any other tag.
    Tag,
}

/// One thing the file says about an entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Detail {
    pub kind: DetailKind,
    /// The note, the number, or the tag's value. Any other tag has its name in
    /// front: `customer: Acme`.
    pub text: String,
    /// The posting it is about, counted from 0; `None` for the entry.
    pub posting: Option<usize>,
}

/// What an entry doesn't say, that its file does.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Missing {
    /// What the entry gains.
    pub added: Vec<Detail>,
    /// What it doesn't, because something else is written there.
    pub kept: Vec<Detail>,
    /// The edits that add it.
    pub ops: Vec<EditOp>,
}

/// What `held`, an entry of the journal, is missing of `file`, the entry its
/// file would now be imported as.
///
/// `noted` is the posting of `file` that earlier versions wrote the entry's own
/// note on, when they did.
#[must_use]
pub fn missing(held: &Transaction, file: &Transaction, noted: Option<usize>) -> Missing {
    let mut found = Missing::default();
    let said = Written::of(&[held]);
    let pairs = pair_postings(&file.postings, &held.postings, true);

    if !file.code.is_empty() && !said.has_code(&file.code) {
        let detail = Detail {
            kind: DetailKind::CheckNumber,
            text: file.code.clone(),
            posting: None,
        };
        if held.code.is_empty() {
            found.ops.push(EditOp::SetCode(Some(file.code.clone())));
            found.added.push(detail);
        } else {
            found.kept.push(detail);
        }
    }

    // The entry's note may be where earlier versions wrote it, and a longer one
    // is then finished there.
    let theirs = Comment::of(&file.comment);
    let old_place = noted
        .and_then(|leg| pairs.get(leg).copied().flatten())
        .filter(|_| Comment::of(&held.comment).note.is_empty())
        .filter(|&at| !Comment::of(&held.postings[at].comment).note.is_empty());
    let mut lines: Vec<(usize, Filled)> = Vec::new();
    match old_place {
        Some(at) => {
            let note = Comment {
                note: theirs.note.clone(),
                tags: Vec::new(),
            };
            let filled = fill(&held.postings[at].comment, &note, &said);
            lines.push((at, filled));
        }
        None => {
            let filled = fill(&held.comment, &theirs, &said);
            found.report(&filled, None);
            if let Some(line) = filled.line {
                found.ops.push(EditOp::SetHeaderComment(line));
            }
        }
    }
    for (leg, posting) in file.postings.iter().enumerate() {
        let theirs = Comment::of(&posting.comment);
        if theirs.is_empty() {
            continue;
        }
        let Some(at) = pairs[leg] else {
            // There is no such line any more: a person has changed the entry.
            found.kept.extend(theirs.details(Some(leg)));
            continue;
        };
        let held = lines
            .iter()
            .find(|(line, _)| *line == at)
            .and_then(|(_, filled)| filled.line.as_deref())
            .map_or_else(
                || held.postings[at].comment.clone(),
                |line| with_first_line(&held.postings[at].comment, line),
            );
        lines.push((at, fill(&held, &theirs, &said)));
    }
    for (at, filled) in &lines {
        found.report(filled, Some(*at));
        if let Some(line) = &filled.line {
            let comment = with_first_line(&held.postings[*at].comment, line);
            found.ops.push(EditOp::SetPostingComment {
                posting: *at,
                comment: Some(comment),
            });
        }
    }
    found
}

/// `held`'s comment with `file`'s note in it, when it has none.
#[must_use]
pub fn with_note(held: &Transaction, file: &Transaction) -> String {
    let theirs = Comment::of(&file.comment);
    match fill(&held.comment, &theirs, &Written::of(&[held])).line {
        Some(line) => with_first_line(&held.comment, &line),
        None => held.comment.clone(),
    }
}

impl Missing {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.added.is_empty()
    }

    fn report(&mut self, filled: &Filled, posting: Option<usize>) {
        let of = |details: &[Detail]| -> Vec<Detail> {
            let details = details.iter().cloned();
            details.map(|detail| Detail { posting, ..detail }).collect()
        };
        self.added.extend(of(&filled.added));
        self.kept.extend(of(&filled.kept));
    }
}

/// A comment's own text, and its tags. The `id:` an importer writes is neither.
#[derive(Debug, Default)]
struct Comment {
    note: String,
    tags: Vec<(String, String)>,
}

impl Comment {
    fn of(comment: &str) -> Self {
        let mut found = Self::default();
        let mut notes = Vec::new();
        for line in comment.lines() {
            let mut text: Vec<&str> = Vec::new();
            for segment in line.split(',') {
                match tag_name_span(segment) {
                    // A web address isn't one, whatever it reads as.
                    Some(name) if !segment[name.end..].starts_with("://") => {
                        let before = &segment[..name.start];
                        if !before.trim().is_empty() {
                            text.push(before);
                        }
                        let value = segment[name.end + 1..].trim().to_string();
                        if segment[name.clone()] != *ID_TAG {
                            found.tags.push((segment[name].to_string(), value));
                        }
                    }
                    _ => text.push(segment),
                }
            }
            let text = text.join(",");
            let text = text.trim();
            if !text.is_empty() {
                notes.push(text.to_string());
            }
        }
        found.note = notes.join("\n");
        found
    }

    fn is_empty(&self) -> bool {
        self.note.is_empty() && self.tags.is_empty()
    }

    fn details(&self, posting: Option<usize>) -> Vec<Detail> {
        let note = (!self.note.is_empty()).then(|| Detail {
            kind: DetailKind::Note,
            text: self.note.clone(),
            posting,
        });
        let tags = self.tags.iter().map(|(name, value)| Detail {
            posting,
            ..tag_detail(name, value)
        });
        note.into_iter().chain(tags).collect()
    }
}

fn tag_detail(name: &str, value: &str) -> Detail {
    let class = name == "class";
    Detail {
        kind: if class {
            DetailKind::Class
        } else {
            DetailKind::Tag
        },
        text: if class {
            value.to_string()
        } else {
            format!("{name}: {value}")
        },
        posting: None,
    }
}

/// What [`fill`] makes of one comment.
#[derive(Debug, Default)]
struct Filled {
    /// The comment's first line, when it changes.
    line: Option<String>,
    added: Vec<Detail>,
    kept: Vec<Detail>,
}

/// What stands between two notes in one comment.
const BETWEEN: &str = " / ";

/// Give the comment `held` what `theirs` has and it lacks. `said` is everything
/// its entry says anywhere.
fn fill(held: &str, theirs: &Comment, said: &Written) -> Filled {
    let mut filled = Filled::default();
    let first = held.lines().next().unwrap_or_default().trim();
    let mut line = first.to_string();
    let own = Comment::of(held);
    let is_said = |note: &str| said.says(note) || note.split(BETWEEN).all(|part| said.says(part));
    if !theirs.note.is_empty() && !is_said(&theirs.note) {
        let detail = |text: &str| Detail {
            kind: DetailKind::Note,
            text: text.to_string(),
            posting: None,
        };
        let begun = theirs
            .note
            .strip_prefix(own.note.as_str())
            .filter(|rest| rest.starts_with(BETWEEN) && !own.note.is_empty());
        if own.note.is_empty() {
            line = joined(&theirs.note, &line);
            filled.added.push(detail(&theirs.note));
        } else if let Some(rest) = begun
            && let Some(at) = line.find(own.note.as_str())
        {
            line.insert_str(at + own.note.len(), rest);
            filled.added.push(detail(&rest[BETWEEN.len()..]));
        } else {
            filled.kept.push(detail(&theirs.note));
        }
    }
    let mut names: Vec<&str> = theirs.tags.iter().map(|(name, _)| name.as_str()).collect();
    names.dedup();
    for name in names {
        let values = |tags: &[(String, String)]| -> Vec<String> {
            let tags = tags.iter().filter(|(tag, _)| tag == name);
            tags.map(|(_, value)| value.clone()).collect()
        };
        let (theirs, own) = (values(&theirs.tags), values(&own.tags));
        // Two classes were once read as one.
        if own.join(":") == theirs.join(":") {
            continue;
        }
        let lacks = theirs.iter().filter(|value| !own.contains(value));
        let lacks = lacks.map(|value| tag_detail(name, value));
        if own.iter().all(|value| theirs.contains(value)) {
            for value in theirs.iter().filter(|value| !own.contains(value)) {
                line = joined(&line, &format!("{name}: {value}"));
            }
            filled.added.extend(lacks);
        } else {
            filled.kept.extend(lacks);
        }
    }
    filled.line = (line != first).then_some(line);
    filled
}

/// Two parts of a comment on one line.
fn joined(before: &str, after: &str) -> String {
    if before.is_empty() || after.is_empty() {
        format!("{before}{after}")
    } else {
        format!("{before}, {after}")
    }
}

/// `comment` with `line` for its first line.
fn with_first_line(comment: &str, line: &str) -> String {
    let below = comment.split_once('\n').map_or("", |(_, below)| below);
    format!("{line}\n{below}")
}

/// Which posting of `to` each posting of `from` is: the one with the same
/// account and amount, each of `to` once. With `moved` it may also have gone to
/// another account.
#[must_use]
pub fn pair_postings(from: &[Posting], to: &[Posting], moved: bool) -> Vec<Option<usize>> {
    let same_amounts = |a: &Posting, b: &Posting| {
        a.amounts.len() == b.amounts.len()
            && a.amounts
                .iter()
                .zip(&b.amounts)
                .all(|(a, b)| a.commodity == b.commodity && a.quantity == b.quantity)
    };
    let mut pairs: Vec<Option<usize>> = vec![None; from.len()];
    let mut left: Vec<usize> = (0..to.len()).collect();
    let mut pair = |matches: &dyn Fn(&Posting, &Posting) -> bool| {
        for (posting, found) in from.iter().zip(&mut pairs) {
            if found.is_none()
                && let Some(at) = left.iter().position(|&at| matches(posting, &to[at]))
            {
                *found = Some(left.remove(at));
            }
        }
    };
    pair(&|a, b| a.account == b.account && same_amounts(a, b));
    if moved {
        pair(&same_amounts);
    }
    pairs
}

#[cfg(test)]
#[path = "details_tests.rs"]
mod tests;
