//! Sync in Reporter over scratch books written here (every statement is
//! invented): which books, the loop's tick against Ledgeline's heartbeat,
//! Sync now, the toggle and its pin, the routes, and (hledger-gated, as
//! Ledgeline's suites are: `LEDGELINE_HLEDGER_SYNC_CHECK=1`) a watched CSV
//! imported end to end through Reporter's host.
//!
//! Hermetic: the app's folders are inside the scratch folder, secrets and
//! fetcher logins are in memory, claims settle at once, and the clock is
//! passed in.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt as _;
use ledgeline_core::feeds::devices;
use ledgeline_shell::AppDirs;
use ledgeline_shell::security::{AccessToken, Security};
use ledgeline_sync::runner::shared::BooksKey;
use ledgeline_sync::runner::{SyncHost, SyncSession, api, owner};
use serde_json::{Value, json};
use tower::ServiceExt as _;

use super::super::folder::Target;
use super::super::mbr::MbrGate;
use super::super::{AppState, router_with_gate};
use super::{host::SET_UP_IN_LEDGELINE, hosts};

const TOKEN: &str = "reporter-sync-test-token";
const PORT: u16 = 5186;
const SYNC_CHECK: &str = "LEDGELINE_HLEDGER_SYNC_CHECK";

/// 2026-09-01 12:00 UTC.
const NOW: i64 = 1_788_264_000;

macro_rules! require_hledger {
    () => {
        if std::env::var_os(SYNC_CHECK).is_none() {
            eprintln!("skipping: set {SYNC_CHECK}=1 (or run `just hledger-checks`)");
            return;
        }
    };
}

const JOURNAL: &str = "account assets:bank:checking\naccount expenses:groceries\n\n\
                       2026-07-01 Opening\n    assets:bank:checking  $100\n    equity:opening\n";

const RULES: &str = "skip 1\nfields date, id, amount, description\ndedup uid %id\n\
                     date-format %Y-%m-%d\naccount1 assets:bank:checking\n\
                     account2 expenses:groceries\ncurrency $\n";

const SOURCE: &str = "[[sync.source]]\nid = \"inbox\"\nkind = \"csv\"\nlabel = \"Inbox\"\n\
                      watch = \"inbox/\"\nrules = \"imports/inbox.rules\"\n\
                      target = \"main.journal\"\n";

struct Books {
    dir: tempfile::TempDir,
    root: PathBuf,
    state: AppState,
    router: Router,
}

impl Books {
    /// Books with `ledgeline_toml` (none when empty), opened as a folder.
    fn new(ledgeline_toml: &str) -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().join("books");
        let write = |relative: &str, text: &str| {
            let path = root.join(relative);
            std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
            std::fs::write(path, text).expect("write");
        };
        write("main.journal", JOURNAL);
        write("imports/inbox.rules", RULES);
        std::fs::create_dir_all(root.join("inbox")).expect("inbox");
        if !ledgeline_toml.is_empty() {
            write("ledgeline.toml", ledgeline_toml);
        }
        let dirs = AppDirs::under(dir.path().join("app"));
        dirs.create_all().expect("app dirs");
        let state = AppState::new(dirs, None, false);
        state.sync().set_sessions(Arc::new(|| {
            SyncSession::new()
                .with_secrets(Arc::new(ledgeline_sync::runner::MemoryStore::new()))
                .with_fetcher_store(Arc::new(ledgeline_sync::auth::MemoryStore::new()))
                .with_settle(Duration::ZERO)
        }));
        state
            .open(&Target::of(&root).expect("a folder"))
            .expect("opens");
        let token = AccessToken::parse(TOKEN).expect("token");
        let gate = Arc::new(MbrGate::new(token.clone(), PORT, Vec::new()).expect("gate"));
        let router = router_with_gate(state.clone(), Security::local(token, PORT), gate);
        Self {
            root: root.canonicalize().expect("canonical"),
            dir,
            state,
            router,
        }
    }

    fn path(&self, relative: &str) -> PathBuf {
        self.root.join(relative)
    }

    fn write(&self, relative: &str, text: &str) {
        let path = self.path(relative);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        std::fs::write(path, text).expect("write");
    }

    fn read(&self, relative: &str) -> String {
        std::fs::read_to_string(self.path(relative)).unwrap_or_default()
    }

    fn global_prefs(&self) -> String {
        std::fs::read_to_string(self.dir.path().join("app/config/ui-prefs.toml"))
            .unwrap_or_default()
    }

    fn set_global(&self, text: &str) {
        std::fs::write(self.dir.path().join("app/config/ui-prefs.toml"), text).expect("prefs");
    }

    fn cache(&self) -> PathBuf {
        self.dir.path().join("app/cache")
    }

    /// Ledgeline's heartbeat for these books, at `at`.
    fn ledgeline_beat(&self, at: i64) {
        owner::beat(&self.cache(), &BooksKey::of_root(&self.root), at).expect("beat");
    }

    /// The `.ledgeline-sync-*.toml` files in the books, sorted.
    fn device_files(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(&self.root)
            .expect("list")
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with(".ledgeline-sync-"))
            .collect();
        names.sort();
        names
    }

    async fn call(&self, method: &str, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
        let mut builder = Request::builder()
            .method(method)
            .uri(uri)
            .header(header::HOST, format!("127.0.0.1:{PORT}"))
            .header(header::AUTHORIZATION, format!("Bearer {TOKEN}"));
        let request = match body {
            Some(body) => {
                builder = builder.header(header::CONTENT_TYPE, "application/json");
                builder.body(Body::from(body.to_string()))
            }
            None => builder.body(Body::empty()),
        }
        .expect("request");
        let response = self
            .router
            .clone()
            .oneshot(request)
            .await
            .expect("response");
        let status = response.status();
        let bytes = response
            .into_body()
            .collect()
            .await
            .expect("body")
            .to_bytes();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }
}

fn source_toml() -> String {
    SOURCE.to_string()
}

// ---------------------------------------------------------------------------
// Which books
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn books_without_sync_have_no_host_and_no_button() {
    let books = Books::new("[reporter]\nremember-last-report = true\n");
    assert!(hosts(&books.state).is_empty());
    let (status, body) = books.call("GET", "/api/sync/status", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["available"], false, "{body}");
    let (status, body) = books.call("POST", "/api/sync/now", None).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_journal_whose_ledgeline_toml_has_sync_is_synced() {
    let books = Books::new(&source_toml());
    let found = hosts(&books.state);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].main().as_str(), "main.journal");
    // The same host comes back while the folder stays open: its session (the
    // run lock, the running flag) is the one the loop and the routes share.
    let again = hosts(&books.state);
    assert!(std::ptr::eq(found[0].session(), again[0].session()));
}

#[tokio::test(flavor = "multi_thread")]
async fn reporter_never_writes_the_sync_setup() {
    let books = Books::new(&source_toml());
    let host = hosts(&books.state).remove(0);
    let error = host
        .edit_ledger_text(|text| Ok(format!("{text}\n# changed\n")))
        .expect_err("refused");
    assert_eq!(error.to_string(), SET_UP_IN_LEDGELINE);
    assert_eq!(books.read("ledgeline.toml"), source_toml());
}

// ---------------------------------------------------------------------------
// The loop's tick, Ledgeline's heartbeat and Sync now
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn auto_sync_is_idle_while_the_toggle_is_off() {
    let books = Books::new(&source_toml());
    assert!(super::auto_tick(&books.state, NOW).await.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn auto_sync_waits_while_ledgeline_has_the_books_open() {
    let books = Books::new(&source_toml());
    books.set_global("autoSync = true\n");
    books.ledgeline_beat(NOW - 30);
    assert!(
        super::auto_tick(&books.state, NOW).await.is_empty(),
        "a fresh heartbeat keeps Reporter's auto sync idle"
    );
    assert!(books.device_files().is_empty(), "nothing ran");
    let (_, status) = books.call("GET", "/api/sync/status", None).await;
    assert_eq!(status["autoSync"], true, "{status}");
}

#[tokio::test(flavor = "multi_thread")]
async fn auto_sync_runs_once_ledgeline_heartbeat_is_stale() {
    let books = Books::new(&source_toml());
    books.set_global("autoSync = true\n");
    books.ledgeline_beat(NOW - owner::FRESH_SECS - 60);
    let ran = super::auto_tick(&books.state, NOW).await;
    assert_eq!(
        ran.len(),
        1,
        "a stale heartbeat leaves the books to Reporter"
    );
    assert_eq!(ran[0].imported, 0, "nothing in the inbox yet");
    assert_eq!(
        books.device_files().len(),
        1,
        "the run wrote this device's file"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn sync_now_runs_while_ledgeline_is_in_charge() {
    let books = Books::new(&source_toml());
    books.ledgeline_beat(NOW - 30);
    let (status, body) = books.call("POST", "/api/sync/now", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["imported"], 0, "{body}");
    assert_eq!(body["needsPerson"], json!([]), "{body}");
    assert_eq!(books.device_files().len(), 1, "Sync now ran");
}

#[tokio::test(flavor = "multi_thread")]
async fn sync_now_leaves_a_unit_another_device_is_running() {
    let books = Books::new(&source_toml());
    let now = ledgeline_sync::runner::now_seconds();
    let other = devices::DeviceId::parse("bbbbbbbbbbbb").expect("id");
    let mut file = devices::DeviceFile::new(other.clone(), now);
    file.set_claim(
        devices::Unit::Source("inbox"),
        devices::App::Ledgeline,
        now - 60,
    );
    books.write(&devices::file_name(&other), &devices::serialize(&file));

    let (_, status) = books.call("GET", "/api/sync/status", None).await;
    assert_eq!(status["syncingElsewhere"], true, "{status}");
    let (_, run) = books.call("POST", "/api/sync/now", None).await;
    assert_eq!(run["syncingElsewhere"][0]["id"], "inbox", "{run}");
    assert_eq!(run["syncingElsewhere"][0]["app"], "ledgeline", "{run}");
}

/// What needs a person is what `sync-state.json` holds now, which every app
/// on this device writes: it shows with no run of Reporter's own (auto sync
/// off, Ledgeline in charge, nothing due) and clears once a later run fixes it.
#[tokio::test(flavor = "multi_thread")]
async fn needs_person_follows_the_shared_sync_state_without_a_run() {
    use ledgeline_core::import::SPREADSHEETS_UNSUPPORTED;
    use ledgeline_sync::runner::{sources, update_state};
    let books = Books::new(&source_toml());
    let host = hosts(&books.state).remove(0);
    let key = sources::state_key(&host, "inbox").expect("key");
    let left = |warnings: Vec<String>| {
        let key = key.clone();
        update_state(&host, move |memory| {
            memory.sources.entry(key).or_default().last_result = Some(sources::LastResult {
                imported: 0,
                files: 1,
                warnings,
            });
        });
    };
    // Ledgeline's run (or an earlier one of Reporter's) left a spreadsheet.
    left(vec![format!(
        "may.xlsx wasn't imported: {SPREADSHEETS_UNSUPPORTED}"
    )]);
    let (_, status) = books.call("GET", "/api/sync/status", None).await;
    assert_eq!(status["needsPerson"], 1, "{status}");
    // A later run imported it: the count clears, with no run here.
    assert!(
        super::auto_tick(&books.state, NOW).await.is_empty(),
        "auto is off"
    );
    left(Vec::new());
    let (_, status) = books.call("GET", "/api/sync/status", None).await;
    assert_eq!(status["needsPerson"], 0, "{status}");
}

#[test]
fn a_runs_failures_are_listed_once_each() {
    use ledgeline_sync::runner::wire::{WireProblem, WireSyncRun};
    let summary = |problems: &[&str]| {
        api::summarize(WireSyncRun {
            ok: false,
            requests_today: 0,
            quota_warning: false,
            accounts: Vec::new(),
            problems: problems.iter().map(|p| WireProblem::setup(*p)).collect(),
            sources: Vec::new(),
            syncing_elsewhere: Vec::new(),
        })
    };
    let run = super::WireRun::of(&[summary(&["b failed", "a failed"]), summary(&["b failed"])]);
    assert_eq!(run.problems, vec!["a failed", "b failed"]);
}

// ---------------------------------------------------------------------------
// The toggle
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn the_toggle_writes_ledgelines_global_auto_sync() {
    let books = Books::new(&source_toml());
    let (status, body) = books
        .call("PATCH", "/api/ui-prefs", Some(json!({"autoSync": true})))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["prefs"]["autoSync"], true, "{body}");
    assert!(
        books.global_prefs().contains("autoSync = true"),
        "{}",
        books.global_prefs()
    );
    assert_eq!(
        books.read("ledgeline.toml"),
        source_toml(),
        "never the folder"
    );
    // The sync reads it back as Ledgeline does.
    let host = hosts(&books.state).remove(0);
    assert!(host.sync_settings().auto_sync);
    let (_, status) = books.call("GET", "/api/sync/status", None).await;
    assert_eq!(status["autoSync"], true, "{status}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pinned_auto_sync_wins_and_says_so() {
    let books = Books::new(&format!("[ui]\nautoSync = false\n\n{SOURCE}"));
    books.set_global("autoSync = true\n");
    let (_, prefs) = books.call("GET", "/api/ui-prefs", None).await;
    assert_eq!(prefs["prefs"]["autoSync"], false, "{prefs}");
    assert!(
        prefs["localKeys"]
            .as_array()
            .is_some_and(|keys| keys.contains(&json!("autoSync"))),
        "{prefs}"
    );
    let (_, status) = books.call("GET", "/api/sync/status", None).await;
    assert_eq!(status["autoSync"], false, "{status}");
    assert!(super::auto_tick(&books.state, NOW).await.is_empty());
}

// ---------------------------------------------------------------------------
// End to end (hledger)
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn a_watched_csv_is_imported_and_the_dashboards_hear_it() {
    require_hledger!();
    let books = Books::new(&source_toml());
    books.write(
        "inbox/august.csv",
        "date,id,amount,description\n2026-08-01,u1,-10,Reporter row one\n\
         2026-08-02,u2,-20,Reporter row two\n",
    );
    let mut changes = books.state.folder().expect("open").subscribe();

    let (status, run) = books.call("POST", "/api/sync/now", None).await;
    assert_eq!(status, StatusCode::OK, "{run}");
    assert_eq!(run["imported"], 2, "{run}");
    assert_eq!(run["ok"], true, "{run}");
    assert_eq!(run["problems"], json!([]), "{run}");

    let journal = books.read("main.journal");
    assert!(journal.contains("Reporter row one"), "{journal}");
    assert!(journal.contains("Reporter row two"), "{journal}");
    // The user's file stays where it was; this device's file holds the state.
    assert!(books.path("inbox/august.csv").is_file());
    let files = books.device_files();
    assert_eq!(files.len(), 1, "{files:?}");
    let parsed = devices::parse(&books.read(&files[0]))
        .expect("device file")
        .value;
    let seen = devices::seen_text(&parsed.sources["inbox"].dedup.seen);
    assert!(seen.contains("2026-08-01 u1"), "{seen}");

    // Published at once, as Track's entries are: the open report re-asks.
    let mut heard = Vec::new();
    while let Ok(changed) = changes.try_recv() {
        heard.extend(changed.paths);
    }
    assert!(heard.iter().any(|p| p == "main.journal"), "{heard:?}");

    let (_, status) = books.call("GET", "/api/sync/status", None).await;
    assert!(status["lastRun"].as_i64().is_some(), "{status}");
    assert_eq!(status["needsPerson"], 0, "{status}");

    // Nothing new: nothing imported twice.
    let (_, again) = books.call("POST", "/api/sync/now", None).await;
    assert_eq!(again["imported"], 0, "{again}");
    assert_eq!(books.read("main.journal"), journal);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_watched_spreadsheet_is_left_for_ledgeline() {
    require_hledger!();
    // A folder watch reads only `.csv` files; a glob reads what it matches.
    let books = Books::new(&SOURCE.replace("watch = \"inbox/\"", "watch = \"inbox/*.xlsx\""));
    // An xlsx is a zip; detection is enough, and nothing opens it here.
    std::fs::write(
        books.path("inbox/may.xlsx"),
        b"PK\x03\x04junkPK\x05\x06tail",
    )
    .expect("xlsx");
    let journal = books.read("main.journal");
    let (status, run) = books.call("POST", "/api/sync/now", None).await;
    assert_eq!(status, StatusCode::OK, "{run}");
    assert_eq!(run["needsPerson"], json!(["source.inbox"]), "{run}");
    assert_eq!(books.read("main.journal"), journal);
    let (_, status) = books.call("GET", "/api/sync/status", None).await;
    assert_eq!(status["needsPerson"], 1, "{status}");
    // Nor does it say it was read, or Ledgeline would never look at it.
    for entry in std::fs::read_dir(books.path("")).expect("books").flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with(".ledgeline-sync-") {
            let device = books.read(&name);
            assert!(!device.contains("last_success"), "{device}");
            assert!(!device.contains("may.xlsx"), "{device}");
        }
    }
}
