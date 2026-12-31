//! What a difference could be.
//!
//! The statement and the ticked entries are `d` apart. Each idea here is
//! exact: it is given only when putting it right would close the gap to zero.
//! That still doesn't make it the reason, so every one but a changed starting
//! balance is put as a question, and says what is known and what is not. A
//! coincidence that proves little (a difference that divides by nine, one of
//! dozens of pairs that happen to add up) is never mentioned.
//!
//! The search stops at a deadline. What it had no time for is reported as a
//! partial search, not as nothing found.

use super::checkpoint::{Checkpoints, covers, quantity_in};
use super::periods::{Line, looks_alike};
use super::session::{Group, Row, Session};
use super::words::{self, Money};
use crate::assertions::effective_date;
use crate::decimal::Dec;
use crate::model::{Journal, Status, Transaction};
use crate::reports::account_types::is_category;
use crate::reports::periods::{add_days, days_between};
use crate::reports::{AccountType, account_decls_from, declared_types, resolve_account_type};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::time::{Duration, Instant};

/// How long [`explain`] looks.
pub const TIME_LIMIT: Duration = Duration::from_millis(50);

/// The most ideas given at once.
pub const MAX_IDEAS: usize = 5;

/// The most entries searched for two that add up, and for three.
const MAX_PAIRED: usize = 2_000;
const MAX_TRIPLED: usize = 200;

/// More answers than this and none of them means anything.
const MAX_ALIKE: usize = 3;

/// The account an adjustment is offered against.
pub const ADJUSTMENTS: &str = "equity:balance adjustments";

/// Which kind of idea it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    StartChanged,
    Unticked,
    Ticked,
    DatedAfter,
    Duplicate,
    WrongSign,
    WrongAccount,
    SwappedDigits,
    SlippedPoint,
    AddUp,
    StatementDigits,
    StatementSign,
    StatementDate,
    Missing,
}

/// What would put it right.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fix {
    /// Tick, or untick, these [`Row::id`]s.
    Tick(Vec<String>),
    Untick(Vec<String>),
    /// Look at the entries, which are the idea's `positions`.
    Show,
    /// Delete the entry at this place in [`Journal::transactions`].
    Delete(usize),
    /// Type this balance, in the journal's sign.
    Statement(Dec),
    /// The statement ends on this day.
    Date(String),
    /// Add an entry that moves the account by this much.
    Add(Dec),
    /// See what changed in the periods before.
    Changed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Idea {
    pub kind: Kind,
    /// It is so, whether or not it is the reason. Everything else is a guess
    /// and is worded as one.
    pub fact: bool,
    pub message: String,
    /// The entries it is about, in [`Journal::transactions`].
    pub positions: Vec<usize>,
    pub fix: Fix,
}

/// Which entries come to the statement's balance by themselves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Which {
    Cleared,
    FromBank,
    /// Either of those.
    ClearedOrFromBank,
    /// Everything dated by then that isn't waiting from before.
    All,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Explained {
    /// The statement less what is ticked, in the journal's sign.
    pub difference: Dec,
    pub ideas: Vec<Idea>,
    /// It ran out of time, or there were too many entries to try every sum.
    pub partial: bool,
    /// The one set of entries that comes to exactly the statement's balance.
    /// `None` when that is what is ticked, when none does, or when two do.
    pub exact: Option<(Which, Vec<String>)>,
}

/// Ideas for why `session` is off, with `statement` in the journal's sign.
///
/// # Errors
/// [`crate::DecError`] when a sum overflows.
pub fn explain(
    journal: &Journal,
    session: &Session,
    statement: Dec,
    ticked: &HashSet<String>,
    limit: Duration,
) -> Result<Explained, crate::DecError> {
    let difference = session.difference(statement, ticked)?;
    if difference.is_zero() {
        return Ok(Explained {
            difference,
            ideas: Vec::new(),
            partial: false,
            exact: None,
        });
    }
    let (on, off): (Vec<&Row>, Vec<&Row>) = session
        .rows
        .iter()
        .filter(|row| row.group != Group::After)
        .partition(|row| ticked.contains(&row.id));
    let mut search = Search {
        journal,
        session,
        statement,
        difference,
        opposite: Dec::zero().sub(difference)?,
        on,
        off,
        money: Money::of(journal, &session.commodity),
        until: Instant::now() + limit,
        partial: false,
        ideas: Vec::new(),
    };
    search.run()?;
    let Search {
        mut ideas, partial, ..
    } = search;
    ideas.truncate(MAX_IDEAS);
    Ok(Explained {
        difference,
        ideas,
        partial,
        exact: exact(session, statement, ticked)?,
    })
}

/// The one set of rows, of those a person would tick together, that comes to
/// `statement`.
fn exact(
    session: &Session,
    statement: Dec,
    ticked: &HashSet<String>,
) -> Result<Option<(Which, Vec<String>)>, crate::DecError> {
    let picked = |which: Which, row: &Row| match which {
        Which::Cleared => row.status == Status::Cleared,
        Which::FromBank => row.from_bank,
        Which::ClearedOrFromBank => row.status == Status::Cleared || row.from_bank,
        Which::All => true,
    };
    let mut found: Vec<(Which, HashSet<String>)> = Vec::new();
    for which in [
        Which::Cleared,
        Which::FromBank,
        Which::ClearedOrFromBank,
        Which::All,
    ] {
        let ids: HashSet<String> = session
            .rows
            .iter()
            .filter(|row| row.group == Group::Current && picked(which, row))
            .map(|row| row.id.clone())
            .collect();
        if !ids.is_empty()
            && session.difference(statement, &ids)?.is_zero()
            && found.iter().all(|(_, other)| *other != ids)
        {
            found.push((which, ids));
        }
    }
    let one = match &mut found[..] {
        [(which, ids)] if ids != ticked => Some((*which, std::mem::take(ids))),
        _ => None,
    };
    Ok(one.map(|(which, ids)| {
        let in_order = session.rows.iter().filter(|row| ids.contains(&row.id));
        (which, in_order.map(|row| row.id.clone()).collect())
    }))
}

struct Search<'a> {
    journal: &'a Journal,
    session: &'a Session,
    statement: Dec,
    difference: Dec,
    opposite: Dec,
    /// Ticked, and not, of those dated by the statement's day.
    on: Vec<&'a Row>,
    off: Vec<&'a Row>,
    money: Money,
    until: Instant,
    partial: bool,
    ideas: Vec<Idea>,
}

impl Search<'_> {
    fn run(&mut self) -> Result<(), crate::DecError> {
        self.start()?;
        let known = self.ideas.len();
        self.one_entry()?;
        self.wrong_sign()?;
        self.wrong_digits()?;
        self.wrong_account()?;
        // Only when no single entry says it, or a sum would bury the answer.
        if self.ideas.len() == known {
            self.sums(2)?;
            if self.ideas.len() == known {
                self.sums(3)?;
            }
        }
        self.the_statement()?;
        if self.ideas.is_empty() {
            self.missing()?;
        }
        Ok(())
    }

    fn late(&mut self) -> bool {
        let late = Instant::now() >= self.until;
        self.partial |= late;
        late
    }

    fn entry(&self, row: &Row) -> &Transaction {
        &self.journal.transactions[row.position]
    }

    /// “Corner Shop” on March 12
    fn named(&self, row: &Row) -> String {
        self.said(self.entry(row), &row.date)
    }

    /// `“Rent” on March 3`, with the year when it isn't the statement's: an
    /// account's first statement reaches back over many.
    fn said(&self, txn: &Transaction, date: &str) -> String {
        let day = if date.get(..4) == self.session.date.get(..4) {
            words::day(date)
        } else {
            words::date(date)
        };
        format!("“{}” on {day}", txn.description)
    }

    /// `quantity` as the statement prints it: on a card, what is owed is
    /// positive.
    fn printed(&self, quantity: Dec) -> Result<String, crate::DecError> {
        Ok(self.money.show(if self.session.owed {
            Dec::zero().sub(quantity)?
        } else {
            quantity
        }))
    }

    fn guess(&mut self, kind: Kind, message: String, positions: Vec<usize>, fix: Fix) {
        self.ideas.push(Idea {
            kind,
            fact: false,
            message,
            positions,
            fix,
        });
    }

    /// The balance it starts from isn't what the statement before said.
    fn start(&mut self) -> Result<(), crate::DecError> {
        let Some((date, before)) = self
            .session
            .previous
            .as_ref()
            .and_then(|previous| Some((previous.date.clone(), previous.statement?)))
        else {
            return Ok(());
        };
        let moved = self.session.opening.sub(before)?;
        if moved.is_zero() {
            return Ok(());
        }
        let size = self.money.show(size(moved)?);
        let whole = if moved == self.opposite {
            " That is exactly what you're off by."
        } else {
            ""
        };
        self.ideas.push(Idea {
            kind: Kind::StartChanged,
            fact: true,
            message: format!(
                "What you had reconciled through {} has changed by {size} since.{whole}",
                words::day(&date)
            ),
            positions: Vec::new(),
            fix: Fix::Changed,
        });
        Ok(())
    }

    /// One entry is the difference: not ticked, ticked, or dated just after.
    fn one_entry(&mut self) -> Result<(), crate::DecError> {
        let fits = |rows: &[&Row], quantity: Dec| -> Vec<Row> {
            rows.iter()
                .filter(|row| row.quantity == quantity)
                .map(|row| (*row).clone())
                .collect()
        };
        let off = fits(&self.off, self.difference);
        if let Some((message, fix)) = self.one_of(
            &off,
            |name, amount| {
                format!(
                    "Is {name}, for {amount}, on your statement? With it ticked, everything \
                     matches."
                )
            },
            |count, amount| {
                format!(
                    "Is one of these on your statement? {count} entries of {amount} aren't \
                     ticked, and any one of them would make it match."
                )
            },
            Fix::Tick,
        )? {
            self.guess(Kind::Unticked, message, places(&off), fix);
        }

        let on = fits(&self.on, self.opposite);
        let mut twice = None;
        for row in &on {
            if twice.is_some() || self.late() {
                break;
            }
            twice = self.copy_of(row).map(|original| (row, original));
        }
        if let Some((copy, original)) = twice {
            let of = &self.journal.transactions[original];
            let message = format!(
                "{} looks like the same payment as {}. Was it entered twice?",
                self.named(copy),
                self.said(of, &of.date),
            );
            let positions = vec![original, copy.position];
            self.guess(
                Kind::Duplicate,
                message,
                positions,
                Fix::Delete(copy.position),
            );
        } else if let Some((message, fix)) = self.one_of(
            &on,
            |name, amount| {
                format!(
                    "Is {name}, for {amount}, really on your statement? Without it, everything \
                     matches."
                )
            },
            |count, amount| {
                format!(
                    "Are all of these on your statement? {count} entries of {amount} are ticked, \
                     and it would match with one fewer."
                )
            },
            Fix::Untick,
        )? {
            self.guess(Kind::Ticked, message, places(&on), fix);
        }

        let after: Vec<Row> = self
            .session
            .rows
            .iter()
            .filter(|row| row.group == Group::After && row.quantity == self.difference)
            .cloned()
            .collect();
        if let [row] = &after[..] {
            let message = format!(
                "{}, for {}, is dated after your statement. If it's on it, change its date to {} \
                 or earlier.",
                self.named(row),
                self.printed(row.quantity)?,
                words::day(&self.session.date)
            );
            self.guess(Kind::DatedAfter, message, places(&after), Fix::Show);
        }
        Ok(())
    }

    /// How to say it of `rows`, all of the same amount. Which of several it is
    /// can't be known, so no one of them is offered.
    fn one_of(
        &self,
        rows: &[Row],
        one: impl FnOnce(String, String) -> String,
        many: impl FnOnce(usize, String) -> String,
        fix: impl FnOnce(Vec<String>) -> Fix,
    ) -> Result<Option<(String, Fix)>, crate::DecError> {
        let Some(first) = rows.first() else {
            return Ok(None);
        };
        let amount = self.printed(first.quantity)?;
        Ok(Some(if rows.len() == 1 {
            (one(self.named(first), amount), fix(vec![first.id.clone()]))
        } else {
            (many(rows.len(), amount), Fix::Show)
        }))
    }

    /// Another entry of the account that `row` looks like a copy of. Of a
    /// pair, the copy is the one the bank didn't send, or else the later one.
    fn copy_of(&self, row: &Row) -> Option<usize> {
        let line = |position: usize, at: usize| {
            let txn = &self.journal.transactions[position];
            let posting = &txn.postings[at];
            Line {
                position,
                at,
                txn,
                posting,
                quantity: row.quantity,
                date: effective_date(txn, posting),
                on: None,
            }
        };
        let this = line(row.position, row.posting);
        let from_bank = |line: &Line<'_>| {
            !crate::reimport::ids_of(line.txn, crate::reimport::ID_TAG).is_empty()
        };
        let mine = (
            from_bank(&this),
            std::cmp::Reverse((this.date, this.position)),
        );
        self.journal
            .transactions
            .iter()
            .enumerate()
            .filter(|(_, txn)| days_between(&txn.date, &row.date).abs() <= 31)
            .flat_map(|(position, txn)| (0..txn.postings.len()).map(move |at| (position, txn, at)))
            .filter(|(_, txn, at)| {
                let posting = &txn.postings[*at];
                covers(
                    &self.session.account,
                    self.session.inclusive,
                    &posting.account.0,
                ) && quantity_in(posting, &self.session.commodity) == Ok(row.quantity)
            })
            .map(|(position, _, at)| line(position, at))
            .find(|other| {
                let theirs = (
                    from_bank(other),
                    std::cmp::Reverse((other.date, other.position)),
                );
                looks_alike(other, &this) && mine < theirs
            })
            .map(|other| other.position)
    }

    /// A ticked entry the wrong way round is off by twice itself.
    fn wrong_sign(&mut self) -> Result<(), crate::DecError> {
        let mut backwards = Vec::new();
        for row in self.on.clone() {
            if row.quantity.add(row.quantity)? == self.opposite {
                backwards.push(row);
            }
        }
        if backwards.len() > MAX_ALIKE {
            return Ok(());
        }
        for row in backwards {
            let message = format!(
                "{} is {} in your books. If your statement has it as {}, it was entered the \
                 wrong way round.",
                self.named(row),
                self.printed(row.quantity)?,
                self.printed(Dec::zero().sub(row.quantity)?)?
            );
            self.guess(Kind::WrongSign, message, vec![row.position], Fix::Show);
        }
        Ok(())
    }

    /// Two neighbouring digits swapped, or the point one or two places off.
    /// The entry may have been left unticked because it didn't agree.
    fn wrong_digits(&mut self) -> Result<(), crate::DecError> {
        let ticked = self.on.clone().into_iter().map(|row| (row, true));
        let unticked = self.off.clone().into_iter().map(|row| (row, false));
        let mut slips: Vec<(&Row, Dec, Kind, &str)> = Vec::new();
        for (row, ticked) in ticked.chain(unticked) {
            let should_be = if ticked {
                row.quantity.add(self.difference)?
            } else {
                self.difference
            };
            if let Some((kind, how)) = mistyped(row.quantity, should_be) {
                slips.push((row, should_be, kind, how));
            }
        }
        for one in [Kind::SwappedDigits, Kind::SlippedPoint] {
            let alike = slips.iter().filter(|(_, _, kind, _)| *kind == one);
            if alike.clone().count() > MAX_ALIKE {
                continue;
            }
            for &(row, should_be, kind, how) in alike {
                let message = format!(
                    "{} is {} in your books. If your statement says {}, {how}.",
                    self.named(row),
                    self.printed(row.quantity)?,
                    self.printed(should_be)?,
                );
                self.guess(kind, message, vec![row.position], Fix::Show);
            }
        }
        Ok(())
    }

    /// The same amount, about then, in another bank or card account.
    fn wrong_account(&mut self) -> Result<(), crate::DecError> {
        if self.late() {
            return Ok(());
        }
        let session = self.session;
        let since = session
            .previous
            .as_ref()
            .map(|previous| previous.date.as_str());
        let declared = declared_types(&account_decls_from(&self.journal.accounts));
        let checkpoints = Checkpoints::find(self.journal);
        let mut found = Vec::new();
        for (position, txn) in self.journal.transactions.iter().enumerate() {
            let mine = |account: &str| covers(&session.account, true, account);
            if txn.postings.iter().any(|posting| mine(&posting.account.0)) {
                continue;
            }
            for posting in &txn.postings {
                let date = effective_date(txn, posting);
                if date > session.date.as_str()
                    || since.is_some_and(|since| date <= since)
                    || since.is_none() && days_between(date, &session.date) > 31
                    || posting.generated.is_some()
                    || quantity_in(posting, &session.commodity)? != self.difference
                {
                    continue;
                }
                let kind = resolve_account_type(&posting.account.0, &declared);
                if (is_category(kind, AccountType::Asset)
                    || is_category(kind, AccountType::Liability))
                    && !checkpoints.is_reconciled(txn, posting, &session.commodity)
                {
                    found.push((position, posting.account.0.clone(), date.to_string()));
                }
            }
        }
        if found.len() > MAX_ALIKE {
            return Ok(());
        }
        for (position, account, date) in found {
            let message = format!(
                "{}, for {}, is in {}. Should it be in {}?",
                self.said(&self.journal.transactions[position], &date),
                self.printed(self.difference)?,
                account,
                words::name(&session.account)
            );
            self.guess(Kind::WrongAccount, message, vec![position], Fix::Show);
        }
        Ok(())
    }

    /// `count` entries, all ticked or all not, that add up to the difference.
    fn sums(&mut self, count: usize) -> Result<(), crate::DecError> {
        let most = if count == 2 { MAX_PAIRED } else { MAX_TRIPLED };
        for (rows, target, ticking) in [
            (self.off.clone(), self.difference, true),
            (self.on.clone(), self.opposite, false),
        ] {
            if self.late() {
                return Ok(());
            }
            // The newest are the likeliest, and the rest are not looked at.
            let from = rows.len().saturating_sub(most);
            self.partial |= from > 0;
            let rows = &rows[from..];
            let mut sums = Vec::new();
            if count == 2 {
                self.pairs(rows, target, None, 0, &mut sums)?;
            } else {
                for (at, first) in rows.iter().enumerate() {
                    if sums.len() > MAX_ALIKE || self.late() {
                        break;
                    }
                    let rest = target.sub(first.quantity)?;
                    self.pairs(rows, rest, Some(first), at + 1, &mut sums)?;
                }
            }
            if sums.is_empty() || sums.len() > MAX_ALIKE {
                continue;
            }
            // Cut short, there may be more than were found.
            if self.late() {
                return Ok(());
            }
            for sum in sums {
                let names = list(&sum.iter().map(|row| self.named(row)).collect::<Vec<_>>());
                let ids = sum.iter().map(|row| row.id.clone()).collect();
                let positions = sum.iter().map(|row| row.position).collect();
                let amount = self.printed(target)?;
                let (message, fix) = if ticking {
                    (
                        format!(
                            "Are {names} on your statement? They aren't ticked, and together \
                             they come to {amount}, exactly what you're off by."
                        ),
                        Fix::Tick(ids),
                    )
                } else {
                    (
                        format!(
                            "Are {names} really on your statement? Together they come to \
                             {amount}, and without them it matches."
                        ),
                        Fix::Untick(ids),
                    )
                };
                self.guess(Kind::AddUp, message, positions, fix);
            }
        }
        Ok(())
    }

    /// Every pair of `rows[from..]` that adds up to `target`, with `first`.
    fn pairs<'r>(
        &mut self,
        rows: &[&'r Row],
        target: Dec,
        first: Option<&'r Row>,
        from: usize,
        sums: &mut Vec<Vec<&'r Row>>,
    ) -> Result<(), crate::DecError> {
        let mut seen: HashMap<(i128, u32), Vec<&'r Row>> = HashMap::new();
        for (at, row) in rows.iter().enumerate().skip(from) {
            if sums.len() > MAX_ALIKE || (at % 512 == 511 && self.late()) {
                return Ok(());
            }
            let wanted = target.sub(row.quantity)?.normalized();
            for other in seen
                .get(&(wanted.mantissa, wanted.places))
                .into_iter()
                .flatten()
                .take(MAX_ALIKE + 1)
            {
                sums.push(first.into_iter().chain([*other, *row]).collect());
            }
            let own = row.quantity.normalized();
            seen.entry((own.mantissa, own.places))
                .or_default()
                .push(row);
        }
        Ok(())
    }

    /// The balance or the date typed from the statement.
    fn the_statement(&mut self) -> Result<(), crate::DecError> {
        let books = self.statement.sub(self.difference)?;
        let typed = self.printed(self.statement)?;
        let come_to = self.printed(books)?;
        if let Some((_, how)) = mistyped(self.statement, books) {
            let message = format!(
                "You typed {typed}, and what you ticked comes to {come_to}. If that's what your \
                 statement says, {how}."
            );
            self.guess(
                Kind::StatementDigits,
                message,
                Vec::new(),
                Fix::Statement(books),
            );
        } else if books == Dec::zero().sub(self.statement)? {
            let ask = if self.session.owed {
                "Type what you owe as a positive number, and a credit as a negative one."
            } else {
                "Is the account overdrawn, or did a minus sign slip in?"
            };
            let message =
                format!("What you ticked comes to {come_to}, and you typed {typed}. {ask}");
            self.guess(
                Kind::StatementSign,
                message,
                Vec::new(),
                Fix::Statement(books),
            );
        }
        self.another_day()
    }

    /// Everything through some other day comes to the statement's balance.
    fn another_day(&mut self) -> Result<(), crate::DecError> {
        let first = add_days(&self.session.date, -45);
        let mut sum = self.session.opening;
        let mut last_day: Option<String> = None;
        let mut fits: BTreeSet<String> = BTreeSet::new();
        // The statement's own day, with nothing between the two, is no other.
        let on = self.session.date.as_str();
        let rows = self
            .session
            .rows
            .iter()
            .filter(|row| matches!(row.group, Group::Current | Group::After));
        for row in rows {
            if let Some(day) = &last_day
                && *day != row.date
                && !(day.as_str() <= on && on < row.date.as_str())
                && sum == self.statement
            {
                fits.insert(day.clone());
            }
            sum = sum.add(row.quantity)?;
            last_day = Some(row.date.clone());
        }
        if let Some(day) = last_day
            && day.as_str() > on
            && sum == self.statement
        {
            fits.insert(day);
        }
        let mut fits = fits.into_iter().filter(|day| *day >= first);
        // Two days that fit don't say which.
        if let (Some(day), None) = (fits.next(), fits.next()) {
            let message = format!(
                "Everything through {} comes to exactly your statement's balance. Is that its \
                 last day?",
                words::day(&day)
            );
            self.guess(Kind::StatementDate, message, Vec::new(), Fix::Date(day));
        }
        Ok(())
    }

    fn missing(&mut self) -> Result<(), crate::DecError> {
        let message = format!(
            "Nothing in your books fits. It may be an entry you haven't recorded, for {}.",
            self.printed(self.difference)?
        );
        self.guess(
            Kind::Missing,
            message,
            Vec::new(),
            Fix::Add(self.difference),
        );
        Ok(())
    }
}

fn places(rows: &[Row]) -> Vec<usize> {
    rows.iter().map(|row| row.position).collect()
}

/// `a and b`; `a, b and c`.
fn list(names: &[String]) -> String {
    match names {
        [rest @ .., last] if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        _ => names.concat(),
    }
}

fn size(quantity: Dec) -> Result<Dec, crate::DecError> {
    if quantity.mantissa < 0 {
        Dec::zero().sub(quantity)
    } else {
        Ok(quantity)
    }
}

/// How `written` could be a slip for `meant`, if it could: two neighbouring
/// digits swapped, or the decimal point one or two places off.
fn mistyped(written: Dec, meant: Dec) -> Option<(Kind, &'static str)> {
    if written == meant
        || written.is_zero()
        || meant.is_zero()
        || (written.mantissa < 0) != (meant.mantissa < 0)
    {
        return None;
    }
    let places = written.places.max(meant.places);
    let digits = |value: Dec| -> Option<Vec<u8>> {
        let scale = 10_u128.checked_pow(places - value.places)?;
        let scaled = value.mantissa.unsigned_abs().checked_mul(scale)?;
        Some(scaled.to_string().into_bytes())
    };
    let (a, b) = (digits(written)?, digits(meant)?);
    if a.len() == b.len() {
        let differ: Vec<usize> = (0..a.len()).filter(|&at| a[at] != b[at]).collect();
        if let [first, second] = differ[..] {
            return (second == first + 1 && a[first] == b[second] && a[second] == b[first])
                .then_some((Kind::SwappedDigits, "two digits are swapped"));
        }
    }
    let (short, long) = if a.len() < b.len() {
        (&a, &b)
    } else {
        (&b, &a)
    };
    let slipped = matches!(long.len() - short.len(), 1 | 2)
        && long.starts_with(short)
        && long[short.len()..].iter().all(|&digit| digit == b'0');
    slipped.then_some((
        Kind::SlippedPoint,
        "the decimal point is in the wrong place",
    ))
}
