//! Did everything in the file arrive?
//!
//! A reader that loses a note doesn't know it did, so it can't be the one to
//! say. [`count_qif`] goes through the file's own lines with code of its own
//! and shares nothing with [`crate::qif`]. [`check`] then looks for each thing
//! it counted in the journal entry its record became, as that entry is
//! written: before an import in the text about to be written, and after one in
//! the files as they were saved. What isn't there is listed with its line.
//!
//! # What is compared
//!
//! | In the file                          | In the entry                       |
//! |--------------------------------------|------------------------------------|
//! | a record                             | an entry with the record's id      |
//! | a note (`M`, a split's `E`, the message line of an address, and whatever wrapped below one) | the text, in a comment, or as the description |
//! | a check number (`N`)                 | the code, or `No. 12` in a comment |
//! | a class (after the `/` of `L`, `S`)  | a `class:` tag                     |
//!
//! Text is compared without its spaces, because [`crate::journal_text`] has to
//! add some. It must begin and end where a note does: finding `Ann` inside
//! `Lunch with Ann` proves nothing. Two lines of one record with the same note
//! are one note, as the writer can add them up into one posting.
//!
//! # What is explained
//!
//! A record in [`QbJournal::problems`] was skipped, and says so there. The
//! second copy of a transfer is in the entry that has the first. A line the
//! reader says it didn't use ([`QbJournal::ignored`]) is listed as left out. A
//! line that is none of these, and is nowhere in the entry, is missing.

use crate::model::{Posting, Transaction};
use crate::qb_journal::{IgnoredLines, QbJournal};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

/// How many missing things are listed. All of them are counted.
pub(super) const LISTED: usize = 200;

/// A file's lines, as counted without its reader.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct RawFile {
    pub records: Vec<RawRecord>,
}

/// One transaction's lines.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RawRecord {
    /// Its first and last line, 1-based.
    pub first: usize,
    pub last: usize,
    /// As written.
    pub date: String,
    pub payee: String,
    /// The section it is in, when that is one no reader here knows.
    pub unread_section: Option<String>,
    /// An investment's `N` says what was done, not a check number.
    pub investment: bool,
    pub notes: Vec<RawText>,
    pub numbers: Vec<RawText>,
    pub classes: Vec<RawText>,
    /// Lines that are part of no field above, and that say something: each is
    /// in the entry or is left out.
    pub others: Vec<RawText>,
    /// Lines that say the same field again, and differently. One of each group
    /// is the field, and the count can't tell which: a second `L` can be
    /// `Lunch`, the rest of a note.
    pub repeated: Vec<Vec<RawText>>,
}

/// One line, or what one says.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RawText {
    pub line: usize,
    /// Without the letter that says what the line is.
    pub text: String,
    /// The whole line.
    pub whole: String,
    /// It can be the rest of a note above it. If the whole line is in the
    /// entry, it was.
    pub may_wrap: bool,
}

/// What a [`Missing`] thing is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Part {
    Transaction,
    Note,
    CheckNumber,
    Class,
    /// A line of a record that nothing accounts for.
    Line,
}

impl Part {
    /// `1 note`, `2 check numbers`.
    #[must_use]
    pub fn counted(self, count: usize) -> String {
        let (one, many) = match self {
            Self::Transaction => ("transaction", "transactions"),
            Self::Note => ("note", "notes"),
            Self::CheckNumber => ("check number", "check numbers"),
            Self::Class => ("class or tag", "classes and tags"),
            Self::Line => ("line", "lines"),
        };
        format!("{count} {}", if count == 1 { one } else { many })
    }
}

/// Something in the file that isn't in the books.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Missing {
    pub part: Part,
    /// Where it is in the file, 1-based.
    pub line: usize,
    pub text: String,
    /// The record's date and payee as the file has them.
    pub date: String,
    pub payee: String,
    /// The entry it should be in, if there is one.
    pub id: Option<String>,
    /// That entry was in the books already, and this import leaves it alone.
    pub earlier: bool,
}

/// One kind of thing, counted. `in_file` is the sum of the others.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Tally {
    pub in_file: usize,
    /// In an entry of its own.
    pub in_books: usize,
    /// The other half of a transfer another record has already: only
    /// transactions. Its notes and numbers are looked for in that entry.
    pub joined: usize,
    /// In a record that couldn't be read.
    pub skipped: usize,
    pub missing: usize,
}

/// Why some lines aren't used.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Reason {
    /// A payee's postal address.
    Address,
    /// A section that holds no transactions, such as saved payees or prices.
    Section,
    /// The format defines it, and a journal has no place for it.
    NoPlace,
    /// Nothing says what it is.
    Unknown,
}

/// Lines of one kind that aren't in the books, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LeftOut {
    #[serde(flatten)]
    pub lines: IgnoredLines,
    pub reason: Reason,
}

/// The comparison of a file with the books.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Check {
    pub transactions: Tally,
    pub notes: Tally,
    pub check_numbers: Tally,
    pub classes: Tally,
    /// Everything that should be there and isn't, in file order, up to
    /// [`LISTED`].
    pub missing: Vec<Missing>,
    pub missing_total: usize,
    /// How many of those are in entries that were in the books already.
    pub missing_earlier: usize,
    pub left_out: Vec<LeftOut>,
}

impl Check {
    /// Is everything in the books, apart from what is skipped or left out and
    /// says so?
    #[must_use]
    pub fn is_complete(&self) -> bool {
        self.missing_total == 0
    }
}

/// Entries by their id.
#[derive(Debug, Default)]
pub struct Entries<'a> {
    by_id: HashMap<&'a str, Vec<&'a Transaction>>,
}

impl<'a> Entries<'a> {
    #[must_use]
    pub fn new(transactions: impl IntoIterator<Item = &'a Transaction>) -> Self {
        let mut by_id: HashMap<&str, Vec<&Transaction>> = HashMap::new();
        for txn in transactions {
            for (_, id) in txn.tags.iter().filter(|(name, _)| name == "id") {
                by_id.entry(id.trim()).or_default().push(txn);
            }
        }
        Self { by_id }
    }
}

impl Check {
    /// The whole comparison in words, a line each. `saved` says whether the
    /// entries are in the books or about to be.
    #[must_use]
    pub fn report(&self, saved: bool) -> Vec<String> {
        let rows = [
            (Part::Transaction, &self.transactions),
            (Part::Note, &self.notes),
            (Part::CheckNumber, &self.check_numbers),
            (Part::Class, &self.classes),
        ];
        let mut lines: Vec<String> = rows
            .into_iter()
            .filter(|(part, tally)| *part == Part::Transaction || tally.in_file > 0)
            .map(|(part, tally)| tally.sentence(part, saved))
            .collect();
        lines.extend(self.left_out.iter().map(|left| {
            let count = left.lines.lines.len();
            format!(
                "not used: {}, {}",
                Part::Line.counted(count),
                left.describe()
            )
        }));
        lines.extend(self.missing_report());
        lines
    }

    /// What is missing, a line each, under a line that counts it. Empty when
    /// nothing is.
    #[must_use]
    pub fn missing_report(&self) -> Vec<String> {
        if self.is_complete() {
            return Vec::new();
        }
        let mut lines = vec![format!("missing: {}", self.missing_total)];
        lines.extend(self.missing.iter().map(|missing| format!("  {missing}")));
        if self.missing_total > self.missing.len() {
            let more = self.missing_total - self.missing.len();
            lines.push(format!("  and {more} more"));
        }
        if self.missing_earlier > 0 {
            lines.push(format!(
                "  {} of these are in entries imported before, which are left as they are",
                self.missing_earlier
            ));
        }
        lines
    }
}

impl Tally {
    fn sentence(&self, part: Part, saved: bool) -> String {
        let place = if saved {
            "in the books"
        } else {
            "to go in the books"
        };
        let mut said = Vec::new();
        if self.in_books == self.in_file {
            said.push(if self.in_file == 1 {
                "it is".to_string()
            } else {
                "all".to_string()
            });
            said[0].push_str(&format!(" {place}"));
        } else {
            said.push(format!("{} {place}", self.in_books));
        }
        for (count, what) in [
            (self.joined, "joined with the other half of a transfer"),
            (self.skipped, "in records that can't be read"),
            (self.missing, "missing"),
        ] {
            if count > 0 {
                said.push(format!("{count} {what}"));
            }
        }
        format!("{}: {}", part.counted(self.in_file), said.join(", "))
    }
}

impl std::fmt::Display for Missing {
    /// `line 12 (1/5/26, Ann): note "For the roof"`
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let about = [&self.date, &self.payee].map(String::as_str);
        let about: Vec<&str> = about.into_iter().filter(|text| !text.is_empty()).collect();
        write!(f, "line {} ({}): ", self.line, about.join(", "))?;
        match (self.part, self.text.is_empty()) {
            (Part::Transaction, true) => write!(f, "the whole transaction"),
            (Part::Transaction, false) => {
                write!(
                    f,
                    "the whole transaction, in a section Ledgeline doesn't read: {}",
                    self.text
                )
            }
            (Part::Note, _) => write!(f, "note {:?}", self.text),
            (Part::CheckNumber, _) => write!(f, "check number {}", self.text),
            (Part::Class, _) => write!(f, "class or tag {}", self.text),
            (Part::Line, _) => write!(f, "{:?}", self.text),
        }
    }
}

impl LeftOut {
    /// What the lines are and where: `payees' addresses in !Type:Bank`.
    #[must_use]
    pub fn describe(&self) -> String {
        let IgnoredLines { section, code, .. } = &self.lines;
        let what = match self.reason {
            Reason::Address => "payees' addresses".to_string(),
            Reason::Section => return format!("{section}, which holds no transactions"),
            Reason::NoPlace => format!("{code:?}, which a journal has no place for"),
            Reason::Unknown => format!("{code:?}, which isn't part of the format"),
        };
        format!("{what}, in {section}")
    }
}

/// What to know about some entries, by their ids.
#[derive(Debug, Default)]
pub struct Known<'a> {
    /// They were in the books before, and stay as they are.
    pub earlier: HashSet<&'a str>,
    /// The user changed them while reviewing the import. What isn't in one is
    /// what they chose to leave out.
    pub edited: HashSet<&'a str>,
}

/// Compare what `parsed`'s file holds with `entries`.
///
/// `None` for a source whose lines aren't counted.
#[must_use]
pub fn check(parsed: &QbJournal, entries: &Entries<'_>, known: &Known<'_>) -> Option<Check> {
    let raw = parsed.raw.as_ref()?;
    let places: HashMap<usize, (&str, bool)> = parsed
        .places
        .iter()
        .map(|place| (place.line, (place.id.as_str(), place.copy)))
        .collect();
    let mut problem_lines: Vec<usize> = parsed.problems.iter().map(|p| p.line).collect();
    problem_lines.sort_unstable();
    let ignored: HashSet<usize> = parsed
        .ignored
        .iter()
        .flat_map(|lines| lines.lines.iter().copied())
        .collect();

    let mut tallies = Tallies::default();
    let mut missing: Vec<Missing> = Vec::new();
    for record in &raw.records {
        let place = places.get(&record.first).copied();
        let written = place.and_then(|(id, _)| entries.by_id.get(id));
        let mut numbers = record.numbers.clone();
        let mut classes = record.classes.clone();
        let mut others = record.others.clone();
        let said = written.map(|entries| Written::of(entries));
        for group in &record.repeated {
            // Two lines that agree are explained by what became of one.
            let explained: HashSet<String> = group
                .iter()
                .filter(|line| {
                    let in_a_note = |said: &Written| said.is_in_a_note(line);
                    ignored.contains(&line.line) || said.as_ref().is_some_and(in_a_note)
                })
                .map(|line| same_value(&line.text))
                .collect();
            let mut seen = explained;
            let mut left: Vec<&RawText> = group
                .iter()
                .filter(|line| seen.insert(same_value(&line.text)))
                .collect();
            let Some(field) = left.pop().or(group.last()) else {
                continue;
            };
            others.extend(left.into_iter().cloned());
            match field.whole.chars().next() {
                Some('N') if !record.investment => numbers.push(field.clone()),
                Some('L') => classes.extend(class_in(field)),
                _ => {}
            }
        }
        let parts = [
            (Part::Note, &record.notes),
            (Part::CheckNumber, &numbers),
            (Part::Class, &classes),
            (Part::Line, &others),
        ];
        let lost = |part: Part, line: usize, text: &str| Missing {
            part,
            line,
            text: text.to_string(),
            date: record.date.clone(),
            payee: record.payee.clone(),
            id: place.map(|(id, _)| id.to_string()),
            earlier: place.is_some_and(|(id, _)| known.earlier.contains(id)),
        };

        let transactions = tallies.of(Part::Transaction);
        transactions.in_file += 1;
        let Some(said) = said else {
            let at = problem_lines.partition_point(|line| *line < record.first);
            let skipped = problem_lines
                .get(at)
                .is_some_and(|line| *line <= record.last);
            for (part, texts) in parts.into_iter().filter(|(part, _)| *part != Part::Line) {
                let tally = tallies.of(part);
                tally.in_file += texts.len();
                *(if skipped {
                    &mut tally.skipped
                } else {
                    &mut tally.missing
                }) += texts.len();
            }
            let transactions = tallies.of(Part::Transaction);
            if skipped {
                transactions.skipped += 1;
            } else {
                transactions.missing += 1;
                let why = record.unread_section.as_deref().unwrap_or_default();
                missing.push(lost(Part::Transaction, record.first, why));
                // The notes are the part of a lost record that can't be had
                // from the bank again, so they are named as well.
                missing.extend(
                    record
                        .notes
                        .iter()
                        .map(|n| lost(Part::Note, n.line, &n.text)),
                );
            }
            continue;
        };
        if place.is_some_and(|(_, copy)| copy) {
            transactions.joined += 1;
        } else {
            transactions.in_books += 1;
        }

        if parts.iter().all(|(_, texts)| texts.is_empty()) {
            continue;
        }
        let is_edited = place.is_some_and(|(id, _)| known.edited.contains(id));
        for (part, texts) in parts {
            for text in texts {
                let there = is_edited
                    || match part {
                        Part::Note => said.has_note(text),
                        Part::CheckNumber => said.has_number(text),
                        Part::Class => said.has_class(text),
                        Part::Line => said.has_whole(text) || ignored.contains(&text.line),
                        Part::Transaction => true,
                    };
                if part == Part::Line {
                    if !there {
                        missing.push(lost(part, text.line, &text.whole));
                    }
                    continue;
                }
                let tally = tallies.of(part);
                tally.in_file += 1;
                if there {
                    tally.in_books += 1;
                } else {
                    tally.missing += 1;
                    missing.push(lost(part, text.line, &text.text));
                }
            }
        }
    }
    missing.sort_by_key(|missing| missing.line);
    let missing_total = missing.len();
    let missing_earlier = missing.iter().filter(|missing| missing.earlier).count();
    missing.truncate(LISTED);
    let left_out = parsed.ignored.iter().map(|lines| LeftOut {
        reason: reason(lines),
        lines: lines.clone(),
    });
    Some(Check {
        transactions: tallies.transactions,
        notes: tallies.notes,
        check_numbers: tallies.check_numbers,
        classes: tallies.classes,
        missing,
        missing_total,
        missing_earlier,
        left_out: left_out.collect(),
    })
}

#[derive(Default)]
struct Tallies {
    transactions: Tally,
    notes: Tally,
    check_numbers: Tally,
    classes: Tally,
    /// Lines aren't shown as a row of their own.
    lines: Tally,
}

impl Tallies {
    fn of(&mut self, part: Part) -> &mut Tally {
        match part {
            Part::Transaction => &mut self.transactions,
            Part::Note => &mut self.notes,
            Part::CheckNumber => &mut self.check_numbers,
            Part::Class => &mut self.classes,
            Part::Line => &mut self.lines,
        }
    }
}

fn reason(lines: &IgnoredLines) -> Reason {
    match (Section::of(&lines.section), lines.code) {
        (Some(Section::Register { .. }), 'A') => Reason::Address,
        (Some(Section::Register { .. }), '%' | 'F' | 'X' | '0'..='9') => Reason::NoPlace,
        (Some(Section::List), code) if code.is_ascii_graphic() => Reason::NoPlace,
        (Some(Section::Saved | Section::Unknown), _) => Reason::Section,
        _ => Reason::Unknown,
    }
}

// ---------------------------------------------------------------------------
// What an entry says
// ---------------------------------------------------------------------------

/// Text with everything a journal may add to it, or take from it, gone: spaces,
/// control characters, and the difference between `;` and `,`.
#[derive(Debug, Default)]
struct Squeezed {
    text: String,
    /// The places in `text` where a note can begin or end.
    edges: Vec<usize>,
}

pub(super) fn squeeze(text: &str) -> String {
    let kept = text.chars().filter(|c| !is_blank(*c));
    kept.map(|c| if c == ';' { ',' } else { c }).collect()
}

/// Takes no room on the page.
fn is_blank(c: char) -> bool {
    c.is_whitespace()
        || c.is_control()
        || matches!(
            c,
            '\u{ad}'
                | '\u{34f}'
                | '\u{61c}'
                | '\u{180e}'
                | '\u{200b}'..='\u{200f}'
                | '\u{202a}'..='\u{202e}'
                | '\u{2060}'..='\u{206f}'
                | '\u{fe00}'..='\u{fe0f}'
                | '\u{feff}'
                | '\u{fff9}'..='\u{fffd}'
        )
}

/// What the importers put between two notes, or after one.
const JOINTS: [&str; 4] = [" / ", " — ", " (QIF action", "\n"];

impl Squeezed {
    /// Add a comment. A note in it can begin or end where it does, at each of
    /// [`JOINTS`], and before a tag.
    fn add(&mut self, comment: &str, tags: &[(String, String)]) {
        // Not `match_indices`: of a note that is itself a `/`, the first joint
        // it finds takes the space the second one begins with.
        let starts = comment
            .char_indices()
            .filter(|(_, c)| matches!(c, ' ' | '\n'));
        let joints = starts.flat_map(|(at, _)| {
            let joints = JOINTS.iter();
            joints.filter_map(move |joint| {
                comment[at..]
                    .starts_with(joint)
                    .then_some([at, at + joint.len()])
            })
        });
        let joints = joints.flatten();
        let tags = tags.iter().flat_map(|(name, _)| {
            comment.match_indices(name.as_str()).filter_map(|(at, _)| {
                let before = comment[..at].trim_end();
                let is_tag = comment[at + name.len()..].starts_with(':')
                    && (before.is_empty() || before.ends_with([',', '\n']));
                is_tag.then(|| before.strip_suffix(',').unwrap_or(before).len())
            })
        });
        let mut cuts: Vec<usize> = joints.chain(tags).chain([comment.len()]).collect();
        cuts.sort_unstable();
        let mut from = 0;
        self.edges.push(self.text.len());
        for cut in cuts {
            self.text.push_str(&squeeze(&comment[from..cut]));
            self.edges.push(self.text.len());
            from = cut;
        }
        // No note runs from the end of one comment into the next.
        self.text.push('\n');
    }

    fn has(&self, note: &str) -> bool {
        self.edges
            .iter()
            .any(|at| self.text[*at..].starts_with(note) && self.edges.contains(&(at + note.len())))
    }
}

/// What the entries of one id say, ready to be searched.
pub(super) struct Written {
    comments: Squeezed,
    descriptions: Vec<String>,
    codes: Vec<String>,
    /// Each `class:` tag, without its commas, which a tag can't hold.
    classes: HashSet<String>,
}

impl Written {
    pub(super) fn of(entries: &[&Transaction]) -> Self {
        let mut comments = Squeezed::default();
        let mut classes = HashSet::new();
        for txn in entries {
            comments.add(&txn.comment, &txn.tags);
            for Posting { comment, tags, .. } in &txn.postings {
                if !comment.is_empty() {
                    comments.add(comment, tags);
                }
            }
            let tags = txn.postings.iter().flat_map(|posting| &posting.tags);
            for (name, value) in txn.tags.iter().chain(tags) {
                if name == "class" {
                    classes.insert(squeeze(value));
                }
            }
        }
        Self {
            comments,
            descriptions: entries
                .iter()
                .map(|txn| squeeze(&txn.description))
                .collect(),
            codes: entries.iter().map(|txn| squeeze(&txn.code)).collect(),
            classes,
        }
    }

    pub(super) fn says(&self, text: &str) -> bool {
        let text = squeeze(text);
        text.is_empty() || self.comments.has(&text) || self.descriptions.contains(&text)
    }

    fn is_in_a_note(&self, text: &RawText) -> bool {
        text.may_wrap && self.has_whole(text)
    }

    fn has_whole(&self, text: &RawText) -> bool {
        self.says(&text.whole)
    }

    fn has_note(&self, text: &RawText) -> bool {
        self.says(&text.text) || self.is_in_a_note(text)
    }

    fn has_number(&self, text: &RawText) -> bool {
        self.has_code(&text.text) || self.is_in_a_note(text)
    }

    /// Whether `number` is a code, or a transfer's other number.
    pub(super) fn has_code(&self, number: &str) -> bool {
        // The code is written without brackets, which would end it.
        let code = squeeze(number).replace(['(', ')'], "");
        code.is_empty()
            || self.codes.contains(&code)
            || self.comments.has(&squeeze(&format!("No. {number}")))
    }

    fn has_class(&self, text: &RawText) -> bool {
        let has = |class: &str| self.classes.contains(&squeeze(class).replace(',', ""));
        // Quicken joins two tags with the `:` it also uses for a subclass.
        has(&text.text) || text.text.split(':').all(has) || self.is_in_a_note(text)
    }
}

// ---------------------------------------------------------------------------
// Counting a QIF file's lines
// ---------------------------------------------------------------------------

/// What the lines below a header are.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Section {
    /// An account's transactions.
    Register { investment: bool },
    /// A list this format defines, of accounts, categories, classes …
    List,
    /// What the program keeps for itself: saved payees, prices, budgets.
    Saved,
    /// Anything else.
    Unknown,
}

impl Section {
    /// `None` for a line that is no header.
    fn of(line: &str) -> Option<Self> {
        let line: String = line.chars().filter(|c| !is_blank(*c)).collect();
        let line = line.to_lowercase();
        if line.starts_with("!account") {
            return Some(Self::List);
        }
        if line.starts_with("!option:") || line.starts_with("!clear:") {
            return Some(Self::Unknown);
        }
        Some(match line.strip_prefix("!type:")? {
            "bank" | "cash" | "ccard" | "otha" | "othl" => Self::Register { investment: false },
            "invst" | "port" => Self::Register { investment: true },
            "cat" | "class" | "tag" | "security" => Self::List,
            "memorized" | "prices" | "budget" => Self::Saved,
            _ => Self::Unknown,
        })
    }
}

/// UTF-8, or the Windows encoding everything older is in.
pub(super) fn decoded(bytes: &[u8]) -> Cow<'_, str> {
    match std::str::from_utf8(bytes) {
        Ok(text) => text.into(),
        Err(_) => encoding_rs::WINDOWS_1252.decode(bytes).0,
    }
}

/// Count what a QIF file's own lines hold.
#[must_use]
pub fn count_qif(bytes: &[u8]) -> RawFile {
    let text = decoded(bytes);
    let mut file = RawFile::default();
    let mut section = Section::Unknown;
    let mut header = String::new();
    let mut lines: Vec<(usize, &str)> = Vec::new();
    let mut finish = |lines: &mut Vec<(usize, &str)>, section: &Section, header: &str| {
        file.records.extend(record(section, header, lines));
        lines.clear();
    };
    for (at, line) in text.split('\n').enumerate() {
        // Very old files end a line with a bare carriage return.
        for line in line.split('\r') {
            let line = visible(line);
            if line == "^" {
                finish(&mut lines, &section, &header);
            } else if let Some(next) = line.starts_with('!').then(|| Section::of(line)).flatten() {
                finish(&mut lines, &section, &header);
                if !is_switch(line) {
                    section = next;
                    header = line.to_string();
                }
            } else if !line.is_empty() {
                lines.push((at + 1, line));
            }
        }
    }
    finish(&mut lines, &section, &header);
    file
}

/// `!Option:AutoSwitch` and `!Clear:AutoSwitch` begin no section.
fn is_switch(line: &str) -> bool {
    let line = squeeze(line).to_lowercase();
    ["!option:autoswitch", "!clear:autoswitch"].contains(&line.as_str())
}

/// A byte order mark in a file that is read as Windows-1252.
const MISREAD_MARK: &str = "ï»¿";

/// `text` without its byte order mark.
pub(super) fn without_mark(text: &str) -> &str {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    text.strip_prefix(MISREAD_MARK).unwrap_or(text)
}

/// `line` from its first character that shows.
fn visible(line: &str) -> &str {
    let mut line = line.trim_matches(is_blank);
    while let Some(rest) = line.strip_prefix(MISREAD_MARK) {
        line = rest.trim_start_matches(is_blank);
    }
    line
}

/// What is above a line.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Below {
    Nothing,
    /// A note, with lines between that can be fields or more of the note.
    Perhaps,
    Note,
}

/// The transaction `lines` are, or `None` when they aren't one.
fn record(section: &Section, header: &str, lines: &[(usize, &str)]) -> Option<RawRecord> {
    let (first, last) = (lines.first()?.0, lines.last()?.0);
    let investment = match section {
        Section::Register { investment } => *investment,
        Section::List | Section::Saved => return None,
        Section::Unknown => {
            let has = |codes: &[char], valid: fn(&str) -> bool| {
                lines.iter().any(|(_, line)| {
                    let (code, value) = split(line);
                    codes.contains(&code) && valid(value)
                })
            };
            if !has(&['D'], is_dated) || !has(&['T', 'U'], is_figure) {
                return None;
            }
            false
        }
    };
    let has_split_amounts = !investment && lines.iter().any(|(_, line)| line.starts_with('$'));
    let fields: Vec<(usize, char, &str, &str)> = lines
        .iter()
        .map(|(at, line)| {
            let (code, value) = split(line);
            (*at, code, value, *line)
        })
        .collect();
    let value_of = |wanted: char| {
        let found = fields
            .iter()
            .find(|(_, code, value, _)| *code == wanted && !value.is_empty());
        found.map_or("", |(_, _, value, _)| *value).to_string()
    };
    let mut record = RawRecord {
        first,
        last,
        date: value_of('D'),
        payee: value_of('P'),
        unread_section: (*section == Section::Unknown).then(|| header.to_string()),
        notes: Vec::new(),
        numbers: Vec::new(),
        classes: Vec::new(),
        others: Vec::new(),
        repeated: Vec::new(),
        investment,
    };
    // A field that says one thing about the record, and the lines that give it.
    let mut single: HashMap<char, Vec<RawText>> = HashMap::new();
    let mut address = 0;
    let mut below = Below::Nothing;
    let mut of_a_split = false;
    for (line, code, value, whole) in fields {
        let above = below;
        let was_below = above != Below::Nothing;
        if above == Below::Note {
            below = Below::Perhaps;
        }
        let entry = |text: &str| RawText {
            line,
            text: text.to_string(),
            whole: whole.to_string(),
            may_wrap: was_below,
        };
        // Under a split's note, an `S` is the next split.
        let starts_split = has_split_amounts || above != Below::Note || of_a_split;
        match code {
            'M' | 'm' => {
                record
                    .notes
                    .extend((!value.is_empty()).then(|| entry(value)));
                below = Below::Note;
                of_a_split = false;
            }
            'E' if starts_split || !investment => {
                record
                    .notes
                    .extend((!value.is_empty()).then(|| entry(value)));
                below = Below::Note;
                of_a_split = true;
            }
            'A' => {
                address += 1;
                match (value.is_empty(), address) {
                    (true, _) => {}
                    (_, 6) => {
                        record.notes.push(entry(value));
                        below = Below::Note;
                    }
                    _ => record.others.push(entry(value)),
                }
            }
            'S' if starts_split => record.classes.extend(class_of(value).map(entry)),
            'L' | 'N' | 'P' | 'D' if !value.is_empty() => {
                single.entry(code).or_default().push(entry(value));
            }
            'T' | 'U' | '$' if is_figure(value) || !was_below => {
                if code != '$' {
                    single.entry(code).or_default().push(entry(value));
                }
            }
            'C' if is_mark(value) => {}
            'Y' if investment => {}
            'I' | 'Q' | 'O' if investment && (is_figure(value) || !was_below) => {}
            'L' | 'N' | 'P' | 'D' | 'S' if value.is_empty() => {}
            // Whatever it is, it is the rest of the note above it.
            _ if above == Below::Note && !is_defined(code, value) => {
                record.notes.push(entry(whole));
                below = Below::Note;
            }
            _ => {
                record.others.push(entry(value));
            }
        }
    }

    for (code, lines) in single {
        let first = same_value(&lines[0].text);
        if lines.iter().any(|line| same_value(&line.text) != first) {
            record.repeated.push(lines);
            continue;
        }
        match code {
            'L' => record.classes.extend(class_in(&lines[0])),
            'N' if !investment => record.numbers.push(lines[0].clone()),
            _ => {}
        }
    }
    // An `L` that repeats the first split's says nothing new.
    let mut seen = HashSet::new();
    record
        .classes
        .retain(|class| seen.insert(squeeze(&class.text)));
    record.repeated.sort_by_key(|lines| lines[0].line);
    Some(record)
}

/// The letter a line begins with, and the rest of it.
fn split(line: &str) -> (char, &str) {
    let mut chars = line.chars();
    let code = chars.next().unwrap_or(' ');
    (code, chars.as_str().trim_matches(is_blank))
}

/// What stands after the `/` of a category or an account in brackets.
fn class_of(value: &str) -> Option<&str> {
    let after = match value.rfind(']') {
        Some(end) if value.starts_with('[') => value[end + 1..].trim_start().strip_prefix('/'),
        _ => value.split_once('/').map(|(_, class)| class),
    };
    after.map(str::trim).filter(|class| !class.is_empty())
}

/// A field's value for telling whether two lines agree: `5` is `5.00`.
fn same_value(value: &str) -> String {
    let value = squeeze(value);
    match value.contains('.') && is_figure(&value) {
        true => value
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_string(),
        false => value,
    }
}

/// The class a category line says.
fn class_in(line: &RawText) -> Option<RawText> {
    class_of(&line.text).map(|class| RawText {
        text: class.to_string(),
        ..line.clone()
    })
}

fn is_dated(value: &str) -> bool {
    value.starts_with(|c: char| c.is_ascii_digit())
}

/// A number, however it is grouped.
fn is_figure(value: &str) -> bool {
    let mut digits = false;
    let plain = value.chars().all(|c| {
        digits |= c.is_ascii_digit();
        c.is_ascii_digit() || is_blank(c) || "+-.,'\u{2019}$".contains(c)
    });
    plain && (digits || value.is_empty())
}

/// What a `C` line can say.
fn is_mark(value: &str) -> bool {
    let known = ["cleared", "reconciled", "*", "!", "c", "x", "r", ""];
    known.contains(&value.to_lowercase().as_str())
}

/// A field the format defines for a transaction and nothing imports.
fn is_defined(code: char, value: &str) -> bool {
    match code {
        '%' => true,
        'F' => value.chars().count() <= 1,
        'X' => !value.starts_with(char::is_lowercase),
        '0'..='9' => is_figure(value) || is_dated(value),
        _ => false,
    }
}

#[cfg(test)]
#[path = "audit_tests.rs"]
mod tests;
