//! Books in a file with a password, over the made-up files of
//! `ledgeline_shell::locked_books::testing`.

use std::path::PathBuf;
use std::process::Command;

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt as _;
use ledgeline::{AppDirs, AppState, router_with_state};
#[cfg(unix)]
use ledgeline_shell::locked_books::testing::editor_that_notes_its_folder;
use ledgeline_shell::locked_books::testing::{
    FakeWorld, PASSWORD, assert_no_password, log_of_an_unlock, unlock_with_nobody_reading,
};
use ledgeline_shell::locked_books::{Launch, PRIVATE_DIR, Page};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt as _;

const JOURNAL: &str = "\
2026-01-05 Rent
    expenses:rent       $900.00
    assets:checking
";

/// Ledgeline with no books open yet, and a folder of made-up ones.
struct App {
    state: AppState,
    world: FakeWorld,
    _scratch: TempDir,
}

impl App {
    fn new() -> Self {
        let scratch = tempfile::tempdir().expect("a scratch folder");
        let world = FakeWorld::new(scratch.path());
        let dirs = AppDirs::under(world.root().join("app"));
        dirs.create_all().expect("its folders");
        let empty = ledgeline_core::parse_journal("", "").expect("an empty journal");
        let state = AppState::from_journal(&empty)
            .with_protected_books(world.protected("Ledgeline", &dirs))
            .with_app_dirs(dirs);
        Self {
            state,
            world,
            _scratch: scratch,
        }
    }

    async fn send(&self, method: &str, path: &str, body: Option<Value>) -> (StatusCode, Value) {
        let request = Request::builder()
            .method(method)
            .uri(path)
            .header(header::CONTENT_TYPE, "application/json")
            .body(body.map_or_else(Body::empty, |body| Body::from(body.to_string())))
            .expect("a request");
        let response = router_with_state(self.state.clone())
            .oneshot(request)
            .await
            .expect("an answer");
        let status = response.status();
        let bytes = response.into_body().collect().await.expect("a body");
        let bytes = bytes.to_bytes();
        let value = serde_json::from_slice(&bytes)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned()));
        (status, value)
    }

    async fn get(&self, path: &str) -> Value {
        self.send("GET", path, None).await.1
    }

    async fn post(&self, route: &str, body: Value) -> Value {
        let path = format!("/api/locked-books/{route}");
        let (status, answer) = self.send("POST", &path, Some(body)).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        answer
    }

    async fn change_an_entry(&self) {
        let entry = self.get("/api/review/item/1").await;
        let fingerprint = entry["item"]["fingerprint"]
            .as_str()
            .expect("a fingerprint");
        let path = format!("/api/transactions/1?fingerprint={fingerprint}");
        let patch = json!({ "description": "Rent for January" });
        let (status, answer) = self.send("PATCH", &path, Some(patch)).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
    }

    /// Start on the made-up books, and unlock them.
    async fn unlocked() -> Self {
        Self::unlocked_with(|world| world.our_books(JOURNAL)).await
    }

    async fn unlocked_with(books: impl FnOnce(&FakeWorld) -> PathBuf) -> Self {
        let app = Self::new();
        let file = books(&app.world);
        let page = app
            .state
            .protected_books()
            .begin(&app.state, &Launch::Protected(file));
        assert_eq!(page, Ok(Page::Unlock));
        let answer = app.post("unlock", json!({ "password": PASSWORD })).await;
        assert_eq!(answer["result"], "ok", "{answer}");
        assert_eq!(answer["status"]["state"], "open");
        app
    }
}

#[tokio::test]
async fn unlocking_shows_the_books_and_locking_forgets_them() {
    let app = App::unlocked().await;
    assert_eq!(
        app.get("/transactions").await.as_array().map(Vec::len),
        Some(1)
    );
    assert!(app.state.editing_enabled());

    let locked = app.post("lock", json!({})).await;
    assert_eq!(locked["result"], "ok", "{locked}");
    assert_eq!(locked["status"]["state"], "locked");
    assert_eq!(locked["status"]["justLocked"], true);
    assert_eq!(app.get("/transactions").await, json!([]));
    assert_eq!(app.get("/accountnames").await, json!([]));
    assert!(!app.state.editing_enabled());
    assert!(app.state.location().is_none());
}

/// Reporter has the books open, or Finder, and Ledgeline is started on the last
/// ones it had.
#[tokio::test]
async fn books_that_are_open_elsewhere_open_with_no_question() {
    let app = App::new();
    let file = app.world.our_books(JOURNAL);
    ledgeline::recents::record(app.state.app_dirs(), &file);
    app.world.open_elsewhere(&file);
    let launch = Launch::new(None, app.state.app_dirs());
    assert_eq!(launch, Launch::Protected(file));
    let page = app.state.protected_books().begin(&app.state, &launch);
    assert_eq!(page, Ok(Page::Books));

    let status = app.get("/api/locked-books").await;
    assert_eq!(status["state"], "open", "{status}");
    assert_eq!(status["hasPassword"], true);
    let entries = app.get("/transactions").await;
    assert_eq!(entries.as_array().map(Vec::len), Some(1));
    let locked = app.post("lock", json!({})).await;
    assert_eq!(locked["result"], "ok", "{locked}");
    assert_eq!(locked["status"]["state"], "locked");
}

/// The browser would keep an answer that may be kept in its cache on disk.
#[tokio::test]
async fn no_answer_about_protected_books_may_be_kept() {
    let app = App::unlocked().await;
    let may_be_kept = async || {
        let request = Request::get("/transactions").body(Body::empty());
        let answer = router_with_state(app.state.clone())
            .oneshot(request.expect("a request"))
            .await
            .expect("an answer");
        assert!(answer.headers().contains_key(header::ETAG));
        answer.headers()[header::CACHE_CONTROL] != "no-store"
    };
    assert!(!may_be_kept().await);
    // Ejected in Finder: what was read is still answered with.
    let books = app.world.volumes().join("Books");
    let locked = app.world.root().join(".locked/Our Books/Books");
    std::fs::rename(books, locked).expect("moved");
    std::fs::remove_file(app.world.root().join(".unlocked/Our Books")).expect("removed");
    assert_eq!(app.get("/api/locked-books").await["gone"], true);
    let entries = app.get("/transactions").await;
    assert_eq!(entries.as_array().map(Vec::len), Some(1));
    assert!(!may_be_kept().await);

    let plain = app.world.root().join("plain.journal");
    std::fs::write(&plain, JOURNAL).expect("a file");
    let opened = app
        .state
        .protected_books()
        .open_journal(&plain, |at| app.state.rebind_editor(at));
    opened.expect("opens");
    assert!(may_be_kept().await);
}

#[tokio::test]
async fn a_wrong_password_leaves_them_locked() {
    let app = App::new();
    let file = app.world.our_books(JOURNAL);
    let protected = app.state.protected_books();
    assert_eq!(protected.ask_for(&app.state, &file), Ok(Page::Unlock));
    let answer = app.post("unlock", json!({ "password": "no" })).await;
    assert_eq!(answer["result"], "wrongPassword");
    assert_eq!(app.get("/api/locked-books").await["state"], "locked");
    assert_eq!(app.get("/transactions").await, json!([]));
}

/// Each change that can be undone holds what was in the files.
#[tokio::test]
async fn locking_forgets_what_could_be_undone() {
    let app = App::unlocked().await;
    let changes = async || {
        let undo = app.get("/api/edit/undo").await;
        undo["changes"].as_array().map(Vec::len)
    };
    app.change_an_entry().await;
    assert_eq!(changes().await, Some(1));
    app.post("lock", json!({})).await;
    app.post("unlock", json!({ "password": PASSWORD })).await;
    assert_eq!(changes().await, Some(0));
}

/// They are still open, and so is what was changed in them.
#[tokio::test]
async fn a_change_can_still_be_undone_when_locking_fails() {
    let app = App::unlocked().await;
    app.change_an_entry().await;
    let broken = app.world.root().join(".broken");
    std::fs::write(&broken, "").expect("broken");
    let answer = app.post("lock", json!({})).await;
    assert_eq!(answer["result"], "failed", "{answer}");
    std::fs::remove_file(&broken).expect("mended");

    let undo = app.get("/api/edit/undo").await;
    let id = undo["changes"][0]["id"].clone();
    let (status, answer) = app
        .send("POST", "/api/edit/undo", Some(json!({ "id": id })))
        .await;
    assert_eq!(status, StatusCode::OK, "{answer} {undo}");
    let main = app.world.volumes().join("Books/main.journal");
    assert_eq!(std::fs::read_to_string(main).expect("read"), JOURNAL);
}

/// What can't be kept inside them is kept nowhere else, and not after a lock.
#[tokio::test]
async fn locking_forgets_a_report_that_could_not_be_kept() {
    let report = "---\ntype: report\ntitle: Rent\njournal: ../main.journal\n---\n\n\
                  ```ledgeline-report\nbal expenses\n\nPie title=\"Rent\"\n```\n";
    let app = App::unlocked_with(|world| {
        world.file(
            "Our Books",
            &format!("password = {PASSWORD}\nid = one"),
            &[
                ("Books/main.journal", JOURNAL),
                ("Books/reports/rent.md", report),
                (&format!("Books/{PRIVATE_DIR}"), "not a folder"),
            ],
        )
    })
    .await;
    let found = app.get("/api/custom-report/reports").await;
    let id = found["reports"][0]["id"].clone();
    let block = json!({ "report": id, "index": 0 });
    let (status, chosen) = app
        .send("POST", "/api/custom-report/choose", Some(block.clone()))
        .await;
    assert_eq!(status, StatusCode::OK, "{chosen}");
    assert_eq!(chosen["kept"], "nothing can be saved in these books.");
    assert_eq!(
        app.get("/api/custom-report").await["shown"]["title"],
        "Rent"
    );

    app.post("lock", json!({})).await;
    app.post("unlock", json!({ "password": PASSWORD })).await;
    assert_eq!(app.get("/api/custom-report").await["shown"], Value::Null);
    let (status, _) = app
        .send("POST", "/api/custom-report/preview", Some(block))
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

/// A program keeps a disk from being ejected by its working folder alone, long
/// after it has closed the file.
#[cfg(unix)]
#[tokio::test]
async fn an_editor_works_outside_protected_books() {
    let app = App::unlocked().await;
    let editors_folder = editor_that_notes_its_folder(app.state.app_dirs());
    let open = json!({ "transaction": 1 });
    let (status, answer) = app
        .send("POST", "/api/external-editor/open", Some(open))
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(editors_folder(), "/");
}

/// A file staged for import, and what was read from it, belongs to the books.
#[tokio::test]
async fn locking_forgets_a_statement_dropped_on_the_import_page() {
    let app = App::unlocked().await;
    let files_in = |folder: &std::path::Path| {
        walk(folder)
            .into_iter()
            .filter(|path| path.is_file())
            .count()
    };
    let inside = app.state.book_dirs().temp_dir;
    assert!(inside.starts_with(app.world.volumes()));
    let upload = Request::builder()
        .method("POST")
        .uri("/api/import/stage")
        .header("x-ledgeline-filename", "march.csv")
        .body(Body::from("date,amount\n2026-03-01,5\n"))
        .expect("a request");
    let answer = router_with_state(app.state.clone())
        .oneshot(upload)
        .await
        .expect("an answer");
    assert_eq!(answer.status(), StatusCode::OK);
    assert!(files_in(&inside) > 0);
    app.post("lock", json!({})).await;
    let locked = app.world.root().join(".locked/Our Books/Books");
    let kept = locked.join(
        inside
            .strip_prefix(app.world.volumes().join("Books"))
            .expect("in"),
    );
    assert_eq!(files_in(&kept), 0);
    assert_eq!(files_in(&app.state.app_dirs().temp_dir), 0);
    // And the next books can import again.
    app.post("unlock", json!({ "password": PASSWORD })).await;
}

fn walk(folder: &std::path::Path) -> Vec<std::path::PathBuf> {
    std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .flat_map(|entry| {
            let path = entry.path();
            let inside = walk(&path);
            std::iter::once(path).chain(inside)
        })
        .collect()
}

#[tokio::test]
async fn the_routes_need_the_token() {
    use ledgeline::{AccessToken, Security, router_with_security};
    let app = App::new();
    let token = AccessToken::parse("a-token-for-the-tests").expect("a token");
    let router = router_with_security(app.state.clone(), Security::any_host(token));
    for (method, path) in [
        ("GET", "/api/locked-books"),
        ("POST", "/api/locked-books/unlock"),
        ("POST", "/api/locked-books/lock"),
        ("POST", "/api/locked-books/show"),
        ("POST", "/api/books/erase-leftovers"),
    ] {
        let request = Request::builder()
            .method(method)
            .uri(path)
            .body(Body::from("{}"))
            .expect("a request");
        let answer = router.clone().oneshot(request).await.expect("an answer");
        assert_eq!(answer.status(), StatusCode::UNAUTHORIZED, "{method} {path}");
    }
}

/// Not in a request line, a body, an error or a trace, however talkative the
/// log.
#[test]
fn no_log_holds_the_password() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let mut server = Command::new(env!("CARGO_BIN_EXE_ledgeline"));
    server.args(["--server", "--debug", "--port", "0"]);
    let log = log_of_an_unlock(
        server,
        ledgeline::TOKEN_ENV,
        &FakeWorld::new(scratch.path()),
    );
    assert!(
        log.contains("/api/locked-books/unlock"),
        "it says a lot:\n{log}"
    );
    assert_no_password(&log);
}

/// The terminal it was started from is closed, say: the app goes on, and says
/// what it has to into nothing.
#[test]
fn books_open_when_nobody_reads_the_log() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let mut server = Command::new(env!("CARGO_BIN_EXE_ledgeline"));
    server.args(["--server", "--debug", "--port", "0"]);
    unlock_with_nobody_reading(
        server,
        ledgeline::TOKEN_ENV,
        &FakeWorld::new(scratch.path()),
    );
}

/// A test's server must not forget which of the user's own books are to be locked.
#[test]
fn a_server_with_made_up_books_leaves_the_data_folder_alone() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let mut server = Command::new(env!("CARGO_BIN_EXE_ledgeline"));
    server.args(["--server", "--port", "0"]);
    ledgeline_shell::locked_books::testing::assert_leaves_the_data_folder_alone(
        server,
        ledgeline::TOKEN_ENV,
        &FakeWorld::new(scratch.path()),
    );
}
