//! A transfer whose two sides come from two files.
//!
//! Quicken and Banktivity write a transfer in the register of each of its
//! accounts. In one file, `ledgeline_core::qif_import` keeps one of the two. A
//! file per account is the usual way to export, so the other side is often in
//! the journal already, and the two have to be joined.
//!
//! # When two are joined
//!
//! Joining two that aren't one transfer loses one of them, and nothing shows it.
//! Writing one twice is there to see. So they are joined only when the journal's
//! entry is shown to be the other side:
//!
//! - Its id proves which of the source's accounts it was read from, and between
//!   which two it is ([`qif_import::is_transfer_id`],
//!   [`qif_import::is_record_id`]). What the accounts are called in the journal
//!   proves nothing: two of the source's can be one there, and one can be under
//!   another.
//! - Its line is for exactly the account the new side is from, has the same
//!   amount, and is no other transfer's.
//! - The file doesn't have the entry's account as well. If it does, the file
//!   itself says what goes with what.
//!
//! Transfers of one day, amount and pair of accounts can stand in for each
//! other, so it is enough that there is one for each.
//!
//! What only looks like the other side ([`Maybe`]) is written, and listed with
//! what is "probably the same" for the person to say.
//!
//! # What becomes of the two
//!
//! Two plain transfers have one id, whichever side was read, so
//! [`reimport::classify`] knows those. That leaves the ones where one side is a
//! line of a split. The split says more, so it is what the journal ends up with,
//! with the id of each side: importing any of the files again finds it.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use ledgeline_core::Dec;
use ledgeline_core::accrual::tag_value;
use ledgeline_core::edit::upsert_tag;
use ledgeline_core::import::details::both;
use ledgeline_core::import::lookalikes::WINDOW_DAYS;
use ledgeline_core::journal_text;
use ledgeline_core::model::{Amount, Commodity, CostKind, Journal, Posting, Status, Transaction};
use ledgeline_core::qb_import::plain_aliases;
use ledgeline_core::qb_journal::{ImportSource, Origin, QbJournal, QbTransaction};
use ledgeline_core::qif_import::{is_record_id, is_transfer_id};
use ledgeline_core::reconcile::checkpoint::is_checkpoint;
use ledgeline_core::reconcile::{OUTSTANDING, RECONCILED, set_tag};
use ledgeline_core::reimport::{self, ID_TAG, RowClassification};
use ledgeline_core::reports::periods::add_days;
use ledgeline_core::source_names::ORIGINAL;

use crate::qb_journal_api::{Classified, commodity_for};

/// How an entry of the export goes with the other side of its transfer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Join {
    /// It is the line of an entry of the journal that [`Classified::part_of`]
    /// says. That one gets its id, and nothing is added.
    Into,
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

/// The line of an entry of the journal that a transfer is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PartOf {
    /// An id that only that entry has.
    pub(crate) id: String,
    /// Its line for the account the transfer was read from.
    pub(crate) line: usize,
}

/// An entry of the journal that can be the other side of a new one, though
/// nothing shows that it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Maybe {
    /// Its place in the journal.
    pub(crate) position: usize,
    /// The line of each that moves the same amount.
    pub(crate) legs: (usize, usize),
    /// The new one does more than this transfer, so it takes the entry's place.
    over: Option<Around>,
}

impl Maybe {
    /// Whether the new entry takes the place of the journal's, if they are the
    /// same.
    pub(crate) fn replaces(&self) -> bool {
        self.over.is_some()
    }
}

/// What a split is of, besides its lines.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Around {
    /// The account whose register it is in.
    own: String,
    /// That and the accounts it transfers with: those a mark is about.
    accounts: HashSet<String>,
}

/// What [`join`] found out about the journal, besides what it says of each row.
#[derive(Debug, Default)]
pub(crate) struct Known {
    /// Entries nobody imported, by place, that have the id of a transfer in
    /// them: a paycheck somebody typed, say. The lines are the ones that have one.
    pub(crate) typed: HashMap<usize, HashSet<usize>>,
}

/// The accounts of the journal, by what the source calls them.
struct Names {
    accounts: BTreeMap<String, String>,
    by_account: HashMap<String, Vec<String>>,
}

impl Names {
    /// Every name of the source's that `parsed` or the journal has.
    fn of(parsed: &QbJournal, journal: &Journal, resolve: impl Fn(&str) -> Option<String>) -> Self {
        let aliases = plain_aliases(journal);
        let aliases = aliases.iter().map(|alias| alias.pattern.as_str());
        let tags = journal.accounts.iter().flat_map(|account| &account.tags);
        let tags = tags
            .filter(|(name, _)| name == ORIGINAL)
            .map(|(_, value)| value.as_str());
        let in_file = parsed.sources.keys().map(String::as_str);
        let accounts: BTreeMap<String, String> = in_file
            .chain(aliases)
            .chain(tags)
            .filter_map(|name| Some((name.to_string(), resolve(name)?)))
            .collect();
        let mut by_account: HashMap<String, Vec<String>> = HashMap::new();
        for (name, account) in &accounts {
            by_account
                .entry(account.clone())
                .or_default()
                .push(name.clone());
        }
        Self {
            accounts,
            by_account,
        }
    }

    fn for_account(&self, account: &str) -> &[String] {
        self.by_account.get(account).map_or(&[], Vec::as_slice)
    }

    /// Whether `name` is all the source calls `account`.
    fn is_only(&self, name: &str, account: &str) -> bool {
        matches!(self.for_account(account), [only] if only == name)
    }
}

/// One side of a transfer, as the file has it: what moves in one account, and
/// which other account it is with.
#[derive(Debug, Clone, Copy)]
struct Moved<'a> {
    date: &'a str,
    /// What the source calls the account, and the journal's.
    name: &'a str,
    account: &'a str,
    amount: Dec,
    /// The other account, in whose register the other side is.
    from: &'a str,
    from_account: &'a str,
}

/// An entry that an earlier file wrote, or that has the id of one.
struct Held<'a> {
    position: usize,
    entry: &'a Transaction,
    ids: Vec<&'a str>,
    /// An id that no other entry has, to find it by.
    own_id: Option<&'a str>,
    editable: bool,
}

impl Held<'_> {
    /// Whether it was read from `register` and is more than a transfer with an id
    /// of its own.
    fn is_record_of(&self, register: &str) -> bool {
        let Some(amount) = self.entry.postings.first().and_then(worth) else {
            return false;
        };
        let payees: BTreeSet<&str> = [self.entry.description.as_str(), ""].into();
        self.ids.iter().any(|id| {
            payees
                .iter()
                .any(|payee| is_record_id(id, &self.entry.date, register, amount, payee))
        })
    }

    fn has_transfer_id(&self, name: &str, other: &str, amount: Dec) -> bool {
        self.ids
            .iter()
            .any(|id| is_transfer_id(id, &self.entry.date, name, other, amount))
    }

    /// Its line that `moved` is, if it is nothing but the two lines of that, with
    /// the one for `first` first: an entry has the account it was read from
    /// there.
    fn plain_line(&self, moved: &Moved<'_>, first: &str, commodity: &Commodity) -> Option<usize> {
        let postings = self.entry.postings.as_slice();
        let back = moved.amount.neg().ok()?;
        let line = usize::from(first != moved.account);
        (postings.len() == 2
            && moves(&postings[line], moved.account, moved.amount, commodity)
            && moves(&postings[1 - line], moved.from_account, back, commodity))
        .then_some(line)
    }
}

/// What a posting comes to in money.
fn worth(posting: &Posting) -> Option<Dec> {
    let [amount] = posting.amounts.as_slice() else {
        return None;
    };
    let Some(cost) = &amount.cost else {
        return Some(amount.quantity);
    };
    match cost.kind {
        CostKind::Unit => cost.amount.quantity.mul(amount.quantity).ok(),
        CostKind::Total if is_out(amount.quantity) => cost.amount.quantity.neg().ok(),
        CostKind::Total => Some(cost.amount.quantity),
    }
}

/// The days on which a person can have dated what a bank dates `date`, the
/// nearest first.
fn near(date: &str) -> impl Iterator<Item = String> {
    let days = (1..=WINDOW_DAYS).flat_map(|days| [days, -days]);
    [0].into_iter().chain(days).map(|days| add_days(date, days))
}

fn is_out(amount: Dec) -> bool {
    amount < Dec::zero()
}

fn moves(posting: &Posting, account: &str, amount: Dec, commodity: &Commodity) -> bool {
    posting.account.0 == account && plain_money(posting, commodity) == Some(amount)
}

/// What `posting` moves, if that is only `commodity` and has no cost.
fn plain_money(posting: &Posting, commodity: &Commodity) -> Option<Dec> {
    let is_money = |amount: &Amount| !amount.is_annotated() && amount.commodity == *commodity;
    match posting.amounts.as_slice() {
        [only] if is_money(only) => Some(only.quantity),
        _ => None,
    }
}

fn is_or_is_under(account: &str, above: &str) -> bool {
    let rest = account.strip_prefix(above);
    rest.is_some_and(|rest| rest.is_empty() || rest.starts_with(':'))
}

/// A row of the file that is a transfer, or has lines that are.
struct Row<'a> {
    at: usize,
    origin: &'a Origin,
    /// What it moves in its own account, for a transfer. What each of its lines
    /// for another account moves there, for a split.
    sides: Vec<RowSide<'a>>,
}

struct RowSide<'a> {
    moved: Moved<'a>,
    /// The line of the entry built from it.
    line: usize,
    /// The id of the other copy, when the file has that.
    copy: Option<&'a str>,
}

struct Joining<'a> {
    parsed: &'a QbJournal,
    names: &'a Names,
    commodity: Commodity,
    held: Vec<Held<'a>>,
    /// Places in `held`.
    by_date: HashMap<&'a str, Vec<usize>>,
    by_id: HashMap<&'a str, Vec<usize>>,
    /// Lines of the journal's that are a transfer already: its place, and the
    /// line.
    used: HashSet<(usize, usize)>,
    /// The journal's copies of what the file has besides plain transfers. The file
    /// says what goes with those.
    settled: HashSet<usize>,
    /// The ids of the copies that the reader dropped.
    copy_ids: HashSet<&'a str>,
    /// Lines of new splits, a row and its line, that are written over an entry.
    joined: HashSet<(usize, usize)>,
}

/// Join each new entry of `built` with the other side of its transfer in
/// `journal`, where an earlier file wrote that and `editable` allows it.
/// `built` has one entry for each of `parsed`, in order.
pub(crate) fn join(
    parsed: &QbJournal,
    resolve: impl Fn(&str) -> Option<String>,
    journal: &Journal,
    editable: impl Fn(&Transaction) -> bool,
    built: &mut [Classified],
) -> Known {
    if parsed.source != ImportSource::Qif {
        return Known::default();
    }
    let names = Names::of(parsed, journal, resolve);
    let rows = rows(parsed, &names, &commodity_for(journal), built);
    let ids: HashSet<&str> = rows
        .iter()
        .filter(|row| row.origin.is_transfer)
        .map(|row| parsed.transactions[row.at].id.as_str())
        .collect();
    let within = within(parsed, &names);
    let dates: BTreeSet<&str> = rows
        .iter()
        .map(|row| parsed.transactions[row.at].date.as_str())
        .collect();
    let dates: HashSet<String> = dates.into_iter().flat_map(near).collect();
    let mut holders: HashMap<&str, usize> = HashMap::new();
    let mut held: Vec<Held<'_>> = Vec::new();
    for (position, entry) in journal.transactions.iter().enumerate() {
        let ids_here = ids_of(entry);
        for &id in &ids_here {
            *holders.entry(id).or_default() += 1;
            // Read from the other register, its lines are the other way round.
            if let Some(&(at, account, amount)) = within.get(id)
                && is_within(entry, account, amount)
            {
                built[at].classification = RowClassification::Unchanged;
            }
        }
        let wanted =
            dates.contains(entry.date.as_str()) || ids_here.iter().any(|id| ids.contains(id));
        if wanted && !ids_here.is_empty() && !is_checkpoint(entry) {
            held.push(Held {
                position,
                entry,
                ids: ids_here,
                own_id: None,
                editable: editable(entry),
            });
        }
    }
    let mut by_date: HashMap<&str, Vec<usize>> = HashMap::new();
    let mut by_id: HashMap<&str, Vec<usize>> = HashMap::new();
    for (at, entry) in held.iter_mut().enumerate() {
        entry.own_id = entry.ids.iter().copied().find(|id| holders[id] == 1);
        by_date.entry(&entry.entry.date).or_default().push(at);
        for &id in &entry.ids {
            by_id.entry(id).or_default().push(at);
        }
    }
    let commodity = commodity_for(journal);
    let typed = typed(&held, &names, &commodity);
    let copies = parsed.registers.origins.values();
    let copies = copies.flat_map(|origin| &origin.copies);
    let mut joining = Joining {
        parsed,
        names: &names,
        commodity,
        held,
        by_date,
        by_id,
        used: HashSet::new(),
        settled: HashSet::new(),
        copy_ids: copies.map(|(_, id)| id.as_str()).collect(),
        joined: HashSet::new(),
    };
    joining.settle(built);
    let mut unmatched: Vec<&Row<'_>> = rows
        .iter()
        .filter(|row| row.origin.is_transfer)
        .filter(|row| !joining.is_known(row, &mut built[row.at]))
        .collect();
    for row in rows.iter().filter(|row| !row.origin.is_transfer) {
        if built[row.at].classification == RowClassification::New {
            joining.join_over(row, &rows, built);
        }
    }
    let open = joining.open(&rows, built);
    unmatched.retain(|row| !joining.is_alike(row, &open, &mut built[row.at]));
    unmatched.retain(|row| !joining.join_into(row, &mut built[row.at]));
    joining.join_sums(&mut unmatched, built);
    for row in &unmatched {
        built[row.at].classification = RowClassification::New;
    }
    for row in &rows {
        joining.look(row, &rows, &typed, &mut built[row.at]);
    }
    Known { typed }
}

/// The rows of `parsed` that move money between two of its accounts.
fn rows<'a>(
    parsed: &'a QbJournal,
    names: &'a Names,
    commodity: &Commodity,
    built: &[Classified],
) -> Vec<Row<'a>> {
    let row = |(at, txn): (usize, &'a QbTransaction)| {
        let origin = parsed.registers.origins.get(&txn.id)?;
        let own = names.accounts.get(&origin.register)?.as_str();
        let copy = |leg: usize| {
            let copy = origin.copies.iter().find(|(at, _)| *at == leg);
            copy.map(|(_, id)| id.as_str())
        };
        let postings = &built[at].transaction.postings;
        let mut taken: HashSet<usize> = HashSet::new();
        let sides = origin.others.iter().filter_map(|(leg, name)| {
            let posting = txn.postings.get(*leg)?;
            let account = names.accounts.get(name)?.as_str();
            let there = Moved {
                date: &txn.date,
                name,
                account,
                amount: posting.amount,
                from: &origin.register,
                from_account: own,
            };
            let moved = if origin.is_transfer {
                Moved {
                    name: &origin.register,
                    account: own,
                    amount: posting.amount.neg().ok()?,
                    from: name,
                    from_account: account,
                    ..there
                }
            } else {
                there
            };
            // An account's transfer with itself has no other side.
            if own == account || posting.amount.is_zero() || posting.units.is_some() {
                return None;
            }
            let line = (0..postings.len()).find(|line| {
                !taken.contains(line)
                    && moves(&postings[*line], moved.account, moved.amount, commodity)
            })?;
            taken.insert(line);
            Some(RowSide {
                moved,
                line,
                copy: copy(*leg),
            })
        });
        let sides: Vec<_> = sides.collect();
        (!sides.is_empty()).then_some(Row { at, origin, sides })
    };
    parsed
        .transactions
        .iter()
        .enumerate()
        .filter_map(row)
        .collect()
}

/// The transfers of `parsed` between two accounts that are one in the journal, by
/// id: the place of each, that account, and what moves.
fn within<'a>(parsed: &'a QbJournal, names: &'a Names) -> HashMap<&'a str, (usize, &'a str, Dec)> {
    let transfers = parsed.transactions.iter().enumerate();
    transfers
        .filter_map(|(at, txn)| {
            let origin = parsed.registers.origins.get(&txn.id)?;
            let [(leg, other)] = origin.others.as_slice() else {
                return None;
            };
            let own = names.accounts.get(&origin.register)?;
            let is_one = origin.is_transfer && names.accounts.get(other)? == own;
            let amount = txn.postings.get(*leg)?.amount;
            is_one.then_some((txn.id.as_str(), (at, own.as_str(), amount)))
        })
        .collect()
}

/// Whether `entry` only moves `amount` out of `account` and back.
fn is_within(entry: &Transaction, account: &str, amount: Dec) -> bool {
    let moved = |posting: &Posting| {
        let [only] = posting.amounts.as_slice() else {
            return false;
        };
        let is_out = || amount.neg().is_ok_and(|out| only.quantity == out);
        posting.account.0 == account && (only.quantity == amount || is_out())
    };
    entry.postings.len() == 2 && entry.postings.iter().all(moved)
}

/// The entries of `held` that nobody imported, though they have the id of a
/// transfer: all they have are such ids, and they do more than a transfer does.
fn typed(
    held: &[Held<'_>],
    names: &Names,
    commodity: &Commodity,
) -> HashMap<usize, HashSet<usize>> {
    let line_of = |held: &Held<'_>, id: &str| {
        let postings = &held.entry.postings;
        postings.iter().position(|line| {
            let Some(amount) = plain_money(line, commodity) else {
                return false;
            };
            let others = postings
                .iter()
                .filter(|other| other.account != line.account);
            let others: Vec<&String> = others
                .flat_map(|other| names.for_account(&other.account.0))
                .collect();
            // The bank dates an entry later than the person who typed it.
            let dates: Vec<String> = near(&held.entry.date).collect();
            let proves = |name: &String, other: &String| {
                dates
                    .iter()
                    .any(|date| is_transfer_id(id, date, name, other, amount))
            };
            names
                .for_account(&line.account.0)
                .iter()
                .any(|name| others.iter().any(|other| proves(name, other)))
        })
    };
    // What was imported has an id of its own.
    let is_record = |held: &&Held<'_>| {
        let postings = held.entry.postings.iter();
        let mut names = postings.flat_map(|line| names.for_account(&line.account.0));
        names.any(|name| held.is_record_of(name))
    };
    held.iter()
        .filter(|held| held.entry.postings.len() > 2)
        .filter(|held| !is_record(held))
        .filter_map(|held| {
            let lines = held.ids.iter().map(|id| line_of(held, id));
            Some((held.position, lines.collect::<Option<HashSet<usize>>>()?))
        })
        .collect()
}

/// Those of `entry`'s ids that a QIF file's record can have.
fn ids_of(entry: &Transaction) -> Vec<&str> {
    let ids = reimport::ids_of(entry, ID_TAG).into_iter();
    ids.filter(|id| ImportSource::Qif.can_have_made(id))
        .collect()
}

impl<'a> Joining<'a> {
    fn on(&self, date: &str) -> impl Iterator<Item = &Held<'a>> {
        let places = self.by_date.get(date).into_iter().flatten();
        places.map(|&at| &self.held[at])
    }

    /// The first line of `held` for `moved`'s account and amount that is no
    /// other transfer's.
    fn free_line(&self, held: &Held<'_>, moved: &Moved<'_>) -> Option<usize> {
        let is_free = |line: &usize| !self.used.contains(&(held.position, *line));
        self.lines(held, moved).find(is_free)
    }

    fn lines(&self, held: &Held<'_>, moved: &Moved<'_>) -> impl Iterator<Item = usize> {
        let postings = held.entry.postings.iter().enumerate();
        postings
            .filter(|(_, line)| moves(line, moved.account, moved.amount, &self.commodity))
            .map(|(at, _)| at)
    }

    /// A line of a plain transfer is all of it.
    fn take(&mut self, position: usize, line: usize, lines: usize) {
        self.used.insert((position, line));
        if lines == 2 {
            self.used.insert((position, 1 - line));
        }
    }

    /// Note which entries the file has, besides plain transfers.
    fn settle(&mut self, built: &[Classified]) {
        let records: HashSet<&str> = built
            .iter()
            .filter(|row| {
                let origin = self.parsed.registers.origins.get(&row.id);
                !origin.is_some_and(|origin| origin.is_transfer)
            })
            .map(|row| row.id.as_str())
            .collect();
        self.settled = self
            .held
            .iter()
            .filter(|held| held.ids.iter().any(|id| records.contains(id)))
            .map(|held| held.position)
            .collect();
    }

    /// Whether the journal has `row`, a transfer, under its id. An id is one of
    /// both sides, so an entry with it that is of `row`'s own account and more
    /// than this transfer has it from the other side.
    fn is_known(&mut self, row: &Row<'_>, built: &mut Classified) -> bool {
        let moved = row.sides[0].moved;
        let is_other_record = |held: &Held<'_>| {
            let others = held.ids.iter().filter(|id| **id != built.id);
            let in_file = others.filter_map(|id| self.parsed.registers.origins.get(*id));
            in_file
                .filter(|origin| !origin.is_transfer)
                .any(|origin| origin.register == row.origin.register)
                || (held.entry.postings.len() > 2 && held.is_record_of(&row.origin.register))
        };
        let places = self.by_id.get(built.id.as_str());
        let places = places.map_or(&[][..], Vec::as_slice);
        let holders: Vec<&Held<'_>> = places
            .iter()
            .map(|&at| &self.held[at])
            .filter(|held| !is_other_record(held))
            .collect();
        let free = |held: &&&Held<'_>| self.free_line(held, &moved).is_some();
        // One that somebody changed is what it is.
        let changed = |held: &&&Held<'_>| self.lines(held, &moved).next().is_none();
        let Some(&held) = holders
            .iter()
            .find(free)
            .or_else(|| holders.iter().find(changed))
        else {
            return false;
        };
        let line = self.free_line(held, &moved);
        let postings = &held.entry.postings;
        let (position, count) = (held.position, postings.len());
        let own_id = held.own_id;
        // It says what the other side's register, or the split, says of it.
        let is_part = line.map_or_else(
            || count > 2 && held.ids.first() != Some(&built.id.as_str()),
            |_| held.ids.len() > 1 || postings[0].account.0 != moved.account,
        );
        if is_part
            || places.len() > 1
            || !matches!(built.classification, RowClassification::Conflicting { .. })
        {
            built.classification = RowClassification::Unchanged;
        }
        if let (Some(line), Some(id)) = (line, own_id) {
            built.part_of = (count > 2 || id != built.id).then(|| PartOf {
                id: id.to_string(),
                line,
            });
        }
        if let Some(line) = line {
            self.take(position, line, count);
        }
        true
    }

    /// The ids of the transfers that are in a new split of the file, and that
    /// the journal can have by themselves.
    fn open(&self, rows: &[Row<'a>], built: &[Classified]) -> HashSet<&'a str> {
        rows.iter()
            .filter(|row| !row.origin.is_transfer)
            .filter(|row| built[row.at].classification == RowClassification::New)
            .flat_map(|row| row.sides.iter().map(move |side| (row.at, side)))
            .filter(|(at, side)| !self.joined.contains(&(*at, side.line)))
            .filter_map(|(_, side)| side.copy)
            .collect()
    }

    /// Whether the journal has `row`, a transfer, under the id of another that is
    /// just like it. Which of several gets which id depends on which side of each
    /// the file has first. `open` are ids that are another's.
    fn is_alike(&mut self, row: &Row<'_>, open: &HashSet<&str>, built: &mut Classified) -> bool {
        let moved = row.sides[0].moved;
        let found = self
            .on(moved.date)
            .filter(|held| held.entry.postings.len() == 2)
            .filter(|held| !held.ids.iter().any(|id| open.contains(id)))
            .filter(|held| held.has_transfer_id(moved.name, moved.from, moved.amount))
            .find_map(|held| Some((held.position, self.free_line(held, &moved)?, held.own_id)));
        let Some((position, line, id)) = found else {
            return false;
        };
        self.take(position, line, 2);
        built.classification = RowClassification::Unchanged;
        built.part_of = id.map(|id| PartOf {
            id: id.to_string(),
            line,
        });
        true
    }

    /// Whether the file has a say in what goes with an entry read from
    /// `register`: it has that register, and `copy` isn't one of the entry's ids.
    fn is_ruled_out(&self, held: &Held<'_>, register: &str, copy: Option<&str>) -> bool {
        match copy {
            Some(_) => !held.ids.iter().any(|id| self.copy_ids.contains(id)),
            None => self.parsed.registers.in_file.contains(register),
        }
    }

    /// The entry and the line of it that is `moved`, a transfer in the register
    /// of its account, read from that of the other.
    fn other_side_of_transfer(
        &self,
        moved: &Moved<'_>,
        copy: Option<&str>,
    ) -> Option<(&Held<'a>, usize)> {
        self.on(moved.date)
            .filter(|held| held.editable && held.own_id.is_some())
            .filter(|held| !self.settled.contains(&held.position))
            .filter(|held| !self.is_ruled_out(held, moved.from, copy))
            .find_map(|held| {
                let line = self.free_line(held, moved)?;
                let is_plain = || {
                    held.has_transfer_id(moved.name, moved.from, moved.amount)
                        && held
                            .plain_line(moved, moved.from_account, &self.commodity)
                            .is_some()
                };
                let is_line = || {
                    self.names.is_only(moved.name, moved.account) && held.is_record_of(moved.from)
                };
                (is_plain() || is_line()).then_some((held, line))
            })
    }

    /// The entry and the line of it that is `moved`, a line of a split of the
    /// other account, read from the register of its account.
    fn other_side_of_line(
        &self,
        moved: &Moved<'_>,
        copy: Option<&str>,
        is_free: impl Fn(&Held<'_>) -> bool,
    ) -> Option<&Held<'a>> {
        self.on(moved.date)
            .filter(|held| held.editable && held.own_id.is_some() && held.ids.len() == 1)
            .filter(|held| is_free(held) && !self.is_ruled_out(held, moved.name, copy))
            .find(|held| {
                let Some(line) = held.plain_line(moved, moved.account, &self.commodity) else {
                    return false;
                };
                // The split's line for that account has another amount, so what
                // is said of this one has no place there.
                let theirs = &held.entry.postings[1 - line];
                let is_said = theirs.date.is_some()
                    || theirs.date2.is_some()
                    || theirs.balance_assertion.is_some();
                !is_said
                    && (held.has_transfer_id(moved.name, moved.from, moved.amount)
                        || (self.names.is_only(moved.from, moved.from_account)
                            && held.is_record_of(moved.name)))
            })
    }

    /// Whether `row`, a transfer, is a line of an entry the journal has.
    fn join_into(&mut self, row: &Row<'_>, built: &mut Classified) -> bool {
        let RowSide { moved, copy, .. } = row.sides[0];
        let Some((held, line)) = self.other_side_of_transfer(&moved, copy) else {
            return false;
        };
        let (position, count) = (held.position, held.entry.postings.len());
        let id = held.own_id.map(str::to_string);
        self.take(position, line, count);
        // One the journal has under its id is another line of the same day.
        if let (RowClassification::New, Some(id)) = (&built.classification, id) {
            built.part_of = Some(PartOf { id, line });
            built.join = Some(Join::Into);
        }
        built.classification = RowClassification::Unchanged;
        true
    }

    /// Lines of one account that said the same used to be written as one. Take
    /// out of `rows` the transfers that such a line adds up.
    fn join_sums(&mut self, rows: &mut Vec<&Row<'_>>, built: &mut [Classified]) {
        let mut alike: BTreeMap<(&str, &str, &str), Vec<&Row<'_>>> = BTreeMap::new();
        for row in rows.iter() {
            let RowSide { moved, copy, .. } = row.sides[0];
            let is_new = built[row.at].classification == RowClassification::New;
            if copy.is_none() && is_new && !self.parsed.registers.in_file.contains(moved.from) {
                let key = (moved.date, moved.name, moved.from);
                alike.entry(key).or_default().push(row);
            }
        }
        for rows_alike in alike.into_values().filter(|rows| rows.len() > 1) {
            let sum = rows_alike
                .iter()
                .try_fold(Dec::zero(), |sum, row| sum.add(row.sides[0].moved.amount));
            let Ok(amount) = sum else { continue };
            let moved = Moved {
                amount,
                ..rows_alike[0].sides[0].moved
            };
            let found = self.other_side_of_transfer(&moved, None);
            let found = found.filter(|(held, _)| held.entry.postings.len() > 2);
            let Some((held, line)) = found else { continue };
            let (position, count) = (held.position, held.entry.postings.len());
            let Some(id) = held.own_id.map(str::to_string) else {
                continue;
            };
            self.take(position, line, count);
            for row in &rows_alike {
                let row = &mut built[row.at];
                row.classification = RowClassification::Unchanged;
                row.part_of = Some(PartOf {
                    id: id.clone(),
                    line,
                });
                row.join = Some(Join::Into);
            }
            rows.retain(|row| !rows_alike.iter().any(|joined| joined.at == row.at));
        }
    }

    /// Write `row`, a new split, over the transfers in it that the journal has.
    fn join_over(&mut self, row: &Row<'_>, rows: &[Row<'_>], built: &mut [Classified]) {
        let mut sides: Vec<(Side, usize)> = Vec::new();
        for side in &row.sides {
            let free = |held: &Held<'_>| !self.used.contains(&(held.position, 0));
            let found = self.other_side_of_line(&side.moved, side.copy, free);
            let found = found.map(|held| (held.position, held.own_id, held.entry));
            let found = found.or_else(|| self.trade_for(side, rows, built));
            let Some((position, Some(id), entry)) = found else {
                continue;
            };
            self.take(position, 0, 2);
            self.joined.insert((row.at, side.line));
            let entry = entry.clone();
            sides.push((
                Side {
                    id: id.to_string(),
                    entry,
                },
                side.line,
            ));
        }
        if !sides.is_empty() {
            let built = &mut built[row.at];
            take_over(built, &sides, &around(row));
            let sides = sides.into_iter().map(|(side, _)| side).collect();
            built.join = Some(Join::Over(sides));
        }
    }

    /// The other side of `moved`, when a transfer of the file has that entry's id
    /// and another entry of the journal can be that transfer. Two splits in the
    /// two registers, each with its other side, have one id for both of those.
    fn trade_for(
        &mut self,
        side: &RowSide<'_>,
        rows: &[Row<'_>],
        built: &mut [Classified],
    ) -> Option<(usize, Option<&'a str>, &'a Transaction)> {
        let wanted = self.other_side_of_line(&side.moved, side.copy, |held| {
            self.used.contains(&(held.position, 0))
        })?;
        let wanted = (wanted.position, wanted.own_id, wanted.entry);
        let id = ids_of(wanted.2).first().copied()?;
        let row = rows
            .iter()
            .filter(|row| row.origin.is_transfer)
            .find(|row| built[row.at].id == id && built[row.at].join.is_none())?;
        let theirs = &row.sides[0];
        let (held, line) = self.other_side_of_transfer(&theirs.moved, theirs.copy)?;
        let (position, count) = (held.position, held.entry.postings.len());
        let part = PartOf {
            id: held.own_id?.to_string(),
            line,
        };
        self.take(position, line, count);
        let row = &mut built[row.at];
        row.classification = RowClassification::Unchanged;
        row.part_of = Some(part);
        row.join = Some(Join::Into);
        Some(wanted)
    }

    /// Note each entry of the journal that `row`, which is about to be added, can
    /// be the other side of.
    fn look(
        &mut self,
        row: &Row<'_>,
        rows: &[Row<'_>],
        typed: &HashMap<usize, HashSet<usize>>,
        built: &mut Classified,
    ) {
        if built.classification != RowClassification::New {
            return;
        }
        for side in &row.sides {
            if self.joined.contains(&(row.at, side.line)) {
                continue;
            }
            let is_transfer = row.origin.is_transfer;
            let found = self.candidate(side, is_transfer, typed);
            let found = found.or_else(|| {
                let (wanted, instead) = self.candidate_to_trade(side, rows, typed)?;
                self.take(instead.0, instead.1, instead.2);
                Some(wanted)
            });
            let Some((position, line, count)) = found else {
                continue;
            };
            self.take(position, line, count);
            built.maybe.push(Maybe {
                position,
                legs: (side.line, line),
                over: (!is_transfer).then(|| around(row)),
            });
        }
    }

    /// The entry that can be the other side of `side`: its place, the line, and
    /// how many it has. Where the file has the other side, that can only be the
    /// journal's copy of it.
    fn candidate(
        &self,
        side: &RowSide<'_>,
        is_transfer: bool,
        typed: &HashMap<usize, HashSet<usize>>,
    ) -> Option<(usize, usize, usize)> {
        let moved = &side.moved;
        // One whose own id says what it is has the date of its file.
        let is_dated = |held: &&Held<'_>| held.entry.date == moved.date || !self.is_as_read(held);
        let dates: Vec<String> = near(moved.date).collect();
        dates
            .iter()
            .flat_map(|date| self.on(date))
            .filter(is_dated)
            .filter(|held| held.editable && !self.settled.contains(&held.position))
            .filter(|held| !typed.contains_key(&held.position))
            .filter(|held| {
                side.copy.is_none() || held.ids.iter().any(|id| self.copy_ids.contains(id))
            })
            .find_map(|held| {
                let line = self.like_line(held, moved, is_transfer)?;
                let count = held.entry.postings.len();
                self.may_be(held, moved, is_transfer)
                    .then_some((held.position, line, count))
            })
    }

    /// As [`Joining::trade_for`], where nothing shows that the transfer of the
    /// file is the other entry: the entry for `side`, and that one.
    #[expect(clippy::type_complexity, reason = "two of what `candidate` returns")]
    fn candidate_to_trade(
        &self,
        side: &RowSide<'_>,
        rows: &[Row<'_>],
        typed: &HashMap<usize, HashSet<usize>>,
    ) -> Option<((usize, usize, usize), (usize, usize, usize))> {
        let moved = &side.moved;
        if side.copy.is_some() {
            return None;
        }
        self.on(moved.date)
            .filter(|held| held.editable && self.used.contains(&(held.position, 0)))
            .filter(|held| held.has_transfer_id(moved.name, moved.from, moved.amount))
            .find_map(|held| {
                let line = held.plain_line(moved, moved.account, &self.commodity)?;
                let known = rows.iter().find(|row| {
                    let id = &self.parsed.transactions[row.at].id;
                    row.origin.is_transfer && held.ids.contains(&id.as_str())
                })?;
                let instead = self.candidate(&known.sides[0], true, typed)?;
                Some(((held.position, line, 2), instead))
            })
    }

    /// The line of `held` that could be `moved`: one with its amount or, where
    /// `held` can be a split with several added up, one with more.
    fn like_line(&self, held: &Held<'_>, moved: &Moved<'_>, is_transfer: bool) -> Option<usize> {
        self.free_line(held, moved).or_else(|| {
            let amount = moved.amount;
            let is_part = |line: &Posting| {
                line.account.0 == moved.account
                    && plain_money(line, &self.commodity).is_some_and(|whole| {
                        is_out(whole) == is_out(amount) && whole.abs().ok() > amount.abs().ok()
                    })
            };
            let postings = &held.entry.postings;
            (is_transfer && postings.len() > 2 && held.is_record_of(moved.from))
                .then(|| postings.iter().position(is_part))
                .flatten()
                .filter(|line| !self.used.contains(&(held.position, *line)))
        })
    }

    /// Whether `held` has a line for the account at the other end of `moved`, and
    /// no id that says it is something else.
    fn may_be(&self, held: &Held<'_>, moved: &Moved<'_>, is_transfer: bool) -> bool {
        let postings = &held.entry.postings;
        // A split is written over the entry, which can't be more than a transfer.
        let plain = held.plain_line(moved, moved.account, &self.commodity);
        if !is_transfer && plain.is_none() {
            return false;
        }
        // Whose record it has to be. A dividend paid into another account has no
        // line for that.
        let register = if is_transfer { moved.from } else { moved.name };
        if held.is_record_of(register) {
            return true;
        }
        let mut accounts = postings.iter().map(|line| &line.account.0);
        if !accounts.any(|account| is_or_is_under(account, moved.from_account)) {
            return false;
        }
        if held.has_transfer_id(moved.name, moved.from, moved.amount) && postings.len() == 2 {
            // A transfer in this one's own register is another one.
            return !(is_transfer && postings[0].account.0 == moved.account);
        }
        !self.is_as_read(held)
    }

    /// Whether an id of `held` proves which of the source's records it is.
    fn is_as_read(&self, held: &Held<'_>) -> bool {
        let mut names = self.names.accounts.keys();
        if names.any(|name| held.is_record_of(name)) {
            return true;
        }
        let [first, second] = held.entry.postings.as_slice() else {
            return false;
        };
        let Some(amount) = plain_money(first, &self.commodity) else {
            return false;
        };
        let (firsts, seconds) = (
            self.names.for_account(&first.account.0),
            self.names.for_account(&second.account.0),
        );
        firsts.iter().any(|name| {
            seconds
                .iter()
                .any(|other| held.has_transfer_id(name, other, amount))
        })
    }
}

fn around(row: &Row<'_>) -> Around {
    // A split's sides are of the accounts it transfers with, and from its own.
    let own = row.sides[0].moved.from_account.to_string();
    let others = row.sides.iter().map(|side| side.moved.account.to_string());
    Around {
        accounts: others.chain([own.clone()]).collect(),
        own,
    }
}

/// Join `row`, which the person says is the other side of each entry in `said`,
/// with those. `false`, and nothing is changed, when one of those has no id of its
/// own to find it by.
pub(crate) fn join_as_said(row: &mut Classified, journal: &Journal, said: &[Maybe]) -> bool {
    let holders = |id: &str| {
        let entries = journal.transactions.iter();
        entries.filter(|entry| ids_of(entry).contains(&id)).count()
    };
    let sides: Option<Vec<(Side, &Maybe)>> = said
        .iter()
        .map(|maybe| {
            let entry = &journal.transactions[maybe.position];
            let id = ids_of(entry).into_iter().find(|id| holders(id) == 1)?;
            let side = Side {
                id: id.to_string(),
                entry: entry.clone(),
            };
            Some((side, maybe))
        })
        .collect();
    let Some(sides) = sides else {
        return false;
    };
    let Some((first, maybe)) = sides.first() else {
        return false;
    };
    let Some(around) = &maybe.over else {
        row.part_of = Some(PartOf {
            id: first.id.clone(),
            line: maybe.legs.1,
        });
        row.classification = RowClassification::Unchanged;
        row.join = Some(Join::Into);
        return true;
    };
    let around = around.clone();
    let mut joined = match row.join.take() {
        Some(Join::Over(sides)) => sides,
        _ => Vec::new(),
    };
    let sides: Vec<(Side, usize)> = sides
        .into_iter()
        .map(|(side, maybe)| (side, maybe.legs.0))
        .collect();
    take_over(row, &sides, &around);
    joined.extend(sides.into_iter().map(|(side, _)| side));
    row.join = Some(Join::Over(joined));
    true
}

/// Give `row`, a split, what the transfers in it say: each its id and its notes,
/// and its line, given with it, the mark and the statement it is on.
fn take_over(row: &mut Classified, sides: &[(Side, usize)], around: &Around) {
    let split = &mut row.transaction;
    let mut accounts = split.postings.iter().map(|line| &line.account.0);
    let own_line = accounts.position(|account| *account == around.own);
    let mark_of = |side: &Transaction, posting: &Posting| match posting.status {
        Status::Unmarked => side.status,
        own => own,
    };
    let mut lines: Vec<(usize, Status)> = Vec::new();
    for (Side { entry, .. }, at) in sides {
        let at = *at;
        for posting in &entry.postings {
            if posting.account != split.postings[at].account {
                // The split's own line has another amount than this one had, and
                // where all of it goes on to another account there is none.
                match own_line {
                    Some(own) => {
                        say_also(&mut split.postings[own], posting, OUTSTANDING, &split.date);
                    }
                    None => say(&mut split.postings[at].comment, &without_statement(posting)),
                }
                continue;
            }
            say_also(&mut split.postings[at], posting, RECONCILED, &split.date);
            split.postings[at]
                .balance_assertion
                .clone_from(&posting.balance_assertion);
            if let Some(flag) = row.flags.get_mut(at) {
                // The other file's to say.
                *flag = None;
            }
            lines.push((at, mark_of(entry, posting)));
        }
        if entry.date != split.date && split.postings[at].date.is_none() {
            let dated = split.postings[at].clone();
            say_also(
                &mut split.postings[at],
                &Posting {
                    comment: format!("date:{}", entry.date),
                    tags: Vec::new(),
                    ..dated
                },
                RECONCILED,
                &split.date,
            );
        }
        let line = &mut split.postings[at].comment;
        // What somebody called it, and wrote above it, isn't lost with it.
        if entry.description != split.description {
            say(line, &journal_text::comment(&entry.description));
        }
        if !entry.code.is_empty() && entry.code != split.code {
            say(line, &format!("No. {}", entry.code));
        }
        let ids = reimport::ids_of(entry, ID_TAG);
        let own = ids.iter().fold(entry.comment.clone(), |text, _| {
            retagged(&text, ID_TAG, None)
        });
        say(&mut split.comment, &own);
        for id in ids {
            let (first, below) = split.comment.split_once('\n').unwrap_or_default();
            split.comment = format!("{first}, {ID_TAG}: {id}\n{below}");
        }
        if split.date2.is_none() {
            split.date2.clone_from(&entry.date2);
        }
    }
    // The first is written over where it is, under what is above it.
    let above = sides.iter().skip(1).flat_map(|(side, _)| {
        let lines = side.entry.preceding_comment.lines();
        lines.map(|line| line.trim_start_matches([' ', '\t', ';', '#', '*']))
    });
    let above: Vec<&str> = above.filter(|line| !line.trim().is_empty()).collect();
    if !above.is_empty() {
        say(&mut split.comment, &format!("\n{}\n", above.join("\n")));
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
        } else if ours != Status::Unmarked && around.accounts.contains(&posting.account.0) {
            posting.status = ours;
        }
    }
}

/// What the comment of `posting` says, but for which statement it is on.
fn without_statement(posting: &Posting) -> String {
    [RECONCILED, OUTSTANDING]
        .into_iter()
        .fold(posting.comment.clone(), |text, tag| {
            retagged(&text, tag, None)
        })
}

/// Add to `line`, of an entry of `date`, what the comment of `from` says. Where
/// `from` was on a statement, `line` gets `reconciled`: that tag, or the one that
/// says it is on none.
fn say_also(line: &mut Posting, from: &Posting, reconciled: &str, date: &str) {
    say(&mut line.comment, &without_statement(from));
    for (name, now) in [(OUTSTANDING, OUTSTANDING), (RECONCILED, reconciled)] {
        if let Some(value) = tag_value(&from.tags, name) {
            set_tag(line, now, Some(value));
        }
    }
    (line.date, line.date2) = journal_text::posting_dates(&line.comment, date);
}

/// `comment` with tag `name` set in its first line, or taken out of it.
fn retagged(comment: &str, name: &str, value: Option<&str>) -> String {
    match comment.split_once('\n') {
        Some((first, rest)) => format!("{}\n{rest}", upsert_tag(first, name, value)),
        None => upsert_tag(comment, name, value),
    }
}

/// Add to `comment` what `more` says.
fn say(comment: &mut String, more: &str) {
    *comment = both(comment, more);
}
