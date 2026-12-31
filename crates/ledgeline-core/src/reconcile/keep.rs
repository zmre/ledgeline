//! Keeping closed periods right while an import adds entries to them.
//!
//! People import one file per account, or per year, in any order. So an entry
//! can arrive that is dated before a checkpoint, and every balance asserted
//! after it is then off, which hledger refuses the whole journal over.
//!
//! What to do depends on whose figures they are. An import that wrote a
//! checkpoint worked out both of them from the entries it had
//! ([`Checkpoint::computed`]), so with more entries they are worked out again.
//! A person who reconciled took the statement's balance from the bank. It
//! stays, the import marks its entries as not on that statement
//! ([`super::plan_flags`]), and only what the books hold moves. An import that
//! would change what was on such a statement is refused, and so is one that
//! makes any other balance check fail.

use super::STATEMENT;
use super::checkpoint::{Checkpoint, Checkpoints};
use crate::assertions::{AssertionFailure, check_balance_assertions};
use crate::decimal::{Dec, DecError};
use crate::edit::{EditError, EditOp, JournalEditor, render_amount, render_dec, upsert_tag};
use crate::model::{AccountName, Amount, AmountStyle, Commodity, Journal, Transaction};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Why an import can't go in without making the books wrong.
#[derive(Debug, thiserror::Error)]
pub enum KeepError {
    #[error(
        "This changes entries of {account} that you reconciled with the statement of {date}, so \
         nothing was imported. Leave those entries out, or remove that reconciliation first."
    )]
    Reconciled { account: String, date: String },
    #[error(
        "The balance of {account} on {date} has to be corrected for these entries, and it is in \
         {file}, which Ledgeline doesn't change. Nothing was imported."
    )]
    NotOurs {
        account: String,
        date: String,
        file: String,
    },
    #[error(
        "Your journal says {account} holds {asserted} on {date}, and with these entries it would \
         hold {calculated}, so nothing was imported. Correct or remove that balance (the amount \
         after = in {file}, line {line}), or leave out the entries before it."
    )]
    Balance {
        account: String,
        date: String,
        asserted: String,
        calculated: String,
        file: String,
        line: u32,
    },
    #[error(transparent)]
    Edit(#[from] EditError),
}

impl From<DecError> for KeepError {
    fn from(error: DecError) -> Self {
        Self::Edit(error.into())
    }
}

/// How the balance checks and closed periods of a journal stand.
#[derive(Debug, Clone)]
pub struct Standing {
    periods: Vec<Period>,
    passes: bool,
    /// Every balance the journal gives, in its order.
    balances: Vec<Given>,
}

/// A balance the journal gives, and where: a person who is told of it looks for
/// it in the file as it was.
#[derive(Debug, Clone)]
struct Given {
    file: PathBuf,
    account: AccountName,
    commodity: Commodity,
    /// Its entry's.
    date: String,
    asserted: Dec,
    line: u32,
}

impl Given {
    fn all(journal: &Journal) -> impl DoubleEndedIterator<Item = Self> {
        journal.transactions.iter().flat_map(|txn| {
            txn.postings.iter().filter_map(|posting| {
                let given = posting.balance_assertion.as_ref()?;
                Some(Self {
                    file: txn.source_file.clone(),
                    account: posting.account.clone(),
                    commodity: given.amount.commodity.clone(),
                    date: txn.date.clone(),
                    asserted: given.amount.quantity,
                    line: given.position.line,
                })
            })
        })
    }

    /// Whether it is this one, wherever its line is now.
    fn is(&self, other: &Self) -> bool {
        (
            &self.file,
            &self.account,
            &self.commodity,
            &self.date,
            self.asserted,
        ) == (
            &other.file,
            &other.account,
            &other.commodity,
            &other.date,
            other.asserted,
        )
    }
}

/// One closed period.
#[derive(Debug, Clone)]
struct Period {
    checkpoint: Checkpoint,
    /// The posting of its entry that asserts the balance.
    posting: usize,
    asserted: Dec,
    /// What the books hold there.
    held: Dec,
    /// What is on its statement, added up, or `None` when that overflows.
    total: Option<Dec>,
}

impl Standing {
    /// How `journal` stands.
    ///
    /// # Errors
    /// [`DecError`] when a total overflows.
    pub fn of(journal: &Journal) -> Result<Self, DecError> {
        let failures = check_balance_assertions(journal)?;
        let checkpoints = Checkpoints::find(journal);
        let mut periods = Vec::with_capacity(checkpoints.all().len());
        let totals = checkpoints.statement_totals(journal);
        for (checkpoint, total) in checkpoints.all().iter().zip(totals) {
            let postings = &journal.transactions[checkpoint.position].postings;
            let asserts = postings.iter().enumerate().find_map(|(at, posting)| {
                let assertion = posting.balance_assertion.as_ref()?;
                (posting.account == checkpoint.account
                    && assertion.amount.commodity == checkpoint.commodity)
                    .then_some((at, assertion.amount.quantity))
            });
            let Some((posting, asserted)) = asserts else {
                continue;
            };
            let failure = failures.iter().find(|failure| {
                failure.transaction_index == checkpoint.position
                    && failure.account == checkpoint.account
                    && failure.commodity == checkpoint.commodity
            });
            periods.push(Period {
                posting,
                asserted,
                held: failure.map_or(asserted, |failure| failure.calculated),
                total,
                checkpoint: checkpoint.clone(),
            });
        }
        Ok(Self {
            periods,
            passes: failures.is_empty(),
            balances: Given::all(journal).collect(),
        })
    }

    /// `editor` holds what an import adds, unsaved. Correct the balances that
    /// it makes wrong and that were right before.
    ///
    /// # Errors
    /// [`KeepError::Reconciled`] when the import changes what a person
    /// reconciled, and [`KeepError::NotOurs`] when a balance is in a file that
    /// is not to be changed.
    pub fn keep(&self, editor: &mut JournalEditor) -> Result<(), KeepError> {
        if self.periods.is_empty() {
            return Ok(());
        }
        let journal = Arc::clone(editor.journal());
        let now = Self::of(&journal)?;
        let mut changed: BTreeMap<usize, Transaction> = BTreeMap::new();
        for (old, new) in self.periods.iter().zip(&now.periods) {
            let checkpoint = &new.checkpoint;
            if !old.is(new) {
                continue;
            }
            // One that didn't match before is for a person to look at.
            let matched =
                old.checkpoint.statement.is_some() && old.checkpoint.statement == old.total;
            let restated = new
                .total
                .filter(|total| matched && Some(*total) != old.total);
            if restated.is_some() && !checkpoint.computed {
                return Err(KeepError::Reconciled {
                    account: checkpoint.account.0.clone(),
                    date: readable_date(&checkpoint.date),
                });
            }
            let off = old.held == old.asserted && new.held != new.asserted;
            if restated.is_none() && !off {
                continue;
            }
            let entry = &journal.transactions[checkpoint.position];
            if journal.is_from_csv(entry) || editor.outside_folder_source(entry.index).is_some() {
                return Err(KeepError::NotOurs {
                    account: checkpoint.account.0.clone(),
                    date: readable_date(&checkpoint.date),
                    file: file_name(&entry.source_file),
                });
            }
            let entry = changed
                .entry(checkpoint.position)
                .or_insert_with(|| entry.clone());
            if let Some(total) = restated {
                entry.comment = with_statement(&entry.comment, total);
                entry.tags = entry
                    .comment
                    .lines()
                    .flat_map(crate::parse::parse_tags)
                    .collect();
            }
            if off && let Some(assertion) = &mut entry.postings[new.posting].balance_assertion {
                let amount = &mut assertion.amount;
                amount.quantity = to_places(new.held, amount.style.precision)?;
            }
        }
        let indices: Vec<_> = changed.values().map(|entry| entry.index).collect();
        let edits = editor
            .transaction_fingerprints(&indices)
            .into_iter()
            .zip(changed.into_values())
            .map(|(fingerprint, entry)| {
                let index = entry.index;
                let fingerprint = fingerprint.ok_or(EditError::TransactionNotFound(index.0))?;
                Ok((index, fingerprint, vec![EditOp::Replace(Box::new(entry))]))
            })
            .collect::<Result<Vec<_>, EditError>>()?;
        if !edits.is_empty() {
            editor.apply_batch(&edits)?;
        }
        Ok(())
    }

    /// Refuse `after` when its balance checks passed before and one doesn't
    /// now: hledger would not read it.
    ///
    /// # Errors
    /// [`KeepError::Balance`] about the first check that fails.
    pub fn still_passes(&self, after: &Journal) -> Result<(), KeepError> {
        if !self.passes {
            return Ok(());
        }
        match check_balance_assertions(after)?.first() {
            Some(failure) => Err(broken(failure, self.line_before(failure, after))),
            None => Ok(()),
        }
    }

    /// The line the balance that fails was on before the entries of `after`
    /// that aren't kept.
    fn line_before(&self, failure: &AssertionFailure, after: &Journal) -> u32 {
        let now = failure.position.line;
        let given: Vec<Given> = Given::all(after).collect();
        let at = given.iter().position(|given| {
            given.line == now
                && given.file == failure.source_file
                && given.account == failure.account
        });
        at.and_then(|at| {
            // The same balance can be given twice in a day.
            let nth = given[..at].iter().filter(|it| it.is(&given[at])).count();
            let mut same = self.balances.iter().filter(|it| it.is(&given[at]));
            same.nth(nth)
        })
        .map_or(now, |before| before.line)
    }
}

impl Period {
    fn is(&self, other: &Self) -> bool {
        let (a, b) = (&self.checkpoint, &other.checkpoint);
        (&a.account, &a.commodity, &a.date, a.inclusive)
            == (&b.account, &b.commodity, &b.date, b.inclusive)
    }
}

fn broken(failure: &AssertionFailure, line: u32) -> KeepError {
    let money = |quantity| written(&failure.commodity, &failure.style, quantity);
    KeepError::Balance {
        account: failure.account.0.clone(),
        date: readable_date(&failure.transaction_date),
        asserted: money(failure.asserted),
        calculated: money(failure.calculated),
        file: file_name(&failure.source_file),
        line,
    }
}

fn written(commodity: &Commodity, style: &AmountStyle, quantity: Dec) -> String {
    render_amount(&Amount {
        commodity: commodity.clone(),
        quantity: to_places(quantity, style.precision).unwrap_or(quantity),
        style: style.clone(),
        cost: None,
        lot: None,
        commodity_as_written: None,
    })
}

/// `quantity` with `places` digits, or as many as it has: it is exact.
fn to_places(quantity: Dec, places: u32) -> Result<Dec, DecError> {
    quantity.rounded(places.max(quantity.normalized().places))
}

/// `file` without the folders it is in.
fn file_name(file: &Path) -> String {
    let name = file.file_name();
    name.unwrap_or_default().to_string_lossy().into_owned()
}

/// `2026-01-12` as `Jan 12, 2026`; anything else as it is.
#[must_use]
pub fn readable_date(iso: &str) -> String {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let mut parts = iso.splitn(3, '-');
    let read = || {
        let (year, month, day) = (parts.next()?, parts.next()?, parts.next()?);
        let month = MONTHS.get(month.parse::<usize>().ok()?.checked_sub(1)?)?;
        Some(format!("{month} {}, {year}", day.parse::<u8>().ok()?))
    };
    let read: Option<String> = { read }();
    read.unwrap_or_else(|| iso.to_string())
}

/// `comment` with `total` as its [`STATEMENT`] figure, on the line it is on.
fn with_statement(comment: &str, total: Dec) -> String {
    let value = |old: &str| {
        let places = old
            .split_once('.')
            .map_or(0, |(_, decimals)| decimals.len());
        let places = u32::try_from(places).unwrap_or(0);
        render_dec(to_places(total, places).unwrap_or(total), '.')
    };
    comment
        .split('\n')
        .map(|line| {
            let tags = crate::parse::parse_tags(line);
            match crate::accrual::tag_value(&tags, STATEMENT) {
                Some(old) => upsert_tag(line, STATEMENT, Some(&value(old))),
                None => line.to_string(),
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}
