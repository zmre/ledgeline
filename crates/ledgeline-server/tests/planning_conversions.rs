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

/// `valueIn=₹`: actuals at their dates and goals on the day they fire, as
/// `bal --budget --value=then,₹ --infer-market-prices` reads them: travel
/// ₹7,304.00 of ₹4,523.50 in March. Reward points have no price, so they stay
/// and are named.
#[tokio::test]
async fn the_budget_shown_in_rupees_converts_actuals_and_goals() {
    let journal = budgeted_books();
    let body = body_ok(&journal, &format!("{BUDGET}&valueIn={RUPEE}")).await;
    let travel = &budget_row(&body, "expenses:travel")["cells"][0];
    assert_eq!(dec(&travel["actual"]["₹"]), (7304, 0));
    assert_eq!(dec(&travel["goal"]["₹"]), (45235, 1));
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
    // The bar is the span: ₹7,304.00 of March's ₹4,523.50 plus April's
    // ₹4,620.00, in one commodity, so it has a verdict.
    assert_eq!(dec(&travel_bar["actual"]["₹"]), (7304, 0));
    assert_eq!(dec(&travel_bar["goal"]["₹"]), (91435, 1));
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

// ---------------------------------------------------------------------------
// Insights
// ---------------------------------------------------------------------------

fn books() -> Journal {
    journal_of(&["conversions/multi-currency.journal"])
}

/// 2026Q1 against 2026Q2.
const INSIGHTS: &str = "/api/insights?start=2026-01-01&end=2026-06-30";

/// As recorded: each box keeps its commodities, the lists are drawn in the
/// money most income and expense accounts hold, and what they leave out is
/// named.
#[tokio::test]
async fn insights_default_to_as_recorded_and_name_what_they_leave_out() {
    let body = body_ok(&books(), INSIGHTS).await;
    // Rupees: the salary and food accounts, ahead of travel in euros. No
    // income or expense is in dollars, though dollars are posted most.
    assert_eq!(body["base"], "₹");
    // hledger is -b 2026-01-01 -e 2026-04-01: 120,000 TOK, €80.00, ₹6,500.00
    let expenses = &body["expenses"]["previous"];
    assert_eq!(dec(&expenses["₹"]), (6500, 0));
    assert_eq!(dec(&expenses["€"]), (80, 0));
    assert_eq!(dec(&expenses["TOK"]), (120000, 0));
    assert_eq!(body["notShown"], json!(["TOK", "€"]));
    assert_eq!(body["meta"]["unpriced"], json!(["POINTS"]));
    assert!(body["meta"]["fromCosts"].is_array());
    assert!(
        body["commodities"]["showIn"]
            .as_array()
            .expect("showIn")
            .contains(&json!("₹"))
    );
}

/// `valueIn=₹` values every flow at its date and draws in rupees.
#[tokio::test]
async fn insights_shown_in_rupees_draw_every_flow_in_rupees() {
    let body = body_ok(&books(), &format!("{INSIGHTS}&valueIn={RUPEE}")).await;
    assert_eq!(body["base"], "₹");
    // hledger is -b 2026-01-01 -e 2026-04-01 --value=then,₹ --infer-market-prices:
    //   Expenses ₹13,833.88
    assert_eq!(dec(&body["expenses"]["previous"]["₹"]), (1383388, 2));
    assert_eq!(body["notShown"], json!([]));
    assert_eq!(body["topPayees"][0]["payee"], "AI usage");
    assert_eq!(dec(&body["topPayees"][0]["current"]), (42, 0));
}

#[tokio::test]
async fn insights_refuse_what_they_cannot_answer() {
    let (status, _) = get(&books(), &format!("{INSIGHTS}&valueIn=USDD")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = get(&books(), &format!("{INSIGHTS}&value=bogus")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

/// `only=₹` keeps the rupees alone, before anything else.
#[tokio::test]
async fn insights_take_a_commodity_filter() {
    let body = body_ok(&books(), &format!("{INSIGHTS}&only={RUPEE}")).await;
    assert_eq!(body["base"], "₹");
    // hledger bal type:AL cur:₹ -e 2026-07-01: ₹943,500.00
    assert_eq!(
        body["netWorth"]["current"],
        json!({"₹": {"mantissa": "94350000", "places": 2}})
    );
    assert_eq!(body["hasHoldings"], false);
}

/// A book in one commodity gets a one-entry `present`: no control.
#[tokio::test]
async fn a_one_commodity_dashboard_offers_nothing_to_choose() {
    let journal = journal_of(&["insights/top-payees.journal"]);
    let body = body_ok(&journal, "/api/insights?start=2025-01-01&end=2025-12-31").await;
    assert_eq!(body["commodities"]["present"], json!(["$"]));
    assert_eq!(body["notShown"], json!([]));
    assert_eq!(body["meta"], json!({"unpriced": [], "fromCosts": []}));
}

// ---------------------------------------------------------------------------
// Subscriptions
// ---------------------------------------------------------------------------

/// Six monthly charges in euros and six in dollars, and a euro price.
fn two_currency_charges() -> Journal {
    let mut text = String::from("P 2025-01-01 EUR $1.10\n\n");
    for month in 1..=6 {
        text.push_str(&format!(
            "2025-{month:02}-10 Euro Streamer\n    expenses:subscriptions   9.99 EUR\n    assets:bank:checking\n\n\
             2025-{month:02}-12 Dollar Streamer\n    expenses:subscriptions   $9.99\n    assets:bank:checking\n\n"
        ));
    }
    parse_journal(&text, "charges.journal").expect("journal parses")
}

const SUBSCRIPTIONS: &str = "/api/subscriptions?asOf=2025-07-31";

fn subscription<'a>(body: &'a Value, payee: &str) -> &'a Value {
    body["monthly"]
        .as_array()
        .expect("monthly")
        .iter()
        .find(|row| row["payee"] == payee)
        .unwrap_or_else(|| panic!("{payee} in {body}"))
}

/// As recorded, each charge in its own commodity, each list totalled per
/// commodity.
#[tokio::test]
async fn subscriptions_list_each_charge_in_its_own_commodity() {
    let journal = two_currency_charges();
    let body = body_ok(&journal, SUBSCRIPTIONS).await;
    assert_eq!(subscription(&body, "Euro Streamer")["commodity"], "EUR");
    assert_eq!(subscription(&body, "Dollar Streamer")["commodity"], "$");
    let totals = body["monthlyTotals"].as_array().expect("monthlyTotals");
    assert_eq!(totals.len(), 2, "{totals:?}");
    assert!(
        totals
            .iter()
            .all(|total| dec(&total["perYear"]) == (11988, 2))
    );
    assert_eq!(body["meta"], json!({"unpriced": [], "fromCosts": []}));
    assert_eq!(
        body["commodities"]["present"].as_array().map(Vec::len),
        Some(2)
    );
}

/// `valueIn=$` values each euro charge on its date and totals one commodity.
#[tokio::test]
async fn subscriptions_shown_in_dollars_total_in_one_commodity() {
    let journal = two_currency_charges();
    let body = body_ok(&journal, &format!("{SUBSCRIPTIONS}&valueIn=$")).await;
    let euro = subscription(&body, "Euro Streamer");
    assert_eq!(euro["commodity"], "$");
    assert_eq!(dec(&euro["typicalAmount"]), (10989, 3));
    assert_eq!(body["monthlyTotals"].as_array().map(Vec::len), Some(1));
    let (status, _) = get(&journal, &format!("{SUBSCRIPTIONS}&valueIn=GBP")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}
