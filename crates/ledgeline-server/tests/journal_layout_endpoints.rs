//! `GET /api/journal/layout` and the rows' `compact` flag (plan 52 D8, D9):
//! every row's posting lines and auto-rule flag, run-length encoded in display
//! order before any row loads. The rules themselves are pinned in
//! `ledgeline-core`'s `view::legs` tests; these pin what the route adds — the
//! same rows, order and `total` as `/rows`, the filter, pin and recognition
//! parameters, transfer and group rows, `--auto`, and the generation.
//!
//! The central check is [`assert_layout_matches_rows`]: the runs must decode
//! to exactly the rows `/rows` serves, row for row.

mod common;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use common::{fixture_journal, fixtures_dir};
use http_body_util::BodyExt;
use ledgeline::{AppDirs, AppState, router_with_state};
use ledgeline_core::parse_journal;
use serde_json::{Value, json};
use tower::ServiceExt;

static SEQ: AtomicU64 = AtomicU64::new(0);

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

fn state_of(text: &str) -> AppState {
    AppState::from_journal(&parse_journal(text, "inline.journal").expect("parses"))
}

fn long_entries_state() -> AppState {
    let path = fixtures_dir().join("journal-view/long-entries.journal");
    let text = std::fs::read_to_string(&path).expect("fixture readable");
    AppState::from_journal(&parse_journal(&text, &path.to_string_lossy()).expect("parses"))
}

/// A scratch copy of the files of `fixtures/<fixture>`.
fn fixture_copy(fixture: &str, files: &[&str]) -> PathBuf {
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir()
        .join("ledgeline-layout-endpoint-tests")
        .join(format!("{}-{seq}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    let source = fixtures_dir().join(fixture);
    for name in files {
        std::fs::copy(source.join(name), dir.join(name)).expect("copy fixture");
    }
    dir
}

fn state_at(dir: &Path, main: &str) -> (AppState, tempfile::TempDir) {
    let scratch = tempfile::TempDir::new().expect("scratch app dirs");
    let state = AppState::from_journal_path(dir.join(main))
        .expect("editor opens")
        .with_app_dirs(AppDirs::under(scratch.path()));
    (state, scratch)
}

/// The `(lines, compact)` a served row should have: a recognition group row
/// 0 lines, a transfer row its 2 real legs, any other row `max(1, amounts)`
/// per posting it carries (generated ones included).
fn shape_of(row: &Value) -> (u64, bool) {
    let compact = row["compact"].as_bool().expect("every row has compact");
    let lines = if row.get("recognitionGroup").is_some() {
        0
    } else if row.get("transfer").is_some() {
        2
    } else {
        row["postings"]
            .as_array()
            .expect("postings")
            .iter()
            .map(|posting| posting["amounts"].as_array().map_or(0, Vec::len).max(1) as u64)
            .sum()
    };
    (lines, compact)
}

/// The runs decoded to one `(lines, compact)` per row.
fn decode(layout: &Value) -> Vec<(u64, bool)> {
    layout["runs"]
        .as_array()
        .expect("runs")
        .iter()
        .flat_map(|run| {
            let lines = run[0].as_u64().expect("lines");
            let compact = run[1].as_bool().expect("compact");
            let count = run[2].as_u64().expect("count");
            assert!(count > 0, "no empty run: {run}");
            std::iter::repeat_n((lines, compact), count as usize)
        })
        .collect()
}

/// `/layout?{query}` describes `/rows?{query}` row for row: same generation,
/// same total, one decoded shape per served row, and maximal runs (no two
/// neighbours equal). Returns the layout.
async fn assert_layout_matches_rows(state: &AppState, query: &str) -> Value {
    let layout = json(state, &format!("/api/journal/layout?{query}")).await;
    let rows = json(state, &format!("/api/journal/rows?limit=1000&{query}")).await;
    assert_eq!(layout["generation"], rows["generation"], "{query}");
    assert_eq!(layout["total"], rows["total"], "{query}");
    let served: Vec<(u64, bool)> = rows["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .map(shape_of)
        .collect();
    assert_eq!(decode(&layout), served, "{query}");
    let runs = layout["runs"].as_array().expect("runs");
    assert!(
        runs.windows(2)
            .all(|pair| (&pair[0][0], &pair[0][1]) != (&pair[1][0], &pair[1][1])),
        "runs are maximal: {layout}"
    );
    layout
}

#[tokio::test]
async fn the_long_entries_take_a_line_per_posting_newest_first() {
    let state = long_entries_state();
    let layout = assert_layout_matches_rows(&state, "").await;
    assert_eq!(layout["total"], 3);
    assert_eq!(
        layout["runs"],
        json!([[6, false, 1], [7, false, 1], [10, false, 1]]),
        "prepaid amortization, payroll run, revenue recognition"
    );
    let oldest = assert_layout_matches_rows(&state, "order=asc").await;
    assert_eq!(
        oldest["runs"],
        json!([[10, false, 1], [7, false, 1], [6, false, 1]])
    );
}

#[tokio::test]
async fn the_sample_journal_layout_matches_its_rows() {
    let state = AppState::from_journal(&fixture_journal());
    let layout = assert_layout_matches_rows(&state, "").await;
    assert_eq!(layout["total"], 280);
    let decoded = decode(&layout);
    assert!(decoded.iter().any(|shape| shape.1), "some rows are compact");
    assert!(decoded.iter().any(|shape| !shape.1), "some rows expand");
    assert!(
        layout["runs"].as_array().expect("runs").len() < 280,
        "neighbouring rows merge"
    );
    let summary = json(&state, "/api/journal/summary").await;
    assert_eq!(layout["total"], summary["total"]);
    assert_eq!(layout["generation"], summary["generation"]);
}

#[tokio::test]
async fn a_filter_change_changes_the_layout() {
    let state = long_entries_state();
    let payroll = assert_layout_matches_rows(&state, "accounts=expenses:payroll").await;
    assert_eq!(payroll["total"], 1);
    assert_eq!(payroll["runs"], json!([[7, false, 1]]));

    let searched = assert_layout_matches_rows(&state, "q=northwind").await;
    assert_eq!(searched["runs"], json!([[10, false, 1]]));

    let dated = assert_layout_matches_rows(&state, "from=2026-02-01&to=2026-02-27").await;
    assert_eq!(dated["runs"], json!([[7, false, 1]]));

    let none = assert_layout_matches_rows(&state, "q=nothing-matches-this").await;
    assert_eq!(none["total"], 0);
    assert_eq!(none["runs"], json!([]));

    // A sample-journal filter, for a wider list.
    let sample = AppState::from_journal(&fixture_journal());
    assert_layout_matches_rows(&sample, "accounts=expenses:food").await;
    assert_layout_matches_rows(&sample, "from=2026-01-01&order=asc").await;
}

#[tokio::test]
async fn compact_rows_stay_compact_and_flows_with_virtual_legs_do_not() {
    let state = state_of(
        "2026-01-01 Groceries\n    expenses:food  $10\n    assets:cash\n\n\
         2026-01-02 Coffee\n    expenses:food  $3\n    assets:cash\n\n\
         2026-01-03 Budgeted\n    expenses:food  $5\n    assets:cash  $-5\n    (budget:food)  $-5\n\n\
         2026-01-04 Rent\n    expenses:rent  $1000\n    assets:cash\n",
    );
    let layout = assert_layout_matches_rows(&state, "").await;
    assert_eq!(
        layout["runs"],
        json!([[2, true, 1], [3, false, 1], [2, true, 2]])
    );
    let rows = json(&state, "/api/journal/rows").await;
    let compact: Vec<bool> = rows["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .map(|row| row["compact"].as_bool().expect("compact"))
        .collect();
    assert_eq!(compact, [true, false, true, true]);
}

/// A collapsed transfer row is two compact lines; with `collapse=false` its
/// halves are ordinary rows; each half carries its own `compact`.
#[tokio::test]
async fn a_transfer_row_is_two_compact_lines() {
    let state = state_of(
        "account transfers  ; clearing:\n\n\
         2026-03-01 Out\n    assets:checking  $-50\n    transfers:bank    $50  ; match:pair01\n\n\
         2026-03-03 In\n    assets:savings    $50\n    transfers:bank   $-50  ; match:pair01\n\n\
         2026-03-05 Split\n    expenses:a  $1\n    expenses:b  $1\n    assets:checking\n",
    );
    let layout = assert_layout_matches_rows(&state, "").await;
    assert_eq!(layout["total"], 2);
    assert_eq!(layout["runs"], json!([[3, false, 1], [2, true, 1]]));

    let rows = json(&state, "/api/journal/rows").await;
    let transfer = &rows["rows"][1];
    assert!(transfer.get("transfer").is_some(), "{transfer}");
    for half in transfer["transfer"]["halves"].as_array().expect("halves") {
        assert_eq!(half["compact"], true, "{half}");
    }

    let flat = assert_layout_matches_rows(&state, "collapse=false").await;
    assert_eq!(flat["total"], 3);
    assert_eq!(flat["runs"], json!([[3, false, 1], [2, true, 2]]));
}

/// Recognition month rows (plan 45 D8) are 0 lines; `expand`, `hide` and
/// `show` and a pin (which turns grouping off) move the layout exactly as
/// they move the rows.
#[tokio::test]
async fn recognition_modes_and_a_pin_follow_the_rows() {
    let dir = fixture_copy(
        "accrual",
        &[
            "books.journal",
            "books-2025.journal",
            "recognition.journal",
            "ledgeline.toml",
        ],
    );
    let (state, _scratch) = state_at(&dir, "books.journal");
    let grouped = assert_layout_matches_rows(&state, "").await;
    assert!(
        decode(&grouped).contains(&(0, true)),
        "a group row is 0 compact lines"
    );
    let rows = json(&state, "/api/journal/rows?limit=1000").await;
    let month = rows["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .find_map(|row| row["recognitionGroup"]["month"].as_str())
        .expect("a group row")
        .to_string();
    for query in [
        format!("expand={month}"),
        "recognition=hide".to_string(),
        "recognition=show".to_string(),
        "balance=assets".to_string(),
    ] {
        let layout = assert_layout_matches_rows(&state, &query).await;
        assert_ne!(layout["runs"], grouped["runs"], "{query} moves the layout");
    }
}

/// Under `--auto` the generated postings are drawn, so they add lines; they
/// never decide `compact`.
#[tokio::test]
async fn generated_postings_add_lines_under_auto() {
    let with_auto = fixture_copy(
        "auto-postings",
        &["main.journal", "rules.journal", "hledger.conf"],
    );
    let without = fixture_copy("auto-postings", &["main.journal", "rules.journal"]);
    let (on, _a) = state_at(&with_auto, "main.journal");
    let (off, _b) = state_at(&without, "main.journal");
    let on_layout = assert_layout_matches_rows(&on, "").await;
    let off_layout = assert_layout_matches_rows(&off, "").await;
    assert_eq!(on_layout["total"], off_layout["total"]);
    let (on_rows, off_rows) = (decode(&on_layout), decode(&off_layout));
    assert!(
        on_rows.iter().zip(&off_rows).any(|(on, off)| on.0 > off.0),
        "a generated posting adds a line"
    );
    let on_compact: Vec<bool> = on_rows.iter().map(|shape| shape.1).collect();
    let off_compact: Vec<bool> = off_rows.iter().map(|shape| shape.1).collect();
    assert_eq!(
        on_compact, off_compact,
        "generated postings never decide D8"
    );
}

/// A new snapshot is a new generation with its own layout; the old `ETag`
/// stops revalidating.
#[tokio::test]
async fn an_edit_publishes_a_new_generation() {
    let state = state_of("2026-01-01 One\n    expenses:food  $10\n    assets:cash\n");
    let (status, headers, body) = get_with(&state, "/api/journal/layout", &[]).await;
    assert_eq!(status, StatusCode::OK);
    let before: Value = serde_json::from_slice(&body).expect("JSON");
    assert_eq!(before["runs"], json!([[2, true, 1]]));
    let etag = headers
        .get(header::ETAG)
        .and_then(|v| v.to_str().ok())
        .expect("an ETag")
        .to_string();
    let (again, _, empty) = get_with(
        &state,
        "/api/journal/layout",
        &[(header::IF_NONE_MATCH, &etag)],
    )
    .await;
    assert_eq!(again, StatusCode::NOT_MODIFIED);
    assert!(empty.is_empty());

    let next = parse_journal(
        "2026-01-01 One\n    expenses:food  $10\n    assets:cash\n\n\
         2026-01-02 Two\n    expenses:a  $1\n    expenses:b  $1\n    assets:cash\n",
        "inline.journal",
    )
    .expect("parses");
    state.replace_journal(&Arc::new(next));
    let (status, _, body) = get_with(
        &state,
        "/api/journal/layout",
        &[(header::IF_NONE_MATCH, &etag)],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "the old ETag no longer matches");
    let after: Value = serde_json::from_slice(&body).expect("JSON");
    assert_ne!(after["generation"], before["generation"]);
    assert_eq!(after["total"], 2);
    assert_eq!(after["runs"], json!([[3, false, 1], [2, true, 1]]));
}

#[tokio::test]
async fn layout_refuses_what_rows_refuses() {
    let state = long_entries_state();
    for uri in [
        "/api/journal/layout?order=sideways",
        "/api/journal/layout?recognition=folded",
        "/api/journal/layout?from=yesterday",
    ] {
        let (status, _, _) = get_with(&state, uri, &[]).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{uri}");
    }
}
