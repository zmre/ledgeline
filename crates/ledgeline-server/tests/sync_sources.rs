//! Sync sources (`[[sync.source]]`): fetcher recipes, watched CSVs and
//! Apple receipt emails, over a scratch copy of `fixtures/sample.journal`.
//!
//! Hermetic: fetcher logins live in a `MemoryStore`, and the one "API" is an
//! axum server on 127.0.0.1 inside the test. Every statement and email is
//! invented here.
//!
//! The imports run hledger, so they are gated behind
//! `LEDGELINE_HLEDGER_SYNC_CHECK=1` like `sync_endpoints.rs`. The routes,
//! `ledgeline.toml`, status, dismissal and the "not on this computer" paths
//! always run.

mod common;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU16, Ordering};

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt;
use ledgeline::{AppDirs, AppState, MemoryStore, router_with_state};
use ledgeline_fetcher::auth::{Credential, Profile, Profiles, Secret, SecretStore};
use ledgeline_fetcher::config::ProfileName;
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

const SYNC_CHECK: &str = "LEDGELINE_HLEDGER_SYNC_CHECK";

macro_rules! require_hledger {
    () => {
        if std::env::var_os(SYNC_CHECK).is_none() {
            eprintln!("skipping: set {SYNC_CHECK}=1 (or run `just hledger-checks`)");
            return;
        }
    };
}

/// 2026-09-01 12:00 UTC.
const NOW: i64 = 1_788_264_000;

struct Tree {
    dir: TempDir,
    state: AppState,
    logins: Arc<ledgeline_fetcher::auth::MemoryStore>,
}

impl Tree {
    fn new() -> Self {
        let dir = TempDir::new().expect("temp dir");
        std::fs::copy(
            common::fixture_journal_path(),
            dir.path().join("sample.journal"),
        )
        .expect("copy the sample journal");
        let dirs = AppDirs::under(dir.path().join("app"));
        dirs.create_all().expect("app dirs");
        let logins = Arc::new(ledgeline_fetcher::auth::MemoryStore::new());
        let state = AppState::from_journal_path(dir.path().join("sample.journal"))
            .expect("opens")
            .with_app_dirs(dirs)
            .with_secret_store(Arc::new(MemoryStore::new()))
            .with_fetcher_store(logins.clone());
        Self { dir, state, logins }
    }

    fn path(&self, relative: &str) -> PathBuf {
        self.dir.path().join(relative)
    }

    fn write(&self, relative: &str, text: &str) {
        let path = self.path(relative);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        std::fs::write(path, text).expect("write");
    }

    fn read(&self, relative: &str) -> String {
        std::fs::read_to_string(self.path(relative)).unwrap_or_default()
    }

    async fn call(&self, method: &str, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
        let request = Request::builder()
            .method(method)
            .uri(uri)
            .header(header::CONTENT_TYPE, "application/json")
            .body(body.map_or_else(Body::empty, |body| {
                Body::from(serde_json::to_vec(&body).expect("json"))
            }))
            .expect("request");
        let response = router_with_state(self.state.clone())
            .oneshot(request)
            .await
            .expect("responds");
        let status = response.status();
        let bytes = response
            .into_body()
            .collect()
            .await
            .expect("body")
            .to_bytes();
        let text = String::from_utf8_lossy(&bytes).into_owned();
        (
            status,
            serde_json::from_str(&text).unwrap_or(Value::String(text)),
        )
    }

    async fn status(&self) -> Value {
        let (status, body) = self.call("GET", "/api/sync/status", None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    }

    async fn source(&self, id: &str) -> Value {
        let body = self.status().await;
        body["sources"]
            .as_array()
            .expect("sources")
            .iter()
            .find(|s| s["id"] == id)
            .cloned()
            .unwrap_or_else(|| panic!("{id} in {body}"))
    }

    async fn add(&self, body: Value) -> Value {
        let (status, answer) = self.call("POST", "/api/sync/sources", Some(body)).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        answer
    }

    async fn run(&self, id: &str) -> Value {
        let (status, answer) = self
            .call("POST", &format!("/api/sync/sources/{id}/run"), None)
            .await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        answer
    }

    async fn add_login(&self, name: &str, host: &str) {
        Profiles::new(self.logins.clone() as Arc<dyn SecretStore>)
            .with_env(|_| None)
            .add(
                &ProfileName(name.into()),
                &Profile::new(
                    host,
                    Credential::Bearer {
                        token: Secret::new("test-token"),
                    },
                ),
            )
            .await
            .expect("login stored");
    }
}

/// How many times `needle` appears in `haystack`.
fn count(haystack: &str, needle: &str) -> usize {
    haystack.matches(needle).count()
}

const UID_RULES: &str = "skip 1\nfields date, id, amount, description\ndedup uid %id\n\
                         date-format %Y-%m-%d\naccount1 assets:bank:checking\n\
                         account2 expenses:groceries\ncurrency $\n";

const DATE_RULES: &str = "skip 1\nfields date, id, amount, description\n\
                          date-format %Y-%m-%d\naccount1 assets:bank:checking\n\
                          account2 expenses:groceries\ncurrency $\n";

// ---------------------------------------------------------------------------
// Routes and ledgeline.toml
// ---------------------------------------------------------------------------

#[tokio::test]
async fn sources_are_added_changed_listed_and_removed() {
    let tree = Tree::new();
    tree.write("imports/watch.csv.rules", DATE_RULES);
    tree.write("statements/a.csv", "date,id,amount,description\n");
    tree.write("fetch/stripe.largs", "--url=https://api.example.test/x\n");
    assert!(!tree.path("ledgeline.toml").exists());

    let added = tree
        .add(json!({
            "kind": "csv",
            "label": "Lakeside statements",
            "watch": "statements/",
            "rules": "imports/watch.csv.rules",
            "target": "sample.journal"
        }))
        .await;
    assert_eq!(added["id"], "lakeside-statements");
    assert_eq!(added["kind"], "csv");
    assert_eq!(added["enabled"], true);
    assert!(added.get("problem").is_none(), "{added}");
    assert!(
        added.get("dismissed").is_none(),
        "omitted when false: {added}"
    );
    let toml = tree.read("ledgeline.toml");
    assert!(toml.contains("[[sync.source]]"), "{toml}");

    // A second with the same name gets its own id.
    let again = tree
        .add(json!({
            "kind": "csv", "label": "Lakeside statements", "watch": "statements/a.csv",
            "rules": "imports/watch.csv.rules", "target": "sample.journal", "enabled": false
        }))
        .await;
    assert_eq!(again["id"], "lakeside-statements-2");

    let (status, patched) = tree
        .call(
            "PATCH",
            "/api/sync/sources/lakeside-statements-2",
            Some(json!({"label": "Old", "enabled": true, "watch": "nowhere/"})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{patched}");
    assert_eq!(patched["label"], "Old");
    assert_eq!(patched["problem"]["code"], "missingFile", "{patched}");

    // Untrusted paths are refused before they are written.
    let (status, _) = tree
        .call(
            "POST",
            "/api/sync/sources",
            Some(
                json!({"kind": "csv", "label": "x", "watch": "../out", "rules": "a.rules",
                        "target": "sample.journal"}),
            ),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let (status, files) = tree
        .call("GET", "/api/sync/sources/files?kind=csv", None)
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(files, json!(["statements/a.csv"]));
    let (_, files) = tree
        .call("GET", "/api/sync/sources/files?kind=largs", None)
        .await;
    assert_eq!(files, json!(["fetch/stripe.largs"]));
    let (_, files) = tree
        .call("GET", "/api/sync/sources/files?kind=rules", None)
        .await;
    assert_eq!(files, json!(["imports/watch.csv.rules"]));

    let (status, body) = tree
        .call("DELETE", "/api/sync/sources/lakeside-statements-2", None)
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!({"ok": true}));
    let (status, _) = tree
        .call("DELETE", "/api/sync/sources/lakeside-statements-2", None)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(
        tree.status().await["sources"].as_array().map(Vec::len),
        Some(1)
    );
}

#[tokio::test]
async fn the_apple_rules_are_written_once_inside_the_books() {
    let tree = Tree::new();
    let (status, body) = tree
        .call(
            "POST",
            "/api/sync/sources/apple-rules",
            Some(json!({"path": "apple-receipts.csv.rules"})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({"path": "apple-receipts.csv.rules"}));
    let written = tree.read("apple-receipts.csv.rules");
    assert!(written.contains("fields date, order_id"), "{written}");

    // Never overwritten.
    tree.write("apple-receipts.csv.rules", "# mine\n");
    let (status, body) = tree
        .call(
            "POST",
            "/api/sync/sources/apple-rules",
            Some(json!({"path": "apple-receipts.csv.rules"})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(tree.read("apple-receipts.csv.rules"), "# mine\n");

    for bad in [
        "../apple.rules",
        "/tmp/apple.rules",
        ".hidden/apple.rules",
        "apple.txt",
    ] {
        let (status, body) = tree
            .call(
                "POST",
                "/api/sync/sources/apple-rules",
                Some(json!({"path": bad})),
            )
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}: {body}");
    }
}

#[tokio::test]
async fn dismissing_is_per_computer_and_never_touches_ledgeline_toml() {
    let tree = Tree::new();
    tree.write("imports/watch.csv.rules", DATE_RULES);
    tree.write("statements/a.csv", "date,id,amount,description\n");
    tree.add(json!({
        "kind": "csv", "label": "Box", "watch": "statements/",
        "rules": "imports/watch.csv.rules", "target": "sample.journal"
    }))
    .await;
    let toml = tree.read("ledgeline.toml");

    let (status, body) = tree
        .call(
            "POST",
            "/api/sync/dismiss",
            Some(json!({"kind": "source", "id": "box", "dismissed": true})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({"ok": true}));
    assert_eq!(tree.source("box").await["dismissed"], true);
    assert_eq!(
        tree.read("ledgeline.toml"),
        toml,
        "the shared file is untouched"
    );
    let global = tree.read("app/config/ui-prefs.toml");
    assert!(global.contains("syncDismissed"), "{global}");

    tree.call(
        "POST",
        "/api/sync/dismiss",
        Some(json!({"kind": "source", "id": "box", "dismissed": false})),
    )
    .await;
    assert!(tree.source("box").await.get("dismissed").is_none());

    let (status, _) = tree
        .call(
            "POST",
            "/api/sync/dismiss",
            Some(json!({"kind": "account", "id": "box", "dismissed": true})),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

// ---------------------------------------------------------------------------
// Fetchers whose login isn't on this computer
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_fetcher_whose_login_is_elsewhere_is_quiet_in_auto_and_said_in_manual() {
    let tree = Tree::new();
    tree.write("imports/stripe.rules", DATE_RULES);
    tree.write(
        "fetch/stripe.largs",
        "--url=http://127.0.0.1:9/list\n--auth=stripe\n--records=items\n--date=date\n\
         --columns=date,id,amount,description\n",
    );
    tree.add(json!({
        "kind": "fetcher", "label": "Stripe", "recipe": "fetch/stripe.largs",
        "rules": "imports/stripe.rules", "target": "sample.journal"
    }))
    .await;
    let source = tree.source("stripe").await;
    assert_eq!(source["problem"]["code"], "notOnThisDevice", "{source}");
    assert!(
        source["problem"]["hint"]
            .as_str()
            .is_some_and(|hint| hint.contains("ledgeline-fetcher auth add stripe")),
        "{source}"
    );

    // Auto sync skips it without recording anything.
    tree.state.run_sync_once(NOW).await;
    let source = tree.source("stripe").await;
    assert!(source.get("lastRun").is_none(), "{source}");

    // Sync now reports it, and the run is still ok.
    let run = tree.state.run_sync_now(NOW).await;
    assert_eq!(run["ok"], true, "{run}");
    assert_eq!(
        run["sources"][0]["problem"]["code"], "notOnThisDevice",
        "{run}"
    );
}

#[tokio::test]
async fn a_simplefin_connection_without_its_key_here_is_not_on_this_device() {
    let tree = Tree::new();
    tree.write(
        "ledgeline.toml",
        "[[sync.connection]]\nid = \"conn-1\"\nname = \"Bridge\"\n",
    );
    let body = tree.status().await;
    let connection = &body["connections"][0];
    assert_eq!(connection["notOnThisDevice"], true, "{body}");
    assert_eq!(connection["state"], "elsewhere", "{body}");
    assert!(connection.get("dismissed").is_none());

    let (status, _) = tree
        .call(
            "POST",
            "/api/sync/dismiss",
            Some(json!({"kind": "connection", "id": "conn-1", "dismissed": true})),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(tree.status().await["connections"][0]["dismissed"], true);
}

// ---------------------------------------------------------------------------
// Imports (hledger)
// ---------------------------------------------------------------------------

/// Two differently named statements of one source share hledger's dedup
/// state: a row in both is imported once.
#[tokio::test]
async fn overlapping_csvs_import_their_overlap_once_with_dedup_uid() {
    require_hledger!();
    let tree = Tree::new();
    tree.write("imports/uid.csv.rules", UID_RULES);
    tree.write(
        "inbox/august-a.csv",
        "date,id,amount,description\n2026-08-01,u1,-10,Source row one\n\
         2026-08-02,u2,-20,Source row two\n",
    );
    tree.add(json!({
        "kind": "csv", "label": "Inbox", "watch": "inbox/*.csv",
        "rules": "imports/uid.csv.rules", "target": "sample.journal"
    }))
    .await;
    let first = tree.run("inbox").await;
    assert_eq!(first["lastResult"]["imported"], 2, "{first}");
    assert!(first.get("problem").is_none(), "{first}");

    // A later download overlaps the first and reaches back before it.
    tree.write(
        "inbox/august-b.csv",
        "date,id,amount,description\n2026-07-30,u0,-5,Source row zero\n\
         2026-08-02,u2,-20,Source row two\n2026-08-03,u3,-30,Source row three\n",
    );
    let second = tree.run("inbox").await;
    assert_eq!(second["lastResult"]["imported"], 2, "{second}");
    assert_eq!(second["lastResult"]["files"], 2, "{second}");
    let journal = tree.read("sample.journal");
    for row in ["one", "two", "three", "zero"] {
        assert_eq!(count(&journal, &format!("Source row {row}")), 1, "{row}");
    }
    // The state lives in the source's own folder, under its stable name.
    let folder = tree.path("imports/sync/sources/inbox");
    assert!(folder.join(".seen.inbox.csv").is_file());
    // The user's files are left as they were.
    assert!(tree.path("inbox/august-a.csv").is_file());

    // Nothing new: nothing imported, and auto sync doesn't even run it.
    assert_eq!(tree.run("inbox").await["lastResult"]["imported"], 0);
    let before = tree.source("inbox").await["lastRun"].clone();
    tree.state.run_sync_once(NOW + 86_400 * 400).await;
    assert_eq!(tree.source("inbox").await["lastRun"], before);
}

/// Without `dedup uid`, hledger's date-based `.latest` still spans files.
#[tokio::test]
async fn overlapping_csvs_import_their_overlap_once_by_date() {
    require_hledger!();
    let tree = Tree::new();
    tree.write("imports/dates.csv.rules", DATE_RULES);
    tree.write(
        "inbox/one.csv",
        "date,id,amount,description\n2026-08-01,a,-10,Dated row one\n\
         2026-08-02,b,-20,Dated row two\n",
    );
    tree.add(json!({
        "kind": "csv", "label": "Dated", "watch": "inbox",
        "rules": "imports/dates.csv.rules", "target": "sample.journal"
    }))
    .await;
    assert_eq!(tree.run("dated").await["lastResult"]["imported"], 2);
    tree.write(
        "inbox/two.csv",
        "date,id,amount,description\n2026-08-02,b,-20,Dated row two\n\
         2026-08-03,c,-30,Dated row three\n",
    );
    let second = tree.run("dated").await;
    assert_eq!(second["lastResult"]["imported"], 1, "{second}");
    let journal = tree.read("sample.journal");
    assert_eq!(count(&journal, "Dated row two"), 1);
    assert_eq!(count(&journal, "Dated row three"), 1);
    assert!(
        tree.path("imports/sync/sources/dated/.latest.dated.csv")
            .is_file()
    );
}

/// A rules file made for `source | ledgeline-fetcher …` pairs with its
/// recipe here: Ledgeline names the CSV, so hledger never runs the command.
#[tokio::test]
async fn a_rules_files_source_command_is_never_run() {
    require_hledger!();
    let tree = Tree::new();
    let marker = tree.path("the-command-ran");
    tree.write(
        "imports/cmd.rules",
        &format!("source | touch {}\n{DATE_RULES}", marker.display()),
    );
    tree.write(
        "inbox/one.csv",
        "date,id,amount,description\n2026-08-05,a,-10,Commanded row\n",
    );
    tree.add(json!({
        "kind": "csv", "label": "Cmd", "watch": "inbox/one.csv",
        "rules": "imports/cmd.rules", "target": "sample.journal"
    }))
    .await;
    let ran = tree.run("cmd").await;
    assert_eq!(ran["lastResult"]["imported"], 1, "{ran}");
    assert!(
        !marker.exists(),
        "hledger ran the rules file's source command"
    );
}

/// Saved receipt emails become one CSV through the bundled rules; saving more
/// later imports only the new ones.
#[tokio::test]
async fn apple_receipt_emails_import_through_the_bundled_rules() {
    require_hledger!();
    let tree = Tree::new();
    let fixtures =
        common::fixtures_dir().join("../crates/ledgeline-apple-email-import/tests/fixtures/good");
    let copy = |name: &str| {
        std::fs::create_dir_all(tree.path("mail")).expect("mkdir");
        std::fs::copy(fixtures.join(name), tree.path(&format!("mail/{name}"))).expect("copy");
    };
    copy("renewal-single-iap.eml");
    let (status, body) = tree
        .call(
            "POST",
            "/api/sync/sources/apple-rules",
            Some(json!({"path": "apple-receipts.csv.rules"})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    tree.add(json!({
        "kind": "apple-email", "label": "Apple", "watch": "mail",
        "rules": "apple-receipts.csv.rules", "target": "sample.journal"
    }))
    .await;
    let first = tree.run("apple").await;
    assert_eq!(first["lastResult"]["imported"], 1, "{first}");
    assert!(first.get("problem").is_none(), "{first}");
    assert_eq!(count(&tree.read("sample.journal"), "order:MZZ0000017"), 1);
    // Unchanged: nothing new.
    assert_eq!(tree.run("apple").await["lastResult"]["imported"], 0);
    // An email that isn't a receipt is read and skipped quietly.
    tree.write(
        "mail/hello.eml",
        "From: a@example.com\nSubject: hi\n\nhello\n",
    );
    let again = tree.run("apple").await;
    assert_eq!(again["lastResult"]["imported"], 0, "{again}");
    assert_eq!(again["lastResult"]["files"], 2, "{again}");
}

// ---------------------------------------------------------------------------
// A fetcher against a local API
// ---------------------------------------------------------------------------

/// What the fake API answers: 200 with rows, or 401.
static API_STATUS: AtomicU16 = AtomicU16::new(200);

async fn serve_api() -> String {
    use axum::routing::get;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr").to_string();
    let app = axum::Router::new().route(
        "/list",
        get(|| async {
            match API_STATUS.load(Ordering::SeqCst) {
                200 => (
                    StatusCode::OK,
                    json!({"items": [
                        {"id": "f1", "date": "2026-08-10", "amount": "-12.50", "description": "Fetched row one"},
                        {"id": "f2", "date": "2026-08-11", "amount": "-7.25", "description": "Fetched row two"}
                    ]})
                    .to_string(),
                ),
                code => (
                    StatusCode::from_u16(code).unwrap_or(StatusCode::UNAUTHORIZED),
                    "{\"error\":\"bad token\"}".to_string(),
                ),
            }
        }),
    );
    tokio::spawn(async move { axum::serve(listener, app).await.expect("serve") });
    addr
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_fetcher_imports_once_and_a_refused_login_needs_login() {
    require_hledger!();
    let tree = Tree::new();
    let addr = serve_api().await;
    tree.add_login("fake", &addr).await;
    tree.write("imports/fake.rules", UID_RULES);
    tree.write(
        "fetch/fake.largs",
        &format!(
            "--url=http://{addr}/list\n--auth=fake\n--records=items\n--date=date\n\
             --since=all\n--columns=date,id,amount,description\n"
        ),
    );
    tree.add(json!({
        "kind": "fetcher", "label": "Fake", "recipe": "fetch/fake.largs",
        "rules": "imports/fake.rules", "target": "sample.journal"
    }))
    .await;
    assert!(tree.source("fake").await.get("problem").is_none());

    API_STATUS.store(200, Ordering::SeqCst);
    let first = tree.run("fake").await;
    assert_eq!(first["lastResult"]["imported"], 2, "{first}");
    let again = tree.run("fake").await;
    assert_eq!(again["lastResult"]["imported"], 0, "{again}");
    assert_eq!(count(&tree.read("sample.journal"), "Fetched row one"), 1);

    API_STATUS.store(401, Ordering::SeqCst);
    let refused = tree.run("fake").await;
    assert_eq!(refused["problem"]["code"], "needsLogin", "{refused}");
    API_STATUS.store(200, Ordering::SeqCst);
}
