//! File → New into a file with a password, over the made-up files of
//! `ledgeline_shell::locked_books::testing`. A stand-in for the desktop shell
//! chooses the file.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt as _;
use ledgeline::{AppDirs, AppState, DesktopHost, router_with_state};
use ledgeline_shell::locked_books::ProtectedBooks;
use ledgeline_shell::locked_books::testing::{
    FakeWorld, PASSWORD, assert_no_password, log_of_an_unlock_at,
};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt as _;

const OLD: &str = "2026-01-05 Rent\n    expenses:rent       $900.00\n    assets:checking\n";

#[derive(Default)]
struct FakeHost {
    choice: Mutex<Option<PathBuf>>,
    /// What happens while the folder picker is up.
    meanwhile: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    opened: Mutex<Vec<PathBuf>>,
}

impl DesktopHost for FakeHost {
    fn pick_folder(&self) -> Option<PathBuf> {
        if let Some(happens) = self.meanwhile.lock().expect("not poisoned").take() {
            happens();
        }
        self.choice.lock().expect("not poisoned").clone()
    }

    fn journal_opened(&self, main: &Path) {
        let mut opened = self.opened.lock().expect("not poisoned");
        opened.push(main.to_path_buf());
    }

    fn can_open_invoicer(&self) -> bool {
        false
    }

    fn open_invoicer(&self, _journal: &Path) -> Result<(), String> {
        Err("not in these tests".to_string())
    }
}

/// The desktop app with ordinary books open, and a folder of made-up files.
struct App {
    state: AppState,
    host: Arc<FakeHost>,
    protected: ProtectedBooks,
    world: FakeWorld,
    old: PathBuf,
    _scratch: TempDir,
}

impl App {
    fn new() -> Self {
        let scratch = tempfile::tempdir().expect("a scratch folder");
        let world = FakeWorld::new(scratch.path());
        let dirs = AppDirs::under(world.root().join("app"));
        dirs.create_all().expect("its folders");
        let old = world.root().join("old.journal");
        std::fs::write(&old, OLD).expect("a journal");
        let protected = world.protected("Ledgeline", &dirs);
        let host = Arc::new(FakeHost::default());
        let state = AppState::from_journal_path(&old)
            .expect("opens")
            .with_app_dirs(dirs)
            .with_protected_books(protected.clone())
            .with_desktop(host.clone());
        Self {
            state,
            host,
            protected,
            world,
            old,
            _scratch: scratch,
        }
    }

    /// `My Books.dmg`, which says `facts` too: new, as Disk Utility makes it.
    fn my_books(&self, facts: &str) -> PathBuf {
        let facts = format!("password = {PASSWORD}\nid = mine\n{facts}");
        self.world
            .file("My Books", &facts, &[("My Books/.fseventsd/log", "")])
    }

    fn top(&self) -> PathBuf {
        self.world.volumes().join("My Books")
    }

    /// Whether `My Books.dmg` is locked, once whoever let go of it is gone.
    fn is_locked(&self) -> bool {
        self.world.lock_what_nobody_uses();
        !self.top().exists()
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
        let text = String::from_utf8_lossy(&bytes.to_bytes()).into_owned();
        if path.starts_with("/api/new-ledger") {
            let root = self.world.root().to_string_lossy();
            assert!(!text.contains(root.as_ref()), "a path leaked: {text}");
        }
        let value = serde_json::from_str(&text).unwrap_or(Value::String(text));
        (status, value)
    }

    async fn post(&self, path: &str, body: Value) -> Value {
        let (status, answer) = self.send("POST", path, Some(body)).await;
        assert!(status.is_success(), "{path}: {status} {answer}");
        answer
    }

    async fn choose(&self, path: &Path) -> Value {
        *self.host.choice.lock().expect("not poisoned") = Some(path.to_path_buf());
        self.post("/api/new-ledger/folder", json!({})).await
    }

    async fn unlock(&self, password: &str) -> Value {
        self.post("/api/new-ledger/unlock", json!({ "password": password }))
            .await
    }

    /// The new file, chosen and unlocked: how the wizard names it.
    async fn unlocked(&self, facts: &str) -> Value {
        self.choose(&self.my_books(facts)).await;
        let answer = self.unlock(PASSWORD).await;
        assert_eq!(answer["result"], "ok", "{answer}");
        answer["folder"].clone()
    }

    async fn create(&self, folder: &Value, more: Value) -> (StatusCode, Value) {
        let mut body = json!({
            "folderId": folder["id"],
            "title": "Ours",
            "currency": {"commodity": "$", "side": "left", "spaced": false,
                "decimals": 2, "decimalMark": "period"},
            "accounts": [],
        });
        let more = more.as_object().expect("an object").clone();
        body.as_object_mut().expect("an object").extend(more);
        self.send("POST", "/api/new-ledger", Some(body)).await
    }

    async fn state_name(&self) -> Value {
        let (_, status) = self.send("GET", "/api/locked-books", None).await;
        status["state"].clone()
    }

    /// The books that were open still are, and nothing says otherwise.
    async fn old_books_are_open(&self) {
        assert_eq!(self.state_name().await, "none");
        let (_, entries) = self.send("GET", "/transactions", None).await;
        assert_eq!(entries.as_array().map(Vec::len), Some(1));
        assert_eq!(std::fs::read_to_string(&self.old).expect("read"), OLD);
    }
}

#[tokio::test]
async fn a_locked_file_asks_for_its_password_and_the_new_books_go_in_it() {
    let app = App::new();
    let (_, wizard) = app.send("GET", "/api/new-ledger", None).await;
    assert_eq!(wizard["protectedFiles"], true, "{wizard}");
    let file = app.my_books("");
    let chosen = app.choose(&file).await;
    assert_eq!(chosen["folder"], Value::Null, "{chosen}");
    assert_eq!(chosen["locked"]["state"], "locked", "{chosen}");
    assert_eq!(chosen["locked"]["name"], "My Books");
    assert_eq!(chosen["locked"]["hasPassword"], true);
    app.old_books_are_open().await;

    let wrong = app.unlock("a mistyped sentence").await;
    assert_eq!(wrong["result"], "wrongPassword", "{wrong}");
    assert_eq!(wrong["status"]["state"], "locked");
    assert_eq!(wrong["folder"], Value::Null);

    let right = app.unlock(PASSWORD).await;
    assert_eq!(right["result"], "ok", "{right}");
    let folder = &right["folder"];
    assert_eq!(folder["name"], "My Books");
    assert_eq!(folder["empty"], true);
    assert_eq!(
        folder["protected"],
        json!({"name": "My Books", "hasPassword": true, "top": true})
    );
    assert_eq!(folder["problem"], Value::Null);
    app.old_books_are_open().await;

    let (status, made) = app.create(folder, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{made}");
    let main = app.top().join("main.journal");
    assert!(app.top().join("accounts.journal").is_file());
    assert_eq!(
        *app.host.opened.lock().expect("not poisoned"),
        std::slice::from_ref(&main)
    );
    // As protected books: they can be locked, are remembered by their file, and
    // hold what is written about them.
    assert_eq!(app.state_name().await, "open");
    assert!(app.protected.can_lock());
    assert_eq!(app.protected.recent(&main), file);
    assert!(app.state.book_dirs().temp_dir.starts_with(app.top()));
    let locked = app.post("/api/locked-books/lock", json!({})).await;
    assert_eq!(locked["result"], "ok", "{locked}");
    assert!(!app.top().exists());
}

#[tokio::test]
async fn what_is_imported_next_is_staged_in_the_new_books() {
    let app = App::new();
    let folder = app.unlocked("").await;
    let (status, made) = app.create(&folder, json!({ "importing": 90 })).await;
    assert_eq!(status, StatusCode::OK, "{made}");
    let csv = "date,id,amount,description\n2026-03-20,a1,-12.40,Cakes\n";
    let upload = Request::post("/api/import/stage")
        .header("x-ledgeline-filename", "march.csv")
        .body(Body::from(csv))
        .expect("a request");
    let answer = router_with_state(app.state.clone())
        .oneshot(upload)
        .await
        .expect("an answer");
    assert_eq!(answer.status(), StatusCode::OK);
    let staged = app.state.book_dirs().temp_dir;
    assert!(staged.starts_with(app.top()), "{}", staged.display());
    assert!(std::fs::read_dir(staged).expect("read").next().is_some());
}

/// A file of the right kind can have none. It is just as good a place, and the
/// wizard says so.
#[tokio::test]
async fn a_file_without_a_password_asks_for_none() {
    let app = App::new();
    let file = app.world.file("Plain", "", &[("Plain/.fseventsd/log", "")]);
    let chosen = app.choose(&file).await["folder"].clone();
    let protected = json!({"name": "Plain", "hasPassword": false, "top": true});
    assert_eq!(chosen["protected"], protected, "{chosen}");
    let (status, made) = app.create(&chosen, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{made}");
    assert!(!app.protected.can_lock());
}

/// As `protected_books.rs` has it for the unlock page.
#[test]
fn no_log_holds_the_password() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let world = FakeWorld::new(scratch.path());
    let facts = format!("password = {PASSWORD}");
    let file = world.file("My Books", &facts, &[("My Books/.fseventsd/log", "")]);
    let picks = world.root().join("picks");
    std::fs::write(&picks, file.to_string_lossy().as_bytes()).expect("a file");
    let mut server = Command::new(env!("CARGO_BIN_EXE_ledgeline"));
    server
        .args(["--server", "--debug", "--port", "0"])
        .env(ledgeline::PICKS_FAKE_ENV, &picks);
    let log = log_of_an_unlock_at(
        "/api/new-ledger/unlock",
        Some("/api/new-ledger/folder"),
        server,
        ledgeline::TOKEN_ENV,
        &world,
    );
    assert!(log.contains("/api/new-ledger/unlock"), "it says a lot");
    assert_no_password(&log);
}

#[tokio::test]
async fn they_can_go_in_a_folder_inside_it() {
    let app = App::new();
    let folder = app.unlocked("").await;
    for name in ["../out", "a/b", ".hidden", "a\\b", ".."] {
        let (status, answer) = app.create(&folder, json!({ "inside": name })).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{name}: {answer}");
    }
    assert_eq!(std::fs::read_dir(app.top()).expect("read").count(), 1);
    let (status, made) = app.create(&folder, json!({ "inside": " Shop " })).await;
    assert_eq!(status, StatusCode::OK, "{made}");
    assert_eq!(made["folder"], "Shop");
    assert!(app.top().join("Shop/main.journal").is_file());
    assert!(!app.top().join("main.journal").exists());
    assert_eq!(app.state_name().await, "open");
}

/// Books that are in it already stay as they are.
#[tokio::test]
async fn a_file_with_something_in_it_needs_a_folder() {
    let app = App::new();
    let facts = format!("password = {PASSWORD}");
    let file = app
        .world
        .file("My Books", &facts, &[("My Books/Old/main.journal", OLD)]);
    app.choose(&file).await;
    let folder = app.unlock(PASSWORD).await["folder"].clone();
    assert_eq!(folder["empty"], false);
    for inside in [json!({}), json!({ "inside": "Old" })] {
        let (status, answer) = app.create(&folder, inside).await;
        assert_eq!(status, StatusCode::CONFLICT, "{answer}");
    }
    let (status, made) = app.create(&folder, json!({ "inside": "New" })).await;
    assert_eq!(status, StatusCode::OK, "{made}");
    let old = std::fs::read_to_string(app.top().join("Old/main.journal"));
    assert_eq!(old.expect("read"), OLD);
}

#[tokio::test]
async fn leaving_the_wizard_locks_it_again() {
    let app = App::new();
    app.unlocked("").await;
    assert!(!app.is_locked());
    app.post("/api/new-ledger/leave", json!({})).await;
    assert!(app.is_locked());
    app.old_books_are_open().await;
}

/// File > Open while the wizard is up, say.
#[tokio::test]
async fn opening_other_books_ends_the_wizard_too() {
    let app = App::new();
    let folder = app.unlocked("").await;
    let opened = app
        .protected
        .open_journal(&app.old, |at| app.state.rebind_editor(at));
    opened.expect("opens");
    assert!(app.is_locked());
    let (status, answer) = app.create(&folder, json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{answer}");
}

#[tokio::test]
async fn choosing_another_place_locks_the_first() {
    let app = App::new();
    app.unlocked("").await;
    let plain = app.world.root().join("Plain");
    std::fs::create_dir(&plain).expect("a folder");
    let chosen = app.choose(&plain).await;
    assert_eq!(chosen["folder"]["protected"], Value::Null, "{chosen}");
    assert!(app.is_locked());
}

/// A place that can't be read, or is no protected file at all. The page goes on
/// showing the one before.
#[tokio::test]
async fn a_place_that_is_refused_leaves_the_one_before() {
    for is_protected in [false, true] {
        let app = App::new();
        let first = if is_protected {
            app.unlocked("").await
        } else {
            let plain = app.world.root().join("Plain");
            std::fs::create_dir(&plain).expect("a folder");
            app.choose(&plain).await["folder"].clone()
        };
        for refused in ["old.journal", "not there", "not there.dmg"] {
            *app.host.choice.lock().expect("not poisoned") = Some(app.world.root().join(refused));
            let (status, answer) = app.send("POST", "/api/new-ledger/folder", None).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}: {answer}");
        }
        app.world.lock_what_nobody_uses();
        assert_eq!(app.top().exists(), is_protected, "it is still held");
        let (status, made) = app.create(&first, json!({})).await;
        assert_eq!(status, StatusCode::OK, "{made}");
    }
}

/// The page goes away while the picker is up, or while what was picked is looked
/// at. What comes of it is nobody's any more.
#[tokio::test]
async fn a_place_picked_after_the_wizard_was_left_is_let_go_of() {
    let app = App::new();
    let file = app
        .world
        .file("My Books", "", &[("My Books/.fseventsd/log", "")]);
    *app.host.choice.lock().expect("not poisoned") = Some(file);
    let state = app.state.clone();
    let leaves = move || {
        let leave = Request::post("/api/new-ledger/leave")
            .body(Body::empty())
            .expect("a request");
        let left = tokio::runtime::Handle::current()
            .block_on(router_with_state(state).oneshot(leave))
            .expect("an answer");
        assert_eq!(left.status(), StatusCode::NO_CONTENT);
    };
    *app.host.meanwhile.lock().expect("not poisoned") = Some(Box::new(leaves));
    let (status, answer) = app.send("POST", "/api/new-ledger/folder", None).await;
    assert_eq!(status, StatusCode::CONFLICT, "{answer}");
    assert!(app.is_locked());
}

/// The books the unlock page waits for are in the very file: nothing opens them,
/// and the choice stays good.
#[tokio::test]
async fn the_file_of_the_books_that_are_locked_can_be_chosen() {
    let app = App::new();
    let folder = app.unlocked("").await;
    let (status, _) = app.create(&folder, json!({ "inside": "One" })).await;
    assert_eq!(status, StatusCode::OK);
    let locked = app.post("/api/locked-books/lock", json!({})).await;
    assert_eq!(locked["result"], "ok", "{locked}");

    app.choose(&app.world.root().join("My Books.dmg")).await;
    let folder = app.unlock(PASSWORD).await["folder"].clone();
    let (_, page) = app.send("GET", "/api/locked-books", None).await;
    assert_eq!(page["state"], "locked", "{page}");
    assert_ne!(page["openElsewhere"], true, "{page}");
    let (status, made) = app.create(&folder, json!({ "inside": "Two" })).await;
    assert_eq!(status, StatusCode::OK, "{made}");
    assert_eq!(app.state_name().await, "open");
}

/// Somebody unlocked it in Finder: it isn't ours to lock, and asks for nothing.
#[tokio::test]
async fn a_file_that_is_open_already_asks_for_nothing_and_stays_open() {
    let app = App::new();
    let file = app.my_books("");
    app.world.open_elsewhere(&file);
    let chosen = app.choose(&file).await;
    assert_eq!(chosen["locked"], Value::Null, "{chosen}");
    assert_eq!(chosen["folder"]["protected"]["top"], true, "{chosen}");
    app.post("/api/new-ledger/leave", json!({})).await;
    assert!(!app.is_locked());
}

/// The way there was before: its disk, or a folder on it.
#[tokio::test]
async fn a_folder_on_its_disk_gives_the_same_books() {
    for inside in [None, Some("Books")] {
        let app = App::new();
        let file = app.my_books("");
        app.world.open_elsewhere(&file);
        let folder = inside.map_or_else(|| app.top(), |name| app.top().join(name));
        std::fs::create_dir_all(&folder).expect("a folder");
        let chosen = app.choose(&folder).await["folder"].clone();
        let protected = json!({"name": "My Books", "hasPassword": true, "top": inside.is_none()});
        assert_eq!(chosen["protected"], protected, "{chosen}");
        let (status, made) = app.create(&chosen, json!({})).await;
        assert_eq!(status, StatusCode::OK, "{made}");
        assert_eq!(app.state_name().await, "open");
        assert_eq!(app.protected.recent(&folder.join("main.journal")), file);
    }
}

#[tokio::test]
async fn a_read_only_file_says_so_before_anything_is_written() {
    let app = App::new();
    let folder = app.unlocked("read-only = yes").await;
    let problem = folder["problem"].as_str().expect("a problem");
    assert!(problem.contains("read-only"), "{problem}");
    let (status, answer) = app.create(&folder, json!({ "inside": "Books" })).await;
    assert_eq!(status, StatusCode::CONFLICT, "{answer}");
    assert_eq!(std::fs::read_dir(app.top()).expect("read").count(), 1);
}

#[tokio::test]
async fn too_little_room_says_so_before_anything_is_written() {
    let app = App::new();
    let folder = app.unlocked("left = 100000").await;
    let more = json!({ "inside": "Books", "importing": 60_000 });
    let (status, answer) = app.create(&folder, more).await;
    assert_eq!(status, StatusCode::CONFLICT, "{answer}");
    let said = answer.to_string();
    assert!(said.contains("enough room"), "{said}");
    assert_eq!(std::fs::read_dir(app.top()).expect("read").count(), 1);
    app.old_books_are_open().await;

    let (status, made) = app.create(&folder, json!({ "importing": 1000 })).await;
    assert_eq!(status, StatusCode::OK, "{made}");
}

#[tokio::test]
async fn a_file_in_use_or_of_another_kind_says_so_and_can_be_left() {
    for (facts, state, result) in [
        ("in-use = yes", "inUse", "inUse"),
        ("unsupported = yes", "locked", "unsupported"),
    ] {
        let app = App::new();
        let chosen = app.choose(&app.my_books(facts)).await;
        assert_eq!(chosen["locked"]["state"], state, "{chosen}");
        let answer = app.unlock(PASSWORD).await;
        assert_eq!(answer["result"], result, "{answer}");
        assert_eq!(answer["status"]["state"], result, "{answer}");
        app.post("/api/new-ledger/leave", json!({})).await;
        let (status, _) = app.send("GET", "/api/new-ledger/unlock", None).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }
}

/// Its disk is ejected in Finder while the wizard goes on.
#[tokio::test]
async fn a_file_that_was_locked_meanwhile_is_chosen_again() {
    let app = App::new();
    let folder = app.unlocked("").await;
    let locked = app.world.root().join(".locked/My Books/My Books");
    std::fs::rename(app.top(), locked).expect("moved");
    std::fs::remove_file(app.world.root().join(".unlocked/My Books")).expect("removed");
    let (status, answer) = app.create(&folder, json!({ "inside": "Books" })).await;
    assert_eq!(status, StatusCode::CONFLICT, "{answer}");
    assert!(answer.to_string().contains("choose it again"), "{answer}");
    assert!(!app.top().exists());
}

/// The books that are open are in the very file that is chosen.
#[tokio::test]
async fn the_file_of_the_open_books_can_hold_more_and_still_be_locked() {
    let app = App::new();
    let folder = app.unlocked("").await;
    let (status, _) = app.create(&folder, json!({ "inside": "One" })).await;
    assert_eq!(status, StatusCode::OK);
    let chosen = app.choose(&app.world.root().join("My Books.dmg")).await;
    assert_eq!(chosen["locked"], Value::Null, "{chosen}");
    let locked = app.post("/api/locked-books/lock", json!({})).await;
    assert_eq!(locked["result"], "ok", "{locked}");
    assert!(!app.top().exists());
}
