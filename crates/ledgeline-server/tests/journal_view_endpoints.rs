//! The journal-view routes: shapes, validation and transport.
//! The ARITHMETIC behind them is pinned in `ledgeline-core`'s golden suites
//! (`cash_balances_golden.rs`, …); these tests pin what the HTTP layer adds —
//! parameter parsing, the snapshot `ETag`, and that each route answers what its
//! core function computes.

mod common;

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use common::{fixture_journal, fixtures_dir};
use http_body_util::BodyExt;
use ledgeline::{AppState, router_with_state};
use ledgeline_core::parse_journal;
use serde_json::Value;
use tower::ServiceExt;

async fn get_with(
    state: &AppState,
    uri: &str,
    headers: &[(header::HeaderName, &str)],
) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
    let mut builder = Request::builder().method("GET").uri(uri);
    for (name, value) in headers {
        builder = builder.header(name, *value);
    }
    let response = router_with_state(state.clone())
        .oneshot(builder.body(Body::empty()).expect("request builds"))
        .await
        .expect("router responds");
    let status = response.status();
    let headers = response.headers().clone();
    let body = response
        .into_body()
        .collect()
        .await
        .expect("body collects")
        .to_bytes()
        .to_vec();
    (status, headers, body)
}

async fn json(state: &AppState, uri: &str) -> Value {
    let (status, _, body) = get_with(state, uri, &[]).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "GET {uri}: {}",
        String::from_utf8_lossy(&body)
    );
    serde_json::from_slice(&body).unwrap_or_else(|e| panic!("GET {uri} is JSON: {e}"))
}

fn edge_state() -> AppState {
    let path = fixtures_dir().join("journal-view/edge-cases.journal");
    let text = std::fs::read_to_string(&path).expect("fixture readable");
    AppState::from_journal(&parse_journal(&text, &path.to_string_lossy()).expect("parses"))
}

/// Every journal-view route carries the snapshot `ETag` and answers a matching
/// `If-None-Match` with an empty `304`.
#[tokio::test]
async fn journal_view_routes_revalidate_against_the_snapshot_etag() {
    let state = AppState::from_journal(&fixture_journal());
    for uri in [
        "/api/balances/cash?asOf=2026-01-01",
        "/api/diagnostics?today=2026-01-01",
        "/api/diagnostics?today=2026-01-01&limit=0",
        "/api/journal/rows?limit=5&today=2026-01-01",
        "/api/journal/summary?accounts=expenses",
        "/api/journal/chart?commodity=%24&mode=line",
        "/api/journal/position?index=3",
        "/api/transactions/3?today=2026-01-01",
    ] {
        let (status, headers, _) = get_with(&state, uri, &[]).await;
        assert_eq!(status, StatusCode::OK, "GET {uri}");
        let etag = headers
            .get(header::ETAG)
            .and_then(|v| v.to_str().ok())
            .expect("an ETag")
            .to_string();
        let (again, _, body) = get_with(&state, uri, &[(header::IF_NONE_MATCH, &etag)]).await;
        assert_eq!(again, StatusCode::NOT_MODIFIED, "GET {uri} revalidated");
        assert!(body.is_empty(), "a 304 has no body");
    }
}

#[tokio::test]
async fn cash_balances_serve_every_commodity_summary() {
    let state = edge_state();
    let body = json(&state, "/api/balances/cash?asOf=2025-01-12").await;
    assert_eq!(body["asOf"], "2025-01-12");
    assert_eq!(body["commodities"], serde_json::json!(["$", "EUR"]));
    let summaries = body["summaries"].as_array().expect("summaries");
    assert_eq!(summaries.len(), 2);
    assert_eq!(summaries[0]["commodity"], "$");
    assert_eq!(
        summaries[0]["totalCash"],
        serde_json::json!({"m": "7344544", "p": 3})
    );
    assert_eq!(summaries[0]["style"]["side"], "L");
    assert_eq!(summaries[1]["style"]["decimalPoint"], ",");
    assert_eq!(
        body["guessedLongTerm"],
        serde_json::json!(["assets:bank:long-term-cd", "liabilities:mortgage"])
    );
}

#[tokio::test]
async fn cash_balances_refuse_a_malformed_date() {
    let state = edge_state();
    let (status, _, _) = get_with(&state, "/api/balances/cash?asOf=yesterday", &[]).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

/// The problem list is per client date: `today` moves the future-date rule,
/// every transaction finding names its transaction, and `limit` truncates the
/// entries without changing what the badge reads.
#[tokio::test]
async fn diagnostics_follow_the_clients_today() {
    let state = edge_state();
    let early = json(&state, "/api/diagnostics?today=2025-01-15").await;
    let late = json(&state, "/api/diagnostics?today=2031-01-01").await;
    let future = |body: &Value| {
        body["diagnostics"]
            .as_array()
            .expect("entries")
            .iter()
            .filter(|d| d["rule"] == "future-date")
            .count()
    };
    assert_eq!(future(&early), 5);
    assert_eq!(future(&late), 0);
    assert_eq!(early["maxSeverity"], "warning");

    let pending = early["diagnostics"]
        .as_array()
        .expect("entries")
        .iter()
        .find(|d| d["rule"] == "pending")
        .expect("a pending finding");
    assert_eq!(pending["tindex"], 3);
    assert_eq!(pending["txnIndex"], 2);
    assert_eq!(pending["date"], "2025-01-05");
    assert_eq!(pending["description"], "Grocery Mart | weekly shop");

    let badge = json(&state, "/api/diagnostics?today=2025-01-15&limit=0").await;
    assert_eq!(badge["count"], early["count"]);
    assert_eq!(badge["maxSeverity"], "warning");
    assert_eq!(badge["diagnostics"], serde_json::json!([]));
}

/// Two dates are two answers, so they must not share a validator.
#[tokio::test]
async fn diagnostics_etag_carries_the_date() {
    let state = edge_state();
    let tag = |headers: &axum::http::HeaderMap| {
        headers
            .get(header::ETAG)
            .and_then(|v| v.to_str().ok())
            .expect("an ETag")
            .to_string()
    };
    let (_, a, _) = get_with(&state, "/api/diagnostics?today=2025-01-15", &[]).await;
    let (_, b, _) = get_with(&state, "/api/diagnostics?today=2025-01-16", &[]).await;
    assert_ne!(tag(&a), tag(&b));
    let (status, _, _) = get_with(
        &state,
        "/api/diagnostics?today=2025-01-16",
        &[(header::IF_NONE_MATCH, &tag(&a))],
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "another day's tag must not revalidate"
    );
}

// ---------------------------------------------------------------------------
// The windowed journal
// ---------------------------------------------------------------------------

fn sample_state() -> AppState {
    AppState::from_journal(&fixture_journal())
}

fn tindexes(body: &Value) -> Vec<u64> {
    body["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .map(|row| row["index"].as_u64().expect("index"))
        .collect()
}

/// `rows` windows the filtered journal newest-first, `asc` is its exact
/// reverse, and `total` is the whole filtered count whatever the window.
#[tokio::test]
async fn rows_window_the_filtered_journal_in_display_order() {
    let state = sample_state();
    let all = json(&state, "/api/journal/rows?limit=1000").await;
    assert_eq!(all["total"], 280, "the e2e footer's all-time count");
    assert_eq!(all["offset"], 0);
    assert!(all["generation"].as_str().is_some_and(|g| !g.is_empty()));
    let order = tindexes(&all);
    assert_eq!(order.len(), 280);
    let dates: Vec<&str> = all["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .map(|row| row["date"].as_str().expect("date"))
        .collect();
    assert!(
        dates.windows(2).all(|pair| pair[0] >= pair[1]),
        "newest first"
    );

    let window = json(&state, "/api/journal/rows?offset=10&limit=5").await;
    assert_eq!(window["total"], 280);
    assert_eq!(window["offset"], 10);
    assert_eq!(tindexes(&window), order[10..15]);

    let oldest = json(&state, "/api/journal/rows?order=asc&limit=1000").await;
    let reversed: Vec<u64> = order.iter().rev().copied().collect();
    assert_eq!(tindexes(&oldest), reversed);
}

#[tokio::test]
async fn rows_apply_dates_accounts_and_a_case_insensitive_query() {
    let state = sample_state();
    let ranged = json(
        &state,
        "/api/journal/rows?from=2026-07-01&to=2026-07-31&limit=1000",
    )
    .await;
    assert!(ranged["rows"].as_array().expect("rows").iter().all(|row| {
        let date = row["date"].as_str().expect("date");
        ("2026-07-01"..="2026-07-31").contains(&date)
    }));
    let food = json(
        &state,
        "/api/journal/rows?accounts=expenses:food&limit=1000",
    )
    .await;
    assert!(food["total"].as_u64().expect("total") > 0);
    assert!(food["rows"].as_array().expect("rows").iter().all(|row| {
        row["postings"]
            .as_array()
            .expect("postings")
            .iter()
            .any(|p| {
                p["account"]
                    .as_str()
                    .is_some_and(|a| a.starts_with("expenses:food"))
            })
    }));
    let lower = json(&state, "/api/journal/rows?q=safeway&limit=1000").await;
    let upper = json(&state, "/api/journal/rows?q=%20%20SAFEWAY%20&limit=1000").await;
    assert_eq!(tindexes(&lower), tindexes(&upper));
    assert!(lower["total"].as_u64().expect("total") > 0);
}

/// Every window of one account's view says whose it is, and no other view says
/// anything.
#[tokio::test]
async fn rows_say_which_account_they_are_a_register_of() {
    let state = sample_state();
    for (query, of) in [
        ("accounts=assets:bank:checking", "assets:bank:checking"),
        ("accounts=assets:bank&offset=20", "assets:bank"),
        ("q=acct:checking", "assets:bank:checking"),
    ] {
        let body = json(&state, &format!("/api/journal/rows?limit=3&{query}")).await;
        assert_eq!(body["registerOf"], of, "{query}");
    }
    for query in [
        "",
        "accounts=expenses:food",
        "accounts=assets:bank:checking,assets:bank:savings",
        "q=safeway",
        "balance=assets:bank:checking",
    ] {
        let body = json(&state, &format!("/api/journal/rows?limit=3&{query}")).await;
        assert!(body.get("registerOf").is_none(), "{query}");
    }
}

/// Rows carry the domain shape the SPA renders, string mantissas, and their
/// check findings as `flags`.
#[tokio::test]
async fn rows_embed_their_flags_and_string_mantissas() {
    let state = edge_state();
    let body = json(&state, "/api/journal/rows?limit=1000&today=2025-01-15").await;
    let rows = body["rows"].as_array().expect("rows");
    let pending = rows
        .iter()
        .find(|row| row["index"] == 3)
        .expect("the pending row");
    assert_eq!(pending["status"], "pending");
    assert_eq!(pending["flags"][0]["rule"], "pending");
    assert_eq!(
        pending["postings"][0]["amounts"][0]["qty"],
        serde_json::json!({"m": "123456", "p": 3})
    );
    let clean = rows
        .iter()
        .find(|row| row["index"] == 2)
        .expect("the paycheck");
    assert_eq!(clean["flags"], serde_json::json!([]));
    // `today` moves the future-date flag.
    let future = rows
        .iter()
        .find(|row| row["index"] == 18)
        .expect("the 2030 rent");
    assert_eq!(future["flags"][0]["rule"], "future-date");
    let later = json(&state, "/api/journal/rows?limit=1000&today=2031-01-01").await;
    let future = later["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .find(|row| row["index"] == 18)
        .expect("rent");
    assert_eq!(future["flags"], serde_json::json!([]));
}

#[tokio::test]
async fn rows_refuse_a_bad_order_or_date_and_cap_the_limit() {
    let state = sample_state();
    for uri in [
        "/api/journal/rows?order=sideways",
        "/api/journal/rows?from=soon",
    ] {
        let (status, _, _) = get_with(&state, uri, &[]).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{uri}");
    }
    let capped = json(&state, "/api/journal/rows?limit=50000").await;
    assert!(capped["rows"].as_array().expect("rows").len() <= 1000);
}

#[tokio::test]
async fn summary_answers_the_footer_and_the_selectors() {
    let state = sample_state();
    let body = json(&state, "/api/journal/summary").await;
    assert_eq!(body["total"], 280);
    assert_eq!(body["primary"], "$");
    assert_eq!(body["commodities"][0], "$");
    assert!(body["maxDepth"].as_u64().expect("depth") >= 2);
    let dollars = &body["perCommodity"][0];
    assert_eq!(dollars["commodity"], "$");
    assert!(
        dollars["categories"]
            .as_array()
            .expect("categories")
            .contains(&serde_json::json!("expense"))
    );
    assert_eq!(body["visibleNet"][0]["commodity"], "$");

    let none = json(&state, "/api/journal/summary?q=zzz-no-such-thing").await;
    assert_eq!(none["total"], 0);
    assert_eq!(none["visibleNet"], serde_json::json!([]));
    assert_eq!(none["primary"], Value::Null);
}

#[tokio::test]
async fn chart_draws_the_requested_mode_only() {
    let state = sample_state();
    let pie = json(&state, "/api/journal/chart?commodity=%24&category=expense").await;
    assert!(pie["line"].is_null());
    let slices = pie["pie"].as_array().expect("pie");
    assert!(!slices.is_empty() && slices.len() <= 6);
    assert_eq!(pie["groups"][0], slices[0]["account"]);

    let line = json(
        &state,
        "/api/journal/chart?commodity=%24&mode=line&interval=weekly&depth=1&max=2",
    )
    .await;
    assert!(line["pie"].is_null());
    let series = line["line"].as_array().expect("line");
    assert!(series.len() <= 2);
    let buckets = series[0]["points"].as_array().expect("points");
    assert!(
        buckets[0]["bucket"]
            .as_str()
            .expect("bucket")
            .contains("-W")
    );

    for uri in [
        "/api/journal/chart?commodity=%24&mode=bar",
        "/api/journal/chart?commodity=%24&mode=line&interval=hourly",
        "/api/journal/chart?commodity=%24&category=widgets",
        "/api/journal/chart",
    ] {
        let (status, _, _) = get_with(&state, uri, &[]).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{uri}");
    }
}

/// `group` answers by payee or tag as bars, in place of the pie, with the tags
/// worth grouping by. Without it there is nothing new in the answer.
#[tokio::test]
async fn chart_groups_by_payee_or_tag_when_asked() {
    let path = fixtures_dir().join("scope/spending.journal");
    let text = std::fs::read_to_string(&path).expect("fixture reads");
    let state = AppState::from_journal(&parse_journal(&text, "spending.journal").expect("parses"));
    let chart = "/api/journal/chart?commodity=%24&category=expense";

    let plain = json(&state, chart).await;
    assert!(plain.get("tags").is_none() && plain.get("bars").is_none());

    let auto = json(&state, &format!("{chart}&group=auto")).await;
    assert_eq!(auto["pie"], plain["pie"]);
    assert_eq!(auto["tags"], serde_json::json!(["tax-line"]));

    let giving = json(&state, &format!("{chart}&group=auto&q=acct:giving")).await;
    assert!(giving["pie"].is_null());
    assert_eq!(giving["bars"]["by"], "payee");
    assert_eq!(giving["bars"]["total"]["formatted"], "$1,605.00");
    assert_eq!(giving["tags"], serde_json::json!(["tax-line"]));

    let lines = json(&state, &format!("{chart}&group=tag:tax-line&q=acct:giving")).await;
    assert_eq!(
        lines["bars"]["rows"],
        serde_json::json!([
            {"name": "Schedule A line 11", "value": 1110.0, "formatted": "$1,110.00", "transactions": 6},
            {"name": "Schedule A line 12", "value": 495.0, "formatted": "$495.00", "transactions": 3},
        ])
    );
    let fuel = json(
        &state,
        &format!("{chart}&group=payee&similar=1&q=payee:harbor"),
    )
    .await;
    assert_eq!(fuel["bars"]["rows"].as_array().expect("rows").len(), 1);

    let narrowed = json(
        &state,
        "/api/filter/narrow?text=acct:giving&by=tag:tax-line&name=Schedule%20A%20line%2012",
    )
    .await;
    let text = narrowed["text"].as_str().expect("text");
    let query = text.replace(' ', "%20").replace('\'', "%27");
    let there = json(&state, &format!("/api/journal/summary?q={query}")).await;
    assert_eq!(there["total"], 3, "{text}");

    // The money without the tag, of the kind of account the chart is of.
    let untagged = json(
        &state,
        "/api/filter/narrow?by=tag:tax-line&category=expense",
    )
    .await;
    assert_eq!(untagged["text"], "any:'type:X and not tag:tax-line'");

    for uri in [
        "/api/journal/chart?commodity=%24&group=colour",
        "/api/journal/chart?commodity=%24&group=tag:",
        "/api/filter/narrow?by=account&name=x",
        "/api/filter/narrow?by=tag:trip&category=trips",
    ] {
        let (status, _, _) = get_with(&state, uri, &[]).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{uri}");
    }
}

/// `position` finds a transaction's row in the filtered view, and says when the
/// filter hides it — with its date, so the client can widen the range.
#[tokio::test]
async fn position_locates_a_transaction_in_the_filtered_view() {
    let state = sample_state();
    let all = json(&state, "/api/journal/rows?limit=1000").await;
    let order = tindexes(&all);
    let target = order[42];
    let found = json(&state, &format!("/api/journal/position?index={target}")).await;
    assert_eq!(found["position"], 42);
    assert_eq!(found["total"], 280);
    let date = found["date"].as_str().expect("a date").to_string();

    let hidden = json(
        &state,
        &format!("/api/journal/position?index={target}&q=zzz-no-such-thing"),
    )
    .await;
    assert_eq!(hidden["position"], Value::Null);
    assert_eq!(hidden["date"], date.as_str());

    let missing = json(&state, "/api/journal/position?index=999999").await;
    assert_eq!(missing["position"], Value::Null);
    assert_eq!(missing["date"], Value::Null);
}

/// One transaction by tindex — and the collection path still answers no GET,
/// because the SPA's "can I edit?" probe depends on its `405`.
#[tokio::test]
async fn a_single_transaction_is_served_by_tindex() {
    let state = edge_state();
    let row = json(&state, "/api/transactions/3?today=2025-01-15").await;
    assert_eq!(row["index"], 3);
    assert_eq!(row["description"], "Grocery Mart | weekly shop");
    assert_eq!(row["flags"][0]["rule"], "pending");

    let (missing, _, _) = get_with(&state, "/api/transactions/9999", &[]).await;
    assert_eq!(missing, StatusCode::NOT_FOUND);
    let (collection, _, _) = get_with(&state, "/api/transactions", &[]).await;
    assert_eq!(collection, StatusCode::METHOD_NOT_ALLOWED);
}

/// The hledger-web `/transactions` body is built on first request now; it must
/// still be exactly the core serializer's bytes, and the same bytes again.
#[tokio::test]
async fn the_lazy_transactions_body_is_byte_identical() {
    let journal = fixture_journal();
    let state = AppState::from_journal(&journal);
    let expected = serde_json::to_vec(&ledgeline_core::wire::journal_to_transactions(&journal))
        .expect("serializes");
    let (status, _, first) = get_with(&state, "/transactions", &[]).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(first, expected);
    let (_, _, second) = get_with(&state, "/transactions", &[]).await;
    assert_eq!(second, expected);
}

// ---------------------------------------------------------------------------
// Running balances
// ---------------------------------------------------------------------------

/// `fixtures/journal-view/errors/running/`: the subtree `assets:bank` in `$` (19
/// postings) and `EUR` (3), with passing, failing and `==` assertions. The
/// arithmetic is pinned against `hledger reg` in core's
/// `running_balance.rs`; these pin the HTTP layer.
fn running_state() -> AppState {
    let path = fixtures_dir().join("journal-view/errors/running/main.journal");
    let text = std::fs::read_to_string(&path).expect("fixture readable");
    AppState::from_journal(&parse_journal(&text, &path.to_string_lossy()).expect("parses"))
}

/// The row with `tindex` in a rows body.
fn row_of(body: &Value, tindex: u64) -> &Value {
    body["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .find(|row| row["index"] == tindex)
        .unwrap_or_else(|| panic!("row {tindex} in the window"))
}

fn qty(amount: &Value) -> (String, u64) {
    (
        amount["qty"]["m"].as_str().expect("mantissa").to_string(),
        amount["qty"]["p"].as_u64().expect("places"),
    )
}

const ALL_ROWS: &str = "/api/journal/rows?limit=1000&today=2026-03-01";

#[tokio::test]
async fn rows_without_a_pin_are_unchanged() {
    let state = running_state();
    let (_, _, plain) = get_with(&state, ALL_ROWS, &[]).await;
    for extra in ["&balance=", "&balanceCommodity=EUR"] {
        let (status, _, body) = get_with(&state, &format!("{ALL_ROWS}{extra}"), &[]).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body, plain, "{extra} changes nothing");
    }
    assert!(!String::from_utf8_lossy(&plain).contains("\"running\""));

    // Pinned, each row is the unpinned row plus `running` and nothing else.
    let plain: Value = serde_json::from_slice(&plain).expect("JSON");
    let mut pinned = json(&state, &format!("{ALL_ROWS}&balance=assets%3Abank")).await;
    for row in pinned["rows"].as_array_mut().expect("rows") {
        let running = row
            .as_object_mut()
            .expect("object")
            .remove("running")
            .expect("every row carries running");
        assert!(running.is_object());
    }
    assert_eq!(pinned, plain);
}

#[tokio::test]
async fn rows_carry_the_pinned_balance_in_the_default_commodity() {
    let state = running_state();
    let body = json(&state, &format!("{ALL_ROWS}&balance=assets%3Abank")).await;

    // Touching: change, balance, both in the row-amount shape.
    let lunch = &row_of(&body, 3)["running"];
    assert_eq!(lunch["touches"], true);
    assert_eq!(lunch["change"]["commodity"], "$");
    assert_eq!(qty(&lunch["change"]), ("-1225".into(), 2));
    assert_eq!(qty(&lunch["balance"]), ("598325".into(), 2));
    assert_eq!(lunch["balance"]["style"]["side"], "L");
    assert!(lunch.get("postedOn").is_none(), "only when it differs");
    assert_eq!(
        lunch["assertions"],
        serde_json::json!([{
            "account": "assets:bank:checking",
            "op": "=",
            "asserted": lunch["assertions"][0]["asserted"].clone(),
            "ok": true,
        }])
    );
    assert_eq!(
        qty(&lunch["assertions"][0]["asserted"]),
        ("98325".into(), 2)
    );

    // A posting-dated leg names its date.
    let cheque = &row_of(&body, 6)["running"];
    assert_eq!(cheque["postedOn"], "2026-01-25");
    assert_eq!(qty(&cheque["balance"]), ("540225".into(), 2));

    // Not touching in $: change null, balance carried.
    let euros = &row_of(&body, 5)["running"];
    assert_eq!(euros["touches"], false);
    assert!(euros["change"].is_null());
    assert_eq!(qty(&euros["balance"]), ("598425".into(), 2));
    assert_eq!(euros["assertions"], serde_json::json!([]));

    // A failure carries what the balance actually was.
    let wrong = &row_of(&body, 11)["running"]["assertions"][0];
    assert_eq!(wrong["ok"], false);
    assert_eq!(qty(&wrong["asserted"]), ("30000".into(), 2));
    assert_eq!(qty(&wrong["calculated"]), ("22025".into(), 2));

    // `==` passes in $ but fails in EUR; the EUR failure shows on a $ pin.
    let total = row_of(&body, 12)["running"]["assertions"]
        .as_array()
        .expect("marks")
        .clone();
    assert_eq!(total.len(), 2);
    assert_eq!(
        (&total[0]["op"], &total[0]["ok"]),
        (&"==".into(), &true.into())
    );
    assert!(total[0].get("calculated").is_none());
    assert_eq!(total[1]["asserted"]["commodity"], "EUR");
    assert_eq!(total[1]["ok"], false);
    assert_eq!(qty(&total[1]["calculated"]), ("15000".into(), 2));
}

#[tokio::test]
async fn rows_honour_a_balance_commodity_and_fall_back_from_a_stale_one() {
    let state = running_state();
    let eur = json(
        &state,
        &format!("{ALL_ROWS}&balance=assets%3Abank&balanceCommodity=EUR"),
    )
    .await;
    let buy = &row_of(&eur, 8)["running"];
    assert_eq!(buy["change"]["commodity"], "EUR");
    assert_eq!(qty(&buy["balance"]), ("15000".into(), 2));
    assert_eq!(buy["balance"]["style"]["decimalPoint"], ",");
    // Only EUR marks on an EUR pin: the `==` row shows its EUR failure once.
    assert_eq!(
        row_of(&eur, 12)["running"]["assertions"]
            .as_array()
            .expect("marks")
            .len(),
        1
    );

    let (_, _, stale) = get_with(
        &state,
        &format!("{ALL_ROWS}&balance=assets%3Abank&balanceCommodity=GBP"),
        &[],
    )
    .await;
    let (_, _, default) = get_with(&state, &format!("{ALL_ROWS}&balance=assets%3Abank"), &[]).await;
    assert_eq!(stale, default, "an unknown commodity draws the default");
}

/// With a search the balance sums the matching transactions only, as
/// `hledger reg -H assets:bank desc:euro` does (pinned against that register in
/// core's `running_balance.rs`); a date range then only hides rows, and the
/// first one in range opens at the matching balance before it.
#[tokio::test]
async fn rows_with_a_search_sum_only_the_matching_transactions() {
    let state = running_state();
    let eur = json(
        &state,
        &format!("{ALL_ROWS}&balance=assets%3Abank&balanceCommodity=EUR&q=euro"),
    )
    .await;
    assert_eq!(tindexes(&eur), vec![14, 8, 5]);
    assert_eq!(
        qty(&row_of(&eur, 5)["running"]["balance"]),
        ("10000".into(), 2)
    );
    assert_eq!(
        qty(&row_of(&eur, 8)["running"]["balance"]),
        ("15000".into(), 2)
    );

    // In $, only the euro purchase's $-55.00 matched: not the $5,983.25 the
    // whole journal holds at that point.
    let usd = json(&state, &format!("{ALL_ROWS}&balance=assets%3Abank&q=euro")).await;
    let buy = &row_of(&usd, 8)["running"];
    assert_eq!(qty(&buy["change"]), ("-5500".into(), 2));
    assert_eq!(qty(&buy["balance"]), ("-5500".into(), 2));
    // Before it, nothing matching has moved the balance.
    let deposit = &row_of(&usd, 5)["running"];
    assert_eq!(deposit["touches"], false);
    assert_eq!(qty(&deposit["balance"]), ("0".into(), 0));

    // A date range hides the deposit; the purchase still opens at 100 EUR.
    let from = json(
        &state,
        &format!("{ALL_ROWS}&balance=assets%3Abank&balanceCommodity=EUR&q=euro&from=2026-01-12"),
    )
    .await;
    assert_eq!(tindexes(&from), vec![14, 8]);
    assert_eq!(
        qty(&row_of(&from, 8)["running"]["balance"]),
        ("15000".into(), 2)
    );

    // Without a search, a date range changes nothing about the balance.
    let whole = json(
        &state,
        &format!("{ALL_ROWS}&balance=assets%3Abank&from=2026-01-12"),
    )
    .await;
    assert_eq!(
        qty(&row_of(&whole, 8)["running"]["balance"]),
        ("591925".into(), 2)
    );
}

/// A search with an hledger query term in it keeps what `hledger print`
/// shows (`hledger -I print amt:>400` prints the opening and the cheque), and
/// the pinned balance then sums the account's postings in those
/// transactions: `$5,500.00` after the cheque, as `hledger -I reg -H
/// assets:bank amt:>400` reads.
#[tokio::test]
async fn rows_with_a_query_keep_what_hledger_print_shows() {
    let state = running_state();
    let big = json(&state, &format!("{ALL_ROWS}&q=amt%3A%3E400")).await;
    assert_eq!(tindexes(&big), vec![6, 1]);

    let pinned = json(
        &state,
        &format!("{ALL_ROWS}&balance=assets%3Abank&q=amt%3A%3E400"),
    )
    .await;
    assert_eq!(
        qty(&row_of(&pinned, 6)["running"]["balance"]),
        ("550000".into(), 2)
    );

    // Relative dates are read against the client's today: last month is
    // January, all thirteen of its transactions.
    let january = json(
        &state,
        "/api/journal/rows?limit=1000&today=2026-02-15&q=date%3Alastmonth",
    )
    .await;
    assert_eq!(tindexes(&january).len(), 13);
    let position = json(
        &state,
        "/api/journal/position?index=15&today=2026-03-15&q=date%3Alastmonth",
    )
    .await;
    assert_eq!(
        position["position"], 0,
        "February's last entry heads March's last month"
    );
}

/// A `date:` term in the search hides rows like the date range does: the first
/// row opens at the balance before it. `hledger -I reg -H assets:bank cur:EUR
/// date:2026-01-12..` and its `date2:` twin both read 150 EUR after the
/// purchase, and so does the same date as a range.
#[tokio::test]
async fn rows_with_a_date_term_open_at_the_balance_before_it() {
    let state = running_state();
    let pinned = format!("{ALL_ROWS}&balance=assets%3Abank&balanceCommodity=EUR");
    for dates in [
        "&from=2026-01-12",
        "&q=date%3A2026-01-12..",
        "&q=date2%3A2026-01-12..",
        "&q=desc%3Aeuro%20date%3A2026-01-12..",
    ] {
        let body = json(&state, &format!("{pinned}{dates}")).await;
        assert!(
            !tindexes(&body).contains(&5),
            "{dates}: the deposit is hidden"
        );
        assert_eq!(
            qty(&row_of(&body, 8)["running"]["balance"]),
            ("15000".into(), 2),
            "{dates}"
        );
    }
}

/// A query the engine can't read is a `400` that says why, on every route
/// that reads the filter.
#[tokio::test]
async fn a_search_query_that_cant_be_read_is_refused_with_the_reason() {
    let state = running_state();
    for uri in [
        "/api/journal/rows?today=2026-03-01&q=amt%3A%3Elots",
        "/api/journal/layout?q=amt%3A%3Elots",
        "/api/journal/summary?q=amt%3A%3Elots",
        "/api/journal/chart?commodity=%24&q=amt%3A%3Elots",
        "/api/journal/position?index=1&q=amt%3A%3Elots",
    ] {
        let (status, _, body) = get_with(&state, uri, &[]).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{uri}");
        let body = String::from_utf8_lossy(&body);
        assert!(
            body.contains("can't search for `amt:>lots`") && body.contains("not an amount"),
            "{uri}: {body}"
        );
    }
}

/// A search nothing in the pinned commodity matches still draws the column:
/// every row at zero, never an error.
#[tokio::test]
async fn rows_with_a_search_that_misses_the_commodity_read_zero() {
    let state = running_state();
    let body = json(
        &state,
        &format!("{ALL_ROWS}&balance=assets%3Abank&q=same%20day&balanceCommodity=EUR"),
    )
    .await;
    for row in body["rows"].as_array().expect("rows") {
        assert_eq!(row["running"]["touches"], false);
        assert!(row["running"]["balance"]["qty"]["m"] == "0");
    }
}

/// The summary totals the selected accounts' debits and credits at cost,
/// per commodity; with nothing selected every posting counts.
#[tokio::test]
async fn summary_totals_debits_and_credits_of_the_selected_accounts() {
    let state = running_state();
    let summary = |query: &str| {
        let state = state.clone();
        let uri = format!("/api/journal/summary?today=2026-03-01{query}");
        async move { json(&state, &uri).await }
    };
    let food = summary("&accounts=expenses%3Afood").await;
    let totals = food["debitCredit"].as_array().expect("debitCredit");
    assert_eq!(totals.len(), 1);
    assert_eq!(totals[0]["commodity"], "$");
    // $4.50 + $12.25 + $10.00, all debits.
    assert_eq!(qty_of(&totals[0]["debit"]), ("2675".into(), 2));
    assert_eq!(qty_of(&totals[0]["credit"]), ("0".into(), 0));

    // The euro purchase counts at its $55.00 cost: the $ side balances
    // except for the one unbalanced virtual posting ($1.00).
    let all = summary("").await;
    let usd = all["debitCredit"]
        .as_array()
        .expect("debitCredit")
        .iter()
        .find(|entry| entry["commodity"] == "$")
        .expect("a $ total")
        .clone();
    let (debit, credit) = (qty_of(&usd["debit"]), qty_of(&usd["credit"]));
    let cents = |(m, p): (String, u64)| {
        m.parse::<i64>().expect("int") * 10_i64.pow(2 - u32::try_from(p).expect("small"))
    };
    assert_eq!(cents(debit) - cents(credit), 100);
}

fn qty_of(dec: &Value) -> (String, u64) {
    (
        dec["m"].as_str().expect("mantissa").to_string(),
        dec["p"].as_u64().expect("places"),
    )
}

/// The hledger export reads the rows' filter and writes exactly those
/// transactions, as text that parses back to them.
#[tokio::test]
async fn the_hledger_export_writes_the_filtered_transactions() {
    let state = running_state();
    let (status, headers, body) = get_with(
        &state,
        "/api/journal/export/hledger?today=2026-12-11&q=euro&from=2026-01-12",
        &[],
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        headers
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok()),
        Some("text/plain; charset=utf-8")
    );
    let text = String::from_utf8(body).expect("utf-8");
    assert!(text.contains("on 2026-12-11"), "{text}");
    assert!(
        text.contains(";   Dates: 2026-01-12 to the end\n"),
        "{text}"
    );
    assert!(text.contains(";   Search: \"euro\"\n"), "{text}");
    let back = parse_journal(&text, "export.journal").expect("the export parses");
    let descriptions: Vec<&str> = back
        .transactions
        .iter()
        .map(|txn| txn.description.as_str())
        .collect();
    assert_eq!(descriptions, ["buy euros at a cost", "euros back out"]);
    // Partial: no assertion survives to fail.
    assert!(!text.contains("= 0"), "{text}");

    // The whole journal keeps its assertions.
    let (_, _, whole) = get_with(&state, "/api/journal/export/hledger?today=2026-12-11", &[]).await;
    let whole = String::from_utf8(whole).expect("utf-8");
    assert!(
        whole.contains("Every transaction in the journal: 16 transactions."),
        "{whole}"
    );
    assert!(whole.contains("= $220.25"), "{whole}");

    let (bad, _, _) = get_with(&state, "/api/journal/export/hledger?from=yesterday", &[]).await;
    assert_eq!(bad, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn rows_refuse_a_pin_on_an_account_with_no_postings() {
    let state = running_state();
    for account in ["assets%3Anowhere", "assets%3Aban"] {
        let (status, _, body) =
            get_with(&state, &format!("{ALL_ROWS}&balance={account}"), &[]).await;
        assert_eq!(
            status,
            StatusCode::BAD_REQUEST,
            "{account}: {}",
            String::from_utf8_lossy(&body)
        );
    }
}

#[tokio::test]
async fn running_ranks_commodities_and_orders_assertions() {
    let state = running_state();
    let body = json(&state, "/api/journal/running?account=assets%3Abank").await;
    assert!(body["generation"].is_string());
    assert_eq!(body["account"], "assets:bank");
    assert_eq!(
        body["commodities"],
        serde_json::json!([
            {"commodity": "$", "postings": 19},
            {"commodity": "EUR", "postings": 3},
        ])
    );
    let stops = |commodity: &str| -> Vec<(u64, String, bool)> {
        body["assertions"][commodity]
            .as_array()
            .expect("a list")
            .iter()
            .map(|stop| {
                (
                    stop["tindex"].as_u64().expect("tindex"),
                    stop["date"].as_str().expect("date").to_string(),
                    stop["ok"].as_bool().expect("ok"),
                )
            })
            .collect()
    };
    let d = |date: &str| date.to_string();
    assert_eq!(
        stops("$"),
        [
            (3, d("2026-01-05"), true),
            (10, d("2026-01-31"), true),
            (10, d("2026-01-31"), true),
            (10, d("2026-01-31"), true),
            (11, d("2026-01-31"), false),
            (12, d("2026-01-31"), true),
        ]
    );
    assert_eq!(
        stops("EUR"),
        [(12, d("2026-01-31"), false), (14, d("2026-02-03"), true)]
    );
}

#[tokio::test]
async fn running_refuses_an_unknown_or_missing_account_and_revalidates() {
    let state = running_state();
    for uri in [
        "/api/journal/running?account=assets%3Anowhere",
        "/api/journal/running?account=",
        "/api/journal/running",
    ] {
        let (status, _, _) = get_with(&state, uri, &[]).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{uri}");
    }
    for uri in [
        "/api/journal/running?account=assets%3Abank",
        "/api/journal/rows?limit=5&today=2026-03-01&balance=assets%3Abank",
    ] {
        let (status, headers, _) = get_with(&state, uri, &[]).await;
        assert_eq!(status, StatusCode::OK, "{uri}");
        let etag = headers
            .get(header::ETAG)
            .and_then(|v| v.to_str().ok())
            .expect("an ETag")
            .to_string();
        let (again, _, body) = get_with(&state, uri, &[(header::IF_NONE_MATCH, &etag)]).await;
        assert_eq!(again, StatusCode::NOT_MODIFIED, "{uri}");
        assert!(body.is_empty());
    }
}

// ---------------------------------------------------------------------------
// Balance over time
// ---------------------------------------------------------------------------

const SERIES: &str = "/api/journal/running/series?account=assets%3Abank&today=2026-03-01";

/// `(bucket, end, mantissa, tindex)` per point.
fn series_points(body: &Value) -> Vec<(String, String, String, Option<u64>)> {
    body["points"]
        .as_array()
        .expect("points")
        .iter()
        .map(|point| {
            (
                point["bucket"].as_str().expect("bucket").to_string(),
                point["end"].as_str().expect("end").to_string(),
                point["balance"]["m"]
                    .as_str()
                    .expect("mantissa")
                    .to_string(),
                point["tindex"].as_u64(),
            )
        })
        .collect()
}

#[tokio::test]
async fn series_draws_the_filters_window_with_failures_in_their_period() {
    let state = running_state();
    let body = json(
        &state,
        &format!("{SERIES}&from=2026-01-01&to=2026-02-28&interval=monthly"),
    )
    .await;
    assert!(body["generation"].is_string());
    assert_eq!(body["account"], "assets:bank");
    assert_eq!(body["commodity"], "$");
    assert_eq!(body["interval"], "monthly");
    assert_eq!(
        (&body["from"], &body["to"]),
        (&"2026-01-01".into(), &"2026-02-28".into())
    );
    assert_eq!(body["style"]["side"], "L");
    assert_eq!(body["style"]["precision"], 2);
    let s = String::from;
    assert_eq!(
        series_points(&body),
        [
            (s("2026-01"), s("2026-01-31"), s("540225"), Some(12)),
            (s("2026-02"), s("2026-02-28"), s("550225"), Some(15)),
        ]
    );
    let points = body["points"].as_array().expect("points");
    assert_eq!(points[0]["label"], "Jan 2026");
    assert_eq!(
        points[0]["failures"],
        serde_json::json!([{
            "tindex": 11,
            "date": "2026-01-31",
            "account": "assets:bank:checking",
            "op": "=",
            "asserted": {"m": "30000", "p": 2},
            "calculated": {"m": "22025", "p": 2},
            "expected": {"m": "548200", "p": 2},
        }])
    );
    // No failure, no key: the body stays small for a long, healthy line.
    assert!(points[1].get("failures").is_none());
}

#[tokio::test]
async fn series_opens_at_the_first_posting_and_ends_today() {
    let state = running_state();
    let body = json(&state, SERIES).await;
    assert_eq!(
        (&body["from"], &body["to"]),
        (&"2026-01-01".into(), &"2026-03-01".into())
    );
    // Two months is fewer than six: weekly, the holdings chart's choice.
    assert_eq!(body["interval"], "weekly");
    let points = series_points(&body);
    assert_eq!(points.first().map(|p| p.0.as_str()), Some("2026-W01"));
    assert_eq!(points.last().map(|p| p.1.as_str()), Some("2026-03-01"));
}

/// `commodity` resolves exactly as the rows route's `balanceCommodity`: absent
/// or not posted in the subtree is the default.
#[tokio::test]
async fn series_resolves_the_commodity_like_the_column() {
    let state = running_state();
    let window = "&from=2026-01-01&to=2026-01-31&interval=monthly";
    let default = json(&state, &format!("{SERIES}{window}")).await;
    let stale = json(&state, &format!("{SERIES}{window}&commodity=GBP")).await;
    assert_eq!(default["commodity"], "$");
    assert_eq!(stale["commodity"], "$");
    assert_eq!(default["points"], stale["points"]);
    let eur = json(&state, &format!("{SERIES}{window}&commodity=EUR")).await;
    assert_eq!(eur["commodity"], "EUR");
    // `commodity 1.000,00 EUR` is declared: its style, not the as-written one.
    assert_eq!(eur["style"]["side"], "R");
    assert_eq!(eur["style"]["decimalPoint"], ",");
    assert_eq!(
        eur["points"][0]["balance"],
        serde_json::json!({"m": "15000", "p": 2})
    );
    // The `==` zero-check failure: 150 EUR where 0 was asserted.
    assert_eq!(eur["points"][0]["failures"][0]["expected"]["m"], "0");
}

#[tokio::test]
async fn series_refuses_bad_requests() {
    let state = running_state();
    for uri in [
        "/api/journal/running/series?account=assets%3Anowhere",
        "/api/journal/running/series?account=",
        "/api/journal/running/series",
        &format!("{SERIES}&from=2026-02-01&to=2026-01-01"),
        &format!("{SERIES}&interval=fortnightly"),
        &format!("{SERIES}&from=2026-13-01"),
        // Thirty years of days is far past MAX_BUCKETS.
        &format!("{SERIES}&from=1990-01-01&to=2026-01-01&interval=daily"),
    ] {
        let (status, _, body) = get_with(&state, uri, &[]).await;
        assert_eq!(
            status,
            StatusCode::BAD_REQUEST,
            "{uri}: {}",
            String::from_utf8_lossy(&body)
        );
    }
}

/// An open end is `today`, so the validator carries it: the same URL on
/// another day must not revalidate.
#[tokio::test]
async fn series_etag_is_dated_by_today() {
    let state = running_state();
    let (status, headers, _) = get_with(&state, SERIES, &[]).await;
    assert_eq!(status, StatusCode::OK);
    let etag = headers
        .get(header::ETAG)
        .and_then(|v| v.to_str().ok())
        .expect("an ETag")
        .to_string();
    assert!(etag.contains("2026-03-01"), "{etag}");
    let (again, _, body) = get_with(&state, SERIES, &[(header::IF_NONE_MATCH, &etag)]).await;
    assert_eq!(again, StatusCode::NOT_MODIFIED);
    assert!(body.is_empty());
    let tomorrow = SERIES.replace("2026-03-01", "2026-03-02");
    let (later, _, _) = get_with(&state, &tomorrow, &[(header::IF_NONE_MATCH, &etag)]).await;
    assert_eq!(later, StatusCode::OK);
}

// ===========================================================================
// Home's commodity choice: the summary, its chart and the cash balances
// ===========================================================================

/// `fixtures/conversions/multi-currency.journal`: rupees, dollars, euros,
/// shares, reward points and AI tokens, with costs and `P` prices.
fn multi_currency_state() -> AppState {
    let path = fixtures_dir().join("conversions/multi-currency.journal");
    let text = std::fs::read_to_string(&path).expect("fixture readable");
    AppState::from_journal(&parse_journal(&text, &path.to_string_lossy()).expect("parses"))
}

/// `₹`, percent-encoded for a URI.
const RUPEE: &str = "%E2%82%B9";

/// A wire decimal (`{m, p}`) as `(mantissa, places)` with trailing zeros
/// dropped, so `450000.00` and `450000.0000` compare equal.
fn canon(value: &Value) -> (i128, u32) {
    let mut mantissa: i128 = value["m"]
        .as_str()
        .expect("mantissa")
        .parse()
        .expect("number");
    let mut places = u32::try_from(value["p"].as_u64().expect("places")).expect("fits");
    while places > 0 && mantissa % 10 == 0 {
        mantissa /= 10;
        places -= 1;
    }
    (mantissa, places)
}

/// The summary's entry for `commodity`.
fn per_commodity<'a>(body: &'a Value, commodity: &str) -> &'a Value {
    body["perCommodity"]
        .as_array()
        .expect("perCommodity")
        .iter()
        .find(|entry| entry["commodity"] == commodity)
        .unwrap_or_else(|| panic!("no {commodity} in {body}"))
}

/// As recorded is the default on all three routes: `value=none` is the same
/// request, nothing is unpriced, and the Commodities control's block
/// (`commodityOptions`, beside the selector lists the routes already had)
/// offers every currency the prices reach.
#[tokio::test]
async fn home_routes_default_to_as_recorded_and_offer_the_choice() {
    let state = multi_currency_state();
    for (uri, joiner) in [
        ("/api/journal/summary", "?"),
        ("/api/balances/cash?asOf=2026-06-30", "&"),
    ] {
        let defaulted = json(&state, uri).await;
        assert_eq!(
            defaulted,
            json(&state, &format!("{uri}{joiner}value=none")).await,
            "{uri}"
        );
        assert_eq!(
            defaulted["meta"],
            serde_json::json!({"unpriced": [], "fromCosts": []}),
            "{uri}"
        );
        let options = &defaulted["commodityOptions"];
        assert!(
            options["present"].as_array().expect("present").len() >= 2,
            "{uri}: {options}"
        );
        assert!(
            options["showIn"]
                .as_array()
                .expect("showIn")
                .contains(&serde_json::json!("₹")),
            "{uri}: {options}"
        );
    }
    let chart = json(
        &state,
        "/api/journal/chart?commodity=%E2%82%B9&category=expense",
    )
    .await;
    assert_eq!(
        chart["meta"],
        serde_json::json!({"unpriced": [], "fromCosts": []})
    );
}

/// Shown in rupees, each posting is valued at its own date: `hledger -f
/// fixtures/conversions/multi-currency.journal is --value=then,₹
/// --infer-market-prices` says Revenues `500 POINTS, ₹450,000.00`, Expenses
/// `₹13,875.88`. POINTS has no price, so it stays itself and is named. The
/// debit and credit totals and the row count stay as recorded.
#[tokio::test]
async fn home_summary_in_rupees_values_each_posting_at_its_date() {
    let state = multi_currency_state();
    let recorded = json(&state, "/api/journal/summary").await;
    let body = json(&state, &format!("/api/journal/summary?valueIn={RUPEE}")).await;
    assert_eq!(body["primary"], "₹");
    assert_eq!(body["commodities"][0], "₹");
    let rupees = per_commodity(&body, "₹");
    assert_eq!(canon(&rupees["income"]), (450_000, 0));
    assert_eq!(canon(&rupees["expenses"]), (1_387_588, 2));
    assert_eq!(canon(&per_commodity(&body, "POINTS")["income"]), (500, 0));
    assert_eq!(body["meta"]["unpriced"], serde_json::json!(["POINTS"]));
    assert_eq!(body["debitCredit"], recorded["debitCredit"]);
    assert_eq!(body["total"], recorded["total"]);
    assert_eq!(body["commodityOptions"], recorded["commodityOptions"]);
}

/// The chart reads each posting as the summary does: `hledger -f
/// fixtures/conversions/multi-currency.journal bal type:X --value=then,₹
/// --infer-market-prices` is `₹7,304.00` travel, `₹6,500.00` food, `₹71.88`
/// ai.
#[tokio::test]
async fn home_chart_in_rupees_draws_every_expense() {
    let state = multi_currency_state();
    let pie = json(
        &state,
        &format!("/api/journal/chart?commodity={RUPEE}&category=expense&valueIn={RUPEE}"),
    )
    .await;
    let formatted: Vec<&str> = pie["pie"]
        .as_array()
        .expect("pie")
        .iter()
        .map(|slice| slice["formatted"].as_str().expect("formatted"))
        .collect();
    assert_eq!(formatted, ["₹7,304.00", "₹6,500.00", "₹71.88"]);
    assert_eq!(pie["meta"]["unpriced"], serde_json::json!(["POINTS"]));
}

/// The Balances view values each balance at its as-of date: `hledger -f
/// fixtures/conversions/multi-currency.journal bal type:CL -X ₹
/// --infer-market-prices -e 2026-07-01` totals `₹1,066,506.90`.
#[tokio::test]
async fn home_cash_in_rupees_values_each_balance_at_its_date() {
    let state = multi_currency_state();
    let body = json(
        &state,
        &format!("/api/balances/cash?asOf=2026-06-30&valueIn={RUPEE}"),
    )
    .await;
    assert_eq!(body["commodities"], serde_json::json!(["₹"]));
    assert_eq!(canon(&body["summaries"][0]["totalCash"]), (10_665_069, 1));
    assert_eq!(body["meta"]["unpriced"], serde_json::json!([]));
}

/// Every bad choice is a `400` naming what was wrong, on all three routes.
#[tokio::test]
async fn home_routes_refuse_what_they_cannot_answer() {
    let state = multi_currency_state();
    for uri in [
        "/api/journal/summary?today=2026-07-08",
        "/api/journal/chart?commodity=%E2%82%B9",
        "/api/balances/cash?asOf=2026-06-30",
    ] {
        for query in [
            "only=$&except=POINTS",
            "atCost=yes",
            "value=fair",
            "valueIn=GBP",
        ] {
            let (status, _, body) = get_with(&state, &format!("{uri}&{query}"), &[]).await;
            assert_eq!(
                status,
                StatusCode::BAD_REQUEST,
                "{uri}&{query}: {}",
                String::from_utf8_lossy(&body)
            );
        }
    }
}

/// A book in one commodity is offered no choice: its block names that
/// commodity alone, and nothing is priced to say so.
#[tokio::test]
async fn a_one_commodity_book_offers_no_choice() {
    let text = "\
account assets:checking  ; type: C
account income:salary    ; type: R
account expenses:food    ; type: X

2026-01-01 Pay
    assets:checking     $100.00
    income:salary

2026-01-02 Groceries
    expenses:food        $20.00
    assets:checking
";
    let state = AppState::from_journal(&parse_journal(text, "one.journal").expect("parses"));
    for uri in ["/api/journal/summary", "/api/balances/cash?asOf=2026-06-30"] {
        let body = json(&state, uri).await;
        assert_eq!(
            body["commodityOptions"],
            serde_json::json!({"present": ["$"], "showIn": [], "hasCosts": false}),
            "{uri}"
        );
        assert_eq!(body["meta"]["unpriced"], serde_json::json!([]), "{uri}");
    }
}
