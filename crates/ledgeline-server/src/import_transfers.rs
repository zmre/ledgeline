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
//! what is "probably the same" for the person to say. So is one whose id says that
//! it is of the other register, whatever its lines are by now.
//!
//! The first id of an entry is its own, and says which record it is. Those after
//! it are of what was joined to it, and only say that those are there.
//!
//! # What becomes of the two
//!
//! Two plain transfers have one id, whichever side was read, so
//! [`reimport::classify`] knows those. That leaves the ones where one side is a
//! line of a split. The split says more, so it is what the journal ends up with,
//! with the id of each side: importing any of the files again finds it.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use ledgeline_core::Dec;
use ledgeline_core::accrual::tag_value;
use ledgeline_core::edit::upsert_tag;
use ledgeline_core::import::details::both;
use ledgeline_core::import::lookalikes::WINDOW_DAYS;
use ledgeline_core::journal_text;
use ledgeline_core::model::{
    AccountName, Amount, Commodity, CostKind, Journal, Posting, PostingType, Status, Transaction,
};
use ledgeline_core::qb_import::plain_aliases;
use ledgeline_core::qb_journal::{ImportSource, Origin, QbJournal, QbTransaction};
use ledgeline_core::qif_import::halves::{self, Half};
use ledgeline_core::qif_import::{
    TRANSIT_DAYS, is_record_id, is_spelt_alike, is_transfer_id, transfer_ids,
};
use ledgeline_core::reconcile::checkpoint::is_checkpoint;
use ledgeline_core::reconcile::{OUTSTANDING, RECONCILED, set_tag, words::date as readable_date};
use ledgeline_core::reimport::{self, ID_TAG, RowClassification};
use ledgeline_core::reports::account_types::AccountType;
use ledgeline_core::reports::periods::add_days;
use ledgeline_core::reports::periods::days_between;
use ledgeline_core::source_names::ORIGINAL;
use ledgeline_core::view::Classes;

use crate::Snapshot;
use crate::error::AppError;
use crate::import_marks::editable_from;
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
    /// It as it was when it was joined.
    pub(crate) entry: Transaction,
    /// The split's line that it is.
    pub(crate) line: usize,
}

/// A line of an entry of the journal, as it was when it was found. The entry can
/// be changed before anything is written to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Line {
    at: usize,
    account: AccountName,
    amounts: Vec<Amount>,
}

impl Line {
    pub(crate) fn of(entry: &Transaction, at: usize) -> Self {
        let line = entry.postings.get(at);
        Self {
            at,
            account: line.map_or_else(|| AccountName(String::new()), |line| line.account.clone()),
            amounts: line.map_or_else(Vec::new, |line| line.amounts.clone()),
        }
    }

    /// Where it is in `entry`, if that still has it.
    pub(crate) fn place_in(&self, entry: &Transaction) -> Option<usize> {
        let line = entry.postings.get(self.at)?;
        (line.account == self.account && is_same_amounts(&line.amounts, &self.amounts))
            .then_some(self.at)
    }
}

/// The line of an entry of the journal that a transfer is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PartOf {
    /// An id that no entry above that one has.
    pub(crate) id: String,
    /// Its line for the account the transfer was read from.
    pub(crate) line: Line,
}

impl PartOf {
    fn new(id: String, entry: &Transaction, line: usize) -> Self {
        Self {
            id,
            line: Line::of(entry, line),
        }
    }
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
    is_over: bool,
}

impl Maybe {
    /// Whether the new entry takes the place of the journal's, if they are the
    /// same.
    pub(crate) fn replaces(&self) -> bool {
        self.is_over
    }
}

/// What an entry with a transfer in it is of, besides its lines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Around {
    /// The account whose register it is in.
    own: String,
    /// Its line for that.
    pub(crate) own_line: Option<usize>,
    /// That and the accounts it transfers with: those a mark is about.
    pub(crate) accounts: HashSet<String>,
    /// The lines of a split that are transfers.
    pub(crate) transfers: Vec<usize>,
    /// The line of a plain transfer for the other account, where the file has the
    /// register of that too. Otherwise a file of that one says what it has.
    pub(crate) other_line: Option<usize>,
}

/// What [`join`] found out about the journal, besides what it says of each row.
#[derive(Debug, Default)]
pub(crate) struct Known {
    /// Entries nobody imported, by place, that have the id of a transfer in
    /// them: a paycheck somebody typed, say. The lines are the ones that have one.
    pub(crate) typed: HashMap<usize, HashSet<usize>>,
    /// Where the journal can have what a line of a new entry moves, by the row and
    /// that line.
    pub(crate) there: HashMap<(usize, usize), InBooks>,
    /// The accounts that the source has a name for.
    sources: HashSet<String>,
}

impl Known {
    /// Whether `line` is for `account`, or for a part of it that a person put it in.
    pub(crate) fn is_there(&self, line: &str, account: &str) -> bool {
        line == account || (is_or_is_under(line, account) && !self.sources.contains(line))
    }
}

/// Where the journal can have what a line of a new entry moves.
#[derive(Debug, Default)]
pub(crate) struct InBooks {
    /// The nearest in time first.
    pub(crate) places: Vec<There>,
    /// The id that the register of the line's account has it under, for a line of a
    /// split.
    pub(crate) id: Option<String>,
    pub(crate) moves: Moves,
}

/// What a line moves, by the names of the file: into which account, and from which.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub(crate) struct Moves {
    to: String,
    from: String,
    amount: (i128, u32),
}

impl Moves {
    fn of(moved: &Moved<'_>) -> Self {
        let amount = moved.amount.normalized();
        Self {
            to: moved.name.to_string(),
            from: moved.from.to_string(),
            amount: (amount.mantissa, amount.places),
        }
    }

    /// How many of the ids of `entry` say that it has this transfer.
    pub(crate) fn ids_in(&self, entry: &Transaction) -> usize {
        let amount = Dec::new(self.amount.0, self.amount.1);
        let is_it = |id: &&str| {
            near(&entry.date, WINDOW_DAYS)
                .any(|(_, date)| is_transfer_id(id, &date, &self.to, &self.from, amount))
        };
        ids_of(entry).into_iter().filter(is_it).count()
    }
}

/// A line of the journal's with the account and amount of one of a new entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct There {
    pub(crate) position: usize,
    pub(crate) line: usize,
    /// Nothing else of the person's moves with it: it is a deposit, and says less
    /// than the split about where it is from.
    pub(crate) is_deposit: bool,
    is_editable: bool,
    /// Its id says that it is this transfer.
    is_known: bool,
}

impl There {
    /// Whether it can get an id.
    pub(crate) fn is_editable(&self) -> bool {
        self.is_editable
    }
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

    /// Whether `name` is all the source calls `account`, but for letters of another
    /// case and spaces.
    fn is_only(&self, name: &str, account: &str) -> bool {
        let names = self.for_account(account);
        !names.is_empty() && names.iter().all(|known| is_spelt_alike(known, name))
    }

    /// `name`, which is `account`, in each way that the source spells it. A register
    /// has its own name, and what names it in another file can have other letters.
    fn spellings<'a>(&'a self, name: &'a str, account: &str) -> impl Iterator<Item = &'a str> {
        let names = self.for_account(account).iter().map(String::as_str);
        let others = names.filter(move |known| *known != name && is_spelt_alike(known, name));
        std::iter::once(name).chain(others)
    }
}

/// The accounts of `journal` that the source has a name for, in `parsed` or in an
/// earlier file.
pub(crate) fn source_accounts(
    parsed: &QbJournal,
    journal: &Journal,
    resolve: impl Fn(&str) -> Option<String>,
) -> HashSet<String> {
    let names = Names::of(parsed, journal, resolve);
    names.by_account.into_keys().collect()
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

impl Moved<'_> {
    /// The same transfer, as the other register has it.
    fn other(&self) -> Option<Self> {
        Some(Self {
            date: self.date,
            name: self.from,
            account: self.from_account,
            amount: self.amount.neg().ok()?,
            from: self.name,
            from_account: self.account,
        })
    }
}

/// An entry that an earlier file wrote, or that has the id of one. Or one with no
/// id that has only two lines.
struct Held<'a> {
    position: usize,
    entry: &'a Transaction,
    ids: Vec<&'a str>,
    /// An id that no other entry has, to find it by.
    own_id: Option<&'a str>,
    /// An id that no entry above it has. A person can have copied it, id and all.
    first_id: Option<&'a str>,
    editable: bool,
}

impl Held<'_> {
    /// Whether `id` is its own. That is the first. Those of what it was joined
    /// with come after that.
    fn is_own(&self, id: &str) -> bool {
        self.ids.first() == Some(&id)
    }

    /// Whether it moves something from one place to one other, whatever a person
    /// put in an envelope beside that.
    fn is_two_lines(&self) -> bool {
        let lines = self.entry.postings.iter();
        lines
            .filter(|line| line.ptype == PostingType::Regular)
            .count()
            == 2
    }

    /// Whether both its sides are in it already.
    fn is_joined(&self) -> bool {
        self.ids.len() > 1 && self.is_two_lines()
    }

    /// Whether its own id proves that it is what `register` has of `date`, other
    /// than a transfer with an id of its own.
    fn is_record_of(&self, register: &str, date: &str) -> bool {
        let Some(id) = self.ids.first() else {
            return false;
        };
        let payees: BTreeSet<&str> = [self.entry.description.as_str(), ""].into();
        // The line for its register is the first, unless a person moved it. A split
        // that all goes elsewhere has none.
        let amounts = self.entry.postings.iter().filter_map(worth);
        amounts.chain([Dec::zero()]).any(|amount| {
            payees
                .iter()
                .any(|payee| is_record_id(id, date, register, amount, payee))
        })
    }

    /// Whether its own id proves that it is `moved`, from either register.
    fn is_transfer(&self, moved: &Moved<'_>, names: &Names) -> bool {
        let Some(id) = self.ids.first() else {
            return false;
        };
        let mut name = names.spellings(moved.name, moved.account);
        name.any(|name| {
            let mut from = names.spellings(moved.from, moved.from_account);
            from.any(|from| is_transfer_id(id, moved.date, name, from, moved.amount))
        })
    }

    /// Whether it is nothing but the two lines of `moved`.
    fn is_only(&self, moved: &Moved<'_>, commodity: &Commodity) -> bool {
        let is = |line: &Posting| moves(line, moved.account, moved.amount, commodity);
        let back = moved.other();
        let is_back = |line: &Posting| {
            back.is_some_and(|back| moves(line, back.account, back.amount, commodity))
        };
        match self.entry.postings.as_slice() {
            [first, second] => (is(first) && is_back(second)) || (is(second) && is_back(first)),
            _ => false,
        }
    }
}

/// Whether something else than a QIF import wrote `entry`, such as bank sync.
fn is_of_another_source(entry: &Transaction) -> bool {
    reimport::ids_of(entry, ID_TAG).len() > ids_of(entry).len()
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

/// The days that are no more than `most` days from `date`, the nearest first, with
/// how many days off each is. A person can have dated an entry [`WINDOW_DAYS`] from
/// the day that a bank has.
fn near(date: &str, most: i64) -> impl Iterator<Item = (i64, String)> {
    let days = (1..=most).flat_map(|days| [days, -days]);
    let days = [0].into_iter().chain(days);
    days.map(|days| (days.abs(), add_days(date, days)))
}

fn is_out(amount: Dec) -> bool {
    amount < Dec::zero()
}

fn moves(posting: &Posting, account: &str, amount: Dec, commodity: &Commodity) -> bool {
    posting.account.0 == account && plain_money(posting, commodity) == Some(amount)
}

/// What `posting` moves, if that is only `commodity` and has no cost.
pub(crate) fn plain_money(posting: &Posting, commodity: &Commodity) -> Option<Dec> {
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
    /// What it moves in its own account, for a split of one line: that is a
    /// transfer too, but its id says so only of the register it is in.
    one: Option<RowSide<'a>>,
    /// What it moves in its own account, for a transfer. What each of its lines
    /// for another account moves there, for a split.
    sides: Vec<RowSide<'a>>,
}

#[derive(Clone, Copy)]
struct RowSide<'a> {
    moved: Moved<'a>,
    /// The line of the entry built from it.
    line: usize,
    /// The id of the other copy, when the file has that.
    copy: Option<&'a str>,
}

impl<'a> Row<'a> {
    /// Whether it is only a transfer, whether or not it was written as a split.
    fn is_transfer(&self) -> bool {
        self.origin.is_transfer || self.one.is_some()
    }

    /// What it moves in its own account, for one that is only a transfer.
    fn own(&self) -> RowSide<'a> {
        self.one.unwrap_or(self.sides[0])
    }
}

/// The two accounts of a transfer, as the file has them, and the amount.
type Way<'a> = (&'a str, &'a str, (i128, u32));

/// Transfers that are alike but for their days.
#[derive(Default)]
struct Alike<'a> {
    /// Those of the file: the day, and which of the rows.
    rows: Vec<(&'a str, usize)>,
    /// The lines of the journal that can be the other side of one: the day, the entry
    /// and the line.
    lines: BTreeSet<(&'a str, usize, usize)>,
}

impl Alike<'_> {
    /// The row, the entry and the line of each two that go together: as many as can,
    /// and then the nearest.
    fn pairs(mut self) -> Vec<(usize, usize, usize)> {
        self.rows.sort_unstable();
        let lines: Vec<(&str, usize, usize)> = self.lines.into_iter().collect();
        let half = |date: &str| Half {
            day: days_between("1970-01-01", date),
            is_line: false,
        };
        let rows: Vec<Half> = self.rows.iter().map(|(date, _)| half(date)).collect();
        let sides: Vec<Half> = lines.iter().map(|(date, ..)| half(date)).collect();
        halves::pairs(&rows, &sides, TRANSIT_DAYS)
            .into_iter()
            .map(|(row, line)| (self.rows[row].1, lines[line].1, lines[line].2))
            .collect()
    }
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
    /// The first and the last day that the journal has from each account's register.
    days: HashMap<&'a str, Days<'a>>,
    /// Lines of new splits, a row and its line, that are written over an entry.
    joined: HashSet<(usize, usize)>,
    classes: Arc<Classes>,
}

/// Join each new entry of `built` with the other side of its transfer in the
/// journal, where an earlier file wrote that. `built` has one entry for each of
/// `parsed`, in order.
pub(crate) fn join(
    parsed: &QbJournal,
    resolve: impl Fn(&str) -> Option<String>,
    snapshot: &Snapshot,
    built: &mut [Classified],
) -> Known {
    if parsed.source != ImportSource::Qif {
        return Known::default();
    }
    let journal = &snapshot.raw;
    let editable = editable_from(snapshot);
    let names = Names::of(parsed, journal, resolve);
    let commodity = commodity_for(journal);
    let rows = rows(parsed, &names, &commodity, built);
    for (txn, row) in parsed.transactions.iter().zip(built.iter_mut()) {
        row.around = around(parsed, &names, txn, &row.transaction);
    }
    for row in &rows {
        if let (false, None, Some(around)) =
            (row.origin.is_transfer, row.one, &mut built[row.at].around)
        {
            around.transfers = row.sides.iter().map(|side| side.line).collect();
        }
    }
    let copies = parsed.registers.origins.values();
    let copies = copies.flat_map(|origin| &origin.copies);
    let copy_ids: HashSet<&str> = copies.map(|(_, id)| id.as_str()).collect();
    let ids: HashSet<&str> = rows
        .iter()
        .map(|row| parsed.transactions[row.at].id.as_str())
        .chain(copy_ids.iter().copied())
        .collect();
    let within = within(parsed, &names);
    let dates: BTreeSet<&str> = rows
        .iter()
        .map(|row| parsed.transactions[row.at].date.as_str())
        .collect();
    // How far from one of those each day is.
    let mut days_off: HashMap<String, i64> = HashMap::new();
    for (days, date) in dates.into_iter().flat_map(|date| near(date, TRANSIT_DAYS)) {
        let nearest = days_off.entry(date).or_insert(days);
        *nearest = days.min(*nearest);
    }
    // How many have each id, and the place of the first that does.
    let mut holders: HashMap<&str, (usize, usize)> = HashMap::new();
    let mut held: Vec<Held<'_>> = Vec::new();
    for (position, entry) in journal.transactions.iter().enumerate() {
        let ids_here = ids_of(entry);
        for &id in &ids_here {
            holders.entry(id).or_insert((0, position)).0 += 1;
            // Read from the other register, its lines are the other way round.
            if let Some(&(at, account, amount)) = within.get(id)
                && is_within(entry, account, amount)
            {
                built[at].classification = RowClassification::Unchanged;
            }
        }
        let days = days_off.get(entry.date.as_str());
        let is_wanted = match ids_here.is_empty() {
            true => days.is_some_and(|days| *days <= WINDOW_DAYS) && entry.postings.len() == 2,
            false => days.is_some() || ids_here.iter().any(|id| ids.contains(id)),
        };
        if is_wanted && !is_checkpoint(entry) {
            held.push(Held {
                position,
                entry,
                ids: ids_here,
                own_id: None,
                first_id: None,
                editable: editable(entry),
            });
        }
    }
    let mut by_date: HashMap<&str, Vec<usize>> = HashMap::new();
    let mut by_id: HashMap<&str, Vec<usize>> = HashMap::new();
    for (at, entry) in held.iter_mut().enumerate() {
        let is_first = |id: &&str| holders[id].1 == entry.position;
        entry.own_id = entry.ids.iter().copied().find(|id| holders[id].0 == 1);
        entry.first_id = entry.own_id.or(entry.ids.iter().copied().find(is_first));
        by_date.entry(&entry.entry.date).or_default().push(at);
        for &id in &entry.ids {
            by_id.entry(id).or_default().push(at);
        }
    }
    let typed = typed(&held, &names, &commodity);
    let mut joining = Joining {
        parsed,
        names: &names,
        commodity,
        held,
        by_date,
        by_id,
        used: HashSet::new(),
        settled: HashSet::new(),
        copy_ids,
        days: days_in(journal),
        joined: HashSet::new(),
        classes: snapshot.classes(),
    };
    joining.settle(&rows, built);
    // First what the journal has under its own id: nothing else says as much.
    let mut unmatched: Vec<&Row<'_>> = rows
        .iter()
        .filter(|row| row.is_transfer())
        .filter(|row| !joining.is_known(row, &mut built[row.at]))
        .collect();
    // Then the splits, which can only go over a transfer that is there by itself.
    // A plain transfer can be any that is like it.
    let id = |row: &Row<'_>| parsed.transactions[row.at].id.as_str();
    let mut wanted: Wanted<'_, '_> = unmatched.iter().map(|row| (id(row), *row)).collect();
    for row in rows.iter().filter(|row| !row.is_transfer()) {
        if built[row.at].classification == RowClassification::New {
            joining.join_over(row, &mut wanted, built);
        }
    }
    unmatched.retain(|row| wanted.contains_key(id(row)));
    unmatched.retain(|row| !joining.join_into(row, &wanted, &mut built[row.at]));
    joining.join_sums(&mut unmatched, built);
    joining.join_near(&mut unmatched, built);
    for row in &unmatched {
        built[row.at].classification = RowClassification::New;
    }
    joining.look(&rows, &typed, built);
    let there = joining.there(&rows, built, journal, &editable);
    joining.keep_apart(&there, built);
    Known {
        typed,
        there,
        sources: names.by_account.into_keys().collect(),
    }
}

/// The transfers of the file that nothing goes with yet, by id. What the journal has
/// under such an id is that one's and no other's: two entries with one id can't be told
/// apart.
type Wanted<'r, 'a> = HashMap<&'r str, &'r Row<'a>>;

/// Which of `wanted` the journal has `held` for.
fn owner_of<'r, 'a>(held: &Held<'_>, wanted: &Wanted<'r, 'a>) -> Option<&'r Row<'a>> {
    held.ids.first().and_then(|id| wanted.get(id)).copied()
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
        let one = match (sides.as_slice(), postings.len()) {
            ([side], 2) if !origin.is_transfer => own_side(side).filter(|own| {
                let moved = &own.moved;
                moves(&postings[own.line], moved.account, moved.amount, commodity)
            }),
            _ => None,
        };
        (!sides.is_empty()).then_some(Row {
            at,
            origin,
            one,
            sides,
        })
    };
    parsed
        .transactions
        .iter()
        .enumerate()
        .filter_map(row)
        .collect()
}

/// The other line of an entry that has two, of which `side` is one.
fn own_side<'a>(side: &RowSide<'a>) -> Option<RowSide<'a>> {
    Some(RowSide {
        moved: side.moved.other()?,
        line: 1 - side.line,
        copy: side.copy,
    })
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
    let is_line_of = |held: &Held<'_>, id: &str, line: &Posting| {
        let postings = &held.entry.postings;
        plain_money(line, commodity).is_some_and(|amount| {
            let others = postings
                .iter()
                .filter(|other| other.account != line.account);
            let others: Vec<&String> = others
                .flat_map(|other| names.for_account(&other.account.0))
                .collect();
            // The bank dates an entry later than the person who typed it.
            let dates: Vec<String> = near(&held.entry.date, WINDOW_DAYS)
                .map(|(_, date)| date)
                .collect();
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
        names.any(|name| held.is_record_of(name, &held.entry.date))
    };
    held.iter()
        .filter(|held| held.entry.postings.len() > 2)
        .filter(|held| !is_record(held))
        .filter_map(|held| {
            let postings = &held.entry.postings;
            let mut taken: HashSet<usize> = HashSet::new();
            for id in &held.ids {
                let mut open = (0..postings.len()).filter(|at| !taken.contains(at));
                let line = open.find(|at| is_line_of(held, id, &postings[*at]))?;
                // An import wrote both its lines, and a person added to them.
                let back = plain_money(&postings[line], commodity)?.neg().ok()?;
                let back = open.find(|at| {
                    let other = &postings[*at];
                    plain_money(other, commodity) == Some(back)
                        && !names.for_account(&other.account.0).is_empty()
                });
                taken.extend([line].into_iter().chain(back));
            }
            Some((held.position, taken))
        })
        .collect()
}

/// Those of `entry`'s ids that a QIF file's record can have.
pub(crate) fn ids_of(entry: &Transaction) -> Vec<&str> {
    let ids = reimport::ids_of(entry, ID_TAG).into_iter();
    ids.filter(|id| ImportSource::Qif.can_have_made(id))
        .collect()
}

impl<'a> Joining<'a> {
    /// The entries no more than `most` days from `date`, and how many days each is
    /// from it, the nearest first.
    fn about(&self, date: &str, most: i64) -> impl Iterator<Item = (i64, &Held<'a>)> {
        near(date, most).flat_map(move |(days, date)| {
            let places = self.by_date.get(date.as_str()).into_iter().flatten();
            places.map(move |&at| (days, &self.held[at]))
        })
    }

    fn holders(&self, id: &str) -> impl Iterator<Item = &Held<'a>> {
        let places = self.by_id.get(id).into_iter().flatten();
        places.map(|&at| &self.held[at])
    }

    /// Whether `line` is for `account`, or for a part of it that a person put it
    /// in. What is another account of the source's is no part of this one.
    fn is_there(&self, line: &str, account: &str) -> bool {
        line == account
            || (is_or_is_under(line, account) && self.names.for_account(line).is_empty())
    }

    fn starts_with(&self, held: &Held<'_>, account: &str) -> bool {
        let first = held.entry.postings.first();
        first.is_some_and(|line| self.is_there(&line.account.0, account))
    }

    /// Whether the own id of `held` proves that it is a record of `date` in the
    /// register of the other account of `moved`, whatever letters its name has there.
    fn is_other_record(&self, held: &Held<'_>, moved: &Moved<'_>, date: &str) -> bool {
        let mut names = self.names.spellings(moved.from, moved.from_account);
        names.any(|name| held.is_record_of(name, date))
    }

    /// Whether the own id of `held` proves that it is what the register of the
    /// other account of `moved` has. A transfer has one id in both, and starts with
    /// the account it was read from.
    fn is_from_other(&self, held: &Held<'_>, moved: &Moved<'_>) -> bool {
        self.is_other_record(held, moved, moved.date)
            || (held.is_transfer(moved, self.names) && !self.starts_with(held, moved.account))
    }

    fn is_free(&self, held: &Held<'_>, line: usize) -> bool {
        !self.used.contains(&(held.position, line))
    }

    /// The first line of `held` for `moved`'s account and amount that is no
    /// other transfer's. Of several, one of its day.
    fn free_line(&self, held: &Held<'_>, moved: &Moved<'_>) -> Option<usize> {
        let lines = self.lines(held, moved);
        let is_other_day = |line: &usize| {
            let date = held.entry.postings[*line].date.as_deref();
            date.unwrap_or(&held.entry.date) != moved.date
        };
        lines
            .filter(|line| self.is_free(held, *line))
            .min_by_key(is_other_day)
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

    /// Note which entries the file has, besides plain transfers. A split of one
    /// line can also be a line of an entry that was written over it: it has that
    /// line, and says nothing of the others.
    fn settle(&mut self, rows: &[Row<'_>], built: &[Classified]) {
        let ones: HashSet<usize> = rows
            .iter()
            .filter(|row| row.one.is_some())
            .map(|row| row.at)
            .collect();
        let origins = &self.parsed.registers.origins;
        let is_transfer = |id: &str| origins.get(id).is_some_and(|origin| origin.is_transfer);
        let records = built.iter().enumerate();
        let records = records.filter(|(_, row)| !is_transfer(&row.id));
        self.settled = records
            .flat_map(|(at, row)| {
                let holders = self.holders(&row.id);
                holders.filter({
                    let is_one = ones.contains(&at);
                    move |held| !is_one || held.is_own(&row.id)
                })
            })
            .map(|held| held.position)
            .collect();
    }

    /// Whether `held` is what `register`, of `moved`'s account, has: that has
    /// each of its records once.
    fn is_from(&self, held: &Held<'_>, register: &str, moved: &Moved<'_>) -> bool {
        let own = held.ids.first();
        let in_file = own.and_then(|id| self.parsed.registers.origins.get(*id));
        in_file.is_some_and(|origin| !origin.is_transfer && origin.register == register)
            || held.is_record_of(register, &held.entry.date)
            || held.is_record_of(register, moved.date)
            || (held.entry.postings.len() == 2
                && self.starts_with(held, moved.account)
                && !self.is_other_record(held, moved, moved.date)
                && !self.is_other_record(held, moved, &held.entry.date))
    }

    /// Whether the journal has `row`, a transfer, under its id: as an entry by
    /// itself, or in one that was joined with it.
    ///
    /// A plain transfer has that id in both registers. One that is there from the
    /// other register can be the other side of anything like `row`, so it is left
    /// for later.
    fn is_known(&mut self, row: &Row<'_>, built: &mut Classified) -> bool {
        let moved = row.own().moved;
        let is_it = |held: &&Held<'_>| match held.is_own(&built.id) {
            true => row.one.is_some() || self.starts_with(held, moved.account),
            false => !self.is_from(held, &row.origin.register, &moved),
        };
        let own = |held: &&&Held<'_>| held.is_own(&built.id);
        let found: Vec<&Held<'_>> = self.holders(&built.id).filter(is_it).collect();
        let free = |held: &&&Held<'_>| self.free_line(held, &moved).is_some();
        // One that somebody changed is what it is: an exact id always says so.
        let Some(&held) = found
            .iter()
            .find(own)
            .or_else(|| found.iter().find(free))
            .or_else(|| found.first())
        else {
            return false;
        };
        // By itself, it is the same or it isn't. Otherwise it says what the other
        // side's register, or the split, says of it.
        let is_alone = held.is_own(&built.id)
            && held.ids.len() == 1
            && self.holders(&built.id).nth(1).is_none();
        let (position, count) = (held.position, held.entry.postings.len());
        let own_id = held.own_id.map(str::to_string);
        let line = self.free_line(held, &moved);
        if !is_alone {
            built.classification = RowClassification::Unchanged;
        }
        if let Some(line) = line {
            built.part_of = own_id
                .filter(|id| count > 2 || *id != built.id)
                .map(|id| PartOf::new(id, held.entry, line));
            self.take(position, line, count);
        }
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

    /// Whether `held` can still be the other side of something. `copy` is the id of
    /// the one that the file has for that.
    fn is_open(&self, held: &Held<'_>, copy: Option<&str>) -> bool {
        held.editable
            && !held.is_joined()
            && !self.settled.contains(&held.position)
            && (copy.is_none() || held.ids.iter().any(|id| self.copy_ids.contains(id)))
    }

    /// Whether `held` can be the other side of `side`, a line of a split. That is
    /// no split: all that its register moves is that, whatever lines a person gave
    /// it.
    fn can_be_side(&self, held: &Held<'_>, side: &RowSide<'_>) -> bool {
        let moved = &side.moved;
        let own = || {
            let lines = held.entry.postings.iter();
            lines
                .filter(|line| self.is_there(&line.account.0, moved.account))
                .try_fold(Dec::zero(), |sum, line| {
                    sum.add(plain_money(line, &self.commodity)?).ok()
                })
        };
        held.is_two_lines()
            || !held.is_record_of(moved.name, moved.date)
            || own() == Some(moved.amount)
    }

    /// The entries that are shown to be the other side of `moved`, and the line of
    /// each that is.
    fn other_sides(
        &self,
        moved: &Moved<'_>,
        copy: Option<&str>,
    ) -> impl Iterator<Item = (&Held<'a>, usize)> {
        // The file itself says that its own copy is.
        let is_copy = move |held: &&Held<'_>| copy.is_some_and(|copy| held.is_own(copy));
        let copies = copy.into_iter().flat_map(|copy| self.holders(copy));
        copies
            .filter(is_copy)
            .chain(self.about(moved.date, WINDOW_DAYS).map(|(_, held)| held))
            .filter(move |held| self.is_open(held, copy) && held.own_id.is_some())
            .filter(move |held| !self.is_ruled_out(held, moved.from, copy))
            .filter_map(move |held| {
                let line = self.free_line(held, moved)?;
                (is_copy(&held) || self.is_shown(held, moved)).then_some((held, line))
            })
    }

    /// Whether `held` is shown to be what the other account's register has of
    /// `moved`.
    fn is_shown(&self, held: &Held<'_>, moved: &Moved<'_>) -> bool {
        let is_plain = held.is_transfer(moved, self.names)
            && self.starts_with(held, moved.from_account)
            && held.is_only(moved, &self.commodity);
        let is_line = || {
            self.names.is_only(moved.name, moved.account)
                && self.is_other_record(held, moved, moved.date)
        };
        is_plain || is_line()
    }

    /// Whether `held` would be that, if its day were `moved`'s: that register has a
    /// transfer like it on another day.
    fn is_shown_but_for_day(&self, held: &Held<'_>, moved: &Moved<'_>) -> bool {
        let date = &held.entry.date;
        self.is_shown(held, &Moved { date, ..*moved })
    }

    /// Where each of `held` is, by its place in the journal.
    fn places(&self) -> HashMap<usize, usize> {
        let held = self.held.iter().enumerate();
        held.map(|(at, held)| (held.position, at)).collect()
    }

    /// Whether `row`, a transfer, is a line of an entry the journal has, which is for
    /// none of the others that are `wanted`.
    fn join_into(
        &mut self,
        row: &Row<'_>,
        wanted: &Wanted<'_, '_>,
        built: &mut Classified,
    ) -> bool {
        let RowSide { moved, copy, .. } = row.own();
        // One from the other register that has its id.
        let same = [Some(built.id.as_str()), copy].into_iter().flatten();
        let same: Vec<&Held<'_>> = same
            .flat_map(|id| self.holders(id).filter(move |held| held.is_own(id)))
            .filter(|held| !self.starts_with(held, moved.account))
            .collect();
        let with_line = |held: &&'_ Held<'a>| Some((held.position, self.free_line(held, &moved)?));
        let known = same.iter().find_map(with_line);
        // One that somebody changed is what it is.
        let is_changed = |held: &&Held<'_>| self.lines(held, &moved).next().is_none();
        if known.is_none() && same.iter().any(is_changed) {
            built.classification = RowClassification::Unchanged;
            return true;
        }
        let found = known.or_else(|| {
            let mut found = self.other_sides(&moved, copy).filter(|(held, _)| {
                copy.is_some() || owner_of(held, wanted).is_none_or(|owner| owner.at == row.at)
            });
            found.next().map(|(held, line)| (held.position, line))
        });
        let Some((position, line)) = found else {
            return false;
        };
        let Some(held) = self.held.iter().find(|held| held.position == position) else {
            return false;
        };
        let count = held.entry.postings.len();
        built.part_of = held
            .first_id
            .map(|id| PartOf::new(id.to_string(), held.entry, line));
        // One that can't be told from another by its ids doesn't get another.
        if built.part_of.is_some() && !held.ids.contains(&built.id.as_str()) {
            built.join = Some(Join::Into);
        }
        built.classification = RowClassification::Unchanged;
        self.take(position, line, count);
        true
    }

    /// Join what is left of `rows`, transfers, with those that an earlier file has on
    /// other days, and take them out: as many as can be, and then the nearest. See the
    /// docs of [`qif_import`]: each account has what its register has, whichever two are
    /// joined.
    ///
    /// That one of the two registers goes on before and after the other's day, and doesn't
    /// have it, shows that it is there on another day.
    /// A line that this shows for one row can go to another row. In weekly transfers that
    /// take eight days, those in the middle show it for the rest.
    ///
    /// [`qif_import`]: ledgeline_core::qif_import
    fn join_near(&mut self, rows: &mut Vec<&Row<'_>>, built: &mut [Classified]) {
        if rows.is_empty() {
            return;
        }
        let days = days_of(self.parsed);
        let mut alike: BTreeMap<Way<'_>, Alike<'_>> = BTreeMap::new();
        for (at, row) in rows.iter().enumerate() {
            let RowSide { moved, copy, .. } = row.own();
            if copy.is_some() {
                continue;
            }
            let is_in_journal = is_within_days(self.days.get(moved.from_account), moved.date);
            // One of its own day that a person changed says more. That is listed.
            let mut same_day = self.about(moved.date, 0).map(|(_, held)| held);
            if same_day.any(|held| {
                self.is_open(held, None)
                    && self.is_from_other(held, &moved)
                    && self.likeness(held, &moved).is_some()
            }) {
                continue;
            }
            let found = self
                .about(moved.date, TRANSIT_DAYS)
                .map(|(_, held)| held)
                .filter(|held| {
                    is_in_journal || is_within_days(days.get(moved.name), &held.entry.date)
                })
                .filter(|held| self.is_open(held, None) && held.own_id.is_some())
                .filter(|held| !self.is_ruled_out(held, moved.from, None))
                .filter(|held| self.is_shown_but_for_day(held, &moved));
            let lines = found.flat_map(|held| {
                // One with a day of its own is another.
                self.lines(held, &moved)
                    .filter(|&line| self.is_free(held, line))
                    .filter(|&line| held.entry.postings[line].date.is_none())
                    .map(|line| (held.entry.date.as_str(), held.position, line))
            });
            let amount = moved.amount.normalized();
            let way = (moved.name, moved.from, (amount.mantissa, amount.places));
            let alike = alike.entry(way).or_default();
            alike.rows.push((moved.date, at));
            alike.lines.extend(lines);
        }
        let mut joined: HashSet<usize> = HashSet::new();
        let places: HashMap<usize, usize> = self.places();
        for (at, position, line) in alike.into_values().flat_map(Alike::pairs) {
            let held = &self.held[places[&position]];
            // Two accounts of the file can be one in the journal, and have one entry.
            if !self.is_free(held, line) {
                continue;
            }
            joined.insert(at);
            let count = held.entry.postings.len();
            let row = &mut built[rows[at].at];
            row.part_of = held
                .own_id
                .map(|id| PartOf::new(id.to_string(), held.entry, line));
            row.join = Some(Join::Into);
            row.classification = RowClassification::Unchanged;
            self.take(position, line, count);
        }
        let mut at = 0..;
        rows.retain(|_| at.next().is_none_or(|at| !joined.contains(&at)));
    }

    /// Lines of one account that said the same used to be written as one. Take
    /// out of `rows` the transfers that such a line adds up.
    fn join_sums(&mut self, rows: &mut Vec<&Row<'_>>, built: &mut [Classified]) {
        let mut alike: BTreeMap<(&str, &str, &str), Vec<&Row<'_>>> = BTreeMap::new();
        for row in rows.iter() {
            let RowSide { moved, copy, .. } = row.own();
            if copy.is_none() && !self.parsed.registers.in_file.contains(moved.from) {
                let key = (moved.date, moved.name, moved.from);
                alike.entry(key).or_default().push(row);
            }
        }
        for rows_alike in alike.into_values().filter(|rows| rows.len() > 1) {
            let sum = rows_alike
                .iter()
                .try_fold(Dec::zero(), |sum, row| sum.add(row.own().moved.amount));
            let Ok(amount) = sum else { continue };
            let moved = Moved {
                amount,
                ..rows_alike[0].own().moved
            };
            let found = self
                .other_sides(&moved, None)
                .find(|(held, _)| held.entry.postings.len() > 2);
            let Some((held, line)) = found else { continue };
            let (position, count) = (held.position, held.entry.postings.len());
            let Some(part) = held
                .own_id
                .map(|id| PartOf::new(id.to_string(), held.entry, line))
            else {
                continue;
            };
            self.take(position, line, count);
            for row in &rows_alike {
                let row = &mut built[row.at];
                row.classification = RowClassification::Unchanged;
                row.part_of = Some(part.clone());
                row.join = Some(Join::Into);
            }
            rows.retain(|row| !rows_alike.iter().any(|joined| joined.at == row.at));
        }
    }

    /// Whether `other`, a transfer of the file, can go with something else than the
    /// `line` of the entry at `position` that is there for it. Then it does.
    fn gives_way(
        &mut self,
        other: &Row<'_>,
        (position, line): (usize, usize),
        wanted: &mut Wanted<'_, '_>,
        built: &mut [Classified],
    ) -> bool {
        let taken = [(position, line), (position, 1 - line)];
        self.used.extend(taken);
        let is_elsewhere = self.join_into(other, wanted, &mut built[other.at]);
        for place in taken {
            self.used.remove(&place);
        }
        if is_elsewhere {
            wanted.remove(self.parsed.transactions[other.at].id.as_str());
        }
        is_elsewhere
    }

    /// Write `row`, a new split, over the transfers in it that the journal has. One
    /// that is there for another of the file's, which is `wanted`, is only for the
    /// split when that one can go with something else.
    fn join_over(&mut self, row: &Row<'_>, wanted: &mut Wanted<'_, '_>, built: &mut [Classified]) {
        let commodity = self.commodity.clone();
        let mut sides: Vec<Side> = Vec::new();
        for side in &row.sides {
            let Some(moved) = side.moved.other() else {
                continue;
            };
            // The split's own line has another amount than that, so what is said of
            // its day and its balance has no place there.
            let is_whole = |held: &Held<'_>, line: usize| {
                held.is_only(&moved, &commodity)
                    && !is_said_of_day(&held.entry.postings[line])
                    && !is_of_another_source(held.entry)
            };
            let is_only = self.names.is_only(moved.name, moved.account);
            let mut all: Vec<_> = self
                .other_sides(&moved, side.copy)
                .filter(|(held, line)| is_whole(held, *line))
                .map(|(held, line)| {
                    let is_copy = side.copy.is_none_or(|copy| held.ids.contains(&copy));
                    // The file itself says what goes with a copy. Where two accounts of the
                    // file are one, nothing can, and the other is listed.
                    let is_shown = side.copy.is_none() && is_only;
                    let owner = owner_of(held, wanted).filter(|_| is_shown);
                    ((!is_copy, owner.is_some()), (held.position, line), owner)
                })
                .collect();
            all.sort_by_key(|(order, ..)| *order);
            let found = all.into_iter().find(|(_, place, owner)| {
                owner.is_none_or(|owner| self.gives_way(owner, *place, wanted, built))
            });
            let found = found.and_then(|(_, (position, line), _)| {
                let held = self.held.iter().find(|held| held.position == position);
                Some((held?, line))
            });
            // One that somebody dated, or put a part of in a part of the account, is
            // still what this goes with. Nothing else of the file is.
            let found = found.or_else(|| {
                let changed = self.about(moved.date, WINDOW_DAYS).filter(|(_, held)| {
                    self.is_open(held, side.copy)
                        && (side.copy.is_some() || owner_of(held, wanted).is_none())
                        && !self.is_ruled_out(held, moved.from, side.copy)
                        && self.can_be_side(held, side)
                });
                changed
                    .filter_map(|(days, held)| {
                        let ((is_guess, off), line) = self.likeness(held, &moved)?;
                        (!is_guess && off < 2).then_some(((off, days), (held, line)))
                    })
                    .min_by_key(|(likeness, _)| *likeness)
                    .map(|(_, found)| found)
            });
            let Some((held, line)) = found else {
                continue;
            };
            let is_whole = is_whole(held, line);
            let (position, entry) = (held.position, held.entry.clone());
            self.take(position, line, entry.postings.len());
            self.joined.insert((row.at, side.line));
            if !is_whole {
                built[row.at].maybe.push(Maybe {
                    position,
                    legs: (side.line, line),
                    is_over: true,
                });
                continue;
            }
            sides.push(Side {
                entry,
                line: side.line,
            });
        }
        if !sides.is_empty() {
            let built = &mut built[row.at];
            take_over(built, &sides);
            say_above(&mut built.transaction.comment, &sides[1..]);
            built.join = Some(Join::Over(sides));
        }
    }

    /// Note the entry of the journal that each transfer that is about to be added
    /// can be the other side of. The most alike are paired first. One that is left
    /// over is still listed, with what it is most like.
    fn look(
        &self,
        rows: &[Row<'_>],
        typed: &HashMap<usize, HashSet<usize>>,
        built: &mut [Classified],
    ) {
        let mut sides: Vec<(usize, RowSide<'_>, bool)> = Vec::new();
        for row in rows {
            if built[row.at].classification != RowClassification::New {
                continue;
            }
            if row.is_transfer() {
                sides.push((row.at, row.own(), true));
                continue;
            }
            let open = row.sides.iter();
            let open = open.filter(|side| !self.joined.contains(&(row.at, side.line)));
            sides.extend(open.map(|side| (row.at, *side, false)));
        }
        let mut pairs: Vec<(Likeness, usize, usize, usize)> = Vec::new();
        for (at, (_, side, is_transfer)) in sides.iter().enumerate() {
            let other = side.moved.other();
            let moved = match (is_transfer, &other) {
                (true, _) => &side.moved,
                (false, Some(other)) => other,
                (false, None) => continue,
            };
            pairs.extend(
                self.about(moved.date, TRANSIT_DAYS)
                    .filter(|(days, held)| {
                        let date = &held.entry.date;
                        *days <= WINDOW_DAYS || self.is_from_other(held, &Moved { date, ..*moved })
                    })
                    .filter(|(_, held)| self.is_open(held, side.copy))
                    // What somebody typed is looked at as a whole.
                    .filter(|(_, held)| {
                        !typed.contains_key(&held.position) || held.is_transfer(moved, self.names)
                    })
                    .filter(|(_, held)| !(*is_transfer && held.ids.is_empty()))
                    .filter(|(_, held)| *is_transfer || self.can_be_side(held, side))
                    .filter_map(|(days, held)| {
                        let (likeness, line) = self.likeness(held, moved)?;
                        Some(((likeness.0, likeness.1, days), at, held.position, line))
                    }),
            );
        }
        pairs.sort_unstable();
        let mut paired: HashSet<usize> = HashSet::new();
        let mut taken: HashSet<(usize, usize)> = HashSet::new();
        let mut found: Vec<(usize, usize, usize)> = Vec::new();
        for is_left_over in [false, true] {
            for &(_, at, position, line) in &pairs {
                if !paired.contains(&at) && (is_left_over || taken.insert((position, line))) {
                    paired.insert(at);
                    found.push((at, position, line));
                }
            }
        }
        found.sort_unstable();
        for (at, position, line) in found {
            let (row, side, is_transfer) = &sides[at];
            built[*row].maybe.push(Maybe {
                position,
                legs: (side.line, line),
                is_over: !is_transfer,
            });
        }
    }

    /// Note which entries that differ from the file have no line for a transfer that
    /// the journal has as another entry. The file's lines would count that twice.
    fn keep_apart(&self, there: &HashMap<(usize, usize), InBooks>, built: &mut [Classified]) {
        for (&(at, line), in_books) in there {
            let row = &built[at];
            if row.classification == RowClassification::New {
                continue;
            }
            let wanted = &row.transaction.postings[line];
            let is_apart = self.holders(&row.id).any(|held| {
                let other = |place: &There| place.is_known && place.position != held.position;
                !held.entry.postings.iter().any(|line| is_like(line, wanted))
                    && in_books.places.iter().any(other)
            });
            built[at].is_apart |= is_apart;
        }
    }

    /// The line of `row`, a split, for its own register.
    fn own_line(&self, row: &Row<'a>, built: &[Classified]) -> Option<RowSide<'a>> {
        let side = row.sides.first()?;
        let built = &built[row.at];
        let line = built.around.as_ref()?.own_line?;
        let amount = plain_money(&built.transaction.postings[line], &self.commodity)?;
        Some(RowSide {
            moved: Moved {
                name: side.moved.from,
                account: side.moved.from_account,
                amount,
                // It is with more than one.
                from: "",
                from_account: "",
                ..side.moved
            },
            line,
            copy: None,
        })
    }

    /// The lines of `journal` that can be what each line of a new entry moves in its
    /// account, whatever they are from there. The id of one that was imported has to
    /// say so.
    fn there(
        &self,
        rows: &[Row<'_>],
        built: &[Classified],
        journal: &Journal,
        editable: &dyn Fn(&Transaction) -> bool,
    ) -> HashMap<(usize, usize), InBooks> {
        let new = rows
            .iter()
            .filter(|row| match built[row.at].classification {
                RowClassification::New => true,
                RowClassification::Conflicting { .. } => !row.is_transfer(),
                _ => false,
            });
        let mut given: HashSet<String> = HashSet::new();
        let mut id_of = |side: &RowSide<'_>| {
            let Moved {
                date,
                name,
                from,
                amount,
                ..
            } = side.moved;
            let id = side.copy.map(str::to_string).or_else(|| {
                let mut ids = transfer_ids(date, name, from, amount);
                ids.find(|id| !given.contains(id) && !self.by_id.contains_key(id.as_str()))
            })?;
            given.insert(id.clone());
            Some(id)
        };
        let mut wanted: Vec<(usize, RowSide<'_>, Option<String>)> = Vec::new();
        for row in new {
            if row.is_transfer() {
                let sides = [Some(row.own()), own_side(&row.own())];
                wanted.extend(sides.into_iter().flatten().map(|side| (row.at, side, None)));
                continue;
            }
            wanted.extend(row.sides.iter().map(|side| (row.at, *side, id_of(side))));
            let own = self.own_line(row, built);
            wanted.extend(own.map(|side| (row.at, side, None)));
        }
        if wanted.is_empty() {
            return HashMap::new();
        }
        let mut by_date: HashMap<&str, Vec<usize>> = HashMap::new();
        for (position, entry) in journal.transactions.iter().enumerate() {
            if !is_checkpoint(entry) {
                by_date.entry(&entry.date).or_default().push(position);
            }
        }
        let is_money = |account: &str| {
            self.classes.is_type(account, AccountType::Asset)
                || self.classes.is_type(account, AccountType::Liability)
        };
        let line_of = |position: usize, moved: &Moved<'_>| {
            let entry = &journal.transactions[position];
            let is_it = |line: &Posting| {
                line.ptype == PostingType::Regular
                    && self.is_there(&line.account.0, moved.account)
                    && plain_money(line, &self.commodity) == Some(moved.amount)
            };
            let line = entry.postings.iter().position(is_it)?;
            let is_transfer = |id: &str| {
                near(&entry.date, WINDOW_DAYS).any(|(_, date)| {
                    is_transfer_id(id, &date, moved.name, moved.from, moved.amount)
                })
            };
            let ids = ids_of(entry);
            let mut others = entry.postings.iter().enumerate();
            (ids.is_empty() || ids.iter().any(|id| is_transfer(id))).then(|| There {
                position,
                line,
                is_editable: editable(entry),
                is_known: !ids.is_empty(),
                is_deposit: !others.any(|(at, other)| at != line && is_money(&other.account.0)),
            })
        };
        wanted
            .into_iter()
            .map(|(row, RowSide { moved, line, .. }, id)| {
                let places = near(moved.date, WINDOW_DAYS)
                    .flat_map(|(_, date)| by_date.get(&*date).cloned().unwrap_or_default())
                    .filter_map(|position| line_of(position, &moved))
                    .collect();
                let moves = Moves::of(&moved);
                ((row, line), InBooks { places, id, moves })
            })
            .collect()
    }

    /// How much `held` is like the other side of `moved`, less is more, and the
    /// line of it that would be `moved`. `None` when nothing says that it can be.
    ///
    /// Where its id says that it is of the other account's register, its lines can
    /// be others by now: a person puts part of a transfer somewhere else. The two can
    /// be of other days, and then more of it has to be the same.
    fn likeness(&self, held: &Held<'_>, moved: &Moved<'_>) -> Option<((bool, u8), usize)> {
        let on_own_day = Moved {
            date: &held.entry.date,
            ..*moved
        };
        let is_other_day = on_own_day.date != moved.date && self.is_from_other(held, &on_own_day);
        let moved = if is_other_day { &on_own_day } else { moved };
        // One whose id says that it is this transfer is that, whatever its lines are,
        // unless it has its other side.
        let any = || {
            let mut lines = 0..held.entry.postings.len();
            let is_all_free = lines.len() > 1 && lines.all(|line| self.is_free(held, line));
            (is_all_free && held.is_transfer(moved, self.names)).then_some((4, 1))
        };
        let (off, line) = self.line_like(held, moved).or_else(any)?;
        if is_other_day {
            let is_like = off < 3 || held.is_transfer(moved, self.names);
            return is_like.then_some(((true, off), line));
        }
        if self.is_from_other(held, moved) {
            return Some(((false, off), line));
        }
        // Two that are typed as one transfer are that whichever account is first.
        let can_be = match held.ids.is_empty() {
            true => held.is_only(moved, &self.commodity),
            false => {
                // Its first line is that of its register, unless a person put that
                // somewhere else.
                let mut first = held.entry.postings.iter().take(1);
                let is_theirs = first.any(|own| {
                    is_or_is_under(&own.account.0, moved.from_account)
                        || (off == 0 && self.names.for_account(&own.account.0).is_empty())
                });
                is_theirs && !self.is_as_read(held)
            }
        };
        can_be.then_some(((true, off), line))
    }

    /// The line of `held` that is most like `moved`, and how little it is: 0 for
    /// the same amount in the same account, 1 for lines of that and what is under
    /// it that add up to it, 2 for the same amount in something else, and 3 for any
    /// line there. What a person put in an envelope is none of those.
    fn line_like(&self, held: &Held<'_>, moved: &Moved<'_>) -> Option<(u8, usize)> {
        if let Some(line) = self.free_line(held, moved) {
            return Some((0, line));
        }
        let is_own = |line: &Posting| is_or_is_under(&line.account.0, moved.from_account);
        let open: Vec<(usize, &str, Dec)> = held
            .entry
            .postings
            .iter()
            .enumerate()
            .filter(|(at, line)| self.is_free(held, *at) && !(*at == 0 && is_own(line)))
            .filter(|(_, line)| line.ptype == PostingType::Regular)
            .filter_map(|(at, line)| {
                let amount = plain_money(line, &self.commodity)?;
                (is_out(amount) == is_out(moved.amount)).then_some((at, &*line.account.0, amount))
            })
            .collect();
        let there = open.iter();
        let there = there.filter(|(_, account, _)| self.is_there(account, moved.account));
        let sum = there
            .clone()
            .try_fold(Dec::zero(), |sum, (_, _, amount)| sum.add(*amount));
        let is_all = sum.is_ok_and(|sum| sum == moved.amount);
        let line = there.map(|(at, ..)| *at).next();
        // Another account of the person's is what another transfer is to.
        let is_money = |account: &str| {
            self.classes.is_type(account, AccountType::Asset)
                || self.classes.is_type(account, AccountType::Liability)
        };
        let same = open.iter().find(|(_, account, amount)| {
            *amount == moved.amount && (held.is_transfer(moved, self.names) || !is_money(account))
        });
        let whole = line.filter(|_| is_all).map(|line| (1, line));
        whole
            .or(same.map(|(at, ..)| (2, *at)))
            .or(line.map(|line| (3, line)))
    }

    /// Whether the own id of `held` proves which of the source's records it is.
    fn is_as_read(&self, held: &Held<'_>) -> bool {
        let date = &held.entry.date;
        let mut names = self.names.accounts.keys();
        if names.any(|name| held.is_record_of(name, date)) {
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
            seconds.iter().any(|other| {
                let moved = Moved {
                    date,
                    name,
                    account: &first.account.0,
                    amount,
                    from: other,
                    from_account: &second.account.0,
                };
                held.is_transfer(&moved, self.names)
            })
        })
    }
}

/// The first and the last day of what `parsed` has in each account, by the file's name
/// for it.
fn days_of(parsed: &QbJournal) -> HashMap<&str, Days<'_>> {
    days(parsed.transactions.iter().flat_map(|txn| {
        txn.postings.iter().map(|line| {
            let date = line.date.as_deref().unwrap_or(&txn.date);
            (line.account.as_str(), date)
        })
    }))
}

/// The same of what earlier files had in each account's own register, by the journal's
/// name for it. An entry starts with the account it was read from.
fn days_in(journal: &Journal) -> HashMap<&str, Days<'_>> {
    let read = journal.transactions.iter();
    let read = read.filter(|entry| !ids_of(entry).is_empty());
    days(read.filter_map(|entry| Some((&*entry.postings.first()?.account.0, &*entry.date))))
}

/// The first and the last day of something.
type Days<'a> = (&'a str, &'a str);

fn days<'a>(all: impl Iterator<Item = (&'a str, &'a str)>) -> HashMap<&'a str, Days<'a>> {
    let mut days: HashMap<&str, Days<'_>> = HashMap::new();
    for (account, date) in all {
        let (first, last) = days.entry(account).or_insert((date, date));
        *first = date.min(first);
        *last = date.max(last);
    }
    days
}

fn is_within_days(days: Option<&Days<'_>>, date: &str) -> bool {
    days.is_some_and(|(first, last)| (*first..=*last).contains(&date))
}

/// How alike two are: whether nothing proves that the journal's is of the other
/// register, how much its lines differ, and how many days it is off.
type Likeness = (bool, u8, i64);

/// Whether something is said of the day of `line`, or of the balance after it.
fn is_said_of_day(line: &Posting) -> bool {
    line.date.is_some() || line.date2.is_some() || line.balance_assertion.is_some()
}

/// Where `txn` is from and what it moves, when it has a line for another account
/// with a register. `built` is the entry made of it.
fn around(
    parsed: &QbJournal,
    names: &Names,
    txn: &QbTransaction,
    built: &Transaction,
) -> Option<Around> {
    let origin = parsed.registers.origins.get(&txn.id)?;
    let own = names.accounts.get(&origin.register)?;
    let other = match origin.others.as_slice() {
        [(leg, name)] if origin.is_transfer && parsed.registers.in_file.contains(name) => {
            Some(*leg)
        }
        _ => None,
    };
    let others = origin.others.iter();
    let others = others.filter_map(|(_, name)| names.accounts.get(name).cloned());
    let mut lines = built.postings.iter();
    Some(Around {
        other_line: other,
        accounts: others.chain([own.clone()]).collect(),
        own_line: lines.position(|line| line.account.0 == *own),
        own: own.clone(),
        transfers: Vec::new(),
    })
}

/// Join `row`, which the person says is the other side of each entry in `said`,
/// with those.
///
/// # Errors
/// `400` when one of those can't be joined without losing something. Nothing is
/// written then.
pub(crate) fn join_as_said(
    row: &mut Classified,
    journal: &Journal,
    said: &[Maybe],
) -> Result<(), AppError> {
    let refused = |held: &Transaction, why: &str| {
        let entry = &row.transaction;
        AppError::BadRequest(format!(
            "Ledgeline can't join {} {} with the entry you have from {} {}, because {why}. Say \
             that it isn't the same, and take one of the two out afterwards.",
            readable_date(&entry.date),
            entry.description,
            readable_date(&held.date),
            held.description
        ))
    };
    let mut sides: Vec<Side> = Vec::new();
    for maybe in said {
        let entry = &journal.transactions[maybe.position];
        let (line, theirs) = maybe.legs;
        if !maybe.is_over {
            let holders = |id: &str| {
                let entries = journal.transactions.iter();
                entries.filter(|entry| ids_of(entry).contains(&id)).count()
            };
            let id = ids_of(entry).into_iter().find(|id| holders(id) == 1);
            let id = id.ok_or_else(|| refused(entry, "another entry has the same id"))?;
            row.part_of = Some(PartOf::new(id.to_string(), entry, theirs));
            row.classification = RowClassification::Unchanged;
            row.join = Some(Join::Into);
            return Ok(());
        }
        let is_whole = match (entry.postings.as_slice(), &row.around) {
            ([first, second], Some(around)) => {
                let split = &row.transaction.postings[line];
                let (own, side) = match theirs {
                    0 => (first, second),
                    _ => (second, first),
                };
                own.account.0 == around.own && is_like(side, split) && !is_said_of_day(own)
            }
            _ => false,
        };
        if !is_whole {
            return Err(refused(
                entry,
                "you have changed its lines, or given one a date or a balance check",
            ));
        }
        sides.push(Side {
            entry: entry.clone(),
            line,
        });
    }
    take_over(row, &sides);
    let mut joined = match row.join.take() {
        Some(Join::Over(joined)) => joined,
        _ => Vec::new(),
    };
    // The first of all is written over where it is, under what is above it.
    let gone = &sides[usize::from(joined.is_empty())..];
    say_above(&mut row.transaction.comment, gone);
    joined.extend(sides);
    row.join = Some(Join::Over(joined));
    Ok(())
}

/// Whether two lines move the same amount in the same account.
pub(crate) fn is_like(line: &Posting, other: &Posting) -> bool {
    line.account == other.account && is_same_amounts(&line.amounts, &other.amounts)
}

pub(crate) fn is_same_amounts(ours: &[Amount], theirs: &[Amount]) -> bool {
    let is_same = |(a, b): (&Amount, &Amount)| {
        a.quantity == b.quantity
            && a.commodity == b.commodity
            && a.cost.is_some() == b.cost.is_some()
    };
    ours.len() == theirs.len() && ours.iter().zip(theirs).all(is_same)
}

/// `comment` with `id` after what its first line says.
pub(crate) fn with_id(comment: &str, id: &str) -> String {
    let (first, below) = comment.split_once('\n').unwrap_or((comment, ""));
    let first = first.trim_end();
    let between = if first.is_empty() { "" } else { ", " };
    format!("{first}{between}{ID_TAG}: {id}\n{below}")
}

/// Give `row`, a split, what the transfers in it say: each its id and its notes,
/// and its line, given with it, the mark and the statement it is on.
pub(crate) fn take_over(row: &mut Classified, sides: &[Side]) {
    let Some(around) = row.around.clone() else {
        return;
    };
    let split = &mut row.transaction;
    let mut accounts = split.postings.iter().map(|line| &line.account.0);
    let own_line = accounts.position(|account| *account == around.own);
    let mark_of = |side: &Transaction, posting: &Posting| match posting.status {
        Status::Unmarked => side.status,
        own => own,
    };
    let mut lines: Vec<(usize, Status)> = Vec::new();
    for Side { entry, line: at } in sides {
        let at = *at;
        for posting in &entry.postings {
            // A line has one day, and another account's isn't this one's.
            let is_other = posting.account != split.postings[at].account;
            let undated = without_days(posting);
            let posting = match is_other || split.postings[at].date.is_some() {
                true => &undated,
                false => posting,
            };
            if is_other {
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
            // What a person checks there stays.
            let checked = &mut split.postings[at].balance_assertion;
            if checked.is_none() {
                checked.clone_from(&posting.balance_assertion);
            }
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
            let is_there = ids_of(split).contains(&id);
            if !is_there {
                split.comment = with_id(&split.comment, id);
            }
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
        } else if ours != Status::Unmarked && around.accounts.contains(&posting.account.0) {
            posting.status = ours;
        }
    }
}

/// Keep the lines above each of `gone`, entries that aren't written over where they
/// are, in `comment`.
pub(crate) fn say_above(comment: &mut String, gone: &[Side]) {
    let above = gone.iter().flat_map(|side| {
        let lines = side.entry.preceding_comment.lines();
        lines.map(|line| line.trim_start_matches([' ', '\t', ';', '#', '*']))
    });
    let above: Vec<&str> = above.filter(|line| !line.trim().is_empty()).collect();
    if !above.is_empty() {
        say(comment, &format!("\n{}\n", above.join("\n")));
    }
}

/// `posting` on its entry's day.
fn without_days(posting: &Posting) -> Posting {
    let days = ["date", "date2"].into_iter();
    Posting {
        comment: days.fold(posting.comment.clone(), |text, tag| {
            retagged(&text, tag, None)
        }),
        date: None,
        date2: None,
        ..posting.clone()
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
