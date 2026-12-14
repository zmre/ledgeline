//! Problems the user has looked at and accepted: what the Problems badge,
//! drawer and row flags leave out, and why.
//!
//! Two ways to hide a finding, both written by the user:
//!
//! - **The `problems:` tag.** `problems: ignore` on a transaction header hides
//!   every finding anchored to that transaction; `problems: pending
//!   future-date` (rule ids separated by spaces) hides only those rules. The
//!   same tag on an `account` directive hides the findings anchored to that
//!   account, and to every subaccount that has no `problems:` tag of its own.
//!   A transaction tagged `reviewed:ignore` (the review queue's "never ask")
//!   also hides its `uncategorized` finding, so the queue and the drawer agree.
//! - **The cutoff.** `[books] ignore-problems-through` in `ledgeline.toml`
//!   hides every transaction-anchored finding on a transaction dated on or
//!   before it. Account-anchored findings describe a balance as of today, so
//!   no date hides them; `recognition-closed-due` is about a period that is
//!   already closed, which is exactly what the cutoff would otherwise hide, so
//!   it is exempt.
//!
//! An **error** is never hidden, whatever the tag or the date says: it means
//! the journal itself is wrong (hledger would refuse it).
//!
//! This is a layer OUTSIDE the checks ([`super::checks`]): the checks report
//! everything, and [`super::checks::Diagnostics::filtered`] moves what this
//! hides aside. The two grouped rules (`recurring-billing-clearing`,
//! `customer-name-variants`) are the exception: one finding there sums up
//! many transactions, so a hidden transaction is left out BEFORE grouping
//! ([`super::checks::engine_checks_with`]) rather than hiding the group.

use super::checks::{Finding, Severity};
use crate::model::{Journal, Transaction};
use crate::review::ReviewState;
use serde::Serialize;
use std::collections::{BTreeMap, HashMap};

/// The tag that hides findings.
pub const PROBLEMS_TAG: &str = "problems";

/// The [`PROBLEMS_TAG`] value meaning "every rule".
pub const IGNORE_ALL: &str = "ignore";

/// The one rule the cutoff never hides: a recognition entry due in a closed
/// period is a problem BECAUSE of its date.
pub const CUTOFF_EXEMPT: &str = "recognition-closed-due";

/// What one `problems:` tag set says to hide.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ignored {
    /// `problems: ignore` — every rule.
    All,
    /// `problems: <rule ids>` — these rules, in first-written order.
    Rules(Vec<String>),
}

impl Ignored {
    /// What the `problems:` tags among `tags` say, merged (a repeated tag
    /// adds its rules); `None` when there is none or they name nothing.
    #[must_use]
    pub fn of_tags(tags: &[(String, String)]) -> Option<Self> {
        let mut rules: Vec<String> = Vec::new();
        for (_, value) in tags.iter().filter(|(name, _)| name == PROBLEMS_TAG) {
            for word in rule_words(value) {
                if word.eq_ignore_ascii_case(IGNORE_ALL) {
                    return Some(Self::All);
                }
                if !rules.iter().any(|rule| rule == word) {
                    rules.push(word.to_string());
                }
            }
        }
        (!rules.is_empty()).then_some(Self::Rules(rules))
    }

    /// Whether this hides `rule`.
    #[must_use]
    pub fn covers(&self, rule: &str) -> bool {
        match self {
            Self::All => true,
            Self::Rules(rules) => rules.iter().any(|named| named == rule),
        }
    }

    /// The tag value that hides `rule` as well (`None`: every rule), or
    /// `None` when this already does.
    #[must_use]
    pub fn adding(current: Option<&Self>, rule: Option<&str>) -> Option<String> {
        match (current, rule) {
            (Some(Self::All), _) => None,
            (Some(current), Some(rule)) if current.covers(rule) => None,
            (_, None) => Some(IGNORE_ALL.to_string()),
            (Some(Self::Rules(rules)), Some(rule)) => {
                let mut words: Vec<&str> = rules.iter().map(String::as_str).collect();
                words.push(rule);
                Some(words.join(" "))
            }
            (None, Some(rule)) => Some(rule.to_string()),
        }
    }
}

/// The words of a `problems:` value: rule ids separated by whitespace (a
/// comma ends an hledger tag value, so it can't separate them).
fn rule_words(value: &str) -> impl Iterator<Item = &str> {
    value.split_whitespace()
}

/// Whether `rule` is a usable rule id: lowercase ASCII letters, digits and
/// hyphens, as every rule id is.
#[must_use]
pub fn is_rule_id(rule: &str) -> bool {
    !rule.is_empty()
        && rule.len() <= 64
        && rule
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// Why a finding is hidden.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum HiddenWhy {
    /// A `problems:` tag (or `reviewed:ignore`).
    Tag,
    /// The `ignore-problems-through` cutoff.
    Date,
}

/// Everything that hides findings in one journal: the tags, read once, and
/// the cutoff.
#[derive(Debug, Clone, Default)]
pub struct Suppression {
    /// Transaction position → what its header's tags hide.
    txns: HashMap<usize, Ignored>,
    /// Declared account → what its directive's `problems:` tag hides.
    accounts: BTreeMap<String, Ignored>,
    /// `ignore-problems-through`, inclusive.
    through: Option<String>,
}

impl Suppression {
    /// Nothing hidden.
    #[must_use]
    pub fn none() -> Self {
        Self::default()
    }

    /// Read every `problems:` tag in `journal` (and `reviewed:ignore`), with
    /// the cutoff `through` (`[books] ignore-problems-through`).
    #[must_use]
    pub fn of(journal: &Journal, through: Option<&str>) -> Self {
        let txns = journal
            .transactions
            .iter()
            .enumerate()
            .filter_map(|(position, txn)| Some((position, txn_ignored(txn)?)))
            .collect();
        let accounts = journal
            .accounts
            .iter()
            .filter_map(|declaration| {
                Some((
                    declaration.name.0.clone(),
                    Ignored::of_tags(&declaration.tags)?,
                ))
            })
            .collect();
        Self {
            txns,
            accounts,
            through: through.map(str::to_string),
        }
    }

    /// Whether nothing could be hidden.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.txns.is_empty() && self.accounts.is_empty() && self.through.is_none()
    }

    /// The cutoff.
    #[must_use]
    pub fn through(&self) -> Option<&str> {
        self.through.as_deref()
    }

    /// Whether, and why, `finding` is hidden. Errors never are.
    #[must_use]
    pub fn hides(&self, journal: &Journal, finding: &Finding) -> Option<HiddenWhy> {
        if finding.severity == Severity::Error {
            return None;
        }
        if let Some(position) = finding.position {
            return self.hides_txn(journal, position, finding.rule);
        }
        finding
            .account
            .as_deref()
            .filter(|account| self.account_hides(account, finding.rule))
            .map(|_| HiddenWhy::Tag)
    }

    /// Whether, and why, a `rule` finding on the transaction at `position`
    /// is hidden: by its own tags, else by the cutoff.
    #[must_use]
    pub fn hides_txn(&self, journal: &Journal, position: usize, rule: &str) -> Option<HiddenWhy> {
        if self
            .txns
            .get(&position)
            .is_some_and(|ignored| ignored.covers(rule))
        {
            return Some(HiddenWhy::Tag);
        }
        let through = self.through.as_deref()?;
        let txn = journal.transactions.get(position)?;
        (rule != CUTOFF_EXEMPT && txn.date.as_str() <= through).then_some(HiddenWhy::Date)
    }

    /// Whether `account`'s own `problems:` tag, else its nearest tagged
    /// ancestor's, hides `rule`.
    #[must_use]
    pub fn account_hides(&self, account: &str, rule: &str) -> bool {
        if self.accounts.is_empty() {
            return false;
        }
        let mut name = account;
        loop {
            if let Some(ignored) = self.accounts.get(name) {
                return ignored.covers(rule);
            }
            match name.rfind(':') {
                Some(at) => name = &name[..at],
                None => return false,
            }
        }
    }
}

/// What a transaction's header hides: its `problems:` tags, plus
/// `uncategorized` when it is `reviewed:ignore`.
fn txn_ignored(txn: &Transaction) -> Option<Ignored> {
    let tagged = Ignored::of_tags(&txn.tags);
    if ReviewState::of(txn) != ReviewState::Ignored {
        return tagged;
    }
    const UNCATEGORIZED: &str = "uncategorized";
    match tagged {
        Some(Ignored::All) => Some(Ignored::All),
        Some(Ignored::Rules(mut rules)) => {
            if !rules.iter().any(|rule| rule == UNCATEGORIZED) {
                rules.push(UNCATEGORIZED.to_string());
            }
            Some(Ignored::Rules(rules))
        }
        None => Some(Ignored::Rules(vec![UNCATEGORIZED.to_string()])),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse::parse_journal;

    fn journal(text: &str) -> Journal {
        parse_journal(text, "t.journal").expect("parses")
    }

    fn finding(position: Option<usize>, account: Option<&str>, rule: &'static str) -> Finding {
        Finding {
            position,
            account: account.map(str::to_string),
            rule,
            severity: Severity::Warning,
            message: "m".to_string(),
        }
    }

    const TEXT: &str = "\
account assets:cash  ; problems: negative-cash
account assets:cash:wallet
account assets:cash:jar  ; problems: account-tag
account expenses

2025-01-05 ! Shop  ; problems: ignore
    expenses  $5
    assets:cash

2025-03-01 ! Cafe  ; problems: pending  future-date
    expenses  $3
    assets:cash

2025-06-01 Unknown  ; reviewed: ignore
    expenses:unknown  $2
    assets:cash
";

    #[test]
    fn the_tag_hides_its_rules_on_its_transaction() {
        let j = journal(TEXT);
        let s = Suppression::of(&j, None);
        assert_eq!(
            s.hides(&j, &finding(Some(0), None, "pending")),
            Some(HiddenWhy::Tag)
        );
        assert_eq!(
            s.hides(&j, &finding(Some(1), None, "future-date")),
            Some(HiddenWhy::Tag)
        );
        assert_eq!(s.hides(&j, &finding(Some(1), None, "uncategorized")), None);
        // reviewed:ignore hides uncategorized, and only that.
        assert_eq!(
            s.hides(&j, &finding(Some(2), None, "uncategorized")),
            Some(HiddenWhy::Tag)
        );
        assert_eq!(s.hides(&j, &finding(Some(2), None, "pending")), None);
    }

    #[test]
    fn errors_are_never_hidden() {
        let j = journal(TEXT);
        let s = Suppression::of(&j, Some("2030-01-01"));
        let mut error = finding(Some(0), None, "unbalanced");
        error.severity = Severity::Error;
        assert_eq!(s.hides(&j, &error), None);
    }

    #[test]
    fn account_tags_inherit_down_unless_a_child_has_its_own() {
        let j = journal(TEXT);
        let s = Suppression::of(&j, None);
        let negative = |account| finding(None, Some(account), "negative-cash");
        assert_eq!(s.hides(&j, &negative("assets:cash")), Some(HiddenWhy::Tag));
        assert_eq!(
            s.hides(&j, &negative("assets:cash:wallet")),
            Some(HiddenWhy::Tag)
        );
        // `jar` has its own tag, which names another rule.
        assert_eq!(s.hides(&j, &negative("assets:cash:jar")), None);
        assert_eq!(s.hides(&j, &negative("assets:cashbox")), None);
        // The account tag says nothing about the transactions posting there.
        assert_eq!(s.hides(&j, &finding(Some(2), None, "negative-cash")), None);
    }

    #[test]
    fn the_cutoff_hides_transaction_findings_through_its_date() {
        let j = journal(TEXT);
        let s = Suppression::of(&j, Some("2025-03-01"));
        assert_eq!(
            s.hides(&j, &finding(Some(1), None, "missing-description")),
            Some(HiddenWhy::Date)
        );
        assert_eq!(s.hides(&j, &finding(Some(2), None, "pending")), None);
        // Exempt: a recognition entry due in a closed period.
        assert_eq!(s.hides(&j, &finding(Some(1), None, CUTOFF_EXEMPT)), None);
        // Account findings have no date.
        assert_eq!(
            s.hides(&j, &finding(None, Some("assets:bank"), "negative-cash")),
            None
        );
        // The tag wins over the date as the reason.
        assert_eq!(
            s.hides(&j, &finding(Some(0), None, "pending")),
            Some(HiddenWhy::Tag)
        );
    }

    #[test]
    fn tags_merge_and_adding_a_rule_keeps_the_rest() {
        let tags = |values: &[&str]| -> Vec<(String, String)> {
            values
                .iter()
                .map(|v| (PROBLEMS_TAG.to_string(), (*v).to_string()))
                .collect()
        };
        let merged = Ignored::of_tags(&tags(&["pending", "future-date pending"]));
        assert_eq!(
            merged,
            Some(Ignored::Rules(vec!["pending".into(), "future-date".into()]))
        );
        assert_eq!(Ignored::of_tags(&tags(&["  "])), None);
        assert_eq!(
            Ignored::of_tags(&tags(&["pending IGNORE"])),
            Some(Ignored::All)
        );
        assert_eq!(
            Ignored::adding(merged.as_ref(), Some("uncategorized")).as_deref(),
            Some("pending future-date uncategorized")
        );
        assert_eq!(Ignored::adding(merged.as_ref(), Some("pending")), None);
        assert_eq!(
            Ignored::adding(merged.as_ref(), None).as_deref(),
            Some("ignore")
        );
        assert_eq!(Ignored::adding(Some(&Ignored::All), Some("pending")), None);
        assert_eq!(
            Ignored::adding(None, Some("pending")).as_deref(),
            Some("pending")
        );
    }

    #[test]
    fn rule_ids_are_checked() {
        assert!(is_rule_id("customer-name-variants"));
        assert!(!is_rule_id(""));
        assert!(!is_rule_id("pending future-date"));
        assert!(!is_rule_id("a,b"));
        assert!(!is_rule_id("Pending"));
    }
}
