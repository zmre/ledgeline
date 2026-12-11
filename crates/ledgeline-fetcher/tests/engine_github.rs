//! The shipped GitHub commit recipe (recipes/github/) against a fake GitHub
//! on 127.0.0.1: search pages with `Link` headers and overlapping pages,
//! windows halved by the result cap, the outer edges widened for the
//! timezone, commit details with binary files, a merge and several
//! extensions, and the detail cache's ETag revalidation. Then the CSV
//! through hledger with the shipped rules file, when hledger is installed.
//! Made-up data, no network.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use axum::Router;
use axum::extract::{Path as UrlPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use chrono::{DateTime, NaiveDate, TimeDelta, Utc};
use futures::future::BoxFuture;
use ledgeline_fetcher::auth::{MemoryStore, Profiles};
use ledgeline_fetcher::http::Clock;
use ledgeline_fetcher::{Fetcher, Output, Recipe, RunOptions};
use serde_json::{Value, json};

const TOKEN: &str = "test-token";
/// Results the fake returns per query; `--cap` matches it.
const CAP: usize = 3;
/// Page size; each page after the first starts one record back, as a
/// listing that shifted between requests would.
const PAGE: usize = 2;

// ------------------------------------------------------------- fake GitHub

struct FakeCommit {
    sha: &'static str,
    at: &'static str,
    repo: &'static str,
    message: &'static str,
    merge: bool,
    /// (filename, additions, deletions)
    files: Vec<(String, u64, u64)>,
}

fn commits() -> Vec<FakeCommit> {
    let c = |sha, at, repo, message, merge, files: Vec<(&str, u64, u64)>| FakeCommit {
        sha,
        at,
        repo,
        message,
        merge,
        files: files
            .into_iter()
            .map(|(name, a, d)| (name.to_string(), a, d))
            .collect(),
    };
    vec![
        // 10-31 in -07:00: fetched by the widened edge, then dropped.
        c(
            "c0aaaa",
            "2026-10-31T12:00:00Z",
            "widgets",
            "Too early",
            false,
            vec![("a.rs", 1, 0)],
        ),
        c(
            "c1aaaa",
            "2026-11-03T10:00:00Z",
            "widgets",
            "Add parser\n\nWith a body.",
            false,
            vec![("src/a.rs", 10, 2), ("src/b.rs", 1, 1), ("README", 4, 0)],
        ),
        // A binary file: no counts, so no row.
        c(
            "c2bbbb",
            "2026-11-05T15:00:00Z",
            "widgets",
            "Docs",
            false,
            vec![("logo.png", 0, 0), ("docs/x.md", 3, 0)],
        ),
        // Only a binary file: the commit row alone.
        c(
            "c3cccc",
            "2026-11-20T18:00:00Z",
            "widgets",
            "Logo",
            false,
            vec![("assets/i.png", 0, 0)],
        ),
        // 12-02 03:00 UTC is 12-01 in -07:00.
        c(
            "c4dddd",
            "2026-12-02T03:00:00Z",
            "widgets",
            "Bump flake",
            false,
            vec![
                ("flake.lock", 9, 9),
                ("flake.nix", 2, 2),
                ("nix/p.nix", 1, 0),
                (".gitignore", 0, 2),
            ],
        ),
        c(
            "c5eeee",
            "2026-12-03T16:00:00Z",
            "widgets",
            "Merge pull request #1 from acme/x",
            true,
            vec![("x.rs", 100, 0)],
        ),
        c(
            "c6ffff",
            "2026-12-04T16:00:00Z",
            "gadgets",
            "One",
            false,
            vec![("a.rs", 1, 0)],
        ),
        c(
            "c7gggg",
            "2026-12-05T16:00:00Z",
            "widgets",
            "Two",
            false,
            vec![("a.rs", 0, 1)],
        ),
        // 12-11 02:00 UTC is still 12-10 in -07:00: found by the widened edge.
        c(
            "c8hhhh",
            "2026-12-11T02:00:00Z",
            "widgets",
            "Late",
            false,
            vec![("b.py", 5, 5)],
        ),
    ]
}

#[derive(Default)]
struct Hits {
    search: AtomicUsize,
    detail_full: AtomicUsize,
    detail_not_modified: AtomicUsize,
}

struct Fake {
    commits: Vec<FakeCommit>,
    base: OnceLock<String>,
    hits: Hits,
    /// Every search `q`, in order.
    queries: Mutex<Vec<String>>,
}

fn authorized(headers: &HeaderMap) -> bool {
    headers.get("authorization").and_then(|v| v.to_str().ok()) == Some(&format!("Bearer {TOKEN}"))
}

fn utc_date(at: &str) -> NaiveDate {
    DateTime::parse_from_rfc3339(at).expect("date").date_naive()
}

/// `committer-date:A..B` from a search query.
fn date_range(q: &str) -> Option<(NaiveDate, NaiveDate)> {
    let range = q
        .split_whitespace()
        .find_map(|t| t.strip_prefix("committer-date:"))?;
    let (a, b) = range.split_once("..")?;
    Some((
        NaiveDate::parse_from_str(a, "%Y-%m-%d").ok()?,
        NaiveDate::parse_from_str(b, "%Y-%m-%d").ok()?,
    ))
}

fn search_item(c: &FakeCommit) -> Value {
    let parents: Vec<Value> = if c.merge {
        vec![json!({"sha": "p1"}), json!({"sha": "p2"})]
    } else {
        vec![json!({"sha": "p1"})]
    };
    json!({
        "sha": c.sha,
        "commit": {
            "message": c.message,
            "author": {"name": "Ann Example", "email": "ann@example.test", "date": c.at},
            "committer": {"name": "Ann Example", "email": "ann@example.test", "date": c.at}
        },
        "author": {"login": "ann"},
        "committer": {"login": "ann"},
        "parents": parents,
        "repository": {
            "name": c.repo,
            "full_name": format!("acme/{}", c.repo),
            "owner": {"login": "acme"}
        },
        "score": 1.0
    })
}

async fn search(
    State(fake): State<Arc<Fake>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    if !authorized(&headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    fake.hits.search.fetch_add(1, Ordering::SeqCst);
    let q = query.get("q").cloned().unwrap_or_default();
    fake.queries.lock().expect("lock").push(q.clone());
    let Some((from, to)) = date_range(&q) else {
        return (StatusCode::UNPROCESSABLE_ENTITY, "no committer-date").into_response();
    };
    let matching: Vec<&FakeCommit> = fake
        .commits
        .iter()
        .filter(|c| (from..=to).contains(&utc_date(c.at)))
        .collect();
    let total = matching.len();
    let served: Vec<&FakeCommit> = matching.into_iter().take(CAP).collect();
    let page: usize = query.get("page").and_then(|p| p.parse().ok()).unwrap_or(1);
    let start = (page - 1) * (PAGE - 1);
    let items: Vec<Value> = served
        .iter()
        .skip(start)
        .take(PAGE)
        .map(|c| search_item(c))
        .collect();
    let body = json!({"total_count": total, "incomplete_results": false, "items": items});
    let more = start + PAGE < served.len();
    let link = more.then(|| {
        let next = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("q", &q)
            .append_pair("per_page", "100")
            .append_pair("page", &(page + 1).to_string())
            .finish();
        let base = fake.base.get().cloned().unwrap_or_default();
        format!("<{base}search/commits?{next}>; rel=\"next\"")
    });
    match link {
        Some(link) => ([("link", link)], body.to_string()).into_response(),
        None => body.to_string().into_response(),
    }
}

/// GitHub's page size for a commit's files.
const FILES_PAGE: usize = 300;

async fn commit_detail(
    State(fake): State<Arc<Fake>>,
    headers: HeaderMap,
    UrlPath((owner, repo, sha)): UrlPath<(String, String, String)>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    if !authorized(&headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let Some(c) = fake
        .commits
        .iter()
        .find(|c| c.sha == sha && c.repo == repo && owner == "acme")
    else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let etag = format!("\"{sha}\"");
    if headers.get("if-none-match").and_then(|v| v.to_str().ok()) == Some(etag.as_str()) {
        fake.hits.detail_not_modified.fetch_add(1, Ordering::SeqCst);
        return StatusCode::NOT_MODIFIED.into_response();
    }
    fake.hits.detail_full.fetch_add(1, Ordering::SeqCst);
    let page: usize = query.get("page").and_then(|p| p.parse().ok()).unwrap_or(1);
    let files: Vec<Value> = c
        .files
        .iter()
        .skip((page - 1) * FILES_PAGE)
        .take(FILES_PAGE)
        .map(|(name, a, d)| {
            let binary = a + d == 0;
            let base = json!({
                "filename": name, "status": "modified",
                "additions": a, "deletions": d, "changes": a + d
            });
            if binary {
                base
            } else {
                let mut with_patch = base;
                with_patch["patch"] = json!("@@ -1 +1 @@");
                with_patch
            }
        })
        .collect();
    let added: u64 = c.files.iter().map(|f| f.1).sum();
    let removed: u64 = c.files.iter().map(|f| f.2).sum();
    let body = json!({
        "sha": c.sha,
        "stats": {"total": added + removed, "additions": added, "deletions": removed},
        "files": files
    });
    let more = page * FILES_PAGE < c.files.len();
    let base = fake.base.get().cloned().unwrap_or_default();
    let link = more.then(|| {
        format!(
            "<{base}repos/{owner}/{repo}/commits/{sha}?page={}>; rel=\"next\"",
            page + 1
        )
    });
    match link {
        Some(link) => ([("etag", etag), ("link", link)], body.to_string()).into_response(),
        None => ([("etag", etag)], body.to_string()).into_response(),
    }
}

async fn serve() -> (Arc<Fake>, String) {
    serve_with(commits()).await
}

async fn serve_with(commits: Vec<FakeCommit>) -> (Arc<Fake>, String) {
    let fake = Arc::new(Fake {
        commits,
        base: OnceLock::new(),
        hits: Hits::default(),
        queries: Mutex::new(Vec::new()),
    });
    let app = Router::new()
        .route("/search/commits", get(search))
        .route("/repos/{owner}/{repo}/commits/{sha}", get(commit_detail))
        .with_state(Arc::clone(&fake));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move { axum::serve(listener, app).await.expect("serve") });
    let base = format!("http://{addr}/");
    fake.base.set(base.clone()).expect("base once");
    (fake, addr.to_string())
}

// ------------------------------------------------------------ test fixtures

/// Time only moves when the client sleeps (pacing, retries).
struct FakeClock {
    now: Mutex<DateTime<Utc>>,
}

impl FakeClock {
    fn at(rfc3339: &str) -> Arc<Self> {
        Arc::new(Self {
            now: Mutex::new(
                DateTime::parse_from_rfc3339(rfc3339)
                    .expect("time")
                    .with_timezone(&Utc),
            ),
        })
    }

    fn advance(&self, by: TimeDelta) {
        *self.now.lock().expect("lock") += by;
    }
}

impl Clock for FakeClock {
    fn now(&self) -> DateTime<Utc> {
        *self.now.lock().expect("lock")
    }

    fn sleep(&self, duration: Duration) -> BoxFuture<'static, ()> {
        self.advance(TimeDelta::from_std(duration).expect("delta"));
        Box::pin(async {})
    }
}

fn crate_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn recipe_dir() -> PathBuf {
    crate_dir().join("recipes/github")
}

/// The shipped recipe, pointed at the fake and a fixed range.
fn args(addr: &str, cache: &Path, extra: &[&str]) -> Vec<String> {
    let fixed = [
        format!("@{}", recipe_dir().join("github-commits.largs").display()),
        format!(
            "--spec={}",
            crate_dir()
                .join("tests/fixtures/spec/github-commits.json")
                .display()
        ),
        format!("--server=http://{addr}"),
        format!("--cache-dir={}", cache.display()),
        "--tz=-07:00".to_string(),
        "--since=2026-11-01".to_string(),
        "--until=2026-12-10".to_string(),
        "--window=20d".to_string(),
        format!("--cap={CAP}"),
    ];
    fixed
        .into_iter()
        .chain(extra.iter().map(|s| s.to_string()))
        .collect()
}

fn fetcher(addr: &str, clock: &Arc<FakeClock>) -> Fetcher {
    let host = addr.to_string();
    let profiles = Profiles::new(Arc::new(MemoryStore::new())).with_env(move |key| match key {
        "LEDGELINE_FETCHER_TOKEN_GITHUB" => Some(TOKEN.to_string()),
        "LEDGELINE_FETCHER_HOST_GITHUB" => Some(host.clone()),
        _ => None,
    });
    Fetcher::new(profiles).with_clock(Arc::clone(clock) as Arc<dyn Clock>)
}

async fn run(addr: &str, clock: &Arc<FakeClock>, cache: &Path, extra: &[&str]) -> Output {
    let recipe = Recipe::from_args(&args(addr, cache, extra), &crate_dir()).expect("recipe");
    fetcher(addr, clock)
        .run(&recipe, &RunOptions::default())
        .await
        .expect("run")
}

fn csv(out: &Output) -> String {
    String::from_utf8(out.to_csv().expect("csv")).expect("utf8")
}

const EXPECTED_CSV: &str = "\
nrows,group,date,id,user,owner,repo,parent2,subject,ext,added,removed,net
2,c1aaaa,2026-11-03,c1aaaa,ann,acme,widgets,,Add parser,rs,11,3,8
2,c1aaaa,2026-11-03,c1aaaa,ann,acme,widgets,,Add parser,noext,4,0,4
1,c2bbbb,2026-11-05,c2bbbb,ann,acme,widgets,,Docs,md,3,0,3
1,c3cccc,2026-11-20,c3cccc,ann,acme,widgets,,Logo,,,,
3,c4dddd,2026-12-01,c4dddd,ann,acme,widgets,,Bump flake,lock,9,9,0
3,c4dddd,2026-12-01,c4dddd,ann,acme,widgets,,Bump flake,nix,3,2,1
3,c4dddd,2026-12-01,c4dddd,ann,acme,widgets,,Bump flake,gitignore,0,2,-2
1,c5eeee,2026-12-03,c5eeee,ann,acme,widgets,p2,Merge pull request #1 from acme/x,rs,100,0,100
1,c6ffff,2026-12-04,c6ffff,ann,acme,gadgets,,One,rs,1,0,1
1,c7gggg,2026-12-05,c7gggg,ann,acme,widgets,,Two,rs,0,1,-1
1,c8hhhh,2026-12-10,c8hhhh,ann,acme,widgets,,Late,py,5,5,0
";

// -------------------------------------------------------------------- tests

#[tokio::test]
async fn shipped_recipe_writes_the_expected_csv() {
    let (fake, addr) = serve().await;
    let cache = tempfile::tempdir().expect("tempdir");
    let clock = FakeClock::at("2026-12-10T20:00:00Z");
    let out = run(&addr, &clock, cache.path(), &[]).await;
    assert_eq!(csv(&out), EXPECTED_CSV);
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    // c1..c8; c0 is dropped before its detail call.
    assert_eq!(fake.hits.detail_full.load(Ordering::SeqCst), 8);
    // Two 20-day windows, each halved by the cap until every query fits:
    // 11-01..11-20 → 2 halves (the first one paged twice); 11-21..12-10 →
    // 11-21..11-30, 12-01..12-10 → 12-01..12-05 → 2 halves (the second
    // paged twice), 12-06..12-10.
    assert_eq!(fake.hits.search.load(Ordering::SeqCst), 12);
}

#[tokio::test]
async fn details_come_from_the_cache_then_revalidate_with_etags() {
    let (fake, addr) = serve().await;
    let cache = tempfile::tempdir().expect("tempdir");
    let clock = FakeClock::at("2026-12-10T20:00:00Z");
    let first = run(&addr, &clock, cache.path(), &["--detail-ttl=1h"]).await;
    assert_eq!(fake.hits.detail_full.load(Ordering::SeqCst), 8);

    // Within the TTL: no detail calls at all.
    let second = run(&addr, &clock, cache.path(), &["--detail-ttl=1h"]).await;
    assert_eq!(fake.hits.detail_full.load(Ordering::SeqCst), 8);
    assert_eq!(fake.hits.detail_not_modified.load(Ordering::SeqCst), 0);

    // Past it: one If-None-Match each, answered 304.
    clock.advance(TimeDelta::hours(2));
    let third = run(&addr, &clock, cache.path(), &["--detail-ttl=1h"]).await;
    assert_eq!(fake.hits.detail_full.load(Ordering::SeqCst), 8);
    assert_eq!(fake.hits.detail_not_modified.load(Ordering::SeqCst), 8);

    // And still fresh right after the 304 refreshed them.
    let fourth = run(&addr, &clock, cache.path(), &["--detail-ttl=1h"]).await;
    assert_eq!(fake.hits.detail_not_modified.load(Ordering::SeqCst), 8);

    for out in [&first, &second, &third, &fourth] {
        assert_eq!(csv(out), EXPECTED_CSV);
    }
}

#[tokio::test]
async fn vars_fill_the_search_query() {
    let (fake, addr) = serve().await;
    let cache = tempfile::tempdir().expect("tempdir");
    let clock = FakeClock::at("2026-12-10T20:00:00Z");
    let queries = |fake: &Fake| std::mem::take(&mut *fake.queries.lock().expect("lock"));
    // The recipe's defaults: the empty `extra` leaves no double space.
    run(&addr, &clock, cache.path(), &[]).await;
    let defaults = queries(&fake);
    assert!(
        defaults
            .iter()
            .all(|q| q.starts_with("author:CHANGE_ME committer-date:")),
        "{defaults:?}"
    );
    // Later flags win over the recipe's.
    run(
        &addr,
        &clock,
        cache.path(),
        &["--var=user=ann", "--var=extra=repo:acme/widgets"],
    )
    .await;
    let given = queries(&fake);
    assert!(!given.is_empty());
    assert!(
        given
            .iter()
            .all(|q| q.starts_with("author:ann repo:acme/widgets committer-date:")),
        "{given:?}"
    );
}

/// How long a run takes on the fake clock, which only moves when the
/// client waits for its pace.
async fn paced(addr: &str, extra: &[&str], shared_pace: bool) -> TimeDelta {
    let cache = tempfile::tempdir().expect("tempdir");
    let clock = FakeClock::at("2026-12-10T20:00:00Z");
    let start = clock.now();
    let recipe = Recipe::from_args(&args(addr, cache.path(), extra), &crate_dir()).expect("recipe");
    let recipe = if shared_pace {
        Recipe {
            detail_rate: None,
            ..recipe
        }
    } else {
        recipe
    };
    let out = fetcher(addr, &clock)
        .run(&recipe, &RunOptions::default())
        .await
        .expect("run");
    assert_eq!(csv(&out), EXPECTED_CSV);
    clock.now() - start
}

#[tokio::test]
async fn detail_calls_have_their_own_pace() {
    let (_fake, addr) = serve().await;
    // 12 search calls a minute apart; the 8 detail calls at their own fast
    // pace add almost nothing.
    let own = paced(&addr, &["--rate=1/min", "--detail-rate=1000/s"], false).await;
    assert!(
        own >= TimeDelta::minutes(11) && own < TimeDelta::minutes(12),
        "{own}"
    );
    // Without --detail-rate all 20 calls share the one pace.
    let shared = paced(&addr, &["--rate=1/min"], true).await;
    assert!(shared >= TimeDelta::minutes(19), "{shared}");
}

/// 450 files: 300 on the first page of the commit's detail, 150 on the
/// second.
fn huge_commit() -> FakeCommit {
    let rs = (0..300).map(|i| (format!("src/f{i}.rs"), 2, 1));
    let md = (0..150).map(|i| (format!("docs/d{i}.md"), 1, 0));
    FakeCommit {
        sha: "c9huge",
        at: "2026-11-10T16:00:00Z",
        repo: "widgets",
        message: "Huge",
        merge: false,
        files: rs.chain(md).collect(),
    }
}

#[tokio::test]
async fn a_commit_with_more_than_300_files_reads_every_page() {
    let (fake, addr) = serve_with(vec![huge_commit()]).await;
    let cache = tempfile::tempdir().expect("tempdir");
    let clock = FakeClock::at("2026-12-10T20:00:00Z");
    let want = "\
nrows,group,date,id,user,owner,repo,parent2,subject,ext,added,removed,net
2,c9huge,2026-11-10,c9huge,ann,acme,widgets,,Huge,rs,600,300,300
2,c9huge,2026-11-10,c9huge,ann,acme,widgets,,Huge,md,150,0,150
";
    let first = run(&addr, &clock, cache.path(), &["--detail-ttl=1h"]).await;
    assert_eq!(csv(&first), want);
    assert_eq!(fake.hits.detail_full.load(Ordering::SeqCst), 2);

    // The merged files are cached as one entry: no calls while fresh.
    let second = run(&addr, &clock, cache.path(), &["--detail-ttl=1h"]).await;
    assert_eq!(csv(&second), want);
    assert_eq!(fake.hits.detail_full.load(Ordering::SeqCst), 2);

    // Stale: the first page's ETag answers 304 and the merged entry stands.
    clock.advance(TimeDelta::hours(2));
    let third = run(&addr, &clock, cache.path(), &["--detail-ttl=1h"]).await;
    assert_eq!(csv(&third), want);
    assert_eq!(fake.hits.detail_full.load(Ordering::SeqCst), 2);
    assert_eq!(fake.hits.detail_not_modified.load(Ordering::SeqCst), 1);

    // Without the cache every page is fetched again.
    let uncached = run(&addr, &clock, cache.path(), &["--no-cache"]).await;
    assert_eq!(csv(&uncached), want);
    assert_eq!(fake.hits.detail_full.load(Ordering::SeqCst), 4);
}

#[tokio::test]
async fn a_one_day_window_over_the_cap_warns() {
    let (_fake, addr) = serve().await;
    let cache = tempfile::tempdir().expect("tempdir");
    let clock = FakeClock::at("2026-12-10T20:00:00Z");
    let out = run(
        &addr,
        &clock,
        cache.path(),
        &[
            "--cap=1",
            "--since=2026-12-01",
            "--until=2026-12-01",
            "--tz=utc",
        ],
    )
    .await;
    // 12-01 is widened to 11-30..12-02 in UTC; c4 alone matches, under any
    // cap, so nothing to warn about until two share a day.
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);

    let out = run(
        &addr,
        &clock,
        cache.path(),
        &[
            "--cap=1",
            "--since=2026-12-03",
            "--until=2026-12-03",
            "--tz=utc",
        ],
    )
    .await;
    // 12-02..12-04 holds c4, c5 and c6: halving ends at one-day windows,
    // and the widened edge day 12-02..12-03 still holds two.
    assert!(
        out.warnings
            .iter()
            .any(|w| w.contains("some may be missing")),
        "{:?}",
        out.warnings
    );
}

#[tokio::test]
async fn the_cli_writes_csv_or_nothing() {
    let (_fake, addr) = serve().await;
    let cache = tempfile::tempdir().expect("tempdir");
    let bin = env!("CARGO_BIN_EXE_ledgeline-fetcher");
    let ok = tokio::process::Command::new(bin)
        .args(args(&addr, cache.path(), &["--rate=1000/s"]))
        .current_dir(crate_dir())
        .env("LEDGELINE_FETCHER_TOKEN_GITHUB", TOKEN)
        .env("LEDGELINE_FETCHER_HOST_GITHUB", &addr)
        .stdin(Stdio::null())
        .output()
        .await
        .expect("run cli");
    assert!(
        ok.status.success(),
        "{}",
        String::from_utf8_lossy(&ok.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&ok.stdout), EXPECTED_CSV);

    // A wrong token: exit 1, the reason on stderr, nothing on stdout.
    let bad = tokio::process::Command::new(bin)
        .args(args(&addr, cache.path(), &["--rate=1000/s"]))
        .current_dir(crate_dir())
        .env("LEDGELINE_FETCHER_TOKEN_GITHUB", "wrong")
        .env("LEDGELINE_FETCHER_HOST_GITHUB", &addr)
        .stdin(Stdio::null())
        .output()
        .await
        .expect("run cli");
    assert_eq!(bad.status.code(), Some(1));
    assert!(bad.stdout.is_empty());
    let err = String::from_utf8_lossy(&bad.stderr);
    assert!(err.contains("401"), "{err}");
    assert!(!err.contains("wrong"), "the token leaked: {err}");
}

// ---------------------------------------------------------- hledger check

/// The installed hledger, if any (`LEDGELINE_HLEDGER`, else `hledger`).
fn hledger() -> Option<String> {
    let bin = std::env::var("LEDGELINE_HLEDGER").unwrap_or_else(|_| "hledger".to_string());
    std::process::Command::new(&bin)
        .arg("--version")
        .stdin(Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|_| bin)
}

/// The postings ledgeline-repo-journal writes for these commits. Only the
/// order within an entry differs: largest extension first here, by name in
/// repo-journal.
const EXPECTED_JOURNAL: &str = "\
2026-11-03 ann | Add parser ; hash:c1aaaa, user:ann
(github:acme:widgets:commits) 1 commit
(github:acme:widgets:loc:added:rs) 11 line
(github:acme:widgets:loc:removed:rs) 3 line
(github:acme:widgets:loc:total:rs) 8 line
(github:acme:widgets:loc:added:noext) 4 line
(github:acme:widgets:loc:total:noext) 4 line

2026-11-05 ann | Docs ; hash:c2bbbb, user:ann
(github:acme:widgets:commits) 1 commit
(github:acme:widgets:loc:added:md) 3 line
(github:acme:widgets:loc:total:md) 3 line

2026-11-20 ann | Logo ; hash:c3cccc, user:ann
(github:acme:widgets:commits) 1 commit

2026-12-01 ann | Bump flake ; hash:c4dddd, user:ann
(github:acme:widgets:commits) 1 commit
(github:acme:widgets:loc:added:lock) 9 line
(github:acme:widgets:loc:removed:lock) 9 line
(github:acme:widgets:loc:added:nix) 3 line
(github:acme:widgets:loc:removed:nix) 2 line
(github:acme:widgets:loc:total:nix) 1 line
(github:acme:widgets:loc:removed:gitignore) 2 line
(github:acme:widgets:loc:total:gitignore) -2 line

2026-12-03 ann | Merge pull request #1 from acme/x ; hash:c5eeee, user:ann, merge:
(github:acme:widgets:merges) 1 commit

2026-12-04 ann | One ; hash:c6ffff, user:ann
(github:acme:gadgets:commits) 1 commit
(github:acme:gadgets:loc:added:rs) 1 line
(github:acme:gadgets:loc:total:rs) 1 line

2026-12-05 ann | Two ; hash:c7gggg, user:ann
(github:acme:widgets:commits) 1 commit
(github:acme:widgets:loc:removed:rs) 1 line
(github:acme:widgets:loc:total:rs) -1 line

2026-12-10 ann | Late ; hash:c8hhhh, user:ann
(github:acme:widgets:commits) 1 commit
(github:acme:widgets:loc:added:py) 5 line
(github:acme:widgets:loc:removed:py) 5 line
";

/// Whitespace runs collapsed, so column alignment doesn't matter.
fn normalized(text: &str) -> String {
    text.lines()
        .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string()
}

#[tokio::test]
async fn hledger_turns_the_csv_into_repo_journal_entries() {
    let Some(bin) = hledger() else {
        eprintln!("skipped: no hledger on PATH (set LEDGELINE_HLEDGER to use one)");
        return;
    };
    let (_fake, addr) = serve().await;
    let cache = tempfile::tempdir().expect("tempdir");
    let clock = FakeClock::at("2026-12-10T20:00:00Z");
    let out = run(&addr, &clock, cache.path(), &[]).await;
    let data = tempfile::tempdir().expect("tempdir");
    let csv_file = data.path().join("commits.csv");
    tokio::fs::write(&csv_file, out.to_csv().expect("csv"))
        .await
        .expect("write csv");
    // `-f csv:FILE --rules RULES` reads FILE and ignores the rules' `source`.
    let printed = tokio::time::timeout(
        Duration::from_secs(60),
        tokio::process::Command::new(&bin)
            .arg("-f")
            .arg(format!("csv:{}", csv_file.display()))
            .arg("--rules")
            .arg(recipe_dir().join("github-commits.rules"))
            .arg("print")
            .stdin(Stdio::null())
            .output(),
    )
    .await
    .expect("hledger timed out")
    .expect("hledger runs");
    assert!(
        printed.status.success(),
        "{}",
        String::from_utf8_lossy(&printed.stderr)
    );
    assert_eq!(
        normalized(&String::from_utf8_lossy(&printed.stdout)),
        normalized(EXPECTED_JOURNAL)
    );
}

#[tokio::test]
async fn columns_lists_spec_fields_with_live_samples() {
    let (_fake, addr) = serve().await;
    let cache = tempfile::tempdir().expect("tempdir");
    let clock = FakeClock::at("2026-12-10T20:00:00Z");
    let recipe = Recipe::from_args(&args(&addr, cache.path(), &[]), &crate_dir()).expect("recipe");
    let found = fetcher(&addr, &clock)
        .columns(&recipe, &RunOptions::default())
        .await
        .expect("columns");
    let field = |path: &str| found.fields.iter().find(|f| f.path == path);
    // The newest 20-day window, widened by a day, starts with c3.
    let sha = field("sha").expect("sha");
    assert!(sha.in_spec);
    assert_eq!(sha.sample.as_deref(), Some("c3cccc"));
    let filename = field("detail.files.filename").expect("detail files");
    assert!(filename.in_spec);
    assert_eq!(filename.sample.as_deref(), Some("assets/i.png"));
    assert!(field("repository.owner.login").is_some_and(|f| f.in_spec));
}
