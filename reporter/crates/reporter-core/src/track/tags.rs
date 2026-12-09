//! The tag index (plan 57 §6): per account, the tag names its postings
//! carry and each name's values, ranked by recency (the latest date used),
//! then frequency, then name. The Track area offers them as chips, and a
//! tracker's `tags:` account tag picks which names show; pivot pickers read
//! the same index. Pure and iOS-safe: one pass over a parsed journal.
//!
//! A posting's tags here are its own and its transaction's (hledger's
//! `ptags` without the inherited account tags, which say what the account
//! is, not what happened). Hidden tags (`_…`), the posting-date tags
//! (`date`, `date2`) and timedot's letter tag (`t`) are left out.

use std::collections::{BTreeMap, HashMap};

use ledgeline_core::model::Journal;

use super::model::{Tracker, posting_date};

/// One value of a tag.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagValue {
    /// The value (may be empty: a bare `tag:`).
    pub value: String,
    /// The latest date it was used.
    pub last_used: String,
    /// How many postings carry it.
    pub count: usize,
}

/// One tag name and its values, ranked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagName {
    /// The name.
    pub name: String,
    /// The latest date it was used.
    pub last_used: String,
    /// How many postings carry it.
    pub count: usize,
    /// Its values, most recent first, then most used, then by value.
    pub values: Vec<TagValue>,
}

/// The tags of one account's postings, ranked.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AccountTags {
    /// Tag names, most recent first, then most used, then by name.
    pub names: Vec<TagName>,
}

impl AccountTags {
    /// The name `name`.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&TagName> {
        self.names.iter().find(|t| t.name == name)
    }
}

/// Tags per account.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TagIndex {
    accounts: BTreeMap<String, AccountTags>,
}

/// Tags no chip should offer.
fn is_hidden(name: &str) -> bool {
    name.starts_with('_') || matches!(name, "date" | "date2" | "t")
}

#[derive(Default)]
struct Tally {
    last: String,
    count: usize,
}

impl Tally {
    fn note(&mut self, date: &str) {
        self.count += 1;
        if date > self.last.as_str() {
            self.last = date.to_string();
        }
    }
}

impl TagIndex {
    /// The index of `journal`'s postings (journal and time files).
    #[must_use]
    pub fn build(journal: &Journal) -> Self {
        // account → name → (tally, value → tally)
        type Values = HashMap<String, Tally>;
        let mut raw: HashMap<String, HashMap<String, (Tally, Values)>> = HashMap::new();
        for txn in journal
            .transactions
            .iter()
            .chain(&journal.time_transactions)
        {
            for posting in txn.postings.iter().filter(|p| p.generated.is_none()) {
                let date = posting_date(txn, posting);
                let names = raw.entry(posting.account.to_string()).or_default();
                let mut seen: Vec<(&str, &str)> = Vec::new();
                for (name, value) in posting.tags.iter().chain(&txn.tags) {
                    let value = value.trim();
                    if is_hidden(name) || seen.contains(&(name.as_str(), value)) {
                        continue;
                    }
                    seen.push((name, value));
                    let (tally, values) = names.entry(name.clone()).or_default();
                    // A name counts once per posting, however many values.
                    if !seen[..seen.len() - 1].iter().any(|(n, _)| *n == name) {
                        tally.note(date);
                    }
                    values.entry(value.to_string()).or_default().note(date);
                }
            }
        }
        let accounts = raw
            .into_iter()
            .filter(|(_, names)| !names.is_empty())
            .map(|(account, names)| {
                let mut names: Vec<TagName> = names
                    .into_iter()
                    .map(|(name, (tally, values))| {
                        let mut values: Vec<TagValue> = values
                            .into_iter()
                            .map(|(value, t)| TagValue {
                                value,
                                last_used: t.last,
                                count: t.count,
                            })
                            .collect();
                        values.sort_by(|a, b| {
                            b.last_used
                                .cmp(&a.last_used)
                                .then(b.count.cmp(&a.count))
                                .then(a.value.cmp(&b.value))
                        });
                        TagName {
                            name,
                            last_used: tally.last,
                            count: tally.count,
                            values,
                        }
                    })
                    .collect();
                names.sort_by(|a, b| {
                    b.last_used
                        .cmp(&a.last_used)
                        .then(b.count.cmp(&a.count))
                        .then(a.name.cmp(&b.name))
                });
                (account, AccountTags { names })
            })
            .collect();
        Self { accounts }
    }

    /// The tags of postings to exactly `account`.
    #[must_use]
    pub fn account(&self, account: &str) -> Option<&AccountTags> {
        self.accounts.get(account)
    }

    /// Every account the index holds, sorted.
    pub fn accounts(&self) -> impl Iterator<Item = (&str, &AccountTags)> {
        self.accounts.iter().map(|(a, t)| (a.as_str(), t))
    }

    /// The chips to show for `tracker`: the names its `tags:` lists, in that
    /// order (a listed name not used yet shows with no values); every used
    /// name, ranked, when it lists none.
    #[must_use]
    pub fn chips(&self, tracker: &Tracker) -> Vec<TagName> {
        let used = self.account(&tracker.account);
        if tracker.chips.is_empty() {
            return used.map(|t| t.names.clone()).unwrap_or_default();
        }
        tracker
            .chips
            .iter()
            .map(|name| {
                used.and_then(|t| t.get(name))
                    .cloned()
                    .unwrap_or_else(|| TagName {
                        name: name.clone(),
                        last_used: String::new(),
                        count: 0,
                        values: Vec::new(),
                    })
            })
            .collect()
    }
}
