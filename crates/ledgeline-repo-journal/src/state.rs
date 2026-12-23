//! The journal is the state: everything a run needs to know
//! about what's already recorded is read back out of the file through
//! `ledgeline_core`'s parser, from tags and postings.

use std::collections::{HashMap, HashSet};

use chrono::NaiveDate;
use ledgeline_core::model::{Journal, Transaction};

use crate::error::{Error, Result};
use crate::model::{ItemKind, Social, TrafficKind};

/// An account's running total and the last date posted to it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AccountState {
    pub balance: i64,
    pub last: NaiveDate,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct State {
    /// Commits already recorded (`hash:` tags).
    pub hashes: HashSet<String>,
    /// How many timeline events each issue/PR has recorded.
    pub item_events: HashMap<(ItemKind, u64), usize>,
    /// The latest date of any issue/PR transaction.
    pub last_item_date: Option<NaiveDate>,
    /// Per-user net of stars, forks and watchers.
    pub members: HashMap<Social, HashMap<String, i64>>,
    /// Traffic days already recorded.
    pub traffic_days: HashSet<(TrafficKind, NaiveDate)>,
    /// Every account's balance and last date (full account names).
    pub accounts: HashMap<String, AccountState>,
    /// Declared accounts (full names).
    pub declared: HashSet<String>,
    /// Declared commodities (`commodity` directives), by symbol.
    pub declared_commodities: HashSet<String>,
    /// Releases already marked (`release:` tag of an `event:released`).
    pub releases: HashSet<String>,
    /// Per release tag, the latest date downloads were recorded for it.
    pub release_downloads: HashMap<String, NaiveDate>,
    /// Per asset id, the downloads recorded so far (postings tagged
    /// `asset:ID`).
    pub asset_downloads: HashMap<u64, i64>,
    /// Per crate, the days of crates.io downloads recorded. A crate with a
    /// baseline but no day yet is present with no days: its baseline is
    /// dated on a day crates.io may still report later.
    pub crate_days: HashMap<String, HashSet<NaiveDate>>,
    /// Per crate, every crates.io download recorded, baselines included.
    pub crate_downloads: HashMap<String, i64>,
}

pub(crate) fn tag<'a>(tx: &'a Transaction, name: &str) -> Option<&'a str> {
    tx.tags
        .iter()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.trim())
}

/// `YYYY-MM-DD`, also accepting hledger's `/` and `.` separators.
pub fn parse_date(s: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(&s.trim().replace(['/', '.'], "-"), "%Y-%m-%d").ok()
}

fn quantity(q: &ledgeline_core::decimal::Dec) -> i64 {
    let scale = 10i128.pow(q.places);
    i64::try_from(q.mantissa / scale).unwrap_or(0)
}

impl State {
    /// Read the recorded state of `journal`, whose accounts live under
    /// `prefix`.
    pub fn from_journal(journal: &Journal, prefix: &str) -> State {
        let member_accounts: Vec<(String, Social)> = Social::ALL
            .iter()
            .map(|s| (format!("{prefix}:{}", s.account()), *s))
            .collect();
        let mut state = State {
            declared: journal.accounts.iter().map(|a| a.name.0.clone()).collect(),
            // A symbol-only `commodity X` declares no style; one with tags is
            // still listed among the tagged ones.
            declared_commodities: journal
                .commodity_styles
                .iter()
                .map(|(c, _)| &c.0)
                .chain(journal.commodity_tags.iter().map(|(c, _)| &c.0))
                .cloned()
                .collect(),
            ..State::default()
        };
        for tx in &journal.transactions {
            let Some(tx_date) = parse_date(&tx.date) else {
                continue;
            };
            if let Some(hash) = tag(tx, "hash") {
                state.hashes.insert(hash.to_string());
            }
            let event = tag(tx, "event");
            for kind in [ItemKind::Issue, ItemKind::Pr] {
                if let Some(number) = tag(tx, kind.tag()).and_then(|n| n.parse().ok()) {
                    state.last_item_date = state.last_item_date.max(Some(tx_date));
                    if event.is_some() {
                        *state.item_events.entry((kind, number)).or_default() += 1;
                    }
                }
            }
            if let Some(kind) = TrafficKind::ALL
                .into_iter()
                .find(|k| event == Some(k.endpoint()))
            {
                state.traffic_days.insert((kind, tx_date));
            }
            match (event, tag(tx, "release"), tag(tx, "crate")) {
                (Some("released"), Some(release), _) => {
                    state.releases.insert(release.to_string());
                }
                (Some("downloads"), Some(release), _) => {
                    let last = state
                        .release_downloads
                        .entry(release.to_string())
                        .or_insert(tx_date);
                    *last = (*last).max(tx_date);
                }
                (Some("crate-downloads"), _, Some(name)) => {
                    let days = state.crate_days.entry(name.to_string()).or_default();
                    if tag(tx, "baseline").is_none() {
                        days.insert(tx_date);
                    }
                    *state.crate_downloads.entry(name.to_string()).or_default() += tx
                        .postings
                        .iter()
                        .flat_map(|p| &p.amounts)
                        .map(|a| quantity(&a.quantity))
                        .sum::<i64>();
                }
                _ => {}
            }
            let user = tag(tx, "user");
            for p in &tx.postings {
                let date = p.date.as_deref().and_then(parse_date).unwrap_or(tx_date);
                let qty: i64 = p.amounts.iter().map(|a| quantity(&a.quantity)).sum();
                let account = &p.account.0;
                if let Some(id) = p
                    .tags
                    .iter()
                    .find(|(k, _)| k == "asset")
                    .and_then(|(_, v)| v.trim().parse().ok())
                {
                    *state.asset_downloads.entry(id).or_default() += qty;
                }
                let slot = state
                    .accounts
                    .entry(account.clone())
                    .or_insert(AccountState {
                        balance: 0,
                        last: date,
                    });
                slot.balance += qty;
                slot.last = slot.last.max(date);
                if let (Some(user), Some((_, social))) =
                    (user, member_accounts.iter().find(|(a, _)| a == account))
                {
                    *state
                        .members
                        .entry(*social)
                        .or_default()
                        .entry(user.to_string())
                        .or_default() += qty;
                }
            }
        }
        state
    }

    /// Parse `text` (the journal at `source_name`) and read its state.
    pub fn parse(text: &str, source_name: &str, prefix: &str) -> Result<State> {
        let journal = ledgeline_core::parse::parse_journal(text, source_name)
            .map_err(|e| Error::new(format!("couldn't read {source_name}: {e}")))?;
        Ok(State::from_journal(&journal, prefix))
    }

    pub fn balance(&self, account: &str) -> i64 {
        self.accounts.get(account).map_or(0, |a| a.balance)
    }

    /// `loc:total:EXT` balances, keyed by EXT.
    pub fn lines_by_ext(&self, prefix: &str) -> std::collections::BTreeMap<String, i64> {
        let lines = format!("{prefix}:loc:total:");
        self.accounts
            .iter()
            .filter_map(|(a, s)| {
                a.strip_prefix(&lines)
                    .map(|ext| (ext.to_string(), s.balance))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const P: &str = "github:o:r";

    fn state(text: &str) -> State {
        State::parse(text, "test.journal", P).unwrap()
    }

    #[test]
    fn reads_tags_and_balances() {
        let s = state(
            "commodity 1. issue\ncommodity 1. star\ncommodity 1. commit\ncommodity 1. line\n\
             commodity 1. view\ncommodity 1. visitor\n\
             account github:o:r:stars\n\n\
             2026-11-30 alice | Opened issue #12: x  ; issue:12, event:opened, user:alice\n    \
             (github:o:r:issues:opened)  1 issue\n    (github:o:r:issues:open)  1 issue = 1 issue\n\n\
             2026-12-01 zmre | Closed issue #12: x  ; issue:12, event:closed, user:zmre\n    \
             (github:o:r:issues:closed:completed)  1 issue\n    (github:o:r:issues:open)  -1 issue = 0 issue\n\n\
             2026-12-02 bob | Starred  ; event:starred, user:bob\n    (github:o:r:stars)  1 star\n\n\
             2026-12-03 bob | Unstarred  ; event:unstarred, user:bob\n    (github:o:r:stars)  -1 star\n\n\
             2026-12-03 carol | Starred  ; event:starred, user:carol\n    (github:o:r:stars)  1 star\n\n\
             2026-11-28 zmre | Fix  ; hash:abc123, user:zmre\n    (github:o:r:commits)  1 commit\n    \
             (github:o:r:loc:total:rs)  9 line\n\n\
             2026-11-22 github | Traffic  ; event:views\n    (github:o:r:traffic:views)  22 view\n",
        );
        assert_eq!(s.hashes, HashSet::from(["abc123".to_string()]));
        assert_eq!(s.item_events.get(&(ItemKind::Issue, 12)), Some(&2));
        assert_eq!(s.item_events.get(&(ItemKind::Pr, 12)), None);
        assert_eq!(s.last_item_date, parse_date("2026-12-01"));
        let stars = &s.members[&Social::Star];
        assert_eq!(stars.get("bob"), Some(&0));
        assert_eq!(stars.get("carol"), Some(&1));
        assert_eq!(s.balance("github:o:r:stars"), 1);
        assert_eq!(
            s.accounts["github:o:r:stars"].last,
            parse_date("2026-12-03").unwrap()
        );
        assert_eq!(s.balance("github:o:r:issues:open"), 0);
        assert!(
            s.traffic_days
                .contains(&(TrafficKind::Views, parse_date("2026-11-22").unwrap()))
        );
        assert_eq!(s.lines_by_ext(P).get("rs"), Some(&9));
        assert!(s.declared.contains("github:o:r:stars"));
    }

    #[test]
    fn reads_releases_downloads_and_crates() {
        let s = state(
            "commodity 1. release\ncommodity download\ncommodity 1. issue  ; note:x\n\n\
             2026-12-06 github-actions | Released v0.5.0  ; release:v0.5.0, event:released\n    \
             (github:o:r:releases)  1 release\n\n\
             2026-12-13 github | Downloads of v0.5.0 to date  ; release:v0.5.0, event:downloads, baseline:\n    \
             (github:o:r:downloads:macos:L-arm64.dmg)  11 download  ; asset:842989670\n    \
             (github:o:r:checksums:SHA256SUMS.txt)      2 download  ; asset:842989815\n\n\
             2026-12-22 github | Downloads of v0.5.0 since 2026-12-13  ; release:v0.5.0, event:downloads\n    \
             (github:o:r:downloads:macos:L-arm64.dmg)  3 download  ; asset:842989670\n\n\
             2026-09-23 crates.io | crates.io downloads of a before 2026-09-24  ; crate:a, event:crate-downloads, baseline:\n    \
             (github:o:r:crates:a)  46 download\n\n\
             2026-12-18 crates.io | crates.io downloads of a  ; crate:a, event:crate-downloads\n    \
             (github:o:r:crates:a)  1 download  ; version:0.5.0\n\n\
             2026-09-23 crates.io | crates.io downloads of b before 2026-09-24  ; crate:b, event:crate-downloads, baseline:\n    \
             (github:o:r:crates:b)  4 download\n",
        );
        assert_eq!(s.releases, HashSet::from(["v0.5.0".to_string()]));
        assert_eq!(
            s.release_downloads.get("v0.5.0"),
            parse_date("2026-12-22").as_ref()
        );
        assert_eq!(s.asset_downloads.get(&842989670), Some(&14));
        assert_eq!(s.asset_downloads.get(&842989815), Some(&2));
        assert_eq!(
            s.crate_days.get("a"),
            Some(&HashSet::from([parse_date("2026-12-18").unwrap()])),
            "a baseline is not a recorded day"
        );
        assert_eq!(s.crate_days.get("b"), Some(&HashSet::new()));
        assert_eq!(s.crate_days.get("c"), None);
        // Declared with a style, symbol-only with tags, or neither.
        assert!(s.declared_commodities.contains("release"));
        assert!(s.declared_commodities.contains("issue"));
        assert_eq!(s.balance("github:o:r:crates:a"), 47);
    }

    #[test]
    fn dates() {
        assert_eq!(parse_date("2026/12/01"), parse_date("2026-12-01"));
        assert_eq!(parse_date("2026.12.01"), parse_date("2026-12-01"));
        assert_eq!(parse_date("nope"), None);
    }

    #[test]
    fn empty_journal() {
        assert_eq!(state(""), State::default());
    }
}
