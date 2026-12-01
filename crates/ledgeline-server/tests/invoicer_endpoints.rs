//! `GET /api/invoicer` and `POST /api/invoicer/open`: the Invoices page's
//! "Open Ledgeline Invoicer", driven through the real router with a fake
//! native shell. The mirror of the invoicer's
//! `the_books_open_in_ledgeline_from_the_window_only`.
//!
//! What is pinned here: without a desktop host (the headless server, a
//! browser) nothing is offered and the POST is refused; with one, the host is
//! handed the open books' own journal (the request names none) and its
//! failure sentence reaches the page; the iOS link is offered only when the
//! shell handed over a well-formed one; and both routes need the token.

use axum::body::Body;
use axum::http::{HeaderName, Request, StatusCode, header};
use http_body_util::BodyExt;
use ledgeline::{
    AccessToken, AppState, DesktopHost, Security, router_with_security, router_with_state,
};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tempfile::TempDir;
use tower::ServiceExt;

/// The native shell, faked: records every journal it is asked to open the
/// Invoicer on, and answers `result`.
struct FakeHost {
    can_open: bool,
    result: Result<(), String>,
    opened: Mutex<Vec<PathBuf>>,
}

impl FakeHost {
    fn new(can_open: bool, result: Result<(), String>) -> Arc<Self> {
        Arc::new(Self {
            can_open,
            result,
            opened: Mutex::default(),
        })
    }

    fn opened(&self) -> Vec<PathBuf> {
        self.opened.lock().unwrap().clone()
    }
}

impl DesktopHost for FakeHost {
    fn pick_folder(&self) -> Option<PathBuf> {
        None
    }

    fn journal_opened(&self, _main: &Path) {}

    fn can_open_invoicer(&self) -> bool {
        self.can_open
    }

    fn open_invoicer(&self, journal: &Path) -> Result<(), String> {
        self.opened.lock().unwrap().push(journal.to_path_buf());
        self.result.clone()
    }
}

/// Books on disk, and the state serving them.
fn books() -> (TempDir, PathBuf, AppState) {
    let dir = TempDir::new().expect("temp dir");
    let main = dir.path().join("books.journal");
    std::fs::write(
        &main,
        "2026-01-01 x\n    assets:receivable  $1\n    revenue\n",
    )
    .unwrap();
    let main = main.canonicalize().unwrap();
    let state = AppState::from_journal_path(&main).expect("opens");
    (dir, main, state)
}

async fn call(state: &AppState, method: &str, uri: &str) -> (StatusCode, Value) {
    let request = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from("{}"))
        .expect("request builds");
    let response = router_with_state(state.clone())
        .oneshot(request)
        .await
        .expect("router responds");
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let text = String::from_utf8_lossy(&bytes).into_owned();
    (
        status,
        serde_json::from_str(&text).unwrap_or(Value::String(text)),
    )
}

#[tokio::test]
async fn the_books_open_in_the_invoicer_from_the_desktop_only() {
    // The headless server: nothing offered, nothing opened.
    let (_dir, main, state) = books();
    let (status, body) = call(&state, "GET", "/api/invoicer").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!({"canOpen": false, "link": null}));
    let (status, body) = call(&state, "POST", "/api/invoicer/open").await;
    assert_eq!(status, StatusCode::NOT_IMPLEMENTED, "{body}");
    assert_eq!(
        body,
        json!("opening Ledgeline Invoicer needs the Ledgeline desktop app")
    );

    // A desktop the shell can't start the Invoicer on.
    let host = FakeHost::new(false, Ok(()));
    let desktop = state.clone().with_desktop(host.clone());
    let (_, body) = call(&desktop, "GET", "/api/invoicer").await;
    assert_eq!(body["canOpen"], false);
    let (status, _) = call(&desktop, "POST", "/api/invoicer/open").await;
    assert_eq!(status, StatusCode::NOT_IMPLEMENTED);
    assert!(host.opened().is_empty());

    // The desktop app: offered, and opened on the open books' journal.
    let host = FakeHost::new(true, Ok(()));
    let desktop = state.with_desktop(host.clone());
    let (_, body) = call(&desktop, "GET", "/api/invoicer").await;
    assert_eq!(body, json!({"canOpen": true, "link": null}));
    let (status, body) = call(&desktop, "POST", "/api/invoicer/open").await;
    assert_eq!((status, body), (StatusCode::OK, json!({"done": true})));
    assert_eq!(host.opened(), [main]);
}

#[tokio::test]
async fn not_installed_says_so() {
    let (_dir, _main, state) = books();
    let host = FakeHost::new(
        true,
        Err("Ledgeline Invoicer isn't installed on this Mac".to_string()),
    );
    let state = state.with_desktop(host);
    let (status, body) = call(&state, "POST", "/api/invoicer/open").await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(
        body,
        json!("Ledgeline Invoicer isn't installed on this Mac")
    );
}

#[tokio::test]
async fn no_open_books_offer_nothing() {
    let empty = ledgeline_core::parse_journal("", "").expect("empty parses");
    let host = FakeHost::new(true, Ok(()));
    let state = AppState::from_journal(&empty).with_desktop(host.clone());
    let (_, body) = call(&state, "GET", "/api/invoicer").await;
    assert_eq!(body["canOpen"], false);
    let (status, _) = call(&state, "POST", "/api/invoicer/open").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(host.opened().is_empty());
}

#[tokio::test]
async fn the_ios_link_is_offered_once_handed_over() {
    let (_dir, _main, state) = books();
    let link = "ledgeline-invoicer-app://open?books=0F8B6C1E-7A2D-4C55-9E1B-3D2A1C0B9E8F";
    state
        .set_invoicer_link(Some(link))
        .expect("a well-formed link");
    let (_, body) = call(&state, "GET", "/api/invoicer").await;
    assert_eq!(body, json!({"canOpen": true, "link": link}));
    // There is no desktop to post to: the page follows the link instead.
    let (status, _) = call(&state, "POST", "/api/invoicer/open").await;
    assert_eq!(status, StatusCode::NOT_IMPLEMENTED);

    // Anything else is refused, and the good link kept.
    assert!(
        state
            .set_invoicer_link(Some("javascript:alert(1)"))
            .is_err()
    );
    let (_, body) = call(&state, "GET", "/api/invoicer").await;
    assert_eq!(body["link"], link);
    // Taken back: nothing offered.
    state.set_invoicer_link(None).unwrap();
    let (_, body) = call(&state, "GET", "/api/invoicer").await;
    assert_eq!(body, json!({"canOpen": false, "link": null}));
}

#[tokio::test]
async fn every_invoicer_route_requires_the_token() {
    const PORT: u16 = 5098;
    const HOST: &str = "127.0.0.1:5098";
    let (_dir, _main, state) = books();
    let host = FakeHost::new(true, Ok(()));
    let state = state.with_desktop(host.clone());
    let token = AccessToken::parse("integration-test-token").expect("well-formed token");
    for (method, uri) in [("GET", "/api/invoicer"), ("POST", "/api/invoicer/open")] {
        let mut builder = Request::builder()
            .method(method)
            .uri(uri)
            .header(HeaderName::from_static("host"), HOST)
            .header(header::CONTENT_TYPE, "application/json");
        let status = router_with_security(state.clone(), Security::local(token.clone(), PORT))
            .oneshot(builder.body(Body::from("{}")).unwrap())
            .await
            .unwrap()
            .status();
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{method} {uri}");
        builder = Request::builder()
            .method(method)
            .uri(uri)
            .header(HeaderName::from_static("host"), HOST)
            .header(header::AUTHORIZATION, "Bearer integration-test-token")
            .header(header::CONTENT_TYPE, "application/json");
        let status = router_with_security(state.clone(), Security::local(token.clone(), PORT))
            .oneshot(builder.body(Body::from("{}")).unwrap())
            .await
            .unwrap()
            .status();
        assert_eq!(status, StatusCode::OK, "{method} {uri}");
    }
    assert_eq!(host.opened().len(), 1, "only the authorized POST opened it");
}
