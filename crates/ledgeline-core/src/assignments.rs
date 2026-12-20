//! Balance ASSIGNMENTS — a posting with no amount, only a balance assertion
//! (`liabilities:card  = $0`), whose amount hledger computes from the
//! account's running balance.
//!
//! The parser cannot infer such an amount: it depends on every posting before
//! it, in the journal-wide evaluation order. So it leaves the assignment, and
//! the elided leg balancing it, empty ([`crate::parse`]'s `balance_entry`), and
//! this pass fills both in once the whole file tree is read — before lot
//! tracking, auto postings and the assertion check, all of which read the
//! amounts, as in hledger's own pipeline (it balances, assignments included,
//! before it calculates lots).
//!
//! # Semantics
//!
//! Verified against hledger 2.0 and 1.52 (`print -x`, `print -O json`,
//! `bal`), 2026-12-04, on invented journals; each rule is pinned by a test in
//! `tests/balance_assignments.rs`. The two versions agree on all of it.
//!
//! **Order.** The postings are walked in [`crate::assertions::posting_order`]'s
//! order — the assertion check's own — in which a transaction holding an
//! assignment is ONE unit at its own date (a `date:` tag on one of its other
//! postings does not move that posting).
//!
//! **One transaction.** Its postings are taken in order: an explicit amount
//! is added to its account's running balance; an assignment's amount is
//! computed from the running balance at that point and added; an elided leg
//! is skipped. Then the transaction's elided leg (at most one per balancing
//! group, as anywhere) is inferred from the rest — assignments included —
//! and added last. With no elided leg the transaction must balance as it
//! stands, or it is reported unbalanced like any other
//! ([`crate::parse::check_transaction_balances`]).
//!
//! **The amount.** The operator decides what is compared, as for an assertion:
//!
//! | Written | Amount |
//! |---------|--------|
//! | `= X`   | X − the account's own balance, in X's commodity |
//! | `=* X`  | X − the balance of the account and its subaccounts, in X's commodity |
//! | `== X`  | as `=`, plus minus every OTHER commodity of the account's own balance |
//! | `==* X` | as `=*`, plus minus every other commodity of the inclusive balance |
//!
//! Zero parts are dropped, so an assignment the balance already meets has no
//! amount at all (hledger's JSON shows `pamount: []`, `print` shows `0`). An
//! asserted cost (`= 100 EUR @ $1.10`) rides on the computed amount, so it
//! balances at cost. Every assignment, `(virtual)` and `[balanced virtual]`
//! alike, is evaluated.
//!
//! **Refused, as hledger refuses them** (a [`ParseError::BalanceAssignment`]):
//!
//! - an assignment on a posting with its own `date:` tag (`date2:` is fine)
//!   — [`DATED_ASSIGNMENT`];
//! - an assignment to an account that any `=` auto-posting rule names in its
//!   postings, whether or not `--auto` is on and whether or not the rule
//!   matches anything — [`AUTO_POSTED_ASSIGNMENT`].
//!
//! # `~` rules
//!
//! A periodic rule may hold an assignment too. hledger generates its
//! transactions and runs them through this same pass, so each occurrence's
//! amount comes from the running balance at its date: history first, then
//! every earlier generated occurrence (a real transaction sorts before a
//! generated one on the same date, and generated ones on one date keep rule
//! order). [`resolve_occurrences`] does exactly that for a forecast
//! ([`crate::reports::budget::forecast_rule_transactions`]) and for budget
//! goals, which hledger computes from the goal transactions ALONE.
//!
//! # Known differences
//!
//! - With `--auto` in force Ledgeline applies `=` rules after this pass, so an
//!   INCLUSIVE assignment (`=*`) over a subaccount an `=` rule posts to does
//!   not see the generated postings, where hledger's would. (hledger refuses
//!   the exact account, so only the inclusive form can reach one.)
//! - An asserted cost on an account already holding that commodity: hledger
//!   keeps the old units costless and the new ones at the cost, giving a
//!   two-part amount that `print` shows as one; Ledgeline puts the cost on the
//!   net difference.
//! - The assertion check that follows evaluates each posting in turn, so an
//!   assertion on an assigned transaction's OTHER posting, on the same account
//!   as its inferred leg, sees that leg a step earlier than hledger does.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use crate::assertions::{
    AccountBalance, Balances, inclusive_balance, operator, post, posting_order_of, render_amount,
};
use crate::decimal::{Dec, DecError};
use crate::model::{
    Amount, AmountStyle, BalanceAssertion, Commodity, Journal, PeriodicTransaction, Posting,
    Tindex, Transaction,
};
use crate::parse::{ParseError, infer_elided};

/// hledger's refusal of an assignment on a posting with its own `date:`.
pub const DATED_ASSIGNMENT: &str = "Balance assignments and custom posting dates may not be \
     combined.\nBalance assignments may not be used on postings with a custom posting date\n(it \
     makes balancing the journal impossible).\nPlease write the posting amount explicitly (or \
     remove the posting date).";

/// hledger's refusal of an assignment to an account an `=` rule posts to.
pub const AUTO_POSTED_ASSIGNMENT: &str = "Balance assignments and auto postings may not be \
     combined.\nBalance assignments may not be used on accounts affected by auto posting \
     rules\n(it makes balancing the journal impossible).\nPlease write the posting amount \
     explicitly (or remove the auto posting rule(s)).";

/// Resolve every balance assignment in a freshly parsed `journal`, refusing
/// the ones hledger refuses, and say whether there was one. A journal without
/// one is untouched.
///
/// # Errors
/// [`ParseError::BalanceAssignment`] (located) for a refused assignment;
/// [`ParseError::Decimal`] on overflow.
pub(crate) fn resolve_journal(journal: &mut Journal) -> Result<bool, ParseError> {
    if !journal.transactions.iter().any(|transaction| {
        transaction
            .postings
            .iter()
            .any(Posting::is_balance_assignment)
    }) {
        return Ok(false);
    }
    let auto_posted = auto_posted_accounts(journal);
    resolve_balance_assignments(&mut journal.transactions, &auto_posted)?;
    Ok(true)
}

/// The accounts the journal's `=` rules post to, which no assignment may
/// target. hledger reads them off the rules themselves, so a rule that never
/// matches (or `--auto` off) still counts.
pub(crate) fn auto_posted_accounts(journal: &Journal) -> BTreeSet<String> {
    journal
        .auto_rules
        .iter()
        .flat_map(|rule| &rule.postings)
        .map(|posting| posting.account.clone())
        .collect()
}

/// Fill in the amount of every balance assignment in `transactions` (and the
/// elided leg of its transaction), walking them in hledger's evaluation order
/// from zero balances. See the module docs for the rules.
///
/// # Errors
/// [`ParseError::BalanceAssignment`] (located at the assignment) when one is
/// dated or targets an account in `auto_posted`; [`ParseError::Decimal`] on
/// overflow.
pub fn resolve_balance_assignments(
    transactions: &mut [Transaction],
    auto_posted: &BTreeSet<String>,
) -> Result<(), ParseError> {
    let order = posting_order_of(transactions);
    let mut balances = Balances::new();
    // The style a commodity's computed amount is shown in, when it is not the
    // asserted one: that of its first amount, hledger's rule.
    let mut styles: HashMap<Commodity, AmountStyle> = HashMap::new();
    let mut at = 0;
    while let Some(next) = order.get(at) {
        let transaction = &mut transactions[next.position as usize];
        if !transaction
            .postings
            .iter()
            .any(Posting::is_balance_assignment)
        {
            let posting = &transaction.postings[next.posting as usize];
            remember_styles(&mut styles, &posting.amounts);
            post(&mut balances, &posting.account.0, &posting.amounts)?;
            at += 1;
            continue;
        }
        // `posting_order` keeps a transaction with an assignment together, at
        // its own date and in posting order: it is one unit here.
        at += transaction.postings.len();
        resolve_transaction(transaction, &mut balances, &mut styles, auto_posted)?;
    }
    Ok(())
}

/// Resolve one transaction holding an assignment against `balances`, leaving
/// them updated with all of its postings.
fn resolve_transaction(
    transaction: &mut Transaction,
    balances: &mut Balances,
    styles: &mut HashMap<Commodity, AmountStyle>,
    auto_posted: &BTreeSet<String>,
) -> Result<(), ParseError> {
    let pending = |posting: &Posting| posting.elided && !posting.is_balance_assignment();
    for index in 0..transaction.postings.len() {
        let posting = &transaction.postings[index];
        if pending(posting) {
            continue;
        }
        if let Some(assertion) = posting
            .balance_assertion
            .as_ref()
            .filter(|_| posting.is_balance_assignment())
        {
            if posting.date.is_some() {
                return Err(refused(transaction, posting, assertion, DATED_ASSIGNMENT));
            }
            if auto_posted.contains(&posting.account.0) {
                return Err(refused(
                    transaction,
                    posting,
                    assertion,
                    AUTO_POSTED_ASSIGNMENT,
                ));
            }
            let amounts = assigned_amounts(balances, &posting.account.0, assertion, styles)?;
            transaction.postings[index].amounts = amounts;
        }
        let posting = &transaction.postings[index];
        remember_styles(styles, &posting.amounts);
        post(balances, &posting.account.0, &posting.amounts)?;
    }
    // Only now, with the assignments known, can the elided leg be inferred;
    // hledger adds it last.
    infer_elided(&mut transaction.postings, pending)?;
    for posting in transaction
        .postings
        .iter()
        .filter(|posting| pending(posting))
    {
        post(balances, &posting.account.0, &posting.amounts)?;
    }
    Ok(())
}

/// What an assignment posts: the asserted balance minus the running one, in
/// the asserted commodity and (for `==`/`==*`) every other one, zero parts
/// dropped, in commodity order (hledger's mixed-amount order).
fn assigned_amounts(
    balances: &Balances,
    account: &str,
    assertion: &BalanceAssertion,
    styles: &HashMap<Commodity, AmountStyle>,
) -> Result<Vec<Amount>, DecError> {
    let current: AccountBalance = if assertion.inclusive {
        inclusive_balance(balances, account)?
    } else {
        balances.get(account).cloned().unwrap_or_default()
    };
    let target = &assertion.amount;
    let held = |commodity: &Commodity| current.get(commodity).copied().unwrap_or_else(Dec::zero);
    let mut difference: BTreeMap<&Commodity, Dec> = BTreeMap::new();
    difference.insert(
        &target.commodity,
        target.quantity.sub(held(&target.commodity))?,
    );
    if assertion.total {
        for (commodity, quantity) in current.iter().filter(|(c, _)| **c != target.commodity) {
            difference.insert(commodity, quantity.neg()?);
        }
    }
    Ok(difference
        .into_iter()
        .filter(|(_, quantity)| !quantity.is_zero())
        .map(|(commodity, quantity)| {
            let asserted = *commodity == target.commodity;
            let style = if asserted {
                &target.style
            } else {
                styles.get(commodity).unwrap_or(&target.style)
            };
            Amount {
                commodity: commodity.clone(),
                quantity,
                style: AmountStyle {
                    precision: style.precision.max(quantity.places),
                    ..style.clone()
                },
                cost: if asserted { target.cost.clone() } else { None },
                lot: None,
                commodity_as_written: None,
            }
        })
        .collect())
}

/// Record the first style seen for each commodity in `amounts`.
fn remember_styles(styles: &mut HashMap<Commodity, AmountStyle>, amounts: &[Amount]) {
    for amount in amounts {
        styles
            .entry(amount.commodity.clone())
            .or_insert_with(|| amount.style.clone());
    }
}

/// hledger's refusal `message`, located at the assignment's `=`.
fn refused(
    transaction: &Transaction,
    posting: &Posting,
    assertion: &BalanceAssertion,
    message: &str,
) -> ParseError {
    ParseError::Located {
        source_name: transaction.source_file.display().to_string(),
        line: assertion.position.line,
        // The posting as hledger shows it in this message.
        line_text: format!(
            "{}  {} {}",
            posting.account.0,
            operator(assertion.total, assertion.inclusive),
            render_amount(
                assertion.amount.quantity,
                &assertion.amount.commodity,
                &assertion.amount.style
            ),
        ),
        message: message.to_string(),
        refusal: None,
    }
}

/// The transaction `rule` generates on `date`, as hledger's forecast and
/// budget generate one: the rule's mark, code, description, comment and
/// tags ([`PeriodicTransaction::header`]), and its
/// postings as parsed — an assignment and its elided leg still EMPTY, for
/// [`resolve_balance_assignments`].
#[must_use]
pub fn rule_transaction(rule: &PeriodicTransaction, date: &str) -> Transaction {
    let (status, code, description) = rule.header();
    Transaction {
        index: Tindex(0),
        date: date.to_string(),
        date2: None,
        status,
        code,
        description: description.to_string(),
        comment: rule.comment.clone(),
        preceding_comment: String::new(),
        tags: rule.tags.clone(),
        postings: rule.postings.clone(),
        account_prefix: None,
        source_span: rule.source_span,
        source_file: rule.source_file.clone(),
    }
}

/// The transactions `firings` generate — `(date, rule)` pairs, one rule's
/// dates ascending, as [`crate::reports::budget`] walks them — with every
/// assignment resolved against `history` and then each earlier generated
/// transaction, in hledger's order: by date, a real transaction before a
/// generated one on the same date, and generated ones on one date in rule
/// order. Returned in that order.
///
/// When no rule holds an assignment nothing depends on a balance, and the
/// rules' own balanced postings are used as they are.
///
/// # Errors
/// As [`resolve_balance_assignments`].
pub fn resolve_occurrences(
    history: &[Transaction],
    auto_posted: &BTreeSet<String>,
    firings: &[(String, &PeriodicTransaction)],
) -> Result<Vec<Transaction>, ParseError> {
    let mut generated: Vec<Transaction> = firings
        .iter()
        .map(|(date, rule)| rule_transaction(rule, date))
        .collect();
    // Stable, so one date keeps rule order.
    generated.sort_by(|a, b| a.date.cmp(&b.date));
    if !firings
        .iter()
        .any(|(_, rule)| rule.has_balance_assignments())
    {
        return Ok(generated);
    }
    let mut all: Vec<Transaction> = history.iter().cloned().chain(generated).collect();
    resolve_balance_assignments(&mut all, auto_posted)?;
    Ok(all.split_off(history.len()))
}
