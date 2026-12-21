//! The HTTP surface over a book written in bare numbers (`2,500.00`, no
//! currency symbol), whose amounts are in the empty commodity `""`
//! (`fixtures/bare-numbers/`). Each request here used to answer in `$`, refuse
//! `""` as "no commodity", or drop it.

mod common;

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use common::fixtures_dir;
use http_body_util::BodyExt;
use ledgeline::{AppState, router_with_state};
use ledgeline_core::parse_journal;
use serde_json::{Value, json};
use tower::ServiceExt;

fn book_path() -> std::path::PathBuf {
    fixtures_dir().join("bare-numbers").join("declared.journal")
}

fn read_only(text: &str) -> AppState {
    AppState::from_journal(&parse_journal(text, "bare.journal").expect("parses"))
}

fn book() -> AppState {
    read_only(&std::fs::read_to_string(book_path()).expect("fixture readable"))
}

async fn request(
    state: &AppState,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (StatusCode, String) {
    let builder = Request::builder().method(method).uri(uri);
    let request = match body {
        Some(body) => builder
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string())),
        None => builder.body(Body::empty()),
    }
    .expect("request builds");
    let response = router_with_state(state.clone())
        .oneshot(request)
        .await
        .expect("router responds");
    let status = response.status();
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("body collects")
        .to_bytes();
    (status, String::from_utf8_lossy(&bytes).into_owned())
}

async fn json_ok(state: &AppState, method: &str, uri: &str, body: Option<Value>) -> Value {
    let (status, text) = request(state, method, uri, body).await;
    assert!(status.is_success(), "{method} {uri}: {status} {text}");
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{method} {uri} is JSON: {e}"))
}

#[tokio::test]
async fn journal_info_declares_and_defaults_to_the_empty_commodity() {
    let info = json_ok(&book(), "GET", "/api/journal", None).await;
    assert_eq!(info["dominantCommodity"], "");
    let declared = info["commodityStyles"].as_object().expect("an object");
    assert_eq!(declared.keys().collect::<Vec<_>>(), [""]);
    assert_eq!(declared[""]["asdigitgroups"], json!([",", [3]]));
}

#[tokio::test]
async fn the_chart_draws_the_empty_commodity() {
    let chart = json_ok(
        &book(),
        "GET",
        "/api/journal/chart?mode=pie&depth=2&commodity=",
        None,
    )
    .await;
    assert_eq!(chart["commodity"], "");
    let checking = chart["pie"]
        .as_array()
        .expect("a pie")
        .iter()
        .find(|slice| slice["account"] == "assets:checking")
        .expect("a checking slice");
    // hledger: `bal assets:checking` is 8,260.52, shown with no symbol.
    assert_eq!(checking["formatted"], "8,260.52");
}

#[tokio::test]
async fn insights_holdings_and_subscriptions_answer_in_the_empty_commodity() {
    let state = book();
    let insights = json_ok(&state, "GET", "/api/insights?end=2026-06-30", None).await;
    assert_eq!(insights["base"], "");
    assert_eq!(insights["netWorth"]["current"][""]["mantissa"], "816458");
    let holdings = json_ok(&state, "GET", "/api/holdings?asOf=2026-06-30", None).await;
    assert_eq!(holdings["base"], "");
    assert_eq!(holdings["holdings"], json!([]));
    let subscriptions = json_ok(&state, "GET", "/api/subscriptions?asOf=2026-06-30", None).await;
    for row in subscriptions["monthly"].as_array().expect("monthly") {
        assert_eq!(row["commodity"], "", "{row}");
    }
}

/// An account holding both bare numbers and `$`: asking for `""` gets `""`,
/// not the subtree's default.
#[tokio::test]
async fn a_running_balance_pinned_to_the_empty_commodity_stays_on_it() {
    let text = concat!(
        "2026-01-01 a\n    assets:checking  10.00\n    equity:opening\n\n",
        "2026-01-02 b\n    assets:checking  $1.00\n    equity:opening\n\n",
        "2026-01-03 c\n    assets:checking  $2.00\n    equity:opening\n",
    );
    let state = read_only(text);
    let base = "/api/journal/running/series?account=assets:checking&today=2026-01-31";
    let default = json_ok(&state, "GET", base, None).await;
    assert_eq!(default["commodity"], "$", "the most-posted is the default");
    let pinned = json_ok(&state, "GET", &format!("{base}&commodity="), None).await;
    assert_eq!(pinned["commodity"], "");
}

#[tokio::test]
async fn a_projection_runs_in_the_empty_commodity() {
    let state = book();
    let seed = json_ok(&state, "GET", "/api/projections/seed?end=2026-06-30", None).await;
    let lines = seed["lines"].clone();
    assert_eq!(lines[0]["amount"]["commodity"], "");
    let run = json_ok(
        &state,
        "POST",
        "/api/projections/run",
        Some(json!({"scenario": {"name": "t", "lines": lines}, "asOf": "2026-06-30", "count": 3})),
    )
    .await;
    assert!(run["cash"]["opening"].get("").is_some(), "{}", run["cash"]);
}

#[tokio::test]
async fn a_bare_balance_assertion_is_written_when_no_default_commodity_applies() {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join("ledgeline-bare-numbers-tests");
    std::fs::create_dir_all(&dir).expect("temp dir");
    let path = dir.join(format!("bare-{}-{seq}.journal", std::process::id()));
    std::fs::copy(book_path(), &path).expect("copy fixture");
    let state = AppState::from_journal_path(&path).expect("editor opens");
    let bare =
        |mantissa: &str| json!({"commodity": "", "quantity": {"mantissa": mantissa, "places": 2}});
    let body = json!({
        "date": "2026-07-01",
        "description": "Coffee",
        "postings": [
            {"account": "expenses:food", "amount": bare("450")},
            {"account": "assets:checking", "amount": bare("-450"),
             "balanceAssertion": {"amount": bare("825602")}},
        ],
    });
    let (status, text) = request(&state, "POST", "/api/transactions", Some(body)).await;
    assert_eq!(status, StatusCode::CREATED, "{text}");
    let written = std::fs::read_to_string(&path).expect("journal readable");
    assert!(
        written.contains("assets:checking  -4.50  = 8256.02"),
        "bare amounts and assertion, no `$`:\n{written}"
    );
    std::fs::remove_file(&path).ok();
}
