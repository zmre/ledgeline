//! A parsed QIF file ([`crate::qif`]) turned into the multi-posting
//! [`QbJournal`] shape the QuickBooks import pipeline already writes.
//! Everything downstream — alias mapping, `id:` dedupe,
//! `--update-changed`, review, the date-ambiguity warning — is that pipeline's,
//! unchanged.
//!
//! # Source names: what the mapping screen shows
//!
//! Every posting carries a *source* account name, which the user maps to a
//! journal account with a plain `alias` line:
//!
//! - **A register's own account**: the QIF account name, as written
//!   (`Checking`, `Visa`). A single-account file with no `!Account` record
//!   uses the account its `Opening Balance` record names (`L[Checking]`), or
//!   else the file name without its extension.
//! - **A transfer** `L[Savings]`: the target account's name, `Savings`, so one
//!   alias maps both the register and every transfer into it.
//! - **A category** `LFood:Groceries`: the category path as written. A
//!   mapping on `Food` covers `Food:Groceries` by hledger's own alias prefix
//!   rule. A category spelled exactly like an account, whether the file holds
//!   it or a transfer only names it, is written `Name (category)` so the two
//!   can be mapped apart.
//! - **No category**: `Uncategorized`.
//! - **A record that names its own account** (`L[Checking]` in Checking) sets
//!   the balance rather than moving money. The account's first record, or one
//!   whose payee is `Opening Balance`, says what it began with:
//!   [`OPENING_BALANCES`]. A later one is a correction: [`ADJUSTMENTS`].
//! - **Investments**: see [`investment`]. Holdings are
//!   `Account:Security`; income is `Investment Income:…`.
//!
//! A `/` inside the brackets of `L[Joint A/B]` belongs to the name. A class
//! (`LFood/Household`) becomes the posting's `class:` tag. Quicken
//! writes its tags in the same place, several of them as `A:B`: see
//! [`Names::classes`]. A split record's own class: see [`keep_own_class`].
//!
//! # What each name is
//!
//! [`QbJournal::sources`] says what each of those names is, for the mapping
//! step to suggest an account and to know which suggestions to ask about. It
//! goes by what the file says and how the entries behave, never by what a name
//! seems to mean: names are in any language, and people reuse them. See
//! [`sources`].
//!
//! # Status
//!
//! `C*` and `Cc` (cleared) and `CX`/`CR` (reconciled) are all written as
//! hledger's cleared `*`: hledger has no separate reconciled state. The
//! difference is kept in [`QbPosting::reconciled`]. `C!` is pending `!`.
//! Anything else is unmarked.
//!
//! # Mirrored transfers
//!
//! A transfer between two accounts that are both in the file appears twice,
//! once in each register (Banktivity always writes both). One copy is dropped:
//! a plain transfer record in register `B` naming `[A]` is dropped when another
//! record on the same date, in register `A`, posts the same amount to `B` —
//! the other side of a plain transfer (the earlier of the two is kept) or a
//! split line `S[B]` (the split record is kept, since it says more). A split of
//! one line is a transfer too: it stays for a plain one, and goes for a split
//! that says more. Each posting is matched once, so two identical transfers on
//! one day stay two.
//!
//! The two registers can have different dates for one transfer: the day it was sent
//! and the day it came. So what is left over is paired again, up to [`TRANSIT_DAYS`]
//! apart: as many as can be, and of all the ways to do that the one with the fewest
//! days ([`halves`]). Two of one day are never parted for that. The entry has the date of the copy that
//! stays, and its line for the other account has the other's
//! ([`QbPosting::date`]), so each account has what its register has, on the day it
//! has it. That is so even when the two weren't one transfer.
//!
//! Names are compared as written, and then without regard to case and spaces
//! ([`Names::account`]).
//!
//! Each copy knows things the other doesn't: whether *its* account's statement
//! has the money, and its own note and number. Those move to the kept copy's
//! line for that account before the copy is dropped ([`Built::absorb`]).
//!
//! # Records left out
//!
//! A record that can't be read is a line in [`QbJournal::problems`], and the
//! rest are imported. Leaving one side of a transfer out leaves the other.
//!
//! # Ids
//!
//! QIF has no transaction ids, so each one is made from what identifies it:
//! `qif-` and 16 hex digits of an FNV-1a hash over the date, the register
//! account, the amount, the payee, and the record's occurrence index among
//! identical keys in its register. A plain transfer hashes the two account
//! names in sorted order with the amount signed for the first and no payee,
//! so its two mirrored copies get the same id — which lets a re-import of
//! either side, even from separate files, dedupe against the other.
//!
//! An id never changes between versions. So a transfer to an account with a `/`
//! in its name, which earlier versions took for a category, is hashed as they
//! hashed it, and its two copies get an id each ([`key`]).
//!
//! Editing a transaction's date, amount or payee in the source app gives it a
//! new id, so a re-import writes it again rather than updating it.

use crate::decimal::{Dec, DecError};
use crate::edit::render_dec;
use crate::grouped_csv::day_number;
use crate::import::audit;
use crate::import::register_sums::digits;
use crate::qb_import::{is_no_category, name_suggests_other};
use crate::qb_journal::{
    CheckReason, ImportProblem, ImportSource, ImportStatus, Mark, Origin, ProblemReason, QbJournal,
    QbPosting, QbTransaction, RecordFix, RecordPlace, Registers, SourceAccount, SourceAccountKind,
    SourceRole, StatedBalance, Units, UnplacedMark, mark_lines,
};
use crate::qif::{self, QifError, QifFile, QifRecord, RegisterKind, bracketed, category_and_class};
use halves::Half;
use signs::given_back;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};

pub mod halves;
mod signs;

/// The source name for a record or split with no category.
pub use crate::qb_import::UNCATEGORIZED;

/// The source name an opening-balance record's other side is written to.
pub const OPENING_BALANCES: &str = "Equity:Opening Balances";

/// The source name a correction's other side is written to: a record whose
/// transfer names its own account, after the account's first.
pub const ADJUSTMENTS: &str = "Equity:Balance Adjustments";

/// The source name a share trade's commission is written to.
pub const COMMISSIONS: &str = "Investment Expenses:Commissions";

/// The source names income and expenses with no category of their own go to
/// in an investment register: `Investment Income:Dividends`.
const INVESTMENT_INCOME: &str = "Investment Income";
const INVESTMENT_EXPENSES: &str = "Investment Expenses";

/// A category whose entries mostly have an equal and opposite one in another
/// account, this close in time, is money moving between accounts.
const MIRROR_DAYS: i64 = 5;
/// How far apart the two halves of one transfer can be. A bank takes a week at
/// most, with a holiday in it, and a check has to be posted and paid in.
pub const TRANSIT_DAYS: i64 = 14;
/// "Mostly", in percent.
const MIRROR_PERCENT: usize = 80;
/// One entry with a match is a coincidence.
const MIRROR_MIN_ENTRIES: usize = 2;

/// The source name a split's unexplained remainder is written to.
const SPLIT_REMAINDER: &str = UNCATEGORIZED;

/// The register account name for a single-account file, from its file name.
#[must_use]
pub fn fallback_account(file_name: &str) -> String {
    let stem = file_name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(file_name)
        .rsplit_once('.')
        .map_or(file_name, |(stem, _)| stem)
        .trim();
    if stem.is_empty() {
        "QIF account".to_string()
    } else {
        stem.to_string()
    }
}

/// Parse `bytes` and import them. `name` is the upload's file name; it only
/// names the register of a single-account file.
///
/// # Errors
///
/// Any [`QifError`].
pub fn parse_and_import(name: &str, bytes: &[u8]) -> Result<QbJournal, QifError> {
    parse_and_import_with(name, bytes, &[])
}

/// [`parse_and_import`], with `fixes` for the records that can't be read.
///
/// The file's own lines are counted too, for [`crate::import::audit`] to
/// compare with what came of them.
///
/// # Errors
///
/// Any [`QifError`].
pub fn parse_and_import_with(
    name: &str,
    bytes: &[u8],
    fixes: &[RecordFix],
) -> Result<QbJournal, QifError> {
    let mut parsed = import(&qif::parse_with(bytes, fixes)?, &fallback_account(name))?;
    let mut raw = audit::count_qif(bytes);
    raw.correct(fixes);
    parsed.raw = Some(raw);
    Ok(parsed)
}

/// Import a parsed file. `fallback` names the register account of a file
/// that has no `!Account` record.
///
/// # Errors
///
/// [`QifError::NoTransactions`] when there is no record, good or bad, or
/// [`QifError::InconsistentDates`]. A record that can't be read is in
/// [`QbJournal::problems`] instead.
pub fn import(file: &QifFile, fallback: &str) -> Result<QbJournal, QifError> {
    let registers: Vec<&str> = file
        .registers
        .iter()
        .map(|register| {
            let named = register.account.as_ref().map(|account| &account.name);
            named
                .or(register.opens.as_ref())
                .map_or(fallback, |name| name)
        })
        .collect();
    // Earlier versions didn't see the name in `L[Joint A/B]`, and called the
    // register after the file.
    let renamed: HashSet<&str> = file
        .registers
        .iter()
        .filter(|register| register.account.is_none())
        .filter_map(|register| register.opens.as_deref())
        .filter(|name| name.contains('/'))
        .collect();
    let records: Vec<(&str, RegisterKind, &QifRecord)> = file
        .registers
        .iter()
        .zip(&registers)
        .flat_map(|(register, account)| {
            let records = register.records.iter();
            records.map(|record| (*account, register.kind, record))
        })
        .collect();
    let mut problems: Vec<ImportProblem> = file
        .problems
        .iter()
        .map(|problem| ImportProblem {
            account: problem.account.clone().or_else(|| non_empty(fallback)),
            ..problem.clone()
        })
        .collect();
    if records.is_empty() && problems.is_empty() {
        return Err(QifError::NoTransactions);
    }

    let raw_dates: Vec<(&str, usize)> = records
        .iter()
        .map(|(.., record)| (record.date.as_deref().unwrap_or_default(), record.line))
        .collect();
    let dates = qif::resolve_dates(&raw_dates)?;
    let openings = openings(&records, &dates.iso);
    let names = Names::new(file, &registers);
    let given_back = given_back(&records, &dates.iso, &names);

    let mut built: Vec<Built> = Vec::with_capacity(records.len());
    for (at, ((account, kind, record), date)) in records.iter().zip(dates.iso).enumerate() {
        let read = match date {
            Some(date) => {
                let is = Said {
                    opening: openings.contains(&at),
                    given_back: given_back.contains(&at),
                };
                build(&names, account, *kind, record, date, is)
                    .map_err(|_| ProblemReason::AmountOverflow)
            }
            None => Err(ProblemReason::DateOrder {
                value: record.date.clone().unwrap_or_default(),
                format: dates.guess.format.clone(),
            }),
        };
        match read {
            Ok(row) => built.push(row),
            Err(reason) => problems.push(file.problem(account, record, reason)),
        }
    }
    problems.sort_by_key(|problem| problem.line);

    for row in &mut built {
        if renamed.contains(row.register.as_str()) {
            row.under_file_name(fallback);
        }
    }

    let ids = ids(&built);
    let copies = mirrored(&built, &ids, &names);
    let mut sources = sources(file, &names, &registers, &built, &copies);
    for account in &file.accounts {
        let date = account.balance_date.as_deref();
        let date = date.and_then(|raw| qif::date_in(raw, dates.order));
        if let (Some(source), Some(date), Some(amount)) =
            (sources.get_mut(&account.name), date, account.balance)
        {
            source.stated = Some(StatedBalance { date, amount });
        }
    }
    let records: Vec<(usize, String, Dec)> = built.iter().map(Built::record).collect();
    let origins = origins(&built, &ids, &copies, &names);
    let in_file = built.iter().map(|row| row.register.clone()).collect();
    let earlier_ids = earlier_ids(&built, &copies);
    // Such a record is never the one dropped as a transfer's second copy: that
    // one has a line for its own account.
    let unplaced_marks = built
        .iter()
        .filter(|row| row.mark.reconciled && row.own.is_empty())
        .map(|row| UnplacedMark {
            line: row.line,
            account: row.register.clone(),
            date: row.date.clone(),
        })
        .collect();
    let mut parsed = QbJournal::new(
        unique_ids(merge(built, ids, &copies, &names)),
        dates.guess,
        ImportSource::Qif,
    );
    parsed.places = places(records, &copies, &parsed.transactions);
    let origins = parsed.transactions.iter().zip(origins);
    parsed.registers = Registers {
        in_file,
        origins: origins
            .filter_map(|(txn, origin)| Some((txn.id.clone(), origin?)))
            .collect(),
    };
    parsed.unplaced_marks = unplaced_marks;
    parsed.earlier_names = earlier_names(&names, &parsed.transactions);
    parsed.earlier_ids = earlier_ids
        .into_iter()
        .map(|alike| {
            let now = |(at, id): (usize, String)| (parsed.transactions[at].id.clone(), id);
            alike.into_iter().map(now).collect()
        })
        .collect();
    parsed.problems = problems;
    parsed.ignored.clone_from(&file.ignored);
    parsed.sources = sources;
    crate::qb_import::classify_remaining_by_sign(&mut parsed);
    describe_categories(file, &names, &mut parsed.sources);
    Ok(parsed)
}

/// Where each of `built` that stays is from, in order, when it has a line for
/// another account. `ids` are those of all of them.
fn origins(
    built: &[Built],
    ids: &[String],
    copies: &[Copied],
    names: &Names,
) -> Vec<Option<Origin>> {
    let dropped: HashSet<usize> = copies.iter().map(|copy| copy.dropped).collect();
    let mut copied: HashMap<usize, Vec<(usize, String)>> = HashMap::new();
    for copy in copies {
        let of = copied.entry(copy.kept).or_default();
        of.push((copy.leg, ids[copy.dropped].clone()));
    }
    built
        .iter()
        .enumerate()
        .filter(|(at, _)| !dropped.contains(at))
        .map(|(at, row)| {
            let others: Vec<(usize, String)> = row
                .postings
                .iter()
                .enumerate()
                .filter(|(_, p)| p.account != row.register && names.is_account(&p.account))
                .map(|(leg, p)| (leg, p.account.clone()))
                .collect();
            (!others.is_empty()).then(|| Origin {
                register: row.register.clone(),
                is_transfer: row.transfer_to.is_some(),
                own: row.own.clone(),
                others,
                copies: copied.remove(&at).unwrap_or_default(),
            })
        })
        .collect()
}

/// Where each of `records` went: its line, its account and what it moves there.
/// `transactions` are the records that were kept, in the same order.
fn places(
    records: Vec<(usize, String, Dec)>,
    copies: &[Copied],
    transactions: &[QbTransaction],
) -> Vec<RecordPlace> {
    let kept_for: HashMap<usize, usize> = copies.iter().map(|c| (c.dropped, c.kept)).collect();
    let mut transactions = transactions.iter();
    let ids: HashMap<usize, &String> = (0..records.len())
        .filter(|at| !kept_for.contains_key(at))
        .zip(transactions.by_ref().map(|txn| &txn.id))
        .collect();
    let place = |(at, (line, account, amount))| {
        let kept = kept_for.get(&at);
        let id = ids.get(kept.unwrap_or(&at))?;
        Some(RecordPlace {
            line,
            id: (*id).clone(),
            copy: kept.is_some(),
            account,
            amount,
        })
    };
    records.into_iter().enumerate().filter_map(place).collect()
}

/// Which records say what their account began with, by index, if they name
/// their own account: the account's earliest, or one whose payee says so.
fn openings(
    records: &[(&str, RegisterKind, &QifRecord)],
    dates: &[Option<String>],
) -> HashSet<usize> {
    let mut earliest: HashMap<&str, (&str, usize)> = HashMap::new();
    for (at, ((account, ..), date)) in records.iter().zip(dates).enumerate() {
        let Some(date) = date.as_deref() else {
            continue;
        };
        let first = earliest.entry(account).or_insert((date, at));
        if date < first.0 {
            *first = (date, at);
        }
    }
    let named = records.iter().enumerate().filter(|(_, (.., record))| {
        let payee = record.payee.as_deref().unwrap_or_default();
        payee.trim().eq_ignore_ascii_case(qif::OPENING_BALANCE)
    });
    earliest
        .values()
        .map(|(_, at)| *at)
        .chain(named.map(|(at, _)| at))
        .collect()
}

/// Drop each second copy of a transfer, once the copy that stays has what only
/// the other knew, and give what is left its ids.
fn merge(
    built: Vec<Built>,
    ids: Vec<String>,
    copies: &[Copied],
    names: &Names,
) -> Vec<QbTransaction> {
    let mut rows: Vec<Option<Built>> = built.into_iter().map(Some).collect();
    for copy in copies {
        let dropped = rows[copy.dropped].take();
        if let (Some(dropped), Some(kept)) = (dropped, rows[copy.kept].as_mut()) {
            kept.absorb(copy.leg, &dropped);
        }
    }
    rows.into_iter()
        .zip(ids)
        .filter_map(|(row, id)| {
            let mut row = row?;
            row.mark_lines(names);
            Some(row.into_transaction(id))
        })
        .collect()
}

/// What each source name is. The first of these that fits decides:
///
/// 1. An account in the file is what the file says it is.
/// 2. A name this module made up is what it was made up for.
/// 3. `[Name]` with no such account in the file: an account closed long ago or
///    left out of the export. Whether it is an asset is anyone's guess.
/// 4. No category, however the file spells it ([`is_no_category`]).
/// 5. A category most of whose entries have an equal and opposite one in
///    another account within days is money moving between accounts
///    ([`moves_between_accounts`]).
/// 6. The file's own income or expense flag.
/// 7. The sign of its total.
///
/// The last of these, and rule 4, are
/// [`crate::qb_import::classify_remaining_by_sign`]'s, which every importer
/// shares. Whatever is less than certain carries a [`CheckReason`]. Only names
/// a transaction posts to are listed.
fn sources(
    file: &QifFile,
    names: &Names,
    registers: &[&str],
    built: &[Built],
    copies: &[Copied],
) -> BTreeMap<String, SourceAccount> {
    let mut sources: BTreeMap<String, SourceAccount> = BTreeMap::new();
    let derived = [
        (OPENING_BALANCES, SourceAccountKind::OpeningBalance),
        (ADJUSTMENTS, SourceAccountKind::Adjustment),
        (COMMISSIONS, SourceAccountKind::Expense),
        (INVESTMENT_EXPENSES, SourceAccountKind::Expense),
    ];
    for (name, kind) in derived {
        let source = SourceAccount::new(SourceRole::Derived, kind, None);
        sources.insert(name.to_string(), source);
    }
    for name in &names.linked {
        let source = SourceAccount::new(
            SourceRole::TransferTarget,
            SourceAccountKind::Tracked,
            Some(CheckReason::NotInFile),
        );
        sources.insert(name.clone(), source);
    }
    for account in &file.accounts {
        let kind = account.kind.as_deref().and_then(kind_of_type_line);
        let source = SourceAccount {
            description: account.description.clone(),
            ..SourceAccount::new(
                SourceRole::Account,
                kind.unwrap_or(SourceAccountKind::Tracked),
                kind.is_none().then_some(CheckReason::TypeUnknown),
            )
        };
        sources.insert(account.name.clone(), source);
    }
    for (register, name) in file.registers.iter().zip(registers) {
        let source = SourceAccount {
            description: sources.get(*name).and_then(|s| s.description.clone()),
            ..SourceAccount::new(SourceRole::Account, register_kind(register.kind), None)
        };
        sources.insert((*name).to_string(), source);
    }

    let mut posted: BTreeSet<&str> = BTreeSet::new();
    for row in built {
        for (leg, posting) in row.postings.iter().enumerate() {
            let known = !posted.insert(&posting.account);
            if known || sources.contains_key(&posting.account) {
                continue;
            }
            let kind = if row.own.contains(&leg) {
                SourceAccountKind::Investment
            } else if posting.account.starts_with(INVESTMENT_INCOME) {
                SourceAccountKind::Income
            } else {
                continue;
            };
            let source = SourceAccount::new(SourceRole::Derived, kind, None);
            sources.insert(posting.account.clone(), source);
        }
    }

    let is_category = |name: &str| !sources.contains_key(name) && !is_no_category(name);
    let categories: Vec<&str> = posted
        .iter()
        .copied()
        .filter(|name| is_category(name))
        .collect();
    let moving = moves_between_accounts(built, copies, &categories);
    let flagged: HashMap<String, SourceAccountKind> = file
        .categories
        .iter()
        .filter_map(|category| {
            let kind = match (category.income, category.expense) {
                (true, _) => SourceAccountKind::Income,
                (false, true) => SourceAccountKind::Expense,
                (false, false) => return None,
            };
            Some((names.category(&category.name), kind))
        })
        .collect();
    for name in categories {
        let (kind, check) = if moving.contains(name) {
            (
                SourceAccountKind::Transfers,
                Some(CheckReason::LooksLikeTransfers),
            )
        } else if let Some(kind) = flagged.get(name) {
            let check = name_suggests_other(name).then_some(CheckReason::NameSuggestsOther);
            (*kind, check)
        } else {
            continue;
        };
        let source = SourceAccount::new(SourceRole::Category, kind, check);
        sources.insert(name.to_string(), source);
    }
    sources.retain(|name, _| posted.contains(name.as_str()));
    sources
}

/// Give each category what the category list says about it.
fn describe_categories(
    file: &QifFile,
    names: &Names,
    sources: &mut BTreeMap<String, SourceAccount>,
) {
    for category in &file.categories {
        if let Some(source) = sources.get_mut(&names.category(&category.name)) {
            source.description.clone_from(&category.description);
            source.tax_related = category.tax_related;
            source.tax_schedule.clone_from(&category.tax_schedule);
        }
    }
}

/// The names in `transactions` that earlier versions gave another name:
/// corrections were opening balances, and a category spelled like an account
/// only transfers name was taken for that account.
fn earlier_names(names: &Names, transactions: &[QbTransaction]) -> BTreeMap<String, String> {
    let mut earlier: BTreeMap<String, String> = names
        .linked
        .iter()
        .map(|name| (names.category(name), name.clone()))
        .collect();
    earlier.insert(ADJUSTMENTS.to_string(), OPENING_BALANCES.to_string());
    let posted: HashSet<&str> = transactions
        .iter()
        .flat_map(|txn| &txn.postings)
        .map(|posting| posting.account.as_str())
        .collect();
    earlier.retain(|name, _| posted.contains(name.as_str()));
    earlier
}

/// Which of `categories` are money moving between accounts: at least
/// [`MIRROR_PERCENT`] of its entries have one for the same amount the other
/// way, in another account, within [`MIRROR_DAYS`]. Quicken users without
/// `[Account]` transfers write a move this way, once in each account.
///
/// Two copies of a named transfer explain each other, so they are left out:
/// a bill that happens to equal one is still a bill.
fn moves_between_accounts<'a>(
    built: &[Built],
    copies: &[Copied],
    categories: &[&'a str],
) -> HashSet<&'a str> {
    if categories.is_empty() {
        return HashSet::new();
    }
    let explained: HashSet<usize> = copies
        .iter()
        .flat_map(|copy| {
            [
                Some(copy.dropped),
                built[copy.kept].transfer_to.as_ref().map(|_| copy.kept),
            ]
        })
        .flatten()
        .collect();
    let key = |amount: Dec| {
        let amount = amount.normalized();
        (amount.mantissa, amount.places)
    };
    let days: Vec<i64> = built
        .iter()
        .map(|row| day_number(&row.date).unwrap_or(i64::MIN))
        .collect();
    let mut by_amount: HashMap<(i128, u32), Entries<'_>> = HashMap::new();
    for (at, row) in built.iter().enumerate() {
        let own = row.postings.iter().find(|p| p.account == row.register);
        if let Some(posting) = own.filter(|_| !explained.contains(&at)) {
            let entries = by_amount.entry(key(posting.amount)).or_default();
            entries.0.push((days[at], &row.register, 0));
        }
    }
    by_amount.values_mut().for_each(Entries::index);

    let mut tally: HashMap<&str, (usize, usize)> =
        categories.iter().map(|name| (*name, (0, 0))).collect();
    for (row, day) in built.iter().zip(&days) {
        for posting in row.postings.iter().filter(|p| !p.amount.is_zero()) {
            let Some((entries, matched)) = tally.get_mut(posting.account.as_str()) else {
                continue;
            };
            *entries += 1;
            // The category line is already the register's amount turned round.
            let opposite = by_amount.get(&key(posting.amount));
            *matched += usize::from(opposite.is_some_and(|e| e.near(*day, &row.register)));
        }
    }
    categories
        .iter()
        .copied()
        .filter(|name| {
            let (entries, matched) = tally[name];
            entries >= MIRROR_MIN_ENTRIES && matched * 100 >= entries * MIRROR_PERCENT
        })
        .collect()
}

/// The entries of one amount: each one's day, its register, and the index of
/// the next entry in another register.
#[derive(Default)]
struct Entries<'a>(Vec<(i64, &'a str, usize)>);

impl Entries<'_> {
    fn index(&mut self) {
        self.0.sort_unstable();
        let mut next = self.0.len();
        for at in (0..self.0.len()).rev() {
            if self
                .0
                .get(at + 1)
                .is_some_and(|after| after.1 != self.0[at].1)
            {
                next = at + 1;
            }
            self.0[at].2 = next;
        }
    }

    /// Is there one within [`MIRROR_DAYS`] of `day` outside `register`?
    fn near(&self, day: i64, register: &str) -> bool {
        let from = self.0.partition_point(|entry| entry.0 < day - MIRROR_DAYS);
        let other = match self.0.get(from) {
            Some((_, first, next)) if *first == register => self.0.get(*next),
            found => found,
        };
        other.is_some_and(|entry| entry.0 <= day + MIRROR_DAYS)
    }
}

fn register_kind(kind: RegisterKind) -> SourceAccountKind {
    match kind {
        RegisterKind::Bank => SourceAccountKind::Bank,
        RegisterKind::Cash => SourceAccountKind::Cash,
        RegisterKind::CreditCard => SourceAccountKind::CreditCard,
        RegisterKind::OtherAsset => SourceAccountKind::OtherAsset,
        RegisterKind::OtherLiability => SourceAccountKind::OtherLiability,
        RegisterKind::Investment => SourceAccountKind::Investment,
    }
}

/// An `!Account` record's `T` line (`Bank`, `CCard`, `Oth A`, `Invst` …).
fn kind_of_type_line(text: &str) -> Option<SourceAccountKind> {
    let key: String = text
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .to_lowercase();
    Some(match key.as_str() {
        "bank" => SourceAccountKind::Bank,
        "cash" => SourceAccountKind::Cash,
        "ccard" => SourceAccountKind::CreditCard,
        "otha" => SourceAccountKind::OtherAsset,
        "othl" => SourceAccountKind::OtherLiability,
        "invst" | "port" | "401(k)" | "401k" | "mutual" => SourceAccountKind::Investment,
        _ => return None,
    })
}

// ---------------------------------------------------------------------------
// Source names
// ---------------------------------------------------------------------------

/// The names a file uses, and what tells two that are spelled alike apart.
struct Names {
    /// Every account the file holds.
    accounts: HashSet<String>,
    /// Every account only a transfer names.
    linked: BTreeSet<String>,
    /// Every security's ticker, by the name `Y` uses.
    symbols: HashMap<String, String>,
    /// The class list and the tag list.
    classes: HashSet<String>,
    tags: HashSet<String>,
}

/// Where a `L`/`S` value points.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Target {
    Category(String),
    Transfer(String),
    /// The account the record is in: what it began with.
    Opening,
    /// The account the record is in, later on: a correction.
    Adjustment,
    Uncategorized,
}

/// Whether two names differ in no more than case and spaces.
#[must_use]
pub fn is_spelt_alike(one: &str, other: &str) -> bool {
    let plain = |name: &str| {
        let words: Vec<&str> = name.split_whitespace().collect();
        words.join(" ").to_lowercase()
    };
    one == other || plain(one) == plain(other)
}

/// The only one of `accounts` whose name is `name` but for case and spaces.
fn alike<'a>(accounts: &'a HashSet<String>, name: &str) -> Option<&'a str> {
    let mut found = accounts
        .iter()
        .filter(|account| is_spelt_alike(account, name));
    let only = found.next().filter(|_| found.next().is_none())?;
    Some(only.as_str())
}

/// The category earlier versions read in `raw`, when it names an account with
/// a `/` in its name: `[Joint A/B]` was `[Joint A`.
fn misread(raw: &str) -> Option<&str> {
    let name = bracketed(category_and_class(raw).0)?;
    name.contains('/')
        .then(|| raw.split_once('/'))?
        .map(|(cut, _)| cut.trim())
}

impl Names {
    fn new(file: &QifFile, registers: &[&str]) -> Self {
        let accounts: HashSet<String> = file
            .accounts
            .iter()
            .map(|account| account.name.clone())
            .chain(
                file.registers
                    .iter()
                    .zip(registers)
                    .filter(|(register, _)| !register.records.is_empty())
                    .map(|(_, name)| (*name).to_string()),
            )
            .collect();
        let linked = file
            .registers
            .iter()
            .flat_map(|register| &register.records)
            .flat_map(|record| {
                let splits = record.splits.iter().map(|split| &split.category);
                [&record.category, &record.purpose]
                    .into_iter()
                    .chain(splits)
            })
            .filter_map(|raw| bracketed(category_and_class(raw.as_deref()?).0))
            .filter(|name| !name.is_empty() && !accounts.contains(*name))
            .filter(|name| alike(&accounts, name).is_none())
            .map(str::to_string)
            .collect();
        Self {
            accounts,
            linked,
            symbols: file
                .securities
                .iter()
                .filter_map(|security| {
                    let symbol = security.symbol.as_deref()?.trim();
                    (!symbol.is_empty()).then(|| (security.name.clone(), symbol.to_string()))
                })
                .collect(),
            classes: file.classes.iter().map(|c| c.name.clone()).collect(),
            tags: file.tags.iter().map(|t| t.name.clone()).collect(),
        }
    }

    /// The hledger commodity a security is written as: its ticker from the
    /// file's `!Type:Security` list, else the name `Y` gives it (written
    /// quoted when it holds spaces or digits). A `"` can't be quoted, so it
    /// is dropped, and a `;` starts a comment even in quotes.
    fn commodity(&self, security: &str) -> String {
        let security = security.trim();
        let symbol = self.symbols.get(security).map_or(security, String::as_str);
        crate::journal_text::single_line(symbol).replace('"', "")
    }

    /// Is this source name an account's, rather than a category's?
    fn is_account(&self, name: &str) -> bool {
        self.accounts.contains(name) || self.linked.contains(name)
    }

    /// The account that a transfer calls `name`: the one with that name, or else the
    /// only one whose name differs in no more than case and spaces.
    fn account<'a>(&'a self, name: &'a str) -> &'a str {
        if self.accounts.contains(name) {
            return name;
        }
        alike(&self.accounts, name).unwrap_or(name)
    }

    /// `raw` (`Food:Groceries/Class`, `[Savings]`, empty) from the point of
    /// view of `register`, plus its classes. `opening`: a record naming its
    /// own account says what it began with.
    fn target(&self, raw: Option<&str>, register: &str, opening: bool) -> (Target, Vec<String>) {
        let (category, class) = category_and_class(raw.unwrap_or(""));
        let target = match bracketed(category).map(|name| self.account(name)) {
            Some("") => Target::Uncategorized,
            Some(account) if account == register && opening => Target::Opening,
            Some(account) if account == register => Target::Adjustment,
            Some(account) => Target::Transfer(account.to_string()),
            None if category.is_empty() => Target::Uncategorized,
            None => Target::Category(category.to_string()),
        };
        (target, self.classes(class))
    }

    /// What stands after the `/`, as classes. `A:B` is a class and its
    /// subclass, unless the file's tag list has both `A` and `B` and no list
    /// has `A:B`: then it is two tags.
    fn classes(&self, class: &str) -> Vec<String> {
        if class.is_empty() {
            return Vec::new();
        }
        let parts: Vec<&str> = class.split(':').map(str::trim).collect();
        let several = parts.len() > 1
            && parts.iter().all(|part| self.tags.contains(*part))
            && !self.tags.contains(class)
            && !self.classes.contains(class);
        let parts = if several { parts } else { vec![class] };
        parts.into_iter().map(str::to_string).collect()
    }

    /// The source name of the category `name`.
    fn category(&self, name: &str) -> String {
        if self.is_account(name) {
            format!("{name}{}", crate::qb_import::CATEGORY_SUFFIX)
        } else {
            name.to_string()
        }
    }

    /// The source name a target is written as.
    fn source(&self, target: &Target) -> String {
        match target {
            Target::Category(name) => self.category(name),
            Target::Transfer(name) => name.clone(),
            Target::Opening => OPENING_BALANCES.to_string(),
            Target::Adjustment => ADJUSTMENTS.to_string(),
            Target::Uncategorized => UNCATEGORIZED.to_string(),
        }
    }
}

fn non_empty(value: &str) -> Option<String> {
    (!value.is_empty()).then(|| value.to_string())
}

// ---------------------------------------------------------------------------
// One record → one transaction
// ---------------------------------------------------------------------------

/// What a `C` line says.
fn mark_of(mark: Option<char>) -> Mark {
    Mark {
        status: match mark {
            Some('*' | 'c' | 'C' | 'x' | 'X' | 'r' | 'R') => ImportStatus::Cleared,
            Some('!') => ImportStatus::Pending,
            _ => ImportStatus::Unmarked,
        },
        reconciled: mark.is_some_and(qif::is_reconciled),
    }
}

/// One record, built but not yet given an id.
#[derive(Debug, Clone)]
struct Built {
    /// The record's first line in the file.
    line: usize,
    register: String,
    /// What an earlier version called the register, when that is in its ids.
    earlier_register: Option<String>,
    /// The amount an earlier version read, when that is in its ids.
    known_by: Option<Dec>,
    /// The amount an earlier version read of a transfer, whose id has the right one: it
    /// is that of the other half as well.
    was: Option<Dec>,
    date: String,
    payee: Option<String>,
    number: Option<String>,
    kind: String,
    /// The register's own mark.
    mark: Mark,
    /// The record says what its account began with, if it names its account.
    opening: bool,
    postings: Vec<QbPosting>,
    /// The other account of a plain two-account transfer.
    transfer_to: Option<String>,
    /// That as the record has it, when it is spelled another way.
    transfer_as: Option<String>,
    /// The postings to the register's own account (or, in an investment
    /// account, to what it holds), which are the ones `mark` is about.
    own: Vec<usize>,
    /// The postings whose other copy was dropped, with that copy's mark.
    copied: Vec<(usize, Mark)>,
}

impl Built {
    /// With its postings. `holding` is the security an investment record is
    /// about, as an account.
    fn with(
        self,
        kind: String,
        postings: Vec<QbPosting>,
        transfer_to: Option<String>,
        holding: Option<&str>,
    ) -> Self {
        let own = postings
            .iter()
            .enumerate()
            .filter(|(_, p)| p.account == self.register || Some(p.account.as_str()) == holding)
            .map(|(leg, _)| leg)
            .collect();
        Self {
            kind,
            postings,
            transfer_to,
            own,
            ..self
        }
    }

    /// Note that earlier versions took the register's name, `Joint A/B`, from
    /// the file's: `joint`.
    fn under_file_name(&mut self, file_name: &str) {
        for posting in &mut self.postings {
            let under = posting.account.strip_prefix(&self.register);
            if let Some(rest) = under.filter(|rest| rest.is_empty() || rest.starts_with(':')) {
                posting.misread_as = Some(format!("{file_name}{rest}"));
            }
        }
        self.earlier_register = Some(file_name.to_string());
    }

    /// Take over what only `copy`, the other record of the same transfer,
    /// knows: its mark, its notes, its number and its classes. They go on the posting for
    /// `copy`'s own account, at `leg`.
    fn absorb(&mut self, leg: usize, copy: &Built) {
        self.copied.push((leg, copy.mark));
        if copy.date != self.date {
            self.postings[leg].date = Some(copy.date.clone());
        }
        let theirs = copy.postings.iter().flat_map(QbPosting::notes);
        let theirs = theirs.map(str::to_string);
        let number = copy
            .number
            .as_ref()
            .filter(|number| self.number.as_ref() != Some(number))
            .map(|number| format!("No. {number}"));
        for note in theirs.chain(number) {
            let known = [0, leg]
                .into_iter()
                .any(|at| self.postings[at].notes().any(|known| known == note));
            if !known {
                self.postings[leg].more_notes.push(note);
            }
        }
        for class in copy.postings.iter().flat_map(QbPosting::classes) {
            if !self
                .postings
                .iter()
                .any(|p| p.classes().any(|c| c == class))
            {
                self.postings[leg].add_class(class);
            }
        }
    }

    /// Give each account's posting its own mark, or the whole transaction one
    /// when they all agree.
    ///
    /// A transfer whose second copy isn't in the file has one mark for both
    /// sides, as before, but only the side the file marks is reconciled.
    fn mark_lines(&mut self, names: &Names) {
        let marks: Vec<Option<Mark>> = self
            .postings
            .iter()
            .enumerate()
            .map(|(leg, posting)| {
                let copied = self.copied.iter().find(|(at, _)| *at == leg);
                if let Some((_, mark)) = copied {
                    Some(*mark)
                } else if self.own.contains(&leg) {
                    Some(self.mark)
                } else if names.is_account(&posting.account) {
                    Some(Mark {
                        reconciled: false,
                        ..self.mark
                    })
                } else {
                    None
                }
            })
            .collect();
        if let Some(status) = mark_lines(&mut self.postings, &marks) {
            self.mark.status = status;
        }
    }

    fn into_transaction(self, id: String) -> QbTransaction {
        QbTransaction {
            id,
            date: self.date,
            transaction_type: self.kind,
            num: self.number,
            name: self.payee,
            postings: self.postings,
            status: self.mark.status,
        }
    }

    /// Its line in the file, its account, and what it moves there: nothing,
    /// when all of it went to another one.
    fn record(&self) -> (usize, String, Dec) {
        let mut lines = self.postings.iter();
        let own = lines.find(|posting| posting.account == self.register);
        (
            self.line,
            self.register.clone(),
            own.map_or_else(Dec::zero, |posting| posting.amount),
        )
    }

    /// The other account, of a split whose one line is a transfer to it.
    fn one_line_to(&self, names: &Names) -> Option<&str> {
        match self.postings.as_slice() {
            [own, other]
                if self.transfer_to.is_none()
                    && own.account == self.register
                    && other.account != self.register
                    && other.units.is_none()
                    && names.is_account(&other.account) =>
            {
                Some(&other.account)
            }
            _ => None,
        }
    }

    /// The register posting's amount (always the first posting).
    fn amount(&self) -> Dec {
        self.postings.first().map_or_else(Dec::zero, |p| p.amount)
    }
}

fn posting(account: String, amount: Dec, memo: Option<String>, classes: Vec<String>) -> QbPosting {
    let mut classes = classes.into_iter();
    QbPosting {
        memo,
        class: classes.next(),
        more_classes: classes.collect(),
        ..QbPosting::new(account, amount)
    }
}

/// What the rest of the file says about a record.
#[derive(Clone, Copy)]
struct Said {
    /// It is what its account began with: see [`openings`].
    opening: bool,
    /// See [`given_back`].
    given_back: bool,
}

/// # Errors
///
/// When the record's amounts overflow.
fn build(
    names: &Names,
    register: &str,
    kind: RegisterKind,
    record: &QifRecord,
    date: String,
    is: Said,
) -> Result<Built, DecError> {
    let base = Built {
        line: record.line,
        register: register.to_string(),
        earlier_register: None,
        known_by: None,
        was: None,
        date,
        payee: record.payee.clone(),
        number: record.number.clone(),
        kind: String::new(),
        mark: mark_of(record.status),
        opening: is.opening,
        postings: Vec::new(),
        transfer_to: None,
        transfer_as: None,
        own: Vec::new(),
        copied: Vec::new(),
    };
    let mut row = if kind == RegisterKind::Investment {
        investment(names, register, record, base, is.given_back)?
    } else {
        banking(names, register, record, base)?
    };
    // A sale's memo is on its shares, which come last. Anywhere else it is on
    // the first line, with what the record moved.
    let noted = row
        .postings
        .iter()
        .position(|posting| posting.memo.is_some() && posting.memo == record.memo);
    if let Some(posting) = row.postings.get_mut(noted.unwrap_or(0)) {
        posting.more_notes.clone_from(&record.more_notes);
        let noted = posting.notes().next().is_some();
        posting.notes_on_entry = noted;
    }
    let written = record.category.as_deref();
    let written = written.and_then(|raw| bracketed(category_and_class(raw).0));
    row.transfer_as = written
        .filter(|written| row.transfer_to.as_deref().is_some_and(|to| to != *written))
        .map(str::to_string);
    let splits = record.splits.iter().map(|split| &split.category);
    for raw in std::iter::once(&record.category).chain(splits).flatten() {
        let Some(earlier) = misread(raw) else {
            continue;
        };
        let now = names.source(&names.target(Some(raw), register, is.opening).0);
        for posting in row.postings.iter_mut().filter(|p| p.account == now) {
            posting.misread_as = Some(earlier.to_string());
        }
    }
    Ok(row)
}

fn banking(
    names: &Names,
    register: &str,
    record: &QifRecord,
    base: Built,
) -> Result<Built, DecError> {
    let register_line =
        |total: Dec| posting(register.to_string(), total, record.memo.clone(), Vec::new());
    if record.splits.is_empty() {
        let total = record.amount.unwrap_or_else(Dec::zero);
        let (target, class) = names.target(record.category.as_deref(), register, base.opening);
        let transfer_to = match &target {
            Target::Transfer(account) => Some(account.clone()),
            _ => None,
        };
        let postings = vec![
            register_line(total),
            posting(names.source(&target), total.neg()?, None, class),
        ];
        return Ok(base.with(String::new(), postings, transfer_to, None));
    }

    let split_sum = record
        .splits
        .iter()
        .filter_map(|split| split.amount)
        .try_fold(Dec::zero(), Dec::add)?;
    let total = record.amount.unwrap_or(split_sum);
    let mut postings = vec![register_line(total)];
    // With splits the record's own category only repeats the first of theirs,
    // unless none has one.
    let shared = record.category.as_deref();
    let shared = shared.filter(|_| record.splits.iter().all(|split| split.category.is_none()));
    for split in &record.splits {
        let category = split.category.as_deref().or(shared);
        let (target, class) = names.target(category, register, base.opening);
        let amount = split.amount.unwrap_or_else(Dec::zero).neg()?;
        postings.push(QbPosting {
            more_notes: split.more_notes.clone(),
            ..posting(names.source(&target), amount, split.memo.clone(), class)
        });
    }
    keep_own_class(names, record, &mut postings);
    let remainder = total.sub(split_sum)?;
    if !remainder.is_zero() {
        postings.push(posting(
            SPLIT_REMAINDER.to_string(),
            remainder.neg()?,
            Some("split remainder: the QIF splits did not add up to the total".to_string()),
            Vec::new(),
        ));
    }
    Ok(base.with(String::new(), postings, None, None))
}

/// Give `postings` (the account's own, then one for each split) the class a
/// split record's own `L` line says, when no split says it.
///
/// Quicken writes the first split's category there, so the class belongs to
/// the splits in that category. With no such split it is about the whole
/// record: it goes on each split that has no class, or on the account's own
/// line when every split has another.
fn keep_own_class(names: &Names, record: &QifRecord, postings: &mut [QbPosting]) {
    let (category, class) = category_and_class(record.category.as_deref().unwrap_or(""));
    for class in names.classes(class) {
        if postings.iter().any(|p| p.classes().any(|c| c == class)) {
            continue;
        }
        let splits = || record.splits.iter().zip(1..);
        let mut legs: Vec<usize> = splits()
            .filter(|(split, _)| {
                let theirs = category_and_class(split.category.as_deref().unwrap_or("")).0;
                !category.is_empty() && theirs == category
            })
            .map(|(_, leg)| leg)
            .collect();
        if legs.is_empty() {
            legs = splits()
                .filter(|(_, leg)| postings[*leg].class.is_none())
                .map(|(_, leg)| leg)
                .collect();
        }
        if legs.is_empty() {
            legs.push(0);
        }
        for leg in legs {
            postings[leg].add_class(&class);
        }
    }
}

// ---------------------------------------------------------------------------
// Investments
// ---------------------------------------------------------------------------

/// What an investment action does to the account's cash.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Action {
    Buy,
    Sell,
    Income(&'static str),
    Reinvest(&'static str),
    ReturnOfCapital,
    SharesIn,
    SharesOut,
    TransferIn,
    TransferOut,
    Cash,
    Expense,
    /// Moves no money (`StkSplit`, `Reminder` …), or one this importer does
    /// not know.
    NoCash,
}

fn action_of(raw: &str) -> (Action, bool) {
    let lower = raw.trim().to_ascii_lowercase();
    let known = |name: &str| -> Option<Action> {
        Some(match name {
            "buy" | "cvrshrt" => Action::Buy,
            "sell" | "shtsell" => Action::Sell,
            "div" => Action::Income("Dividends"),
            "intinc" => Action::Income("Interest"),
            "cglong" | "cgmid" | "cgshort" => Action::Income("Capital Gains"),
            "miscinc" => Action::Income("Miscellaneous"),
            "reinvdiv" => Action::Reinvest("Dividends"),
            "reinvint" => Action::Reinvest("Interest"),
            "reinvlg" | "reinvmd" | "reinvsh" => Action::Reinvest("Capital Gains"),
            "rtrncap" => Action::ReturnOfCapital,
            "shrsin" => Action::SharesIn,
            "shrsout" => Action::SharesOut,
            "xin" | "contrib" | "contribx" => Action::TransferIn,
            "xout" | "withdrw" | "withdrwx" => Action::TransferOut,
            "cash" => Action::Cash,
            "margint" | "miscexp" => Action::Expense,
            _ => return None,
        })
    };
    if let Some(action) = known(&lower) {
        return (action, false);
    }
    // A trailing `X` means the cash moves through the `L` account.
    match lower.strip_suffix('x').and_then(known) {
        Some(action) => (action, true),
        None => (Action::NoCash, false),
    }
}

/// What the record says it is worth: its total, or its shares at their price.
fn worth_of(record: &QifRecord) -> Result<Option<Dec>, DecError> {
    match (record.amount, record.quantity, record.price) {
        (None, Some(quantity), Some(price)) => quantity.mul(price).map(Some),
        (total, ..) => Ok(total.or(record.transfer_amount)),
    }
}

/// One investment record as cash movements.
///
/// QbPosting carries a bare amount and no commodity, so shares cannot be
/// written. Each action becomes the money it moves, valued at the record's
/// total: a purchase moves cash into `Account:Security`, a sale moves it back
/// out (at the sale proceeds, with no cost basis or gain), income comes from
/// `Investment Income:…`, and `ShrsIn`/`ShrsOut` move value against
/// [`OPENING_BALANCES`]. The shares, price and commission are kept in the
/// first posting's memo.
///
/// The action says which way the money goes. A minus on income takes some of it back,
/// and one on a fee or a withdrawal can ([`given_back`]). A purchase or a sale goes the
/// way its action says, but for a sale whose commission is more than its shares are
/// worth, which costs money.
///
/// An action that moves no money, or that this importer does not know, is written as a
/// zero-amount transaction with the action in its memo, so nothing in the file
/// disappears silently.
fn investment(
    names: &Names,
    register: &str,
    record: &QifRecord,
    base: Built,
    given_back: bool,
) -> Result<Built, DecError> {
    let raw_action = record.action.clone().unwrap_or_default();
    let (action, via_link) = action_of(&raw_action);
    let total = worth_of(record)?.unwrap_or_else(Dec::zero);
    let commission = record.commission.unwrap_or_else(Dec::zero).abs()?;
    let is_out = |quantity: Option<Dec>| quantity.is_none_or(|q| q < Dec::zero());
    let amount = match action {
        Action::Cash | Action::Income(_) | Action::ReturnOfCapital | Action::TransferIn => total,
        Action::Expense | Action::TransferOut if given_back => total.abs()?.neg()?,
        Action::Sell if total.add(commission)? >= Dec::zero() => total,
        Action::Reinvest(_) if is_out(record.quantity) => total,
        _ => total.abs()?,
    };

    let security = record
        .security
        .clone()
        .unwrap_or_else(|| "Securities".to_string());
    let holding = format!("{register}:{security}");
    let (link, class) = names.target(record.category.as_deref(), register, base.opening);
    let cash = if via_link {
        names.source(&link)
    } else {
        register.to_string()
    };
    let linked = || names.source(&link);
    let (purpose, class) = match record.purpose.as_deref() {
        Some(raw) => {
            let (purpose, of_purpose) = names.target(Some(raw), register, base.opening);
            let more = class
                .into_iter()
                .filter(|class| !of_purpose.contains(class));
            let class = of_purpose.iter().cloned().chain(more).collect();
            (Some(purpose), class)
        }
        None => (None, class),
    };
    // The category that the record gives for it, if it gives one.
    let named = match (&purpose, &link, via_link) {
        (Some(purpose @ Target::Category(_)), ..) => Some(names.source(purpose)),
        (None, Target::Category(_), false) => Some(linked()),
        _ => None,
    };
    let income = |kind: &str| {
        let named = named.clone();
        named.unwrap_or_else(|| format!("{INVESTMENT_INCOME}:{kind}"))
    };

    let describe = describe(record);
    let memo = match (&record.memo, describe) {
        (Some(memo), Some(describe)) => Some(format!("{memo} — {describe}")),
        (memo, describe) => memo.clone().or(describe),
    };
    let neg = amount.neg()?;

    let reinvested_from = match action {
        Action::Reinvest(kind) => Some(income(kind)),
        _ => None,
    };
    let trade = Trade {
        holding: &holding,
        cash: &cash,
        reinvested_from,
        class: class.clone(),
    };
    // Earlier versions wrote every total but that of `Cash` without its sign, and an
    // id never changes.
    let was = |postings: &[QbPosting]| {
        let first = postings.first().map(|line| line.amount);
        let is_turned = amount < Dec::zero() && action != Action::Cash;
        first.filter(|_| is_turned).map(Dec::neg).transpose()
    };
    if let Some(postings) = trade.postings(names, record, action, amount)? {
        // Without a total, a sale is of what its shares are worth, as it was then.
        let is_as_then = matches!(action, Action::Sell) && record.amount.is_none();
        let known_by = was(&postings)?.filter(|_| !is_as_then);
        let base = Built { known_by, ..base };
        return Ok(base.with(raw_action, postings, None, Some(&holding)));
    }

    // (first, second): first carries the memo; the two always balance.
    let (first, second, transfer_to) = match action {
        Action::Buy => ((holding.clone(), amount), (cash, neg), None),
        Action::Sell => ((cash, amount), (holding.clone(), neg), None),
        Action::Income(kind) => ((cash, amount), (income(kind), neg), None),
        Action::Reinvest(kind) => ((holding.clone(), amount), (income(kind), neg), None),
        Action::ReturnOfCapital => ((cash, amount), (holding.clone(), neg), None),
        Action::SharesIn => (
            (holding.clone(), amount),
            (OPENING_BALANCES.to_string(), neg),
            None,
        ),
        Action::SharesOut => (
            (holding.clone(), neg),
            (OPENING_BALANCES.to_string(), amount),
            None,
        ),
        Action::TransferIn | Action::TransferOut | Action::Cash => {
            let signed = if action == Action::TransferOut {
                neg
            } else {
                amount
            };
            let to = match &link {
                Target::Transfer(account) => Some(account.clone()),
                _ => None,
            };
            (
                (register.to_string(), signed),
                (linked(), signed.neg()?),
                to,
            )
        }
        Action::Expense => {
            let expense = named
                .clone()
                .unwrap_or_else(|| INVESTMENT_EXPENSES.to_string());
            ((expense, amount), (cash, neg), None)
        }
        Action::NoCash => (
            (register.to_string(), Dec::zero()),
            (holding.clone(), Dec::zero()),
            None,
        ),
    };
    let memo = if action == Action::NoCash && !amount.is_zero() {
        let note = format!(
            "QIF action {raw_action:?} not imported: amount {}",
            render_dec(amount, '.')
        );
        Some(memo.map_or_else(|| note.clone(), |memo| format!("{memo} ({note})")))
    } else {
        memo
    };
    let postings = vec![
        posting(first.0, first.1, memo, Vec::new()),
        posting(second.0, second.1, None, class),
    ];
    let was = was(&postings)?;
    // A transfer's id is that of its other half, which has the sign.
    let is_shared = transfer_to.as_ref().is_some_and(|to| !to.contains('/'));
    let (known_by, was) = if is_shared { (None, was) } else { (was, None) };
    let base = Built {
        known_by,
        was,
        ..base
    };
    Ok(base.with(raw_action, postings, transfer_to, Some(&holding)))
}

/// Where a share trade's postings go.
struct Trade<'a> {
    holding: &'a str,
    cash: &'a str,
    /// The income account a reinvested dividend or interest is paid from.
    reinvested_from: Option<String>,
    class: Vec<String>,
}

impl Trade<'_> {
    /// A record that moves shares (`Buy`, `Sell`, a reinvestment, `ShrsIn`,
    /// `ShrsOut`, and their `X` forms) as units of the security, so the
    /// holding carries shares and a cost the way a hand-written hledger
    /// purchase does:
    ///
    /// ```text
    /// Buy   Brokerage:ACME   40 ACME @ $50.00     Sell  Checking        $545.05
    ///       Investment Expenses:Commissions $4.95       Investment Expenses:Commissions $4.95
    ///       Brokerage       $-2004.95                   Brokerage:ACME  -10 ACME @ $55.00
    /// ```
    ///
    /// A sale is written at its sale price with no realized-gain posting, the
    /// same convention as Ledgeline's own sample journal; the holdings report
    /// works out the gain from average cost. The shares are worth the record's
    /// total less (for a buy) or plus (for a sale) its commission, and the
    /// price is kept when quantity × price is exactly that. Shares moved in or
    /// out with no total and no price carry no cost (`@@ $0`).
    ///
    /// `None` when the record names no security or no quantity, or the action
    /// moves no shares: it is then written as the cash it moved.
    fn postings(
        &self,
        names: &Names,
        record: &QifRecord,
        action: Action,
        amount: Dec,
    ) -> Result<Option<Vec<QbPosting>>, DecError> {
        let moves_shares = matches!(
            action,
            Action::Buy | Action::Sell | Action::Reinvest(_) | Action::SharesIn | Action::SharesOut
        );
        let (Some(security), Some(quantity), true) =
            (record.security.as_deref(), record.quantity, moves_shares)
        else {
            return Ok(None);
        };
        let is_taken_back = matches!(action, Action::Reinvest(_)) && amount < Dec::zero();
        let quantity = if is_taken_back {
            quantity.abs()?.neg()?
        } else {
            quantity.abs()?
        };
        let commission = record.commission.unwrap_or_else(Dec::zero).abs()?;
        let total = record.amount.map(|_| amount);
        let at_price = record.price.map(|price| price.mul(quantity)).transpose()?;
        let value = match (action, total) {
            (Action::Buy, Some(total)) => total.sub(commission)?,
            (Action::Sell, Some(total)) => total.add(commission)?,
            (_, Some(total)) => total,
            (_, None) => at_price.unwrap_or_else(Dec::zero),
        };

        let shares = |inward: bool| -> Result<QbPosting, DecError> {
            let (amount, quantity) = if inward {
                (value, quantity)
            } else {
                (value.neg()?, quantity.neg()?)
            };
            Ok(QbPosting {
                units: Some(Units {
                    commodity: names.commodity(security),
                    quantity,
                    price: record.price.map(Dec::abs).transpose()?,
                }),
                ..posting(
                    self.holding.to_string(),
                    amount,
                    record.memo.clone(),
                    Vec::new(),
                )
            })
        };
        let money = |account: &str, amount: Dec| {
            posting(account.to_string(), amount, None, self.class.clone())
        };
        let fee = (!commission.is_zero())
            .then(|| posting(COMMISSIONS.to_string(), commission, None, Vec::new()));

        let postings = match action {
            Action::Buy => {
                let paid = value.add(commission)?;
                std::iter::once(shares(true)?)
                    .chain(fee)
                    .chain([money(self.cash, paid.neg()?)])
                    .collect()
            }
            Action::Sell => {
                let proceeds = value.sub(commission)?;
                std::iter::once(money(self.cash, proceeds))
                    .chain(fee)
                    .chain([shares(false)?])
                    .collect()
            }
            Action::Reinvest(_) => {
                let income = self.reinvested_from.as_deref().unwrap_or(INVESTMENT_INCOME);
                vec![shares(true)?, money(income, value.neg()?)]
            }
            Action::SharesIn => vec![shares(true)?, money(OPENING_BALANCES, value.neg()?)],
            Action::SharesOut => vec![shares(false)?, money(OPENING_BALANCES, value)],
            _ => return Ok(None),
        };
        Ok(Some(postings))
    }
}

/// `10 ACME @ 15.00, commission 4.95`, from whichever of those fields the
/// record carries. The action itself is the transaction type, which the
/// description already leads with (`Buy: 10 ACME …`).
fn describe(record: &QifRecord) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    if let Some(quantity) = record.quantity {
        parts.push(render_dec(quantity, '.'));
    }
    if let Some(security) = &record.security {
        parts.push(security.clone());
    }
    if let Some(price) = record.price {
        parts.push(format!("@ {}", render_dec(price, '.')));
    }
    let mut text = parts.join(" ");
    if let Some(commission) = record.commission.filter(|c| !c.is_zero()) {
        text.push_str(&format!(", commission {}", render_dec(commission, '.')));
    }
    (!text.is_empty()).then_some(text)
}

// ---------------------------------------------------------------------------
// Mirrored transfers
// ---------------------------------------------------------------------------

/// A record that is the second copy of a transfer another record carries.
struct Copied {
    dropped: usize,
    /// The record that stays.
    kept: usize,
    /// Its posting to `dropped`'s own account.
    leg: usize,
}

/// The records to drop because another one already says the same thing. See
/// the module docs. `ids` are those of `built`.
fn mirrored(built: &[Built], ids: &[String], names: &Names) -> Vec<Copied> {
    let mut pairing = Pairing::new(built, names);
    let plain = (0..built.len()).filter(|&at| built[at].transfer_to.is_some());
    let one_line = (0..built.len()).filter(|&at| built[at].one_line_to(names).is_some());
    let both: Vec<usize> = plain.chain(one_line).collect();
    // Equal transfers of one day have an id each, the same in both registers. Two
    // with one id go together first, so that no entry has an id that is another's own.
    // Then what is left goes with the splits.
    let is_split = |kept: usize| built[kept].transfer_to.is_none();
    let rules: [&dyn Fn(usize, usize) -> bool; 3] = [
        &|at, kept| !is_split(kept) && ids[kept] == ids[at],
        &|_, kept| is_split(kept),
        &|_, _| true,
    ];
    for is_it in rules {
        for &at in &both {
            let same_day = pairing.partners(at, &built[at].date);
            if let Some(kept) = same_day.into_iter().find(|&kept| is_it(at, kept)) {
                pairing.pair(at, kept);
            }
        }
    }
    for group in pairing.groups() {
        pairing.share_out(&group);
        pairing.pair_near(&group);
    }
    pairing.copies
}

/// One half of a transfer: a record, or one line of a split.
#[derive(Clone, Copy)]
struct Side {
    half: Half,
    at: usize,
    /// The line of the split.
    leg: Option<usize>,
}

/// All that two registers say of one amount that goes between them, in order of its
/// days. Those of the first in the alphabet come first.
type Group = [Vec<Side>; 2];

/// Which records are paired so far.
struct Pairing<'a> {
    built: &'a [Built],
    names: &'a Names,
    by_register: HashMap<(&'a str, &'a str), Vec<usize>>,
    copies: Vec<Copied>,
    dropped: HashSet<usize>,
    has_copy: HashSet<usize>,
    /// Lines, by record, whose copy was found.
    consumed: HashSet<(usize, usize)>,
}

impl<'a> Pairing<'a> {
    fn new(built: &'a [Built], names: &'a Names) -> Self {
        let mut by_register: HashMap<(&str, &str), Vec<usize>> = HashMap::new();
        for (at, row) in built.iter().enumerate() {
            by_register
                .entry((row.register.as_str(), row.date.as_str()))
                .or_default()
                .push(at);
        }
        Self {
            built,
            names,
            by_register,
            copies: Vec::new(),
            dropped: HashSet::new(),
            has_copy: HashSet::new(),
            consumed: HashSet::new(),
        }
    }

    /// The line of `kept` that `dropped` is, if both are still open.
    fn line_of(&self, dropped: usize, kept: usize) -> Option<usize> {
        let is_open = !self.has_copy.contains(&dropped)
            && !self.dropped.contains(&dropped)
            && !self.dropped.contains(&kept);
        let row = &self.built[dropped];
        let amount = row.amount();
        let mut legs = self.built[kept].postings.iter().enumerate();
        let leg = legs.find(|(leg, posting)| {
            posting.account == row.register
                && posting.amount == amount
                && !self.consumed.contains(&(kept, *leg))
        });
        leg.filter(|_| is_open).map(|(leg, _)| leg)
    }

    fn pair(&mut self, dropped: usize, kept: usize) {
        if let Some(leg) = self.line_of(dropped, kept) {
            self.consumed.insert((kept, leg));
            self.has_copy.insert(kept);
            self.dropped.insert(dropped);
            self.copies.push(Copied { dropped, kept, leg });
        }
    }

    /// Every half of a transfer between two registers, with those it can go with.
    fn groups(&self) -> Vec<Group> {
        let registers: HashSet<&str> = self.by_register.keys().map(|(name, _)| *name).collect();
        let mut groups: BTreeMap<(&str, &str, (i128, u32)), Group> = BTreeMap::new();
        for (at, row) in self.built.iter().enumerate() {
            let Some(day) = day_number(&row.date) else {
                continue;
            };
            let other = row.transfer_to.as_deref();
            let other = other.or_else(|| row.one_line_to(self.names));
            let own = row.register.as_str();
            // The other account, and what comes to it.
            let own_side = other.and_then(|to| Some((to, None, row.amount().neg().ok()?)));
            let lines = row.postings.iter().enumerate();
            let lines = lines
                .filter(|_| other.is_none())
                .map(|(leg, line)| (line.account.as_str(), Some(leg), line.amount));
            for (to, leg, sent) in own_side.into_iter().chain(lines) {
                if to == own || !registers.contains(to) {
                    continue;
                }
                let is_first = own < to;
                let (key, to_second) = match (is_first, sent.neg()) {
                    (true, _) => ((own, to), sent),
                    (false, Ok(back)) => ((to, own), back),
                    (false, Err(_)) => continue,
                };
                let group = groups.entry((key.0, key.1, digits(to_second))).or_default();
                let half = Half {
                    day,
                    is_line: leg.is_some(),
                };
                group[usize::from(!is_first)].push(Side { half, at, leg });
            }
        }
        let mut groups: Vec<Group> = groups.into_values().collect();
        for side in groups.iter_mut().flatten() {
            side.sort_by_key(|side| side.half.day);
        }
        groups
    }

    /// Whether nothing goes with it yet.
    fn is_open(&self, side: &Side) -> bool {
        match side.leg {
            Some(leg) => !self.consumed.contains(&(side.at, leg)),
            None => !self.dropped.contains(&side.at) && !self.has_copy.contains(&side.at),
        }
    }

    /// Two lines of splits can't go together. Where one is left on each side, and two
    /// plain halves of the day of either are together, each line gets one of those. As
    /// many of that day are together as before.
    fn share_out(&mut self, group: &Group) {
        let [first, second] = group.each_ref().map(|sides| {
            let lines = sides.iter().filter(|side| side.leg.is_some());
            let open = lines.filter(|side| self.is_open(side));
            open.copied().collect::<Vec<Side>>()
        });
        if first.is_empty() || second.is_empty() {
            return;
        }
        // The plain ones of each side, with their days.
        let plain = group.each_ref().map(|sides| {
            let plain = sides.iter().filter(|side| side.leg.is_none());
            plain
                .map(|side| (side.at, side.half.day))
                .collect::<HashMap<usize, i64>>()
        });
        // What is together on each day: the one that is dropped, and the other. The first
        // are shared out first, as they are when the files come one by one.
        let mut together: HashMap<i64, VecDeque<[usize; 2]>> = HashMap::new();
        for copy in &self.copies {
            let both = [copy.dropped, copy.kept];
            let day = |at: &usize| plain.iter().find_map(|days| days.get(at));
            if let [Some(day), Some(other)] = both.each_ref().map(day)
                && day == other
            {
                together.entry(*day).or_default().push_back(both);
            }
        }
        let days = |lines: &[Side]| -> Vec<Half> {
            let days = lines.iter().map(|line| line.half.day);
            days.map(|day| Half {
                day,
                is_line: false,
            })
            .collect()
        };
        let mut shared = Vec::new();
        for (line, other) in halves::pairs(&days(&first), &days(&second), TRANSIT_DAYS) {
            let (line, other) = (first[line], second[other]);
            let both = [line, other].into_iter().find_map(|line| {
                let both = together.get_mut(&line.half.day)?;
                both.pop_front()
            });
            shared.extend(both.map(|both| (both, [line.at, other.at])));
        }
        self.part(&shared.iter().map(|([dropped, _], _)| *dropped).collect());
        for ([dropped, kept], [line, other]) in shared {
            let (one, two) = match plain[0].contains_key(&dropped) {
                true => (dropped, kept),
                false => (kept, dropped),
            };
            self.pair(one, other);
            self.pair(two, line);
        }
    }

    /// Take each of `dropped` from what it went with, which has no other copy.
    fn part(&mut self, dropped: &HashSet<usize>) {
        let copies = std::mem::take(&mut self.copies).into_iter();
        let (parted, copies): (Vec<Copied>, _) =
            copies.partition(|copy| dropped.contains(&copy.dropped));
        self.copies = copies;
        for Copied { dropped, kept, leg } in parted {
            self.dropped.remove(&dropped);
            self.has_copy.remove(&kept);
            self.consumed.remove(&(kept, leg));
        }
    }

    /// Pair the halves of `group` that are left, on different days: as many as can be,
    /// and then the nearest. Those of one day stay together, though more could be
    /// paired without them: a half that has its own day is no other's.
    fn pair_near(&mut self, group: &Group) {
        let [first, second] = group.each_ref().map(|sides| {
            let open = sides.iter().filter(|side| self.is_open(side));
            open.copied().collect::<Vec<Side>>()
        });
        let halves = |sides: &[Side]| sides.iter().map(|side| side.half).collect::<Vec<_>>();
        for (one, other) in halves::pairs(&halves(&first), &halves(&second), TRANSIT_DAYS) {
            let (one, other) = (first[one], second[other]);
            let (dropped, kept) = match (one.leg, other.leg) {
                (Some(_), _) => (other, one),
                (None, Some(_)) => (one, other),
                _ if self.rank(one.at) < self.rank(other.at) => (other, one),
                _ => (one, other),
            };
            self.pair(dropped.at, kept.at);
        }
    }

    /// Which of two that are no more than a transfer stays: the least.
    ///
    /// A plain one does, because its id is the same from either register, whatever its
    /// payee is. Then it is the first in time, and then in the file.
    fn rank(&self, at: usize) -> (bool, &str, usize) {
        let row = &self.built[at];
        (row.transfer_to.is_none(), &row.date, at)
    }

    /// The records of `date` that say what `at` does, from its other account: those
    /// that say more first.
    fn partners(&self, at: usize, date: &str) -> Vec<usize> {
        let row = &self.built[at];
        let to = |at: usize| self.built[at].one_line_to(self.names);
        let other = row.transfer_to.as_deref().or_else(|| to(at));
        let candidates = other.and_then(|other| self.by_register.get(&(other, date)));
        let candidates = candidates.map_or(&[][..], Vec::as_slice);
        // The line of a longer split is no transfer by itself, so it has only these
        // to go with. A split of one line has more to choose from.
        let (one_line, longer): (Vec<usize>, Vec<usize>) =
            candidates.iter().partition(|&&at| to(at).is_some());
        longer
            .into_iter()
            .chain(one_line)
            .filter(|&candidate| {
                let side = &self.built[candidate];
                let is_one = side.transfer_to.is_some() || to(candidate).is_some();
                candidate != at
                    && !(is_one && self.rank(candidate) > self.rank(at))
                    && self.line_of(at, candidate).is_some()
            })
            .collect()
    }
}

// ---------------------------------------------------------------------------
// Ids
// ---------------------------------------------------------------------------

/// FNV-1a, 64-bit: fixed forever, unlike `std`'s hasher, so an id made today
/// matches the one a re-import makes next year. `hash` is that of what comes
/// before `text`: [`FNV_START`] for nothing.
fn fnv1a(hash: u64, text: &str) -> u64 {
    text.bytes().fold(hash, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

const FNV_START: u64 = 0xcbf2_9ce4_8422_2325;

/// The id of the `occurrence`-th record with `key`, where `hash` is `key`'s.
fn id_after(hash: u64, occurrence: usize) -> String {
    format!("qif-{:016x}", occurrence_of(hash, occurrence))
}

fn occurrence_of(hash: u64, occurrence: usize) -> u64 {
    fnv1a(hash, &format!("\u{1f}{occurrence}"))
}

/// How many records of one day can be alike before the ids of the rest prove
/// nothing.
const ALIKE: usize = 32;

/// Whether `id` is one that a record with `key` gets.
fn is_id_of(id: &str, key: &str) -> bool {
    // A repeat has `-2` after it.
    let digits = id.strip_prefix("qif-").and_then(|id| id.get(..16));
    let Some(id) = digits.and_then(|digits| u64::from_str_radix(digits, 16).ok()) else {
        return false;
    };
    let hash = fnv1a(FNV_START, key);
    (0..ALIKE).any(|occurrence| occurrence_of(hash, occurrence) == id)
}

/// Whether `id` proves that its entry is a transfer of `date` that moves
/// `amount` in `account` and is between it and `other`, whichever of their
/// registers it was read from. The names are the file's.
///
/// A transfer to a name with a `/` in it has an id that says less:
/// [`is_record_id`].
#[must_use]
pub fn is_transfer_id(id: &str, date: &str, account: &str, other: &str, amount: Dec) -> bool {
    is_id_of(id, &transfer_key(date, account, other, amount))
}

/// The ids that the equal transfers of one day have, in the order a file has them:
/// `amount` in `account`, to or from `other`. Without a `/` in either name.
pub fn transfer_ids(
    date: &str,
    account: &str,
    other: &str,
    amount: Dec,
) -> impl Iterator<Item = String> + use<> {
    let is_plain = !account.contains('/') && !other.contains('/');
    let hash = fnv1a(FNV_START, &transfer_key(date, account, other, amount));
    let ids = (0..ALIKE).map(move |occurrence| id_after(hash, occurrence));
    ids.filter(move |_| is_plain)
}

/// Whether `id` proves that its entry is a record of `date` in `register`, the
/// file's name for an account, with `payee`. `amount` is that of its first line.
#[must_use]
pub fn is_record_id(id: &str, date: &str, register: &str, amount: Dec, payee: &str) -> bool {
    is_id_of(id, &record_key(date, register, amount, payee))
}

fn transfer_key(date: &str, account: &str, other: &str, amount: Dec) -> String {
    let (low, high, signed) = if account <= other {
        (account, other, amount)
    } else {
        (other, account, amount.neg().unwrap_or(amount))
    };
    let signed = render_dec(signed.normalized(), '.');
    ["transfer", date, low, high, &signed].join("\u{1f}")
}

fn record_key(date: &str, register: &str, amount: Dec, payee: &str) -> String {
    let amount = render_dec(amount.normalized(), '.');
    ["record", date, register, &amount, payee].join("\u{1f}")
}

/// What identifies a record, before its occurrence index.
///
/// A transfer to an account with a `/` in its name is identified as any other
/// record is: earlier versions took it for a category, and an id never changes.
fn key(row: &Built) -> String {
    key_with(row, row.known_by.unwrap_or_else(|| row.amount()))
}

/// [`key`] of a record that has `amount`.
fn key_with(row: &Built, amount: Dec) -> String {
    let register = row.earlier_register.as_ref().unwrap_or(&row.register);
    let to = row.transfer_as.as_ref().or(row.transfer_to.as_ref());
    match to.filter(|to| !to.contains('/')) {
        Some(other) => transfer_key(&row.date, register, other, amount),
        None => {
            let payee = row.payee.as_deref().unwrap_or("");
            record_key(&row.date, register, amount, payee)
        }
    }
}

/// One id per record, in order. The occurrence index counts identical keys
/// within the same register, so a transfer's two mirrored copies — each first
/// in its own register — hash alike.
fn ids(built: &[Built]) -> Vec<String> {
    let mut seen: HashMap<(String, &str), usize> = HashMap::new();
    built
        .iter()
        .map(|row| {
            let key = key(row);
            let count = seen
                .entry((key.clone(), row.register.as_str()))
                .or_default();
            let occurrence = *count;
            *count += 1;
            id_after(fnv1a(FNV_START, &key), occurrence)
        })
        .collect()
}

/// The ids that an earlier version gave the transfers it read without their minus, and
/// what was like them then. Each has its place among the entries that stay. Those whose
/// other half is in the file too are left out: that has the right id, then and now.
fn earlier_ids(built: &[Built], copies: &[Copied]) -> Vec<Vec<(usize, String)>> {
    if built.iter().all(|row| row.was.is_none()) {
        return Vec::new();
    }
    let dropped: HashSet<usize> = copies.iter().map(|copy| copy.dropped).collect();
    let paired: HashSet<usize> = copies.iter().map(|copy| copy.kept).collect();
    let mut alike: BTreeMap<(String, &str), Vec<usize>> = BTreeMap::new();
    for (at, row) in built.iter().enumerate() {
        let key = row.was.map_or_else(|| key(row), |was| key_with(row, was));
        alike.entry((key, &row.register)).or_default().push(at);
    }
    let mut place = 0..;
    let places: Vec<Option<usize>> = (0..built.len())
        .map(|at| (!dropped.contains(&at)).then(|| place.next()).flatten())
        .collect();
    let alike = alike
        .into_iter()
        .filter(|(_, rows)| rows.iter().any(|at| built[*at].was.is_some()))
        .filter(|(_, rows)| {
            !rows
                .iter()
                .any(|at| paired.contains(at) || dropped.contains(at))
        });
    alike
        .map(|((key, _), rows)| {
            let hash = fnv1a(FNV_START, &key);
            let ids = rows.into_iter().enumerate();
            ids.filter_map(|(nth, at)| Some((places[at]?, id_after(hash, nth))))
                .collect()
        })
        .collect()
}

/// Make every id unique: a later repeat (two unmatched one-sided copies of
/// the same transfer, say) gets `-2`, `-3` …
fn unique_ids(transactions: Vec<QbTransaction>) -> Vec<QbTransaction> {
    let mut seen: HashMap<String, usize> = HashMap::new();
    transactions
        .into_iter()
        .map(|mut txn| {
            let count = seen.entry(txn.id.clone()).or_default();
            *count += 1;
            if *count > 1 {
                txn.id = format!("{}-{count}", txn.id);
            }
            txn
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reports::periods::add_days;

    fn dec(text: &str) -> Dec {
        Dec::parse(text, '.').expect("test literal parses")
    }

    fn import_text(text: &str) -> QbJournal {
        parse_and_import("Checking.qif", text.as_bytes()).expect("imports")
    }

    /// `(account, amount)` per posting.
    fn legs(txn: &QbTransaction) -> Vec<(String, Dec)> {
        txn.postings
            .iter()
            .map(|p| (p.account.clone(), p.amount))
            .collect()
    }

    fn balanced(journal: &QbJournal) {
        for txn in &journal.transactions {
            let sum = txn
                .postings
                .iter()
                .try_fold(Dec::zero(), |sum, p| sum.add(p.amount))
                .expect("sums");
            assert!(sum.is_zero(), "{} does not balance: {txn:?}", txn.id);
        }
    }

    /// An id says which register a record is from, and which accounts a
    /// transfer is between.
    #[test]
    fn an_id_proves_what_its_entry_is() {
        let journal = import_text(
            "!Account\nNChecking\nTBank\n^\n!Type:Bank\nD1/5/26\nT-100\nL[Savings]\n^\nD1/5/26\n\
             T-100\nL[Savings]\n^\nD1/5/26\nT900\nPAcme\nS[Savings]\n$-100\nSPay\n$1000\n^\n\
             !Account\nNSavings\nTBank\n^\n!Type:Bank\nD1/5/26\nT100\nL[Checking]\n^\n",
        );
        let [plain, second, split] = journal.transactions.as_slice() else {
            panic!("{journal:#?}");
        };
        let date = "2026-01-05";
        for txn in [plain, second] {
            let is_transfer = |account: &str, other: &str, amount: &str| {
                is_transfer_id(&txn.id, date, account, other, dec(amount))
            };
            assert!(is_transfer("Checking", "Savings", "-100.00"));
            assert!(is_transfer("Savings", "Checking", "100"));
            assert!(!is_transfer("Savings", "Checking", "-100"));
            assert!(!is_transfer("Old Checking", "Savings", "-100"));
        }
        assert!(is_record_id(
            &split.id,
            date,
            "Checking",
            dec("900"),
            "Acme"
        ));
        assert!(!is_record_id(
            &split.id,
            date,
            "Savings",
            dec("900"),
            "Acme"
        ));
        assert!(!is_record_id(&split.id, date, "Checking", dec("900"), ""));

        let origins = &journal.registers.origins;
        let copy = |txn: &QbTransaction| origins[&txn.id].copies.clone();
        assert_eq!(copy(plain), [(1, plain.id.clone())]);
        assert_eq!(copy(second), []);
        assert_eq!(origins[&split.id].others, [(1, "Savings".to_string())]);
        assert!(!origins[&split.id].is_transfer && origins[&plain.id].is_transfer);
        assert_eq!(journal.registers.in_file.len(), 2);
    }

    #[test]
    fn a_simple_record_becomes_two_postings() {
        let journal = import_text(
            "!Type:Bank\nD01/05/2026\nT-42.50\nPCorner Grocer\nMWeekly\nN1001\nC*\nLFood:Groceries/Household\n^\n",
        );
        assert_eq!(journal.source, ImportSource::Qif);
        let txn = &journal.transactions[0];
        assert_eq!(txn.date, "2026-01-05");
        assert_eq!(txn.name.as_deref(), Some("Corner Grocer"));
        assert_eq!(txn.num.as_deref(), Some("1001"));
        assert_eq!(txn.status, ImportStatus::Cleared);
        assert!(
            txn.id.starts_with("qif-") && txn.id.len() == 20,
            "{}",
            txn.id
        );
        assert_eq!(
            legs(txn),
            vec![
                ("Checking".to_string(), dec("-42.50")),
                ("Food:Groceries".to_string(), dec("42.50")),
            ]
        );
        assert_eq!(txn.postings[0].memo.as_deref(), Some("Weekly"));
        assert_eq!(txn.postings[1].class.as_deref(), Some("Household"));
    }

    #[test]
    fn splits_become_one_posting_each_and_a_remainder_is_kept() {
        let journal = import_text(
            "!Type:Bank\nD1/5/26\nT-100.00\nSFood\nEbread\n$-60.00\nSHome/Rental\n$-30.00\n^\n",
        );
        balanced(&journal);
        let txn = &journal.transactions[0];
        assert_eq!(
            legs(txn),
            vec![
                ("Checking".to_string(), dec("-100")),
                ("Food".to_string(), dec("60")),
                ("Home".to_string(), dec("30")),
                (UNCATEGORIZED.to_string(), dec("10")),
            ]
        );
        assert_eq!(txn.postings[1].memo.as_deref(), Some("bread"));
        assert_eq!(txn.postings[2].class.as_deref(), Some("Rental"));
    }

    #[test]
    fn a_split_with_no_category_of_its_own_takes_the_records() {
        let journal = import_text("!Type:Bank\nD1/5/26\nT-10\nLFood/Kids\nEbread\n$-10\n^\n");
        let posting = &journal.transactions[0].postings[1];
        assert_eq!(
            (posting.account.as_str(), posting.class.as_deref()),
            ("Food", Some("Kids"))
        );
        let journal = import_text("!Type:Bank\nD1/5/26\nT-10\nLFood\nSFood\n$-6\nS\n$-4\n^\n");
        let accounts = legs(&journal.transactions[0]);
        assert_eq!(accounts[2].0, UNCATEGORIZED, "it said it had none");
    }

    #[test]
    fn a_missing_total_is_the_sum_of_the_splits() {
        let journal = import_text("!Type:Bank\nD1/5/26\nSFood\n$-6\nSHome\n$-4\n^\n");
        assert_eq!(journal.transactions[0].postings[0].amount, dec("-10"));
        assert_eq!(journal.transactions[0].postings.len(), 3);
    }

    #[test]
    fn opening_balance_goes_to_equity() {
        let journal = import_text(
            "!Account\nNChecking\nTBank\n^\n!Type:Bank\nD1/1/26\nT1000\nCX\nPOpening Balance\nL[Checking]\n^\n",
        );
        let txn = &journal.transactions[0];
        assert_eq!(
            legs(txn),
            vec![
                ("Checking".to_string(), dec("1000")),
                (OPENING_BALANCES.to_string(), dec("-1000")),
            ]
        );
        assert_eq!(txn.status, ImportStatus::Cleared, "CX is reconciled");
    }

    #[test]
    fn no_category_is_uncategorized_and_a_clashing_category_is_marked() {
        let journal = import_text(
            "!Account\nNSavings\nTBank\n^\n!Account\nNChecking\nTBank\n^\n!Type:Bank\nD1/5/26\nT-1\n^\nD1/6/26\nT-2\nLSavings\n^\n",
        );
        assert_eq!(journal.transactions[0].postings[1].account, UNCATEGORIZED);
        assert_eq!(
            journal.transactions[1].postings[1].account,
            "Savings (category)"
        );
    }

    #[test]
    fn a_single_account_file_is_named_after_the_file() {
        let journal = parse_and_import(
            "downloads/Visa Card.QIF",
            b"!Type:CCard\nD1/5/26\nT-5\nLFees\n^\n",
        )
        .expect("imports");
        assert_eq!(journal.transactions[0].postings[0].account, "Visa Card");
        assert_eq!(fallback_account(".qif"), "QIF account");
    }

    /// Two accounts, one with a `/` in its name.
    const JOINT: &str = "!Account\nNChecking\nTBank\n^\n!Type:Bank\n\
        D1/5/26\nT-20\nPTo joint\nL[Joint A/B]/Lake\n^\n\
        D1/6/26\nT-30\nPMonthly\nSFood/Lake\n$-10\nS[Joint A/B]\n$-20\n^\n\
        !Account\nNJoint A/B\nTBank\n^\n!Type:Bank\n\
        D1/1/26\nT100\nPOpening Balance\nL[Joint A/B]\n^\n\
        D1/6/26\nT20\nPMonthly\nL[Checking]\n^\n\
        D1/7/26\nT-1\nPFix\nL[Joint A/B]\n^\n";

    #[test]
    fn a_slash_in_an_accounts_name_is_part_of_the_name() {
        let journal = import_text(JOINT);
        balanced(&journal);
        let read: Vec<(&str, Vec<&str>)> = journal
            .transactions
            .iter()
            .map(|txn| {
                let accounts = txn.postings.iter().map(|p| p.account.as_str());
                (txn.id.as_str(), accounts.collect())
            })
            .collect();
        assert_eq!(
            read,
            [
                ("qif-f5a0f9ea6a549a61", vec!["Checking", "Joint A/B"]),
                (
                    "qif-495ad98606130a51",
                    vec!["Checking", "Food", "Joint A/B"]
                ),
                ("qif-0f283d6c7523bfd6", vec!["Joint A/B", OPENING_BALANCES]),
                ("qif-58a2a58d2c9c15a8", vec!["Joint A/B", ADJUSTMENTS]),
            ],
            "with the ids they always had, and the split's second copy gone"
        );
        let classes = |at: usize, leg: usize| journal.transactions[at].postings[leg].class.clone();
        assert_eq!(classes(0, 1).as_deref(), Some("Lake"));
        assert_eq!(classes(1, 1).as_deref(), Some("Lake"));
        assert_eq!(classes(1, 2), None);
    }

    #[test]
    fn a_single_account_file_may_open_an_account_with_a_slash() {
        let journal = parse_and_import(
            "joint.qif",
            b"!Type:Bank\nD1/1/26\nT100\nPOpening Balance\nL[Joint A/B]\n^\nD1/2/26\nT-5\nLFood\n^\n",
        )
        .expect("imports");
        let ids: Vec<&str> = journal.transactions.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, ["qif-c52985d7ee1c6a04", "qif-790a6665a020ec8a"]);
        let posting = &journal.transactions[1].postings[0];
        assert_eq!(
            (posting.account.as_str(), posting.misread_as.as_deref()),
            ("Joint A/B", Some("joint"))
        );
    }

    const MIRRORED: &str = "!Account\nNChecking\nTBank\n^\n!Type:Bank\n\
        D1/5/26\nT-200\nPTo savings\nL[Savings]\n^\n\
        D1/5/26\nT-200\nPTo savings again\nL[Savings]\n^\n\
        !Account\nNSavings\nTBank\n^\n!Type:Bank\n\
        D1/5/26\nT200\nPFrom checking\nL[Checking]\n^\n\
        D1/5/26\nT200\nL[Checking]\n^\n";

    #[test]
    fn mirrored_transfers_collapse_one_for_one() {
        let journal = import_text(MIRRORED);
        assert_eq!(journal.transactions.len(), 2, "{:#?}", journal.transactions);
        for txn in &journal.transactions {
            assert_eq!(
                txn.postings[0].account, "Checking",
                "the earlier side is kept"
            );
        }
        let ids: HashSet<_> = journal.transactions.iter().map(|t| &t.id).collect();
        assert_eq!(ids.len(), 2, "two identical transfers keep two ids");
    }

    #[test]
    fn a_one_sided_transfer_file_gets_the_same_ids_as_the_other_side() {
        let both = import_text(MIRRORED);
        let savings_only = import_text(
            "!Account\nNSavings\nTBank\n^\n!Type:Bank\nD1/5/26\nT200\nL[Checking]\n^\nD1/5/26\nT200\nL[Checking]\n^\n",
        );
        let left: Vec<_> = both.transactions.iter().map(|t| t.id.clone()).collect();
        let right: Vec<_> = savings_only
            .transactions
            .iter()
            .map(|t| t.id.clone())
            .collect();
        assert_eq!(left, right);
    }

    #[test]
    fn a_transfer_without_a_mirror_is_kept() {
        let journal = import_text(
            "!Account\nNChecking\nTBank\n^\n!Type:Bank\nD1/5/26\nT-200\nL[Savings]\n^\n!Account\nNSavings\nTBank\n^\n!Type:Bank\nD1/20/26\nT200\nL[Checking]\n^\n",
        );
        assert_eq!(
            journal.transactions.len(),
            2,
            "too far apart to be one transfer"
        );
    }

    /// `(date, account, amount, own date)` of each line.
    fn dated(journal: &QbJournal) -> Vec<(String, String, String, Option<String>)> {
        let lines = |txn: &QbTransaction| {
            let date = txn.date.clone();
            let line = move |line: &QbPosting| {
                let amount = render_dec(line.amount.normalized(), '.');
                (
                    date.clone(),
                    line.account.clone(),
                    amount,
                    line.date.clone(),
                )
            };
            txn.postings.iter().map(line).collect::<Vec<_>>()
        };
        journal.transactions.iter().flat_map(lines).collect()
    }

    fn two(checking: &str, savings: &str) -> QbJournal {
        let journal = import_text(&format!(
            "!Account\nNChecking\nTBank\n^\n!Type:Bank\n{checking}!Account\nNSavings\nTBank\n^\n\
             !Type:Bank\n{savings}"
        ));
        balanced(&journal);
        journal
    }

    #[test]
    fn halves_of_other_days_are_one_entry_with_both_dates() {
        let line = |date: &str, account: &str, amount: &str, own: Option<&str>| {
            let own = own.map(str::to_string);
            (
                date.to_string(),
                account.to_string(),
                amount.to_string(),
                own,
            )
        };
        let out = "D1/5/26\nT-200\nL[Savings]\n^\n";
        let back = "D1/7/26\nT200\nCX\nMIn\nL[Checking]\n^\n";
        let journal = two(out, back);
        assert_eq!(
            dated(&journal),
            [
                line("2026-01-05", "Checking", "-200", None),
                line("2026-01-05", "Savings", "200", Some("2026-01-07")),
            ]
        );
        let savings = &journal.transactions[0].postings[1];
        assert!(savings.reconciled && savings.notes().any(|note| note == "In"));
        assert!(journal.places.iter().any(|place| place.copy));

        // A line of a split, before or after the other half.
        let split = "D1/9/26\nT-250\nS[Savings]\n$-200\nSFood\n$-50\n^\n";
        assert_eq!(
            dated(&two(split, back))[1],
            line("2026-01-09", "Savings", "200", Some("2026-01-07"))
        );
    }

    #[test]
    fn each_half_goes_with_the_nearest_one_that_is_left() {
        let out = |day: u32| format!("D1/{day}/26\nT-50\nL[Savings]\n^\n");
        let back = |day: u32| format!("D1/{day}/26\nT50\nL[Checking]\n^\n");
        // A split has two lines for that.
        let line = "S[Savings]\n$-50\n";
        let split = format!("D1/2/26\nT-105\n{line}{line}SFood\n$-5\n^\n");
        assert_eq!(two(&split, &back(8).repeat(2)).transactions.len(), 1);
        // One of the same day is taken first, whatever is before it. The last of each
        // is by itself: one has no other half, and one is too late.
        let journal = two(
            &[out(2), out(9), out(16)].concat(),
            &[back(4), back(9), back(18)].concat(),
        );
        let own: Vec<Option<String>> = dated(&journal).into_iter().map(|line| line.3).collect();
        let day = |day: &str| Some(format!("2026-01-{day}"));
        assert_eq!(own, [None, day("04"), None, None, None, day("18")]);
        let journal = two(&out(2), &[back(8), back(4)].concat());
        assert_eq!(journal.transactions.len(), 2);
        assert_eq!(dated(&journal)[1].3.as_deref(), Some("2026-01-04"));
        // Another amount is another transfer.
        let other = back(4).replace("50", "51");
        assert_eq!(two(&out(2), &other).transactions.len(), 2);
    }

    /// A split isn't the other half of a split, so each needs one of the transfers.
    #[test]
    fn two_splits_share_the_transfers_of_a_day() {
        let plain = "D1/5/26\nT-50\nL[Savings]\n^\n";
        let other = "D1/5/26\nT50\nL[Checking]\n^\n";
        let back = "D1/9/26\nT55\nS[Checking]\n$50\nSSalary\n$5\n^\n";
        // Those of another day than both splits stay together.
        for (day, count) in [(5, 2), (2, 3)] {
            let out = format!("D1/{day}/26\nT-55\nS[Savings]\n$-50\nSFood\n$-5\n^\n");
            let journal = two(&format!("{out}{plain}"), &format!("{other}{back}"));
            assert_eq!(
                journal.transactions.len(),
                count,
                "{:#?}",
                journal.transactions
            );
            let splits = journal.transactions.iter();
            assert_eq!(splits.filter(|txn| txn.postings.len() == 3).count(), 2);
        }
    }

    /// The other half says the same in another way.
    #[test]
    fn a_name_or_an_amount_can_be_written_another_way() {
        let plain = "D1/5/26\nT-1,200.00\nL[Savings]\n^\n";
        let id = |journal: &QbJournal| journal.transactions[0].id.clone();
        let usual = two(plain, "D1/5/26\nT1200\nL[Checking]\n^\n");
        assert_eq!(usual.transactions.len(), 1);
        for back in [
            "[checking]",
            "[ Checking ]",
            "[Checking]/Home",
            "[CHECKING]",
        ] {
            let journal = two(plain, &format!("D1/5/26\nT1200\nL{back}\n^\n"));
            assert_eq!(journal.transactions.len(), 1, "{back}");
            assert_eq!(id(&journal), id(&usual), "{back}");
            assert!(!journal.sources.keys().any(|name| name == "checking"));
        }
        // What an earlier version made of such a name is still what its id is of.
        let one = |name: &str| {
            two(
                "D1/5/26\nT-5\nLFood\n^\n",
                &format!("D1/6/26\nT7\nL[{name}]\n^\n"),
            )
        };
        let ids =
            [one("Checking"), one("checking")].map(|journal| journal.transactions[1].id.clone());
        assert_ne!(ids[0], ids[1]);
        // With two accounts it can be, it is neither.
        let three = import_text(
            "!Account\nNJoint\nTBank\n^\n!Type:Bank\nD1/5/26\nT-5\nL[SAVINGS]\n^\n\
             !Account\nNSavings\nTBank\n^\n!Type:Bank\nD1/5/26\nT5\nLFood\n^\n\
             !Account\nNsavings\nTBank\n^\n!Type:Bank\nD1/5/26\nT5\nLFood\n^\n",
        );
        assert!(three.sources.contains_key("SAVINGS"), "{:?}", three.sources);
    }

    /// An account whose list is in two places of the file, and one that is only named.
    #[test]
    fn an_account_listed_twice_is_one() {
        let register = |name: &str, records: &str| {
            format!("!Account\nN{name}\nTBank\n^\n!Type:Bank\n{records}")
        };
        let journal = import_text(
            &[
                register("Checking", "D1/5/26\nT-50\nL[Savings]\n^\n"),
                register("Savings", "D1/5/26\nT50\nL[Checking]\n^\n"),
                register(
                    "Checking",
                    "D1/8/26\nT-60\nL[Savings]\n^\nD1/9/26\nT-1\nL[Closed]\n^\n",
                ),
                register("Savings", "D1/9/26\nT60\nL[Checking]\n^\n"),
                "!Type:Memorized\nKC\nT-50\nL[Savings]\n^\n".to_string(),
            ]
            .concat(),
        );
        assert_eq!(journal.transactions.len(), 3, "{:#?}", journal.transactions);
    }

    #[test]
    fn a_split_transfer_absorbs_its_plain_mirror() {
        let journal = import_text(
            "!Account\nNSavings\nTBank\n^\n!Type:Bank\nD1/5/26\nT60\nL[Checking]\n^\n\
             !Account\nNChecking\nTBank\n^\n!Type:Bank\nD1/5/26\nT-100\nS[Savings]\n$-60\nSFood\n$-40\n^\n",
        );
        assert_eq!(journal.transactions.len(), 1);
        assert_eq!(journal.transactions[0].postings.len(), 3);
        balanced(&journal);
    }

    /// Each side of a transfer can be a split, and then the longer one stays.
    #[test]
    fn a_split_of_one_line_is_the_other_side_of_a_split() {
        let one = "!Account\nNSavings\nTBank\n^\n!Type:Bank\nD1/5/26\nT60\nPSet aside\n\
            S[Checking]\nEHouse\n$60\n^\n";
        let split = "!Account\nNChecking\nTBank\n^\n!Type:Bank\nD1/5/26\nT-100\nS[Savings]\n\
            $-60\nSFood\n$-40\n^\n";
        let plain = "!Account\nNChecking\nTBank\n^\n!Type:Bank\nD1/5/26\nT-60\nL[Savings]\n^\n";
        let other =
            "!Account\nNChecking\nTBank\n^\n!Type:Bank\nD1/5/26\nT-60\nS[Savings]\n$-60\n^\n";
        for (text, lines) in [
            (format!("{one}{split}"), 3),
            (format!("{split}{one}"), 3),
            (format!("{one}{plain}"), 2),
            (format!("{plain}{one}"), 2),
            (format!("{one}{other}"), 2),
        ] {
            let journal = import_text(&text);
            let [txn] = journal.transactions.as_slice() else {
                panic!("{text}\n{:#?}", journal.transactions);
            };
            assert_eq!(txn.postings.len(), lines, "{text}");
            assert!(
                txn.postings
                    .iter()
                    .flat_map(QbPosting::notes)
                    .any(|n| n == "House")
            );
        }
        // Two longer ones can't be the sides of one transfer, so each goes with one
        // that can.
        let mirror = "!Account\nNSavings\nTBank\n^\n!Type:Bank\nD1/5/26\nT20\nS[Checking]\n\
            $60\nSFood\n$-40\n^\n";
        for last in [plain, other] {
            let four = import_text(&format!("{one}{mirror}{split}{last}"));
            assert_eq!(four.transactions.len(), 2, "{:#?}", four.transactions);
        }
        // Each is one side of one transfer.
        let two = import_text(&format!(
            "{one}{split}{}",
            split
                .split_once("Bank\nD")
                .map_or(String::new(), |(_, r)| format!("D{r}"))
        ));
        assert_eq!(two.transactions.len(), 2, "{:#?}", two.transactions);
    }

    /// `count` equal transfers to savings, `step` days apart, that each take `lag` days.
    fn regular(count: i64, step: i64, lag: i64) -> String {
        let records = |lag: i64, amount: &str, to: &str| -> String {
            (0..count)
                .map(|at| {
                    let day = add_days("2005-01-03", at * step + lag).replace('-', "/");
                    format!("D{day}\nT{amount}\nPSave\nL[{to}]\n^\n")
                })
                .collect()
        };
        format!(
            "!Account\nNChecking\nTBank\n^\n!Type:Bank\n{}\
             !Account\nNSavings\nTBank\n^\n!Type:Bank\n{}",
            records(0, "-100", "Savings"),
            records(lag, "100", "Checking")
        )
    }

    #[test]
    fn regular_transfers_that_take_days_are_each_there_once() {
        for (step, lag) in [
            (7, 1),
            (7, 4),
            (7, 5),
            (7, 6),
            (7, 8),
            (14, 8),
            (14, 10),
            (14, 13),
            (30, 14),
        ] {
            let journal = import_text(&regular(10, step, lag));
            let count = journal.transactions.len();
            assert_eq!(count, 10, "every {step} days, {lag} later");
            assert_eq!(held(&journal, "Checking"), dec("-1000"));
        }
        // Two of one day are one, so the first that was sent and the last that came are left.
        for step in [7, 14] {
            let journal = import_text(&regular(10, step, step));
            assert_eq!(journal.transactions.len(), 11, "every {step} days");
        }
        // Too far apart to be known for one.
        assert_eq!(import_text(&regular(10, 30, 15)).transactions.len(), 20);
    }

    /// Lines of splits that are left over look through every transfer that went
    /// together, and there can be many of both.
    #[test]
    fn many_splits_that_are_left_over_take_no_time() {
        let splits = |register: &str, to: &str, amount: i64| {
            let one = format!(
                "D1/3/05\nT{}\nPPay\nS[{to}]\n${amount}\nSSalary\n$1000\n^\n",
                1000 + amount
            );
            let text = one.repeat(2000);
            format!("!Account\nN{register}\nTBank\n^\n!Type:Bank\n{text}")
        };
        let text = [
            regular(3000, 1, 0),
            splits("Checking", "Savings", -100),
            splits("Savings", "Checking", 100),
        ]
        .concat();
        let journal = import_text(&text);
        balanced(&journal);
        let count = journal.transactions.len();
        assert!(
            (3000 + 4000 - 100..=3000 + 4000).contains(&count),
            "{count}"
        );
    }

    /// Splits have the transfers of one register, a few days before the other's.
    #[test]
    fn regular_lines_of_splits_each_take_their_own_half() {
        let text = regular(10, 14, 8).replace(
            "T-100\nPSave\nL[Savings]\n",
            "T900\nPPay\nS[Savings]\n$-100\nSSalary\n$1000\n",
        );
        let journal = import_text(&text);
        assert_eq!(journal.transactions.len(), 10);
        assert_eq!(held(&journal, "Savings"), dec("1000"));
    }

    #[test]
    fn identical_records_get_distinct_stable_ids() {
        let text = "!Type:Bank\nD1/5/26\nT-3\nPCoffee\n^\nD1/5/26\nT-3\nPCoffee\n^\n";
        let first = import_text(text);
        let again = import_text(text);
        assert_ne!(first.transactions[0].id, first.transactions[1].id);
        assert_eq!(first.transactions[0].id, again.transactions[0].id);
        assert_eq!(first.transactions[1].id, again.transactions[1].id);
    }

    #[test]
    fn investment_actions_carry_shares_and_cash() {
        let journal = import_text(
            "!Type:Security\nNACME Index Fund\nSACME\nTMutual Fund\n^\n\
             !Account\nNBrokerage\nTInvst\n^\n!Type:Invst\n\
             D1/5/26\nNBuy\nYACME Index Fund\nI15.00\nQ10\nO4.95\nT154.95\n^\n\
             D1/6/26\nNDiv\nYACME Index Fund\nT12.00\n^\n\
             D1/7/26\nNSellX\nYACME Index Fund\nQ5\nI20\nT100\nL[Checking]\n$100\n^\n\
             D1/8/26\nNReinvDiv\nYACME Index Fund\nI15\nQ0.2\nT3\n^\n\
             D1/9/26\nNStkSplit\nYACME Index Fund\nQ2\n^\n\
             D1/10/26\nNXIn\nT500\nL[Checking]\n^\n\
             D1/11/26\nNShrsIn\nYNO LIST CO\nQ3\n^\n",
        );
        balanced(&journal);
        let all: Vec<_> = journal.transactions.iter().map(legs).collect();
        let units = |txn: usize, posting: usize| {
            journal.transactions[txn].postings[posting]
                .units
                .clone()
                .map(|units| (units.commodity, units.quantity, units.price))
        };

        // A buy: shares at the price, the commission, and the cash paid.
        assert_eq!(
            all[0],
            vec![
                ("Brokerage:ACME Index Fund".to_string(), dec("150")),
                (COMMISSIONS.to_string(), dec("4.95")),
                ("Brokerage".to_string(), dec("-154.95")),
            ]
        );
        assert_eq!(
            units(0, 0),
            Some(("ACME".to_string(), dec("10"), Some(dec("15.00"))))
        );
        assert_eq!(journal.transactions[0].transaction_type, "Buy");
        // A dividend is cash.
        assert_eq!(
            all[1],
            vec![
                ("Brokerage".to_string(), dec("12")),
                ("Investment Income:Dividends".to_string(), dec("-12")),
            ]
        );
        assert_eq!(units(1, 0), None);
        // A sale through another account: proceeds there, shares out at the sale price.
        assert_eq!(
            all[2],
            vec![
                ("Checking".to_string(), dec("100")),
                ("Brokerage:ACME Index Fund".to_string(), dec("-100")),
            ]
        );
        assert_eq!(
            units(2, 1),
            Some(("ACME".to_string(), dec("-5"), Some(dec("20"))))
        );
        // A reinvested dividend: shares bought with the income.
        assert_eq!(
            all[3],
            vec![
                ("Brokerage:ACME Index Fund".to_string(), dec("3")),
                ("Investment Income:Dividends".to_string(), dec("-3")),
            ]
        );
        assert_eq!(
            units(3, 0),
            Some(("ACME".to_string(), dec("0.2"), Some(dec("15"))))
        );
        // A split moves no money and no units here.
        assert!(all[4].iter().all(|(_, amount)| amount.is_zero()));
        assert_eq!(
            all[5],
            vec![
                ("Brokerage".to_string(), dec("500")),
                ("Checking".to_string(), dec("-500")),
            ]
        );
        // Shares moved in with no price: units at no cost, and a security
        // with no list entry keeps its own name.
        assert_eq!(
            all[6],
            vec![
                ("Brokerage:NO LIST CO".to_string(), dec("0")),
                (OPENING_BALANCES.to_string(), dec("0")),
            ]
        );
        assert_eq!(
            units(6, 0),
            Some(("NO LIST CO".to_string(), dec("3"), None))
        );
    }

    #[test]
    fn an_investment_transfer_absorbs_the_bank_side() {
        let journal = import_text(
            "!Account\nNBrokerage\nTInvst\n^\n!Type:Invst\nD1/10/26\nNXIn\nT500\nL[Checking]\n^\n\
             !Account\nNChecking\nTBank\n^\n!Type:Bank\nD1/10/26\nT-500\nL[Brokerage]\n^\n",
        );
        assert_eq!(journal.transactions.len(), 1);
    }

    /// What the cash of Brokerage comes to after `records`.
    fn cash_after(records: &str) -> Dec {
        let journal = import_text(&format!(
            "!Account\nNBrokerage\nTInvst\n^\n!Type:Invst\n{records}"
        ));
        balanced(&journal);
        held(&journal, "Brokerage")
    }

    /// What `account` comes to in `journal`.
    fn held(journal: &QbJournal, account: &str) -> Dec {
        let lines = journal.transactions.iter().flat_map(|txn| &txn.postings);
        lines
            .filter(|line| line.account == account)
            .try_fold(Dec::zero(), |sum, line| sum.add(line.amount))
            .expect("sums")
    }

    #[test]
    fn income_with_a_minus_takes_money_back() {
        for action in [
            "Div", "IntInc", "CGLong", "CGMid", "CGShort", "MiscInc", "RtrnCap", "XIn",
        ] {
            let records = format!(
                "D1/5/26\nN{action}\nYAcme\nU50.00\nT50.00\n^\n\
                 D1/6/26\nN{action}\nYAcme\nU-10.00\nT-10.00\n^\n"
            );
            assert_eq!(cash_after(&records), dec("40"), "{action}");
        }
    }

    /// Its commission is more than the shares are worth.
    #[test]
    fn a_sale_that_costs_money_takes_it_from_the_cash() {
        let sale = "D1/5/26\nNSell\nYAcme\nI4.00\nQ1\nO10.00\nT-6.00\n^\n";
        let journal = import_text(&format!(
            "!Account\nNBrokerage\nTInvst\n^\n!Type:Invst\n{sale}"
        ));
        assert_eq!(
            legs(&journal.transactions[0]),
            vec![
                ("Brokerage".to_string(), dec("-6")),
                (COMMISSIONS.to_string(), dec("10")),
                ("Brokerage:Acme".to_string(), dec("-4")),
            ]
        );
        assert_eq!(cash_after(&sale.replace("Q1\n", "")), dec("-6"));
        // No sale is for less than nothing, so this minus isn't the money's.
        assert_eq!(
            cash_after("D1/5/26\nNSell\nYAcme\nI4.00\nQ-1\nT-4.00\n^\n"),
            dec("4")
        );
    }

    /// The other purchases and fees say what a minus is.
    #[test]
    fn a_fee_with_a_minus_is_what_the_rest_of_the_file_says() {
        for action in ["MiscExp", "MargInt"] {
            let fee = |amount: &str| format!("D1/6/26\nN{action}\nT{amount}\n^\n");
            let buy = |amount: &str| format!("D1/5/26\nNBuy\nYAcme\nI10.00\nQ10\nT{amount}\n^\n");
            for (records, cash) in [
                // Written without a sign, so a minus gives money back.
                (buy("100.00") + &fee("25.00") + &fee("-5.00"), "-120"),
                (buy("100.00") + &fee("-5.00"), "-95"),
                (fee("25.00") + &fee("30.00") + &fee("-5.00"), "-50"),
                // Written with the sign of the money.
                (buy("-100.00") + &fee("-25.00"), "-125"),
                (buy("-100.00") + &fee("-25.00") + &fee("5.00"), "-120"),
                (fee("-25.00"), "-25"),
            ] {
                assert_eq!(cash_after(&records), dec(cash), "{records}");
            }
        }
    }

    /// The other half of a transfer says which way it went.
    #[test]
    fn a_minus_is_what_the_other_half_of_the_transfer_says() {
        let books = |action: &str, amount: &str, bank: &str| {
            import_text(&format!(
                "!Account\nNBrokerage\nTInvst\n^\n!Type:Invst\n\
                 D1/5/26\nN{action}\nYAcme\nT{amount}\nL[Checking]\n$10.00\n^\n\
                 !Account\nNChecking\nTBank\n^\n!Type:Bank\n\
                 D1/5/26\nT{bank}\nPAcme\nL[Brokerage]\n^\n"
            ))
        };
        for (action, amount, bank) in [
            ("DivX", "-10.00", "-10.00"),
            ("RtrnCapX", "-10.00", "-10.00"),
            ("XIn", "-10.00", "10.00"),
            ("MiscExpX", "-10.00", "10.00"),
            ("MiscExpX", "-10.00", "-10.00"),
            ("MargIntX", "-10.00", "10.00"),
            ("XOut", "-10.00", "10.00"),
            ("XOut", "-10.00", "-10.00"),
        ] {
            let journal = books(action, amount, bank);
            let what = format!("{action} {amount} {bank}: {:#?}", journal.transactions);
            assert_eq!(journal.transactions.len(), 1, "{what}");
            assert_eq!(held(&journal, "Checking"), dec(bank), "{what}");
        }
    }

    /// `LFees|[Checking]`: what it was for, and the account that paid.
    #[test]
    fn a_fee_with_a_category_and_an_account_goes_from_the_one_to_the_other() {
        for (action, category, name, bank) in [
            ("MiscExpX", "Fees|[Checking]", "Fees", "-10.00"),
            ("MiscExpX", "Fees/Home|[Checking]", "Fees", "-10.00"),
            ("MiscExpX", "|[Checking]", "Investment Expenses", "-10.00"),
            ("MiscIncX", "Rent|[checking]/Home", "Rent", "10.00"),
        ] {
            let journal = import_text(&format!(
                "!Account\nNBrokerage\nTInvst\n^\n!Type:Invst\n\
                 D1/5/26\nN{action}\nYAcme\nT10.00\nL{category}\n$10.00\n^\n\
                 !Account\nNChecking\nTBank\n^\n!Type:Bank\n\
                 D1/5/26\nT{bank}\nPAcme\nL[Brokerage]\n^\n"
            ));
            let what = format!("{action} {category}: {:#?}", journal.transactions);
            assert_eq!(journal.transactions.len(), 1, "{what}");
            assert_eq!(held(&journal, "Checking"), dec(bank), "{what}");
            assert_eq!(
                held(&journal, name),
                dec(bank).neg().expect("fits"),
                "{what}"
            );
            let classes = |at: usize| journal.transactions[0].postings[at].class.as_deref();
            let has_class = classes(0).or(classes(1)) == Some("Home");
            assert_eq!(has_class, category.contains("Home"), "{what}");
        }
    }

    #[test]
    fn a_reinvestment_taken_back_takes_its_shares_back() {
        let reinvested = |fields: &str| {
            let journal = import_text(&format!(
                "!Account\nNBrokerage\nTInvst\n^\n!Type:Invst\n\
                 D1/5/26\nNReinvDiv\nYAcme\nI10.00\n{fields}^\n"
            ));
            let line = journal.transactions[0].postings[0].clone();
            (line.amount, line.units.map(|units| units.quantity))
        };
        assert_eq!(reinvested("Q-1\nT-10.00\n"), (dec("-10"), Some(dec("-1"))));
        // Shares come in, so the minus is that of the money that buys them.
        assert_eq!(reinvested("Q1\nT-10.00\n"), (dec("10"), Some(dec("1"))));
    }

    /// An import of the same file again finds the entry an earlier version wrote.
    #[test]
    fn a_minus_leaves_the_id_as_it_was() {
        let id = |amount: &str| {
            let journal = import_text(&format!(
                "!Account\nNBrokerage\nTInvst\n^\n!Type:Invst\n\
                 D1/5/26\nNDiv\nYAcme\nT{amount}\nPAcme\n^\n"
            ));
            journal.transactions[0].id.clone()
        };
        assert_eq!(id("-10.00"), id("10.00"));
    }

    #[test]
    fn an_unknown_action_keeps_its_amount_in_the_memo() {
        let journal = import_text("!Type:Invst\nD1/5/26\nNFrobnicate\nT7\n^\n");
        let txn = &journal.transactions[0];
        assert!(txn.postings.iter().all(|p| p.amount.is_zero()));
        let memo = txn.postings[0].memo.as_deref().unwrap_or("");
        assert!(memo.contains("Frobnicate") && memo.contains('7'), "{memo}");
    }

    #[test]
    fn refusals() {
        assert_eq!(
            parse_and_import("x.qif", b"!Type:Cat\nNFood\n^\n"),
            Err(QifError::NoTransactions)
        );
    }

    #[test]
    fn a_file_of_only_bad_records_says_what_is_wrong_with_each() {
        let journal = import_text("!Type:Bank\nT1\n^\nD1/5/26\nTx\n^\n");
        assert_eq!(journal.transactions, []);
        let problems = journal.problems.iter();
        let said: Vec<_> = problems
            .map(|p| (p.line, p.account.as_deref(), p.reason.to_string()))
            .collect();
        assert_eq!(
            said,
            [
                (2, Some("Checking"), "no date".to_string()),
                (5, Some("Checking"), "\"x\" isn't an amount".to_string()),
            ]
        );
    }

    #[test]
    fn problems_from_both_steps_come_in_file_order() {
        let huge = "9".repeat(38);
        let journal = import_text(&format!(
            "!Type:Bank\nD16/1/26\nT-5\nCX\n^\nD1/13/26\nT1\n^\nD1/14/26\nT1\n^\n\
             D1/15/26\nSFood\n${huge}\nSFood\n${huge}\n^\nT3\n^\n",
        ));
        assert_eq!(journal.transactions.len(), 2);
        let problems = journal.problems.iter();
        let said: Vec<_> = problems
            .map(|p| (p.line, p.reason.clone(), p.amount, p.reconciled))
            .collect();
        assert_eq!(
            said,
            [
                (
                    2,
                    ProblemReason::DateOrder {
                        value: "16/1/26".to_string(),
                        format: "%m/%d/%y".to_string(),
                    },
                    Some(dec("-5")),
                    true
                ),
                (12, ProblemReason::AmountOverflow, None, false),
                (18, ProblemReason::MissingDate, Some(dec("3")), false),
            ]
        );
    }

    #[test]
    fn leaving_out_one_side_of_a_transfer_keeps_the_other() {
        let journal = import_text(&MIRRORED.replacen("D1/5/26\nT200", "D1/5/26\nT2OO", 1));
        assert_eq!(journal.problems.len(), 1);
        assert_eq!(journal.transactions.len(), 2);
        balanced(&journal);
        let whole = import_text(MIRRORED);
        let id = |journal: &QbJournal| journal.transactions[0].id.clone();
        assert_eq!(id(&journal), id(&whole));
    }

    // -----------------------------------------------------------------------
    // What each name is
    // -----------------------------------------------------------------------

    /// `[Checking]` with `records`, then `[Savings]` with `savings`.
    fn two_accounts(records: &str, savings: &str) -> QbJournal {
        let journal = import_text(&format!(
            "!Account\nNChecking\nTBank\n^\n!Type:Bank\n{records}\
             !Account\nNSavings\nTBank\n^\n!Type:Bank\n{savings}"
        ));
        balanced(&journal);
        journal
    }

    fn is(journal: &QbJournal, name: &str) -> (SourceRole, SourceAccountKind, Option<CheckReason>) {
        let source = journal
            .sources
            .get(name)
            .unwrap_or_else(|| panic!("{name} is not in {:?}", journal.sources));
        (source.role, source.kind, source.check)
    }

    #[test]
    fn an_account_called_a_question_mark_is_not_a_missing_category() {
        let journal = two_accounts("D1/5/26\nT-1\nL?\n^\nD1/6/26\nT-2\nL[?]\n^\n", "");
        assert_eq!(legs(&journal.transactions[0])[1].0, "? (category)");
        assert_eq!(legs(&journal.transactions[1])[1].0, "?");
        assert_eq!(
            is(&journal, "? (category)"),
            (
                SourceRole::Category,
                SourceAccountKind::NoCategory,
                Some(CheckReason::NoCategory)
            )
        );
        assert_eq!(
            is(&journal, "?"),
            (
                SourceRole::TransferTarget,
                SourceAccountKind::Tracked,
                Some(CheckReason::NotInFile)
            )
        );
    }

    #[test]
    fn every_spelling_of_no_category_is_no_category() {
        let journal = import_text(
            "!Type:Bank\nD1/5/26\nT-1\n^\nD1/5/26\nT-2\nL?\n^\nD1/5/26\nT-3\nL(null)\n^\nD1/5/26\nT-4\nL[]\n^\n",
        );
        for name in [UNCATEGORIZED, "?", "(null)"] {
            assert_eq!(
                is(&journal, name).1,
                SourceAccountKind::NoCategory,
                "{name}"
            );
        }
        assert_eq!(legs(&journal.transactions[3])[1].0, UNCATEGORIZED);
    }

    #[test]
    fn the_first_self_transfer_opens_and_a_later_one_corrects() {
        let journal = two_accounts(
            "D1/1/26\nT1000\nPStarting\nL[Checking]\n^\nD3/1/26\nT-7\nPFix\nL[Checking]\n^\n",
            // Out of order, and named as an opening whenever it comes.
            "D2/1/26\nT5\nLPay\n^\nD6/1/26\nT50\nPopening balance\nL[Savings]\n^\nD1/1/26\nT9\nL[Savings]\n^\n",
        );
        let other: Vec<_> = journal
            .transactions
            .iter()
            .map(|t| legs(t)[1].0.clone())
            .collect();
        assert_eq!(
            other,
            [
                OPENING_BALANCES,
                ADJUSTMENTS,
                "Pay",
                OPENING_BALANCES,
                OPENING_BALANCES
            ]
        );
        assert_eq!(
            (
                is(&journal, OPENING_BALANCES).1,
                is(&journal, ADJUSTMENTS).1
            ),
            (
                SourceAccountKind::OpeningBalance,
                SourceAccountKind::Adjustment
            )
        );
        assert_eq!(
            journal.earlier_names,
            BTreeMap::from([(ADJUSTMENTS.to_string(), OPENING_BALANCES.to_string())])
        );
    }

    /// `count` moves of a different amount each from Checking to Savings,
    /// both sides under the category `Moved`, `days` apart.
    fn moved(count: u32, days: u32) -> (String, String) {
        let side = |sign: &str, days: u32| {
            (1..=count)
                .map(|n| format!("D{n}/{}/26\nT{sign}{n}0\nLMoved\n^\n", 20 + days))
                .collect()
        };
        (side("-", 0), side("", days))
    }

    #[test]
    fn a_category_whose_entries_pair_up_is_transfers() {
        let transfers = (
            SourceRole::Category,
            SourceAccountKind::Transfers,
            Some(CheckReason::LooksLikeTransfers),
        );
        let (out, back) = moved(4, 5);
        assert_eq!(is(&two_accounts(&out, &back), "Moved"), transfers);
        // One in five without a match is still 80%.
        let stray = "D9/1/26\nT-999\nLMoved\n^\n";
        assert_eq!(
            is(
                &two_accounts(
                    &format!("{out}{stray}{}", stray.replace("999", "998")),
                    &back
                ),
                "Moved"
            ),
            transfers
        );
        let more = stray.replace("999", "997");
        for (out, back) in [
            // Six days is too far, three strays too many, and one account
            // moves nothing to itself.
            moved(4, 6),
            (
                format!("{out}{stray}{}{more}", stray.replace("999", "998")),
                back.clone(),
            ),
            (format!("{out}{back}"), String::new()),
        ] {
            let kind = is(&two_accounts(&out, &back), "Moved").1;
            assert_ne!(kind, SourceAccountKind::Transfers, "{out}{back}");
        }
    }

    #[test]
    fn an_expense_as_big_as_a_named_transfer_is_still_an_expense() {
        let journal = two_accounts(
            "D1/5/26\nT-50\nL[Savings]\n^\nD2/5/26\nT-60\nL[Savings]\n^\n\
             D1/6/26\nT-50\nLRent\n^\nD2/6/26\nT-60\nLRent\n^\nD3/6/26\nT-60\nLRent\n^\n",
            "D1/5/26\nT50\nL[Checking]\n^\nD2/5/26\nT60\nL[Checking]\n^\n",
        );
        assert_eq!(
            is(&journal, "Rent"),
            (SourceRole::Category, SourceAccountKind::Expense, None)
        );
    }

    #[test]
    fn the_flag_beats_the_sign_and_a_name_only_adds_a_check() {
        let journal = import_text(
            "!Type:Cat\nNRefunds\nDMoney back\nT\nRSchedule C:Other\nE\n^\nNTransfer fees\nE\n^\n\
             !Type:Bank\n\
             D1/1/26\nT5\nLRefunds\n^\n\
             D1/1/26\nT-5\nLTransfer fees\n^\n\
             D1/1/26\nT-5\nLFood\n^\nD1/2/26\nT-5\nLFood\n^\nD1/3/26\nT-5\nLFood\n^\n\
             D1/1/26\nT9\nLSold\n^\nD1/2/26\nT9\nLSold\n^\nD1/3/26\nT-5\nLSold\n^\n\
             D1/1/26\nT9\nLPrize\n^\n",
        );
        use SourceAccountKind::{Expense, Income};
        let found = ["Refunds", "Transfer fees", "Food", "Sold", "Prize"].map(|name| {
            let (_, kind, check) = is(&journal, name);
            (kind, check)
        });
        assert_eq!(
            found,
            [
                (Expense, None),
                (Expense, Some(CheckReason::NameSuggestsOther)),
                (Expense, None),
                (Income, Some(CheckReason::MixedSigns)),
                (Income, Some(CheckReason::FewEntries)),
            ]
        );
        let refunds = &journal.sources["Refunds"];
        assert_eq!(refunds.description.as_deref(), Some("Money back"));
        assert!(refunds.tax_related);
        assert_eq!(refunds.tax_schedule.as_deref(), Some("Schedule C:Other"));
    }

    #[test]
    fn a_tag_list_says_when_a_colon_joins_two_tags() {
        let journal = import_text(
            "!Type:Class\nNRental:Unit 1\n^\n\
             !Type:Tag\nNAnn\n^\nNLake house\n^\nNRental\n^\nNUnit 1\n^\n\
             !Type:Bank\nD1/1/26\nT-5\nLFood/Ann:Lake house\n^\n\
             D1/1/26\nT-6\nLFood/Rental:Unit 1\n^\nD1/1/26\nT-7\nLFood/Ann:Bob\n^\n",
        );
        let classes: Vec<_> = journal
            .transactions
            .iter()
            .map(|txn| {
                let posting = &txn.postings[1];
                let more = posting.more_classes.iter().map(String::as_str);
                posting
                    .class
                    .as_deref()
                    .into_iter()
                    .chain(more)
                    .collect::<Vec<_>>()
            })
            .collect();
        assert_eq!(
            classes,
            [
                vec!["Ann", "Lake house"],
                vec!["Rental:Unit 1"],
                vec!["Ann:Bob"]
            ]
        );
    }

    // -----------------------------------------------------------------------
    // Marks
    // -----------------------------------------------------------------------

    /// The entry's mark, then each line's own mark and whether it is
    /// reconciled.
    fn marks(txn: &QbTransaction) -> (ImportStatus, Vec<(Option<ImportStatus>, bool)>) {
        let lines = txn.postings.iter();
        (
            txn.status,
            lines.map(|p| (p.status, p.reconciled)).collect(),
        )
    }

    #[test]
    fn each_side_of_a_transfer_keeps_its_own_mark() {
        use ImportStatus::{Cleared, Pending, Unmarked};
        for (out, back, entry, lines) in [
            // They agree on hledger's mark, whether or not both are reconciled.
            ("X", "R", Cleared, [(None, true), (None, true)]),
            ("X", "*", Cleared, [(None, true), (None, false)]),
            ("c", "X", Cleared, [(None, false), (None, true)]),
            ("", "", Unmarked, [(None, false), (None, false)]),
            // They don't.
            (
                "X",
                "",
                Unmarked,
                [(Some(Cleared), true), (Some(Unmarked), false)],
            ),
            (
                "",
                "X",
                Unmarked,
                [(Some(Unmarked), false), (Some(Cleared), true)],
            ),
            (
                "!",
                "*",
                Unmarked,
                [(Some(Pending), false), (Some(Cleared), false)],
            ),
        ] {
            let journal = two_accounts(
                &format!("D1/5/26\nT-20\nC{out}\nL[Savings]\n^\n"),
                &format!("D1/5/26\nT20\nC{back}\nL[Checking]\n^\n"),
            );
            assert_eq!(journal.transactions.len(), 1);
            assert_eq!(
                marks(&journal.transactions[0]),
                (entry, lines.to_vec()),
                "{out:?} and {back:?}"
            );
        }
    }

    #[test]
    fn a_transfer_with_no_second_copy_claims_nothing_about_the_other_side() {
        let journal = two_accounts("D1/5/26\nT-20\nCX\nL[Savings]\n^\n", "");
        assert_eq!(
            marks(&journal.transactions[0]),
            (ImportStatus::Cleared, vec![(None, true), (None, false)])
        );
    }

    #[test]
    fn a_split_marks_only_the_lines_that_are_accounts() {
        use ImportStatus::{Cleared, Unmarked};
        let out = "D1/5/26\nT-100\nCX\nSFood\n$-40\nS[Savings]\n$-60\n^\n";
        let journal = two_accounts(out, "D1/5/26\nT60\nL[Checking]\n^\n");
        assert_eq!(
            marks(&journal.transactions[0]),
            (
                Unmarked,
                vec![
                    (Some(Cleared), true),
                    (None, false),
                    (Some(Unmarked), false)
                ]
            )
        );
        // An ordinary entry's category is never reconciled.
        let journal = import_text("!Type:Bank\nD1/5/26\nT-1\nCX\nLFood\n^\n");
        assert_eq!(
            marks(&journal.transactions[0]),
            (Cleared, vec![(None, true), (None, false)])
        );
    }

    #[test]
    fn a_holding_and_its_cash_are_one_account_to_the_statement() {
        let journal = import_text("!Type:Invst\nD1/5/26\nNBuy\nYACME\nI1\nQ5\nT5\nCX\n^\n");
        assert_eq!(
            marks(&journal.transactions[0]),
            (ImportStatus::Cleared, vec![(None, true), (None, true)])
        );
    }

    #[test]
    fn a_mark_with_no_line_of_its_own_is_listed() {
        // The dividend goes straight to checking, so the brokerage account
        // holds nothing of it. The bank's own record says what cleared there.
        let paid_out = |bank: &str| {
            import_text(&format!(
                "!Account\nNBrokerage\nTInvst\n^\n!Type:Invst\n\
                 D1/5/26\nNDivX\nYACME\nT12\nCX\nL[Checking]\n$12\n^\n\
                 D1/6/26\nNDiv\nYACME\nT3\nCX\n^\n\
                 !Account\nNChecking\nTBank\n^\n!Type:Bank\n{bank}"
            ))
        };
        let expected = [UnplacedMark {
            line: 6,
            account: "Brokerage".into(),
            date: "2026-01-05".into(),
        }];
        let alone = paid_out("");
        assert_eq!(alone.unplaced_marks, expected);
        assert_eq!(
            marks(&alone.transactions[0]),
            (ImportStatus::Cleared, vec![(None, false), (None, false)])
        );
        let both = paid_out("D1/5/26\nT12\nCX\nL[Brokerage]\n^\n");
        assert_eq!(both.unplaced_marks, expected);
        assert_eq!(
            marks(&both.transactions[0]).1[0],
            (None, true),
            "checking's own"
        );
    }

    #[test]
    fn the_dropped_copy_leaves_its_notes_and_number_behind() {
        let notes = |out: &str, back: &str| {
            let journal = two_accounts(
                &format!("D1/5/26\nT-20\n{out}L[Savings]\n^\n"),
                &format!("D1/5/26\nT20\n{back}L[Checking]\n^\n"),
            );
            assert_eq!(journal.transactions.len(), 1);
            let lines = journal.transactions[0].postings.iter();
            lines
                .map(|p| {
                    p.memo
                        .iter()
                        .chain(&p.more_notes)
                        .cloned()
                        .collect::<Vec<_>>()
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(
            notes("MFor the roof\nN12\n", "MFrom Ann\nmand Bob\nN88\n"),
            [vec!["For the roof"], vec!["From Ann", "and Bob", "No. 88"]]
        );
        assert_eq!(notes("", "MFrom Ann\n"), [vec![], vec!["From Ann"]]);
        // What both say is said once.
        let same = "MRoof\nN12\n";
        assert_eq!(notes(same, same), [vec!["Roof"], vec![]]);
    }

    #[test]
    fn a_split_line_takes_the_other_copys_note() {
        let journal = two_accounts(
            "D1/5/26\nT-100\nSFood\n$-40\nS[Savings]\nEMonthly\n$-60\n^\n",
            "D1/5/26\nT60\nMHoliday fund\nL[Checking]\n^\n",
        );
        let posting = &journal.transactions[0].postings[2];
        assert_eq!(posting.memo.as_deref(), Some("Monthly"));
        assert_eq!(posting.more_notes, ["Holiday fund"]);
    }

    #[test]
    fn a_split_records_own_class_is_kept() {
        let classes = |own: &str, splits: &str| -> Vec<Vec<String>> {
            let file = format!("!Type:Bank\nD1/5/26\nT-3\n{own}\n{splits}\n^\n");
            let journal = parse_and_import("x.qif", file.as_bytes()).expect("imports");
            journal.transactions[0]
                .postings
                .iter()
                .map(|p| p.classes().map(str::to_string).collect())
                .collect()
        };
        let none: Vec<String> = Vec::new();
        let lake = vec!["Lake".to_string()];
        assert_eq!(
            classes("LBooks/Lake", "SDining\n$-1\nSBooks\n$-2"),
            [none.clone(), none.clone(), lake.clone()],
            "on the split in the same category"
        );
        assert_eq!(
            classes("LBooks/Lake", "SBooks/Lake\n$-1\nSBooks\n$-2"),
            [none.clone(), lake.clone(), none.clone()],
            "already said"
        );
        assert_eq!(
            classes("LOther/Lake", "SDining/Kids\n$-1\nSBooks\n$-2"),
            [none.clone(), vec!["Kids".to_string()], lake.clone()],
            "on the splits with no class"
        );
        assert_eq!(
            classes("LOther/Lake", "SDining/Kids\n$-3"),
            [lake, vec!["Kids".to_string()]],
            "on the account's own line"
        );
    }

    #[test]
    fn a_dropped_copys_class_is_kept() {
        let journal = two_accounts(
            "D1/5/26\nT-20\nL[Savings]/Lake\n^\n",
            "D1/5/26\nT20\nL[Checking]/Lake\n^\n",
        );
        let classes = |journal: &QbJournal| {
            let lines = journal.transactions[0].postings.iter();
            lines
                .map(|p| p.classes().map(str::to_string).collect())
                .collect::<Vec<Vec<_>>>()
        };
        assert_eq!(classes(&journal), [vec![], vec!["Lake"]], "said once");
        let journal = two_accounts(
            "D1/5/26\nT-20\nL[Savings]\n^\n",
            "D1/5/26\nT20\nL[Checking]/Lake\n^\n",
        );
        assert_eq!(classes(&journal), [vec![], vec!["Lake"]]);
    }

    #[test]
    fn a_note_goes_on_below_a_line_that_looks_like_an_amount() {
        let journal =
            import_text("!Type:Bank\nD1/5/26\nT-9\nMCall Ann\nTell her\nabout the roof\n^\n");
        let posting = &journal.transactions[0].postings[0];
        assert_eq!(posting.memo.as_deref(), Some("Call Ann"));
        assert_eq!(posting.more_notes, ["Tell her", "about the roof"]);
        assert_eq!(journal.ignored, []);
    }

    #[test]
    fn a_byte_order_mark_in_a_windows_file_hides_no_note() {
        let mut bytes = b"!Type:Bank\nD1/5/26\nT-9\nPCaf\xe9\n".to_vec();
        bytes.extend_from_slice(b"\xef\xbb\xbfMTwo coffees\n^\n");
        let journal = parse_and_import("x.qif", &bytes).expect("imports");
        let posting = &journal.transactions[0].postings[0];
        assert_eq!(posting.more_notes, ["Two coffees"]);
    }

    #[test]
    fn every_record_says_which_entry_it_went_into() {
        let journal = import_text(MIRRORED);
        let placed: Vec<_> = journal
            .places
            .iter()
            .map(|place| {
                let at = journal.transactions.iter().position(|t| t.id == place.id);
                (place.line, at, place.copy)
            })
            .collect();
        assert_eq!(
            placed,
            [
                (6, Some(0), false),
                (11, Some(1), false),
                (21, Some(0), true),
                (26, Some(1), true)
            ]
        );
    }

    #[test]
    fn an_account_says_its_last_statements_balance() {
        let journal = import_text(
            "!Option:AutoSwitch\n!Account\nNChecking\nTBank\n^\n!Clear:AutoSwitch\n\
             !Account\nNChecking\nTBank\n/16/1/26\n$1,234.50\n^\n\
             !Type:Bank\nD16/1/26\nT-5\nLFood\n^\n",
        );
        let stated = journal.sources["Checking"].stated.as_ref();
        assert_eq!(
            stated,
            Some(&StatedBalance {
                date: "2026-01-16".to_string(),
                amount: dec("1234.50"),
            })
        );
        assert_eq!(journal.sources["Food"].stated, None);
    }

    /// `text` with each of its problems given `date` and `amount`.
    fn fixed(text: &str, date: Option<&str>, amount: Option<&str>) -> QbJournal {
        let read = |fixes: &[RecordFix]| {
            parse_and_import_with("Checking.qif", text.as_bytes(), fixes).expect("imports")
        };
        let fix = |problem: &ImportProblem| RecordFix {
            line: problem.line,
            date: date.map(str::to_string),
            amount: amount.map(str::to_string),
        };
        let fixes: Vec<RecordFix> = read(&[]).problems.iter().map(fix).collect();
        assert!(!fixes.is_empty(), "nothing to fix in {text}");
        read(&fixes)
    }

    #[test]
    fn a_fix_stands_in_for_what_cant_be_read() {
        let good = "D1/13/26\nT1\n^\nD1/14/26\nT1\n^\nD1/15/26\nT1\n^\n";
        for (record, date, amount) in [
            ("T-5\nPAnn\n", Some("2026-01-05"), None),
            ("Dlast week\nT-5\nPAnn\n", Some("2026-01-05"), None),
            ("D16/1/26\nT-5\nPAnn\n", Some("2026-01-05"), None),
            ("D1/5/26\nPAnn\n", None, Some("-5")),
            ("D1/5/26\nTfive\nPAnn\n", None, Some("-5")),
            ("D1/5/26\nT-5\nPAnn\nSFood\n$five\n", None, Some("-5")),
            ("Dx\nTy\nPAnn\n", Some("2026-01-05"), Some("-5")),
        ] {
            let journal = fixed(&format!("!Type:Bank\n{good}{record}^\n"), date, amount);
            assert_eq!(journal.problems, [], "{record}");
            let txn = &journal.transactions[3];
            assert_eq!(txn.date, "2026-01-05", "{record}");
            assert_eq!(txn.postings[0].amount, dec("-5"), "{record}");
            assert_eq!(txn.name.as_deref(), Some("Ann"));
        }
    }

    #[test]
    fn half_a_fix_leaves_the_other_half_to_be_asked() {
        let journal = fixed("!Type:Bank\nDx\nTy\n^\n", Some("2026-01-05"), None);
        let reasons: Vec<_> = journal.problems.iter().map(|p| p.reason.clone()).collect();
        assert_eq!(
            reasons,
            [ProblemReason::UnreadableAmount {
                value: "y".to_string()
            }]
        );
    }

    #[test]
    fn the_ambiguity_flag_reaches_the_journal() {
        let journal = import_text("!Type:Bank\nD01/02/2026\nT1\n^\nD02/03/2026\nT1\n^\n");
        assert!(journal.date_format.ambiguous);
        assert_eq!(journal.transactions[0].date, "2026-01-02");
    }

    proptest::proptest! {
        /// Whatever records a register holds, every imported transaction
        /// balances and every id is unique.
        #[test]
        fn imports_always_balance_with_unique_ids(
            lines in proptest::collection::vec(
                proptest::prop_oneof![
                    proptest::strategy::Just("D1/5/26".to_string()),
                    "T-?[0-9]{1,5}(\\.[0-9]{2})?",
                    "\\$-?[0-9]{1,4}",
                    "L(\\[(Checking|Savings)\\]|Food|Home/Kids)?",
                    "S(\\[(Checking|Savings)\\]|Food)?",
                    "N(Buy|SellX|Div|XIn|Cash|Bogus)",
                    "PCoffee",
                    proptest::strategy::Just("^".to_string()),
                ],
                0..80,
            )
        ) {
            let text = format!(
                "!Account\nNChecking\nTBank\n^\n!Type:Bank\n{body}\n^\n!Account\nNSavings\nTInvst\n^\n!Type:Invst\n{body}\n^\n",
                body = lines.join("\n")
            );
            if let Ok(journal) = parse_and_import("x.qif", text.as_bytes()) {
                let ids: HashSet<_> = journal.transactions.iter().map(|t| t.id.clone()).collect();
                proptest::prop_assert_eq!(ids.len(), journal.transactions.len());
                for txn in &journal.transactions {
                    let sum = txn.postings.iter().try_fold(Dec::zero(), |sum, p| sum.add(p.amount));
                    proptest::prop_assert!(sum.is_ok_and(|sum| sum.is_zero()));
                }
            }
        }
    }
}
