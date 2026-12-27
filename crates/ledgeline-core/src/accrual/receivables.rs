//! Receivables and payables from the books (invoicer L4, ARCHITECTURE §4.6):
//! each document's settlement, the open ones per settlement account, aging,
//! days sales outstanding and average days to pay.
//!
//! # What counts
//!
//! - A **document** is an invoice-side settlement posting: a receivable debit
//!   (an invoice) or a payable credit (a bill), real and written, with one
//!   cost-free amount, outside recognition entries — numbered by its
//!   transaction's `invoice:` tag or not (a hand-written invoice, an opening
//!   balance).
//! - It is **settled** through `match:` links first: every payment-side
//!   member of its link counts, whether the link is complete or still open
//!   ([`crate::matching::LinkIndex::is_open`]: one invoice, several payments
//!   — N:1). A link with several documents is settled oldest first. Without
//!   a link, [`Matching`] decides.
//! - A settlement is a [`SettlementKind::Void`] when it is a void reversal
//!   (header [`VOID_TAG`]), a [`SettlementKind::Payment`] when its
//!   transaction moves money (a cash leg, or any other asset that is not a
//!   receivable or payable — QuickBooks' "Undeposited Funds"), and a
//!   [`SettlementKind::Credit`] otherwise (a credit note, a write-off).
//! - A payment-side posting applied to no document is **unapplied**: money
//!   received (or paid) and not matched to a document — the party's credit.
//!
//! Everything is exact [`Dec`] arithmetic; the two ratios (DSO and average
//! days to pay) are rounded once, half away from zero, at the end.
//!
//! The due date is the document's [`DUE_TAG`], else its date plus
//! [`ReceivablesOptions::default_terms_days`].
//!
//! # How payments are matched ([`Matching`])
//!
//! `match:` links are how Ledgeline and Invoicer record a settlement, but
//! they are optional: books kept without them (QuickBooks-style: a payment
//! names its invoice, or names nothing) are read the way the caller asks
//! (the shared `receivableMatching` preference; Reporter's `[reporter]
//! aging-match` overrides it):
//!
//! - [`Matching::Tagged`], the default: a valid `match:` link first, as
//!   above; else the payment's own number ([`match_number`]: `invoice:`, or
//!   for a payable `bill:` before `invoice:`, on the posting or its
//!   transaction) settles that document, and what is left of the payment
//!   stays **unapplied** (an overpayment is the customer's credit); a
//!   payment with no number, or one that names no open document, is
//!   applied **first in, first out**.
//! - [`Matching::Links`]: links only. Every unlinked payment is unapplied.
//! - [`Matching::Fifo`]: every payment first in, first out; links and
//!   numbers are ignored.
//!
//! Each [`Settlement`] says which of the three applied it
//! ([`SettlementSource`]), so a view can say "matched by invoice number" or
//! "matched oldest first" where no link was written.
//!
//! First in, first out works per settlement account, commodity and party
//! ([`fifo_party`]: the posting's or transaction's `customer:`/`vendor:`,
//! else any posting's, else the payee): each payment, oldest first, settles
//! the oldest documents still open, and what is left is unapplied. A payment
//! dated before the document it settles (a deposit) settles it on the
//! document's date.
//!
//! # Refunds
//!
//! A receivable debit (payable credit) whose transaction moves money the
//! other way through a cash-typed account and books no revenue (expense,
//! for a payable) — money handed back — is a **refund** ([`is_refund`]),
//! never a new document, whether or not it carries an `invoice:` tag:
//!
//! 1. It uses up the party's credit standing on its date, oldest first,
//!    before any later document can take that credit first in, first out
//!    (payments, documents and refunds are applied in date order).
//! 2. What no credit covers reverses money already received
//!    ([`SettlementKind::Refund`]): on the document its `invoice:` tag
//!    names, else on the party's documents most recently paid. That much of
//!    the document is owed again from the refund's date.
//! 3. Only what is left after both is an unnumbered document: money the
//!    party now owes back. A refund never takes a number, so an `invoice:`
//!    tag on it can't make a number booked twice.
//!
//! # Reconciling to the account balance
//!
//! [`Receivables::position`] sums a role per commodity as of a day: what the
//! documents still owe, less the unapplied credit, plus what the engine
//! can't itemise (a posting with several amounts or a cost, a virtual or
//! automated posting, a recognition entry) is exactly the settlement
//! accounts' balance on that day, whichever matching is used.
//!
//! [`ReceivablesOptions::as_of`] reads the books as they stood at the end of
//! a day: nothing dated after it is a document or a payment.

use super::schedule::Party;
use super::settle::party_of;
use super::{
    AccrualRole, AccrualRoles, DUE_TAG, FxHashMap, INVOICE_TAG, VOID_TAG, day_of, is_iso_date,
    iso_of, tag_value,
};
use crate::decimal::Dec;
use crate::matching::{self, MATCH_TAG, PostingRef};
use crate::model::{Journal, PostingType};
use crate::projections::is_generated;
use std::collections::BTreeMap;

/// Default net terms, in days, for a document with no `due:` tag.
pub const DEFAULT_TERMS_DAYS: u32 = 30;

/// A payable's own number tag, read before [`INVOICE_TAG`] by
/// [`match_number`] (QuickBooks' "bill no.").
pub const BILL_TAG: &str = "bill";

/// How payments are applied to documents (see the module docs).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Matching {
    /// `match:` links only.
    Links,
    /// Links, then the payment's own number, then first in, first out: the
    /// default, so books without links still settle.
    #[default]
    Tagged,
    /// First in, first out only.
    Fifo,
}

impl Matching {
    /// Each matching by its preference value (`receivableMatching`), the
    /// default's first after links: `links`, `invoice-tag`, `fifo`.
    pub const NAMES: [(&'static str, Matching); 3] = [
        ("links", Matching::Links),
        ("invoice-tag", Matching::Tagged),
        ("fifo", Matching::Fifo),
    ];

    /// Its preference value.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Links => "links",
            Self::Tagged => "invoice-tag",
            Self::Fifo => "fifo",
        }
    }

    /// The matching a preference value names, if any.
    #[must_use]
    pub fn of_name(name: &str) -> Option<Self> {
        Self::NAMES
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, matching)| *matching)
    }
}

/// How receivables are read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReceivablesOptions {
    /// Net terms for a document with no `due:` tag.
    pub default_terms_days: u32,
    /// How payments are applied.
    pub matching: Matching,
    /// Read the books as of the end of this day (`YYYY-MM-DD`): postings
    /// dated after it are left out. `None` reads everything.
    pub as_of: Option<String>,
}

impl Default for ReceivablesOptions {
    fn default() -> Self {
        Self {
            default_terms_days: DEFAULT_TERMS_DAYS,
            matching: Matching::default(),
            as_of: None,
        }
    }
}

/// The number a settlement posting names its document by: the posting's
/// own tag, else its transaction's; for a payable, `bill:` before
/// `invoice:`. Blank values are no number.
#[must_use]
pub fn match_number<'t>(
    role: AccrualRole,
    txn: &'t crate::model::Transaction,
    posting: &'t crate::model::Posting,
) -> Option<&'t str> {
    let names: &[&str] = match role {
        AccrualRole::Payable => &[BILL_TAG, INVOICE_TAG],
        _ => &[INVOICE_TAG],
    };
    names.iter().find_map(|name| {
        tag_value(&posting.tags, name)
            .or_else(|| tag_value(&txn.tags, name))
            .filter(|n| !n.is_empty())
    })
}

/// Whose first-in-first-out queue a settlement posting is in: its
/// `customer:`/`vendor:` (posting, then transaction), else any of its
/// transaction's postings' (an invoice tags its revenue lines), else the
/// payee (the description before `|`), trimmed.
#[must_use]
pub fn fifo_party(txn: &crate::model::Transaction, posting: &crate::model::Posting) -> String {
    named_party(txn, posting).map_or_else(
        || {
            txn.description
                .split('|')
                .next()
                .unwrap_or_default()
                .trim()
                .to_string()
        },
        |party| party.name,
    )
}

/// [`fifo_party`]'s tag, if there is one.
fn named_party(txn: &crate::model::Transaction, posting: &crate::model::Posting) -> Option<Party> {
    party_of(txn, posting).or_else(|| {
        txn.postings
            .iter()
            .find_map(|p| party_of(txn, p).filter(|_| !p.tags.is_empty()))
    })
}

/// Which of `docs`, documents with the number `payment` names, it can be
/// about: its own party's if there are any. Failing that, any of them for an
/// invoice, but for a bill none that names another vendor: vendors number
/// their own bills, so two of them can both send a bill 101.
fn documents_named_by(
    journal: &Journal,
    documents: &[DocumentStatus],
    docs: &[usize],
    payment: &Payment,
) -> Vec<usize> {
    let entry = |at: PostingRef| {
        let txn = &journal.transactions[at.position];
        (txn, &txn.postings[at.posting])
    };
    let usable = || {
        docs.iter()
            .copied()
            .filter(|&i| documents[i].commodity == payment.commodity)
    };
    let own: Vec<usize> = usable()
        .filter(|&i| {
            let (txn, posting) = entry(documents[i].at);
            fifo_party(txn, posting) == payment.queue
        })
        .collect();
    if !own.is_empty() {
        return own;
    }
    let named = |at: PostingRef| {
        let (txn, posting) = entry(at);
        named_party(txn, posting).is_some()
    };
    let payer_named = named(payment.at);
    usable()
        .filter(|&i| {
            payment.role != AccrualRole::Payable || !payer_named || !named(documents[i].at)
        })
        .collect()
}

/// What settled (part of) a document.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SettlementKind {
    /// Money: the settling transaction has a cash leg.
    Payment,
    /// The document's void reversal.
    Void,
    /// Anything else on the payment side: a credit note, a write-off.
    Credit,
    /// A refund that hands back money paid on the document, with no credit
    /// left to use up: it reopens that much of the document. Its amount is
    /// a positive magnitude, counted back into what is owed.
    Refund,
}

/// How a settlement was matched to its document.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SettlementSource {
    /// A `match:` link written in the journal.
    Link,
    /// The payment names the document's number ([`match_number`]).
    Number,
    /// First in, first out: the party's oldest open document.
    Fifo,
}

impl SettlementSource {
    /// `link`, `number` or `fifo`.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Link => "link",
            Self::Number => "number",
            Self::Fifo => "fifo",
        }
    }
}

/// One settlement applied to a document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settlement {
    /// The payment-side posting.
    pub at: PostingRef,
    /// Its date.
    pub date: String,
    /// The part of it applied to this document: a positive magnitude.
    pub amount: Dec,
    /// Payment, void or credit.
    pub kind: SettlementKind,
    /// How it was matched.
    pub source: SettlementSource,
}

/// Where a payment stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PaymentState {
    /// Nothing applied.
    Open,
    /// Some applied, some outstanding.
    Partial,
    /// Settled in full by payments or credits.
    Paid,
    /// Settled by its void reversal.
    Void,
}

/// Where a document's due date came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DueSource {
    /// Its `due:` tag.
    Tag,
    /// Its date plus the default terms.
    Terms,
}

/// One document and its settlement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocumentStatus {
    /// Its settlement posting.
    pub at: PostingRef,
    /// Invoice (receivable) or bill (payable).
    pub role: AccrualRole,
    /// The receivable or payable account.
    pub account: String,
    /// Its commodity.
    pub commodity: String,
    /// Its `invoice:` number, when numbered.
    pub number: Option<String>,
    /// Its customer or vendor.
    pub party: Option<Party>,
    /// Its date.
    pub date: String,
    /// When it falls due.
    pub due: String,
    /// Where `due` came from.
    pub due_source: DueSource,
    /// Its amount: a positive magnitude.
    pub amount: Dec,
    /// What its settlements cover: a positive magnitude, at most `amount`.
    pub settled: Dec,
    /// `amount - settled`.
    pub outstanding: Dec,
    /// The `match:` link it is in.
    pub link: Option<String>,
    /// Its settlements, oldest first.
    pub settlements: Vec<Settlement>,
    /// How it was matched: the least certain of its settlements' sources
    /// (a link, then a number, then first in, first out); `None` with no
    /// settlement.
    pub source: Option<SettlementSource>,
    /// Open, partial, paid or void.
    pub state: PaymentState,
}

impl DocumentStatus {
    /// What was outstanding at the end of `date`: the amount less the
    /// settlements dated on or before it (the whole amount before the
    /// document's own date is still counted — callers filter by date).
    ///
    /// # Panics
    /// Never: amounts come from one parsed journal, far below `i128`.
    #[must_use]
    pub fn outstanding_on(&self, date: &str) -> Dec {
        self.settlements
            .iter()
            .filter(|s| s.date.as_str() <= date)
            .fold(self.amount, |left, s| match s.kind {
                SettlementKind::Refund => left.add(s.amount).unwrap_or(left),
                _ => left.sub(s.amount).unwrap_or(left),
            })
    }

    /// Money received on it by the end of `date` that no refund has handed
    /// back yet: what a refund can still reverse.
    fn reversible_on(&self, date: &str) -> Dec {
        self.settlements
            .iter()
            .filter(|s| s.date.as_str() <= date)
            .fold(Dec::zero(), |sum, s| match s.kind {
                SettlementKind::Payment => sum.add(s.amount).unwrap_or(sum),
                SettlementKind::Refund => sum.sub(s.amount).unwrap_or(sum),
                SettlementKind::Void | SettlementKind::Credit => sum,
            })
    }

    /// The day money was last received on it, by the end of `date`.
    fn last_paid_on(&self, date: &str) -> Option<&str> {
        self.settlements
            .iter()
            .filter(|s| s.kind == SettlementKind::Payment && s.date.as_str() <= date)
            .map(|s| s.date.as_str())
            .max()
    }

    /// The date it was settled in full (its last settlement), when it was.
    #[must_use]
    pub fn settled_on(&self) -> Option<&str> {
        match self.state {
            PaymentState::Paid | PaymentState::Void => {
                self.settlements.last().map(|s| s.date.as_str())
            }
            PaymentState::Open | PaymentState::Partial => None,
        }
    }

    /// Days past due on `today`: negative before the due date.
    #[must_use]
    pub fn days_past_due(&self, today: &str) -> i32 {
        day_of(today) - day_of(&self.due)
    }
}

/// A payment-side settlement posting in no settlement link: none, or a
/// broken one (so it is applied to nothing).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unapplied {
    /// The posting.
    pub at: PostingRef,
    /// Receivable or payable.
    pub role: AccrualRole,
    /// The account.
    pub account: String,
    /// Its commodity.
    pub commodity: String,
    /// Its date.
    pub date: String,
    /// A positive magnitude.
    pub amount: Dec,
    /// Its transaction's `invoice:` number, if it names one.
    pub number: Option<String>,
    /// Its customer or vendor.
    pub party: Option<Party>,
    /// Whose credit it is: its [`fifo_party`] (the tagged party, else the
    /// payee), so an untagged credit still has a name.
    pub queue: String,
}

/// An aging bucket: days past due.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum AgingBucket {
    /// Not yet due.
    Current,
    /// 1–30 days past due.
    Days1To30,
    /// 31–60.
    Days31To60,
    /// 61–90.
    Days61To90,
    /// 91 and more.
    Over90,
}

impl AgingBucket {
    /// Every bucket, youngest first.
    pub const ALL: [AgingBucket; 5] = [
        AgingBucket::Current,
        AgingBucket::Days1To30,
        AgingBucket::Days31To60,
        AgingBucket::Days61To90,
        AgingBucket::Over90,
    ];

    /// The bucket for `days` past due.
    #[must_use]
    pub fn of(days: i32) -> Self {
        match days {
            ..=0 => Self::Current,
            1..=30 => Self::Days1To30,
            31..=60 => Self::Days31To60,
            61..=90 => Self::Days61To90,
            _ => Self::Over90,
        }
    }

    /// Its column label.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Current => "Current",
            Self::Days1To30 => "1–30",
            Self::Days31To60 => "31–60",
            Self::Days61To90 => "61–90",
            Self::Over90 => "91+",
        }
    }

    fn slot(self) -> usize {
        self as usize
    }
}

/// One settlement account's aging in one commodity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgingRow {
    /// The receivable or payable account.
    pub account: String,
    /// The commodity.
    pub commodity: String,
    /// Outstanding per bucket, in [`AgingBucket::ALL`] order.
    pub buckets: [Dec; 5],
    /// Documents per bucket.
    pub counts: [usize; 5],
    /// The sum of the buckets.
    pub total: Dec,
    /// The oldest due date among the overdue documents.
    pub oldest_overdue: Option<String>,
}

/// Days sales outstanding over a window, in one commodity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dso {
    /// The commodity.
    pub commodity: String,
    /// Outstanding at the end of the window, from documents dated in it or
    /// before.
    pub outstanding: Dec,
    /// Documents dated in the window: the credit sales (or purchases).
    pub billed: Dec,
    /// The window's length.
    pub days: u32,
    /// `outstanding / billed × days`, to one decimal; `None` with nothing
    /// billed.
    pub value: Option<Dec>,
}

/// Average days from document to full settlement by payment, in one role.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DaysToPay {
    /// How many paid documents it averages (voids are left out).
    pub documents: usize,
    /// The mean, to one decimal; `None` with no paid documents.
    pub average: Option<Dec>,
}

/// One role's standing in one commodity on a day
/// ([`Receivables::position`]): what is owed, the credit not yet applied,
/// and what reconciles them to the settlement accounts' balance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Position {
    /// The commodity.
    pub commodity: String,
    /// What the documents dated on or before the day still owe at its end.
    pub outstanding: Dec,
    /// How many documents owe it.
    pub documents: usize,
    /// Payments and credits dated on or before the day and applied to no
    /// document by its end: a positive magnitude.
    pub unapplied: Dec,
    /// How many payment-side postings hold it.
    pub credits: usize,
    /// What the engine can't itemise (signed: positive is owed): a posting
    /// with several amounts or a cost, a virtual or automated posting, a
    /// recognition entry, a void of a credit.
    pub not_itemised: Dec,
    /// `outstanding - unapplied + not_itemised`: the settlement accounts'
    /// balance on the day (for a payable, the balance negated, so positive
    /// is owed by you).
    pub balance: Dec,
}

/// A refund's use of a party's credit.
#[derive(Debug, Clone)]
struct RefundUse {
    /// The credit (payment-side posting) used.
    credit: PostingRef,
    /// The credit's own date.
    credit_date: String,
    /// The refund's date.
    date: String,
    amount: Dec,
}

/// Every document's settlement in a journal.
#[derive(Debug, Clone, Default)]
pub struct Receivables {
    documents: Vec<DocumentStatus>,
    unapplied: Vec<Unapplied>,
    by_number: FxHashMap<(AccrualRole, String), Vec<usize>>,
    /// Every payment-side posting: (role, commodity, date, magnitude).
    payments: FxHashMap<PostingRef, (AccrualRole, String, String, Dec)>,
    /// What refunds took from credits.
    refunds: Vec<RefundUse>,
    not_itemised: Vec<NotItemised>,
}

/// An amount in a settlement account the engine can't itemise (see
/// [`Position::not_itemised`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotItemised {
    /// The posting.
    pub at: PostingRef,
    /// Receivable or payable.
    pub role: AccrualRole,
    /// The amount's commodity.
    pub commodity: String,
    /// The posting's date.
    pub date: String,
    /// The amount, positive when it is owed.
    pub amount: Dec,
}

/// A settlement-side candidate, as found in the scan.
struct Side {
    at: PostingRef,
    role: AccrualRole,
    quantity: Dec,
}

/// A payment-side posting left for [`Matching::Tagged`]/[`Matching::Fifo`]
/// to apply (or, under [`Matching::Links`], to leave unapplied), or a
/// refund to set against a party's credit.
struct Payment {
    at: PostingRef,
    role: AccrualRole,
    account: String,
    commodity: String,
    date: String,
    /// What is still to apply: a positive magnitude.
    left: Dec,
    number: Option<String>,
    party: Option<Party>,
    /// [`fifo_party`].
    queue: String,
    kind: SettlementKind,
}

impl Payment {
    /// Its first-in-first-out queue: role, account, commodity and party.
    fn key(&self) -> QueueKey {
        (
            self.role,
            self.account.clone(),
            self.commodity.clone(),
            self.queue.clone(),
        )
    }
}

/// A first-in-first-out queue: role, settlement account, commodity and
/// [`fifo_party`].
type QueueKey = (AccrualRole, String, String, String);

/// A payment's unapplied rest, waiting in its party's pool.
struct Credit {
    payment: Payment,
    /// Whether a later document may take it first in, first out (a payment
    /// no link or number placed, outside [`Matching::Links`]); refunds use
    /// up any credit.
    fifo: bool,
}

/// One step of [`Receivables::apply`], in date order.
enum Event {
    /// A document dated that day.
    Document(usize),
    /// A payment's rest, dated that day.
    Credit(Credit),
    /// A refund, dated that day.
    Refund(Payment),
}

/// A document as the scan finds it, before any settlement.
struct NewDocument<'a> {
    at: PostingRef,
    role: AccrualRole,
    account: &'a str,
    commodity: &'a str,
    number: Option<String>,
    party: Option<Party>,
    date: String,
    due_tag: Option<&'a str>,
    amount: Dec,
    link: Option<String>,
}

impl Receivables {
    /// One pass over `journal` for settlement postings, plus its links.
    #[must_use]
    pub fn build(journal: &Journal, roles: &AccrualRoles, options: &ReceivablesOptions) -> Self {
        let settlement: FxHashMap<&str, AccrualRole> = roles
            .iter()
            .filter(|(_, role, _)| role.is_settlement())
            .map(|(name, role, _)| (name, role))
            .collect();
        let types = crate::reports::AccountTypes::new(&crate::reports::account_decls(journal));
        let index = matching::links(journal);
        let mut out = Self::default();
        // Linked members by link id; then the documents and the unapplied.
        let mut linked: BTreeMap<&str, Vec<Side>> = BTreeMap::new();
        // Payments for numbers and first in, first out, and refunds.
        let mut payments: Vec<Payment> = Vec::new();
        let mut refunds: Vec<Payment> = Vec::new();
        let as_of = options.as_of.as_deref();
        let signed = |role: AccrualRole, quantity: Dec| match role {
            AccrualRole::Payable => quantity.neg().unwrap_or(quantity),
            _ => quantity,
        };
        for (position, txn) in journal.transactions.iter().enumerate() {
            if is_generated(txn) {
                continue;
            }
            let recognition = super::is_recognition_entry(txn);
            for (posting_at, posting) in txn.postings.iter().enumerate() {
                let Some(&role) = settlement.get(posting.account.0.as_str()) else {
                    continue;
                };
                let date = posting.date.as_deref().unwrap_or(&txn.date);
                if as_of.is_some_and(|as_of| date > as_of) {
                    continue;
                }
                let at = PostingRef {
                    position,
                    txn: txn.index,
                    posting: posting_at,
                };
                let mut not_itemised = || {
                    for amount in &posting.amounts {
                        if !amount.quantity.is_zero() {
                            out.not_itemised.push(NotItemised {
                                at,
                                role,
                                commodity: amount.commodity.0.clone(),
                                date: date.to_string(),
                                amount: signed(role, amount.quantity),
                            });
                        }
                    }
                };
                if recognition
                    || posting.generated.is_some()
                    || posting.ptype != PostingType::Regular
                {
                    not_itemised();
                    continue;
                }
                let [amount] = posting.amounts.as_slice() else {
                    not_itemised();
                    continue;
                };
                if amount.quantity.is_zero() {
                    continue;
                }
                if amount.is_annotated() {
                    not_itemised();
                    continue;
                }
                let link = tag_value(&posting.tags, MATCH_TAG)
                    .filter(|id| !id.is_empty() && *id != matching::IGNORE_VALUE)
                    .filter(|_| options.matching != Matching::Fifo);
                if let Some(id) = link {
                    linked.entry(id).or_default().push(Side {
                        at,
                        role,
                        quantity: amount.quantity,
                    });
                }
                let settled_by_link = link.is_some_and(|id| index.is_settlement(id));
                let invoice_side =
                    (amount.quantity.mantissa > 0) == (role == AccrualRole::Receivable);
                let magnitude = amount.quantity.abs().unwrap_or(amount.quantity);
                let number = tag_value(&txn.tags, INVOICE_TAG)
                    .filter(|n| !n.is_empty())
                    .map(str::to_string);
                let void = tag_value(&txn.tags, VOID_TAG).is_some();
                let kind = || settlement_kind(txn, &types, &settlement);
                if invoice_side && void {
                    // Voiding a credit: neither a document nor a payment.
                    not_itemised();
                } else if invoice_side && !settled_by_link && is_refund(txn, role, &types, roles) {
                    refunds.push(Payment {
                        at,
                        role,
                        account: posting.account.0.clone(),
                        commodity: amount.commodity.0.clone(),
                        date: date.to_string(),
                        left: magnitude,
                        number,
                        party: party_of(txn, posting),
                        queue: fifo_party(txn, posting),
                        kind: SettlementKind::Payment,
                    });
                } else if invoice_side {
                    out.push_document(
                        NewDocument {
                            at,
                            role,
                            account: &posting.account.0,
                            commodity: &amount.commodity.0,
                            number,
                            party: party_of(txn, posting),
                            date: date.to_string(),
                            due_tag: tag_value(&txn.tags, DUE_TAG),
                            amount: magnitude,
                            link: link.map(str::to_string),
                        },
                        options.default_terms_days,
                    );
                } else {
                    out.payments.insert(
                        at,
                        (
                            role,
                            amount.commodity.0.clone(),
                            date.to_string(),
                            magnitude,
                        ),
                    );
                    if settled_by_link {
                        continue;
                    }
                    // No link, or one that settles nothing (broken: a lone
                    // member, an overpayment, mixed commodities).
                    payments.push(Payment {
                        at,
                        role,
                        account: posting.account.0.clone(),
                        commodity: amount.commodity.0.clone(),
                        date: date.to_string(),
                        left: magnitude,
                        number: match_number(role, txn, posting).map(str::to_string),
                        party: party_of(txn, posting),
                        queue: fifo_party(txn, posting),
                        kind: kind(),
                    });
                }
            }
        }
        let leftovers = out.settle(journal, &types, &settlement, &index, &linked);
        out.apply(
            journal,
            options.matching,
            payments,
            leftovers,
            refunds,
            options.default_terms_days,
        );
        out.unapplied.sort_by_key(|u| (u.at.position, u.at.posting));
        out.set_states();
        out
    }

    /// Add a document, unsettled, to the list and the number index; answers
    /// its index.
    fn push_document(&mut self, new: NewDocument<'_>, default_terms_days: u32) -> usize {
        let (due, due_source) = match new.due_tag {
            Some(due) if is_iso_date(due) => (due.to_string(), DueSource::Tag),
            _ => (
                iso_of(
                    day_of(&new.date) + i32::try_from(default_terms_days).unwrap_or(i32::MAX / 2),
                ),
                DueSource::Terms,
            ),
        };
        if let Some(number) = &new.number {
            self.by_number
                .entry((new.role, number.clone()))
                .or_default()
                .push(self.documents.len());
        }
        self.documents.push(DocumentStatus {
            at: new.at,
            role: new.role,
            account: new.account.to_string(),
            commodity: new.commodity.to_string(),
            number: new.number,
            party: new.party,
            date: new.date,
            due,
            due_source,
            amount: new.amount,
            settled: Dec::zero(),
            outstanding: new.amount,
            link: new.link,
            settlements: Vec::new(),
            source: None,
            state: PaymentState::Open,
        });
        self.documents.len() - 1
    }

    /// Apply the payments no link settled, and set the refunds against what
    /// they leave:
    ///
    /// 1. [`Matching::Tagged`]: a payment naming an open document's number
    ///    settles it ([`documents_named_by`]); its rest is the party's credit.
    /// 2. In date order, per [`QueueKey`]: a payment no link or number placed
    ///    settles the party's oldest open documents (outside
    ///    [`Matching::Links`]) and its rest waits as credit; a document takes
    ///    waiting credit first in, first out; a refund uses up waiting credit,
    ///    then reverses money received ([`Self::reverse`]), and only what is
    ///    left of it is a document (money owed back). Link leftovers and
    ///    numbered payments' rests are credit no document takes.
    /// 3. What is left of every credit is unapplied.
    fn apply(
        &mut self,
        journal: &Journal,
        matching: Matching,
        mut payments: Vec<Payment>,
        leftovers: Vec<Payment>,
        refunds: Vec<Payment>,
        default_terms_days: u32,
    ) {
        payments.sort_by(|a, b| (&a.date, a.at.position).cmp(&(&b.date, b.at.position)));
        let posting_of = |d: &DocumentStatus| {
            let txn = &journal.transactions[d.at.position];
            (txn, &txn.postings[d.at.posting])
        };
        // Each document's own number, as a payment would name it.
        let numbers: FxHashMap<(AccrualRole, String), Vec<usize>> = if matching == Matching::Tagged
        {
            self.documents
                .iter()
                .enumerate()
                .fold(FxHashMap::default(), |mut map, (i, d)| {
                    let (txn, posting) = posting_of(d);
                    if let Some(number) = match_number(d.role, txn, posting) {
                        map.entry((d.role, number.to_string()))
                            .or_insert_with(Vec::new)
                            .push(i);
                    }
                    map
                })
        } else {
            FxHashMap::default()
        };
        let mut events: Vec<Event> = leftovers
            .into_iter()
            .map(|payment| {
                Event::Credit(Credit {
                    payment,
                    fifo: false,
                })
            })
            .collect();
        for mut payment in payments {
            let target = payment.number.as_ref().and_then(|number| {
                let docs = numbers.get(&(payment.role, number.clone()))?;
                documents_named_by(journal, &self.documents, docs, &payment)
                    .into_iter()
                    .find(|&i| !self.documents[i].outstanding.is_zero())
            });
            let fifo = match target {
                Some(doc) => {
                    self.settle_one(doc, &mut payment, SettlementSource::Number);
                    false
                }
                None => matching != Matching::Links,
            };
            events.push(Event::Credit(Credit { payment, fifo }));
        }
        let mut keys: Vec<QueueKey> = self
            .documents
            .iter()
            .map(|d| {
                let (txn, posting) = posting_of(d);
                (
                    d.role,
                    d.account.clone(),
                    d.commodity.clone(),
                    fifo_party(txn, posting),
                )
            })
            .collect();
        events.extend((0..self.documents.len()).map(Event::Document));
        events.extend(refunds.into_iter().map(Event::Refund));
        // Documents first on a day, then payments, then refunds.
        let order = |e: &Event| -> (String, u8, usize, usize) {
            match e {
                Event::Document(i) => {
                    let d = &self.documents[*i];
                    (d.date.clone(), 0, d.at.position, d.at.posting)
                }
                Event::Credit(c) => (
                    c.payment.date.clone(),
                    1,
                    c.payment.at.position,
                    c.payment.at.posting,
                ),
                Event::Refund(r) => (r.date.clone(), 2, r.at.position, r.at.posting),
            }
        };
        let mut keyed: Vec<((String, u8, usize, usize), Event)> =
            events.into_iter().map(|e| (order(&e), e)).collect();
        keyed.sort_by(|a, b| a.0.cmp(&b.0));

        let mut open: BTreeMap<QueueKey, Vec<usize>> = BTreeMap::new();
        let mut pool: BTreeMap<QueueKey, Vec<Credit>> = BTreeMap::new();
        for (_, event) in keyed {
            match event {
                Event::Document(doc) => {
                    let key = keys[doc].clone();
                    for credit in pool.get_mut(&key).into_iter().flatten() {
                        if self.documents[doc].outstanding.is_zero() {
                            break;
                        }
                        if credit.fifo {
                            self.settle_one(doc, &mut credit.payment, SettlementSource::Fifo);
                        }
                    }
                    open.entry(key).or_default().push(doc);
                }
                Event::Credit(mut credit) => {
                    let key = credit.payment.key();
                    if credit.fifo {
                        for &doc in open.get(&key).map_or(&[][..], Vec::as_slice) {
                            if credit.payment.left.is_zero() {
                                break;
                            }
                            self.settle_one(doc, &mut credit.payment, SettlementSource::Fifo);
                        }
                    }
                    if !credit.payment.left.is_zero() {
                        pool.entry(key).or_default().push(credit);
                    }
                }
                Event::Refund(mut refund) => {
                    let key = refund.key();
                    for credit in pool.get_mut(&key).into_iter().flatten() {
                        if refund.left.is_zero() {
                            break;
                        }
                        let used = credit.payment.left.min(refund.left);
                        if used.is_zero() {
                            continue;
                        }
                        credit.payment.left = credit.payment.left.sub(used).unwrap_or(Dec::zero());
                        refund.left = refund.left.sub(used).unwrap_or(Dec::zero());
                        self.refunds.push(RefundUse {
                            credit: credit.payment.at,
                            credit_date: credit.payment.date.clone(),
                            date: refund.date.clone(),
                            amount: used,
                        });
                    }
                    self.reverse(journal, &mut refund, &keys, &key);
                    if !refund.left.is_zero() {
                        let doc = self.push_document(
                            NewDocument {
                                at: refund.at,
                                role: refund.role,
                                account: &refund.account,
                                commodity: &refund.commodity,
                                number: None,
                                party: refund.party.clone(),
                                date: refund.date.clone(),
                                due_tag: None,
                                amount: refund.left,
                                link: None,
                            },
                            default_terms_days,
                        );
                        keys.push(key.clone());
                        open.entry(key).or_default().push(doc);
                    }
                }
            }
        }
        for credit in pool.into_values().flatten() {
            self.leave_unapplied(credit.payment);
        }
    }

    /// Reverse as much of `refund` as money received allows: on the
    /// documents its number names, else on its queue's documents most
    /// recently paid first. Each reversal is a [`SettlementKind::Refund`]
    /// settlement dated the refund's day.
    fn reverse(
        &mut self,
        journal: &Journal,
        refund: &mut Payment,
        keys: &[QueueKey],
        key: &QueueKey,
    ) {
        if refund.left.is_zero() {
            return;
        }
        let named: Vec<usize> = refund
            .number
            .as_ref()
            .and_then(|n| self.by_number.get(&(refund.role, n.clone())))
            .map(|docs| documents_named_by(journal, &self.documents, docs, refund))
            .unwrap_or_default();
        let (candidates, source) = if named.is_empty() {
            let mut mine: Vec<usize> = (0..self.documents.len())
                .filter(|&i| keys.get(i) == Some(key))
                .filter(|&i| self.documents[i].last_paid_on(&refund.date).is_some())
                .collect();
            mine.sort_by(|a, b| {
                let (a, b) = (&self.documents[*a], &self.documents[*b]);
                (b.last_paid_on(&refund.date), b.at.position)
                    .cmp(&(a.last_paid_on(&refund.date), a.at.position))
            });
            (mine, SettlementSource::Fifo)
        } else {
            (named, SettlementSource::Number)
        };
        for doc in candidates {
            if refund.left.is_zero() {
                break;
            }
            let document = &mut self.documents[doc];
            let used = document.reversible_on(&refund.date).min(refund.left);
            if used.mantissa <= 0 {
                continue;
            }
            document.settlements.push(Settlement {
                at: refund.at,
                date: refund.date.clone(),
                amount: used,
                kind: SettlementKind::Refund,
                source,
            });
            document.settlements.sort_by(|a, b| a.date.cmp(&b.date));
            document.settled = document.settled.sub(used).unwrap_or(document.settled);
            document.outstanding = document
                .outstanding
                .add(used)
                .unwrap_or(document.outstanding);
            refund.left = refund.left.sub(used).unwrap_or(Dec::zero());
        }
    }

    /// Apply as much of `payment` as document `doc` still needs, dated the
    /// later of the two.
    fn settle_one(&mut self, doc: usize, payment: &mut Payment, source: SettlementSource) {
        let document = &mut self.documents[doc];
        let applied = if document.outstanding <= payment.left {
            document.outstanding
        } else {
            payment.left
        };
        if applied.is_zero() {
            return;
        }
        let date = if payment.date < document.date {
            document.date.clone()
        } else {
            payment.date.clone()
        };
        document.settlements.push(Settlement {
            at: payment.at,
            date,
            amount: applied,
            kind: payment.kind,
            source,
        });
        document.settlements.sort_by(|a, b| a.date.cmp(&b.date));
        document.settled = document.settled.add(applied).unwrap_or(document.settled);
        document.outstanding = document
            .outstanding
            .sub(applied)
            .unwrap_or(document.outstanding);
        payment.left = payment.left.sub(applied).unwrap_or(Dec::zero());
    }

    /// What is left of `payment`, if anything, as unapplied.
    fn leave_unapplied(&mut self, payment: Payment) {
        if payment.left.is_zero() {
            return;
        }
        self.unapplied.push(Unapplied {
            at: payment.at,
            role: payment.role,
            account: payment.account,
            commodity: payment.commodity,
            date: payment.date,
            amount: payment.left,
            number: payment.number,
            party: payment.party,
            queue: payment.queue,
        });
    }

    /// Apply each valid settlement link's payment side to its documents,
    /// oldest document first, oldest payment first. Answers what is left of
    /// any payment once its link's documents are settled, to be left
    /// unapplied.
    fn settle(
        &mut self,
        journal: &Journal,
        types: &crate::reports::AccountTypes,
        settlement: &FxHashMap<&str, AccrualRole>,
        index: &matching::LinkIndex,
        linked: &BTreeMap<&str, Vec<Side>>,
    ) -> Vec<Payment> {
        let mut leftovers = Vec::new();
        let by_at: FxHashMap<PostingRef, usize> = self
            .documents
            .iter()
            .enumerate()
            .filter(|(_, d)| d.link.is_some())
            .map(|(i, d)| (d.at, i))
            .collect();
        for (id, members) in linked {
            if !index.is_settlement(id) {
                continue;
            }
            let mut documents: Vec<usize> = members
                .iter()
                .filter_map(|side| by_at.get(&side.at).copied())
                .collect();
            documents.sort_by(|a, b| {
                let (a, b) = (&self.documents[*a], &self.documents[*b]);
                (a.date.as_str(), a.at.position).cmp(&(b.date.as_str(), b.at.position))
            });
            let mut payments: Vec<&Side> = members
                .iter()
                .filter(|side| {
                    (side.quantity.mantissa > 0) != (side.role == AccrualRole::Receivable)
                })
                .collect();
            payments.sort_by_key(|side| {
                let txn = &journal.transactions[side.at.position];
                (txn.date.as_str(), side.at.position)
            });
            let mut queue = documents.into_iter().peekable();
            for side in payments {
                let txn = &journal.transactions[side.at.position];
                let kind = settlement_kind(txn, types, settlement);
                let posting = &txn.postings[side.at.posting];
                let date = posting.date.clone().unwrap_or_else(|| txn.date.clone());
                let mut left = side.quantity.abs().unwrap_or(side.quantity);
                while !left.is_zero() {
                    let Some(&doc) = queue.peek() else { break };
                    let document = &mut self.documents[doc];
                    let applied = if document.outstanding <= left {
                        document.outstanding
                    } else {
                        left
                    };
                    if !applied.is_zero() {
                        document.settlements.push(Settlement {
                            at: side.at,
                            date: date.clone(),
                            amount: applied,
                            kind,
                            source: SettlementSource::Link,
                        });
                        document.settled =
                            document.settled.add(applied).unwrap_or(document.settled);
                        document.outstanding = document
                            .outstanding
                            .sub(applied)
                            .unwrap_or(document.outstanding);
                        left = left.sub(applied).unwrap_or(Dec::zero());
                    }
                    if document.outstanding.is_zero() {
                        queue.next();
                    }
                }
                if !left.is_zero() {
                    let commodity = posting
                        .amounts
                        .first()
                        .map(|a| a.commodity.0.clone())
                        .unwrap_or_default();
                    leftovers.push(Payment {
                        at: side.at,
                        role: side.role,
                        account: posting.account.0.clone(),
                        commodity,
                        date,
                        left,
                        number: match_number(side.role, txn, posting).map(str::to_string),
                        party: party_of(txn, posting),
                        queue: fifo_party(txn, posting),
                        kind,
                    });
                }
            }
        }
        leftovers
    }

    /// Each document's [`PaymentState`] from its settlements.
    fn set_states(&mut self) {
        for document in &mut self.documents {
            document.source = document.settlements.iter().map(|s| s.source).max();
            document.state = if document.outstanding.is_zero() {
                if document
                    .settlements
                    .iter()
                    .any(|s| s.kind == SettlementKind::Void)
                {
                    PaymentState::Void
                } else {
                    PaymentState::Paid
                }
            } else if document.settled.is_zero() {
                PaymentState::Open
            } else {
                PaymentState::Partial
            };
        }
    }

    /// Every document, in file order.
    #[must_use]
    pub fn documents(&self) -> &[DocumentStatus] {
        &self.documents
    }

    /// Every payment-side posting in no settlement link (none, or a broken
    /// one), in file order.
    #[must_use]
    pub fn unapplied(&self) -> &[Unapplied] {
        &self.unapplied
    }

    /// Every amount the engine can't itemise, in file order (none in
    /// generated transactions, which it doesn't read).
    #[must_use]
    pub fn not_itemised(&self) -> &[NotItemised] {
        &self.not_itemised
    }

    /// The document numbered `number` (the first, if the number is used
    /// twice — [`super::documents::DocumentIndex::duplicates`] lists those).
    #[must_use]
    pub fn by_number(&self, role: AccrualRole, number: &str) -> Option<&DocumentStatus> {
        self.by_number
            .get(&(role, number.to_string()))
            .and_then(|at| at.first())
            .map(|&at| &self.documents[at])
    }

    /// The documents of `role` still outstanding (open or partial) once
    /// everything read is applied, whatever its date. A view as of a day
    /// (what is owed today) uses [`open_on`](Self::open_on), so a document
    /// or payment dated later doesn't count yet.
    pub fn open(&self, role: AccrualRole) -> impl Iterator<Item = &DocumentStatus> {
        self.documents
            .iter()
            .filter(move |d| d.role == role && !d.outstanding.is_zero())
    }

    /// The documents of `role` dated on or before `today` with something
    /// still owed at its end ([`DocumentStatus::outstanding_on`]): the one
    /// rule [`aging`](Self::aging), [`dso`](Self::dso) and
    /// [`position`](Self::position) count by, so a list of these adds up to
    /// them.
    pub fn open_on<'a>(
        &'a self,
        role: AccrualRole,
        today: &'a str,
    ) -> impl Iterator<Item = (&'a DocumentStatus, Dec)> + 'a {
        self.documents
            .iter()
            .filter(move |d| d.role == role && d.date.as_str() <= today)
            .map(move |d| (d, d.outstanding_on(today)))
            .filter(|(_, outstanding)| !outstanding.is_zero())
    }

    /// `role`'s standing per commodity at the end of `today`: the documents
    /// still owed ([`open_on`](Self::open_on)), the credit not yet applied
    /// (a payment dated on or before `today` less what it settled by then,
    /// in documents dated by then, and less what refunds took by then), and
    /// what can't be itemised. `balance` is exactly the settlement accounts'
    /// balance on `today`. Commodities with nothing in any part are left
    /// out; sorted by commodity.
    ///
    /// # Panics
    /// Never: amounts come from one parsed journal, far below `i128`.
    #[must_use]
    pub fn position(&self, role: AccrualRole, today: &str) -> Vec<Position> {
        let mut out: BTreeMap<&str, Position> = BTreeMap::new();
        let add = |sum: &mut Dec, value: Dec| *sum = sum.add(value).unwrap_or(*sum);
        let blank = |commodity: &str| Position {
            commodity: commodity.to_string(),
            outstanding: Dec::zero(),
            documents: 0,
            unapplied: Dec::zero(),
            credits: 0,
            not_itemised: Dec::zero(),
            balance: Dec::zero(),
        };
        for (document, owed) in self.open_on(role, today) {
            let p = out
                .entry(document.commodity.as_str())
                .or_insert_with(|| blank(&document.commodity));
            add(&mut p.outstanding, owed);
            p.documents += 1;
        }
        // What each payment dated by `today` had left at its end.
        let mut left: FxHashMap<PostingRef, Dec> = self
            .payments
            .iter()
            .filter(|(_, (r, _, date, _))| *r == role && date.as_str() <= today)
            .map(|(at, (_, _, _, amount))| (*at, *amount))
            .collect();
        for document in self
            .documents
            .iter()
            .filter(|d| d.role == role && d.date.as_str() <= today)
        {
            for s in document
                .settlements
                .iter()
                .filter(|s| s.date.as_str() <= today)
            {
                if let Some(rest) = left.get_mut(&s.at) {
                    *rest = rest.sub(s.amount).unwrap_or(*rest);
                }
            }
        }
        for refund in self
            .refunds
            .iter()
            .filter(|r| r.date.as_str() <= today && r.credit_date.as_str() <= today)
        {
            if let Some(rest) = left.get_mut(&refund.credit) {
                *rest = rest.sub(refund.amount).unwrap_or(*rest);
            }
        }
        for (at, rest) in left {
            if rest.is_zero() {
                continue;
            }
            let commodity = &self.payments[&at].1;
            let p = out
                .entry(commodity.as_str())
                .or_insert_with(|| blank(commodity));
            add(&mut p.unapplied, rest);
            p.credits += 1;
        }
        for rest in &self.not_itemised {
            if rest.role != role || rest.date.as_str() > today {
                continue;
            }
            let p = out
                .entry(rest.commodity.as_str())
                .or_insert_with(|| blank(&rest.commodity));
            add(&mut p.not_itemised, rest.amount);
        }
        out.into_values()
            .map(|mut p| {
                p.balance = p
                    .outstanding
                    .sub(p.unapplied)
                    .and_then(|b| b.add(p.not_itemised))
                    .unwrap_or(p.balance);
                p
            })
            .filter(|p| {
                !(p.outstanding.is_zero() && p.unapplied.is_zero() && p.not_itemised.is_zero())
            })
            .collect()
    }

    /// [`open`](Self::open), per settlement account, each oldest due first.
    #[must_use]
    pub fn open_by_account(&self, role: AccrualRole) -> BTreeMap<&str, Vec<&DocumentStatus>> {
        let mut out: BTreeMap<&str, Vec<&DocumentStatus>> = BTreeMap::new();
        for document in self.open(role) {
            out.entry(document.account.as_str())
                .or_default()
                .push(document);
        }
        for documents in out.values_mut() {
            documents.sort_by(|a, b| (&a.due, a.at.position).cmp(&(&b.due, b.at.position)));
        }
        out
    }

    /// The aging of `role` as of `today`, per account and commodity: each
    /// document dated on or before `today`, outstanding at the end of it,
    /// bucketed by days past due.
    #[must_use]
    pub fn aging(&self, role: AccrualRole, today: &str) -> Vec<AgingRow> {
        let mut rows: BTreeMap<(&str, &str), AgingRow> = BTreeMap::new();
        for document in self
            .documents
            .iter()
            .filter(|d| d.role == role && d.date.as_str() <= today)
        {
            let outstanding = document.outstanding_on(today);
            if outstanding.is_zero() {
                continue;
            }
            let row = rows
                .entry((document.account.as_str(), document.commodity.as_str()))
                .or_insert_with(|| AgingRow {
                    account: document.account.clone(),
                    commodity: document.commodity.clone(),
                    buckets: [Dec::zero(); 5],
                    counts: [0; 5],
                    total: Dec::zero(),
                    oldest_overdue: None,
                });
            let days = document.days_past_due(today);
            let slot = AgingBucket::of(days).slot();
            row.buckets[slot] = row.buckets[slot]
                .add(outstanding)
                .unwrap_or(row.buckets[slot]);
            row.counts[slot] += 1;
            row.total = row.total.add(outstanding).unwrap_or(row.total);
            if days > 0
                && row
                    .oldest_overdue
                    .as_deref()
                    .is_none_or(|oldest| document.due.as_str() < oldest)
            {
                row.oldest_overdue = Some(document.due.clone());
            }
        }
        rows.into_values().collect()
    }

    /// Days sales outstanding for `role` over the `days` ending `today`, per
    /// commodity: outstanding at the end of `today` (documents dated on or
    /// before it) over what was billed in the window, times `days`. A voided
    /// document was never a sale and counts in neither.
    #[must_use]
    pub fn dso(&self, role: AccrualRole, today: &str, days: u32) -> Vec<Dso> {
        let start = day_of(today) - i32::try_from(days).unwrap_or(i32::MAX / 2);
        let mut sums: BTreeMap<&str, (Dec, Dec)> = BTreeMap::new();
        for document in self
            .documents
            .iter()
            .filter(|d| d.role == role && d.date.as_str() <= today && d.state != PaymentState::Void)
        {
            let (outstanding, billed) = sums
                .entry(document.commodity.as_str())
                .or_insert((Dec::zero(), Dec::zero()));
            *outstanding = outstanding
                .add(document.outstanding_on(today))
                .unwrap_or(*outstanding);
            if day_of(&document.date) > start {
                *billed = billed.add(document.amount).unwrap_or(*billed);
            }
        }
        sums.into_iter()
            .map(|(commodity, (outstanding, billed))| Dso {
                commodity: commodity.to_string(),
                outstanding,
                billed,
                days,
                value: outstanding
                    .mul(Dec::new(i128::from(days), 0))
                    .ok()
                    .and_then(|scaled| ratio(scaled, billed, 1)),
            })
            .collect()
    }

    /// The mean days from document date to full settlement over the `role`
    /// documents paid in full (voids left out).
    #[must_use]
    pub fn average_days_to_pay(&self, role: AccrualRole) -> DaysToPay {
        let (count, total) = self
            .documents
            .iter()
            .filter(|d| d.role == role && d.state == PaymentState::Paid)
            .filter_map(|d| d.settled_on().map(|paid| day_of(paid) - day_of(&d.date)))
            .fold((0u32, 0i128), |(n, sum), days| {
                (n + 1, sum + i128::from(days))
            });
        DaysToPay {
            documents: count as usize,
            average: ratio(Dec::new(total, 0), Dec::new(i128::from(count), 0), 1),
        }
    }

    /// The numbers a [`super::documents::DocumentIndex`] would find, for a consistency check:
    /// every `(role, number)` here is one there.
    #[must_use]
    pub fn numbers(&self) -> Vec<(AccrualRole, &str)> {
        let mut out: Vec<(AccrualRole, &str)> = self
            .by_number
            .keys()
            .map(|(role, number)| (*role, number.as_str()))
            .collect();
        out.sort_unstable();
        out
    }
}

/// Whether `account` holds money: cash, or any other asset that is not a
/// receivable or payable (QuickBooks' untyped "Undeposited Funds").
fn is_money(
    account: &str,
    types: &crate::reports::AccountTypes,
    settlement: &FxHashMap<&str, AccrualRole>,
) -> bool {
    !settlement.contains_key(account)
        && (types.is_cash(account) || types.is_type(account, crate::reports::AccountType::Asset))
}

/// What a payment-side transaction is: a void reversal, a payment (it moves
/// money: [`is_money`]) or a credit.
fn settlement_kind(
    txn: &crate::model::Transaction,
    types: &crate::reports::AccountTypes,
    settlement: &FxHashMap<&str, AccrualRole>,
) -> SettlementKind {
    if tag_value(&txn.tags, VOID_TAG).is_some() {
        SettlementKind::Void
    } else if txn
        .postings
        .iter()
        .any(|p| is_money(&p.account.0, types, settlement))
    {
        SettlementKind::Payment
    } else {
        SettlementKind::Credit
    }
}

/// Whether an invoice-side posting's transaction is a refund: it hands
/// money back through a cash-typed account (out for a receivable, in for a
/// payable) and books no revenue (no expense, for a payable). Accounts are
/// told apart by their declared type ([`crate::reports::AccountTypes`]),
/// never by name. A refund is never a document, so [`super::documents`]
/// leaves it out of the numbered documents whatever its `invoice:` tag.
#[must_use]
pub fn is_refund(
    txn: &crate::model::Transaction,
    role: AccrualRole,
    types: &crate::reports::AccountTypes,
    roles: &AccrualRoles,
) -> bool {
    use crate::reports::AccountType;
    let (outflow, earned) = match role {
        AccrualRole::Payable => (false, AccountType::Expense),
        _ => (true, AccountType::Revenue),
    };
    let cash_moves = txn.postings.iter().any(|p| {
        types.is_cash(&p.account.0)
            && !roles
                .role(&p.account.0)
                .is_some_and(AccrualRole::is_settlement)
            && p.amounts
                .iter()
                .any(|a| (a.quantity.mantissa < 0) == outflow && !a.quantity.is_zero())
    });
    cash_moves
        && !txn
            .postings
            .iter()
            .any(|p| types.is_type(&p.account.0, earned))
}

/// `numerator / denominator` to `places`, rounded half away from zero, exact
/// to that point; `None` for a zero denominator or overflow.
fn ratio(numerator: Dec, denominator: Dec, places: u32) -> Option<Dec> {
    if denominator.is_zero() {
        return None;
    }
    // n / d = (n.m / 10^n.p) / (d.m / 10^d.p) = n.m × 10^(d.p + places)
    //   / (d.m × 10^n.p), in units of 10^-places.
    let pow = |e: u32| 10_i128.checked_pow(e);
    let top = numerator
        .mantissa
        .checked_mul(pow(denominator.places.checked_add(places)?)?)?;
    let bottom = denominator.mantissa.checked_mul(pow(numerator.places)?)?;
    let quotient = top / bottom;
    let remainder = top % bottom;
    let negative = (top < 0) != (bottom < 0);
    let rounded = if remainder.unsigned_abs() * 2 >= bottom.unsigned_abs() {
        if negative { quotient - 1 } else { quotient + 1 }
    } else {
        quotient
    };
    Some(Dec::new(rounded, places))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse::parse_journal;

    const BOOKS: &str = "\
account assets:ar  ; type: A, kpi: receivable
account liabilities:ap  ; type: L, kpi: payable
account assets:bank  ; type: C
account revenue  ; type: R
account expenses  ; type: X

2026-01-01 Invoice 1  ; invoice: 1, due: 2026-01-31
    assets:ar  $1000.00  ; customer: Acme, match: p1
    revenue
2026-01-10 Payment part 1  ; invoice: 1
    assets:bank  $400.00
    assets:ar  $-400.00  ; customer: Acme, match: p1
2026-02-15 Invoice 2  ; invoice: 2
    assets:ar  $500.00  ; customer: Beta, match: v2
    revenue
2026-02-20 Invoice 2 (void)  ; invoice: 2, void: 2026-02-20
    assets:ar  $-500.00  ; customer: Beta, match: v2
    revenue
2026-03-01 Invoice 3  ; invoice: 3, due: 2026-03-15
    assets:ar  $300.00  ; match: full
    revenue
2026-03-05 Payment 3a
    assets:bank  $100.00
    assets:ar  $-100.00  ; match: full
2026-03-20 Payment 3b
    assets:bank  $200.00
    assets:ar  $-200.00  ; match: full
2026-03-25 Stray payment
    assets:bank  $75.00
    assets:ar  $-75.00  ; customer: Gamma
2026-03-26 Bill B-1  ; invoice: 1
    expenses  $60.00
    liabilities:ap  $-60.00  ; vendor: Northwind
";

    fn links_only() -> ReceivablesOptions {
        ReceivablesOptions {
            matching: Matching::Links,
            ..ReceivablesOptions::default()
        }
    }

    fn receivables() -> (Journal, Receivables) {
        let journal = parse_journal(BOOKS, "inline.journal").expect("parses");
        let roles = AccrualRoles::of(&journal);
        let r = Receivables::build(&journal, &roles, &ReceivablesOptions::default());
        (journal, r)
    }

    #[test]
    fn partial_void_n_to_one_and_unapplied_settle_as_linked() {
        let (journal, r) = receivables();
        let links = matching::links(&journal);
        assert!(links.is_open("p1") && links.is_settlement("p1"));
        assert!(!links.is_open("full") && links.is_settlement("full"));
        assert!(links.broken().is_empty(), "{:?}", links.broken());

        let one = r.by_number(AccrualRole::Receivable, "1").expect("1");
        assert_eq!(one.state, PaymentState::Partial);
        assert_eq!(one.outstanding, Dec::new(60_000, 2));
        assert_eq!(one.due_source, DueSource::Tag);
        assert_eq!(one.party.as_ref().map(|p| p.name.as_str()), Some("Acme"));
        let two = r.by_number(AccrualRole::Receivable, "2").expect("2");
        assert_eq!(two.state, PaymentState::Void);
        assert_eq!(two.settlements[0].kind, SettlementKind::Void);
        assert_eq!(two.due, "2026-03-17", "date plus 30 days");
        let three = r.by_number(AccrualRole::Receivable, "3").expect("3");
        assert_eq!(three.state, PaymentState::Paid);
        assert_eq!(three.settlements.len(), 2);
        assert_eq!(three.settled_on(), Some("2026-03-20"));
        let bill = r.by_number(AccrualRole::Payable, "1").expect("bill 1");
        assert_eq!(bill.state, PaymentState::Open);
        assert_eq!(bill.amount, Dec::new(6_000, 2));

        assert_eq!(r.unapplied().len(), 1);
        assert_eq!(r.unapplied()[0].amount, Dec::new(7_500, 2));
        let open: Vec<_> = r
            .open(AccrualRole::Receivable)
            .map(|d| d.number.as_deref())
            .collect();
        assert_eq!(open, vec![Some("1")]);
        assert_eq!(
            r.numbers(),
            vec![
                (AccrualRole::Receivable, "1"),
                (AccrualRole::Receivable, "2"),
                (AccrualRole::Receivable, "3"),
                (AccrualRole::Payable, "1"),
            ]
        );
    }

    #[test]
    fn aging_dso_and_days_to_pay_are_exact() {
        let (_, r) = receivables();
        // On 2026-01-05 the invoice is current and unpaid.
        let early = r.aging(AccrualRole::Receivable, "2026-01-05");
        assert_eq!(early.len(), 1);
        assert_eq!(early[0].buckets[0], Dec::new(100_000, 2));
        // On 2026-04-01 the $600 left of invoice 1 is 60 days past due.
        let late = r.aging(AccrualRole::Receivable, "2026-04-01");
        assert_eq!(
            late[0].buckets[AgingBucket::Days31To60.slot()],
            Dec::new(60_000, 2)
        );
        assert_eq!(late[0].total, Dec::new(60_000, 2));
        assert_eq!(late[0].oldest_overdue.as_deref(), Some("2026-01-31"));
        // As of 2026-03-10, invoice 3 had $200 outstanding (3b not yet in).
        let mid = r.aging(AccrualRole::Receivable, "2026-03-10");
        assert_eq!(mid[0].total, Dec::new(80_000, 2));

        // DSO over the 90 days to 2026-04-01: invoice 1 (2026-01-01) is the
        // window's open start and 2 was voided, so billed is 3's $300;
        // outstanding is the $600 left of 1: 600 / 300 × 90 = 180.0.
        let dso = r.dso(AccrualRole::Receivable, "2026-04-01", 90);
        assert_eq!(dso.len(), 1);
        assert_eq!(dso[0].outstanding, Dec::new(60_000, 2));
        assert_eq!(dso[0].billed, Dec::new(30_000, 2));
        assert_eq!(dso[0].value, Some(Dec::new(1800, 1)));

        // Only invoice 3 is paid (the void doesn't count): 19 days.
        let paid = r.average_days_to_pay(AccrualRole::Receivable);
        assert_eq!(paid.documents, 1);
        assert_eq!(paid.average, Some(Dec::new(190, 1)));
    }

    #[test]
    fn an_over_settled_link_is_still_broken() {
        let text = BOOKS
            .replace(
                "$-400.00  ; customer: Acme, match: p1",
                "$-1100.00  ; customer: Acme, match: p1",
            )
            .replace("assets:bank  $400.00", "assets:bank  $1100.00");
        let journal = parse_journal(&text, "inline.journal").expect("parses");
        let links = matching::links(&journal);
        assert!(links.broken().iter().any(|b| b.id == "p1"));
        let r = Receivables::build(&journal, &AccrualRoles::of(&journal), &links_only());
        assert_eq!(
            r.by_number(AccrualRole::Receivable, "1").map(|d| d.state),
            Some(PaymentState::Open)
        );
        // The overpayment settles nothing, so it is unapplied (RA-1).
        let amounts: Vec<Dec> = r.unapplied().iter().map(|u| u.amount).collect();
        assert_eq!(amounts, [Dec::new(110_000, 2), Dec::new(7_500, 2)]);
    }

    /// RA-1: a payment whose `match:` id names no settlement (a typo, so a
    /// lone member) is unapplied, so receivables still add up to the
    /// receivable account's balance.
    #[test]
    fn a_payment_in_a_broken_link_is_unapplied() {
        let text = BOOKS.replace(
            "$-400.00  ; customer: Acme, match: p1",
            "$-400.00  ; customer: Acme, match: p11",
        );
        let journal = parse_journal(&text, "inline.journal").expect("parses");
        let links = matching::links(&journal);
        assert!(links.broken().iter().any(|b| b.id == "p11"));
        let r = Receivables::build(&journal, &AccrualRoles::of(&journal), &links_only());
        let one = r.by_number(AccrualRole::Receivable, "1").expect("1");
        assert_eq!(one.outstanding, Dec::new(100_000, 2));
        let unapplied: Vec<(Option<&str>, Dec)> = r
            .unapplied()
            .iter()
            .map(|u| (u.number.as_deref(), u.amount))
            .collect();
        assert_eq!(
            unapplied,
            [(Some("1"), Dec::new(40_000, 2)), (None, Dec::new(7_500, 2))]
        );
        // Open less unapplied is the AR balance: 1000 + 0 + 0 − 400 − 75 on
        // the receivable side (2 is void, 3 is paid).
        let open = r
            .open(AccrualRole::Receivable)
            .fold(Dec::zero(), |sum, d| sum.add(d.outstanding).expect("adds"));
        let unapplied = r
            .unapplied()
            .iter()
            .filter(|u| u.role == AccrualRole::Receivable)
            .fold(Dec::zero(), |sum, u| sum.add(u.amount).expect("adds"));
        assert_eq!(open.sub(unapplied).expect("subs"), Dec::new(52_500, 2));
    }

    /// Books with no `match:` links: payments name their invoice, or
    /// nothing (QuickBooks-style), for [`Matching::Tagged`] and
    /// [`Matching::Fifo`].
    const UNLINKED: &str = "\
account assets:receivable  ; type: A
account liabilities:payable  ; type: L
account assets:bank  ; type: C
account revenue  ; type: R
account expenses  ; type: X

2026-01-01 Acme  ; invoice: 101, customer: Acme
    assets:receivable  $1000.00
    revenue
2026-01-15 Acme  ; invoice: 102, customer: Acme
    assets:receivable  $500.00
    revenue
2026-02-01 Acme  ; invoice: 102, customer: Acme
    assets:bank  $600.00
    assets:receivable
2026-02-10 Acme  ; customer: Acme
    assets:bank  $300.00
    assets:receivable
2026-02-20 Beta deposit  ; customer: Beta
    assets:bank  $200.00
    assets:receivable
2026-03-01 Beta  ; invoice: 103, customer: Beta
    assets:receivable  $250.00
    revenue
2026-03-05 Northwind  ; bill: N-7, invoice: 103, vendor: Northwind
    expenses  $80.00
    liabilities:payable
2026-03-09 Northwind  ; bill: N-7, vendor: Northwind
    liabilities:payable  $30.00
    assets:bank
";

    fn unlinked(matching: Matching, as_of: Option<&str>) -> Receivables {
        let journal = parse_journal(UNLINKED, "inline.journal").expect("parses");
        let options = ReceivablesOptions {
            matching,
            as_of: as_of.map(str::to_string),
            ..ReceivablesOptions::default()
        };
        Receivables::build(&journal, &AccrualRoles::of(&journal), &options)
    }

    fn outstanding(r: &Receivables, role: AccrualRole, number: &str) -> Dec {
        r.documents()
            .iter()
            .find(|d| d.role == role && d.number.as_deref() == Some(number))
            .map(|d| d.outstanding)
            .expect("document")
    }

    fn unapplied(r: &Receivables) -> Vec<(&str, Dec)> {
        r.unapplied()
            .iter()
            .map(|u| (u.date.as_str(), u.amount))
            .collect()
    }

    #[test]
    fn links_mode_leaves_unlinked_payments_unapplied() {
        let r = unlinked(Matching::Links, None);
        assert_eq!(
            outstanding(&r, AccrualRole::Receivable, "101"),
            Dec::new(100_000, 2)
        );
        assert_eq!(r.unapplied().len(), 4);
    }

    #[test]
    fn tagged_applies_numbers_first_then_fifo_and_keeps_overpayments() {
        let r = unlinked(Matching::Tagged, None);
        // 102 is named by the $600 payment: $500 settles it and the $100
        // left is Acme's credit. The untagged $300 goes to the oldest open
        // invoice, 101.
        assert_eq!(outstanding(&r, AccrualRole::Receivable, "102"), Dec::zero());
        assert_eq!(
            outstanding(&r, AccrualRole::Receivable, "101"),
            Dec::new(70_000, 2)
        );
        // Beta's deposit predates 103 and settles it on 103's own date.
        let beta = r
            .documents()
            .iter()
            .find(|d| d.number.as_deref() == Some("103") && d.role == AccrualRole::Receivable)
            .expect("103");
        assert_eq!(beta.outstanding, Dec::new(5_000, 2));
        assert_eq!(beta.settlements[0].date, "2026-03-01");
        // The bill is named by `bill:` (before its `invoice:`), so the
        // vendor payment settles it in part.
        assert_eq!(
            outstanding(&r, AccrualRole::Payable, "103"),
            Dec::new(5_000, 2)
        );
        assert_eq!(unapplied(&r), [("2026-02-01", Dec::new(10_000, 2))]);
        assert_eq!(
            r.documents()
                .iter()
                .find(|d| d.number.as_deref() == Some("102"))
                .map(|d| d.state),
            Some(PaymentState::Paid)
        );
    }

    /// Two vendors that both number a bill 101, and a payment to the second.
    const CLASHING_BILLS: &str = "\
account liabilities:payable  ; type: L
account assets:bank  ; type: C
account expenses  ; type: X

2026-01-05 Acme Power  ; bill: 101, vendor: Acme Power
    expenses:power  $50.00
    liabilities:payable

2026-01-06 Blue Water  ; bill: 101, vendor: Blue Water
    expenses:water  $80.00
    liabilities:payable

2026-01-20 Blue Water  ; bill: 101, vendor: Blue Water
    liabilities:payable  $80.00
    assets:bank
";

    fn owed(r: &Receivables) -> Vec<(&str, Dec)> {
        r.documents()
            .iter()
            .map(|d| {
                let party = d.party.as_ref().map_or("", |p| p.name.as_str());
                (party, d.outstanding)
            })
            .collect()
    }

    fn tagged(source: &str) -> Receivables {
        let journal = parse_journal(source, "inline.journal").expect("parses");
        let options = ReceivablesOptions {
            matching: Matching::Tagged,
            ..ReceivablesOptions::default()
        };
        Receivables::build(&journal, &AccrualRoles::of(&journal), &options)
    }

    #[test]
    fn a_bill_number_two_vendors_use_settles_the_paid_vendors_bill() {
        let r = tagged(CLASHING_BILLS);
        assert_eq!(
            owed(&r),
            [
                ("Acme Power", Dec::new(5_000, 2)),
                ("Blue Water", Dec::zero())
            ]
        );
        assert!(unapplied(&r).is_empty());

        // Money back on Blue Water's bill reopens that one, not Acme's.
        let refunded = format!(
            "{CLASHING_BILLS}
2026-01-22 Acme Power  ; bill: 101, vendor: Acme Power
    liabilities:payable  $50.00
    assets:bank

2026-01-25 Blue Water refund  ; bill: 101, vendor: Blue Water
    assets:bank  $30.00
    liabilities:payable
"
        );
        assert_eq!(
            owed(&tagged(&refunded)),
            [
                ("Acme Power", Dec::zero()),
                ("Blue Water", Dec::new(3_000, 2))
            ]
        );
    }

    #[test]
    fn a_bill_number_never_settles_another_named_vendors_bill() {
        // A payment to a vendor with no such bill is that vendor's credit.
        let other = CLASHING_BILLS.replace(
            "2026-01-20 Blue Water  ; bill: 101, vendor: Blue Water",
            "2026-01-20 Gas Co  ; bill: 101, vendor: Gas Co",
        );
        let r = tagged(&other);
        assert_eq!(
            owed(&r),
            [
                ("Acme Power", Dec::new(5_000, 2)),
                ("Blue Water", Dec::new(8_000, 2))
            ]
        );
        assert_eq!(unapplied(&r), [("2026-01-20", Dec::new(8_000, 2))]);

        // One that names no vendor still finds the bill by its number.
        let unnamed = CLASHING_BILLS.replace(
            "2026-01-20 Blue Water  ; bill: 101, vendor: Blue Water",
            "2026-01-20 ACH 5512  ; bill: 101",
        );
        assert_eq!(owed(&tagged(&unnamed))[0], ("Acme Power", Dec::zero()));
    }

    #[test]
    fn fifo_ignores_numbers() {
        let r = unlinked(Matching::Fifo, None);
        // $600 then $300, oldest first: 101 takes $900 of its $1,000.
        assert_eq!(
            outstanding(&r, AccrualRole::Receivable, "101"),
            Dec::new(10_000, 2)
        );
        assert_eq!(
            outstanding(&r, AccrualRole::Receivable, "102"),
            Dec::new(50_000, 2)
        );
        assert!(unapplied(&r).is_empty());
    }

    #[test]
    fn as_of_reads_the_books_at_the_end_of_a_day() {
        // On 2026-02-25 Beta's deposit has no invoice yet: it is a credit.
        let r = unlinked(Matching::Tagged, Some("2026-02-25"));
        assert!(
            !r.documents()
                .iter()
                .any(|d| d.number.as_deref() == Some("103"))
        );
        assert_eq!(
            unapplied(&r),
            [
                ("2026-02-01", Dec::new(10_000, 2)),
                ("2026-02-20", Dec::new(20_000, 2))
            ]
        );
    }

    /// The settlement accounts' balance per commodity on `day`, straight
    /// from the postings (receivable positive), as `hledger bal` adds it.
    fn balance(journal: &Journal, role: AccrualRole, day: &str) -> BTreeMap<String, Dec> {
        let roles = AccrualRoles::of(journal);
        let mut out: BTreeMap<String, Dec> = BTreeMap::new();
        for txn in &journal.transactions {
            for p in &txn.postings {
                if roles.role(&p.account.0) != Some(role)
                    || p.date.as_deref().unwrap_or(&txn.date) > day
                {
                    continue;
                }
                for a in &p.amounts {
                    let q = if role == AccrualRole::Payable {
                        a.quantity.neg().expect("negates")
                    } else {
                        a.quantity
                    };
                    let sum = out.entry(a.commodity.0.clone()).or_insert_with(Dec::zero);
                    *sum = sum.add(q).expect("adds");
                }
            }
        }
        out.retain(|_, v| !v.is_zero());
        out
    }

    fn positions(r: &Receivables, role: AccrualRole, day: &str) -> BTreeMap<String, Dec> {
        r.position(role, day)
            .into_iter()
            .filter(|p| !p.balance.is_zero())
            .map(|p| (p.commodity, p.balance))
            .collect()
    }

    #[test]
    fn the_position_is_the_account_balance_in_every_mode_and_on_every_day() {
        for text in [BOOKS, UNLINKED, REFUNDS, REVERSALS] {
            let journal = parse_journal(text, "inline.journal").expect("parses");
            let roles = AccrualRoles::of(&journal);
            for (_, matching) in Matching::NAMES {
                let options = ReceivablesOptions {
                    matching,
                    ..ReceivablesOptions::default()
                };
                let r = Receivables::build(&journal, &roles, &options);
                for day in [
                    "2025-12-31",
                    "2026-01-05",
                    "2026-02-10",
                    "2026-02-25",
                    "2026-03-01",
                    "2026-03-06",
                    "2026-03-26",
                    "2026-12-31",
                ] {
                    for role in [AccrualRole::Receivable, AccrualRole::Payable] {
                        assert_eq!(
                            positions(&r, role, day),
                            balance(&journal, role, day),
                            "{matching:?} {role:?} on {day}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn links_mode_reads_unlinked_books_as_all_open_and_all_credit() {
        let journal = parse_journal(UNLINKED, "inline.journal").expect("parses");
        let r = Receivables::build(&journal, &AccrualRoles::of(&journal), &links_only());
        let p = &r.position(AccrualRole::Receivable, "2026-12-31")[0];
        // Every invoice is open and every payment a credit: the balance is
        // right, the parts are not.
        assert_eq!(p.outstanding, Dec::new(175_000, 2));
        assert_eq!(p.unapplied, Dec::new(110_000, 2));
        assert_eq!(p.balance, Dec::new(65_000, 2));
        let tagged = unlinked(Matching::Tagged, None);
        let p = &tagged.position(AccrualRole::Receivable, "2026-12-31")[0];
        assert_eq!(
            (p.outstanding, p.unapplied, p.balance),
            (
                Dec::new(75_000, 2),
                Dec::new(10_000, 2),
                Dec::new(65_000, 2)
            )
        );
    }

    #[test]
    fn each_settlement_says_how_it_was_matched() {
        let (_, linked) = receivables();
        let three = linked.by_number(AccrualRole::Receivable, "3").expect("3");
        assert!(
            three
                .settlements
                .iter()
                .all(|s| s.source == SettlementSource::Link)
        );
        assert_eq!(three.source, Some(SettlementSource::Link));
        let r = unlinked(Matching::Tagged, None);
        let doc = |n: &str| {
            r.documents()
                .iter()
                .find(|d| d.role == AccrualRole::Receivable && d.number.as_deref() == Some(n))
                .expect("document")
        };
        assert_eq!(doc("102").source, Some(SettlementSource::Number));
        assert_eq!(doc("101").source, Some(SettlementSource::Fifo));
        let fifo = unlinked(Matching::Fifo, None);
        assert!(
            fifo.documents()
                .iter()
                .flat_map(|d| &d.settlements)
                .all(|s| s.source == SettlementSource::Fifo)
        );
        assert_eq!(
            unlinked(Matching::Links, None)
                .documents()
                .iter()
                .find(|d| d.number.as_deref() == Some("101"))
                .and_then(|d| d.source),
            None
        );
    }

    /// An overpayment, its refund, a payment through an untyped holding
    /// account, and a refund larger than the credit.
    const REFUNDS: &str = "\
account assets:receivable  ; type: A
account assets:bank  ; type: C
account assets:undeposited funds
account revenue  ; type: R

2026-01-01 Acme  ; customer: Acme
    assets:receivable  $100.00
    revenue
2026-01-20 Acme  ; customer: Acme
    assets:undeposited funds  $130.00
    assets:receivable
2026-02-01 Refund of overpayment  ; customer: Acme
    assets:receivable  $30.00
    assets:bank
2026-02-10 Beta  ; customer: Beta
    assets:bank  $20.00
    assets:receivable
2026-02-15 Refund to Beta  ; customer: Beta
    assets:receivable  $25.00
    assets:bank
";

    #[test]
    fn a_refund_uses_up_credit_and_is_no_new_invoice() {
        let journal = parse_journal(REFUNDS, "inline.journal").expect("parses");
        let r = Receivables::build(
            &journal,
            &AccrualRoles::of(&journal),
            &ReceivablesOptions::default(),
        );
        let acme: Vec<_> = r
            .documents()
            .iter()
            .filter(|d| d.party.as_ref().is_some_and(|p| p.name == "Acme"))
            .collect();
        assert_eq!(acme.len(), 1, "the refund is not an invoice: {acme:#?}");
        assert_eq!(acme[0].state, PaymentState::Paid);
        // Through Undeposited Funds is still money in.
        assert_eq!(acme[0].settlements[0].kind, SettlementKind::Payment);
        // Beta's $25 refund uses its $20 credit; the $5 more is owed back.
        let beta: Vec<_> = r
            .documents()
            .iter()
            .filter(|d| d.party.as_ref().is_some_and(|p| p.name == "Beta"))
            .collect();
        assert_eq!(beta.len(), 1);
        assert_eq!(beta[0].outstanding, Dec::new(500, 2));
        assert!(r.unapplied().is_empty(), "{:?}", r.unapplied());
        // Before the refunds, the credits stand.
        let p = &r.position(AccrualRole::Receivable, "2026-01-31")[0];
        assert_eq!(
            (p.outstanding, p.unapplied),
            (Dec::zero(), Dec::new(3_000, 2))
        );
    }

    /// Refunds that reverse a settlement rather than use up a credit: one
    /// that names the invoice it refunds, one before a later invoice that
    /// first-in-first-out would hand the credit to, and an untagged one
    /// after a payment in full.
    const REVERSALS: &str = "\
account assets:receivable  ; type: A
account assets:bank  ; type: C
account revenue  ; type: R

2026-01-01 Acme  ; invoice: 201, customer: Acme
    assets:receivable  $100.00
    revenue
2026-01-10 Acme  ; invoice: 201, customer: Acme
    assets:bank  $100.00
    assets:receivable
2026-01-20 Refund on invoice 201  ; invoice: 201, customer: Acme
    assets:receivable  $40.00
    assets:bank
2026-02-01 Beta  ; invoice: 202, customer: Beta
    assets:receivable  $100.00
    revenue
2026-02-05 Beta  ; customer: Beta
    assets:bank  $150.00
    assets:receivable
2026-02-10 Refund of overpayment  ; customer: Beta
    assets:receivable  $50.00
    assets:bank
2026-03-01 Beta  ; invoice: 203, customer: Beta
    assets:receivable  $80.00
    revenue
2026-03-05 Gamma  ; invoice: 204, customer: Gamma
    assets:receivable  $60.00
    revenue
2026-03-06 Gamma  ; customer: Gamma
    assets:bank  $60.00
    assets:receivable
2026-03-20 Refund to Gamma  ; customer: Gamma
    assets:receivable  $60.00
    assets:bank
";

    fn reversals(matching: Matching) -> (Journal, Receivables) {
        let journal = parse_journal(REVERSALS, "inline.journal").expect("parses");
        let options = ReceivablesOptions {
            matching,
            ..ReceivablesOptions::default()
        };
        let r = Receivables::build(&journal, &AccrualRoles::of(&journal), &options);
        (journal, r)
    }

    #[test]
    fn a_refund_naming_its_invoice_reopens_it_and_is_no_second_document() {
        for matching in [Matching::Tagged, Matching::Fifo] {
            let (journal, r) = reversals(matching);
            let numbered: Vec<_> = r
                .documents()
                .iter()
                .filter(|d| d.number.as_deref() == Some("201"))
                .collect();
            assert_eq!(numbered.len(), 1, "{matching:?}: {numbered:#?}");
            assert_eq!(numbered[0].outstanding, Dec::new(4_000, 2), "{matching:?}");
            assert_eq!(numbered[0].state, PaymentState::Partial, "{matching:?}");
            // Paid in full until the refund.
            assert_eq!(numbered[0].outstanding_on("2026-01-15"), Dec::zero());
            assert_eq!(numbered[0].outstanding_on("2026-01-20"), Dec::new(4_000, 2));
            // The books' document index finds one invoice 201, not two.
            let index = super::super::documents::DocumentIndex::build(
                &journal,
                &AccrualRoles::of(&journal),
            );
            assert_eq!(index.get(AccrualRole::Receivable, "201").len(), 1);
            assert!(index.duplicates().is_empty());
        }
    }

    #[test]
    fn a_refund_uses_the_credit_before_a_later_invoice_can() {
        for matching in [Matching::Tagged, Matching::Fifo] {
            let (_, r) = reversals(matching);
            let beta: Vec<(Option<&str>, Dec)> = r
                .documents()
                .iter()
                .filter(|d| d.party.as_ref().is_some_and(|p| p.name == "Beta"))
                .map(|d| (d.number.as_deref(), d.outstanding))
                .collect();
            assert_eq!(
                beta,
                [
                    (Some("202"), Dec::zero()),
                    (Some("203"), Dec::new(8_000, 2))
                ],
                "{matching:?}"
            );
            assert!(r.unapplied().is_empty(), "{matching:?} {:?}", r.unapplied());
        }
    }

    #[test]
    fn a_refund_with_no_credit_reverses_the_latest_payment() {
        let (_, r) = reversals(Matching::Tagged);
        let gamma: Vec<_> = r
            .documents()
            .iter()
            .filter(|d| d.party.as_ref().is_some_and(|p| p.name == "Gamma"))
            .collect();
        assert_eq!(gamma.len(), 1, "{gamma:#?}");
        assert_eq!(gamma[0].outstanding, Dec::new(6_000, 2));
        assert_eq!(gamma[0].state, PaymentState::Open);
        assert_eq!(
            gamma[0].settlements.last().map(|s| s.kind),
            Some(SettlementKind::Refund)
        );
        // Not paid in full, so not in the days to pay; 202 is.
        let paid = r.average_days_to_pay(AccrualRole::Receivable);
        assert_eq!(paid.documents, 1);
    }

    #[test]
    fn reversals_keep_the_position_the_account_balance() {
        let journal = parse_journal(REVERSALS, "inline.journal").expect("parses");
        let roles = AccrualRoles::of(&journal);
        for (_, matching) in Matching::NAMES {
            let r = Receivables::build(
                &journal,
                &roles,
                &ReceivablesOptions {
                    matching,
                    ..ReceivablesOptions::default()
                },
            );
            for day in [
                "2026-01-10",
                "2026-01-19",
                "2026-01-20",
                "2026-02-05",
                "2026-02-10",
                "2026-03-01",
                "2026-03-06",
                "2026-03-20",
                "2026-12-31",
            ] {
                assert_eq!(
                    positions(&r, AccrualRole::Receivable, day),
                    balance(&journal, AccrualRole::Receivable, day),
                    "{matching:?} on {day}"
                );
                // What the open documents owe is the position's outstanding.
                let listed = r
                    .open_on(AccrualRole::Receivable, day)
                    .fold(Dec::zero(), |sum, (_, owed)| sum.add(owed).expect("adds"));
                let figure = r
                    .position(AccrualRole::Receivable, day)
                    .iter()
                    .fold(Dec::zero(), |sum, p| sum.add(p.outstanding).expect("adds"));
                assert_eq!(listed, figure, "{matching:?} on {day}");
            }
        }
    }

    #[test]
    fn ratio_rounds_half_away_from_zero() {
        assert_eq!(
            ratio(Dec::new(1, 0), Dec::new(3, 0), 1),
            Some(Dec::new(3, 1))
        );
        assert_eq!(
            ratio(Dec::new(2, 0), Dec::new(3, 0), 1),
            Some(Dec::new(7, 1))
        );
        assert_eq!(
            ratio(Dec::new(5, 2), Dec::new(1, 1), 1),
            Some(Dec::new(5, 1))
        );
        assert_eq!(
            ratio(Dec::new(-1, 0), Dec::new(4, 0), 1),
            Some(Dec::new(-3, 1))
        );
        assert_eq!(ratio(Dec::new(1, 0), Dec::zero(), 1), None);
    }
}
