//! Invoices, bills and their payments: 1:1 matching
//! through a receivable or payable account, with a short payment's
//! difference offered as a fee.
//!
//! Only the tag, the ids and the link machinery are transfer matching's
//! ([`crate::matching`]); the candidates and the ranking are this module's:
//!
//! - **Invoice side:** a receivable debit (or payable credit) with no `match`.
//! - **Payment side:** a receivable credit (or payable debit) with no `match`,
//!   in a transaction with a cash leg.
//! - **Pairing:** same account and commodity, the payment on or after the
//!   invoice, both inside the lookback; ranked by invoice number, then
//!   whether the payment fits (an overpayment ranks below any exact or short
//!   fit), then customer/vendor, then amount (exact, then short by at most
//!   the tolerance), then the smallest gap; assigned one-to-one in that
//!   order.
//!
//! A pair is **clear** when it is unambiguous, has an invoice-number or
//! customer signal, and its amounts are exact. A short payment links through
//! [`link_ops`] with the fee edit; an overpayment is shown but never linked
//! (customer credits come later).

use super::schedule::{Party, PartyKind};
use super::{AccrualRole, AccrualRoles, CUSTOMER_TAG, INVOICE_TAG, VENDOR_TAG, day_of, tag_value};
use crate::decimal::Dec;
use crate::edit::EditOp;
use crate::matching::{self, MATCH_TAG, PostingRef, TxnOps};
use crate::model::{Amount, Journal, Posting, PostingType, Transaction};
use crate::projections::is_generated;
use crate::review::similarity_key;
use std::collections::{BTreeMap, HashMap};
use thiserror::Error;

/// Default lookback, in days.
pub const DEFAULT_LOOKBACK_DAYS: u32 = 180;
/// Default fee tolerance: 3% of the invoice, no cap, in basis points.
pub const DEFAULT_TOLERANCE_BPS: u32 = 300;
/// Default lead: a payment may come up to this many days BEFORE its invoice
/// (Patrick, 2026-11-18: a payroll provider debits the bank, then sends the
/// bill a few days later).
pub const DEFAULT_LEAD_DAYS: u32 = 4;

/// What settlement matching is asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SettleSettings {
    /// Only postings dated within this many days before `today`; `0` is no
    /// limit.
    pub lookback_days: u32,
    /// The largest short payment, in basis points of the invoice.
    pub tolerance_bps: u32,
    /// How many days a payment may precede its invoice and still be
    /// proposed for it.
    pub lead_days: u32,
}

impl Default for SettleSettings {
    fn default() -> Self {
        Self {
            lookback_days: DEFAULT_LOOKBACK_DAYS,
            tolerance_bps: DEFAULT_TOLERANCE_BPS,
            lead_days: DEFAULT_LEAD_DAYS,
        }
    }
}

/// Which side of a settlement a posting is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Side {
    /// The invoice or bill.
    Invoice,
    /// The payment.
    Payment,
}

/// One candidate posting.
#[derive(Debug, Clone)]
pub struct SettleCandidate<'j> {
    /// Where it is.
    pub at: PostingRef,
    /// Invoice or payment.
    pub side: Side,
    /// The receivable or payable account.
    pub account: &'j str,
    /// Receivable or payable.
    pub role: AccrualRole,
    /// The effective date.
    pub date: &'j str,
    /// Its one amount.
    pub amount: &'j Amount,
    /// The transaction's `invoice:` tag.
    pub invoice: Option<&'j str>,
    /// The `customer:`/`vendor:` it carries.
    pub party: Option<Party>,
}

/// How a payment's amount fits its invoice's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fit {
    /// Equal.
    Exact,
    /// Short by `fee`, within the tolerance.
    Short {
        /// The difference, a positive magnitude.
        fee: Dec,
    },
    /// The payment is larger: shown, never linked.
    Over {
        /// The excess, a positive magnitude.
        excess: Dec,
    },
}

/// A proposed invoice ↔ payment pair.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettleProposal {
    /// The invoice's settlement posting.
    pub invoice: PostingRef,
    /// The payment's settlement posting.
    pub payment: PostingRef,
    /// How the amounts fit.
    pub fit: Fit,
    /// Matched on the invoice number.
    pub by_number: bool,
    /// Matched on the customer or vendor.
    pub by_party: bool,
    /// Days between the invoice and the payment, either way round.
    pub gap_days: u32,
    /// The payment came before the invoice (within the lead days).
    pub early: bool,
    /// Another pair shared a side with the same rank.
    pub ambiguous: bool,
    /// Eligible for "Link all clear".
    pub clear: bool,
}

/// Why a settlement can't be linked.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SettleError {
    /// The postings aren't a legal settlement pair.
    #[error("{0}")]
    NotAPair(String),
    /// A short payment needs a fee account.
    #[error("a fee account is needed for the {0} difference")]
    FeeAccountNeeded(String),
    /// The payment is larger than the invoice.
    #[error("the payment is larger than the invoice; customer credits are not supported yet")]
    Overpayment,
    /// The link ops refused.
    #[error(transparent)]
    Match(#[from] matching::MatchError),
}

fn party_tag(tags: &[(String, String)]) -> Option<Party> {
    [
        (CUSTOMER_TAG, PartyKind::Customer),
        (VENDOR_TAG, PartyKind::Vendor),
    ]
    .into_iter()
    .find_map(|(tag, kind)| {
        tag_value(tags, tag)
            .filter(|name| !name.is_empty())
            .map(|name| Party {
                kind,
                name: name.to_string(),
            })
    })
}

/// The posting's `customer:`/`vendor:`, else the transaction's.
pub(crate) fn party_of(txn: &Transaction, posting: &Posting) -> Option<Party> {
    party_tag(&posting.tags).or_else(|| party_tag(&txn.tags))
}

/// Every candidate, in file order.
#[must_use]
pub fn candidates<'j>(
    journal: &'j Journal,
    roles: &AccrualRoles,
    settings: &SettleSettings,
    today: &str,
) -> Vec<SettleCandidate<'j>> {
    let types = crate::reports::AccountTypes::new(&crate::reports::account_decls(journal));
    let cutoff = (settings.lookback_days > 0)
        .then(|| day_of(today) - i32::try_from(settings.lookback_days).unwrap_or(i32::MAX));
    journal
        .transactions
        .iter()
        .enumerate()
        .filter(|(_, txn)| {
            // A link is a tag on the entry, which one made from CSV data can't hold.
            !is_generated(txn) && !super::is_recognition_entry(txn) && !journal.is_from_csv(txn)
        })
        .flat_map(|(position, txn)| {
            let cash = txn.postings.iter().any(|p| types.is_cash(&p.account.0));
            txn.postings
                .iter()
                .enumerate()
                .filter_map(move |(at, posting)| {
                    let role = roles
                        .role(&posting.account.0)
                        .filter(|r| r.is_settlement())?;
                    if posting.generated.is_some()
                        || posting.ptype != PostingType::Regular
                        || posting.balance_assertion.is_some()
                        || posting.tags.iter().any(|(name, _)| name == MATCH_TAG)
                    {
                        return None;
                    }
                    let [amount] = posting.amounts.as_slice() else {
                        return None;
                    };
                    if amount.is_annotated() || amount.quantity.is_zero() {
                        return None;
                    }
                    let debit = amount.quantity.mantissa > 0;
                    let side = match (role, debit) {
                        (AccrualRole::Receivable, true) | (AccrualRole::Payable, false) => {
                            Side::Invoice
                        }
                        _ if cash => Side::Payment,
                        _ => return None,
                    };
                    Some(SettleCandidate {
                        at: PostingRef {
                            position,
                            txn: txn.index,
                            posting: at,
                        },
                        side,
                        account: &posting.account.0,
                        role,
                        date: posting.date.as_deref().unwrap_or(&txn.date),
                        amount,
                        invoice: tag_value(&txn.tags, INVOICE_TAG).filter(|n| !n.is_empty()),
                        party: party_of(txn, posting),
                    })
                })
        })
        .filter(|candidate| cutoff.is_none_or(|cutoff| day_of(candidate.date) >= cutoff))
        .collect()
}

/// Whether `text` contains `word` as a whole word (ASCII case-insensitive).
pub(crate) fn has_word(text: &str, word: &str) -> bool {
    let text = text.to_ascii_lowercase();
    let word = word.to_ascii_lowercase();
    text.match_indices(&word).any(|(at, _)| {
        let before = text[..at].chars().next_back();
        let after = text[at + word.len()..].chars().next();
        !before.is_some_and(char::is_alphanumeric) && !after.is_some_and(char::is_alphanumeric)
    })
}

/// The payee similarity key → party of the invoices already linked to
/// payments with that key: "the customer most often seen with the payment's
/// payee in earlier matched payments".
fn learned_parties(journal: &Journal) -> HashMap<String, Party> {
    let links = matching::links(journal);
    let mut counts: HashMap<String, BTreeMap<(u8, String), usize>> = HashMap::new();
    for (id, (a, b)) in links.pairs() {
        if !links.is_settlement(id) {
            continue;
        }
        let side = |at: PostingRef| {
            let txn = &journal.transactions[at.position];
            (txn, &txn.postings[at.posting])
        };
        let ((ta, pa), (tb, pb)) = (side(*a), side(*b));
        // The invoice is the one with a party; the payment the other.
        let (party, payment) = match (party_of(ta, pa), party_of(tb, pb)) {
            (Some(party), None) => (party, tb),
            (None, Some(party)) => (party, ta),
            _ => continue,
        };
        if let Some(key) = similarity_key(&payment.description) {
            let kind = u8::from(party.kind == PartyKind::Vendor);
            *counts
                .entry(key)
                .or_default()
                .entry((kind, party.name))
                .or_default() += 1;
        }
    }
    counts
        .into_iter()
        .filter_map(|(key, counts)| {
            let ((kind, name), _) = counts.into_iter().max_by_key(|(_, n)| *n)?;
            let kind = if kind == 1 {
                PartyKind::Vendor
            } else {
                PartyKind::Customer
            };
            Some((key, Party { kind, name }))
        })
        .collect()
}

/// The fit of `payment` against `invoice`, or `None` beyond the tolerance.
fn fit(invoice: &Amount, payment: &Amount, tolerance_bps: u32) -> Option<Fit> {
    let inv = invoice.quantity.abs().ok()?;
    let pay = payment.quantity.abs().ok()?;
    let diff = inv.sub(pay).ok()?;
    if diff.is_zero() {
        return Some(Fit::Exact);
    }
    if diff.mantissa < 0 {
        return Some(Fit::Over {
            excess: diff.neg().ok()?,
        });
    }
    // diff ≤ inv × bps / 10000, exactly.
    let limit = inv.mul(Dec::new(i128::from(tolerance_bps), 4)).ok()?;
    (limit.sub(diff).ok()?.mantissa >= 0).then_some(Fit::Short { fee: diff })
}

/// Propose 1:1 pairs among the candidates, in invoice date order.
#[must_use]
pub fn propose(
    journal: &Journal,
    roles: &AccrualRoles,
    settings: &SettleSettings,
    today: &str,
) -> Vec<SettleProposal> {
    let all = candidates(journal, roles, settings, today);
    let learned = learned_parties(journal);
    let (invoices, payments): (Vec<&SettleCandidate<'_>>, Vec<&SettleCandidate<'_>>) =
        all.iter().partition(|c| c.side == Side::Invoice);
    let payment_party = |c: &SettleCandidate<'_>| {
        c.party.clone().or_else(|| {
            similarity_key(&journal.transactions[c.at.position].description)
                .and_then(|key| learned.get(&key).cloned())
        })
    };
    // Every legal pair with its rank.
    let mut pairs: Vec<(usize, usize, SettleProposal)> = Vec::new();
    for (i, invoice) in invoices.iter().enumerate() {
        for (j, payment) in payments.iter().enumerate() {
            // A payment may come up to `lead_days` before its invoice (a
            // payroll draw, then its bill), never earlier than that.
            if invoice.account != payment.account
                || invoice.amount.commodity != payment.amount.commodity
                || day_of(payment.date)
                    < day_of(invoice.date) - i32::try_from(settings.lead_days).unwrap_or(i32::MAX)
                || invoice.at.position == payment.at.position
            {
                continue;
            }
            let Some(fit) = fit(invoice.amount, payment.amount, settings.tolerance_bps) else {
                continue;
            };
            let description = &journal.transactions[payment.at.position].description;
            let by_number = invoice.invoice.is_some_and(|number| {
                payment.invoice == Some(number) || has_word(description, number)
            });
            let by_party = invoice
                .party
                .as_ref()
                .is_some_and(|party| payment_party(payment).as_ref() == Some(party));
            let (gap, early) = gap_between(invoice.date, payment.date);
            pairs.push((
                i,
                j,
                SettleProposal {
                    invoice: invoice.at,
                    payment: payment.at,
                    fit,
                    by_number,
                    by_party,
                    gap_days: gap,
                    early,
                    ambiguous: false,
                    clear: false,
                },
            ));
        }
    }
    // The invoice number decides first; then an overpayment ranks below
    // every exact or short fit, so a same-customer overpayment never takes a
    // payment that fits another invoice exactly; then the customer, the fit
    // and the gap.
    let rank = |p: &SettleProposal| {
        (
            !p.by_number,
            matches!(p.fit, Fit::Over { .. }),
            !p.by_party,
            match p.fit {
                Fit::Exact => 0,
                Fit::Short { .. } => 1,
                Fit::Over { .. } => 2,
            },
            p.gap_days,
        )
    };
    pairs.sort_by_key(|(i, j, p)| (rank(p), invoices[*i].at.position, payments[*j].at.position));
    let mut taken_invoice = vec![false; invoices.len()];
    let mut taken_payment = vec![false; payments.len()];
    let mut chosen: Vec<SettleProposal> = Vec::new();
    for (k, (i, j, proposal)) in pairs.iter().enumerate() {
        if taken_invoice[*i] || taken_payment[*j] {
            continue;
        }
        taken_invoice[*i] = true;
        taken_payment[*j] = true;
        let ambiguous = pairs.iter().enumerate().any(|(other, (oi, oj, op))| {
            other != k && (oi == i || oj == j) && rank(op) == rank(proposal)
        });
        let clear =
            !ambiguous && (proposal.by_number || proposal.by_party) && proposal.fit == Fit::Exact;
        chosen.push(SettleProposal {
            ambiguous,
            clear,
            ..proposal.clone()
        });
    }
    chosen.sort_by_key(|p| {
        (
            journal.transactions[p.invoice.position].date.clone(),
            p.invoice.position,
        )
    });
    chosen
}

/// The proposal for one chosen pair, scored as [`propose`] scores it — for
/// linking a pair by hand, or re-checking a proposal against a fresh journal.
/// `None` when the two aren't a legal pair (not an invoice and a payment
/// candidate on one account and commodity, or beyond the tolerance).
///
/// The payment may come before the invoice by any number of days here: a pair
/// handed to this was chosen (proposed within the lead days, or picked by
/// hand), and the order alone doesn't make it illegal.
#[must_use]
pub fn pair(
    journal: &Journal,
    roles: &AccrualRoles,
    invoice: PostingRef,
    payment: PostingRef,
    tolerance_bps: u32,
) -> Option<SettleProposal> {
    pair_among(
        journal,
        &pair_candidates(journal, roles),
        invoice,
        payment,
        tolerance_bps,
    )
}

/// Every candidate [`pair`] could pair, worked out once: no lookback, no lead.
/// Build it once to check many pairs (a batch link) without re-scanning the
/// journal for each.
#[must_use]
pub fn pair_candidates<'j>(journal: &'j Journal, roles: &AccrualRoles) -> Vec<SettleCandidate<'j>> {
    let settings = SettleSettings {
        lookback_days: 0,
        tolerance_bps: DEFAULT_TOLERANCE_BPS,
        lead_days: u32::MAX,
    };
    candidates(journal, roles, &settings, "9999-12-31")
}

/// [`pair`], among candidates already worked out by [`pair_candidates`].
#[must_use]
pub fn pair_among(
    journal: &Journal,
    all: &[SettleCandidate<'_>],
    invoice: PostingRef,
    payment: PostingRef,
    tolerance_bps: u32,
) -> Option<SettleProposal> {
    let find = |at: PostingRef, side| all.iter().find(|c| c.at == at && c.side == side);
    let (inv, pay) = (find(invoice, Side::Invoice)?, find(payment, Side::Payment)?);
    if inv.account != pay.account
        || inv.amount.commodity != pay.amount.commodity
        || inv.at.position == pay.at.position
    {
        return None;
    }
    let fit = fit(inv.amount, pay.amount, tolerance_bps)?;
    let description = &journal.transactions[pay.at.position].description;
    let by_number = inv
        .invoice
        .is_some_and(|number| pay.invoice == Some(number) || has_word(description, number));
    let by_party = inv.party.is_some() && inv.party == pay.party;
    Some(SettleProposal {
        invoice,
        payment,
        fit,
        by_number,
        by_party,
        gap_days: gap_between(inv.date, pay.date).0,
        early: gap_between(inv.date, pay.date).1,
        ambiguous: false,
        clear: by_number || by_party,
    })
}

/// The day distance between an invoice and its payment, and whether the
/// payment came first.
pub(crate) fn gap_between(invoice: &str, payment: &str) -> (u32, bool) {
    let days = i64::from(day_of(payment)) - i64::from(day_of(invoice));
    (
        u32::try_from(days.unsigned_abs()).unwrap_or(u32::MAX),
        days < 0,
    )
}

/// The account most recently used for fees in payments already linked on
/// `account`: the expense posting of the latest linked payment that has one.
#[must_use]
pub fn fee_account_for(journal: &Journal, account: &str) -> Option<String> {
    let links = matching::links(journal);
    let types = crate::reports::AccountTypes::new(&crate::reports::account_decls(journal));
    links
        .pairs()
        .iter()
        .filter(|(id, _)| links.is_settlement(id))
        .flat_map(|(_, (a, b))| [*a, *b])
        .filter(|at| {
            journal.transactions[at.position].postings[at.posting]
                .account
                .0
                == account
        })
        .map(|at| &journal.transactions[at.position])
        .filter_map(|txn| {
            txn.postings
                .iter()
                .find(|p| types.is_type(&p.account.0, crate::reports::AccountType::Expense))
                .map(|p| (txn.date.clone(), p.account.0.clone()))
        })
        .max()
        .map(|(_, account)| account)
}

fn posting_at(journal: &Journal, at: PostingRef) -> Result<(&Transaction, &Posting), SettleError> {
    journal
        .transactions
        .get(at.position)
        .filter(|txn| txn.index == at.txn)
        .and_then(|txn| txn.postings.get(at.posting).map(|p| (txn, p)))
        .ok_or_else(|| SettleError::NotAPair("a posting is no longer where it was".into()))
}

/// The fee edit: the payment's settlement posting set to
/// exactly the invoice's negation (made explicit if it was elided), and a
/// `fee_account` posting for the difference. Every other leg is kept as
/// written — an elided one stays elided. One [`EditOp::Replace`].
///
/// # Errors
/// [`SettleError::NotAPair`] when a posting moved or the fit isn't short.
pub fn fee_ops(
    journal: &Journal,
    proposal: &SettleProposal,
    fee_account: &str,
) -> Result<Vec<EditOp>, SettleError> {
    let (_, invoice) = posting_at(journal, proposal.invoice)?;
    let (txn, payment) = posting_at(journal, proposal.payment)?;
    let (Some(invoice_amount), Some(old)) = (invoice.amounts.first(), payment.amounts.first())
    else {
        return Err(SettleError::NotAPair("a posting has no amount".into()));
    };
    crate::periodic::check_account(fee_account)
        .map_err(|e| SettleError::NotAPair(e.to_string()))?;
    let wanted = invoice_amount
        .quantity
        .neg()
        .map_err(|_| SettleError::NotAPair("overflow".into()))?;
    let delta = wanted
        .sub(old.quantity)
        .map_err(|_| SettleError::NotAPair("overflow".into()))?;
    let fee = delta
        .neg()
        .map_err(|_| SettleError::NotAPair("overflow".into()))?;
    let explicit = |amount: &Amount, quantity: Dec| Amount {
        quantity,
        style: crate::model::AmountStyle {
            precision: amount.style.precision.max(quantity.places),
            ..amount.style.clone()
        },
        ..amount.clone()
    };
    let mut postings: Vec<Posting> = txn
        .postings
        .iter()
        .filter(|p| p.generated.is_none())
        .enumerate()
        .map(|(at, p)| {
            if at == proposal.payment.posting {
                Posting {
                    amounts: vec![explicit(old, wanted)],
                    elided: false,
                    ..p.clone()
                }
            } else if p.elided {
                Posting {
                    amounts: Vec::new(),
                    ..p.clone()
                }
            } else {
                p.clone()
            }
        })
        .collect();
    postings.push(Posting {
        account_as_written: None,
        status: crate::model::Status::Unmarked,
        ptype: PostingType::Regular,
        account: crate::model::AccountName(fee_account.to_string()),
        amounts: vec![explicit(old, fee)],
        balance_assertion: None,
        date: None,
        date2: None,
        comment: String::new(),
        tags: Vec::new(),
        generated: None,
        elided: false,
        lot: None,
        lot_marks: crate::model::LotMarks::default(),
    });
    Ok(vec![EditOp::Replace(Box::new(Transaction {
        postings,
        ..txn.clone()
    }))])
}

/// Link `proposal` with `match:id` on both settlement postings, and, for a
/// short payment, the fee edit first (one batch).
///
/// # Errors
/// [`SettleError::FeeAccountNeeded`] for a short payment with no
/// `fee_account`; [`SettleError::Overpayment`]; [`SettleError::Match`] when
/// the exact pair isn't a legal link.
pub fn link_ops(
    journal: &Journal,
    proposal: &SettleProposal,
    fee_account: Option<&str>,
    id: &str,
) -> Result<TxnOps, SettleError> {
    match proposal.fit {
        Fit::Exact => Ok(matching::link_ops(
            journal,
            proposal.invoice,
            proposal.payment,
            id,
        )?),
        Fit::Over { .. } => Err(SettleError::Overpayment),
        Fit::Short { fee } => {
            let fee_account = fee_account
                .filter(|a| !a.trim().is_empty())
                .ok_or_else(|| SettleError::FeeAccountNeeded(crate::edit::render_dec(fee, '.')))?;
            if !id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
                || id.is_empty()
                || id == matching::IGNORE_VALUE
            {
                return Err(SettleError::Match(matching::MatchError::BadId(
                    id.to_string(),
                )));
            }
            let tag = |at: PostingRef| EditOp::SetPostingTag {
                posting: at.posting,
                name: MATCH_TAG.to_string(),
                value: Some(id.to_string()),
            };
            let mut payment_ops = fee_ops(journal, proposal, fee_account)?;
            payment_ops.push(tag(proposal.payment));
            let mut ops = vec![
                (
                    proposal.invoice.position,
                    proposal.invoice.txn,
                    vec![tag(proposal.invoice)],
                ),
                (proposal.payment.position, proposal.payment.txn, payment_ops),
            ];
            ops.sort_by_key(|(position, _, _)| *position);
            Ok(ops.into_iter().map(|(_, txn, ops)| (txn, ops)).collect())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edit::JournalEditor;
    use crate::parse::parse_journal;

    const TEXT: &str = "\
account assets:accounts receivable  ; type: A, kpi: receivable
account assets:bank  ; type: C
account revenue:services  ; type: R
account expenses:fees  ; type: X

2026-10-01 Invoice 1042  ; invoice: 1042
    assets:accounts receivable  $1000.00  ; customer: Acme
    revenue:services

2026-10-02 Invoice 1043  ; invoice: 1043
    assets:accounts receivable  $1000.00  ; customer: Beta
    revenue:services

2026-10-20 Acme payment INV 1042
    assets:bank  $970.00
    assets:accounts receivable

2026-10-21 Stripe payout
    assets:bank  $1000.00
    assets:accounts receivable

2026-10-22 Big payment
    assets:bank  $5000.00
    assets:accounts receivable
";

    fn setup(text: &str) -> (Journal, AccrualRoles) {
        let journal = parse_journal(text, "inline.journal").expect("parses");
        let roles = AccrualRoles::of(&journal);
        (journal, roles)
    }

    /// Payroll (Patrick, 2026-11-18): the provider debits the bank, and its
    /// bill arrives three days later. Semi-monthly draws of varying amounts.
    const PAYROLL: &str = "\
account liabilities:accounts payable  ; type: L, kpi: payable
account assets:bank  ; type: C
account expenses:payroll  ; type: X

2026-10-01 Gusto debit
    assets:bank  $-4812.33
    liabilities:accounts payable  $4812.33  ; vendor: Gusto

2026-10-04 Gusto payroll bill
    expenses:payroll  $4812.33
    liabilities:accounts payable  $-4812.33  ; vendor: Gusto

2026-10-15 Gusto debit
    assets:bank  $-5107.91
    liabilities:accounts payable  $5107.91  ; vendor: Gusto

2026-10-18 Gusto payroll bill
    expenses:payroll  $5107.91
    liabilities:accounts payable  $-5107.91  ; vendor: Gusto

2026-11-01 Gusto debit
    assets:bank  $-4955.02
    liabilities:accounts payable  $4955.02  ; vendor: Gusto

2026-11-04 Gusto payroll bill
    expenses:payroll  $4955.02
    liabilities:accounts payable  $-4955.02  ; vendor: Gusto

2026-11-15 Gusto debit
    assets:bank  $-5020.00
    liabilities:accounts payable  $5020.00  ; vendor: Gusto
";

    #[test]
    fn a_payroll_bill_pairs_with_the_draw_that_came_three_days_before_it() {
        let (journal, roles) = setup(PAYROLL);
        let proposals = propose(&journal, &roles, &SettleSettings::default(), "2026-11-17");
        let dates = |p: &SettleProposal| {
            (
                journal.transactions[p.invoice.position].date.as_str(),
                journal.transactions[p.payment.position].date.as_str(),
            )
        };
        assert_eq!(
            proposals.iter().map(dates).collect::<Vec<_>>(),
            [
                ("2026-10-04", "2026-10-01"),
                ("2026-10-18", "2026-10-15"),
                ("2026-11-04", "2026-11-01"),
            ],
            "each bill with its own, earlier draw: {proposals:#?}"
        );
        for p in &proposals {
            assert_eq!(p.fit, Fit::Exact);
            assert!(p.early && p.gap_days == 3 && p.by_party && p.clear, "{p:?}");
        }
        // The early draw is linkable as listed.
        let first = &proposals[0];
        assert!(
            pair(
                &journal,
                &roles,
                first.invoice,
                first.payment,
                DEFAULT_TOLERANCE_BPS
            )
            .is_some()
        );

        // With no lead, a bill can only reach the NEXT draw, never exactly.
        let strict = SettleSettings {
            lead_days: 0,
            ..SettleSettings::default()
        };
        let late = propose(&journal, &roles, &strict, "2026-11-17");
        assert!(
            late.iter().all(|p| !p.early && p.fit != Fit::Exact),
            "{late:#?}"
        );
        // A lead shorter than the gap is no lead at all.
        let short = SettleSettings {
            lead_days: 2,
            ..SettleSettings::default()
        };
        assert!(
            propose(&journal, &roles, &short, "2026-11-17")
                .iter()
                .all(|p| !p.early)
        );
    }

    #[test]
    fn an_invoice_number_beats_an_amount_only_match() {
        let (journal, roles) = setup(TEXT);
        let proposals = propose(&journal, &roles, &SettleSettings::default(), "2026-11-17");
        let p1042 = proposals
            .iter()
            .find(|p| p.invoice.position == 0)
            .expect("1042 proposed");
        assert_eq!(p1042.payment.position, 2, "{proposals:#?}");
        assert!(p1042.by_number);
        assert_eq!(
            p1042.fit,
            Fit::Short {
                fee: Dec::new(3000, 2)
            }
        );
        assert!(!p1042.clear, "short is check");
        let p1043 = proposals
            .iter()
            .find(|p| p.invoice.position == 1)
            .expect("1043 proposed");
        assert_eq!((p1043.payment.position, p1043.fit), (3, Fit::Exact));
        assert!(!p1043.clear, "amount only is check");
        // $5000 for a $1000 invoice is never proposed: no invoice is left.
        assert!(proposals.iter().all(|p| p.payment.position != 4));
    }

    /// Two invoices for one customer, $418.90 and $1.50, then one $420.40
    /// payment and one $418.90 payment. The $418.90 payment fits the first
    /// invoice exactly; pairing the $1.50 invoice with it (an overpayment,
    /// same customer) must not outrank that, so the exact pair is proposed.
    #[test]
    fn an_overpayment_never_outranks_an_exact_fit() {
        let text = "\
account assets:accounts receivable  ; type: A, kpi: receivable
account assets:bank  ; type: C
account revenue  ; type: R

2026-09-10 Invoice  ; customer: Alder
    assets:accounts receivable  $1.50
    revenue

2026-09-16 Invoice  ; customer: Alder
    assets:accounts receivable  $418.90
    revenue

2026-09-20 Alder payment
    assets:bank  $418.90
    assets:accounts receivable

2026-10-05 Alder payment
    assets:bank  $420.40
    assets:accounts receivable
";
        let (journal, roles) = setup(text);
        let proposals = propose(&journal, &roles, &SettleSettings::default(), "2026-11-17");
        let exact = proposals
            .iter()
            .find(|p| p.invoice.position == 1)
            .expect("the $418.90 invoice is proposed");
        assert_eq!(
            (exact.payment.position, exact.fit),
            (2, Fit::Exact),
            "{proposals:#?}"
        );
        // The $1.50 invoice gets the other payment, an overpayment, and only
        // after the exact pair took its own.
        let small = proposals
            .iter()
            .find(|p| p.invoice.position == 0)
            .expect("the $1.50 invoice is proposed");
        assert_eq!(small.payment.position, 3);
        assert!(matches!(small.fit, Fit::Over { .. }) && !small.clear);
    }

    #[test]
    fn beyond_tolerance_is_no_proposal_and_overpayment_is_check() {
        let text = TEXT.replace("$970.00", "$969.00");
        let (journal, roles) = setup(&text);
        let proposals = propose(&journal, &roles, &SettleSettings::default(), "2026-11-17");
        assert!(
            proposals.iter().all(|p| p.payment.position != 2),
            "{proposals:#?}"
        );
        let over = TEXT.replace("$970.00", "$1100.00");
        let (journal, roles) = setup(&over);
        let proposals = propose(&journal, &roles, &SettleSettings::default(), "2026-11-17");
        let p = proposals
            .iter()
            .find(|p| p.invoice.position == 0)
            .expect("proposed");
        assert!(matches!(p.fit, Fit::Over { .. }) && !p.clear);
        assert!(matches!(
            link_ops(&journal, p, None, "abc123"),
            Err(SettleError::Overpayment)
        ));
    }

    #[test]
    fn a_fee_link_balances_and_the_legs_cancel_into_a_valid_unbroken_link() {
        let (journal, roles) = setup(TEXT);
        let proposals = propose(&journal, &roles, &SettleSettings::default(), "2026-11-17");
        let p = proposals
            .iter()
            .find(|p| p.invoice.position == 0)
            .expect("proposed");
        assert!(matches!(
            link_ops(&journal, p, None, "abc123"),
            Err(SettleError::FeeAccountNeeded(_))
        ));
        let ops = link_ops(&journal, p, Some("expenses:fees"), "abc123").expect("ops");
        let dir = std::env::temp_dir().join(format!("ll-settle-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let path = dir.join("books.journal");
        std::fs::write(&path, TEXT).expect("write");
        let mut editor = JournalEditor::open(&path).expect("opens");
        let edits: Vec<_> = ops
            .into_iter()
            .map(|(tindex, ops)| {
                (
                    tindex,
                    editor.transaction_fingerprint(tindex).expect("fp"),
                    ops,
                )
            })
            .collect();
        editor.apply_batch(&edits).expect("applies");
        let after = editor.journal().clone();
        let links = matching::links(&after);
        assert!(links.broken().is_empty(), "{:?}", links.broken());
        assert!(links.is_settlement("abc123"));
        let payment = &after.transactions[2];
        assert!(crate::edit::format_transaction(payment).contains("expenses:fees"));
        // Settlement links never collapse into transfer rows.
        let transfers = crate::view::rows::Transfers::of(&after);
        assert!(transfers.is_empty() && !transfers.is_linked(0));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
