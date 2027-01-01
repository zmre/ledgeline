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
    start(settings, false)
}

/// [`app`], with the file `open_elsewhere` already or not.
fn start(settings: &str, open_elsewhere: bool) -> App {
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
    if open_elsewhere {
        world.open_elsewhere(&file);
    }
    let page = state.protected().begin(&state, &Launch::Protected(file));
    let expected = if open_elsewhere {
        Page::Books
    } else {
        Page::Unlock
    };
    assert_eq!(page, Ok(expected));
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

/// The browser would keep an answer that may be kept in its cache on disk: a
/// note, an invoice, or a file in one.
#[tokio::test(flavor = "multi_thread")]
async fn no_page_or_file_of_protected_books_may_be_kept() {
    let app = app("");
    let inside = app._scratch.path().join(".locked/Our Books/Books");
    std::fs::write(inside.join("about.md"), "# About us\n").expect("a file");
    std::fs::write(inside.join("receipt.pdf"), "%PDF-1.4\n").expect("a file");
    app.post("unlock", json!({ "password": PASSWORD })).await;
    let books = app.state.books().expect("open");
    books.mbr_site().repo().wait_for_scan().await;
    for path in ["/", "/about/", "/receipt.pdf", "/app/", "/api/books"] {
        let (status, headers, _) = send(&app.router, authed(path)).await;
        assert_eq!(status, StatusCode::OK, "{path}");
        assert_eq!(headers[header::CACHE_CONTROL], "no-store", "{path}");
    }
}

/// Ledgeline has the books open, or Finder, and the Invoicer is started.
#[tokio::test(flavor = "multi_thread")]
async fn books_that_are_open_elsewhere_open_with_no_question() {
    let app = start("", true);
    assert_eq!(app.status_of("/api/books").await, StatusCode::OK);
    assert!(app.state.protected().can_lock());
    let locked = app.post("lock", json!({})).await;
    assert_eq!(locked["result"], "ok", "{locked}");
    assert_eq!(locked["status"]["state"], "locked");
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

/// A PDF made to be looked at is a whole invoice. It is never outside the books,
/// and is gone before they are locked. In a process of its own: where temporary
/// PDFs go is one setting for the whole app.
#[test]
fn a_temporary_pdf_stays_in_the_books_and_goes_with_them() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let output = std::process::Command::new(std::env::current_exe().expect("this program"))
        .args(["--exact", "app::protected_books_tests::a_pdf_is_looked_at"])
        .env(ALONE, "1")
        .env("TMPDIR", scratch.path())
        .output()
        .expect("it runs");
    let said = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{said}");
    assert!(said.contains("1 passed"), "{said}");
}

const ALONE: &str = "LEDGELINE_INVOICER_TEST_ALONE";

#[tokio::test(flavor = "multi_thread")]
async fn a_pdf_is_looked_at() {
    if std::env::var_os(ALONE).is_none() {
        return;
    }
    let app = app("");
    crate::pdf::own_temp_pdfs(app.state.protected(), app.state.app_dirs(), false);
    let make = || {
        let pdf = crate::pdf::temp_dir().expect("a folder").join("7.pdf");
        std::fs::write(&pdf, "%PDF").expect("a file");
        pdf
    };
    let password = json!({ "password": PASSWORD });
    app.post("unlock", password.clone()).await;
    let pdf = make();
    let books = app.state.books().expect("open").journal().to_path_buf();
    let books = books.parent().expect("a folder");
    assert!(pdf.starts_with(books), "{pdf:?}");

    let folder = pdf.parent().expect("a folder").to_path_buf();
    let gone = std::sync::Arc::new(std::sync::Mutex::new(false));
    let seen = std::sync::Arc::clone(&gone);
    let books = books.to_path_buf();
    app.state.protected().on_leaving(move || {
        *seen.lock().expect("unpoisoned") = books.exists() && !folder.exists();
    });
    app.post("lock", json!({})).await;
    assert!(*gone.lock().expect("unpoisoned"));
    // Nowhere to put one, until they are open again.
    assert!(crate::pdf::temp_dir().is_err());
    app.post("unlock", password).await;
    assert!(make().is_file());
}

/// A program keeps a disk from being ejected by its working folder alone.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn an_editor_works_outside_protected_books() {
    use ledgeline_shell::locked_books::testing::editor_that_notes_its_folder;
    let app = app("");
    app.post("unlock", json!({ "password": PASSWORD })).await;
    let editors_folder = editor_that_notes_its_folder(app.state.app_dirs());
    let request = Request::post("/api/external-editor/open")
        .header(header::HOST, HOST)
        .header(header::AUTHORIZATION, format!("Bearer {TOKEN}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(json!({ "path": "main.journal" }).to_string()))
        .expect("a request");
    let (status, _, answer) = send(&app.router, request).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(editors_folder(), "/");
}
