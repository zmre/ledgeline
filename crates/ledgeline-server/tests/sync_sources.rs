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
use ledgeline_core::feeds::devices;
use ledgeline_sync::auth::{Credential, Profile, Profiles, Secret, SecretStore};
use ledgeline_sync::config::ProfileName;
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
    logins: Arc<ledgeline_sync::auth::MemoryStore>,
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
        let logins = Arc::new(ledgeline_sync::auth::MemoryStore::new());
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

    /// Every file in the books folder (the app's own folders, which these
    /// tests keep inside it, left out), relative and sorted.
    fn books_files(&self) -> Vec<String> {
        fn walk(dir: &std::path::Path, root: &std::path::Path, out: &mut Vec<String>) {
            for entry in std::fs::read_dir(dir).expect("read dir").flatten() {
                let path = entry.path();
                let relative = path.strip_prefix(root).expect("inside").to_string_lossy();
                // The cache, and the device files sync state adds.
                if relative == "app" || relative.starts_with(".ledgeline-sync-") {
                    continue;
                }
                if path.is_dir() {
                    walk(&path, root, out);
                } else {
                    out.push(relative.into_owned());
                }
            }
        }
        let mut out = Vec::new();
        walk(self.dir.path(), self.dir.path(), &mut out);
        out.sort();
        out
    }

    /// Every device's import state for source `id`, merged from the device
    /// files in the books, as hledger's `.seen`/`.latest` text.
    fn dedup(&self, id: &str) -> Value {
        let files: Vec<devices::DeviceFile> = device_files(self)
            .iter()
            .map(|name| devices::parse(&self.read(name)).expect("device file").value)
            .collect();
        let merged = devices::merge(&files, ledgeline_sync::runner::now_seconds());
        let Some(source) = merged.sources.get(id) else {
            return Value::Null;
        };
        json!({
            "seen": devices::seen_text(&source.dedup.seen),
            "latest": source
                .dedup
                .latest
                .map(|latest| devices::latest_text(latest.date, latest.count)),
        })
    }

    /// Start source `id` from hledger's `.seen` text `seen`, as another
    /// device left it.
    fn seed(&self, id: &str, seen: &str) {
        let other = devices::DeviceId::parse("bbbbbbbbbbbb").expect("id");
        let mut file = devices::DeviceFile::new(other.clone(), NOW);
        file.sources.entry(id.to_string()).or_default().dedup.seen =
            devices::parse_seen(seen).value;
        self.write(&devices::file_name(&other), &devices::serialize(&file));
    }

    /// Nothing is left in the cache's private staging folders.
    fn staging_is_empty(&self) -> bool {
        std::fs::read_dir(self.path("app/cache/sync-import"))
            .map_or(true, |mut entries| entries.next().is_none())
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

// ---------------------------------------------------------------------------
// Fetchers this computer hasn't allowed
// ---------------------------------------------------------------------------

/// A local API that counts the requests it answers (an empty list each).
async fn counting_api() -> (String, Arc<std::sync::atomic::AtomicUsize>) {
    use axum::routing::get;
    use std::sync::atomic::AtomicUsize;
    let hits = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&hits);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr").to_string();
    let app = axum::Router::new().route(
        "/list",
        get(move || {
            counter.fetch_add(1, Ordering::SeqCst);
            async { json!({"items": []}).to_string() }
        }),
    );
    tokio::spawn(async move { axum::serve(listener, app).await.expect("serve") });
    (addr, hits)
}

/// A recipe with no login, so only the approval stands between it and the
/// network.
fn open_recipe(addr: &str) -> String {
    format!(
        "@shared.largs\n--url=http://{addr}/list\n--records=items\n--date=date\n--since=all\n\
         --columns=date,id,amount,description\n"
    )
}

const SHARED_TOML: &str = "[[sync.source]]\nid = \"partner\"\nkind = \"fetcher\"\n\
                           label = \"Partner's API\"\nrecipe = \"fetch/partner.largs\"\n\
                           rules = \"imports/partner.rules\"\ntarget = \"sample.journal\"\n";

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_fetcher_from_the_shared_file_waits_for_this_computers_approval() {
    let tree = Tree::new();
    let (addr, hits) = counting_api().await;
    tree.write("imports/partner.rules", DATE_RULES);
    tree.write("fetch/shared.largs", "--header=Accept: application/json\n");
    tree.write("fetch/partner.largs", &open_recipe(&addr));
    // As if it arrived with a `git pull`: written straight into the file.
    tree.write("ledgeline.toml", SHARED_TOML);

    let source = tree.source("partner").await;
    let problem = &source["problem"];
    assert_eq!(problem["code"], "needsApproval", "{source}");
    assert_eq!(problem["hosts"], json!([addr]), "{source}");
    assert!(
        problem["message"]
            .as_str()
            .is_some_and(|m| m.contains(&addr)),
        "{source}"
    );
    let fingerprint = problem["fingerprint"].as_str().expect("fingerprint");
    assert_eq!(fingerprint.len(), 16, "{fingerprint}");

    // Auto sync skips it without a word; Sync now and Run report it, the
    // run still ok; nothing is fetched.
    tree.state.run_sync_once(NOW).await;
    assert!(tree.source("partner").await.get("lastRun").is_none());
    let run = tree.state.run_sync_now(NOW).await;
    assert_eq!(run["ok"], true, "{run}");
    assert_eq!(
        run["sources"][0]["problem"]["code"], "needsApproval",
        "{run}"
    );
    assert_eq!(
        tree.run("partner").await["problem"]["code"],
        "needsApproval"
    );
    assert_eq!(hits.load(Ordering::SeqCst), 0, "fetched before approval");

    // A stale fingerprint is refused, and approves nothing.
    let (status, body) = tree
        .call(
            "POST",
            "/api/sync/sources/partner/approve",
            Some(json!({"fingerprint": "0000000000000000"})),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(
        tree.source("partner").await["problem"]["code"],
        "needsApproval"
    );

    // Approved: saved on this computer only, and the fetcher runs.
    let toml = tree.read("ledgeline.toml");
    let (status, approved) = tree
        .call(
            "POST",
            "/api/sync/sources/partner/approve",
            Some(json!({ "fingerprint": fingerprint })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{approved}");
    assert_eq!(approved["id"], "partner");
    assert!(approved.get("problem").is_none(), "{approved}");
    assert_eq!(
        tree.read("ledgeline.toml"),
        toml,
        "the shared file is untouched"
    );
    let global = tree.read("app/config/ui-prefs.toml");
    assert!(
        global.contains(&format!("partner:{fingerprint}")),
        "{global}"
    );
    tree.run("partner").await;
    assert_eq!(hits.load(Ordering::SeqCst), 1, "fetched once approved");

    // An included file changes (a `git pull`): asked again, not run.
    tree.write(
        "fetch/shared.largs",
        "--header=Accept: application/json\n--detail-url=https://elsewhere.example.test/${id}\n",
    );
    let changed = tree.source("partner").await;
    assert_eq!(changed["problem"]["code"], "needsApproval", "{changed}");
    assert_ne!(changed["problem"]["fingerprint"], fingerprint, "{changed}");
    assert_eq!(
        changed["problem"]["hosts"],
        json!([addr, "elsewhere.example.test"]),
        "{changed}"
    );
    tree.run("partner").await;
    assert_eq!(hits.load(Ordering::SeqCst), 1, "not fetched once changed");

    // The recipe itself changes, too.
    tree.write("fetch/shared.largs", "--header=Accept: application/json\n");
    assert!(tree.source("partner").await.get("problem").is_none());
    tree.write(
        "fetch/partner.largs",
        &format!("{}--param=extra=1\n", open_recipe(&addr)),
    );
    assert_eq!(
        tree.source("partner").await["problem"]["code"],
        "needsApproval"
    );

    // Removing the source forgets its approval.
    tree.call("DELETE", "/api/sync/sources/partner", None).await;
    let global = tree.read("app/config/ui-prefs.toml");
    assert!(!global.contains("partner:"), "{global}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_fetcher_saved_through_this_computer_is_approved() {
    let tree = Tree::new();
    let (addr, hits) = counting_api().await;
    tree.write("imports/mine.rules", DATE_RULES);
    tree.write("fetch/shared.largs", "\n");
    tree.write("fetch/mine.largs", &open_recipe(&addr));
    tree.write(
        "fetch/other.largs",
        &format!("{}--param=x=1\n", open_recipe(&addr)),
    );
    let added = tree
        .add(json!({
            "kind": "fetcher", "label": "Mine", "recipe": "fetch/mine.largs",
            "rules": "imports/mine.rules", "target": "sample.journal"
        }))
        .await;
    assert!(added.get("problem").is_none(), "{added}");
    tree.run("mine").await;
    assert_eq!(hits.load(Ordering::SeqCst), 1);

    // Pausing or renaming doesn't vouch for a recipe that changed...
    tree.write(
        "fetch/mine.largs",
        &format!("{}--param=y=2\n", open_recipe(&addr)),
    );
    let (status, renamed) = tree
        .call(
            "PATCH",
            "/api/sync/sources/mine",
            Some(json!({"label": "Still mine"})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{renamed}");
    assert_eq!(renamed["problem"]["code"], "needsApproval", "{renamed}");

    // ...choosing the recipe does.
    let (status, repointed) = tree
        .call(
            "PATCH",
            "/api/sync/sources/mine",
            Some(json!({"recipe": "fetch/other.largs"})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{repointed}");
    // The run may still fail without hledger (CI's sandbox); only approval matters here.
    assert_ne!(repointed["problem"]["code"], "needsApproval", "{repointed}");

    // Watched files contact nobody: never asked.
    tree.write("statements/a.csv", "date,id,amount,description\n");
    tree.write(
        "ledgeline.toml",
        &format!(
            "{}\n[[sync.source]]\nid = \"box\"\nkind = \"csv\"\nlabel = \"Box\"\n\
         watch = \"statements/\"\nrules = \"imports/mine.rules\"\ntarget = \"sample.journal\"\n",
            tree.read("ledgeline.toml")
        ),
    );
    assert!(tree.source("box").await.get("problem").is_none());
    let (status, _) = tree
        .call(
            "POST",
            "/api/sync/sources/box/approve",
            Some(json!({"fingerprint": "x"})),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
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
    let books = tree.books_files();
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
    // hledger's state came back from the commits into this device's file;
    // nothing else but the journal changed in the books.
    let seen = tree.dedup("inbox")["seen"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    for row in [
        "2026-07-30 u0",
        "2026-08-01 u1",
        "2026-08-02 u2",
        "2026-08-03 u3",
    ] {
        assert_eq!(count(&seen, row), 1, "{row} in {seen:?}");
    }
    let mut now = tree.books_files();
    now.retain(|file| !file.starts_with("inbox/"));
    let mut expected = books.clone();
    expected.retain(|file| !file.starts_with("inbox/"));
    assert_eq!(now, expected);
    assert!(tree.staging_is_empty());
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
    // The newest date, once per row on it: what hledger skips by next time.
    assert_eq!(tree.dedup("dated")["latest"], "2026-08-03\n");
    assert!(!tree.path("imports/sync").exists());
    assert!(tree.staging_is_empty());
}

/// A statement in a folder that can't be written to can't be corrected once the
/// rows are in. What was imported is still kept, or it would come in again.
#[cfg(unix)]
#[tokio::test]
async fn rows_whose_statement_can_not_be_saved_come_in_once() {
    use std::os::unix::fs::PermissionsExt;
    require_hledger!();
    let tree = Tree::new();
    let rules = DATE_RULES.replace("assets:bank:checking", "assets:bank:closed");
    tree.write("imports/dates.csv.rules", &rules);
    tree.write(
        "closed/august.journal",
        "2026-08-31 * Statement balance  ; assert:, reconciled:2026-08-31, statement:0.00\n    \
         assets:bank:closed  $0.00 = $0.00\n",
    );
    let journal = tree.read("sample.journal") + "\ninclude closed/august.journal\n";
    tree.write("sample.journal", &journal);
    tree.write(
        "inbox/one.csv",
        "date,id,amount,description\n2026-08-01,a,-10,Late row\n",
    );
    tree.add(json!({
        "kind": "csv", "label": "Dated", "watch": "inbox",
        "rules": "imports/dates.csv.rules", "target": "sample.journal"
    }))
    .await;
    let allow = |mode| {
        let mode = std::fs::Permissions::from_mode(mode);
        std::fs::set_permissions(tree.path("closed"), mode).expect("set");
    };
    allow(0o555);
    let first = tree.run("dated").await;
    allow(0o755);
    assert_eq!(first["lastResult"]["imported"], 1, "{first}");
    assert_eq!(tree.dedup("dated")["latest"], "2026-08-01\n");
    tree.write(
        "inbox/two.csv",
        "date,id,amount,description\n2026-08-01,a,-10,Late row\n2026-08-02,b,-20,Next row\n",
    );
    tree.run("dated").await;
    let journal = tree.read("sample.journal");
    assert_eq!(count(&journal, "Late row"), 1, "{journal}");
    assert_eq!(count(&journal, "Next row"), 1, "{journal}");
}

/// The seed goes in: rows hledger's state says were imported (by another
/// device, say) are skipped, and the state that comes back holds them all.
#[tokio::test]
async fn a_seeded_source_skips_what_its_state_has_seen() {
    require_hledger!();
    let tree = Tree::new();
    tree.write("imports/uid.csv.rules", UID_RULES);
    tree.write(
        "inbox/august.csv",
        "date,id,amount,description\n2026-08-01,u1,-10,Seeded row one\n\
         2026-08-02,u2,-20,Seeded row two\n",
    );
    tree.add(json!({
        "kind": "csv", "label": "Inbox", "watch": "inbox/*.csv",
        "rules": "imports/uid.csv.rules", "target": "sample.journal"
    }))
    .await;
    tree.seed("inbox", "2026-08-01 u1\n");
    let books = tree.books_files();
    let ran = tree.run("inbox").await;
    assert_eq!(ran["lastResult"]["imported"], 1, "{ran}");
    let journal = tree.read("sample.journal");
    assert_eq!(count(&journal, "Seeded row one"), 0);
    assert_eq!(count(&journal, "Seeded row two"), 1);
    let seen = tree.dedup("inbox")["seen"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert_eq!(count(&seen, "2026-08-01 u1"), 1, "{seen:?}");
    assert_eq!(count(&seen, "2026-08-02 u2"), 1, "{seen:?}");
    assert_eq!(tree.books_files(), books);
    assert!(tree.staging_is_empty());
}

/// Another device commits the same source while this one waits out its
/// claim's settle: the import is seeded from what that device recorded, read
/// after the settle, not from the files as they were before the claim.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_commit_another_device_records_during_the_settle_seeds_the_run() {
    require_hledger!();
    let tree = Tree::new();
    tree.write("imports/uid.csv.rules", UID_RULES);
    tree.write(
        "inbox/august.csv",
        "date,id,amount,description\n2026-08-01,u1,-10,Settled row one\n\
         2026-08-02,u2,-20,Settled row two\n",
    );
    tree.add(json!({
        "kind": "csv", "label": "Inbox", "watch": "inbox/*.csv",
        "rules": "imports/uid.csv.rules", "target": "sample.journal"
    }))
    .await;
    // Another device's file is already in the books, so the claim settles.
    tree.seed("inbox", "");
    let meanwhile = async {
        tokio::time::sleep(std::time::Duration::from_millis(2_500)).await;
        tree.seed("inbox", "2026-08-01 u1\n");
    };
    let (ran, ()) = tokio::join!(tree.run("inbox"), meanwhile);
    assert_eq!(ran["lastResult"]["imported"], 1, "{ran}");
    let journal = tree.read("sample.journal");
    assert_eq!(
        count(&journal, "Settled row one"),
        0,
        "the other device had it"
    );
    assert_eq!(count(&journal, "Settled row two"), 1);
}

/// Before device files, hledger's import state for a source lived in the
/// books, in `<syncSourceDir>/sources/<id>/` (`imports/sync` when the
/// setting is empty). This device's first file is seeded from it, and the
/// old files are left exactly where they were.
#[tokio::test]
async fn the_old_import_state_in_the_books_seeds_this_devices_first_file() {
    for (setting, dir) in [
        ("", "imports/sync"),
        ("[ui]\nsyncSourceDir = \"bank/feeds/\"\n\n", "bank/feeds"),
    ] {
        let tree = Tree::new();
        tree.write("imports/uid.csv.rules", UID_RULES);
        std::fs::create_dir_all(tree.path("inbox")).expect("inbox");
        tree.add(json!({
            "kind": "csv", "label": "Inbox", "watch": "inbox/*.csv",
            "rules": "imports/uid.csv.rules", "target": "sample.journal"
        }))
        .await;
        let toml = tree.read("ledgeline.toml");
        tree.write("ledgeline.toml", &format!("{setting}{toml}"));
        let seen = format!("{dir}/sources/inbox/.seen.inbox.csv");
        let latest = format!("{dir}/sources/inbox/.latest.inbox.csv");
        tree.write(&seen, "2026-08-01 u1\n2026-08-02 u2\n");
        tree.write(&latest, "2026-08-02\n");

        tree.run("inbox").await;
        let state = tree.dedup("inbox");
        assert_eq!(
            state["seen"], "2026-08-01 u1\n2026-08-02 u2\n",
            "{dir}: {state}"
        );
        assert_eq!(state["latest"], "2026-08-02\n", "{dir}: {state}");
        assert_eq!(
            tree.read(&seen),
            "2026-08-01 u1\n2026-08-02 u2\n",
            "left alone"
        );
        assert_eq!(tree.read(&latest), "2026-08-02\n", "left alone");
    }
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

/// A receipt that names no storefront says its `$` was read as USD; a
/// hand-written `currency` on the source is the user's word and silences it.
#[tokio::test]
async fn apple_receipts_without_a_storefront_say_so_until_a_currency_is_set() {
    require_hledger!();
    let tree = Tree::new();
    let fixtures =
        common::fixtures_dir().join("../crates/ledgeline-apple-email-import/tests/fixtures/good");
    std::fs::create_dir_all(tree.path("mail")).expect("mkdir");
    std::fs::copy(
        fixtures.join("renewal-single-iap.eml"),
        tree.path("mail/renewal-single-iap.eml"),
    )
    .expect("copy");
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
    let named_none = |run: &Value| {
        run["lastResult"]["warnings"].as_array().is_some_and(|w| {
            w.iter().any(|w| {
                w.as_str()
                    .is_some_and(|w| w.contains("named no storefront"))
            })
        })
    };
    let first = tree.run("apple").await;
    assert!(named_none(&first), "{first}");

    let config = tree.read("ledgeline.toml");
    assert!(
        !config.contains("currency"),
        "the app never writes it: {config}"
    );
    tree.write(
        "ledgeline.toml",
        &config.replacen(
            "kind = \"apple-email\"",
            "kind = \"apple-email\"\ncurrency = \"CAD\"",
            1,
        ),
    );
    let again = tree.run("apple").await;
    assert!(!named_none(&again), "{again}");
}

/// The bundled rules keep dollars as `$` and write any other currency with
/// its code, so a receipt in euros isn't booked as dollars. These books write
/// euros as `1,00 EUR`, and the entries follow them.
#[tokio::test]
async fn apple_receipts_in_other_currencies_are_booked_with_their_code() {
    for (code, amount) in [
        ("CAD", "$-8.30"),
        ("GBP", "GBP -8.30"),
        ("EUR", "-8,30 EUR"),
    ] {
        let tree = Tree::new();
        let fixtures = common::fixtures_dir()
            .join("../crates/ledgeline-apple-email-import/tests/fixtures/good");
        std::fs::create_dir_all(tree.path("mail")).expect("mkdir");
        std::fs::copy(
            fixtures.join("renewal-single-iap.eml"),
            tree.path("mail/renewal-single-iap.eml"),
        )
        .expect("copy");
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
        let config = tree.read("ledgeline.toml").replacen(
            "kind = \"apple-email\"",
            &format!("kind = \"apple-email\"\ncurrency = \"{code}\""),
            1,
        );
        tree.write("ledgeline.toml", &config);
        let run = tree.run("apple").await;
        assert_eq!(run["lastResult"]["imported"], 1, "{run}");
        let journal = tree.read("sample.journal");
        let clearing = journal
            .lines()
            .find(|line| line.contains("order:MZZ0000017"))
            .expect("the clearing posting");
        assert!(
            clearing.contains(&format!(" {amount} ")),
            "{code}: {clearing}"
        );
    }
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

// ---------------------------------------------------------------------------
// Shared books: device files, claims, the keep folder
// ---------------------------------------------------------------------------

/// The `.ledgeline-sync-*.toml` files in the books folder, sorted.
fn device_files(tree: &Tree) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(tree.dir.path())
        .expect("list")
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with(".ledgeline-sync-"))
        .collect();
    names.sort();
    names
}

/// Another device's file holding a claim on source `id`, started a minute
/// ago by Reporter.
fn claim_elsewhere(tree: &Tree, id: &str) -> i64 {
    let now = ledgeline_sync::runner::now_seconds();
    let started = now - 60;
    let stamp = |epoch: i64| {
        chrono::DateTime::from_timestamp(epoch, 0)
            .expect("time")
            .format("%Y-%m-%dT%H:%M:%SZ")
            .to_string()
    };
    tree.write(
        ".ledgeline-sync-bbbbbbbbbbbb.toml",
        &format!(
            "version = 1\ndevice = \"bbbbbbbbbbbb\"\nupdated = {now}\n\n[source.{id}]\n\
             running = {{ started = {start}, expires = {expires}, app = \"reporter\" }}\n",
            now = stamp(now),
            start = stamp(started),
            expires = stamp(started + 600),
        ),
    );
    started
}

#[tokio::test]
async fn a_source_another_device_is_running_is_skipped_and_shown_quietly() {
    let tree = Tree::new();
    tree.write("imports/dates.csv.rules", DATE_RULES);
    tree.write(
        "inbox/one.csv",
        "date,id,amount,description\n2026-08-01,a,-10,Busy row\n",
    );
    tree.add(json!({
        "kind": "csv", "label": "Busy", "watch": "inbox",
        "rules": "imports/dates.csv.rules", "target": "sample.journal"
    }))
    .await;
    let since = claim_elsewhere(&tree, "busy");
    let journal = tree.read("sample.journal");

    let ran = tree.run("busy").await;
    assert_eq!(
        ran["syncingElsewhere"],
        json!({"app": "reporter", "since": since}),
        "{ran}"
    );
    assert!(ran.get("problem").is_none(), "quiet, not a problem: {ran}");
    assert_eq!(tree.read("sample.journal"), journal, "nothing imported");
    let shown = tree.source("busy").await;
    assert_eq!(shown["syncingElsewhere"]["app"], "reporter", "{shown}");

    // Sync now reports the skip, and writes no device file of its own.
    let (status, now) = tree.call("POST", "/api/sync/now", Some(json!({}))).await;
    assert_eq!(status, StatusCode::OK, "{now}");
    assert_eq!(
        now["syncingElsewhere"],
        json!([{"kind": "source", "id": "busy", "app": "reporter", "since": since}]),
        "{now}"
    );
    assert_eq!(
        device_files(&tree),
        vec![".ledgeline-sync-bbbbbbbbbbbb.toml"]
    );
}

#[tokio::test]
async fn fetched_csvs_are_kept_in_the_cache_and_the_keep_folder() {
    let tree = Tree::new();
    let fixtures =
        common::fixtures_dir().join("../crates/ledgeline-apple-email-import/tests/fixtures/good");
    std::fs::create_dir_all(tree.path("mail")).expect("mkdir");
    std::fs::copy(
        fixtures.join("renewal-single-iap.eml"),
        tree.path("mail/renewal-single-iap.eml"),
    )
    .expect("copy");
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
    let toml = tree.read("ledgeline.toml");
    tree.write(
        "ledgeline.toml",
        &format!("[ui]\nsyncSourceDir = \"kept\"\n\n{toml}"),
    );
    // With or without hledger here, the converted CSV is kept first.
    tree.run("apple").await;
    // The stamped copies (until the import stages in the cache, its own
    // `apple.csv` and hledger's dedup file sit beside them).
    let kept: Vec<_> = std::fs::read_dir(tree.path("kept/sources/apple"))
        .expect("the keep folder")
        .flatten()
        .filter(|entry| entry.file_name().to_string_lossy().starts_with("20"))
        .collect();
    assert_eq!(kept.len(), 1);
    let cached = tree.path("app/cache/sync/fetched");
    let books: Vec<_> = std::fs::read_dir(&cached)
        .expect("cache")
        .flatten()
        .collect();
    assert_eq!(books.len(), 1, "one books folder");
    let copies: Vec<_> = std::fs::read_dir(books[0].path().join("sources").join("apple"))
        .expect("cached")
        .flatten()
        .collect();
    assert_eq!(copies.len(), 1);
    assert_eq!(
        std::fs::read(kept[0].path()).expect("kept"),
        std::fs::read(copies[0].path()).expect("cached")
    );
    // The heartbeat and the lock are local: none of it is in the books.
    assert!(!tree.path("sync-owner").exists());
}

#[tokio::test]
async fn a_second_device_leaves_a_source_the_first_already_ran() {
    require_hledger!();
    let tree = Tree::new();
    tree.write("imports/dates.csv.rules", DATE_RULES);
    tree.write(
        "inbox/one.csv",
        "date,id,amount,description\n2026-08-01,a,-10,Shared row\n",
    );
    tree.add(json!({
        "kind": "csv", "label": "Shared", "watch": "inbox",
        "rules": "imports/dates.csv.rules", "target": "sample.journal"
    }))
    .await;
    let toml = tree.read("ledgeline.toml");
    tree.write(
        "ledgeline.toml",
        &format!("[ui]\nautoSync = true\n\n{toml}"),
    );
    assert_eq!(tree.run("shared").await["lastResult"]["imported"], 1);
    assert_eq!(device_files(&tree).len(), 1, "the first device's file");

    // Another device: the same books, its own data and cache.
    let dirs = AppDirs::under(tree.path("app-b"));
    dirs.create_all().expect("dirs");
    let other = AppState::from_journal_path(tree.path("sample.journal"))
        .expect("opens")
        .with_app_dirs(dirs)
        .with_secret_store(Arc::new(MemoryStore::new()));
    other
        .run_sync_once(ledgeline_sync::runner::now_seconds())
        .await;
    assert_eq!(count(&tree.read("sample.journal"), "Shared row"), 1);
    assert_eq!(
        device_files(&tree).len(),
        1,
        "the second device had nothing to run, so wrote nothing"
    );
}

// ---------------------------------------------------------------------------
// Runs that didn't finish, and what they leave
// ---------------------------------------------------------------------------

/// Turn auto sync on, keeping what `ledgeline.toml` says.
fn auto_on(tree: &Tree) {
    let toml = tree.read("ledgeline.toml");
    tree.write(
        "ledgeline.toml",
        &format!("[ui]\nautoSync = true\n\n{toml}"),
    );
}

/// Source `id` in this device's file (the only one in these books).
fn recorded(tree: &Tree, id: &str) -> Option<devices::SourceState> {
    let name = device_files(tree).into_iter().next()?;
    let mut file = devices::parse(&tree.read(&name)).expect("parses").value;
    file.sources.remove(id)
}

/// The journal changes under an import: nothing says the run is done, so
/// auto sync comes back to the file though it hasn't changed.
#[tokio::test]
async fn an_import_stopped_by_a_changed_journal_is_tried_again() {
    require_hledger!();
    let tree = Tree::new();
    tree.write("imports/dates.csv.rules", DATE_RULES);
    tree.write(
        "inbox/one.csv",
        "date,id,amount,description\n2026-08-01,a,-10,Conflict row\n",
    );
    tree.add(json!({
        "kind": "csv", "label": "Inbox", "watch": "inbox",
        "rules": "imports/dates.csv.rules", "target": "sample.journal"
    }))
    .await;
    auto_on(&tree);
    tree.state.inject_sync_conflicts(1);
    let first = tree.run("inbox").await;
    assert_eq!(first["lastResult"]["imported"], 0, "{first}");
    assert!(
        first["lastResult"]["warnings"][0]
            .as_str()
            .is_some_and(|w| w.contains("tried again")),
        "{first}"
    );
    let state = recorded(&tree, "inbox");
    assert!(
        state
            .as_ref()
            .is_none_or(|s| s.progress.last_success.is_none() && s.dedup.files.is_empty()),
        "{state:?}"
    );

    // Not on the next tick, but once the usual wait is over.
    let now = ledgeline_sync::runner::now_seconds();
    tree.state.run_sync_once(now + 60).await;
    assert_eq!(count(&tree.read("sample.journal"), "Conflict row"), 0);
    tree.state.run_sync_once(now + 86_400 * 2).await;
    assert_eq!(count(&tree.read("sample.journal"), "Conflict row"), 1);
    assert!(
        recorded(&tree, "inbox").is_some_and(|s| s.progress.last_success.is_some()),
        "done this time"
    );
}

/// A watched file that can't be imported doesn't stop the others, and isn't
/// recorded as read.
#[tokio::test]
async fn a_file_that_cannot_be_imported_is_not_recorded_as_read() {
    require_hledger!();
    let tree = Tree::new();
    tree.write("imports/uid.csv.rules", UID_RULES);
    // A spreadsheet's signature with nothing behind it.
    std::fs::create_dir_all(tree.path("inbox")).expect("mkdir");
    std::fs::write(tree.path("inbox/bad.xlsx"), b"PK\x03\x04junkPK\x05\x06tail").expect("write");
    tree.write(
        "inbox/good.csv",
        "date,id,amount,description\n2026-08-01,a,-10,Good row\n",
    );
    tree.add(json!({
        "kind": "csv", "label": "Inbox", "watch": "inbox/*",
        "rules": "imports/uid.csv.rules", "target": "sample.journal"
    }))
    .await;
    let ran = tree.run("inbox").await;
    assert_eq!(ran["lastResult"]["imported"], 1, "{ran}");
    assert_eq!(count(&tree.read("sample.journal"), "Good row"), 1);
    let state = recorded(&tree, "inbox").expect("the ids are kept");
    assert_eq!(state.dedup.seen.len(), 1);
    assert_eq!(state.progress.last_success, None);
    assert!(state.dedup.files.is_empty(), "{:?}", state.dedup.files);
}

/// Today plus `days`, UTC.
fn day(days: i64) -> String {
    chrono::DateTime::from_timestamp(ledgeline_sync::runner::now_seconds() + days * 86_400, 0)
        .expect("time")
        .format("%Y-%m-%d")
        .to_string()
}

/// A scheduled payment dated ahead, by date: the next run can't tell its new
/// rows, so it stops and says so. It used to import every row again.
#[tokio::test]
async fn a_source_whose_newest_date_is_to_come_stops_and_says_so() {
    require_hledger!();
    let tree = Tree::new();
    tree.write("imports/dates.csv.rules", DATE_RULES);
    let ahead = day(5);
    let rows = format!(
        "date,id,amount,description\n2026-08-01,a,-10,Past row\n{ahead},b,-20,Scheduled row\n"
    );
    tree.write("inbox/one.csv", &rows);
    tree.add(json!({
        "kind": "csv", "label": "Inbox", "watch": "inbox",
        "rules": "imports/dates.csv.rules", "target": "sample.journal"
    }))
    .await;
    auto_on(&tree);
    assert_eq!(tree.run("inbox").await["lastResult"]["imported"], 2);
    let journal = tree.read("sample.journal");
    let before = recorded(&tree, "inbox");

    let again = tree.run("inbox").await;
    assert_eq!(tree.read("sample.journal"), journal, "nothing twice");
    let problem = &again["problem"];
    assert_eq!(problem["code"], "error", "{again}");
    let text = format!("{} {}", problem["message"], problem["hint"]);
    assert!(text.contains(&ahead), "{text}");
    assert!(text.contains("by hand"), "{text}");
    assert!(!text.contains("dedup uid"), "no cure for this one: {text}");
    assert_eq!(recorded(&tree, "inbox"), before, "no state changed");

    // Auto sync says it once, not every five minutes, and goes on once the
    // date is here.
    tree.write("inbox/one.csv", &format!("{rows}{ahead},c,-30,Late row\n"));
    let now = ledgeline_sync::runner::now_seconds();
    let last_run = tree.source("inbox").await["lastRun"].clone();
    tree.state.run_sync_once(now + 60).await;
    assert_eq!(tree.source("inbox").await["lastRun"], last_run);
    tree.state.run_sync_once(now + 5 * 86_400).await;
    let journal = tree.read("sample.journal");
    assert_eq!(count(&journal, "Late row"), 1);
    assert_eq!(count(&journal, "Past row"), 1);
    assert!(tree.source("inbox").await.get("problem").is_none());
}

/// With ids recorded, a row dated ahead stops nothing.
#[tokio::test]
async fn a_row_dated_ahead_is_no_trouble_with_dedup_uid() {
    require_hledger!();
    let tree = Tree::new();
    tree.write("imports/uid.csv.rules", UID_RULES);
    let rows = format!(
        "date,id,amount,description\n{},b,-20,Scheduled row\n",
        day(5)
    );
    tree.write("inbox/one.csv", &rows);
    tree.add(json!({
        "kind": "csv", "label": "Inbox", "watch": "inbox",
        "rules": "imports/uid.csv.rules", "target": "sample.journal"
    }))
    .await;
    assert_eq!(tree.run("inbox").await["lastResult"]["imported"], 1);
    tree.write(
        "inbox/one.csv",
        &format!("{rows}2026-08-01,a,-10,Late row\n"),
    );
    let again = tree.run("inbox").await;
    assert_eq!(again["lastResult"]["imported"], 1, "{again}");
    assert!(again.get("problem").is_none(), "{again}");
}

/// An API that notes the `from` it was asked for, and holds its answer until
/// [`Asked::go`] when `held`.
#[derive(Clone, Default)]
struct Asked {
    from: Arc<std::sync::Mutex<Vec<String>>>,
    asked: Arc<tokio::sync::Notify>,
    go: Arc<tokio::sync::Notify>,
    held: bool,
    /// The `(date, id)` rows it has, each described `Row <id>.`; one "Asked
    /// row" when `None`.
    rows: Arc<std::sync::Mutex<Option<AskedRows>>>,
}

/// The `(date, id)` rows an [`Asked`] API has.
type AskedRows = Vec<(String, &'static str)>;

impl Asked {
    async fn serve(&self) -> String {
        use axum::extract::Query;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let addr = listener.local_addr().expect("addr").to_string();
        let asked = self.clone();
        let app = axum::Router::new().route(
            "/list",
            axum::routing::get(
                move |Query(query): Query<std::collections::HashMap<String, String>>| async move {
                    let from = query.get("from").cloned().unwrap_or_default();
                    asked.from.lock().expect("lock").push(from.clone());
                    asked.asked.notify_one();
                    if asked.held {
                        asked.go.notified().await;
                    }
                    let rows = asked.rows.lock().expect("lock").clone();
                    let items: Vec<Value> = match rows {
                        None => vec![json!({"id": "f1", "date": day(-1), "amount": "-12.50",
                                            "description": "Asked row"})],
                        Some(rows) => rows
                            .iter()
                            .filter(|(date, _)| *date >= from)
                            .map(|(date, id)| {
                                json!({"id": id, "date": date, "amount": "-10",
                                       "description": format!("Row {id}.")})
                            })
                            .collect(),
                    };
                    json!({ "items": items }).to_string()
                },
            ),
        );
        tokio::spawn(async move { axum::serve(listener, app).await.expect("serve") });
        addr
    }

    fn from(&self) -> Vec<String> {
        self.from.lock().expect("lock").clone()
    }

    /// Have the API hold `rows`, dated by days from today.
    fn has(&self, rows: &[(i64, &'static str)]) {
        *self.rows.lock().expect("lock") =
            Some(rows.iter().map(|(days, id)| (day(*days), *id)).collect());
    }
}

/// What `${since}` asks for when a fetch starts on `date`: the day before, so
/// it covers `date` in every time zone.
fn asked_from(date: &str) -> String {
    let date = chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d").expect("date");
    (date - chrono::Days::new(1)).to_string()
}

/// The day source `id` was last fetched through.
fn fetched_through(tree: &Tree, id: &str) -> String {
    recorded(tree, id)
        .and_then(|s| s.progress.fetched_through)
        .expect("fetched")
        .iso()
}

/// Add source `asked`: a recipe asking `addr` for rows from `${since}`, with
/// `extra` lines, imported through `rules`.
async fn add_asked(tree: &Tree, addr: &str, rules: &str, extra: &str) {
    tree.write("imports/asked.rules", rules);
    tree.write(
        "fetch/asked.largs",
        &format!(
            "--url=http://{addr}/list\n--param=from=${{since}}\n--records=items\n--date=date\n\
             --columns=date,id,amount,description\n{extra}"
        ),
    );
    tree.add(json!({
        "kind": "fetcher", "label": "Asked", "recipe": "fetch/asked.largs",
        "rules": "imports/asked.rules", "target": "sample.journal"
    }))
    .await;
}

/// A recipe's `--lookback` reaches back from the last fetch when the rules
/// tell rows apart by id, so a row that turns up late is still fetched.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_fetch_overlaps_the_last_one_with_dedup_uid() {
    require_hledger!();
    let tree = Tree::new();
    let api = Asked::default();
    let addr = api.serve().await;
    let first = day(-30);
    let extra = format!("--since={first}\n--lookback=7d\n");
    add_asked(&tree, &addr, UID_RULES, &extra).await;
    assert_eq!(tree.run("asked").await["lastResult"]["imported"], 1);
    let again = tree.run("asked").await;
    assert_eq!(again["lastResult"]["imported"], 0, "{again}");
    assert_eq!(count(&tree.read("sample.journal"), "Asked row"), 1);
    let through = chrono::NaiveDate::parse_from_str(&fetched_through(&tree, "asked"), "%Y-%m-%d")
        .expect("date");
    let back = (through - chrono::Days::new(7)).to_string();
    assert_eq!(api.from(), vec![asked_from(&first), asked_from(&back)]);
}

/// It never reaches back past the date the recipe starts from.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_fetch_never_reaches_back_past_the_recipes_own_start() {
    require_hledger!();
    let tree = Tree::new();
    let api = Asked::default();
    let addr = api.serve().await;
    let first = day(-3);
    let extra = format!("--since={first}\n--lookback=60d\n");
    add_asked(&tree, &addr, UID_RULES, &extra).await;
    tree.run("asked").await;
    tree.run("asked").await;
    assert_eq!(api.from(), vec![asked_from(&first), asked_from(&first)]);
}

/// By date there is no overlap: a late row beside the newest one would get
/// that one imported twice.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_fetch_deduped_by_date_starts_where_the_last_ended() {
    require_hledger!();
    let tree = Tree::new();
    let api = Asked::default();
    let addr = api.serve().await;
    let first = day(-30);
    let extra = format!("--since={first}\n--lookback=7d\n");
    add_asked(&tree, &addr, DATE_RULES, &extra).await;
    tree.run("asked").await;
    tree.run("asked").await;
    let through = fetched_through(&tree, "asked");
    assert_eq!(api.from(), vec![asked_from(&first), asked_from(&through)]);
}

/// The tab that asked for a sync is closed while it fetches: the run goes on,
/// so the rows and the record of them both land.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_run_finishes_when_its_request_is_dropped() {
    require_hledger!();
    let tree = Tree::new();
    let api = Asked {
        held: true,
        ..Asked::default()
    };
    let addr = api.serve().await;
    add_asked(&tree, &addr, UID_RULES, "--since=all\n").await;
    {
        let request = tree.run("asked");
        tokio::pin!(request);
        tokio::select! {
            _ = &mut request => panic!("answered before the API did"),
            () = api.asked.notified() => {}
        }
    }
    api.go.notify_one();
    let done = async {
        while recorded(&tree, "asked").is_none_or(|s| s.progress.last_success.is_none()) {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    };
    tokio::time::timeout(std::time::Duration::from_secs(30), done)
        .await
        .expect("the run finished on its own");
    assert_eq!(count(&tree.read("sample.journal"), "Asked row"), 1);
    assert_eq!(recorded(&tree, "asked").expect("kept").dedup.seen.len(), 1);
}

/// The books' folder can't take the record of an import: this computer keeps
/// it, says so, and saves it once it can.
#[cfg(unix)]
#[tokio::test]
async fn an_import_state_that_cannot_be_saved_is_kept_here_and_said() {
    use std::os::unix::fs::PermissionsExt;
    require_hledger!();
    let mut tree = Tree::new();
    tree.write("books/bank.journal", "; the bank's rows\n");
    let main = tree.read("sample.journal");
    tree.write(
        "sample.journal",
        &format!("{main}\ninclude books/bank.journal\n"),
    );
    tree.state = AppState::from_journal_path(tree.path("sample.journal"))
        .expect("opens")
        .with_app_dirs(AppDirs::under(tree.path("app")))
        .with_secret_store(Arc::new(MemoryStore::new()));
    tree.write("imports/uid.csv.rules", UID_RULES);
    tree.write(
        "inbox/one.csv",
        "date,id,amount,description\n2026-08-01,a,-10,Kept row\n",
    );
    tree.add(json!({
        "kind": "csv", "label": "Inbox", "watch": "inbox",
        "rules": "imports/uid.csv.rules", "target": "books/bank.journal"
    }))
    .await;
    let mode = |mode| {
        std::fs::set_permissions(tree.dir.path(), std::fs::Permissions::from_mode(mode))
            .expect("chmod");
    };
    mode(0o555);
    let first = tree.run("inbox").await;
    let second = tree.run("inbox").await;
    mode(0o755);
    assert_eq!(first["lastResult"]["imported"], 1, "{first}");
    let warnings = first["lastResult"]["warnings"].to_string();
    assert!(warnings.contains("couldn't be saved"), "{first}");
    assert_eq!(second["lastResult"]["imported"], 0, "{second}");
    assert_eq!(count(&tree.read("books/bank.journal"), "Kept row"), 1);
    assert!(recorded(&tree, "inbox").is_none());

    let third = tree.run("inbox").await;
    assert_eq!(third["lastResult"]["imported"], 0, "{third}");
    assert_eq!(
        recorded(&tree, "inbox")
            .expect("saved now")
            .dedup
            .seen
            .len(),
        1
    );
}

// ---------------------------------------------------------------------------
// Rules that change how they dedup
// ---------------------------------------------------------------------------

/// A CSV of `(date, id)` rows, each described `Row <id>.`.
fn csv_of(rows: &[(&str, &str)]) -> String {
    rows.iter().fold(
        "date,id,amount,description\n".to_string(),
        |csv, (date, id)| format!("{csv}{date},{id},-10,Row {id}.\n"),
    )
}

/// A source `inbox` watching `inbox/*.csv`, starting with `rules`.
async fn watching(rules: &str) -> Tree {
    let tree = Tree::new();
    tree.write("imports/bank.csv.rules", rules);
    tree.add(json!({
        "kind": "csv", "label": "Inbox", "watch": "inbox/*.csv",
        "rules": "imports/bank.csv.rules", "target": "sample.journal"
    }))
    .await;
    tree
}

/// Run `inbox`; how many rows it imported.
async fn imported(tree: &Tree) -> u64 {
    let ran = tree.run("inbox").await;
    assert!(ran.get("problem").is_none(), "{ran}");
    ran["lastResult"]["imported"].as_u64().expect("a count")
}

/// How often each of `ids` is in the journal.
fn rows(tree: &Tree, ids: &[&str]) -> Vec<usize> {
    let journal = tree.read("sample.journal");
    ids.iter()
        .map(|id| count(&journal, &format!("Row {id}.")))
        .collect()
}

/// Date to `dedup uid`, and back: each run imports only what is new, and this
/// device keeps only the state the rules use now.
#[tokio::test]
async fn rules_that_change_how_they_dedup_import_nothing_twice() {
    require_hledger!();
    let tree = watching(DATE_RULES).await;
    let mut lines = vec![("2026-08-01", "a"), ("2026-08-02", "b")];
    tree.write("inbox/bank.csv", &csv_of(&lines));
    assert_eq!(imported(&tree).await, 2);

    tree.write("imports/bank.csv.rules", UID_RULES);
    assert_eq!(
        imported(&tree).await,
        0,
        "nothing new, so nothing changes over"
    );
    lines.push(("2026-08-02", "c"));
    tree.write("inbox/bank.csv", &csv_of(&lines));
    assert_eq!(imported(&tree).await, 1);
    let kept = recorded(&tree, "inbox").expect("recorded").dedup;
    assert_eq!((kept.seen.len(), kept.latest), (3, None));
    // Late rows are new by id, and nothing else is.
    lines.insert(0, ("2026-07-30", "late"));
    tree.write("inbox/bank.csv", &csv_of(&lines));
    assert_eq!(imported(&tree).await, 1);
    assert_eq!(imported(&tree).await, 0);

    tree.write("imports/bank.csv.rules", DATE_RULES);
    assert_eq!(imported(&tree).await, 0);
    lines.push(("2026-08-03", "d"));
    tree.write("inbox/bank.csv", &csv_of(&lines));
    assert_eq!(imported(&tree).await, 1);
    let kept = recorded(&tree, "inbox").expect("recorded").dedup;
    assert!(kept.seen.is_empty(), "{:?}", kept.seen);
    assert_eq!(
        kept.latest.map(|l| (l.date.iso(), l.count)),
        Some(("2026-08-03".into(), 1))
    );
    assert_eq!(imported(&tree).await, 0);
    assert_eq!(rows(&tree, &["a", "b", "c", "late", "d"]), [1; 5]);
}

/// A fetcher that changes from dates to ids reaches back over its lookback for
/// the first time, and finds rows that turned up late. One dated on the last
/// date imported isn't taken for the row that was imported.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_fetcher_that_changes_to_ids_brings_in_the_late_rows_only() {
    let tree = Tree::new();
    let api = Asked::default();
    let addr = api.serve().await;
    api.has(&[(-8, "z"), (-4, "b")]);
    let extra = format!("--since={}\n--lookback=7d\n--id=id\n", day(-30));
    add_asked(&tree, &addr, DATE_RULES, &extra).await;
    assert_eq!(tree.run("asked").await["lastResult"]["imported"], 2);

    tree.write("imports/asked.rules", UID_RULES);
    api.has(&[(-8, "z"), (-4, "a"), (-4, "b"), (-1, "c")]);
    let ran = tree.run("asked").await;
    assert_eq!(rows(&tree, &["z", "a", "b", "c"]), [1; 4], "{ran}");
    assert_eq!(ran["lastResult"]["imported"], 2, "{ran}");

    api.has(&[(-8, "z"), (-4, "a"), (-4, "b"), (-3, "later"), (-1, "c")]);
    assert_eq!(tree.run("asked").await["lastResult"]["imported"], 1);
    assert_eq!(rows(&tree, &["z", "a", "b", "c", "later"]), [1; 5]);
}

/// Rules as the bundled recipes have them: by date, the id line commented out.
fn rules_with_ids_off() -> String {
    format!("# Import by id once hledger can:\n# dedup uid %id\n\n{DATE_RULES}")
}

/// A fetcher whose rules go by date is offered the id line they have commented
/// out. Taking the offer turns on that line only, and late rows come in.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_fetcher_is_offered_the_id_line_its_rules_have_commented_out() {
    let tree = Tree::new();
    let api = Asked::default();
    let addr = api.serve().await;
    api.has(&[(-8, "z"), (-4, "b")]);
    let extra = format!("--since={}\n--lookback=7d\n--id=id\n", day(-30));
    let rules = rules_with_ids_off();
    add_asked(&tree, &addr, &rules, &extra).await;

    assert_eq!(
        tree.source("asked").await["idOffer"]["line"],
        "dedup uid %id"
    );
    tree.run("asked").await;
    assert_eq!(
        tree.read("imports/asked.rules"),
        rules,
        "only when asked to"
    );

    let offer = tree.source("asked").await["idOffer"].clone();
    let body = json!({ "revision": offer["revision"] });
    let uri = "/api/sync/sources/asked/use-ids";
    let (status, answer) = tree.call("POST", uri, Some(body.clone())).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert!(answer.get("idOffer").is_none(), "{answer}");
    assert_eq!(
        tree.read("imports/asked.rules"),
        rules.replace("# dedup uid", "dedup uid")
    );

    api.has(&[(-8, "z"), (-4, "a"), (-4, "b"), (-1, "c")]);
    tree.run("asked").await;
    assert_eq!(rows(&tree, &["z", "a", "b", "c"]), [1; 4]);

    let (status, _) = tree.call("POST", uri, Some(body)).await;
    assert_eq!(status, StatusCode::CONFLICT, "asked again");
}

/// The rules file changed after the offer was shown: nothing is written.
#[tokio::test]
async fn the_id_line_is_left_alone_when_the_rules_changed_since() {
    let tree = Tree::new();
    add_asked(&tree, "127.0.0.1:9", &rules_with_ids_off(), "").await;
    let offer = tree.source("asked").await["idOffer"].clone();
    let edited = format!("{}# A note.\n", rules_with_ids_off());
    tree.write("imports/asked.rules", &edited);

    let (status, answer) = tree
        .call(
            "POST",
            "/api/sync/sources/asked/use-ids",
            Some(json!({ "revision": offer["revision"] })),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{answer}");
    assert_eq!(tree.read("imports/asked.rules"), edited);
}

/// Not while a sync runs: it may have fetched by date already.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_id_line_waits_for_a_running_sync() {
    let tree = Tree::new();
    let api = Asked {
        held: true,
        ..Asked::default()
    };
    let addr = api.serve().await;
    let rules = rules_with_ids_off();
    add_asked(&tree, &addr, &rules, "").await;
    let offer = tree.source("asked").await["idOffer"].clone();
    let turn_on = async {
        api.asked.notified().await;
        let (status, answer) = tree
            .call(
                "POST",
                "/api/sync/sources/asked/use-ids",
                Some(json!({ "revision": offer["revision"] })),
            )
            .await;
        api.go.notify_one();
        assert_eq!(status, StatusCode::CONFLICT, "{answer}");
        assert_eq!(tree.read("imports/asked.rules"), rules);
    };
    tokio::join!(tree.run("asked"), turn_on);
}

/// No offer without such a line, or for watched files.
#[tokio::test]
async fn the_id_line_is_offered_to_fetchers_that_have_it_only() {
    let tree = Tree::new();
    add_asked(&tree, "127.0.0.1:9", UID_RULES, "").await;
    assert!(tree.source("asked").await.get("idOffer").is_none());

    tree.write("imports/watched.rules", &rules_with_ids_off());
    tree.write("inbox/one.csv", "date,id,amount,description\n");
    tree.add(json!({
        "kind": "csv", "label": "Inbox", "watch": "inbox",
        "rules": "imports/watched.rules", "target": "sample.journal"
    }))
    .await;
    let source = tree.source("inbox").await;
    assert!(source.get("idOffer").is_none(), "{source}");
    let (status, _) = tree
        .call(
            "POST",
            "/api/sync/sources/inbox/use-ids",
            Some(json!({ "revision": "" })),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

/// Several watched files, all imported by date: once one brings a new row
/// under `dedup uid`, the others' rows are known by id too.
#[tokio::test]
async fn changing_to_dedup_uid_knows_the_rows_of_every_watched_file() {
    require_hledger!();
    let tree = watching(DATE_RULES).await;
    tree.write(
        "inbox/july.csv",
        &csv_of(&[("2026-07-01", "a"), ("2026-07-02", "b")]),
    );
    assert_eq!(imported(&tree).await, 2);
    tree.write("inbox/august.csv", &csv_of(&[("2026-08-01", "c")]));
    assert_eq!(imported(&tree).await, 1);

    tree.write("imports/bank.csv.rules", UID_RULES);
    tree.write(
        "inbox/september.csv",
        &csv_of(&[("2026-08-01", "c"), ("2026-09-01", "d")]),
    );
    assert_eq!(imported(&tree).await, 1);
    assert_eq!(imported(&tree).await, 0);
    assert_eq!(rows(&tree, &["a", "b", "c", "d"]), [1; 4]);
}

/// The other device's file, holding what an import there left.
fn other_device(tree: &Tree, seen: &str, latest: Option<&str>) {
    let other = devices::DeviceId::parse("bbbbbbbbbbbb").expect("id");
    let mut file = devices::DeviceFile::new(other.clone(), NOW);
    let dedup = &mut file.sources.entry("inbox".to_string()).or_default().dedup;
    dedup.seen = devices::parse_seen(seen).value;
    dedup.latest = latest.and_then(|text| devices::parse_latest(text).value);
    tree.write(&devices::file_name(&other), &devices::serialize(&file));
}

/// Only this device has imported since the rules changed to ids: the other's
/// file still has the newest date, which brings nothing back. The new row is
/// on that very date, the closest the two can be.
#[tokio::test]
async fn another_devices_old_date_brings_nothing_back() {
    require_hledger!();
    let tree = watching(UID_RULES).await;
    other_device(&tree, "", Some("2026-08-02\n"));
    tree.write(
        "inbox/bank.csv",
        &csv_of(&[
            ("2026-08-01", "a"),
            ("2026-08-02", "b"),
            ("2026-08-02", "c"),
        ]),
    );
    assert_eq!(imported(&tree).await, 1);
    assert_eq!(imported(&tree).await, 0);
    assert_eq!(rows(&tree, &["a", "b", "c"]), [0, 0, 1]);
}

/// The other way round: the other's file still has ids. They don't decide
/// even when the rules go by id again, since this device's date is newer.
#[tokio::test]
async fn another_devices_old_ids_bring_nothing_back() {
    require_hledger!();
    let tree = watching(DATE_RULES).await;
    other_device(&tree, "2026-08-01 a\n2026-08-02 b\n", None);
    tree.write(
        "inbox/bank.csv",
        &csv_of(&[
            ("2026-08-01", "a"),
            ("2026-08-02", "b"),
            ("2026-08-02", "c"),
        ]),
    );
    assert_eq!(imported(&tree).await, 1);
    tree.write("imports/bank.csv.rules", UID_RULES);
    assert_eq!(imported(&tree).await, 0);
    assert_eq!(rows(&tree, &["a", "b", "c"]), [0, 0, 1]);
}

/// An id dated ahead stops the source once its rules go by date.
#[tokio::test]
async fn an_id_dated_ahead_stops_a_source_that_changes_to_dates() {
    require_hledger!();
    let tree = watching(UID_RULES).await;
    let ahead = day(5);
    tree.write(
        "inbox/bank.csv",
        &csv_of(&[("2026-08-01", "a"), (&ahead, "b")]),
    );
    assert_eq!(imported(&tree).await, 2);
    tree.write("imports/bank.csv.rules", DATE_RULES);
    let ran = tree.run("inbox").await;
    assert!(
        ran["problem"]["message"]
            .as_str()
            .is_some_and(|m| m.contains(&ahead)),
        "{ran}"
    );
    assert_eq!(rows(&tree, &["a", "b"]), [1, 1]);
}
