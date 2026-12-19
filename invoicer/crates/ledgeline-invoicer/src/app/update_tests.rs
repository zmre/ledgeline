//! The update check in the invoicer: `GET /api/version`'s
//! `updateCheck`, `GET /api/update` and `POST /api/update/check`, with a
//! canned fetch in place of GitHub (no network). The 409 rules are the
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

/// The external editor's status shares this harness: off by default, the
/// global file's answer read, unsupported with browser-kept prefs, and the
/// books' `ledgeline.toml` never read for it.
#[tokio::test(flavor = "multi_thread")]
async fn the_external_editor_status_follows_the_global_prefs() {
    let app = fixture(Channel::Packaged, UiPrefsSession::default());
    let body = app.get("/api/external-editor").await;
    assert_eq!(body["supported"], true);
    assert_eq!(body["enabled"], false);
    assert_eq!(body["available"], false);
    assert_eq!(body["problem"], Value::Null);

    app.global_prefs("externalEditor = true\nexternalEditorCommand = \"no-such-editor-xyz\"\n");
    assert_eq!(
        app.get("/api/external-editor").await,
        json!({"supported": true, "enabled": true, "available": false, "program": null,
               "problem": "Can't find `no-such-editor-xyz`: give its full path."})
    );

    let browser = fixture(Channel::Packaged, UiPrefsSession::browser());
    browser.global_prefs("externalEditor = true\n");
    assert_eq!(
        browser.get("/api/external-editor").await["supported"],
        false
    );

    let cloned = fixture(Channel::Packaged, UiPrefsSession::default());
    std::fs::write(
        cloned.dir.path().join("books/ledgeline.toml"),
        "[ui]\nexternalEditor = true\n",
    )
    .expect("write");
    assert_eq!(cloned.get("/api/external-editor").await["enabled"], false);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_external_editor_status_needs_the_token() {
    let app = fixture(Channel::Packaged, UiPrefsSession::default());
    let request = Request::get("/api/external-editor")
        .header(header::HOST, HOST)
        .body(Body::empty())
        .expect("request");
    let (status, _, _) = send(&app.router, request).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

impl Fixture {
    async fn editor_open(&self, body: Value) -> (StatusCode, Value) {
        let request = Request::post("/api/external-editor/open")
            .header(header::HOST, HOST)
            .header(header::AUTHORIZATION, format!("Bearer {TOKEN}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string()))
            .expect("request");
        let (status, _, body) = send(&self.router, request).await;
        (status, serde_json::from_str(&body).expect("json"))
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_external_editor_open_needs_the_token_and_the_setting() {
    let app = fixture(Channel::Packaged, UiPrefsSession::default());
    let request = Request::post("/api/external-editor/open")
        .header(header::HOST, HOST)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(r#"{"path": "books.journal"}"#))
        .expect("request");
    let (status, _, _) = send(&app.router, request).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, body) = app.editor_open(json!({"path": "books.journal"})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"], "The external editor is off.");

    app.global_prefs("externalEditor = true\nexternalEditorCommand = \"no-such-editor-xyz\"\n");
    let (status, body) = app.editor_open(json!({"path": "books.journal"})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(
        body["error"],
        "Can't find `no-such-editor-xyz`: give its full path."
    );

    let browser = fixture(Channel::Packaged, UiPrefsSession::browser());
    browser.global_prefs("externalEditor = true\nexternalEditorCommand = \"/bin/sh\"\n");
    let (status, _) = browser.editor_open(json!({"path": "books.journal"})).await;
    assert_eq!(status, StatusCode::CONFLICT);
}

/// A stub editor that writes its argv, one per line, to `argv.txt` beside it.
#[cfg(unix)]
fn stub_editor(dir: &std::path::Path) -> (std::path::PathBuf, std::path::PathBuf) {
    use std::os::unix::fs::PermissionsExt as _;
    let out = dir.join("argv.txt");
    let script = dir.join("stub-editor");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\nfor a in \"$@\"; do echo \"$a\"; done > '{0}.tmp'\nmv '{0}.tmp' '{0}'\n",
            out.display()
        ),
    )
    .expect("write the stub");
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    (script, out)
}

/// The lines the stub wrote, once it has; removed for the next run.
#[cfg(unix)]
fn argv_written(out: &std::path::Path) -> Vec<String> {
    for _ in 0..500 {
        if let Ok(text) = std::fs::read_to_string(out) {
            std::fs::remove_file(out).expect("remove");
            return text.lines().map(str::to_string).collect();
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("the stub editor never ran");
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn the_external_editor_opens_a_file_of_the_books_at_a_line() {
    let app = fixture(Channel::Packaged, UiPrefsSession::default());
    let tools = tempfile::tempdir().expect("tempdir");
    let (script, out) = stub_editor(tools.path());
    let command = format!("'{}' {{filename}} +{{linenum}}", script.display());
    app.global_prefs(&format!(
        "externalEditor = true\nexternalEditorCommand = {}\n",
        serde_json::to_string(&command).expect("a string")
    ));
    assert_eq!(app.get("/api/external-editor").await["available"], true);

    let root = app.dir.path().join("books").canonicalize().expect("books");
    let invoice = "invoices/2026-11-17 Customer X Invoice 108.md";
    for (body, want) in [
        (json!({"path": invoice}), 1),
        (json!({"path": invoice, "line": 7}), 7),
        (json!({"path": "customers/Customer X.md", "line": 1}), 1),
    ] {
        let (status, reply) = app.editor_open(body.clone()).await;
        assert_eq!(status, StatusCode::OK, "{body}: {reply}");
        assert_eq!(reply, json!({"file": body["path"], "line": want}), "{body}");
        let argv = argv_written(&out);
        assert_eq!(argv.len(), 2, "{body}: {argv:?}");
        assert!(std::path::Path::new(&argv[0]).is_absolute(), "{argv:?}");
        assert_eq!(
            std::path::Path::new(&argv[0])
                .canonicalize()
                .expect("exists"),
            root.join(body["path"].as_str().expect("a path")),
            "{body}"
        );
        assert_eq!(argv[1], format!("+{want}"), "{body}");
    }

    // A symlink that leads out of the folder, a hidden file, a folder.
    std::os::unix::fs::symlink(tools.path().join("stub-editor"), root.join("out.md"))
        .expect("symlink");
    std::fs::create_dir_all(root.join(".hidden")).expect("mkdir");
    std::fs::write(root.join(".hidden/x.md"), "x").expect("write");
    std::os::unix::fs::symlink(root.join(".hidden/x.md"), root.join("in.md")).expect("symlink");
    for (body, want) in [
        (json!({"path": "invoices/nope.md"}), StatusCode::NOT_FOUND),
        (json!({"path": "invoices"}), StatusCode::NOT_FOUND),
        (json!({"path": "out.md"}), StatusCode::NOT_FOUND),
        (json!({"path": "in.md"}), StatusCode::NOT_FOUND),
        (json!({"path": ".hidden/x.md"}), StatusCode::BAD_REQUEST),
        (json!({"path": "../outside.md"}), StatusCode::BAD_REQUEST),
        (
            json!({"path": "invoices/../books.journal"}),
            StatusCode::BAD_REQUEST,
        ),
        (json!({"path": "/etc/hosts"}), StatusCode::BAD_REQUEST),
        (json!({"path": invoice, "line": 0}), StatusCode::BAD_REQUEST),
        (
            json!({"path": invoice, "line": -1}),
            StatusCode::BAD_REQUEST,
        ),
        (
            json!({"path": invoice, "block": "x"}),
            StatusCode::BAD_REQUEST,
        ),
        (json!({}), StatusCode::BAD_REQUEST),
    ] {
        let (status, reply) = app.editor_open(body.clone()).await;
        assert_eq!(status, want, "{body}: {reply}");
        assert!(reply["error"].is_string(), "{body}: {reply}");
    }
    std::thread::sleep(std::time::Duration::from_millis(50));
    assert!(!out.exists(), "a refused open starts nothing");
}
