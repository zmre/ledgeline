//! Every problem the Problems badge counts and the drawer lists:
//! the engine diagnostics (unbalanced, failed assertions, the parser's
//! findings, account tags, the three stock rules —
//! [`wire::journal_to_all_diagnostics`]), the hledger 2 `assert` rules
//! ([`assert_findings`]), then the LOCAL rules: five that used to run in the
//! browser over the whole downloaded journal (`web/src/lib/checks/rules.ts`),
//! then transfer matching's three, a closed account's and a reconciled
//! period's:
//!
//! | rule                  | severity | anchor      |
//! |-----------------------|----------|-------------|
//! | `pending`             | warning  | transaction |
//! | `uncategorized`       | warning  | transaction |
//! | `negative-cash`       | warning  | account     |
//! | `missing-description` | info     | transaction |
//! | `future-date`         | info     | transaction |
//! | `in-transit`          | info     | transaction |
//! | `broken-match`        | warning  | transaction |
//! | `unusual-clearing`    | info     | transaction |
//! | `posted-after-closed` | warning  | transaction |
//! | `reconciled-changed`  | warning  | transaction |
//!
//! The six recognition rules are [`recognition_findings`], a separate
//! pass because they read the recognition file and `closed-through` as well
//! as the journal; the caller chains them after these.
//!
//! Two of them read the calendar (`negative-cash` takes balances as of today,
//! `future-date` compares against it), and so does an `assert` rule with a
//! relative period. "Today" is the CLIENT's local date, passed in, so the
//! server's time zone never changes an answer.
//!
//! Order is the TypeScript's: engine findings first (they are authoritative,
//! and the drawer groups by first appearance), then the `assert` rules, then
//! the local rules in the table's order.
//!
//! What the user chose to hide (a `problems:` tag, the
//! `ignore-problems-through` cutoff) is a layer on top, [`super::suppress`]:
//! [`Diagnostics::filtered`] moves it aside, and [`engine_checks_with`] keeps
//! hidden transactions out of the two grouped rules.

use super::Classes;
use super::cash::{BalanceKind, cash_balances};
use super::suppress::{HiddenWhy, Suppression};
use super::wire::{js_trim, plain_decimal};
use crate::assertions::{AssertionFailure, check_balance_assertions};
use crate::edit::render_amount;
use crate::matching::{
    self, BrokenReason, DEFAULT_IN_TRANSIT_DAYS, DEFAULT_WINDOW_DAYS, MATCH_TAG,
};
use crate::model::{Journal, Status, Transaction};
use crate::projections::is_generated;
use crate::reconcile::{Checkpoints, periods};
use crate::reports::AccountType;
use crate::wire::{self, WireDiagnostic};
use serde::Serialize;
use std::collections::{HashMap, HashSet};

/// How bad a finding is. Ordered, so the worst is the maximum.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    /// Worth knowing.
    Info,
    /// Probably a mistake.
    Warning,
    /// The journal is wrong.
    Error,
}

impl Severity {
    fn from_wire(text: &str) -> Option<Self> {
        match text {
            "info" => Some(Self::Info),
            "warning" => Some(Self::Warning),
            "error" => Some(Self::Error),
            _ => None,
        }
    }
}

/// One finding, anchored to a transaction (by its position in
/// `journal.transactions`), an account, or neither — never both. One with
/// neither is about a file line (syntax hledger 2 refuses, an included CSV,
/// an `assert` directive, a currency tag), and its location starts its
/// message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    /// 0-based position in `journal.transactions`.
    pub position: Option<usize>,
    /// The account, for an account-anchored finding.
    pub account: Option<String>,
    /// The rule id.
    pub rule: &'static str,
    /// Severity.
    pub severity: Severity,
    /// Human-readable message.
    pub message: String,
}

impl Finding {
    fn txn(position: usize, rule: &'static str, severity: Severity, message: String) -> Self {
        Self {
            position: Some(position),
            account: None,
            rule,
            severity,
            message,
        }
    }
}

/// The engine diagnostics as findings, cleaned as the SPA's decoder cleans
/// them (`clean`): a junk entry is dropped, one about a file line is kept
/// with no anchor, and exact duplicates collapse to one.
///
/// The holdings pass behind the stock findings is the slowest of the three
/// (about 210 ms at 200k transactions) and shares nothing with the balance and
/// assertion checks, so it runs on a scoped thread of its own while they run
/// here; the result is in [`wire::journal_to_all_diagnostics`]'s order, less
/// its `assert` rules: those read the calendar, so they are
/// [`assert_findings`], for the client's `today`.
#[must_use]
pub fn engine_findings(journal: &Journal) -> Vec<Finding> {
    engine_checks(journal).findings
}

/// The engine pass's two outputs: the findings, and the raw balance-assertion
/// failures they were made from (for the running-balance marks, which need
/// the figures and must agree with the problem list).
#[derive(Debug, Default)]
pub struct EngineChecks {
    /// [`engine_findings`].
    pub findings: Vec<Finding>,
    /// [`check_balance_assertions`]' failures, in evaluation order; empty if
    /// the check overflowed (as the findings then have none either).
    pub assertion_failures: Vec<AssertionFailure>,
}

/// [`engine_findings`], keeping the assertion failures from the same run.
#[must_use]
pub fn engine_checks(journal: &Journal) -> EngineChecks {
    engine_checks_with(journal, &Suppression::none())
}

/// [`engine_checks`], with the grouped startup-metrics rules leaving out the
/// transactions (and recurring accounts) `suppression` hides before they
/// group them ([`wire::journal_to_saas_diagnostics_with`]). Everything else is
/// exactly [`engine_checks`]: hiding the rest is [`Diagnostics::filtered`]'s.
#[must_use]
pub fn engine_checks_with(journal: &Journal, suppression: &Suppression) -> EngineChecks {
    let failures = check_balance_assertions(journal).unwrap_or_default();
    let all = std::thread::scope(|scope| {
        let stock = scope.spawn(|| wire::journal_to_stock_diagnostics(journal));
        let mut all = wire::diagnostics_with_assertions(journal, &failures);
        all.extend(wire::journal_to_parse_diagnostics(journal));
        all.extend(wire::journal_to_auto_diagnostics(journal));
        all.extend(wire::journal_to_tag_diagnostics(journal));
        all.extend(wire::journal_to_saas_diagnostics_with(journal, suppression));
        // A join fails only on a panic in the pass, which would have failed
        // the request anyway; resume it here so it surfaces as one.
        all.extend(
            stock
                .join()
                .unwrap_or_else(|payload| std::panic::resume_unwind(payload)),
        );
        all
    });
    EngineChecks {
        findings: clean(all, journal.transactions.len()),
        assertion_failures: failures,
    }
}

/// The hledger 2 `assert` rules that failed or that Ledgeline can't check
/// ([`wire::journal_to_assert_diagnostics`]), cleaned as [`engine_findings`]
/// cleans the rest. Each is about its `assert` line, so none has an anchor.
///
/// A pass of its own because a rule's relative period (`this month`,
/// `today`) reads the calendar: these go with the local rules, computed for
/// the client's `today`, rather than in the engine half kept for as long as
/// the journal is unchanged.
#[must_use]
pub fn assert_findings(journal: &Journal, today: &str) -> Vec<Finding> {
    clean(
        wire::journal_to_assert_diagnostics(journal, today),
        journal.transactions.len(),
    )
}

/// Wire diagnostics → findings, exactly as the SPA's decoder takes them
/// (`decodeProblem` and `decodeDiagnostics` in
/// `web/src/lib/api/journalViewDecode.ts`):
///
/// - an entry with an unknown severity, a blank message, a position out of
///   range (of `count` transactions) or a blank account is dropped — a junk
///   anchor is refused, never demoted to a weaker one;
/// - one with no anchor at all is KEPT: it is about a file line, which its
///   message names;
/// - exact duplicates (same anchor, rule and message) collapse to one. The
///   anchor is `(position, account)`, at most one of them set, so a
///   transaction, an account and a file line never share a key.
fn clean(all: Vec<WireDiagnostic>, count: usize) -> Vec<Finding> {
    type Key = (Option<usize>, Option<String>, &'static str, String);
    let mut seen: HashSet<Key> = HashSet::new();
    all.into_iter()
        .filter_map(|diagnostic| {
            let severity = Severity::from_wire(diagnostic.severity)?;
            if js_trim(&diagnostic.message).is_empty() {
                return None;
            }
            let (position, account) = match (diagnostic.txn_index, diagnostic.account) {
                (Some(position), _) if position < count => (Some(position), None),
                (Some(_), _) => return None,
                (None, Some(account)) if js_trim(&account).is_empty() => return None,
                (None, account) => (None, account),
            };
            seen.insert((
                position,
                account.clone(),
                diagnostic.rule,
                diagnostic.message.clone(),
            ))
            .then_some(Finding {
                position,
                account,
                rule: diagnostic.rule,
                severity,
                message: diagnostic.message,
            })
        })
        .collect()
}

/// `*:unknown`, `*:uncategorized` (any depth, including bare), or a bare
/// top-level account whose TYPE is expense or revenue — decided by type, so a
/// chart of accounts rooted at `cogs:` or `gastos:` is caught too.
///
/// `pub(crate)` for [`crate::review`], whose "unknown" must be this exact
/// predicate so the review queue and the Problems drawer count the same rows.
pub(crate) fn is_uncategorized(account: &str, classes: &Classes) -> bool {
    let lowered = account.to_lowercase();
    let mut segments = lowered.split(':');
    let depth = segments.clone().count();
    if segments
        .next_back()
        .is_some_and(|last| last == "unknown" || last == "uncategorized")
    {
        return true;
    }
    depth == 1
        && (classes.is_type(account, AccountType::Expense)
            || classes.is_type(account, AccountType::Revenue))
}

/// The transaction-anchored local rules for one transaction, in rule order.
fn pending(position: usize, txn: &Transaction) -> Option<Finding> {
    (txn.status == Status::Pending).then(|| {
        Finding::txn(
            position,
            "pending",
            Severity::Warning,
            "transaction is marked pending (!)".to_string(),
        )
    })
}

fn uncategorized<'a>(
    position: usize,
    txn: &'a Transaction,
    verdicts: &mut HashMap<&'a str, bool>,
    classes: &Classes,
) -> Vec<Finding> {
    let mut seen: HashSet<&str> = HashSet::new();
    txn.postings
        .iter()
        .map(|posting| posting.account.0.as_str())
        .filter(|account| {
            // Memoized per account: a few hundred names behind every posting.
            *verdicts
                .entry(account)
                .or_insert_with(|| is_uncategorized(account, classes))
                && seen.insert(account)
        })
        .map(|account| {
            Finding::txn(
                position,
                "uncategorized",
                Severity::Warning,
                format!("posting to uncategorized account \"{account}\""),
            )
        })
        .collect()
}

/// A cash account whose balance is negative today, per commodity. Anchored to
/// the ACCOUNT (the running total is at fault, not one entry). Scope matches
/// the Balances view exactly — the same [`cash_balances`] pass — so a red row
/// there always has a finding here. Liabilities are never checked: a negative
/// balance is what owing money looks like.
fn negative_cash(journal: &Journal, classes: &Classes, today: &str) -> Vec<Finding> {
    cash_balances(journal, classes, today)
        .balances
        .into_iter()
        .filter(|balance| balance.kind == BalanceKind::Cash)
        .flat_map(|balance| {
            let as_of = balance.as_of;
            let account = balance.account;
            balance
                .amounts
                .into_iter()
                .filter(|(_, qty)| qty.mantissa < 0)
                .map(move |(commodity, qty)| Finding {
                    position: None,
                    account: Some(account.clone()),
                    rule: "negative-cash",
                    severity: Severity::Warning,
                    message: format!(
                        "cash balance is negative: {commodity} {} as of {as_of}",
                        plain_decimal(qty)
                    ),
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

fn missing_description(position: usize, txn: &Transaction) -> Option<Finding> {
    js_trim(&txn.description).is_empty().then(|| {
        Finding::txn(
            position,
            "missing-description",
            Severity::Info,
            "transaction has no description".to_string(),
        )
    })
}

fn future_date(position: usize, txn: &Transaction, today: &str) -> Option<Finding> {
    (txn.date.as_str() > today).then(|| {
        Finding::txn(
            position,
            "future-date",
            Severity::Info,
            format!("transaction is dated in the future ({})", txn.date),
        )
    })
}

/// "In transit": a clearing posting older than the flag age with
/// no proposed partner. Uses the default window and flag age: those are
/// per-browser settings, and this list is computed per journal and `today`,
/// not per client; the Find Matches overlay applies the client's own.
fn in_transit(journal: &Journal, today: &str) -> Vec<Finding> {
    matching::in_transit(journal, DEFAULT_WINDOW_DAYS, DEFAULT_IN_TRANSIT_DAYS, today)
        .into_iter()
        .map(|candidate| {
            Finding::txn(
                candidate.at.position,
                "in-transit",
                Severity::Info,
                format!(
                    "{} on {} has been in transit since {} with no matching transfer; \
                     Find match can link it by hand",
                    render_amount(candidate.amount),
                    candidate.account,
                    candidate.date
                ),
            )
        })
        .collect()
}

/// "Broken match": a `match` id that is not a valid link (N ≥ 2
/// clearing postings on one account, in N transactions, summing to zero). One finding per transaction carrying it.
fn broken_match(journal: &Journal) -> Vec<Finding> {
    matching::links(journal)
        .broken()
        .iter()
        .flat_map(|link| {
            let why = match link.reason {
                BrokenReason::Count(1) => "is on only one posting".to_string(),
                BrokenReason::Count(n) => format!("is on {n} postings"),
                BrokenReason::NotClearing => "is on a posting outside a clearing account".into(),
                BrokenReason::DifferentAccounts => {
                    "links postings on different clearing accounts".into()
                }
                BrokenReason::SameTransaction => "is on two postings of one transaction".into(),
                BrokenReason::DoNotCancel => "links amounts that do not sum to zero".into(),
            };
            let message = format!("{MATCH_TAG}:{} {why}", link.id);
            let positions: HashSet<usize> = link.postings.iter().map(|at| at.position).collect();
            let mut positions: Vec<usize> = positions.into_iter().collect();
            positions.sort_unstable();
            positions.into_iter().map(move |position| {
                Finding::txn(position, "broken-match", Severity::Warning, message.clone())
            })
        })
        .collect()
}

/// "Unusual clearing posting": a cost or balance assertion on a
/// clearing posting means it can never be matched.
fn unusual_clearing(journal: &Journal) -> Vec<Finding> {
    matching::unusual_clearing_postings(journal)
        .into_iter()
        .map(|at| {
            let account = &journal.transactions[at.position].postings[at.posting]
                .account
                .0;
            Finding::txn(
                at.position,
                "unusual-clearing",
                Severity::Info,
                format!(
                    "posting to clearing account \"{account}\" has a cost or balance \
                     assertion, so it can never be matched"
                ),
            )
        })
        .collect()
}

/// A posting dated after its account's `closed:` date (own or
/// inherited, [`crate::accounts::closed`]). One finding per transaction, for
/// its first such posting.
fn posted_after_closed<'a>(
    journal: &'a Journal,
    closed: &'a std::collections::BTreeMap<String, String>,
) -> impl Iterator<Item = Finding> + 'a {
    journal
        .transactions
        .iter()
        .enumerate()
        .filter(move |(_, txn)| !closed.is_empty() && !is_generated(txn))
        .filter_map(move |(at, txn)| {
            txn.postings
                .iter()
                .filter(|p| p.generated.is_none())
                .find_map(|posting| {
                    let date = posting.date.as_deref().unwrap_or(&txn.date);
                    let since = crate::accounts::closed::effective_closed(closed, &posting.account.0)?;
                    (date > since).then(|| {
                        Finding::txn(
                            at,
                            "posted-after-closed",
                            Severity::Warning,
                            format!(
                                "posting to {} is dated {date}, after the account was closed on {since}",
                                posting.account.0
                            ),
                        )
                    })
                })
        })
}

/// A reconciled period whose entries no longer add up to its statement
/// ([`crate::reconcile::periods`]), on the entry that closed it. A change
/// carries into every later statement; only the first is named.
fn reconciled_changed(journal: &Journal, today: &str) -> Vec<Finding> {
    let checkpoints = Checkpoints::find(journal);
    periods::check_periods(journal, &checkpoints)
        .iter()
        .enumerate()
        .filter_map(|(at, period)| {
            Some(Finding::txn(
                period.checkpoint.position,
                "reconciled-changed",
                Severity::Warning,
                periods::describe(journal, &checkpoints, at, period, today)?,
            ))
        })
        .collect()
}

/// The local rules over `journal`, in rule order (all `pending` findings,
/// then all `uncategorized`, …), as of the client's `today`.
///
/// A forecast transaction (one a `~` rule generated, tagged
/// `generated-transaction`) is nobody's to fix — it is re-made from its rule
/// on every read — so no transaction rule looks at it, whatever its postings
/// (an `=` rule's output on it included). A posting an `=` rule generated on a
/// REAL transaction is checked like any other.
#[must_use]
pub fn local_findings(journal: &Journal, classes: &Classes, today: &str) -> Vec<Finding> {
    let txns = || {
        journal
            .transactions
            .iter()
            .enumerate()
            .filter(|(_, txn)| !is_generated(txn))
    };
    let pending = txns().filter_map(|(at, txn)| pending(at, txn));
    let mut verdicts: HashMap<&str, bool> = HashMap::new();
    let uncategorized: Vec<Finding> = txns()
        .flat_map(|(at, txn)| uncategorized(at, txn, &mut verdicts, classes))
        .collect();
    let negative = negative_cash(journal, classes, today);
    let missing = txns().filter_map(|(at, txn)| missing_description(at, txn));
    let future = txns().filter_map(|(at, txn)| future_date(at, txn, today));
    pending
        .chain(uncategorized)
        .chain(negative)
        .chain(missing)
        .chain(future)
        .chain(in_transit(journal, today))
        .chain(broken_match(journal))
        .chain(unusual_clearing(journal))
        .chain(posted_after_closed(
            journal,
            &crate::accounts::closed::declared_closed(&journal.accounts),
        ))
        .chain(reconciled_changed(journal, today))
        .collect()
}

/// Every finding for one journal and one `today`, indexed for the two ways
/// clients read them: the whole list (the drawer) and per transaction (a row's
/// flag dot).
#[derive(Debug, Clone, Default)]
pub struct Diagnostics {
    /// Engine findings first, then the local rules — the visible ones only,
    /// once [`filtered`](Self::filtered).
    pub findings: Vec<Finding>,
    /// Transaction position → indices into `findings`, in list order.
    by_position: HashMap<usize, Vec<usize>>,
    /// What [`filtered`](Self::filtered) moved aside.
    pub hidden: Hidden,
}

/// The findings a [`Suppression`] hid, and how many for each reason.
#[derive(Debug, Clone, Default)]
pub struct Hidden {
    /// Hidden by a `problems:` tag (or `reviewed:ignore`).
    pub by_tag: usize,
    /// Hidden by the `ignore-problems-through` cutoff.
    pub by_date: usize,
    /// Each hidden finding, in list order.
    pub list: Vec<HiddenFinding>,
}

impl Hidden {
    /// How many findings are hidden.
    #[must_use]
    pub fn count(&self) -> usize {
        self.list.len()
    }
}

/// One hidden finding.
#[derive(Debug, Clone)]
pub struct HiddenFinding {
    /// The finding.
    pub finding: Finding,
    /// Why it is hidden.
    pub why: HiddenWhy,
    /// How many VISIBLE findings came before it in the full list, so the two
    /// lists can be merged back into the original order.
    pub after: usize,
}

impl Diagnostics {
    /// Combine the engine findings (computed once per journal) with the dated
    /// ones ([`assert_findings`] then the local rules, once per journal per
    /// `today`).
    #[must_use]
    pub fn new(engine: &[Finding], local: Vec<Finding>) -> Self {
        Self::indexed(
            engine.iter().cloned().chain(local).collect(),
            Hidden::default(),
        )
    }

    fn indexed(findings: Vec<Finding>, hidden: Hidden) -> Self {
        let mut by_position: HashMap<usize, Vec<usize>> = HashMap::new();
        for (index, finding) in findings.iter().enumerate() {
            if let Some(position) = finding.position {
                by_position.entry(position).or_default().push(index);
            }
        }
        Self {
            findings,
            by_position,
            hidden,
        }
    }

    /// These findings with what `suppression` hides moved into
    /// [`hidden`](Self::hidden): the count, the worst severity and every row's
    /// flags then describe the visible ones only.
    #[must_use]
    pub fn filtered(self, journal: &Journal, suppression: &Suppression) -> Self {
        if suppression.is_empty() {
            return self;
        }
        let mut visible = Vec::with_capacity(self.findings.len());
        let mut hidden = self.hidden;
        for finding in self.findings {
            match suppression.hides(journal, &finding) {
                Some(why) => {
                    match why {
                        HiddenWhy::Tag => hidden.by_tag += 1,
                        HiddenWhy::Date => hidden.by_date += 1,
                    }
                    hidden.list.push(HiddenFinding {
                        finding,
                        why,
                        after: visible.len(),
                    });
                }
                None => visible.push(finding),
            }
        }
        Self::indexed(visible, hidden)
    }

    /// The worst severity present, or `None` when clean.
    #[must_use]
    pub fn max_severity(&self) -> Option<Severity> {
        self.findings.iter().map(|finding| finding.severity).max()
    }

    /// The findings anchored to the transaction at `position`.
    pub fn for_position(&self, position: usize) -> impl Iterator<Item = &Finding> {
        self.by_position
            .get(&position)
            .into_iter()
            .flatten()
            .map(|index| &self.findings[*index])
    }
}

/// One finding on the wire. A transaction-anchored entry carries the
/// transaction's 1-based `tindex` (what every other route addresses it by),
/// its date and description (so a list can be drawn without the journal), and
/// the legacy 0-based `txnIndex` position; an account-anchored one carries
/// `account` instead.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WireFinding<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    txn_index: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tindex: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    date: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    description: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    account: Option<&'a str>,
    rule: &'static str,
    severity: Severity,
    message: &'a str,
    /// Why it is hidden; present only in a list that includes hidden ones.
    #[serde(skip_serializing_if = "Option::is_none")]
    hidden: Option<HiddenWhy>,
}

/// A row's embedded flag: the finding without its anchor (the row is the anchor).
#[derive(Debug, Clone, Serialize)]
pub struct WireFlag<'a> {
    rule: &'static str,
    severity: Severity,
    message: &'a str,
}

impl<'a> From<&'a Finding> for WireFlag<'a> {
    fn from(finding: &'a Finding) -> Self {
        Self {
            rule: finding.rule,
            severity: finding.severity,
            message: &finding.message,
        }
    }
}

/// The `/api/diagnostics` payload: `{count, maxSeverity, diagnostics,
/// hidden}`. `count` and `maxSeverity` always describe the WHOLE visible list,
/// even when `diagnostics` is truncated by a `limit` (the badge asks for none)
/// or carries the hidden findings too.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticsBody<'a> {
    count: usize,
    max_severity: Option<Severity>,
    diagnostics: Vec<WireFinding<'a>>,
    hidden: WireHidden<'a>,
}

/// `hidden`: how many findings are hidden and why, the cutoff in force, and
/// `[books] closed-through` (what "use the closing date" would set it to).
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct WireHidden<'a> {
    count: usize,
    by_tag: usize,
    by_date: usize,
    through: Option<&'a str>,
    closed_through: Option<&'a str>,
}

/// The dates a [`DiagnosticsBody`] reports beside the hidden counts.
#[derive(Debug, Clone, Copy, Default)]
pub struct BodyDates<'a> {
    /// `[books] ignore-problems-through`.
    pub through: Option<&'a str>,
    /// `[books] closed-through`.
    pub closed_through: Option<&'a str>,
}

/// Shape `diagnostics` for the wire, keeping at most `limit` entries; with
/// `show_hidden` the hidden findings are listed too, each in its original
/// place and marked with why it is hidden.
#[must_use]
pub fn diagnostics_body<'a>(
    journal: &'a Journal,
    diagnostics: &'a Diagnostics,
    limit: Option<usize>,
    show_hidden: bool,
    dates: BodyDates<'a>,
) -> DiagnosticsBody<'a> {
    let wire = |finding: &'a Finding, hidden: Option<HiddenWhy>| {
        let txn = finding
            .position
            .and_then(|position| journal.transactions.get(position));
        WireFinding {
            txn_index: finding.position,
            tindex: txn.map(|txn| txn.index.0),
            date: txn.map(|txn| txn.date.as_str()),
            description: txn.map(|txn| txn.description.as_str()),
            account: finding.account.as_deref(),
            rule: finding.rule,
            severity: finding.severity,
            message: &finding.message,
            hidden,
        }
    };
    let limit = limit.unwrap_or(usize::MAX);
    let entries: Vec<WireFinding<'a>> = if show_hidden {
        let mut hidden = diagnostics.hidden.list.iter().peekable();
        let mut merged = Vec::new();
        for (at, finding) in diagnostics.findings.iter().enumerate() {
            while let Some(entry) = hidden.next_if(|entry| entry.after == at) {
                merged.push(wire(&entry.finding, Some(entry.why)));
            }
            merged.push(wire(finding, None));
        }
        merged.extend(hidden.map(|entry| wire(&entry.finding, Some(entry.why))));
        merged.truncate(limit);
        merged
    } else {
        diagnostics
            .findings
            .iter()
            .take(limit)
            .map(|finding| wire(finding, None))
            .collect()
    };
    DiagnosticsBody {
        count: diagnostics.findings.len(),
        max_severity: diagnostics.max_severity(),
        diagnostics: entries,
        hidden: WireHidden {
            count: diagnostics.hidden.count(),
            by_tag: diagnostics.hidden.by_tag,
            by_date: diagnostics.hidden.by_date,
            through: dates.through,
            closed_through: dates.closed_through,
        },
    }
}

// ---------------------------------------------------------------------------
// Recognition
// ---------------------------------------------------------------------------

/// The six recognition findings, in this order:
///
/// | rule                        | severity | anchor |
/// |-----------------------------|----------|--------|
/// | `recognition-file-included` | warning  | the first schedule's source transaction, else its account |
/// | `recognition-duplicate`     | warning  | each transaction carrying the `(recognition, recognized)` |
/// | `recognition-sum`           | warning  | the source transaction, or the posted entry |
/// | `recognition-orphan`        | info     | the entry or source transaction, or the rule's account |
/// | `recognition-closed-due`    | warning  | the schedule's source transaction, else its account |
/// | `recognition-rule-account`  | warning  | the undeclared account |
///
/// `included` says whether the journal includes the recognition file;
/// `closed_due` is [`crate::accrual::due::DueSet::closed`] for the client's
/// `today` and `closed-through`.
#[must_use]
pub fn recognition_findings(
    index: &crate::accrual::index::RecognitionIndex,
    journal: &Journal,
    book: &crate::accrual::book::RecognitionBook,
    closed_due: &[crate::accrual::due::DueEntry],
    included: bool,
) -> Vec<Finding> {
    use crate::accrual::index::Issue;
    let anchor = |id: &str| -> (Option<usize>, Option<String>) {
        let schedule = index.schedule(id);
        let position = schedule
            .and_then(|s| s.sources.first())
            .map(|source| source.at.position);
        let account = schedule
            .and_then(|s| s.rules.first())
            .and_then(|&rule| book.rules.get(rule))
            .and_then(|rule| rule.postings.first())
            .map(|posting| posting.account.0.clone());
        match position {
            Some(position) => (Some(position), None),
            None => (None, account),
        }
    };
    let finding = |(position, account): (Option<usize>, Option<String>),
                   rule: &'static str,
                   severity: Severity,
                   message: String| {
        (position.is_some() || account.is_some()).then_some(Finding {
            position,
            account,
            rule,
            severity,
            message,
        })
    };
    let mut out: Vec<Finding> = Vec::new();
    if included {
        let first = index
            .schedules()
            .iter()
            .map(|s| anchor(&s.id))
            .find(|(p, a)| p.is_some() || a.is_some());
        if let Some(at) = first {
            out.extend(finding(
                at,
                "recognition-file-included",
                Severity::Warning,
                "the journal includes the recognition file, so hledger and the Budget tab will \
                 treat every schedule as a budget goal; read it with -f beside the journal instead"
                    .to_string(),
            ));
        }
    }
    let issues = index.issues(journal, book);
    for issue in &issues {
        if let Issue::Duplicate {
            id,
            recognized,
            positions,
        } = issue
        {
            out.extend(positions.iter().map(|&position| {
                Finding::txn(
                    position,
                    "recognition-duplicate",
                    Severity::Warning,
                    format!(
                        "{} transactions are the recognition entry of schedule {id} for \
                         {recognized}; delete all but one",
                        positions.len()
                    ),
                )
            }));
        }
    }
    for issue in &issues {
        match issue {
            Issue::SumMismatch {
                id,
                position,
                detail,
            } => out.extend(finding(
                position.map_or_else(|| anchor(id), |p| (Some(p), None)),
                "recognition-sum",
                Severity::Warning,
                format!("schedule {id}: {detail}; review the restatement"),
            )),
            Issue::EntryMismatch {
                id,
                position,
                detail,
            } => out.push(Finding::txn(
                *position,
                "recognition-sum",
                Severity::Warning,
                format!("this recognition entry of schedule {id} doesn't match it: {detail}"),
            )),
            _ => {}
        }
    }
    for issue in &issues {
        match issue {
            Issue::OrphanEntry { id, position } => out.push(Finding::txn(
                *position,
                "recognition-orphan",
                Severity::Info,
                format!("schedule {id} has no rule in the recognition file"),
            )),
            Issue::OrphanSource { id, at } => out.push(Finding::txn(
                at.position,
                "recognition-orphan",
                Severity::Info,
                format!(
                    "this posting names schedule {id}, which has no rule in the recognition file"
                ),
            )),
            Issue::OrphanRule { id } => out.extend(finding(
                anchor(id),
                "recognition-orphan",
                Severity::Info,
                format!("schedule {id} has rules but no source posting carries recognition:{id}"),
            )),
            _ => {}
        }
    }
    out.extend(closed_due.iter().filter_map(|entry| {
        finding(
            anchor(&entry.id),
            "recognition-closed-due",
            Severity::Warning,
            format!(
                "schedule {} is due on {} in a closed period and hasn't been posted; post it as \
                 an adjustment",
                entry.id, entry.recognized
            ),
        )
    }));
    for issue in &issues {
        if let Issue::RuleAccount { id, account } = issue {
            out.push(Finding {
                position: None,
                account: Some(account.clone()),
                rule: "recognition-rule-account",
                severity: Severity::Warning,
                message: format!(
                    "schedule {id} posts to {account}, which isn't declared; strict hledger would \
                     refuse its entries"
                ),
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse::parse_journal;

    fn wire(
        txn_index: Option<usize>,
        account: Option<&str>,
        severity: &'static str,
        message: &str,
    ) -> WireDiagnostic {
        WireDiagnostic {
            txn_index,
            account: account.map(str::to_string),
            rule: "strict-syntax",
            severity,
            message: message.to_string(),
        }
    }

    /// `(position, account)` of each finding, for asserting on anchors.
    fn anchors(findings: &[Finding]) -> Vec<(Option<usize>, Option<&str>)> {
        findings
            .iter()
            .map(|finding| (finding.position, finding.account.as_deref()))
            .collect()
    }

    #[test]
    fn a_finding_about_a_file_line_is_kept_with_no_anchor() {
        let message = "main.journal:3: hledger 2 refuses this";
        let kept = clean(vec![wire(None, None, "error", message)], 1);
        assert_eq!(
            kept,
            [Finding {
                position: None,
                account: None,
                rule: "strict-syntax",
                severity: Severity::Error,
                message: message.to_string(),
            }]
        );
    }

    /// The twin of "skips junk entries but keeps the good ones around them" in
    /// `web/src/lib/api/journalViewDecode.test.ts`: the same entries, refused
    /// or kept alike.
    #[test]
    fn junk_is_refused_as_the_spa_decoder_refuses_it() {
        let kept = clean(
            vec![
                wire(Some(0), None, "warning", "pending"),
                wire(Some(0), None, "critical", "bad severity"),
                wire(Some(0), None, "warning", "  "),
                // Out of range: a junk position, never demoted to no anchor.
                wire(Some(5), None, "warning", "junk position"),
                wire(None, None, "info", "no anchor"),
                wire(None, Some("  "), "warning", "blank account"),
                wire(None, Some("assets:bank"), "warning", "negative"),
            ],
            1,
        );
        let messages: Vec<&str> = kept.iter().map(|f| f.message.as_str()).collect();
        assert_eq!(messages, ["pending", "no anchor", "negative"]);
        assert_eq!(
            anchors(&kept),
            [(Some(0), None), (None, None), (None, Some("assets:bank"))]
        );
    }

    #[test]
    fn duplicates_collapse_within_an_anchor_never_across_kinds() {
        let kept = clean(
            vec![
                wire(Some(0), None, "warning", "same"),
                wire(None, Some("0"), "warning", "same"),
                wire(None, None, "warning", "same"),
                wire(Some(0), None, "warning", "same"),
                wire(None, Some("0"), "warning", "same"),
                wire(None, None, "warning", "same"),
            ],
            1,
        );
        assert_eq!(
            anchors(&kept),
            [(Some(0), None), (None, Some("0")), (None, None)]
        );
    }

    #[test]
    fn the_parsers_file_findings_reach_the_engine_half() {
        // An `end` with no block open: hledger 2 refuses it, at its own line.
        let journal = parse_journal(
            "2026-01-01 a\n    a  1\n    b\n\nend apply account\n",
            "t.journal",
        )
        .expect("parses");
        let findings = engine_findings(&journal);
        let strict: Vec<&Finding> = findings
            .iter()
            .filter(|finding| finding.rule == "strict-syntax")
            .collect();
        assert_eq!(strict.len(), 1, "{strict:?}");
        assert_eq!(
            (strict[0].position, strict[0].account.as_deref()),
            (None, None)
        );
        assert_eq!(strict[0].severity, Severity::Error);
        assert!(
            strict[0].message.starts_with("t.journal:5: "),
            "{}",
            strict[0].message
        );
    }

    #[test]
    fn assert_rules_are_checked_as_of_the_given_today() {
        // `to this month` is exclusive: on 2026-03-15 it covers January and
        // February, and February has no salary; on 2026-02-10 only January
        // is past, and it had one.
        let journal = parse_journal(
            "2026-01-05 salary\n    assets  $10\n    income:salary\n\
             2026-03-02 salary\n    assets  $10\n    income:salary\n\
             assert some monthly to this month  income:salary\n",
            "t.journal",
        )
        .expect("parses");
        let march = assert_findings(&journal, "2026-03-15");
        assert_eq!(anchors(&march), [(None, None)]);
        assert_eq!(march[0].rule, "assert-rule");
        assert_eq!(march[0].severity, Severity::Error);
        assert!(
            march[0].message.starts_with("t.journal:7: "),
            "{}",
            march[0].message
        );
        assert!(assert_findings(&journal, "2026-02-10").is_empty());
        // Dated, so never in the engine half.
        assert!(
            engine_findings(&journal)
                .iter()
                .all(|f| f.rule != "assert-rule")
        );
    }
}
