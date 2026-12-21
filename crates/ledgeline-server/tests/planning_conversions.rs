//! Commodity filters and conversions over HTTP on the planning reports: the
//! budget and its gaps, Insights, Subscriptions and Projections.
//!
//! The books are `fixtures/conversions/multi-currency.journal` (rupees,
//! dollars, euros, shares, reward points and AI tokens, with costs and `P`
//! prices), with `fixtures/conversions/budget-goals.journal` beside them for
//! the budget. The figures were read off hledger 2.0.99; the core suites
//! (`budget_conversions.rs` and friends) pin them in detail, so these check
//! the wire: the params reach the report, and `meta` and `commodities` come
//! back.

mod common;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use common::fixtures_dir;
use http_body_util::BodyExt;
use ledgeline::app;
use ledgeline_core::{Journal, parse_journal};
use serde_json::{Value, json};
use tower::ServiceExt;

/// `₹`, percent-encoded for a URI.
const RUPEE: &str = "%E2%82%B9";

/// The fixture files read as one journal, as `hledger -f A -f B` reads them.
fn journal_of(files: &[&str]) -> Journal {
    let text: String = files
        .iter()
        .map(|rel| std::fs::read_to_string(fixtures_dir().join(rel)).expect("fixture readable"))
        .collect::<Vec<_>>()
        .join("\n");
    parse_journal(&text, files[0]).expect("fixture parses")
}

fn budgeted_books() -> Journal {
    journal_of(&[
        "conversions/multi-currency.journal",
        "conversions/budget-goals.journal",
    ])
}

/// `GET uri` against a fresh app over `journal`: the status and the body,
/// JSON for a 200 and the plain-text message otherwise.
async fn get(journal: &Journal, uri: &str) -> (StatusCode, Value) {
    let request = Request::builder()
        .method("GET")
        .uri(uri)
        .body(Body::empty())
        .expect("request builds");
    let response = app(journal)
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
    let body = if status == StatusCode::OK {
        serde_json::from_slice(&bytes).expect("body is JSON")
    } else {
        Value::String(String::from_utf8_lossy(&bytes).into_owned())
    };
    (status, body)
}

async fn body_ok(journal: &Journal, uri: &str) -> Value {
    let (status, body) = get(journal, uri).await;
    assert_eq!(status, StatusCode::OK, "GET {uri}: {body}");
    body
}

/// A wire decimal (`{mantissa, places}`) as `(mantissa, places)` with
/// trailing zeros stripped.
fn dec(value: &Value) -> (i128, u32) {
    let mut mantissa: i128 = value["mantissa"]
        .as_str()
        .expect("mantissa string")
        .parse()
        .expect("mantissa");
    let mut places = u32::try_from(value["places"].as_u64().expect("places")).expect("places");
    while places > 0 && mantissa % 10 == 0 {
        mantissa /= 10;
        places -= 1;
    }
    (mantissa, places)
}

// ---------------------------------------------------------------------------
// Budget
// ---------------------------------------------------------------------------

/// March and April, the months the fixture's spending falls in.
const BUDGET: &str = "/api/budget?end=2026-04-30&interval=monthly&count=2&asOf=2026-04-30";
const GAPS: &str = "/api/budget/gaps?end=2026-04-30&interval=monthly&count=2";

fn budget_row<'a>(body: &'a Value, account: &str) -> &'a Value {
    body["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .find(|row| row["account"] == account)
        .unwrap_or_else(|| panic!("a row for {account}"))
}

/// As recorded by default: `hledger bal --budget -M` keeps the Paris dinner
/// in euros, so the travel bar has no verdict and says the euros were not
/// converted.
#[tokio::test]
async fn the_budget_defaults_to_as_recorded() {
    let journal = budgeted_books();
    let body = body_ok(&journal, BUDGET).await;
    assert_eq!(
        body,
        body_ok(&journal, &format!("{BUDGET}&value=none")).await
    );
    let travel = &budget_row(&body, "expenses:travel")["cells"][0];
    assert_eq!(dec(&travel["actual"]["€"]), (80, 0));
    assert_eq!(dec(&travel["goal"]["€"]), (50, 0));
    assert_eq!(body["meta"], json!({"unpriced": [], "fromCosts": []}));
    let present = body["commodities"]["present"].as_array().expect("present");
    assert!(present.contains(&json!("₹")), "{present:?}");
    assert!(
        body["commodities"]["showIn"]
            .as_array()
            .expect("showIn")
            .contains(&json!("₹"))
    );
    let ai = body["summary"]["sections"]
        .as_array()
        .expect("sections")
        .iter()
        .flat_map(|section| section["bars"].as_array().expect("bars"))
        .find(|bar| bar["account"] == "expenses:ai")
        .expect("an AI bar");
    assert_eq!(ai["health"], Value::Null);
    assert_eq!(ai["label"]["kind"], "unconverted");
}

/// `valueIn=₹`: actuals at their dates (`--value=then,₹`), goals at month end
/// (`--value=end,₹`): travel ₹7,304.00 of ₹4,565.00 in March. Reward points
/// have no price, so they stay and are named.
#[tokio::test]
async fn the_budget_shown_in_rupees_converts_actuals_and_goals() {
    let journal = budgeted_books();
    let body = body_ok(&journal, &format!("{BUDGET}&valueIn={RUPEE}")).await;
    let travel = &budget_row(&body, "expenses:travel")["cells"][0];
    assert_eq!(dec(&travel["actual"]["₹"]), (7304, 0));
    assert_eq!(dec(&travel["goal"]["₹"]), (4565, 0));
    assert_eq!(body["meta"]["unpriced"], json!(["POINTS"]));
    assert!(
        !body["meta"]["fromCosts"]
            .as_array()
            .expect("fromCosts")
            .is_empty()
    );
    let bars: Vec<&Value> = body["summary"]["sections"]
        .as_array()
        .expect("sections")
        .iter()
        .flat_map(|section| section["bars"].as_array().expect("bars"))
        .collect();
    let travel_bar = bars
        .iter()
        .find(|bar| bar["account"] == "expenses:travel")
        .expect("a travel bar");
    // The bar is the span: ₹7,304.00 of March's ₹4,565.00 plus April's
    // ₹4,620.00, in one commodity, so it has a verdict.
    assert_eq!(dec(&travel_bar["actual"]["₹"]), (7304, 0));
    assert_eq!(dec(&travel_bar["goal"]["₹"]), (9185, 0));
    assert_eq!(travel_bar["health"], "healthy");
}

/// The gaps take the same params: reward points, the one unbudgeted
/// category, stay as points and are named.
#[tokio::test]
async fn the_gaps_take_the_budget_conversion() {
    let journal = budgeted_books();
    let recorded = body_ok(&journal, GAPS).await;
    assert_eq!(recorded["meta"]["unpriced"], json!([]));
    let shown = body_ok(&journal, &format!("{GAPS}&valueIn={RUPEE}")).await;
    assert_eq!(shown["revenue"][0]["account"], "income:rewards");
    assert_eq!(dec(&shown["revenue"][0]["total"]["POINTS"]), (-500, 0));
    assert_eq!(shown["meta"]["unpriced"], json!(["POINTS"]));
}

/// Bad params are a `400` naming what was wrong, on both budget routes.
#[tokio::test]
async fn the_budget_refuses_what_it_cannot_answer() {
    let journal = budgeted_books();
    for uri in [BUDGET, GAPS] {
        for (query, says) in [
            ("only=$&except=TOK", "only and except cannot be combined"),
            ("atCost=yes", "atCost=yes"),
            ("value=fair", "market|cost|none"),
        ] {
            let (status, message) = get(&journal, &format!("{uri}&{query}")).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{uri}&{query}");
            let message = message.as_str().expect("text");
            assert!(message.contains(says), "{uri}&{query}: {message}");
        }
    }
    let (status, message) = get(&journal, &format!("{BUDGET}&valueIn=GBP")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{message}");
}

/// Books in one commodity see no change: the commodities block offers
/// nothing to choose, and the bars read as before.
#[tokio::test]
async fn a_one_commodity_budget_offers_nothing_to_choose() {
    let journal = journal_of(&["budget/basic.journal"]);
    let body = body_ok(
        &journal,
        "/api/budget?end=2026-02-28&interval=monthly&count=2",
    )
    .await;
    assert_eq!(body["commodities"]["present"], json!(["$"]));
    assert_eq!(body["meta"]["unpriced"], json!([]));
}
