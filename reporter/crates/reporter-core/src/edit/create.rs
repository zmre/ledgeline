//! New reports (plan 57 §7, §12): presets, the bundled gallery, first-run
//! starters from what the books hold, one-click tracker blocks, duplicates.
//!
//! Everything here is text: the [`store`](super::store) writes it.
//!
//! - **Presets**: a document; dashboards in four layouts (one column, two
//!   columns, a KPI row over charts, a hero over two); slides. Their blocks
//!   come from the books ([`Found`]): money accounts when there are some,
//!   else trackers, else repository counters, else a plain `bal`.
//! - **Gallery**: sample reports embedded in the binary
//!   (`reporter-core/gallery/`), copied with `journal:` rewritten to the
//!   user's books. Phase 9 adds the sample folders they come from.
//! - **Starters**: what a folder with no reports is offered: a money set, one
//!   card per tracker, a repository set when `github:` accounts exist.

use std::collections::BTreeSet;

use ledgeline_core::model::{Journal, PostingType};
use ledgeline_core::reports::{AccountType, AccountTypes, account_decls};
use serde::Serialize;

use super::EditError;
use super::frontmatter::{remove_key, set_key, yaml_scalar};
use crate::report::strip_snapshots;
use crate::text::shell_quote;
use crate::track::{Kind, Tracker, Trackers};

/// A preset layout for a new report.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Preset {
    /// Prose and blocks, one after another.
    Document,
    /// A dashboard, one column.
    OneColumn,
    /// A dashboard, two columns.
    TwoColumns,
    /// Three numbers over two charts.
    KpiRow,
    /// One wide chart over two.
    HeroTwo,
    /// A slide deck.
    Slides,
}

impl Preset {
    /// Every preset, in menu order.
    pub const ALL: [Self; 6] = [
        Self::Document,
        Self::OneColumn,
        Self::TwoColumns,
        Self::KpiRow,
        Self::HeroTwo,
        Self::Slides,
    ];

    /// Its id on the wire.
    #[must_use]
    pub fn id(self) -> &'static str {
        match self {
            Self::Document => "document",
            Self::OneColumn => "one-column",
            Self::TwoColumns => "two-columns",
            Self::KpiRow => "kpi-row",
            Self::HeroTwo => "hero-two",
            Self::Slides => "slides",
        }
    }

    /// The preset with this id.
    #[must_use]
    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.id() == id)
    }

    /// Its name in the menu.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Document => "Document",
            Self::OneColumn => "Dashboard: one column",
            Self::TwoColumns => "Dashboard: two columns",
            Self::KpiRow => "Dashboard: KPI row and charts",
            Self::HeroTwo => "Dashboard: hero and two",
            Self::Slides => "Slides",
        }
    }

    /// The dashboard's `grid-template:` (MBR MD1: named areas go to
    /// sections in order of first appearance).
    #[must_use]
    pub fn grid_template(self) -> Option<&'static str> {
        match self {
            Self::OneColumn => Some(r#""a" "b" "c" / 1fr"#),
            Self::TwoColumns => Some(r#""a b" "c d" / 1fr 1fr"#),
            Self::KpiRow => Some(r#""k1 k2 k3" "main main side" / 1fr 1fr 1fr"#),
            Self::HeroTwo => Some(r#""hero hero" "left right" / 1fr 1fr"#),
            Self::Document | Self::Slides => None,
        }
    }
}

/// What the books hold, for presets, starters and tracker blocks.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Found {
    /// The top-level expense account (`expenses`), when money is posted.
    pub expenses: Option<String>,
    /// The top-level revenue account.
    pub income: Option<String>,
    /// Whether there are real (money) postings at all.
    pub money: bool,
    /// The trackers.
    #[serde(skip)]
    pub trackers: Vec<Tracker>,
    /// Repository prefixes (`github:owner:repo`) from repo-journal.
    pub repos: Vec<String>,
}

impl Found {
    /// Read the books.
    #[must_use]
    pub fn read(journal: &Journal) -> Self {
        let types = AccountTypes::new(&account_decls(journal));
        let mut expenses = BTreeSet::new();
        let mut income = BTreeSet::new();
        let mut money = false;
        let mut repos = BTreeSet::new();
        for posting in journal
            .transactions
            .iter()
            .chain(&journal.time_transactions)
            .flat_map(|t| &t.postings)
        {
            let name = posting.account.0.as_str();
            let top = name.split(':').next().unwrap_or(name).to_string();
            if posting.ptype == PostingType::Regular {
                money = true;
                match types.resolve(name) {
                    Some(AccountType::Expense) => {
                        expenses.insert(top);
                    }
                    Some(AccountType::Revenue | AccountType::Gain) => {
                        income.insert(top);
                    }
                    _ => {}
                }
            }
            if let Some(repo) = repo_prefix(name) {
                repos.insert(repo);
            }
        }
        Self {
            expenses: expenses.into_iter().next(),
            income: income.into_iter().next(),
            money,
            trackers: Trackers::read(journal)
                .list
                .into_iter()
                .filter(|t| t.kind != Kind::Money || t.usage.postings > 0)
                .collect(),
            repos: repos.into_iter().collect(),
        }
    }
}

/// One account for the guided block builder's tree (plan 58 B).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BookAccount {
    /// The full name (`expenses:food`).
    pub name: String,
    /// Its type, by declaration (`expense`, `asset`, …), when known.
    pub kind: Option<&'static str>,
    /// Postings to it (not to its children).
    pub postings: usize,
}

/// What the guided builder offers from the books: every account (declared
/// or posted to, parents included, sorted), and every commodity used or
/// declared, most used first.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Books {
    pub accounts: Vec<BookAccount>,
    pub commodities: Vec<String>,
}

impl Books {
    /// Read the books.
    #[must_use]
    pub fn read(journal: &Journal) -> Self {
        let types = AccountTypes::new(&account_decls(journal));
        let mut counts: std::collections::BTreeMap<String, usize> =
            std::collections::BTreeMap::new();
        let mut commodities: std::collections::BTreeMap<String, usize> =
            std::collections::BTreeMap::new();
        for declared in &journal.accounts {
            counts.entry(declared.name.0.clone()).or_default();
        }
        for (commodity, _) in &journal.commodity_styles {
            commodities.entry(commodity.0.clone()).or_default();
        }
        for posting in journal
            .transactions
            .iter()
            .chain(&journal.time_transactions)
            .flat_map(|t| &t.postings)
        {
            *counts.entry(posting.account.0.clone()).or_default() += 1;
            for amount in &posting.amounts {
                *commodities.entry(amount.commodity.0.clone()).or_default() += 1;
            }
        }
        // Parents of every account, so the tree is whole.
        let names: Vec<String> = counts.keys().cloned().collect();
        for name in names {
            let mut parent = name.as_str();
            while let Some((up, _)) = parent.rsplit_once(':') {
                counts.entry(up.to_string()).or_default();
                parent = up;
            }
        }
        let accounts = counts
            .into_iter()
            .map(|(name, postings)| BookAccount {
                kind: types.resolve(&name).map(AccountType::code),
                name,
                postings,
            })
            .collect();
        let mut commodities: Vec<(String, usize)> = commodities
            .into_iter()
            .filter(|(c, _)| !c.is_empty())
            .collect();
        commodities.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        Self {
            accounts,
            commodities: commodities.into_iter().map(|(c, _)| c).collect(),
        }
    }
}

/// `github:owner:repo` of a repo-journal account.
fn repo_prefix(account: &str) -> Option<String> {
    let mut parts = account.splitn(4, ':');
    let (Some("github"), Some(owner), Some(repo), Some(_)) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return None;
    };
    Some(format!("github:{owner}:{repo}"))
}

fn term(word: &str) -> String {
    shell_quote(word, true).into_owned()
}

/// A block body for a tracker, by its kind (plan 57 §7: one-click blocks
/// from a tracker).
#[must_use]
pub fn tracker_block(tracker: &Tracker) -> String {
    let account = term(&tracker.account);
    let title = shell_quote(&title_case(tracker.leaf()), false).into_owned();
    match tracker.kind {
        Kind::Sum => format!("bal {account} -W -b \"12 weeks ago\"\n\nBar\n  title={title}\n"),
        Kind::Level => {
            let better = tracker
                .better
                .map(|b| {
                    format!(
                        " better={}",
                        if b == crate::render::Better::Down {
                            "down"
                        } else {
                            "up"
                        }
                    )
                })
                .unwrap_or_default();
            format!(
                "bal {account} -W -H -b \"12 weeks ago\"\n\nValueChange\n  title={title}{better}\n\nLine\n"
            )
        }
        Kind::Check => format!(
            "bal {account} -D --count -b \"26 weeks ago\"\n\nStreak\n  title={title} show=both\n\nCalendar\n  weeks=26\n"
        ),
        Kind::Duration => {
            format!(
                "bal {account} -W -b \"12 weeks ago\"\n\nBar\n  title={title} format=duration\n"
            )
        }
        Kind::Score => {
            format!("reg {account} -b \"12 weeks ago\"\n\nLine\n  title={title} points\n")
        }
        Kind::Money => format!("bal {account} -M -b \"12 months ago\"\n\nBar\n  title={title}\n"),
    }
}

/// A tracker's one-click block, for the editor's menu.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackerBlock {
    /// The account.
    pub account: String,
    /// `sum`, `level`, …
    pub kind: &'static str,
    /// The block body.
    pub body: String,
}

/// Every tracker's one-click block.
#[must_use]
pub fn tracker_blocks(found: &Found) -> Vec<TrackerBlock> {
    found
        .trackers
        .iter()
        .map(|t| TrackerBlock {
            account: t.account.clone(),
            kind: t.kind.name(),
            body: tracker_block(t),
        })
        .collect()
}

fn title_case(word: &str) -> String {
    let spaced = word.replace(['-', '_'], " ");
    let mut chars = spaced.chars();
    chars.next().map_or_else(String::new, |c| {
        c.to_uppercase().collect::<String>() + chars.as_str()
    })
}

/// Bodies for a preset's tiles (numbers) and charts, from the books.
fn tiles(found: &Found) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(exp) = &found.expenses {
        out.push(format!(
            "bal {} -M -b \"this month\"\n\nValue\n  title=\"Spent this month\"\n",
            term(exp)
        ));
    }
    if let Some(inc) = &found.income {
        out.push(format!(
            "bal {} -M -b \"this month\" --invert\n\nValue\n  title=\"Earned this month\"\n",
            term(inc)
        ));
    }
    for tracker in &found.trackers {
        out.push(format!(
            "bal {} -M -b \"this month\"{}\n\nValue\n  title={}\n",
            term(&tracker.account),
            if tracker.kind == Kind::Level {
                " -H"
            } else {
                ""
            },
            shell_quote(&title_case(tracker.leaf()), false)
        ));
    }
    for repo in &found.repos {
        out.push(format!(
            "bal {}:commits -M -b \"this month\"\n\nValue\n  title=\"Commits this month\"\n",
            term(repo)
        ));
    }
    if out.is_empty() {
        out.push("bal -M -b \"this month\" --depth=1\n\nValue\n".to_string());
    }
    out
}

fn charts(found: &Found) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(exp) = &found.expenses {
        out.push(format!(
            "bal {} -M -b \"6 months ago\" --depth=2\n\nBar\n  stacked\n",
            term(exp)
        ));
        out.push(format!(
            "bal {} -b \"this year\" --depth=2\n\nPie\n  donut\n",
            term(exp)
        ));
    }
    if found.money {
        out.push("is -M -b \"6 months ago\"\n".to_string());
    }
    out.extend(found.trackers.iter().map(tracker_block));
    for repo in &found.repos {
        out.push(format!(
            "bal {}:commits -W -b \"12 weeks ago\"\n\nBar\n",
            term(repo)
        ));
    }
    if out.is_empty() {
        out.push("bal -M -b \"6 months ago\" --depth=1\n\nBar\n".to_string());
    }
    out
}

/// `n` bodies from `pool`, repeating it when it is short.
fn take(pool: &[String], n: usize) -> Vec<String> {
    (0..n).map(|i| pool[i % pool.len()].clone()).collect()
}

fn block(body: &str) -> String {
    super::blocks::fenced_block(body)
}

fn head(title: &str, journal: Option<&str>, extra: &[(&str, String)]) -> String {
    let mut out = format!("---\ntype: report\ntitle: {}\n", yaml_scalar(title));
    if let Some(journal) = journal {
        out.push_str(&format!("journal: {}\n", yaml_scalar(journal)));
    }
    for (key, value) in extra {
        out.push_str(&format!("{key}: {value}\n"));
    }
    out.push_str("---\n");
    out
}

/// A new report from `preset`, titled `title`, its blocks from `found`.
/// `journal` is the `journal:` entry to write (relative to the report), or
/// none to leave the choice to the folder's fallbacks.
#[must_use]
pub fn preset_text(preset: Preset, title: &str, journal: Option<&str>, found: &Found) -> String {
    let tiles = tiles(found);
    let charts = charts(found);
    match preset {
        Preset::Document => {
            let mut out = head(title, journal, &[]);
            out.push_str(&format!(
                "\n# {title}\n\nWrite what this report is for.\n\n"
            ));
            for body in take(&charts, 2) {
                out.push_str(&block(&body));
                out.push('\n');
            }
            out
        }
        Preset::Slides => {
            let mut out = head(title, journal, &[("style", "slides".to_string())]);
            out.push_str(&format!("\n# {title}\n\nThe first slide.\n"));
            for (n, body) in take(&charts, 2).iter().enumerate() {
                out.push_str(&format!("\n---\n\n## Slide {}\n\n{}", n + 2, block(body)));
            }
            out
        }
        dashboard => {
            let grid = dashboard.grid_template().unwrap_or_default();
            let bodies: Vec<String> = match dashboard {
                Preset::OneColumn => take(&charts, 3),
                Preset::TwoColumns => {
                    let mut b = take(&tiles, 2);
                    b.extend(take(&charts, 2));
                    b
                }
                Preset::KpiRow => {
                    let mut b = take(&tiles, 3);
                    b.extend(take(&charts, 2));
                    b
                }
                _ => take(&charts, 3),
            };
            let mut out = head(title, journal, &[("grid-template", yaml_scalar(grid))]);
            for (n, body) in bodies.iter().enumerate() {
                out.push_str(if n == 0 { "\n" } else { "\n---\n\n" });
                out.push_str(&block(body));
            }
            out
        }
    }
}

/// A first-run starter: a report made from what the books hold.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Starter {
    /// `money`, `trackers` or `repo`.
    pub id: &'static str,
    /// Its title.
    pub title: &'static str,
    /// What it holds.
    pub description: String,
}

/// The starters the books support.
#[must_use]
pub fn starters(found: &Found) -> Vec<Starter> {
    let mut out = Vec::new();
    if found.money {
        out.push(Starter {
            id: "money",
            title: "Money",
            description: "Spending by category and month, income and expenses, net worth"
                .to_string(),
        });
    }
    if !found.trackers.is_empty() {
        out.push(Starter {
            id: "trackers",
            title: "Trackers",
            description: format!(
                "A card for each tracker ({})",
                found
                    .trackers
                    .iter()
                    .map(|t| t.account.as_str())
                    .take(4)
                    .collect::<Vec<_>>()
                    .join(", ")
                    + if found.trackers.len() > 4 {
                        ", …"
                    } else {
                        ""
                    }
            ),
        });
    }
    if !found.repos.is_empty() {
        out.push(Starter {
            id: "repo",
            title: "Repository activity",
            description: format!(
                "Commits, issues and pull requests for {}",
                found.repos.join(", ")
            ),
        });
    }
    out
}

/// A starter's text, or `None` for an id the books don't support.
#[must_use]
pub fn starter_text(id: &str, journal: Option<&str>, found: &Found) -> Option<String> {
    match id {
        "money" if found.money => {
            let mut out = head("Money", journal, &[]);
            out.push_str("\n# Money\n\nWhere the money went, and what came in.\n\n");
            let exp = found.expenses.as_deref().map(term);
            let mut bodies: Vec<String> = Vec::new();
            if let Some(exp) = &exp {
                bodies.push(format!(
                    "bal {exp} -b \"this year\" --depth=2\n\nPie\n  donut\n"
                ));
                bodies.push(format!(
                    "bal {exp} -M -b \"6 months ago\" --depth=2\n\nBar\n  stacked\n"
                ));
            }
            bodies.push("is -M -b \"6 months ago\"\n".to_string());
            bodies.push("bs -H -M -b \"12 months ago\" --depth=1\n\nLine\n".to_string());
            for body in bodies {
                out.push_str(&block(&body));
                out.push('\n');
            }
            Some(out)
        }
        "trackers" if !found.trackers.is_empty() => {
            let grid = match found.trackers.len() {
                1 => r#""a" / 1fr"#.to_string(),
                _ => {
                    let rows: Vec<String> = found
                        .trackers
                        .chunks(2)
                        .enumerate()
                        .map(|(r, pair)| {
                            if pair.len() == 2 {
                                format!("\"t{} t{}\"", r * 2, r * 2 + 1)
                            } else {
                                format!("\"t{0} t{0}\"", r * 2)
                            }
                        })
                        .collect();
                    format!("{} / 1fr 1fr", rows.join(" "))
                }
            };
            let mut out = head(
                "Trackers",
                journal,
                &[("grid-template", yaml_scalar(&grid))],
            );
            for (n, tracker) in found.trackers.iter().enumerate() {
                out.push_str(if n == 0 { "\n" } else { "\n---\n\n" });
                out.push_str(&block(&tracker_block(tracker)));
            }
            Some(out)
        }
        "repo" if !found.repos.is_empty() => {
            let mut out = head("Repository activity", journal, &[]);
            out.push_str("\n# Repository activity\n");
            for repo in &found.repos {
                let r = term(repo);
                out.push_str(&format!("\n## {repo}\n\n"));
                for body in [
                    format!(
                        "bal {r}:commits -W -b \"12 weeks ago\"\n\nBar\n  title=\"Commits per week\"\n"
                    ),
                    format!(
                        "bal {r}:issues:open -W -H -b \"12 weeks ago\"\n\nLine\n  title=\"Open issues\"\n"
                    ),
                    format!(
                        "bal {r}:prs:merged -M -b \"6 months ago\"\n\nBar\n  title=\"Merged pull requests\"\n"
                    ),
                ] {
                    out.push_str(&block(&body));
                    out.push('\n');
                }
            }
            Some(out)
        }
        _ => None,
    }
}

/// A sample in the bundled gallery.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Sample {
    /// Its id (its file name without `.md`).
    pub id: &'static str,
    /// Its group (plan 57 §12).
    pub group: &'static str,
    /// Its title.
    pub title: &'static str,
    /// What it shows.
    pub description: &'static str,
    /// The report.
    #[serde(skip)]
    pub text: &'static str,
}

macro_rules! sample {
    ($id:literal, $group:literal, $title:literal, $description:literal) => {
        Sample {
            id: $id,
            group: $group,
            title: $title,
            description: $description,
            text: include_str!(concat!("../../gallery/", $id, ".md")),
        }
    };
}

/// The bundled gallery (seeded from the phase 2 and phase 7 reports; phase
/// 9 adds the sample folders).
pub static GALLERY: &[Sample] = &[
    sample!(
        "business-overview",
        "Business overview",
        "Business overview",
        "Profit and loss, cash flows, balance sheet and insights"
    ),
    sample!(
        "who-owes-you",
        "Who owes you",
        "Who owes you",
        "A/R aging summary and detail, customer balances, collections"
    ),
    sample!(
        "what-you-owe",
        "What you owe",
        "What you owe",
        "A/P aging, unpaid bills, vendor balances"
    ),
    sample!(
        "for-my-accountant",
        "For my accountant",
        "For my accountant",
        "Trial balance, general ledger and journal"
    ),
    sample!(
        "spending",
        "Personal finance",
        "Spending",
        "Spending by category and month, top payees, subscriptions"
    ),
    sample!(
        "net-worth",
        "Personal finance",
        "Net worth",
        "Net worth now, its change and its trend"
    ),
    sample!(
        "fitness",
        "Health",
        "Fitness",
        "Miles toward a goal, weight, runs per week"
    ),
    sample!(
        "habits",
        "Habits",
        "Habits",
        "Streaks, a calendar and days a week"
    ),
    sample!(
        "repository",
        "GitHub",
        "Repository activity",
        "Commits, open issues and merged pull requests"
    ),
    sample!(
        "weekly-standup",
        "Slides",
        "Weekly standup",
        "A slide deck mixing money and commits"
    ),
];

/// The gallery sample with this id.
#[must_use]
pub fn sample(id: &str) -> Option<&'static Sample> {
    GALLERY.iter().find(|s| s.id == id)
}

/// A gallery sample as copied into the user's folder: `journal:` set to
/// `journal` (relative to where the copy goes), or removed when there is
/// none so the folder's fallbacks pick the books.
///
/// # Errors
/// [`EditError::Frontmatter`] (never for the bundled samples).
pub fn gallery_copy(sample: &Sample, journal: Option<&str>) -> Result<String, EditError> {
    match journal {
        Some(entry) => set_key(sample.text, "journal", &yaml_scalar(entry)),
        None => remove_key(sample.text, "journal"),
    }
}

/// A duplicate of a report: its snapshots left out (they belong to the
/// original's file name) and `title:` set to `title`.
///
/// # Errors
/// [`EditError::Frontmatter`] for an unusual frontmatter layout.
pub fn duplicate_text(text: &str, title: &str) -> Result<String, EditError> {
    set_key(&strip_snapshots(text), "title", &yaml_scalar(title))
}

/// A file name for a report titled `title`: lower case, words joined by
/// hyphens, `.md`; `report.md` when nothing is left.
#[must_use]
pub fn file_name_for(title: &str) -> String {
    let slug: String = title
        .to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '-' })
        .collect();
    let slug = slug
        .split('-')
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    let slug: String = slug.chars().take(60).collect();
    if slug.is_empty() {
        "report.md".to_string()
    } else {
        format!("{}.md", slug.trim_end_matches('-'))
    }
}
