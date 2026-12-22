//! The GitHub half of a user journal, through `gh api` (see [`crate::github`]):
//! who the user is, what GitHub counts as their contributions in a year, each
//! repo's default-branch history by them, each commit's files, and earlier
//! issues and PRs by number. The calls are thin; the JSON parsers are pure and
//! tested below with captured shapes.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use chrono::{DateTime, SecondsFormat, Utc};
use serde_json::{Value, json};

use crate::error::{Error, Result};
use crate::git::{Commit, NumStat};
use crate::github::{Gh, ITEM_FIELDS, Item, parse_items, parse_time, rest_json};
use crate::model::ItemKind;

/// The timeline selections `Gh::issues` and `Gh::pull_requests` make, so
/// [`parse_items`] reads these items the same way.
const ISSUE_TIMELINE: &str = "timelineItems(first: 100, itemTypes: [CLOSED_EVENT, REOPENED_EVENT]) { \
     pageInfo { hasNextPage } nodes { __typename \
     ... on ClosedEvent { createdAt stateReason actor { login } } \
     ... on ReopenedEvent { createdAt actor { login } } } }";
const PR_TIMELINE: &str = "timelineItems(first: 100, itemTypes: [CLOSED_EVENT, REOPENED_EVENT, MERGED_EVENT]) { \
     pageInfo { hasNextPage } nodes { __typename \
     ... on ClosedEvent { createdAt actor { login } } \
     ... on ReopenedEvent { createdAt actor { login } } \
     ... on MergedEvent { createdAt actor { login } } } }";

/// `commitContributionsByRepository` lists at most this many repos.
pub const MAX_REPOS: usize = 100;
/// GitHub lists a commit's files 100 to a page (with `per_page=100`), up to
/// 3,000 files.
const FILES_PER_PAGE: usize = 100;
const MAX_FILE_PAGES: usize = 30;
/// Calls in flight at once for the per-commit and per-repo reads: well under
/// GitHub's secondary limits (100 concurrent, 900 REST points a minute at
/// ~0.4 s a call).
const WORKERS: usize = 4;
/// Items per by-number query.
const ITEMS_PER_QUERY: usize = 50;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct User {
    /// The node id the history `author` filter takes.
    pub id: String,
    /// The login as GitHub spells it.
    pub login: String,
}

/// A repository GitHub counts the user's commits in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommitRepo {
    pub owner_repo: String,
    pub private: bool,
    pub commits: u64,
}

/// An issue or PR with the repository it's in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepoItem {
    pub owner_repo: String,
    pub private: bool,
    pub kind: ItemKind,
    pub item: Item,
}

/// The user's contributions in one span (at most a year).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Contributions {
    pub repos: Vec<CommitRepo>,
    /// Issues and PRs they opened.
    pub items: Vec<RepoItem>,
}

/// One commit of a default branch's history.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryCommit {
    pub oid: String,
    pub committed: DateTime<Utc>,
    pub message: String,
    pub parents: usize,
    pub author_name: String,
    pub author_email: String,
}

impl HistoryCommit {
    pub fn is_merge(&self) -> bool {
        self.parents > 1
    }

    /// The commit as `sync::commit_entry` takes it, with `files` from the
    /// commit's REST detail (none for a merge). Committer time, as the repo
    /// journal uses.
    pub fn into_commit(self, files: Vec<NumStat>) -> Commit {
        Commit {
            subject: subject(&self.message),
            coauthors: coauthors(&self.message),
            hash: self.oid,
            parents: self.parents,
            ct: self.committed.timestamp(),
            author_name: self.author_name,
            author_email: self.author_email,
            files,
        }
    }
}

/// A `Gh` for queries that aren't about one repository. `Gh::graphql` still
/// sends `owner` and `name`; GitHub ignores variables a query doesn't
/// declare (checked 2026-12-22).
fn gh() -> Gh {
    Gh::new("", "")
}

fn iso(t: DateTime<Utc>) -> String {
    t.to_rfc3339_opts(SecondsFormat::Secs, true)
}

/// The login `gh` is authenticated as.
pub fn viewer_login() -> Result<String> {
    let json = gh().graphql("query { viewer { login } }", &[])?;
    json["data"]["viewer"]["login"]
        .as_str()
        .map(String::from)
        .ok_or_else(|| Error::new("gh is not logged in (run `gh auth login`)"))
}

pub fn resolve_user(login: &str) -> Result<User> {
    let json = gh().graphql(
        "query($login: String!) { user(login: $login) { id login } }",
        &[("login", login.to_string())],
    )?;
    parse_user(&json, login)
}

/// Every repo with the user's commits in `[from, to]`, and every issue and
/// PR they opened then.
pub fn contributions(login: &str, from: DateTime<Utc>, to: DateTime<Utc>) -> Result<Contributions> {
    let vars = [
        ("login", login.to_string()),
        ("from", iso(from)),
        ("to", iso(to)),
    ];
    // Every query opens the same way; the paged ones also take `$cursor`.
    let head = |extra: &str| {
        format!(
            "query($login: String!, $from: DateTime!, $to: DateTime!{extra}) {{ \
             user(login: $login) {{ contributionsCollection(from: $from, to: $to) {{"
        )
    };
    let repos = parse_commit_repos(&gh().graphql(
        &format!(
            "{} commitContributionsByRepository(maxRepositories: {MAX_REPOS}) {{ \
             repository {{ nameWithOwner isPrivate }} contributions {{ totalCount }} }} }} }} }}",
            head("")
        ),
        &vars,
    )?)?;
    let mut items = Vec::new();
    for (conn, key, kind, timeline) in [
        (
            "issueContributions",
            "issue",
            ItemKind::Issue,
            ISSUE_TIMELINE,
        ),
        (
            "pullRequestContributions",
            "pullRequest",
            ItemKind::Pr,
            PR_TIMELINE,
        ),
    ] {
        let query = format!(
            "{} {conn}(first: 100, after: $cursor) {{ pageInfo {{ hasNextPage endCursor }} \
             nodes {{ {key} {{ {ITEM_FIELDS} repository {{ nameWithOwner isPrivate }} {timeline} }} }} }} }} }} }}",
            head(", $cursor: String")
        );
        gh().paged(
            &query,
            &vars,
            &["user", "contributionsCollection", conn],
            |page| {
                items.extend(parse_contributed(page, key, kind)?);
                Ok(true)
            },
        )?;
    }
    Ok(Contributions { repos, items })
}

/// The default branch's commits authored by `user_id` in `[since, until]`
/// (GitHub's own rule for counting commits).
pub fn history(
    owner_repo: &str,
    user_id: &str,
    since: DateTime<Utc>,
    until: DateTime<Utc>,
) -> Result<Vec<HistoryCommit>> {
    let (owner, name) = split_repo(owner_repo)?;
    let query = "query($owner: String!, $name: String!, $uid: ID!, $since: GitTimestamp!, \
                 $until: GitTimestamp!, $cursor: String) { repository(owner: $owner, name: $name) { \
                 defaultBranchRef { target { ... on Commit { history(first: 100, after: $cursor, \
                 author: {id: $uid}, since: $since, until: $until) { pageInfo { hasNextPage endCursor } \
                 nodes { oid committedDate message parents { totalCount } author { name email } } } } } } } }";
    let mut out = Vec::new();
    Gh::new(owner, name).paged(
        query,
        &[
            ("uid", user_id.to_string()),
            ("since", iso(since)),
            ("until", iso(until)),
        ],
        &["repository", "defaultBranchRef", "target", "history"],
        |page| {
            out.extend(parse_history_commits(page)?);
            Ok(true)
        },
    )?;
    Ok(out)
}

/// A commit's files from its REST detail, every page. `true` with them when
/// GitHub's 3,000-file cap was reached.
pub fn commit_files(owner_repo: &str, sha: &str) -> Result<(Vec<NumStat>, bool)> {
    let mut files = Vec::new();
    for page in 1..=MAX_FILE_PAGES {
        let path =
            format!("repos/{owner_repo}/commits/{sha}?per_page={FILES_PER_PAGE}&page={page}");
        let rows = parse_commit_files(&with_retry(|| rest_json(&path))?);
        let full = rows.len() >= FILES_PER_PAGE;
        files.extend(rows);
        if !full {
            return Ok((files, false));
        }
    }
    Ok((files, true))
}

/// Issues and PRs by number, `(owner/name, numbers)` per repo. A repo or
/// item GitHub can't resolve any more (deleted, transferred) is left out with
/// a notice.
pub fn items_by_number(wanted: &[(String, Vec<u64>)]) -> Result<Vec<RepoItem>> {
    let mut out = Vec::new();
    for (owner_repo, numbers) in wanted {
        let (owner, name) = split_repo(owner_repo)?;
        let repo = Gh::new(owner, name);
        for chunk in numbers.chunks(ITEMS_PER_QUERY) {
            match repo.graphql(&numbered_query(chunk), &[]) {
                Ok(json) => out.extend(parse_numbered(&json)?),
                // One bad number fails the whole query: ask one at a time.
                Err(_) => {
                    for n in chunk {
                        match repo.graphql(&numbered_query(&[*n]), &[]) {
                            Ok(json) => out.extend(parse_numbered(&json)?),
                            Err(e) => eprintln!(
                                "ledgeline-repo-journal: couldn't read {owner_repo}#{n} again, leaving it as recorded: {e}"
                            ),
                        }
                    }
                }
            }
        }
    }
    Ok(out)
}

/// `f` over `items` with [`WORKERS`] calls in flight, results in order. The
/// first error stops the rest. With a `label`, progress goes to stderr every
/// 50 items.
pub fn par_map<T, R, F>(items: &[T], label: Option<&str>, f: F) -> Result<Vec<R>>
where
    T: Sync,
    R: Send,
    F: Fn(&T) -> Result<R> + Sync,
{
    let next = AtomicUsize::new(0);
    let done = AtomicUsize::new(0);
    let failed = AtomicBool::new(false);
    let work = || {
        let mut got = Vec::new();
        while !failed.load(Ordering::Relaxed) {
            let i = next.fetch_add(1, Ordering::Relaxed);
            let Some(item) = items.get(i) else { break };
            let result = f(item);
            failed.fetch_or(result.is_err(), Ordering::Relaxed);
            got.push((i, result));
            let n = done.fetch_add(1, Ordering::Relaxed) + 1;
            if let Some(label) = label
                && n.is_multiple_of(50)
            {
                eprintln!("ledgeline-repo-journal: {label} {n}/{}", items.len());
            }
        }
        got
    };
    let mut results: Vec<(usize, Result<R>)> = std::thread::scope(|s| {
        let handles: Vec<_> = (0..WORKERS.min(items.len()))
            .map(|_| s.spawn(work))
            .collect();
        handles
            .into_iter()
            .flat_map(|h| h.join().unwrap_or_default())
            .collect()
    });
    results.sort_by_key(|(i, _)| *i);
    let values = results
        .into_iter()
        .map(|(_, r)| r)
        .collect::<Result<Vec<R>>>()?;
    if values.len() == items.len() {
        Ok(values)
    } else {
        Err(Error::new("a GitHub read stopped early"))
    }
}

/// One retry, two seconds on, for the long runs of REST reads where a stray
/// 502 would otherwise lose the whole run.
fn with_retry<T>(call: impl Fn() -> Result<T>) -> Result<T> {
    call().or_else(|_| {
        std::thread::sleep(Duration::from_secs(2));
        call()
    })
}

fn split_repo(owner_repo: &str) -> Result<(&str, &str)> {
    owner_repo
        .split_once('/')
        .ok_or_else(|| Error::new(format!("not OWNER/REPO: {owner_repo}")))
}

/// The query for some numbers of one repo, each aliased `nNUMBER`.
pub fn numbered_query(numbers: &[u64]) -> String {
    let items: String = numbers
        .iter()
        .map(|n| {
            format!(
                "n{n}: issueOrPullRequest(number: {n}) {{ __typename \
                 ... on Issue {{ {ITEM_FIELDS} {ISSUE_TIMELINE} }} \
                 ... on PullRequest {{ {ITEM_FIELDS} {PR_TIMELINE} }} }} "
            )
        })
        .collect();
    format!(
        "query($owner: String!, $name: String!) {{ repository(owner: $owner, name: $name) {{ \
         nameWithOwner isPrivate {items}}} }}"
    )
}

// ------------------------------------------------------------- parsers --

fn str_at<'a>(v: &'a Value, path: &[&str]) -> Option<&'a str> {
    path.iter().try_fold(v, |v, k| v.get(k))?.as_str()
}

fn nodes(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}

/// One issue or PR node through [`parse_items`].
fn parse_item(node: &Value) -> Result<Option<Item>> {
    Ok(parse_items(&json!({ "nodes": [node] }))?.pop())
}

pub fn parse_user(json: &Value, login: &str) -> Result<User> {
    let user = &json["data"]["user"];
    match (str_at(user, &["id"]), str_at(user, &["login"])) {
        (Some(id), Some(login)) => Ok(User {
            id: id.to_string(),
            login: login.to_string(),
        }),
        _ => Err(Error::new(format!("no GitHub user {login}"))),
    }
}

pub fn parse_commit_repos(json: &Value) -> Result<Vec<CommitRepo>> {
    let user = &json["data"]["user"];
    if user.is_null() {
        return Err(Error::new("GitHub user not found"));
    }
    Ok(
        nodes(&user["contributionsCollection"]["commitContributionsByRepository"])
            .iter()
            .filter_map(|r| {
                Some(CommitRepo {
                    owner_repo: str_at(r, &["repository", "nameWithOwner"])?.to_string(),
                    private: r["repository"]["isPrivate"].as_bool().unwrap_or(true),
                    commits: r["contributions"]["totalCount"].as_u64().unwrap_or(0),
                })
            })
            .collect(),
    )
}

/// An `issueContributions` or `pullRequestContributions` page: each node's
/// `key` (`issue`, `pullRequest`) with its repository.
pub fn parse_contributed(conn: &Value, key: &str, kind: ItemKind) -> Result<Vec<RepoItem>> {
    nodes(&conn["nodes"])
        .iter()
        .map(|n| &n[key])
        .filter(|item| !item.is_null())
        .map(|item| repo_item(item, &item["repository"], kind))
        .collect::<Result<Vec<_>>>()
        .map(|v| v.into_iter().flatten().collect())
}

fn repo_item(node: &Value, repo: &Value, kind: ItemKind) -> Result<Option<RepoItem>> {
    let Some(owner_repo) = str_at(repo, &["nameWithOwner"]) else {
        return Ok(None);
    };
    Ok(parse_item(node)?.map(|item| RepoItem {
        owner_repo: owner_repo.to_string(),
        private: repo["isPrivate"].as_bool().unwrap_or(true),
        kind,
        item,
    }))
}

/// A [`numbered_query`] answer.
pub fn parse_numbered(json: &Value) -> Result<Vec<RepoItem>> {
    let repo = &json["data"]["repository"];
    let Some(fields) = repo.as_object() else {
        return Ok(Vec::new());
    };
    // The `nNUMBER` aliases are the only fields with a `__typename`.
    fields
        .values()
        .filter_map(|node| {
            let kind = match node["__typename"].as_str()? {
                "Issue" => ItemKind::Issue,
                "PullRequest" => ItemKind::Pr,
                _ => return None,
            };
            Some(repo_item(node, repo, kind))
        })
        .collect::<Result<Vec<_>>>()
        .map(|v| v.into_iter().flatten().collect())
}

pub fn parse_history_commits(conn: &Value) -> Result<Vec<HistoryCommit>> {
    nodes(&conn["nodes"])
        .iter()
        .map(|n| {
            let text = |path: &[&str]| str_at(n, path).unwrap_or_default().to_string();
            Ok(HistoryCommit {
                oid: str_at(n, &["oid"])
                    .ok_or_else(|| Error::new("GitHub commit without an oid"))?
                    .to_string(),
                committed: parse_time(
                    str_at(n, &["committedDate"])
                        .ok_or_else(|| Error::new("GitHub commit without a committedDate"))?,
                )?,
                message: text(&["message"]),
                parents: usize::try_from(n["parents"]["totalCount"].as_u64().unwrap_or(1))
                    .unwrap_or(1),
                author_name: text(&["author", "name"]),
                author_email: text(&["author", "email"]),
            })
        })
        .collect()
}

/// A commit detail's `files`, as numstat rows. A binary file comes with no
/// lines, so it posts nothing (git's numstat leaves it out).
pub fn parse_commit_files(json: &Value) -> Vec<NumStat> {
    nodes(&json["files"])
        .iter()
        .filter_map(|f| {
            Some(NumStat {
                added: f["additions"].as_i64()?,
                removed: f["deletions"].as_i64()?,
                path: f["filename"].as_str()?.to_string(),
            })
        })
        .collect()
}

/// A commit message's first line.
pub fn subject(message: &str) -> String {
    message
        .lines()
        .next()
        .unwrap_or_default()
        .trim()
        .to_string()
}

/// Names from the `Co-authored-by:` trailers of a message, read the way
/// `git log %(trailers)` reads them: from the last paragraph, when it isn't
/// the subject's and is all trailers (or a quarter of it, with a git-made
/// `Signed-off-by:` among them).
pub fn coauthors(message: &str) -> Vec<String> {
    let lines: Vec<&str> = message.lines().map(str::trim_end).collect();
    let end = lines
        .iter()
        .rposition(|l| !l.is_empty())
        .map_or(0, |i| i + 1);
    let start = lines[..end]
        .iter()
        .rposition(|l| l.is_empty())
        .map_or(0, |i| i + 1);
    if start == 0 {
        return Vec::new();
    }
    let block = &lines[start..end];
    let trailer = |l: &str| {
        l.split_once(':').is_some_and(|(key, _)| {
            !key.is_empty() && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        })
    };
    let continuation = |l: &str| l.starts_with([' ', '\t']);
    let trailers = block.iter().filter(|l| trailer(l)).count();
    let all = block.iter().all(|l| trailer(l) || continuation(l));
    let signed = block
        .iter()
        .any(|l| l.to_ascii_lowercase().starts_with("signed-off-by:"));
    if !(all || (signed && trailers * 4 >= block.len())) {
        return Vec::new();
    }
    block
        .iter()
        .filter_map(|l| {
            let (key, value) = l.split_once(':')?;
            key.eq_ignore_ascii_case("co-authored-by").then(|| {
                let name = value.split('<').next().unwrap_or(value).trim();
                if name.is_empty() {
                    value.trim().trim_matches(['<', '>']).to_string()
                } else {
                    name.to_string()
                }
            })
        })
        .filter(|n| !n.is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::github::EventKind;

    #[test]
    fn users() {
        let j = json!({"data": {"user": {"id": "MDQ6VXNlcjE=", "login": "Zmre"}}});
        assert_eq!(
            parse_user(&j, "zmre").unwrap(),
            User {
                id: "MDQ6VXNlcjE=".into(),
                login: "Zmre".into()
            }
        );
        assert!(parse_user(&json!({"data": {"user": null}}), "x").is_err());
    }

    #[test]
    fn commit_repos() {
        let j = json!({"data": {"user": {"contributionsCollection": {
        "commitContributionsByRepository": [
            {"repository": {"nameWithOwner": "o/r", "isPrivate": false}, "contributions": {"totalCount": 12}},
            {"repository": {"nameWithOwner": "o/secret", "isPrivate": true}, "contributions": {"totalCount": 1}},
            {"repository": null, "contributions": {"totalCount": 1}}
        ]}}}});
        assert_eq!(
            parse_commit_repos(&j).unwrap(),
            vec![
                CommitRepo {
                    owner_repo: "o/r".into(),
                    private: false,
                    commits: 12
                },
                CommitRepo {
                    owner_repo: "o/secret".into(),
                    private: true,
                    commits: 1
                },
            ]
        );
        assert!(parse_commit_repos(&json!({"data": {"user": null}})).is_err());
    }

    fn pr_node(number: u64, repo: &str) -> Value {
        json!({"number": number, "title": "T", "createdAt": "2026-03-01T10:00:00Z",
            "updatedAt": "2026-03-02T10:00:00Z", "author": {"login": "zmre"},
            "labels": {"nodes": [{"name": "bug"}]},
            "repository": {"nameWithOwner": repo, "isPrivate": false},
            "timelineItems": {"pageInfo": {"hasNextPage": false}, "nodes": [
                {"__typename": "MergedEvent", "createdAt": "2026-03-02T10:00:00Z", "actor": {"login": "bob"}},
                {"__typename": "ClosedEvent", "createdAt": "2026-03-02T10:00:00Z", "actor": {"login": "bob"}}]}})
    }

    #[test]
    fn contribution_pages() {
        let page = json!({"pageInfo": {"hasNextPage": false, "endCursor": "x"}, "nodes": [
            {"occurredAt": "2026-03-01T10:00:00Z", "pullRequest": pr_node(5, "o/r")},
            {"occurredAt": "2026-03-01T10:00:00Z", "pullRequest": null}]});
        let items = parse_contributed(&page, "pullRequest", ItemKind::Pr).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].owner_repo, "o/r");
        assert!(!items[0].private);
        assert_eq!(items[0].kind, ItemKind::Pr);
        assert_eq!(items[0].item.number, 5);
        assert_eq!(items[0].item.events[0].kind, EventKind::Merged);
        assert_eq!(items[0].item.labels, vec!["bug"]);
    }

    #[test]
    fn numbered_items() {
        let q = numbered_query(&[5, 9]);
        assert!(q.contains("n5: issueOrPullRequest(number: 5)"));
        assert!(q.contains("n9: issueOrPullRequest(number: 9)"));
        assert!(q.contains("... on Issue {") && q.contains("... on PullRequest {"));
        let mut issue = pr_node(9, "ignored/here");
        issue["__typename"] = json!("Issue");
        let mut pr = pr_node(5, "ignored/here");
        pr["__typename"] = json!("PullRequest");
        let j = json!({"data": {"repository": {"nameWithOwner": "O/R", "isPrivate": true,
            "n5": pr, "n9": issue, "n11": null}}});
        let mut got: Vec<(ItemKind, u64, String, bool)> = parse_numbered(&j)
            .unwrap()
            .into_iter()
            .map(|i| (i.kind, i.item.number, i.owner_repo, i.private))
            .collect();
        got.sort();
        assert_eq!(
            got,
            vec![
                (ItemKind::Issue, 9, "O/R".into(), true),
                (ItemKind::Pr, 5, "O/R".into(), true)
            ]
        );
        assert!(
            parse_numbered(&json!({"data": {"repository": null}}))
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn history_pages() {
        let page = json!({"pageInfo": {"hasNextPage": true, "endCursor": "c"}, "nodes": [
            {"oid": "abc", "committedDate": "2026-12-22T18:57:41Z",
             "message": "Fix it\n\nBody.\n\nCo-authored-by: Claude <noreply@anthropic.com>",
             "parents": {"totalCount": 1}, "author": {"name": "Ann", "email": "a@x"}},
            {"oid": "def", "committedDate": "2026-12-21T00:00:00Z", "message": "Merge x",
             "parents": {"totalCount": 2}, "author": {"name": null, "email": null}}]});
        let commits = parse_history_commits(&page).unwrap();
        assert_eq!(commits.len(), 2);
        assert!(!commits[0].is_merge());
        assert!(commits[1].is_merge());
        assert_eq!(commits[1].author_name, "");
        let c = commits[0].clone().into_commit(vec![]);
        assert_eq!(c.hash, "abc");
        assert_eq!(c.subject, "Fix it");
        assert_eq!(c.coauthors, vec!["Claude"]);
        assert_eq!(
            c.ct,
            parse_time("2026-12-22T18:57:41Z").unwrap().timestamp()
        );
        assert!(parse_history_commits(&json!({"nodes": [{"oid": "x"}]})).is_err());
    }

    #[test]
    fn commit_detail_files() {
        let j = json!({"sha": "abc", "stats": {"additions": 9, "deletions": 1}, "files": [
            {"filename": "src/a.rs", "additions": 8, "deletions": 1, "status": "modified"},
            {"filename": "logo.png", "additions": 0, "deletions": 0, "status": "added"},
            {"filename": "docs/new.md", "previous_filename": "docs/old.md", "additions": 1,
             "deletions": 0, "status": "renamed"}]});
        assert_eq!(
            parse_commit_files(&j),
            vec![
                NumStat {
                    added: 8,
                    removed: 1,
                    path: "src/a.rs".into()
                },
                NumStat {
                    added: 0,
                    removed: 0,
                    path: "logo.png".into()
                },
                NumStat {
                    added: 1,
                    removed: 0,
                    path: "docs/new.md".into()
                },
            ]
        );
        assert!(parse_commit_files(&json!({})).is_empty());
    }

    #[test]
    fn trailers() {
        assert_eq!(
            coauthors("S\n\nBody\n\nCo-authored-by: A <a@x>\nco-authored-by: B <b@x>\n"),
            vec!["A", "B"]
        );
        assert_eq!(
            coauthors("S\r\n\r\nCo-Authored-By: <only@x>\r\n"),
            vec!["only@x"]
        );
        // The subject alone is never a trailer block.
        assert!(coauthors("Co-authored-by: A <a@x>").is_empty());
        // A last paragraph of prose that mentions one is not a trailer block.
        assert!(coauthors("S\n\nThanks to\nCo-authored-by: A <a@x>").is_empty());
        // A quarter is enough with a sign-off.
        assert_eq!(
            coauthors(
                "S\n\nSome prose here\nmore prose\nSigned-off-by: Me <m@x>\nCo-authored-by: A <a@x>"
            ),
            vec!["A"]
        );
        assert!(coauthors("").is_empty());
        assert_eq!(subject("  Fix it  \n\nbody"), "Fix it");
        assert_eq!(subject(""), "");
    }

    #[test]
    fn parallel_map_keeps_order_and_stops_on_errors() {
        let items: Vec<u32> = (0..23).collect();
        assert_eq!(
            par_map(&items, None, |i| Ok(i * 2)).unwrap(),
            items.iter().map(|i| i * 2).collect::<Vec<_>>()
        );
        let err = par_map(&items, None, |i| {
            if *i == 7 {
                Err(Error::new("boom"))
            } else {
                Ok(*i)
            }
        });
        assert_eq!(err, Err(Error::new("boom")));
        assert!(
            par_map(&Vec::<u32>::new(), None, |i| Ok(*i))
                .unwrap()
                .is_empty()
        );
    }
}
