//! Deposits (ARCHITECTURE §4.4): a deposit invoice books its amount to the
//! deposit account (I11), and the final invoice applies it with a fixed
//! adjustment row against that account, which debits the liability.
//!
//! [`InvoiceBooks::open_deposits`] lists what a customer still has on the
//! deposit account: every credit there tagged with the customer (a deposit
//! invoice booked, or a cash-books deposit applied), less every application.
//! Applications are counted from the documents that make them, so an
//! invoice not booked yet (a draft, or any cash-books invoice before its
//! payment) still uses its deposit up:
//!
//! - an invoice with a file is counted from its bill table (rows booked to
//!   the deposit account with a negative amount), never from the journal;
//! - a void invoice counts for nothing, its transactions included;
//! - a debit in the journal from anything else (a hand-written transfer)
//!   counts as it is.
//!
//! Each application uses up the deposit its row names (`Less deposit
//! (Invoice 104)` names 104, as a whole word) first, then the oldest.
//!
//! **Cash books, income on receipt** (`[invoicer] cash-deposits`, the
//! default) hold nothing on the deposit account: a deposit is income the day
//! it arrives, so a deposit invoice's credit is
//! what has been paid on it (its applied payments, up to its deposit rows),
//! and the applications are counted from the files as above. Voiding a final
//! invoice gives its deposit back to the customer for a reissue. With
//! `liability-until-final`, cash books read the journal as accrual books do.
//!
//! [`InvoiceBooks::apply_deposit`] writes that row into a draft, above its
//! final total, and recomputes the table.

use super::lifecycle::{Basis, received_by_account};
use super::spec::deposit_account;
use super::{BooksError, Document, InvoiceBooks, customer_of};
use crate::doc::Status;
use crate::draft;
use crate::index::DocumentIndex;
use crate::settings::CashDeposits;
use crate::table::BillTable;
use crate::table::columns::Role;
use crate::table::gfm::{self, Grid, Table, escape_cell};
use ledgeline_core::Dec;
use ledgeline_core::accrual::{CUSTOMER_TAG, INVOICE_TAG, VOID_TAG, tag_value};
use ledgeline_core::vault::VaultPath;
use serde::Serialize;
use std::collections::{BTreeMap, HashMap};

/// One deposit with something left on it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OpenDeposit {
    /// The deposit invoice's number (`invoice:` on its transaction), when it
    /// has one.
    pub number: Option<String>,
    /// Its file, when it has one.
    pub path: Option<VaultPath>,
    /// The transaction's date.
    pub date: String,
    /// The transaction's description.
    pub description: String,
    /// What it put on the deposit account.
    #[serde(serialize_with = "super::dec_text")]
    pub credited: Dec,
    /// What is left of it.
    #[serde(serialize_with = "super::dec_text")]
    pub remaining: Dec,
}

/// A customer's deposits.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OpenDeposits {
    /// The customer (`customer:` tag value).
    pub customer: String,
    /// The deposit account.
    pub account: String,
    /// The commodity.
    pub commodity: String,
    /// Every credit less every application. Negative when more was applied
    /// than deposited (a problem to look at).
    #[serde(serialize_with = "super::dec_text")]
    pub balance: Dec,
    /// The deposits with something left, oldest first.
    pub deposits: Vec<OpenDeposit>,
}

/// A deposit received in cash books that no finished final invoice has used
/// up yet ([`InvoiceBooks::deposits_awaiting_final`]): changing
/// `cash-deposits` now would count it twice or never (settings plan D5).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WaitingDeposit {
    /// The deposit invoice's number.
    pub number: String,
    /// Its customer, as the books name them (`customer:`).
    pub customer: String,
    /// The deposit invoice's date.
    pub date: String,
    /// What is still waiting, in the invoice's money style (`$1,500.00`).
    pub waiting: String,
    /// Where its payments actually booked (the revenue account, or the
    /// deposit account), whatever the setting says now.
    pub booked_to: Vec<String>,
}

/// **Apply deposit**: write a row applying `deposit` to draft `number`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApplyDeposit {
    /// The draft.
    pub number: String,
    /// The deposit invoice's number (an [`OpenDeposit::number`]).
    pub deposit: String,
    /// How much; all that is left of the deposit when `None`, capped at the
    /// draft's total.
    pub amount: Option<Dec>,
}

/// What [`InvoiceBooks::apply_deposit`] wrote.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DepositApplied {
    /// The draft.
    pub number: String,
    /// The file.
    pub path: VaultPath,
    /// The deposit.
    pub deposit: String,
    /// The amount applied (positive).
    #[serde(serialize_with = "super::dec_text")]
    pub amount: Dec,
    /// The row's description.
    pub row: String,
    /// The draft's new total.
    #[serde(serialize_with = "super::dec_text")]
    pub total: Dec,
}

/// Whether `text` holds `word` with no letter or digit on either side.
pub(super) fn names(text: &str, word: &str) -> bool {
    !word.is_empty()
        && text.match_indices(word).any(|(at, _)| {
            let before = text[..at].chars().next_back();
            let after = text[at + word.len()..].chars().next();
            !before.is_some_and(char::is_alphanumeric) && !after.is_some_and(char::is_alphanumeric)
        })
}

/// One application to allocate.
struct Use {
    date: String,
    description: String,
    amount: Dec,
}

impl InvoiceBooks {
    /// The deposits the customer of invoice `number` has open on the deposit
    /// account, for applying to it (its own rows aside).
    ///
    /// # Errors
    /// As [`InvoiceBooks::document`] and [`InvoiceBooks::customer`].
    pub fn open_deposits(
        &self,
        index: &DocumentIndex,
        number: &str,
    ) -> Result<OpenDeposits, BooksError> {
        let document = self.document(index, number)?;
        let customer = self.customer(index, &document)?;
        let loaded = self.load()?;
        let journal = loaded.journal();
        let account = deposit_account(index.settings(), journal);
        let settings = index.settings();
        let money = index.money();
        let commodity = document.invoice.bill_table().ok().flatten().map_or_else(
            || money.style(None).commodity().to_string(),
            |t| money.for_table(t).commodity().to_string(),
        );

        // Cash books: a deposit is income when it arrives, so nothing is
        // held on the deposit account; a deposit invoice's credit is what it
        // has been paid (its applied payments), up to its deposit rows.
        let cash = Basis::of(&loaded) == Basis::Cash
            && settings.cash_deposits == CashDeposits::IncomeOnReceipt;

        // Every document by number, and the applications this customer's
        // other documents make: from the index (each document's header and
        // booked rows), never the files (review RC-15).
        let mut statuses: BTreeMap<String, Option<Status>> = BTreeMap::new();
        let mut paths: BTreeMap<String, VaultPath> = BTreeMap::new();
        let mut uses: Vec<Use> = Vec::new();
        let mut deposits: Vec<OpenDeposit> = Vec::new();
        // Whether a customer note is this customer, by the note a link
        // resolves to (a customer's documents all name the same note).
        let mut same_customer: HashMap<VaultPath, bool> = HashMap::new();
        for doc in index.docs() {
            let Some(n) = doc.number() else { continue };
            statuses.insert(n.to_string(), doc.header.status);
            paths.insert(n.to_string(), doc.path.clone());
            let Some(summary) = doc
                .summary
                .as_ref()
                .filter(|s| s.accounts.contains(&account))
            else {
                continue;
            };
            // A number two documents share names neither (`document`).
            if n == number
                || doc.header.status == Some(Status::Void)
                || index.by_number(n).len() != 1
            {
                continue;
            }
            let link = doc.header.invoicee.link.as_deref();
            let Some(note) = link.and_then(|l| index.site().resolve_wikilink(&doc.path, l)) else {
                continue;
            };
            let mine = *same_customer.entry(note.path.clone()).or_insert_with(|| {
                customer_of(index, &doc.path, link)
                    .is_ok_and(|c| c.ledger_customer == customer.ledger_customer)
            });
            if !mine {
                continue;
            }
            let mut deposited = Dec::zero();
            for row in summary.booked.iter().filter(|r| r.account == account) {
                if row.amount.mantissa < 0 {
                    uses.push(Use {
                        date: doc.header.date.clone().unwrap_or_default(),
                        description: row.description.clone(),
                        amount: row.amount.neg().map_err(|_| BooksError::Overflow)?,
                    });
                } else {
                    deposited = deposited
                        .add(row.amount)
                        .map_err(|_| BooksError::Overflow)?;
                }
            }
            if cash && deposited.mantissa > 0 && doc.header.status == Some(Status::Sent) {
                let received = received_on(&loaded, n, &customer.ledger_customer, &commodity)?;
                let credited = if received < deposited {
                    received
                } else {
                    deposited
                };
                if credited.mantissa > 0 {
                    deposits.push(OpenDeposit {
                        number: Some(n.to_string()),
                        path: Some(doc.path.clone()),
                        date: doc.header.date.clone().unwrap_or_default(),
                        description: doc.title.clone(),
                        credited,
                        remaining: credited,
                    });
                }
            }
        }

        // Accrual books (and cash books holding deposits in the liability):
        // the journal's credits, and the debits nothing above counts.
        for txn in journal.transactions.iter().filter(|_| !cash) {
            let tagged = tag_value(&txn.tags, INVOICE_TAG).map(str::to_string);
            let status = tagged.as_ref().and_then(|n| statuses.get(n).copied());
            if status == Some(Some(Status::Void)) {
                continue;
            }
            for posting in &txn.postings {
                if posting.account.as_str() != account
                    || posting.generated.is_some()
                    || tag_value(&posting.tags, CUSTOMER_TAG)
                        != Some(customer.ledger_customer.as_str())
                {
                    continue;
                }
                let Some(amount) = posting
                    .amounts
                    .iter()
                    .find(|a| a.commodity.as_str() == commodity)
                else {
                    continue;
                };
                let q = amount.quantity;
                if q.mantissa < 0 {
                    let credited = q.neg().map_err(|_| BooksError::Overflow)?;
                    deposits.push(OpenDeposit {
                        number: tagged.clone(),
                        path: tagged.as_ref().and_then(|n| paths.get(n).cloned()),
                        date: txn.date.clone(),
                        description: txn.description.clone(),
                        credited,
                        remaining: credited,
                    });
                } else if q.mantissa > 0 && status.is_none() {
                    uses.push(Use {
                        date: txn.date.clone(),
                        description: txn.description.clone(),
                        amount: q,
                    });
                } else if q.mantissa > 0 && tag_value(&txn.tags, VOID_TAG).is_some() {
                    // The reversal of a credit whose file is gone.
                    uses.push(Use {
                        date: txn.date.clone(),
                        description: txn.description.clone(),
                        amount: q,
                    });
                }
            }
        }
        deposits.sort_by(|a, b| a.date.cmp(&b.date));
        uses.sort_by(|a, b| a.date.cmp(&b.date));

        let mut balance = Dec::zero();
        for deposit in &deposits {
            balance = balance
                .add(deposit.credited)
                .map_err(|_| BooksError::Overflow)?;
        }
        for used in &uses {
            balance = balance.sub(used.amount).map_err(|_| BooksError::Overflow)?;
            use_up(&mut deposits, used)?;
        }
        deposits.retain(|d| d.remaining.mantissa > 0);
        Ok(OpenDeposits {
            customer: customer.ledger_customer,
            account,
            commodity,
            balance,
            deposits,
        })
    }

    /// The deposits cash books received that no finished final invoice has
    /// used up yet (settings plan D5): changing `cash-deposits` while any
    /// is waiting would count it twice (revenue at receipt, then again at
    /// the final invoice) or never. Empty in accrual books.
    ///
    /// Read from where each deposit's payments actually booked
    /// ([`received_by_account`]), never from the setting, which may already
    /// have been edited by hand. A final invoice is finished once it is
    /// sent and paid in full by the books (`states`); a draft or an unpaid
    /// final invoice that applies a deposit still waits on it.
    ///
    /// # Errors
    /// When the books can't be loaded.
    pub fn deposits_awaiting_final(
        &self,
        index: &DocumentIndex,
        states: &crate::reconcile::BookStates,
    ) -> Result<Vec<WaitingDeposit>, BooksError> {
        let loaded = self.load()?;
        if Basis::of(&loaded) != Basis::Cash {
            return Ok(Vec::new());
        }
        let account = deposit_account(index.settings(), loaded.journal());
        let note_of = |doc: &crate::index::IndexedDoc| {
            doc.header
                .invoicee
                .link
                .as_deref()
                .and_then(|l| index.site().resolve_wikilink(&doc.path, l))
                .map(|note| note.path.clone())
        };
        let usable = |doc: &&crate::index::IndexedDoc| {
            doc.header.status != Some(Status::Void)
                && doc.number().is_some_and(|n| index.by_number(n).len() == 1)
        };
        let mut received: Vec<Received> = Vec::new();
        for doc in index.docs().filter(usable) {
            let (Some(number), Some(summary)) = (doc.number(), doc.summary.as_ref()) else {
                continue;
            };
            let deposited = summary
                .booked
                .iter()
                .filter(|r| r.account == account && r.amount.mantissa > 0)
                .try_fold(Dec::zero(), |sum, r| sum.add(r.amount))
                .map_err(|_| BooksError::Overflow)?;
            if deposited.mantissa <= 0 {
                continue;
            }
            let Some(customer_note) = note_of(doc) else {
                continue;
            };
            let Ok(customer) = customer_of(index, &doc.path, doc.header.invoicee.link.as_deref())
            else {
                continue;
            };
            let by_account = received_by_account(
                &loaded,
                number,
                &customer.ledger_customer,
                &summary.commodity,
            )?;
            let total = by_account
                .iter()
                .try_fold(Dec::zero(), |sum, (_, d)| sum.add(*d))
                .map_err(|_| BooksError::Overflow)?;
            if total.mantissa <= 0 {
                continue;
            }
            received.push(Received {
                number: number.to_string(),
                customer_note,
                customer: customer.ledger_customer,
                date: doc.header.date.clone().unwrap_or_default(),
                commodity: summary.commodity.clone(),
                left: if total < deposited { total } else { deposited },
                booked_to: by_account.into_iter().map(|(a, _)| a).collect(),
            });
        }
        if received.is_empty() {
            return Ok(Vec::new());
        }
        received.sort_by(|a, b| a.date.cmp(&b.date));
        // What finished final invoices used, oldest first.
        let mut uses: Vec<(VaultPath, Use)> = Vec::new();
        for doc in index.docs().filter(usable) {
            let Some(summary) = doc.summary.as_ref() else {
                continue;
            };
            if doc.header.status != Some(Status::Sent) || states.is_open(doc) {
                continue;
            }
            let Some(note) = note_of(doc) else { continue };
            for row in summary
                .booked
                .iter()
                .filter(|r| r.account == account && r.amount.mantissa < 0)
            {
                uses.push((
                    note.clone(),
                    Use {
                        date: doc.header.date.clone().unwrap_or_default(),
                        description: row.description.clone(),
                        amount: row.amount.neg().map_err(|_| BooksError::Overflow)?,
                    },
                ));
            }
        }
        uses.sort_by(|a, b| a.1.date.cmp(&b.1.date));
        for (note, used) in &uses {
            let mut mine: Vec<&mut Received> = received
                .iter_mut()
                .filter(|r| r.customer_note == *note)
                .collect();
            use_up(&mut mine, used)?;
        }
        let money = index.money();
        Ok(received
            .into_iter()
            .filter(|r| r.left.mantissa > 0)
            .map(|r| WaitingDeposit {
                waiting: money.style(Some(r.commodity.as_str())).format(r.left),
                number: r.number,
                customer: r.customer,
                date: r.date,
                booked_to: r.booked_to,
            })
            .collect())
    }

    /// **Apply deposit** (§4.4): write a `Less deposit (Invoice N)` row
    /// booked to the deposit account, for the amount asked (else all that is
    /// left, capped at the draft's total), above the draft's final total, and
    /// recompute the table. Drafts only: a sent invoice is edited in the
    /// editor and re-booked.
    ///
    /// # Errors
    /// [`BooksError::Status`] for an invoice that isn't a draft;
    /// [`BooksError::Refused`] for a deposit that isn't open, an amount over
    /// what is left or over the total, or a bill table without a books
    /// column; [`BooksError::Draft`] when the file changed since it was read.
    pub fn apply_deposit(
        &self,
        index: &mut DocumentIndex,
        request: &ApplyDeposit,
    ) -> Result<DepositApplied, BooksError> {
        let document = self.document(index, &request.number)?;
        if document.invoice.header().status != Some(Status::Draft) {
            return Err(BooksError::Status {
                number: request.number.clone(),
                status: document.status_text(),
                hint: "a deposit is applied to a draft (edit a sent invoice, then re-book it)"
                    .into(),
            });
        }
        let open = self.open_deposits(index, &request.number)?;
        let deposit = open
            .deposits
            .iter()
            .find(|d| d.number.as_deref() == Some(request.deposit.as_str()))
            .ok_or_else(|| {
                BooksError::Refused(format!(
                    "{} has no open deposit numbered {}",
                    open.customer, request.deposit
                ))
            })?;
        let settings = index.settings();
        let money = index.money();
        let table = document
            .invoice
            .bill_table()
            .ok()
            .flatten()
            .cloned()
            .ok_or_else(|| BooksError::Refused(format!("{} has no bill table", document.path)))?;
        let style = money.for_table(&table);
        let evaluation = table
            .evaluate(&settings.words, &style)
            .map_err(|e| BooksError::Refused(format!("{}: {e}", document.path)))?;
        let amount = match request.amount {
            Some(amount) if amount > deposit.remaining || amount.mantissa <= 0 => {
                return Err(BooksError::Refused(format!(
                    "deposit {} has {} left; apply more than zero and no more than that",
                    request.deposit,
                    style.format(deposit.remaining)
                )));
            }
            Some(amount) => amount,
            None if deposit.remaining < evaluation.total => deposit.remaining,
            None => evaluation.total,
        };
        if amount > evaluation.total {
            return Err(BooksError::Refused(format!(
                "applying {} would take invoice {} below zero ({})",
                style.format(amount),
                request.number,
                style.format(evaluation.total)
            )));
        }
        let columns = table.columns();
        let books_col = columns.find(Role::Books).ok_or_else(|| {
            BooksError::Refused(format!(
                "{}'s bill table has no books column (an italic *Account* header, last) for the \
                 deposit row's account",
                document.path
            ))
        })?;
        let description = format!(
            "{} (Invoice {})",
            settings.words.deposit.first(),
            request.deposit
        );
        let negative = amount.neg().map_err(|_| BooksError::Overflow)?;
        let width = table.table().grid.header.len();
        let row: Vec<String> = (0..width)
            .map(|col| match columns.role(col) {
                Role::Description => escape_cell(&description),
                Role::Amount => escape_cell(&style.format(negative)),
                _ if col == books_col => escape_cell(&open.account),
                _ => String::new(),
            })
            .collect();
        let at = evaluation
            .final_total
            .unwrap_or(table.table().grid.rows.len());
        let mut rows = table.table().grid.rows.clone();
        rows.insert(at, row);
        let grown = Table {
            grid: Grid {
                rows,
                ..table.table().grid.clone()
            },
            ..table.table().clone()
        };
        let grown = BillTable::from_table(grown, &settings.words)
            .map_err(|e| BooksError::Refused(e.to_string()))?
            .ok_or_else(|| BooksError::Refused("the bill table was lost".into()))?;
        let recalc = grown
            .recompute(&settings.words, &style)
            .map_err(|e| BooksError::Refused(e.to_string()))?;
        let edits = recalc
            .table
            .edits(document.invoice.source())
            .map_err(|e| BooksError::Refused(e.to_string()))?;
        let text = gfm::apply_edits(document.invoice.source(), &edits);
        let path = document.path.clone();
        save(self, index, &document, &text)?;
        Ok(DepositApplied {
            number: request.number.clone(),
            path,
            deposit: request.deposit.clone(),
            amount,
            row: description,
            total: recalc.evaluation.total,
        })
    }
}

/// Cash books: what the payments applied to invoice `number` brought in,
/// for `customer` in `commodity` ([`received_by_account`], summed).
/// A deposit an application uses up ([`use_up`]).
trait Pot {
    /// The deposit invoice's number, when it has one.
    fn number(&self) -> Option<&str>;
    /// What is left of it.
    fn remaining(&mut self) -> &mut Dec;
}

impl<T: Pot> Pot for &mut T {
    fn number(&self) -> Option<&str> {
        (**self).number()
    }

    fn remaining(&mut self) -> &mut Dec {
        (**self).remaining()
    }
}

impl Pot for OpenDeposit {
    fn number(&self) -> Option<&str> {
        self.number.as_deref()
    }

    fn remaining(&mut self) -> &mut Dec {
        &mut self.remaining
    }
}

/// Take `used` from `pots` (oldest first): the deposit its description
/// names (as a whole word) first, then the oldest with something left.
fn use_up<P: Pot>(pots: &mut [P], used: &Use) -> Result<(), BooksError> {
    let mut left = used.amount;
    let named = pots.iter_mut().position(|d| {
        d.remaining().mantissa > 0 && d.number().is_some_and(|n| names(&used.description, n))
    });
    let order: Vec<usize> = named.into_iter().chain(0..pots.len()).collect();
    for at in order {
        if left.mantissa <= 0 {
            break;
        }
        let remaining = pots[at].remaining();
        if remaining.mantissa <= 0 {
            continue;
        }
        let take = if *remaining < left { *remaining } else { left };
        *remaining = remaining.sub(take).map_err(|_| BooksError::Overflow)?;
        left = left.sub(take).map_err(|_| BooksError::Overflow)?;
    }
    Ok(())
}

/// A deposit received in cash books, while [`InvoiceBooks::deposits_awaiting_final`]
/// counts what finished final invoices used of it.
struct Received {
    number: String,
    customer_note: VaultPath,
    customer: String,
    date: String,
    commodity: String,
    left: Dec,
    booked_to: Vec<String>,
}

impl Pot for Received {
    fn number(&self) -> Option<&str> {
        Some(&self.number)
    }

    fn remaining(&mut self) -> &mut Dec {
        &mut self.left
    }
}

fn received_on(
    loaded: &ledgeline_core::accrual::ops::Loaded,
    number: &str,
    customer: &str,
    commodity: &str,
) -> Result<Dec, BooksError> {
    received_by_account(loaded, number, customer, commodity)?
        .into_iter()
        .try_fold(Dec::zero(), |sum, (_, d)| sum.add(d))
        .map_err(|_| BooksError::Overflow)
}

fn save(
    books: &InvoiceBooks,
    index: &mut DocumentIndex,
    document: &Document,
    text: &str,
) -> Result<(), BooksError> {
    draft::save(
        index,
        books.vault(),
        &document.path,
        text,
        &document.revision,
    )?;
    Ok(())
}
