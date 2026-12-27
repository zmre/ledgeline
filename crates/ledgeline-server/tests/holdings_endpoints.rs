//! End-to-end HTTP tests for the native `/api/holdings[/series]` endpoints.
//!
//! Drives the real axum `Router` through `tower`'s `oneshot` (no sockets) over
//! `fixtures/sample.journal`, asserting the wire JSON shape and the known
//! positions (AAPL/VTI priced with gains, GLD tainted+unpriced, NVDA absent,
//! TSLA negative-shares warning). The engine itself is verified in
//! `ledgeline-core`'s `tests/holdings.rs`; these tests pin the JSON contract.

mod common;

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use ledgeline::app;
use ledgeline_core::Journal;
use serde_json::Value;
use tower::ServiceExt;

fn sample_journal() -> Journal {
    common::fixture_journal()
}

/// All stock activity + prices are ≤ 2026-06-30, so this `asOf` is stable.
const AS_OF: &str = "2026-07-16";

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
    let bytes = http_body_util::BodyExt::collect(response.into_body())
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

async fn body_ok(journal: &Journal, uri: &str) -> Value {
    let (status, _, body) = get_on(journal, uri).await;
    assert_eq!(status, StatusCode::OK, "GET {uri} should be 200 OK");
    body
}

/// Canonical `(mantissa, places)` (strip trailing zeros), so `{5282750,3}` and
/// `{528275,2}` compare equal.
fn canon(value: &Value) -> (i128, u64) {
    let mut mantissa: i128 = value["mantissa"]
        .as_str()
        .expect("mantissa string")
        .parse()
        .expect("mantissa");
    let mut places = value["places"].as_u64().expect("places");
    while places > 0 && mantissa % 10 == 0 {
        mantissa /= 10;
        places -= 1;
    }
    (mantissa, places)
}

/// A wire decimal rounded half-even to cents, as `(mantissa, 2)`.
fn cents(value: &Value) -> (i128, u64) {
    let mantissa: i128 = value["mantissa"]
        .as_str()
        .expect("mantissa string")
        .parse()
        .expect("mantissa");
    let places = u32::try_from(value["places"].as_u64().expect("places")).expect("places fit");
    let rounded = ledgeline_core::decimal::Dec::new(mantissa, places).rounded_even(2);
    let scale = 10i128.pow(2 - rounded.places.min(2));
    (rounded.mantissa * scale, 2)
}

fn holding<'a>(body: &'a Value, symbol: &str) -> &'a Value {
    body["holdings"]
        .as_array()
        .expect("holdings array")
        .iter()
        .find(|h| h["symbol"] == symbol)
        .unwrap_or_else(|| panic!("holding {symbol} in body"))
}

#[tokio::test]
async fn holdings_report_shape_and_positions() {
    let journal = sample_journal();
    let body = body_ok(&journal, &format!("/api/holdings?asOf={AS_OF}")).await;

    assert_eq!(body["asOf"], AS_OF);
    assert_eq!(body["base"], "$");

    // Sorted market value desc, unpriced (GLD) last. TSLA is net −2 sh (sold,
    // never bought) and is REPORTED, not withheld — its −$630.00 is real on the
    // balance sheet, so it sorts below the two positive rows and above unpriced.
    let symbols: Vec<&str> = body["holdings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|h| h["symbol"].as_str().unwrap())
        .collect();
    assert_eq!(symbols, ["VTI", "AAPL", "TSLA", "GLD"]);

    // AAPL: priced by directive, average-cost basis, positive gain.
    let aapl = holding(&body, "AAPL");
    assert_eq!(aapl["name"], "Apple Inc.");
    assert_eq!(canon(&aapl["shares"]), (195, 1)); // 19.5
    assert_eq!(canon(&aapl["basis"]), (43461, 1)); // $4346.10 (canonical)
    assert_eq!(aapl["firstBasisDate"], "2024-09-16");
    assert_eq!(aapl["price"]["source"], "directive");
    assert_eq!(aapl["price"]["date"], "2026-06-30");
    assert_eq!(canon(&aapl["price"]["qty"]), (27025, 2)); // $270.25
    assert_eq!(canon(&aapl["marketValue"]), (5_269_875, 3)); // $5269.875
    assert_eq!(canon(&aapl["gain"]), (923_775, 3)); // $923.775
    assert!(aapl["gainPct"].as_f64().unwrap() > 0.0);

    // VTI: partial sell reduced basis at average cost.
    let vti = holding(&body, "VTI");
    assert_eq!(canon(&vti["shares"]), (17, 0));
    assert_eq!(canon(&vti["basis"]), (469_336, 2)); // $4693.36
    assert_eq!(canon(&vti["marketValue"]), (528_275, 2)); // $5282.75

    // TSLA: net short. Priced off the `@ $315.00` on the sale itself (no P
    // directive), so it carries a real negative market value; basis/gain stay
    // null because the opening lot was never entered.
    let tsla = holding(&body, "TSLA");
    assert_eq!(canon(&tsla["shares"]), (-2, 0));
    assert_eq!(tsla["price"]["source"], "cost");
    assert_eq!(canon(&tsla["price"]["qty"]), (315, 0)); // $315.00
    assert_eq!(canon(&tsla["marketValue"]), (-630, 0)); // −2 × $315.00
    assert!(tsla["basis"].is_null(), "TSLA basis is null");
    assert!(tsla["gain"].is_null());
    assert!(tsla["gainPct"].is_null());
    assert_eq!(tsla["accounts"].as_array().unwrap().len(), 0);

    // GLD: tainted (basis null) + unpriced (price/marketValue null).
    let gld = holding(&body, "GLD");
    assert!(gld["basis"].is_null(), "GLD basis is null");
    assert!(gld["price"].is_null(), "GLD price is null");
    assert!(gld["marketValue"].is_null());
    assert!(gld["gain"].is_null());
    assert!(gld["gainPct"].is_null());

    // NVDA fully sold → absent.
    assert!(
        body["holdings"]
            .as_array()
            .unwrap()
            .iter()
            .all(|h| h["symbol"] != "NVDA")
    );

    // Partial totals: GLD is tainted+unpriced and TSLA is short (neither has a
    // knowable cost), so both are out of basis/gain, but AAPL + VTI still count.
    // basis = $4346.10 + $4693.36 = $9039.46; gain = $923.775 + $589.39 =
    // $1513.165.
    //
    // Market value is the whole PRICED portfolio, short row included:
    //   VTI $5282.75 + AAPL $5269.875 − TSLA $630.00 = $9922.625.
    // This asserted $10,552.625 while the short was withheld — the $630.00 by
    // which the portfolio total used to overshoot the valued balance sheet
    // (hledger: `$17,532.38` for assets:broker at 2026-06-30, cash included).
    assert_eq!(canon(&body["totals"]["marketValue"]), (9_922_625, 3)); // $9922.625
    assert_eq!(canon(&body["totals"]["basis"]), (903_946, 2)); // $9039.46
    assert_eq!(canon(&body["totals"]["gain"]), (1_513_165, 3)); // $1513.165

    // Gainers AAPL then VTI; no losers.
    let gainers: Vec<&str> = body["topGainers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|h| h["symbol"].as_str().unwrap())
        .collect();
    assert_eq!(gainers, ["AAPL", "VTI"]);
    // TSLA's market value is deeply negative but its gain is null, so it is not
    // a "loser" — a rank needs a reference, and a short has none.
    assert!(body["topLosers"].as_array().unwrap().is_empty());

    // Warnings: GLD unpriced + missing-basis, then TSLA negative-shares.
    let warnings: Vec<(&str, &str)> = body["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| (w["symbol"].as_str().unwrap(), w["kind"].as_str().unwrap()))
        .collect();
    assert_eq!(
        warnings,
        [
            ("GLD", "unpriced"),
            ("GLD", "missing-basis"),
            ("TSLA", "negative-shares"),
        ]
    );
}

#[tokio::test]
async fn holdings_gain_since_windows_the_gain() {
    let journal = sample_journal();
    // Default (all-time): AAPL gain $923.775 (mv − all-time basis).
    let base = body_ok(&journal, &format!("/api/holdings?asOf={AS_OF}")).await;
    assert_eq!(canon(&holding(&base, "AAPL")["gain"]), (923_775, 3));

    // Windowed since 2026-01-01. value_at_start = 15 sh × $255 = $3825.00, and
    // 4.5 sh were BOUGHT in-window on 2026-03-10 for $1117.35 — money put in, not
    // money made — so it is netted out:
    //   gain = $5269.875 − $3825.00 − $1117.35 = $327.525
    // Cross-check per share: 15 × ($270.25−$255.00) + 4.5 × ($270.25−$248.30)
    //                      = $228.75 + $98.775 = $327.525.
    // This asserted $1444.875 until HOLD-2, i.e. the purchase was reported as gain.
    // Basis stays the all-time $4346.10.
    let windowed = body_ok(
        &journal,
        &format!("/api/holdings?asOf={AS_OF}&gainSince=2026-01-01"),
    )
    .await;
    let aapl = holding(&windowed, "AAPL");
    assert_eq!(canon(&aapl["gain"]), (327_525, 3), "windowed gain");
    assert_eq!(canon(&aapl["basis"]), (43461, 1), "basis stays all-time");
}

#[tokio::test]
async fn holdings_exclude_mode_scopes_out_a_subtree() {
    let journal = sample_journal();
    let body = body_ok(
        &journal,
        &format!("/api/holdings?asOf={AS_OF}&mode=exclude&accounts=assets:broker:taxable:gld,assets:broker:taxable:tsla"),
    )
    .await;

    let symbols: Vec<&str> = body["holdings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|h| h["symbol"].as_str().unwrap())
        .collect();
    assert_eq!(symbols, ["VTI", "AAPL"]);
    // With GLD/TSLA scoped out, the basis total is now honest (non-null).
    assert!(body["warnings"].as_array().unwrap().is_empty());
    assert!(
        !body["totals"]["basis"].is_null(),
        "basis total no longer refused"
    );
}

#[tokio::test]
async fn holdings_series_shape() {
    let journal = sample_journal();
    let body = body_ok(
        &journal,
        &format!("/api/holdings/series?asOf={AS_OF}&interval=monthly&count=3"),
    )
    .await;

    assert_eq!(body["base"], "$");
    let points = body["points"].as_array().unwrap();
    assert_eq!(points.len(), 3);
    let buckets: Vec<&str> = points
        .iter()
        .map(|p| p["bucket"].as_str().unwrap())
        .collect();
    assert_eq!(buckets, ["2026-05", "2026-06", "2026-07"]);
    // Final point clamps to asOf.
    assert_eq!(points.last().unwrap()["date"], AS_OF);
    // GLD is tainted/unpriced, but AAPL + VTI carry a known basis → the PARTIAL
    // basis is present at every point; no stock buy/sell moves it across these
    // three months, so it is $9039.46 throughout.
    assert!(points.iter().all(|p| canon(&p["basis"]) == (903_946, 2)));
    assert_eq!(body["hasBasis"], true);
}

#[tokio::test]
async fn holdings_defaults_and_bad_mode() {
    let journal = sample_journal();
    // No query at all → 200 (asOf defaults to today).
    let (status, allow_origin, _) = get_on(&journal, "/api/holdings").await;
    assert_eq!(status, StatusCode::OK);
    // SEC-1: same-origin only by default — no CORS layer, so no allow-origin.
    assert_eq!(
        allow_origin, None,
        "holdings must not be readable cross-origin"
    );

    let (status, _, _) = get_on(&journal, "/api/holdings?mode=neither").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let (status, _, _) = get_on(&journal, "/api/holdings/series?interval=fortnightly").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

// ===========================================================================
// `valueIn` — the valuation commodity (CLEANUP.md HOLD-3)
// ===========================================================================

/// A journal from `fixtures/reports/`, parsed the way the server parses one.
fn reports_fixture(name: &str) -> Journal {
    let path = common::fixtures_dir().join("reports").join(name);
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{name} readable: {e}"));
    ledgeline_core::parse_journal(&text, &path.to_string_lossy()).expect("journal parses")
}

const FX_AS_OF: &str = "asOf=2026-07-16";

/// HOLD-3 over HTTP: three unrelated `P … 1.15 EUR` travel rates used to make
/// EUR the base, leaving a $1,200 portfolio at `marketValue = 0` with a null
/// basis. hledger 1.52 says `$1,200.00`; so do we now.
#[tokio::test]
async fn holdings_default_base_prices_the_portfolio() {
    let journal = reports_fixture("fx-cross-rates.journal");
    let body = body_ok(&journal, &format!("/api/holdings?{FX_AS_OF}")).await;
    assert_eq!(body["base"], "$");
    assert_eq!(canon(&body["totals"]["marketValue"]), (1200, 0));
    assert_eq!(canon(&body["totals"]["basis"]), (1200, 0));
    assert_eq!(
        body["warnings"].as_array().unwrap().len(),
        0,
        "no unpriced/missing-basis warnings survive: {}",
        body["warnings"]
    );
    // The trend agrees, point for point.
    let series = body_ok(
        &journal,
        &format!("/api/holdings/series?{FX_AS_OF}&interval=monthly&count=2"),
    )
    .await;
    assert_eq!(series["base"], "$");
    let points = series["points"].as_array().unwrap();
    assert!(points.iter().all(|p| canon(&p["marketValue"]) == (1200, 0)));
}

/// An explicit `valueIn` shows everything in it, on both endpoints.
#[tokio::test]
async fn holdings_value_in_overrides_the_base() {
    let journal = reports_fixture("fx-cross-rates-declared.journal");
    // As recorded, THIS journal reads in `$` — see below.
    let eur = body_ok(&journal, &format!("/api/holdings?{FX_AS_OF}&valueIn=EUR")).await;
    assert_eq!(eur["base"], "EUR");
    // hledger 1.52: `bal --value=end,EUR` → 1100.00 EUR assets:broker:vti.
    assert_eq!(canon(&eur["totals"]["marketValue"]), (1100, 0));
    assert_eq!(eur["totals"]["basis"], Value::Null);

    let series = body_ok(
        &journal,
        &format!("/api/holdings/series?{FX_AS_OF}&valueIn=EUR&count=1"),
    )
    .await;
    assert_eq!(series["base"], "EUR");
    assert_eq!(canon(&series["points"][0]["marketValue"]), (1100, 0));

    // No `valueIn` is the default; an empty one asks for the bare-number
    // commodity `""`, which no price here reaches.
    let absent = body_ok(&journal, &format!("/api/holdings?{FX_AS_OF}")).await;
    assert_eq!(absent["base"], "$");
    let (status, _, _) = get_on(&journal, &format!("/api/holdings?{FX_AS_OF}&valueIn=")).await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "valueIn= is bare numbers, not the default"
    );
}

/// A `valueIn` that prices nothing in scope is a `400`, not an all-zero
/// portfolio: a typo and a real-but-unreachable commodity fail the same way.
#[tokio::test]
async fn holdings_value_in_that_prices_nothing_is_rejected() {
    let journal = reports_fixture("fx-cross-rates.journal");
    for symbol in ["EUR", "NOPE", "GBP"] {
        for route in ["/api/holdings", "/api/holdings/series"] {
            let (status, _, _) =
                get_on(&journal, &format!("{route}?{FX_AS_OF}&valueIn={symbol}")).await;
            assert_eq!(
                status,
                StatusCode::BAD_REQUEST,
                "{route}?valueIn={symbol} must be refused, not answered with zeros"
            );
        }
    }
    // The body names the parameter's value and says why.
    let request = axum::http::Request::builder()
        .method("GET")
        .uri(format!("/api/holdings?{FX_AS_OF}&valueIn=NOPE"))
        .body(Body::empty())
        .expect("request builds");
    let response = ledgeline::app(&journal)
        .oneshot(request)
        .await
        .expect("router responds");
    let bytes = http_body_util::BodyExt::collect(response.into_body())
        .await
        .expect("body collects")
        .to_bytes();
    let message = String::from_utf8_lossy(&bytes);
    assert!(message.contains("NOPE"), "{message}");
    assert!(message.contains("no price directive"), "{message}");

    // …but a commodity that DOES price the portfolio is fine.
    let ok = body_ok(&journal, &format!("/api/holdings?{FX_AS_OF}&valueIn=$")).await;
    assert_eq!(ok["base"], "$");
}

/// With no `valueIn`, each holding is in the currency it is quoted in. VTI is
/// priced in `$` and in EUR on the same day, so it reads in `$`, the currency
/// it was bought in, and its basis needs no rate. (hledger's `-V` takes the
/// later-declared price, EUR, and leaves the basis unconverted.) The `D`
/// directive no longer chooses: the Holdings page has no main currency.
#[tokio::test]
async fn holdings_falls_back_to_the_d_directive() {
    let declared = reports_fixture("fx-cross-rates-declared.journal");
    assert_eq!(
        declared.default_commodity.as_ref().map(|c| c.0.as_str()),
        Some("$")
    );
    let body = body_ok(&declared, &format!("/api/holdings?{FX_AS_OF}")).await;
    assert_eq!(body["base"], "$", "bought in `$`, so read in `$`");
    // hledger 1.52: `bal --value=end,'$'` → $1,200.00 assets:broker:vti.
    assert_eq!(canon(&body["totals"]["marketValue"]), (1200, 0));
    assert_eq!(canon(&body["totals"]["basis"]), (1200, 0));
    assert_eq!(
        body_ok(
            &declared,
            &format!("/api/holdings/series?{FX_AS_OF}&count=1")
        )
        .await["base"],
        "$"
    );

    let without_d = reports_fixture("fx-cross-rates.journal");
    assert_eq!(without_d.default_commodity, None);
    let sample = sample_journal();
    assert_eq!(
        sample.default_commodity, None,
        "the main fixture declares no `D`, so its base is unchanged"
    );
}

/// A `D` commodity that cannot price the portfolio changes nothing: as
/// recorded, the holding reads in the currency it is quoted in.
#[tokio::test]
async fn an_unusable_d_directive_falls_through_to_the_engine() {
    let text = std::fs::read_to_string(
        common::fixtures_dir()
            .join("reports")
            .join("fx-cross-rates.journal"),
    )
    .expect("fixture readable");
    let journal = ledgeline_core::parse_journal(&format!("D 1,00 EUR\n{text}"), "<inline>")
        .expect("journal parses");
    assert_eq!(
        journal.default_commodity.as_ref().map(|c| c.0.as_str()),
        Some("EUR")
    );
    let body = body_ok(&journal, &format!("/api/holdings?{FX_AS_OF}")).await;
    assert_eq!(body["base"], "$");
    assert_eq!(canon(&body["totals"]["marketValue"]), (1200, 0));
}

// ===========================================================================
// `since` — a series window the SPA cannot count by itself
// ===========================================================================

fn buckets(body: &Value) -> Vec<&str> {
    body["points"]
        .as_array()
        .expect("points")
        .iter()
        .map(|point| point["bucket"].as_str().expect("bucket"))
        .collect()
}

/// "All time" starts at the first stock activity in scope — the 2024-09-16 AAPL
/// buy — and `auto` draws its 23 months monthly.
#[tokio::test]
async fn since_inception_starts_at_the_first_holding_activity() {
    let journal = sample_journal();
    let body = body_ok(
        &journal,
        &format!("/api/holdings/series?asOf={AS_OF}&since=inception&interval=auto"),
    )
    .await;
    let keys = buckets(&body);
    assert_eq!(keys.len(), 23);
    assert_eq!(keys.first(), Some(&"2024-09"));
    assert_eq!(keys.last(), Some(&"2026-07"));
}

/// A week back, daily: eight points, the first on `since` itself.
#[tokio::test]
async fn since_a_date_counts_the_buckets_from_it() {
    let journal = sample_journal();
    let body = body_ok(
        &journal,
        &format!("/api/holdings/series?asOf={AS_OF}&since=2026-07-09&interval=daily"),
    )
    .await;
    let points = body["points"].as_array().expect("points");
    assert_eq!(points.len(), 8);
    assert_eq!(points[0]["date"], "2026-07-09");
    assert_eq!(points[7]["date"], AS_OF);
}

/// A dated window is the gain period's: its first point is taken AT `since`
/// (not at the end of `since`'s month), and is the market value the windowed
/// gain is measured against — the report's own value as of that date. Then
/// one point per month-end, the last at `asOf`.
#[tokio::test]
async fn a_dated_windows_first_point_is_the_gain_reference() {
    let journal = sample_journal();
    for (tab, total) in [("", "marketValue"), ("/other", "value")] {
        let series = body_ok(
            &journal,
            &format!("/api/holdings{tab}/series?asOf={AS_OF}&since=2025-07-16&interval=monthly"),
        )
        .await;
        let points = series["points"].as_array().expect("points");
        assert_eq!(points.len(), 13, "{tab}");
        assert_eq!(points[0]["date"], "2025-07-16", "{tab}");
        assert_eq!(points[1]["date"], "2025-08-31", "{tab}");
        assert_eq!(points[12]["date"], AS_OF, "{tab}");

        let at_start = body_ok(&journal, &format!("/api/holdings{tab}?asOf=2025-07-16")).await;
        assert_eq!(
            canon(&points[0]["marketValue"]),
            canon(&at_start["totals"][total]),
            "{tab}"
        );
    }
}

#[tokio::test]
async fn since_rejects_contradictory_or_oversized_windows() {
    let journal = sample_journal();
    for query in [
        // Two answers to "how long".
        "since=2026-01-01&count=3",
        // Nothing to size `auto` by.
        "interval=auto",
        // A start after the end.
        "since=2026-08-01",
        // 2,389 daily buckets.
        "since=2020-01-01&interval=daily",
        "since=not-a-date",
    ] {
        let (status, _, _) = get_on(
            &journal,
            &format!("/api/holdings/series?asOf={AS_OF}&{query}"),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{query}");
    }
}

/// The Other tab resolves `inception` against ITS rows: the house opened on
/// 2024-07-01, before any stock was bought.
#[tokio::test]
async fn other_series_since_inception_uses_the_other_tabs_first_activity() {
    let journal = sample_journal();
    let body = body_ok(
        &journal,
        &format!("/api/holdings/other/series?asOf={AS_OF}&since=inception&interval=auto"),
    )
    .await;
    assert_eq!(buckets(&body).first(), Some(&"2024-07"));
}

// ===========================================================================
// The Holdings page's view: as recorded per currency, Show in, the filter
// ===========================================================================

/// `fixtures/conversions/multi-currency.journal`: AAPL and VTI quoted in `$`,
/// SAP in `€`, among rupee, dollar and euro cash.
fn multi_currency() -> Journal {
    conversions_fixture("multi-currency.journal")
}

fn conversions_fixture(name: &str) -> Journal {
    let path = common::fixtures_dir().join("conversions").join(name);
    let text = std::fs::read_to_string(&path).expect("fixture readable");
    ledgeline_core::parse_journal(&text, &path.to_string_lossy()).expect("journal parses")
}

const MULTI_AS_OF: &str = "asOf=2026-06-30";

/// As recorded, each row says the currency it is in, the totals come per
/// currency, and `commodities` offers what the control can show them in.
#[tokio::test]
async fn as_recorded_rows_carry_their_currency_and_totals_come_per_currency() {
    let journal = multi_currency();
    let body = body_ok(&journal, &format!("/api/holdings?{MULTI_AS_OF}")).await;
    assert_eq!(body["base"], "$");
    assert_eq!(holding(&body, "AAPL")["currency"], "$");
    assert_eq!(holding(&body, "SAP")["currency"], "€");
    let by_currency = body["totalsByCurrency"]
        .as_array()
        .expect("totalsByCurrency");
    let currencies: Vec<&str> = by_currency
        .iter()
        .map(|entry| entry["currency"].as_str().expect("currency"))
        .collect();
    assert_eq!(currencies, vec!["$", "€"]);
    // hledger -f fixtures/conversions/multi-currency.journal bal assets:brokerage:de -V -e 2026-07-01 -N
    //   → €360.00
    assert_eq!(canon(&by_currency[1]["totals"]["marketValue"]), (360, 0));
    assert_eq!(
        body["commodities"]["present"],
        serde_json::json!(["$", "€"])
    );
    assert_eq!(body["commodities"]["hasCosts"], false);
    assert!(holding(&body, "SAP").get("priceGain").is_none());
    assert_eq!(body["meta"]["unpriced"], serde_json::json!([]));
}

/// `valueIn=₹` converts every row and splits a foreign-quoted gain:
///
/// ```text
/// hledger -f fixtures/conversions/multi-currency.journal bal assets:brokerage:de -X ₹ --infer-market-prices -e 2026-07-01 -N
///   ₹33,660.00
/// hledger -f fixtures/conversions/multi-currency.journal bal assets:brokerage:de -B --value=then,₹ --infer-market-prices -e 2026-07-01 -N
///   ₹30,759.80
/// ```
#[tokio::test]
async fn show_in_converts_and_splits_the_gain_over_http() {
    let journal = multi_currency();
    let body = body_ok(
        &journal,
        &format!("/api/holdings?{MULTI_AS_OF}&valueIn=%E2%82%B9"),
    )
    .await;
    assert_eq!(body["base"], "₹");
    let sap = holding(&body, "SAP");
    assert_eq!(sap["currency"], "₹");
    assert_eq!(canon(&sap["marketValue"]), (33_660, 0));
    assert_eq!(canon(&sap["basis"]), (307_598, 1));
    assert_eq!(canon(&sap["priceGain"]), (1_870, 0));
    assert_eq!(canon(&sap["currencyGain"]), (10_302, 1));
    assert!(body["totals"].get("priceGain").is_some());
    let series = body_ok(
        &journal,
        &format!("/api/holdings/series?{MULTI_AS_OF}&valueIn=%E2%82%B9&count=1"),
    )
    .await;
    assert_eq!(series["base"], "₹");
    assert!(series.get("notShown").is_none(), "everything converts");
}

/// The chart is drawn in one currency, and names the others.
#[tokio::test]
async fn the_series_names_the_currencies_it_leaves_out() {
    let journal = multi_currency();
    let series = body_ok(
        &journal,
        &format!("/api/holdings/series?{MULTI_AS_OF}&count=1"),
    )
    .await;
    assert_eq!(series["base"], "$");
    assert_eq!(series["notShown"], serde_json::json!(["€"]));
}

/// `only`/`except` keep holdings by the currency they are quoted in, matched
/// by currency: `EUR` keeps the `€` row.
#[tokio::test]
async fn the_currency_filter_keeps_holdings_by_quote_currency() {
    let journal = multi_currency();
    let body = body_ok(&journal, &format!("/api/holdings?{MULTI_AS_OF}&only=EUR")).await;
    let symbols: Vec<&str> = body["holdings"]
        .as_array()
        .expect("holdings")
        .iter()
        .map(|row| row["symbol"].as_str().expect("symbol"))
        .collect();
    assert_eq!(symbols, vec!["SAP"]);
    assert_eq!(body["base"], "€");
    let (status, _, _) = get_on(
        &journal,
        &format!("/api/holdings?{MULTI_AS_OF}&only=$&except=EUR"),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

/// Books kept in euros whose only stock is quoted in dollars are offered
/// their own money, and showing in it converts at the rate the dollars were
/// bought at (`$1,850.00 @@ €1,700.00`, kept to enough places to give the
/// total back):
///
/// ```text
/// hledger -f fixtures/conversions/euro-book.journal bal assets:broker -V -X € --infer-market-prices -e 2026-07-01 -N
///   €1,929.73
/// hledger -f fixtures/conversions/euro-book.journal bal assets:broker --gain -X € --infer-market-prices -e 2026-07-01 -N
///   €229.73
/// ```
#[tokio::test]
async fn a_book_is_offered_its_own_money_over_http() {
    let journal = conversions_fixture("euro-book.journal");
    let recorded = body_ok(&journal, "/api/holdings?asOf=2026-06-30").await;
    assert_eq!(recorded["commodities"]["present"], serde_json::json!(["$"]));
    assert_eq!(recorded["commodities"]["showIn"], serde_json::json!(["€"]));
    let euros = body_ok(&journal, "/api/holdings?asOf=2026-06-30&valueIn=%E2%82%AC").await;
    assert_eq!(euros["base"], "€");
    let aapl = holding(&euros, "AAPL");
    assert_eq!(aapl["currency"], "€");
    assert_eq!(cents(&aapl["marketValue"]), (192_973, 2));
    assert_eq!(cents(&aapl["gain"]), (22_973, 2));
    assert_eq!(euros["meta"]["fromCosts"].as_array().map(Vec::len), Some(1));
}

/// Holdings are always at market and their basis is their cost: an at-cost
/// view is a `400`, not a silently ignored parameter.
#[tokio::test]
async fn an_at_cost_view_of_holdings_is_refused() {
    let journal = multi_currency();
    for query in ["atCost=1", "value=cost"] {
        for route in [
            "/api/holdings",
            "/api/holdings/series",
            "/api/holdings/other",
        ] {
            let (status, _, _) = get_on(&journal, &format!("{route}?{MULTI_AS_OF}&{query}")).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{route}?{query}");
        }
    }
    // `value=market` and `value=none` both read as recorded.
    for value in ["market", "none"] {
        let body = body_ok(
            &journal,
            &format!("/api/holdings?{MULTI_AS_OF}&value={value}"),
        )
        .await;
        assert_eq!(body["base"], "$");
    }
}

/// A coin priced by what it cost, converted at a rate that itself comes from
/// what an exchange cost: every factor is a quotient with its own ten or
/// sixteen decimals, and the coin's quantity adds eight more.
const COIN_AT_COST: &str = "\
2026-01-02 exchange
    assets:bank:eur      €937.21 @@ $1,021.35
    assets:bank:usd

2026-01-03 coin
    assets:wallet        1.23456789 BTC @@ €91,234.56
    assets:bank:eur
";

#[tokio::test]
async fn a_coin_at_cost_converts_at_a_rate_from_a_cost() {
    let journal = ledgeline_core::parse_journal(COIN_AT_COST, "coin.journal").expect("parses");
    let body = body_ok(&journal, "/api/holdings?asOf=2026-02-01&valueIn=$").await;
    let coin = holding(&body, "BTC");
    // €91,234.56 at 1021.35/937.21.
    let (mantissa, places) = canon(&coin["marketValue"]);
    let value = mantissa as f64 / 10f64.powi(i32::try_from(places).expect("small"));
    assert!((value - 99_425.334_6).abs() < 0.01, "{coin}");
    assert!(coin["priceGain"].is_object(), "the split is kept: {coin}");
    for route in [
        "/api/holdings/series?asOf=2026-02-01&count=2&valueIn=$",
        "/api/insights?asOf=2026-02-01&valueIn=$",
    ] {
        body_ok(&journal, route).await;
    }
}

/// The per-unit price of a total cost is rounded, so the coin is worth a hair
/// less than it cost. That is not a loss worth listing.
#[tokio::test]
async fn a_holding_still_at_its_cost_is_no_mover() {
    let journal = ledgeline_core::parse_journal(COIN_AT_COST, "coin.journal").expect("parses");
    let body = body_ok(&journal, "/api/holdings?asOf=2026-02-01").await;
    assert_ne!(canon(&holding(&body, "BTC")["gain"]).0, 0, "{body}");
    assert_eq!(body["topLosers"], serde_json::json!([]), "{body}");
    assert_eq!(body["topGainers"], serde_json::json!([]), "{body}");
}
