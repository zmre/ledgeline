//! The shipped per-repository GitHub recipes (recipes/github/github-repo-*)
//! against a fake GitHub on 127.0.0.1: issues and pull requests opened,
//! their closes, reopens and merges from the newest-first events list,
//! stars (which need their own `Accept` header), forks, and daily traffic
//! (UTC days, today's left out). Then each CSV through hledger with its
//! rules file, when hledger is installed, against the entries
//! ledgeline-repo-journal writes for the same activity. Made-up data, no
//! network.

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};

use axum::Router;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use chrono::DateTime;
use ledgeline_fetcher::auth::{MemoryStore, Profiles};
use ledgeline_fetcher::http::Clock;
use ledgeline_fetcher::{Fetcher, Output, Recipe, RunOptions};
use serde_json::{Value, json};

mod common;
use common::{FakeClock, crate_dir, hledger, hledger_print, normalized, recipe_dir};

const TOKEN: &str = "test-token";
const REPO: &str = "/repos/acme/widgets";
/// Events per page of the events list.
const EVENTS_PAGE: usize = 4;

// ------------------------------------------------------------- fake GitHub

#[derive(Default)]
struct Fake {
    base: OnceLock<String>,
    /// Pages of the events list served.
    event_pages: AtomicUsize,
}

fn authorized(headers: &HeaderMap) -> bool {
    headers.get("authorization").and_then(|v| v.to_str().ok()) == Some(&format!("Bearer {TOKEN}"))
}

fn issue(
    number: u64,
    title: &str,
    user: &str,
    created: &str,
    updated: &str,
    pr: Option<Option<&str>>,
    labels: &[&str],
) -> Value {
    let base = json!({
        "number": number,
        "title": title,
        "user": {"login": user},
        "created_at": created,
        "updated_at": updated,
        "state_reason": null,
        "labels": labels.iter().map(|l| json!({"name": l, "color": "f00"})).collect::<Vec<_>>()
    });
    match pr {
        Some(merged_at) => {
            let mut with_pr = base;
            with_pr["pull_request"] = json!({
                "url": format!("https://api.github.test{REPO}/pulls/{number}"),
                "merged_at": merged_at
            });
            with_pr
        }
        None => base,
    }
}

/// Issue 1 (opened 11-30, closed, reopened), PR 2 (merged, no labels),
/// PR 3 (a bot's, closed unmerged), issue 4 (opened long ago, closed as not
/// planned).
fn issues() -> Vec<Value> {
    vec![
        issue(
            4,
            "Old idea",
            "carol",
            "2026-10-01T10:00:00Z",
            "2026-12-03T15:00:00Z",
            None,
            &["idea", "area: ui", "ui, ux [beta]"],
        ),
        issue(
            1,
            "Crash; on empty",
            "alice",
            "2026-11-30T17:00:00Z",
            "2026-12-06T15:00:00Z",
            None,
            &["bug"],
        ),
        issue(
            2,
            "Add parser",
            "bob",
            "2026-12-02T01:00:00Z",
            "2026-12-02T03:00:00Z",
            Some(Some("2026-12-02T03:00:00Z")),
            &[],
        ),
        issue(
            3,
            "Bump serde",
            "dependabot[bot]",
            "2026-12-03T12:00:00Z",
            "2026-12-08T15:00:00Z",
            Some(None),
            &["dependencies", "rust"],
        ),
    ]
}

fn issue_by_number(number: u64, state_reason: Option<&str>) -> Value {
    let mut found = issues()
        .into_iter()
        .find(|i| i["number"] == json!(number))
        .expect("issue");
    found["state_reason"] = json!(state_reason);
    found
}

/// Newest first, as GitHub lists them. Issue 1 is open again, so its
/// reason reads `reopened` on every event.
fn events() -> Vec<Value> {
    let e = |id: u64, event: &str, actor: &str, at: &str, issue: Value| json!({"id": id, "event": event, "actor": {"login": actor}, "created_at": at, "issue": issue});
    vec![
        e(
            9,
            "closed",
            "dependabot[bot]",
            "2026-12-08T15:00:00Z",
            issue_by_number(3, None),
        ),
        e(
            8,
            "reopened",
            "alice",
            "2026-12-06T15:00:00Z",
            issue_by_number(1, Some("reopened")),
        ),
        e(
            7,
            "labeled",
            "alice",
            "2026-12-05T15:00:00Z",
            issue_by_number(1, Some("reopened")),
        ),
        e(
            6,
            "closed",
            "carol",
            "2026-12-04T15:00:00Z",
            issue_by_number(1, Some("reopened")),
        ),
        // 12-03 15:00 UTC.
        e(
            5,
            "closed",
            "carol",
            "2026-12-03T15:00:00Z",
            issue_by_number(4, Some("not_planned")),
        ),
        // A merge is a `merged` and a `closed` event at the same moment;
        // 03:00 UTC on 12-02 is still 12-01 in -07:00.
        e(
            4,
            "merged",
            "alice",
            "2026-12-02T03:00:00Z",
            issue_by_number(2, None),
        ),
        e(
            3,
            "closed",
            "alice",
            "2026-12-02T03:00:00Z",
            issue_by_number(2, None),
        ),
        // Before the range: the page holding it is the last one read.
        e(
            2,
            "referenced",
            "bob",
            "2026-11-20T10:00:00Z",
            issue_by_number(4, None),
        ),
        e(
            1,
            "closed",
            "carol",
            "2026-10-02T10:00:00Z",
            issue_by_number(4, Some("not_planned")),
        ),
    ]
}

fn paged(fake: &Fake, path: &str, items: Vec<Value>, page: usize, size: usize) -> Response {
    let body = Value::Array(
        items
            .iter()
            .skip((page - 1) * size)
            .take(size)
            .cloned()
            .collect(),
    );
    let more = page * size < items.len();
    let base = fake.base.get().cloned().unwrap_or_default();
    if more {
        let next = format!(
            "<{base}{}?page={}>; rel=\"next\"",
            path.trim_start_matches('/'),
            page + 1
        );
        ([("link", next)], body.to_string()).into_response()
    } else {
        body.to_string().into_response()
    }
}

fn page_of(query: &HashMap<String, String>) -> usize {
    query.get("page").and_then(|p| p.parse().ok()).unwrap_or(1)
}

async fn list_issues(
    State(_fake): State<Arc<Fake>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    if !authorized(&headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let since = query
        .get("since")
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok());
    let Some(since) = since else {
        return (StatusCode::UNPROCESSABLE_ENTITY, "no since").into_response();
    };
    let updated = |i: &Value| {
        DateTime::parse_from_rfc3339(i["updated_at"].as_str().unwrap_or_default()).expect("date")
    };
    let mut found: Vec<Value> = issues()
        .into_iter()
        .filter(|i| updated(i) >= since)
        .collect();
    found.sort_by_key(|i| i["created_at"].as_str().unwrap_or_default().to_string());
    Value::Array(found).to_string().into_response()
}

async fn list_events(
    State(fake): State<Arc<Fake>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    if !authorized(&headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    fake.event_pages.fetch_add(1, Ordering::SeqCst);
    paged(
        &fake,
        &format!("{REPO}/issues/events"),
        events(),
        page_of(&query),
        EVENTS_PAGE,
    )
}

async fn stargazers(State(_fake): State<Arc<Fake>>, headers: HeaderMap) -> Response {
    if !authorized(&headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let users = [
        ("colin", "2026-12-02T07:00:00Z"),
        ("simon", "2026-12-04T02:00:00Z"),
    ];
    // Without the star media type GitHub sends bare users, without dates.
    let starred = headers
        .get_all("accept")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .collect::<Vec<_>>()
        == ["application/vnd.github.star+json"];
    let body: Vec<Value> = users
        .iter()
        .map(|(login, at)| {
            if starred {
                json!({"starred_at": at, "user": {"login": login}})
            } else {
                json!({"login": login})
            }
        })
        .collect();
    Value::Array(body).to_string().into_response()
}

async fn forks(State(_fake): State<Arc<Fake>>, headers: HeaderMap) -> Response {
    if !authorized(&headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    json!([{"full_name": "dave/widgets", "owner": {"login": "dave"}, "created_at": "2026-12-05T10:00:00Z"}])
        .to_string()
        .into_response()
}

/// 12-07 and 12-09 had traffic, 12-08 none; 12-10 is today and still
/// counting.
fn traffic(kind: &str, counts: [(u64, u64); 4]) -> Value {
    let days = ["2026-12-07", "2026-12-08", "2026-12-09", "2026-12-10"];
    let list: Vec<Value> = days
        .iter()
        .zip(counts)
        .map(|(d, (count, uniques))| json!({"timestamp": format!("{d}T00:00:00Z"), "count": count, "uniques": uniques}))
        .collect();
    json!({"count": 0, "uniques": 0, kind: list})
}

async fn views(State(_fake): State<Arc<Fake>>, headers: HeaderMap) -> Response {
    if !authorized(&headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    traffic("views", [(41, 3), (0, 0), (7, 2), (99, 9)])
        .to_string()
        .into_response()
}

async fn clones(State(_fake): State<Arc<Fake>>, headers: HeaderMap) -> Response {
    if !authorized(&headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    traffic("clones", [(12, 4), (0, 0), (3, 1), (50, 5)])
        .to_string()
        .into_response()
}

async fn serve() -> (Arc<Fake>, String) {
    let fake = Arc::new(Fake::default());
    let app = Router::new()
        .route(&format!("{REPO}/issues"), get(list_issues))
        .route(&format!("{REPO}/issues/events"), get(list_events))
        .route(&format!("{REPO}/stargazers"), get(stargazers))
        .route(&format!("{REPO}/forks"), get(forks))
        .route(&format!("{REPO}/traffic/views"), get(views))
        .route(&format!("{REPO}/traffic/clones"), get(clones))
        .with_state(Arc::clone(&fake));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move { axum::serve(listener, app).await.expect("serve") });
    fake.base.set(format!("http://{addr}/")).expect("base once");
    (fake, addr.to_string())
}

// ------------------------------------------------------------------- runs

/// A shipped recipe, pointed at the fake, for acme/widgets from 11-29 to
/// 12-10 (the fake's "today").
async fn run(addr: &str, name: &str, extra: &[&str]) -> Output {
    let cache = tempfile::tempdir().expect("tempdir");
    let args: Vec<String> = [
        format!("@{}", recipe_dir().join(format!("{name}.largs")).display()),
        format!(
            "--spec={}",
            crate_dir()
                .join("tests/fixtures/spec/github-repo.json")
                .display()
        ),
        format!("--server=http://{addr}"),
        format!("--cache-dir={}", cache.path().display()),
        "--var=owner=acme".to_string(),
        "--var=repo=widgets".to_string(),
        "--since=2026-11-29".to_string(),
    ]
    .into_iter()
    .chain(extra.iter().map(|s| s.to_string()))
    .collect();
    let recipe = Recipe::from_args(&args, &crate_dir()).expect("recipe");
    let host = addr.to_string();
    let profiles = Profiles::new(Arc::new(MemoryStore::new())).with_env(move |key| match key {
        "LEDGELINE_FETCHER_TOKEN_GITHUB" => Some(TOKEN.to_string()),
        "LEDGELINE_FETCHER_HOST_GITHUB" => Some(host.clone()),
        _ => None,
    });
    let clock = FakeClock::at("2026-12-10T20:00:00Z");
    let out = Fetcher::new(profiles)
        .with_clock(clock as Arc<dyn Clock>)
        .run(&recipe, &RunOptions::default())
        .await
        .expect("run");
    assert!(out.warnings.is_empty(), "{name}: {:?}", out.warnings);
    out
}

fn csv(out: &Output) -> String {
    String::from_utf8(out.to_csv().expect("csv")).expect("utf8")
}

/// The local-time recipes run in -07:00, as the journal they mirror was.
const WEST: &str = "--tz=-07:00";

// -------------------------------------------------------------------- tests

#[tokio::test]
async fn opened_lists_issues_and_prs_created_in_the_range() {
    let (_fake, addr) = serve().await;
    let out = run(&addr, "github-repo-opened", &[WEST]).await;
    let pr = |n: u64| format!("https://api.github.test{REPO}/pulls/{n}");
    assert_eq!(
        csv(&out),
        format!(
            "date,id,user,title,pr,owner,repo,labels\n\
             2026-11-30,1,alice,\"Crash, on empty\",,acme,widgets,bug\n\
             2026-12-01,2,bob,Add parser,{},acme,widgets,\n\
             2026-12-03,3,dependabot[bot],Bump serde,{},acme,widgets,\"dependencies, label:rust\"\n",
            pr(2),
            pr(3)
        )
    );
}

#[tokio::test]
async fn events_stop_paging_once_they_pass_the_range() {
    let (fake, addr) = serve().await;
    let out = run(&addr, "github-repo-events", &[WEST]).await;
    // Page 2 reaches 11-20, before 11-29: page 3 is never asked for.
    assert_eq!(fake.event_pages.load(Ordering::SeqCst), 2);
    let ids: Vec<String> = out.rows.iter().map(|r| r[1].clone()).collect();
    assert_eq!(ids, ["3", "4", "5", "6", "7", "8", "9"]);
}

#[tokio::test]
async fn stars_send_their_own_accept_header() {
    let (_fake, addr) = serve().await;
    let out = run(&addr, "github-repo-stars", &[WEST]).await;
    assert_eq!(
        csv(&out),
        "date,id,user,owner,repo\n\
         2026-12-02,colin,colin,acme,widgets\n\
         2026-12-03,simon,simon,acme,widgets\n"
    );
}

#[tokio::test]
async fn traffic_is_by_utc_day_without_today() {
    let (_fake, addr) = serve().await;
    let out = run(&addr, "github-repo-views", &[]).await;
    assert_eq!(
        csv(&out),
        "date,id,count,uniques,owner,repo\n\
         2026-12-07,2026-12-07T00:00:00Z,41,3,acme,widgets\n\
         2026-12-08,2026-12-08T00:00:00Z,0,0,acme,widgets\n\
         2026-12-09,2026-12-09T00:00:00Z,7,2,acme,widgets\n"
    );
}

/// What ledgeline-repo-journal writes for the fake's activity, minus its
/// `= N` assertions. One block per recipe, in its order.
const EXPECTED: &[(&str, &str)] = &[
    (
        "github-repo-opened",
        "\
2026-11-30 alice | Opened issue #1: Crash, on empty ; issue:1, event:opened, user:alice, label:bug
(github:acme:widgets:issues:opened) 1 issue
(github:acme:widgets:issues:open) 1 issue

2026-12-01 bob | Opened PR #2: Add parser ; pr:2, event:opened, user:bob
(github:acme:widgets:prs:opened) 1 pr
(github:acme:widgets:prs:open) 1 pr

2026-12-03 dependabot | Opened PR #3: Bump serde ; pr:3, event:opened, user:dependabot, label:dependencies, label:rust
(github:acme:widgets:prs:opened) 1 pr
(github:acme:widgets:prs:open) 1 pr",
    ),
    (
        "github-repo-events",
        "\
2026-12-01 alice | Merged PR #2: Add parser ; pr:2, event:merged, user:alice
(github:acme:widgets:prs:merged) 1 pr
(github:acme:widgets:prs:open) -1 pr

2026-12-03 carol | Closed issue #4: Old idea ; issue:4, event:closed, user:carol, label:idea, label:area: ui, label:ui- ux beta
(github:acme:widgets:issues:closed:not-planned) 1 issue
(github:acme:widgets:issues:open) -1 issue

2026-12-04 carol | Closed issue #1: Crash, on empty ; issue:1, event:closed, user:carol, label:bug
(github:acme:widgets:issues:closed:completed) 1 issue
(github:acme:widgets:issues:open) -1 issue

2026-12-06 alice | Reopened issue #1: Crash, on empty ; issue:1, event:reopened, user:alice, label:bug
(github:acme:widgets:issues:opened) 1 issue
(github:acme:widgets:issues:open) 1 issue

2026-12-08 dependabot | Closed PR #3: Bump serde ; pr:3, event:closed, user:dependabot, label:dependencies, label:rust
(github:acme:widgets:prs:closed) 1 pr
(github:acme:widgets:prs:open) -1 pr",
    ),
    (
        "github-repo-stars",
        "\
2026-12-02 colin | Starred ; event:starred, user:colin
(github:acme:widgets:stars) 1 star

2026-12-03 simon | Starred ; event:starred, user:simon
(github:acme:widgets:stars) 1 star",
    ),
    (
        "github-repo-forks",
        "\
2026-12-05 dave | Forked ; event:forked, user:dave
(github:acme:widgets:forks) 1 fork",
    ),
    (
        "github-repo-views",
        "\
2026-12-07 github | Traffic: 41 views, 3 unique ; event:views
(github:acme:widgets:traffic:views) 41 view
(github:acme:widgets:traffic:unique-viewers) 3 visitor

2026-12-09 github | Traffic: 7 views, 2 unique ; event:views
(github:acme:widgets:traffic:views) 7 view
(github:acme:widgets:traffic:unique-viewers) 2 visitor",
    ),
    (
        "github-repo-clones",
        "\
2026-12-07 github | Traffic: 12 clones, 4 unique ; event:clones
(github:acme:widgets:traffic:clones) 12 clone
(github:acme:widgets:traffic:unique-cloners) 4 visitor

2026-12-09 github | Traffic: 3 clones, 1 unique ; event:clones
(github:acme:widgets:traffic:clones) 3 clone
(github:acme:widgets:traffic:unique-cloners) 1 visitor",
    ),
];

#[tokio::test]
async fn hledger_turns_each_csv_into_repo_journal_entries() {
    let Some(bin) = hledger() else {
        eprintln!("skipped: no hledger on PATH (set LEDGELINE_HLEDGER to use one)");
        return;
    };
    let (_fake, addr) = serve().await;
    for (name, want) in EXPECTED {
        // Traffic recipes set their own zone (UTC).
        let extra: &[&str] = if name.ends_with("views") || name.ends_with("clones") {
            &[]
        } else {
            &[WEST]
        };
        let out = run(&addr, name, extra).await;
        let rules = recipe_dir().join(format!("{name}.rules"));
        let printed = hledger_print(&bin, &out.to_csv().expect("csv"), Path::new(&rules)).await;
        assert_eq!(normalized(&printed), normalized(want), "{name}");
    }
}
