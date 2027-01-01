//! Books in a file with a password, through the routes the unlock page uses,
//! over the made-up files of `ledgeline_shell::locked_books::testing`.

use std::path::PathBuf;

use axum::Router;
use axum::http::{StatusCode, header};
use ledgeline_core::ui_prefs::UiPrefsSession;
use ledgeline_shell::AppDirs;
use ledgeline_shell::locked_books::BooksHost as _;
use ledgeline_shell::locked_books::testing::{FakeWorld, PASSWORD};
use ledgeline_shell::recents;
use ledgeline_shell::security::{AccessToken, Security};
use serde_json::{Value, json};

use super::folder::Target;
use super::tests::{PORT, TOKEN, json_of, request, send};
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

/// The browser would keep an answer that may be kept in its cache on disk: a
/// report, or a file in one.
#[tokio::test(flavor = "multi_thread")]
async fn no_page_or_file_of_protected_books_may_be_kept() {
    let app = app();
    let inside = app.world.root().join(".locked/Our Books/Books");
    std::fs::write(inside.join("about.md"), "# About us\n").expect("a file");
    std::fs::write(inside.join("receipt.pdf"), "%PDF-1.4\n").expect("a file");
    let report = "---\ntype: report\ntitle: Rent\njournal: main.journal\n---\n\n\
                  ```ledgeline-report\nbal expenses\n\nPie title=\"Rent\"\n```\n";
    std::fs::write(inside.join("rent.md"), report).expect("a file");
    app.post("/api/open", json!({ "path": app.file })).await;
    app.unlock(PASSWORD).await;
    let folder = app.state.folder().expect("open");
    folder.mbr_server().repo().wait_for_scan().await;
    let export = Some(json!({ "path": "rent.md" }));
    for (method, path, body) in [
        ("GET", "/", None),
        ("GET", "/about/", None),
        ("GET", "/receipt.pdf", None),
        ("GET", "/app/", None),
        ("GET", "/api/folder", None),
        ("GET", "/api/editor/ready", None),
        ("POST", "/api/export/xlsx", export),
    ] {
        let (status, headers, _) = send(&app.router, request(method, path, body, true)).await;
        assert_eq!(status, StatusCode::OK, "{path}");
        assert_eq!(headers[header::CACHE_CONTROL], "no-store", "{path}");
    }
}

/// Ledgeline has the books open, or Finder, and they are opened here too.
#[tokio::test(flavor = "multi_thread")]
async fn books_that_are_open_elsewhere_open_with_no_question() {
    let app = app();
    app.world.open_elsewhere(&app.file);
    let opened = app.post("/api/open", json!({ "path": app.file })).await;
    assert_eq!(opened["unlock"], Value::Null, "{opened}");
    assert_eq!(app.folder().await["name"], "Books");
    assert!(app.state.protected().can_lock());
    let locked = app.post("/api/locked-books/lock", json!({})).await;
    assert_eq!(locked["result"], "ok", "{locked}");
    assert_eq!(app.folder().await["open"], false);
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

/// What sync and the assistant write about the books goes into them, and
/// nowhere once they are locked.
#[cfg(all(feature = "sync", feature = "ai"))]
#[tokio::test(flavor = "multi_thread")]
async fn what_reporter_keeps_for_itself_stays_in_the_books() {
    use ledgeline_core::import::ImportHost as _;
    use ledgeline_shell::locked_books::BookDirs;
    use ledgeline_sync::runner::SyncHost as _;

    let app = app();
    let settings = "[[sync.source]]\nid = \"box\"\nkind = \"csv\"\nlabel = \"Box\"\n\
                    watch = \"in/\"\nrules = \"a.rules\"\ntarget = \"main.journal\"\n";
    let inside = app.world.root().join(".locked/Our Books/Books");
    std::fs::write(inside.join("ledgeline.toml"), settings).expect("a file");
    app.post("/api/open", json!({ "path": app.file })).await;
    app.unlock(PASSWORD).await;

    let books = app.world.volumes().join("Books");
    let dirs = app.state.book_dirs();
    assert!(dirs.state_dir.is_some_and(|dir| dir.starts_with(&books)));
    let synced = super::sync::hosts(&app.state);
    let [sync] = synced.as_slice() else {
        panic!("one journal syncs, not {}", synced.len());
    };
    assert!(sync.cache_dir().is_some_and(|dir| dir.starts_with(&books)));
    let scratch = sync.scratch().expect("a scratch folder");
    assert!(scratch.path().starts_with(&books) && sync.temp_dir().starts_with(&books));

    // Though a run is still going on them.
    let locked = app.post("/api/locked-books/lock", json!({})).await;
    assert_eq!(locked["result"], "ok", "{locked}");
    assert_eq!(sync.cache_dir(), None);
    assert!(sync.scratch().is_err());

    // Nor may it write among other books.
    let other = app.world.root().join("other");
    std::fs::create_dir(&other).expect("a folder");
    std::fs::write(other.join("main.journal"), JOURNAL).expect("a file");
    let target = Target::of(&other.join("main.journal")).expect("a journal");
    app.state.open(&target).expect("opens");
    assert_eq!(
        app.state.book_dirs(),
        BookDirs::of_app(app.state.app_dirs())
    );
    assert_eq!(sync.cache_dir(), None);
}

/// A program keeps a disk from being ejected by its working folder alone.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn an_editor_works_outside_protected_books() {
    use ledgeline_shell::locked_books::testing::editor_that_notes_its_folder;
    let app = app();
    let inside = app.world.root().join(".locked/Our Books/Books");
    std::fs::write(inside.join("rent.md"), "---\ntype: report\n---\n# Rent\n").expect("a file");
    app.post("/api/open", json!({ "path": app.file })).await;
    app.unlock(PASSWORD).await;
    let dirs = AppDirs::under(app.world.root().join("app"));
    let editors_folder = editor_that_notes_its_folder(&dirs);
    app.post("/api/external-editor/open", json!({ "path": "rent.md" }))
        .await;
    assert_eq!(editors_folder(), "/");
}

/// What Track can undo holds what was in the books.
#[tokio::test(flavor = "multi_thread")]
async fn locking_forgets_what_track_could_undo() {
    let app = app();
    let inside = app
        .world
        .root()
        .join(".locked/Our Books/Books/main.journal");
    let journal = format!("account fitness:run  ; track:sum\n\n{JOURNAL}");
    std::fs::write(inside, &journal).expect("a file");
    app.post("/api/open", json!({ "path": app.file })).await;
    app.unlock(PASSWORD).await;
    let run = json!({ "tracker": "fitness:run", "value": "3", "date": "2026-12-07", "today": "2026-12-07" });
    let log = async || app.post("/api/track/log", run.clone()).await["undo"].clone();
    let undo = async |token: Value| {
        let body = Some(json!({ "undo": token }));
        json_of(&app.router, request("POST", "/api/track/undo", body, true)).await
    };

    // Not when they stay open.
    let kept = log().await;
    let broken = app.world.root().join(".broken");
    std::fs::write(&broken, "").expect("broken");
    let failed = app.post("/api/locked-books/lock", json!({})).await;
    assert_eq!(failed["result"], "failed", "{failed}");
    std::fs::remove_file(&broken).expect("mended");
    let (status, answer) = undo(kept).await;
    assert_eq!(status, StatusCode::OK, "{answer}");

    let gone = log().await;
    let locked = app.post("/api/locked-books/lock", json!({})).await;
    assert_eq!(locked["result"], "ok", "{locked}");
    app.unlock(PASSWORD).await;
    let (status, answer) = undo(gone).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{answer}");
}
