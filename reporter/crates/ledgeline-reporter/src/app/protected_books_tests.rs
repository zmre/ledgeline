//! Books in a file with a password, through the routes the unlock page uses,
//! over the made-up files of `ledgeline_shell::locked_books::testing`.

use std::path::PathBuf;

use axum::Router;
use axum::http::StatusCode;
use ledgeline_core::ui_prefs::UiPrefsSession;
use ledgeline_shell::AppDirs;
use ledgeline_shell::locked_books::BooksHost as _;
use ledgeline_shell::locked_books::testing::{FakeWorld, PASSWORD};
use ledgeline_shell::recents;
use ledgeline_shell::security::{AccessToken, Security};
use serde_json::{Value, json};

use super::folder::Target;
use super::tests::{PORT, TOKEN, json_of, request};
use super::{AppState, router};

const JOURNAL: &str = "\
2026-01-05 Rent
    expenses:rent       $900.00
    assets:checking
";

/// Reporter with nothing open yet, and made-up protected books.
struct App {
    state: AppState,
    router: Router,
    world: FakeWorld,
    file: PathBuf,
    _scratch: tempfile::TempDir,
}

fn app() -> App {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let world = FakeWorld::new(scratch.path());
    let dirs = AppDirs::under(world.root().join("app"));
    dirs.create_all().expect("its folders");
    let file = world.our_books(JOURNAL);
    let books = world.protected("Ledgeline Reporter", &dirs);
    let state = AppState::with_ui_prefs(dirs, None, false, UiPrefsSession::default())
        .with_protected_books(books, tokio::runtime::Handle::current());
    let token = AccessToken::parse(TOKEN).expect("a token");
    App {
        router: router(
            state.clone(),
            Security::local(token.clone(), PORT),
            token,
            PORT,
            Vec::new(),
        ),
        state,
        world,
        file,
        _scratch: scratch,
    }
}

impl App {
    async fn post(&self, path: &str, body: Value) -> Value {
        let (status, answer) = json_of(&self.router, request("POST", path, Some(body), true)).await;
        assert_eq!(status, StatusCode::OK, "{path}: {answer}");
        answer
    }

    async fn unlock(&self, password: &str) -> Value {
        self.post("/api/locked-books/unlock", json!({ "password": password }))
            .await
    }

    async fn folder(&self) -> Value {
        json_of(&self.router, request("GET", "/api/folder", None, true))
            .await
            .1
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_protected_file_is_opened_through_the_unlock_page() {
    let app = app();
    let asked = app.post("/api/open", json!({ "path": app.file })).await;
    assert_eq!(asked, json!({ "unlock": true }));
    assert_eq!(app.folder().await["open"], false);

    assert_eq!(app.unlock("no").await["result"], "wrongPassword");
    let opened = app.unlock(PASSWORD).await;
    assert_eq!(opened["result"], "ok", "{opened}");
    assert_eq!(app.folder().await["name"], "Books");

    let locked = app.post("/api/locked-books/lock", json!({})).await;
    assert_eq!(locked["result"], "ok", "{locked}");
    assert_eq!(app.folder().await["open"], false);
    assert!(app.state.folder().is_none());
}

/// Opening a folder in books that are unlocked already is the same as having
/// unlocked them here.
#[tokio::test(flavor = "multi_thread")]
async fn a_folder_another_app_unlocked_is_remembered_by_its_file() {
    let app = app();
    app.post("/api/open", json!({ "path": app.file })).await;
    app.unlock(PASSWORD).await;
    let journal = app
        .state
        .folder()
        .and_then(|folder| folder.journal().map(std::path::Path::to_path_buf));
    let journal = journal.expect("a journal");
    assert!(journal.starts_with(app.world.volumes()));
    let target = Target::of(&journal).expect("a journal");
    app.state.open(&target).expect("opens");
    assert!(app.state.protected().can_lock());
    assert_eq!(
        recents::most_recent(app.state.app_dirs()),
        None,
        "a protected file is no journal"
    );
    assert_eq!(
        app.state.protected().recent(&journal),
        app.file.canonicalize().expect("canonical")
    );
}
