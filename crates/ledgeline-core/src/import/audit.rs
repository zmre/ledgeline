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
//! | its date (`D`)                       | the entry's date                   |
//! | its total (`T`, or `U`)              | the amount of one of its lines     |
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
//! second copy of a transfer is in the entry that has the first. An entry has a
//! line for each record that is in it: where two records need the one it has,
//! only one of them is in the books, whatever ids it has. A line the
//! reader says it didn't use ([`QbJournal::ignored`]) is listed as left out. A
//! line that is none of these, and is nowhere in the entry, is missing. A date
//! or a total is never explained by the reader saying it didn't use it: a
//! record with two of either is two records, and one of them is lost.
//!
//! A record left out because the books had an entry for it ([`Known::matched`])
//! is counted as that, never as being in the books.

use crate::decimal::Dec;
use crate::model::{Posting, Transaction};
use crate::qb_journal::{IgnoredLines, QbJournal, QbTransaction, RecordFix};
use crate::qif::{is_miscellaneous, two_sides};

use super::register_sums::Sum;
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::cell::OnceCell;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

/// How many missing things are listed. All of them are counted.
pub(super) const LISTED: usize = 200;

/// A file's lines, as counted without its reader.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct RawFile {
    pub records: Vec<RawRecord>,
    /// The mark most totals have before their cents.
    pub mark: Option<char>,
}

impl RawFile {
    /// Expect what `fixes` say in place of what the records they name say.
    pub(crate) fn correct(&mut self, fixes: &[RecordFix]) {
        for fix in fixes {
            let named = |record: &&mut RawRecord| (record.first..=record.last).contains(&fix.line);
            let Some(record) = self.records.iter_mut().find(named) else {
                continue;
            };
            if let Some(date) = &fix.date {
                record.dates = vec![RawText {
                    line: fix.line,
                    text: date.clone(),
                    whole: format!("D{date}"),
                    may_wrap: false,
                }];
            }
            record.given.clone_from(&fix.amount);
        }
    }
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
    /// The account whose register it is in, when the file says so.
    #[serde(default)]
    pub account: Option<String>,
    /// The section it is in, when that is one no reader here knows.
    pub unread_section: Option<String>,
    /// An investment's `N` says what was done, not a check number.
    pub investment: bool,
    /// What was done.
    pub action: Option<RawText>,
    /// Each line that dates it. Two that differ are two records.
    pub dates: Vec<RawText>,
    /// Each line that gives its total.
    pub totals: Vec<RawText>,
    /// The amount a person gave for the one that can't be read, with a `.`.
    pub given: Option<String>,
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
    /// In a record left out because the books had an entry of their own for it,
    /// and not in that one.
    pub matched: usize,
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
    /// A share split. The entry has a note of it, and as many shares as before.
    ShareSplit,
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
    /// What each account comes to, for a file with whole registers.
    pub balances: Vec<Sum>,
}

impl Check {
    /// Is everything in the books, apart from what is skipped or left out and
    /// says so, and does each account come to what the file says?
    #[must_use]
    pub fn is_complete(&self) -> bool {
        self.missing_total == 0 && self.balances.iter().all(|sum| sum.is_known)
    }
}

/// Entries by their id.
#[derive(Debug, Default)]
pub struct Entries<'a> {
    by_id: HashMap<&'a str, Vec<&'a Transaction>>,
    others: Vec<&'a Transaction>,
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
        Self {
            by_id,
            others: Vec::new(),
        }
    }

    /// These, and all that the journal has: one of several that say the same can
    /// have the id of another.
    #[must_use]
    pub fn among(self, others: impl IntoIterator<Item = &'a Transaction>) -> Self {
        Self {
            others: others.into_iter().collect(),
            ..self
        }
    }

    /// These, and `txn` known by `id` as well.
    pub fn know_as(&mut self, id: &'a str, txn: &'a Transaction) {
        self.by_id.entry(id).or_default().push(txn);
    }

    /// All that the journal has, once [`Self::among`] says so.
    pub(super) fn others(&self) -> impl Iterator<Item = &'a Transaction> + '_ {
        self.others.iter().copied()
    }

    /// Those known by `id`.
    pub(super) fn with_id(&self, id: &str) -> impl Iterator<Item = &'a Transaction> + '_ {
        self.by_id.get(id).into_iter().flatten().copied()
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
        // Those that a person knows of are none of what is missing.
        let known = self.balances.iter().filter(|sum| sum.is_known);
        lines.extend(known.filter_map(Sum::report).flatten());
        lines
    }

    /// What is missing, a line each, under a line that counts it. Empty when
    /// nothing is.
    #[must_use]
    pub fn missing_report(&self) -> Vec<String> {
        let wrong = self.balances.iter().filter(|sum| !sum.is_known);
        let wrong = wrong.filter_map(Sum::report).flatten();
        if self.missing_total == 0 {
            return wrong.collect();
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
        lines.extend(wrong);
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
            (self.matched, "left out, matched to yours"),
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
            Reason::ShareSplit => {
                return "a share split. The number of shares isn't changed, so correct it yourself"
                    .to_string();
            }
            Reason::Unknown => format!("{code:?}, which isn't part of the format"),
        };
        format!("{what}, in {section}")
    }
}

/// What to know about some entries, by their ids.
#[derive(Debug, Default)]
pub struct Known<'a> {
    /// They were in the books before, and stay as they are. Their dates and
    /// amounts may be ones the user has corrected since.
    pub earlier: HashSet<&'a str>,
    /// The user changed them while reviewing the import. What isn't in one is
    /// what they chose to leave out.
    pub edited: HashSet<&'a str>,
    /// They weren't added: the user said that an entry of the books' own is the
    /// same. That one says what it did before.
    pub matched: HashSet<&'a str>,
    /// The journal's account for each of the file's.
    pub accounts: HashMap<&'a str, String>,
    /// That for each name of the file's, a category's too.
    pub names: HashMap<&'a str, String>,
    /// The accounts that a person keeps a part of one of `accounts` in, and which
    /// that is: `assets:savings:car`, which is no account of the file's app.
    pub parts: HashMap<&'a str, String>,
}

impl Known<'_> {
    /// `account`, or the one of the file's that it is a part of.
    #[must_use]
    pub fn whole<'b>(&'b self, account: &'b str) -> &'b str {
        self.parts.get(account).map_or(account, String::as_str)
    }
}

/// The records, by their first lines, that have an entry and no line in it: the
/// one they need is another record's. One of an entry that was there before can
/// have been moved to another account since, and one that says the same can stand
/// in for it.
fn without_a_line(parsed: &QbJournal, entries: &Entries<'_>, known: &Known<'_>) -> HashSet<usize> {
    let mut records: Vec<(usize, Lines<'_>)> = Vec::new();
    let mut options: Vec<Vec<LineAt>> = Vec::new();
    let mut moved: Vec<Vec<LineAt>> = Vec::new();
    let mut wanted: Vec<(&str, &str, Dec)> = Vec::new();
    for place in &parsed.places {
        let id = place.id.as_str();
        let is_changed = known.edited.contains(id) || known.matched.contains(id);
        let (Some(account), Some(holders), false) = (
            known.accounts.get(place.account.as_str()),
            entries.by_id.get(id),
            is_changed || place.amount.is_zero(),
        ) else {
            continue;
        };
        let (lines, elsewhere): (Lines<'_>, Lines<'_>) = holders
            .iter()
            .flat_map(|&entry| {
                let lines = entry.postings.iter().enumerate();
                lines.map(move |(at, line)| ((std::ptr::from_ref(entry), at), line))
            })
            .partition(|(_, line)| line.account.0 == *account);
        let is_all = |line: &Posting| only_quantity(line) == Some(place.amount);
        let whole = lines.iter().filter(|(_, line)| is_all(line));
        options.push(whole.map(|(at, _)| *at).collect());
        // All of it somewhere else, or some of it in a part of the account.
        let is_out = |amount: Dec| amount < Dec::zero();
        let is_some = |line: &Posting| {
            let part = line.account.0.strip_prefix(account.as_str());
            part.is_some_and(|part| part.starts_with(':'))
                && only_quantity(line).is_some_and(|part| is_out(part) == is_out(place.amount))
        };
        let gone = elsewhere.iter();
        let gone =
            gone.filter(|(_, line)| known.earlier.contains(id) && (is_all(line) || is_some(line)));
        moved.push(gone.map(|(at, _)| *at).collect());
        let date = holders.first().map_or("", |entry| entry.date.as_str());
        wanted.push((date, account, place.amount));
        records.push((place.line, lines));
    }
    let mut used: HashMap<LineAt, usize> = HashMap::new();
    let unpaired: Vec<usize> = (0..options.len())
        .filter(|&at| !give_a_line(at, &options, &mut used, &mut HashSet::new()))
        .collect();
    // One with an amount of its own there is the record's, and was changed.
    let is_taken =
        |lines: &Lines<'_>| !lines.is_empty() && lines.iter().all(|(at, _)| used.contains_key(at));
    let taken: Vec<usize> = unpaired
        .into_iter()
        .filter(|&at| is_taken(&records[at].1))
        .collect();
    taken
        .into_iter()
        .filter(|&at| {
            if give_a_line(at, &moved, &mut used, &mut HashSet::new()) {
                return false;
            }
            let (date, account, amount) = wanted[at];
            let same_day = entries.others.iter().filter(|entry| entry.date == date);
            let mut alike = same_day.flat_map(|&entry| {
                let lines = entry.postings.iter().enumerate();
                let lines = lines.filter(|(_, line)| {
                    line.account.0 == account && only_quantity(line) == Some(amount)
                });
                lines.map(move |(at, _)| (std::ptr::from_ref(entry), at))
            });
            let free = alike.find(|line| !used.contains_key(line));
            free.is_none_or(|line| used.insert(line, at).is_some())
        })
        .map(|at| records[at].0)
        .collect()
}

/// What `line` moves, if that is one amount with no cost.
pub(super) fn only_quantity(line: &Posting) -> Option<Dec> {
    match line.amounts.as_slice() {
        [only] if only.cost.is_none() => Some(only.quantity),
        _ => None,
    }
}

/// A line of an entry, by which entry that is and its place there.
type LineAt = (*const Transaction, usize);
type Lines<'a> = Vec<(LineAt, &'a Posting)>;

/// Give record `at` one of its `options` that no other has. One that has it can
/// take another: several records can have one id, or be in one entry.
fn give_a_line(
    at: usize,
    options: &[Vec<LineAt>],
    used: &mut HashMap<LineAt, usize>,
    tried: &mut HashSet<LineAt>,
) -> bool {
    if let Some(line) = options[at].iter().find(|line| !used.contains_key(line)) {
        used.insert(*line, at);
        return true;
    }
    options[at].iter().any(|line| {
        if !tried.insert(*line) {
            return false;
        }
        let is_free = match used.get(line).copied() {
            Some(other) => give_a_line(other, options, used, tried),
            None => true,
        };
        if is_free {
            used.insert(*line, at);
        }
        is_free
    })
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

    let without_a_line = without_a_line(parsed, entries, known);

    let mut tallies = Tallies::default();
    let mut missing: Vec<Missing> = Vec::new();
    let mut share_splits: Vec<&RawText> = Vec::new();
    let as_read: OnceCell<HashMap<&str, &QbTransaction>> = OnceCell::new();
    let as_read = |id: &str| {
        let by_id = || parsed.transactions.iter().map(|t| (t.id.as_str(), t));
        as_read.get_or_init(|| by_id().collect()).get(id).copied()
    };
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
                Some('L') => classes.extend(classes_in(field, record.action.as_ref())),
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
        let is_matched = place.is_some_and(|(id, _)| known.matched.contains(id));
        if without_a_line.contains(&record.first) {
            transactions.missing += 1;
            missing.push(lost(Part::Transaction, record.first, ""));
        } else if place.is_some_and(|(_, copy)| copy) {
            transactions.joined += 1;
        } else if is_matched {
            transactions.matched += 1;
        } else {
            transactions.in_books += 1;
        }

        let is_edited = place.is_some_and(|(id, _)| known.edited.contains(id));
        let is_earlier = place.is_some_and(|(id, _)| known.earlier.contains(id));
        if !is_edited && !is_matched && !is_earlier {
            let dates = record.dates.iter().filter(|date| !said.is_dated(date));
            let added_up = || {
                let read = place.and_then(|(id, _)| as_read(id));
                read.filter(|read| read.postings.len() > said.lines)
            };
            let totals = record.totals.iter().filter(|total| {
                let wanted = record.amounts_of(total, raw.mark);
                !said.moves(&wanted)
                    && !added_up().is_some_and(|read| {
                        let mut postings = read.postings.iter();
                        postings.any(|posting| wanted.contains(&key(posting.amount)))
                    })
            });
            let mut seen = HashSet::new();
            let lines = dates
                .chain(totals)
                .filter(|line| !said.is_in_a_note(line) && seen.insert(same_value(&line.whole)));
            missing.extend(lines.map(|line| lost(Part::Line, line.line, &line.whole)));
        }
        share_splits.extend(
            record
                .action
                .iter()
                .filter(|action| action.text.eq_ignore_ascii_case("StkSplit")),
        );
        if parts.iter().all(|(_, texts)| texts.is_empty()) {
            continue;
        }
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
                    if !there && !is_matched {
                        missing.push(lost(part, text.line, &text.whole));
                    }
                    continue;
                }
                let tally = tallies.of(part);
                tally.in_file += 1;
                if there {
                    tally.in_books += 1;
                } else if is_matched {
                    tally.matched += 1;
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
    let share_splits = share_splits.first().map(|first| LeftOut {
        reason: Reason::ShareSplit,
        lines: IgnoredLines {
            section: "!Type:Invst".to_string(),
            code: 'N',
            lines: share_splits.iter().map(|action| action.line).collect(),
            example: first.whole.clone(),
        },
    });
    Some(Check {
        transactions: tallies.transactions,
        notes: tallies.notes,
        check_numbers: tallies.check_numbers,
        classes: tallies.classes,
        missing,
        missing_total,
        missing_earlier,
        // What a person has to do something about comes first.
        left_out: share_splits.into_iter().chain(left_out).collect(),
        balances: Vec::new(),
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
    dates: Vec<[u32; 3]>,
    amounts: HashSet<Figure>,
    /// How many lines there are. Lines that say the same are added up into one.
    lines: usize,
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
            dates: entries
                .iter()
                .flat_map(|txn| {
                    let lines = txn.postings.iter().filter_map(|line| line.date.as_ref());
                    lines.chain([&txn.date])
                })
                .filter_map(|date| day_of(date))
                .collect(),
            amounts: entries
                .iter()
                .flat_map(|txn| &txn.postings)
                .flat_map(|posting| &posting.amounts)
                .map(|amount| key(amount.quantity))
                .collect(),
            lines: entries.iter().map(|txn| txn.postings.len()).sum(),
        }
    }

    /// Is an entry dated `date`, in whatever order that has its numbers?
    fn is_dated(&self, date: &RawText) -> bool {
        day_of(&date.text).is_some_and(|day| self.dates.contains(&day))
    }

    /// Does a line of the entry move one of `amounts`?
    fn moves(&self, amounts: &[Figure]) -> bool {
        amounts.iter().any(|amount| self.amounts.contains(amount))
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
    let mut text = decoded(bytes);
    if !text.contains('\n') {
        // Very old files end every line with a bare carriage return.
        text = text.replace('\r', "\n").into();
    }
    let mut file = RawFile::default();
    let mut section = Section::Unknown;
    let mut header = String::new();
    let mut lines: Vec<(usize, &str)> = Vec::new();
    // The account an `!Account` says the next register is of. Between the two
    // switches it only lists them.
    let mut account: Option<String> = None;
    let mut is_listing = false;
    let mut finish =
        |lines: &mut Vec<(usize, &str)>, section: &Section, header: &str, is_listing: bool| {
            if header.to_lowercase().starts_with("!account") {
                let name = lines.iter().map(|(_, line)| split(line));
                let mut name = name.filter(|(code, name)| *code == 'N' && !name.is_empty());
                if let (Some((_, name)), false) = (name.next_back(), is_listing) {
                    account = Some(name.to_string());
                }
            }
            let read = record(section, header, lines);
            file.records.extend(read.map(|read| RawRecord {
                account: account.clone(),
                ..read
            }));
            lines.clear();
        };
    for (at, line) in text.split('\n').enumerate() {
        // One among other line ends still ends a line.
        for line in line.split('\r') {
            let line = visible(line);
            if line == "^" {
                finish(&mut lines, &section, &header, is_listing);
            } else if let Some(next) = line.starts_with('!').then(|| Section::of(line)).flatten() {
                finish(&mut lines, &section, &header, is_listing);
                if is_switch(line) {
                    is_listing = squeeze(line).to_lowercase().starts_with("!option");
                } else {
                    section = next;
                    header = line.to_string();
                }
            } else if !line.is_empty() {
                lines.push((at + 1, line));
            }
        }
    }
    finish(&mut lines, &section, &header, is_listing);
    let totals = || file.records.iter().flat_map(|record| &record.totals);
    let with = |mark: char| totals().filter(|t| has_cents(&t.text, mark)).count();
    file.mark = match with('.').cmp(&with(',')) {
        Ordering::Greater => Some('.'),
        Ordering::Less => Some(','),
        Ordering::Equal => None,
    };
    file
}

/// Does `value` end in `mark` and one or two digits?
fn has_cents(value: &str, mark: char) -> bool {
    value.rsplit_once(mark).is_some_and(|(_, cents)| {
        matches!(cents.len(), 1..=2) && cents.bytes().all(|b| b.is_ascii_digit())
    })
}

/// An amount, the same however many zeros it ends in.
type Figure = (i128, u32);

fn key(amount: Dec) -> Figure {
    let amount = amount.normalized();
    (amount.mantissa, amount.places)
}

impl RawRecord {
    /// The amount a person gave for it.
    fn given(&self) -> Option<Dec> {
        let given = self.given.as_deref()?;
        Dec::parse_with_mark(given, Some('.')).ok()
    }

    /// Its total, in a file with `mark` before the cents: more than one amount
    /// when it can be read in more than one way.
    pub(super) fn totals_of(&self, mark: Option<char>) -> Vec<Dec> {
        let given = self.given();
        let read = || {
            let totals = self.totals.iter();
            let mut read: Vec<Dec> = totals.flat_map(|t| figures(&t.text, mark)).collect();
            read.sort_unstable();
            read.dedup();
            read
        };
        given.map_or_else(read, |given| vec![given])
    }

    /// What the entry of a record with this `total` moves: more than one
    /// amount when the total can be read in more than one way.
    fn amounts_of(&self, total: &RawText, mark: Option<char>) -> Vec<Figure> {
        let given = self.given();
        let both_ways = |amount: Dec| {
            // An investment's action says which way it went, not its sign.
            let back = amount.neg().ok().filter(|_| self.investment);
            [Some(amount), back]
        };
        figures(&total.text, mark)
            .into_iter()
            .chain(given)
            .flat_map(both_ways)
            .flatten()
            .map(key)
            .collect()
    }
}

/// The amounts `value` can be, in a file with `mark` before the cents.
fn figures(value: &str, mark: Option<char>) -> Vec<Dec> {
    let Some(last) = value.rfind(['.', ',']) else {
        return read_figure(value, None).into_iter().collect();
    };
    let own = &value[last..=last];
    let end = value.len() - last - 1;
    let same = value.matches(own).count();
    let either = value.matches(['.', ',']).count();
    let (cents, thousands) = (read_figure(value, Some(last)), read_figure(value, None));
    if same > 1 {
        thousands.into_iter().collect()
    } else if either > 1 || end != 3 {
        cents.into_iter().collect()
    } else if mark.is_some_and(|mark| !own.starts_with(mark)) && !leads_with_zero(value) {
        thousands.into_iter().collect()
    } else if mark.is_some() || leads_with_zero(value) {
        cents.into_iter().collect()
    } else {
        [cents, thousands].into_iter().flatten().collect()
    }
}

fn leads_with_zero(value: &str) -> bool {
    value
        .trim_start_matches(|c: char| !c.is_ascii_digit())
        .starts_with('0')
}

/// `value`'s digits, with its cents after the byte `mark` is at.
fn read_figure(value: &str, mark: Option<usize>) -> Option<Dec> {
    let digits = |text: &str| -> String { text.chars().filter(char::is_ascii_digit).collect() };
    let cents = mark.map_or(0, |at| digits(&value[at..]).len());
    let whole: i128 = digits(value).parse().ok()?;
    let sign = if value.contains('-') { -1 } else { 1 };
    Some(Dec::new(sign * whole, u32::try_from(cents).ok()?))
}

/// A date's three numbers, smallest first and without a century, so that it is
/// the same day however it is written. `None` when it isn't three numbers.
fn day_of(date: &str) -> Option<[u32; 3]> {
    let apart = |c: char| is_blank(c) || "/-.'".contains(c);
    let runs = date.split(apart).filter(|run| !run.is_empty());
    let mut runs: Vec<&str> = runs.collect();
    if let [whole] = runs[..]
        && whole.len() == 8
        && whole.is_ascii()
    {
        runs = vec![&whole[..4], &whole[4..6], &whole[6..]];
    }
    let numbers = runs
        .iter()
        .map(|run| run.parse::<u32>().ok().map(|number| number % 100));
    let mut day: [u32; 3] = numbers.collect::<Option<Vec<_>>>()?.try_into().ok()?;
    day.sort_unstable();
    Some(day)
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
        account: None,
        unread_section: (*section == Section::Unknown).then(|| header.to_string()),
        notes: Vec::new(),
        numbers: Vec::new(),
        classes: Vec::new(),
        others: Vec::new(),
        repeated: Vec::new(),
        investment,
        action: None,
        dates: Vec::new(),
        totals: Vec::new(),
        given: None,
    };
    let has = |wanted: char| {
        let mut all = fields.iter();
        all.any(|(_, code, value, _)| *code == wanted && is_a_number(value))
    };
    let total = if has('T') {
        'T'
    } else if has('U') {
        'U'
    } else {
        // What a trade without a total comes to is its shares times the price.
        '$'
    };
    let is_total =
        |code: char| code == total && (code != '$' || (investment && !(has('Q') && has('I'))));
    // A field that says one thing about the record, and the lines that give it.
    let mut single: HashMap<char, Vec<RawText>> = HashMap::new();
    let mut address = 0;
    let mut below = Below::Nothing;
    let mut of_a_split = false;
    for &(line, code, value, whole) in &fields {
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
            'D' if day_of(value).is_some() => record.dates.push(entry(value)),
            _ if is_total(code) && is_a_number(value) => record.totals.push(entry(value)),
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

    if investment {
        record.action = single.get(&'N').map(|lines| lines[0].clone());
    }
    for (code, lines) in single {
        let first = same_value(&lines[0].text);
        if lines.iter().any(|line| same_value(&line.text) != first) {
            record.repeated.push(lines);
            continue;
        }
        match code {
            'L' => {
                let classes = classes_in(&lines[0], record.action.as_ref());
                record.classes.extend(classes);
            }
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

/// The classes a category line says. A fee's can have two parts with one each:
/// `Fees/Class|[Checking]/Class`.
fn classes_in(line: &RawText, action: Option<&RawText>) -> Vec<RawText> {
    let parts = two_sides(&line.text)
        .filter(|_| is_miscellaneous(action.map(|action| action.text.as_str())))
        .map_or_else(|| vec![line.text.as_str()], |(a, b)| vec![a, b]);
    let classes = parts.into_iter().filter_map(class_of);
    classes
        .map(|class| RawText {
            text: class.to_string(),
            ..line.clone()
        })
        .collect()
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

fn is_a_number(value: &str) -> bool {
    is_figure(value) && value.contains(|c: char| c.is_ascii_digit())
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
