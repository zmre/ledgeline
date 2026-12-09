//! The GitHub samples: an invented repository's activity in the shape
//! `ledgeline-repo-journal` writes (plan 56): unbalanced virtual postings
//! under `github:OWNER:REPO:`, one commodity per unit, `= N` assertions on
//! the stocks (open issues and pull requests, stars, lines per extension).

use std::collections::BTreeMap;
use std::fmt::Write as _;

use super::common::{Day, Rng, postings};

/// An invented repository and how busy it is.
pub(crate) struct Repo {
    pub owner: &'static str,
    pub name: &'static str,
    pub salt: u64,
    /// Committers and how often each commits (relative weights).
    pub people: &'static [(&'static str, u64)],
    /// How busy, 1 (a side project) to 3.
    pub pace: i64,
    /// Lines per extension on the first day.
    pub loc: &'static [(&'static str, i64)],
    pub open_issues: i64,
    pub stars: i64,
    pub subjects: &'static [&'static str],
}

/// The open-source repository of the GitHub sample.
pub(crate) const MARIGOLD: Repo = Repo {
    owner: "quillstone",
    name: "marigold",
    salt: 0x4D41_5249_474F,
    people: &[
        ("wren-alder", 6),
        ("tobias-k", 3),
        ("noor-h", 2),
        ("dependabot", 1),
    ],
    pace: 3,
    loc: &[
        ("rs", 18_420),
        ("ts", 9_310),
        ("svelte", 6_080),
        ("md", 3_240),
        ("toml", 410),
    ],
    open_issues: 14,
    stars: 1_180,
    subjects: &[
        "Parse nested tables in the importer",
        "Fix off-by-one in the week picker",
        "Speed up the search index rebuild",
        "Docs: explain the config file",
        "Add keyboard shortcuts to the list view",
        "Refactor the sync queue",
        "Handle empty files without a panic",
        "Tidy the settings page",
        "Test the CSV exporter's quoting",
        "Dark mode for the charts",
        "Retry uploads after a timeout",
        "Bump dependencies",
    ],
};

/// The studio's own product, for the weekly standup in the money sample.
pub(crate) const SHOPFRONT: Repo = Repo {
    owner: "juniper-studio",
    name: "shopfront",
    salt: 0x5348_4F50_4652,
    people: &[("riley-chen", 3), ("juniper-dev", 2)],
    pace: 1,
    loc: &[
        ("ts", 4_200),
        ("svelte", 2_900),
        ("css", 1_100),
        ("md", 380),
    ],
    open_issues: 5,
    stars: 42,
    subjects: &[
        "Checkout: remember the delivery address",
        "Product grid on narrow screens",
        "Fix the price rounding in the cart",
        "Bakery menu page",
        "Image sizes for the gallery",
        "Copy edits from the client",
    ],
};

/// The units, in the order the repo journal declares them.
const UNITS: [&str; 10] = [
    "issue", "pr", "commit", "line", "star", "fork", "watcher", "view", "clone", "visitor",
];

/// The accounts every repo journal declares up front.
const FIXED: [&str; 18] = [
    "issues:opened",
    "issues:open",
    "issues:closed:completed",
    "issues:closed:not-planned",
    "issues:closed:duplicate",
    "prs:opened",
    "prs:open",
    "prs:merged",
    "prs:closed",
    "commits",
    "merges",
    "stars",
    "forks",
    "watchers",
    "traffic:views",
    "traffic:unique-viewers",
    "traffic:clones",
    "traffic:unique-cloners",
];

/// An open issue or pull request and the day it will close.
struct Item {
    number: i64,
    pr: bool,
    closes: i64,
    label: &'static str,
}

/// The repository's journal, `days` back from `today`.
pub(crate) fn git_journal(today: &str, repo: &Repo, days: i64) -> String {
    let end = Day::of(today);
    let start = end.minus(days - 1);
    let prefix = format!("github:{}:{}", repo.owner, repo.name);
    let mut out = format!(
        "; Activity of github.com/{owner}/{name}, an invented repository, in the\n\
         ; shape ledgeline-repo-journal writes (plan 56): counters, not money.\n\
         ; Every posting is an unbalanced virtual posting, and the accounts carry\n\
         ; no type. Invented sample data for Ledgeline Reporter (plan 57 §12),\n\
         ; written by reporter_core::samples as of {today}; `just reporter-samples`\n\
         ; rewrites the checked-in copy.\n\n",
        owner = repo.owner,
        name = repo.name
    );
    for unit in UNITS {
        let _ = writeln!(out, "commodity 1. {unit}");
    }
    out.push('\n');
    for account in FIXED {
        let _ = writeln!(out, "account {prefix}:{account}");
    }
    for (ext, _) in repo.loc {
        for flow in ["added", "removed", "total"] {
            let _ = writeln!(out, "account {prefix}:loc:{flow}:{ext}");
        }
    }

    // The opening counts: what the repository held before the window.
    let mut open = BTreeMap::from([("issues", repo.open_issues), ("prs", 2)]);
    let mut stars = repo.stars;
    let mut loc: BTreeMap<&str, i64> = repo.loc.iter().copied().collect();
    let _ = write!(
        out,
        "\n{} github | Counts when the journal was started  ; event:start\n",
        start.iso()
    );
    let mut rows = vec![
        (
            format!("({prefix}:issues:open)"),
            format!("{0} issue = {0} issue", repo.open_issues),
        ),
        (format!("({prefix}:prs:open)"), "2 pr = 2 pr".to_string()),
        (
            format!("({prefix}:stars)"),
            format!("{stars} star = {stars} star"),
        ),
    ];
    for (ext, lines) in repo.loc {
        rows.push((
            format!("({prefix}:loc:total:{ext})"),
            format!("{lines} line = {lines} line"),
        ));
    }
    postings(&mut out, &rows);

    let mut items: Vec<Item> = Vec::new();
    let mut next_number = 100 + repo.open_issues * 3;
    // The items open at the start close over the window.
    for i in 0..repo.open_issues + 2 {
        let mut rng = Rng::day(repo.salt ^ 0x0BE7, i);
        items.push(Item {
            number: 40 + i * 3,
            pr: i >= repo.open_issues,
            closes: start.0 + rng.range(3, days + 60),
            label: "bug",
        });
    }
    for day in start.through(end) {
        let mut rng = Rng::day(repo.salt, day.0);
        let age = day.0 - start.0;
        // Commits: more on weekdays.
        let most = if day.is_weekday() { repo.pace + 1 } else { 1 };
        for _ in 0..rng.range(0, most) {
            commit(&mut out, &prefix, repo, day, age, days, &mut rng, &mut loc);
        }
        // Items that close today.
        let (closing, kept): (Vec<Item>, Vec<Item>) = std::mem::take(&mut items)
            .into_iter()
            .partition(|i| i.closes == day.0);
        items = kept;
        for item in closing {
            let (root, unit) = if item.pr {
                ("prs", "pr")
            } else {
                ("issues", "issue")
            };
            let count = open.entry(root).or_default();
            *count -= 1;
            let (verb, event, flow) = if item.pr {
                if rng.chance(85) {
                    ("Merged", "merged", "prs:merged".to_string())
                } else {
                    ("Closed", "closed", "prs:closed".to_string())
                }
            } else {
                let reason = if rng.chance(80) {
                    "completed"
                } else {
                    "not-planned"
                };
                ("Closed", "closed", format!("issues:closed:{reason}"))
            };
            let who = person(repo, &mut rng);
            let kind = if item.pr { "pr" } else { "issue" };
            let _ = write!(
                out,
                "\n{} {who} | {verb} {kind} #{}  ; {kind}:{}, event:{event}, user:{who}, label:{}\n",
                day.iso(),
                item.number,
                item.number,
                item.label
            );
            postings(
                &mut out,
                &[
                    (format!("({prefix}:{flow})"), format!("1 {unit}")),
                    (
                        format!("({prefix}:{root}:open)"),
                        format!("-1 {unit} = {count} {unit}"),
                    ),
                ],
            );
        }
        // New issues and pull requests.
        for pr in [false, true] {
            let percent = if pr { 20 } else { 35 } * repo.pace as u64 / 2 + 5;
            if !rng.chance(percent) {
                continue;
            }
            let (root, unit, kind) = if pr {
                ("prs", "pr", "pr")
            } else {
                ("issues", "issue", "issue")
            };
            let number = next_number;
            next_number += 1;
            let label = *rng.pick(&["bug", "enhancement", "docs", "question"]);
            let count = open.entry(root).or_default();
            *count += 1;
            let who = person(repo, &mut rng);
            let _ = write!(
                out,
                "\n{} {who} | Opened {kind} #{number}  ; {kind}:{number}, event:opened, user:{who}, label:{label}\n",
                day.iso()
            );
            postings(
                &mut out,
                &[
                    (format!("({prefix}:{root}:opened)"), format!("1 {unit}")),
                    (
                        format!("({prefix}:{root}:open)"),
                        format!("1 {unit} = {count} {unit}"),
                    ),
                ],
            );
            let life = if pr {
                rng.range(1, 6)
            } else {
                rng.range(2, 40)
            };
            items.push(Item {
                number,
                pr,
                closes: day.0 + life,
                label,
            });
        }
        // Stars, now and then.
        for _ in 0..rng.range(0, repo.pace) {
            if !rng.chance(45) {
                continue;
            }
            let (qty, event, note) = if rng.chance(6) {
                (-1, "unstarred", "Unstarred")
            } else {
                (1, "starred", "Starred")
            };
            stars += qty;
            let who = format!("stargazer-{}", rng.range(100, 999));
            let _ = write!(
                out,
                "\n{} {who} | {note}  ; event:{event}, user:{who}\n",
                day.iso()
            );
            postings(
                &mut out,
                &[(
                    format!("({prefix}:stars)"),
                    format!("{qty} star = {stars} star"),
                )],
            );
        }
        // Traffic: GitHub reports a day's views and clones.
        let weekday_boost = if day.is_weekday() { 3 } else { 2 };
        let views = rng.range(20, 60) * repo.pace * weekday_boost / 2;
        let viewers = views / rng.range(3, 5);
        let clones = rng.range(2, 12) * repo.pace;
        let cloners = (clones / 2).max(1);
        for (endpoint, count_account, count, unit, unique_account, uniques) in [
            (
                "views",
                "traffic:views",
                views,
                "view",
                "traffic:unique-viewers",
                viewers,
            ),
            (
                "clones",
                "traffic:clones",
                clones,
                "clone",
                "traffic:unique-cloners",
                cloners,
            ),
        ] {
            let _ = write!(
                out,
                "\n{} github | Traffic: {count} {endpoint}, {uniques} unique  ; event:{endpoint}\n",
                day.iso()
            );
            postings(
                &mut out,
                &[
                    (
                        format!("({prefix}:{count_account})"),
                        format!("{count} {unit}"),
                    ),
                    (
                        format!("({prefix}:{unique_account})"),
                        format!("{uniques} visitor"),
                    ),
                ],
            );
        }
    }
    out
}

/// Someone from the repository's people, by weight.
fn person(repo: &Repo, rng: &mut Rng) -> &'static str {
    let total: u64 = repo.people.iter().map(|(_, w)| w).sum();
    let mut n = rng.next() % total;
    for (who, weight) in repo.people {
        if n < *weight {
            return who;
        }
        n -= weight;
    }
    repo.people[0].0
}

/// One commit: a count, and lines added and removed per extension. AI
/// co-authors grow over the window (from about one commit in ten to about
/// one in two of the maintainers').
#[allow(clippy::too_many_arguments)]
fn commit(
    out: &mut String,
    prefix: &str,
    repo: &Repo,
    day: Day,
    age: i64,
    days: i64,
    rng: &mut Rng,
    loc: &mut BTreeMap<&str, i64>,
) {
    let who = person(repo, rng);
    let hash = format!("{:07x}", rng.next() & 0x0FFF_FFFF);
    let bot = who == "dependabot";
    let subject = if bot {
        "Bump the npm group with 3 updates"
    } else {
        rng.pick(repo.subjects)
    };
    let mut tags = format!("hash:{hash}, user:{who}");
    let ai_share = 10 + age * 40 / days.max(1);
    if !bot && rng.chance(ai_share as u64) {
        tags.push_str(", coauthor:Claude");
    }
    let _ = write!(out, "\n{} {who} | {subject}  ; {tags}\n", day.iso());
    let mut rows = vec![(format!("({prefix}:commits)"), "1 commit".to_string())];
    let touched = if bot { 1 } else { rng.range(1, 3) };
    let mut exts: Vec<&str> = Vec::new();
    for _ in 0..touched {
        let ext = if bot { "toml" } else { rng.pick(repo.loc).0 };
        if exts.contains(&ext) {
            continue;
        }
        exts.push(ext);
    }
    exts.sort_unstable();
    for ext in exts {
        let added = if bot {
            rng.range(1, 6)
        } else {
            rng.range(2, 160)
        };
        let removed = rng.range(0, added * 2 / 3);
        let net = added - removed;
        *loc.entry(ext).or_default() += net;
        for (flow, qty) in [("added", added), ("removed", removed), ("total", net)] {
            if qty != 0 {
                rows.push((
                    format!("({prefix}:loc:{flow}:{ext})"),
                    format!("{qty} line"),
                ));
            }
        }
    }
    postings(out, &rows);
}
