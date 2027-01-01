//! Does each account come to what it does in the app the file is from?
//!
//! A register is everything an account did, so the totals of its records, the
//! opening balance among them, add up to its balance in that app. The entries
//! those records become put money in the journal's account for it, and so do
//! the entries of the other registers that have a transfer with it. When the two
//! differ, something is in the journal twice, or isn't there, whatever ids the
//! entries have. What is there twice, or what a register lacks, is said even when it
//! cancels out: the balance was another one in between. It isn't when what they have there
//! makes up for it, such as a correction of the person's.
//!
//! The totals are the file's own lines, as [`super::audit`] counts them, and
//! nothing the reader made of them. Which entry a record became only says where a
//! difference comes from.
//!
//! # What is compared
//!
//! - A register's records with everything that the journal has in its account from
//!   the first day of the file to the last. That is what the entries of this file
//!   have there, and what is there besides: what a person typed is money too. What
//!   is dated before or after is of a time that the file says nothing about. A
//!   register that starts with its opening balance has nothing before that.
//!   Accounts under it are apart: they hold an investment's shares.
//! - Several registers that go to one account are one sum. A transfer between two
//!   of them comes to nothing in both.
//! - An investment account's cash. What an action does to that is worked out here
//!   again, and an action that moves its money through another account (`BuyX`)
//!   does nothing to it. The sign is the one in the file. Where that can mean two
//!   things and the file doesn't settle which ([`Minus`]), the record is named.
//! - An account without records of its own has nothing to compare with.
//!
//! An entry that was in the books already can have been changed since, and one can
//! be changed as it is reviewed. What that makes of a balance is said, and is no
//! fault ([`Sum::is_known`]). Nor is a record that can't be read and is left out, or
//! an entry the file doesn't have. One with the amount of an entry of the file's is:
//! it may be the same one, twice.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use serde::Serialize;

use super::audit::{Entries, Known, RawFile, RawRecord, only_quantity};
use crate::decimal::{Dec, DecError};
use crate::grouped_csv::day_number;
use crate::import::lookalikes::WINDOW_DAYS;
use crate::model::{Commodity, Transaction};
use crate::qb_journal::{
    Origin, QbJournal, QbPosting, QbTransaction, RecordPlace, SourceAccountKind, SourceRole,
};
use crate::qif::OPENING_BALANCE;
use crate::qif_import::TRANSIT_DAYS;
use crate::qif_import::halves::{self, Half};
use crate::reports::periods::days_between;

/// How many records are listed for an account. All of them are counted.
const LISTED: usize = 50;

/// Why a record makes an account's balance another one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Why {
    /// A transfer that each of its two accounts has an entry of its own for.
    Twice,
    /// Another account has this transfer with it, and its own register doesn't.
    OneSided,
    /// An entry of another account in a category that goes to this account.
    Category,
    /// It can't be read, and is left out.
    LeftOut,
    /// It isn't there, or not with its amount.
    Lost,
    /// An entry that isn't of this file, with the amount of one that is, from about
    /// the same day.
    Again,
    /// An entry that isn't of this file.
    Other,
    /// An entry from before or after the days of this file that can still be in it: a
    /// transfer that another account's file brought in, with about the amount and the day
    /// of one of the file's that has no other half, or what somebody typed or the bank
    /// has, a few days from one of the file's with its amount. Nothing shows whether it
    /// is, and the difference has nothing of it.
    Outside,
    /// Its amount has a minus, and nothing says whether that is money out or money
    /// back. The difference has nothing of it: it counts as it was read.
    Unsure,
}

impl Why {
    /// Whether it is something the person has done or been told.
    fn is_known(self) -> bool {
        matches!(self, Self::LeftOut | Self::Other | Self::Outside)
    }
}

/// One record, or one entry of the journal's, that makes a difference.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Odd {
    /// Where it is in the file, 1-based. `None` for an entry of the journal's.
    pub line: Option<usize>,
    /// As the file has them, or the journal.
    pub date: String,
    pub payee: String,
    /// What it does to the difference.
    pub amount: String,
    pub why: Why,
}

/// One account of the journal, and what the file says it should come to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Sum {
    /// What the file calls it. Several when they became one.
    pub names: Vec<String>,
    /// The journal's account.
    pub account: String,
    /// What its records add up to.
    pub in_file: String,
    /// What the journal has in it for those days.
    pub in_books: String,
    /// How much more that is. `None` when they are the same.
    pub difference: Option<String>,
    /// Whether the person knows all that makes the difference: what they changed,
    /// and what is left out.
    pub is_known: bool,
    /// The records it comes from, up to [`LISTED`], and those that can be another
    /// amount.
    pub records: Vec<Odd>,
    pub records_total: usize,
    /// Whether the file has where it starts, so that `in_file` is its balance in that
    /// app and not only what its records there add up to.
    pub from_start: bool,
    /// How much of it, and why, in a sentence or a few. Empty when there is none.
    pub message: String,
}

/// A record of a register.
struct Record<'a> {
    raw: &'a RawRecord,
    /// The register, and the journal's account for it.
    name: &'a str,
    account: &'a str,
    /// What it moves there. `None` when it can't be read.
    amount: Option<Dec>,
    /// The day it counts on there, as the reader has it.
    date: Option<&'a str>,
    /// Its sign can mean two things, and it is counted as it was read.
    is_unsure: bool,
    place: Option<&'a RecordPlace>,
    is_skipped: bool,
}

/// Where a [`Loose`] is.
#[derive(Clone, Copy)]
enum At<'a> {
    Record(usize),
    Journal(&'a Transaction),
}

/// A line that no record of its account explains, or a record that no line does.
struct Loose<'a> {
    account: &'a str,
    /// The account of the register its entry is from.
    from: &'a str,
    at: At<'a>,
    amount: Dec,
    why: Why,
    /// Why the two entries of a transfer that is there twice aren't one.
    apart: Option<Apart>,
}

/// Why two halves of a transfer weren't taken for one.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Apart {
    /// They have different amounts.
    Amounts,
    /// They are more than [`TRANSIT_DAYS`] apart.
    Days,
    /// Something else, such as that one came in another file, or that the person said
    /// so.
    Unclear,
}

/// An entry of the journal, by which one it is.
type EntryAt = *const Transaction;

/// The days of lines, by their account and what they move there.
type OpenLines<'a> = HashMap<(&'a str, (i128, u32)), Vec<&'a str>>;

/// What halves of transfers move, by the account they are in and the one they are with, and
/// then by day.
type OpenHalves<'a> = HashMap<(&'a str, &'a str), BTreeMap<i64, Vec<Dec>>>;

/// What each account with a register in `parsed` comes to in `entries`, by the
/// journal's name. `entries` are `among` all that the journal will have. `saved` says
/// whether they are in the books or about to be, `commodity` is the file's money, and
/// `money` writes an amount of that.
///
/// Empty for a source whose lines aren't counted.
///
/// # Errors
/// When a sum overflows.
pub fn compare(
    parsed: &QbJournal,
    entries: &Entries<'_>,
    known: &Known<'_>,
    saved: bool,
    commodity: &Commodity,
    money: &dyn Fn(Dec) -> String,
) -> Result<Vec<Sum>, DecError> {
    let Some(raw) = &parsed.raw else {
        return Ok(Vec::new());
    };
    let records = records(parsed, raw, known);
    let is_opening = |line: &QbPosting| {
        let source = parsed.sources.get(&line.account);
        source.is_some_and(|source| source.kind == SourceAccountKind::OpeningBalance)
    };
    let read = parsed.transactions.iter();
    let opens: HashSet<&str> = read
        .filter(|read| read.postings.iter().any(is_opening))
        .map(|read| read.id.as_str())
        .collect();
    let mut names: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    let mut in_file: BTreeMap<&str, Dec> = BTreeMap::new();
    for record in &records {
        names.entry(record.account).or_default().insert(record.name);
        let sum = in_file.entry(record.account).or_insert_with(Dec::zero);
        *sum = sum.add(record.amount.unwrap_or_else(Dec::zero))?;
    }
    let books = Books::of(parsed, entries, known, &records);
    let mut in_books: BTreeMap<&str, Dec> =
        in_file.keys().map(|&name| (name, Dec::zero())).collect();
    let mut changed: BTreeMap<&str, Dec> = BTreeMap::new();
    let mut loose: Vec<Loose<'_>> = Vec::new();
    for entry in books.entries.values() {
        for (&account, sum) in &mut in_books {
            let there = entry.lines_in(account, known);
            let own = entry.records.iter().copied();
            let own: Vec<usize> = own.filter(|&at| records[at].account == account).collect();
            if there.is_empty() && own.is_empty() {
                continue;
            }
            let is = there.iter().copied().try_fold(Dec::zero(), Dec::add)?;
            let mut amounts = own.iter().filter_map(|&at| records[at].amount);
            let should_be = amounts.try_fold(Dec::zero(), Dec::add)?;
            *sum = sum.add(is)?;
            if is == should_be {
                continue;
            }
            let is_changed = entry.is_the_persons && is != entry.read_in(account, known)?;
            if is_changed && (!own.is_empty() || !entry.names(account, known)) {
                let all = changed.entry(account).or_insert_with(Dec::zero);
                *all = all.add(is.sub(should_be)?)?;
                continue;
            }
            loose.extend(entry.loose(account, there, &own, &records, known)?);
        }
    }
    for (at, record) in records.iter().enumerate() {
        if books.has.contains(&at) {
            continue;
        }
        if let Some(amount) = record.amount {
            loose.push(Loose {
                account: record.account,
                from: record.account,
                at: At::Record(at),
                amount: amount.neg()?,
                why: if record.is_skipped {
                    Why::LeftOut
                } else {
                    Why::Lost
                },
                apart: None,
            });
        }
    }
    pair(&mut loose, &records);
    // Shares that come in have the same other side, and so has a correction that is the
    // first record of an export of some days.
    let opened: HashSet<&str> = records
        .iter()
        .filter(|record| {
            let id = record.place.map_or("", |place| place.id.as_str());
            let payee = record.raw.payee.trim();
            opens.contains(id) && payee.eq_ignore_ascii_case(OPENING_BALANCE)
        })
        .map(|record| record.account)
        .collect();
    // What was there before this import was asked about then.
    let unsure = records.iter().enumerate().filter(|(_, record)| {
        let id = record.place.map(|place| place.id.as_str());
        let is_there = |id: &str| known.earlier.contains(id) || known.edited.contains(id);
        record.is_unsure && !record.is_skipped && !id.is_some_and(is_there)
    });
    let unsure: Vec<Loose<'_>> = unsure
        .map(|(at, record)| Loose {
            account: record.account,
            from: record.account,
            at: At::Record(at),
            amount: record.amount.unwrap_or_else(Dec::zero),
            why: Why::Unsure,
            apart: None,
        })
        .collect();

    for other in books.others(parsed, entries, (&records, &opened), known, commodity)? {
        if other.why != Why::Outside {
            let sum = in_books.entry(other.account).or_insert_with(Dec::zero);
            *sum = sum.add(other.amount)?;
        }
        loose.push(other);
    }

    let unread = |account: &str| {
        let unread = records.iter().filter(|record| record.amount.is_none());
        unread.filter(|record| record.account == account).count()
    };
    let changed_in = |account: &str| changed.get(account).copied().unwrap_or_else(Dec::zero);
    in_books
        .iter()
        .map(|(&account, &is)| {
            let should_be = in_file[account];
            let difference = is.sub(should_be)?;
            let (names, unread) = (&names[account], unread(account));
            let loose = loose.iter().filter(|loose| loose.account == account);
            let mut loose: Vec<&Loose<'_>> = loose.collect();
            if difference.is_zero() {
                loose = said_without_a_difference(loose, changed_in(account))?;
            }
            loose.extend(unsure.iter().filter(|loose| loose.account == account));
            loose.sort_by_key(|loose| match loose.at {
                At::Record(at) => (0, records[at].raw.first),
                At::Journal(entry) => (1, entry.index.0 as usize),
            });
            let changed = changed_in(account);
            let odd = loose.iter().take(LISTED).map(|loose| {
                let (line, date, payee) = match loose.at {
                    At::Record(at) => {
                        let raw = records[at].raw;
                        (Some(raw.first), &raw.date, &raw.payee)
                    }
                    At::Journal(entry) => (None, &entry.date, &entry.description),
                };
                Odd {
                    line,
                    date: date.clone(),
                    payee: payee.clone(),
                    amount: money(loose.amount),
                    why: loose.why,
                }
            });
            Ok(Sum {
                names: names.iter().map(ToString::to_string).collect(),
                account: account.to_string(),
                in_file: money(should_be),
                in_books: money(is),
                difference: (!difference.is_zero()).then(|| money(difference)),
                is_known: loose.iter().all(|loose| loose.why.is_known()),
                records: odd.collect(),
                records_total: loose.len(),
                from_start: opened.contains(account),
                message: message(names, difference, changed, &loose, unread, saved, money)?,
            })
        })
        .collect()
}

/// The records of `raw` whose account the journal has a name for.
fn records<'a>(parsed: &'a QbJournal, raw: &'a RawFile, known: &'a Known<'_>) -> Vec<Record<'a>> {
    let places: HashMap<usize, &RecordPlace> = parsed.places.iter().map(|p| (p.line, p)).collect();
    let mut problems: Vec<usize> = parsed.problems.iter().map(|p| p.line).collect();
    problems.sort_unstable();
    let only = match parsed.registers.in_file.iter().collect::<Vec<_>>()[..] {
        [only] => Some(only.as_str()),
        _ => None,
    };
    let read = parsed.transactions.iter();
    let read: HashMap<&str, &QbTransaction> = read.map(|txn| (&*txn.id, txn)).collect();
    let minus = Minus::of(parsed, raw, &read);
    raw.records
        .iter()
        .filter(|record| record.unread_section.is_none())
        .filter_map(|record| {
            let place = places.get(&record.first).copied();
            let named = record.account.as_deref();
            // A file of one account needn't say its name.
            let name = named
                .filter(|name| known.accounts.contains_key(name))
                .or(place.map(|place| place.account.as_str()))
                .or(only)?;
            let (name, account) = known.accounts.get_key_value(name)?;
            let at = problems.partition_point(|line| *line < record.first);
            let (amount, is_unsure) = record.moves(raw.mark, place, &minus);
            let date = place.and_then(|place| read.get(&*place.id));
            let date = date.map(|txn| date_in(txn, name));
            Some(Record {
                raw: record,
                name,
                account,
                amount,
                date,
                is_unsure,
                place,
                is_skipped: problems.get(at).is_some_and(|line| *line <= record.last),
            })
        })
        .collect()
}

/// The day that `txn` has in the account the file calls `name`.
fn date_in<'a>(txn: &'a QbTransaction, name: &str) -> &'a str {
    let own = txn.postings.iter().find(|line| line.account == name);
    let own = own.and_then(|line| line.date.as_deref());
    own.unwrap_or(&txn.date)
}

/// The entries that the file's records became.
struct Books<'a> {
    entries: BTreeMap<usize, Entry<'a>>,
    /// The records that are in one.
    has: HashSet<usize>,
}

struct Entry<'a> {
    entry: &'a Transaction,
    /// The records in it, those of a transfer's second copy as well.
    records: Vec<usize>,
    /// What the file has for it.
    read: Vec<&'a QbTransaction>,
    /// It was there, or a person changed it, or typed it.
    is_the_persons: bool,
    parsed: &'a QbJournal,
}

impl Sum {
    /// All of it in words, and then the records it comes from, a line each.
    /// `None` when there is nothing to say.
    pub(super) fn report(&self) -> Option<Vec<String>> {
        if self.message.is_empty() {
            return None;
        }
        let records = self.records.iter().map(|odd| {
            let about = [&odd.date, &odd.payee].map(String::as_str);
            let about: Vec<&str> = about.into_iter().filter(|text| !text.is_empty()).collect();
            let place = match odd.line {
                Some(line) => format!("line {line}"),
                None => "yours".to_string(),
            };
            format!("  {place} ({}): {}", about.join(", "), odd.amount)
        });
        let more = self.records_total - self.records.len();
        let more = (more > 0).then(|| format!("  and {more} more"));
        let said = std::iter::once(self.message.clone());
        Some(said.chain(records).chain(more).collect())
    }
}

impl<'a> Books<'a> {
    fn of(
        parsed: &'a QbJournal,
        entries: &Entries<'a>,
        known: &Known<'_>,
        records: &[Record<'_>],
    ) -> Self {
        let is_the_persons = |id: &str| {
            known.earlier.contains(id) || known.edited.contains(id) || known.matched.contains(id)
        };
        let mut seen: HashMap<EntryAt, usize> = HashMap::new();
        let mut found: BTreeMap<usize, Entry<'a>> = BTreeMap::new();
        let mut has: HashSet<usize> = HashSet::new();
        for read in &parsed.transactions {
            let id = read.id.as_str();
            for entry in entries.with_id(id) {
                let count = seen.len();
                let at = *seen.entry(std::ptr::from_ref(entry)).or_insert(count);
                let entry = found.entry(at).or_insert_with(|| Entry {
                    entry,
                    records: Vec::new(),
                    read: Vec::new(),
                    is_the_persons: true,
                    parsed,
                });
                if !entry.read.iter().any(|known| known.id == read.id) {
                    entry.read.push(read);
                    entry.is_the_persons &= is_the_persons(id);
                }
            }
        }
        for (at, record) in records.iter().enumerate() {
            let Some(place) = record.place else { continue };
            let holders: Vec<usize> = entries
                .with_id(&place.id)
                .filter_map(|entry| seen.get(&std::ptr::from_ref(entry)).copied())
                .collect();
            // More than one can have an id. It is the one that says so.
            let says_so = |at: &&usize| {
                let there = found[*at].lines_in(record.account, known);
                record.amount.is_some_and(|amount| there.contains(&amount))
            };
            if let Some(holder) = holders.iter().find(says_so).or(holders.first()) {
                has.insert(at);
                if let Some(entry) = found.get_mut(holder) {
                    entry.records.push(at);
                }
            }
        }
        Self {
            entries: found,
            has,
        }
    }

    /// The lines of the file's own entries in the accounts of `days`, each of which an
    /// entry that isn't of the file can be: by account and amount, the day of each.
    fn open_lines<'s>(
        &'s self,
        parsed: &'s QbJournal,
        known: &'s Known<'_>,
        days: &BTreeMap<&str, (&str, &str)>,
    ) -> OpenLines<'s> {
        let mut open = OpenLines::new();
        for entry in self.entries.values().map(|entry| entry.entry) {
            for line in &entry.postings {
                let account = known.whole(&line.account.0);
                if let Some(amount) = only_quantity(line).filter(|_| days.contains_key(account)) {
                    let date = line.date.as_deref().unwrap_or(&entry.date);
                    let alike = open.entry((account, digits(amount)));
                    alike.or_default().push(date);
                }
            }
        }
        // A transfer in a split is a part of what its own account has there, and another
        // entry can be just that.
        for read in self.entries.values().flat_map(|entry| &entry.read) {
            let origin = parsed.registers.origins.get(&read.id);
            let Some(origin) = origin.filter(|origin| !origin.is_transfer) else {
                continue;
            };
            let Some(own) = known.accounts.get(origin.register.as_str()) else {
                continue;
            };
            let parts = origin.others.iter();
            let parts = parts.filter_map(|(leg, _)| read.postings.get(*leg)?.amount.neg().ok());
            for amount in parts {
                let alike = open.entry((own, digits(amount)));
                alike.or_default().push(&read.date);
            }
        }
        open
    }

    /// The transfers of the file whose other half isn't there: by the account each was read
    /// from and the one it is with, what it moves in the first and its day. That half can
    /// be an entry that isn't of the file.
    fn open_halves<'s>(&'s self, parsed: &'s QbJournal, known: &'s Known<'_>) -> OpenHalves<'s> {
        let mut open = OpenHalves::new();
        for Entry { entry, read, .. } in self.entries.values() {
            let origins = read.iter().filter_map(|read| {
                let origin = parsed.registers.origins.get(&read.id)?;
                Some((*read, origin))
            });
            let origins: Vec<(&QbTransaction, &Origin)> = origins.collect();
            let copies = origins.iter().flat_map(|(_, origin)| &origin.copies);
            let copies: HashSet<&str> = copies.map(|(_, id)| id.as_str()).collect();
            // An entry that is joined with a half has the id of that as well.
            let joined = crate::reimport::ids_of(entry, "id")
                .into_iter()
                .filter(|id| parsed.source.can_have_made(id) && !copies.contains(id))
                .filter(|id| !read.iter().any(|read| read.id == *id))
                .count();
            let halves = origins.into_iter().flat_map(|(read, origin)| {
                let is_there = |leg: usize| origin.copies.iter().any(|(copy, _)| *copy == leg);
                let others = origin.others.iter().filter(move |(leg, _)| !is_there(*leg));
                others.filter_map(move |(leg, _)| {
                    let line = read.postings.get(*leg)?;
                    let own = known.accounts.get(origin.register.as_str())?;
                    let other = known.names.get(line.account.as_str())?;
                    let day = day_number(date_in(read, &origin.register))?;
                    let accounts = (own.as_str(), known.whole(other));
                    Some((accounts, day, line.amount.neg().ok()?))
                })
            });
            let halves: Vec<_> = halves.collect();
            if joined < halves.len() {
                for (accounts, day, amount) in halves {
                    let days = open.entry(accounts).or_default();
                    days.entry(day).or_default().push(amount);
                }
            }
        }
        open
    }

    /// What the journal has in each account with a register that isn't of the file,
    /// for the days of the file's records. Those of `opened` have nothing before them.
    /// Of other days, only what can be in the file all the same ([`Why::Outside`]).
    fn others<'b>(
        &self,
        parsed: &QbJournal,
        entries: &Entries<'b>,
        (records, opened): (&[Record<'b>], &HashSet<&str>),
        known: &Known<'_>,
        commodity: &Commodity,
    ) -> Result<Vec<Loose<'b>>, DecError> {
        let dates = records.iter().filter_map(|record| record.date);
        let (first, last) = (dates.clone().min(), dates.max());
        let Some((first, last)) = first.zip(last) else {
            return Ok(Vec::new());
        };
        let days: BTreeMap<&'b str, (&str, &str)> = records
            .iter()
            .map(|record| {
                let is_opened = opened.contains(record.account);
                (record.account, (if is_opened { "" } else { first }, last))
            })
            .collect();
        let mut open = self.open_lines(parsed, known, &days);
        let of_file: HashSet<EntryAt> = self
            .entries
            .values()
            .map(|entry| std::ptr::from_ref(entry.entry))
            .collect();
        let others = entries.others();
        let others = others.filter(|entry| !of_file.contains(&std::ptr::from_ref(*entry)));
        // An earlier version wrote each half of a transfer that this one reads as one.
        let origins = parsed.registers.origins.values();
        let halves: HashSet<&str> = origins
            .flat_map(|origin| &origin.copies)
            .map(|(_, id)| id.as_str())
            .collect();
        // An entry starts with the account it was read from.
        let read_from = |entry: &Transaction| {
            let is_read = !crate::reimport::ids_of(entry, "id").is_empty();
            let first = entry.postings.first().filter(|_| is_read);
            first.map(|line| known.whole(&line.account.0).to_string())
        };
        let others: Vec<(&Transaction, Option<String>)> =
            others.map(|entry| (entry, read_from(entry))).collect();
        // The first and the last day that earlier files of each account had.
        let mut earlier: HashMap<&str, (&str, &str)> = HashMap::new();
        for (entry, from) in &others {
            if let Some(from) = from {
                let date = entry.date.as_str();
                let (first, last) = earlier.entry(from).or_insert((date, date));
                (*first, *last) = (date.min(first), date.max(last));
            }
        }
        let mut open_halves = self.open_halves(parsed, known);
        // One of these days doesn't stand for what one of others can be.
        let mut open_outside = open.clone();
        let mut outside = Vec::new();
        let mut found = Vec::new();
        for &(entry, ref from) in &others {
            let ids = crate::reimport::ids_of(entry, "id");
            let is_half = ids.iter().any(|id| halves.contains(id));
            // By a file of the app this one is from, which knows one entry from another.
            let is_read = ids.iter().any(|id| parsed.source.can_have_made(id));
            // Parts of an account are all of what the entry has there.
            let mut there: BTreeMap<(&'b str, &str), Vec<Dec>> = BTreeMap::new();
            for line in &entry.postings {
                let whole = known.whole(&line.account.0);
                let amounts = line.amounts.iter();
                let is_money = amounts
                    .map(|amount| &amount.commodity)
                    .all(|other| other == commodity);
                let amount = only_quantity(line).filter(|amount| is_money && !amount.is_zero());
                if let Some(((&account, _), amount)) = days.get_key_value(whole).zip(amount) {
                    let date = line.date.as_deref().unwrap_or(&entry.date);
                    there.entry((account, date)).or_default().push(amount);
                }
            }
            for ((account, date), lines) in there {
                let amount = lines.iter().copied().try_fold(Dec::zero(), Dec::add)?;
                if amount.is_zero() {
                    continue;
                }
                let (first, last) = days[account];
                // A half that the file has is of its time, whatever day it is on.
                let is_then = is_half || (first..=last).contains(&date);
                let all: Vec<Dec> = std::iter::once(amount).chain(lines).collect();
                // What it is as a whole says more than one line of it.
                let mut looks_like_one = || {
                    all.iter().any(|amount| {
                        let Some(dates) = open.get_mut(&(account, digits(*amount))) else {
                            return false;
                        };
                        let days = |at: &usize| days_between(dates[*at], date).abs();
                        let near = (0..dates.len()).filter(|at| days(at) <= WINDOW_DAYS);
                        let nearest = near.min_by_key(days);
                        nearest.map(|at| dates.swap_remove(at)).is_some()
                    })
                };
                let why = match is_then {
                    true if is_half || looks_like_one() => Why::Again,
                    true => Why::Other,
                    false => Why::Outside,
                };
                if !is_then {
                    let had = earlier.get(account);
                    let is_known =
                        had.is_some_and(|(first, last)| (*first..=*last).contains(&date));
                    let other = from.as_deref();
                    outside.push(Outside {
                        at: found.len(),
                        account,
                        date,
                        amounts: all,
                        is_read,
                        other: other.filter(|from| !is_known && *from != account),
                    });
                }
                found.push(Loose {
                    account,
                    from: account,
                    at: At::Journal(entry),
                    amount,
                    why,
                    apart: None,
                });
            }
        }
        let left = nearest_first(outside, WINDOW_DAYS, |entry, days| {
            !entry.is_read && take_line(&mut open_outside, entry, days)
        });
        let left = nearest_first(left, 2 * TRANSIT_DAYS, |entry, days| {
            let other = entry.other;
            let open = other.and_then(|other| open_halves.get_mut(&(entry.account, other)));
            open.is_some_and(|open| take_half(open, entry, days))
        });
        let left: HashSet<usize> = left.iter().map(|entry| entry.at).collect();
        let found = found.into_iter().enumerate();
        let found = found.filter(|(at, _)| !left.contains(at));
        Ok(found.map(|(_, loose)| loose).collect())
    }
}

/// What an entry of a day that the file has nothing of moves in an account.
struct Outside<'a> {
    /// Its place among those found.
    at: usize,
    account: &'a str,
    date: &'a str,
    /// As a whole, then by line.
    amounts: Vec<Dec>,
    /// By a file of the same app, which knows one entry from another.
    is_read: bool,
    /// The account it was read from, when it can be half of a transfer with that.
    other: Option<&'a str>,
}

/// Those of `entries` that `take` finds nothing for. It takes what is that many days from an
/// entry, first for none, and then for more up to `most`. So what two can be is the nearest's.
fn nearest_first<T>(entries: Vec<T>, most: i64, mut take: impl FnMut(&T, i64) -> bool) -> Vec<T> {
    (0..=most).fold(entries, |left, days| {
        let left = left.into_iter();
        left.filter(|entry| !take(entry, days)).collect()
    })
}

/// Whether what moves `amount` in an account can be the same transfer as one that moves
/// `half` there, `days` away. The two halves of one can have other amounts when the bank
/// keeps a fee, and the importer doesn't join those of one amount that are more than
/// [`TRANSIT_DAYS`] apart. But it has to be less than a month, or each transfer of a monthly
/// one could be the next.
fn is_half_of(half: Dec, amount: Dec, days: i64) -> bool {
    if half == amount {
        return days < 2 * TRANSIT_DAYS;
    }
    let is_near = || {
        let apart = half.sub(amount)?.abs()?.mul(Dec::new(10, 0))?;
        Ok::<_, DecError>(apart <= half.abs()?.max(amount.abs()?))
    };
    days <= TRANSIT_DAYS && is_near().unwrap_or(false)
}

/// Take from `open` a line of the file, `days` from `entry`, that the entry can be. Whether
/// there is any.
fn take_line<'a>(open: &mut OpenLines<'a>, entry: &Outside<'a>, days: i64) -> bool {
    entry.amounts.iter().any(|amount| {
        let Some(dates) = open.get_mut(&(entry.account, digits(*amount))) else {
            return false;
        };
        let mut all = dates.iter();
        let at = all.position(|date| days_between(date, entry.date).abs() == days);
        at.map(|at| dates.swap_remove(at)).is_some()
    })
}

/// Take from `open` a half, `days` from `entry`, that can be what the entry moves
/// ([`is_half_of`]), as it can only be that of one transfer. Whether there is any.
fn take_half(open: &mut BTreeMap<i64, Vec<Dec>>, entry: &Outside<'_>, days: i64) -> bool {
    let Some(day) = day_number(entry.date) else {
        return false;
    };
    let fits = |half: &Dec| {
        let mut amounts = entry.amounts.iter();
        amounts.any(|amount| is_half_of(*half, *amount, days))
    };
    [day - days, day + days].into_iter().any(|on| {
        let Some(halves) = open.get_mut(&on) else {
            return false;
        };
        let at = halves.iter().position(fits);
        at.map(|at| halves.swap_remove(at)).is_some()
    })
}

/// An amount as its digits, the same however many zeros it was written with.
pub(crate) fn digits(amount: Dec) -> (i128, u32) {
    let amount = amount.normalized();
    (amount.mantissa, amount.places)
}

impl<'a> Entry<'a> {
    /// What each of its lines for `account`, or a part of it, moves.
    fn lines_in(&self, account: &str, known: &Known<'_>) -> Vec<Dec> {
        let lines = self.entry.postings.iter();
        let lines = lines.filter(|line| known.whole(&line.account.0) == account);
        lines.filter_map(only_quantity).collect()
    }

    /// What the file has for `account` in its records, those of other registers too.
    fn read_in(&self, account: &str, known: &Known<'_>) -> Result<Dec, DecError> {
        let lines = self.read.iter().flat_map(|read| &read.postings);
        let lines = lines.filter(|line| {
            let name = known.names.get(line.account.as_str());
            name.is_some_and(|name| known.whole(name) == account)
        });
        lines
            .map(|line| line.amount)
            .try_fold(Dec::zero(), Dec::add)
    }

    /// The names of the file's that its records move something in, that go to
    /// `account`.
    fn names(&self, account: &str, known: &Known<'_>) -> bool {
        let mut lines = self.read.iter().flat_map(|read| &read.postings);
        lines.any(|line| {
            let known = known.names.get(line.account.as_str());
            known.is_some_and(|known| known == account)
        })
    }

    /// Which of its lines `there`, in `account`, no record of `own` moves, and
    /// which of those records no line does.
    fn loose<'b>(
        &self,
        account: &'b str,
        mut there: Vec<Dec>,
        own: &[usize],
        records: &[Record<'b>],
        known: &Known<'_>,
    ) -> Result<Vec<Loose<'b>>, DecError> {
        let mut found: Vec<Loose<'b>> = Vec::new();
        for &at in own {
            let Some(amount) = records[at].amount else {
                continue;
            };
            match there.iter().position(|line| *line == amount) {
                Some(line) => {
                    there.swap_remove(line);
                }
                None if amount.is_zero() => {}
                None => found.push(Loose {
                    account,
                    from: account,
                    at: At::Record(at),
                    amount: amount.neg()?,
                    why: Why::Lost,
                    apart: None,
                }),
            }
        }
        // The entry is from the register that has the first of its records.
        let from = self.records.iter().copied().find(|&at| {
            let place = records[at].place;
            place.is_some_and(|place| !place.copy)
        });
        let Some(from) = from.or(self.records.first().copied()) else {
            return Ok(found);
        };
        let names = self
            .read
            .iter()
            .flat_map(|read| &read.postings)
            .any(|line| {
                let known = known.accounts.get(line.account.as_str());
                known.is_some_and(|known| known == account)
            });
        // A transfer can name an account the file doesn't have, which a person then
        // says is this one.
        let is_transfer = |amount: Dec| {
            let mut lines = self.read.iter().flat_map(|read| &read.postings);
            lines.any(|line| {
                let source = self.parsed.sources.get(&line.account);
                let role = source.map(|source| source.role);
                line.amount == amount && role == Some(SourceRole::TransferTarget)
            })
        };
        found.extend(there.into_iter().map(|amount| Loose {
            account,
            from: records[from].account,
            at: At::Record(from),
            amount,
            why: if names || is_transfer(amount) {
                Why::OneSided
            } else {
                Why::Category
            },
            apart: None,
        }));
        Ok(found)
    }
}

/// What moves between two accounts: from, to, and the amount as its digits.
type Way<'a> = (&'a str, &'a str, (i128, u32));

/// The day of a [`Loose`] line, and its place.
type OnDay = (i64, usize);

/// Find the two entries of each transfer that is there twice: one from each of its
/// registers, neither of which has the other's record. Those of one amount first, and
/// then those near each other of which the two have another.
fn pair(loose: &mut [Loose<'_>], records: &[Record<'_>]) {
    let mut open: HashMap<Way<'_>, Vec<usize>> = HashMap::new();
    let mut twice: Vec<(usize, usize)> = Vec::new();
    for (at, line) in loose.iter().enumerate() {
        if line.why != Why::OneSided {
            continue;
        }
        let Ok(back) = line.amount.neg() else {
            continue;
        };
        let other = open.get_mut(&(line.from, line.account, digits(back)));
        match other.and_then(Vec::pop) {
            Some(other) => twice.push((at, other)),
            None => open
                .entry((line.account, line.from, digits(line.amount)))
                .or_default()
                .push(at),
        }
    }
    let day = |at: usize| match loose[at].at {
        At::Record(at) => records[at].date.and_then(day_number),
        At::Journal(_) => None,
    };
    let of_one_amount = twice.into_iter().map(|(at, other)| {
        let days = day(at).zip(day(other)).map(|(a, b)| (a - b).abs());
        let is_far = days.is_some_and(|days| days > TRANSIT_DAYS);
        (at, other, if is_far { Apart::Days } else { Apart::Unclear })
    });
    // What goes one way is a plus in one account and a minus in the other.
    let mut alike: BTreeMap<(&str, &str), [Vec<OnDay>; 2]> = BTreeMap::new();
    for at in open.into_values().flatten() {
        let Some(day) = day(at) else { continue };
        let Loose { account, from, .. } = loose[at];
        let is_in = loose[at].amount > Dec::zero();
        let way = if is_in {
            (from, account)
        } else {
            (account, from)
        };
        alike.entry(way).or_default()[usize::from(is_in)].push((day, at));
    }
    let of_two_amounts = alike.into_values().flat_map(|[mut out, mut back]| {
        out.sort_unstable();
        back.sort_unstable();
        let halves = |all: &[OnDay]| -> Vec<Half> {
            let half = |&(day, _): &OnDay| Half {
                day,
                is_line: false,
            };
            all.iter().map(half).collect()
        };
        let found = halves::pairs(&halves(&out), &halves(&back), TRANSIT_DAYS);
        found
            .into_iter()
            .map(move |(a, b)| (out[a].1, back[b].1, Apart::Amounts))
    });
    let twice: Vec<(usize, usize, Apart)> = of_one_amount.chain(of_two_amounts).collect();
    for (at, other, apart) in twice {
        for at in [at, other] {
            loose[at].why = Why::Twice;
            loose[at].apart = Some(apart);
        }
    }
}

/// What there is to say of an account that comes to what it should, of all that is `loose`
/// in it. What is there twice, or what its register lacks, makes its balance another one in
/// between when it cancels out with other faults. It doesn't when what the person `changed`
/// or has in it, or was told of, makes up for it.
fn said_without_a_difference<'l, 'a>(
    loose: Vec<&'l Loose<'a>>,
    changed: Dec,
) -> Result<Vec<&'l Loose<'a>>, DecError> {
    let (outside, rest): (Vec<_>, Vec<_>) = loose
        .into_iter()
        .partition(|loose| loose.why == Why::Outside);
    let (others, mut said): (Vec<_>, Vec<_>) = rest
        .into_iter()
        .partition(|loose| matches!(loose.why, Why::Other | Why::LeftOut));
    // The person can have an entry of their own for a record that isn't there.
    for lost in said.clone().iter().filter(|loose| loose.why == Why::Lost) {
        let back = lost.amount.neg()?;
        let again = |loose: &&Loose<'_>| loose.why == Why::Again && loose.amount == back;
        if let Some(at) = said.iter().position(again) {
            said.remove(at);
            said.retain(|loose| !std::ptr::eq(*loose, *lost));
        }
    }
    let is_even = |said: &[&Loose<'_>]| -> Result<bool, DecError> {
        let mut amounts = said.iter().map(|loose| loose.amount);
        let sum = amounts.try_fold(Dec::zero(), Dec::add)?;
        Ok(sum.is_zero())
    };
    if !is_even(&said)? {
        for amount in others.iter().map(|other| other.amount).chain([changed]) {
            let back = amount.neg()?;
            if let Some(at) = said.iter().position(|loose| loose.amount == back) {
                said.remove(at);
            }
        }
    }
    if !is_even(&said)? {
        // Several are made up for at once. Those that are each other's opposite aren't.
        let amounts: HashSet<_> = said.iter().map(|loose| digits(loose.amount)).collect();
        said.retain(|loose| {
            let back = loose.amount.neg();
            back.is_ok_and(|back| amounts.contains(&digits(back)))
        });
    }
    let is_fault = |why| matches!(why, Why::Twice | Why::OneSided | Why::Again);
    if !said.iter().any(|loose| is_fault(loose.why)) {
        said.clear();
    }
    said.extend(outside);
    Ok(said)
}

/// How many transfers of `loose` are there twice, and why.
fn twice(loose: &[&Loose<'_>]) -> Option<String> {
    let reasons: Vec<Apart> = loose.iter().filter_map(|loose| loose.apart).collect();
    let (is, its) = match reasons.len() {
        0 => return None,
        1 => ("1 transfer is".to_string(), "its"),
        count => (format!("{count} transfers are"), "their"),
    };
    let has = |apart| reasons.contains(&apart);
    let why = match (has(Apart::Amounts), has(Apart::Days), has(Apart::Unclear)) {
        (_, _, true) => format!("nothing shows that {its} two halves are one"),
        (true, true, _) => {
            format!("{its} two halves have different amounts or are more than two weeks apart")
        }
        (true, false, _) => format!("{its} two halves have different amounts"),
        (false, ..) => format!("{its} two halves are more than two weeks apart"),
    };
    Some(format!("{is} in it twice, because {why}."))
}

fn message(
    names: &BTreeSet<&str>,
    difference: Dec,
    changed: Dec,
    loose: &[&Loose<'_>],
    unread: usize,
    saved: bool,
    money: &dyn Fn(Dec) -> String,
) -> Result<String, DecError> {
    let names = names.iter().copied().collect::<Vec<_>>().join(" and ");
    let mut said = Vec::new();
    if !difference.is_zero() {
        said.push(format!(
            "{names} {} {} {} than in the app it came from.",
            if saved { "shows" } else { "will show" },
            money(difference.abs()?),
            if difference < Dec::zero() {
                "less"
            } else {
                "more"
            }
        ));
    }
    let count = |why: Why| loose.iter().filter(|loose| loose.why == why).count();
    let one_or = |count: usize, one: &str, many: &str| match count {
        0 => None,
        1 => Some(one.to_string()),
        count => Some(many.replace("{}", &count.to_string())),
    };
    said.extend(
        [
            twice(loose),
            one_or(
                count(Why::OneSided),
                "1 transfer that another account has with it isn't in its own list in the file.",
                "{} transfers that other accounts have with it aren't in its own list in the file.",
            ),
            one_or(
                count(Why::Category),
                "1 entry of another account is in a category that goes to this account.",
                "{} entries of other accounts are in a category that goes to this account.",
            ),
            one_or(
                count(Why::Lost),
                "1 of its records isn't there, or has another amount.",
                "{} of its records aren't there, or have another amount.",
            ),
            one_or(
                count(Why::Again),
                "1 entry that isn't from the file has the amount of one that is, so it may be in it twice.",
                "{} entries that aren't from the file have the amounts of ones that are, so they may be in it twice.",
            ),
            one_or(
                count(Why::Other),
                "1 entry in it isn't in the file.",
                "{} entries in it aren't in the file.",
            ),
            one_or(
                count(Why::Outside),
                "1 entry from before or after the days in this file looks like one in it, or like the other half of a transfer in it. If it is, it is there twice.",
                "{} entries from before or after the days in this file look like ones in it, or like the other halves of transfers in it. Any that is one is there twice.",
            ),
            one_or(
                count(Why::Unsure),
                "1 of its records has a minus, and nothing in the file says whether that is money out or money back. Check that it goes the right way.",
                "{} of its records have a minus, and nothing in the file says whether that is money out or money back. Check that they go the right way.",
            ),
            one_or(
                count(Why::LeftOut),
                "1 of its records can't be read and is left out.",
                "{} of its records can't be read and are left out.",
            ),
        ]
        .into_iter()
        .flatten(),
    );
    if difference.is_zero() && count(Why::Twice) + count(Why::OneSided) + count(Why::Again) > 0 {
        said.push(
            "They cancel out, so what it comes to is right, but not what it had in between."
                .to_string(),
        );
    }
    if !changed.is_zero() && !difference.is_zero() {
        said.push(match changed == difference {
            true => "That is what you changed in its entries.".to_string(),
            false => format!(
                "What you changed in its entries is {} of that.",
                money(changed)
            ),
        });
    }
    said.extend(one_or(
        unread,
        "The amount of 1 more record can't be read, so its balance can be another one.",
        "The amounts of {} more records can't be read, so its balance can be another one.",
    ));
    Ok(said.join(" "))
}

/// What an investment's action does to the account's own cash.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Cash {
    /// Income, and money that comes from elsewhere. A minus takes some back.
    In,
    /// The price of what was sold.
    Sold,
    /// The price of what was bought.
    Bought,
    /// Money that goes elsewhere.
    Out,
    /// A fee or interest that was paid.
    Fee,
    /// Its amount says which way it goes.
    Signed,
    /// Nothing.
    None,
}

impl Cash {
    fn of(action: &str) -> Self {
        match action.trim().to_ascii_lowercase().as_str() {
            // `XIn` and `XOut` move cash to or from another account, as these do.
            "xin" | "contrib" | "contribx" | "div" | "intinc" | "cglong" | "cgmid" | "cgshort"
            | "miscinc" | "rtrncap" => Self::In,
            "xout" | "withdrw" | "withdrwx" => Self::Out,
            "sell" | "shtsell" => Self::Sold,
            "buy" | "cvrshrt" => Self::Bought,
            "margint" | "miscexp" => Self::Fee,
            "cash" => Self::Signed,
            // Any other that ends in `X` moves its money through another account.
            _ => Self::None,
        }
    }
}

/// What a minus means on money that goes out of an investment account, by the raw
/// lines of the file.
///
/// The action says that it goes out, so most programs write no sign, and a minus is
/// money back. Others write one because it goes out. What was bought tells which, and
/// what is known to have gone elsewhere, or else what may have. A program can still
/// write one on each fee and none on a purchase, so it is only sure when a fee or a
/// withdrawal has none, or the other half of one is there and can be of no other, or a
/// purchase has one too.
struct Minus<'a> {
    /// Whether it is money that goes out. `None` when nothing tells.
    is_out: Option<bool>,
    /// Whether what was bought, or what has its other half, says so.
    is_known: bool,
    /// Whether all that tells says the same, and enough does.
    is_sure: bool,
    /// The entries that have the other half of a transfer, which says which way it
    /// went.
    joined: HashSet<&'a str>,
}

impl<'a> Minus<'a> {
    fn of(parsed: &'a QbJournal, raw: &RawFile, read: &HashMap<&str, &QbTransaction>) -> Self {
        let places: HashMap<usize, &RecordPlace> =
            parsed.places.iter().map(|p| (p.line, p)).collect();
        let place = |record: &RawRecord| places.get(&record.first).copied();
        let banks = raw.records.iter().filter(|record| !record.investment);
        let day = |place: &RecordPlace| {
            let txn = read.get(place.id.as_str())?;
            day_number(date_in(txn, &place.account))
        };
        let (mut joined, mut in_banks) = (HashSet::new(), HashMap::<_, Vec<i64>>::new());
        for place in banks.filter_map(place) {
            joined.insert(place.id.as_str());
            let days = in_banks.entry(digits(place.amount)).or_default();
            days.extend(day(place));
        }
        // Whether the bank has as much the other way about then, which can be its half.
        let is_either = |half: &RecordPlace| {
            let days = in_banks.get(&digits(half.amount)).into_iter().flatten();
            let own = day(half);
            days.into_iter()
                .any(|other| own.is_none_or(|own| (other - own).abs() <= TRANSIT_DAYS))
        };
        // How many say that it is money back, and money out: those that are known, and
        // the others.
        let (mut known, mut others) = ([0_usize; 2], [0_usize; 2]);
        let mut is_shown = false;
        for record in raw.records.iter().filter(|record| record.investment) {
            let action = record.action.as_ref().map_or("", |action| &action.text);
            let bought = Cash::of(action.trim_end_matches(['x', 'X'])) == Cash::Bought;
            if Cash::of(action) == Cash::Fee {
                let totals = record.totals_of(raw.mark);
                is_shown |= totals.iter().any(|total| *total > Dec::zero());
            }
            if !bought && Cash::of(action) != Cash::Out {
                continue;
            }
            let half = place(record).filter(|place| joined.contains(place.id.as_str()));
            let is_told = half.is_some_and(|half| !is_either(half));
            for total in record.totals_of(raw.mark).iter().filter(|t| !t.is_zero()) {
                let is_negative = *total < Dec::zero();
                is_shown |= bought == is_negative || (is_told && !bought);
                match half.filter(|_| !bought) {
                    Some(half) => {
                        let went_out = half.amount < Dec::zero();
                        known[usize::from(went_out == is_negative)] += 1;
                    }
                    None if bought => known[usize::from(is_negative)] += 1,
                    None => others[usize::from(is_negative)] += 1,
                }
            }
        }
        let [back, out] = if known == [0, 0] { others } else { known };
        Self {
            is_out: (out != back).then_some(out > back),
            is_known: known != [0, 0],
            is_sure: is_shown && (out == 0 || back == 0),
            joined,
        }
    }

    /// What `total` moves when its action says that it goes out: `None` when that isn't
    /// sure. `is_bought`: it does so whatever its sign is.
    fn moves(&self, total: Dec, is_bought: bool) -> Option<Dec> {
        let is_negative = total < Dec::zero();
        let is_as_usual = match self.is_out {
            // What has none goes the way its action says, unless it is known that money
            // going out has one.
            Some(_) if !is_negative && !self.is_known => true,
            Some(is_out) => is_out == is_negative,
            None if is_negative => return None,
            None => true,
        };
        let size = total.abs().ok()?;
        match is_as_usual {
            true if is_negative && !self.is_sure && !is_bought => None,
            true => size.neg().ok(),
            false => (self.is_sure && !is_bought).then_some(size),
        }
    }
}

impl RawRecord {
    /// What it moves in its register's account, from its own lines, and whether that
    /// can be another amount than it is taken for. `place` has what the reader made of
    /// it, for a total that can be read in more than one way or isn't there.
    fn moves(
        &self,
        mark: Option<char>,
        place: Option<&RecordPlace>,
        minus: &Minus<'_>,
    ) -> (Option<Dec>, bool) {
        let read = place.map(|place| place.amount);
        let totals = self.totals_of(mark);
        let sure = |amounts: Vec<Dec>| match amounts.as_slice() {
            [] => read,
            [only] => Some(*only),
            several => read.filter(|read| several.contains(read)),
        };
        if !self.investment {
            return (sure(totals), false);
        }
        let action = self.action.as_ref().map_or("", |action| &action.text);
        let has_half = place.is_some_and(|place| minus.joined.contains(place.id.as_str()));
        let moved = |total: Dec| match Cash::of(action) {
            Cash::None => Some(Dec::zero()),
            Cash::Signed | Cash::In => Some(total),
            // Its fee can be more than its price, or the minus is another thing.
            Cash::Sold => Some(total).filter(|t| *t >= Dec::zero() || read == Some(*t)),
            // The other half says it.
            Cash::Out if has_half => read,
            Cash::Bought => minus.moves(total, true),
            Cash::Out | Cash::Fee => minus.moves(total, false),
        };
        if Cash::of(action) == Cash::None {
            return (Some(Dec::zero()), false);
        }
        match totals.into_iter().map(moved).collect() {
            Some(all) => (sure(all), false),
            None => (read, true),
        }
    }
}
