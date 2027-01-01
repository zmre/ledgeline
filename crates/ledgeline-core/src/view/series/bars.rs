//! The chart's money by payee, or by the values of a tag.
//!
//! Every posting the account chart counts is in exactly one bar, so the bars
//! and what is folded under them add up to the total beside the chart. A
//! refund takes from its payee's bar, which can end up below zero.
//!
//! Names that differ only in letter case or spacing are one bar, spelled the
//! way that is written most. [`Grouping::similar`] also joins payees that are
//! alike once numbers and punctuation are set aside ([`similarity_key`]).
//!
//! A posting has the value of a tag that is nearest to it: its own, else its
//! transaction's, else its account's or the nearest account above, else its
//! commodity's. Money without the tag has a bar too, one with no name.

use super::{
    Categories, ChartMode, ChartSpec, JournalView, add, chart_includes, display_qty,
    ranked_accounts, style_for, to_number,
};
use crate::decimal::Dec;
use crate::display::{MAX_DISPLAY_DECIMALS, format_amount};
use crate::model::{Posting, Transaction};
use crate::reports::insights::{most_frequent_spelling, payee_key, payee_spelling};
use crate::reports::subscriptions::payee_of;
use crate::review::similarity_key;
use crate::suggest::is_bookkeeping;
use crate::view::filter::JournalFilter;
use crate::wire::{DeclaredTags, inherited_tag_maps, inherited_tags};
use serde::Serialize;
use std::collections::{BTreeMap, HashMap};

/// The most tags a chart offers to group by.
const OFFERED_TAGS: usize = 5;

/// What a chart's money is grouped by.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GroupBy {
    /// Accounts, until a filter leaves one group of them: then payees, as the
    /// pie would be a single slice.
    Auto,
    /// Accounts.
    Account,
    /// Payees.
    Payee,
    /// The values of the tag with this name.
    Tag(String),
}

impl GroupBy {
    /// Read `auto`, `account`, `payee` or `tag:NAME`.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "auto" => Some(Self::Auto),
            "account" => Some(Self::Account),
            "payee" => Some(Self::Payee),
            _ => text
                .strip_prefix("tag:")
                .filter(|name| !name.is_empty())
                .map(|name| Self::Tag(name.to_string())),
        }
    }
}

/// How a chart groups its money.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Grouping {
    /// By what.
    pub by: GroupBy,
    /// Payees that are alike count as one.
    pub similar: bool,
}

/// An amount of the charted commodity.
#[derive(Debug, Clone, Serialize)]
struct Figure {
    /// Display-sign-adjusted (display boundary: a double).
    value: f64,
    /// The exact amount, formatted.
    formatted: String,
}

/// One bar.
#[derive(Debug, Clone, Serialize)]
struct Bar {
    /// `None` for the money with no payee or without the tag, and empty for a
    /// tag with no value.
    name: Option<String>,
    #[serde(flatten)]
    figure: Figure,
    /// How many transactions it is of.
    transactions: usize,
}

/// The bars past the longest, as one.
#[derive(Debug, Clone, Serialize)]
struct Other {
    /// How many it stands for.
    count: usize,
    #[serde(flatten)]
    figure: Figure,
}

/// The money by payee or tag, longest bar first.
#[derive(Debug, Clone, Serialize)]
pub struct Bars {
    /// `payee`, or `tag:NAME`.
    by: String,
    /// All of it.
    total: Figure,
    rows: Vec<Bar>,
    #[serde(skip_serializing_if = "Option::is_none")]
    other: Option<Other>,
    /// The bars `other` stands for, longest first.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    rest: Vec<Bar>,
}

/// One bar while it is added up.
struct Group<'a> {
    named: bool,
    sum: Dec,
    transactions: usize,
    /// The transaction last counted: postings come a transaction at a time.
    last: Option<&'a Transaction>,
    /// How many transactions spell it each way.
    spellings: HashMap<&'a str, usize>,
}

/// The tags `posting` has, nearest first.
fn tags_of<'a>(
    txn: &'a Transaction,
    posting: &'a Posting,
    declared: &'a (DeclaredTags<'a>, DeclaredTags<'a>),
) -> impl Iterator<Item = &'a (String, String)> {
    posting
        .tags
        .iter()
        .chain(&txn.tags)
        .chain(inherited_tags(posting, &declared.0, &declared.1))
}

/// Which bars to draw instead of the accounts, if any.
pub(super) fn bars_for(
    view: JournalView<'_>,
    positions: &[u32],
    filter: &JournalFilter,
    spec: &ChartSpec,
    mode: ChartMode,
    grouping: &Grouping,
) -> Option<Bars> {
    let bars = |by: &GroupBy| Some(bars(view, positions, filter, spec, by, grouping.similar));
    match &grouping.by {
        GroupBy::Account => None,
        by @ (GroupBy::Payee | GroupBy::Tag(_)) => bars(by),
        // A line of one account still says when.
        GroupBy::Auto => {
            let one_group = mode == ChartMode::Pie
                && (filter.is_selective() || !filter.accounts.is_empty())
                && ranked_accounts(view, positions, filter, spec).len() == 1;
            one_group.then(|| bars(&GroupBy::Payee)).flatten()
        }
    }
}

fn bars(
    view: JournalView<'_>,
    positions: &[u32],
    filter: &JournalFilter,
    spec: &ChartSpec,
    by: &GroupBy,
    similar: bool,
) -> Bars {
    let conventions = view.conventions(&spec.commodity);
    let declared = inherited_tag_maps(view.journal);
    let mut categories = Categories::new(view.classes);
    let mut groups: Vec<Group<'_>> = Vec::new();
    // A name as it is written is folded once, however many postings have it.
    let mut by_text: HashMap<Option<&str>, usize> = HashMap::new();
    let mut by_key: HashMap<Option<String>, usize> = HashMap::new();
    for reading in view.postings(positions, filter) {
        if !chart_includes(&reading, spec, &mut categories) {
            continue;
        }
        let (txn, posting) = (reading.txn, reading.posting);
        let mut amounts = reading
            .amounts
            .iter()
            .filter(|amount| amount.commodity.0 == spec.commodity)
            .peekable();
        if amounts.peek().is_none() {
            continue;
        }
        let text = match by {
            GroupBy::Tag(name) => tags_of(txn, posting, &declared)
                .find(|(own, _)| own == name)
                .map(|(_, value)| value.as_str()),
            _ => Some(payee_of(&txn.description)).filter(|payee| !payee.is_empty()),
        };
        let at = *by_text.entry(text).or_insert_with(|| {
            let key = text.map(|text| match by {
                GroupBy::Payee if similar => {
                    similarity_key(text).unwrap_or_else(|| payee_key(text))
                }
                _ => payee_key(text),
            });
            *by_key.entry(key).or_insert_with(|| {
                groups.push(Group {
                    named: text.is_some(),
                    sum: Dec::zero(),
                    transactions: 0,
                    last: None,
                    spellings: HashMap::new(),
                });
                groups.len() - 1
            })
        });
        let group = &mut groups[at];
        let category = categories.of(&posting.account.0);
        for amount in amounts {
            group.sum = add(
                group.sum,
                display_qty(amount.quantity, category, conventions),
            );
        }
        if !group.last.is_some_and(|last| std::ptr::eq(last, txn)) {
            group.last = Some(txn);
            group.transactions += 1;
            if let Some(text) = text {
                *group.spellings.entry(text).or_default() += 1;
            }
        }
    }

    let style = style_for(view, positions, filter, &spec.commodity);
    let figure = |sum: Dec| Figure {
        value: to_number(sum),
        formatted: format_amount(&spec.commodity, sum, &style, MAX_DISPLAY_DECIMALS),
    };
    let sum_of = |rows: &[(Dec, Bar)]| {
        rows.iter()
            .fold(Dec::zero(), |total, (sum, _)| add(total, *sum))
    };
    let mut rows: Vec<(Dec, Bar)> = groups
        .into_iter()
        .filter(|group| !group.sum.is_zero())
        .map(|group| {
            let bar = Bar {
                name: group.named.then(|| most_written(&group.spellings)),
                figure: figure(group.sum),
                transactions: group.transactions,
            };
            (group.sum, bar)
        })
        .collect();
    let length = |sum: Dec| sum.abs().unwrap_or(sum);
    rows.sort_by(|(a_sum, a), (b_sum, b)| {
        length(*b_sum)
            .cmp(&length(*a_sum))
            .then_with(|| a.name.cmp(&b.name))
    });
    let total = figure(sum_of(&rows));
    let max = spec.max.max(1);
    let rest = if rows.len() > max {
        rows.split_off(max - 1)
    } else {
        Vec::new()
    };
    let bars = |rows: Vec<(Dec, Bar)>| rows.into_iter().map(|(_, bar)| bar).collect();
    Bars {
        by: match by {
            GroupBy::Tag(name) => format!("tag:{name}"),
            _ => "payee".to_string(),
        },
        total,
        other: (!rest.is_empty()).then(|| Other {
            count: rest.len(),
            figure: figure(sum_of(&rest)),
        }),
        rows: bars(rows),
        rest: bars(rest),
    }
}

/// The spelling most transactions use, spaces tidied.
fn most_written(spellings: &HashMap<&str, usize>) -> String {
    let mut tidied: BTreeMap<String, usize> = BTreeMap::new();
    for (text, uses) in spellings {
        *tidied.entry(payee_spelling(text)).or_default() += uses;
    }
    most_frequent_spelling(&tidied)
        .unwrap_or_default()
        .to_string()
}

/// What is known of a tag while the money is read.
struct Tagged<'a> {
    money: Dec,
    /// The first value met, and whether there is another.
    value: Option<&'a str>,
    several: bool,
}

/// The tags worth grouping this chart's money by, the one on most of it first:
/// those with two values or more that at least half of the money has. The app's
/// own and hledger's are never among them ([`is_bookkeeping`]).
pub(super) fn tags_offered(
    view: JournalView<'_>,
    positions: &[u32],
    filter: &JournalFilter,
    spec: &ChartSpec,
) -> Vec<String> {
    let declared = inherited_tag_maps(view.journal);
    let mut categories = Categories::new(view.classes);
    let mut all = Dec::zero();
    // `None` for a tag that is never offered.
    let mut tags: HashMap<&str, Option<Tagged<'_>>> = HashMap::new();
    let mut met: Vec<&str> = Vec::new();
    for reading in view.postings(positions, filter) {
        if !chart_includes(&reading, spec, &mut categories) {
            continue;
        }
        let money = reading
            .amounts
            .iter()
            .filter(|amount| amount.commodity.0 == spec.commodity)
            .fold(Dec::zero(), |sum, amount| {
                add(sum, amount.quantity.abs().unwrap_or(amount.quantity))
            });
        if money.is_zero() {
            continue;
        }
        all = add(all, money);
        met.clear();
        for (name, value) in tags_of(reading.txn, reading.posting, &declared) {
            if met.contains(&name.as_str()) {
                continue;
            }
            met.push(name);
            let tag = tags.entry(name).or_insert_with(|| {
                (!is_bookkeeping(name)).then(|| Tagged {
                    money: Dec::zero(),
                    value: None,
                    several: false,
                })
            });
            let Some(tag) = tag else {
                continue;
            };
            tag.money = add(tag.money, money);
            match tag.value {
                None if !value.trim().is_empty() => tag.value = Some(value),
                Some(first) if !tag.several && first != value && !value.trim().is_empty() => {
                    tag.several = payee_key(first) != payee_key(value);
                }
                _ => {}
            }
        }
    }
    let mut offered: Vec<(Dec, &str)> = tags
        .into_iter()
        .filter_map(|(name, tag)| Some((name, tag?)))
        .filter(|(_, tag)| tag.several && add(tag.money, tag.money) >= all)
        .map(|(name, tag)| (tag.money, name))
        .collect();
    offered.sort_by(|(a_money, a), (b_money, b)| b_money.cmp(a_money).then_with(|| a.cmp(b)));
    offered
        .into_iter()
        .take(OFFERED_TAGS)
        .map(|(_, name)| name.to_string())
        .collect()
}
