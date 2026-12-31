//! What is left on the computer once protected books are locked: nothing that
//! was in them.
//!
//! The books hold a payee with a name nobody else has. A whole session on them
//! runs in a process of its own, whose home and temp folders are scratch ones,
//! so what a library puts there is found too. Then those are searched for the
//! name. The same session on ordinary books must find it, or the search proves
//! nothing.
//!
//! The parts that need hledger run with `LEDGELINE_HLEDGER_SYNC_CHECK=1`, as in
//! `sync_sources.rs`.

#![cfg(all(feature = "ai", unix))]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt as _;
use ledgeline::{AppDirs, AppState, DesktopHost, MemoryStore, router_with_state};
use ledgeline_shell::locked_books::testing::{FakeWorld, PASSWORD};
use ledgeline_shell::locked_books::{Launch, PRIVATE_DIR, Page};
use serde_json::{Value, json};
use tower::ServiceExt as _;

const PAYEE: &str = "Marlowe Tea Rooms";
const JOURNAL: &str = "\
2026-03-01 Opening
    assets:bank          $500.00
    equity:opening

2026-03-14 Marlowe Tea Rooms
    expenses:cakes       $30.21
    assets:bank
";
const STATEMENT: &str = "date,id,amount,description\n2026-03-20,a1,-12.40,Marlowe Tea Rooms\n";
const RULES: &str = "skip 1\nfields date, id, amount, description\n\
                     date-format %Y-%m-%d\naccount1 assets:bank\n\
                     account2 expenses:cakes\ncurrency $\n";
/// A report of the user's own, for Reports > Custom.
const REPORT: &str = "\
---
type: report
title: Marlowe Tea Rooms
journal: ../main.journal
---

```ledgeline-report
bal expenses -M -b 2026-01-01 -e 2027-01-01

Bar title=\"Marlowe Tea Rooms\"
```
";
/// Another program's books.
const QIF: &str = "\
!Account
NChecking
TBank
^
!Type:Bank
D3/21/2026
T-9.80
PMarlowe Tea Rooms
LCakes
^
";
/// What the made-up bank answers: a list, and more about each thing on it.
const LIST: &str = r#"{"items": [{"id": "a1", "date": "2026-03-20", "amount": "-12.40"}]}"#;
const DETAIL: &str = r#"{"id": "a1", "description": "Marlowe Tea Rooms"}"#;

/// Set for the process that has the session: the scratch folder, and which
/// books.
const ROOT: &str = "LEDGELINE_LEAK_TEST_ROOT";
const ORDINARY: &str = "LEDGELINE_LEAK_TEST_ORDINARY";

fn has_hledger() -> bool {
    std::env::var_os("LEDGELINE_HLEDGER_SYNC_CHECK").is_some()
}

/// Every file under `folder` with the payee in it.
fn files_that_tell(folder: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .flat_map(|entry| {
            let path = entry.path();
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                return files_that_tell(&path);
            }
            let bytes = std::fs::read(&path).unwrap_or_default();
            let tells = bytes
                .windows(PAYEE.len())
                .any(|part| part.eq_ignore_ascii_case(PAYEE.as_bytes()))
                || path.to_string_lossy().contains(PAYEE);
            tells.then_some(path).into_iter().collect()
        })
        .collect()
}

/// Have the session in a process of its own, and answer what tells of it in the
/// folders outside the books.
fn left_after_a_session(ordinary: bool) -> Vec<PathBuf> {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let root = scratch.path().canonicalize().expect("canonical");
    let folder = |name: &str| {
        let folder = root.join(name);
        std::fs::create_dir_all(&folder).expect("a folder");
        folder
    };
    let (home, temp) = (folder("home"), folder("temp"));
    let mut session = Command::new(std::env::current_exe().expect("this program"));
    session
        .args(["--exact", "a_session", "--nocapture", "--test-threads=1"])
        .env(ROOT, &root)
        .env("HOME", &home)
        .env("TMPDIR", &temp)
        .env("LEDGELINE_IGNORE_USER_HLEDGER_CONF", "1");
    for variable in [
        "LEDGELINE_CONFIG_DIR",
        "LEDGELINE_DATA_DIR",
        "LEDGER_FILE",
        "XDG_CONFIG_HOME",
        "XDG_CACHE_HOME",
        "XDG_DATA_HOME",
    ] {
        session.env_remove(variable);
    }
    if ordinary {
        session.env(ORDINARY, "1");
    }
    let output = session.output().expect("it runs");
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    [home, temp]
        .iter()
        .flat_map(|folder| files_that_tell(folder))
        .map(|path| path.strip_prefix(&root).expect("in it").to_path_buf())
        .collect()
}

#[test]
fn nothing_in_protected_books_is_found_outside_them_after_a_session() {
    assert_eq!(left_after_a_session(false), Vec::<PathBuf>::new());
}

#[test]
fn the_search_finds_what_ordinary_books_leave() {
    let left = left_after_a_session(true);
    let has = |part: &str| {
        left.iter()
            .any(|path| path.to_string_lossy().contains(part))
    };
    assert!(has("ai-changesets") && has("ui-prefs.toml"), "{left:?}");
    if has_hledger() {
        assert!(
            has("ai-recipes.toml") && has("sync/fetched") && has("fetcher"),
            "{left:?}"
        );
    }
}

/// A desktop shell whose user picks this file.
struct Picks(PathBuf);

impl DesktopHost for Picks {
    fn pick_folder(&self) -> Option<PathBuf> {
        Some(self.0.clone())
    }

    fn journal_opened(&self, _main: &Path) {}

    fn can_open_invoicer(&self) -> bool {
        false
    }

    fn open_invoicer(&self, _journal: &Path) -> Result<(), String> {
        Err("not in these tests".to_string())
    }
}

struct App(AppState);

impl App {
    async fn send(&self, method: &str, path: &str, body: Option<Value>) -> Value {
        let body = body.map_or_else(Body::empty, |body| Body::from(body.to_string()));
        let request = Request::builder()
            .method(method)
            .uri(path)
            .header("content-type", "application/json")
            .body(body)
            .expect("a request");
        self.answer(request).await
    }

    async fn answer(&self, request: Request<Body>) -> Value {
        let asked = format!("{} {}", request.method(), request.uri());
        let protected = self.0.protected_books().can_lock();
        let answer = router_with_state(self.0.clone())
            .oneshot(request)
            .await
            .expect("an answer");
        let status = answer.status();
        if protected {
            let kept = &answer.headers()[header::CACHE_CONTROL];
            assert_eq!(kept, "no-store", "{asked}");
        }
        let bytes = answer.into_body().collect().await.expect("a body");
        let text = String::from_utf8_lossy(&bytes.to_bytes()).into_owned();
        assert_eq!(status, StatusCode::OK, "{asked}: {text}");
        serde_json::from_str(&text).unwrap_or(Value::String(text))
    }

    /// Ask the assistant, and wait until it is done.
    async fn ask(&self, session: &str) {
        let path = format!("/api/ai/sessions/{session}");
        let text = json!({ "text": format!("what about {PAYEE}?") });
        self.send("POST", &format!("{path}/messages"), Some(text))
            .await;
        let mut after = 0;
        for _ in 0..50 {
            let next = format!("{path}/events?after={after}&wait=2000");
            let body = self.send("GET", &next, None).await;
            after = body["next"].as_u64().expect("next");
            let events = body["events"].as_array().expect("events");
            if events.iter().any(|event| event["type"] == "turnEnd") {
                return;
            }
        }
        panic!("the turn never ended");
    }

    async fn open_chat(&self) -> String {
        let chat = self.send("POST", "/api/ai/sessions", None).await;
        chat["id"].as_str().expect("an id").to_string()
    }

    async fn filter(&self) {
        let payee = PAYEE.replace(' ', "%20");
        for asked in [
            format!("preview?q=payee:%22{payee}%22"),
            "suggest?before=payee:Marl&after=".to_string(),
            format!("instead?text={payee}"),
            format!("narrow?text=&by=payee&name={payee}"),
            "examples".to_string(),
        ] {
            self.send("GET", &format!("/api/filter/{asked}"), None)
                .await;
        }
        let filtered = format!("/api/reports/accounts?q=payee:%22{payee}%22");
        self.send("GET", &filtered, None).await;
    }

    /// Reports > Custom, and its Excel file.
    async fn show_a_report(&self) {
        let found = self.send("GET", "/api/custom-report/reports", None).await;
        let block = json!({"report": found["reports"][0]["id"], "index": 0});
        for route in ["preview", "choose"] {
            let path = format!("/api/custom-report/{route}");
            self.send("POST", &path, Some(block.clone())).await;
        }
        let include = Some(json!({"include": true}));
        let chosen = self
            .send("POST", "/api/custom-report/include-chart", include)
            .await;
        assert_eq!(chosen["kept"], Value::Null, "{chosen}");
        let shown = self.send("GET", "/api/custom-report", None).await;
        assert_eq!(shown["shown"]["title"], PAYEE, "{shown}");
        assert_eq!(shown["shown"]["includeChart"], true, "{shown}");
        self.send("GET", "/api/custom-report/workbook?chart=true", None)
            .await;
    }

    /// Half a statement ticked, and left.
    async fn reconcile(&self) {
        self.send("GET", "/api/reconcile/accounts", None).await;
        let asked = "/api/reconcile/session?account=assets:bank&commodity=$&date=2026-03-31";
        let session = self.send("GET", asked, None).await;
        let rows = session["rows"].as_array().expect("rows");
        let row = rows.iter().find(|row| row["description"] == PAYEE);
        let draft = json!({"account": "assets:bank", "commodity": "$", "date": "2026-03-31",
            "inclusive": false, "reopen": null, "ticked": [row.expect("a row")["id"]],
            "statement": {"mantissa": "46979", "places": 2}});
        self.send("PUT", "/api/reconcile/draft", Some(draft.clone()))
            .await;
        self.send("POST", "/api/reconcile/explain", Some(draft))
            .await;
        self.send("GET", "/api/reconcile/changed", None).await;
    }

    async fn look_at_another_programs_books(&self) {
        let upload = Request::post("/api/import/stage")
            .header("x-ledgeline-filename", "home.qif")
            .body(Body::from(QIF))
            .expect("a request");
        let staged = self.answer(upload).await;
        let stage = staged["stageId"].as_str().expect("an id");
        let path = |rest: &str| format!("/api/import/qb-journal/{stage}{rest}");
        self.send("GET", &path(""), None).await;
        self.send("GET", &path("/problems"), None).await;
        self.send("GET", &path("/examples?name=Checking"), None)
            .await;
        let mapping = json!({"mapping": {"Checking": {"account": "assets:bank"},
            "Cakes": {"account": "expenses:cakes"}}});
        for list in ["/preview", "/entries", "/details", "/similar"] {
            self.send("POST", &path(list), Some(mapping.clone())).await;
        }
        self.send("GET", "/api/import/original-names", None).await;
    }

    /// New books in a protected file, from what another program exported.
    async fn start_new_books(&self) {
        self.send("POST", "/api/new-ledger/folder", None).await;
        let password = json!({ "password": PASSWORD });
        let unlocked = self
            .send("POST", "/api/new-ledger/unlock", Some(password))
            .await;
        let new = json!({"folderId": unlocked["folder"]["id"], "title": PAYEE, "accounts": [],
            "inside": PAYEE, "importing": QIF.len(),
            "currency": {"commodity": "$", "side": "left", "spaced": false,
                "decimals": 2, "decimalMark": "period"}});
        self.send("POST", "/api/new-ledger", Some(new)).await;
        assert!(self.0.protected_books().can_lock());
        self.look_at_another_programs_books().await;
    }

    /// Everything that writes about the books outside of them.
    async fn use_everything(&self) {
        for page in ["/transactions", "/accountnames", "/api/edit/undo"] {
            self.send("GET", page, None).await;
        }

        // A statement dropped on the import page, and looked at.
        let upload = Request::post("/api/import/stage")
            .header("x-ledgeline-filename", "march.csv")
            .body(Body::from(STATEMENT))
            .expect("a request");
        self.answer(upload).await;
        self.filter().await;
        self.show_a_report().await;
        self.reconcile().await;
        self.look_at_another_programs_books().await;

        let profile = json!({"profile": {
            "name": "Local", "kind": "openai-compatible",
            "url": "http://127.0.0.1:9/v1", "model": "qwen"
        }});
        self.send("PUT", "/api/ai/profiles/local", Some(profile))
            .await;
        // A change the assistant made, which can be undone.
        let chat = self.open_chat().await;
        self.ask(&chat).await;
        let approve = format!("/api/ai/sessions/{chat}/proposals/p1/approve");
        let approved = self.send("POST", &approve, Some(json!({}))).await;
        assert_eq!(approved["applied"], true, "{approved}");
        let kept = self.send("GET", "/api/ai/changesets", None).await;
        assert_eq!(kept["changesets"].as_array().map(Vec::len), Some(1));

        if has_hledger() {
            // A saved report on the payee.
            let chat = self.open_chat().await;
            self.ask(&chat).await;
            let report = json!({"session": chat, "dataset": "d1", "name": PAYEE,
                "view": {"kind": "bar", "x": "account", "y": ["amount"]}});
            let saved = self.send("POST", "/api/ai/recipes", Some(report)).await;
            assert_eq!(saved["thisLedger"], true, "{saved}");
            // A bank sync.
            let source = json!({"kind": "fetcher", "label": "Bank", "recipe": "bank.largs",
                "rules": "imports/a.csv.rules", "target": "main.journal"});
            self.send("POST", "/api/sync/sources", Some(source)).await;
            let ran = self.send("POST", "/api/sync/sources/bank/run", None).await;
            assert_eq!(ran["lastResult"]["imported"], 1, "{ran}");
        }
    }
}

/// A bank on this computer; its address.
async fn serve_a_bank() -> String {
    use axum::routing::get;
    let bank = axum::Router::new()
        .route("/list", get(|| async { LIST }))
        .route("/item/{id}", get(|| async { DETAIL }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await;
    let listener = listener.expect("a port");
    let address = listener.local_addr().expect("an address").to_string();
    tokio::spawn(async move { axum::serve(listener, bank).await });
    address
}

/// Not a test by itself: the session of [`left_after_a_session`].
#[tokio::test(flavor = "multi_thread")]
async fn a_session() {
    let Some(root) = std::env::var_os(ROOT).map(PathBuf::from) else {
        return;
    };
    let dirs = AppDirs::from_env();
    for dir in [&dirs.config_dir, &dirs.cache_dir, &dirs.data_dir] {
        let dir = dir.as_deref().expect("a folder");
        assert!(dir.starts_with(&root), "never the real one: {dir:?}");
    }
    assert!(dirs.temp_dir.starts_with(&root));

    let world = FakeWorld::new(&root.join("world"));
    let script = [
        json!({"calls": [{"name": "propose_changes", "arguments": {
            "title": format!("{PAYEE} is dining"),
            "rationale": "It is a tea room.",
            "edits": [{"kind": "edit_transaction", "index": 2, "date": "2026-03-14",
                "description": PAYEE,
                "ops": [{"op": "replace_postings", "postings": [0], "with": [
                    {"account": "expenses:dining", "amount": "$30.21"}]}]}],
            "invariants": []
        }}]}),
        json!({"text": "Proposed."}),
        json!({"calls": [{"name": "hledger", "arguments": {
            "command": "balance", "query": [format!("payee:{PAYEE}")]}}]}),
        json!({"text": "Here it is."}),
    ];
    let set_up = |state: AppState| {
        App(state
            .with_app_dirs(dirs.clone())
            .with_protected_books(world.protected("Ledgeline", &dirs))
            .with_secret_store(Arc::new(MemoryStore::new()))
            .with_fetcher_store(Arc::new(ledgeline_sync::auth::MemoryStore::new()))
            .with_scripted_ai(&script)
            .with_desktop(Arc::new(Picks(world.root().join("New Books.dmg")))))
    };
    let recipe = format!(
        "--url=http://{bank}/list\n--records=items\n--date=date\n--since=all\n\
         --detail-url=http://{bank}/item/${{id}}\n--columns=date,id,amount,description=detail.description\n",
        bank = serve_a_bank().await
    );
    let files = [
        ("Books/main.journal", JOURNAL),
        ("Books/imports/a.csv.rules", RULES),
        ("Books/bank.largs", &recipe),
        ("Books/reports/cakes.md", REPORT),
    ];

    if std::env::var_os(ORDINARY).is_some() {
        for (at, text) in files {
            let at = root.join(at);
            std::fs::create_dir_all(at.parent().expect("a folder")).expect("a folder");
            std::fs::write(at, text).expect("a file");
        }
        let state = AppState::from_journal_path(root.join("Books/main.journal"));
        let app = set_up(state.expect("the books open"));
        app.use_everything().await;
        return;
    }

    let file = world.file(
        "Our Books",
        &format!("password = {PASSWORD}\nid = one"),
        &files,
    );
    let empty = ledgeline_core::parse_journal("", "").expect("an empty journal");
    let app = set_up(AppState::from_journal(&empty));
    let launch = Launch::Protected(file);
    let page = app.0.protected_books().begin(&app.0, &launch);
    assert_eq!(page, Ok(Page::Unlock));
    let password = json!({ "password": PASSWORD });
    let unlocked = app
        .send("POST", "/api/locked-books/unlock", Some(password))
        .await;
    assert_eq!(unlocked["result"], "ok", "{unlocked}");
    app.use_everything().await;

    // It was all written, inside.
    let inside = files_that_tell(&world.volumes().join("Books").join(PRIVATE_DIR));
    let has = |part: &str| {
        inside
            .iter()
            .any(|path| path.to_string_lossy().contains(part))
    };
    assert!(
        has("ai-changesets") && has("ledgeline-stage-") && has("ui-prefs.toml"),
        "{inside:?}"
    );
    let beside = files_that_tell(&world.volumes().join("Books"));
    let ticks = |path: &PathBuf| path.to_string_lossy().contains(".ledgeline-reconcile-");
    assert!(beside.iter().any(ticks), "{beside:?}");
    if has_hledger() {
        assert!(
            has("ai-recipes.toml") && has("sync/fetched") && has("fetcher"),
            "{inside:?}"
        );
    }
    // Nor is anything outside while they are open, when an app may crash.
    let outside = ["home", "temp"].map(|folder| files_that_tell(&root.join(folder)));
    assert_eq!(outside.concat(), Vec::<PathBuf>::new());

    let locked = app.send("POST", "/api/locked-books/lock", None).await;
    assert_eq!(locked["result"], "ok", "{locked}");
    let undo = app.send("GET", "/api/ai/changesets", None).await;
    assert_ne!(undo["changesets"].as_array().map(Vec::len), Some(1));

    let facts = format!("password = {PASSWORD}");
    world.file("New Books", &facts, &[("New Books/.fseventsd/log", "")]);
    app.start_new_books().await;
    let locked = app.send("POST", "/api/locked-books/lock", None).await;
    assert_eq!(locked["result"], "ok", "{locked}");
}
