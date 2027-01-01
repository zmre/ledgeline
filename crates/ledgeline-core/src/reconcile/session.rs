//! What a person ticks against one statement: the entries that could be on it,
//! and where its balance starts.
//!
//! [`Session::of`] works everything out from the journal, and finishing works
//! it out again ([`super::finish`]), so nothing a page sent is taken on trust.

use super::checkpoint::{Checkpoint, Checkpoints, OwnTag, covers, quantity_in};
use super::periods::status;
use super::words::{self, Money};
use crate::assert_rules::today_utc;
use crate::assertions::{AssertionFailure, effective_date};
use crate::decimal::Dec;
use crate::edit::{EditError, Fingerprint};
use crate::model::{Commodity, Journal, Posting, Status, Transaction};
use crate::parse::normalize_date;
use crate::reimport::{ID_TAG, ids_of};
use crate::reports::account_types::is_category;
use crate::reports::periods::add_days;
use crate::reports::{AccountType, account_decls_from, declared_types, resolve_account_type};
use std::collections::{HashMap, HashSet};
use thiserror::Error;

/// How long after a statement's day an entry is still offered beside it: banks
/// and people date the same payment a few days apart.
pub const DAYS_AFTER: i64 = 7;

/// Why a statement can't be reconciled as asked. Each message is for the
/// person doing it.
#[derive(Debug, Error)]
pub enum ReconcileError {
    #[error("{0:?} is not a date; write it as 2026-03-31")]
    BadDate(String),
    #[error(
        "{} hasn't come yet, so no statement can end on it. Check the year",
        words::date(.0)
    )]
    NotYet(String),
    #[error("{account} has nothing in it by {}", words::date(.date))]
    Empty { account: String, date: String },
    #[error(
        "{} is already reconciled through {}. Pick a later statement, or reopen that one",
        words::name(.account),
        words::date(.through)
    )]
    AlreadyReconciled { account: String, through: String },
    #[error("{} has no reconciled statement of {}", words::name(.account), words::date(.date))]
    NoSuchPeriod { account: String, date: String },
    #[error(
        "only the newest statement can be reopened or removed, and {} is reconciled through {}",
        words::name(.account),
        words::date(.newest)
    )]
    NotNewest { account: String, newest: String },
    #[error("{0} has statements of its own, so {1} has to be reconciled without its subaccounts")]
    SubaccountReconciled(String, String),
    #[error("{account} holds {commodity} at a cost, and a statement balance records money")]
    Units { account: String, commodity: String },
    /// Something it was worked out from has changed since.
    #[error("your books have changed since this statement was opened, so nothing was written")]
    Changed,
    /// Not on the statement, or dated after it.
    #[error(
        "{} is dated after the statement. Change its date to {} or earlier, or leave it for the \
         next one",
        .0,
        words::date(.1)
    )]
    DatedAfter(String, String),
    #[error("it doesn't match yet: your statement and the entries you ticked are {0} apart")]
    Difference(String),
    /// An entry that would need a mark or a tag is not one the app can edit.
    #[error("{entry} can't be changed here: {why}")]
    Locked { entry: String, why: Locked },
    /// What was about to be written would not have been true.
    #[error("nothing was written: {0}")]
    Refused(String),
    /// A balance the journal gives that was right would not be.
    #[error("nothing was written: {}", no_longer_right(.0))]
    Balance(Box<AssertionFailure>),
    #[error(transparent)]
    Edit(#[from] EditError),
}

pub(crate) fn no_longer_right(failure: &AssertionFailure) -> String {
    format!(
        "the balance your journal gives for {} on {} would no longer be right, and hledger would \
         refuse to open it",
        words::name(&failure.account.0),
        words::date(&failure.transaction_date)
    )
}

impl From<crate::DecError> for ReconcileError {
    fn from(error: crate::DecError) -> Self {
        Self::Edit(error.into())
    }
}

/// Why an entry can be ticked but not marked or tagged.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Error, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Locked {
    #[error("it comes from a CSV file your journal includes")]
    Csv,
    #[error("it is in a file outside your journal's folder")]
    OutsideFolder,
    #[error("this journal is open for reading only")]
    ReadOnly,
}

/// One statement to reconcile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ask {
    pub account: String,
    pub commodity: Commodity,
    /// The statement's date.
    pub date: String,
    /// Whether the statement covers the account's subaccounts. `None`: as the
    /// statement before it did, else yes when there is money in one.
    pub inclusive: Option<bool>,
}

/// Where a line belongs on the page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Group {
    /// Left off an earlier statement as `outstanding:`.
    Waiting,
    /// Dated in an earlier statement's period and never reconciled.
    Older,
    /// This statement's.
    Current,
    /// Dated just after the statement. Not on it unless its date is changed.
    After,
}

/// One posting that could be on the statement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// What a tick is kept under. It stays the same while the entry's date,
    /// payee, account and amount do, wherever the entry moves to.
    pub id: String,
    /// Its place in [`Journal::transactions`], and the posting's in it.
    pub position: usize,
    pub posting: usize,
    /// The day it counts on.
    pub date: String,
    pub quantity: Dec,
    pub group: Group,
    /// Ticked to begin with.
    pub ticked: bool,
    /// What hledger counts it as.
    pub status: Status,
    /// Its entry was written from the bank's own list.
    pub from_bank: bool,
    pub locked: Option<Locked>,
    /// What its own tags say already.
    pub(super) own: OwnTag,
    /// What the rule will say of it on this statement if nothing is tagged.
    pub on: bool,
}

/// The statement before.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Previous {
    pub date: String,
    /// The balance it showed. `None` when the tag isn't a number, or when it
    /// was a statement of something else (a parent account's).
    pub statement: Option<Dec>,
}

/// One statement, ready to tick.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    pub account: String,
    pub commodity: Commodity,
    pub date: String,
    pub inclusive: bool,
    /// A liability: its statement says what is owed, as a positive number.
    pub owed: bool,
    pub previous: Option<Previous>,
    /// What is on the statement before, added up again today. When that isn't
    /// what [`Previous::statement`] says, something in it has changed.
    pub opening: Dec,
    /// In the order of their dates, and in journal order within a day.
    pub rows: Vec<Row>,
    /// Stands for everything finishing depends on.
    pub revision: String,
}

impl Session {
    /// The session for `ask`. `locked` says why an entry can't be edited.
    ///
    /// # Errors
    /// [`ReconcileError`] when there is no such statement to reconcile.
    pub fn of(
        journal: &Journal,
        ask: &Ask,
        locked: &dyn Fn(&Transaction) -> Option<Locked>,
    ) -> Result<Self, ReconcileError> {
        let date = iso(&ask.date)?;
        let account = ask.account.as_str();
        let checkpoints = Checkpoints::find(journal);
        let previous = checkpoints.latest(account, &ask.commodity);
        if let Some(previous) = previous
            && previous.date >= date
        {
            return Err(ReconcileError::AlreadyReconciled {
                account: account.to_string(),
                through: previous.date.clone(),
            });
        }
        let below = Below::of(journal, &checkpoints, account, &ask.commodity);
        let inclusive = ask.inclusive.unwrap_or_else(|| match previous {
            Some(previous) if previous.account.0 == account => previous.inclusive,
            _ => below.money && below.reconciled.is_none(),
        });
        if inclusive && let Some(own) = below.reconciled {
            return Err(ReconcileError::SubaccountReconciled(
                own,
                words::name(account).to_string(),
            ));
        }
        let mut session = Self {
            account: account.to_string(),
            commodity: ask.commodity.clone(),
            inclusive,
            owed: is_owed(journal, account),
            previous: previous.map(|previous| Previous {
                date: previous.date.clone(),
                statement: previous
                    .statement
                    .filter(|_| previous.account.0 == account && previous.inclusive == inclusive),
            }),
            opening: Dec::zero(),
            rows: Vec::new(),
            revision: String::new(),
            date,
        };
        let any = session.collect(journal, &checkpoints, previous, locked)?;
        // A parent's statement says nothing of whether this one exists.
        if !any && previous.is_none_or(|previous| previous.account.0 != account) {
            return Err(ReconcileError::Empty {
                account: session.account,
                date: session.date,
            });
        }
        session.revision = session.token();
        Ok(session)
    }

    /// Fill in the rows and the opening balance, and say whether anything is
    /// in the account by the statement's day.
    fn collect(
        &mut self,
        journal: &Journal,
        checkpoints: &Checkpoints,
        previous: Option<&Checkpoint>,
        locked: &dyn Fn(&Transaction) -> Option<Locked>,
    ) -> Result<bool, ReconcileError> {
        let mut any = false;
        let last = add_days(&self.date, DAYS_AFTER);
        let mut seen: HashMap<String, usize> = HashMap::new();
        for (position, txn) in journal.transactions.iter().enumerate() {
            for (at, posting) in txn.postings.iter().enumerate() {
                if posting.generated.is_some()
                    || !covers(&self.account, self.inclusive, &posting.account.0)
                {
                    continue;
                }
                let quantity = quantity_in(posting, &self.commodity)?;
                if quantity.is_zero() {
                    continue;
                }
                if posting
                    .amounts
                    .iter()
                    .any(|amount| amount.commodity == self.commodity && amount.lot.is_some())
                {
                    return Err(ReconcileError::Units {
                        account: posting.account.0.clone(),
                        commodity: self.commodity.0.clone(),
                    });
                }
                let on = checkpoints.on_from(txn, posting, &self.commodity);
                let reconciled = previous.is_some_and(|previous| {
                    covers(&previous.account.0, previous.inclusive, &posting.account.0)
                        && on.as_deref().is_some_and(|on| on <= previous.date.as_str())
                });
                if reconciled {
                    self.opening = self.opening.add(quantity)?;
                    any = true;
                    continue;
                }
                let own = OwnTag::of(posting);
                let date = effective_date(txn, posting);
                let tagged = matches!(&own, OwnTag::Reconciled(on) if *on <= self.date);
                let group = if date > self.date.as_str() && !tagged {
                    Group::After
                } else if own == OwnTag::Outstanding
                    && previous.is_none_or(|previous| date <= previous.date.as_str())
                {
                    Group::Waiting
                } else if previous.is_some_and(|previous| date <= previous.date.as_str()) {
                    Group::Older
                } else {
                    Group::Current
                };
                if group == Group::After && date > last.as_str() {
                    continue;
                }
                any |= group != Group::After;
                let status = status(txn, posting);
                self.rows.push(Row {
                    id: row_id(txn, posting, date, quantity, &mut seen),
                    position,
                    posting: at,
                    date: date.to_string(),
                    quantity,
                    group,
                    ticked: tagged
                        || (group == Group::Current
                            && own == OwnTag::None
                            && status == Status::Cleared),
                    status,
                    from_bank: !ids_of(txn, ID_TAG).is_empty(),
                    locked: locked(txn),
                    own,
                    on: on.is_some_and(|on| on <= self.date),
                });
            }
        }
        self.rows
            .sort_by(|a, b| a.date.cmp(&b.date).then(a.position.cmp(&b.position)));
        Ok(any)
    }

    /// The rows that begin ticked.
    #[must_use]
    pub fn suggested(&self) -> HashSet<String> {
        self.rows
            .iter()
            .filter(|row| row.ticked)
            .map(|row| row.id.clone())
            .collect()
    }

    /// What `ticked` leaves between `statement` and the books: zero when they
    /// match. Rows dated after the statement never count.
    ///
    /// # Errors
    /// [`crate::DecError`] when a sum overflows.
    pub fn difference(
        &self,
        statement: Dec,
        ticked: &HashSet<String>,
    ) -> Result<Dec, crate::DecError> {
        let on = self
            .rows
            .iter()
            .filter(|row| row.group != Group::After && ticked.contains(&row.id))
            .try_fold(self.opening, |sum, row| sum.add(row.quantity))?;
        statement.sub(on)
    }

    fn token(&self) -> String {
        use std::fmt::Write as _;
        let mut all = format!(
            "{}|{}|{}|{}|{:?}|{:?}\n",
            self.account,
            self.commodity.0,
            self.date,
            self.inclusive,
            self.previous,
            self.opening.normalized(),
        );
        for row in &self.rows {
            let _ = writeln!(
                all,
                "{} {:?} {:?} {:?} {:?} {}",
                row.id, row.group, row.status, row.own, row.locked, row.on
            );
        }
        Fingerprint::of_bytes(all.as_bytes()).token()
    }
}

/// `date` as `YYYY-MM-DD`.
pub(super) fn iso(date: &str) -> Result<String, ReconcileError> {
    normalize_date(date, None).map_err(|_| ReconcileError::BadDate(date.to_string()))
}

/// The day it is where it is latest: no one's today is after it. For callers
/// that don't know the person's own.
#[must_use]
pub fn latest_today() -> String {
    add_days(&today_utc(), 1)
}

/// Refuse a statement that ends after `today`. A year typed wrong would close
/// everything until then.
///
/// # Errors
/// [`ReconcileError::NotYet`], and [`ReconcileError::BadDate`].
pub fn has_come(date: &str, today: &str) -> Result<(), ReconcileError> {
    let date = iso(date)?;
    if date.as_str() > today {
        return Err(ReconcileError::NotYet(date));
    }
    Ok(())
}

/// Whether what `account` holds is owed.
#[must_use]
pub fn is_owed(journal: &Journal, account: &str) -> bool {
    let declared = declared_types(&account_decls_from(&journal.accounts));
    is_category(
        resolve_account_type(account, &declared),
        AccountType::Liability,
    )
}

/// `entry` as a message names it: “Corner Shop” on Mar 12, 2026.
pub(super) fn named(txn: &Transaction) -> String {
    format!("“{}” on {}", txn.description, words::date(&txn.date))
}

/// `off` without its sign, as the journal writes amounts.
pub(super) fn apart(journal: &Journal, commodity: &Commodity, off: Dec) -> String {
    let size = if off.mantissa < 0 {
        Dec::zero().sub(off).unwrap_or(off)
    } else {
        off
    };
    Money::of(journal, commodity).show(size)
}

fn row_id(
    txn: &Transaction,
    posting: &Posting,
    date: &str,
    quantity: Dec,
    seen: &mut HashMap<String, usize>,
) -> String {
    let quantity = quantity.normalized();
    let what = format!(
        "{date}\u{0}{}\u{0}{}\u{0}{}\u{0}{}\u{0}{}",
        txn.code, txn.description, posting.account.0, quantity.mantissa, quantity.places
    );
    let id = Fingerprint::of_bytes(what.as_bytes()).token();
    // Two that say the same are told apart by their order.
    let count = seen.entry(id.clone()).or_default();
    *count += 1;
    if *count == 1 {
        id
    } else {
        format!("{id}{TWIN}{count}")
    }
}

/// Between what entries say and which of those saying the same one is.
const TWIN: char = '#';

/// The part of a [`Row::id`] that entries saying the same share.
pub(super) fn alike(id: &str) -> &str {
    id.split_once(TWIN).map_or(id, |(same, _)| same)
}

/// What is in the subaccounts.
struct Below {
    /// One of them moves the commodity.
    money: bool,
    /// One that has a statement of its own.
    reconciled: Option<String>,
}

impl Below {
    fn of(
        journal: &Journal,
        checkpoints: &Checkpoints,
        account: &str,
        commodity: &Commodity,
    ) -> Self {
        let under = |name: &str| name != account && covers(account, true, name);
        Self {
            money: journal
                .transactions
                .iter()
                .flat_map(|txn| &txn.postings)
                .any(|posting| {
                    posting.generated.is_none()
                        && under(&posting.account.0)
                        && posting
                            .amounts
                            .iter()
                            .any(|amount| amount.commodity == *commodity)
                }),
            reconciled: checkpoints
                .all()
                .iter()
                .find(|checkpoint| {
                    checkpoint.commodity == *commodity && under(&checkpoint.account.0)
                })
                .map(|checkpoint| checkpoint.account.0.clone()),
        }
    }
}
