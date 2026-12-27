//! The GitHub half, through `gh api`: `gh` owns auth, hosts and
//! rate-limit errors, so this module only builds queries, pages them by hand
//! (so a run can stop early) and turns the JSON into data. The JSON parsers
//! are pure and tested below with captured shapes.

use std::collections::{HashMap, HashSet};
use std::process::{Command, Stdio};

use chrono::{DateTime, NaiveDate, Utc};
use serde_json::Value;

use crate::error::{Error, Result};

/// Repository counts and the default branch, fetched first so the
/// star/fork/watcher lists are only read when their counts moved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Overview {
    pub default_branch: Option<String>,
    pub stars: i64,
    pub forks: i64,
    pub watchers: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EventKind {
    /// A close, with GitHub's `stateReason` (`COMPLETED`, `NOT_PLANNED`,
    /// `DUPLICATE`, or none).
    Closed(Option<String>),
    Reopened,
    Merged,
}

/// A timeline event after the opening.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Event {
    pub kind: EventKind,
    pub at: DateTime<Utc>,
    pub actor: String,
}

/// An issue or a pull request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub number: u64,
    pub title: String,
    pub created: DateTime<Utc>,
    pub updated: DateTime<Utc>,
    pub author: String,
    pub labels: Vec<String>,
    pub events: Vec<Event>,
    /// More timeline events exist than the one page fetched.
    pub truncated: bool,
}

/// A stargazer, fork owner or watcher, with when they joined if GitHub says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Member {
    pub login: String,
    pub at: Option<DateTime<Utc>>,
}

/// One commit's author as GitHub knows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommitAuthor {
    pub login: Option<String>,
    pub email: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrafficDay {
    pub date: NaiveDate,
    pub count: i64,
    pub uniques: i64,
}

/// The login GitHub shows for a deleted account.
const GHOST: &str = "ghost";

pub struct Gh {
    owner: String,
    name: String,
}

/// What `gh api` answered when it failed.
enum GhFailure {
    /// HTTP 403: no push access (traffic needs it).
    Forbidden,
    /// The hour's requests are used up, which is a 403 too.
    RateLimited,
    Other(String),
}

impl GhFailure {
    /// The error for a call that needs its answer, named `what`.
    fn error(self, what: &str) -> Error {
        match self {
            Self::Forbidden => Error::new(format!("gh api {what}: HTTP 403")),
            Self::RateLimited => Error::new(format!(
                "gh api {what}: GitHub's rate limit is used up; try again later"
            )),
            Self::Other(msg) => Error::new(msg),
        }
    }
}

/// Which failure `stderr` from `gh api` is.
fn gh_failure(stderr: &str) -> GhFailure {
    let stderr = stderr.trim();
    if stderr.to_ascii_lowercase().contains("rate limit") {
        GhFailure::RateLimited
    } else if stderr.contains("HTTP 403") {
        GhFailure::Forbidden
    } else {
        GhFailure::Other(format!("gh api failed: {stderr}"))
    }
}

/// What the traffic endpoint answered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Traffic {
    Days(Vec<TrafficDay>),
    /// Reading traffic needs push access.
    NoAccess,
    RateLimited,
}

fn run_gh(args: &[String]) -> std::result::Result<String, GhFailure> {
    let out = Command::new("gh")
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| GhFailure::Other(format!("couldn't run gh: {e}")))?;
    if out.status.success() {
        return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
    }
    Err(gh_failure(&String::from_utf8_lossy(&out.stderr)))
}

/// The item fields the issue and pull-request queries share.
pub(crate) const ITEM_FIELDS: &str = "number title createdAt updatedAt author { login } \
    labels(first: 30) { nodes { name } }";

impl Gh {
    pub fn new(owner: &str, name: &str) -> Self {
        Self {
            owner: owner.to_string(),
            name: name.to_string(),
        }
    }

    /// One GraphQL call. `vars` are string variables (`-f`, so a numeric-
    /// looking repo name stays a string); absent ones are null in GraphQL.
    pub(crate) fn graphql(&self, query: &str, vars: &[(&str, String)]) -> Result<Value> {
        let base = [("owner", self.owner.clone()), ("name", self.name.clone())];
        let args: Vec<String> = ["api", "graphql", "-f"]
            .into_iter()
            .map(String::from)
            .chain([format!("query={query}")])
            .chain(
                base.iter()
                    .chain(vars)
                    .flat_map(|(k, v)| ["-f".to_string(), format!("{k}={v}")]),
            )
            .collect();
        let text = run_gh(&args).map_err(|f| f.error("graphql"))?;
        let json: Value = serde_json::from_str(&text)?;
        if let Some(errors) = json.get("errors").filter(|e| !e.is_null()) {
            return Err(Error::new(format!("GitHub GraphQL error: {errors}")));
        }
        Ok(json)
    }

    /// Page a connection by its cursor. `query` must declare `$cursor` and
    /// select `pageInfo { hasNextPage endCursor }` on the connection found at
    /// `path` under `data`. `on_page` gets each page's connection and says
    /// whether to keep going.
    pub(crate) fn paged(
        &self,
        query: &str,
        vars: &[(&str, String)],
        path: &[&str],
        mut on_page: impl FnMut(&Value) -> Result<bool>,
    ) -> Result<()> {
        let mut cursor: Option<String> = None;
        loop {
            let all_vars: Vec<(&str, String)> = vars
                .iter()
                .cloned()
                .chain(cursor.clone().map(|c| ("cursor", c)))
                .collect();
            let json = self.graphql(query, &all_vars)?;
            let conn = path
                .iter()
                .fold(json.get("data"), |v, key| v.and_then(|v| v.get(key)))
                .filter(|v| !v.is_null());
            let Some(conn) = conn else {
                return Ok(());
            };
            if !on_page(conn)? {
                return Ok(());
            }
            let info = &conn["pageInfo"];
            match (info["hasNextPage"].as_bool(), info["endCursor"].as_str()) {
                (Some(true), Some(next)) => cursor = Some(next.to_string()),
                _ => return Ok(()),
            }
        }
    }

    pub fn overview(&self) -> Result<Overview> {
        let json = self.graphql(
            "query($owner: String!, $name: String!) { repository(owner: $owner, name: $name) { \
             defaultBranchRef { name } stargazerCount forkCount watchers { totalCount } } }",
            &[],
        )?;
        parse_overview(&json)
    }

    /// Issues updated since `since` (all of them when `None`).
    pub fn issues(&self, since: Option<DateTime<Utc>>) -> Result<Vec<Item>> {
        let query = format!(
            "query($owner: String!, $name: String!, $cursor: String, $since: DateTime) {{ \
             repository(owner: $owner, name: $name) {{ \
             issues(first: 50, after: $cursor, orderBy: {{field: CREATED_AT, direction: ASC}}, \
             filterBy: {{since: $since}}) {{ pageInfo {{ hasNextPage endCursor }} nodes {{ {ITEM_FIELDS} \
             timelineItems(first: 100, itemTypes: [CLOSED_EVENT, REOPENED_EVENT]) {{ pageInfo {{ hasNextPage }} nodes {{ \
             __typename ... on ClosedEvent {{ createdAt stateReason actor {{ login }} }} \
             ... on ReopenedEvent {{ createdAt actor {{ login }} }} }} }} }} }} }} }}"
        );
        let vars: Vec<(&str, String)> = since
            .map(|s| {
                (
                    "since",
                    s.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
                )
            })
            .into_iter()
            .collect();
        let mut items = Vec::new();
        self.paged(&query, &vars, &["repository", "issues"], |conn| {
            items.extend(parse_items(conn)?);
            Ok(true)
        })?;
        Ok(items)
    }

    /// Pull requests, most recently updated first, stopping at the first
    /// page that reaches back past `cutoff`.
    pub fn pull_requests(&self, cutoff: Option<DateTime<Utc>>) -> Result<Vec<Item>> {
        let query = format!(
            "query($owner: String!, $name: String!, $cursor: String) {{ \
             repository(owner: $owner, name: $name) {{ \
             pullRequests(first: 50, after: $cursor, orderBy: {{field: UPDATED_AT, direction: DESC}}) {{ \
             pageInfo {{ hasNextPage endCursor }} nodes {{ {ITEM_FIELDS} \
             timelineItems(first: 100, itemTypes: [CLOSED_EVENT, REOPENED_EVENT, MERGED_EVENT]) {{ \
             pageInfo {{ hasNextPage }} nodes {{ __typename ... on ClosedEvent {{ createdAt actor {{ login }} }} \
             ... on ReopenedEvent {{ createdAt actor {{ login }} }} \
             ... on MergedEvent {{ createdAt actor {{ login }} }} }} }} }} }} }} }}"
        );
        let mut items = Vec::new();
        self.paged(&query, &[], &["repository", "pullRequests"], |conn| {
            let page = parse_items(conn)?;
            let reached_cutoff = cutoff.is_some_and(|c| page.iter().any(|i| i.updated < c));
            items.extend(
                page.into_iter()
                    .filter(|i| cutoff.is_none_or(|c| i.updated >= c)),
            );
            Ok(!reached_cutoff)
        })?;
        Ok(items)
    }

    pub fn stargazers(&self) -> Result<Vec<Member>> {
        self.members(
            "stargazers(first: 100, after: $cursor) { pageInfo { hasNextPage endCursor } \
             edges { starredAt node { login } } }",
            "stargazers",
            parse_stargazers,
        )
    }

    pub fn forks(&self) -> Result<Vec<Member>> {
        self.members(
            "forks(first: 100, after: $cursor) { pageInfo { hasNextPage endCursor } \
             nodes { createdAt owner { login } } }",
            "forks",
            parse_forks,
        )
    }

    pub fn watchers(&self) -> Result<Vec<Member>> {
        self.members(
            "watchers(first: 100, after: $cursor) { pageInfo { hasNextPage endCursor } \
             nodes { login } }",
            "watchers",
            parse_watchers,
        )
    }

    fn members(
        &self,
        selection: &str,
        conn: &str,
        parse: fn(&Value) -> Vec<Member>,
    ) -> Result<Vec<Member>> {
        let query = format!(
            "query($owner: String!, $name: String!, $cursor: String) {{ \
             repository(owner: $owner, name: $name) {{ {selection} }} }}"
        );
        let mut out = Vec::new();
        self.paged(&query, &[], &["repository", conn], |page| {
            out.extend(parse(page));
            Ok(true)
        })?;
        Ok(out)
    }

    /// GitHub's author for each commit in `wanted`, walking the history of
    /// `tip` newest first and stopping once all are found. A tip GitHub
    /// doesn't have yields an empty map (the email fallbacks take over).
    pub fn commit_authors(
        &self,
        tip: &str,
        wanted: &HashSet<String>,
    ) -> Result<HashMap<String, CommitAuthor>> {
        let query = "query($owner: String!, $name: String!, $cursor: String, $oid: GitObjectID!) { \
             repository(owner: $owner, name: $name) { object(oid: $oid) { ... on Commit { \
             history(first: 100, after: $cursor) { pageInfo { hasNextPage endCursor } \
             nodes { oid author { email user { login } } } } } } } }";
        let mut found = HashMap::new();
        self.paged(
            query,
            &[("oid", tip.to_string())],
            &["repository", "object", "history"],
            |page| {
                found.extend(
                    parse_history(page)
                        .into_iter()
                        .filter(|(oid, _)| wanted.contains(oid)),
                );
                Ok(found.len() < wanted.len())
            },
        )?;
        Ok(found)
    }

    /// Daily traffic.
    pub fn traffic(&self, endpoint: &str) -> Result<Traffic> {
        let path = format!("repos/{}/{}/traffic/{endpoint}", self.owner, self.name);
        match run_gh(&["api".to_string(), path]) {
            Ok(text) => Ok(Traffic::Days(parse_traffic(
                &serde_json::from_str(&text)?,
                endpoint,
            )?)),
            Err(GhFailure::Forbidden) => Ok(Traffic::NoAccess),
            Err(GhFailure::RateLimited) => Ok(Traffic::RateLimited),
            Err(GhFailure::Other(msg)) => Err(Error::new(msg)),
        }
    }

    /// Every published release, through REST: GraphQL's `ReleaseAsset` has
    /// no numeric id, and the id is what ties a running count to one upload.
    /// Paged until a short page.
    pub fn releases(&self) -> Result<Vec<Release>> {
        let mut out = Vec::new();
        for page in 1.. {
            let path = format!(
                "repos/{}/{}/releases?per_page={RELEASES_PER_PAGE}&page={page}",
                self.owner, self.name
            );
            let text = run_gh(&["api".to_string(), path]).map_err(|f| f.error("releases"))?;
            let json: Value = serde_json::from_str(&text)?;
            out.extend(parse_releases(&json)?);
            if json.as_array().map_or(0, Vec::len) < RELEASES_PER_PAGE {
                return Ok(out);
            }
        }
        Ok(out)
    }
}

fn str_at<'a>(v: &'a Value, path: &[&str]) -> Option<&'a str> {
    path.iter().try_fold(v, |v, k| v.get(k))?.as_str()
}

pub fn parse_time(s: &str) -> Result<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(s)
        .map(|t| t.with_timezone(&Utc))
        .map_err(|_| Error::new(format!("bad timestamp from GitHub: {s}")))
}

fn time_at(v: &Value, key: &str) -> Result<DateTime<Utc>> {
    parse_time(
        v.get(key)
            .and_then(Value::as_str)
            .ok_or_else(|| Error::new(format!("GitHub node without {key}")))?,
    )
}

/// A login, or `ghost` for a deleted account (GitHub returns null).
fn login_of(v: &Value) -> String {
    v.get("login")
        .and_then(Value::as_str)
        .unwrap_or(GHOST)
        .to_string()
}

pub fn parse_overview(json: &Value) -> Result<Overview> {
    let repo = &json["data"]["repository"];
    if repo.is_null() {
        return Err(Error::new(
            "GitHub repository not found (check --repo and gh auth)",
        ));
    }
    let count = |v: &Value| v.as_i64().unwrap_or(0);
    Ok(Overview {
        default_branch: str_at(repo, &["defaultBranchRef", "name"]).map(String::from),
        stars: count(&repo["stargazerCount"]),
        forks: count(&repo["forkCount"]),
        watchers: count(&repo["watchers"]["totalCount"]),
    })
}

fn parse_event(node: &Value) -> Result<Option<Event>> {
    let kind = match node["__typename"].as_str() {
        Some("ClosedEvent") => EventKind::Closed(node["stateReason"].as_str().map(String::from)),
        Some("ReopenedEvent") => EventKind::Reopened,
        Some("MergedEvent") => EventKind::Merged,
        _ => return Ok(None),
    };
    Ok(Some(Event {
        kind,
        at: time_at(node, "createdAt")?,
        actor: login_of(&node["actor"]),
    }))
}

/// The `nodes` of an `issues` or `pullRequests` connection page.
pub fn parse_items(conn: &Value) -> Result<Vec<Item>> {
    conn["nodes"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter(|n| !n.is_null())
        .map(|n| {
            let timeline = &n["timelineItems"];
            let nodes = timeline["nodes"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_default();
            let events = nodes
                .iter()
                .map(parse_event)
                .collect::<Result<Vec<_>>>()?
                .into_iter()
                .flatten()
                .collect();
            Ok(Item {
                number: n["number"]
                    .as_u64()
                    .ok_or_else(|| Error::new("GitHub item without a number"))?,
                title: n["title"].as_str().unwrap_or_default().to_string(),
                created: time_at(n, "createdAt")?,
                updated: time_at(n, "updatedAt")?,
                author: login_of(&n["author"]),
                labels: n["labels"]["nodes"]
                    .as_array()
                    .map(Vec::as_slice)
                    .unwrap_or_default()
                    .iter()
                    .filter_map(|l| l["name"].as_str().map(String::from))
                    .collect(),
                events,
                // Not `totalCount`: GitHub counts every timeline item there,
                // ignoring the `itemTypes` filter.
                truncated: timeline["pageInfo"]["hasNextPage"].as_bool() == Some(true),
            })
        })
        .collect()
}

fn opt_time(v: &Value, key: &str) -> Option<DateTime<Utc>> {
    v.get(key)
        .and_then(Value::as_str)
        .and_then(|s| parse_time(s).ok())
}

pub fn parse_stargazers(conn: &Value) -> Vec<Member> {
    conn["edges"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .map(|e| Member {
            login: login_of(&e["node"]),
            at: opt_time(e, "starredAt"),
        })
        .collect()
}

pub fn parse_forks(conn: &Value) -> Vec<Member> {
    conn["nodes"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .map(|n| Member {
            login: login_of(&n["owner"]),
            at: opt_time(n, "createdAt"),
        })
        .collect()
}

pub fn parse_watchers(conn: &Value) -> Vec<Member> {
    conn["nodes"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .map(|n| Member {
            login: login_of(n),
            at: None,
        })
        .collect()
}

/// `oid → author` from a commit `history` page.
pub fn parse_history(conn: &Value) -> Vec<(String, CommitAuthor)> {
    conn["nodes"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter_map(|n| {
            Some((
                n["oid"].as_str()?.to_string(),
                CommitAuthor {
                    login: str_at(n, &["author", "user", "login"]).map(String::from),
                    email: str_at(n, &["author", "email"])
                        .unwrap_or_default()
                        .to_string(),
                },
            ))
        })
        .collect()
}

/// `/traffic/views` or `/traffic/clones`: the days are under the endpoint's
/// own key, each a UTC-midnight timestamp (written as given).
pub fn parse_traffic(json: &Value, endpoint: &str) -> Result<Vec<TrafficDay>> {
    json[endpoint]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .map(|d| {
            Ok(TrafficDay {
                date: time_at(d, "timestamp")?.date_naive(),
                count: d["count"].as_i64().unwrap_or(0),
                uniques: d["uniques"].as_i64().unwrap_or(0),
            })
        })
        .collect()
}

/// A published release and its uploaded assets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub tag: String,
    pub prerelease: bool,
    pub published: DateTime<Utc>,
    pub author: String,
    pub assets: Vec<Asset>,
}

/// A release asset and GitHub's running download total for it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Asset {
    pub id: u64,
    pub name: String,
    pub downloads: i64,
}

const RELEASES_PER_PAGE: usize = 100;

/// One `/releases` page. Drafts (no `published_at`) are dropped, and so are
/// assets still uploading (`state` other than `uploaded`).
pub fn parse_releases(json: &Value) -> Result<Vec<Release>> {
    json.as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter(|r| r["draft"].as_bool() != Some(true))
        .filter(|r| r["published_at"].is_string())
        .map(|r| {
            Ok(Release {
                tag: r["tag_name"]
                    .as_str()
                    .ok_or_else(|| Error::new("GitHub release without a tag_name"))?
                    .to_string(),
                prerelease: r["prerelease"].as_bool() == Some(true),
                published: time_at(r, "published_at")?,
                author: login_of(&r["author"]),
                assets: r["assets"]
                    .as_array()
                    .map(Vec::as_slice)
                    .unwrap_or_default()
                    .iter()
                    .filter(|a| a["state"].as_str() == Some("uploaded"))
                    .filter_map(|a| {
                        Some(Asset {
                            id: a["id"].as_u64()?,
                            name: a["name"].as_str()?.to_string(),
                            downloads: a["download_count"].as_i64().unwrap_or(0),
                        })
                    })
                    .collect(),
            })
        })
        .collect()
}

/// One REST GET through `gh api` (`path` may carry a query string), as JSON.
pub(crate) fn rest_json(path: &str) -> Result<Value> {
    let text = run_gh(&["api".to_string(), path.to_string()]).map_err(|f| f.error(path))?;
    Ok(serde_json::from_str(&text)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn overview() {
        let j = json!({"data": {"repository": {"defaultBranchRef": {"name": "main"},
            "stargazerCount": 11, "forkCount": 2, "watchers": {"totalCount": 3}}}});
        assert_eq!(
            parse_overview(&j).unwrap(),
            Overview {
                default_branch: Some("main".into()),
                stars: 11,
                forks: 2,
                watchers: 3
            }
        );
        assert!(parse_overview(&json!({"data": {"repository": null}})).is_err());
    }

    #[test]
    fn items_with_timelines() {
        let conn = json!({"pageInfo": {"hasNextPage": false, "endCursor": null}, "nodes": [
            {"number": 165, "title": "Fix, things", "createdAt": "2026-12-06T05:51:48Z",
             "updatedAt": "2026-12-06T16:26:35Z", "author": {"login": "zmre"},
             "labels": {"nodes": [{"name": "bug"}, {"name": "area, ui"}]},
             "timelineItems": {"totalCount": 5, "pageInfo": {"hasNextPage": false}, "nodes": [
                {"__typename": "MergedEvent", "createdAt": "2026-12-06T16:26:35Z", "actor": {"login": "zmre"}},
                {"__typename": "ClosedEvent", "createdAt": "2026-12-06T16:26:35Z",
                 "stateReason": "COMPLETED", "actor": null}]}},
            {"number": 7, "title": "Ghosted", "createdAt": "2026-01-01T00:00:00Z",
             "updatedAt": "2026-01-02T00:00:00Z", "author": null,
             "labels": {"nodes": []},
             "timelineItems": {"totalCount": 101, "pageInfo": {"hasNextPage": true}, "nodes": [{}]}}
        ]});
        let items = parse_items(&conn).unwrap();
        assert_eq!(items.len(), 2);
        let pr = &items[0];
        assert_eq!(pr.number, 165);
        assert_eq!(pr.labels, vec!["bug", "area, ui"]);
        assert_eq!(pr.events.len(), 2);
        assert_eq!(pr.events[0].kind, EventKind::Merged);
        assert_eq!(
            pr.events[1].kind,
            EventKind::Closed(Some("COMPLETED".into()))
        );
        assert_eq!(pr.events[1].actor, "ghost");
        assert!(!pr.truncated);
        assert_eq!(items[1].author, "ghost");
        assert!(items[1].events.is_empty());
        assert!(items[1].truncated);
    }

    #[test]
    fn item_without_number_is_an_error() {
        let conn = json!({"nodes": [{"createdAt": "2026-01-01T00:00:00Z",
            "updatedAt": "2026-01-01T00:00:00Z"}]});
        assert!(parse_items(&conn).is_err());
    }

    #[test]
    fn members() {
        let stars = json!({"edges": [
            {"starredAt": "2026-12-02T10:00:00Z", "node": {"login": "colindean"}}]});
        assert_eq!(
            parse_stargazers(&stars),
            vec![Member {
                login: "colindean".into(),
                at: Some(parse_time("2026-12-02T10:00:00Z").unwrap())
            }]
        );
        let forks =
            json!({"nodes": [{"createdAt": "2026-12-03T00:00:00Z", "owner": {"login": "a"}}]});
        assert_eq!(parse_forks(&forks)[0].login, "a");
        let watchers = json!({"nodes": [{"login": "w"}]});
        assert_eq!(
            parse_watchers(&watchers),
            vec![Member {
                login: "w".into(),
                at: None
            }]
        );
    }

    #[test]
    fn history() {
        let page = json!({"nodes": [
            {"oid": "abc", "author": {"email": "a@x", "user": {"login": "ann"}}},
            {"oid": "def", "author": {"email": "bot@x", "user": null}}]});
        assert_eq!(
            parse_history(&page),
            vec![
                (
                    "abc".to_string(),
                    CommitAuthor {
                        login: Some("ann".into()),
                        email: "a@x".into()
                    }
                ),
                (
                    "def".to_string(),
                    CommitAuthor {
                        login: None,
                        email: "bot@x".into()
                    }
                ),
            ]
        );
    }

    #[test]
    fn traffic() {
        let j = json!({"count": 30, "uniques": 3, "views": [
            {"timestamp": "2026-11-22T00:00:00Z", "count": 22, "uniques": 1},
            {"timestamp": "2026-11-23T00:00:00Z", "count": 8, "uniques": 2}]});
        let days = parse_traffic(&j, "views").unwrap();
        assert_eq!(
            days,
            vec![
                TrafficDay {
                    date: NaiveDate::from_ymd_opt(2026, 11, 22).unwrap(),
                    count: 22,
                    uniques: 1
                },
                TrafficDay {
                    date: NaiveDate::from_ymd_opt(2026, 11, 23).unwrap(),
                    count: 8,
                    uniques: 2
                },
            ]
        );
        assert!(parse_traffic(&j, "clones").unwrap().is_empty());
    }

    #[test]
    fn a_rate_limits_403_is_not_missing_access() {
        for stderr in [
            "gh: API rate limit exceeded for user ID 1. (HTTP 403)",
            "gh: You have exceeded a secondary rate limit. (HTTP 403)\n",
        ] {
            assert!(
                matches!(gh_failure(stderr), GhFailure::RateLimited),
                "{stderr}"
            );
        }
        assert!(matches!(
            gh_failure("gh: Must have push access to repository (HTTP 403)"),
            GhFailure::Forbidden
        ));
        assert!(matches!(
            gh_failure("gh: Not Found (HTTP 404)"),
            GhFailure::Other(msg) if msg.contains("404")
        ));
    }

    #[test]
    fn releases_skip_drafts_and_unfinished_assets() {
        let j = json!([
            {"tag_name": "v0.5.0", "draft": false, "prerelease": false,
             "published_at": "2026-12-06T23:22:21Z", "author": {"login": "github-actions[bot]"},
             "assets": [
                {"id": 842989670, "name": "Ledgeline-0.5.0-arm64.dmg", "download_count": 11, "state": "uploaded"},
                {"id": 842989671, "name": "half.zip", "download_count": 0, "state": "starter"}]},
            {"tag_name": "v0.6.0", "draft": true, "prerelease": false,
             "published_at": null, "author": {"login": "zmre"}, "assets": []},
            {"tag_name": "v0.6.0-rc1", "draft": false, "prerelease": true,
             "published_at": "2026-12-10T00:00:00Z", "author": null, "assets": []}
        ]);
        let got = parse_releases(&j).unwrap();
        assert_eq!(
            got,
            vec![
                Release {
                    tag: "v0.5.0".into(),
                    prerelease: false,
                    published: parse_time("2026-12-06T23:22:21Z").unwrap(),
                    author: "github-actions[bot]".into(),
                    assets: vec![Asset {
                        id: 842989670,
                        name: "Ledgeline-0.5.0-arm64.dmg".into(),
                        downloads: 11
                    }],
                },
                Release {
                    tag: "v0.6.0-rc1".into(),
                    prerelease: true,
                    published: parse_time("2026-12-10T00:00:00Z").unwrap(),
                    author: "ghost".into(),
                    assets: vec![],
                },
            ]
        );
        assert!(parse_releases(&json!([])).unwrap().is_empty());
        assert!(
            parse_releases(&json!([{"published_at": "2026-12-10T00:00:00Z"}])).is_err(),
            "a release without a tag"
        );
    }
}
