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

/// Every route made of whole accounts: a filter of anything else leaves nothing.
const WHOLE_ACCOUNTS: [&str; 7] = [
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
        places => {
            let parts = 10_i128.pow(u32::try_from(places - 2).expect("a few places"));
            assert_eq!(mantissa % parts, 0, "not whole cents: {amount}");
            mantissa / parts
        }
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
    for uri in FILTERED.iter().chain(&WHOLE_ACCOUNTS) {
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

/// Two brokers, one of them the business's, and goals for both sides.
const INVESTED: &str = "\
commodity FUND 1.0000  ; lots:
commodity BOND 1.00    ; lots:

P 2024-12-01 FUND $210.00
P 2024-12-01 BOND $50.00

account assets:broker          ; type: A
account assets:biz:broker      ; type: A
account expenses:food          ; type: X
account expenses:biz:hosting   ; type: X, side: work

~ monthly
    expenses:food          $300.00
    expenses:biz:hosting    $60.00
    assets:bank

2024-01-02 * Opening
    assets:bank          $10,000.00
    assets:house         $90,000.00
    assets:biz:van        $8,000.00
    equity:opening

2024-02-01 Buy the fund
    assets:broker        4 FUND @ $200.00
    assets:bank

2024-02-02 Buy the fund for the business
    assets:biz:broker    1 FUND @ $190.00
    assets:bank

2024-03-01 Buy bonds
    assets:biz:broker    10 BOND @ $40.00
    assets:bank

2024-04-01 Sell a bond
    assets:biz:broker    -1 BOND {$40.00} @ $45.00
    assets:bank

2024-12-05 Corner Shop
    expenses:food            $50.00
    expenses:biz:hosting      $8.00  ; trip: coast
    assets:bank

2024-12-06 Hearthside Hosting
    expenses:biz:hosting     $44.00
    assets:bank
";

fn invested() -> Router {
    app(&parse_journal(INVESTED, "invested.journal").expect("parses"))
}

/// A filter of accounts leaves Holdings what its account picker would.
#[tokio::test]
async fn holdings_under_a_filter_are_those_of_its_accounts() {
    let router = invested();
    let mut differ = 0;
    for uri in WHOLE_ACCOUNTS
        .iter()
        .filter(|uri| uri.starts_with("/api/holdings"))
    {
        let whole = ok(&router, uri).await;
        let picked = ok(&router, &format!("{uri}&accounts=assets:biz&mode=include")).await;
        let mut answer = ok(&router, &asking(uri, ":biz")).await;
        assert_eq!(answer["filter"]["applied"], true, "{uri}");
        assert!(notes(&answer).is_empty(), "{uri}");
        let body = answer.as_object_mut().expect("an object");
        body.remove("filter");
        // The picker offers what the filter leaves, not all there is.
        if let Some(offered) = body.get("accounts") {
            for account in offered.as_array().expect("accounts") {
                let account = account.as_str().expect("a name");
                assert!(account.starts_with("assets:biz"), "{uri} {account}");
            }
            let mut picked = picked.clone();
            picked["accounts"] = offered.clone();
            assert_eq!(answer, picked, "{uri}");
        } else {
            assert_eq!(answer, picked, "{uri}");
        }
        differ += usize::from(answer != whole);
    }
    assert_eq!(differ, 5);

    // The filter and the picker narrow together.
    let uri = "/api/holdings?asOf=2024-12-30&accounts=assets:broker&mode=include";
    let both = ok(&router, &asking(uri, ":biz")).await;
    assert_eq!(both["holdings"], json!([]));
    // An account is what its name says: nothing under it comes along.
    let uri = "/api/holdings?asOf=2024-12-30";
    let exact = ok(&router, &asking(uri, "^assets:biz$")).await;
    assert_eq!(exact["filter"]["applied"], true);
    assert_eq!(exact["holdings"], json!([]));
}

/// A filter that names a stock leaves Holdings what choosing it on the page
/// would, on every route, and is what each says it applied.
#[tokio::test]
async fn holdings_under_a_filter_are_those_of_its_stocks() {
    let router = invested();
    let bare = |mut answer: Value| {
        let body = answer.as_object_mut().expect("an object");
        body.remove("filter");
        body.remove("accounts");
        answer
    };
    for (uri, chosen) in [
        ("/api/holdings?asOf=2024-12-30", "symbols=BOND"),
        (
            "/api/holdings?asOf=2024-12-30&gainSince=2024-03-15",
            "symbols=BOND",
        ),
        ("/api/holdings/series?asOf=2024-12-30", "symbols=BOND"),
        (
            "/api/holdings/other?asOf=2024-12-30",
            "accounts=assets:nothing",
        ),
    ] {
        let whole = ok(&router, uri).await;
        let picked = ok(&router, &format!("{uri}&{chosen}")).await;
        let answer = ok(&router, &asking(uri, "cur:bond")).await;
        assert_eq!(answer["filter"]["applied"], true, "{uri}");
        assert!(notes(&answer).is_empty(), "{uri}");
        assert_eq!(bare(answer.clone()), bare(picked), "{uri}");
        assert_ne!(bare(answer), bare(whole), "{uri}");
    }

    // The bond sold at a gain, whose cash went elsewhere, and the one row.
    let uri = "/api/holdings?asOf=2024-12-30";
    let whole = ok(&router, uri).await;
    let answer = ok(&router, &asking(uri, "cur:BOND")).await;
    let row = |answer: &Value| {
        answer["holdings"]
            .as_array()
            .expect("rows")
            .iter()
            .find(|row| row["symbol"] == "BOND")
            .expect("held")
            .clone()
    };
    assert_eq!(row(&answer), row(&whole));
    assert_eq!(answer["holdings"].as_array().map(Vec::len), Some(1));
    // The accounts to choose from are those that hold it.
    assert_eq!(answer["accounts"], json!(["assets:biz:broker"]));

    let uri = "/api/holdings/lots?asOf=2024-12-30";
    let whole = ok(&router, uri).await;
    let answer = ok(&router, &asking(uri, "cur:BOND")).await;
    for list in ["lots", "realised"] {
        let of_it: Vec<Value> = whole[list]
            .as_array()
            .expect("a list")
            .iter()
            .filter(|lot| lot["commodity"] == "BOND")
            .cloned()
            .collect();
        assert!(!of_it.is_empty(), "{list}");
        assert_eq!(answer[list], json!(of_it), "{list}");
    }

    // In one account of the two that hold it.
    let uri = "/api/holdings?asOf=2024-12-30";
    let answer = ok(&router, &asking(uri, "cur:FUND not::biz")).await;
    assert_eq!(answer["filter"]["applied"], true);
    assert_eq!(answer["holdings"][0]["accounts"], json!(["assets:broker"]));
    assert_eq!(answer["holdings"].as_array().map(Vec::len), Some(1));
}

/// A row that stands for the accounts below it is offered to choose while the
/// filter leaves something of one of them.
#[tokio::test]
async fn a_row_of_several_accounts_is_offered_under_a_filter() {
    let house = "2024-01-01 Bought\n    assets:house:cost  $300000.00\n    equity:opening\n\n\
                 2024-06-30 Valued\n    assets:house:unrealized  $20000.00\n    equity:marks\n\n\
                 2024-02-01 Bought\n    assets:boat  $9000.00\n    equity:opening\n";
    let router = app(&parse_journal(house, "house.journal").expect("parses"));
    let uri = "/api/holdings/other?asOf=2024-12-30";
    let whole = ok(&router, uri).await;
    assert_eq!(whole["accounts"], json!(["assets:boat", "assets:house"]));
    for text in ["house", "unrealized"] {
        let answer = ok(&router, &asking(uri, text)).await;
        assert_eq!(answer["holdings"][0]["account"], "assets:house", "{text}");
        assert_eq!(answer["accounts"], json!(["assets:house"]), "{text}");
    }
}

/// A bare word on Holdings is a stock's symbol or name as well, on every route
/// the page asks, and an account's name alone everywhere else.
#[tokio::test]
async fn a_bare_word_finds_a_stock_on_holdings_only() {
    let named = INVESTED.replace(
        "commodity FUND 1.0000  ; lots:",
        "commodity FUND 1.0000  ; name: Northern Lights, lots:",
    );
    let router = app(&parse_journal(&named, "invested.journal").expect("parses"));
    let without_filter = |mut answer: Value| {
        let filter = answer.as_object_mut().expect("an object").remove("filter");
        (answer, filter.expect("a filter"))
    };
    for uri in WHOLE_ACCOUNTS {
        let on_holdings = uri.starts_with("/api/holdings");
        for text in ["northern", "fund", "NORTHERN LIGHTS"] {
            let (answer, filter) =
                without_filter(ok(&router, &asking(uri, &format!("'{text}'"))).await);
            let (stock, by_symbol) = without_filter(ok(&router, &asking(uri, "cur:FUND")).await);
            assert_eq!(filter["applied"], true, "{uri} {text}");
            if on_holdings {
                assert_eq!(answer, stock, "{uri} {text}");
                assert_eq!(
                    filter["transactions"], by_symbol["transactions"],
                    "{uri} {text}"
                );
            } else {
                assert_eq!(filter["transactions"], 0, "{uri} {text}");
            }
        }
    }
    for uri in FILTERED {
        let filter = ok(&router, &asking(uri, "northern")).await["filter"].clone();
        assert_eq!(filter["transactions"], 0, "{uri}");
    }

    let preview = asking("/api/filter/preview?in=holdings", "northern");
    let answer = ok(&router, &preview).await;
    assert_eq!(answer["transactions"], 2);
    assert_eq!(
        answer["found"],
        json!({"stocks": ["Northern Lights · FUND"], "accounts": false, "spelledOut": "cur:FUND"})
    );
    for uri in ["/api/filter/preview", "/api/filter/preview?in=reports"] {
        let answer = ok(&router, &asking(uri, "northern")).await;
        assert_eq!(answer["transactions"], 0, "{uri}");
        assert_eq!(answer.get("found"), None, "{uri}");
    }
    let answer = ok(
        &router,
        &asking("/api/filter/preview?in=holdings", "broker"),
    )
    .await;
    assert_eq!(answer.get("found"), None, "found by account alone");
    let refused = get(&router, &asking(WHOLE_ACCOUNTS[2], "northern date:2024")).await;
    assert_eq!(refused.kind.as_deref(), Some("filter"));
}

/// A goal is for an account, whatever it spends.
#[tokio::test]
async fn a_budget_has_no_figures_for_a_commodity() {
    let router = invested();
    let answer = ok(&router, &asking(WHOLE_ACCOUNTS[0], "cur:FUND")).await;
    assert_eq!(answer["filter"]["applied"], false);
    assert_eq!(notes(&answer), ["single-transactions"]);
}

/// Part of a holding is no holding: rather than a wrong figure, none.
#[tokio::test]
async fn whole_accounts_have_no_figures_for_single_transactions() {
    let router = invested();
    for uri in WHOLE_ACCOUNTS {
        for text in [
            "payee:corner",
            "food payee:corner",
            "cur:FUND desc:buy",
            "tag:trip",
        ] {
            let answer = ok(&router, &asking(uri, text)).await;
            assert_eq!(answer["filter"]["applied"], false, "{uri} {text}");
            assert_eq!(notes(&answer), ["single-transactions"], "{uri} {text}");
            for figures in [
                "holdings",
                "lots",
                "realised",
                "rows",
                "accounts",
                "bars",
                "groups",
                "unbudgeted",
            ] {
                if let Some(rows) = answer.get(figures) {
                    assert_eq!(rows, &json!([]), "{uri} {text} {figures}");
                }
            }
        }
    }
    let answer = ok(&router, &asking(WHOLE_ACCOUNTS[0], "payee:corner")).await;
    assert_eq!(answer["filter"]["transactions"], 1);
}

/// A goal is shown with the account it is for, and only there.
#[tokio::test]
async fn a_filtered_budget_has_the_goals_of_its_accounts() {
    let router = invested();
    let uri = "/api/budget?end=2024-12-31&count=1&interval=monthly&depth=9";
    let of = |answer: &Value, account: &str| {
        answer["rows"]
            .as_array()
            .expect("rows")
            .iter()
            .find(|row| row["account"] == account)
            .map(|row| {
                let cell = &row["cells"][0];
                (cents(&cell["actual"], "$"), cents(&cell["goal"], "$"))
            })
    };
    let whole = ok(&router, uri).await;
    assert_eq!(of(&whole, "expenses:food"), Some((5_000, 30_000)));
    assert_eq!(of(&whole, "expenses:biz:hosting"), Some((5_200, 6_000)));

    // `side` is a tag of the account, as `hledger bal --budget tag:side` reads.
    for text in [":biz", "tag:side"] {
        let answer = ok(&router, &asking(uri, text)).await;
        assert_eq!(answer["filter"]["applied"], true, "{text}");
        assert_eq!(
            answer["filter"]["goals"],
            json!(["expenses:biz:hosting"]),
            "{text}"
        );
        assert_eq!(of(&answer, "expenses:food"), None, "{text}");
        assert_eq!(
            of(&answer, "expenses:biz:hosting"),
            Some((5_200, 6_000)),
            "{text}"
        );
    }
}

#[tokio::test]
async fn a_filter_that_can_t_be_used_is_refused_by_kind() {
    let router = app(&two_lives());
    for uri in FILTERED.iter().chain(&WHOLE_ACCOUNTS) {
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
        let message = &answer["filter"]["notes"][0]["message"];
        if uri.contains("networth") {
            // Always at market value, so what has no price isn't shown at all.
            assert_eq!(answer["rows"], json!([]));
            assert_eq!(message, "Nothing in this filter can be shown in EUR.");
        } else {
            assert_eq!(
                message,
                "Nothing in this filter can be shown in EUR, so amounts are shown in the money \
                 they were recorded in.",
            );
        }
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

/// The journal's figures follow the same rule within a report's filter, and
/// say so beside them.
#[tokio::test]
async fn journal_money_that_can_t_be_converted_is_shown_as_recorded() {
    let router = app(&parse_journal(POINTS, "points.journal").expect("parses"));
    for uri in [
        "/api/journal/summary?today=2026-01-31",
        "/api/journal/chart?today=2026-01-31&commodity=POINTS&mode=pie",
    ] {
        let mut answer = ok(&router, &within(&format!("{uri}&valueIn=EUR"), "points")).await;
        let said = answer
            .as_object_mut()
            .expect("an object")
            .remove("asRecorded");
        assert!(
            said.is_some_and(|said| said.as_str().expect("text").contains("shown in EUR")),
            "{uri}"
        );
        assert_eq!(answer, ok(&router, &within(uri, "points")).await, "{uri}");
        // The journal's own search is refused, as before.
        let got = get(&router, &asking(&format!("{uri}&valueIn=GBP"), "points")).await;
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

/// Choosing a suggestion puts its text in the field, and that text picks as
/// many transactions as the suggestion said.
#[tokio::test]
async fn a_suggestion_picks_what_it_says() {
    let router = app(&two_lives());
    let suggest = |before: &str, after: &str, place: &str| {
        let encoded = |text: &str| asking("", text).replace("?q=", "");
        format!(
            "/api/filter/suggest?before={}&after={}&in={place}",
            encoded(before),
            encoded(after)
        )
    };
    let answer = ok(&router, &suggest("pine", "", "reports")).await;
    assert_eq!(
        answer["suggestions"],
        json!([
            {"kind": "payee", "label": "Pine Street Studio", "count": 3,
             "before": "payee:'pine street studio' ", "after": ""},
            {"kind": "text", "label": "pine", "count": null, "before": "find:pine ", "after": ""},
        ])
    );
    let mut checked = 0;
    for typed in ["biz", "corner", "rental", "trip", "cur:e", "payee:h"] {
        let answer = ok(&router, &suggest(typed, "", "reports")).await;
        for suggestion in answer["suggestions"].as_array().expect("suggestions") {
            let (Some(count), false) = (
                suggestion["count"].as_u64(),
                suggestion["kind"] == "accounts",
            ) else {
                continue;
            };
            let text = suggestion["before"].as_str().expect("text");
            let preview = ok(&router, &asking("/api/filter/preview", text)).await;
            assert_eq!(preview["transactions"], count, "{typed}: {text}");
            checked += 1;
        }
    }
    assert!(checked > 8, "{checked}");
    // The journal's plain words stay text beside it.
    let answer = ok(&router, &suggest("logo pine", " x", "journal")).await;
    assert_eq!(
        answer["suggestions"][0]["before"],
        "find:logo payee:'pine street studio' "
    );
    assert_eq!(answer["suggestions"][0]["after"], "find:x");
    let got = get(&router, &suggest("pine", "", "budget")).await;
    assert_eq!(got.status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn a_filter_that_finds_nothing_has_others_to_offer() {
    let router = app(&two_lives());
    let uri = asking("/api/filter/instead", "tenant").replace("q=", "text=");
    let answer = ok(&router, &uri).await;
    assert_eq!(
        answer["offers"][0],
        json!({
            "reason": "No account is named “tenant”.",
            "label": "Show the payee Tenant instead",
            "text": "payee:tenant",
            "transactions": 1,
        })
    );
    let examples = ok(&router, "/api/filter/examples").await;
    let examples = examples["examples"].as_array().expect("examples");
    assert!(examples.len() > 4);
    for example in examples {
        let text = example["text"].as_str().expect("text");
        let preview = ok(&router, &asking("/api/filter/preview", text)).await;
        assert!(preview["transactions"].as_u64() > Some(0), "{text}");
    }
}

/// `uri` within `text`, as a report's figure opens the journal.
fn within(uri: &str, text: &str) -> String {
    asking(uri, text).replace("q=", "within=")
}

/// Debits less credits in cents of `symbol`, of a journal summary.
fn net(summary: &Value, symbol: &str) -> i128 {
    let Some(totals) = summary["debitCredit"].as_array() else {
        return 0;
    };
    totals
        .iter()
        .find(|total| total["commodity"] == symbol)
        .map_or(0, |total| {
            let side = |key: &str| {
                let figure = &total[key];
                cents(
                    &json!({ symbol: {"mantissa": figure["m"], "places": figure["p"]} }),
                    symbol,
                )
            };
            side("debit") - side("credit")
        })
}

/// Click a figure on a filtered report, and the journal that opens comes to it:
/// a transaction with one matching posting adds that one, not all it has.
#[tokio::test]
async fn a_figure_is_the_total_of_the_journal_it_opens() {
    let router = app(&two_lives());
    let mut compared = 0;
    for text in [
        ":biz",
        "not::biz",
        "tag:class=rental",
        "not:tag:class",
        "payee:pine",
        "cur:EUR",
        "not:cur:EUR",
    ] {
        // Nothing in this range is dated apart from its transaction.
        let range = "from=2024-07-03&to=2025-06-30";
        let report = ok(
            &router,
            &asking(&format!("/api/reports/accounts?{range}&depth=9"), text),
        )
        .await;
        for row in report["sections"]
            .as_array()
            .expect("sections")
            .iter()
            // Money exchanged is in the journal's total at its cost.
            .filter(|section| section["section"] != "assets")
            .flat_map(|section| section["rows"].as_array().expect("rows"))
        {
            let account = row["account"].as_str().expect("an account");
            let uri = format!("/api/journal/summary?{range}&accounts={account}");
            let journal = ok(&router, &within(&uri, text)).await;
            for symbol in ["$", "EUR"] {
                // Income and debts read as positive on the report.
                assert_eq!(
                    net(&journal, symbol).abs(),
                    cents(&row["summary"], symbol).abs(),
                    "{text} {account} {symbol}"
                );
                compared += 1;
            }
        }
    }
    assert!(compared > 40, "too few figures compared: {compared}");
}

/// Each way of asking about the journal takes the report's filter.
#[tokio::test]
async fn every_journal_route_is_within_the_filter() {
    let router = app(&two_lives());
    let rows = ok(
        &router,
        &within("/api/journal/rows?limit=500&order=asc", ":biz"),
    )
    .await;
    // As `hledger reg :biz` lists.
    assert_eq!(rows["total"], 15);
    let layout = ok(&router, &within("/api/journal/layout", ":biz")).await;
    assert_eq!(layout["total"], 15, "{layout:#}");
    let summary = ok(&router, &within("/api/journal/summary", ":biz")).await;
    assert_eq!(summary["total"], 15);

    let chart = "/api/journal/chart?commodity=EUR&depth=5&mode=pie";
    let whole = ok(&router, chart).await;
    let part = ok(&router, &within(chart, "assets:biz:euro")).await;
    assert!(whole["groups"].as_array().expect("groups").len() > 1);
    assert_eq!(part["groups"], json!(["assets:biz:euro"]));

    // The tenant's rent is no part of the business, so it has no row.
    let tenant = "/api/journal/position?index=12";
    assert!(ok(&router, tenant).await["position"].is_number());
    let hidden = ok(&router, &within(tenant, ":biz")).await;
    assert_eq!(hidden["position"], Value::Null);
    assert_eq!(hidden["total"], 15);

    let export = get(&router, &within("/api/journal/export/hledger", ":biz")).await;
    let export = String::from_utf8(export.body).expect("text");
    assert!(export.contains("Filter: :biz"), "{export}");
    assert!(!export.contains("Tenant"), "{export}");
    assert!(export.contains("Corner Shop"), "{export}");
}

/// The Balance column under a filter runs over the postings it picks.
#[tokio::test]
async fn a_pinned_balance_runs_over_what_the_filter_picks() {
    let router = app(&two_lives());
    let uri = "/api/journal/rows?limit=500&order=asc&accounts=expenses&balance=expenses&balanceCommodity=$";
    // $20.00 of food and the $12.00 and $150.00 of repairs, taken back out at
    // the close, as `hledger reg expenses` with the tag has it.
    let answer = ok(&router, &within(uri, "tag:class=rental")).await;
    let balances: Vec<String> = answer["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .map(|row| {
            let balance = &row["running"]["balance"]["qty"];
            format!("{}e-{}", balance["m"].as_str().expect("m"), balance["p"])
        })
        .collect();
    assert_eq!(balances, ["1200e-2", "3200e-2", "18200e-2", "2000e-2"]);
}

#[tokio::test]
async fn a_journal_route_refuses_a_filter_it_can_t_use() {
    let router = app(&two_lives());
    for uri in [
        "/api/journal/rows?limit=5",
        "/api/journal/layout",
        "/api/journal/summary",
        "/api/journal/chart?commodity=$&depth=2&mode=pie",
        "/api/journal/position?index=1",
        "/api/journal/export/hledger",
    ] {
        let plain = get(&router, uri).await;
        assert_eq!(plain.status, StatusCode::OK, "{uri}");
        let blank = get(&router, &within(uri, " ")).await;
        assert_eq!(blank.body, plain.body, "{uri}");
        let got = get(&router, &within(uri, "desc:(")).await;
        assert_eq!(got.status, StatusCode::BAD_REQUEST, "{uri}");
        assert_eq!(got.kind.as_deref(), Some("filter"), "{uri}");
    }
}

/// Takings in two commodities on one posting.
const TAKINGS: &str = "\
commodity $1,000.00
commodity EUR 1,000.00
P 2026-01-01 EUR $1.10

2026-01-10 Mixed takings
    income:sales      $-100.00
    income:sales    EUR -30.00
    assets:owed

2026-01-11 Takings
    income:sales    EUR -10.00
    assets:owed
";

/// Show in one commodity converts what the filter picks and no more: of takings
/// in two, the euros alone.
#[tokio::test]
async fn converted_journal_figures_are_of_what_the_filter_picks() {
    let router = app(&parse_journal(TAKINGS, "takings.journal").expect("parses"));
    // The debts are what holds both commodities on one posting.
    let chart = "/api/journal/chart?accounts=assets&valueIn=$&commodity=$&depth=9&mode=pie";
    let summary = "/api/journal/summary?accounts=income&valueIn=$";
    for (text, owed, sales) in [("cur:EUR", 44.0, 4_400), ("owed sales", 144.0, 14_400)] {
        let pie = ok(&router, &within(chart, text)).await["pie"].clone();
        assert_eq!(pie[0]["account"], "assets:owed", "{text}");
        assert_eq!(pie[0]["value"], owed, "{text}");
        let figures = ok(&router, &within(summary, text)).await;
        let income = &figures["perCommodity"][0]["income"];
        let income = json!({"$": {"mantissa": income["m"], "places": income["p"]}});
        assert_eq!(cents(&income, "$"), sales, "{text}: {figures:#}");
    }
}
