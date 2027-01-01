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

use std::collections::BTreeSet;

use super::audit::Written;
use crate::decimal::Dec;
use crate::edit::EditOp;
use crate::model::{Posting, Tindex, Transaction};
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
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Detail {
    pub kind: DetailKind,
    /// The note, the number, or the tag's value. Any other tag has its name in
    /// front: `customer: Acme`.
    pub text: String,
    /// The account of the line it is about, and `None` for the entry. A line the
    /// entry hasn't got has the account the file gives it.
    pub account: Option<String>,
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
            account: None,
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
    let summed = summed_postings(&file.postings, &held.postings, &pairs);
    for (leg, posting) in file.postings.iter().enumerate() {
        let account = &posting.account.0;
        let mut theirs = Comment::of(&posting.comment);
        // The day of the line, not what is said of it.
        theirs.tags.retain(|(name, _)| name != "date");
        let together = summed.iter().find(|(_, legs)| legs.contains(&leg));
        let (at, theirs) = match (pairs[leg], together) {
            (None, Some((at, legs))) if legs[0] == leg => {
                let comments = legs.iter().map(|&leg| &file.postings[leg].comment);
                let comments = comments.map(|comment| Comment::of(comment));
                (Some(*at), Comment::together(comments))
            }
            (None, Some(_)) => continue,
            (at, _) => (at, theirs),
        };
        if theirs.is_empty() {
            continue;
        }
        let Some(at) = at else {
            // There is no such line any more: a person has changed the entry.
            found.kept.extend(theirs.details(account));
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
        found.report(filled, Some(&held.postings[*at].account.0));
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

/// What `side`, one side of a transfer that is a line of another entry, says of
/// it: its notes, its tags, and its number where `is_numbered` doesn't say that
/// is there. Not the days of its lines: each of those is for one account.
fn of_side(side: &Transaction, is_numbered: impl Fn(&str) -> bool) -> Comment {
    let number = (!side.code.is_empty() && !is_numbered(&side.code)).then(|| Comment {
        note: format!("No. {}", side.code),
        tags: Vec::new(),
    });
    let lines = side.postings.iter().map(|posting| &posting.comment);
    let comments = [&side.comment].into_iter().chain(lines);
    let comments = comments.map(|comment| Comment::of(comment));
    let mut said = Comment::together(comments.chain(number));
    said.tags
        .retain(|(name, _)| name != "date" && name != "date2");
    said
}

/// The comment of `held`'s posting `line`, with what `side`, the other side of
/// that transfer, says and `held` doesn't.
#[must_use]
pub fn with_side(held: &Transaction, line: usize, side: &Transaction) -> String {
    let said = Written::of(&[held]);
    let own = &held.postings[line].comment;
    let theirs = of_side(side, |number| said.has_code(number));
    let notes = theirs.note.split(BETWEEN).filter(|note| !said.says(note));
    let own_tags = Comment::of(own).tags;
    // An entry can be of several classes. Of anything else, it says what it says.
    let has = |name: &str, value: &str| {
        let mut own = own_tags.iter().filter(|(tag, _)| tag == name);
        own.any(|(_, own)| name != "class" || own == value)
    };
    let theirs = Comment {
        note: notes.collect::<Vec<_>>().join(BETWEEN),
        tags: theirs
            .tags
            .into_iter()
            .filter(|(name, value)| !has(name, value))
            .collect(),
    };
    with_first_line(own, &with_comment(own, &theirs))
}

/// `own`, a comment, with what `more`, another one, says as well. Its notes come
/// after the notes that are there, each still a note by itself, and nothing is
/// said twice.
#[must_use]
pub fn both(own: &str, more: &str) -> String {
    let (first, below) = more.split_once('\n').unwrap_or((more, ""));
    let mut theirs = Comment::of(first);
    let ours = Comment::of(own);
    let is_said = |note: &str| ours.note.split(BETWEEN).any(|own| own == note);
    let notes = theirs.note.split(BETWEEN).filter(|note| !is_said(note));
    theirs.note = notes.collect::<Vec<_>>().join(BETWEEN);
    theirs.tags.retain(|tag| !ours.tags.contains(tag));
    let own_below = own.split_once('\n').map_or("", |(_, below)| below);
    let below = [own_below, below].map(str::trim_end);
    let below = below.into_iter().filter(|text| !text.is_empty());
    let text = below.fold(with_comment(own, &theirs), |text, below| {
        format!("{text}\n{below}")
    });
    if text.is_empty() {
        text
    } else {
        format!("{text}\n")
    }
}

/// Where `note`, the note of a comment's first line, ends in it. A tag can say the
/// same, so that is only at its start or its end.
fn end_of(line: &str, note: &str) -> Option<usize> {
    match note {
        "" => None,
        note if line.starts_with(note) => Some(note.len()),
        note if line.ends_with(note) => Some(line.len()),
        _ => None,
    }
}

/// The first line of `own`, a comment, with `theirs` in it.
fn with_comment(own: &str, theirs: &Comment) -> String {
    let first = own.lines().next().unwrap_or_default().trim();
    let before = Comment::of(first).note;
    // After the note that is there, and before the tags.
    let text = match end_of(first, &before) {
        _ if theirs.note.is_empty() => first.to_string(),
        Some(at) => {
            let (note, tags) = first.split_at(at);
            format!("{note}{BETWEEN}{}{tags}", theirs.note)
        }
        _ => joined(&theirs.note, first),
    };
    theirs.tags.iter().fold(text, |text, (name, value)| {
        joined(&text, &format!("{name}: {value}"))
    })
}

/// `file` with what `side`, the other side of its transfer `line`, says as well.
pub fn say_side(file: &mut Transaction, line: usize, side: &Transaction) {
    let own = Comment::of(&file.postings[line].comment);
    let code = &file.code;
    let all = Comment::together([own, of_side(side, |number| number == code)].into_iter());
    let tags = all
        .tags
        .iter()
        .map(|(name, value)| format!("{name}: {value}"));
    file.postings[line].comment = tags.fold(all.note, |line, tag| joined(&line, &tag));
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

/// An entry of the journal, and what its file says that it doesn't.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    /// The ids of what the file has of it.
    pub ids: Vec<String>,
    pub index: Tindex,
    pub missing: Missing,
    /// False when Ledgeline doesn't change its file.
    pub editable: bool,
}

impl Found {
    /// Whether filling in changes it.
    #[must_use]
    pub fn is_filled(&self) -> bool {
        self.editable && !self.missing.is_empty()
    }
}

/// A [`Found`] as a person reads it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Listed {
    pub index: u32,
    pub date: String,
    pub description: String,
    pub added: Vec<ListedDetail>,
    /// What the file says and the entry, having something else there, doesn't
    /// get.
    pub kept: Vec<ListedDetail>,
    pub editable: bool,
}

/// A [`Detail`] as a person reads it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ListedDetail {
    pub kind: DetailKind,
    pub text: String,
    /// The account of the line it is about; `None` for the entry.
    pub account: Option<String>,
}

impl Found {
    /// This as a line of a list. `entry` is the one it is about, and `reported`
    /// makes text fit to send.
    #[must_use]
    pub fn listed(&self, entry: &Transaction, reported: &dyn Fn(&str) -> String) -> Listed {
        let detail = |detail: &Detail| ListedDetail {
            kind: detail.kind,
            text: reported(&detail.text),
            account: detail.account.as_deref().map(reported),
        };
        Listed {
            index: self.index.0,
            date: entry.date.clone(),
            description: reported(&entry.description),
            added: self.missing.added.iter().map(detail).collect(),
            kept: self.missing.kept.iter().map(detail).collect(),
            editable: self.editable,
        }
    }
}

/// What filling in changes, or changed, counted.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Counts {
    /// Entries that get a note, a number, a class or a tag.
    pub entries: usize,
    pub notes: usize,
    pub check_numbers: usize,
    pub classes: usize,
    pub tags: usize,
    /// Notes, numbers and tags of the file that are left out, because the
    /// entry has something else there.
    pub kept: usize,
    /// Entries that would gain something and are in a file Ledgeline doesn't
    /// change.
    pub not_editable: usize,
}

impl Counts {
    #[must_use]
    pub fn of(found: &[Found]) -> Self {
        let mut counts = Self::default();
        for entry in found {
            counts.kept += entry.missing.kept.len();
            if !entry.is_filled() {
                counts.not_editable += usize::from(!entry.missing.is_empty());
                continue;
            }
            counts.entries += 1;
            for detail in &entry.missing.added {
                *counts.of_kind(detail.kind) += 1;
            }
        }
        counts
    }

    fn of_kind(&mut self, kind: DetailKind) -> &mut usize {
        match kind {
            DetailKind::Note => &mut self.notes,
            DetailKind::CheckNumber => &mut self.check_numbers,
            DetailKind::Class => &mut self.classes,
            DetailKind::Tag => &mut self.tags,
        }
    }

    /// What is added, in words, or `None` when nothing is.
    #[must_use]
    pub fn added(&self, done: bool) -> Option<String> {
        let parts: Vec<String> = [
            counted(self.notes, "note", "notes"),
            counted(self.check_numbers, "check number", "check numbers"),
            counted(self.classes, "class", "classes"),
            counted(self.tags, "tag", "tags"),
        ]
        .into_iter()
        .flatten()
        .collect();
        let verb = if done { "added" } else { "would be added" };
        let entries = counted(self.entries, "entry", "entries")?;
        Some(format!("{} {verb} to {entries}", parts.join(", ")))
    }

    /// What is not, and why.
    #[must_use]
    pub fn left(&self) -> Vec<String> {
        let kept = counted(self.kept, "note, number or tag", "notes, numbers or tags");
        let kept =
            kept.map(|kept| format!("{kept} left out, because the entry has something else there"));
        let entries = counted(self.not_editable, "entry", "entries");
        let entries = entries.map(|entries| {
            format!("{entries} left alone, because Ledgeline doesn't change the file")
        });
        kept.into_iter().chain(entries).collect()
    }
}

/// `3 notes`, or `None` for none.
#[must_use]
pub fn counted(count: usize, one: &str, many: &str) -> Option<String> {
    (count > 0).then(|| format!("{count} {}", if count == 1 { one } else { many }))
}

impl Missing {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.added.is_empty()
    }

    fn report(&mut self, filled: &Filled, account: Option<&str>) {
        let of = |details: &[Detail]| -> Vec<Detail> {
            let details = details.iter().cloned();
            let on = |detail| Detail {
                account: account.map(str::to_string),
                ..detail
            };
            details.map(on).collect()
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
        // A comment is filled in on its first line, so a note is one line.
        found.note = notes.join(BETWEEN);
        found
    }

    /// Several lines' comments as one, each thing said once.
    fn together(comments: impl Iterator<Item = Self>) -> Self {
        let mut all = Self::default();
        let mut notes: Vec<String> = Vec::new();
        for comment in comments {
            let parts = comment.note.split(BETWEEN).filter(|part| !part.is_empty());
            for part in parts {
                if !notes.iter().any(|note| note == part) {
                    notes.push(part.to_string());
                }
            }
            for tag in comment.tags {
                if !all.tags.contains(&tag) {
                    all.tags.push(tag);
                }
            }
        }
        all.note = notes.join(BETWEEN);
        all
    }

    fn is_empty(&self) -> bool {
        self.note.is_empty() && self.tags.is_empty()
    }

    fn details(&self, account: &str) -> Vec<Detail> {
        let note = (!self.note.is_empty()).then(|| Detail {
            kind: DetailKind::Note,
            text: self.note.clone(),
            account: Some(account.to_string()),
        });
        let tags = self.tags.iter().map(|(name, value)| Detail {
            account: Some(account.to_string()),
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
        account: None,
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
            account: None,
        };
        let begun = theirs
            .note
            .strip_prefix(own.note.as_str())
            .filter(|rest| rest.starts_with(BETWEEN) && !own.note.is_empty());
        if own.note.is_empty() {
            // A comma left in front of the tags would end up inside the note.
            let tags = line.trim_start_matches([',', ' ']);
            line = joined(&theirs.note, tags);
            filled.added.push(detail(&theirs.note));
        } else if let Some(rest) = begun
            && let Some(at) = end_of(&line, &own.note)
        {
            line.insert_str(at, rest);
            filled.added.push(detail(&rest[BETWEEN.len()..]));
        } else {
            filled.kept.push(detail(&theirs.note));
        }
    }
    let mut seen = BTreeSet::new();
    let names = theirs.tags.iter().map(|(name, _)| name.as_str());
    for name in names.filter(|name| seen.insert(*name)) {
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

/// The postings of `to` that are several of `from` in one: earlier versions
/// added up an account's lines when they read them as saying the same. `pairs`
/// is what [`pair_postings`] found.
fn summed_postings(
    from: &[Posting],
    to: &[Posting],
    pairs: &[Option<usize>],
) -> Vec<(usize, Vec<usize>)> {
    let taken = |at: &usize| pairs.contains(&Some(*at));
    (0..to.len())
        .filter(|at| !taken(at))
        .filter_map(|at| {
            let [whole] = to[at].amounts.as_slice() else {
                return None;
            };
            let legs: Vec<usize> = (0..from.len())
                .filter(|&leg| pairs[leg].is_none() && from[leg].account == to[at].account)
                .collect();
            let sum = legs.iter().try_fold(Dec::zero(), |sum, &leg| {
                let [part] = from[leg].amounts.as_slice() else {
                    return None;
                };
                let same = part.commodity == whole.commodity;
                same.then(|| sum.add(part.quantity).ok()).flatten()
            });
            (legs.len() > 1 && sum == Some(whole.quantity)).then_some((at, legs))
        })
        .collect()
}

#[cfg(test)]
#[path = "details_tests.rs"]
mod tests;
