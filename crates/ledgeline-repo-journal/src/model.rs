//! The shared vocabulary: units (commodities), the kinds of thing the journal
//! tracks, and [`Entry`], one transaction waiting to be written.

use chrono::NaiveDate;

/// One commodity per unit, so a depth-1 total never adds stars
/// to lines.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Unit {
    Issue,
    Pr,
    Commit,
    Line,
    Star,
    Fork,
    Watcher,
    View,
    Clone,
    Visitor,
    Release,
    Download,
}

impl Unit {
    pub const ALL: [Unit; 12] = [
        Unit::Issue,
        Unit::Pr,
        Unit::Commit,
        Unit::Line,
        Unit::Star,
        Unit::Fork,
        Unit::Watcher,
        Unit::View,
        Unit::Clone,
        Unit::Visitor,
        Unit::Release,
        Unit::Download,
    ];

    pub fn symbol(self) -> &'static str {
        match self {
            Unit::Issue => "issue",
            Unit::Pr => "pr",
            Unit::Commit => "commit",
            Unit::Line => "line",
            Unit::Star => "star",
            Unit::Fork => "fork",
            Unit::Watcher => "watcher",
            Unit::View => "view",
            Unit::Clone => "clone",
            Unit::Visitor => "visitor",
            Unit::Release => "release",
            Unit::Download => "download",
        }
    }
}

/// Issues and pull requests share one event model; this says which.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ItemKind {
    Issue,
    Pr,
}

impl ItemKind {
    /// The tag that carries the number: `issue:12`, `pr:5`.
    pub fn tag(self) -> &'static str {
        match self {
            ItemKind::Issue => "issue",
            ItemKind::Pr => "pr",
        }
    }

    /// The account subtree under the repo prefix.
    pub fn root(self) -> &'static str {
        match self {
            ItemKind::Issue => "issues",
            ItemKind::Pr => "prs",
        }
    }

    pub fn unit(self) -> Unit {
        match self {
            ItemKind::Issue => Unit::Issue,
            ItemKind::Pr => Unit::Pr,
        }
    }

    /// How a description names it: `issue #12`, `PR #5`.
    pub fn label(self) -> &'static str {
        match self {
            ItemKind::Issue => "issue",
            ItemKind::Pr => "PR",
        }
    }
}

/// The per-user stocks: stars, forks and watchers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Social {
    Star,
    Fork,
    Watcher,
}

impl Social {
    pub const ALL: [Social; 3] = [Social::Star, Social::Fork, Social::Watcher];

    pub fn account(self) -> &'static str {
        match self {
            Social::Star => "stars",
            Social::Fork => "forks",
            Social::Watcher => "watchers",
        }
    }

    pub fn unit(self) -> Unit {
        match self {
            Social::Star => Unit::Star,
            Social::Fork => Unit::Fork,
            Social::Watcher => Unit::Watcher,
        }
    }

    /// `(event tag, description note)` for a user joining or leaving.
    pub fn joined(self) -> (&'static str, &'static str) {
        match self {
            Social::Star => ("starred", "Starred"),
            Social::Fork => ("forked", "Forked"),
            Social::Watcher => ("watched", "Started watching"),
        }
    }

    pub fn left(self) -> (&'static str, &'static str) {
        match self {
            Social::Star => ("unstarred", "Unstarred"),
            Social::Fork => ("unforked", "Fork deleted"),
            Social::Watcher => ("unwatched", "Stopped watching"),
        }
    }
}

/// The two traffic endpoints GitHub offers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum TrafficKind {
    Views,
    Clones,
}

impl TrafficKind {
    pub const ALL: [TrafficKind; 2] = [TrafficKind::Views, TrafficKind::Clones];

    /// The REST endpoint name, also the `event:` tag value.
    pub fn endpoint(self) -> &'static str {
        match self {
            TrafficKind::Views => "views",
            TrafficKind::Clones => "clones",
        }
    }

    pub fn count_account(self) -> &'static str {
        match self {
            TrafficKind::Views => "traffic:views",
            TrafficKind::Clones => "traffic:clones",
        }
    }

    pub fn unique_account(self) -> &'static str {
        match self {
            TrafficKind::Views => "traffic:unique-viewers",
            TrafficKind::Clones => "traffic:unique-cloners",
        }
    }

    pub fn unit(self) -> Unit {
        match self {
            TrafficKind::Views => Unit::View,
            TrafficKind::Clones => Unit::Clone,
        }
    }
}

/// One posting, with its account RELATIVE to the repo prefix
/// (`issues:open`, not `github:o:r:issues:open`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Post {
    pub account: String,
    pub qty: i64,
    pub unit: Unit,
    /// A stock: write a `= BALANCE` assertion when the date rule allows
    ///.
    pub assert: bool,
    /// Posting tags (`asset:ID`, `version:0.5.0`), written after the amount.
    pub tags: Vec<(String, String)>,
}

impl Post {
    pub fn flow(account: impl Into<String>, qty: i64, unit: Unit) -> Self {
        Self {
            account: account.into(),
            qty,
            unit,
            assert: false,
            tags: Vec::new(),
        }
    }

    pub fn stock(account: impl Into<String>, qty: i64, unit: Unit) -> Self {
        Self {
            assert: true,
            ..Self::flow(account, qty, unit)
        }
    }

    /// The same posting carrying one more tag.
    pub fn tagged(self, key: &str, value: &str) -> Self {
        let tags = self
            .tags
            .into_iter()
            .chain([(key.to_string(), value.to_string())])
            .collect();
        Self { tags, ..self }
    }
}

/// Sort rank among entries at the same date and timestamp: commits before
/// issue events, and the LOC true-up after everything it trues up.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Rank {
    Commit,
    Item,
    Release,
    Social,
    Traffic,
    /// A release's asset downloads since the last sync.
    Downloads,
    /// One crate's crates.io downloads for one day.
    Crates,
    Loc,
}

/// One transaction to append.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub date: NaiveDate,
    /// Unix seconds of the underlying event; orders entries within a date.
    pub ts: i64,
    pub rank: Rank,
    /// A GitHub login, or `git`/`github` for the tool's own
    /// bookkeeping rows.
    pub payee: String,
    pub note: String,
    pub tags: Vec<(String, String)>,
    pub posts: Vec<Post>,
}

impl Entry {
    /// The order the batch is written in.
    pub fn sort_key(&self) -> (NaiveDate, i64, Rank) {
        (self.date, self.ts, self.rank)
    }
}

/// Sort a batch so the file stays chronological. Stable, so entries that tie
/// keep the order they were produced in.
pub fn sort_entries(entries: &mut [Entry]) {
    entries.sort_by_key(Entry::sort_key);
}
