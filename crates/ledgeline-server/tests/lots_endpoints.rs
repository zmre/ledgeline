//! Lot tracking over HTTP: what the journal rows say about lots (the written
//! amounts beside the served ones, generated gain legs), the edit wire's
//! `lot` and `lotsAsSent`, and `/api/lots/status` and `/api/lots/track`.
//!
//! Every journal here is invented.

mod common;

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use ledgeline::{AppState, router_with_state};
use serde_json::{Value, json};
use tower::ServiceExt;

const BOOK: &str = "\
account equity:opening  ; type: E
account revenues:gain  ; type: G
commodity BTC  ; lots: FIFO

2026-01-01 Opening
    assets:wallet1     2 BTC @ $100
    equity:opening

2026-02-01 Move, paying a fee in kind
    assets:wallet1    -2 BTC
    assets:wallet2     1.9 BTC
    expenses:fees      0.1 BTC

2026-03-01 Sell
    assets:wallet2    -1 BTC @ $150
    assets:cash        $150
";

static SEQ: AtomicU64 = AtomicU64::new(0);

fn state_for(content: &str) -> (AppState, PathBuf) {
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join("ledgeline-lots-endpoint-tests");
    std::fs::create_dir_all(&dir).expect("temp dir");
    let path = dir.join(format!("lots-{}-{seq}.journal", std::process::id()));
    std::fs::write(&path, content).expect("write temp journal");
    let state = AppState::from_journal_path(&path).expect("editor opens");
    (state, path)
}

async fn request(
    state: &AppState,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (StatusCode, Value, String) {
    let uri = common::as_read(state, method, uri).await;
    let builder = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::ORIGIN, "https://spa.example");
    let request = match body {
        Some(json) => builder
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(serde_json::to_vec(&json).expect("serialize")))
            .expect("request builds"),
        None => builder.body(Body::empty()).expect("request builds"),
    };
    let response = router_with_state(state.clone())
        .oneshot(request)
        .await
        .expect("router responds");
    let status = response.status();
    let bytes = http_body_util::BodyExt::collect(response.into_body())
        .await
        .expect("body collects")
        .to_bytes();
    let text = String::from_utf8_lossy(&bytes).to_string();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        text,
    )
}

async fn rows(state: &AppState) -> Vec<Value> {
    let (status, body, text) =
        request(state, "GET", "/api/journal/rows?limit=100&order=asc", None).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    body["rows"].as_array().expect("rows").clone()
}

fn row<'a>(rows: &'a [Value], description: &str) -> &'a Value {
    rows.iter()
        .find(|row| row["description"] == description)
        .unwrap_or_else(|| panic!("no row {description}: {rows:#?}"))
}

fn dec(mantissa: &str, places: u32) -> Value {
    json!({"mantissa": mantissa, "places": places})
}

#[tokio::test]
async fn rows_carry_the_written_amounts_and_mark_generated_legs() {
    let (state, _) = state_for(BOOK);
    let rows = rows(&state).await;

    let moved = row(&rows, "Move, paying a fee in kind");
    let postings = moved["postings"].as_array().expect("postings");
    let fee_part = postings
        .iter()
        .find(|p| p["account"] == "assets:wallet1" && p["lot"]["generated"] == true)
        .expect("the fee part is a generated lot posting");
    assert!(fee_part.get("written").is_none(), "{fee_part}");
    let transfer = postings
        .iter()
        .find(|p| p["account"] == "assets:wallet1" && p["lot"]["generated"].is_null())
        .expect("the transfer part");
    assert_eq!(transfer["amounts"][0]["qty"]["m"], "-19", "{transfer}");
    assert_eq!(
        transfer["written"][0]["qty"]["m"], "-2",
        "the editor sends back what the file writes: {transfer}"
    );

    let sale = row(&rows, "Sell");
    let gain = sale["postings"]
        .as_array()
        .expect("postings")
        .iter()
        .find(|p| p["account"] == "revenues:gain")
        .expect("an inferred gain leg");
    assert_eq!(gain["lot"]["generated"], true);
    assert_eq!(gain["lot"]["role"], "gain");
    let sold = &sale["postings"][0];
    assert_eq!(sold["lot"]["role"], "dispose");
    assert_eq!(sold["amounts"][0]["lot"]["date"], "2026-01-01", "{sold}");
    assert!(
        sold["written"][0].get("lot").is_none(),
        "the file names no lot: {sold}"
    );
}

#[tokio::test]
async fn a_replace_that_states_its_lots_writes_them_in_the_least_syntax() {
    let (state, path) = state_for(BOOK);
    let index = row(&rows(&state).await, "Opening")["index"].clone();
    let body = json!({
        "date": "2026-01-01",
        "description": "Opening",
        "lotsAsSent": true,
        "postings": [
            {"account": "assets:wallet1", "amount": {
                "commodity": "BTC", "quantity": dec("2", 0),
                "cost": {"kind": "unit", "amount": {"commodity": "$", "quantity": dec("100", 0)}},
                "lot": {"date": "2025-06-01", "label": "cold",
                        "cost": {"kind": "unit", "amount": {"commodity": "$", "quantity": dec("100", 0)}}}
            }},
            {"account": "equity:opening"}
        ]
    });
    let (status, _, text) = request(
        &state,
        "PUT",
        &format!("/api/transactions/{index}"),
        Some(body),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let file = std::fs::read_to_string(&path).expect("read back");
    assert!(
        file.contains("2 BTC {2025-06-01, \"cold\", $100}"),
        "{file}"
    );
    assert!(file.contains("equity:opening  $-200"), "{file}");
}

#[tokio::test]
async fn a_replace_sending_the_written_quantity_keeps_a_fee_split_transfer() {
    let (state, path) = state_for(BOOK);
    let rows = rows(&state).await;
    let moved = row(&rows, "Move, paying a fee in kind");
    let index = moved["index"].clone();
    let body = json!({
        "date": "2026-02-01",
        "description": "Moved to cold storage",
        "lotsAsSent": true,
        "postings": [
            {"account": "assets:wallet1", "amount": {"commodity": "BTC", "quantity": dec("-2", 0)}},
            {"account": "assets:wallet2", "amount": {"commodity": "BTC", "quantity": dec("19", 1)}},
            {"account": "expenses:fees", "amount": {"commodity": "BTC", "quantity": dec("1", 1)}}
        ]
    });
    let (status, _, text) = request(
        &state,
        "PUT",
        &format!("/api/transactions/{index}"),
        Some(body),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let file = std::fs::read_to_string(&path).expect("read back");
    assert!(file.contains("2026-02-01 Moved to cold storage"), "{file}");
    assert!(file.contains("    assets:wallet1    -2 BTC\n"), "{file}");
}

#[tokio::test]
async fn an_added_entry_with_a_lot_is_written_with_its_balancing_leg() {
    let (state, path) = state_for(BOOK);
    let body = json!({
        "date": "2026-04-01",
        "description": "Gift received",
        "lotsAsSent": true,
        "postings": [
            {"account": "assets:wallet1", "amount": {
                "commodity": "BTC", "quantity": dec("1", 0),
                "lot": {"date": "2024-01-01",
                        "cost": {"kind": "unit", "amount": {"commodity": "$", "quantity": dec("40", 0)}}}
            }},
            {"account": "equity:opening"}
        ]
    });
    let (status, _, text) = request(&state, "POST", "/api/transactions", Some(body)).await;
    assert_eq!(status, StatusCode::CREATED, "{text}");
    let file = std::fs::read_to_string(&path).expect("read back");
    assert!(file.contains("1 BTC {2024-01-01, $40}"), "{file}");
    assert!(file.contains("equity:opening  $-40"), "{file}");
}

#[tokio::test]
async fn a_lot_with_a_bad_label_is_a_400() {
    let (state, _) = state_for(BOOK);
    let body = json!({
        "date": "2026-04-01",
        "lotsAsSent": true,
        "postings": [
            {"account": "assets:wallet1", "amount": {
                "commodity": "BTC", "quantity": dec("1", 0),
                "lot": {"label": "has \"quotes\""}
            }},
            {"account": "equity:opening"}
        ]
    });
    let (status, _, text) = request(&state, "POST", "/api/transactions", Some(body)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{text}");
    assert!(text.contains("label"), "{text}");
}

#[tokio::test]
async fn lots_status_and_track() {
    let plain = "\
commodity VTI

2026-01-01 Buy
    assets:broker      10 VTI @ $200
    assets:cash        $-2000
";
    let (state, path) = state_for(plain);
    let (status, body, text) = request(&state, "GET", "/api/lots/status", None).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    assert_eq!(body["usesLots"], false);
    assert_eq!(body["tracked"], json!([]));
    assert!(body.get("hledger").is_none(), "no probe for a plain book");
    assert_eq!(body["methods"][0], "FIFO");

    let (status, body, text) = request(
        &state,
        "POST",
        "/api/lots/track",
        Some(json!({"commodity": "VTI", "method": "fifo"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{text}");
    assert_eq!(body["changed"], true);
    assert_eq!(body["method"], "FIFO");
    assert_eq!(body["undo"]["what"], "Lots tracked for VTI");
    let file = std::fs::read_to_string(&path).expect("read back");
    assert!(file.starts_with("commodity VTI  ; lots: FIFO\n"), "{file}");

    let (_, body, _) = request(&state, "GET", "/api/lots/status", None).await;
    assert_eq!(body["usesLots"], true);
    assert_eq!(
        body["tracked"],
        json!([{"commodity": "VTI", "method": "FIFO"}])
    );

    let (status, _, text) = request(
        &state,
        "POST",
        "/api/lots/track",
        Some(json!({"commodity": "VTI", "method": "SOMETIMES"})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{text}");

    let (status, body, text) = request(
        &state,
        "POST",
        "/api/lots/track",
        Some(json!({"commodity": "VTI", "method": null})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{text}");
    assert_eq!(body["changed"], true);
    assert_eq!(body.get("method"), None);
    let file = std::fs::read_to_string(&path).expect("read back");
    assert!(file.starts_with("commodity VTI\n"), "{file}");
}

/// The book `web/e2e/lots.e2e.ts` runs on: the figures that spec asserts.
#[tokio::test]
async fn the_lots_e2e_book_reads_as_its_spec_expects() {
    let text = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/lots-e2e/books.journal"),
    )
    .expect("the fixture");
    let (state, _) = state_for(&text);
    let (status, body, text) =
        request(&state, "GET", "/api/holdings/lots?asOf=2026-04-01", None).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let lots = body["lots"].as_array().expect("lots");
    assert_eq!(lots.len(), 1, "{body:#}");
    assert_eq!(lots[0]["date"], "2026-02-02");
    assert_eq!(lots[0]["units"]["mantissa"], "5");
    assert_eq!(
        lots[0]["unrealised"],
        json!({"mantissa": "100", "places": 0}),
        "{body:#}"
    );
    assert_eq!(
        body["realised"][0]["gain"],
        json!({"mantissa": "250", "places": 0}),
        "{body:#}"
    );

    let rows = rows(&state).await;
    let sale = row(&rows, "Sell some Apple");
    let gain = sale["postings"]
        .as_array()
        .expect("postings")
        .iter()
        .find(|p| p["account"] == "revenues:gain")
        .expect("the inferred gain");
    assert_eq!(gain["lot"]["generated"], true);
    assert_eq!(
        sale["postings"][0]["lot"]["lots"].as_array().map(Vec::len),
        Some(2)
    );

    let (_, status_body, _) = request(&state, "GET", "/api/lots/status", None).await;
    assert_eq!(status_body["usesLots"], true);
    assert_eq!(
        status_body["tracked"],
        json!([{"commodity": "AAPL", "method": "FIFO"}])
    );
}

/// `fixtures/conversions/lots-two-currencies.journal`: AAPL lots quoted in
/// dollars, one bought in dollars and one in euros. Each lot is in its
/// holding's row currency, priced as `/api/holdings` prices the row, and a
/// lot bought in another currency has its cost converted at the rate on its
/// date:
///
/// ```text
/// hledger -f fixtures/conversions/lots-two-currencies.journal bal assets:broker -V -e 2026-07-01 -N
///   $3,150.00
/// hledger -f fixtures/conversions/lots-two-currencies.journal bal assets:broker -B --value=then,$ -b 2026-03-01 -e 2026-07-01 -N
///   $1,024.00   (the euro lot's cost in dollars)
/// hledger -f fixtures/conversions/lots-two-currencies.journal bal assets:broker -X € -e 2026-07-01 -N
///   €2,520.00   (the $210.00 quote at € $1.25)
/// hledger -f fixtures/conversions/lots-two-currencies.journal bal assets:broker -B --value=then,€ -e 2026-07-01 -N
///   €2,240.00   (€1,440.00 for the dollar lot, €800.00 as written for the euro one)
/// ```
///
/// Holdings converts the dollar quote, so `--infer-market-prices`' direct
/// €160.00 from the euro purchase (hledger's `-X €` then says €2,400.00) is
/// not used.
#[tokio::test]
async fn lots_follow_the_holdings_view() {
    let text = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/conversions/lots-two-currencies.journal"),
    )
    .expect("the fixture");
    let (state, _) = state_for(&text);
    let lot_on = |body: &Value, date: &str| -> Value {
        body["lots"]
            .as_array()
            .expect("lots")
            .iter()
            .find(|lot| lot["date"] == date)
            .unwrap_or_else(|| panic!("no lot on {date}: {body:#}"))
            .clone()
    };
    let figure = |lot: &Value, key: &str| -> f64 {
        let mantissa: f64 = lot[key]["mantissa"]
            .as_str()
            .and_then(|m| m.parse().ok())
            .unwrap_or_else(|| panic!("{key} in {lot:#}"));
        let places = lot[key]["places"].as_i64().expect("places");
        mantissa / 10f64.powi(i32::try_from(places).expect("places fit"))
    };

    let (status, recorded, text) =
        request(&state, "GET", "/api/holdings/lots?asOf=2026-06-30", None).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let dollars = lot_on(&recorded, "2026-01-15");
    let euros = lot_on(&recorded, "2026-03-02");
    for lot in [&dollars, &euros] {
        assert_eq!(lot["currency"], "$", "{lot:#}");
    }
    assert_eq!(euros["costCommodity"], "€");
    assert_eq!(euros["cost"], dec("800", 0), "the cost stays as written");
    assert!((figure(&dollars, "value") - 2_100.0).abs() < 1e-9);
    assert!((figure(&dollars, "basis") - 1_800.0).abs() < 1e-9);
    assert!((figure(&dollars, "unrealised") - 300.0).abs() < 1e-9);
    assert!((figure(&euros, "value") - 1_050.0).abs() < 1e-9);
    assert!((figure(&euros, "basis") - 1_024.0).abs() < 1e-9);
    assert!((figure(&euros, "unrealised") - 26.0).abs() < 1e-9);

    let (status, shown, text) = request(
        &state,
        "GET",
        "/api/holdings/lots?asOf=2026-06-30&valueIn=%E2%82%AC",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{text}");
    assert_eq!(shown["base"], "€");
    let dollars = lot_on(&shown, "2026-01-15");
    let euros = lot_on(&shown, "2026-03-02");
    for lot in [&dollars, &euros] {
        assert_eq!(lot["currency"], "€", "{lot:#}");
    }
    assert!((figure(&dollars, "value") - 1_680.0).abs() < 1e-9);
    assert!((figure(&dollars, "basis") - 1_440.0).abs() < 1e-9);
    assert!((figure(&dollars, "unrealised") - 240.0).abs() < 1e-9);
    assert!((figure(&euros, "value") - 840.0).abs() < 1e-9);
    assert!((figure(&euros, "basis") - 800.0).abs() < 1e-9);
    assert!((figure(&euros, "unrealised") - 40.0).abs() < 1e-9);

    // A filter that leaves the holding out leaves its lots out too.
    let (status, filtered, text) = request(
        &state,
        "GET",
        "/api/holdings/lots?asOf=2026-06-30&only=EUR",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{text}");
    assert_eq!(filtered["lots"], json!([]), "{filtered:#}");
}
