//! Books that `include x.csv`, over HTTP: entries made from CSV data are
//! served with the row they came from, every write to one is refused with the
//! reason and changes no file, and a rewritten CSV file is picked up.

mod common;

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use ledgeline::{AppState, Refreshed, router_with_state};
use ledgeline_core::vault::{MemVault, Vault, VaultPath};
use serde_json::{Value, json};
use tower::ServiceExt;

const MAIN: &str = "\
account assets:bank
account assets:transfers  ; clearing:

2026-01-01 opening
    assets:bank         $100
    equity:opening

include data/bank.csv

2026-01-05 to savings
    assets:transfers    $-4
    assets:savings
";
const RULES: &str = "\
skip 1
fields date, description, amount
account1 assets:bank
account2 assets:transfers
currency $
";
const CSV: &str = "date,description,amount\n2026-01-04,to transfers,-4\n";

fn books() -> (Arc<MemVault>, AppState) {
    let vault = Arc::new(
        MemVault::new()
            .with_file("books/main.journal", MAIN)
            .with_file("books/data/bank.csv", CSV)
            .with_file("books/data/bank.csv.rules", RULES),
    );
    let main = VaultPath::new("books/main.journal").expect("a path");
    let state =
        AppState::from_vault(Arc::clone(&vault) as Arc<dyn Vault>, main).expect("the books open");
    (vault, state)
}

async fn call(
    state: &AppState,
    method: &str,
    uri: &str,
    body: Option<&Value>,
) -> (StatusCode, Value) {
    let uri = common::as_read(state, method, uri).await;
    let request = Request::builder()
        .method(method)
        .uri(uri)
        .header("content-type", "application/json")
        .body(body.map_or_else(Body::empty, |body| Body::from(body.to_string())))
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
    let value = serde_json::from_slice(&bytes)
        .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned()));
    (status, value)
}

async fn get(state: &AppState, uri: &str) -> Value {
    let (status, body) = call(state, "GET", uri, None).await;
    assert_eq!(status, StatusCode::OK, "GET {uri}: {body}");
    body
}

/// The tindex of the entry made from the CSV file.
const FROM_CSV: u32 = 2;

#[tokio::test]
async fn an_entry_from_csv_data_is_served_with_its_row() {
    let (_, state) = books();
    let rows = get(&state, "/api/journal/rows?limit=10&today=2026-02-01").await;
    let from_csv: Vec<&Value> = rows["items"]
        .as_array()
        .or_else(|| rows["rows"].as_array())
        .expect("rows")
        .iter()
        .filter(|row| !row["csv"].is_null())
        .collect();
    let [row] = from_csv.as_slice() else {
        panic!("one row from CSV data: {rows}");
    };
    assert_eq!(row["description"], "to transfers");
    assert_eq!(row["index"], FROM_CSV);
    assert_eq!(
        row["csv"],
        json!({"file": "data/bank.csv", "line": 2, "rules": "data/bank.csv.rules"})
    );
}

#[tokio::test]
async fn every_write_to_one_is_refused_and_changes_nothing() {
    let (vault, state) = books();
    let uri = format!("/api/transactions/{FROM_CSV}");
    let whole = json!({
        "date": "2026-01-04", "description": "mine now", "postings": [
            {"account": "assets:bank", "amount": {"commodity": "$", "quantity": {"mantissa": "-4", "places": 0}}},
            {"account": "assets:transfers"}
        ]
    });
    let item = get(
        &state,
        &format!("/api/review/item/{FROM_CSV}?today=2026-02-01"),
    )
    .await;
    let fingerprint = item["item"]["fingerprint"]
        .as_str()
        .expect("a fingerprint, so an edit is told why");
    let batch = json!({"edits": [{
        "index": FROM_CSV, "fingerprint": fingerprint,
        "ops": [{"op": "setTxnTag", "name": "reviewed", "value": ""}]
    }]});
    let cases = [
        ("DELETE", uri.clone(), None),
        (
            "PATCH",
            uri.clone(),
            Some(json!({"description": "mine now"})),
        ),
        ("PATCH", uri.clone(), Some(json!({"status": "cleared"}))),
        ("PUT", uri.clone(), Some(whole)),
        ("POST", "/api/transactions/batch".to_string(), Some(batch)),
    ];
    // First: each refused edit re-reads the books, which is a new generation.
    let ignore = (
        "POST",
        "/api/diagnostics/ignore".to_string(),
        Some(json!({"tindex": FROM_CSV, "generation": item["generation"], "rule": null})),
    );
    for (method, uri, body) in std::iter::once(ignore).chain(cases) {
        let (status, answer) = call(&state, method, &uri, body.as_ref()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{method} {uri}: {answer}");
        let text = answer.to_string();
        assert!(text.contains("made from"), "{method} {uri}: {text}");
        assert!(text.contains("bank.csv"), "{method} {uri}: {text}");
    }
    assert_eq!(vault.write_count(), 0);
    assert_eq!(state.refresh().expect("refreshes"), Refreshed::Unchanged);
}

#[tokio::test]
async fn reviews_and_matches_leave_it_out() {
    let (_, state) = books();
    let queue = get(
        &state,
        "/api/review/queue?kind=recents&today=2026-01-10&limit=50",
    )
    .await;
    assert_eq!(queue["notEditable"], 1, "{queue}");
    assert!(
        !queue["items"].to_string().contains("to transfers"),
        "{queue}"
    );
    // Its other half is there, but a link is a tag in the file.
    let matches = get(&state, "/api/matches?today=2026-01-10").await;
    assert!(!matches.to_string().contains("to transfers"), "{matches}");
}

#[tokio::test]
async fn a_rewritten_file_is_read_again() {
    let (vault, state) = books();
    let watched: Vec<String> = state
        .watched_files()
        .iter()
        .map(|path| path.to_string_lossy().replace('\\', "/"))
        .collect();
    for file in ["data/bank.csv", "data/bank.csv.rules"] {
        assert!(
            watched.iter().any(|path| path.ends_with(file)),
            "{watched:?}"
        );
    }
    assert_eq!(
        state.source_files().len(),
        1,
        "never one a write may target"
    );

    vault.modify_in_place("books/data/bank.csv", format!("{CSV}2026-01-06,more,-1\n"));
    assert_eq!(state.refresh().expect("refreshes"), Refreshed::Reloaded);
    let rows = get(&state, "/api/journal/rows?limit=10&today=2026-02-01").await;
    assert!(rows.to_string().contains("\"more\""), "{rows}");
    assert_eq!(state.refresh().expect("refreshes"), Refreshed::Unchanged);

    // A mistake in it is a problem named at its row; the rest still reads.
    vault.modify_in_place("books/data/bank.csv", format!("{CSV}soon,oops,-1\n"));
    assert_eq!(state.refresh().expect("refreshes"), Refreshed::Reloaded);
    let found = get(&state, "/api/diagnostics?today=2026-02-01").await;
    let text = found.to_string();
    assert!(text.contains("csv-include"), "{text}");
    let rows = get(&state, "/api/journal/rows?limit=10&today=2026-02-01").await;
    assert!(rows.to_string().contains("to savings"), "{rows}");
}
