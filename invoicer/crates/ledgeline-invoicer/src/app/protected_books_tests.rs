//! Books in a file with a password, through the routes the unlock page uses,
//! over the made-up files of `ledgeline_shell::locked_books::testing`.

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use ledgeline_shell::AppDirs;
use ledgeline_shell::locked_books::testing::{FakeWorld, PASSWORD};
use ledgeline_shell::locked_books::{BooksHost as _, Launch, Page};
use ledgeline_shell::security::{AccessToken, Security};
use serde_json::{Value, json};

use super::tests::{HOST, TOKEN, authed, send};
use super::{AppState, router};

const PORT: u16 = 5199;
const JOURNAL: &str = "\
2026-01-05 Rent
    expenses:rent       $900.00
    assets:checking
";

/// The Invoicer with no books open yet, asking for the password of made-up
/// ones that have `settings` as their `ledgeline.toml`.
struct App {
    state: AppState,
    router: Router,
    _scratch: tempfile::TempDir,
}

fn app(settings: &str) -> App {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let world = FakeWorld::new(scratch.path());
    let dirs = AppDirs::under(world.root().join("app"));
    dirs.create_all().expect("its folders");
    let file = world.file(
        "Our Books",
        &format!("password = {PASSWORD}\nid = one"),
        &[
            ("Books/main.journal", JOURNAL),
            ("Books/ledgeline.toml", settings),
        ],
    );
    let state = AppState::new(None, dirs.clone()).with_protected_books(
        world.protected("Ledgeline Invoicer", &dirs),
        tokio::runtime::Handle::current(),
        false,
    );
    let page = state.protected().begin(&state, &Launch::Protected(file));
    assert_eq!(page, Ok(Page::Unlock));
    let token = AccessToken::parse(TOKEN).expect("a token");
    App {
        router: router(
            state.clone(),
            Security::local(token.clone(), PORT),
            token,
            PORT,
        ),
        state,
        _scratch: scratch,
    }
}

impl App {
    async fn post(&self, route: &str, body: Value) -> Value {
        let request = Request::post(format!("/api/locked-books/{route}"))
            .header(header::HOST, HOST)
            .header(header::AUTHORIZATION, format!("Bearer {TOKEN}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string()))
            .expect("a request");
        let (status, _, text) = send(&self.router, request).await;
        assert_eq!(status, StatusCode::OK, "{text}");
        serde_json::from_str(&text).expect("json")
    }

    async fn status_of(&self, path: &str) -> StatusCode {
        send(&self.router, authed(path)).await.0
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn unlocking_opens_the_books_and_locking_closes_them() {
    let app = app("");
    assert!(!app.state.has_books());
    assert_ne!(app.status_of("/api/books").await, StatusCode::OK);

    let wrong = app.post("unlock", json!({ "password": "no" })).await;
    assert_eq!(wrong["result"], "wrongPassword");
    assert!(!app.state.has_books());

    let opened = app.post("unlock", json!({ "password": PASSWORD })).await;
    assert_eq!(opened["result"], "ok", "{opened}");
    assert_eq!(app.status_of("/api/books").await, StatusCode::OK);

    let locked = app.post("lock", json!({})).await;
    assert_eq!(locked["result"], "ok", "{locked}");
    assert_eq!(locked["status"]["state"], "locked");
    assert!(app.state.books().is_none());
    assert_ne!(app.status_of("/api/books").await, StatusCode::OK);
}

/// They are unlocked all the same, for the Settings page to say what is wrong,
/// and can be locked again.
#[tokio::test(flavor = "multi_thread")]
async fn books_with_a_problem_in_their_settings_unlock_and_lock() {
    let app = app("[invoicing\n");
    let opened = app.post("unlock", json!({ "password": PASSWORD })).await;
    assert_eq!(opened["result"], "ok", "{opened}");
    assert!(app.state.books().is_none());
    assert!(app.state.unopened().is_some());
    let locked = app.post("lock", json!({})).await;
    assert_eq!(locked["result"], "ok", "{locked}");
    assert!(!app.state.has_books());
}
