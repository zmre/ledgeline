//! The canonical transaction both sides of a comparison are reduced to.

use crate::Dec;
use crate::hledger::json::{self, PostingKind, Status};
use crate::model::{self, CostKind, PostingType};
use crate::parse::parse_tags;

/// One transaction, reduced to what the equivalence rule compares.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CanonTransaction {
    /// `YYYY-MM-DD`.
    pub date: String,
    /// The secondary date, when there is one.
    pub date2: Option<String>,
    /// Its status mark.
    pub status: Status,
    /// The `(code)`, or empty.
    pub code: String,
    /// The description.
    pub description: String,
    /// Its comment, through [`normalize_comment`].
    pub comment: String,
    /// Its own tags ([`own_tags`]), in order.
    pub tags: Vec<(String, String)>,
    /// Its postings, in order.
    pub postings: Vec<CanonPosting>,
}

/// One posting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CanonPosting {
    /// The account.
    pub account: String,
    /// Real, `(virtual)` or `[balanced virtual]`.
    pub kind: PostingKind,
    /// Its own status mark.
    pub status: Status,
    /// Its amounts (a mixed amount; empty for none).
    pub amounts: Vec<CanonAmount>,
    /// Its balance assertion.
    pub assertion: Option<CanonAssertion>,
    /// Its comment, through [`normalize_comment`].
    pub comment: String,
    /// Its own tags ([`own_tags`]), in order.
    pub tags: Vec<(String, String)>,
}

/// One single-commodity amount.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CanonAmount {
    /// The commodity symbol; empty for a bare number.
    pub commodity: String,
    /// The exact quantity.
    pub quantity: Dec,
    /// The display precision: hledger's `asprecision`, else the quantity's
    /// own decimal places. Only the expected (hledger) side's is used.
    pub precision: u32,
    /// Its `@`/`@@` cost.
    pub cost: Option<CanonCost>,
}

/// An amount's cost.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CanonCost {
    /// `@` or `@@`.
    pub kind: CostKind,
    /// The cost commodity.
    pub commodity: String,
    /// The cost quantity.
    pub quantity: Dec,
    /// Its display precision, as [`CanonAmount::precision`].
    pub precision: u32,
}

/// A balance assertion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CanonAssertion {
    /// The asserted amount (never with a cost).
    pub amount: CanonAmount,
    /// `=*`/`==*`: subaccounts included.
    pub inclusive: bool,
    /// `==`/`==*`: other commodities must be zero.
    pub total: bool,
}

/// A comment as compared: each line trimmed, blank lines dropped, joined
/// with `\n`. hledger keeps a trailing newline on a journal comment and none
/// on a CSV one; that is layout, not content.
#[must_use]
pub fn normalize_comment(comment: &str) -> String {
    comment
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

/// The tags in `tags` that are the item's own: not hidden (`_` prefix) and
/// declared by its own `comment`. Applied to both sides of a comparison, so
/// hledger's inherited account and commodity tags and its hidden markers drop
/// out the same way core's generated-posting tags do. Order is `tags`' order.
#[must_use]
pub fn own_tags(tags: &[(String, String)], comment: &str) -> Vec<(String, String)> {
    let declared = parse_tags(comment);
    tags.iter()
        .filter(|(name, _)| !name.starts_with('_'))
        .filter(|pair| declared.contains(pair))
        .cloned()
        .collect()
}

/// hledger's `print -O json`, canonicalised.
///
/// # Errors
/// The JSON is not a `print` report.
pub fn from_hledger_print(json: &str) -> Result<Vec<CanonTransaction>, serde_json::Error> {
    let transactions: Vec<json::Transaction> = serde_json::from_str(json)?;
    Ok(transactions.iter().map(CanonTransaction::from).collect())
}

/// Every transaction of a parsed journal, canonicalised.
#[must_use]
pub fn from_journal(journal: &model::Journal) -> Vec<CanonTransaction> {
    journal
        .transactions
        .iter()
        .map(CanonTransaction::from)
        .collect()
}

impl From<&json::Transaction> for CanonTransaction {
    fn from(txn: &json::Transaction) -> Self {
        Self {
            date: txn.date.clone(),
            date2: txn.date2.clone(),
            status: txn.status,
            code: txn.code.clone(),
            description: txn.description.clone(),
            comment: normalize_comment(&txn.comment),
            tags: own_tags(&txn.tags, &txn.comment),
            postings: txn.postings.iter().map(CanonPosting::from).collect(),
        }
    }
}

impl From<&json::Posting> for CanonPosting {
    fn from(posting: &json::Posting) -> Self {
        Self {
            account: posting.account.clone(),
            kind: posting.kind,
            status: posting.status,
            amounts: posting.amount.iter().map(CanonAmount::from).collect(),
            assertion: posting
                .balance_assertion
                .as_ref()
                .map(|assertion| CanonAssertion {
                    amount: CanonAmount {
                        cost: None,
                        ..CanonAmount::from(&assertion.amount)
                    },
                    inclusive: assertion.inclusive,
                    total: assertion.total,
                }),
            comment: normalize_comment(&posting.comment),
            tags: own_tags(&posting.tags, &posting.comment),
        }
    }
}

impl From<&json::Amount> for CanonAmount {
    fn from(amount: &json::Amount) -> Self {
        Self {
            commodity: amount.commodity.clone(),
            quantity: amount.quantity,
            precision: json_precision(amount),
            cost: amount.cost.as_deref().map(|cost| CanonCost {
                kind: cost.kind,
                commodity: cost.amount.commodity.clone(),
                quantity: cost.amount.quantity,
                precision: json_precision(&cost.amount),
            }),
        }
    }
}

fn json_precision(amount: &json::Amount) -> u32 {
    amount
        .style
        .as_ref()
        .map_or(amount.quantity.places, |style| style.precision)
}

impl From<&model::Transaction> for CanonTransaction {
    fn from(txn: &model::Transaction) -> Self {
        Self {
            date: txn.date.clone(),
            date2: txn.date2.clone(),
            status: status(txn.status),
            code: txn.code.clone(),
            description: txn.description.clone(),
            comment: normalize_comment(&txn.comment),
            tags: own_tags(&txn.tags, &txn.comment),
            postings: txn.postings.iter().map(CanonPosting::from).collect(),
        }
    }
}

impl From<&model::Posting> for CanonPosting {
    fn from(posting: &model::Posting) -> Self {
        Self {
            account: posting.account.0.clone(),
            kind: match posting.ptype {
                PostingType::Regular => PostingKind::Real,
                PostingType::Virtual => PostingKind::Virtual,
                PostingType::BalancedVirtual => PostingKind::BalancedVirtual,
            },
            status: status(posting.status),
            amounts: posting.amounts.iter().map(CanonAmount::from).collect(),
            assertion: posting
                .balance_assertion
                .as_ref()
                .map(|assertion| CanonAssertion {
                    amount: CanonAmount {
                        cost: None,
                        ..CanonAmount::from(&assertion.amount)
                    },
                    inclusive: assertion.inclusive,
                    total: assertion.total,
                }),
            comment: normalize_comment(&posting.comment),
            tags: own_tags(&posting.tags, &posting.comment),
        }
    }
}

impl From<&model::Amount> for CanonAmount {
    fn from(amount: &model::Amount) -> Self {
        Self {
            commodity: amount.commodity.0.clone(),
            quantity: amount.quantity,
            precision: amount.style.precision,
            cost: amount.cost.as_deref().map(|cost| CanonCost {
                kind: cost.kind,
                commodity: cost.amount.commodity.0.clone(),
                quantity: signed_cost(amount, cost),
                precision: cost.amount.style.precision,
            }),
        }
    }
}

/// A cost's quantity as hledger's JSON carries it: a `@@` total takes the
/// sign of the amount it annotates (`-100 USD @@ 90 EUR` is `TotalCost
/// -90 EUR`), where the model keeps its magnitude; a unit cost is as it is.
fn signed_cost(amount: &model::Amount, cost: &model::Cost) -> crate::decimal::Dec {
    let quantity = cost.amount.quantity;
    if cost.kind == CostKind::Total
        && (amount.quantity.mantissa < 0) != (quantity.mantissa < 0)
        && quantity.mantissa != 0
    {
        quantity.neg().unwrap_or(quantity)
    } else {
        quantity
    }
}

fn status(status: model::Status) -> Status {
    match status {
        model::Status::Unmarked => Status::Unmarked,
        model::Status::Pending => Status::Pending,
        model::Status::Cleared => Status::Cleared,
    }
}
