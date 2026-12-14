//! The read tier's structured data tools (Change 22):
//! `transactions` (individual postings) and `totals` (sums by account or
//! payee, per period). They exist so a model answers "groceries per month"
//! or "my largest grocery bill" in one call, with no query syntax to get
//! wrong and no shelling to hledger.
//!
//! Both take the same loose account words, resolved here against the books
//! (see [`select`]): an account type (`expenses`, `income`, …, by the
//! declared or inferred type, never by name when a type exists), else a
//! name or fragment matched case-insensitively — the whole name, then a run
//! of whole segments, then a substring — with subaccounts included. And both
//! take the same dates ([`span`]): `period` (an hledger period expression,
//! read here, not passed through) or `from`/`to`, `to` exclusive as in
//! hledger.
//!
//! - `transactions` filters the in-memory journal (the one every Ledgeline
//!   view reads), so amounts are the parser's exact decimals and each row
//!   carries the transaction index the proposal tools cite.
//! - `totals` runs `hledger balance` through the `hledger` tool's own argv
//!   checks and JSON reader, so its numbers are exactly hledger's; the
//!   resolved accounts become anchored, escaped `acct:` terms.
//!
//! Each answer leads with one summary line (count, totals per commodity,
//! dates, the accounts matched) and keeps the rows as a dataset.

use std::collections::{BTreeMap, BTreeSet};

use async_trait::async_trait;
use chrono::{Datelike, Days, NaiveDate};
use ledgeline_core::Dec;
use ledgeline_core::model::Journal;
use ledgeline_core::reports::account_matches;
use ledgeline_core::reports::account_types::{
    AccountType, account_decls, declared_types, is_account_type,
};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Value as Json, json};

use super::books::{HledgerArgs, blocking, dataset_output_led, hledger_argv, run_hledger};
use super::{Tool, ToolContext, ToolError, ToolOutput, args};

mod native_totals;
use crate::config::Tier;
use crate::datasets::{self, Cell, Column, Kind, Mixed, Origin, Styles, Table};

/// Today, for relative periods (`lastmonth`), in the user's time zone.
pub(crate) fn today() -> NaiveDate {
    chrono::Local::now().date_naive()
}

// ---------------------------------------------------------------------------
// Accounts
// ---------------------------------------------------------------------------

/// Every account in `journal`, with each of its parents (`expenses` for
/// `expenses:food`): declared ones and posted ones.
pub(crate) fn account_names(journal: &Journal) -> BTreeSet<String> {
    journal
        .accounts
        .iter()
        .map(|decl| decl.name.0.as_str())
        .chain(
            journal
                .transactions
                .iter()
                .flat_map(|t| t.postings.iter())
                .map(|p| p.account.0.as_str()),
        )
        .flat_map(|name| {
            name.match_indices(':')
                .map(|(at, _)| name[..at].to_string())
                .chain(std::iter::once(name.to_string()))
                .collect::<Vec<_>>()
        })
        .collect()
}

/// The account type a word names, if it names one.
pub(crate) fn type_word(word: &str) -> Option<AccountType> {
    match word.trim().to_lowercase().as_str() {
        "asset" | "assets" => Some(AccountType::Asset),
        "liability" | "liabilities" => Some(AccountType::Liability),
        "equity" => Some(AccountType::Equity),
        "income" | "revenue" | "revenues" => Some(AccountType::Revenue),
        "expense" | "expenses" => Some(AccountType::Expense),
        "cash" => Some(AccountType::Cash),
        _ => None,
    }
}

/// The accounts an `account`/`accounts` argument selects.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Selection {
    /// Selected with every subaccount.
    roots: BTreeSet<String>,
    /// Selected alone: a typed parent with a subaccount of another type.
    exact: BTreeSet<String>,
}

impl Selection {
    /// Nothing named: every account.
    fn is_all(&self) -> bool {
        self.roots.is_empty() && self.exact.is_empty()
    }

    fn includes(&self, account: &str) -> bool {
        self.is_all()
            || self.exact.contains(account)
            || self.roots.iter().any(|root| account_matches(root, account))
    }

    /// Drop roots under another root, and exact accounts a root covers.
    fn normalized(self) -> Self {
        let roots: BTreeSet<String> = self
            .roots
            .iter()
            .filter(|root| {
                !self
                    .roots
                    .iter()
                    .any(|other| other != *root && account_matches(other, root))
            })
            .cloned()
            .collect();
        let exact = self
            .exact
            .into_iter()
            .filter(|name| !roots.iter().any(|root| account_matches(root, name)))
            .collect();
        Self { roots, exact }
    }

    /// The accounts, for people: roots, then exact ones.
    fn names(&self) -> Vec<String> {
        self.roots.iter().chain(&self.exact).cloned().collect()
    }

    /// hledger query terms selecting the same postings: anchored, escaped
    /// account regexes (hledger ORs account terms).
    fn hledger_terms(&self) -> Vec<String> {
        self.roots
            .iter()
            .flat_map(|root| {
                let root = regex_literal(root);
                [format!("acct:^{root}$"), format!("acct:^{root}:")]
            })
            .chain(
                self.exact
                    .iter()
                    .map(|name| format!("acct:^{}$", regex_literal(name))),
            )
            .collect()
    }
}

/// `text` as a regex matching itself (hledger's regexes are POSIX-like;
/// a backslash quotes any of these).
fn regex_literal(text: &str) -> String {
    text.chars().fold(String::new(), |mut out, c| {
        if "\\.^$*+?()[]{}|".contains(c) {
            out.push('\\');
        }
        out.push(c);
        out
    })
}

/// The proper descendants of `name` in `names`.
fn descendants<'a>(names: &'a BTreeSet<String>, name: &str) -> impl Iterator<Item = &'a String> {
    let prefix = format!("{name}:");
    names
        .range(prefix.clone()..)
        .take_while(move |other| other.starts_with(&prefix))
}

/// Every account of type `ty`, as roots where a whole subtree has it.
fn select_type(
    names: &BTreeSet<String>,
    declared: &BTreeMap<String, AccountType>,
    ty: AccountType,
) -> Selection {
    let typed: BTreeSet<&str> = names
        .iter()
        .map(String::as_str)
        .filter(|name| is_account_type(name, declared, ty))
        .collect();
    let clean = |name: &str| {
        typed.contains(name) && descendants(names, name).all(|d| typed.contains(d.as_str()))
    };
    let mut selection = Selection::default();
    for name in &typed {
        if !clean(name) {
            selection.exact.insert((*name).to_string());
        } else if name.rfind(':').is_none_or(|cut| !clean(&name[..cut])) {
            selection.roots.insert((*name).to_string());
        }
    }
    selection
}

/// The accounts a name or fragment matches, case-insensitively: the whole
/// name; else a run of whole segments (`groceries`, `food:groceries`); else
/// a substring. The first of those that matches anything wins, reduced to
/// the topmost matches (subaccounts are included anyway). `Err` holds the
/// closest names when nothing matches.
pub(crate) fn match_fragment(
    names: &BTreeSet<String>,
    fragment: &str,
) -> Result<Vec<String>, Vec<String>> {
    let want = fragment.trim().trim_matches(':').to_lowercase();
    let want_segments: Vec<&str> = want.split(':').collect();
    let lowered: Vec<(&String, String)> = names.iter().map(|n| (n, n.to_lowercase())).collect();
    let whole = |name: &str| name == want;
    let segments = |name: &str| {
        name.split(':')
            .collect::<Vec<_>>()
            .windows(want_segments.len())
            .any(|run| run == want_segments.as_slice())
    };
    let substring = |name: &str| name.contains(&want);
    let tiers: [&dyn Fn(&str) -> bool; 3] = [&whole, &segments, &substring];
    for tier in tiers {
        let found: Vec<&String> = lowered
            .iter()
            .filter(|(_, lower)| tier(lower))
            .map(|(name, _)| *name)
            .collect();
        if !found.is_empty() {
            return Ok(found
                .iter()
                .filter(|name| {
                    !found
                        .iter()
                        .any(|other| other != *name && account_matches(other, name))
                })
                .map(|name| (*name).clone())
                .collect());
        }
    }
    Err(closest(names, &want))
}

/// The five names nearest `want` (edit distance to the whole name or its
/// last segment).
fn closest(names: &BTreeSet<String>, want: &str) -> Vec<String> {
    let mut scored: Vec<(usize, &String)> = names
        .iter()
        .map(|name| {
            let lower = name.to_lowercase();
            let leaf = lower.rsplit(':').next().unwrap_or(&lower);
            (levenshtein(want, &lower).min(levenshtein(want, leaf)), name)
        })
        .collect();
    scored.sort();
    scored
        .into_iter()
        .take(5)
        .map(|(_, name)| name.clone())
        .collect()
}

fn levenshtein(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut diagonal = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let above = row[j + 1];
            row[j + 1] = (above + 1)
                .min(row[j] + 1)
                .min(diagonal + usize::from(ca != *cb));
            diagonal = above;
        }
    }
    row[b.len()]
}

/// What one word selects, or why it selects nothing.
fn select_one(
    names: &BTreeSet<String>,
    declared: &BTreeMap<String, AccountType>,
    want: &str,
) -> Result<Selection, String> {
    if let Some(ty) = type_word(want) {
        let selection = select_type(names, declared, ty);
        return if selection.is_all() {
            Err(format!(
                "no account has the type \"{}\"",
                want.trim().to_lowercase()
            ))
        } else {
            Ok(selection)
        };
    }
    match match_fragment(names, want) {
        Ok(roots) => Ok(Selection {
            roots: roots.into_iter().collect(),
            exact: BTreeSet::new(),
        }),
        Err(near) if near.is_empty() => Err("the books have no accounts".to_string()),
        Err(near) => Err(format!(
            "no account matches \"{}\"; the closest are {}",
            want.trim(),
            near.join(", ")
        )),
    }
}

/// The accounts `wanted` selects in `journal` (all of them when it is
/// empty); a word that selects nothing is an error naming it.
pub(crate) fn select(journal: &Journal, wanted: &[String]) -> Result<Selection, ToolError> {
    let names = account_names(journal);
    let declared = declared_types(&account_decls(journal));
    let (selected, problems): (Vec<_>, Vec<_>) = wanted
        .iter()
        .map(|want| select_one(&names, &declared, want))
        .partition(Result::is_ok);
    if !problems.is_empty() {
        return Err(ToolError(
            problems
                .into_iter()
                .filter_map(Result::err)
                .collect::<Vec<_>>()
                .join("; "),
        ));
    }
    Ok(selected
        .into_iter()
        .flatten()
        .fold(Selection::default(), |mut all, part| {
            all.roots.extend(part.roots);
            all.exact.extend(part.exact);
            all
        })
        .normalized())
}

/// The words of `wanted` that select nothing in `journal` (a saved report's
/// missing accounts).
pub(crate) fn unmatched(journal: &Journal, wanted: &[String]) -> Vec<String> {
    let names = account_names(journal);
    let declared = declared_types(&account_decls(journal));
    wanted
        .iter()
        .filter(|want| select_one(&names, &declared, want).is_err())
        .map(|want| want.trim().to_string())
        .collect()
}

/// At most `max` names, then "and N more".
fn listed(names: &[String], max: usize) -> String {
    if names.len() <= max {
        names.join(", ")
    } else {
        format!("{} and {} more", names[..max].join(", "), names.len() - max)
    }
}

// ---------------------------------------------------------------------------
// Dates
// ---------------------------------------------------------------------------

/// `[from, to)`, ISO dates; either end open.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Span {
    pub(crate) from: Option<String>,
    pub(crate) to: Option<String>,
}

impl Span {
    fn contains(&self, date: &str) -> bool {
        self.from.as_deref().is_none_or(|from| date >= from)
            && self.to.as_deref().is_none_or(|to| date < to)
    }

    /// As an hledger period expression (`from D to D2`), for `-p`.
    fn period(&self) -> Option<String> {
        match (&self.from, &self.to) {
            (None, None) => None,
            (Some(from), None) => Some(format!("from {from}")),
            (None, Some(to)) => Some(format!("to {to}")),
            (Some(from), Some(to)) => Some(format!("from {from} to {to}")),
        }
    }

    /// For people: `2026-01-01 to 2026-03-31` (the last day included).
    fn describe(&self) -> String {
        let last = self.to.as_deref().and_then(|to| {
            NaiveDate::parse_from_str(to, "%Y-%m-%d")
                .ok()?
                .pred_opt()
                .map(|day| day.format("%Y-%m-%d").to_string())
        });
        match (&self.from, last) {
            (None, None) => "all dates".to_string(),
            (Some(from), None) => format!("from {from}"),
            (None, Some(last)) => format!("through {last}"),
            (Some(from), Some(last)) => format!("{from} to {last}"),
        }
    }
}

fn first_of_month(year: i32, month0: i32) -> Option<NaiveDate> {
    let index = year * 12 + month0;
    NaiveDate::from_ymd_opt(
        index.div_euclid(12),
        u32::try_from(index.rem_euclid(12) + 1).ok()?,
        1,
    )
}

fn add_days(date: NaiveDate, days: i64) -> Option<NaiveDate> {
    if days >= 0 {
        date.checked_add_days(Days::new(days.unsigned_abs()))
    } else {
        date.checked_sub_days(Days::new(days.unsigned_abs()))
    }
}

/// hledger's relative periods: `today`, `yesterday`, `tomorrow`, and
/// `this`/`last`/`next` `day`/`week`/`month`/`quarter`/`year` (spaces
/// optional). Weeks start on Monday, as in hledger.
fn relative(word: &str, today: NaiveDate) -> Option<(NaiveDate, NaiveDate)> {
    let (offset, unit) = match word {
        "today" => (0, "day"),
        "yesterday" => (-1, "day"),
        "tomorrow" => (1, "day"),
        _ => [("this", 0), ("last", -1), ("next", 1)]
            .into_iter()
            .find_map(|(prefix, offset)| word.strip_prefix(prefix).map(|unit| (offset, unit)))?,
    };
    let month0 = i32::try_from(today.month0()).ok()?;
    match unit {
        "day" => {
            let day = add_days(today, offset)?;
            Some((day, add_days(day, 1)?))
        }
        "week" => {
            let monday = add_days(today, -i64::from(today.weekday().num_days_from_monday()))?;
            let start = add_days(monday, 7 * offset)?;
            Some((start, add_days(start, 7)?))
        }
        "month" => {
            let step = i32::try_from(offset).ok()?;
            Some((
                first_of_month(today.year(), month0 + step)?,
                first_of_month(today.year(), month0 + step + 1)?,
            ))
        }
        "quarter" => {
            let start = month0 / 3 * 3 + 3 * i32::try_from(offset).ok()?;
            Some((
                first_of_month(today.year(), start)?,
                first_of_month(today.year(), start + 3)?,
            ))
        }
        "year" => {
            let year = today.year() + i32::try_from(offset).ok()?;
            Some((
                NaiveDate::from_ymd_opt(year, 1, 1)?,
                NaiveDate::from_ymd_opt(year + 1, 1, 1)?,
            ))
        }
        _ => None,
    }
}

const PERIOD_FORMS: &str = "use a year (2026), a month (2026-03), a quarter (2026q1), a range \
     (2026-01..2026-04, the end excluded), from 2026-03, to 2026-04, or today, yesterday, \
     this/last week, month, quarter or year";

/// An hledger period expression as dates: the relative words above, or
/// the absolute forms hledger's `date:` query takes (read by the journal
/// parser's own grammar).
pub(crate) fn resolve_period(text: &str, today: NaiveDate) -> Result<Span, ToolError> {
    let trimmed = text.trim();
    let refuse = || {
        ToolError(format!(
            "period \"{trimmed}\" isn't one I can read: {PERIOD_FORMS}"
        ))
    };
    if trimmed.is_empty() || trimmed.len() > 60 {
        return Err(refuse());
    }
    let squashed: String = trimmed.to_ascii_lowercase().split_whitespace().collect();
    if let Some((from, to)) = relative(&squashed, today) {
        return Ok(Span {
            from: Some(from.format("%Y-%m-%d").to_string()),
            to: Some(to.format("%Y-%m-%d").to_string()),
        });
    }
    let (from, to) = ledgeline_core::parse::date_query_bounds(trimmed).ok_or_else(refuse)?;
    Ok(Span { from, to })
}

/// A `YYYY-MM-DD` date, checked.
fn checked_day(field: &str, text: &str) -> Result<String, ToolError> {
    let text = text.trim();
    NaiveDate::parse_from_str(text, "%Y-%m-%d")
        .ok()
        .filter(|_| text.len() == 10)
        .map(|_| text.to_string())
        .ok_or_else(|| ToolError(format!("{field} \"{text}\" is not a YYYY-MM-DD date")))
}

/// The dates a request names: `period`, or `from`/`to` (`to` exclusive).
pub(crate) fn span(
    period: Option<&str>,
    from: Option<&str>,
    to: Option<&str>,
    today: NaiveDate,
) -> Result<Span, ToolError> {
    let (period, from, to) = (opt(period), opt(from), opt(to));
    let span = match period {
        Some(_) if from.is_some() || to.is_some() => {
            return Err(ToolError(
                "give either period or from/to, not both".to_string(),
            ));
        }
        Some(period) => resolve_period(period, today)?,
        None => Span {
            from: from.map(|d| checked_day("from", d)).transpose()?,
            to: to.map(|d| checked_day("to", d)).transpose()?,
        },
    };
    if let (Some(from), Some(to)) = (&span.from, &span.to)
        && from >= to
    {
        return Err(ToolError(format!(
            "the dates are empty: {from} is not before {to} (to is excluded)"
        )));
    }
    Ok(span)
}

// ---------------------------------------------------------------------------
// Shared argument pieces
// ---------------------------------------------------------------------------

/// A string or a list of strings (local models send either), blanks dropped.
fn one_or_many<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<String>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum OneOrMany {
        One(String),
        Many(Vec<String>),
    }
    let all = match Option::<OneOrMany>::deserialize(deserializer)? {
        None => Vec::new(),
        Some(OneOrMany::One(one)) => vec![one],
        Some(OneOrMany::Many(many)) => many,
    };
    Ok(all
        .into_iter()
        .map(|word| word.trim().to_string())
        .filter(|word| !word.is_empty())
        .collect())
}

/// A number as the model sent it: JSON or text (`"$100"`, `"1,250.00"`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub(crate) enum Number {
    Number(serde_json::Number),
    Text(String),
}

impl Number {
    /// Its magnitude.
    fn magnitude(&self, field: &str) -> Result<Dec, ToolError> {
        let text = match self {
            Self::Number(number) => number.to_string(),
            Self::Text(text) => text.clone(),
        };
        let digits: String = text
            .chars()
            .filter(|c| c.is_ascii_digit() || matches!(c, '.' | ',' | '-'))
            .collect();
        Dec::parse(&digits, '.')
            .and_then(Dec::abs)
            .map_err(|_| ToolError(format!("{field} \"{text}\" is not a number")))
    }
}

/// `name` or `name=value` (`name:value` too): the name matched whole, the
/// value as a substring, both ignoring case.
#[derive(Debug, Clone, PartialEq, Eq)]
struct TagWant {
    name: String,
    value: Option<String>,
}

impl TagWant {
    fn parse(text: &str) -> Result<Self, ToolError> {
        let text = text.trim();
        let (name, value) = match text.find(['=', ':']) {
            Some(at) => (&text[..at], Some(text[at + 1..].trim())),
            None => (text, None),
        };
        let name = name.trim();
        if name.is_empty()
            || name.len() > 100
            || name.chars().any(|c| c.is_whitespace() || c.is_control())
            || value.is_some_and(|v| v.len() > 200 || v.chars().any(char::is_control))
        {
            return Err(ToolError(format!(
                "tag \"{text}\" should be a tag name, or name=value"
            )));
        }
        Ok(Self {
            name: name.to_lowercase(),
            value: value.filter(|v| !v.is_empty()).map(str::to_lowercase),
        })
    }

    fn hit(&self, tags: &[(String, String)]) -> bool {
        tags.iter().any(|(name, value)| {
            name.to_lowercase() == self.name
                && self
                    .value
                    .as_ref()
                    .is_none_or(|want| value.to_lowercase().contains(want))
        })
    }

    /// The hledger query term (name anchored, value a substring).
    fn hledger_term(&self) -> String {
        match &self.value {
            None => format!("tag:^{}$", regex_literal(&self.name)),
            Some(value) => format!(
                "tag:^{}$={}",
                regex_literal(&self.name),
                regex_literal(value)
            ),
        }
    }
}

/// A description filter: a case-insensitive substring.
fn description_want(text: Option<&str>) -> Result<Option<String>, ToolError> {
    match text.map(str::trim).filter(|t| !t.is_empty()) {
        None => Ok(None),
        Some(text) if text.len() > 200 || text.chars().any(char::is_control) => Err(ToolError(
            "description should be a few words of the description".to_string(),
        )),
        Some(text) => Ok(Some(text.to_lowercase())),
    }
}

fn opt(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|v| !v.is_empty())
}

/// `a, b, 2026, desc "x"`: what a request asks for, in words.
fn describe_parts(accounts: &[String], dates: [(&str, Option<&str>); 3]) -> Vec<String> {
    let mut parts = Vec::new();
    if !accounts.is_empty() {
        parts.push(accounts.join(", "));
    }
    for (label, value) in dates {
        if let Some(value) = opt(value) {
            parts.push(if label.is_empty() {
                value.to_string()
            } else {
                format!("{label} {value}")
            });
        }
    }
    parts
}

// ---------------------------------------------------------------------------
// transactions
// ---------------------------------------------------------------------------

/// `transactions`' arguments; serialized (absent ones skipped) as a saved
/// report's canonical arguments, so `period = "thisyear"` stays relative.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct TransactionsArgs {
    #[serde(
        default,
        deserialize_with = "one_or_many",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub(crate) account: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    period: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    from: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    to: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    min: Option<Number>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    max: Option<Number>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tag: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    limit: Option<usize>,
}

/// Row order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Order {
    Newest,
    Oldest,
    Largest,
}

/// `transactions`' arguments, checked; everything but the accounts, which
/// need the books.
#[derive(Debug, Clone)]
pub(crate) struct Filter {
    span: Span,
    description: Option<String>,
    tag: Option<TagWant>,
    min: Option<Dec>,
    max: Option<Dec>,
    order: Order,
}

impl TransactionsArgs {
    /// Every check that doesn't need the books.
    pub(crate) fn check(&self, today: NaiveDate) -> Result<Filter, ToolError> {
        let order = match opt(self.sort.as_deref()) {
            None | Some("newest") => Order::Newest,
            Some("oldest") => Order::Oldest,
            Some("largest") => Order::Largest,
            Some(other) => {
                return Err(ToolError(format!(
                    "sort \"{other}\" is not newest/oldest/largest"
                )));
            }
        };
        let min = self.min.as_ref().map(|n| n.magnitude("min")).transpose()?;
        let max = self.max.as_ref().map(|n| n.magnitude("max")).transpose()?;
        if let (Some(min), Some(max)) = (min, max)
            && min > max
        {
            return Err(ToolError("min is more than max".to_string()));
        }
        Ok(Filter {
            span: span(
                self.period.as_deref(),
                self.from.as_deref(),
                self.to.as_deref(),
                today,
            )?,
            description: description_want(self.description.as_deref())?,
            tag: opt(self.tag.as_deref()).map(TagWant::parse).transpose()?,
            min,
            max,
            order,
        })
    }

    /// What it asks for, in words (titles and a saved report's steps).
    pub(crate) fn describe(&self) -> String {
        let mut parts = describe_parts(
            &self.account,
            [
                ("", self.period.as_deref()),
                ("from", self.from.as_deref()),
                ("to", self.to.as_deref()),
            ],
        );
        if let Some(description) = opt(self.description.as_deref()) {
            parts.push(format!("description \"{description}\""));
        }
        if let Some(tag) = opt(self.tag.as_deref()) {
            parts.push(format!("tag {tag}"));
        }
        let amount = |n: &Number| match n {
            Number::Number(n) => n.to_string(),
            Number::Text(t) => t.clone(),
        };
        if let Some(min) = &self.min {
            parts.push(format!("at least {}", amount(min)));
        }
        if let Some(max) = &self.max {
            parts.push(format!("at most {}", amount(max)));
        }
        if parts.is_empty() {
            "all".to_string()
        } else {
            parts.join(", ")
        }
    }
}

/// What a `transactions` search found.
#[derive(Debug, Default)]
struct Found {
    rows: Vec<(Dec, Vec<Cell>)>,
    transactions: usize,
    first: Option<String>,
    last: Option<String>,
    /// The selected postings' sum, when accounts were named.
    total: Option<Mixed>,
    accounts: Vec<String>,
}

fn mixed_of(posting: &ledgeline_core::model::Posting) -> Mixed {
    posting
        .amounts
        .iter()
        .fold(Mixed::default(), |sum, amount| {
            sum.add(&Mixed::single(&amount.commodity.0, amount.quantity))
                .unwrap_or(sum)
        })
}

/// The largest magnitude among a posting's amounts (an amountless posting
/// is zero, as hledger compares it).
fn magnitude(posting: &ledgeline_core::model::Posting) -> Dec {
    posting
        .amounts
        .iter()
        .filter_map(|amount| amount.quantity.abs().ok())
        .max()
        .unwrap_or(Dec::new(0, 0))
}

fn in_range(posting: &ledgeline_core::model::Posting, filter: &Filter) -> bool {
    let quantities: Vec<Dec> = if posting.amounts.is_empty() {
        vec![Dec::new(0, 0)]
    } else {
        posting
            .amounts
            .iter()
            .filter_map(|amount| amount.quantity.abs().ok())
            .collect()
    };
    quantities
        .iter()
        .any(|q| filter.min.is_none_or(|min| *q >= min) && filter.max.is_none_or(|max| *q <= max))
}

/// The postings `selection` and `filter` keep in `journal`. With accounts
/// named, the rows are the matching postings and their sum is the total;
/// without, every posting of each matching transaction.
/// Each declared account's tags, for [`tagged`].
type AccountTags<'j> = BTreeMap<&'j str, &'j [(String, String)]>;

fn account_tags(journal: &Journal) -> AccountTags<'_> {
    journal
        .accounts
        .iter()
        .map(|decl| (decl.name.0.as_str(), decl.tags.as_slice()))
        .collect()
}

/// Whether `posting` of `txn` carries the tag `want`. hledger: a posting has
/// its own tags, its transaction's, and those declared on its account and
/// the account's parents.
fn tagged(
    account_tags: &AccountTags<'_>,
    txn: &ledgeline_core::model::Transaction,
    posting: &ledgeline_core::model::Posting,
    want: &TagWant,
) -> bool {
    want.hit(&posting.tags)
        || want.hit(&txn.tags)
        || std::iter::once(posting.account.0.as_str())
            .chain(
                posting
                    .account
                    .0
                    .match_indices(':')
                    .map(|(at, _)| &posting.account.0[..at]),
            )
            .filter_map(|name| account_tags.get(name))
            .any(|tags| want.hit(tags))
}

/// The date a posting is reported under: its own `date:` tag, else its
/// transaction's — hledger's `postingDate`.
fn posting_date<'a>(
    txn: &'a ledgeline_core::model::Transaction,
    posting: &'a ledgeline_core::model::Posting,
) -> &'a str {
    posting.date.as_deref().unwrap_or(&txn.date)
}

fn find(journal: &Journal, selection: &Selection, filter: &Filter) -> Found {
    let account_tags = account_tags(journal);
    let tagged = |txn: &ledgeline_core::model::Transaction,
                  posting: &ledgeline_core::model::Posting,
                  want: &TagWant| tagged(&account_tags, txn, posting, want);
    let mut found = Found {
        accounts: selection.names(),
        total: (!selection.is_all()).then(Mixed::default),
        ..Found::default()
    };
    for txn in &journal.transactions {
        if filter
            .description
            .as_ref()
            .is_some_and(|want| !txn.description.to_lowercase().contains(want))
        {
            continue;
        }
        // A posting's own `date:` decides its period, as hledger's register
        // (and the desktop's reports) date it — not the transaction's date.
        let in_span =
            |p: &&ledgeline_core::model::Posting| filter.span.contains(posting_date(txn, p));
        let kept: Vec<&ledgeline_core::model::Posting> = txn
            .postings
            .iter()
            .filter(in_span)
            .filter(|p| selection.includes(&p.account.0))
            .filter(|p| filter.tag.as_ref().is_none_or(|want| tagged(txn, p, want)))
            .filter(|p| in_range(p, filter))
            .collect();
        if kept.is_empty() {
            continue;
        }
        found.transactions += 1;
        for posting in &kept {
            let date = posting_date(txn, posting);
            if found.first.as_deref().is_none_or(|first| date < first) {
                found.first = Some(date.to_string());
            }
            if found.last.as_deref().is_none_or(|last| date > last) {
                found.last = Some(date.to_string());
            }
        }
        let rows: Vec<&ledgeline_core::model::Posting> = if selection.is_all() {
            txn.postings.iter().filter(in_span).collect()
        } else {
            kept
        };
        for posting in rows {
            let amount = mixed_of(posting);
            if let Some(total) = &found.total {
                found.total = total.add(&amount);
            }
            found.rows.push((
                magnitude(posting),
                vec![
                    Cell::Int(i64::from(txn.index.0)),
                    Cell::Date(posting_date(txn, posting).to_string()),
                    Cell::Text(txn.description.clone()),
                    Cell::Text(posting.account.0.clone()),
                    if posting.amounts.is_empty() {
                        Cell::Empty
                    } else {
                        Cell::Amount(amount)
                    },
                ],
            ));
        }
    }
    // Journal order is date order within a file, not across files.
    let date = |row: &(Dec, Vec<Cell>)| match &row.1[1] {
        Cell::Date(date) => date.clone(),
        _ => String::new(),
    };
    let index = |row: &(Dec, Vec<Cell>)| match row.1[0] {
        Cell::Int(n) => n,
        _ => 0,
    };
    match filter.order {
        Order::Newest => found
            .rows
            .sort_by(|a, b| date(b).cmp(&date(a)).then(index(b).cmp(&index(a)))),
        Order::Oldest => found
            .rows
            .sort_by(|a, b| date(a).cmp(&date(b)).then(index(a).cmp(&index(b)))),
        Order::Largest => found
            .rows
            .sort_by(|a, b| b.0.cmp(&a.0).then(date(b).cmp(&date(a)))),
    }
    found
}

/// The leading summary line of a `transactions` answer.
fn transactions_lead(found: &Found, span: &Span, styles: &Styles) -> String {
    let accounts = if found.accounts.is_empty() {
        "all accounts".to_string()
    } else {
        format!("accounts {}", listed(&found.accounts, 8))
    };
    if found.transactions == 0 {
        return format!("No transactions match ({accounts}; {}).", span.describe());
    }
    let dates = match (&found.first, &found.last) {
        (Some(first), Some(last)) if first != last => format!("{first} to {last}"),
        (Some(first), _) => format!("on {first}"),
        _ => String::new(),
    };
    let total = match &found.total {
        Some(total) => format!("; total {}", styles.mixed(&total.nonzero())),
        None => "; no total (no account named, and each transaction sums to zero)".to_string(),
    };
    format!(
        "{} transactions, {} postings, {dates}; {accounts}{total}.",
        found.transactions,
        found.rows.len()
    )
}

pub(crate) struct Transactions;

#[async_trait]
impl Tool for Transactions {
    fn name(&self) -> &'static str {
        "transactions"
    }
    fn tier(&self) -> Tier {
        Tier::Read
    }
    fn description(&self) -> &'static str {
        "Find individual transactions, one row per posting (tindex, date, description, account, \
         amount), newest first. Starts with a summary line: count, dates, matched accounts and \
         the total of their postings. All filters optional and combined. account: a name or any \
         part of one (\"groceries\", \"food:dining\"), or a type (expenses, income, assets, \
         liabilities, equity, cash); subaccounts included. Kept as a dataset you can transform \
         and show; tindex is what proposals cite."
    }
    fn schema(&self) -> Json {
        json!({
            "type": "object",
            "properties": {
                "account": {"type": "string", "description": "account name, part of one, or a type"},
                "description": {"type": "string", "description": "words in the description or payee"},
                "period": {"type": "string", "description": "2026, 2026-03, 2026q1, 2026-01..2026-04, lastmonth, thisyear"},
                "from": {"type": "string", "description": "YYYY-MM-DD, included"},
                "to": {"type": "string", "description": "YYYY-MM-DD, excluded"},
                "min": {"type": "number", "description": "smallest amount (absolute value)"},
                "max": {"type": "number", "description": "largest amount (absolute value)"},
                "tag": {"type": "string", "description": "name or name=value"},
                "sort": {"type": "string", "enum": ["newest", "oldest", "largest"]},
                "limit": {"type": "integer", "minimum": 1, "description": "rows to show you (all are kept)"}
            }
        })
    }
    async fn call(&self, ctx: &ToolContext, arguments: Json) -> Result<ToolOutput, ToolError> {
        let request: TransactionsArgs = args(arguments)?;
        let origin = Origin::call(self.name(), &request);
        let filter = request.check(today())?;
        let state = ctx.state.clone();
        let wanted = request.account.clone();
        let span = filter.span.clone();
        let found = blocking(move || {
            let journal = state.snapshot().journal.clone();
            let selection = select(&journal, &wanted)?;
            Ok(find(&journal, &selection, &filter))
        })
        .await?;
        let styles = Styles::of(&ctx.state.snapshot().raw);
        let lead = transactions_lead(&found, &span, &styles);
        let title = format!("transactions: {}", request.describe());
        let shown = request
            .limit
            .unwrap_or(ctx.budget.max_rows)
            .clamp(1, ctx.budget.max_rows);
        let column = |name: &str, kind| Column {
            name: name.to_string(),
            kind,
        };
        Ok(dataset_output_led(
            ctx,
            Table {
                title: title.clone(),
                columns: vec![
                    column("tindex", Kind::Int),
                    column("date", Kind::Date),
                    column("description", Kind::Text),
                    column("account", Kind::Account),
                    column("amount", Kind::Amount),
                ],
                rows: found.rows.into_iter().map(|(_, row)| row).collect(),
                provenance: vec![format!("Transactions: {}", request.describe())],
                command: None,
                origin,
            },
            Some(lead),
            shown,
        ))
    }
}

// ---------------------------------------------------------------------------
// totals
// ---------------------------------------------------------------------------

/// `totals`' arguments, kept like [`TransactionsArgs`].
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct TotalsArgs {
    #[serde(
        default,
        deserialize_with = "one_or_many",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub(crate) accounts: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    period: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    from: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    to: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    interval: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    depth: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tag: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sort_by_amount: Option<bool>,
}

/// `totals`' arguments, checked; the accounts still need the books.
#[derive(Debug, Clone)]
pub(crate) struct TotalsPlan {
    span: Span,
    interval: Option<&'static str>,
    by: &'static str,
    description: Option<String>,
    tag: Option<TagWant>,
}

impl TotalsArgs {
    /// Every check that doesn't need the books.
    pub(crate) fn check(&self, today: NaiveDate) -> Result<TotalsPlan, ToolError> {
        let interval = match opt(self.interval.as_deref()) {
            None | Some("none") => None,
            Some("monthly") => Some("monthly"),
            Some("quarterly") => Some("quarterly"),
            Some("yearly") => Some("yearly"),
            Some(other) => {
                return Err(ToolError(format!(
                    "interval \"{other}\" is not none/monthly/quarterly/yearly"
                )));
            }
        };
        let by = match opt(self.by.as_deref()) {
            None | Some("account") => "account",
            Some("payee") => "payee",
            Some("description") => "description",
            Some(other) => {
                return Err(ToolError(format!(
                    "by \"{other}\" is not account/payee/description"
                )));
            }
        };
        Ok(TotalsPlan {
            span: span(
                self.period.as_deref(),
                self.from.as_deref(),
                self.to.as_deref(),
                today,
            )?,
            interval,
            by,
            description: description_want(self.description.as_deref())?,
            tag: opt(self.tag.as_deref()).map(TagWant::parse).transpose()?,
        })
    }

    /// What it asks for, in words.
    pub(crate) fn describe(&self) -> String {
        let mut parts = describe_parts(
            &self.accounts,
            [
                ("", self.period.as_deref()),
                ("from", self.from.as_deref()),
                ("to", self.to.as_deref()),
            ],
        );
        if let Some(interval) = opt(self.interval.as_deref()).filter(|i| *i != "none") {
            parts.push(interval.to_string());
        }
        if let Some(by) = opt(self.by.as_deref()).filter(|b| *b != "account") {
            parts.push(format!("by {by}"));
        }
        if let Some(description) = opt(self.description.as_deref()) {
            parts.push(format!("description \"{description}\""));
        }
        if let Some(tag) = opt(self.tag.as_deref()) {
            parts.push(format!("tag {tag}"));
        }
        if parts.is_empty() {
            "all accounts".to_string()
        } else {
            parts.join(", ")
        }
    }

    /// The `hledger balance` request for `plan` over `selection`, through
    /// the `hledger` tool's own checks.
    fn hledger_request(&self, plan: &TotalsPlan, selection: &Selection) -> HledgerArgs {
        let mut query = selection.hledger_terms();
        if let Some(description) = &plan.description {
            query.push(format!("desc:{}", regex_literal(description)));
        }
        if let Some(tag) = &plan.tag {
            query.push(tag.hledger_term());
        }
        HledgerArgs {
            command: "balance".to_string(),
            query,
            period: plan.span.period(),
            interval: plan.interval.map(str::to_string),
            depth: self.depth,
            pivot: (plan.by != "account").then(|| plan.by.to_string()),
            sort_by_amount: self.sort_by_amount.filter(|on| *on),
            ..HledgerArgs::default()
        }
    }
}

pub(crate) struct Totals;

#[async_trait]
impl Tool for Totals {
    fn name(&self) -> &'static str {
        "totals"
    }
    fn tier(&self) -> Tier {
        Tier::Read
    }
    fn description(&self) -> &'static str {
        "Sum postings by account (or payee), optionally per month/quarter/year: hledger balance \
         with exact amounts, signed as hledger shows them (income negative). Starts with a \
         summary line: rows, matched accounts, dates and the grand total. accounts: names, \
         parts of names (\"groceries\") or types (expenses, income, assets, liabilities, \
         equity, cash); subaccounts included; omit for all. Kept as a dataset ready for \
         show_chart or transform."
    }
    fn schema(&self) -> Json {
        json!({
            "type": "object",
            "properties": {
                "accounts": {"type": "array", "items": {"type": "string"}, "description": "account names, parts of names, or types"},
                "period": {"type": "string", "description": "2026, 2026-03, 2026q1, 2026-01..2026-04, lastmonth, thisyear"},
                "from": {"type": "string", "description": "YYYY-MM-DD, included"},
                "to": {"type": "string", "description": "YYYY-MM-DD, excluded"},
                "interval": {"type": "string", "enum": ["none", "monthly", "quarterly", "yearly"]},
                "depth": {"type": "integer", "minimum": 1, "description": "roll subaccounts up to this many levels"},
                "by": {"type": "string", "enum": ["account", "payee", "description"]},
                "description": {"type": "string", "description": "only transactions whose description contains this"},
                "tag": {"type": "string", "description": "name or name=value"},
                "sort_by_amount": {"type": "boolean", "description": "largest first"}
            }
        })
    }
    async fn call(&self, ctx: &ToolContext, arguments: Json) -> Result<ToolOutput, ToolError> {
        let request: TotalsArgs = args(arguments)?;
        let origin = Origin::call(self.name(), &request);
        let plan = request.check(today())?;
        let state = ctx.state.clone();
        let wanted = request.accounts.clone();
        let selection = blocking(move || select(&state.snapshot().journal, &wanted)).await?;
        let (shown, mut columns, rows, total) = if cfg!(feature = "external-tools") {
            let (_, _, argv) = hledger_argv(&request.hledger_request(&plan, &selection))?;
            let shown = format!("hledger {}", argv.join(" "));
            let stdout = run_hledger(ctx, argv, true).await?;
            let parsed: Json = serde_json::from_str(&stdout)
                .map_err(|_| ToolError("hledger's answer could not be read".to_string()))?;
            let (columns, rows) = datasets::from_hledger_json("balance", &parsed)
                .ok_or_else(|| ToolError("hledger's answer had an unexpected shape".to_string()))?;
            (shown, columns, rows, datasets::balance_total(&parsed))
        } else {
            // No hledger here (the iOS app): the same sums, from the books in memory.
            let state = ctx.state.clone();
            let (plan, depth, sort) = (
                plan.clone(),
                request.depth,
                request.sort_by_amount == Some(true),
            );
            let selection = selection.clone();
            let (columns, rows, total) = blocking(move || {
                native_totals::totals(&state.snapshot().journal, &plan, &selection, depth, sort)
            })
            .await?;
            (
                format!("totals {}", request.describe()),
                columns,
                rows,
                Some(total),
            )
        };
        if plan.by != "account"
            && let Some(first) = columns.first_mut()
        {
            *first = Column {
                name: plan.by.to_string(),
                kind: Kind::Text,
            };
        }
        let styles = Styles::of(&ctx.state.snapshot().raw);
        let accounts = if selection.is_all() {
            "all accounts".to_string()
        } else {
            format!("accounts {}", listed(&selection.names(), 8))
        };
        let total = total.map_or_else(|| "?".to_string(), |total| styles.mixed(&total.nonzero()));
        let lead = format!(
            "{} rows by {}{}; {accounts}; {}; grand total {total}.",
            rows.len(),
            plan.by,
            plan.interval
                .map(|interval| format!(", {interval}"))
                .unwrap_or_default(),
            plan.span.describe(),
        );
        Ok(dataset_output_led(
            ctx,
            Table {
                title: format!("totals: {}", request.describe()),
                columns,
                rows,
                provenance: vec![shown.clone()],
                command: Some(shown),
                origin,
            },
            Some(lead),
            ctx.budget.max_rows,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn journal(text: &str) -> Journal {
        ledgeline_core::parse_journal(text, "test").expect("parsed")
    }

    const BOOKS: &str = "\
account expenses:food:groceries  ; type: X
account gastos:ocio  ; type: X
account assets:checking  ; type: C
account assets:checking:fees  ; type: X

2026-01-05 Whole Harvest  ; project: kitchen
    expenses:food:groceries   $120.50
    assets:checking

2026-02-07 Corner Market
    expenses:food:groceries    $80.25
    assets:checking

2026-02-09 Cafe
    expenses:food:dining       $14.00
    liabilities:card

2026-03-01 Cinema
    gastos:ocio                $20.00
    assets:checking

2026-03-02 Bank
    assets:checking:fees        $2.00
    assets:checking
";

    fn day(text: &str) -> NaiveDate {
        NaiveDate::parse_from_str(text, "%Y-%m-%d").expect("date")
    }

    fn names() -> BTreeSet<String> {
        account_names(&journal(BOOKS))
    }

    #[test]
    fn fragments_match_whole_names_then_segments_then_substrings() {
        let names = names();
        assert_eq!(
            match_fragment(&names, "Expenses:Food:Groceries"),
            Ok(vec!["expenses:food:groceries".to_string()])
        );
        assert_eq!(
            match_fragment(&names, "groceries"),
            Ok(vec!["expenses:food:groceries".to_string()])
        );
        assert_eq!(
            match_fragment(&names, "food"),
            Ok(vec!["expenses:food".to_string()]),
            "the parent, which includes its subaccounts"
        );
        assert_eq!(
            match_fragment(&names, "grocer"),
            Ok(vec!["expenses:food:groceries".to_string()]),
            "a substring when no segment matches"
        );
        assert_eq!(
            match_fragment(&names, "o"),
            Ok(vec!["expenses:food".to_string(), "gastos".to_string()]),
            "unrelated matches are all kept"
        );
        let near = match_fragment(&names, "grocries").expect_err("no match");
        assert_eq!(near[0], "expenses:food:groceries", "{near:?}");
    }

    #[test]
    fn types_select_by_declared_type_not_by_name() {
        let books = journal(BOOKS);
        let expenses = select(&books, &["expenses".to_string()]).expect("typed");
        assert!(expenses.includes("gastos:ocio"), "declared type X");
        assert!(expenses.includes("expenses:food:dining"));
        assert!(expenses.includes("assets:checking:fees"));
        assert!(!expenses.includes("assets:checking"));
        let assets = select(&books, &["Assets".to_string()]).expect("typed");
        assert!(assets.includes("assets:checking"));
        assert!(
            !assets.includes("assets:checking:fees"),
            "a subaccount of another type is left out"
        );
        assert_eq!(
            assets.hledger_terms(),
            vec!["acct:^assets$", "acct:^assets:checking$"],
            "parents with a foreign child are exact"
        );
        let error = select(&books, &["nothing".to_string(), "food".to_string()])
            .expect_err("one is unknown");
        assert!(
            error.0.starts_with("no account matches \"nothing\""),
            "{error}"
        );
        assert!(select(&books, &[]).expect("all").is_all());
    }

    #[test]
    fn account_terms_are_anchored_and_escaped() {
        let selection = Selection {
            roots: ["expenses:a.b (x)".to_string()].into(),
            exact: BTreeSet::new(),
        };
        assert_eq!(
            selection.hledger_terms(),
            vec![
                "acct:^expenses:a\\.b \\(x\\)$",
                "acct:^expenses:a\\.b \\(x\\):"
            ]
        );
        let terms = super::super::books::query_terms(&selection.hledger_terms());
        assert!(terms.is_ok(), "none can be a flag");
    }

    #[test]
    fn periods_are_read_or_refused() {
        let today = day("2026-11-28");
        let read = |text: &str| {
            let span = resolve_period(text, today).expect(text);
            (span.from.unwrap_or_default(), span.to.unwrap_or_default())
        };
        assert_eq!(read("2024"), ("2024-01-01".into(), "2025-01-01".into()));
        assert_eq!(read("2024-03"), ("2024-03-01".into(), "2024-04-01".into()));
        assert_eq!(read("2024Q4"), ("2024-10-01".into(), "2025-01-01".into()));
        assert_eq!(
            read("2026-01..2026-04"),
            ("2026-01-01".into(), "2026-04-01".into())
        );
        assert_eq!(
            read("lastmonth"),
            ("2026-10-01".into(), "2026-11-01".into())
        );
        assert_eq!(
            read("this year"),
            ("2026-01-01".into(), "2027-01-01".into())
        );
        assert_eq!(read("lastyear"), ("2025-01-01".into(), "2026-01-01".into()));
        assert_eq!(
            read("thisquarter"),
            ("2026-10-01".into(), "2027-01-01".into())
        );
        assert_eq!(
            read("lastquarter"),
            ("2026-07-01".into(), "2026-10-01".into())
        );
        assert_eq!(read("thisweek"), ("2026-11-23".into(), "2026-11-30".into()));
        assert_eq!(
            read("yesterday"),
            ("2026-11-27".into(), "2026-11-28".into())
        );
        let january = resolve_period("lastmonth", day("2026-01-15")).expect("read");
        assert_eq!(january.from.as_deref(), Some("2025-12-01"));
        assert_eq!(
            resolve_period("from 2026-03", today).expect("open").to,
            None
        );
        for bad in ["", "soon", "2026; rm -rf", "-f x", "last 3 months", "26-01"] {
            assert!(resolve_period(bad, today).is_err(), "{bad}");
        }
    }

    #[test]
    fn dates_are_checked() {
        let today = day("2026-11-28");
        assert_eq!(
            span(None, Some("2026-01-01"), Some("2026-02-01"), today).expect("ok"),
            Span {
                from: Some("2026-01-01".into()),
                to: Some("2026-02-01".into())
            }
        );
        assert!(span(Some("2026"), Some("2026-01-01"), None, today).is_err());
        assert!(span(None, Some("2026-1-1"), None, today).is_err());
        assert!(span(None, Some("2026-02-30"), None, today).is_err());
        assert!(span(None, Some("2026-02-01"), Some("2026-02-01"), today).is_err());
        assert_eq!(
            span(None, None, Some("2026-04-01"), today)
                .expect("ok")
                .describe(),
            "through 2026-03-31"
        );
    }

    fn found(arguments: Json) -> (Found, Span) {
        let request: TransactionsArgs = args(arguments).expect("args");
        let filter = request.check(day("2026-11-28")).expect("checked");
        let books = journal(BOOKS);
        let selection = select(&books, &request.account).expect("selected");
        let span = filter.span.clone();
        (find(&books, &selection, &filter), span)
    }

    #[test]
    fn transactions_filter_sum_and_lead() {
        let (food, span) = found(json!({"account": "food", "period": "2026"}));
        assert_eq!(food.transactions, 3);
        assert_eq!(food.rows.len(), 3, "only the food postings");
        assert_eq!(food.total, Some(Mixed::single("$", Dec::new(21_475, 2))));
        assert_eq!(
            transactions_lead(&food, &span, &Styles::none()),
            "3 transactions, 3 postings, 2026-01-05 to 2026-02-09; accounts expenses:food; \
             total 214.75 $."
        );
        assert_eq!(
            food.rows[0].1[1],
            Cell::Date("2026-02-09".into()),
            "newest first"
        );

        let (largest, _) =
            found(json!({"account": ["groceries"], "sort": "largest", "min": "$100"}));
        assert_eq!(largest.rows.len(), 1);
        assert_eq!(largest.rows[0].1[2], Cell::Text("Whole Harvest".into()));

        let (tagged, _) = found(json!({"tag": "Project=kit"}));
        assert_eq!(tagged.transactions, 1);
        assert_eq!(tagged.rows.len(), 2, "no account: every posting");
        assert_eq!(tagged.total, None);

        let (described, span) = found(json!({"description": "corner", "to": "2026-02-07"}));
        assert_eq!(described.transactions, 0, "to is excluded");
        assert_eq!(
            transactions_lead(&described, &span, &Styles::none()),
            "No transactions match (all accounts; through 2026-02-06)."
        );
    }

    /// A posting with its own `date:` is found in, and dated by, ITS period,
    /// as hledger's register shows it.
    #[test]
    fn a_posting_date_decides_what_a_period_finds() {
        let books = journal(
            "2026-01-30 Card payment\n    liabilities:card  $50.00  ; date: 2026-02-02\n    assets:checking\n",
        );
        let find_in = |arguments: Json| {
            let request: TransactionsArgs = args(arguments).expect("args");
            let filter = request.check(day("2026-11-28")).expect("checked");
            let selection = select(&books, &request.account).expect("selected");
            find(&books, &selection, &filter)
        };
        let february =
            find_in(json!({"account": "liabilities", "from": "2026-02-01", "to": "2026-03-01"}));
        assert_eq!(february.transactions, 1);
        assert_eq!(february.rows[0].1[1], Cell::Date("2026-02-02".into()));
        assert_eq!(february.first.as_deref(), Some("2026-02-02"));
        let january =
            find_in(json!({"account": "liabilities", "from": "2026-01-01", "to": "2026-02-01"}));
        assert_eq!(january.transactions, 0);
        // The checking leg has no date of its own: it stays in January.
        let checking =
            find_in(json!({"account": "checking", "from": "2026-01-01", "to": "2026-02-01"}));
        assert_eq!(checking.transactions, 1);
    }

    #[test]
    fn transaction_arguments_are_checked_before_the_books() {
        let check = |arguments: Json| {
            args::<TransactionsArgs>(arguments).and_then(|r| r.check(day("2026-11-28")).map(|_| ()))
        };
        assert!(check(json!({"account": "x", "sort": "largest", "limit": 3})).is_ok());
        for bad in [
            json!({"query": "acct:food"}),
            json!({"sort": "random"}),
            json!({"min": "lots"}),
            json!({"min": 10, "max": 5}),
            json!({"tag": "two words"}),
            json!({"period": "whenever"}),
        ] {
            assert!(check(bad.clone()).is_err(), "{bad}");
        }
    }

    #[test]
    fn totals_become_a_checked_hledger_balance() {
        let request: TotalsArgs = args(json!({
            "accounts": "groceries",
            "period": "2026q1",
            "interval": "monthly",
            "by": "payee",
            "description": "whole harvest",
            "tag": "project",
            "sort_by_amount": true
        }))
        .expect("args");
        let plan = request.check(day("2026-11-28")).expect("checked");
        let selection = select(&journal(BOOKS), &request.accounts).expect("selected");
        let (command, json, argv) =
            hledger_argv(&request.hledger_request(&plan, &selection)).expect("allowed");
        assert_eq!((command, json), ("balance", true));
        assert_eq!(
            argv,
            vec![
                "balance",
                "acct:^expenses:food:groceries$",
                "acct:^expenses:food:groceries:",
                "desc:whole harvest",
                "tag:^project$",
                "-p",
                "from 2026-01-01 to 2026-04-01",
                "-M",
                "--pivot=payee",
                "-S"
            ]
        );
        assert_eq!(
            request.describe(),
            "groceries, 2026q1, monthly, by payee, description \"whole harvest\", tag project"
        );
        for bad in [
            json!({"interval": "hourly"}),
            json!({"by": "tag"}),
            json!({"command": "add"}),
        ] {
            let checked = args::<TotalsArgs>(bad.clone()).and_then(|r| r.check(day("2026-11-28")));
            assert!(checked.is_err(), "{bad}");
        }
    }

    #[test]
    fn unmatched_words_are_named() {
        let books = journal(BOOKS);
        assert_eq!(
            unmatched(
                &books,
                &["groceries".into(), "travel".into(), "income".into()]
            ),
            vec!["travel".to_string(), "income".to_string()],
            "no account has the revenue type here"
        );
    }
}
