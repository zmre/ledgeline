//! How long the app takes over large books, driven through the router: open a
//! folder, draw a report of [`BLOCKS`], save one entry and redraw. Prints a
//! table for `docs/development/perf-baseline.md` §10.
//!
//! Ignored by default (the numbers only mean something in a release build):
//!
//! ```sh
//! just reporter-timing          # 50,000 and 200,000 transactions
//! just reporter-timing 200000
//! ```

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt as _;
use ledgeline_shell::AppDirs;
use ledgeline_shell::security::{AccessToken, Security};
use serde_json::{Value, json};
use tower::ServiceExt as _;

use super::folder::Target;
use super::mbr::MbrGate;
use super::{AppState, router_with_gate};

#[path = "../../../../../crates/ledgeline-core/benches/corpus.rs"]
mod corpus;

const TOKEN: &str = "reporter-timing-test-token";
const PORT: u16 = 5185;
/// Runs of each step that can be repeated; the median is printed.
const RUNS: usize = 5;
/// Longer than the watcher's quiet period, so a second round is seen.
const SETTLED: Duration = Duration::from_millis(900);

/// The page: what a yearly report might hold. Most blocks read the journal
/// the same way; the last few ask for costs and a forecast.
const BLOCKS: [&str; 20] = [
    "bal expenses -M -b 2025-01 -e 2026-01",
    "bal expenses -b 2025-01 -e 2026-01 --depth 2",
    "bal expenses -Q -b 2024-01 -e 2026-01 -T",
    "bal expenses -M -b 2025-01 -e 2026-01 --depth 1",
    "bal revenues -M -b 2025-01 -e 2026-01",
    "bal revenues -b 2025-01 -e 2026-01",
    "bal assets -M -H -b 2025-01 -e 2026-01 --depth 2",
    "bal assets --depth 2",
    "bal liabilities -M -H -b 2025-01 -e 2026-01",
    "bal liabilities",
    "is -M -b 2025-01 -e 2026-01",
    "is -b 2025-01 -e 2026-01",
    "bs -Q -b 2025-01 -e 2026-01",
    "bs",
    "cf -M -b 2025-01 -e 2026-01",
    "reg expenses -M -b 2025-01 -e 2026-01 --depth 1",
    "bal expenses -W -b 2025-10 -e 2026-01 --depth 2",
    "bal assets -B --depth 2",
    "is -B -Q -b 2025-01 -e 2026-01",
    "bal expenses -M --forecast -b 2025-07 -e 2026-07 --depth 1",
];

fn page() -> String {
    BLOCKS.iter().fold(
        "---\ntype: report\ntitle: The year\njournal: main.journal\n---\n\n# The year\n"
            .to_string(),
        |page, block| format!("{page}\n```ledgeline-report\n{block}\n```\n"),
    )
}

async fn call(router: &Router, method: &str, uri: &str, body: Value) -> Value {
    let request = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, format!("127.0.0.1:{PORT}"))
        .header(header::AUTHORIZATION, format!("Bearer {TOKEN}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .expect("request");
    let response = router.clone().oneshot(request).await.expect("responds");
    let status = response.status();
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes();
    let value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    assert_eq!(status, StatusCode::OK, "{method} {uri}: {value}");
    value
}

async fn draw(router: &Router) -> Duration {
    let started = Instant::now();
    let drawn = call(
        router,
        "POST",
        "/api/blocks/render-all",
        json!({"path": "page.md"}),
    )
    .await;
    let took = started.elapsed();
    let blocks = drawn["blocks"].as_array().expect("blocks");
    assert_eq!(blocks.len(), BLOCKS.len());
    for (block, source) in blocks.iter().zip(BLOCKS) {
        assert!(block["error"].is_null(), "{source}: {}", block["error"]);
    }
    took
}

fn median(mut runs: Vec<Duration>) -> Duration {
    runs.sort();
    runs[runs.len() / 2]
}

fn say(size: usize, what: &str, took: Duration) {
    println!("| {size} | {what} | {:.0} ms |", took.as_secs_f64() * 1e3);
}

async fn measure(size: usize) {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().join("books");
    std::fs::create_dir(&root).expect("mkdir");
    let write = |name: &str, text: &str| std::fs::write(root.join(name), text).expect("write");
    write(
        "main.journal",
        &format!(
            "account time:focus  ; track:duration\n\n{}\n2025-12-31 focus\n    (time:focus)  1 h\n",
            corpus::generate(size)
        ),
    );
    write("page.md", &page());

    let state = AppState::new(AppDirs::under(dir.path()), None, false);
    let target = Target::of(Path::new(&root)).expect("a folder");
    let started = Instant::now();
    state.open(&target).expect("opens");
    let opened = started.elapsed();
    let token = AccessToken::parse(TOKEN).expect("token");
    let gate = Arc::new(MbrGate::new(token.clone(), PORT, Vec::new()).expect("gate"));
    let router = router_with_gate(state.clone(), Security::local(token, PORT), gate);
    draw(&router).await;
    say(size, "Open a folder: the window can show", opened);
    say(
        size,
        "Open a folder: the first page drawn",
        started.elapsed(),
    );

    let mut again = Vec::new();
    for _ in 0..RUNS {
        again.push(draw(&router).await);
    }
    say(size, "Draw the page again", median(again));

    let (mut writes, mut redraws, mut rounds) = (Vec::new(), Vec::new(), 0);
    // Whatever the folder's own set-up made the watcher say comes first.
    tokio::time::sleep(SETTLED).await;
    for _ in 0..RUNS {
        let mut changes = state.folder().expect("open").subscribe();
        let started = Instant::now();
        call(
            &router,
            "POST",
            "/api/track/quick",
            json!({"line": "focus 1h", "today": "2025-12-31", "log": true}),
        )
        .await;
        writes.push(started.elapsed());
        // What the page does: draw its blocks again on each `changed`.
        let mut redraw = Duration::ZERO;
        while let Ok(Ok(_)) = tokio::time::timeout(SETTLED, changes.recv()).await {
            redraw += draw(&router).await;
            rounds += 1;
        }
        redraws.push(redraw);
    }
    say(size, "Save an entry", median(writes));
    say(size, "Redraw after it, all rounds", median(redraws));
    println!("| {size} | Rounds per save | {} |", rounds / RUNS);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "a timing run: `just reporter-timing`"]
async fn large_books() {
    println!("| Transactions | What | Took |\n| --- | --- | --- |");
    for size in corpus::bench_sizes() {
        measure(size).await;
    }
}
