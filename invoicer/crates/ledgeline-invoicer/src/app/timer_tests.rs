//! Ledgeline Timer's routes, in process over copies of
//! `invoicer/fixtures/time`, each with its own config folder (never the real
//! `ui-prefs.toml`) and a fake launcher (nothing is ever launched).

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::http::StatusCode;
use ledgeline_core::ui_prefs::UiPrefsSession;
use ledgeline_shell::AppDirs;
use ledgeline_shell::security::{AccessToken, Security};
use serde_json::{Value, json};

use super::tests::{
    App, TOKEN, app_on_config, app_on_config_with, authed, get, json_of, post_json, send,
};
use super::timer::{Launcher, TimerHelper};
use super::{AppState, router};

/// Records every bundle it is asked to open; fails with `fail` when set.
#[derive(Default)]
struct FakeLauncher {
    opened: Mutex<Vec<PathBuf>>,
    fail: Option<String>,
}

impl FakeLauncher {
    fn opened(&self) -> Vec<PathBuf> {
        self.opened.lock().expect("lock").clone()
    }
}

impl Launcher for FakeLauncher {
    fn open(&self, app: &Path) -> Result<(), String> {
        self.opened.lock().expect("lock").push(app.to_path_buf());
        self.fail.clone().map_or(Ok(()), Err)
    }
}

/// A Timer bundle in a folder of its own (created when `present`).
fn bundle(present: bool) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("tempdir");
    let app = dir.path().join("Ledgeline Timer.app");
    if present {
        std::fs::create_dir_all(app.join("Contents/MacOS")).expect("mkdir");
    }
    (dir, app)
}

/// The time fixture's books over `app_dirs`, with a Timer at `app` opened by
/// `launcher`.
fn timer_app(app_dirs: AppDirs, app: &Path, launcher: &Arc<FakeLauncher>) -> App {
    let helper = TimerHelper::new(app.to_path_buf(), Arc::clone(launcher) as Arc<dyn Launcher>);
    app_on_config_with("time", app_dirs, |state| state.with_timer(helper))
}

fn open_timer() -> axum::http::Request<Body> {
    post_json("/api/timer/open", &json!({}))
}

/// The books' main journal, as the Timer's books are saved.
fn journal_of(app: &App) -> String {
    app.books.journal().to_str().expect("utf-8").to_string()
}

/// `timer.books` as `GET /api/ui-prefs` answers it.
async fn saved_books(app: &App) -> Value {
    let (status, body) = json_of(app, authed("/api/ui-prefs")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["prefs"]["timer"]["books"].clone()
}

fn books_settings(app: &App) -> PathBuf {
    app.books
        .journal()
        .parent()
        .expect("folder")
        .join("ledgeline.toml")
}

#[tokio::test(flavor = "multi_thread")]
async fn the_timer_is_unavailable_unless_the_window_installs_it() {
    let config = tempfile::tempdir().expect("tempdir");
    let app = app_on_config("time", AppDirs::under(config.path()));
    let (status, body) = json_of(&app, authed("/api/timer")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({"available": false}));

    let (status, body) = json_of(&app, open_timer()).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "timer-unavailable", "{body}");
    assert!(
        body["error"].as_str().is_some_and(|e| e.contains("macOS")),
        "{body}"
    );
    // Nothing was handed over.
    assert_eq!(saved_books(&app).await, Value::Null);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_routes_need_the_token() {
    let config = tempfile::tempdir().expect("tempdir");
    let launcher = Arc::new(FakeLauncher::default());
    let (_bundle, path) = bundle(true);
    let app = timer_app(AppDirs::under(config.path()), &path, &launcher);
    let (status, _, _) = send(
        &app.router,
        get("/api/timer").body(Body::empty()).expect("request"),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let request = axum::http::Request::post("/api/timer/open")
        .header(axum::http::header::HOST, super::tests::HOST)
        .body(Body::empty())
        .expect("request");
    let (status, _, _) = send(&app.router, request).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(launcher.opened().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_timer_is_available_only_while_its_bundle_is_there() {
    let config = tempfile::tempdir().expect("tempdir");
    let launcher = Arc::new(FakeLauncher::default());
    let (_bundle, path) = bundle(false);
    let app = timer_app(AppDirs::under(config.path()), &path, &launcher);
    let (_, body) = json_of(&app, authed("/api/timer")).await;
    assert_eq!(body, json!({"available": false}));
    let (status, body) = json_of(&app, open_timer()).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "timer-unavailable", "{body}");
    assert!(launcher.opened().is_empty());

    std::fs::create_dir_all(path.join("Contents/MacOS")).expect("mkdir");
    let (status, body) = json_of(&app, authed("/api/timer")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({"available": true}));
}

#[tokio::test(flavor = "multi_thread")]
async fn opening_hands_the_timer_these_books_once_then_opens_it_by_path() {
    let config = tempfile::tempdir().expect("tempdir");
    let app_dirs = AppDirs::under(config.path());
    let launcher = Arc::new(FakeLauncher::default());
    let (_bundle, path) = bundle(true);
    let first = timer_app(app_dirs.clone(), &path, &launcher);
    let settings_before = std::fs::read_to_string(books_settings(&first)).expect("ledgeline.toml");

    let (status, body) = json_of(&first, open_timer()).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let journal = journal_of(&first);
    assert!(Path::new(&journal).is_absolute(), "{journal}");
    assert_eq!(body, json!({"books": journal}));
    assert_eq!(launcher.opened(), vec![path.clone()]);
    assert_eq!(saved_books(&first).await, json!(journal));
    // In this computer's ui-prefs.toml, never the books' own file.
    assert!(
        app_dirs
            .config_file("ui-prefs.toml")
            .is_some_and(|file| file.is_file())
    );
    assert_eq!(
        std::fs::read_to_string(books_settings(&first)).expect("ledgeline.toml"),
        settings_before
    );

    // Once set, the books are the Timer's own: opening it from other books
    // leaves them as they are.
    let second = timer_app(app_dirs, &path, &launcher);
    assert_ne!(journal_of(&second), journal);
    let (status, body) = json_of(&second, open_timer()).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({"books": journal}));
    assert_eq!(saved_books(&second).await, json!(journal));
    assert_eq!(launcher.opened(), vec![path.clone(), path]);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_books_own_settings_file_never_holds_the_timers_books() {
    let config = tempfile::tempdir().expect("tempdir");
    let launcher = Arc::new(FakeLauncher::default());
    let (_bundle, path) = bundle(true);
    let app = timer_app(AppDirs::under(config.path()), &path, &launcher);
    // A books folder whose ledgeline.toml names Timer books: neither read
    // nor written for the Timer, which reads ui-prefs.toml only.
    let file = books_settings(&app);
    let mut text = std::fs::read_to_string(&file).expect("ledgeline.toml");
    text.push_str("\n[ui.timer]\nbooks = \"/elsewhere/books.journal\"\n");
    std::fs::write(&file, &text).expect("write");

    let (status, body) = json_of(&app, open_timer()).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({"books": journal_of(&app)}));
    assert_eq!(
        std::fs::read_to_string(&file).expect("ledgeline.toml"),
        text
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn with_no_books_open_the_timer_opens_without_books() {
    let config = tempfile::tempdir().expect("tempdir");
    let launcher = Arc::new(FakeLauncher::default());
    let (_bundle, path) = bundle(true);
    let state = AppState::with_prefs(
        None,
        AppDirs::under(config.path()),
        None,
        UiPrefsSession::default(),
    )
    .with_timer(TimerHelper::new(
        path.clone(),
        Arc::clone(&launcher) as Arc<dyn Launcher>,
    ));
    let token = AccessToken::parse(TOKEN).expect("token");
    let app = router(state, Security::local(token.clone(), 5199), token, 5199);
    let (status, _, body) = send(&app, open_timer()).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        serde_json::from_str::<Value>(&body).expect("json"),
        json!({"books": null})
    );
    assert_eq!(launcher.opened(), vec![path]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_timer_that_wont_open_says_why() {
    let config = tempfile::tempdir().expect("tempdir");
    let launcher = Arc::new(FakeLauncher {
        fail: Some("Ledgeline Timer didn't open: damaged".to_string()),
        ..FakeLauncher::default()
    });
    let (_bundle, path) = bundle(true);
    let app = timer_app(AppDirs::under(config.path()), &path, &launcher);
    let (status, body) = json_of(&app, open_timer()).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{body}");
    assert_eq!(body["code"], "internal", "{body}");
    assert_eq!(body["error"], "Ledgeline Timer didn't open: damaged");
    assert_eq!(launcher.opened(), vec![path]);
}
