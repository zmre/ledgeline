//! What a journal that stops parsing does to an open Ledgeline: the last good
//! books stay up, `/api/journal` says what is wrong and where, and once the
//! file reads again so does everything, editing included.

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt;
use ledgeline::{AppState, Refreshed, router_with_state};
use serde_json::{Value, json};
use std::path::Path;
use tempfile::TempDir;
use tower::ServiceExt;

const GOOD: &str = "2026-01-01 opening\n    assets:bank   $1000.00\n    equity:opening\n";
const BROKEN: &str = "2026-01-01 opening\n    assets:bank   $10x00.00\n    equity:opening\n";

async fn send(
    state: &AppState,
    method: &str,
    uri: &str,
    etag: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Option<String>, Value) {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(etag) = etag {
        builder = builder.header(header::IF_NONE_MATCH, etag);
    }
    let request = match body {
        Some(json) => builder
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(json.to_string())),
        None => builder.body(Body::empty()),
    }
    .expect("request builds");
    let response = router_with_state(state.clone())
        .oneshot(request)
        .await
        .expect("router responds");
    let status = response.status();
    let etag = response
        .headers()
        .get(header::ETAG)
        .and_then(|tag| tag.to_str().ok())
        .map(str::to_string);
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("body collects")
        .to_bytes();
    let text = String::from_utf8_lossy(&bytes).into_owned();
    (
        status,
        etag,
        serde_json::from_str(&text).unwrap_or(Value::String(text)),
    )
}

async fn info(state: &AppState) -> Value {
    let (status, _, body) = send(state, "GET", "/api/journal", None, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body
}

async fn add(state: &AppState) -> (StatusCode, Value) {
    let body = json!({
        "date": "2026-02-01",
        "status": "cleared",
        "description": "Coffee",
        "postings": [
            { "account": "expenses:coffee",
              "amount": { "commodity": "$", "quantity": { "mantissa": "500", "places": 2 } } },
            { "account": "assets:bank" }
        ]
    });
    let (status, _, answer) = send(state, "POST", "/api/transactions", None, Some(body)).await;
    (status, answer)
}

fn open(dir: &Path, text: &str) -> (std::path::PathBuf, AppState) {
    let main = dir.join("main.journal");
    std::fs::write(&main, text).expect("write");
    let state = AppState::from_journal_path(&main).expect("opens");
    (main, state)
}

#[tokio::test]
async fn editing_comes_back_once_the_journal_reads_again() {
    let dir = TempDir::new().expect("temp dir");
    let (main, state) = open(dir.path(), GOOD);

    std::fs::write(&main, BROKEN).expect("break it");
    state.refresh().expect_err("does not parse");
    assert_eq!(info(&state).await["txnCount"], json!(1), "still served");

    std::fs::write(&main, GOOD).expect("fix it");
    assert!(matches!(state.refresh(), Ok(Refreshed::Reloaded)));
    assert!(state.editing_enabled());
    let (status, body) = add(&state).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let text = std::fs::read_to_string(&main).expect("read");
    assert!(text.contains("Coffee"), "{text}");
}

/// Recovering must not re-resolve the journal: a link swapped in at it while
/// the editor was unbound is refused, not adopted.
#[cfg(unix)]
#[tokio::test]
async fn recovering_does_not_follow_a_link_swapped_in_meanwhile() {
    let dir = TempDir::new().expect("temp dir");
    let (main, state) = open(dir.path(), GOOD);
    std::fs::write(&main, BROKEN).expect("break it");
    state.refresh().expect_err("does not parse");

    let victim = dir.path().join("victim.rc");
    std::fs::write(&victim, GOOD).expect("victim");
    std::fs::remove_file(&main).expect("remove");
    std::os::unix::fs::symlink(&victim, &main).expect("link");
    state.refresh().expect_err("a link is refused");
    assert!(!state.editing_enabled());
    let (status, _) = add(&state).await;
    assert!(!status.is_success(), "{status}");
    assert_eq!(std::fs::read_to_string(&victim).expect("victim"), GOOD);
}

#[tokio::test]
async fn the_journal_info_says_what_a_failed_reload_met_and_where() {
    let dir = TempDir::new().expect("temp dir");
    let (main, state) = open(dir.path(), GOOD);
    let (_, clean_tag, before) = send(&state, "GET", "/api/journal", None, None).await;
    assert_eq!(before.get("reloadError"), None);

    std::fs::write(&main, BROKEN).expect("break it");
    state.refresh().expect_err("does not parse");
    // A client holding the last good answer is told, not answered 304.
    let (status, tag, body) = send(&state, "GET", "/api/journal", clean_tag.as_deref(), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["reloadError"]["file"], json!("main.journal"), "{body}");
    assert_eq!(body["reloadError"]["line"], json!(2), "{body}");
    let message = body["reloadError"]["message"].as_str().expect("a message");
    assert!(message.contains("10x00.00"), "{message}");
    assert!(
        !body["reloadError"]
            .to_string()
            .contains(&*dir.path().file_name().expect("name").to_string_lossy()),
        "no folder is named: {body}"
    );
    // The books are the same ones: no view has a reason to fetch again.
    assert_eq!(body["generation"], before["generation"]);
    let (status, ..) = send(&state, "GET", "/api/journal", tag.as_deref(), None).await;
    assert_eq!(status, StatusCode::NOT_MODIFIED);

    std::fs::write(&main, GOOD).expect("fix it");
    state.refresh().expect("reads again");
    assert_eq!(info(&state).await.get("reloadError"), None);
}

/// The broken file may be one the last good books never read. It is named from
/// the journal's folder, and watched, or fixing it would go unnoticed.
#[tokio::test]
async fn an_error_in_a_newly_included_file_names_and_watches_it() {
    let dir = TempDir::new().expect("temp dir");
    let (main, state) = open(dir.path(), GOOD);
    std::fs::create_dir(dir.path().join("sub")).expect("sub");
    let extra = dir.path().join("sub/extra.journal");
    std::fs::write(&extra, BROKEN).expect("write");
    std::fs::write(&main, format!("include sub/extra.journal\n{GOOD}")).expect("include it");
    state.refresh().expect_err("does not parse");

    let problem = &info(&state).await["reloadError"];
    assert_eq!(problem["file"], json!("sub/extra.journal"), "{problem}");
    let extra = extra.canonicalize().expect("canonical");
    assert!(
        state
            .watched_files()
            .iter()
            .any(|file| file.canonicalize().is_ok_and(|file| file == extra)),
        "{:?}",
        state.watched_files()
    );
}

/// File → New and File → Open bind other books: the old ones' error goes.
#[tokio::test]
async fn opening_other_books_drops_the_error() {
    let dir = TempDir::new().expect("temp dir");
    let (main, state) = open(dir.path(), GOOD);
    std::fs::write(&main, BROKEN).expect("break it");
    state.refresh().expect_err("does not parse");
    let other = dir.path().join("other.journal");
    std::fs::write(&other, GOOD).expect("write");
    state.rebind_editor(&other).expect("opens");
    assert_eq!(info(&state).await.get("reloadError"), None);
}
