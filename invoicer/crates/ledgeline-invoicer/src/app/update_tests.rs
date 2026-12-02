//! Plan 53's update check in the invoicer: `GET /api/version`'s
//! `updateCheck`, `GET /api/update` and `POST /api/update/check`, with a
//! canned fetch in place of GitHub (no network). The 409 rules (U2) are the
//! point, and that the answer in the shared `ui-prefs.toml` is the one read.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use ledgeline_core::ui_prefs::UiPrefsSession;
use ledgeline_shell::AppDirs;
use ledgeline_shell::security::{AccessToken, Security};
use ledgeline_shell::update_check::{Channel, Fetch, Release, UpdateChecker, parse_version};
use serde_json::{Value, json};

use super::books::OpenBooks;
use super::tests::{HOST, TOKEN, authed, copy_tree, send};
use super::{AppState, router};

const PORT: u16 = 5199;

/// The accrual books, scratch app dirs, and a router whose checker answers
/// `0.5.0` on `channel`.
struct Fixture {
    dir: tempfile::TempDir,
    router: Router,
    fetches: Arc<AtomicUsize>,
    state: AppState,
}

fn fixture(channel: Channel, session: UiPrefsSession) -> Fixture {
    let dir = tempfile::tempdir().expect("tempdir");
    copy_tree(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/accrual"),
        &dir.path().join("books"),
    );
    let books =
        Arc::new(OpenBooks::open(&dir.path().join("books/books.journal"), false).expect("opens"));
    let app_dirs = AppDirs::under(dir.path().join("config"));
    app_dirs.create_all().expect("app dirs");
    let fetches = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&fetches);
    let fetch: Fetch = Arc::new(move || {
        counter.fetch_add(1, Ordering::SeqCst);
        Box::pin(async {
            Ok(Release {
                tag: "0.5.0".into(),
                version: parse_version("0.5.0"),
                url: "https://github.com/zmre/ledgeline/releases/tag/v0.5.0".into(),
            })
        })
    });
    let state = AppState::with_prefs(Some(books), app_dirs, None, session)
        .with_update_checker(UpdateChecker::with_fetch("0.4.0", channel, Some(fetch)));
    let token = AccessToken::parse(TOKEN).expect("token");
    let router = router(
        state.clone(),
        Security::local(token.clone(), PORT),
        token,
        PORT,
    );
    Fixture {
        dir,
        router,
        fetches,
        state,
    }
}

impl Fixture {
    fn global_prefs(&self, text: &str) {
        let file = AppDirs::under(self.dir.path().join("config"))
            .config_file("ui-prefs.toml")
            .expect("a config dir");
        std::fs::write(file, text).expect("write prefs");
    }

    async fn get(&self, path: &str) -> Value {
        let (status, _, body) = send(&self.router, authed(path)).await;
        assert_eq!(status, StatusCode::OK, "{path}: {body}");
        serde_json::from_str(&body).expect("json")
    }

    async fn check(&self, body: &str) -> (StatusCode, Value) {
        let request = Request::post("/api/update/check")
            .header(header::HOST, HOST)
            .header(header::AUTHORIZATION, format!("Bearer {TOKEN}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string()))
            .expect("request");
        let (status, _, body) = send(&self.router, request).await;
        (status, serde_json::from_str(&body).expect("json"))
    }

    fn fetches(&self) -> usize {
        self.fetches.load(Ordering::SeqCst)
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_check_runs_only_when_allowed() {
    let app = fixture(Channel::Packaged, UiPrefsSession::default());
    assert_eq!(app.get("/api/version").await["updateCheck"], "available");
    assert_eq!(app.get("/api/update").await["state"], "idle");

    let (status, body) = app.check(r#"{"manual": false}"#).await;
    assert_eq!(status, StatusCode::CONFLICT, "\"ask\" by default: {body}");
    assert_eq!(body["code"], "conflict");
    super::api::run_update_check(app.state.clone()).await;
    assert_eq!(app.fetches(), 0, "no request while the pref is \"ask\"");

    let (status, body) = app.check(r#"{"manual": true}"#).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({"current": "0.4.0", "state": "available", "latest": "0.5.0",
               "url": "https://github.com/zmre/ledgeline/releases/tag/v0.5.0",
               "skipped": false, "cargo": false})
    );
    assert_eq!(app.fetches(), 1);

    // Ledgeline's answer, in the shared file, is the invoicer's too.
    app.global_prefs("checkForUpdates = \"on\"\nskippedUpdateVersion = \"0.5.0\"\n");
    super::api::run_update_check(app.state.clone()).await;
    assert_eq!(app.fetches(), 2);
    assert_eq!(app.get("/api/update").await["skipped"], true);
}

#[tokio::test(flavor = "multi_thread")]
async fn nix_and_browser_prefs_are_unavailable() {
    for app in [
        fixture(Channel::Nix, UiPrefsSession::default()),
        fixture(Channel::Packaged, UiPrefsSession::browser()),
    ] {
        app.global_prefs("checkForUpdates = \"on\"\n");
        assert_eq!(app.get("/api/version").await["updateCheck"], "unavailable");
        assert_eq!(app.get("/api/update").await["state"], "unavailable");
        let (status, _) = app.check(r#"{"manual": true}"#).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(app.fetches(), 0);
    }
}
