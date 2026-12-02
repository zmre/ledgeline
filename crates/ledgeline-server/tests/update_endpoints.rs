//! Plan 53's update check over HTTP: `GET /api/app`, `GET /api/update` and
//! `POST /api/update/check`, with a canned fetch in place of GitHub — no test
//! here touches the network. The 409 rules (U2) are the point: no request
//! without `checkForUpdates = "on"` in the user's own `ui-prefs.toml`, or an
//! explicit Check now, and never on an install that doesn't check.
//!
//! Every state is given `AppDirs::under` a scratch directory and a scratch
//! journal, so no test reads or writes real settings.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt;
use ledgeline::update_check::{Channel, Fetch, Release, UpdateCheckError, parse_version};
use ledgeline::{AppDirs, AppState, UpdateChecker, router_with_state, run_update_check};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

const JOURNAL: &str = "2026-01-01 opening\n\
                       \x20   assets:bank:checking      $100\n\
                       \x20   equity:opening\n";

/// A scratch ledger and app dirs, and a count of the fetches made.
struct Tree {
    dir: TempDir,
    fetches: Arc<AtomicUsize>,
}

impl Tree {
    fn new() -> Self {
        let dir = TempDir::new().expect("temp dir");
        std::fs::write(dir.path().join("main.journal"), JOURNAL).unwrap();
        Self {
            dir,
            fetches: Arc::default(),
        }
    }

    fn write(&self, relative: &str, text: &str) {
        let path = self.dir.path().join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    /// The global prefs file `AppDirs::under(<tmp>/app)` reads.
    fn global_prefs(&self, text: &str) {
        let dirs = AppDirs::under(self.dir.path().join("app"));
        dirs.create_all().expect("app dirs");
        let file = dirs.config_file("ui-prefs.toml").expect("a config dir");
        std::fs::write(file, text).unwrap();
    }

    /// A state whose checker answers `latest` on `channel`.
    fn state(&self, channel: Channel, latest: Result<&str, UpdateCheckError>) -> AppState {
        let fetches = Arc::clone(&self.fetches);
        let answer = latest.map(|tag| Release {
            tag: tag.to_string(),
            version: parse_version(tag),
            url: format!("https://github.com/zmre/ledgeline/releases/tag/v{tag}"),
        });
        let fetch: Fetch = Arc::new(move || {
            fetches.fetch_add(1, Ordering::SeqCst);
            let answer = answer.clone();
            Box::pin(async move { answer })
        });
        self.bare_state()
            .with_update_checker(UpdateChecker::with_fetch("0.4.0", channel, Some(fetch)))
    }

    /// A state with the default checker (none installed).
    fn bare_state(&self) -> AppState {
        let dirs = AppDirs::under(self.dir.path().join("app"));
        dirs.create_all().expect("app dirs");
        AppState::from_journal_path(self.dir.path().join("main.journal"))
            .expect("the scratch journal opens")
            .with_app_dirs(dirs)
    }

    fn fetches(&self) -> usize {
        self.fetches.load(Ordering::SeqCst)
    }
}

async fn send(
    state: &AppState,
    method: &str,
    uri: &str,
    body: Option<&str>,
) -> (StatusCode, Value) {
    let request = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::CONTENT_TYPE, "application/json")
        .body(body.map_or_else(Body::empty, |body| Body::from(body.to_string())))
        .unwrap();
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

async fn check(state: &AppState, body: &str) -> (StatusCode, Value) {
    send(state, "POST", "/api/update/check", Some(body)).await
}

async fn status(state: &AppState) -> Value {
    let (code, body) = send(state, "GET", "/api/update", None).await;
    assert_eq!(code, StatusCode::OK, "{body}");
    body
}

#[tokio::test]
async fn a_state_without_a_checker_is_unavailable_and_refuses() {
    let tree = Tree::new();
    let state = tree.bare_state();
    let (code, app) = send(&state, "GET", "/api/app", None).await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(
        app,
        json!({"version": env!("CARGO_PKG_VERSION"), "updateCheck": "unavailable"})
    );
    assert_eq!(
        status(&state).await,
        json!({"current": env!("CARGO_PKG_VERSION"), "state": "unavailable",
               "skipped": false, "cargo": false})
    );
    let (code, _) = check(&state, r#"{"manual": true}"#).await;
    assert_eq!(code, StatusCode::CONFLICT);
}

#[tokio::test]
async fn nix_installs_never_check() {
    let tree = Tree::new();
    tree.global_prefs("checkForUpdates = \"on\"\n");
    let state = tree.state(Channel::Nix, Ok("0.5.0"));
    let (_, app) = send(&state, "GET", "/api/app", None).await;
    assert_eq!(app["updateCheck"], "unavailable");
    assert_eq!(status(&state).await["state"], "unavailable");
    for body in [r#"{"manual": false}"#, r#"{"manual": true}"#] {
        assert_eq!(check(&state, body).await.0, StatusCode::CONFLICT, "{body}");
    }
    run_update_check(state).await;
    assert_eq!(tree.fetches(), 0);
}

#[tokio::test]
async fn without_on_only_check_now_runs() {
    let tree = Tree::new();
    let state = tree.state(Channel::Packaged, Ok("0.5.0"));
    let (_, app) = send(&state, "GET", "/api/app", None).await;
    assert_eq!(app["updateCheck"], "available");
    assert_eq!(status(&state).await["state"], "idle", "\"ask\" by default");
    for body in ["{}", r#"{"manual": false}"#] {
        let (code, message) = check(&state, body).await;
        assert_eq!(code, StatusCode::CONFLICT, "{body}");
        assert_eq!(message, "checking for updates is not turned on");
    }
    run_update_check(state.clone()).await;
    assert_eq!(tree.fetches(), 0, "no request while the pref is \"ask\"");

    tree.global_prefs("checkForUpdates = \"off\"\n");
    assert_eq!(check(&state, "{}").await.0, StatusCode::CONFLICT);
    run_update_check(state.clone()).await;
    assert_eq!(tree.fetches(), 0, "nor while it is \"off\"");

    let (code, body) = check(&state, r#"{"manual": true}"#).await;
    assert_eq!(code, StatusCode::OK, "{body}");
    assert_eq!(tree.fetches(), 1);
    assert_eq!(
        body,
        json!({"current": "0.4.0", "state": "available", "latest": "0.5.0",
               "url": "https://github.com/zmre/ledgeline/releases/tag/v0.5.0",
               "skipped": false, "cargo": false})
    );
    assert_eq!(status(&state).await, body, "GET answers the kept result");
    assert_eq!(tree.fetches(), 1, "GET never fetches");
}

#[tokio::test]
async fn on_checks_at_startup_and_reads_the_skip_per_call() {
    let tree = Tree::new();
    tree.global_prefs("checkForUpdates = \"on\"\n");
    let state = tree.state(Channel::Cargo, Ok("0.5.0"));
    run_update_check(state.clone()).await;
    assert_eq!(tree.fetches(), 1);
    let body = status(&state).await;
    assert_eq!(body["state"], "available");
    assert_eq!(body["cargo"], true);
    assert_eq!(body["skipped"], false);

    tree.global_prefs("checkForUpdates = \"on\"\nskippedUpdateVersion = \"0.5.0\"\n");
    assert_eq!(status(&state).await["skipped"], true);

    let (code, body) = check(&state, r#"{"manual": false}"#).await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(body["state"], "available");
    assert_eq!(tree.fetches(), 2);
}

#[tokio::test]
async fn up_to_date_and_failed_are_statuses_not_errors() {
    let tree = Tree::new();
    tree.global_prefs("checkForUpdates = \"on\"\n");
    let same = tree.state(Channel::Packaged, Ok("0.4.0"));
    let (code, body) = check(&same, "{}").await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(
        body,
        json!({"current": "0.4.0", "state": "upToDate", "latest": "0.4.0",
               "skipped": false, "cargo": false})
    );
    let failing = tree.state(Channel::Packaged, Err(UpdateCheckError::Status(403)));
    let (code, body) = check(&failing, "{}").await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(
        body,
        json!({"current": "0.4.0", "state": "failed", "error": "GitHub answered HTTP 403",
               "skipped": false, "cargo": false})
    );
}

/// A cloned repository's `ledgeline.toml` can't turn the check on (U1).
#[tokio::test]
async fn the_ledger_file_cannot_turn_it_on() {
    let tree = Tree::new();
    tree.write("ledgeline.toml", "[ui]\ncheckForUpdates = \"on\"\n");
    let state = tree.state(Channel::Packaged, Ok("0.5.0"));
    assert_eq!(check(&state, "{}").await.0, StatusCode::CONFLICT);
    run_update_check(state).await;
    assert_eq!(tree.fetches(), 0);
}

/// Browser-kept prefs can't remember an answer, so the check is unavailable
/// there (WP2) — the e2e and live-contract harnesses never reach GitHub.
#[tokio::test]
async fn browser_prefs_make_it_unavailable() {
    let tree = Tree::new();
    let state = tree
        .state(Channel::Packaged, Ok("0.5.0"))
        .with_ui_prefs_in_browser();
    let (_, app) = send(&state, "GET", "/api/app", None).await;
    assert_eq!(app["updateCheck"], "unavailable");
    assert_eq!(status(&state).await["state"], "unavailable");
    let (code, message) = check(&state, r#"{"manual": true}"#).await;
    assert_eq!(code, StatusCode::CONFLICT);
    assert_eq!(message, "this install doesn't check for updates");
    assert_eq!(tree.fetches(), 0);
}

#[tokio::test]
async fn a_malformed_body_is_a_400() {
    let tree = Tree::new();
    let state = tree.state(Channel::Packaged, Ok("0.5.0"));
    for body in ["{not json", r#"{"manual": "yes"}"#] {
        let (code, _) = check(&state, body).await;
        assert_eq!(code, StatusCode::BAD_REQUEST, "{body}");
    }
    assert_eq!(tree.fetches(), 0);
}
