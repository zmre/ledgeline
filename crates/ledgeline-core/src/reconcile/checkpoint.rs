//! Checkpoints: reading them, and the rule for what is on a statement.

use super::{ASSERT, DESCRIPTION, FROM_IMPORT, ONLY_TAGGED, OUTSTANDING, RECONCILED, STATEMENT};
use crate::accrual::tag_value;
use crate::assertions::effective_date;
use crate::decimal::{Dec, DecError};
use crate::edit::render_dec;
use crate::model::{
    AccountName, Amount, BalanceAssertion, Commodity, Journal, LotMarks, Posting, PostingType,
    SourcePos, Status, Tindex, Transaction,
};
use std::collections::HashMap;
use std::path::PathBuf;

/// An entry that closes a statement period for one account and commodity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checkpoint {
    /// Its place in [`Journal::transactions`].
    pub position: usize,
    pub account: AccountName,
    pub commodity: Commodity,
    /// The statement's date.
    pub date: String,
    /// The balance the statement shows, or `None` when the tag isn't a number.
    pub statement: Option<Dec>,
    /// Only postings tagged `reconciled:` are on the statement.
    pub only_tagged: bool,
    /// The statement covers the account's subaccounts too.
    pub inclusive: bool,
    /// An import worked out its figures, so they may be worked out again. A
    /// person's stay as they are.
    pub computed: bool,
}

/// What a posting's own tags say about statements.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum OwnTag {
    /// `reconciled:` with this date.
    Reconciled(String),
    /// `outstanding:`.
    Outstanding,
    None,
}

impl OwnTag {
    /// `reconciled:` counts only with a date to compare. `outstanding:` counts
    /// whatever its value, as it does for `hledger bal not:tag:outstanding`.
    pub(super) fn of(posting: &Posting) -> Self {
        if posting.comment.is_empty() {
            return Self::None;
        }
        // A posting that was never in a file has only its comment.
        let parsed;
        let tags = if posting.tags.is_empty() && posting.comment.contains(':') {
            parsed = crate::parse::parse_tags(&posting.comment);
            &parsed
        } else {
            &posting.tags
        };
        match tag_value(tags, RECONCILED).and_then(date_of) {
            Some(date) => Self::Reconciled(date),
            None if tag_value(tags, OUTSTANDING).is_some() => Self::Outstanding,
            None => Self::None,
        }
    }
}

/// The ISO date `value` holds, if it holds one.
fn date_of(value: &str) -> Option<String> {
    crate::parse::normalize_date(value, None).ok()
}

/// The rule: whether a posting with the tag `own`, dated `date`, is on the
/// statement of `on`. The first of these that applies decides:
///
/// 1. It is tagged `reconciled:DATE`: yes when DATE is `on` or earlier.
/// 2. It is tagged `outstanding:`: no.
/// 3. It is dated after `on`: no.
/// 4. The first checkpoint on or after its date, whose `only-tagged:`
///    `covering` returns: no if that is set. Otherwise, or with no checkpoint
///    yet: yes.
///
/// Its clearing mark is never asked. People use `*` for other things.
pub(super) fn is_on(
    own: &OwnTag,
    date: &str,
    on: &str,
    covering: impl FnOnce() -> Option<bool>,
) -> bool {
    match own {
        OwnTag::Reconciled(reconciled) => reconciled.as_str() <= on,
        OwnTag::Outstanding => false,
        OwnTag::None => date <= on && !covering().unwrap_or(false),
    }
}

/// Every checkpoint in a journal.
#[derive(Debug, Clone, Default)]
pub struct Checkpoints {
    /// In date order, and in journal order within a day.
    all: Vec<Checkpoint>,
    /// Indices into `all`, by the account named.
    by_account: HashMap<String, Vec<usize>>,
}

impl Checkpoints {
    /// The checkpoints of `journal`: each entry tagged `reconciled:DATE` and
    /// `statement:`, once per posting of it that asserts a balance.
    #[must_use]
    pub fn find(journal: &Journal) -> Self {
        let mut all: Vec<Checkpoint> = journal
            .transactions
            .iter()
            .enumerate()
            .filter(|(_, txn)| is_checkpoint(txn))
            .flat_map(|(position, txn)| {
                let date = tag_value(&txn.tags, RECONCILED).and_then(date_of);
                let statement = tag_value(&txn.tags, STATEMENT)
                    .and_then(|value| Dec::parse_strict(value, '.').ok());
                let only_tagged = tag_value(&txn.tags, ONLY_TAGGED).is_some();
                let computed = tag_value(&txn.tags, FROM_IMPORT).is_some();
                txn.postings.iter().filter_map(move |posting| {
                    let assertion = posting.balance_assertion.as_ref()?;
                    Some(Checkpoint {
                        position,
                        account: posting.account.clone(),
                        commodity: assertion.amount.commodity.clone(),
                        date: date.clone()?,
                        statement,
                        only_tagged,
                        inclusive: assertion.inclusive,
                        computed,
                    })
                })
            })
            .collect();
        all.sort_by(|a, b| a.date.cmp(&b.date).then(a.position.cmp(&b.position)));
        let mut by_account: HashMap<String, Vec<usize>> = HashMap::new();
        for (at, checkpoint) in all.iter().enumerate() {
            by_account
                .entry(checkpoint.account.0.clone())
                .or_default()
                .push(at);
        }
        Self { all, by_account }
    }

    /// Every checkpoint, oldest first.
    #[must_use]
    pub fn all(&self) -> &[Checkpoint] {
        &self.all
    }

    /// The checkpoints that cover `account` in `commodity`: its own, and those
    /// of a parent whose statement includes its subaccounts.
    pub(super) fn covering<'a, 'k>(
        &'a self,
        account: &'k str,
        commodity: &'k Commodity,
    ) -> impl Iterator<Item = &'a Checkpoint> + use<'a, 'k> {
        let parents = account.match_indices(':').map(|(at, _)| &account[..at]);
        std::iter::once(account)
            .chain(parents)
            .filter_map(|name| Some((name, self.by_account.get(name)?)))
            .flat_map(move |(name, indices)| {
                indices
                    .iter()
                    .map(|&at| &self.all[at])
                    .filter(move |checkpoint| checkpoint.inclusive || name == account)
            })
            .filter(move |checkpoint| checkpoint.commodity == *commodity)
    }

    /// The newest checkpoint that covers `account` in `commodity`.
    #[must_use]
    pub fn latest(&self, account: &str, commodity: &Commodity) -> Option<&Checkpoint> {
        self.covering(account, commodity)
            .max_by(|a, b| a.date.cmp(&b.date))
    }

    /// The first checkpoint on or after `date` that covers `account` in
    /// `commodity`.
    #[must_use]
    pub fn first_from(
        &self,
        account: &str,
        commodity: &Commodity,
        date: &str,
    ) -> Option<&Checkpoint> {
        self.covering(account, commodity)
            .filter(|checkpoint| checkpoint.date.as_str() >= date)
            .min_by(|a, b| a.date.cmp(&b.date))
    }

    /// Whether `posting` of `txn` is on its account's statement of `on`, in
    /// `commodity`. Only the posting's own tags are read, never its status:
    ///
    /// 1. Tagged `reconciled:DATE`: yes when DATE is `on` or earlier.
    /// 2. Tagged `outstanding:`: no.
    /// 3. Dated after `on` (by its own `date:`, if it has one): no.
    /// 4. Otherwise yes, unless the first checkpoint on or after its date is
    ///    tagged `only-tagged:`.
    #[must_use]
    pub fn on_statement(
        &self,
        txn: &Transaction,
        posting: &Posting,
        commodity: &Commodity,
        on: &str,
    ) -> bool {
        let date = effective_date(txn, posting);
        is_on(&OwnTag::of(posting), date, on, || {
            self.first_from(&posting.account.0, commodity, date)
                .map(|checkpoint| checkpoint.only_tagged)
        })
    }

    /// Whether `posting` of `txn` has been reconciled in `commodity` at all: it
    /// is tagged `reconciled:` with a date, or it is on the statement of its
    /// account's newest checkpoint. With no checkpoint only the tag counts.
    #[must_use]
    pub fn is_reconciled(
        &self,
        txn: &Transaction,
        posting: &Posting,
        commodity: &Commodity,
    ) -> bool {
        matches!(OwnTag::of(posting), OwnTag::Reconciled(_))
            || self
                .latest(&posting.account.0, commodity)
                .is_some_and(|newest| self.on_statement(txn, posting, commodity, &newest.date))
    }

    /// What the rule says is on `checkpoint`'s statement, added up. When it is
    /// not [`Checkpoint::statement`], the period has changed since.
    ///
    /// # Errors
    /// [`DecError`] when the sum overflows.
    pub fn statement_total(
        &self,
        journal: &Journal,
        checkpoint: &Checkpoint,
    ) -> Result<Dec, DecError> {
        journal
            .transactions
            .iter()
            .flat_map(|txn| txn.postings.iter().map(move |posting| (txn, posting)))
            .filter(|(_, posting)| {
                covers(
                    &checkpoint.account.0,
                    checkpoint.inclusive,
                    &posting.account.0,
                )
            })
            .filter(|(txn, posting)| {
                self.on_statement(txn, posting, &checkpoint.commodity, &checkpoint.date)
            })
            .try_fold(Dec::zero(), |total, (_, posting)| {
                total.add(quantity_in(posting, &checkpoint.commodity)?)
            })
    }
}

/// Whether a statement of `account` covers postings to `other`.
pub(crate) fn covers(account: &str, inclusive: bool, other: &str) -> bool {
    match other.strip_prefix(account) {
        Some("") => true,
        Some(rest) => inclusive && rest.starts_with(':'),
        None => false,
    }
}

/// What `posting` moves in `commodity`.
pub(crate) fn quantity_in(posting: &Posting, commodity: &Commodity) -> Result<Dec, DecError> {
    posting
        .amounts
        .iter()
        .filter(|amount| amount.commodity == *commodity)
        .try_fold(Dec::zero(), |total, amount| total.add(amount.quantity))
}

/// Whether `posting` says itself which statement it is on, with
/// `reconciled:DATE`.
#[must_use]
pub fn names_its_statement(posting: &Posting) -> bool {
    matches!(OwnTag::of(posting), OwnTag::Reconciled(_))
}

/// Whether `txn` closes a statement period, rather than recording money.
#[must_use]
pub fn is_checkpoint(txn: &Transaction) -> bool {
    !txn.tags.is_empty()
        && tag_value(&txn.tags, STATEMENT).is_some()
        && tag_value(&txn.tags, RECONCILED).and_then(date_of).is_some()
        && txn
            .postings
            .iter()
            .any(|posting| posting.balance_assertion.is_some())
}

/// A checkpoint to write. [`crate::JournalEditor::add_checkpoints`] finds its
/// place and the balance to assert there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckpointSpec {
    pub account: AccountName,
    pub commodity: Commodity,
    /// The statement's date.
    pub date: String,
    /// The balance the statement shows, in the journal's sign: what is owed on
    /// a card is negative.
    pub statement: Dec,
    pub only_tagged: bool,
    /// The statement covers the account's subaccounts too.
    pub inclusive: bool,
    /// An import worked out the statement's balance from its entries.
    pub computed: bool,
}

/// The entry that records `spec`, asserting `book_balance`: what the books hold
/// where the entry goes. Its style is the one both amounts are written in.
///
/// # Errors
/// [`DecError`] when a figure can't be written to the style's precision.
pub fn checkpoint_entry(
    spec: &CheckpointSpec,
    book_balance: &Amount,
) -> Result<Transaction, DecError> {
    let places = book_balance.style.precision;
    // Never fewer digits than the figure has: it is an exact balance.
    let written = |quantity: Dec| quantity.rounded(places.max(quantity.normalized().places));
    let only_tagged = if spec.only_tagged {
        format!(", {ONLY_TAGGED}:")
    } else {
        String::new()
    };
    let from_import = if spec.computed {
        format!(", {FROM_IMPORT}:")
    } else {
        String::new()
    };
    let comment = format!(
        "{ASSERT}:, {RECONCILED}:{}, {STATEMENT}:{}{only_tagged}{from_import}\n",
        spec.date,
        render_dec(written(spec.statement)?, '.'),
    );
    let asserted = Amount {
        quantity: written(book_balance.quantity)?,
        ..book_balance.clone()
    };
    let nowhere = SourcePos { line: 1, column: 1 };
    Ok(Transaction {
        index: Tindex(0),
        date: spec.date.clone(),
        date2: None,
        status: Status::Cleared,
        code: String::new(),
        description: DESCRIPTION.to_string(),
        tags: crate::parse::parse_tags(&comment),
        comment,
        preceding_comment: String::new(),
        postings: vec![Posting {
            status: Status::Unmarked,
            ptype: PostingType::Regular,
            account: spec.account.clone(),
            account_as_written: None,
            amounts: vec![Amount {
                quantity: Dec::new(0, places),
                ..book_balance.clone()
            }],
            balance_assertion: Some(BalanceAssertion {
                amount: asserted,
                inclusive: spec.inclusive,
                total: false,
                position: nowhere,
            }),
            date: None,
            date2: None,
            comment: String::new(),
            tags: Vec::new(),
            generated: None,
            elided: false,
            lot: None,
            lot_marks: LotMarks::default(),
        }],
        account_prefix: None,
        source_span: (nowhere, nowhere),
        source_file: PathBuf::new(),
    })
}
