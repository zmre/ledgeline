//! Hiding problems over HTTP: the `hidden` block and `?hidden=1` on
//! `/api/diagnostics`, `POST /api/diagnostics/ignore` (the server-side
//! `problems:` tag merge), `POST /api/books/ignore-problems-through`, a hand
//! edit of `ledgeline.toml` picked up by a refresh, and the Unknowns queue
//! agreeing with the drawer. Synthetic journals in temp dirs only.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use ledgeline::{AppDirs, AppState, router_with_state};
use serde_json::{Value, json};
use tower::ServiceExt;

const TODAY: &str = "2026-06-30";

static SEQ: AtomicU64 = AtomicU64::new(0);

const JOURNAL: &str = "\
account assets:bank       ; type: C
account expenses          ; type: X
account equity            ; type: E

2026-01-02 Opening
    assets:bank       $1000
    equity

2026-01-10 ! Old pending  ; problems: pending
    expenses:food     $5
    assets:bank

2026-02-10 ! Older unknown
    expenses:unknown  $5
    assets:bank

2026-05-10 ! Recent unknown
    expenses:unknown  $7
    assets:bank

2026-05-11 Broken  ; problems: ignore
    expenses:food     $5
    assets:bank      $-4
";

/// A scratch folder holding `books.journal` (and `ledgeline.toml` when given).
fn scratch(toml: Option<&str>) -> PathBuf {
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir()
        .join("ledgeline-problems-endpoint-tests")
        .join(format!("{}-{seq}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    std::fs::write(dir.join("books.journal"), JOURNAL).expect("journal");
    if let Some(toml) = toml {
        std::fs::write(dir.join("ledgeline.toml"), toml).expect("toml");
    }
    dir
}

fn state_in(dir: &Path) -> (AppState, tempfile::TempDir) {
    let app_dirs = tempfile::TempDir::new().expect("scratch app dirs");
    let state = AppState::from_journal_path(dir.join("books.journal"))
        .expect("editor opens")
        .with_app_dirs(AppDirs::under(app_dirs.path()));
    (state, app_dirs)
}

fn read(dir: &Path, name: &str) -> String {
    std::fs::read_to_string(dir.join(name)).unwrap_or_default()
}

async fn send(
    state: &AppState,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let builder = Request::builder().method(method).uri(uri);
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
    (
        status,
        serde_json::from_slice(&bytes)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned())),
    )
}

async fn get(state: &AppState, uri: &str) -> Value {
    let (status, body) = send(state, "GET", uri, None).await;
    assert_eq!(status, StatusCode::OK, "GET {uri}: {body}");
    body
}

async fn diagnostics(state: &AppState, hidden: bool) -> Value {
    let flag = if hidden { "&hidden=1" } else { "" };
    get(state, &format!("/api/diagnostics?today={TODAY}{flag}")).await
}

async fn unknowns(state: &AppState) -> (Value, String) {
    let body = get(
        state,
        &format!("/api/review/queue?kind=unknowns&today={TODAY}"),
    )
    .await;
    let generation = body["generation"].as_str().expect("generation").to_string();
    (body["total"].clone(), generation)
}

/// `(tindex, rule)` of every listed finding (with its `hidden` mark).
fn listed(body: &Value) -> Vec<(u64, String, Option<String>)> {
    body["diagnostics"]
        .as_array()
        .expect("diagnostics")
        .iter()
        .filter_map(|d| {
            Some((
                d["tindex"].as_u64()?,
                d["rule"].as_str()?.to_string(),
                d.get("hidden").and_then(Value::as_str).map(str::to_string),
            ))
        })
        .collect()
}

fn has(body: &Value, tindex: u64, rule: &str) -> bool {
    listed(body)
        .iter()
        .any(|(at, named, _)| *at == tindex && named == rule)
}

#[tokio::test]
async fn hidden_findings_are_counted_and_listed_on_request() {
    let dir = scratch(None);
    let (state, _app) = state_in(&dir);
    let body = diagnostics(&state, false).await;
    assert!(!has(&body, 2, "pending"), "the tag hides it");
    assert!(has(&body, 5, "unbalanced"), "an error is never hidden");
    assert_eq!(body["hidden"]["count"], 1);
    assert_eq!(body["hidden"]["byTag"], 1);
    assert_eq!(body["hidden"]["byDate"], 0);
    assert_eq!(body["hidden"]["through"], Value::Null);
    assert_eq!(body["hidden"]["closedThrough"], Value::Null);
    // The badge's count-only answer carries the block too.
    let badge = get(&state, &format!("/api/diagnostics?today={TODAY}&limit=0")).await;
    assert_eq!(badge["hidden"]["count"], 1);
    assert_eq!(badge["count"], body["count"]);

    let shown = diagnostics(&state, true).await;
    assert_eq!(shown["count"], body["count"], "count stays the visible one");
    assert!(
        listed(&shown).contains(&(2, "pending".to_string(), Some("tag".to_string()))),
        "{shown}"
    );
    let (status, _) = send(
        &state,
        "GET",
        &format!("/api/diagnostics?today={TODAY}&hidden=maybe"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

/// A book whose problems are about file LINES, not entries: an `end` hledger 2
/// refuses, an `assert` rule that fails once February is past, and one
/// Ledgeline can't check.
const FILE_LINES: &str = "\
2026-01-05 salary
    assets:bank       $10
    income:salary

2026-03-02 salary
    assets:bank       $10
    income:salary

end apply account
assert some monthly to this month  income:salary
assert none  any:'assets amt:<0'
";

/// `(rule, severity, message)` of every listed finding with neither anchor.
fn file_findings(body: &Value) -> Vec<(String, String, String)> {
    body["diagnostics"]
        .as_array()
        .expect("diagnostics")
        .iter()
        .filter(|d| d.get("tindex").is_none() && d.get("txnIndex").is_none())
        .filter(|d| d.get("account").is_none())
        .map(|d| {
            let text = |key: &str| d[key].as_str().expect(key).to_string();
            (text("rule"), text("severity"), text("message"))
        })
        .collect()
}

#[tokio::test]
async fn findings_about_a_file_line_are_counted_listed_and_never_hidden() {
    // The cutoff hides by date, and these have none: it must not hide them.
    let dir = scratch(Some("[books]\nignore-problems-through = \"2099-12-31\"\n"));
    std::fs::write(dir.join("books.journal"), FILE_LINES).expect("journal");
    let (state, _app) = state_in(&dir);

    let march = get(&state, "/api/diagnostics?today=2026-03-15").await;
    let found = file_findings(&march);
    let expected = [
        ("strict-syntax", "error", 9),
        ("assert-rule", "error", 10),
        ("assert-rule", "warning", 11),
    ];
    assert_eq!(found.len(), expected.len(), "{march}");
    for ((rule, severity, message), (want_rule, want_severity, line)) in found.iter().zip(expected)
    {
        assert_eq!(
            (rule.as_str(), severity.as_str()),
            (want_rule, want_severity)
        );
        // Located by the message alone: the file, then the line.
        let location = message.split(": ").next().unwrap_or_default();
        assert!(
            location.ends_with(&format!("books.journal:{line}")),
            "{message}"
        );
    }
    assert_eq!(march["count"], 3, "the badge counts what the drawer lists");
    assert_eq!(march["maxSeverity"], "error");
    assert_eq!(march["hidden"]["count"], 0, "{march}");

    // The `assert` rule reads the REQUEST's today: by 2026-02-10 only January
    // is past, and it had a salary.
    let february = get(&state, "/api/diagnostics?today=2026-02-10").await;
    let rules: Vec<String> = file_findings(&february)
        .into_iter()
        .map(|(rule, severity, _)| format!("{rule} {severity}"))
        .collect();
    assert_eq!(
        rules,
        ["strict-syntax error", "assert-rule warning"],
        "{february}"
    );
    assert_eq!(february["count"], 2);
    // The cutoff is in force: it hides March's entry, dated past February's
    // today, and still none of the file findings beside it.
    assert_eq!(february["hidden"]["byDate"], 1, "{february}");
}

#[tokio::test]
async fn ignoring_merges_into_the_tag_on_disk() {
    let dir = scratch(None);
    let (state, _app) = state_in(&dir);
    let (_, generation) = unknowns(&state).await;
    assert!(has(&diagnostics(&state, false).await, 3, "pending"));

    // One rule on an untagged transaction, then a second one merged in.
    let (status, body) = send(
        &state,
        "POST",
        "/api/diagnostics/ignore",
        Some(json!({"tindex": 3, "rule": "pending", "generation": generation})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["value"], "pending");
    let generation = body["generation"].as_str().expect("generation").to_string();
    let (status, body) = send(
        &state,
        "POST",
        "/api/diagnostics/ignore",
        Some(json!({"tindex": 3, "rule": "uncategorized", "generation": generation})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["value"], "pending uncategorized");
    let text = read(&dir, "books.journal");
    assert!(
        text.contains("2026-02-10 ! Older unknown  ; problems:pending uncategorized\n"),
        "{text}"
    );
    let after = diagnostics(&state, false).await;
    assert!(!has(&after, 3, "pending") && !has(&after, 3, "uncategorized"));
    // The queue follows the drawer.
    let (total, generation) = unknowns(&state).await;
    assert_eq!(total, 1);
    assert_eq!(diagnostics(&state, false).await["hidden"]["byTag"], 3);

    // A stale generation is refused, and nothing is written.
    let before = read(&dir, "books.journal");
    let (status, _) = send(
        &state,
        "POST",
        "/api/diagnostics/ignore",
        Some(json!({"tindex": 4, "rule": null, "generation": "stale"})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(read(&dir, "books.journal"), before);

    // `null` hides every rule.
    let (status, body) = send(
        &state,
        "POST",
        "/api/diagnostics/ignore",
        Some(json!({"tindex": 4, "rule": null, "generation": generation})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["value"], "ignore");
    let after = diagnostics(&state, false).await;
    assert!(!listed(&after).iter().any(|(at, _, _)| *at == 4), "{after}");

    // Already hidden: answered without a write.
    let generation = body["generation"].as_str().expect("generation").to_string();
    let before = read(&dir, "books.journal");
    let (status, body) = send(
        &state,
        "POST",
        "/api/diagnostics/ignore",
        Some(json!({"tindex": 4, "rule": "pending", "generation": generation})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["generation"], generation.as_str());
    assert_eq!(read(&dir, "books.journal"), before);

    for (request, expected) in [
        (
            json!({"tindex": 99, "rule": "pending", "generation": generation}),
            StatusCode::NOT_FOUND,
        ),
        (
            json!({"tindex": 4, "rule": "two words", "generation": generation}),
            StatusCode::BAD_REQUEST,
        ),
        (
            json!({"tindex": 4, "rule": "a,b", "generation": generation}),
            StatusCode::BAD_REQUEST,
        ),
    ] {
        let (status, body) = send(&state, "POST", "/api/diagnostics/ignore", Some(request)).await;
        assert_eq!(status, expected, "{body}");
    }
}

#[tokio::test]
async fn the_cutoff_is_written_to_ledgeline_toml_and_hides_by_date() {
    let toml = "# mine\n[books]\nclosed-through = \"2026-03-31\"  # the lock\n";
    let dir = scratch(Some(toml));
    let (state, _app) = state_in(&dir);
    let body = diagnostics(&state, false).await;
    assert_eq!(body["hidden"]["closedThrough"], "2026-03-31");
    assert_eq!(unknowns(&state).await.0, 2);

    let (status, set) = send(
        &state,
        "POST",
        "/api/books/ignore-problems-through",
        Some(json!({"date": "2026-03-31"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{set}");
    assert_eq!(set["through"], "2026-03-31");
    let written = read(&dir, "ledgeline.toml");
    assert!(written.starts_with(toml), "{written}");
    assert!(written.contains("ignore-problems-through = \"2026-03-31\""));

    let body = diagnostics(&state, false).await;
    assert_eq!(body["hidden"]["through"], "2026-03-31");
    assert!(body["hidden"]["byDate"].as_u64().expect("byDate") >= 1);
    assert!(!has(&body, 3, "pending") && !has(&body, 3, "uncategorized"));
    assert!(has(&body, 4, "uncategorized"), "after the cutoff stays");
    assert_eq!(unknowns(&state).await.0, 1, "the queue follows the cutoff");

    // Cleared: every other byte as it was.
    let (status, cleared) = send(
        &state,
        "POST",
        "/api/books/ignore-problems-through",
        Some(json!({"date": null})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{cleared}");
    assert_eq!(cleared["through"], Value::Null);
    assert_eq!(read(&dir, "ledgeline.toml"), toml);

    let (status, _) = send(
        &state,
        "POST",
        "/api/books/ignore-problems-through",
        Some(json!({"date": "2026-02-30"})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn the_cutoff_creates_ledgeline_toml_when_missing() {
    let dir = scratch(None);
    let (state, _app) = state_in(&dir);
    let (status, body) = send(
        &state,
        "POST",
        "/api/books/ignore-problems-through",
        Some(json!({"date": "2026-01-31"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let written = read(&dir, "ledgeline.toml");
    assert!(written.starts_with("# Ledgeline settings"), "{written}");
    assert!(written.contains("[books]\nignore-problems-through = \"2026-01-31\""));
}

#[tokio::test]
async fn a_hand_edit_of_the_cutoff_republishes() {
    let dir = scratch(Some("[books]\n"));
    let (state, _app) = state_in(&dir);
    let before = diagnostics(&state, false).await;
    assert_eq!(before["hidden"]["byDate"], 0);
    std::fs::write(
        dir.join("ledgeline.toml"),
        "[books]\nignore-problems-through = \"2026-12-31\"\n",
    )
    .expect("hand edit");
    assert!(matches!(
        state.refresh().expect("refresh"),
        ledgeline::Refreshed::Reloaded
    ));
    let after = diagnostics(&state, false).await;
    assert_eq!(after["hidden"]["through"], "2026-12-31");
    // Everything but the error is dated through the cutoff.
    assert!(
        listed(&after)
            .iter()
            .all(|(_, rule, _)| rule == "unbalanced"),
        "{after}"
    );
}
