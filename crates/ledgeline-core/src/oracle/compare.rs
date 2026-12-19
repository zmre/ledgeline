//! The comparator: hledger's canonical transactions against an engine's.

use std::fmt;

use super::canon::{CanonAmount, CanonAssertion, CanonPosting, CanonTransaction};
use crate::Dec;
use crate::model::CostKind;

/// What differs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Field {
    /// The number of transactions.
    TransactionCount,
    /// A transaction hledger has and the engine does not.
    MissingTransaction,
    /// A transaction the engine has and hledger does not.
    ExtraTransaction,
    /// The same transactions in a different order (order only).
    TransactionOrder,
    /// The primary date.
    Date,
    /// The secondary date.
    Date2,
    /// A transaction's status mark.
    Status,
    /// The `(code)`.
    Code,
    /// The description.
    Description,
    /// A transaction's comment.
    Comment,
    /// A transaction's own tags.
    Tags,
    /// The number of postings in a transaction.
    PostingCount,
    /// The same postings in a different order (order only).
    PostingOrder,
    /// A posting's account.
    Account,
    /// Real, virtual or balanced virtual.
    PostingKind,
    /// A posting's status mark.
    PostingStatus,
    /// The set of commodities (and costs) in a posting's amount.
    Commodities,
    /// Opposite non-zero signs (`0.01` against `-0.01`): always a failure,
    /// whatever the size.
    Sign,
    /// Zero on one side and non-zero on the other: always a failure, even
    /// within half a display unit, so every such difference gets a look.
    ZeroVsNonZero,
    /// A quantity beyond the tolerance.
    Quantity,
    /// A cost: its kind, commodity, sign or quantity.
    Cost,
    /// A balance assertion: its presence, flags or amount.
    Assertion,
    /// A posting's comment.
    PostingComment,
    /// A posting's own tags.
    PostingTags,
}

impl Field {
    /// Whether this difference is about order alone: everything matches once
    /// the postings (or transactions) are paired up regardless of position.
    #[must_use]
    pub const fn is_order_only(self) -> bool {
        matches!(self, Self::TransactionOrder | Self::PostingOrder)
    }

    /// A lower-case name for messages.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::TransactionCount => "transaction count",
            Self::MissingTransaction => "missing transaction",
            Self::ExtraTransaction => "extra transaction",
            Self::TransactionOrder => "transaction order (order only)",
            Self::Date => "date",
            Self::Date2 => "date2",
            Self::Status => "status",
            Self::Code => "code",
            Self::Description => "description",
            Self::Comment => "comment",
            Self::Tags => "tags",
            Self::PostingCount => "posting count",
            Self::PostingOrder => "posting order (order only)",
            Self::Account => "account",
            Self::PostingKind => "posting kind",
            Self::PostingStatus => "posting status",
            Self::Commodities => "commodities",
            Self::Sign => "sign",
            Self::ZeroVsNonZero => "zero vs non-zero",
            Self::Quantity => "quantity",
            Self::Cost => "cost",
            Self::Assertion => "balance assertion",
            Self::PostingComment => "posting comment",
            Self::PostingTags => "posting tags",
        }
    }
}

/// Which transaction a difference is in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TxnRef {
    /// 1-based position on the hledger side (the engine's, for an extra one).
    pub index: usize,
    /// Its date.
    pub date: String,
    /// Its description.
    pub description: String,
}

/// Which posting a difference is in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PostingRef {
    /// 1-based position in the transaction.
    pub index: usize,
    /// hledger's account for it.
    pub account: String,
}

/// One difference, with both values written out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Difference {
    /// The transaction, when the difference is inside one.
    pub transaction: Option<TxnRef>,
    /// The posting, when the difference is inside one.
    pub posting: Option<PostingRef>,
    /// What differs.
    pub field: Field,
    /// hledger's value.
    pub expected: String,
    /// The engine's value.
    pub actual: String,
}

impl fmt::Display for Difference {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(txn) = &self.transaction {
            write!(f, "txn #{} {} {:?}", txn.index, txn.date, txn.description)?;
            if let Some(posting) = &self.posting {
                write!(f, ", posting {} ({})", posting.index, posting.account)?;
            }
            f.write_str(": ")?;
        }
        write!(
            f,
            "{}: hledger {} | ours {}",
            self.field.name(),
            self.expected,
            self.actual
        )
    }
}

/// How far apart two quantities may be and still agree.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tolerance {
    /// Equal at full precision. For checking hledger against its own
    /// committed answers, where any change at all is news.
    Exact,
    /// At most half a unit of the commodity's display precision. For an
    /// engine against hledger's answers.
    #[default]
    HalfDisplayUnit,
}

/// How two quantities compare under the equivalence rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuantityVerdict {
    /// Equal at full precision.
    Equal,
    /// Different, but within the tolerance (passes).
    Rounded,
    /// Opposite non-zero signs: always fails.
    SignFlip,
    /// Zero on one side, non-zero on the other: always fails, whatever the
    /// tolerance.
    ZeroVsNonZero,
    /// Further apart than the tolerance: fails.
    TooFar,
}

impl QuantityVerdict {
    /// Whether the rule accepts it.
    #[must_use]
    pub const fn passes(self) -> bool {
        matches!(self, Self::Equal | Self::Rounded)
    }
}

/// Half a unit at `precision` decimal places: `0.005` at 2.
#[must_use]
pub fn half_unit(precision: u32) -> Dec {
    Dec::new(5, precision.saturating_add(1))
}

/// Compare `actual` with hledger's `expected`, shown at `precision` decimal
/// places. Zero against non-zero and opposite signs are checked first, so
/// `0` against `0.001` or `0.01` against `-0.01` fails even where half a
/// unit is wider.
#[must_use]
pub fn check_quantity(
    expected: Dec,
    actual: Dec,
    precision: u32,
    tolerance: Tolerance,
) -> QuantityVerdict {
    let (e, a) = (expected.mantissa.signum(), actual.mantissa.signum());
    if (e == 0) != (a == 0) {
        return QuantityVerdict::ZeroVsNonZero;
    }
    if e != a {
        return QuantityVerdict::SignFlip;
    }
    if expected == actual {
        return QuantityVerdict::Equal;
    }
    let within = match tolerance {
        Tolerance::Exact => false,
        // Overflow (absurd scales) is not a pass.
        Tolerance::HalfDisplayUnit => expected
            .sub(actual)
            .and_then(Dec::abs)
            .is_ok_and(|gap| gap <= half_unit(precision)),
    };
    if within {
        QuantityVerdict::Rounded
    } else {
        QuantityVerdict::TooFar
    }
}

/// A `Dec` as plain decimal text: `-6.450`.
#[must_use]
pub fn plain(value: Dec) -> String {
    let digits = value.mantissa.unsigned_abs().to_string();
    let places = value.places as usize;
    let sign = if value.mantissa < 0 { "-" } else { "" };
    if places == 0 {
        return format!("{sign}{digits}");
    }
    let padded = format!("{digits:0>width$}", width = places + 1);
    let (whole, fraction) = padded.split_at(padded.len() - places);
    format!("{sign}{whole}.{fraction}")
}

fn show_amount(commodity: &str, quantity: Dec) -> String {
    if commodity.is_empty() {
        plain(quantity)
    } else {
        format!("{} {commodity}", plain(quantity))
    }
}

fn show_full(amount: &CanonAmount) -> String {
    let base = show_amount(&amount.commodity, amount.quantity);
    match &amount.cost {
        Some(cost) => format!(
            "{base} {} {}",
            cost_mark(cost.kind),
            show_amount(&cost.commodity, cost.quantity)
        ),
        None => base,
    }
}

const fn cost_mark(kind: CostKind) -> &'static str {
    match kind {
        CostKind::Unit => "@",
        CostKind::Total => "@@",
    }
}

fn show_amounts(amounts: &[CanonAmount]) -> String {
    if amounts.is_empty() {
        return "(no amount)".to_string();
    }
    amounts.iter().map(show_full).collect::<Vec<_>>().join(", ")
}

fn show_tags(tags: &[(String, String)]) -> String {
    if tags.is_empty() {
        return "(none)".to_string();
    }
    tags.iter()
        .map(|(name, value)| format!("{name}:{value}"))
        .collect::<Vec<_>>()
        .join(", ")
}

fn quoted(text: &str) -> String {
    format!("{text:?}")
}

/// Every difference between hledger's transactions (`expected`) and an
/// engine's (`actual`), with quantities allowed half a display unit apart.
/// Empty means equivalent.
#[must_use]
pub fn compare(expected: &[CanonTransaction], actual: &[CanonTransaction]) -> Vec<Difference> {
    compare_with(expected, actual, Tolerance::HalfDisplayUnit)
}

/// [`compare`] under a chosen [`Tolerance`].
///
/// Equal counts are compared position by position. Unequal counts report the
/// count, then pair the transactions by date and description (longest common
/// subsequence) to name the missing and extra ones, and compare the pairs.
#[must_use]
pub fn compare_with(
    expected: &[CanonTransaction],
    actual: &[CanonTransaction],
    tolerance: Tolerance,
) -> Vec<Difference> {
    if expected.len() == actual.len() {
        let diffs: Vec<Difference> = expected
            .iter()
            .zip(actual)
            .enumerate()
            .flat_map(|(i, (e, a))| compare_transaction(i + 1, e, a, tolerance))
            .collect();
        if diffs.is_empty() {
            return diffs;
        }
        return match permutation(expected, actual, |e, a| {
            compare_transaction(0, e, a, tolerance).is_empty()
        }) {
            Some(order) => vec![Difference {
                transaction: None,
                posting: None,
                field: Field::TransactionOrder,
                expected: format!("{} transactions in this order", expected.len()),
                actual: format!(
                    "the same ones, as hledger's {}",
                    order
                        .iter()
                        .map(|i| format!("#{i}"))
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            }],
            None => diffs,
        };
    }
    let mut diffs = vec![Difference {
        transaction: None,
        posting: None,
        field: Field::TransactionCount,
        expected: expected.len().to_string(),
        actual: actual.len().to_string(),
    }];
    let pairs = align(expected, actual);
    let mut matched_e = vec![false; expected.len()];
    let mut matched_a = vec![false; actual.len()];
    for &(i, j) in &pairs {
        matched_e[i] = true;
        matched_a[j] = true;
        diffs.extend(compare_transaction(
            i + 1,
            &expected[i],
            &actual[j],
            tolerance,
        ));
    }
    let summary = |txn: &CanonTransaction| show_transaction(txn);
    diffs.extend(
        expected
            .iter()
            .enumerate()
            .filter(|(i, _)| !matched_e[*i])
            .map(|(i, txn)| Difference {
                transaction: Some(txn_ref(i + 1, txn)),
                posting: None,
                field: Field::MissingTransaction,
                expected: summary(txn),
                actual: "(absent)".to_string(),
            }),
    );
    diffs.extend(
        actual
            .iter()
            .enumerate()
            .filter(|(j, _)| !matched_a[*j])
            .map(|(j, txn)| Difference {
                transaction: Some(txn_ref(j + 1, txn)),
                posting: None,
                field: Field::ExtraTransaction,
                expected: "(absent)".to_string(),
                actual: summary(txn),
            }),
    );
    diffs
}

fn show_transaction(txn: &CanonTransaction) -> String {
    let postings = txn
        .postings
        .iter()
        .map(|p| format!("{} {}", p.account, show_amounts(&p.amounts)))
        .collect::<Vec<_>>()
        .join("; ");
    format!("{} {:?} [{postings}]", txn.date, txn.description)
}

fn txn_ref(index: usize, txn: &CanonTransaction) -> TxnRef {
    TxnRef {
        index,
        date: txn.date.clone(),
        description: txn.description.clone(),
    }
}

/// The longest common subsequence of the two lists by (date, description):
/// index pairs, in order.
fn align(expected: &[CanonTransaction], actual: &[CanonTransaction]) -> Vec<(usize, usize)> {
    let same = |e: &CanonTransaction, a: &CanonTransaction| {
        e.date == a.date && e.description == a.description
    };
    let (n, m) = (expected.len(), actual.len());
    let mut table = vec![vec![0usize; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            table[i][j] = if same(&expected[i], &actual[j]) {
                table[i + 1][j + 1] + 1
            } else {
                table[i + 1][j].max(table[i][j + 1])
            };
        }
    }
    let (mut i, mut j) = (0, 0);
    let mut pairs = Vec::new();
    while i < n && j < m {
        if same(&expected[i], &actual[j]) {
            pairs.push((i, j));
            i += 1;
            j += 1;
        } else if table[i + 1][j] >= table[i][j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    pairs
}

/// When every item of `actual` matches a distinct item of `expected`, the
/// 1-based `expected` position of each `actual` item, in `actual` order.
/// Greedy: items that match cleanly are interchangeable.
fn permutation<T>(
    expected: &[T],
    actual: &[T],
    matches: impl Fn(&T, &T) -> bool,
) -> Option<Vec<usize>> {
    let mut used = vec![false; expected.len()];
    actual
        .iter()
        .map(|a| {
            let found = (0..expected.len()).find(|&i| !used[i] && matches(&expected[i], a))?;
            used[found] = true;
            Some(found + 1)
        })
        .collect()
}

fn compare_transaction(
    index: usize,
    expected: &CanonTransaction,
    actual: &CanonTransaction,
    tolerance: Tolerance,
) -> Vec<Difference> {
    let at = txn_ref(index, expected);
    let mut diffs = Vec::new();
    let mut field = |field: Field, e: String, a: String| {
        if e != a {
            diffs.push(Difference {
                transaction: Some(at.clone()),
                posting: None,
                field,
                expected: e,
                actual: a,
            });
        }
    };
    field(Field::Date, expected.date.clone(), actual.date.clone());
    field(
        Field::Date2,
        format!("{:?}", expected.date2),
        format!("{:?}", actual.date2),
    );
    field(
        Field::Status,
        format!("{:?}", expected.status),
        format!("{:?}", actual.status),
    );
    field(Field::Code, quoted(&expected.code), quoted(&actual.code));
    field(
        Field::Description,
        quoted(&expected.description),
        quoted(&actual.description),
    );
    field(
        Field::Comment,
        quoted(&expected.comment),
        quoted(&actual.comment),
    );
    field(
        Field::Tags,
        show_tags(&expected.tags),
        show_tags(&actual.tags),
    );
    diffs.extend(compare_postings(
        &at,
        &expected.postings,
        &actual.postings,
        tolerance,
    ));
    diffs
}

fn compare_postings(
    at: &TxnRef,
    expected: &[CanonPosting],
    actual: &[CanonPosting],
    tolerance: Tolerance,
) -> Vec<Difference> {
    let accounts = |postings: &[CanonPosting]| {
        postings
            .iter()
            .map(|p| p.account.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    };
    if expected.len() != actual.len() {
        return vec![Difference {
            transaction: Some(at.clone()),
            posting: None,
            field: Field::PostingCount,
            expected: format!("{} [{}]", expected.len(), accounts(expected)),
            actual: format!("{} [{}]", actual.len(), accounts(actual)),
        }];
    }
    let diffs: Vec<Difference> = expected
        .iter()
        .zip(actual)
        .enumerate()
        .flat_map(|(i, (e, a))| compare_posting(at, i + 1, e, a, tolerance))
        .collect();
    if diffs.is_empty() {
        return diffs;
    }
    match permutation(expected, actual, |e, a| {
        compare_posting(at, 0, e, a, tolerance).is_empty()
    }) {
        Some(_) => vec![Difference {
            transaction: Some(at.clone()),
            posting: None,
            field: Field::PostingOrder,
            expected: format!("[{}]", accounts(expected)),
            actual: format!("[{}]", accounts(actual)),
        }],
        None => diffs,
    }
}

fn compare_posting(
    at: &TxnRef,
    index: usize,
    expected: &CanonPosting,
    actual: &CanonPosting,
    tolerance: Tolerance,
) -> Vec<Difference> {
    let here = PostingRef {
        index,
        account: expected.account.clone(),
    };
    let mut diffs = Vec::new();
    let mut push = |field: Field, e: String, a: String| {
        diffs.push(Difference {
            transaction: Some(at.clone()),
            posting: Some(here.clone()),
            field,
            expected: e,
            actual: a,
        });
    };
    let mut field = |field: Field, e: String, a: String| {
        if e != a {
            push(field, e, a);
        }
    };
    field(
        Field::Account,
        expected.account.clone(),
        actual.account.clone(),
    );
    field(
        Field::PostingKind,
        format!("{:?}", expected.kind),
        format!("{:?}", actual.kind),
    );
    field(
        Field::PostingStatus,
        format!("{:?}", expected.status),
        format!("{:?}", actual.status),
    );
    field(
        Field::PostingComment,
        quoted(&expected.comment),
        quoted(&actual.comment),
    );
    field(
        Field::PostingTags,
        show_tags(&expected.tags),
        show_tags(&actual.tags),
    );
    for (f, e, a) in compare_amounts(&expected.amounts, &actual.amounts, tolerance) {
        push(f, e, a);
    }
    for (f, e, a) in compare_assertion(
        expected.assertion.as_ref(),
        actual.assertion.as_ref(),
        tolerance,
    ) {
        push(f, e, a);
    }
    diffs
}

/// The key two amounts in a posting are paired by: their commodity and their
/// cost's kind and commodity. hledger's order inside a mixed amount is not
/// compared.
fn amount_key(amount: &CanonAmount) -> (String, Option<(bool, String)>) {
    (
        amount.commodity.clone(),
        amount
            .cost
            .as_ref()
            .map(|cost| (cost.kind == CostKind::Total, cost.commodity.clone())),
    )
}

type Finding = (Field, String, String);

fn compare_amounts(
    expected: &[CanonAmount],
    actual: &[CanonAmount],
    tolerance: Tolerance,
) -> Vec<Finding> {
    let mut keys_e: Vec<_> = expected.iter().map(amount_key).collect();
    let mut keys_a: Vec<_> = actual.iter().map(amount_key).collect();
    keys_e.sort();
    keys_a.sort();
    if keys_e != keys_a {
        return vec![(
            Field::Commodities,
            show_amounts(expected),
            show_amounts(actual),
        )];
    }
    expected
        .iter()
        .filter_map(|e| {
            let key = amount_key(e);
            actual.iter().find(|a| amount_key(a) == key).map(|a| (e, a))
        })
        .flat_map(|(e, a)| compare_amount(e, a, tolerance))
        .collect()
}

/// One paired amount: its quantity, then its cost's.
fn compare_amount(
    expected: &CanonAmount,
    actual: &CanonAmount,
    tolerance: Tolerance,
) -> Vec<Finding> {
    let mut findings = Vec::new();
    let verdict = check_quantity(
        expected.quantity,
        actual.quantity,
        expected.precision,
        tolerance,
    );
    if let Some(field) = failing_field(verdict) {
        findings.push((
            field,
            show_full(expected),
            explain(show_full(actual), verdict, expected.precision, tolerance),
        ));
    }
    if let (Some(e), Some(a)) = (&expected.cost, &actual.cost) {
        let verdict = check_quantity(e.quantity, a.quantity, e.precision, tolerance);
        if failing_field(verdict).is_some() {
            findings.push((
                Field::Cost,
                show_full(expected),
                explain(show_full(actual), verdict, e.precision, tolerance),
            ));
        }
    }
    findings
}

/// The field a failing quantity is reported under, or `None` for a pass.
const fn failing_field(verdict: QuantityVerdict) -> Option<Field> {
    match verdict {
        QuantityVerdict::Equal | QuantityVerdict::Rounded => None,
        QuantityVerdict::SignFlip => Some(Field::Sign),
        QuantityVerdict::ZeroVsNonZero => Some(Field::ZeroVsNonZero),
        QuantityVerdict::TooFar => Some(Field::Quantity),
    }
}

/// The engine's value, with why it failed when the field alone doesn't say
/// (a cost or an assertion is reported under its own field).
fn explain(
    shown: String,
    verdict: QuantityVerdict,
    precision: u32,
    tolerance: Tolerance,
) -> String {
    let why = verdict_note(verdict, precision, tolerance);
    if why.is_empty() {
        shown
    } else {
        format!("{shown} ({why})")
    }
}

/// A short note on a failing verdict: `beyond ±0.005`, `exact`, `sign`,
/// `zero vs non-zero`; empty for a pass.
#[must_use]
pub fn verdict_note(verdict: QuantityVerdict, precision: u32, tolerance: Tolerance) -> String {
    match (verdict, tolerance) {
        (QuantityVerdict::Equal | QuantityVerdict::Rounded, _) => String::new(),
        (QuantityVerdict::SignFlip, _) => "sign".to_string(),
        (QuantityVerdict::ZeroVsNonZero, _) => "zero vs non-zero".to_string(),
        (QuantityVerdict::TooFar, Tolerance::Exact) => "exact".to_string(),
        (QuantityVerdict::TooFar, Tolerance::HalfDisplayUnit) => {
            format!("beyond ±{}", plain(half_unit(precision)))
        }
    }
}

fn compare_assertion(
    expected: Option<&CanonAssertion>,
    actual: Option<&CanonAssertion>,
    tolerance: Tolerance,
) -> Vec<Finding> {
    let show = |assertion: Option<&CanonAssertion>| match assertion {
        None => "(none)".to_string(),
        Some(a) => format!(
            "{}{} {}",
            if a.total { "==" } else { "=" },
            if a.inclusive { "*" } else { "" },
            show_full(&a.amount)
        ),
    };
    match (expected, actual) {
        (None, None) => Vec::new(),
        (Some(e), Some(a))
            if e.total == a.total
                && e.inclusive == a.inclusive
                && e.amount.commodity == a.amount.commodity =>
        {
            let verdict = check_quantity(
                e.amount.quantity,
                a.amount.quantity,
                e.amount.precision,
                tolerance,
            );
            if verdict.passes() {
                Vec::new()
            } else {
                vec![(
                    Field::Assertion,
                    show(expected),
                    explain(show(actual), verdict, e.amount.precision, tolerance),
                )]
            }
        }
        _ => vec![(Field::Assertion, show(expected), show(actual))],
    }
}
