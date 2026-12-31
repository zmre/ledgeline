//! `q=` over the wire: what each report route does with a filter, and
//! `GET /api/filter/preview`.
//!
//! The figures a filter gives are held to hledger's in
//! `ledgeline-core/tests/scope_statements.rs`. This file is about the routes:
//! which take a filter, what they say of it, and that without one nothing about
//! an answer changes.

mod common;

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderName, Request, StatusCode, header};
use http_body_util::BodyExt;
use ledgeline::{AccessToken, AppState, Security, app, router_with_security};
use ledgeline_core::{Journal, parse_journal};
use serde_json::{Value, json};
use tower::ServiceExt;

/// Every route a filter narrows, over 2024.
const FILTERED: [&str; 14] = [
    "/api/reports/balancesheet?asOf=2024-12-30",
    "/api/reports/balancesheet/grouped?asOf=2024-12-30",
    "/api/reports/balancesheet/columns?from=2024-01-01&to=2024-12-30&interval=quarterly",
    "/api/reports/incomestatement?from=2024-01-01&to=2024-12-30",
    "/api/reports/incomestatement/grouped?from=2024-01-01&to=2024-12-30",
    "/api/reports/incomestatement/grouped?from=2024-01-01&to=2024-12-30&interval=quarterly",
    "/api/reports/incomestatement/flows?from=2024-01-01&to=2024-12-30",
    "/api/reports/cashflow?from=2024-01-01&to=2024-12-30&interval=quarterly",
    "/api/reports/accounts?from=2024-01-01&to=2024-12-30",
    "/api/reports/accounts?from=2024-01-01&to=2024-12-30&empty=1",
    "/api/reports/networth?end=2024-12-30",
    "/api/insights?start=2024-01-01&end=2024-12-30",
    "/api/saas?start=2024-01-01&end=2024-12-30&asOf=2024-12-30",
    "/api/subscriptions?asOf=2024-12-30",
];

/// Every route that is sent a filter and can't apply it.
const UNFILTERED: [&str; 7] = [
    "/api/budget?end=2024-12-30",
    "/api/budget/gaps?end=2024-12-30",
    "/api/holdings?asOf=2024-12-30",
    "/api/holdings/lots?asOf=2024-12-30",
    "/api/holdings/series?asOf=2024-12-30",
    "/api/holdings/other?asOf=2024-12-30",
    "/api/holdings/other/series?asOf=2024-12-30",
];

fn two_lives() -> Journal {
    let path = common::fixtures_dir().join("scope/two-lives.journal");
    let text = std::fs::read_to_string(&path).expect("the fixture");
    parse_journal(&text, "two-lives.journal").expect("parses")
}

/// `uri` with `q=text` added.
fn asking(uri: &str, text: &str) -> String {
    let encoded: String = text.bytes().map(|byte| format!("%{byte:02X}")).collect();
    let joint = if uri.contains('?') { '&' } else { '?' };
    format!("{uri}{joint}q={encoded}")
}

struct Got {
    status: StatusCode,
    kind: Option<String>,
    body: Vec<u8>,
}

impl Got {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).expect("JSON")
    }
}

async fn get(router: &Router, uri: &str) -> Got {
    let request = Request::builder()
        .uri(uri)
        .body(Body::empty())
        .expect("request builds");
    let response = router
        .clone()
        .oneshot(request)
        .await
        .expect("router responds");
    Got {
        status: response.status(),
        kind: response
            .headers()
            .get("x-ledgeline-error")
            .map(|kind| kind.to_str().expect("text").to_string()),
        body: response
            .into_body()
            .collect()
            .await
            .expect("a body")
            .to_bytes()
            .to_vec(),
    }
}

async fn ok(router: &Router, uri: &str) -> Value {
    let got = get(router, uri).await;
    let text = String::from_utf8_lossy(&got.body);
    assert_eq!(got.status, StatusCode::OK, "{uri}: {text}");
    got.json()
}

/// A wire amount in cents of `symbol`.
fn cents(amount: &Value, symbol: &str) -> i128 {
    let Some(amount) = amount.get(symbol) else {
        return 0;
    };
    let mantissa: i128 = amount["mantissa"]
        .as_str()
        .expect("a mantissa")
        .parse()
        .expect("a number");
    match amount["places"].as_u64().expect("places") {
        0 => mantissa * 100,
        1 => mantissa * 10,
        2 => mantissa,
        places => panic!("{places} places"),
    }
}

/// The one line called `name` on a grouped balance sheet.
fn line<'v>(sheet: &'v Value, name: &str) -> &'v Value {
    sheet["sections"]
        .as_array()
        .expect("sections")
        .iter()
        .flat_map(|section| section["groups"].as_array().expect("groups"))
        .find(|group| group["name"] == name)
        .unwrap_or_else(|| panic!("no {name} in {sheet:#}"))
}

/// The kinds of the notes on a filtered answer.
fn notes(answer: &Value) -> Vec<&str> {
    answer["filter"]["notes"]
        .as_array()
        .expect("notes")
        .iter()
        .map(|note| note["kind"].as_str().expect("a kind"))
        .collect()
}

#[tokio::test]
async fn without_a_filter_an_answer_says_nothing_about_one() {
    let router = app(&two_lives());
    for uri in FILTERED.iter().chain(&UNFILTERED) {
        let whole = get(&router, uri).await;
        assert_eq!(whole.status, StatusCode::OK, "{uri}");
        assert_eq!(whole.json().get("filter"), None, "{uri}");
        // An empty field is no filter.
        for text in ["", "  "] {
            let empty = get(&router, &asking(uri, text)).await;
            assert!(empty.body == whole.body, "{uri} changed with q={text:?}");
        }
    }
}

#[tokio::test]
async fn a_filter_is_applied_and_said_to_be() {
    let router = app(&two_lives());
    for uri in FILTERED {
        let whole = ok(&router, uri).await;
        let mut answer = ok(&router, &asking(uri, ":biz")).await;
        assert_eq!(answer["filter"]["query"], ":biz", "{uri}");
        assert_eq!(answer["filter"]["applied"], true, "{uri}");
        assert_eq!(answer["filter"]["transactions"], 15, "{uri}");
        assert_eq!(answer["filter"]["postings"], 28, "{uri}");
        // Insights leaves its investments out, and says so.
        let expected: &[&str] = if uri.starts_with("/api/insights") {
            &["no-holdings"]
        } else {
            &[]
        };
        assert_eq!(notes(&answer), expected, "{uri}");
        // Nothing in these books recurs.
        if uri.starts_with("/api/subscriptions") {
            continue;
        }
        answer.as_object_mut().expect("an object").remove("filter");
        assert_ne!(answer, whole, "{uri} ignored the filter");
    }
}

/// The books hold something at the end of 2024, or there is nothing to say.
#[tokio::test]
async fn investments_left_out_are_mentioned_where_there_are_some() {
    let router = app(&parse_journal(BUDGETED, "budgeted.journal").expect("parses"));
    let uri = "/api/insights?start=2026-01-01&end=2026-01-31";
    let answer = ok(&router, &asking(uri, "food")).await;
    assert!(notes(&answer).is_empty());
    assert_eq!(answer["hasHoldings"], false);
}

#[tokio::test]
async fn a_filter_narrows_the_subscriptions() {
    let text: String = (1..=12)
        .flat_map(|month| {
            [
                ("Hearthside Hosting", "expenses:biz"),
                ("Gym", "expenses:home"),
            ]
            .map(|(payee, account)| {
                format!("2026-{month:02}-05 {payee}\n    {account}  $20.00\n    assets:bank\n\n")
            })
        })
        .collect();
    let router = app(&parse_journal(&text, "monthly.journal").expect("parses"));
    let uri = "/api/subscriptions?asOf=2026-12-31";
    assert_eq!(
        ok(&router, uri).await["monthly"].as_array().map(Vec::len),
        Some(2)
    );
    let answer = ok(&router, &asking(uri, ":biz")).await;
    let monthly = answer["monthly"].as_array().expect("rows");
    assert_eq!(monthly.len(), 1);
    assert_eq!(monthly[0]["payee"], "Hearthside Hosting");
}

/// Figures for the whole books are never passed off as filtered ones.
#[tokio::test]
async fn a_report_that_can_t_apply_a_filter_says_so() {
    let router = app(&two_lives());
    for uri in UNFILTERED {
        let whole = ok(&router, uri).await;
        let mut answer = ok(&router, &asking(uri, ":biz")).await;
        assert_eq!(answer["filter"]["applied"], false, "{uri}");
        assert_eq!(answer["filter"].get("transactions"), None, "{uri}");
        assert_eq!(notes(&answer), ["not-filtered"], "{uri}");
        answer.as_object_mut().expect("an object").remove("filter");
        assert_eq!(answer, whole, "{uri}");
    }
}

#[tokio::test]
async fn a_filter_that_can_t_be_used_is_refused_by_kind() {
    let router = app(&two_lives());
    for uri in FILTERED.iter().chain(&UNFILTERED) {
        for (text, says) in [("desc:(", "regular expression"), ("date:2024", "date:")] {
            let got = get(&router, &asking(uri, text)).await;
            assert_eq!(got.status, StatusCode::BAD_REQUEST, "{uri} {text}");
            assert_eq!(got.kind.as_deref(), Some("filter"), "{uri} {text}");
            let body = String::from_utf8_lossy(&got.body).to_string();
            assert!(body.contains(says), "{uri} {text}: {body}");
        }
    }
    // Another mistake on the same route is not the filter's.
    let got = get(&router, "/api/reports/networth?q=biz&end=soon").await;
    assert_eq!(got.status, StatusCode::BAD_REQUEST);
    assert_eq!(got.kind, None);
}

#[tokio::test]
async fn a_filtered_sheet_and_cash_flow_have_lines_for_the_rest() {
    let router = app(&two_lives());
    let sheet = ok(
        &router,
        &asking("/api/reports/balancesheet/grouped?asOf=2024-12-30", ":biz"),
    )
    .await;
    assert_eq!(
        cents(&line(&sheet, "Starting balances")["total"], "$"),
        100_000
    );
    assert_eq!(
        cents(&line(&sheet, "From the rest of your books")["total"], "$"),
        41_790
    );
    assert_eq!(sheet["balanced"], true);

    let columns = ok(
        &router,
        &asking(
            "/api/reports/balancesheet/columns?from=2024-01-01&to=2024-12-30&interval=quarterly",
            ":biz",
        ),
    )
    .await;
    let rest = &line(&columns, "From the rest of your books")["total"];
    // In by the end of March: $300.00 less the $450.00 draw.
    assert_eq!(cents(&rest[0], "$"), -15_000);
    assert_eq!(cents(&rest[3], "$"), 41_790);

    let flow = ok(
        &router,
        &asking(
            "/api/reports/cashflow?from=2024-01-01&to=2024-12-30",
            ":biz",
        ),
    )
    .await;
    assert_eq!(cents(&flow["fromStarting"]["total"], "$"), 100_000);
    assert_eq!(cents(&flow["fromRest"]["total"], "$"), 41_790);
    let whole = ok(
        &router,
        "/api/reports/cashflow?from=2024-01-01&to=2024-12-30",
    )
    .await;
    assert_eq!(whole.get("fromStarting"), None);
    assert_eq!(whole.get("fromRest"), None);
}

/// `empty=1` lists accounts with nothing in them: those the filter accepts.
#[tokio::test]
async fn empty_accounts_are_the_filter_s_too() {
    let router = app(&two_lives());
    let listed = |answer: &Value| -> Vec<String> {
        answer["sections"]
            .as_array()
            .expect("sections")
            .iter()
            .flat_map(|section| section["rows"].as_array().expect("rows"))
            .map(|row| row["account"].as_str().expect("a name").to_string())
            .collect()
    };
    // Before anything was posted: declared accounts alone.
    let uri = "/api/reports/accounts?from=2023-01-01&to=2023-12-31&depth=9&empty=1";
    let whole = listed(&ok(&router, uri).await);
    assert!(whole.contains(&"liabilities:mortgage".to_string()));
    for (text, expected) in [
        (
            "assets:biz",
            vec![
                "assets",
                "assets:biz",
                "assets:biz:checking",
                "assets:biz:euro",
                "assets:biz:receivable",
            ],
        ),
        // By a tag the account declares.
        (
            "tag:class type:L",
            vec!["liabilities", "liabilities:mortgage"],
        ),
    ] {
        assert_eq!(
            listed(&ok(&router, &asking(uri, text)).await),
            expected,
            "{text}"
        );
    }
}

/// Dollars, and points that nothing gives a price.
const POINTS: &str = "\
P 2026-01-01 EUR $1.10

account assets:bank    ; type: C
account assets:points  ; type: C

2026-01-05 Salary
    assets:bank          $100.00
    income:salary

2026-01-06 Points for a flight
    assets:points      500 POINTS
    income:points
";

/// The whole books can be shown in euros; what this filter picks can't.
#[tokio::test]
async fn money_that_can_t_be_converted_is_shown_as_recorded() {
    let router = app(&parse_journal(POINTS, "points.journal").expect("parses"));
    for uri in [
        "/api/reports/balancesheet/grouped?asOf=2026-01-31",
        "/api/reports/balancesheet/columns?from=2026-01-01&to=2026-01-31",
        "/api/reports/incomestatement/grouped?from=2026-01-01&to=2026-01-31",
        "/api/reports/incomestatement/flows?from=2026-01-01&to=2026-01-31",
        "/api/reports/cashflow?from=2026-01-01&to=2026-01-31",
        "/api/reports/accounts?from=2026-01-01&to=2026-01-31",
        "/api/reports/networth?end=2026-01-31",
    ] {
        let in_euros = format!("{uri}&valueIn=EUR");
        ok(&router, &in_euros).await;
        let mut answer = ok(&router, &asking(&in_euros, "points")).await;
        assert_eq!(notes(&answer), ["as-recorded"], "{uri}");
        assert_eq!(
            answer["filter"]["notes"][0]["message"],
            "Nothing in this filter can be shown in EUR, so amounts are shown in the money \
             they were recorded in.",
        );
        let mut recorded = ok(&router, &asking(uri, "points")).await;
        for answer in [&mut answer, &mut recorded] {
            answer.as_object_mut().expect("an object").remove("filter");
        }
        assert_eq!(answer, recorded, "{uri}");
        // Without a filter it is still refused.
        let got = get(&router, &format!("{uri}&valueIn=GBP")).await;
        assert_eq!(got.status, StatusCode::BAD_REQUEST, "{uri}");
        assert_eq!(got.kind.as_deref(), Some("unconvertible"), "{uri}");
    }
}

const BUDGETED: &str = "\
~ monthly
    expenses:food       $300.00
    expenses:car        $100.00
    assets:bank

2026-01-05 Corner Shop
    expenses:food        $50.00
    assets:bank

2026-01-06 Harbour Garage
    expenses:car         $70.00
    assets:bank
";

/// A goal is for an account: it follows a filter of accounts, and the column is
/// left out, with a note, beside single transactions.
#[tokio::test]
async fn goals_follow_a_filter_of_accounts_only() {
    let router = app(&parse_journal(BUDGETED, "budgeted.journal").expect("parses"));
    let uri = "/api/reports/incomestatement/grouped?from=2026-01-01&to=2026-01-31&budget=1";
    let goal = |answer: &Value| {
        let expenses = &answer["sections"][0];
        assert_eq!(expenses["title"], "Expenses", "{answer:#}");
        cents(&expenses["budget"], "$")
    };
    assert_eq!(goal(&ok(&router, uri).await), 40_000);
    let food = ok(&router, &asking(uri, "food")).await;
    assert_eq!(goal(&food), 30_000);
    assert!(notes(&food).is_empty());

    let shop = ok(&router, &asking(uri, "payee:corner")).await;
    assert_eq!(notes(&shop), ["no-goals"]);
    let expenses = &shop["sections"][0];
    assert_eq!(expenses.get("budget"), None, "{expenses:#}");
    assert_eq!(cents(&expenses["total"]["current"], "$"), 5_000);
}

#[tokio::test]
async fn a_preview_counts_what_a_filter_picks() {
    let router = app(&two_lives());
    let total = two_lives().transactions.len();
    let postings: usize = two_lives()
        .transactions
        .iter()
        .map(|txn| txn.postings.len())
        .sum();
    let uri = "/api/filter/preview";
    for (text, expected) in [
        (
            "",
            json!({"transactions": total, "postings": postings, "accountsOnly": true, "error": null}),
        ),
        (
            ":biz",
            json!({"transactions": 15, "postings": 28, "accountsOnly": true, "error": null}),
        ),
        (
            "tag:class type:X",
            json!({"transactions": 4, "postings": 4, "accountsOnly": true, "error": null}),
        ),
        (
            "payee:corner",
            json!({"transactions": 2, "postings": 6, "accountsOnly": false, "error": null}),
        ),
        (
            "zebra",
            json!({"transactions": 0, "postings": 0, "accountsOnly": true, "error": null}),
        ),
    ] {
        let mut expected = expected;
        expected["totalTransactions"] = json!(total);
        assert_eq!(ok(&router, &asking(uri, text)).await, expected, "{text}");
    }
    // Not a failure here: the sentence is what the line under the field shows.
    let refused = ok(&router, &asking(uri, "date:2024")).await;
    assert_eq!(refused["transactions"], Value::Null);
    assert_eq!(refused["totalTransactions"], json!(total));
    let report = get(&router, &asking(FILTERED[0], "date:2024")).await;
    assert_eq!(
        refused["error"],
        String::from_utf8_lossy(&report.body).as_ref()
    );
    // A relative period is read against the client's day.
    for (today, found) in [("2024-03-15", 2), ("2024-04-15", 2), ("2023-01-15", 0)] {
        let uri = asking(&format!("{uri}?today={today}"), "find:thismonth");
        assert_eq!(ok(&router, &uri).await["transactions"], found, "{today}");
    }
}

#[tokio::test]
async fn a_preview_needs_the_token() {
    const PORT: u16 = 5098;
    let token = AccessToken::parse("integration-test-token").expect("well-formed token");
    let state = AppState::from_journal(&two_lives());
    for (auth, expected) in [
        (None, StatusCode::UNAUTHORIZED),
        (Some("Bearer integration-test-token"), StatusCode::OK),
    ] {
        let mut request = Request::builder()
            .uri("/api/filter/preview?q=biz")
            .header(HeaderName::from_static("host"), "127.0.0.1:5098");
        if let Some(auth) = auth {
            request = request.header(header::AUTHORIZATION, auth);
        }
        let response = router_with_security(state.clone(), Security::local(token.clone(), PORT))
            .oneshot(request.body(Body::empty()).expect("request builds"))
            .await
            .expect("router responds");
        assert_eq!(response.status(), expected);
    }
}
