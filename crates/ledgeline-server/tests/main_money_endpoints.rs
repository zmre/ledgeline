//! `value=main`: a report in the money the books mostly use, which the page
//! asks for while nobody has chosen. It must never refuse a report, drop an
//! amount or change what a caller that doesn't ask for it gets.

mod common;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use ledgeline::app;
use ledgeline_core::{Journal, parse_journal};
use serde_json::{Value, json};
use tower::ServiceExt;

const SPAN: &str = "from=2026-01-01&to=2026-12-31";

/// Every route the page asks for the main money, with its dates.
fn routes() -> Vec<String> {
    vec![
        "/api/reports/balancesheet/grouped?asOf=2026-12-31".to_string(),
        format!("/api/reports/balancesheet/columns?{SPAN}&interval=quarterly"),
        format!("/api/reports/incomestatement/grouped?{SPAN}"),
        format!("/api/reports/incomestatement/flows?{SPAN}"),
        format!("/api/reports/cashflow?{SPAN}&interval=quarterly&depth=3"),
        format!("/api/reports/accounts?{SPAN}&interval=quarterly&depth=3"),
        "/api/insights?start=2025-01-01&end=2026-12-31".to_string(),
    ]
}

fn books(text: &str) -> Journal {
    parse_journal(text, "main.journal").expect("parses")
}

fn many_stocks() -> Journal {
    let path = common::fixtures_dir().join("many-stocks/main.journal");
    books(&std::fs::read_to_string(path).expect("the fixture"))
}

async fn get(journal: &Journal, uri: &str) -> (StatusCode, Value) {
    let request = Request::get(uri).body(Body::empty()).expect("request");
    let response = app(journal).oneshot(request).await.expect("responds");
    let status = response.status();
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes();
    (
        status,
        serde_json::from_slice(&bytes)
            .unwrap_or_else(|_| Value::from(String::from_utf8_lossy(&bytes).into_owned())),
    )
}

async fn ok(journal: &Journal, uri: &str) -> Value {
    let (status, body) = get(journal, uri).await;
    assert_eq!(status, StatusCode::OK, "GET {uri}: {body}");
    body
}

/// `body` without `mainMoney`, which it must hold.
fn apart(mut body: Value) -> (Value, Value) {
    let main = body
        .as_object_mut()
        .and_then(|object| object.remove("mainMoney"))
        .expect("says what it is in");
    (main, body)
}

/// A wire amount in `commodity`, to the cent.
fn cents(total: &Value, commodity: &str) -> i128 {
    let amount = &total[commodity];
    let mantissa: i128 = amount["mantissa"]
        .to_string()
        .trim_matches('"')
        .parse()
        .expect("mantissa");
    let places = u32::try_from(amount["places"].as_u64().expect("places")).expect("small");
    if places <= 2 {
        return mantissa * 10_i128.pow(2 - places);
    }
    let unit = 10_i128.pow(places - 2);
    (mantissa + unit / 2).div_euclid(unit)
}

fn commodities(total: &Value) -> Vec<&str> {
    total
        .as_object()
        .expect("an amount")
        .keys()
        .map(String::as_str)
        .collect()
}

/// `hledger bs -e 2027-01-01 -X '$' --infer-market-prices`: assets, card, net.
#[tokio::test]
async fn sixty_stocks_and_some_euros_are_one_line_of_dollars_hledger_agrees_with() {
    let journal = many_stocks();
    let sheet = "/api/reports/balancesheet/grouped?asOf=2026-12-31";
    let recorded = ok(&journal, &format!("{sheet}&value=none")).await;
    assert!(commodities(&recorded["sections"][0]["total"]).len() > 60);

    let (main, body) = apart(ok(&journal, &format!("{sheet}&value=main")).await);
    assert_eq!(main, "$");
    let total = |index: usize| &body["sections"][index]["total"];
    assert_eq!(commodities(total(0)), ["$"]);
    assert_eq!(cents(total(0), "$"), 48_157_857);
    assert_eq!(cents(total(1), "$"), 69_981);
    // The market-value path, its balancing line and all.
    assert_eq!(body["check"], json!({}));
    let chosen = ok(&journal, &format!("{sheet}&valueIn=%24")).await;
    assert_eq!(body, chosen, "the same report as choosing it by hand");
}

#[tokio::test]
async fn every_route_answers_as_if_the_main_money_had_been_chosen() {
    let journal = many_stocks();
    for route in routes() {
        let (main, body) = apart(ok(&journal, &format!("{route}&value=main")).await);
        assert_eq!(main, "$", "{route}");
        assert_eq!(
            body,
            ok(&journal, &format!("{route}&valueIn=%24")).await,
            "{route}"
        );
    }
}

#[tokio::test]
async fn a_caller_that_doesnt_ask_still_gets_it_as_recorded() {
    let journal = many_stocks();
    for route in routes() {
        let plain = ok(&journal, &route).await;
        assert!(plain.get("mainMoney").is_none(), "{route}");
        assert_eq!(
            plain,
            ok(&journal, &format!("{route}&value=none")).await,
            "{route}"
        );
    }
}

/// Asked in the main money, `journal`'s reports are exactly as recorded.
async fn assert_as_recorded(journal: &Journal) {
    for route in routes() {
        let (main, body) = apart(ok(journal, &format!("{route}&value=main")).await);
        assert_eq!(main, Value::Null, "{route}");
        assert_eq!(
            body,
            ok(journal, &format!("{route}&value=none")).await,
            "{route}"
        );
    }
}

#[tokio::test]
async fn books_in_one_currency_are_as_they_were() {
    assert_as_recorded(&books(concat!(
        "2026-01-05 pay\n    assets:bank  $900\n    income:salary\n\n",
        "2026-02-05 shop\n    expenses:food  $20\n    assets:bank\n",
    )))
    .await;
}

#[tokio::test]
async fn books_that_count_no_money_are_as_they_were() {
    assert_as_recorded(&books(concat!(
        "2026-01-05 ran\n    assets:run  5 mi\n    income:run\n\n",
        "2026-02-05 read\n    assets:read  2 h\n    income:read\n",
    )))
    .await;
}

/// Dollars, dollar-priced shares, and tokens nothing prices.
const UNPRICED: &str = concat!(
    "P 2026-06-01 AAPL $100\n\n",
    "2026-01-05 pay\n    assets:bank  $900\n    income:salary\n\n",
    "2026-02-05 buy\n    assets:broker  2 AAPL @ $90\n    assets:bank\n\n",
    "2026-03-05 airdrop\n    assets:wallet  7 TOK\n    income:airdrop\n",
);

#[tokio::test]
async fn a_holding_with_no_price_stays_itself_with_the_note() {
    let journal = books(UNPRICED);
    let sheet = "/api/reports/balancesheet/grouped?asOf=2026-12-31&value=main";
    let (main, body) = apart(ok(&journal, sheet).await);
    assert_eq!(main, "$");
    let total = &body["sections"][0]["total"];
    assert_eq!(commodities(total), ["$", "TOK"]);
    assert_eq!(cents(total, "$"), 92_000, "$720 and two shares at $100");
    assert_eq!(cents(total, "TOK"), 700);
    assert_eq!(body["meta"]["unpriced"], json!(["TOK"]));
}

/// A report that holds nothing the main money reaches: refused when it was
/// chosen by hand, shown as recorded when nobody chose.
#[tokio::test]
async fn a_report_nothing_on_converts_is_as_recorded_rather_than_refused() {
    let journal = books(concat!(
        "2026-01-05 airdrop\n    assets:wallet  7 TOK\n    income:airdrop\n\n",
        "2026-06-05 pay\n    assets:bank  $900\n    income:salary\n",
    ));
    let january = "/api/reports/incomestatement/grouped?from=2026-01-01&to=2026-01-31";
    let (status, _) = get(&journal, &format!("{january}&valueIn=%24")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (main, body) = apart(ok(&journal, &format!("{january}&value=main")).await);
    assert_eq!(main, Value::Null);
    assert_eq!(body, ok(&journal, &format!("{january}&value=none")).await);
}

#[tokio::test]
async fn a_filter_works_with_the_main_money_whatever_it_leaves() {
    let journal = books(UNPRICED);
    let sheet = "/api/reports/balancesheet/grouped?asOf=2026-12-31&value=main";
    let wallet = ok(&journal, &format!("{sheet}&q=wallet")).await;
    assert_eq!(wallet["mainMoney"], Value::Null, "{wallet}");
    assert_eq!(wallet["filter"]["applied"], true);
    assert_eq!(commodities(&wallet["sections"][0]["total"]), ["TOK"]);
    let broker = ok(&journal, &format!("{sheet}&q=broker")).await;
    assert_eq!(broker["mainMoney"], "$");
    assert_eq!(cents(&broker["sections"][0]["total"], "$"), 20_000);
}

/// Mostly euros by the income and expenses, whatever the larger balance is in.
#[tokio::test]
async fn the_main_money_is_the_one_the_books_earn_and_spend() {
    let journal = books(concat!(
        "P 2026-01-01 $ €0.90\n\n",
        "2026-01-01 opening\n    assets:us  $90000\n    equity:opening\n\n",
        "2026-01-05 pay\n    assets:bank  €900\n    income:salary\n\n",
        "2026-02-05 shop\n    expenses:food  €20\n    assets:bank\n",
    ));
    for route in routes() {
        let body = ok(&journal, &format!("{route}&value=main")).await;
        assert_eq!(body["mainMoney"], "€", "{route}");
    }
}

#[tokio::test]
async fn only_the_reports_that_open_in_it_take_it() {
    let journal = many_stocks();
    let net_worth = "/api/reports/networth?end=2026-12-31&interval=yearly&count=2&depth=1";
    let (status, _) = get(&journal, &format!("{net_worth}&value=main")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    // An unknown one is told what there is, on either kind.
    let sheet = "/api/reports/balancesheet/grouped?asOf=2026-12-31";
    for (route, expected) in [
        (net_worth, "market|cost|none"),
        (sheet, "market|main|cost|none"),
    ] {
        let (status, body) = get(&journal, &format!("{route}&value=mian")).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let said = format!("unknown value 'mian' (expected {expected})");
        assert!(body.to_string().contains(&said), "{body}");
    }
    // A commodity named beside it is the plainer wish.
    let both = ok(&journal, &format!("{sheet}&value=main&valueIn=%E2%82%AC")).await;
    assert_eq!(both["base"], "€");
    assert!(both.get("mainMoney").is_none());
}
