//! A transfer whose two sides come from two files.
//!
//! Quicken and Banktivity write a transfer in the register of each of its
//! accounts. In one file, `ledgeline_core::qif_import` keeps one of the two. A
//! file per account is the usual way to export, so the other side is often in
//! the journal already, and the two are joined here by the same rule: a plain
//! transfer is the other side of an entry of the same day that moves the same
//! amount between the same two accounts, and each line is one transfer's.
//!
//! Two plain transfers have one id, whichever side was read (except where an
//! account has a `/` in its name), so [`reimport::classify`] knows those. That
//! leaves the ones where the other side is a line of a split. The split says
//! more, so it is what the journal ends up with. Either way the entry has the id of each side, by which importing any of
//! the files again finds it.

use std::collections::{BTreeMap, HashMap, HashSet};

use ledgeline_core::Dec;
use ledgeline_core::accrual::tag_value;
use ledgeline_core::edit::upsert_tag;
use ledgeline_core::model::{Commodity, Journal, Posting, Status, Transaction};
use ledgeline_core::qb_journal::{ImportSource, QbJournal, QbTransaction, SourceRole};
use ledgeline_core::reconcile::checkpoint::is_checkpoint;
use ledgeline_core::reconcile::{OUTSTANDING, RECONCILED, set_tag};
use ledgeline_core::reimport::{self, ID_TAG, IdIndex, RowClassification};

use crate::qb_journal_api::{Classified, commodity_for};

/// How an entry of the export goes with the other side of its transfer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Join {
    /// The journal's entry with this id has this transfer in it. It gets the export's id, and nothing is added.
    Into(String),
    /// This is a split, and these are transfers in it. It is written over the
    /// first, and the others go. What they said is in it already.
    Over(Vec<Side>),
}

/// An entry of the journal that a split replaces.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Side {
    pub(crate) id: String,
    /// It as it was when it was joined.
    pub(crate) entry: Transaction,
}

/// A transfer between two accounts and nothing else, in the register of `at`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Plain<'a> {
    date: &'a str,
    /// The account whose register it is in.
    at: String,
    other: String,
}

struct Names<'a, F> {
    parsed: &'a QbJournal,
    resolve: F,
}

impl<F: Fn(&str) -> Option<String>> Names<'_, F> {
    /// The journal's account for `name`, when it is an account with a register
    /// and not a category.
    fn register(&self, name: &str) -> Option<String> {
        let role = self.parsed.sources.get(name)?.role;
        matches!(role, SourceRole::Account | SourceRole::TransferTarget)
            .then(|| (self.resolve)(name))
            .flatten()
    }

    fn plain<'t>(&self, txn: &'t QbTransaction) -> Option<(Plain<'t>, Dec)> {
        let [own, other] = txn.postings.as_slice() else {
            return None;
        };
        let plain = Plain {
            date: &txn.date,
            at: self.register(&own.account)?,
            other: self.register(&other.account)?,
        };
        (plain.at != plain.other).then_some((plain, own.amount))
    }
}

/// Join each new entry of `built` with the other side of its transfer in
/// `journal`, where an earlier file wrote that and `editable` allows it.
/// `built` has one entry for each of `parsed`, in order.
pub(crate) fn join(
    parsed: &QbJournal,
    resolve: impl Fn(&str) -> Option<String>,
    journal: &Journal,
    index: &IdIndex<'_>,
    editable: impl Fn(&Transaction) -> bool,
    built: &mut [Classified],
) {
    if parsed.source != ImportSource::Qif {
        return;
    }
    let names = Names { parsed, resolve };
    let plain: Vec<Option<(Plain<'_>, Dec)>> = parsed
        .transactions
        .iter()
        .map(|txn| names.plain(txn))
        .collect();
    let commodity = commodity_for(journal);
    // What was written from the other side's register isn't this one's to update.
    for (row, plain) in built.iter_mut().zip(&plain) {
        let (Some((side, amount)), Some((entry, 1))) = (plain, index.get(&row.id)) else {
            continue;
        };
        let is_other_side = || {
            entry.date == side.date
                && first_is_of(entry, &side.other)
                && entry
                    .postings
                    .iter()
                    .any(|posting| moves(posting, &side.at, *amount, &commodity))
        };
        if matches!(row.classification, RowClassification::Conflicting { .. })
            && (ids(entry).len() > 1 || is_other_side())
        {
            row.classification = RowClassification::Unchanged;
        }
    }
    let dates: HashSet<&str> = built
        .iter()
        .zip(&parsed.transactions)
        .filter(|(row, _)| row.classification == RowClassification::New)
        .map(|(_, txn)| txn.date.as_str())
        .collect();
    let mut held: HashMap<&str, Vec<Held<'_>>> = HashMap::new();
    for entry in &journal.transactions {
        let id = ids(entry)
            .into_iter()
            .find(|id| index.get(id).is_some_and(|(_, copies)| copies == 1));
        if let (Some(id), true) = (id, dates.contains(entry.date.as_str()))
            && !is_checkpoint(entry)
            && editable(entry)
        {
            held.entry(&entry.date)
                .or_default()
                .push(Held { entry, id });
        }
    }
    join_into(built, &plain, &held, &commodity);
    join_over(&names, built, &plain, &held, &commodity);
}

/// An entry that an earlier file wrote.
#[derive(Clone, Copy)]
struct Held<'a> {
    entry: &'a Transaction,
    id: &'a str,
}

impl Held<'_> {
    /// Whether it is of `account`'s register: that is what its first line moves,
    /// or a security held there.
    fn is_of(&self, account: &str) -> bool {
        first_is_of(self.entry, account)
    }

    /// How many of its lines move `amount` in `account`.
    fn lines(&self, account: &str, amount: Dec, commodity: &Commodity) -> usize {
        let postings = self.entry.postings.iter();
        postings
            .filter(|posting| moves(posting, account, amount, commodity))
            .count()
    }
}

fn ids(entry: &Transaction) -> Vec<&str> {
    let ids = reimport::ids_of(entry, ID_TAG).into_iter();
    ids.filter(|id| ImportSource::Qif.can_have_made(id))
        .collect()
}

fn first_is_of(entry: &Transaction, account: &str) -> bool {
    let first = entry.postings.first();
    first.is_some_and(|posting| {
        let rest = posting.account.0.strip_prefix(account);
        rest.is_some_and(|rest| rest.is_empty() || rest.starts_with(':'))
    })
}

fn moves(posting: &Posting, account: &str, amount: Dec, commodity: &Commodity) -> bool {
    posting.account.0 == account
        && matches!(
            posting.amounts.as_slice(),
            [only] if !only.is_annotated()
                && only.commodity == *commodity
                && only.quantity == amount
        )
}

/// Plain transfers of the export that an entry of the journal has.
fn join_into(
    built: &mut [Classified],
    plain: &[Option<(Plain<'_>, Dec)>],
    held: &HashMap<&str, Vec<Held<'_>>>,
    commodity: &Commodity,
) {
    let mut alike: BTreeMap<(&Plain<'_>, Dec), Vec<usize>> = BTreeMap::new();
    for (row, plain) in plain.iter().enumerate() {
        if let Some((plain, amount)) = plain {
            alike.entry((plain, *amount)).or_default().push(row);
        }
    }
    // How many lines of each entry are the other side of something.
    let mut taken: BTreeMap<(&str, &Plain<'_>, Dec), usize> = BTreeMap::new();
    for ((side, amount), rows) in &alike {
        for entry in held.get(side.date).into_iter().flatten() {
            let known = ids(entry.entry);
            let known = rows.iter().filter(|&&row| {
                built[row].classification != RowClassification::New
                    && known.contains(&built[row].id.as_str())
            });
            taken.insert((entry.id, side, *amount), known.count());
        }
    }
    // Lines of one account that say the same were written as one. That is for
    // what is left once every line that is one transfer's has it.
    for is_summed in [false, true] {
        for ((side, amount), rows) in &alike {
            for entry in held.get(side.date).into_iter().flatten() {
                let new: Vec<usize> = rows
                    .iter()
                    .copied()
                    .filter(|&row| built[row].classification == RowClassification::New)
                    .collect();
                let moved = if is_summed && new.len() > 1 {
                    let sum = new.iter().try_fold(Dec::zero(), |sum, _| sum.add(*amount));
                    sum.ok()
                } else {
                    (!is_summed).then_some(*amount)
                };
                let (Some(moved), true) = (moved, entry.is_of(&side.other)) else {
                    continue;
                };
                let lines = entry.lines(&side.at, moved, commodity);
                let used = taken.entry((entry.id, side, moved)).or_default();
                let free = lines.saturating_sub(*used);
                let joined = match (free, is_summed) {
                    (0, _) => 0,
                    (_, true) => new.len(),
                    (free, false) => free.min(new.len()),
                };
                *used += if is_summed { joined.min(1) } else { joined };
                for &row in &new[..joined] {
                    built[row].classification = RowClassification::Unchanged;
                    built[row].join = Some(Join::Into(entry.id.to_string()));
                }
            }
        }
    }
}

/// Splits of the export with transfers in them that the journal has.
fn join_over(
    names: &Names<'_, impl Fn(&str) -> Option<String>>,
    built: &mut [Classified],
    plain: &[Option<(Plain<'_>, Dec)>],
    held: &HashMap<&str, Vec<Held<'_>>>,
    commodity: &Commodity,
) {
    let known: HashSet<String> = built.iter().map(|row| row.id.clone()).collect();
    let mut taken: HashSet<&str> = HashSet::new();
    for ((row, txn), plain) in built.iter_mut().zip(&names.parsed.transactions).zip(plain) {
        if row.classification != RowClassification::New || plain.is_some() {
            continue;
        }
        let Some(held) = held.get(txn.date.as_str()) else {
            continue;
        };
        let mut sides: Vec<(Held<'_>, String)> = Vec::new();
        let registers: Vec<Option<String>> = txn
            .postings
            .iter()
            .map(|posting| names.register(&posting.account))
            .collect();
        for (posting, account) in txn.postings.iter().zip(&registers).skip(1) {
            let (Some(account), Ok(back)) = (account, posting.amount.neg()) else {
                continue;
            };
            let side = held.iter().find(|side| {
                let [a, b] = side.entry.postings.as_slice() else {
                    return false;
                };
                let is_side = |own: &Posting, other: &Posting| {
                    moves(own, account, posting.amount, commodity)
                        && moves(other, &other.account.0, back, commodity)
                        && other.account != own.account
                        && first_is_of(&row.transaction, &other.account.0)
                };
                !taken.contains(side.id)
                    // That one has its own entry in this file.
                    && !ids(side.entry).iter().any(|&id| known.contains(id))
                    && (is_side(a, b) || is_side(b, a))
            });
            if let Some(side) = side {
                taken.insert(side.id);
                sides.push((*side, account.clone()));
            }
        }
        if sides.is_empty() {
            continue;
        }
        let accounts: HashSet<String> = registers.into_iter().flatten().collect();
        take_over(row, &sides, &accounts);
        let sides = sides.into_iter().map(|(side, _)| Side {
            id: side.id.to_string(),
            entry: side.entry.clone(),
        });
        row.join = Some(Join::Over(sides.collect()));
    }
}

/// Give `row`, a split, what the transfers in it say: each its id and its
/// notes, and its line the mark and the statement it is on. `accounts` are those
/// a mark is about.
fn take_over(row: &mut Classified, sides: &[(Held<'_>, String)], accounts: &HashSet<String>) {
    let split = &mut row.transaction;
    let mark_of = |side: &Transaction, posting: &Posting| match posting.status {
        Status::Unmarked => side.status,
        own => own,
    };
    let mut lines: Vec<(usize, Status)> = Vec::new();
    for (side, account) in sides {
        let entry = side.entry;
        for posting in &entry.postings {
            if posting.account.0 != *account {
                // The split's own line has another amount than this one had.
                say_also(&mut split.postings[0], posting, OUTSTANDING);
                continue;
            }
            let same_amount = |line: &Posting| {
                let [amount] = posting.amounts.as_slice() else {
                    return false;
                };
                moves(line, account, amount.quantity, &amount.commodity)
            };
            let free = |at: &usize| !lines.iter().any(|(line, _)| line == at);
            let postings = &split.postings;
            let at = (0..postings.len())
                .filter(free)
                .find(|&at| same_amount(&postings[at]))
                .or_else(|| postings.iter().position(|p| p.account == posting.account));
            let Some(at) = at else { continue };
            say_also(&mut split.postings[at], posting, RECONCILED);
            if same_amount(&split.postings[at]) {
                split.postings[at]
                    .balance_assertion
                    .clone_from(&posting.balance_assertion);
            }
            let number = format!("No. {}", entry.code);
            if !entry.code.is_empty() && entry.code != split.code {
                add_text(&mut split.postings[at].comment, &number);
            }
            if let Some(flag) = row.flags.get_mut(at) {
                // The other file's to say.
                *flag = None;
            }
            lines.push((at, mark_of(entry, posting)));
        }
        let ids = reimport::ids_of(entry, ID_TAG);
        let own = ids.iter().fold(entry.comment.clone(), |text, _| {
            retagged(&text, ID_TAG, None)
        });
        add_text(&mut split.comment, &own);
        for id in ids {
            add_text(&mut split.comment, &format!("{ID_TAG}: {id}"));
        }
        if split.date2.is_none() {
            split.date2.clone_from(&entry.date2);
        }
    }
    let ours = split.status;
    if lines.iter().all(|(_, mark)| *mark == ours) {
        return;
    }
    // Two marks can't be the whole entry's.
    split.status = Status::Unmarked;
    for (at, posting) in split.postings.iter_mut().enumerate() {
        if let Some((_, mark)) = lines.iter().find(|(line, _)| *line == at) {
            posting.status = *mark;
        } else if ours != Status::Unmarked && (at == 0 || accounts.contains(&posting.account.0)) {
            posting.status = ours;
        }
    }
}

/// Add to `line` what the comment of `from` says. Where `from` was on a
/// statement, `line` gets `reconciled`: that tag, or the one that says it is on
/// none.
fn say_also(line: &mut Posting, from: &Posting, reconciled: &str) {
    let bare = [RECONCILED, OUTSTANDING]
        .into_iter()
        .fold(from.comment.clone(), |text, tag| retagged(&text, tag, None));
    add_text(&mut line.comment, &bare);
    for (name, now) in [(OUTSTANDING, OUTSTANDING), (RECONCILED, reconciled)] {
        if let Some(value) = tag_value(&from.tags, name) {
            set_tag(line, now, Some(value));
        }
    }
}

/// `comment` with tag `name` set in its first line, or taken out of it.
fn retagged(comment: &str, name: &str, value: Option<&str>) -> String {
    match comment.split_once('\n') {
        Some((first, rest)) => format!("{}\n{rest}", upsert_tag(first, name, value)),
        None => upsert_tag(comment, name, value),
    }
}

/// Put the lines of `more` in `comment`, the first beside what is there. What it
/// says already isn't added.
fn add_text(comment: &mut String, more: &str) {
    let (first, rest) = more.split_once('\n').unwrap_or((more, ""));
    let (own, own_rest) = comment.split_once('\n').unwrap_or((comment, ""));
    let (own, first) = (own.trim(), first.trim());
    let is_said = first.is_empty() || own == first || own.starts_with(&format!("{first}, "));
    let line = match (own.is_empty(), is_said) {
        (_, true) => own.to_string(),
        (true, false) => first.to_string(),
        (false, false) => format!("{own}, {first}"),
    };
    let below = [own_rest, rest].map(str::trim_end);
    let lines = [line.as_str()]
        .into_iter()
        .chain(below.into_iter().filter(|text| !text.is_empty()));
    let text = lines.collect::<Vec<_>>().join("\n");
    *comment = if text.is_empty() {
        text
    } else {
        format!("{text}\n")
    };
}
