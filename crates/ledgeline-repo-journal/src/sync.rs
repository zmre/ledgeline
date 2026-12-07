//! The diffs: recorded state + what git and GitHub say now → the entries to
//! append. All pure (time and timezone come in as arguments), so every rule
//! in plan 56 is tested here without git or the network.

use std::collections::{BTreeMap, HashMap, HashSet};

use chrono::{DateTime, Days, NaiveDate, TimeZone, Utc};

use crate::git::{Commit, Tip, lines_by_ext};
use crate::github::{CommitAuthor, Event, EventKind, Item, Member, TrafficDay};
use crate::model::{Entry, ItemKind, Post, Rank, Social, TrafficKind, Unit};
use crate::render::login_slug;

/// The local date of an instant (plan 56 D8).
pub fn local_date<Tz: TimeZone>(at: DateTime<Utc>, tz: &Tz) -> NaiveDate {
    at.with_timezone(tz).date_naive()
}

fn ts_date<Tz: TimeZone>(ts: i64, tz: &Tz) -> NaiveDate {
    DateTime::from_timestamp(ts, 0)
        .map(|t| local_date(t, tz))
        .unwrap_or_default()
}

fn tags(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

// ---------------------------------------------------------------- commits --

/// The login in a GitHub noreply address: `12345+login@users.noreply…` or
/// the older `login@users.noreply…`.
pub fn noreply_login(email: &str) -> Option<String> {
    let local = email.trim().strip_suffix("@users.noreply.github.com")?;
    let login = local.split_once('+').map_or(local, |(_, l)| l);
    (!login.is_empty()).then(|| login.to_string())
}

/// Commit → login (plan 56 D7): GitHub's own answer for the oid; then a
/// noreply email; then the email as seen on another commit GitHub resolved;
/// then the author name with spaces as `-`.
pub struct LoginBook {
    by_oid: HashMap<String, String>,
    by_email: HashMap<String, String>,
}

impl LoginBook {
    pub fn new(authors: &HashMap<String, CommitAuthor>) -> Self {
        let resolved = || {
            authors
                .iter()
                .filter_map(|(oid, a)| a.login.as_ref().map(|l| (oid, a, l)))
        };
        Self {
            by_oid: resolved()
                .map(|(oid, _, l)| (oid.clone(), l.clone()))
                .collect(),
            by_email: resolved()
                .map(|(_, a, l)| (a.email.to_lowercase(), l.clone()))
                .collect(),
        }
    }

    pub fn login_for(&self, c: &Commit) -> String {
        let login = self
            .by_oid
            .get(&c.hash)
            .cloned()
            .or_else(|| noreply_login(&c.author_email))
            .or_else(|| self.by_email.get(&c.author_email.to_lowercase()).cloned())
            .unwrap_or_else(|| c.author_name.clone());
        login_slug(&login)
    }
}

/// One commit's transaction. A merge posts only to `merges` (plan 56
/// "Tags"); other commits post to `commits` and, per EXT, added/removed
/// flows and the net to `loc:total`.
pub fn commit_entry<Tz: TimeZone>(c: &Commit, login: &str, tz: &Tz) -> Entry {
    let base = [("hash", c.hash.as_str()), ("user", login)];
    let mut tag_list = tags(&base);
    if c.is_merge() {
        tag_list.push(("merge".into(), String::new()));
    }
    tag_list.extend(
        c.coauthors
            .iter()
            .map(|n| ("coauthor".to_string(), n.clone())),
    );
    let posts = if c.is_merge() {
        vec![Post::flow("merges", 1, Unit::Commit)]
    } else {
        std::iter::once(Post::flow("commits", 1, Unit::Commit))
            .chain(
                lines_by_ext(&c.files)
                    .into_iter()
                    .flat_map(|(ext, (a, r))| {
                        [
                            (format!("loc:added:{ext}"), a),
                            (format!("loc:removed:{ext}"), r),
                            (format!("loc:total:{ext}"), a - r),
                        ]
                        .into_iter()
                        .filter(|(_, q)| *q != 0)
                        .map(|(acct, q)| Post::flow(acct, q, Unit::Line))
                    }),
            )
            .collect()
    };
    Entry {
        date: ts_date(c.ct, tz),
        ts: c.ct,
        rank: Rank::Commit,
        payee: login.to_string(),
        note: c.subject.clone(),
        tags: tag_list,
        posts,
    }
}

/// Entries for the commits not yet recorded.
pub fn commit_entries<Tz: TimeZone>(
    commits: &[Commit],
    recorded: &HashSet<String>,
    logins: &LoginBook,
    tz: &Tz,
) -> Vec<Entry> {
    commits
        .iter()
        .filter(|c| !recorded.contains(&c.hash))
        .map(|c| commit_entry(c, &logins.login_for(c), tz))
        .collect()
}

/// `loc:total` per EXT once `entries` are appended to the recorded totals.
pub fn lines_after(recorded: &BTreeMap<String, i64>, entries: &[Entry]) -> BTreeMap<String, i64> {
    entries
        .iter()
        .flat_map(|e| &e.posts)
        .filter_map(|p| p.account.strip_prefix("loc:total:").map(|ext| (ext, p.qty)))
        .fold(recorded.clone(), |mut acc, (ext, q)| {
            *acc.entry(ext.to_string()).or_default() += q;
            acc
        })
}

/// `(EXT, delta, tree total)` for each EXT whose journal total differs from
/// the tree's (plan 56 "LOC true-up"). An EXT gone from the tree trues up to
/// zero.
pub fn loc_trueup(
    journal: &BTreeMap<String, i64>,
    tree: &BTreeMap<String, i64>,
) -> Vec<(String, i64, i64)> {
    journal
        .keys()
        .chain(tree.keys())
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .filter_map(|ext| {
            let have = journal.get(ext).copied().unwrap_or(0);
            let want = tree.get(ext).copied().unwrap_or(0);
            (have != want).then(|| (ext.clone(), want - have, want))
        })
        .collect()
}

/// The true-up transaction, dated at the tip's commit, or `None` when
/// nothing drifted.
pub fn loc_entry<Tz: TimeZone>(tip: &Tip, diffs: &[(String, i64, i64)], tz: &Tz) -> Option<Entry> {
    (!diffs.is_empty()).then(|| Entry {
        date: ts_date(tip.ct, tz),
        ts: tip.ct,
        rank: Rank::Loc,
        payee: "git".into(),
        note: format!("Lines of code at {}", tip.short),
        tags: tags(&[("event", "loc"), ("rev", &tip.short)]),
        posts: diffs
            .iter()
            .map(|(ext, delta, _)| Post::stock(format!("loc:total:{ext}"), *delta, Unit::Line))
            .collect(),
    })
}

// ------------------------------------------------------------ issues/PRs --

/// One step of an item's normalized timeline.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    Opened,
    Reopened,
    /// Closed; the account segment under `closed` for an issue (`completed`,
    /// `not-planned`, …). Unused for a PR.
    Closed(String),
    Merged,
}

/// The `issues:closed:` segment for GitHub's `stateReason` (plan 56: a null
/// reason counts as completed).
pub fn close_reason(reason: Option<&str>) -> String {
    match reason {
        None => "completed".into(),
        Some(r) => {
            let slug = r.to_lowercase().replace('_', "-");
            let slug: String = slug
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
                .collect();
            if slug.is_empty() {
                "completed".into()
            } else {
                slug
            }
        }
    }
}

/// opened, then the events in order. GitHub records a merged PR as a
/// `MergedEvent` AND a `ClosedEvent` side by side; the close is dropped so a
/// merge counts once.
pub fn timeline(item: &Item) -> Vec<(Step, DateTime<Utc>, String)> {
    let events = &item.events;
    let beside_merge = |i: usize| {
        let merged = |j: Option<&Event>| j.is_some_and(|e| e.kind == EventKind::Merged);
        merged(i.checked_sub(1).and_then(|j| events.get(j))) || merged(events.get(i + 1))
    };
    std::iter::once((Step::Opened, item.created, item.author.clone()))
        .chain(events.iter().enumerate().filter_map(|(i, e)| {
            let step = match &e.kind {
                EventKind::Closed(_) if beside_merge(i) => return None,
                EventKind::Closed(reason) => Step::Closed(close_reason(reason.as_deref())),
                EventKind::Reopened => Step::Reopened,
                EventKind::Merged => Step::Merged,
            };
            Some((step, e.at, e.actor.clone()))
        }))
        .collect()
}

fn step_entry<Tz: TimeZone>(
    kind: ItemKind,
    item: &Item,
    (step, at, actor): &(Step, DateTime<Utc>, String),
    tz: &Tz,
) -> Entry {
    let root = kind.root();
    let unit = kind.unit();
    let open = format!("{root}:open");
    let (verb, event, posts) = match step {
        Step::Opened | Step::Reopened => (
            if *step == Step::Opened {
                "Opened"
            } else {
                "Reopened"
            },
            if *step == Step::Opened {
                "opened"
            } else {
                "reopened"
            },
            vec![
                Post::flow(format!("{root}:opened"), 1, unit),
                Post::stock(open, 1, unit),
            ],
        ),
        Step::Closed(reason) => (
            "Closed",
            "closed",
            vec![
                Post::flow(
                    match kind {
                        ItemKind::Issue => format!("issues:closed:{reason}"),
                        ItemKind::Pr => "prs:closed".to_string(),
                    },
                    1,
                    unit,
                ),
                Post::stock(open, -1, unit),
            ],
        ),
        Step::Merged => (
            "Merged",
            "merged",
            vec![
                Post::flow(format!("{root}:merged"), 1, unit),
                Post::stock(open, -1, unit),
            ],
        ),
    };
    let login = login_slug(actor);
    let number = item.number.to_string();
    let mut tag_list = tags(&[(kind.tag(), &number), ("event", event), ("user", &login)]);
    tag_list.extend(item.labels.iter().map(|l| ("label".to_string(), l.clone())));
    Entry {
        date: local_date(*at, tz),
        ts: at.timestamp(),
        rank: Rank::Item,
        payee: login,
        note: format!("{verb} {} #{}: {}", kind.label(), item.number, item.title),
        tags: tag_list,
        posts,
    }
}

/// For each item, the timeline steps past the ones already recorded
/// (`events[N..]`, plan 56 "Events").
pub fn item_entries<Tz: TimeZone>(
    kind: ItemKind,
    items: &[Item],
    recorded: &HashMap<(ItemKind, u64), usize>,
    tz: &Tz,
) -> Vec<Entry> {
    items
        .iter()
        .flat_map(|item| {
            let done = recorded.get(&(kind, item.number)).copied().unwrap_or(0);
            timeline(item)
                .into_iter()
                .skip(done)
                .map(|step| step_entry(kind, item, &step, tz))
                .collect::<Vec<_>>()
        })
        .collect()
}

/// Where incremental issue/PR reads start: two days before the latest one
/// recorded. Correctness still comes from the event diff.
pub fn item_cutoff(last: Option<NaiveDate>) -> Option<DateTime<Utc>> {
    last.and_then(|d| d.checked_sub_days(Days::new(2)))
        .and_then(|d| d.and_hms_opt(0, 0, 0))
        .map(|t| t.and_utc())
}

// ------------------------------------------------------ stars/forks/watchers --

/// GitHub's current set against the journal's per-user nets: +1 for a user
/// not counted (dated when they joined, else now), −1 for one counted who
/// is gone (dated now).
pub fn member_entries<Tz: TimeZone>(
    social: Social,
    current: &[Member],
    recorded: &HashMap<String, i64>,
    now: DateTime<Utc>,
    tz: &Tz,
) -> Vec<Entry> {
    let present: HashSet<String> = current.iter().map(|m| login_slug(&m.login)).collect();
    let entry = |login: &str, at: DateTime<Utc>, qty: i64, (event, note): (&str, &str)| Entry {
        date: local_date(at, tz),
        ts: at.timestamp(),
        rank: Rank::Social,
        payee: login.to_string(),
        note: note.to_string(),
        tags: tags(&[("event", event), ("user", login)]),
        posts: vec![Post::stock(social.account(), qty, social.unit())],
    };
    let joined = current
        .iter()
        .map(|m| (login_slug(&m.login), m.at))
        .filter(|(login, _)| recorded.get(login).copied().unwrap_or(0) <= 0)
        .fold(
            Vec::<(String, Option<DateTime<Utc>>)>::new(),
            |mut acc, m| {
                if !acc.iter().any(|(l, _)| *l == m.0) {
                    acc.push(m);
                }
                acc
            },
        )
        .into_iter()
        .map(|(login, at)| entry(&login, at.unwrap_or(now), 1, social.joined()));
    let mut left: Vec<&String> = recorded
        .iter()
        .filter(|(login, net)| **net > 0 && !present.contains(*login))
        .map(|(login, _)| login)
        .collect();
    left.sort();
    joined
        .chain(
            left.into_iter()
                .map(|login| entry(login, now, -1, social.left())),
        )
        .collect()
}

// ---------------------------------------------------------------- traffic --

/// Complete UTC days (before `today_utc`) not yet recorded, with any
/// traffic. Dated as GitHub buckets them (plan 56 D8).
pub fn traffic_entries(
    kind: TrafficKind,
    days: &[TrafficDay],
    recorded: &HashSet<(TrafficKind, NaiveDate)>,
    today_utc: NaiveDate,
) -> Vec<Entry> {
    days.iter()
        .filter(|d| d.date < today_utc)
        .filter(|d| !recorded.contains(&(kind, d.date)))
        .filter(|d| d.count != 0 || d.uniques != 0)
        .map(|d| Entry {
            date: d.date,
            ts: d
                .date
                .and_hms_opt(0, 0, 0)
                .map_or(0, |t| t.and_utc().timestamp()),
            rank: Rank::Traffic,
            payee: "github".into(),
            note: format!(
                "Traffic: {} {}, {} unique",
                d.count,
                kind.endpoint(),
                d.uniques
            ),
            tags: tags(&[("event", kind.endpoint())]),
            posts: vec![
                Post::flow(kind.count_account(), d.count, kind.unit()),
                Post::flow(kind.unique_account(), d.uniques, Unit::Visitor),
            ],
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::NumStat;
    use crate::model::sort_entries;
    use crate::render::{batch, header};
    use crate::state::State;

    const P: &str = "github:o:r";

    fn t(s: &str) -> DateTime<Utc> {
        crate::github::parse_time(s).unwrap()
    }

    fn d(s: &str) -> NaiveDate {
        NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
    }

    fn commit(hash: &str, parents: usize, files: &[(i64, i64, &str)]) -> Commit {
        Commit {
            hash: hash.into(),
            parents,
            ct: t("2026-12-02T12:00:00Z").timestamp(),
            author_name: "Ann Lee".into(),
            author_email: "ann@example.org".into(),
            subject: "Do a thing; then another".into(),
            coauthors: vec!["Claude".into()],
            files: files
                .iter()
                .map(|(a, r, p)| NumStat {
                    added: *a,
                    removed: *r,
                    path: p.to_string(),
                })
                .collect(),
        }
    }

    fn item(number: u64, events: Vec<Event>) -> Item {
        Item {
            number,
            title: "Crash on empty file".into(),
            created: t("2026-11-30T10:00:00Z"),
            updated: t("2026-12-01T10:00:00Z"),
            author: "alice".into(),
            labels: vec!["bug".into()],
            events,
            truncated: false,
        }
    }

    fn ev(kind: EventKind, at: &str, actor: &str) -> Event {
        Event {
            kind,
            at: t(at),
            actor: actor.into(),
        }
    }

    fn accounts(e: &Entry) -> Vec<(&str, i64)> {
        e.posts
            .iter()
            .map(|p| (p.account.as_str(), p.qty))
            .collect()
    }

    #[test]
    fn noreply_emails() {
        assert_eq!(
            noreply_login("123+zmre@users.noreply.github.com"),
            Some("zmre".into())
        );
        assert_eq!(
            noreply_login("zmre@users.noreply.github.com"),
            Some("zmre".into())
        );
        assert_eq!(noreply_login("zmre@example.org"), None);
        assert_eq!(noreply_login("@users.noreply.github.com"), None);
    }

    #[test]
    fn login_fallback_chain() {
        let authors = HashMap::from([
            (
                "known".to_string(),
                CommitAuthor {
                    login: Some("ann-gh".into()),
                    email: "Ann@Example.org".into(),
                },
            ),
            (
                "bot".to_string(),
                CommitAuthor {
                    login: None,
                    email: "x@y".into(),
                },
            ),
        ]);
        let book = LoginBook::new(&authors);
        let mut c = commit("known", 1, &[]);
        assert_eq!(book.login_for(&c), "ann-gh");
        // Not resolved by oid, but the same email was elsewhere.
        c.hash = "other".into();
        assert_eq!(book.login_for(&c), "ann-gh");
        // A noreply email wins over the email map.
        c.author_email = "9+zed@users.noreply.github.com".into();
        assert_eq!(book.login_for(&c), "zed");
        // Nothing known: the name, spaces as `-`.
        c.author_email = "nobody@nowhere".into();
        assert_eq!(book.login_for(&c), "Ann-Lee");
    }

    #[test]
    fn commit_postings_by_ext() {
        let c = commit(
            "abc",
            1,
            &[
                (12, 3, "src/a.rs"),
                (1, 1, "src/b.rs"),
                (0, 0, "logo.svg"),
                (4, 0, "README"),
            ],
        );
        let e = commit_entry(&c, "ann", &Utc);
        assert_eq!(e.date, d("2026-12-02"));
        assert_eq!(e.payee, "ann");
        assert_eq!(
            accounts(&e),
            vec![
                ("commits", 1),
                ("loc:added:noext", 4),
                ("loc:total:noext", 4),
                ("loc:added:rs", 13),
                ("loc:removed:rs", 4),
                ("loc:total:rs", 9),
            ]
        );
        assert!(e.posts.iter().all(|p| !p.assert));
        assert_eq!(e.tags[0], ("hash".into(), "abc".into()));
        assert!(e.tags.contains(&("coauthor".into(), "Claude".into())));
        assert!(!e.tags.iter().any(|(k, _)| k == "merge"));
    }

    #[test]
    fn merge_commits_post_no_lines() {
        let e = commit_entry(&commit("m", 2, &[(5, 0, "a.rs")]), "ann", &Utc);
        assert_eq!(accounts(&e), vec![("merges", 1)]);
        assert!(e.tags.contains(&("merge".into(), String::new())));
    }

    #[test]
    fn local_dates_follow_the_timezone() {
        let c = commit("abc", 1, &[]);
        let west = chrono::FixedOffset::west_opt(14 * 3600).unwrap();
        assert_eq!(commit_entry(&c, "a", &west).date, d("2026-12-01"));
    }

    #[test]
    fn recorded_commits_are_skipped() {
        let commits = vec![commit("a", 1, &[]), commit("b", 1, &[])];
        let recorded = HashSet::from(["a".to_string()]);
        let book = LoginBook::new(&HashMap::new());
        let got = commit_entries(&commits, &recorded, &book, &Utc);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].tags[0].1, "b");
    }

    #[test]
    fn trueup_only_for_differing_exts() {
        let journal = BTreeMap::from([
            ("rs".to_string(), 100),
            ("ts".to_string(), 50),
            ("old".to_string(), 3),
        ]);
        let tree = BTreeMap::from([
            ("rs".to_string(), 100),
            ("ts".to_string(), 41),
            ("md".to_string(), 7),
        ]);
        assert_eq!(
            loc_trueup(&journal, &tree),
            vec![
                ("md".to_string(), 7, 7),
                ("old".to_string(), -3, 0),
                ("ts".to_string(), -9, 41),
            ]
        );
        assert!(loc_trueup(&tree, &tree).is_empty());
        let tip = Tip {
            hash: "f".repeat(40),
            short: "fffffff".into(),
            ct: t("2026-12-03T00:00:00Z").timestamp(),
        };
        let e = loc_entry(&tip, &loc_trueup(&journal, &tree), &Utc).unwrap();
        assert_eq!(e.note, "Lines of code at fffffff");
        assert!(e.posts.iter().all(|p| p.assert));
        assert_eq!(accounts(&e)[2], ("loc:total:ts", -9));
        assert!(loc_entry(&tip, &[], &Utc).is_none());
    }

    #[test]
    fn lines_after_adds_the_batch() {
        let recorded = BTreeMap::from([("rs".to_string(), 10)]);
        let entries = vec![commit_entry(
            &commit("a", 1, &[(5, 2, "x.rs"), (4, 0, "y.md")]),
            "ann",
            &Utc,
        )];
        assert_eq!(
            lines_after(&recorded, &entries),
            BTreeMap::from([("md".to_string(), 4), ("rs".to_string(), 13)])
        );
    }

    #[test]
    fn close_reasons() {
        assert_eq!(close_reason(None), "completed");
        assert_eq!(close_reason(Some("COMPLETED")), "completed");
        assert_eq!(close_reason(Some("NOT_PLANNED")), "not-planned");
        assert_eq!(close_reason(Some("DUPLICATE")), "duplicate");
        assert_eq!(close_reason(Some("SOMETHING_NEW")), "something-new");
        assert_eq!(close_reason(Some("!!")), "completed");
    }

    #[test]
    fn issue_events_with_reopen() {
        let i = item(
            12,
            vec![
                ev(
                    EventKind::Closed(Some("NOT_PLANNED".into())),
                    "2026-12-01T09:00:00Z",
                    "zmre",
                ),
                ev(EventKind::Reopened, "2026-12-02T09:00:00Z", "alice"),
                ev(EventKind::Closed(None), "2026-12-03T09:00:00Z", "zmre"),
            ],
        );
        let all = item_entries(
            ItemKind::Issue,
            std::slice::from_ref(&i),
            &HashMap::new(),
            &Utc,
        );
        assert_eq!(all.len(), 4);
        assert_eq!(
            accounts(&all[0]),
            vec![("issues:opened", 1), ("issues:open", 1)]
        );
        assert_eq!(all[0].payee, "alice");
        assert_eq!(all[0].note, "Opened issue #12: Crash on empty file");
        assert_eq!(
            accounts(&all[1]),
            vec![("issues:closed:not-planned", 1), ("issues:open", -1)]
        );
        assert_eq!(all[1].payee, "zmre");
        assert_eq!(
            accounts(&all[2]),
            vec![("issues:opened", 1), ("issues:open", 1)]
        );
        assert!(all[2].tags.contains(&("event".into(), "reopened".into())));
        assert_eq!(
            accounts(&all[3]),
            vec![("issues:closed:completed", 1), ("issues:open", -1)]
        );
        assert!(
            all.iter()
                .all(|e| e.tags.contains(&("label".into(), "bug".into())))
        );
        assert!(
            all.iter()
                .all(|e| e.tags[0] == ("issue".into(), "12".into()))
        );
        assert!(all.iter().all(|e| e.posts[1].assert && !e.posts[0].assert));

        // Two already recorded: only events[2..].
        let recorded = HashMap::from([((ItemKind::Issue, 12), 2)]);
        let rest = item_entries(ItemKind::Issue, std::slice::from_ref(&i), &recorded, &Utc);
        assert_eq!(rest, all[2..].to_vec());
        // All recorded: nothing. A PR with the same number is separate.
        let recorded = HashMap::from([((ItemKind::Issue, 12), 4)]);
        assert!(
            item_entries(ItemKind::Issue, std::slice::from_ref(&i), &recorded, &Utc).is_empty()
        );
        assert_eq!(item_entries(ItemKind::Pr, &[i], &recorded, &Utc).len(), 4);
    }

    #[test]
    fn pr_merge_counts_once() {
        let merged = item(
            5,
            vec![
                ev(EventKind::Merged, "2026-12-01T09:00:00Z", "zmre"),
                ev(
                    EventKind::Closed(Some("COMPLETED".into())),
                    "2026-12-01T09:00:00Z",
                    "zmre",
                ),
            ],
        );
        let entries = item_entries(ItemKind::Pr, &[merged], &HashMap::new(), &Utc);
        assert_eq!(entries.len(), 2);
        assert_eq!(
            accounts(&entries[1]),
            vec![("prs:merged", 1), ("prs:open", -1)]
        );
        assert_eq!(entries[1].note, "Merged PR #5: Crash on empty file");
        assert_eq!(entries[1].tags[0], ("pr".into(), "5".into()));

        // Close first (same instant) is also folded into the merge.
        let other_order = item(
            6,
            vec![
                ev(EventKind::Closed(None), "2026-12-01T09:00:00Z", "zmre"),
                ev(EventKind::Merged, "2026-12-01T09:00:00Z", "zmre"),
            ],
        );
        assert_eq!(timeline(&other_order).len(), 2);

        // Closed unmerged, reopened, then merged.
        let bumpy = item(
            7,
            vec![
                ev(EventKind::Closed(None), "2026-12-01T09:00:00Z", "zmre"),
                ev(EventKind::Reopened, "2026-12-02T09:00:00Z", "zmre"),
                ev(EventKind::Merged, "2026-12-03T09:00:00Z", "zmre"),
                ev(EventKind::Closed(None), "2026-12-03T09:00:00Z", "zmre"),
            ],
        );
        let e = item_entries(ItemKind::Pr, &[bumpy], &HashMap::new(), &Utc);
        let firsts: Vec<&str> = e.iter().map(|e| e.posts[0].account.as_str()).collect();
        assert_eq!(
            firsts,
            vec!["prs:opened", "prs:closed", "prs:opened", "prs:merged"]
        );
    }

    #[test]
    fn cutoff_is_two_days_back() {
        assert_eq!(item_cutoff(None), None);
        assert_eq!(
            item_cutoff(Some(d("2026-12-03"))),
            Some(t("2026-12-01T00:00:00Z"))
        );
    }

    #[test]
    fn star_set_diff() {
        let now = t("2026-12-06T12:00:00Z");
        let current = vec![
            Member {
                login: "kept".into(),
                at: Some(t("2026-01-01T00:00:00Z")),
            },
            Member {
                login: "new".into(),
                at: Some(t("2026-12-05T10:00:00Z")),
            },
            Member {
                login: "back".into(),
                at: None,
            },
        ];
        let recorded = HashMap::from([
            ("kept".to_string(), 1),
            ("gone".to_string(), 1),
            ("back".to_string(), 0),
            ("long-gone".to_string(), 0),
        ]);
        let e = member_entries(Social::Star, &current, &recorded, now, &Utc);
        let summary: Vec<(String, i64, NaiveDate, String)> = e
            .iter()
            .map(|e| (e.payee.clone(), e.posts[0].qty, e.date, e.tags[0].1.clone()))
            .collect();
        assert_eq!(
            summary,
            vec![
                ("new".into(), 1, d("2026-12-05"), "starred".into()),
                ("back".into(), 1, d("2026-12-06"), "starred".into()),
                ("gone".into(), -1, d("2026-12-06"), "unstarred".into()),
            ]
        );
        assert!(
            e.iter()
                .all(|e| e.posts[0].assert && e.posts[0].account == "stars")
        );
        // Unchanged set: nothing.
        let same = vec![Member {
            login: "kept".into(),
            at: None,
        }];
        let recorded = HashMap::from([("kept".to_string(), 1)]);
        assert!(member_entries(Social::Watcher, &same, &recorded, now, &Utc).is_empty());
    }

    #[test]
    fn traffic_days() {
        let days = vec![
            TrafficDay {
                date: d("2026-12-04"),
                count: 5,
                uniques: 2,
            },
            TrafficDay {
                date: d("2026-12-05"),
                count: 0,
                uniques: 0,
            },
            TrafficDay {
                date: d("2026-12-03"),
                count: 9,
                uniques: 1,
            },
            TrafficDay {
                date: d("2026-12-06"),
                count: 3,
                uniques: 1,
            },
        ];
        let recorded = HashSet::from([(TrafficKind::Views, d("2026-12-03"))]);
        let e = traffic_entries(TrafficKind::Views, &days, &recorded, d("2026-12-06"));
        assert_eq!(e.len(), 1);
        assert_eq!(e[0].date, d("2026-12-04"));
        assert_eq!(
            accounts(&e[0]),
            vec![("traffic:views", 5), ("traffic:unique-viewers", 2)]
        );
        // Clones on the same day are their own record.
        assert_eq!(
            traffic_entries(TrafficKind::Clones, &days, &recorded, d("2026-12-06")).len(),
            2
        );
    }

    /// Render a batch of every kind, parse it back with ledgeline-core, and
    /// diff the same inputs again: nothing new.
    #[test]
    fn idempotent_round_trip() {
        let now = t("2026-12-06T12:00:00Z");
        let commits = vec![
            commit("c1", 1, &[(12, 3, "src/a.rs"), (2, 0, ".gitignore")]),
            commit("c2", 2, &[]),
        ];
        let issues = vec![item(
            12,
            vec![
                ev(EventKind::Closed(None), "2026-12-01T09:00:00Z", "zmre"),
                ev(EventKind::Reopened, "2026-12-02T09:00:00Z", "alice"),
            ],
        )];
        let prs = vec![item(
            5,
            vec![
                ev(EventKind::Merged, "2026-12-01T09:00:00Z", "zmre"),
                ev(EventKind::Closed(None), "2026-12-01T09:00:00Z", "zmre"),
            ],
        )];
        let stars = vec![Member {
            login: "colindean".into(),
            at: Some(t("2026-12-02T10:00:00Z")),
        }];
        let views = vec![TrafficDay {
            date: d("2026-12-04"),
            count: 5,
            uniques: 2,
        }];
        let tree = BTreeMap::from([("rs".to_string(), 10), ("gitignore".to_string(), 2)]);
        let tip = Tip {
            hash: "c1".into(),
            short: "c1".into(),
            ct: commits[0].ct,
        };
        let book = LoginBook::new(&HashMap::new());

        let diff = |s: &State| -> Vec<Entry> {
            let mut e = commit_entries(&commits, &s.hashes, &book, &Utc);
            let lines = lines_after(&s.lines_by_ext(P), &e);
            e.extend(loc_entry(&tip, &loc_trueup(&lines, &tree), &Utc));
            e.extend(item_entries(ItemKind::Issue, &issues, &s.item_events, &Utc));
            e.extend(item_entries(ItemKind::Pr, &prs, &s.item_events, &Utc));
            let star_nets = s.members.get(&Social::Star).cloned().unwrap_or_default();
            e.extend(member_entries(Social::Star, &stars, &star_nets, now, &Utc));
            e.extend(traffic_entries(
                TrafficKind::Views,
                &views,
                &s.traffic_days,
                d("2026-12-06"),
            ));
            sort_entries(&mut e);
            e
        };

        let head = header("o/r", P);
        let s0 = State::parse(&head, "rt.journal", P).unwrap();
        let first = diff(&s0);
        assert_eq!(first.len(), 2 + 1 + 3 + 2 + 1 + 1);
        let text = format!("{head}\n{}", batch(P, &first, &s0.declared, &s0.accounts));
        // The batch declares the EXT accounts it introduced.
        assert!(text.contains("account github:o:r:loc:total:rs\n"));
        assert!(text.contains("= 1 issue"), "{text}");
        assert!(text.contains("= 1 star"), "{text}");
        assert!(
            text.contains("(github:o:r:loc:total:rs)  1 line = 10 line"),
            "{text}"
        );

        let s1 = State::parse(&text, "rt.journal", P).unwrap();
        assert_eq!(s1.balance("github:o:r:issues:open"), 1);
        assert_eq!(s1.balance("github:o:r:prs:open"), 0);
        assert_eq!(s1.balance("github:o:r:loc:total:rs"), 10);
        assert_eq!(s1.balance("github:o:r:stars"), 1);
        // Every account posted to is declared.
        assert!(
            s1.accounts.keys().all(|a| s1.declared.contains(a)),
            "{text}"
        );
        assert_eq!(diff(&s1), Vec::<Entry>::new());
    }
}
