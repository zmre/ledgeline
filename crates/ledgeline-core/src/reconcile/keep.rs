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
//! ([`super::plan_flags`], [`super::settle_added`]), and only what the books hold
//! moves. One that changes what was on such a statement leaves it not matching,
//! which [`super::affected`] finds and the person is asked about first. One
//! that makes any other balance check fail is refused.

use super::checkpoint::{Checkpoint, Checkpoints, covers, is_checkpoint};
use super::finish::key;
use super::flags::worth_saying;
use super::{Corrected, Effect, OUTSTANDING, STATEMENT, words};
use crate::accrual::tag_value;
use crate::assertions::{AssertionFailure, check_balance_assertions, effective_date};
use crate::decimal::{Dec, DecError};
use crate::edit::{EditError, EditOp, JournalEditor, render_amount, render_dec};
use crate::lots::conversions_balanced;
use crate::model::{
    AccountName, Amount, AmountStyle, BalanceAssertion, Commodity, Journal, Posting, Transaction,
};
use crate::parse::{UnbalancedTransaction, check_transaction_balances};
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Why an import can't go in without making the books wrong.
#[derive(Debug, thiserror::Error)]
pub enum KeepError {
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
    /// A bank's running balance, on a row it is about to add.
    #[error(
        "The bank's file says {account} holds {asserted} on {date}, and your journal would hold \
         {calculated}, so nothing was imported. Entries the bank hasn't seen yet, such as a check \
         that hasn't cleared, can explain the difference. So can an opening balance your journal \
         doesn't have. To import without comparing the two, take the `balance` field out of the \
         rules file."
    )]
    BankBalance {
        account: String,
        date: String,
        asserted: String,
        calculated: String,
    },
    /// A balance with no amount, whose entry is on a statement.
    #[error(
        "{new} would change {entry}, which is on a statement you have already reconciled, so \
         nothing was imported. That entry gives a balance and no amount for {account} ({at}). Write \
         the amount there, {instead}, then import again."
    )]
    Assigned {
        new: String,
        entry: String,
        account: String,
        /// The file and line.
        at: String,
        /// The amount, and where it goes.
        instead: String,
    },
    #[error(
        "“{description}” on {date} in {file} would no longer add up to zero, and hledger would \
         refuse to read your journal, so nothing was imported. Correct that entry first."
    )]
    Unbalanced {
        description: String,
        date: String,
        file: String,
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
    /// Every entry adds up to zero.
    balances: bool,
    /// Every balance the journal gives, in its order.
    given: Vec<Given>,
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
            balances: check_transaction_balances(&conversions_balanced(journal))
                .is_ok_and(|off| off.is_empty()),
            given: Given::all(journal).collect(),
        })
    }

    /// What an import that added the entries at `added` did to the statements,
    /// which it left as `after`: each that has a new entry dated in its period,
    /// by account and commodity.
    ///
    /// # Errors
    /// [`DecError`] when a total overflows.
    pub fn corrected(
        &self,
        after: &Journal,
        added: &HashSet<usize>,
    ) -> Result<Vec<(AccountName, Commodity, Corrected)>, DecError> {
        let now = Self::of(after)?;
        let aside: Vec<(&Posting, String)> = added
            .iter()
            .flat_map(|&position| &after.transactions[position].postings)
            .filter_map(|posting| Some((posting, tag_value(&posting.tags, OUTSTANDING)?.into())))
            .collect();
        let waits = |checkpoint: &Checkpoint| {
            aside.iter().any(|(posting, date)| {
                *date == checkpoint.date
                    && covers(
                        &checkpoint.account.0,
                        checkpoint.inclusive,
                        &posting.account.0,
                    )
                    && posting
                        .amounts
                        .iter()
                        .any(|amount| amount.commodity == checkpoint.commodity)
            })
        };
        let checkpoints = Checkpoints::find(after);
        let dated_in: HashSet<_> = added
            .iter()
            .map(|&position| &after.transactions[position])
            .flat_map(|txn| txn.postings.iter().map(move |posting| (txn, posting)))
            .flat_map(|(txn, posting)| {
                let of = |amount: &Amount| {
                    let date = effective_date(txn, posting);
                    checkpoints.first_from(&posting.account.0, &amount.commodity, date)
                };
                posting.amounts.iter().filter_map(of).map(key)
            })
            .collect();
        // The statements of one account, in date order.
        let mut accounts: BTreeMap<_, Vec<(&Period, &Period)>> = BTreeMap::new();
        for (old, new) in self.periods.iter().zip(&now.periods) {
            if old.is(new) {
                let of = &old.checkpoint;
                accounts
                    .entry((&of.account.0, &of.commodity.0, of.inclusive))
                    .or_default()
                    .push((old, new));
            }
        }
        let mut found = Vec::new();
        for periods in accounts.values() {
            let effects = periods.iter().map(|(old, new)| {
                let its_own = dated_in.contains(&key(&old.checkpoint));
                let effect = if its_own && old.is_put_right(new) && new.passes() {
                    Some(Effect::Missing)
                } else {
                    waits(&old.checkpoint).then_some(Effect::Waiting)
                };
                (effect, old.asserted != new.asserted)
            });
            for (at, effect, checks) in worth_saying(effects, Effect::Apart) {
                let checkpoint = &periods[at].0.checkpoint;
                found.push((
                    checkpoint.account.clone(),
                    checkpoint.commodity.clone(),
                    Corrected {
                        date: checkpoint.date.clone(),
                        computed: checkpoint.computed,
                        effect,
                        checks,
                    },
                ));
            }
        }
        Ok(found)
    }

    /// The entry in the way when `after`, with the new entries at `added`, would
    /// change what is on a statement: one that gives a balance and no amount,
    /// so that it holds whatever makes the balance true.
    pub(crate) fn in_the_way(
        &self,
        before: &Journal,
        after: &Journal,
        added: &HashSet<usize>,
    ) -> Option<KeepError> {
        let checkpoints = Checkpoints::find(before);
        let there = (0..after.transactions.len()).filter(|at| !added.contains(at));
        let (entry, posting, amount) = there
            .zip(&before.transactions)
            .flat_map(|(at, was)| {
                let now = &after.transactions[at];
                let postings = now.postings.iter().zip(&was.postings);
                postings.map(move |(is, was)| (now, is, was))
            })
            .find_map(|(entry, now, was)| {
                let given = now.balance_assertion.as_ref().filter(|_| now.elided)?;
                let date = effective_date(entry, now);
                checkpoints.first_from(&now.account.0, &given.amount.commodity, date)?;
                let none = || Amount {
                    quantity: Dec {
                        mantissa: 0,
                        places: given.amount.quantity.places,
                    },
                    cost: None,
                    ..given.amount.clone()
                };
                let amount = was.amounts.first().cloned().unwrap_or_else(none);
                (now.amounts != was.amounts).then_some((entry, now, amount))
            })?;
        let assertion = posting.balance_assertion.as_ref()?;
        let changes = |new: &&Transaction| {
            new.date <= entry.date
                && new.postings.iter().any(|line| {
                    covers(&posting.account.0, assertion.inclusive, &line.account.0)
                        && line
                            .amounts
                            .iter()
                            .any(|amount| amount.commodity == assertion.amount.commodity)
                })
        };
        let mut new: Vec<_> = added.iter().map(|&at| &after.transactions[at]).collect();
        new.sort_by_key(|new| &new.date);
        let new = new.into_iter().find(changes)?;
        let named = |entry: &Transaction| {
            format!("“{}” on {}", entry.description, words::date(&entry.date))
        };
        let line = self.line_before(
            &entry.source_file,
            &posting.account,
            assertion.position.line,
            after,
        );
        // One that closes a statement needs its balance.
        let place = if is_checkpoint(entry) {
            "in front of"
        } else {
            "in place of"
        };
        Some(KeepError::Assigned {
            new: named(new),
            entry: named(entry),
            account: posting.account.0.clone(),
            at: format!("{}, line {line}", file_name(&entry.source_file)),
            instead: format!("{}, {place} the balance", render_amount(&amount)),
        })
    }

    /// `editor` holds what an import adds, unsaved. Correct the balances that
    /// it makes wrong and that were right before, and those of the statements
    /// that match with it and didn't before.
    ///
    /// # Errors
    /// [`KeepError::NotOurs`] when a balance is in a file that is not to be
    /// changed.
    pub fn keep(&self, editor: &mut JournalEditor) -> Result<(), KeepError> {
        if self.periods.is_empty() {
            return Ok(());
        }
        let journal = Arc::clone(editor.journal());
        let now = Self::of(&journal)?;
        let mut changed: BTreeMap<usize, Vec<EditOp>> = BTreeMap::new();
        // A period that the import closes can be between those that were there.
        let mut left = now.periods.as_slice();
        for old in &self.periods {
            let Some(at) = left.iter().position(|new| old.is(new)) else {
                continue;
            };
            let new = &left[at];
            left = &left[at + 1..];
            let checkpoint = &new.checkpoint;
            // One that didn't match before is for a person to look at.
            let restated = new
                .total
                .filter(|total| checkpoint.computed && old.matches() && Some(*total) != old.total);
            let off = (old.passes() || old.is_put_right(new)) && !new.passes();
            if restated.is_none() && !off {
                continue;
            }
            let entry = &journal.transactions[checkpoint.position];
            if journal.is_from_csv(entry) || editor.outside_folder_source(entry.index).is_some() {
                return Err(KeepError::NotOurs {
                    account: checkpoint.account.0.clone(),
                    date: words::date(&checkpoint.date),
                    file: file_name(&entry.source_file),
                });
            }
            let ops = changed.entry(checkpoint.position).or_default();
            if let Some(total) = restated {
                let old = tag_value(&entry.tags, STATEMENT).unwrap_or_default();
                ops.push(EditOp::SetTxnTag {
                    name: STATEMENT.to_string(),
                    value: Some(as_exact(total, old)),
                });
            }
            if off {
                ops.push(EditOp::SetAssertedQuantity {
                    posting: new.posting,
                    quantity: new.held,
                });
            }
        }
        let indices: Vec<_> = changed
            .keys()
            .map(|&position| journal.transactions[position].index)
            .collect();
        let edits = editor
            .transaction_fingerprints(&indices)
            .into_iter()
            .zip(indices.iter().zip(changed.into_values()))
            .map(|(fingerprint, (&index, ops))| {
                let fingerprint = fingerprint.ok_or(EditError::TransactionNotFound(index.0))?;
                Ok((index, fingerprint, ops))
            })
            .collect::<Result<Vec<_>, EditError>>()?;
        if !edits.is_empty() {
            editor.apply_batch(&edits)?;
        }
        Ok(())
    }

    /// Refuse `after` when its balance checks passed before and one doesn't
    /// now, or an entry no longer adds up to zero: hledger would not read it.
    ///
    /// # Errors
    /// [`KeepError`] about the first that is wrong.
    pub fn still_passes(&self, after: &Journal) -> Result<(), KeepError> {
        self.still_passes_with(after, &HashSet::new())
    }

    /// [`still_passes`](Self::still_passes), where the entries at `added` are
    /// from a bank's file.
    ///
    /// # Errors
    /// As [`still_passes`](Self::still_passes).
    pub fn still_passes_with(
        &self,
        after: &Journal,
        added: &HashSet<usize>,
    ) -> Result<(), KeepError> {
        if self.passes
            && let Some(failure) = check_balance_assertions(after)?.first()
        {
            return Err(self.broken(failure, after, added));
        }
        self.still_adds_up(after)
    }

    /// Refuse `after` when every entry added up to zero before and one doesn't
    /// now.
    ///
    /// # Errors
    /// [`KeepError`] about the first that doesn't.
    pub fn still_adds_up(&self, after: &Journal) -> Result<(), KeepError> {
        if self.balances
            && let Some(off) = check_transaction_balances(&conversions_balanced(after))
                .unwrap_or_default()
                .first()
        {
            return Err(self.unbalanced(off, after));
        }
        Ok(())
    }

    /// What to say of `failure`, a balance that `after` makes wrong.
    pub(crate) fn broken(
        &self,
        failure: &AssertionFailure,
        after: &Journal,
        added: &HashSet<usize>,
    ) -> KeepError {
        let money = |quantity| written(&failure.commodity, &failure.style, quantity);
        let account = failure.account.0.clone();
        let date = words::date(&failure.transaction_date);
        let (asserted, calculated) = (money(failure.asserted), money(failure.calculated));
        if added.contains(&failure.transaction_index) {
            return KeepError::BankBalance {
                account,
                date,
                asserted,
                calculated,
            };
        }
        KeepError::Balance {
            account,
            date,
            asserted,
            calculated,
            file: file_name(&failure.source_file),
            line: self.line_before(
                &failure.source_file,
                &failure.account,
                failure.position.line,
                after,
            ),
        }
    }

    /// What to say of an entry that no longer adds up to zero. A posting with a
    /// balance and no amount gets what makes the balance true, so an entry from
    /// before it changes it.
    fn unbalanced(&self, off: &UnbalancedTransaction, after: &Journal) -> KeepError {
        let entry = &after.transactions[off.transaction_index];
        let assigned = off.residual.iter().find_map(|residual| {
            let mut given = entry.postings.iter().filter(|posting| posting.elided);
            given.find_map(|posting| {
                let assertion = posting.balance_assertion.as_ref()?;
                (assertion.amount.commodity == residual.commodity)
                    .then_some((posting, assertion, residual))
            })
        });
        let date = words::date(&entry.date);
        let file = file_name(&entry.source_file);
        let would_hold = |(_, assertion, residual): &(_, &BalanceAssertion, &Amount)| {
            assertion.amount.quantity.sub(residual.quantity).ok()
        };
        let Some((assigned, held)) = assigned.and_then(|it| Some((it, would_hold(&it)?))) else {
            return KeepError::Unbalanced {
                description: entry.description.clone(),
                date,
                file,
            };
        };
        let (posting, assertion, residual) = assigned;
        let money = |quantity| written(&residual.commodity, &residual.style, quantity);
        KeepError::Balance {
            account: posting.account.0.clone(),
            date,
            asserted: money(assertion.amount.quantity),
            calculated: money(held),
            file,
            line: self.line_before(
                &entry.source_file,
                &posting.account,
                assertion.position.line,
                after,
            ),
        }
    }

    /// The line the balance of `account` on line `now` of `file` was on before
    /// the entries of `after` that aren't kept.
    fn line_before(&self, file: &Path, account: &AccountName, now: u32, after: &Journal) -> u32 {
        let given: Vec<Given> = Given::all(after).collect();
        let at = given
            .iter()
            .position(|given| given.line == now && given.file == file && given.account == *account);
        at.and_then(|at| {
            // The same balance can be given twice in a day.
            let nth = given[..at].iter().filter(|it| it.is(&given[at])).count();
            let mut same = self.given.iter().filter(|it| it.is(&given[at]));
            same.nth(nth)
        })
        .map_or(now, |before| before.line)
    }
}

impl Period {
    /// Whether its entries come to what the statement says.
    fn matches(&self) -> bool {
        self.total.is_some() && self.total == self.checkpoint.statement
    }

    /// Whether hledger's check of it passes.
    fn passes(&self) -> bool {
        self.held == self.asserted
    }

    /// Whether it matches its statement as it is in `new`, and didn't here.
    fn is_put_right(&self, new: &Self) -> bool {
        !self.matches() && new.matches()
    }

    fn is(&self, other: &Self) -> bool {
        let (a, b) = (&self.checkpoint, &other.checkpoint);
        (&a.account, &a.commodity, &a.date, a.inclusive)
            == (&b.account, &b.commodity, &b.date, b.inclusive)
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

/// `total` as a [`STATEMENT`] figure, with as many decimals as `old` has.
fn as_exact(total: Dec, old: &str) -> String {
    let places = old
        .split_once('.')
        .map_or(0, |(_, decimals)| decimals.len());
    let places = u32::try_from(places).unwrap_or(0);
    render_dec(to_places(total, places).unwrap_or(total), '.')
}
