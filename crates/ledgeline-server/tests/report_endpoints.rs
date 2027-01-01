//! End-to-end HTTP tests for the Phase-3 native report + budget endpoints.
//!
//! Drives the real axum `Router` through `tower`'s `oneshot` (no sockets), then
//! spot-checks each endpoint's JSON against the committed hledger goldens under
//! `fixtures/golden/` and `fixtures/budget/` — reusing the same
//! sum-lots-per-commodity + canonical `(mantissa, places)` reconciliation as the
//! core golden suites (`reports_golden.rs`, `budget_golden.rs`):
//!   - hledger keeps different-cost-basis lots as separate amounts; we sum per
//!     commodity with exact `Dec` math.
//!   - comparisons are on canonical `(mantissa, places)` (trailing zeros stripped,
//!     zero commodities dropped) — never floats.
//!   - net worth uses `--infer-market-prices`: the endpoint infers prices from
//!     `@`/`@@` costs (incl. the GLD gift's reverse `@ 0.005 GLD`), so every held
//!     commodity is valued and `meta` is absent.

mod common;

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use common::fixtures_dir;
use http_body_util::BodyExt;
use ledgeline::app;
use ledgeline_core::{Dec, Journal, parse_journal};
use serde_json::Value;
use std::collections::BTreeMap;
use tower::ServiceExt;

// ---- fixtures ----

fn sample_journal() -> Journal {
    common::fixture_journal()
}

fn budget_fixture_journal(name: &str) -> Journal {
    let path = fixtures_dir().join("budget").join(name);
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {name}: {e}"));
    parse_journal(&text, &path.to_string_lossy()).unwrap_or_else(|e| panic!("parse {name}: {e}"))
}

fn report_fixture_journal(name: &str) -> Journal {
    let path = fixtures_dir().join("reports").join(name);
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {name}: {e}"));
    parse_journal(&text, &path.to_string_lossy()).unwrap_or_else(|e| panic!("parse {name}: {e}"))
}

fn golden(dir: &str, name: &str) -> Value {
    let path = fixtures_dir().join(dir).join(name);
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {name}: {e}"));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("parse {name}: {e}"))
}

// ---- HTTP driver ----

/// Issue `GET uri` (with an `Origin` header) against a fresh app over `journal`,
/// returning status, the `access-control-allow-origin` header, and — for a 200 —
/// the parsed JSON body (`Value::Null` otherwise, since errors are plain text).
async fn get_on(journal: &Journal, uri: &str) -> (StatusCode, Option<String>, Value) {
    let request = Request::builder()
        .method("GET")
        .uri(uri)
        .header(header::ORIGIN, "https://spa.example")
        .body(Body::empty())
        .expect("request builds");
    let response = app(journal)
        .oneshot(request)
        .await
        .expect("router responds");
    let status = response.status();
    let allow_origin = response
        .headers()
        .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("body collects")
        .to_bytes();
    let body = if status == StatusCode::OK {
        serde_json::from_slice(&bytes).expect("body is JSON")
    } else {
        Value::Null
    };
    (status, allow_origin, body)
}

/// Issue `GET uri` and return the status plus the PLAIN-TEXT body — for the
/// rejection tests, which assert on the message a caller actually sees.
async fn get_error(journal: &Journal, uri: &str) -> (StatusCode, String) {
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
    (status, String::from_utf8_lossy(&bytes).into_owned())
}

async fn body_ok(journal: &Journal, uri: &str) -> Value {
    let (status, _, body) = get_on(journal, uri).await;
    assert_eq!(status, StatusCode::OK, "GET {uri} should be 200 OK");
    body
}

// ---- canonical exact comparison (identical to the core golden suites) ----

type Canon = BTreeMap<String, (i128, u32)>;

fn canon(mut mantissa: i128, mut places: u32) -> (i128, u32) {
    while places > 0 && mantissa % 10 == 0 {
        mantissa /= 10;
        places -= 1;
    }
    (mantissa, places)
}

/// Our wire `MixedAmount` (`{commodity: {mantissa, places}}`) → canonical map.
fn wire_ma(value: &Value) -> Canon {
    value
        .as_object()
        .expect("mixed amount is an object")
        .iter()
        .map(|(commodity, dec)| {
            let mantissa: i128 = dec["mantissa"]
                .as_str()
                .expect("mantissa string")
                .parse()
                .expect("mantissa");
            let places = u32::try_from(dec["places"].as_u64().expect("places")).unwrap();
            (commodity.clone(), canon(mantissa, places))
        })
        .collect()
}

/// Commodity-wise sum of two wire `MixedAmount`s, with exact `Dec` math.
///
/// The canonical form [`wire_ma`] produces cannot be added directly — it has
/// already dropped the scale the addition needs — so this reads the raw
/// `(mantissa, places)` pairs, adds, and canonicalizes at the end. Used to check
/// `A == L + E` from exact values, never from displayed ones.
fn add_wire_ma(a: &Value, b: &Value) -> Canon {
    let mut sum: BTreeMap<String, Dec> = BTreeMap::new();
    for value in [a, b] {
        for (commodity, dec) in value.as_object().expect("mixed amount is an object") {
            let mantissa: i128 = dec["mantissa"]
                .as_str()
                .expect("mantissa string")
                .parse()
                .expect("mantissa");
            let places = u32::try_from(dec["places"].as_u64().expect("places")).unwrap();
            let addend = Dec::new(mantissa, places);
            sum.entry(commodity.clone())
                .and_modify(|prev| *prev = prev.add(addend).expect("no overflow"))
                .or_insert(addend);
        }
    }
    sum.into_iter()
        .map(|(commodity, dec)| (commodity, canon(dec.mantissa, dec.places)))
        .filter(|(_, (mantissa, _))| *mantissa != 0)
        .collect()
}

/// Commodity-wise sum of any number of wire `MixedAmount`s, exactly — the
/// many-addend form of [`add_wire_ma`].
fn sum_wire<'a>(values: impl IntoIterator<Item = &'a Value>) -> Canon {
    let mut sum: BTreeMap<String, Dec> = BTreeMap::new();
    for value in values {
        for (commodity, dec) in value.as_object().expect("mixed amount is an object") {
            let mantissa: i128 = dec["mantissa"]
                .as_str()
                .expect("mantissa string")
                .parse()
                .expect("mantissa");
            let places = u32::try_from(dec["places"].as_u64().expect("places")).unwrap();
            let addend = Dec::new(mantissa, places);
            sum.entry(commodity.clone())
                .and_modify(|prev| *prev = prev.add(addend).expect("no overflow"))
                .or_insert(addend);
        }
    }
    sum.into_iter()
        .map(|(commodity, dec)| (commodity, canon(dec.mantissa, dec.places)))
        .filter(|(_, (mantissa, _))| *mantissa != 0)
        .collect()
}

/// Sum a golden hledger MixedAmount (array of `GAmount`) per commodity with exact
/// `Dec` math, then canonicalize and drop zeros — the golden side of a compare.
fn sum_golden(amounts: &Value) -> Canon {
    let mut merged: BTreeMap<String, Dec> = BTreeMap::new();
    for amount in amounts.as_array().expect("amount array") {
        let commodity = amount["acommodity"]
            .as_str()
            .expect("acommodity")
            .to_string();
        let quantity = &amount["aquantity"];
        let mantissa = i128::from(
            quantity["decimalMantissa"]
                .as_i64()
                .expect("decimalMantissa"),
        );
        let places =
            u32::try_from(quantity["decimalPlaces"].as_u64().expect("decimalPlaces")).unwrap();
        let dec = Dec::new(mantissa, places);
        merged
            .entry(commodity)
            .and_modify(|prev| *prev = prev.add(dec).expect("no overflow"))
            .or_insert(dec);
    }
    merged
        .into_iter()
        .map(|(commodity, dec)| (commodity, canon(dec.mantissa, dec.places)))
        .filter(|(_, (mantissa, _))| *mantissa != 0)
        .collect()
}

/// Find a named section in a `SectionedReport` body.
fn section<'a>(body: &'a Value, title: &str) -> &'a Value {
    body["sections"]
        .as_array()
        .expect("sections array")
        .iter()
        .find(|s| s["title"] == title)
        .unwrap_or_else(|| panic!("section {title} exists"))
}

// ===========================================================================
// Balance sheet — vs fixtures/golden/bs-d1.json
// ===========================================================================

#[tokio::test]
async fn balancesheet_matches_bs_d1_golden() {
    let journal = sample_journal();
    let body = body_ok(
        &journal,
        "/api/reports/balancesheet?asOf=2026-06-30&depth=1",
    )
    .await;

    assert_eq!(body["asOf"], "2026-06-30");
    assert!(
        body.get("from").is_none(),
        "point-in-time report omits from"
    );
    assert!(body.get("to").is_none(), "point-in-time report omits to");

    let g = golden("golden", "bs-d1.json");
    let g_assets = &g["cbrSubreports"][0];
    let g_liab = &g["cbrSubreports"][1];
    assert_eq!(g_assets[0], "Assets");
    assert_eq!(g_liab[0], "Liabilities");

    assert_eq!(
        wire_ma(&section(&body, "Assets")["total"]),
        sum_golden(&g_assets[1]["prTotals"]["prrAmounts"][0]),
        "assets total"
    );
    assert_eq!(
        wire_ma(&section(&body, "Liabilities")["total"]),
        sum_golden(&g_liab[1]["prTotals"]["prrAmounts"][0]),
        "liabilities total"
    );
    assert_eq!(
        wire_ma(&body["grandTotal"]),
        sum_golden(&g["cbrTotals"]["prrAmounts"][0]),
        "grand total"
    );

    // Depth 1 clamps each section to a single root row whose inclusive equals the
    // section total.
    let assets = section(&body, "Assets");
    assert_eq!(assets["rows"].as_array().unwrap().len(), 1);
    assert_eq!(assets["rows"][0]["account"], "assets");
    assert_eq!(assets["rows"][0]["own"], serde_json::json!({}));
    assert_eq!(
        wire_ma(&assets["rows"][0]["inclusive"]),
        wire_ma(&assets["total"])
    );
}

// ===========================================================================
// Grouped balance sheet — vs the hledger CLI (`bs -V`, `bse -B`, `is -B`)
// ===========================================================================

/// `hledger -f fixtures/sample.journal bs -V -e 2026-07-09` reports
/// `$547,488.62, 5.0 GLD, -2.0 TSLA` of assets against `$337,546.92` of
/// liabilities, and `is --value=then` puts the Net (retained earnings) at
/// `$32,814.08`. The whole point of the report is that those reconcile, so
/// `check` must be `{}`.
///
/// GLD and TSLA have no `P` line, so `-V` leaves them share counts; market
/// value reads their purchase prices instead (GLD at $200, TSLA at $315.00),
/// which puts everything in dollars, as
/// `hledger -f fixtures/sample.journal bs -X $ --infer-market-prices -e 2026-07-09 -c '$1000.0000'`
/// does: `$547858.6150` of assets, `$337546.9200` of liabilities, Net
/// `$210311.6950`. Those UNROUNDED figures are the ones asserted below.
#[tokio::test]
async fn balancesheet_grouped_matches_the_hledger_cli() {
    let journal = sample_journal();
    let body = body_ok(
        &journal,
        "/api/reports/balancesheet/grouped?asOf=2026-07-08&depth=3&value=market",
    )
    .await;

    assert_eq!(body["asOf"], "2026-07-08");
    assert_eq!(body["base"], "$");
    assert_eq!(body["value"], "market");
    assert_eq!(
        body["check"],
        serde_json::json!({}),
        "a balanced journal must report an EMPTY check"
    );
    assert_eq!(body["meta"]["unpriced"], serde_json::json!([]));

    let sections = body["sections"].as_array().expect("three sections");
    assert_eq!(
        sections
            .iter()
            .map(|section| (
                section["kind"].as_str().unwrap(),
                section["title"].as_str().unwrap()
            ))
            .collect::<Vec<_>>(),
        [
            ("assets", "Assets"),
            ("liabilities", "Liabilities"),
            ("equity", "Equity"),
        ]
    );

    // `bs -X $`: assets, then liabilities.
    assert_eq!(
        wire_ma(&sections[0]["total"]),
        Canon::from([("$".to_string(), canon(5_478_586_150, 4))])
    );
    assert_eq!(
        wire_ma(&sections[1]["total"]),
        Canon::from([("$".to_string(), canon(33_754_692, 2))])
    );
    // `bs -X $` Net: assets − liabilities.
    assert_eq!(
        wire_ma(&body["netWorth"]),
        Canon::from([("$".to_string(), canon(2_103_116_950, 4))])
    );
    // A == L + E, from exact values rather than displayed ones. Note the
    // displayed group subtotals need NOT visibly add up. hledger's own `-V`
    // figures for the four asset groups are $48,435.99 + $10,552.62 +
    // $468,000.00 + $20,500.00, which reads as $547,488.61 — while the exact
    // total is $547,488.6150 and displays as $547,488.62. The half-cent lives
    // in Investments, whose true value is $10,552.6250.
    assert_eq!(
        wire_ma(&sections[0]["total"]),
        add_wire_ma(&sections[1]["total"], &sections[2]["total"]),
        "assets must equal liabilities plus equity"
    );
}

/// The group shape the SPA renders: names, provenance and the two synthetic
/// equity lines, with `rows` empty on the computed ones.
/// The current/non-current split reaches the wire: `term` on every group and a
/// `subsections` array carrying the engine's own headings, labels and subtotals.
///
/// `sample.journal` tags the home, the car and the mortgage `bsterm: noncurrent`
/// and nothing else, so this also pins the two defaults: cash falls to current
/// without being told, and the built-in Investments group falls to non-current.
#[tokio::test]
async fn balancesheet_grouped_splits_current_from_non_current() {
    let journal = sample_journal();
    let body = body_ok(
        &journal,
        "/api/reports/balancesheet/grouped?asOf=2026-07-08",
    )
    .await;

    let section = |kind: &str| -> &Value {
        body["sections"]
            .as_array()
            .expect("sections")
            .iter()
            .find(|s| s["kind"] == kind)
            .unwrap_or_else(|| panic!("a {kind} section"))
    };

    let assets = section("assets");
    let headings: Vec<&str> = assets["subsections"]
        .as_array()
        .expect("subsections")
        .iter()
        .map(|sub| sub["heading"].as_str().unwrap())
        .collect();
    assert_eq!(headings, ["Current", "Non-current"], "current first");
    assert_eq!(
        assets["subsections"][0]["label"], "Total current assets",
        "the label is the engine's, so screen and spreadsheet cannot word it differently"
    );
    assert_eq!(assets["subsections"][0]["term"], "current");
    assert_eq!(assets["subsections"][1]["term"], "noncurrent");

    // Cash defaults to current; Investments defaults to non-current WITHOUT a
    // tag; Property and Vehicles are non-current because their accounts say so.
    let term_of = |kind: &str, name: &str| -> String {
        section(kind)["groups"]
            .as_array()
            .expect("groups")
            .iter()
            .find(|g| g["name"] == name)
            .unwrap_or_else(|| panic!("a {name} group"))["term"]
            .as_str()
            .expect("a term")
            .to_string()
    };
    assert_eq!(term_of("assets", "Cash and cash equivalents"), "current");
    assert_eq!(term_of("assets", "Investments"), "noncurrent");
    assert_eq!(term_of("assets", "Property"), "noncurrent");
    assert_eq!(term_of("liabilities", "Mortgage"), "noncurrent");
    assert_eq!(term_of("liabilities", "Credit cards"), "current");

    // Equity is never split.
    let equity = section("equity");
    assert!(
        equity["subsections"].as_array().expect("array").is_empty(),
        "equity has no halves"
    );
    assert!(
        equity["groups"]
            .as_array()
            .expect("groups")
            .iter()
            .all(|g| g["term"].is_null())
    );
}

#[tokio::test]
async fn balancesheet_grouped_reports_groups_and_their_provenance() {
    let journal = sample_journal();
    let body = body_ok(
        &journal,
        "/api/reports/balancesheet/grouped?asOf=2026-07-08&depth=3&value=market",
    )
    .await;

    let groups = |index: usize| -> Vec<(String, String)> {
        body["sections"][index]["groups"]
            .as_array()
            .expect("groups array")
            .iter()
            .map(|group| {
                (
                    group["name"].as_str().unwrap().to_string(),
                    group["source"].as_str().unwrap().to_string(),
                )
            })
            .collect()
    };
    // `Property` is tag-sourced (`bsgroup: Property` on `assets:property:home`,
    // which holds `HOME` and would otherwise be filed under Investments by the
    // commodity rule); `Vehicles` is segment-sourced, the car holding only `$`.
    assert_eq!(
        groups(0),
        [
            ("Cash and cash equivalents".to_string(), "type".to_string()),
            ("Investments".to_string(), "commodity".to_string()),
            ("Property".to_string(), "tag".to_string()),
            ("Vehicles".to_string(), "segment".to_string()),
        ]
    );
    assert_eq!(
        groups(1),
        [
            ("Credit cards".to_string(), "segment".to_string()),
            ("Mortgage".to_string(), "segment".to_string()),
        ]
    );
    assert_eq!(
        groups(2),
        [
            ("Opening".to_string(), "segment".to_string()),
            ("Transfers".to_string(), "segment".to_string()),
            ("Retained earnings".to_string(), "computed".to_string()),
            ("Valuation adjustment".to_string(), "computed".to_string()),
        ]
    );

    // The income statement's Net on the same basis, on the retained-earnings
    // line: `hledger -f fixtures/sample.journal is --value=then -e 2026-07-09
    // -c '$1000.0000'` says `$32814.0825`, each posting valued at its date.
    let equity = body["sections"][2]["groups"].as_array().unwrap();
    let retained = &equity[2];
    assert_eq!(
        wire_ma(&retained["total"]),
        Canon::from([("$".to_string(), canon(328_140_825, 4))])
    );
    assert!(
        retained["rows"].as_array().unwrap().is_empty(),
        "a computed line stands for no accounts"
    );

    // Rows are the readable outline: `{kind, label, account, level, amount}`.
    // The bank accounts share `assets:bank`, so it heads them; the brokerage's
    // cash has no sibling in the group and is one leaf. This request clips at
    // depth 3, so `wise:eur` and `taxable:cash` fold into their ancestors,
    // each carrying only this group's money.
    let cash_rows = body["sections"][0]["groups"][0]["rows"]
        .as_array()
        .expect("rows array");
    assert_eq!(
        cash_rows
            .iter()
            .map(|row| format!(
                "{} {} {} {}",
                row["kind"].as_str().unwrap(),
                row["level"],
                row["label"].as_str().unwrap(),
                row["account"].as_str().unwrap()
            ))
            .collect::<Vec<_>>(),
        [
            "heading 0 Bank assets:bank",
            "account 1 Checking assets:bank:checking",
            "account 1 Savings assets:bank:savings",
            "account 1 Wise assets:bank:wise",
            "account 0 Broker · Taxable assets:broker:taxable",
        ]
    );
    assert_eq!(
        wire_ma(&cash_rows[1]["amount"]),
        Canon::from([("$".to_string(), canon(2_766_881, 2))]),
        "assets:bank:checking, `hledger bal` $27,668.81"
    );
    // An account's own `name:` tag is its label (sample.journal:
    // `assets:property:home ; …, name: Family home`).
    assert_eq!(
        body["sections"][0]["groups"][2]["rows"][0]["label"],
        "Family home"
    );
}

/// `value=cost` reproduces `bse -B` exactly — including its DECLARED equity of
/// `$126,550.00 + 5.0 GLD`, which is the figure the identity needs (an unvalued
/// `bal type:E` says `$127,550.00` and would throw the check off by $1,000 and
/// 5 GLD). At cost nothing is unbooked, so there is no valuation-adjustment line
/// and no single base commodity.
///
/// `hledger -f fixtures/sample.journal bse -B -e 2026-07-09`:
/// ```text
///  Assets  $497,956.06, -933,25 EUR, 5.0 GLD
///  Equity  $126,550.00, 5.0 GLD
/// ```
/// The house enters at its `1 HOME @ $420,000.00` cost here, not the
/// 2026-06-30 price.
#[tokio::test]
async fn balancesheet_grouped_at_cost_matches_hledger_bse_b() {
    let journal = sample_journal();
    let body = body_ok(
        &journal,
        "/api/reports/balancesheet/grouped?asOf=2026-07-08&depth=4&value=cost",
    )
    .await;

    assert_eq!(body["value"], "cost");
    assert_eq!(body["base"], Value::Null);
    assert_eq!(body["check"], serde_json::json!({}));
    assert_eq!(body["meta"]["unpriced"], serde_json::json!([]));

    assert_eq!(
        wire_ma(&body["sections"][0]["total"]),
        Canon::from([
            ("$".to_string(), canon(49_795_606, 2)),
            ("EUR".to_string(), canon(-93_325, 2)),
            ("GLD".to_string(), canon(5, 0)),
        ])
    );

    // Declared equity = every non-computed group: $126,550.00 + 5.0 GLD.
    let equity: Vec<&Value> = body["sections"][2]["groups"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|group| group["source"] != "computed")
        .collect();
    assert_eq!(
        wire_ma(&equity[0]["total"]),
        Canon::from([("$".to_string(), canon(12_655_000, 2))])
    );
    assert_eq!(
        wire_ma(&equity[1]["total"]),
        Canon::from([("GLD".to_string(), canon(5, 0))])
    );
    assert!(
        !body["sections"][2]["groups"]
            .as_array()
            .unwrap()
            .iter()
            .any(|group| group["name"] == "Valuation adjustment"),
        "nothing is unbooked at cost"
    );
}

/// `value=none` is `hledger bse` unvalued: share counts, no base, and the
/// identity still holding because the revaluation line books the cost residue.
///
/// `hledger -f fixtures/sample.journal bse -e 2026-07-09` Assets:
/// ```text
///  $68,278.56, 19.5000 AAPL, 566,75 EUR, 5.0 GLD, 1.0 HOME, -2.0 TSLA, 17.0 VTI
/// ```
/// The house is the bare `1.0 HOME` it was booked as — no `P` directive is
/// consulted — while the car is `$20,500.00`, its depreciation being postings
/// that land on every basis.
#[tokio::test]
async fn balancesheet_grouped_unvalued_matches_hledger_bse() {
    let journal = sample_journal();
    let body = body_ok(
        &journal,
        "/api/reports/balancesheet/grouped?asOf=2026-07-08&depth=4&value=none",
    )
    .await;

    assert_eq!(body["value"], "none");
    assert_eq!(body["base"], Value::Null);
    assert_eq!(body["check"], serde_json::json!({}));
    assert_eq!(
        wire_ma(&body["sections"][0]["total"]),
        Canon::from([
            ("$".to_string(), canon(6_827_856, 2)),
            ("AAPL".to_string(), canon(195, 1)),
            ("EUR".to_string(), canon(56_675, 2)),
            ("GLD".to_string(), canon(5, 0)),
            ("HOME".to_string(), canon(1, 0)),
            ("TSLA".to_string(), canon(-2, 0)),
            ("VTI".to_string(), canon(17, 0)),
        ])
    );
}

/// Defaults: today's date, as recorded, and NO depth clamp. Only `depth` and
/// `value` are checkable without a clock, so those are what is pinned.
///
/// An omitted `depth` is unlimited rather than some default level, which is what
/// the SPA relies on: it stopped sending the param when the balance sheet's
/// depth slider was removed, and expanding a group has to show the whole group.
/// `depth=0` already means totals-only, so unlimited cannot be a number at all.
#[tokio::test]
async fn balancesheet_grouped_defaults_to_no_clamp_and_as_recorded() {
    let journal = sample_journal();
    let defaulted = body_ok(
        &journal,
        "/api/reports/balancesheet/grouped?asOf=2026-07-08",
    )
    .await;
    // `sample.journal`'s deepest account is 4 segments, so anything at or past
    // that is already unclamped — and the basis defaults to as recorded.
    let explicit = body_ok(
        &journal,
        "/api/reports/balancesheet/grouped?asOf=2026-07-08&depth=100&value=none",
    )
    .await;
    assert_eq!(defaulted, explicit);
    assert_eq!(defaulted["value"], "none");
    assert!(
        defaulted["base"].is_null(),
        "as recorded, no one commodity leads"
    );

    // ... and it really is deeper than the 3 the slider used to ask for, so the
    // assertion above is not vacuous.
    let clamped = body_ok(
        &journal,
        "/api/reports/balancesheet/grouped?asOf=2026-07-08&depth=3",
    )
    .await;
    assert_ne!(defaulted, clamped);
    assert_eq!(
        clamped["netWorth"], defaulted["netWorth"],
        "only the rows move with depth, never a total (RPT-1/RPT-4)"
    );
}

/// `valueIn` moves the whole report into another commodity. hledger reverses the
/// `P … EUR $1.16` edge to price `$` in EUR, so everything converts — and the
/// identity survives the change of unit.
#[tokio::test]
async fn balancesheet_grouped_honors_value_in() {
    let journal = sample_journal();
    let body = body_ok(
        &journal,
        "/api/reports/balancesheet/grouped?asOf=2026-07-08&depth=3&value=market&valueIn=EUR",
    )
    .await;
    assert_eq!(body["base"], "EUR");
    assert_eq!(body["check"], serde_json::json!({}));
    assert!(
        body["sections"][0]["total"].get("EUR").is_some(),
        "assets are reported in EUR: {}",
        body["sections"][0]["total"]
    );
}

/// HOLD-3's lesson, on the grouped statements: a `valueIn` that prices nothing
/// the report values — a typo like `USDD` — used to be echoed back as
/// `base: "USDD"` over numbers the basis never touched, with every commodity in
/// `meta.unpriced`. It is a `400` naming the value on BOTH grouped endpoints,
/// while a `valueIn` that does price the report still serves a `200`.
#[tokio::test]
async fn an_unpriceable_value_in_is_a_400_on_both_grouped_endpoints() {
    let journal = sample_journal();
    for (typo, good) in [
        (
            "/api/reports/balancesheet/grouped?asOf=2026-07-08&valueIn=USDD",
            "/api/reports/balancesheet/grouped?asOf=2026-07-08&valueIn=%24",
        ),
        (
            "/api/reports/incomestatement/grouped?from=2026-01-01&to=2026-07-08&valueIn=USDD",
            "/api/reports/incomestatement/grouped?from=2026-01-01&to=2026-07-08&valueIn=%24",
        ),
    ] {
        let (status, message) = get_error(&journal, typo).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "GET {typo}");
        assert!(message.contains("'USDD'"), "{message}");
        assert!(message.contains("no price directive"), "{message}");

        let (status, _, body) = get_on(&journal, good).await;
        assert_eq!(status, StatusCode::OK, "GET {good}");
        assert_eq!(body["base"], "$", "a priceable valueIn still serves");
    }
}

/// `valueIn` is trimmed before it is resolved, exactly as the holdings
/// endpoints trim theirs: `valueIn=%20$%20` used to build `Commodity(" $")` and
/// silently serve an unvalued report whose `base` was `" $"`. It is now the
/// same request as `valueIn=$`, byte for byte.
#[tokio::test]
async fn a_padded_value_in_is_the_same_request_as_the_bare_one() {
    let journal = sample_journal();
    for (padded, bare) in [
        (
            "/api/reports/balancesheet/grouped?asOf=2026-07-08&valueIn=%20%24%20",
            "/api/reports/balancesheet/grouped?asOf=2026-07-08&valueIn=%24",
        ),
        (
            "/api/reports/incomestatement/grouped?from=2026-01-01&to=2026-07-08&valueIn=%20%24%20",
            "/api/reports/incomestatement/grouped?from=2026-01-01&to=2026-07-08&valueIn=%24",
        ),
    ] {
        let padded_body = body_ok(&journal, padded).await;
        assert_eq!(padded_body, body_ok(&journal, bare).await, "GET {padded}");
        assert_eq!(padded_body["base"], "$");
    }
}

/// **The cautionary tale, on the balance sheet.** A journal whose `bsterm:` is
/// misspelt serves the sheet — with the account on its group-derived default
/// rather than under the wrong Current/Non-current subtotal — and reports the
/// typo. The income-statement analogue is
/// [`a_bad_issection_tag_is_a_diagnostic_and_the_statement_still_serves`], and
/// without this pin a regression that dropped the finding for this tag would
/// pass the whole suite.
#[tokio::test]
async fn a_bad_bsterm_tag_is_a_diagnostic_and_the_sheet_still_serves() {
    let source =
        std::fs::read_to_string(common::fixture_journal_path()).expect("read sample.journal");
    // Misspell ONE declaration (the home's) — to a word OUTSIDE the vocabulary
    // and its documented synonyms (`non-current`, `long-term`, … all parse) —
    // anchored on the account line, because the same words also appear in a
    // comment near the top of the fixture, which a bare `replacen` would hit.
    let text = source.replacen(
        "bsterm: noncurrent, name: Family home",
        "bsterm: fixed, name: Family home",
        1,
    );
    assert_ne!(
        text, source,
        "the fixture still declares the tag this test misspells"
    );
    let journal =
        parse_journal(&text, "sample-bsterm-typo.journal").expect("the FILE is still valid");

    // The sheet serves.
    let body = body_ok(
        &journal,
        "/api/reports/balancesheet/grouped?asOf=2026-07-08",
    )
    .await;
    assert!(
        body["sections"]
            .as_array()
            .is_some_and(|sections| !sections.is_empty()),
        "the sheet must still render: {body}"
    );

    // And the typo is named, with the account and both codes.
    let diagnostics = body_ok(&journal, "/api/diagnostics").await;
    let found: Vec<&Value> = diagnostics["diagnostics"]
        .as_array()
        .expect("an array")
        .iter()
        .filter(|d| d["rule"] == "account-tag")
        .collect();
    assert_eq!(found.len(), 1, "{diagnostics}");
    assert_eq!(found[0]["account"], "assets:property:home");
    let message = found[0]["message"].as_str().expect("a message");
    for expected in ["assets:property:home", "fixed", "current", "noncurrent"] {
        assert!(message.contains(expected), "{message}");
    }

    // Every OTHER report is unaffected — as it always was.
    for uri in [
        "/api/reports/balancesheet?asOf=2026-07-08",
        "/api/reports/incomestatement/grouped?from=2026-01-01&to=2026-07-08",
        "/api/reports/networth?end=2026-07-08",
    ] {
        let (status, _, _) = get_on(&journal, uri).await;
        assert_eq!(status, StatusCode::OK, "GET {uri}");
    }
}

/// `check` and `balanced` are two different facts and the wire carries both.
///
/// `bs-cost-dust.journal` is valid — hledger's `check` passes on it — yet
/// `26.2690 VTI @ $289.7713` costs `$7,612.00227970` and no cash posting can
/// carry the surplus digits. The residual must reach the client EXACTLY (it is
/// what a warning would have to quote) while the verdict says the journal is
/// fine, so nothing downstream re-derives the ✓/✗ from `check` itself.
#[tokio::test]
async fn balancesheet_grouped_sends_the_verdict_beside_the_exact_residual() {
    let balanced = body_ok(
        &sample_journal(),
        "/api/reports/balancesheet/grouped?asOf=2026-07-08",
    )
    .await;
    assert_eq!(balanced["check"], serde_json::json!({}));
    assert_eq!(balanced["balanced"], serde_json::json!(true));

    let dusty = body_ok(
        &report_fixture_journal("bs-cost-dust.journal"),
        "/api/reports/balancesheet/grouped?asOf=2026-12-31",
    )
    .await;
    assert_eq!(
        wire_ma(&dusty["check"]),
        Canon::from([("$".to_string(), canon(22797, 7))]),
        "the exact residual survives to the wire"
    );
    assert_eq!(
        dusty["balanced"],
        serde_json::json!(true),
        "sub-cent cost dust is not an imbalance"
    );

    let broken = body_ok(
        &report_fixture_journal("errors/bs-unbalanced.journal"),
        "/api/reports/balancesheet/grouped?asOf=2026-12-31",
    )
    .await;
    assert_eq!(
        wire_ma(&broken["check"]),
        Canon::from([("$".to_string(), canon(1000, 2))])
    );
    assert_eq!(
        broken["balanced"],
        serde_json::json!(false),
        "a real $10.00 imbalance must still be reported as one"
    );
}

/// The new route validates `depth`, which the older ones do not. `0` is
/// hledger's totals-only and stays legal; past the ceiling is a 400 naming the
/// range, and a non-numeric value is a 400 from the extractor.
#[tokio::test]
async fn balancesheet_grouped_validates_depth_and_value() {
    let journal = sample_journal();

    let (status, _, body) = get_on(
        &journal,
        "/api/reports/balancesheet/grouped?asOf=2026-07-08&depth=0",
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "depth 0 is `--depth 0`, not an error"
    );
    assert_eq!(
        body["check"],
        serde_json::json!({}),
        "totals survive depth 0 (RPT-4)"
    );

    let (status, message) = get_error(
        &journal,
        "/api/reports/balancesheet/grouped?asOf=2026-07-08&depth=1000000",
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(message.contains("depth 1000000"), "{message}");
    assert!(message.contains("out of range"), "{message}");

    for uri in [
        "/api/reports/balancesheet/grouped?depth=lots",
        "/api/reports/balancesheet/grouped?depth=-1",
        "/api/reports/balancesheet/grouped?value=fair",
    ] {
        let (status, _, _) = get_on(&journal, uri).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "GET {uri}");
    }
    let (_, message) = get_error(&journal, "/api/reports/balancesheet/grouped?value=fair").await;
    assert!(message.contains("market|main|cost|none"), "{message}");
}

/// The new route must not disturb the old one, whose bytes are pinned by
/// `fixtures/native/v1/balancesheet.json` and by the hledger golden above.
#[tokio::test]
async fn the_flat_balancesheet_is_unchanged_by_the_grouped_one() {
    let journal = sample_journal();
    let flat = body_ok(
        &journal,
        "/api/reports/balancesheet?asOf=2026-07-08&depth=2",
    )
    .await;
    assert_eq!(
        flat,
        golden("native/v1", "balancesheet.json"),
        "/api/reports/balancesheet must stay byte-identical to its committed golden"
    );
    // It still answers the flat shape, with no grouped keys leaking in.
    assert!(flat.get("groups").is_none());
    assert!(flat.get("check").is_none());
    assert_eq!(flat["sections"].as_array().unwrap().len(), 2);
}

// ===========================================================================
// Multi-period balance sheet — /api/reports/balancesheet/columns
// ===========================================================================

/// The `{key, to}` of every column, oldest first.
fn column_ends(body: &Value) -> Vec<(String, String)> {
    body["columns"]
        .as_array()
        .expect("columns")
        .iter()
        .map(|column| {
            (
                column["key"].as_str().expect("key").to_string(),
                column["to"].as_str().expect("to").to_string(),
            )
        })
        .collect()
}

/// Column `at` of a pivoted sheet set against the single-date sheet at that
/// column's end: every section total, every group the single-date sheet
/// lists (total and each account row's `own`/`inclusive`, in order), every
/// band subtotal, net worth, the residual and the verdict. A group the pivot
/// carries that the single-date sheet does not list must read `{}` there.
fn assert_column_is_the_sheet(pivot: &Value, at: usize, single: &Value) {
    let ctx = |what: &str| format!("column {at}, {what}");
    // One base for every column: where most of the whole walk's figures land.
    // A single-date sheet that holds nothing yet has none of its own, and as
    // recorded an early sheet in one commodity names it where the whole walk,
    // which meets more, names none.
    if !single["base"].is_null() && !pivot["base"].is_null() {
        assert_eq!(pivot["base"], single["base"], "{}", ctx("base"));
    }
    assert_eq!(pivot["value"], single["value"], "{}", ctx("value"));
    assert_eq!(
        pivot["netWorth"][at],
        single["netWorth"],
        "{}",
        ctx("net worth")
    );
    assert_eq!(pivot["check"][at], single["check"], "{}", ctx("check"));
    assert_eq!(
        pivot["balanced"][at],
        single["balanced"],
        "{}",
        ctx("verdict")
    );
    let sections = pivot["sections"].as_array().expect("sections");
    let singles = single["sections"].as_array().expect("sections");
    assert_eq!(sections.len(), singles.len(), "{}", ctx("section count"));
    for (section, one) in sections.iter().zip(singles) {
        let kind = one["kind"].as_str().expect("kind");
        assert_eq!(section["kind"], one["kind"]);
        assert_eq!(section["total"][at], one["total"], "{}", ctx(kind));
        let groups = section["groups"].as_array().expect("groups");
        for group in one["groups"].as_array().expect("groups") {
            let name = group["name"].as_str().expect("name");
            let pivoted = groups
                .iter()
                .find(|g| g["name"] == group["name"] && g["term"] == group["term"])
                .unwrap_or_else(|| panic!("{}", ctx(&format!("{kind}/{name} is in the pivot"))));
            assert_eq!(pivoted["source"], group["source"], "{}", ctx(name));
            assert_eq!(pivoted["total"][at], group["total"], "{}", ctx(name));
            for row in group["rows"].as_array().expect("rows") {
                let account = row["account"].as_str().expect("account");
                let pivot_row = pivoted["rows"]
                    .as_array()
                    .expect("rows")
                    .iter()
                    .find(|r| r["account"] == row["account"])
                    .unwrap_or_else(|| panic!("{}", ctx(&format!("{account} is in the pivot"))));
                assert_eq!(pivot_row["depth"], row["depth"], "{}", ctx(account));
                assert_eq!(pivot_row["own"][at], row["own"], "{}", ctx(account));
                assert_eq!(
                    pivot_row["inclusive"][at],
                    row["inclusive"],
                    "{}",
                    ctx(account)
                );
            }
        }
        for group in groups {
            let listed = one["groups"]
                .as_array()
                .expect("groups")
                .iter()
                .any(|g| g["name"] == group["name"] && g["term"] == group["term"]);
            if !listed {
                assert_eq!(
                    group["total"][at],
                    serde_json::json!({}),
                    "{}",
                    ctx("absent group")
                );
            }
        }
        for sub in one["subsections"].as_array().expect("subsections") {
            let pivoted = section["subsections"]
                .as_array()
                .expect("subsections")
                .iter()
                .find(|s| s["term"] == sub["term"])
                .unwrap_or_else(|| panic!("{}", ctx("band is in the pivot")));
            assert_eq!(pivoted["label"], sub["label"]);
            assert_eq!(pivoted["total"][at], sub["total"], "{}", ctx("band"));
        }
    }
}

/// Each column ends at its bucket's end, and the last at `to`, whatever the
/// grain: the newest column is the single-date sheet as of the As of date.
#[tokio::test]
async fn balancesheet_columns_end_at_each_period_end_and_the_last_at_to() {
    let journal = sample_journal();
    let ends = |pairs: &[(&str, &str)]| {
        pairs
            .iter()
            .map(|(key, to)| ((*key).to_string(), (*to).to_string()))
            .collect::<Vec<_>>()
    };
    let monthly = body_ok(
        &journal,
        "/api/reports/balancesheet/columns?from=2026-03-15&to=2026-07-08&interval=monthly",
    )
    .await;
    assert_eq!(
        column_ends(&monthly),
        ends(&[
            ("2026-03", "2026-03-31"),
            ("2026-04", "2026-04-30"),
            ("2026-05", "2026-05-31"),
            ("2026-06", "2026-06-30"),
            ("2026-07", "2026-07-08"),
        ])
    );
    assert_eq!(monthly["columns"][0]["label"], "Mar 2026");
    let quarterly = body_ok(
        &journal,
        "/api/reports/balancesheet/columns?from=2025-07-08&to=2026-07-08&interval=quarterly",
    )
    .await;
    assert_eq!(
        column_ends(&quarterly),
        ends(&[
            ("2025-Q3", "2025-09-30"),
            ("2025-Q4", "2025-12-31"),
            ("2026-Q1", "2026-03-31"),
            ("2026-Q2", "2026-06-30"),
            ("2026-Q3", "2026-07-08"),
        ])
    );
    let total = body_ok(
        &journal,
        "/api/reports/balancesheet/columns?from=2026-01-01&to=2026-07-08&interval=total",
    )
    .await;
    assert_eq!(
        column_ends(&total),
        ends(&[("2026-01-01..2026-07-08", "2026-07-08")])
    );

    // Absent: monthly, over the twelve months ending with `to`'s.
    let defaulted = body_ok(&journal, "/api/reports/balancesheet/columns?to=2026-07-08").await;
    let keys: Vec<String> = column_ends(&defaulted)
        .into_iter()
        .map(|(key, _)| key)
        .collect();
    assert_eq!(keys.len(), 12);
    assert_eq!(keys.first().map(String::as_str), Some("2025-08"));
    assert_eq!(keys.last().map(String::as_str), Some("2026-07"));
}

/// Every column is the single-date grouped sheet at that column's end, on
/// every basis: the columns are the same sheets, valued at their own dates.
#[tokio::test]
async fn every_balancesheet_column_is_the_single_date_sheet_at_its_end() {
    let journal = sample_journal();
    for (interval, value) in [
        ("monthly", "market"),
        ("quarterly", "market"),
        ("quarterly", "cost"),
        ("quarterly", "none"),
        ("yearly", "market"),
    ] {
        let pivot = body_ok(
            &journal,
            &format!(
                "/api/reports/balancesheet/columns?from=2024-06-01&to=2026-07-08&interval={interval}&value={value}"
            ),
        )
        .await;
        let columns = column_ends(&pivot);
        assert!(columns.len() > 1, "{interval}: several columns");
        // sample.journal's `bsterm:` tags band Assets, so the bands are compared too.
        assert!(
            !pivot["sections"][0]["subsections"]
                .as_array()
                .expect("subsections")
                .is_empty(),
            "the current/non-current bands are on the pivot"
        );
        assert_eq!(
            pivot["balanced"].as_array().map(Vec::len),
            Some(columns.len())
        );
        for (at, (_, to)) in columns.iter().enumerate() {
            let single = body_ok(
                &journal,
                &format!("/api/reports/balancesheet/grouped?asOf={to}&value={value}"),
            )
            .await;
            assert_column_is_the_sheet(&pivot, at, &single);
        }
    }
}

/// The ranged reports' window rules: backwards is a `400`, and so is a range
/// splitting into more than `MAX_BUCKETS` columns. A bad grain, basis or date
/// is a `400` naming what was wrong.
#[tokio::test]
async fn balancesheet_columns_validates_its_window() {
    let journal = sample_journal();
    let (status, message) = get_error(
        &journal,
        "/api/reports/balancesheet/columns?from=1900-01-01&to=2026-07-08&interval=daily",
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(message.contains("at most 1200"), "{message}");

    let (status, message) = get_error(
        &journal,
        "/api/reports/balancesheet/columns?from=2026-07-09&to=2026-07-08",
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(message.contains("is after"), "{message}");

    for uri in [
        "/api/reports/balancesheet/columns?interval=fortnightly",
        "/api/reports/balancesheet/columns?value=fair",
        "/api/reports/balancesheet/columns?from=someday",
        "/api/reports/balancesheet/columns?depth=1000000",
    ] {
        let (status, _) = get_error(&journal, uri).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "GET {uri}");
    }
    // Exactly MAX_BUCKETS columns is still served.
    let (status, _, body) = get_on(
        &journal,
        "/api/reports/balancesheet/columns?from=1927-08-01&to=2027-07-31&interval=monthly",
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["columns"].as_array().map(Vec::len), Some(1200));
}

/// `valueIn` is admitted the way the single-date sheet admits it, asked of
/// every column: a typo prices nothing in any column and is a `400` naming
/// it, a priceable target serves and is echoed as the base, and the same
/// target spelled with padding is the same request.
#[tokio::test]
async fn balancesheet_columns_admits_value_in_per_column() {
    let journal = sample_journal();
    let range =
        "/api/reports/balancesheet/columns?from=2026-01-01&to=2026-07-08&interval=quarterly";
    let (status, message) = get_error(&journal, &format!("{range}&valueIn=USDD")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(message.contains("'USDD'"), "{message}");
    assert!(message.contains("no price directive"), "{message}");

    let eur = body_ok(&journal, &format!("{range}&valueIn=EUR")).await;
    assert_eq!(eur["base"], "EUR");
    let single = body_ok(
        &journal,
        "/api/reports/balancesheet/grouped?asOf=2026-07-08&valueIn=EUR",
    )
    .await;
    assert_column_is_the_sheet(&eur, 2, &single);

    let padded = body_ok(&journal, &format!("{range}&valueIn=%20%24%20")).await;
    assert_eq!(
        padded,
        body_ok(&journal, &format!("{range}&valueIn=%24")).await
    );
    assert_eq!(padded["base"], "$");
}

// ===========================================================================
// Income statement — vs fixtures/golden/is-d2.json
// ===========================================================================

#[tokio::test]
async fn incomestatement_matches_is_d2_golden() {
    let journal = sample_journal();
    let body = body_ok(
        &journal,
        "/api/reports/incomestatement?from=2026-01-01&to=2026-06-30&depth=2",
    )
    .await;

    assert_eq!(body["from"], "2026-01-01");
    assert_eq!(body["to"], "2026-06-30");
    assert!(body.get("asOf").is_none(), "range report omits asOf");

    let g = golden("golden", "is-d2.json");
    let g_rev = &g["cbrSubreports"][0];
    let g_exp = &g["cbrSubreports"][1];
    assert_eq!(g_rev[0], "Revenues");
    assert_eq!(g_exp[0], "Expenses");

    assert_eq!(
        wire_ma(&section(&body, "Revenues")["total"]),
        sum_golden(&g_rev[1]["prTotals"]["prrAmounts"][0]),
        "revenues total"
    );
    assert_eq!(
        wire_ma(&section(&body, "Expenses")["total"]),
        sum_golden(&g_exp[1]["prTotals"]["prrAmounts"][0]),
        "expenses total"
    );
    assert_eq!(
        wire_ma(&body["grandTotal"]),
        sum_golden(&g["cbrTotals"]["prrAmounts"][0]),
        "net income (grand total)"
    );
}

// ===========================================================================
// Grouped income statement
// ===========================================================================
//
// Every figure below was read off `hledger 1.52` in the dev shell, never off our
// own output. `-e` is EXCLUSIVE there and our `to` is INCLUSIVE, so
// `to=2026-07-08` is checked against `-e 2026-07-09`.

/// `(kind, title)` per box, in presentation order.
fn is_boxes(body: &Value) -> Vec<(String, String)> {
    body["sections"]
        .as_array()
        .expect("sections array")
        .iter()
        .map(|section| {
            (
                section["kind"].as_str().unwrap().to_string(),
                section["title"].as_str().unwrap().to_string(),
            )
        })
        .collect()
}

/// The named box.
fn is_box<'a>(body: &'a Value, kind: &str) -> &'a Value {
    body["sections"]
        .as_array()
        .expect("sections array")
        .iter()
        .find(|section| section["kind"] == kind)
        .unwrap_or_else(|| panic!("box {kind} in {:?}", is_boxes(body)))
}

/// `(kind, label)` for every subtotal on the statement, in presentation order.
fn is_subtotals(body: &Value) -> Vec<(String, String)> {
    body["sections"]
        .as_array()
        .expect("sections array")
        .iter()
        .flat_map(|section| section["trailing"].as_array().expect("trailing array"))
        .map(|subtotal| {
            (
                subtotal["kind"].as_str().unwrap().to_string(),
                subtotal["label"].as_str().unwrap().to_string(),
            )
        })
        .collect()
}

/// The named subtotal's `Amounts`.
fn is_subtotal<'a>(body: &'a Value, kind: &str) -> &'a Value {
    body["sections"]
        .as_array()
        .expect("sections array")
        .iter()
        .flat_map(|section| section["trailing"].as_array().expect("trailing array"))
        .find(|subtotal| subtotal["kind"] == kind)
        .map(|subtotal| &subtotal["total"])
        .unwrap_or_else(|| panic!("subtotal {kind} in {:?}", is_subtotals(body)))
}

/// `$x.yz` in cents, canonicalized for comparison against a wire `Amounts`.
fn cents(value: i128) -> Canon {
    if value == 0 {
        return Canon::new();
    }
    Canon::from([("$".to_string(), canon(value, 2))])
}

/// Both columns of an `Amounts` at once, in cents. `prior: None` asserts the key
/// is ABSENT, which is what `compare=none` must produce.
#[track_caller]
fn assert_amounts(amounts: &Value, current: i128, prior: Option<i128>, what: &str) {
    assert_amounts_in(amounts, &cents(current), prior.map(cents).as_ref(), what);
}

/// [`assert_amounts`] for figures that are not whole cents.
#[track_caller]
fn assert_amounts_in(amounts: &Value, current: &Canon, prior: Option<&Canon>, what: &str) {
    assert_eq!(&wire_ma(&amounts["current"]), current, "{what} (current)");
    match prior {
        Some(want) => assert_eq!(&wire_ma(&amounts["prior"]), want, "{what} (prior)"),
        None => assert!(
            amounts.get("prior").is_none(),
            "{what}: `prior` must be ABSENT, not null — got {:?}",
            amounts.get("prior")
        ),
    }
}

/// The default shape on an UNTAGGED journal: two boxes, no ladder, no jargon.
///
/// `hledger -f fixtures/sample.journal is --value=then -b 2026-01-01 -e
/// 2026-07-09 -c '$1000.0000'`, every posting valued at its own date:
/// ```text
///  Revenues  $34010.0000   Expenses  $28822.5025   Net:  $5187.4975
/// ```
/// and the prior window (`2025-06-26..2025-12-31`, the preceding 188 days):
/// ```text
///  Revenues  $39397.5000   Expenses  $29001.5750   Net:  $10395.9250
/// ```
/// The two windows take one `expenses:depreciation` entry each — `$3,500.00`
/// (2026-06-30) current, `$4,000.00` (2025-06-30) prior — so a boundary
/// off-by-one would move a four-figure sum across the columns.
#[tokio::test]
async fn incomestatement_grouped_matches_the_hledger_cli() {
    let journal = sample_journal();
    let body = body_ok(
        &journal,
        "/api/reports/incomestatement/grouped?from=2026-01-01&to=2026-07-08&value=market",
    )
    .await;

    assert_eq!(body["from"], "2026-01-01");
    assert_eq!(body["to"], "2026-07-08");
    assert_eq!(body["base"], "$", "where every valued figure lands");
    assert_eq!(body["value"], "market", "the basis, echoed back");
    assert_eq!(
        body["multiStep"], false,
        "an untagged journal asks for no ladder"
    );
    assert_eq!(body["meta"]["unpriced"], serde_json::json!([]));
    assert_eq!(
        body["prior"],
        serde_json::json!({"from": "2025-06-26", "to": "2025-12-31"}),
        "compare=previous defaults on, over the preceding equal-length window"
    );

    assert_eq!(
        is_boxes(&body),
        [
            ("revenue".to_string(), "Revenue".to_string()),
            // Not "Operating expenses" — there is nothing to be operating as
            // distinct from.
            ("opex".to_string(), "Expenses".to_string()),
        ]
    );
    assert!(is_subtotals(&body).is_empty(), "no rungs on a simple book");

    assert_amounts(
        &is_box(&body, "revenue")["total"],
        3_401_000,
        Some(3_939_750),
        "Revenue",
    );
    let dollars =
        |mantissa: i128, places: u32| Canon::from([("$".to_string(), canon(mantissa, places))]);
    assert_amounts_in(
        &is_box(&body, "opex")["total"],
        &dollars(288_225_025, 4),
        Some(&dollars(29_001_575, 3)),
        "Expenses",
    );
    assert_amounts_in(
        &body["netIncome"],
        &dollars(51_874_975, 4),
        Some(&dollars(10_395_925, 3)),
        "Net income",
    );
}

/// The group shape the SPA renders, with its pinned figures.
///
/// `hledger … is --value=then -b 2026-01-01 -e 2026-07-09 --depth 2 -c
/// '$1000.0000'` per account: Salary `$33960.0000`, Dividends `$50.0000`;
/// Depreciation `$3500.0000`, Food `$1654.1925`, Housing `$13125.0000`, Taxes
/// `$8760.0000`, Transport `$186.5400`, Travel `$654.3000`, Unknown `$75.0000`,
/// Utilities `$669.1600`.
///
/// `Depreciation` takes its line from the same untagged second-segment rule as
/// every neighbour — `expenses:depreciation` declares nothing but `type: X` —
/// and sorts first because the list is alphabetical, as hledger's rows are.
#[tokio::test]
async fn incomestatement_grouped_reports_groups_and_their_provenance() {
    let journal = sample_journal();
    let body = body_ok(
        &journal,
        "/api/reports/incomestatement/grouped?from=2026-01-01&to=2026-07-08&compare=none&value=market",
    )
    .await;

    let groups = |kind: &str| -> Vec<(String, String)> {
        is_box(&body, kind)["groups"]
            .as_array()
            .expect("groups array")
            .iter()
            .map(|group| {
                (
                    group["name"].as_str().unwrap().to_string(),
                    group["source"].as_str().unwrap().to_string(),
                )
            })
            .collect()
    };
    assert_eq!(
        groups("revenue"),
        [
            ("Dividends".to_string(), "segment".to_string()),
            ("Salary".to_string(), "segment".to_string()),
        ]
    );
    assert_eq!(
        groups("opex")
            .into_iter()
            .map(|(name, _)| name)
            .collect::<Vec<_>>(),
        [
            "Depreciation",
            "Food",
            "Housing",
            "Subscriptions",
            "Taxes",
            "Transport",
            "Travel",
            "Unknown",
            "Utilities",
        ]
    );

    let group = |kind: &str, name: &str| -> &Value {
        is_box(&body, kind)["groups"]
            .as_array()
            .unwrap()
            .iter()
            .find(|group| group["name"] == name)
            .unwrap_or_else(|| panic!("group {name}"))
    };
    for (kind, name, mantissa, places) in [
        ("revenue", "Salary", 3_396_000, 2),
        ("revenue", "Dividends", 5_000, 2),
        ("opex", "Depreciation", 350_000, 2),
        ("opex", "Food", 16_541_925, 4),
        ("opex", "Housing", 1_312_500, 2),
        ("opex", "Subscriptions", 19_831, 2),
        ("opex", "Taxes", 876_000, 2),
        ("opex", "Transport", 18_654, 2),
        ("opex", "Travel", 65_430, 2),
        ("opex", "Unknown", 7_500, 2),
        ("opex", "Utilities", 66_916, 2),
    ] {
        let want = Canon::from([("$".to_string(), canon(mantissa, places))]);
        assert_amounts_in(&group(kind, name)["total"], &want, None, name);
    }

    // Rows are the group's accounts at full depth — there is no depth control on
    // this report.
    assert_eq!(
        group("opex", "Travel")["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| (row["account"].as_str().unwrap(), row["depth"].as_u64()))
            .collect::<Vec<_>>(),
        [
            ("expenses:travel:flights", Some(3)),
            ("expenses:travel:lodging", Some(3)),
        ]
    );
}

/// `compare=none` must leave `prior` ABSENT — key by key, everywhere — so a
/// client cannot read "not compared" as "the prior period was empty".
#[tokio::test]
async fn incomestatement_grouped_omits_prior_entirely_without_a_comparison() {
    let journal = sample_journal();
    let body = body_ok(
        &journal,
        "/api/reports/incomestatement/grouped?from=2026-01-01&to=2026-07-08&compare=none",
    )
    .await;

    // The top-level window is an EXPLICIT null: it is the switch the client
    // reads to decide whether to demand a prior figure everywhere else, and a
    // switch has to be present to be read.
    assert_eq!(body["prior"], Value::Null, "no prior WINDOW");
    assert!(body.as_object().unwrap().contains_key("prior"));
    // Every FIGURE, by contrast, omits the key entirely — so a missing one is
    // caught rather than defaulting to an empty period.
    assert!(body["netIncome"].get("prior").is_none());
    for section in body["sections"].as_array().unwrap() {
        assert!(section["total"].get("prior").is_none());
        for subtotal in section["trailing"].as_array().unwrap() {
            assert!(subtotal["total"].get("prior").is_none());
        }
        for group in section["groups"].as_array().unwrap() {
            assert!(group["total"].get("prior").is_none());
            for row in group["rows"].as_array().unwrap() {
                assert!(row["amounts"].get("prior").is_none(), "{}", row["account"]);
            }
        }
    }
    // The current column is untouched by dropping the comparison.
    let compared = body_ok(
        &journal,
        "/api/reports/incomestatement/grouped?from=2026-01-01&to=2026-07-08&compare=previous",
    )
    .await;
    assert_eq!(
        wire_ma(&body["netIncome"]["current"]),
        wire_ma(&compared["netIncome"]["current"])
    );
}

/// The tagged book: all seven boxes, the full ladder, kebab-case subtotal codes,
/// and a `other` box that prints NEGATIVE.
///
/// hledger 1.52 over `fixtures/reports/is-sections.journal`, 2026:
/// ```text
/// bal revenue                                        $-150,000.00
/// bal cogs                                             $22,500.00
/// bal 'acct:^expenses:(salaries|marketing|rent)'       $101,000.00
/// bal expenses:depreciation                             $6,000.00
/// bal 'acct:^(income:grants|expenses:lawsuit)'           $3,000.00
/// bal expenses:interest                                 $3,000.00
/// bal expenses:taxes                                    $6,200.00
/// is                                          Net:      $8,300.00
/// ```
#[tokio::test]
async fn incomestatement_grouped_renders_the_full_ladder_when_tagged() {
    let journal = report_fixture_journal("is-sections.journal");
    let body = body_ok(
        &journal,
        "/api/reports/incomestatement/grouped?from=2026-01-01&to=2026-12-31&value=none&compare=none",
    )
    .await;

    assert_eq!(body["multiStep"], true);
    assert_eq!(
        body["base"], "$",
        "as recorded, a book kept in one commodity still names it"
    );
    assert_eq!(
        is_boxes(&body),
        [
            ("revenue".to_string(), "Revenue".to_string()),
            ("cogs".to_string(), "Cost of revenue".to_string()),
            // Retitled by the ladder; same box, same accounts.
            ("opex".to_string(), "Operating expenses".to_string()),
            (
                "depreciation".to_string(),
                "Depreciation & amortization".to_string()
            ),
            ("other".to_string(), "Other income & expense".to_string()),
            ("interest".to_string(), "Interest".to_string()),
            ("tax".to_string(), "Income taxes".to_string()),
        ]
    );
    assert_eq!(
        is_subtotals(&body),
        [
            ("grossProfit".to_string(), "Gross profit".to_string()),
            // EBITDA sits ABOVE the D&A box, so each rung is a running total of
            // everything printed above it.
            ("ebitda".to_string(), "EBITDA".to_string()),
            (
                "operatingIncome".to_string(),
                "Operating income".to_string()
            ),
            (
                "pretaxIncome".to_string(),
                "Income before taxes".to_string()
            ),
        ]
    );

    for (kind, value, what) in [
        ("revenue", 15_000_000, "Revenue"),
        ("cogs", 2_250_000, "Cost of revenue"),
        ("opex", 10_100_000, "Operating expenses"),
        ("depreciation", 600_000, "D&A"),
        // The mixed box is signed: $5,000 of grants against an $8,000
        // settlement is a drag on income, and it says so.
        ("other", -300_000, "Other income & expense"),
        ("interest", 300_000, "Interest"),
        ("tax", 620_000, "Income taxes"),
    ] {
        assert_amounts(&is_box(&body, kind)["total"], value, None, what);
    }
    for (kind, value) in [
        ("grossProfit", 12_750_000),
        ("ebitda", 2_650_000),
        ("operatingIncome", 2_050_000),
        ("pretaxIncome", 1_450_000),
    ] {
        assert_amounts(is_subtotal(&body, kind), value, None, kind);
    }
    assert_amounts(&body["netIncome"], 830_000, None, "Net income");

    // `isgroup:` merges two accounts with no common ancestor onto one line:
    // `hledger … bal 'acct:^(expenses:marketing:ads|expenses:salaries:sales)$'` → $32,000.00
    let growth = is_box(&body, "opex")["groups"]
        .as_array()
        .unwrap()
        .iter()
        .find(|group| group["name"] == "Growth")
        .expect("the tagged Growth line");
    assert_eq!(growth["source"], "tag");
    assert_amounts(&growth["total"], 3_200_000, None, "Growth");
    assert_eq!(
        growth["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["account"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["expenses:marketing:ads", "expenses:salaries:sales"]
    );
}

/// The union merge over the wire: a line present in only one period arrives with
/// a zero (an EMPTY mixed amount) on the other side rather than being dropped.
///
/// ```text
/// bal -b 2026-01-01 -e 2027-01-01 expenses:marketing:events            0
/// bal -b 2025-01-01 -e 2026-01-01 expenses:marketing:events    $4,000.00
/// is  -b 2025-01-01 -e 2026-01-01                       Net:   $-4,300.00
/// ```
#[tokio::test]
async fn incomestatement_grouped_keeps_a_line_that_exists_in_only_one_period() {
    let journal = report_fixture_journal("is-sections.journal");
    let body = body_ok(
        &journal,
        "/api/reports/incomestatement/grouped?from=2026-01-01&to=2026-12-31&value=none",
    )
    .await;
    assert_eq!(
        body["prior"],
        serde_json::json!({"from": "2025-01-01", "to": "2025-12-31"})
    );

    let marketing = is_box(&body, "opex")["groups"]
        .as_array()
        .unwrap()
        .iter()
        .find(|group| group["name"] == "Marketing")
        .expect("a 2025-only line must still be on the page");
    assert_amounts(&marketing["total"], 0, Some(400_000), "Marketing");
    assert_eq!(
        marketing["total"]["current"],
        serde_json::json!({}),
        "a zero column is the EMPTY mixed amount, matching the engine's contract"
    );
    // And the prior column still ties out to hledger's own prior net income —
    // which is precisely what a dropped line would break.
    assert_amounts(&body["netIncome"], 830_000, Some(-430_000), "Net income");
}

/// `value=cost` and `valueIn=` reach the engine, and the response says which
/// basis produced its numbers.
///
/// `hledger -f fixtures/sample.journal is -B -b 2024-07-01 -e 2026-07-09`
/// Net: `$33,859.14, -933,25 EUR` — the at-cost net income that IS the balance
/// sheet's Retained earnings line, and which `bse -B` reports as the same Net.
#[tokio::test]
async fn incomestatement_grouped_honors_value_and_value_in() {
    let journal = sample_journal();
    let at_cost = body_ok(
        &journal,
        "/api/reports/incomestatement/grouped?from=2024-07-01&to=2026-07-08&value=cost&compare=none",
    )
    .await;
    assert_eq!(at_cost["value"], "cost");
    assert_eq!(at_cost["base"], Value::Null);
    assert_eq!(
        wire_ma(&at_cost["netIncome"]["current"]),
        Canon::from([
            ("$".to_string(), canon(3_385_914, 2)),
            ("EUR".to_string(), canon(-93_325, 2)),
        ]),
        "at-cost net income == the grouped balance sheet's Retained earnings"
    );
    assert_eq!(
        wire_ma(&at_cost["netIncome"]["current"]),
        wire_ma(
            &body_ok(
                &journal,
                "/api/reports/balancesheet/grouped?asOf=2026-07-08&value=cost"
            )
            .await["sections"][2]["groups"][2]["total"]
        ),
        "the two statements tie out on the same number"
    );

    let in_eur = body_ok(
        &journal,
        "/api/reports/incomestatement/grouped?from=2026-01-01&to=2026-07-08&valueIn=EUR&compare=none",
    )
    .await;
    assert_eq!(in_eur["base"], "EUR");
    assert_eq!(in_eur["value"], "market");
    assert!(
        wire_ma(&in_eur["netIncome"]["current"]).contains_key("EUR"),
        "valueIn must actually retarget the valuation"
    );
}

/// The new route validates `value` and `compare`, rejecting rather than
/// defaulting. `depth` clips the rows and never the totals.
#[tokio::test]
async fn incomestatement_grouped_validates_value_and_compare() {
    let journal = sample_journal();

    for uri in [
        "/api/reports/incomestatement/grouped?value=fair",
        "/api/reports/incomestatement/grouped?compare=yoy",
        "/api/reports/incomestatement/grouped?compare=",
    ] {
        let (status, _, _) = get_on(&journal, uri).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "GET {uri}");
    }
    let (_, message) =
        get_error(&journal, "/api/reports/incomestatement/grouped?compare=yoy").await;
    assert!(message.contains("previous|none"), "{message}");
    let (_, message) = get_error(&journal, "/api/reports/incomestatement/grouped?value=fair").await;
    assert!(message.contains("market|main|cost|none"), "{message}");

    let (status, _, _) = get_on(&journal, "/api/reports/incomestatement/grouped?depth=deep").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "a depth must be a number");

    // `depth=2` folds every `expenses:x:y` into its `expenses:x` row; the
    // totals, and the slider's max, do not move.
    let full = body_ok(
        &journal,
        "/api/reports/incomestatement/grouped?from=2026-01-01&to=2026-07-08",
    )
    .await;
    let clipped = body_ok(
        &journal,
        "/api/reports/incomestatement/grouped?from=2026-01-01&to=2026-07-08&depth=2",
    )
    .await;
    assert_eq!(full["netIncome"], clipped["netIncome"]);
    assert_eq!(full["maxDepth"], 3);
    assert_eq!(clipped["maxDepth"], 3);
    let rows = |body: &serde_json::Value| -> Vec<(String, String, String)> {
        body["sections"]
            .as_array()
            .expect("sections")
            .iter()
            .flat_map(|section| section["groups"].as_array().expect("groups").clone())
            .filter(|group| group["name"] == "Food")
            .flat_map(|group| group["rows"].as_array().expect("rows").clone())
            .map(|row| {
                (
                    row["kind"].as_str().expect("kind").to_string(),
                    row["label"].as_str().expect("label").to_string(),
                    row["account"].as_str().expect("account").to_string(),
                )
            })
            .collect()
    };
    let row = |kind: &str, label: &str, account: &str| {
        (kind.to_string(), label.to_string(), account.to_string())
    };
    assert_eq!(
        rows(&full),
        [
            row("account", "Groceries", "expenses:food:groceries"),
            row("account", "Restaurants", "expenses:food:restaurants"),
        ]
    );
    assert_eq!(rows(&clipped), [row("account", "Food", "expenses:food")]);
}

/// Interval mode: one column per bucket across `[from, to]`, the first and
/// last clamped, each figure carrying `values` with `current` as their SUM —
/// and no prior comparison anywhere.
#[tokio::test]
async fn incomestatement_grouped_interval_mode_reports_columns_and_their_total() {
    let journal = sample_journal();
    let body = body_ok(
        &journal,
        "/api/reports/incomestatement/grouped?from=2026-01-15&to=2026-07-08&interval=monthly&value=cost",
    )
    .await;

    let buckets = body["buckets"].as_array().expect("buckets array");
    assert_eq!(buckets.len(), 7);
    assert_eq!(
        buckets[0],
        serde_json::json!({"key": "2026-01", "label": "Jan 2026", "from": "2026-01-15", "to": "2026-01-31"})
    );
    assert_eq!(
        buckets[6],
        serde_json::json!({"key": "2026-07", "label": "Jul 2026", "from": "2026-07-01", "to": "2026-07-08"})
    );
    assert!(body["prior"].is_null(), "interval mode never compares");

    let mut figures: Vec<&Value> = vec![&body["netIncome"]];
    for section in body["sections"].as_array().unwrap() {
        figures.push(&section["total"]);
        for group in section["groups"].as_array().unwrap() {
            figures.push(&group["total"]);
            figures.extend(
                group["rows"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|row| &row["amounts"]),
            );
        }
        figures.extend(
            section["trailing"]
                .as_array()
                .unwrap()
                .iter()
                .map(|sub| &sub["total"]),
        );
    }
    for figure in figures {
        let values = figure["values"].as_array().expect("values on every figure");
        assert_eq!(values.len(), 7);
        assert_eq!(
            wire_ma(&figure["current"]),
            sum_wire(values),
            "Total = sum of the columns"
        );
        assert!(
            figure.get("prior").is_none(),
            "no prior key in interval mode"
        );
    }

    // At cost nothing is revalued, so the Total is the whole-range statement's.
    let whole = body_ok(
        &journal,
        "/api/reports/incomestatement/grouped?from=2026-01-15&to=2026-07-08&value=cost&compare=none",
    )
    .await;
    assert_eq!(
        wire_ma(&body["netIncome"]["current"]),
        wire_ma(&whole["netIncome"]["current"])
    );
}

/// `interval=total` IS the statement as it always was — same bytes, no
/// `buckets` key, no `values` anywhere.
#[tokio::test]
async fn incomestatement_grouped_interval_total_is_the_default_statement() {
    let journal = sample_journal();
    let default = body_ok(
        &journal,
        "/api/reports/incomestatement/grouped?from=2026-01-01&to=2026-07-08",
    )
    .await;
    let total = body_ok(
        &journal,
        "/api/reports/incomestatement/grouped?from=2026-01-01&to=2026-07-08&interval=total",
    )
    .await;
    assert_eq!(default, total);
    assert!(default.get("buckets").is_none());
    assert!(default["netIncome"].get("values").is_none());
}

/// Interval mode rejects a comparison it cannot draw, an unknown grain, a
/// backwards range and one with more than `MAX_BUCKETS` columns — while
/// `compare=none` beside an interval is simply what the SPA sends.
#[tokio::test]
async fn incomestatement_grouped_validates_interval() {
    let journal = sample_journal();
    let base = "/api/reports/incomestatement/grouped";
    let (status, message) = get_error(
        &journal,
        &format!("{base}?from=2026-01-01&to=2026-07-08&interval=monthly&compare=previous"),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(message.contains("interval=total"), "{message}");

    let (status, message) = get_error(&journal, &format!("{base}?interval=fortnightly")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(message.contains("total|"), "{message}");

    for uri in [
        format!("{base}?from=2026-07-08&to=2026-01-01&interval=monthly"),
        format!("{base}?from=2020-01-01&to=2026-07-08&interval=daily"),
    ] {
        let (status, _) = get_error(&journal, &uri).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "GET {uri}");
    }

    let (status, _, _) = get_on(
        &journal,
        &format!("{base}?from=2026-01-01&to=2026-07-08&interval=quarterly&compare=none"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
}

/// **The cautionary tale, over HTTP — told in the drawer instead of the status
/// line.** A journal whose `issection:` is misspelt now SERVES the statement and
/// reports the typo as an `account-tag` finding on `/api/diagnostics`.
///
/// This used to be a `400`, on the argument that failing loudly beats serving a
/// statement with a box reading zero. The argument was half right: the user does
/// have to be told. But the `400` told them by taking the entire P&L tab away
/// over one mistyped word in one `account` directive, and left them with no way
/// to see the other nine sections that were fine. The finding says the same
/// sentence, names the same account, and costs nothing.
#[tokio::test]
async fn a_bad_issection_tag_is_a_diagnostic_and_the_statement_still_serves() {
    let text = std::fs::read_to_string(fixtures_dir().join("reports").join("is-sections.journal"))
        .expect("read is-sections.journal")
        .replace("issection: cogs", "issection: cost-of-goods-sold");
    let journal =
        parse_journal(&text, "is-sections-typo.journal").expect("the FILE is still valid");

    // The statement serves, and it is a real statement rather than an empty one.
    let body = body_ok(
        &journal,
        "/api/reports/incomestatement/grouped?from=2026-01-01&to=2026-12-31",
    )
    .await;
    assert!(
        body["sections"]
            .as_array()
            .is_some_and(|sections| !sections.is_empty()),
        "the statement must still render: {body}"
    );

    // The typo is named in the drawer, with the sentence the 400 used to carry.
    let diagnostics = body_ok(&journal, "/api/diagnostics").await;
    let found: Vec<&Value> = diagnostics["diagnostics"]
        .as_array()
        .expect("an array")
        .iter()
        .filter(|d| d["rule"] == "account-tag")
        .collect();
    assert_eq!(found.len(), 1, "{diagnostics}");
    assert_eq!(found[0]["account"], "cogs");
    assert_eq!(found[0]["severity"], "warning");
    assert!(
        found[0].get("txnIndex").is_none(),
        "an account finding has no transaction to anchor to: {}",
        found[0]
    );
    let message = found[0]["message"].as_str().expect("a message");
    for expected in ["cogs", "cost-of-goods-sold", "revenue", "depreciation"] {
        assert!(message.contains(expected), "{message}");
    }

    // Every OTHER report is unaffected — as it always was.
    for uri in [
        "/api/reports/incomestatement",
        "/api/reports/balancesheet/grouped",
        "/api/reports/networth",
    ] {
        let (status, _, _) = get_on(&journal, uri).await;
        assert_eq!(status, StatusCode::OK, "GET {uri}");
    }
}

/// The new route must not disturb the old one, whose bytes are pinned by
/// `fixtures/native/v1/incomestatement.json` and by the hledger golden above.
#[tokio::test]
async fn the_flat_incomestatement_is_unchanged_by_the_grouped_one() {
    let journal = sample_journal();
    let flat = body_ok(
        &journal,
        "/api/reports/incomestatement?from=2026-01-01&to=2026-07-08&depth=2",
    )
    .await;
    assert_eq!(
        flat,
        golden("native/v1", "incomestatement.json"),
        "/api/reports/incomestatement must stay byte-identical to its committed golden"
    );
    // It still answers the flat shape, with no grouped keys leaking in.
    assert!(flat.get("netIncome").is_none());
    assert!(flat.get("multiStep").is_none());
    assert!(flat.get("prior").is_none());
    assert_eq!(flat["sections"].as_array().unwrap().len(), 2);
}

// ===========================================================================
// Cash flow — vs fixtures/golden/cf-monthly.json (per-bucket totals)
// ===========================================================================

/// The statement's Net change in cash, per month, is hledger's `cf` total for
/// that month: both are the change in the cash accounts. And it reconciles:
/// Ending − Beginning cash says the same.
#[tokio::test]
async fn cashflow_matches_cf_monthly_golden() {
    let journal = sample_journal();
    let body = body_ok(
        &journal,
        "/api/reports/cashflow?end=2026-06-30&interval=monthly&count=6&depth=99",
    )
    .await;

    let buckets = bucket_keys(&body);
    assert_eq!(
        buckets,
        [
            "2026-01", "2026-02", "2026-03", "2026-04", "2026-05", "2026-06"
        ]
    );
    assert_eq!(body["reconciles"], true);

    let g = golden("golden", "cf-monthly.json");
    let sub = &g["cbrSubreports"][0][1];
    let net_change = body["netChange"]["values"].as_array().unwrap();
    for (i, bucket) in buckets.iter().enumerate() {
        assert_eq!(
            wire_ma(&net_change[i]),
            sum_golden(&sub["prTotals"]["prrAmounts"][i]),
            "net change in cash, {bucket}"
        );
    }
}

/// A cash-flow response's column keys.
fn bucket_keys(body: &Value) -> Vec<String> {
    body["buckets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| b["key"].as_str().unwrap().to_string())
        .collect()
}

// ===========================================================================
// Net worth — vs fixtures/golden/networth-spot.json (--infer-market-prices)
// ===========================================================================

/// The spot golden is `hledger bal --value=end,$ --infer-market-prices`, so
/// it is net worth shown in $ (`valueIn=$`), which values the gifted GLD and
/// the TSLA short from their costs, as `-X $` does.
#[tokio::test]
async fn networth_matches_networth_spot_golden() {
    let journal = sample_journal();
    let body = body_ok(
        &journal,
        "/api/reports/networth?end=2026-06-30&interval=monthly&count=1&depth=1&valueIn=%24",
    )
    .await;

    let buckets: Vec<&str> = body["buckets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| b.as_str().unwrap())
        .collect();
    assert_eq!(buckets, ["2026-06"]);

    // Net worth always values, so it always says how: in $, inference values
    // every held commodity, so nothing is left unpriced, and TSLA's sale price
    // is the cost the figures lean on.
    assert_eq!(
        body["meta"]["unpriced"],
        serde_json::json!([]),
        "nothing left out"
    );
    assert!(
        body["meta"]["fromCosts"]
            .as_array()
            .expect("fromCosts list")
            .iter()
            .any(|used| used["commodity"] == "TSLA"),
        "TSLA's sale price is named: {}",
        body["meta"]
    );

    let g = golden("golden", "networth-spot.json");

    // Group golden leaf rows by root account.
    let mut by_root: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    for row in g[0].as_array().expect("bal rows") {
        let account = row[0].as_str().expect("row account");
        let root = account.split(':').next().unwrap().to_string();
        for amount in row[3].as_array().expect("row amounts") {
            by_root
                .entry(root.clone())
                .or_default()
                .push(amount.clone());
        }
    }

    let my_row = |root: &str| -> Canon {
        let row = body["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["account"] == root)
            .unwrap_or_else(|| panic!("net-worth row {root} exists"));
        wire_ma(&row["values"][0])
    };

    for (root, amounts) in &by_root {
        assert_eq!(
            my_row(root),
            sum_golden(&Value::Array(amounts.clone())),
            "valued net worth for {root}"
        );
    }

    let golden_total = g[1].as_array().expect("total amounts").clone();
    assert_eq!(
        wire_ma(&body["totals"][0]),
        sum_golden(&Value::Array(golden_total)),
        "net worth total"
    );
}

/// Market value, the default, reads a holding's purchase price where it has
/// no `P` line. `hledger -f fixtures/sample.journal bal type:AL -V
/// --infer-market-prices -e 2026-07-01` leaves the gifted `5.0 GLD` and the
/// `-2.0 TSLA` short as share counts; market value values them from their
/// costs, which on the sample puts everything in dollars, as `hledger -f
/// fixtures/sample.journal bal type:AL -X $ --infer-market-prices -e
/// 2026-07-01 -c '$1,000.0000'` does: `$212,671.2250`. Each cost is named.
#[tokio::test]
async fn networth_market_value_reads_purchase_prices_where_there_is_no_p_line() {
    let journal = sample_journal();
    let body = body_ok(
        &journal,
        "/api/reports/networth?end=2026-06-30&interval=monthly&count=1&depth=1",
    )
    .await;
    assert_eq!(
        wire_ma(&body["totals"][0]),
        Canon::from([("$".to_string(), canon(212_671_225, 3))])
    );
    assert_eq!(body["meta"]["unpriced"], serde_json::json!([]));
    let named: Vec<(&str, &str)> = body["meta"]["fromCosts"]
        .as_array()
        .expect("fromCosts")
        .iter()
        .map(|cost| {
            (
                cost["commodity"].as_str().expect("commodity"),
                cost["target"].as_str().expect("target"),
            )
        })
        .collect();
    for expected in [("GLD", "$"), ("TSLA", "$")] {
        assert!(named.contains(&expected), "{expected:?} in {named:?}");
    }
}

/// The `depth` query param surfaces valued sub-account rows (e.g. cost-priced
/// `assets:broker:taxable:aapl`).
#[tokio::test]
async fn networth_depth_surfaces_valued_sub_accounts() {
    let journal = sample_journal();
    let body = body_ok(
        &journal,
        "/api/reports/networth?end=2026-06-30&interval=monthly&count=1&depth=5",
    )
    .await;

    let g = golden("golden", "networth-d5.json");
    let aapl = g[0]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row[0] == "assets:broker:taxable:aapl")
        .expect("golden has the aapl leaf");

    let row = body["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["account"] == "assets:broker:taxable:aapl")
        .expect("depth-5 output has the aapl sub-account");
    assert_eq!(wire_ma(&row["values"][0]), sum_golden(&aapl[3]));
}

/// Every net-worth row names its balance-sheet side, by declared type: the
/// chart above the table stacks assets up and liabilities down from it.
#[tokio::test]
async fn networth_rows_carry_their_balance_sheet_side() {
    let journal = sample_journal();
    let body = body_ok(
        &journal,
        "/api/reports/networth?end=2026-06-30&interval=monthly&count=2&depth=2",
    )
    .await;
    let kinds: BTreeMap<&str, &str> = body["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            (
                row["account"].as_str().unwrap(),
                row["kind"]
                    .as_str()
                    .expect("every net-worth row has a kind"),
            )
        })
        .collect();
    assert_eq!(kinds.get("assets"), Some(&"asset"));
    assert_eq!(kinds.get("assets:bank"), Some(&"asset"));
    assert_eq!(kinds.get("liabilities"), Some(&"liability"));
    assert_eq!(kinds.get("liabilities:cc"), Some(&"liability"));
    assert!(
        kinds
            .values()
            .all(|kind| ["asset", "liability", "mixed"].contains(kind)),
        "{kinds:?}"
    );
}

/// From/to cash flow: buckets cover the range, the first clamped to `from`.
/// Every whole month's net change matches hledger's, every line's Total is
/// the sum of its months, and so is net change's.
#[tokio::test]
async fn cashflow_from_to_covers_the_range_with_totals() {
    let journal = sample_journal();
    let body = body_ok(
        &journal,
        "/api/reports/cashflow?from=2026-01-15&to=2026-06-30&interval=monthly&depth=99",
    )
    .await;
    let buckets = bucket_keys(&body);
    assert_eq!(
        buckets,
        [
            "2026-01", "2026-02", "2026-03", "2026-04", "2026-05", "2026-06"
        ]
    );
    assert_eq!(body["buckets"][0]["from"], "2026-01-15");

    // February..June are whole months, so hledger's cf-monthly golden holds.
    let g = golden("golden", "cf-monthly.json");
    let sub = &g["cbrSubreports"][0][1];
    let net_change = body["netChange"]["values"].as_array().unwrap();
    for i in 1..buckets.len() {
        assert_eq!(
            wire_ma(&net_change[i]),
            sum_golden(&sub["prTotals"]["prrAmounts"][i]),
            "net change in cash, {}",
            buckets[i]
        );
    }

    for section in body["sections"].as_array().unwrap() {
        for line in section["lines"].as_array().unwrap() {
            assert_eq!(
                wire_ma(&line["total"]["total"]),
                sum_wire(line["total"]["values"].as_array().unwrap()),
                "{} total = sum of its months",
                line["name"]
            );
        }
    }
    assert_eq!(wire_ma(&body["netChange"]["total"]), sum_wire(net_change));
}

/// The legacy `end`/`count` window still works, and is the same report as the
/// from/to range naming the same dates.
#[tokio::test]
async fn cashflow_legacy_end_count_equals_the_matching_range() {
    let journal = sample_journal();
    let legacy = body_ok(
        &journal,
        "/api/reports/cashflow?end=2026-06-30&interval=monthly&count=6&depth=2",
    )
    .await;
    let range = body_ok(
        &journal,
        "/api/reports/cashflow?from=2026-01-01&to=2026-06-30&interval=monthly&depth=2",
    )
    .await;
    assert_eq!(legacy, range);
    assert_eq!(legacy["reconciles"], true);
}

/// `interval=total` is ONE column over the whole range — equal to the Total
/// column of the monthly report over the same dates, line by line.
#[tokio::test]
async fn cashflow_interval_total_is_one_column_over_the_range() {
    let journal = sample_journal();
    let total = body_ok(
        &journal,
        "/api/reports/cashflow?from=2026-01-01&to=2026-06-30&interval=total&depth=2",
    )
    .await;
    let monthly = body_ok(
        &journal,
        "/api/reports/cashflow?from=2026-01-01&to=2026-06-30&interval=monthly&depth=2",
    )
    .await;
    assert_eq!(bucket_keys(&total), ["2026-01-01..2026-06-30"]);
    for figure in ["netIncome", "netChange", "beginningCash", "endingCash"] {
        assert_eq!(
            wire_ma(&total[figure]["values"][0]),
            wire_ma(&monthly[figure]["total"]),
            "{figure}"
        );
    }
    for (section, twin) in total["sections"]
        .as_array()
        .unwrap()
        .iter()
        .zip(monthly["sections"].as_array().unwrap())
    {
        for line in section["lines"].as_array().unwrap() {
            let other = twin["lines"]
                .as_array()
                .unwrap()
                .iter()
                .find(|l| l["name"] == line["name"])
                .expect("same lines");
            assert_eq!(
                wire_ma(&line["total"]["total"]),
                wire_ma(&other["total"]["total"])
            );
        }
    }
}

/// Every mixed or malformed window is a 400: the two window styles together,
/// a `to` with no `from`, a backwards range, `total` on the legacy window, a
/// range needing more than `MAX_BUCKETS` columns, and a malformed `from`.
#[tokio::test]
async fn cashflow_validates_the_window() {
    let journal = sample_journal();
    for uri in [
        "/api/reports/cashflow?from=2026-01-01&count=6",
        "/api/reports/cashflow?from=2026-01-01&end=2026-06-30",
        "/api/reports/cashflow?to=2026-06-30",
        "/api/reports/cashflow?from=2026-06-30&to=2026-01-01",
        "/api/reports/cashflow?interval=total",
        "/api/reports/cashflow?from=2020-01-01&to=2026-06-30&interval=daily",
        "/api/reports/cashflow?from=2026-1-1x",
    ] {
        let (status, _) = get_error(&journal, uri).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "GET {uri}");
    }
}

/// Net worth is a column of snapshots: it never carries a Total.
#[tokio::test]
async fn networth_carries_no_totals() {
    let journal = sample_journal();
    let body = body_ok(
        &journal,
        "/api/reports/networth?end=2026-06-30&interval=monthly&count=3&depth=2",
    )
    .await;
    assert!(body.get("grandTotal").is_none());
    assert!(
        body["rows"]
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row.get("total").is_none())
    );
}

// ===========================================================================
// Budget — vs fixtures/budget/basic.budget.json (full cell parity)
// ===========================================================================

/// Assert one of our JSON cells against a golden `[actual, goal|null]` pair.
fn assert_budget_cell(label: &str, cell: &Value, golden_actual: &Value, golden_goal: &Value) {
    assert_eq!(
        wire_ma(&cell["actual"]),
        sum_golden(golden_actual),
        "{label} actual"
    );
    match (cell["goal"].is_null(), golden_goal.is_null()) {
        (true, true) => {}
        (false, false) => {
            assert_eq!(
                wire_ma(&cell["goal"]),
                sum_golden(golden_goal),
                "{label} goal"
            );
        }
        (ours_null, golden_null) => panic!(
            "{label} goal presence mismatch: ours_null={ours_null} golden_null={golden_null}"
        ),
    }
}

#[tokio::test]
async fn budget_matches_basic_golden() {
    let journal = budget_fixture_journal("basic.journal");
    // -b 2026-01-01 -e 2026-03-01 ≙ 2 monthly buckets ending 2026-02-28.
    let body = body_ok(
        &journal,
        "/api/budget?end=2026-02-28&interval=monthly&count=2",
    )
    .await;

    let buckets: Vec<&str> = body["buckets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| b.as_str().unwrap())
        .collect();
    assert_eq!(buckets, ["2026-01", "2026-02"]);

    let g = golden("budget", "basic.budget.json");

    // Full row-name set must match (parents, leaves, and <unbudgeted>).
    let mut ours: Vec<String> = body["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["account"].as_str().unwrap().to_string())
        .collect();
    let mut theirs: Vec<String> = g["prRows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["prrName"].as_str().unwrap().to_string())
        .collect();
    ours.sort();
    theirs.sort();
    assert_eq!(ours, theirs, "budget row account set");

    let my_row = |account: &str| -> Value {
        body["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["account"] == account)
            .unwrap_or_else(|| panic!("budget row {account} exists"))
            .clone()
    };

    for grow in g["prRows"].as_array().unwrap() {
        let name = grow["prrName"].as_str().unwrap();
        let row = my_row(name);
        for (i, bucket) in buckets.iter().enumerate() {
            let gcell = &grow["prrAmounts"][i];
            assert_budget_cell(
                &format!("row {name} bucket {bucket}"),
                &row["cells"][i],
                &gcell[0],
                &gcell[1],
            );
        }
    }

    // Totals row.
    for (i, bucket) in buckets.iter().enumerate() {
        let gcell = &g["prTotals"]["prrAmounts"][i];
        assert_budget_cell(
            &format!("totals bucket {bucket}"),
            &body["totals"][i],
            &gcell[0],
            &gcell[1],
        );
    }

    // A concrete tie to the committed golden numbers (see basic.budget.txt):
    // expenses:food actual/goal are $352/$400 (Jan) and $390/$400 (Feb).
    let food = my_row("expenses:food");
    assert_eq!(
        wire_ma(&food["cells"][0]["actual"]),
        Canon::from([("$".into(), (352, 0))])
    );
    assert_eq!(
        wire_ma(&food["cells"][0]["goal"]),
        Canon::from([("$".into(), (400, 0))])
    );
    assert_eq!(
        wire_ma(&food["cells"][1]["actual"]),
        Canon::from([("$".into(), (390, 0))])
    );
    // <unbudgeted> carries the cash legs with a null goal.
    let unbudgeted = my_row("<unbudgeted>");
    assert_eq!(
        wire_ma(&unbudgeted["cells"][0]["actual"]),
        Canon::from([("$".into(), (-375, 0))])
    );
    assert!(unbudgeted["cells"][0]["goal"].is_null());
}

// ===========================================================================
// Insights dashboard — reconciled against the income-statement + net-worth
// endpoints for the same split sub-ranges (no new goldens needed).
// ===========================================================================

#[tokio::test]
async fn insights_reconciles_with_income_statement_and_networth() {
    let journal = sample_journal();
    // 24-month, month-aligned span → a clean 12/12 calendar split at 2025-06-30.
    let ins = body_ok(&journal, "/api/insights?start=2024-07-01&end=2026-06-30").await;

    assert_eq!(ins["period"]["start"], "2024-07-01");
    assert_eq!(ins["period"]["mid"], "2025-06-30");
    assert_eq!(ins["period"]["currStart"], "2025-07-01");
    assert_eq!(ins["period"]["end"], "2026-06-30");
    assert_eq!(ins["base"], "$");

    // Revenue / expenses for each period must equal the income statement over the
    // corresponding half (section totals are depth-independent).
    let is_curr = body_ok(
        &journal,
        "/api/reports/incomestatement?from=2025-07-01&to=2026-06-30&depth=1",
    )
    .await;
    assert_eq!(
        wire_ma(&ins["revenue"]["current"]),
        wire_ma(&section(&is_curr, "Revenues")["total"]),
        "revenue current == income-statement Revenues (current half)"
    );
    assert_eq!(
        wire_ma(&ins["expenses"]["current"]),
        wire_ma(&section(&is_curr, "Expenses")["total"]),
        "expenses current == income-statement Expenses (current half)"
    );

    let is_prev = body_ok(
        &journal,
        "/api/reports/incomestatement?from=2024-07-01&to=2025-06-30&depth=1",
    )
    .await;
    assert_eq!(
        wire_ma(&ins["revenue"]["previous"]),
        wire_ma(&section(&is_prev, "Revenues")["total"]),
        "revenue previous == income-statement Revenues (previous half)"
    );
    assert_eq!(
        wire_ma(&ins["expenses"]["previous"]),
        wire_ma(&section(&is_prev, "Expenses")["total"]),
        "expenses previous == income-statement Expenses (previous half)"
    );

    // Net worth at the current period end must equal the net-worth report's
    // single-bucket total as of the same date, shown in the dashboard's base.
    let nw = body_ok(
        &journal,
        "/api/reports/networth?end=2026-06-30&interval=monthly&count=1&depth=1&valueIn=%24",
    )
    .await;
    assert_eq!(
        wire_ma(&ins["netWorth"]["current"]),
        wire_ma(&nw["totals"][0]),
        "net worth current == net-worth report total at end"
    );
    // Market value, net worth's default, reads a purchase price for what has
    // no `P` line, which on the sample puts everything in dollars: the same
    // figure again.
    let market = body_ok(
        &journal,
        "/api/reports/networth?end=2026-06-30&interval=monthly&count=1&depth=1",
    )
    .await;
    assert_eq!(
        wire_ma(&ins["netWorth"]["current"]),
        wire_ma(&market["totals"][0]),
        "net worth current == net-worth report's market value at end"
    );

    // Structural checks on the remaining boxes.
    assert_eq!(ins["costOfLiving"]["monthsCurrent"], 12);
    assert_eq!(ins["costOfLiving"]["monthsPrevious"], 12);
    assert!(
        ins["investment"]["current"].is_object(),
        "investment box present"
    );
    assert!(
        ins["cashBalance"]["current"].is_object(),
        "cash box present"
    );

    // List boxes (7–10) are present; the 24-month sample has expense changes and
    // large transactions to surface.
    assert!(
        ins["topTxns"]
            .as_array()
            .is_some_and(|rows| !rows.is_empty()),
        "top transactions present"
    );
    assert!(ins["expenseChanges"].is_array(), "expense changes present");
    assert!(ins["revenueChanges"].is_array(), "revenue changes present");
    assert!(ins["movers"].is_array(), "movers present");
}

/// The cost-of-living exclusion list is honoured: excluding every expense root
/// zeroes the cost-of-living totals while leaving the raw expenses box intact.
#[tokio::test]
async fn insights_cost_exclude_param_drops_expenses() {
    let journal = sample_journal();
    let ins = body_ok(
        &journal,
        "/api/insights?start=2024-07-01&end=2026-06-30&exclude=expenses",
    )
    .await;
    assert_eq!(
        ins["costOfLiving"]["currentTotal"],
        serde_json::json!({}),
        "excluding the whole `expenses` root zeroes cost of living"
    );
    assert!(
        ins["expenses"]["current"]
            .as_object()
            .is_some_and(|m| !m.is_empty()),
        "the Expenses box still reflects real spending"
    );
}

/// Box 11 over `fixtures/insights/top-payees.journal` (its header lists the
/// expected rows): card payments, the paycheck, depreciation and — by default —
/// taxes never appear; mortgage interest does; a refund nets; `COSTCO` joins
/// `Costco`; a new payee has no previous.
#[tokio::test]
async fn insights_top_payees_rank_current_spending_by_payee() {
    let path = fixtures_dir().join("insights").join("top-payees.journal");
    let text = std::fs::read_to_string(&path).expect("top-payees.journal readable");
    let journal = parse_journal(&text, &path.to_string_lossy()).expect("top-payees.journal parses");

    let ins = body_ok(&journal, "/api/insights?start=2025-01-01&end=2025-12-31").await;
    assert_eq!(ins["period"]["currStart"], "2025-07-01");
    let rows = ins["topPayees"].as_array().expect("topPayees is an array");
    let summary: Vec<(&str, f64, Option<f64>)> = rows
        .iter()
        .map(|row| {
            (
                row["payee"].as_str().expect("payee"),
                wire_dec(&row["current"]),
                (!row["previous"].is_null()).then(|| wire_dec(&row["previous"])),
            )
        })
        .collect();
    assert_eq!(
        summary,
        [
            ("Wells Fargo", 880.0, Some(900.0)),
            ("Costco", 740.0, Some(500.0)),
            ("Whole Foods", 400.0, Some(150.0)),
            ("Hardware Store", 75.0, None),
            ("Cafe Roma", 60.0, None),
        ]
    );
    // Costco (COSTCO included): +$240 on $500.
    assert_eq!(wire_dec(&rows[1]["delta"]), 240.0);
    assert_eq!(rows[1]["pct"], 48.0);
    // A new payee: nothing to compare against, so no delta and no percent.
    assert!(rows[3]["delta"].is_null() && rows[3]["pct"].is_null());

    // `exclude=` turns the tax exclusion off: the IRS tops the list.
    let all = body_ok(
        &journal,
        "/api/insights?start=2025-01-01&end=2025-12-31&exclude=",
    )
    .await;
    assert_eq!(all["topPayees"][0]["payee"], "IRS");
    assert_eq!(wire_dec(&all["topPayees"][0]["current"]), 2500.0);
    assert!(
        all["topPayees"]
            .as_array()
            .expect("array")
            .iter()
            .all(|row| row["payee"] != "Chase"
                && row["payee"] != "Acme Corp"
                && row["payee"] != "Car depreciation"),
        "card payments, the paycheck and depreciation never appear"
    );
}

// ===========================================================================
// Subscriptions — the detector's own fixture, over HTTP
// ===========================================================================

#[tokio::test]
async fn subscriptions_endpoint_reports_monthly_and_annual_charges() {
    let path = fixtures_dir().join("subscriptions").join("basic.journal");
    let text = std::fs::read_to_string(&path).expect("basic.journal readable");
    let journal = parse_journal(&text, &path.to_string_lossy()).expect("basic.journal parses");

    let body = body_ok(&journal, "/api/subscriptions?asOf=2026-06-30").await;
    assert_eq!(body["asOf"], "2026-06-30");
    assert_eq!(body["lookbackStart"], "2024-06-30");

    let names = |key: &str| -> Vec<String> {
        body[key]
            .as_array()
            .unwrap_or_else(|| panic!("{key} is an array"))
            .iter()
            .map(|row| row["payee"].as_str().expect("payee").to_string())
            .collect()
    };
    assert_eq!(
        names("monthly"),
        ["Twilio", "Netflix", "Spotify", "Apple", "Backblaze"]
    );
    assert_eq!(names("annual"), ["State Farm", "Hover"]);
    // Cancelled charges are retired: Hulu stopped billing a card that stayed
    // current, so its silence is real rather than a missing import.
    assert!(!names("monthly").contains(&"Hulu".to_string()));
    // Hand-tagged entries are flagged so the UI can tell them apart, and
    // `subscription:false` keeps Dropbox off despite being detectable.
    let twilio = &body["monthly"][0];
    assert_eq!(twilio["payee"], "Twilio");
    assert_eq!(twilio["manual"], true);
    assert_eq!(body["monthly"][1]["manual"], false);
    assert!(!names("monthly").contains(&"Dropbox".to_string()));

    // Netflix: $15.99/mo → $191.88/yr, with its next charge projected forward.
    let netflix = body["monthly"]
        .as_array()
        .expect("monthly array")
        .iter()
        .find(|row| row["payee"] == "Netflix")
        .expect("Netflix present");
    assert_eq!(netflix["cadence"], "monthly");
    assert_eq!(netflix["typicalAmount"]["mantissa"], "1599");
    assert_eq!(netflix["annualizedCost"]["mantissa"], "19188");
    assert_eq!(netflix["occurrences"], 18);
    assert_eq!(netflix["nextExpected"], "2026-07-15");
}

/// The endpoint applies the default description exclusions (mortgage), and the
/// list is overridable per request.
#[tokio::test]
async fn subscriptions_exclude_mortgage_by_default() {
    let path = fixtures_dir().join("subscriptions").join("basic.journal");
    let text = std::fs::read_to_string(&path).expect("basic.journal readable");
    let journal = parse_journal(&text, &path.to_string_lossy()).expect("basic.journal parses");

    let has_mortgage = |body: &Value| {
        body["monthly"]
            .as_array()
            .expect("monthly array")
            .iter()
            .any(|row| row["payee"] == "Wells Fargo")
    };

    let default = body_ok(&journal, "/api/subscriptions?asOf=2026-06-30").await;
    assert!(!has_mortgage(&default), "mortgage excluded by default");

    // An explicitly empty list excludes nothing, so it comes back.
    let unfiltered = body_ok(&journal, "/api/subscriptions?asOf=2026-06-30&excludeDesc=").await;
    assert!(has_mortgage(&unfiltered));

    // A caller-supplied list replaces the default, so mortgage returns while the
    // named payee drops out instead.
    let custom = body_ok(
        &journal,
        "/api/subscriptions?asOf=2026-06-30&excludeDesc=netflix",
    )
    .await;
    assert!(has_mortgage(&custom));
    assert!(
        !custom["monthly"]
            .as_array()
            .expect("monthly array")
            .iter()
            .any(|row| row["payee"] == "Netflix"),
    );
}

/// The detection thresholds are query-tunable, not baked in.
#[tokio::test]
async fn subscriptions_thresholds_are_tunable() {
    let path = fixtures_dir().join("subscriptions").join("basic.journal");
    let text = std::fs::read_to_string(&path).expect("basic.journal readable");
    let journal = parse_journal(&text, &path.to_string_lossy()).expect("basic.journal parses");

    // The gym has only 4 charges — invisible by default, surfaced at minMonthly=4.
    let strict = body_ok(&journal, "/api/subscriptions?asOf=2026-06-30").await;
    let relaxed = body_ok(&journal, "/api/subscriptions?asOf=2026-06-30&minMonthly=4").await;
    let has_gym = |body: &Value| {
        body["monthly"]
            .as_array()
            .expect("monthly array")
            .iter()
            .any(|row| row["payee"] == "Gold's Gym")
    };
    assert!(!has_gym(&strict));
    assert!(has_gym(&relaxed));
}

// ===========================================================================
// Cross-cutting: defaults, bad params, CORS
// ===========================================================================

/// Every report endpoint answers a no-query (all-defaults) request with 200.
#[tokio::test]
async fn default_params_return_ok() {
    let journal = sample_journal();
    for uri in [
        "/api/reports/balancesheet",
        "/api/reports/balancesheet/grouped",
        "/api/reports/incomestatement",
        "/api/reports/incomestatement/grouped",
        "/api/reports/cashflow",
        "/api/reports/networth",
        "/api/insights",
        "/api/saas",
        "/api/subscriptions",
        "/api/budget",
    ] {
        let (status, _, _) = get_on(&journal, uri).await;
        assert_eq!(status, StatusCode::OK, "GET {uri} (no query) should be 200");
    }
}

/// An unrecognized `interval` is a client error (400), not a panic.
#[tokio::test]
async fn bad_interval_is_400() {
    let journal = sample_journal();
    let (status, _, _) = get_on(&journal, "/api/reports/cashflow?interval=fortnightly").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // A non-numeric depth is rejected by the query extractor, also 400.
    let (status, _, _) = get_on(&journal, "/api/reports/balancesheet?depth=lots").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

/// Every endpoint that takes `count`. All four reached `Vec::with_capacity(n)`
/// with an unclamped user `usize`; `/api/budget` additionally indexed
/// `buckets[0]`.
const COUNT_ENDPOINTS: [&str; 4] = [
    "/api/budget",
    "/api/reports/cashflow",
    "/api/reports/networth",
    "/api/holdings/series",
];

/// SEC-2: an out-of-range `count` is a client error (400) with a clear message —
/// NOT a panic, and not a silently clamped report that would render a
/// plausible-looking chart nobody asked for.
///
/// `count=0` used to panic `index out of bounds` in `budget_report`;
/// `count=18446744073709551615` used to panic `capacity overflow` in
/// `last_n_buckets` on all four. Both returned a 500 once `CatchPanicLayer` was
/// installed; neither should reach a panic at all.
#[tokio::test]
async fn out_of_range_count_is_400_on_every_endpoint() {
    let journal = sample_journal();
    for endpoint in COUNT_ENDPOINTS {
        for count in ["0", "1201", "18446744073709551615"] {
            let uri = format!("{endpoint}?count={count}");
            let (status, _, _) = get_on(&journal, &uri).await;
            assert_eq!(
                status,
                StatusCode::BAD_REQUEST,
                "GET {uri} must be a 400, not a panic or a clamped report"
            );
        }
        // Negative and non-numeric counts are rejected by the query extractor.
        for count in ["-1", "lots"] {
            let uri = format!("{endpoint}?count={count}");
            let (status, _, _) = get_on(&journal, &uri).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "GET {uri} must be a 400");
        }
    }
}

/// The boundaries of the accepted range still serve a real report, so the
/// validation rejects only what is genuinely out of range.
#[tokio::test]
async fn in_range_count_is_accepted_on_every_endpoint() {
    let journal = sample_journal();
    for endpoint in COUNT_ENDPOINTS {
        for count in ["1", "12", "1200"] {
            let uri = format!("{endpoint}?count={count}");
            let (status, _, _) = get_on(&journal, &uri).await;
            assert_eq!(status, StatusCode::OK, "GET {uri} must still be a 200");
        }
    }
}

/// `count` is optional: omitting it keeps the documented default rather than
/// tripping the new range check.
#[tokio::test]
async fn absent_count_still_uses_the_default() {
    let journal = sample_journal();
    for endpoint in COUNT_ENDPOINTS {
        let (status, _, _) = get_on(&journal, endpoint).await;
        assert_eq!(status, StatusCode::OK, "GET {endpoint} must be a 200");
    }
    // The default is 12 buckets, so an explicit 12 matches an omitted count.
    assert_eq!(
        body_ok(&journal, "/api/budget").await,
        body_ok(&journal, "/api/budget?count=12").await
    );
}

// ---- RPT-4: query-param date validation ----

/// EVERY (endpoint, date parameter) pair in the native report API.
///
/// RPT-4's point is how BROAD the silent failure was: each of these fed an
/// unvalidated caller string straight into the engine's lexical `&str` date
/// comparisons, where a malformed value cannot fail — it just sorts somewhere
/// wrong and the report comes back plausible-looking with a `200`.
const DATE_PARAMS: [(&str, &str); 18] = [
    ("/api/reports/balancesheet", "asOf"),
    ("/api/reports/balancesheet/grouped", "asOf"),
    ("/api/reports/incomestatement", "from"),
    ("/api/reports/incomestatement", "to"),
    ("/api/reports/incomestatement/grouped", "from"),
    ("/api/reports/incomestatement/grouped", "to"),
    ("/api/reports/cashflow", "end"),
    ("/api/reports/networth", "end"),
    ("/api/budget", "end"),
    ("/api/insights", "start"),
    ("/api/insights", "end"),
    ("/api/saas", "start"),
    ("/api/saas", "end"),
    ("/api/saas", "asOf"),
    ("/api/subscriptions", "asOf"),
    ("/api/holdings", "asOf"),
    ("/api/holdings", "gainSince"),
    ("/api/holdings/series", "asOf"),
];

/// RPT-4: a malformed date is a client error on every endpoint and every date
/// param, with a message that names the param and echoes the value.
///
/// The listed values are the realistic ones: a typo (`2026-7-1x`), a
/// paste-gone-wrong (`garbage`), a date that is shaped right but does not exist
/// (`2026-02-30`, `2026-13-01`), a two-digit year, and a truncated date. hledger
/// rejects all six.
#[tokio::test]
async fn malformed_date_is_400_on_every_endpoint_and_param() {
    let journal = sample_journal();
    for (endpoint, param) in DATE_PARAMS {
        for value in [
            "2026-7-1x",
            "garbage",
            "2026-02-30",
            "2026-13-01",
            "26-07-01",
            "2026-07",
        ] {
            let uri = format!("{endpoint}?{param}={value}");
            let (status, message) = get_error(&journal, &uri).await;
            assert_eq!(
                status,
                StatusCode::BAD_REQUEST,
                "GET {uri} must be a 400, not a plausible-looking report"
            );
            assert!(
                message.contains(param) && message.contains(value),
                "GET {uri} should say which param and value it rejected, got {message:?}"
            );
        }
    }
}

/// RPT-4: an EXPLICIT empty date is rejected too — it used to sort below every
/// real date and serve an empty report with a `200` (`?asOf=` returned
/// `grandTotal: {}`). The one exception is `gainSince`, whose empty value is its
/// documented "all-time gain" sentinel.
#[tokio::test]
async fn empty_date_is_400_except_the_gain_since_sentinel() {
    let journal = sample_journal();
    for (endpoint, param) in DATE_PARAMS {
        let uri = format!("{endpoint}?{param}=");
        let (status, _) = get_error(&journal, &uri).await;
        let expected = if param == "gainSince" {
            StatusCode::OK
        } else {
            StatusCode::BAD_REQUEST
        };
        assert_eq!(status, expected, "GET {uri}");
    }
    // The sentinel means "all-time", i.e. exactly the same report as omitting it.
    assert_eq!(
        body_ok(&journal, "/api/holdings?gainSince=").await,
        body_ok(&journal, "/api/holdings").await
    );
}

/// RPT-4: the unpadded and `/`- or `.`-separated spellings that `hledger 1.52`
/// accepts for `-b`/`-e` are accepted here too, and normalize to the ISO date —
/// so a URL answer agrees with `hledger -e <the same date>`, and a date that is
/// legal inside a journal is legal in a query string.
#[tokio::test]
async fn hledger_date_spellings_normalize_to_the_iso_date() {
    let journal = sample_journal();
    for (endpoint, param) in DATE_PARAMS {
        // Without a `from`, this report starts on Jan 1 of the current year,
        // which is after June 2026 from 2027 on.
        let endpoint = if (endpoint, param) == ("/api/reports/incomestatement/grouped", "to") {
            format!("{endpoint}?from=2026-01-01&{param}")
        } else {
            format!("{endpoint}?{param}")
        };
        let iso = body_ok(&journal, &format!("{endpoint}=2026-06-30")).await;
        for spelling in ["2026-6-30", "2026/6/30", "2026.6.30", "2026/06/30"] {
            let uri = format!("{endpoint}={spelling}");
            assert_eq!(
                body_ok(&journal, &uri).await,
                iso,
                "GET {uri} must equal the 2026-06-30 report"
            );
        }
    }
}

/// RPT-4, with the finding's own numbers. `?asOf=2026-7-1` is a date hledger
/// accepts; it used to serve the ALL-TIME grand total (`-$269,268.36`) with a
/// `200` because `"2026-7-1"` sorts above every real 2026 date.
///
/// This endpoint takes no `value` parameter — it is the flat, UNVALUED
/// hledger-parity shape — so `grandTotal` is `hledger bs`'s Net with no `-V` or
/// `-B`, and its `$` component is legitimately NEGATIVE: the house sits in the
/// assets as `1.0 HOME` while the mortgage against it is `$336,000.00` of real
/// dollars. Unvalued, those two do not meet. `bs -V` nets them to a healthy
/// `$209,941.70`; this figure is not a net worth and is not read as one.
///
/// ```text
/// $ hledger -f fixtures/sample.journal bs -e 2026-07-02   (i.e. asOf 2026-07-01)
///   Net:  $-268,783.83, 19.5000 AAPL, 566,75 EUR, 5.0 GLD, 1.0 HOME, -2.0 TSLA, 17.0 VTI
/// $ hledger -f fixtures/sample.journal bs -e 2027-01-01   (i.e. asOf 2026-12-31)
///   Net:  $-269,268.36, 19.5000 AAPL, 566,75 EUR, 5.0 GLD, 1.0 HOME, -2.0 TSLA, 17.0 VTI
/// ```
/// The $484.53 between them is the July visa activity ($412.80 of flights,
/// $56.24 of groceries and $15.49 of Netflix) — the same gap the earlier figures had, so the
/// test still separates "the date I asked for" from "everything".
#[tokio::test]
async fn hand_typed_as_of_no_longer_serves_the_all_time_total() {
    let journal = sample_journal();
    let hand_typed = body_ok(&journal, "/api/reports/balancesheet?asOf=2026-7-1").await;
    let padded = body_ok(&journal, "/api/reports/balancesheet?asOf=2026-07-01").await;
    assert_eq!(hand_typed, padded);
    assert_eq!(
        wire_ma(&hand_typed["grandTotal"])["$"],
        canon(-26_878_383, 2),
        "asOf=2026-7-1 must be the 2026-07-01 total, -$268,783.83"
    );
    assert_eq!(
        wire_ma(
            &body_ok(&journal, "/api/reports/balancesheet?asOf=2026-12-31").await["grandTotal"]
        )["$"],
        canon(-26_926_836, 2),
        "the all-time total is a DIFFERENT number, -$269,268.36 — the one the bug served"
    );
}

/// RPT-4: a garbage `end` used to grow a `2026-00` bucket (from a `"7-"` month
/// slice) whose `bucket_end` of `2026-00-00` sorts below every real date, so the
/// trailing column of every period report was silently wrong.
#[tokio::test]
async fn malformed_end_no_longer_produces_a_garbage_bucket() {
    let journal = sample_journal();
    for endpoint in [
        "/api/reports/cashflow",
        "/api/reports/networth",
        "/api/budget",
    ] {
        let uri = format!("{endpoint}?end=2026-7-1&count=3");
        let body = body_ok(&journal, &uri).await;
        // The cash-flow statement's buckets are spans; the period reports'
        // are bare keys.
        let buckets: Vec<String> = body["buckets"]
            .as_array()
            .unwrap()
            .iter()
            .map(|b| b.get("key").unwrap_or(b).as_str().unwrap().to_string())
            .collect();
        assert_eq!(
            buckets,
            ["2026-05", "2026-06", "2026-07"],
            "GET {uri} must bucket by the real date, not 2026-00"
        );
    }
}

/// RPT-4 (related): `changeMin` used to swallow anything `Dec::parse` rejected
/// and quietly substitute the $10.00 default, silently widening the "biggest
/// change" list the caller asked to narrow.
#[tokio::test]
async fn unparseable_change_min_is_400() {
    let journal = sample_journal();
    for value in ["zzz", "1-2", "$10"] {
        let uri = format!("/api/insights?changeMin={value}");
        let (status, message) = get_error(&journal, &uri).await;
        assert_eq!(
            status,
            StatusCode::BAD_REQUEST,
            "GET {uri} must be a 400, not a silent $10.00 default"
        );
        assert!(message.contains("changeMin"), "{message}");
    }
    // `,` is a digit-group separator when the decimal mark is `.`, so `1,000` is
    // a well-formed 1000 and stays accepted — the finding's own example was not
    // actually a mis-parse. It is emphatically NOT the $10.00 default.
    let grouped = body_ok(&journal, "/api/insights?changeMin=1%2C000").await;
    assert_eq!(
        grouped,
        body_ok(&journal, "/api/insights?changeMin=1000").await
    );
    assert_ne!(
        grouped,
        body_ok(&journal, "/api/insights?changeMin=10").await
    );
    // Absent and explicitly empty both keep the documented $10.00 default.
    assert_eq!(
        body_ok(&journal, "/api/insights?changeMin=").await,
        body_ok(&journal, "/api/insights?changeMin=10").await
    );
}

/// SEC-1: the native report routes are same-origin only, like everything else —
/// a cross-origin `Origin` gets no `access-control-allow-origin` back, so the
/// browser will not let the page that asked read the report.
#[tokio::test]
async fn report_get_carries_no_cors_header_by_default() {
    let journal = sample_journal();
    let (status, allow_origin, _) = get_on(
        &journal,
        "/api/reports/balancesheet?asOf=2026-06-30&depth=2",
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        allow_origin, None,
        "no CORS layer is installed unless --allow-origin names an exact origin"
    );
}

// ---------------------------------------------------------------------------
// Reports › Accounts (2026-10-28)
// ---------------------------------------------------------------------------

/// The `$` figure of a wire amount, as a `Dec`.
fn usd_of(mixed: &Value) -> Dec {
    mixed.get("$").map_or(Dec::zero(), |dec| {
        Dec::new(
            dec["mantissa"]
                .as_str()
                .expect("mantissa")
                .parse()
                .expect("parses"),
            u32::try_from(dec["places"].as_u64().expect("places")).expect("fits"),
        )
    })
}

/// Every `$` posting to `account` on or before `to`, summed straight off the
/// parsed journal: an answer that does not go through the report's pivot.
fn balance_on(journal: &Journal, account: &str, to: &str) -> Dec {
    journal
        .transactions
        .iter()
        .filter(|txn| txn.date.as_str() <= to)
        .flat_map(|txn| &txn.postings)
        .filter(|posting| posting.account.0 == account)
        .flat_map(|posting| &posting.amounts)
        .filter(|amount| amount.commodity.0 == "$")
        .fold(Dec::zero(), |acc, amount| {
            acc.add(amount.quantity).expect("no overflow")
        })
}

fn account_section<'a>(report: &'a Value, name: &str) -> &'a Value {
    report["sections"]
        .as_array()
        .expect("sections")
        .iter()
        .find(|section| section["section"] == name)
        .unwrap_or_else(|| panic!("a {name} section"))
}

fn account_row<'a>(section: &'a Value, account: &str) -> &'a Value {
    section["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .find(|row| row["account"] == account)
        .unwrap_or_else(|| panic!("a row for {account}"))
}

/// Assets read as each month's closing BALANCE — opening included — with
/// the window's Δ last; expenses as each month's movement with a Total.
#[tokio::test]
async fn reports_accounts_reads_balances_for_assets_and_changes_for_flows() {
    let journal = sample_journal();
    let (status, _, body) = get_on(
        &journal,
        "/api/reports/accounts?from=2026-02-01&to=2026-04-30&interval=monthly&depth=3",
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["buckets"],
        serde_json::json!(["2026-02", "2026-03", "2026-04"])
    );
    let assets = account_section(&body, "assets");
    assert_eq!(assets["reading"], "balance");
    let checking = account_row(assets, "assets:bank:checking");
    let closings: Vec<Dec> = checking["values"]
        .as_array()
        .expect("values")
        .iter()
        .map(usd_of)
        .collect();
    assert_eq!(
        closings,
        ["2026-02-28", "2026-03-31", "2026-04-30"].map(|to| balance_on(
            &journal,
            "assets:bank:checking",
            to
        ))
    );
    // Δ: closing at the end less the balance the window opened on.
    assert_eq!(
        usd_of(&checking["summary"]),
        closings[2]
            .sub(balance_on(&journal, "assets:bank:checking", "2026-01-31"))
            .expect("no overflow")
    );
    let expenses = account_section(&body, "expenses");
    assert_eq!(expenses["reading"], "change");
    for row in expenses["rows"].as_array().expect("rows") {
        let values: Vec<Dec> = row["values"]
            .as_array()
            .expect("values")
            .iter()
            .map(usd_of)
            .collect();
        let total = values
            .iter()
            .fold(Dec::zero(), |acc, v| acc.add(*v).expect("no overflow"));
        assert_eq!(usd_of(&row["summary"]), total, "{}", row["account"]);
    }
}

/// `interval=total` is one column; `empty=1` adds the declared accounts
/// nothing posts to; a window the cash flow report refuses is refused here.
#[tokio::test]
async fn reports_accounts_takes_the_cash_flow_window() {
    let journal = sample_journal();
    let (_, _, total) = get_on(
        &journal,
        "/api/reports/accounts?from=2026-01-01&to=2026-06-30&interval=total",
    )
    .await;
    assert_eq!(total["buckets"].as_array().expect("buckets").len(), 1);

    let listed = |body: &Value| -> Vec<String> {
        body["sections"]
            .as_array()
            .expect("sections")
            .iter()
            .flat_map(|s| {
                s["rows"]
                    .as_array()
                    .expect("rows")
                    .iter()
                    .map(|r| r["account"].as_str().expect("account").to_string())
            })
            .collect()
    };
    let uri = "/api/reports/accounts?from=2026-01-01&to=2026-06-30&interval=monthly&depth=3";
    let (_, _, hidden) = get_on(&journal, uri).await;
    let (_, _, shown) = get_on(&journal, &format!("{uri}&empty=1")).await;
    assert!(!listed(&hidden).contains(&"expenses:shopping".to_string()));
    assert!(listed(&shown).contains(&"expenses:shopping".to_string()));

    let (status, _, _) = get_on(&journal, "/api/reports/accounts?to=2026-06-30").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

fn priced_holdings_journal() -> Journal {
    let text = "\
account assets  ; type: A
account equity  ; type: E
account expenses  ; type: X

P 2026-01-31 AAPL $100.00
P 2026-02-28 AAPL $110.00
P 2026-02-01 EUR $1.10

2026-01-10 buy
    assets:brokerage    10 AAPL
    equity:opening

2026-02-15 trip
    expenses:travel     100.00 EUR
    assets:cash
";
    parse_journal(text, "priced-holdings.journal").expect("parses")
}

/// The commodities block lists what the report holds and what it can be shown
/// in; `only` + `valueIn` narrow, then value balances at period end and
/// changes at their dates. The older `commodity=` still reads as `only=`.
#[tokio::test]
async fn reports_accounts_shows_one_commodity_as_another() {
    let journal = priced_holdings_journal();
    let window = "/api/reports/accounts?from=2026-02-01&to=2026-02-28&interval=monthly&depth=3";
    let (status, _, plain) = get_on(&journal, window).await;
    assert_eq!(status, StatusCode::OK, "{plain}");
    // Most-used first, over the postings the report reads: both EUR legs of
    // the trip, but only the AAPL holding (the opening equity before the
    // window is a change the report never shows). Show in offers the dollars
    // AAPL is priced in and the euros the report holds, which AAPL reaches
    // through the euro price backwards.
    assert_eq!(
        plain["commodities"],
        serde_json::json!({"present": ["EUR", "AAPL"], "showIn": ["EUR", "$"], "hasCosts": false})
    );
    assert_eq!(
        plain["meta"],
        serde_json::json!({"unpriced": [], "fromCosts": []}),
        "as recorded nothing is converted, so nothing is unpriced"
    );

    let (status, _, valued) = get_on(&journal, &format!("{window}&only=AAPL&valueIn=$")).await;
    assert_eq!(status, StatusCode::OK, "{valued}");
    let brokerage = account_row(account_section(&valued, "assets"), "assets:brokerage");
    // 10 × $110 at February's end; Δ is $1,100 − 10 × $100 on January 31.
    assert_eq!(usd_of(&brokerage["values"][0]), Dec::new(110_000, 2));
    assert_eq!(usd_of(&brokerage["summary"]), Dec::new(10_000, 2));
    assert_eq!(valued["meta"]["unpriced"], serde_json::json!([]));
    // `present` is the unfiltered report's, so EUR stays choosable.
    assert_eq!(valued["commodities"], plain["commodities"]);
    let (_, _, older) = get_on(&journal, &format!("{window}&commodity=AAPL&valueIn=$")).await;
    assert_eq!(older, valued, "commodity= is the older spelling of only=");

    let (_, _, euros) = get_on(&journal, &format!("{window}&only=EUR&valueIn=$")).await;
    let travel = account_row(account_section(&euros, "expenses"), "expenses:travel");
    // A change, valued on the trip's date at February 1's $1.10.
    assert_eq!(usd_of(&travel["values"][0]), Dec::new(11_000, 2));

    for refused in [
        format!("{window}&only=AAPL&valueIn=GBP"),
        format!("{window}&commodity=AAPL&only=EUR"),
        format!("{window}&only=AAPL&except=EUR"),
    ] {
        let (status, _, body) = get_on(&journal, &refused).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}: {body}");
    }
}

// ===========================================================================
// /api/saas — startup metrics
// ===========================================================================

fn saas_fixture_journal(name: &str) -> Journal {
    let path = fixtures_dir().join("saas").join(name);
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {name}: {e}"));
    parse_journal(&text, &path.to_string_lossy()).unwrap_or_else(|e| panic!("parse {name}: {e}"))
}

/// A wire `Dec` as `f64`, for readable assertions on exact cent values.
fn wire_dec(value: &Value) -> f64 {
    let mantissa: f64 = value["mantissa"]
        .as_str()
        .expect("string mantissa")
        .parse()
        .expect("numeric mantissa");
    let places = value["places"].as_u64().expect("places") as i32;
    mantissa / 10f64.powi(places)
}

/// The Year-over-year preset with the clock at 2026-07-08: the README's
/// headline figures.
#[tokio::test]
async fn saas_headline_figures_over_the_year_over_year_span() {
    let journal = saas_fixture_journal("startup.journal");
    let body = body_ok(&journal, "/api/saas?start=2024-07-01&end=2026-06-30").await;
    assert_eq!(body["period"]["mid"], "2025-06-30");
    assert_eq!(body["base"], "$");
    let available = &body["available"];
    assert_eq!(available["recurring"], true);
    assert_eq!(available["customers"], true);
    assert_eq!(available["business"], true);
    assert_eq!(available["cogs"], true);
    assert_eq!(
        available["dimensions"],
        serde_json::json!(["segment", "product", "class"])
    );
    assert!(available.get("customersHiddenReason").is_none());

    let current = &body["current"];
    assert_eq!(current["month"], "2026-06");
    assert_eq!(wire_dec(&current["arr"]), 70_200.0);
    assert_eq!(wire_dec(&current["mrr"]), 5_850.0);
    assert_eq!(wire_dec(&current["netNewArr"]), 27_000.0);
    assert_eq!(current["customers"], 8);
    assert!((current["nrrPct"].as_f64().unwrap() - 4350.0 / 36.0).abs() < 1e-9);
    assert!((current["burnMultiple"].as_f64().unwrap() - 44_070.0 / 27_000.0).abs() < 1e-9);
    assert_eq!(current["burnMultipleBasis"], "adjusted");
    assert_eq!(wire_dec(&current["netBurnAdjusted"]), 44_070.0);
    assert_eq!(wire_dec(&current["netBurn"]), 43_720.0);
    assert!((current["grossMarginPct"].as_f64().unwrap() - 54_480.0 / 665.5).abs() < 1e-9);
    // Runway on burn adjusted for prepayments and receivables.
    assert_eq!(current["runwayBasis"], "adjusted");
    assert_eq!(current["cashOutDate"], "2036-03-31");
    assert_eq!(wire_dec(&current["netBurnAvg3"]), 6_543.33);
    assert_eq!(wire_dec(&current["netBurnAdjustedAvg3"]), 3_693.33);
    assert!((current["runwayMonths"].as_f64().unwrap() - 432_160.0 * 3.0 / 11_080.0).abs() < 1e-9);
    assert!(body["months"][0]["netBurnAdjusted"].is_object());
    assert_eq!(body["available"]["billingCustomers"], false);
    assert_eq!(body["available"]["closedThrough"], "2026-06");
    assert!(current.get("billingCustomers").is_none());
    assert_eq!(current["bridge"]["newLogos"], 1);
    assert_eq!(wire_dec(&current["bridge"]["churn"]), 800.0);
    // Previous half: no NRR (before the journal), no growth from zero.
    assert!(body["previous"].get("nrrPct").is_none());
    assert!(body["previous"].get("mrrGrowthPct").is_none());

    assert_eq!(body["months"].as_array().unwrap().len(), 24);
    assert_eq!(body["segments"][0]["key"], "segment");
    assert_eq!(body["segments"][0]["rows"].as_array().unwrap().len(), 3);
    assert_eq!(body["bridgeCustomers"]["churn"][0]["name"], "Fjord Studio");
    assert_eq!(body["topCustomers"][0]["name"], "Granite Health");
}

/// The span `fixtures/native/v1/requests.tsv` pins: not month-aligned at the
/// end, so the last month is partial and the current half's last complete
/// month is 2026-06.
#[tokio::test]
async fn saas_headline_figures_over_a_custom_span() {
    let journal = saas_fixture_journal("startup.journal");
    let body = body_ok(&journal, "/api/saas?start=2025-07-01&end=2026-07-08").await;
    let months = body["months"].as_array().unwrap();
    assert_eq!(months.first().unwrap()["month"], "2025-07");
    let last = months.last().unwrap();
    assert_eq!(last["month"], "2026-07");
    assert_eq!(last["partial"], true);
    assert_eq!(body["current"]["month"], "2026-06");
    assert_eq!(wire_dec(&body["current"]["arr"]), 70_200.0);
    // The previous half ends mid-January, so its last complete month is 2025-12.
    assert_eq!(body["previous"]["month"], "2025-12");
    assert_eq!(wire_dec(&body["previous"]["mrr"]), 5_050.0);
}

#[tokio::test]
async fn saas_detail_customers_adds_the_matrix_and_its_absence_omits_it() {
    let journal = saas_fixture_journal("startup.journal");
    let plain = body_ok(&journal, "/api/saas?start=2024-07-01&end=2026-06-30").await;
    assert!(plain.get("customerMatrix").is_none());
    let detail = body_ok(
        &journal,
        "/api/saas?start=2024-07-01&end=2026-06-30&detail=customers",
    )
    .await;
    let matrix = detail["customerMatrix"].as_array().expect("matrix present");
    assert_eq!(matrix.len(), 10);
    let months = detail["months"].as_array().unwrap().len();
    assert!(
        matrix
            .iter()
            .all(|row| row["values"].as_array().unwrap().len() == months)
    );
}

#[tokio::test]
async fn saas_dims_restricts_the_breakdowns() {
    let journal = saas_fixture_journal("startup.journal");
    let body = body_ok(
        &journal,
        "/api/saas?start=2024-07-01&end=2026-06-30&dims=product,region",
    )
    .await;
    assert_eq!(
        body["available"]["dimensions"],
        serde_json::json!(["product"])
    );
}

#[tokio::test]
async fn saas_on_the_sample_journal_has_nothing_available_but_months() {
    let journal = sample_journal();
    let body = body_ok(&journal, "/api/saas?start=2024-07-01&end=2026-06-30").await;
    let available = &body["available"];
    for flag in [
        "recurring",
        "customers",
        "business",
        "cogs",
        "inferredCustomers",
    ] {
        assert_eq!(available[flag], false, "{flag}");
    }
    assert_eq!(available["dimensions"], serde_json::json!([]));
    let months = body["months"].as_array().expect("months present");
    assert_eq!(months.len(), 24);
    // Tier-A fields only: no MRR-derived month fields beyond the zero series.
    assert!(months[0].get("bridge").is_none());
    assert!(months[0].get("deferredEnd").is_none());
    assert!(months[0]["revenue"].is_object());
    assert!(body.get("segments").is_none());
    assert!(body.get("bridgeCustomers").is_none());
    assert!(body["current"].get("mrr").is_none());
}

#[tokio::test]
async fn saas_bad_detail_and_empty_dims_are_400() {
    let journal = sample_journal();
    let (status, message) = get_error(&journal, "/api/saas?detail=everything").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(message, "unknown detail 'everything' (expected customers)");
    for uri in ["/api/saas?dims=", "/api/saas?dims=,%20,"] {
        let (status, message) = get_error(&journal, uri).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "GET {uri}");
        assert!(message.starts_with("dims must name"), "{message}");
    }
}

/// `hasHoldings` rides on `/api/insights`: the sample journal holds stocks.
#[tokio::test]
async fn insights_reports_has_holdings() {
    let body = body_ok(
        &sample_journal(),
        "/api/insights?start=2024-07-01&end=2026-06-30",
    )
    .await;
    assert_eq!(body["hasHoldings"], true);
    let startup = saas_fixture_journal("startup.journal");
    let body = body_ok(&startup, "/api/insights?start=2024-07-01&end=2026-06-30").await;
    assert_eq!(body["hasHoldings"], false);
}

/// `asOf` is "today": a month is complete only once its last day is on or
/// before both `end` and `asOf` and it is not after the data horizon (the last
/// month with recurring revenue).
#[tokio::test]
async fn saas_as_of_and_the_data_horizon_stop_at_the_last_closed_month() {
    let journal = saas_fixture_journal("startup.journal");
    let body = body_ok(
        &journal,
        "/api/saas?start=2025-01-01&end=2026-12-31&asOf=2026-11-10",
    )
    .await;
    // The books are closed through 2026-06 (the last recurring posting),
    // so the half stops there and the months after it are open.
    assert_eq!(body["available"]["closedThrough"], "2026-06");
    assert_eq!(body["current"]["month"], "2026-06");
    let months = body["months"].as_array().unwrap();
    let month = |key: &str| months.iter().find(|m| m["month"] == key).unwrap();
    assert_eq!(month("2026-07")["open"], true);
    assert_eq!(month("2026-07")["partial"], true);
    // November has started by asOf, so it is open too; December hasn't.
    assert_eq!(month("2026-11")["open"], true);
    assert!(
        month("2026-12").get("open").is_none(),
        "after asOf: unfinished, not open"
    );
    assert_eq!(month("2026-12")["partial"], true);
    assert!(month("2026-06").get("open").is_none());
    // An asOf after the span's end changes nothing.
    assert_eq!(
        body_ok(
            &journal,
            "/api/saas?start=2024-07-01&end=2026-06-30&asOf=2026-07-08"
        )
        .await,
        body_ok(
            &journal,
            "/api/saas?start=2024-07-01&end=2026-06-30&asOf=2030-01-01"
        )
        .await
    );
}

/// On the wire, the clearing books count customers from billings.
#[tokio::test]
async fn saas_counts_customers_from_billings_on_clearing_books() {
    let journal = saas_fixture_journal("clearing.journal");
    let body = body_ok(
        &journal,
        "/api/saas?start=2025-01-01&end=2025-02-28&asOf=2026-07-08",
    )
    .await;
    assert_eq!(body["available"]["customers"], false);
    assert_eq!(
        body["available"]["customersHiddenReason"],
        "billing-clearing"
    );
    assert_eq!(body["available"]["billingCustomers"], true);
    let billed = &body["current"]["billingCustomers"];
    assert_eq!(billed["customers"], 2);
    assert_eq!(billed["newLogos"], 0);
    assert_eq!(billed["lapsedLogos"], 0);
    assert_eq!(wire_dec(&billed["acv"]), 12_600.0);
    assert_eq!(billed["windowShort"], true);
    assert_eq!(billed["inferred"], false);
    assert_eq!(body["previous"]["billingCustomers"]["newLogos"], 2);
    // Receivables resolve, so runway uses the adjusted basis.
    assert_eq!(body["current"]["runwayBasis"], "adjusted");
}

/// `budget=1` adds the Budget column. Without it no `budget` key
/// appears anywhere (the bytes of every other request stand); with it every
/// row, group, section, subtotal and the net carry `budget` (`null` where no
/// goal sits), sections carry `budgetUnplaced`, and a budgeted heading gains
/// a `total` row. Goals cover the whole `[from, to]`, in Total and interval
/// mode alike, and a comparison doesn't change them.
#[tokio::test]
async fn incomestatement_grouped_budget_column() {
    let text = "\
account expenses:travel  ; isgroup: Travel
account expenses:people-costs:payroll-fees  ; isgroup: Services
account expenses:fees  ; isgroup: Services

~ monthly
    (expenses:travel:lodging)   $300
    (expenses:people-costs)     $100
    (revenues:sales)          $-1000
    (assets:savings)            $50

2026-01-10 trip
    expenses:travel:airfare          $100
    expenses:travel:lodging:hotels   $200
    expenses:travel:lodging:rentals   $50
    assets:bank

2026-02-10 payroll
    expenses:people-costs:payroll-fees  $10
    expenses:people-costs:wages        $900
    expenses:fees:legal                 $30
    revenues:sales                   $-2500
    assets:bank
";
    let journal = parse_journal(text, "budget-column.journal").expect("parses");
    let base = "/api/reports/incomestatement/grouped?from=2026-01-01&to=2026-02-28&value=cost";

    let plain = body_ok(&journal, base).await;
    let serialized = plain.to_string();
    assert!(!serialized.contains("\"budget\""), "{serialized}");
    assert!(!serialized.contains("budgetUnplaced"));
    assert!(plain.get("netIncomeBudget").is_none());
    assert_eq!(
        body_ok(&journal, &format!("{base}&budget=0")).await,
        plain,
        "budget=0 is the plain statement"
    );

    let usd = |dollars: i128| -> Canon { BTreeMap::from([("$".to_string(), canon(dollars, 0))]) };
    for query in ["", "&compare=none", "&interval=monthly&compare=none"] {
        let body = body_ok(&journal, &format!("{base}&budget=1{query}")).await;
        // Two months of goals: $2000 revenue, $600 lodging, $200 people costs.
        assert_eq!(wire_ma(&body["netIncomeBudget"]), usd(1200), "{query}");
        let revenue = section(&body, "Revenue");
        assert_eq!(wire_ma(&revenue["budget"]), usd(2000));
        let expenses = section(&body, "Expenses");
        assert_eq!(wire_ma(&expenses["budget"]), usd(800));
        assert_eq!(
            expenses["budgetUnplaced"],
            serde_json::json!([{"account": "expenses:people-costs", "label": "People Costs"}]),
            "people costs spans Services and the untagged People Costs line"
        );
        let travel = expenses["groups"]
            .as_array()
            .expect("groups")
            .iter()
            .find(|group| group["name"] == "Travel")
            .expect("Travel group");
        assert_eq!(wire_ma(&travel["budget"]), usd(600));
        let rows: Vec<(&str, &str, bool)> = travel["rows"]
            .as_array()
            .expect("rows")
            .iter()
            .map(|row| {
                (
                    row["kind"].as_str().expect("kind"),
                    row["label"].as_str().expect("label"),
                    row["budget"].is_null(),
                )
            })
            .collect();
        assert_eq!(
            rows,
            [
                ("account", "Airfare", true),
                ("heading", "Lodging", false),
                ("account", "Hotels", true),
                ("account", "Rentals", true),
                ("total", "Total Lodging", false),
            ],
            "{query}"
        );
        let total = &travel["rows"][4];
        assert_eq!(wire_ma(&total["budget"]), usd(600));
        assert_eq!(wire_ma(&total["amounts"]["current"]), usd(250));
        for group in expenses["groups"].as_array().expect("groups") {
            assert!(group.get("budget").is_some(), "every group carries the key");
        }
        assert!(
            revenue["budgetUnplaced"]
                .as_array()
                .expect("list")
                .is_empty()
        );
    }

    let (status, message) = get_error(&journal, &format!("{base}&budget=yes")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(message.contains("budget=yes"), "{message}");
}

// ===========================================================================
// Commodity filters and conversions — every convertible report
// ===========================================================================

/// `fixtures/conversions/multi-currency.journal`: rupees, dollars, euros,
/// shares, reward points and AI tokens, with costs and `P` prices.
fn multi_currency_journal() -> Journal {
    let path = fixtures_dir().join("conversions/multi-currency.journal");
    let text = std::fs::read_to_string(&path).expect("fixture readable");
    parse_journal(&text, &path.to_string_lossy()).expect("fixture parses")
}

/// `₹`, percent-encoded for a URI.
const RUPEE: &str = "%E2%82%B9";

/// The convertible endpoints, each over a window the fixture fills.
const CONVERTIBLE: [&str; 5] = [
    "/api/reports/balancesheet/grouped?asOf=2026-06-30",
    "/api/reports/balancesheet/columns?from=2026-01-01&to=2026-06-30&interval=quarterly",
    "/api/reports/incomestatement/grouped?from=2026-01-01&to=2026-06-30",
    "/api/reports/incomestatement/flows?from=2026-01-01&to=2026-06-30",
    "/api/reports/accounts?from=2026-01-01&to=2026-06-30&interval=quarterly",
];

/// As recorded is the default everywhere, converts nothing (so nothing is
/// unpriced), and the statements name no single base. `atCost=1` and the
/// older `value=cost` are one request.
#[tokio::test]
async fn conversions_default_to_as_recorded_and_at_cost_has_two_spellings() {
    let journal = multi_currency_journal();
    for uri in CONVERTIBLE {
        let defaulted = body_ok(&journal, uri).await;
        assert_eq!(
            defaulted,
            body_ok(&journal, &format!("{uri}&value=none")).await,
            "{uri}"
        );
        assert_eq!(
            defaulted["meta"]["unpriced"],
            serde_json::json!([]),
            "{uri}"
        );
        assert_eq!(
            defaulted["meta"]["fromCosts"],
            serde_json::json!([]),
            "{uri}"
        );
        assert!(defaulted["commodities"]["present"].is_array(), "{uri}");
        // The statements echo their basis and name a base; the diagrams and
        // Accounts do neither.
        let statement = !uri.contains("/flows") && !uri.contains("/accounts");
        if statement {
            assert_eq!(defaulted["value"], "none", "{uri}");
            assert!(defaulted["base"].is_null(), "{uri}: no one commodity leads");
        }

        let at_cost = body_ok(&journal, &format!("{uri}&atCost=1")).await;
        assert_eq!(
            at_cost,
            body_ok(&journal, &format!("{uri}&value=cost")).await,
            "{uri}"
        );
        assert_eq!(
            at_cost,
            body_ok(&journal, &format!("{uri}&atCost=true&value=none")).await,
            "{uri}"
        );
        assert_eq!(at_cost["meta"]["unpriced"], serde_json::json!([]), "{uri}");
        if statement {
            assert_eq!(at_cost["value"], "cost", "{uri}");
        }
        assert_eq!(
            body_ok(&journal, &format!("{uri}&atCost=1&valueIn={RUPEE}")).await,
            body_ok(&journal, &format!("{uri}&value=cost&valueIn={RUPEE}")).await,
            "{uri}: -B -X, both spellings"
        );
    }
}

/// Every bad combination is a `400` naming what was wrong.
#[tokio::test]
async fn conversions_refuse_what_they_cannot_answer() {
    let journal = multi_currency_journal();
    for uri in CONVERTIBLE {
        for (query, says) in [
            ("only=$&except=AAPL", "only and except cannot be combined"),
            ("atCost=yes", "atCost=yes"),
            ("value=fair", "market|main|cost|none"),
            (
                "valueIn=GBP",
                "cannot show this report in 'GBP': no price directive or cost connects",
            ),
        ] {
            let (status, message) = get_error(&journal, &format!("{uri}&{query}")).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{uri}&{query}");
            assert!(message.contains(says), "{uri}&{query}: {message}");
        }
    }
}

/// `valueIn=₹` on the balance sheet is `hledger bal -X ₹ --infer-market-prices
/// -e 2026-07-01`: assets `₹1,384,916.90, 500 POINTS`. VTI has no `P` price,
/// so its value comes through its purchase cost, and `meta.fromCosts` names
/// that price, in the wire's exact decimal.
#[tokio::test]
async fn balancesheet_in_rupees_names_the_prices_its_costs_implied() {
    let journal = multi_currency_journal();
    let body = body_ok(
        &journal,
        &format!("/api/reports/balancesheet/grouped?asOf=2026-06-30&valueIn={RUPEE}"),
    )
    .await;
    assert_eq!(body["value"], "market");
    assert_eq!(body["base"], "₹");
    assert_eq!(body["check"], serde_json::json!({}));
    assert_eq!(
        wire_ma(&body["sections"][0]["total"]),
        Canon::from([
            ("₹".to_string(), canon(138_491_690, 2)),
            ("POINTS".to_string(), canon(500, 0)),
        ])
    );
    assert_eq!(body["meta"]["unpriced"], serde_json::json!(["POINTS"]));
    let from_costs = body["meta"]["fromCosts"].as_array().expect("fromCosts");
    let vti = from_costs
        .iter()
        .find(|price| price["commodity"] == "VTI")
        .unwrap_or_else(|| panic!("VTI's cost is a price here: {from_costs:?}"));
    assert_eq!(vti["target"], "$");
    assert!(vti["date"].is_string());
    assert!(vti["price"]["mantissa"].is_string(), "{vti}");
    assert!(vti["price"]["places"].is_u64(), "{vti}");
    assert_eq!(body["commodities"]["hasCosts"], true);
    assert_eq!(
        body["commodities"]["showIn"],
        serde_json::json!(["$", "₹", "€"])
    );
}

/// As recorded, the flow diagrams draw the commodity most of the statement's
/// postings are in and leave the rest to `only=`: nothing is unpriced, since
/// nothing was priced.
#[tokio::test]
async fn flows_as_recorded_draw_one_commodity_and_price_nothing() {
    let journal = multi_currency_journal();
    let body = body_ok(
        &journal,
        "/api/reports/incomestatement/flows?from=2026-01-01&to=2026-06-30",
    )
    .await;
    assert_eq!(body["base"], "₹");
    assert_eq!(body["meta"]["unpriced"], serde_json::json!([]));
    assert_eq!(
        body["commodities"]["present"],
        serde_json::json!(["₹", "TOK", "POINTS", "€"])
    );
    let tokens = body_ok(
        &journal,
        "/api/reports/incomestatement/flows?from=2026-01-01&to=2026-06-30&only=TOK",
    )
    .await;
    assert_eq!(tokens["base"], "TOK", "only= picks what the diagram draws");
}

/// The sample journal's year in dollars, each posting valued at its date —
/// the figures the SPA's end-to-end tests read. `hledger -f
/// fixtures/sample.journal is --value=then,'$' -b 2026 -e 2027 -c
/// '$1000.0000'` says expenses `$28822.5025` and Net `$5187.4975`; over 2025,
/// `$49349.2250` and `$17079.5250`. As recorded, food is `$1,632.63, 18,75
/// EUR`.
#[tokio::test]
async fn incomestatement_in_dollars_values_each_posting_at_its_date() {
    let journal = sample_journal();
    let body = body_ok(
        &journal,
        "/api/reports/incomestatement/grouped?from=2026-01-01&to=2026-12-31&valueIn=$",
    )
    .await;
    assert_eq!(
        body["prior"],
        serde_json::json!({"from": "2025-01-01", "to": "2025-12-31"})
    );
    let dollars =
        |mantissa: i128, places: u32| Canon::from([("$".to_string(), canon(mantissa, places))]);
    assert_amounts_in(
        &is_box(&body, "opex")["total"],
        &dollars(288_225_025, 4),
        Some(&dollars(493_492_250, 4)),
        "Expenses",
    );
    assert_amounts_in(
        &body["netIncome"],
        &dollars(51_874_975, 4),
        Some(&dollars(170_795_250, 4)),
        "Net income",
    );

    let recorded = body_ok(
        &journal,
        "/api/reports/incomestatement/grouped?from=2026-01-01&to=2026-12-31",
    )
    .await;
    let food = is_box(&recorded, "opex")["groups"]
        .as_array()
        .expect("groups")
        .iter()
        .find(|group| group["name"] == "Food")
        .expect("Food");
    assert_eq!(
        wire_ma(&food["total"]["current"]),
        Canon::from([
            ("$".to_string(), canon(163_263, 2)),
            ("EUR".to_string(), canon(1_875, 2)),
        ])
    );
}

/// Net worth always values. With no choice it is market value: `hledger -f
/// fixtures/conversions/multi-currency.journal bal type:AL -V
/// --infer-market-prices -e 2026-07-01` gives `₹1,004,796.90`, `$2,826.00`
/// and `€360.00`, with `5 VTI` (a cost but no `P` line) and `500 POINTS` left
/// as they are. Market value reads VTI's purchase price, as `hledger bal
/// assets:brokerage:us assets:cash:eur -X $ --infer-market-prices -e
/// 2026-07-01` does (`$4,076.00`, where `-V` has `$2,826.00` and 5 VTI), and
/// leaves out the points, which have neither, and names them. As recorded is
/// refused rather than quietly valued.
#[tokio::test]
async fn networth_is_always_valued_and_names_what_it_leaves_out() {
    let journal = multi_currency_journal();
    let uri = "/api/reports/networth?end=2026-06-30&interval=yearly&count=1&depth=3";
    let market = body_ok(&journal, uri).await;
    assert_eq!(
        market,
        body_ok(&journal, &format!("{uri}&value=market")).await
    );
    assert_eq!(
        wire_ma(&market["totals"][0]),
        Canon::from([
            ("₹".to_string(), canon(100_479_690, 2)),
            ("$".to_string(), canon(4_076, 0)),
            ("€".to_string(), canon(360, 0)),
        ])
    );
    assert_eq!(market["meta"]["unpriced"], serde_json::json!(["POINTS"]));
    // POINTS is all the rewards account holds, so it has no row.
    assert!(
        market["rows"]
            .as_array()
            .expect("rows")
            .iter()
            .all(|row| row["account"] != "assets:rewards"),
        "{}",
        market["rows"]
    );
    for target in ["₹", "$", "€"] {
        assert!(
            market["commodities"]["showIn"]
                .as_array()
                .expect("showIn")
                .iter()
                .any(|shown| shown == target),
            "{target}: {}",
            market["commodities"]
        );
    }

    let (status, message) = get_error(&journal, &format!("{uri}&value=none")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(message.contains("net worth is always valued"), "{message}");
}

/// `valueIn`, `atCost` and the filters reach net worth:
/// `hledger -f fixtures/conversions/multi-currency.journal bal type:AL -X ₹
/// --infer-market-prices -e 2026-07-01` is `₹1,384,916.90`; `… -B` is
/// `$4,911.14, ₹943,500.00`; `… -B -X ₹ --infer-market-prices` is
/// `₹1,360,946.90`; `… cur:\$ -V` is `₹61,296.90`. Each leaves POINTS out.
#[tokio::test]
async fn networth_takes_the_commodity_choices() {
    let journal = multi_currency_journal();
    let uri = "/api/reports/networth?end=2026-06-30&interval=yearly&count=1&depth=3";
    let total = |body: &Value| wire_ma(&body["totals"][0]);
    let rupees = |mantissa: i128| Canon::from([("₹".to_string(), canon(mantissa, 2))]);

    let in_rupees = body_ok(&journal, &format!("{uri}&valueIn={RUPEE}")).await;
    assert_eq!(total(&in_rupees), rupees(138_491_690));
    assert_eq!(in_rupees["meta"]["unpriced"], serde_json::json!(["POINTS"]));

    let at_cost = body_ok(&journal, &format!("{uri}&atCost=1")).await;
    assert_eq!(
        at_cost,
        body_ok(&journal, &format!("{uri}&value=cost")).await
    );
    assert_eq!(
        total(&at_cost),
        Canon::from([
            ("$".to_string(), canon(491_114, 2)),
            ("₹".to_string(), canon(94_350_000, 2)),
        ])
    );
    assert_eq!(
        total(&body_ok(&journal, &format!("{uri}&atCost=1&valueIn={RUPEE}")).await),
        rupees(136_094_690)
    );
    assert_eq!(
        total(&body_ok(&journal, &format!("{uri}&only=$")).await),
        rupees(6_129_690)
    );

    for (query, says) in [
        ("only=$&except=AAPL", "only and except cannot be combined"),
        ("atCost=yes", "atCost=yes"),
        (
            "valueIn=GBP",
            "cannot show this report in 'GBP': no price directive or cost connects",
        ),
    ] {
        let (status, message) = get_error(&journal, &format!("{uri}&{query}")).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{query}");
        assert!(message.contains(says), "{query}: {message}");
    }
}

/// Cash flow is as recorded by default, like the statements. Shown in rupees,
/// activities are valued at each posting's date and the cash balances at
/// theirs, and the statement still reconciles: `hledger -f
/// fixtures/conversions/multi-currency.journal bal type:C -X ₹
/// --infer-market-prices -e 2026-07-01` is the `₹1,066,506.90` it ends with,
/// and `… -B --value=then,₹` is `₹1,061,725.96`, so rates moved the cash by
/// `₹4,780.94`.
#[tokio::test]
async fn cashflow_converts_and_still_reconciles() {
    let journal = multi_currency_journal();
    let uri = "/api/reports/cashflow?from=2026-01-01&to=2026-06-30";
    let recorded = body_ok(&journal, uri).await;
    assert_eq!(
        recorded,
        body_ok(&journal, &format!("{uri}&value=none")).await
    );
    assert!(recorded["base"].is_null(), "no one commodity leads");
    assert_eq!(recorded["meta"]["unpriced"], serde_json::json!([]));
    assert!(recorded["commodities"]["present"].is_array());
    assert_eq!(recorded["reconciles"], true);

    let in_rupees = body_ok(&journal, &format!("{uri}&valueIn={RUPEE}")).await;
    assert_eq!(in_rupees["base"], "₹");
    assert_eq!(in_rupees["reconciles"], true);
    assert_eq!(
        wire_ma(&in_rupees["endingCash"]["total"]),
        Canon::from([("₹".to_string(), canon(106_650_690, 2))])
    );
    assert_eq!(
        wire_ma(&in_rupees["exchange"]["total"]),
        Canon::from([("₹".to_string(), canon(478_094, 2))])
    );
    assert_eq!(in_rupees["meta"]["unpriced"], serde_json::json!(["POINTS"]));

    let at_cost = body_ok(&journal, &format!("{uri}&atCost=1")).await;
    assert_eq!(
        at_cost,
        body_ok(&journal, &format!("{uri}&value=cost")).await
    );
    assert_eq!(at_cost["exchange"]["total"], serde_json::json!({}));
    assert_eq!(at_cost["reconciles"], true);

    // Euros alone lose the dollars that bought them, and the statement says so.
    let euros = body_ok(&journal, &format!("{uri}&only=%E2%82%AC")).await;
    assert_eq!(euros["reconciles"], false);

    for (query, says) in [
        ("only=$&except=AAPL", "only and except cannot be combined"),
        ("atCost=yes", "atCost=yes"),
        ("value=fair", "market|main|cost|none"),
        (
            "valueIn=GBP",
            "cannot show this report in 'GBP': no price directive or cost connects",
        ),
    ] {
        let (status, message) = get_error(&journal, &format!("{uri}&{query}")).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{query}");
        assert!(message.contains(says), "{query}: {message}");
    }
}

/// A rule with no start date fires from the journal's first date, a posting's
/// own date included, in the P&L's Budget column as on the Budget tab. Each
/// week's goal is what `hledger bal --budget -b FROM -e TO+1 expenses` shows
/// (hledger 2.0.99, 2026-12-27).
#[tokio::test]
async fn incomestatement_budget_column_counts_periods_from_the_first_posting_date() {
    let text = "\
~ every 2 weeks
    expenses:food   $100
    assets:bank

2026-01-14 first
    expenses:food   $5.00  ; date:2026-01-05
    assets:bank    $-5.00  ; date:2026-01-05

2026-03-10 later
    expenses:food   $5.00
    assets:bank
";
    let journal = parse_journal(text, "budget-phase.journal").expect("parses");
    let usd = |dollars: i128| -> Canon { BTreeMap::from([("$".to_string(), canon(dollars, 0))]) };
    for (from, to, goal) in [
        ("2026-01-19", "2026-01-25", usd(-100)),
        ("2026-01-26", "2026-02-01", Canon::new()),
        ("2026-02-02", "2026-02-08", usd(-100)),
        ("2026-02-09", "2026-02-15", Canon::new()),
    ] {
        let body = body_ok(
            &journal,
            &format!(
                "/api/reports/incomestatement/grouped?from={from}&to={to}&compare=none&budget=1"
            ),
        )
        .await;
        let net = &body["netIncomeBudget"];
        let shown = if net.is_null() {
            Canon::new()
        } else {
            wire_ma(net)
        };
        assert_eq!(shown, goal, "{from}..{to}");
    }
}

/// A backwards range is refused on both P&L routes, with an interval or not,
/// never answered with an empty statement.
#[tokio::test]
async fn a_backwards_incomestatement_range_is_400() {
    let journal = sample_journal();
    for route in [
        "grouped?compare=none&",
        "grouped?",
        "grouped?compare=none&interval=monthly&",
        "flows?",
    ] {
        let uri = format!("/api/reports/incomestatement/{route}from=2026-03-01&to=2026-01-01");
        let (status, _, _) = get_on(&journal, &uri).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{uri}");
    }
}
