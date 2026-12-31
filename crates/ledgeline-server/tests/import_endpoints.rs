//! The `/api/import/*` and `/api/prefs` HTTP surface.
//!
//! # What is hermetic and what is not
//!
//! Three tiers, and the split is deliberate:
//!
//! * **Hermetic** — the token guard, every refusal `stage` makes, handle
//!   resolution, and the no-absolute-path rule. These run in a plain
//!   `cargo test` on a machine with nothing installed. The scratch tree they use
//!   deliberately contains **no rules files**, so candidate scoring finds nothing
//!   to score and the responses do not depend on whether hledger happens to be
//!   on `PATH`.
//! * **Stub-driven** — `capabilities` reporting a missing or too-old hledger.
//!   Also hermetic: a shell script that prints a version banner is enough, and
//!   the environment is handed to a re-executed child rather than mutated in this
//!   process (see [`run_child`], the pattern `tests/prefs.rs` established —
//!   `std::env::set_var` is `unsafe` in edition 2024 precisely because it races
//!   the other test threads).
//! * **hledger-backed** — the dry-run, the commit, and the balance proof. Gated
//!   behind `LEDGELINE_HLEDGER_IMPORT_CHECK=1`, exactly like
//!   `LEDGELINE_HLEDGER_RENDER_CHECK` in `rules_hledger_render.rs`, and run by
//!   `just hledger-checks`. Nothing about `hledger import`'s behaviour can be
//!   proved without hledger, and pretending otherwise with a stub would only test
//!   the stub.
//!
//! # The one that matters most
//!
//! [`concatenation_and_two_f_flags_disagree_and_two_f_is_wrong`] is the
//! regression test for fact 3 in `docs/development/imports-internals.md`. Everything else
//! here guards a refusal; that one guards a **wrong answer that exits zero**,
//! which is the only class of bug in this feature a user would never notice.

mod common;

// `prefs.rs` and `hledger.rs` are private modules of the library, so an
// integration test cannot reach them through the public API; compiling the
// sources into this binary is the standard way out and is what `tests/prefs.rs`
// already does. `crate::prefs` inside `hledger.rs` resolves to the module below,
// because this file is the root of the test crate.
//
// `allow(dead_code)` because this file uses a different subset of them than
// `tests/prefs.rs` does — the modules themselves carry no blanket allow any
// more, now that `import_api.rs` consumes them.
// `app_dirs` is the shared shell's; see `tests/prefs.rs`.
use ledgeline_shell::app_dirs;

#[path = "../src/prefs.rs"]
#[allow(dead_code)]
mod prefs;

#[path = "../src/hledger.rs"]
#[allow(dead_code, unused_imports)]
mod hledger;

use axum::body::Body;
use axum::http::{HeaderName, HeaderValue, Request, StatusCode, header};
use common::{fixtures_dir, relative_slash, write_stub};
use hledger::Hledger;
use http_body_util::BodyExt;
use ledgeline::{AccessToken, AppState, Security, router_with_security, router_with_state};
use prefs::Prefs;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use tempfile::TempDir;
use tower::ServiceExt;

/// Opts in to the checks that shell out to a real `hledger`. Set by
/// `just hledger-checks`.
const IMPORT_CHECK: &str = "LEDGELINE_HLEDGER_IMPORT_CHECK";

/// Hands a re-executed child its scratch directory, since a child cannot be
/// given a `TempDir` handle.
const CHILD_DIR_ENV: &str = "LEDGELINE_TEST_CHILD_DIR";

/// The upload header carrying the dropped file's name.
const FILENAME: &str = "x-ledgeline-filename";

/// Skip, loudly, unless the opt-in variable is set.
macro_rules! require_hledger {
    () => {
        if std::env::var_os(IMPORT_CHECK).is_none() {
            eprintln!("skipping: set {IMPORT_CHECK}=1 (or run `just hledger-checks`)");
            return;
        }
    };
}

// ---------------------------------------------------------------------------
// The scratch tree
// ---------------------------------------------------------------------------

/// A throwaway journal directory plus the [`AppState`] bound to it.
///
/// Every test that writes gets its own, so nothing here can be order-dependent
/// and nothing outlives the test that made it.
struct Tree {
    dir: TempDir,
    state: AppState,
}

/// The statement every hledger-backed test imports: three rows, one deposit and
/// two withdrawals, in the shape `fixtures/import/match/checking.csv.rules`
/// reads.
const STATEMENT: &str = "Date,Description,Withdrawal,Deposit\n\
                         01/15/2026,ACME PAYROLL,,3000.00\n\
                         01/16/2026,STARBUCKS,6.45,\n\
                         01/20/2026,LANDLORD LLC,1850.00,\n";

/// The opening balance the statement is imported on top of. Flat — **no
/// `include`** — because the fact-3 proof compares the literal `cat` spelling of
/// the concatenation against ours, and a relative `include` in a journal read
/// from stdin resolves against the process's working directory rather than the
/// journal's own (verified; it fails with `No files were matched by`).
const OPENING: &str = "2026-01-01 opening balances\n\
                       \x20   assets:bank:checking   $1000.00\n\
                       \x20   equity:opening\n";

/// Open `path` the way the desktop does, minus the developer's own settings:
/// the global config folder is `$LEDGELINE_CONFIG_DIR` (the child tests' scratch
/// one) or none at all, never the OS default, so a preference set in the real
/// `ui-prefs.toml` (say `autoSortJournal`) cannot change what these tests see.
/// `hledger` still resolves from the environment, as
/// `AppState::from_journal_path` does.
fn open_journal(path: impl AsRef<Path>) -> Result<AppState, impl std::fmt::Debug> {
    let config_dir = std::env::var_os("LEDGELINE_CONFIG_DIR")
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from);
    AppState::from_journal_path(path).map(|state| {
        state.with_app_dirs(ledgeline::AppDirs {
            config_dir,
            hledger_conf: ledgeline_core::hledger_conf::UserConfDirs::default(),
            ..ledgeline::AppDirs::from_env()
        })
    })
}

impl Tree {
    /// A journal, an `import/` directory, and nothing else. No rules file, so
    /// candidate scoring has nothing to score and every response below is the
    /// same whether or not hledger is installed.
    fn bare() -> Self {
        let dir = TempDir::new().expect("temp dir");
        std::fs::write(dir.path().join("main.journal"), OPENING).expect("write journal");
        std::fs::create_dir(dir.path().join("import")).expect("import dir");
        let state =
            open_journal(dir.path().join("main.journal")).expect("the scratch journal opens");
        Self { dir, state }
    }

    /// [`Tree::bare`] plus a correct rules file and two files that must never be
    /// touched, so a commit's blast radius is measurable.
    fn with_rules() -> Self {
        let tree = Self::bare();
        std::fs::copy(
            fixtures_dir().join("import/match/checking.csv.rules"),
            tree.dir.path().join("import/bank.csv.rules"),
        )
        .expect("copy the rules fixture");
        // Bystanders. A commit that changes either of these has swept up
        // something it was not asked to.
        std::fs::write(tree.dir.path().join("notes.txt"), "do not touch me\n")
            .expect("write bystander");
        std::fs::write(
            tree.dir.path().join("import/older.csv"),
            "Date,Description\n01/01/2020,OLD\n",
        )
        .expect("write bystander");
        tree
    }

    /// The `fixtures/import/layouts/split-year-assert/` tree, copied so it can
    /// be written to, with the checking rules file beside it.
    ///
    /// The one layout in the corpus whose target file does **not** pass
    /// `hledger check` on its own — see that tree's README. Everything in
    /// § Split layouts below runs against this.
    fn split_year_assert() -> Self {
        let dir = TempDir::new().expect("temp dir");
        copy_tree(
            &fixtures_dir().join("import/layouts/split-year-assert"),
            dir.path(),
        );
        std::fs::create_dir(dir.path().join("import")).expect("import dir");
        std::fs::copy(
            fixtures_dir().join("import/match/checking.csv.rules"),
            dir.path().join("import/bank.csv.rules"),
        )
        .expect("copy the rules fixture");
        let state =
            open_journal(dir.path().join("main.journal")).expect("the scratch journal opens");
        Self { dir, state }
    }

    fn path(&self, relative: &str) -> PathBuf {
        self.dir.path().join(relative)
    }

    fn router(&self) -> axum::Router {
        router_with_state(self.state.clone())
    }

    /// Every file in the tree, keyed by its relative path. The before/after
    /// comparison that proves a commit's blast radius.
    fn snapshot(&self) -> BTreeMap<String, Vec<u8>> {
        let mut files = BTreeMap::new();
        walk(self.dir.path(), self.dir.path(), &mut files);
        files
    }
}

/// Copy a committed fixture tree into a scratch directory, subdirectories and
/// all. The fixtures are read-only corpus; a test that writes needs its own.
fn copy_tree(from: &Path, to: &Path) {
    for entry in std::fs::read_dir(from)
        .expect("fixture tree readable")
        .flatten()
    {
        let source = entry.path();
        let destination = to.join(entry.file_name());
        if source.is_dir() {
            std::fs::create_dir_all(&destination).expect("create scratch subdir");
            copy_tree(&source, &destination);
        } else {
            std::fs::copy(&source, &destination).expect("copy fixture file");
        }
    }
}

/// Collect every regular file under `dir`, keyed relative to `root`.
fn walk(root: &Path, dir: &Path, into: &mut BTreeMap<String, Vec<u8>>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            walk(root, &path, into);
        } else if let Ok(bytes) = std::fs::read(&path) {
            into.insert(relative_slash(root, &path), bytes);
        }
    }
}

/// The relative paths whose content differs between two tree snapshots — added,
/// removed or modified.
fn changed(before: &BTreeMap<String, Vec<u8>>, after: &BTreeMap<String, Vec<u8>>) -> Vec<String> {
    before
        .keys()
        .chain(after.keys())
        .filter(|name| before.get(*name) != after.get(*name))
        .cloned()
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect()
}

// ---------------------------------------------------------------------------
// HTTP helpers
// ---------------------------------------------------------------------------

/// Send a request and return the status plus the body as text.
async fn send(router: axum::Router, request: Request<Body>) -> (StatusCode, String) {
    let response = router.oneshot(request).await.expect("router responds");
    let status = response.status();
    let body = response
        .into_body()
        .collect()
        .await
        .expect("body collects")
        .to_bytes();
    (status, String::from_utf8_lossy(&body).into_owned())
}

async fn get(tree: &Tree, uri: &str) -> (StatusCode, Value) {
    let request = Request::builder()
        .method("GET")
        .uri(uri)
        .body(Body::empty())
        .expect("request builds");
    let (status, body) = send(tree.router(), request).await;
    (status, json_or_text(&body))
}

async fn post(tree: &Tree, uri: &str, body: Value) -> (StatusCode, Value) {
    let request = Request::builder()
        .method("POST")
        .uri(uri)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(serde_json::to_vec(&body).expect("serialize")))
        .expect("request builds");
    let (status, text) = send(tree.router(), request).await;
    (status, json_or_text(&text))
}

async fn put(tree: &Tree, uri: &str, body: Value) -> (StatusCode, Value) {
    let request = Request::builder()
        .method("PUT")
        .uri(uri)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(serde_json::to_vec(&body).expect("serialize")))
        .expect("request builds");
    let (status, text) = send(tree.router(), request).await;
    (status, json_or_text(&text))
}

/// Upload `bytes` as `name` through the raw-body stage route.
async fn upload(tree: &Tree, name: &str, bytes: Vec<u8>) -> (StatusCode, Value) {
    upload_to(&tree.router(), name, bytes).await
}

async fn upload_to(router: &axum::Router, name: &str, bytes: Vec<u8>) -> (StatusCode, Value) {
    let request = Request::builder()
        .method("POST")
        .uri("/api/import/stage")
        .header(HeaderName::from_static(FILENAME), name)
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .body(Body::from(bytes))
        .expect("request builds");
    let (status, text) = send(router.clone(), request).await;
    (status, json_or_text(&text))
}

/// [`upload_to`], choosing one statement of a multi-statement file.
async fn upload_statement(
    tree: &Tree,
    name: &str,
    bytes: Vec<u8>,
    statement: &str,
) -> (StatusCode, Value) {
    let request = Request::builder()
        .method("POST")
        .uri("/api/import/stage")
        .header(HeaderName::from_static(FILENAME), name)
        .header(HeaderName::from_static("x-ledgeline-statement"), statement)
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .body(Body::from(bytes))
        .expect("request builds");
    let (status, text) = send(tree.router(), request).await;
    (status, json_or_text(&text))
}

/// A JSON body as a `Value`, or a plain-text error body as a JSON string — so
/// one helper covers both and every assertion below reads the same way.
fn json_or_text(body: &str) -> Value {
    serde_json::from_str(body).unwrap_or_else(|_| Value::String(body.to_string()))
}

/// The body as plain text, whatever shape it arrived in.
fn as_text(value: &Value) -> String {
    value
        .as_str()
        .map_or_else(|| value.to_string(), str::to_string)
}

// ===========================================================================
// The token guard
// ===========================================================================

/// SEC-1, for the newest — and by some distance the most dangerous — write
/// primitive in the API. `POST /api/import/commit` writes a CSV into the user's
/// journal directory and appends to a journal file.
///
/// These routes are registered ABOVE the `route_layer` token guard in
/// `router_with_security`; below it, every one of them would be reachable with
/// no credential at all. Moving them must fail here rather than ship.
#[tokio::test]
async fn every_import_route_requires_the_token() {
    const PORT: u16 = 5098;
    const HOST: &str = "127.0.0.1:5098";
    let tree = Tree::bare();
    let token = AccessToken::parse("integration-test-token").expect("well-formed token");

    let probe = |method: &'static str, uri: &'static str, auth: Option<&'static str>| {
        let state = tree.state.clone();
        let security = Security::local(token.clone(), PORT);
        async move {
            let mut builder = Request::builder()
                .method(method)
                .uri(uri)
                .header(HeaderName::from_static("host"), HOST)
                .header(HeaderName::from_static(FILENAME), "bank.csv");
            if let Some(value) = auth {
                builder = builder.header(header::AUTHORIZATION, value);
            }
            let request = builder
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from("{}"))
                .expect("request builds");
            router_with_security(state, security)
                .oneshot(request)
                .await
                .expect("router responds")
                .status()
        }
    };

    for (method, uri) in [
        ("GET", "/api/import/capabilities"),
        ("POST", "/api/import/stage"),
        ("POST", "/api/import/dry-run"),
        ("POST", "/api/import/rules-revision"),
        ("POST", "/api/import/candidates"),
        ("POST", "/api/import/commit"),
        ("POST", "/api/import/save-csv"),
        ("POST", "/api/import/sort"),
        (
            "GET",
            "/api/import/qb-journal/00000000000000000000000000000000",
        ),
        ("POST", "/api/import/qb-journal/commit"),
        ("POST", "/api/import/hledger-conf"),
        ("GET", "/api/prefs"),
        ("PUT", "/api/prefs"),
    ] {
        assert_eq!(
            probe(method, uri, None).await,
            StatusCode::UNAUTHORIZED,
            "{method} {uri} without a token must be 401"
        );
        assert_eq!(
            probe(method, uri, Some("Bearer wrong-token-entirely")).await,
            StatusCode::UNAUTHORIZED,
            "{method} {uri} with a wrong token must be 401"
        );
        assert_ne!(
            probe(method, uri, Some("Bearer integration-test-token")).await,
            StatusCode::UNAUTHORIZED,
            "{method} {uri} with the token must get past the guard"
        );
    }
}

// ===========================================================================
// stage — every refusal
// ===========================================================================

/// The upload limit is a `DefaultBodyLimit` on this route ALONE. A body past it
/// is refused by the transport before a byte of it reaches the converter.
#[tokio::test]
async fn an_oversize_upload_is_refused() {
    let tree = Tree::bare();
    // One byte past 16 MiB. `Content-Length` is known, so axum refuses without
    // buffering it.
    let (status, _) = upload(&tree, "huge.csv", vec![b'a'; 16 * 1024 * 1024 + 1]).await;
    assert!(
        status == StatusCode::PAYLOAD_TOO_LARGE || status == StatusCode::BAD_REQUEST,
        "an over-size upload must be refused, got {status}"
    );

    // And the limit really is local to this route: an ordinary JSON body is
    // still bounded by the global default, which is far smaller.
    let (status, _) = upload(&tree, "fine.csv", b"a,b\n1,2\n".to_vec()).await;
    assert_eq!(status, StatusCode::OK, "an ordinary upload still works");
}

/// The filename header is REFUSED when it is not a bare name, never silently
/// stripped down to one. It is used for format detection and for the destination
/// default, so it is validated before it is used for anything.
#[tokio::test]
async fn a_path_shaped_upload_filename_is_refused() {
    let tree = Tree::bare();
    for name in [
        "../../.bashrc",
        "../escape.csv",
        "/etc/passwd",
        "sub/bank.csv",
        "..",
    ] {
        let (status, body) = upload(&tree, name, b"a,b\n1,2\n".to_vec()).await;
        assert_eq!(
            status,
            StatusCode::BAD_REQUEST,
            "{name:?} must be refused, got {body}"
        );
        let text = as_text(&body);
        assert!(
            text.contains("single plain file name"),
            "the refusal must say what a usable name is: {text}"
        );
    }

    // No header at all is its own refusal rather than a guess.
    let request = Request::builder()
        .method("POST")
        .uri("/api/import/stage")
        .body(Body::from("a,b\n1,2\n"))
        .expect("request builds");
    let (status, _) = send(tree.router(), request).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

/// PDF is out of scope and is refused **by name** — the whole reason
/// `convert::detect` returns a `Result` rather than an `Option`. A generic
/// "unsupported file type" would send the user looking for a setting.
#[tokio::test]
async fn a_pdf_is_refused_with_its_own_message() {
    let tree = Tree::bare();
    let (status, body) = upload(
        &tree,
        "statement.pdf",
        b"%PDF-1.7\n%\xE2\xE3\xCF\xD3\n".to_vec(),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(as_text(&body), "PDF statements are not supported yet");

    // And the content wins over the name, so a PDF renamed `.csv` gets the same
    // sentence rather than a confusing delimited-parse failure.
    let (status, body) = upload(&tree, "statement.csv", b"%PDF-1.7\n".to_vec()).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(as_text(&body), "PDF statements are not supported yet");
}

/// A `stageId` is only ever resolved by exact match against the map the session
/// that minted it holds. A perfectly well-formed id from a DIFFERENT server
/// session is a stranger — which is what keeps one window's staged bank
/// statement out of another's.
#[tokio::test]
async fn each_account_of_a_web_connect_download_stages_on_its_own() {
    // A `.qbo` holding three accounts: the stage lists all three, converts the
    // one asked for, and defaults its CSV to a per-account name so the three
    // imports never share a `.latest` marker.
    let tree = Tree::with_rules();
    let bytes = std::fs::read(fixtures_dir().join("import/ofx/web-connect-accounts.qbo"))
        .expect("fixture readable");

    let (status, first) = upload(&tree, "el.qbo", bytes.clone()).await;
    assert_eq!(status, StatusCode::OK, "{first}");
    assert_eq!(
        first["statements"].as_array().map(Vec::len),
        Some(3),
        "{first}"
    );
    assert_eq!(first["statementIndex"], json!(0));
    assert_eq!(first["statements"][2]["accountHint"], json!("3333"));
    assert_eq!(first["statements"][2]["accountType"], json!("SAVINGS"));
    assert_eq!(first["statements"][1]["transactions"], json!(2));
    assert_eq!(first["preview"]["rowCount"], json!(3));

    let (status, second) = upload_statement(&tree, "el.qbo", bytes.clone(), "1").await;
    assert_eq!(status, StatusCode::OK, "{second}");
    assert_eq!(second["statementIndex"], json!(1));
    assert_eq!(second["statement"]["accountHint"], json!("2222"));
    assert_eq!(second["preview"]["rowCount"], json!(2));
    // With no rules file to name the CSV after, the upload's name does — per
    // account. (A matching rules file names it instead, as it always has.)
    if second["candidates"].as_array().is_some_and(Vec::is_empty) {
        assert_eq!(
            second["defaults"]["csvPath"],
            json!("el-2222.csv"),
            "{second}"
        );
    }

    for bad in ["3", "two", "-1"] {
        let (status, body) = upload_statement(&tree, "el.qbo", bytes.clone(), bad).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}: {body}");
    }

    // A single-statement file lists nothing to choose between.
    let (status, single) = upload(&tree, "bank.csv", STATEMENT.as_bytes().to_vec()).await;
    assert_eq!(status, StatusCode::OK, "{single}");
    assert_eq!(single["statements"], json!([]));
}

#[tokio::test]
async fn a_stage_from_another_session_is_unreadable() {
    let theirs = Tree::with_rules();
    let mine = Tree::with_rules();

    let (status, staged) = upload(&theirs, "bank.csv", STATEMENT.as_bytes().to_vec()).await;
    assert_eq!(status, StatusCode::OK, "{staged}");
    let id = staged["stageId"].as_str().expect("a stageId").to_string();
    assert_eq!(id.len(), 32, "an id is 32 hex characters: {id}");

    // The other session holds it.
    let (status, _) = post(
        &theirs,
        "/api/import/dry-run",
        dry_run_body(&id, "import/bank.csv.rules"),
    )
    .await;
    assert_ne!(
        status,
        StatusCode::NOT_FOUND,
        "the session that minted the id must recognise it"
    );

    // This one does not, and says so without saying anything else.
    let (status, body) = post(
        &mine,
        "/api/import/dry-run",
        dry_run_body(&id, "import/bank.csv.rules"),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(
        as_text(&body).contains("not a staged upload"),
        "{}",
        as_text(&body)
    );
}

/// A handle that is not the shape the minter produces never reaches the map.
#[tokio::test]
async fn a_malformed_stage_id_never_reaches_a_lookup() {
    let tree = Tree::with_rules();
    for id in [
        "",
        "../../etc/passwd",
        "0123456789abcdef0123456789abcde",
        "0123456789ABCDEF0123456789abcdef",
        "not-a-stage-id-at-all-nope-nope-x",
    ] {
        let (status, _) = post(
            &tree,
            "/api/import/dry-run",
            dry_run_body(id, "import/bank.csv.rules"),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{id:?} must not resolve");
    }
}

/// Every handle a write path takes is validated on shape before anything touches
/// the filesystem, and none of them can be walked out of the journal directory.
#[tokio::test]
async fn no_handle_can_name_a_file_outside_the_journal_directory() {
    let tree = Tree::with_rules();
    let (status, staged) = upload(&tree, "bank.csv", STATEMENT.as_bytes().to_vec()).await;
    assert_eq!(status, StatusCode::OK, "{staged}");
    let id = staged["stageId"].as_str().expect("a stageId");

    let cases = [
        ("csvPath", "../escape.csv"),
        ("csvPath", "/etc/passwd.csv"),
        ("csvPath", "import/../../escape.csv"),
        // Not a CSV at all: the destination suffix is required, so an import
        // cannot be pointed at a rules file or a journal.
        ("csvPath", "import/bank.csv.rules"),
        ("csvPath", "main.journal"),
        ("journalId", "../escape.journal"),
        ("journalId", "/etc/passwd"),
        ("rulesId", "../escape.rules"),
        ("rulesId", "import/bank.csv"),
    ];
    for (field, value) in cases {
        let mut body = dry_run_body(id, "import/bank.csv.rules");
        body[field] = json!(value);
        let (status, response) = post(&tree, "/api/import/dry-run", body).await;
        assert!(
            status == StatusCode::BAD_REQUEST || status == StatusCode::NOT_FOUND,
            "{field}={value:?} must be refused, got {status} {response}"
        );
        // Whatever the refusal, it may not disclose where the journal lives.
        assert_no_absolute_path(&tree, &as_text(&response), &format!("{field}={value}"));
    }
}

/// The body every dry-run and commit test starts from.
fn dry_run_body(stage_id: &str, rules_id: &str) -> Value {
    json!({
        "stageId": stage_id,
        "rulesId": rules_id,
        "csvPath": "import/bank.csv",
        "journalId": "main.journal",
    })
}

// ===========================================================================
// capabilities and prefs
// ===========================================================================

/// The screen's whole gating surface, in one response.
#[tokio::test]
async fn capabilities_describes_what_the_screen_may_offer() {
    let tree = Tree::bare();
    let (status, body) = get(&tree, "/api/import/capabilities").await;
    assert_eq!(status, StatusCode::OK, "{body}");

    assert_eq!(
        body["formats"],
        json!([
            "csv", "tsv", "ssv", "ofx", "qfx", "qbo", "xls", "xlsx", "xlsm", "xlsb", "ods", "qif",
            "qmtf", "eml", "mbox"
        ]),
        "the accepted formats are the contract's list, in order"
    );
    assert_eq!(body["editable"], json!(true), "a bound journal is editable");
    assert!(
        body.get("git").is_none(),
        "the git safety net is gone: {body}"
    );

    // The journal projection: one file, holding one transaction, and it is the
    // root. No filename was inspected to work any of that out.
    let journals = body["journals"].as_array().expect("journals is an array");
    assert_eq!(journals.len(), 1, "{journals:?}");
    assert_eq!(journals[0]["id"], json!("main.journal"));
    assert_eq!(journals[0]["txnCount"], json!(1));
    assert_eq!(journals[0]["lastTxnDate"], json!("2026-01-01"));
    assert_eq!(journals[0]["isRoot"], json!(true));
    assert_eq!(journals[0]["writable"], json!(true));

    // None of this is derived from the journal snapshot, so it is never cached.
    let request = Request::builder()
        .uri("/api/import/capabilities")
        .body(Body::empty())
        .expect("request builds");
    let response = tree.router().oneshot(request).await.expect("responds");
    assert_eq!(
        response.headers().get(header::CACHE_CONTROL),
        Some(&HeaderValue::from_static("no-store"))
    );
    assert!(response.headers().get(header::ETAG).is_none());
}

/// A server with no journal bound still renders the screen — read-only, and
/// saying so — rather than erroring.
#[tokio::test]
async fn capabilities_reports_a_read_only_server() {
    let journal = ledgeline_core::parse_journal(OPENING, "memory.journal").expect("parses");
    let router = ledgeline::app(&journal);
    let request = Request::builder()
        .uri("/api/import/capabilities")
        .body(Body::empty())
        .expect("request builds");
    let (status, body) = send(router, request).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json_or_text(&body)["editable"], json!(false));
}

/// The preferences round-trip, and the rejection that keeps a bad path from
/// being persisted and failing several screens later as "could not run hledger".
#[tokio::test]
async fn prefs_round_trip_and_reject_an_unusable_hledger_path() {
    let dir = TempDir::new().expect("temp dir");
    run_child(
        "prefs_round_trip_child",
        &[("LEDGELINE_CONFIG_DIR", dir.path())],
    );
}

/// See [`prefs_round_trip_and_reject_an_unusable_hledger_path`]. Runs only as a
/// child, with `$LEDGELINE_CONFIG_DIR` pointed at a scratch directory so it can
/// never touch the developer's own settings.
#[tokio::test]
#[ignore = "driven by prefs_round_trip_and_reject_an_unusable_hledger_path"]
async fn prefs_round_trip_child() {
    let tree = Tree::bare();
    let dir = child_dir();

    let (status, body) = get(&tree, "/api/prefs").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!({"hledgerPath": null}));

    // A stored value comes back verbatim: it is the caller's own input, which is
    // the one thing an `/api/*` body may legitimately echo.
    let stub = write_stub(&dir, "hledger", "hledger 1.52, test");
    let (status, body) = put(
        &tree,
        "/api/prefs",
        json!({"hledgerPath": stub.to_string_lossy()}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["hledgerPath"], json!(stub.to_string_lossy()));
    let (_, reloaded) = get(&tree, "/api/prefs").await;
    assert_eq!(reloaded, body);

    // A path that is not a runnable binary is a 400 that names no path.
    let missing = dir.join("definitely-not-here");
    let (status, body) = put(
        &tree,
        "/api/prefs",
        json!({"hledgerPath": missing.to_string_lossy()}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(as_text(&body), "the hledger path does not exist");

    // …and the rejected write left the good settings alone.
    let (_, after) = get(&tree, "/api/prefs").await;
    assert_eq!(after["hledgerPath"], json!(stub.to_string_lossy()));
}

/// A `prefs.json` written while the git safety net existed still carries
/// `gitAutocommit`. `GET /api/prefs` migrates it to `prefs.toml` — keeping the
/// `hledgerPath` beside it — and does not report the retired key. A client
/// still SENDING the key is refused (the wire body is `deny_unknown_fields`),
/// and nothing is stored.
#[tokio::test]
async fn a_legacy_git_autocommit_pref_loads_and_is_refused_on_the_wire() {
    let app = TempDir::new().expect("app dir");
    let dirs = ledgeline::AppDirs::under(app.path());
    dirs.create_all().expect("create the app dirs");
    let mut tree = Tree::bare();
    tree.state = tree.state.clone().with_app_dirs(dirs.clone());

    let stub = write_stub(app.path(), "hledger", "hledger 1.52, test");
    let path = json!(stub.to_string_lossy());
    let stored = app.path().join("config").join("prefs.json");
    std::fs::write(
        &stored,
        json!({"hledgerPath": path, "gitAutocommit": false}).to_string(),
    )
    .expect("write a legacy prefs.json");

    let (status, body) = get(&tree, "/api/prefs").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({"hledgerPath": path}));
    let config = app.path().join("config");
    assert!(
        !config.join("prefs.json.corrupt").exists(),
        "a legacy store is not a corrupt one"
    );
    assert!(
        config.join("prefs.json.migrated").is_file() && !stored.exists(),
        "the legacy store is migrated and kept aside, not deleted"
    );
    let stored = config.join("prefs.toml");

    let before = std::fs::read(&stored).expect("read prefs.toml");
    let (status, _) = put(
        &tree,
        "/api/prefs",
        json!({"hledgerPath": null, "gitAutocommit": true}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(std::fs::read(&stored).expect("read prefs.toml"), before);
}

/// The `AppDirs` seam: a state given its own directories keeps
/// its preferences and its staged uploads THERE, with no environment variable
/// involved — the shape a sandboxed host (iOS) relies on. In-process, no child:
/// nothing here reads the environment, which is the point.
#[tokio::test]
async fn injected_app_dirs_hold_the_prefs_and_the_staging_area() {
    let app = TempDir::new().expect("app dir");
    let dirs = ledgeline::AppDirs::under(app.path());
    dirs.create_all().expect("create the app dirs");
    let mut tree = Tree::bare();
    tree.state = tree.state.clone().with_app_dirs(dirs.clone());

    let stub = write_stub(app.path(), "hledger", "hledger 1.52, test");
    let path = json!(stub.to_string_lossy());
    let (status, body) = put(&tree, "/api/prefs", json!({"hledgerPath": path})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let stored = app.path().join("config").join("prefs.toml");
    let saved: toml_edit::DocumentMut = std::fs::read_to_string(&stored)
        .expect("prefs.toml written")
        .parse()
        .expect("prefs.toml is TOML");
    assert_eq!(
        saved.get("hledgerPath").and_then(toml_edit::Item::as_str),
        path.as_str()
    );
    let (_, reloaded) = get(&tree, "/api/prefs").await;
    assert_eq!(reloaded["hledgerPath"], path);

    let (status, body) = upload(&tree, "bank.csv", STATEMENT.as_bytes().to_vec()).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let roots: Vec<String> = std::fs::read_dir(&dirs.temp_dir)
        .expect("temp dir readable")
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    assert!(
        roots
            .iter()
            .any(|name| name.starts_with("ledgeline-stage-")),
        "the session root belongs under the injected temp dir, found {roots:?}"
    );
}

/// A too-old hledger is reported with a reason code and an actionable sentence,
/// never a stack trace and never a silent failure — the import's definition of done
/// for the banner.
#[tokio::test]
async fn capabilities_reports_a_too_old_hledger() {
    let dir = TempDir::new().expect("temp dir");
    let stub = write_stub(dir.path(), "hledger", "hledger 1.30, ancient");
    run_child(
        "capabilities_too_old_child",
        &[
            ("LEDGELINE_HLEDGER", &stub),
            ("LEDGELINE_CONFIG_DIR", dir.path()),
            (CHILD_DIR_ENV, dir.path()),
        ],
    );
}

/// See [`capabilities_reports_a_too_old_hledger`].
#[tokio::test]
#[ignore = "driven by capabilities_reports_a_too_old_hledger"]
async fn capabilities_too_old_child() {
    let tree = Tree::bare();
    let (status, body) = get(&tree, "/api/import/capabilities").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["hledger"]["available"], json!(false));
    assert_eq!(body["hledger"]["reason"], json!("tooOld"));
    assert_eq!(
        body["hledger"]["message"],
        json!("hledger 1.30 is older than 1.40")
    );
    assert!(body["hledger"]["version"].is_null());

    // Nothing that needs hledger may proceed, and the refusal is a 501 with the
    // banner's sentence rather than a 500.
    let (status, body) = post(
        &tree,
        "/api/import/commit",
        json!({
            "stageId": "0123456789abcdef0123456789abcdef",
            "rulesId": "import/bank.csv.rules",
            "csvPath": "import/bank.csv",
            "journalId": "main.journal",
            "writeAssertion": false,
        }),
    )
    .await;
    // The stage handle is checked first and this one was never minted, so the
    // 404 comes before the hledger gate; what matters is that it is refused.
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
}

/// A binary that runs but does not answer like hledger is `unrunnable`, and is
/// terminal — we do not quietly use a different one, because "I set the path and
/// it still used the wrong binary" is a worse failure than being told.
#[tokio::test]
async fn capabilities_reports_an_unrecognised_hledger() {
    let dir = TempDir::new().expect("temp dir");
    let stub = write_stub(dir.path(), "hledger", "this is not hledger");
    run_child(
        "capabilities_unrunnable_child",
        &[
            ("LEDGELINE_HLEDGER", &stub),
            ("LEDGELINE_CONFIG_DIR", dir.path()),
            (CHILD_DIR_ENV, dir.path()),
        ],
    );
}

/// See [`capabilities_reports_an_unrecognised_hledger`].
#[tokio::test]
#[ignore = "driven by capabilities_reports_an_unrecognised_hledger"]
async fn capabilities_unrunnable_child() {
    let tree = Tree::bare();
    let (_, body) = get(&tree, "/api/import/capabilities").await;
    assert_eq!(body["hledger"]["available"], json!(false));
    assert_eq!(body["hledger"]["reason"], json!("unrunnable"));
}

// ===========================================================================
// FACT 3 — the proof
// ===========================================================================

/// **Balance assertions do not aggregate across two `-f` flags, and it is a
/// silent wrong answer.**
///
/// This is the regression test for fact 3 in `docs/development/imports-internals.md`, and
/// it is the most important test in this file: every other failure in this
/// feature is loud, and this one exits zero with a plausible number.
///
/// The same two inputs — a journal holding an opening balance, and a proposed
/// transaction carrying a balance assertion that is correct **given** that
/// opening balance — are put to hledger three ways:
///
/// | form | what it means |
/// | --- | --- |
/// | `-f A -f B` | two journals. B's assertions never see A's balances |
/// | `cat A B \| -f-` | one journal, the literal concatenation |
/// | `include A` + B via stdin | one journal, reached by an `include` |
///
/// The two concatenations agree with each other and with the truth; the two-`-f`
/// form does not. Both halves are asserted, because "they differ" alone would
/// still pass if concatenation were the broken one.
#[test]
fn concatenation_and_two_f_flags_disagree_and_two_f_is_wrong() {
    require_hledger!();
    let hledger = resolve_hledger();
    let dir = TempDir::new().expect("temp dir");

    let journal = dir.path().join("main.journal");
    std::fs::write(&journal, OPENING).expect("write journal");

    // Correct ONLY in combination: $1000.00 opening less $69.95 is $930.05.
    let proposed = "2026-02-01 GROCERY\n    \
                    expenses:food            $69.95\n    \
                    assets:bank:checking    $-69.95 = $930.05\n";
    let proposed_file = dir.path().join("proposed.journal");
    std::fs::write(&proposed_file, proposed).expect("write proposed");

    const ACCOUNT: &str = "assets:bank:checking";
    const TRUTH: &str = "$930.05";
    /// What the second file computes on its own, with no opening balance in
    /// scope. This exact number appearing in hledger's diagnostic is the proof
    /// that the first file's balances were never consulted.
    const ALONE: &str = "$-69.95";

    // --- form 1: two `-f` flags -------------------------------------------
    let two_f = hledger
        .invoke(["-f".as_ref(), journal.as_os_str()])
        .arg("-f")
        .arg(&proposed_file)
        .args(["balance", ACCOUNT, "--no-total", "--flat", "-O", "csv"])
        .run()
        .expect("hledger runs");

    // --- form 2: the literal `cat A B` concatenation -----------------------
    let concatenated = format!("{OPENING}\n{proposed}");
    let cat = hledger
        .invoke([
            "-f",
            "-",
            "balance",
            ACCOUNT,
            "--no-total",
            "--flat",
            "-O",
            "csv",
        ])
        .stdin(concatenated.into_bytes())
        .run()
        .expect("hledger runs");

    // --- form 3: an `include` line in place of the journal's own text ------
    let included = format!("include {}\n\n{proposed}\n", journal.display());
    let wrapped = hledger
        .invoke([
            "-f",
            "-",
            "balance",
            ACCOUNT,
            "--no-total",
            "--flat",
            "-O",
            "csv",
        ])
        .stdin(included.clone().into_bytes())
        .run()
        .expect("hledger runs");

    // Both concatenations are RIGHT, and agree with each other.
    assert!(cat.success(), "cat concatenation: {}", cat.stderr_lossy());
    assert!(
        wrapped.success(),
        "include wrapper: {}",
        wrapped.stderr_lossy()
    );
    assert_eq!(
        balance_of(&cat.stdout_lossy()).as_deref(),
        Some(TRUTH),
        "cat A B | hledger -f- must see the opening balance"
    );
    assert_eq!(
        balance_of(&wrapped.stdout_lossy()),
        balance_of(&cat.stdout_lossy()),
        "the include wrapper and the literal cat must agree; they are the same journal"
    );

    // Two `-f` flags are WRONG, and specifically wrong by having computed the
    // second file's balance in isolation.
    assert_ne!(
        balance_of(&two_f.stdout_lossy()).as_deref(),
        Some(TRUTH),
        "two -f flags must NOT report the combined balance — if this ever passes, \
         hledger changed and fact 3 no longer holds"
    );
    let diagnostic = format!("{}{}", two_f.stdout_lossy(), two_f.stderr_lossy());
    assert!(
        diagnostic.contains(ALONE),
        "two -f flags must compute the second file ALONE ({ALONE}); hledger said: {diagnostic}"
    );

    // And the same split with `check`.
    let checked =
        |invocation: hledger::Invocation| invocation.run().expect("hledger runs").success();
    assert!(
        checked(
            hledger
                .invoke(["-f", "-", "check"])
                .stdin(included.into_bytes())
        ),
        "concatenated, the assertion holds"
    );
    assert!(
        !checked(
            hledger
                .invoke(["-f".as_ref(), journal.as_os_str()])
                .arg("-f")
                .arg(&proposed_file)
                .arg("check")
        ),
        "with two -f flags the same assertion FAILS — the silent wrong answer"
    );
}

/// The balance out of `hledger balance -O csv`, the way `import_api` reads it.
fn balance_of(csv: &str) -> Option<String> {
    csv.lines()
        .skip(1)
        .filter(|line| !line.trim().is_empty())
        .last()
        .and_then(|line| line.rsplit_once(','))
        .map(|(_, balance)| balance.trim().trim_matches('"').to_string())
}

/// Candidate scoring, end to end: the correct rules file ranks first with a
/// perfect score, and the two files that FACT 4 is about — the ones hledger
/// accepts and exits zero on while producing unusable output — rank below it
/// with the evidence that says why.
///
/// Parse success is not a matching signal, and this is the test that says so at
/// the HTTP layer.
#[tokio::test]
async fn candidates_are_ranked_by_what_hledger_actually_produced() {
    require_hledger!();
    let tree = Tree::with_rules();
    for fixture in ["garbage-success.rules", "no-currency.rules"] {
        std::fs::copy(
            fixtures_dir().join("import/match").join(fixture),
            tree.path("import").join(fixture),
        )
        .expect("copy a fact-4 fixture");
    }

    let (status, staged) = upload(&tree, "bank.csv", STATEMENT.as_bytes().to_vec()).await;
    assert_eq!(status, StatusCode::OK, "{staged}");
    let candidates = staged["candidates"].as_array().expect("candidates");
    assert_eq!(candidates.len(), 3, "{staged}");

    // The correct file wins outright.
    assert_eq!(candidates[0]["id"], json!("import/bank.csv.rules"));
    assert_eq!(candidates[0]["score"], json!(1.0));
    assert_eq!(candidates[0]["signals"]["txns"], json!(3));
    assert_eq!(candidates[0]["signals"]["amountlessPostings"], json!(0));
    assert_eq!(candidates[0]["signals"]["bareCommodityAmounts"], json!(0));
    assert_eq!(candidates[0]["signals"]["unknownAccounts"], json!(0));
    // …and shows the user their own data rather than only a number.
    assert_eq!(candidates[0]["sample"][0]["date"], json!("2026-01-15"));
    assert_eq!(
        candidates[0]["sample"][0]["description"],
        json!("ACME PAYROLL")
    );
    // A candidate carries its own default accounts. `account1` is the account
    // every imported posting lands in, so it is what a statement balance is a
    // balance OF — and the screen defaults the assertion's account to it. Without
    // these the SPA had to fetch the whole of `/api/rules` and join it onto this
    // list by id to fill in one text box.
    assert_eq!(
        candidates[0]["account1"],
        json!("assets:bank:checking"),
        "{staged}"
    );
    assert_eq!(candidates[0]["account2"], json!("expenses:unknown"));

    // Both fact-4 files parse, exit zero, and score far below it — each carrying
    // the specific signal that condemned it.
    let by_id = |name: &str| {
        candidates
            .iter()
            .find(|candidate| candidate["id"] == json!(name))
            .unwrap_or_else(|| panic!("{name} should be a candidate: {candidates:?}"))
    };
    for name in ["import/garbage-success.rules", "import/no-currency.rules"] {
        let scored = by_id(name);
        let score = scored["score"].as_f64().expect("a score");
        assert!(
            score < 1.0,
            "{name} must not tie the correct file: {scored}"
        );
    }
    assert!(
        by_id("import/no-currency.rules")["signals"]["bareCommodityAmounts"]
            .as_u64()
            .expect("a count")
            > 0,
        "the missing `currency` must show up as bare amounts — the commodity trap"
    );

    // The destination defaults follow the winner rather than the upload's name.
    assert_eq!(staged["defaults"]["csvPath"], json!("import/bank.csv"));
    assert_eq!(staged["defaults"]["journalId"], json!("main.journal"));

    // And the preview is the converted CSV, bounded but faithful.
    assert_eq!(
        staged["preview"]["header"],
        json!(["Date", "Description", "Withdrawal", "Deposit"])
    );
    assert_eq!(staged["preview"]["rowCount"], json!(3));
    assert_eq!(staged["format"], json!("csv"));
}

// ===========================================================================
// dry-run
// ===========================================================================

/// The preview mechanism in full: the proposed transactions come from **stdout**
/// as re-parseable journal text, and the `would import N` status line comes from
/// **stderr**. Merging the two streams would put a status line in the middle of
/// the journal text and force us to regex it back out.
#[tokio::test]
async fn a_dry_run_takes_entries_from_stdout_and_status_from_stderr() {
    require_hledger!();
    let tree = Tree::with_rules();
    let before = tree.snapshot();

    let (status, staged) = upload(&tree, "bank.csv", STATEMENT.as_bytes().to_vec()).await;
    assert_eq!(status, StatusCode::OK, "{staged}");
    let id = staged["stageId"].as_str().expect("a stageId");

    let (status, body) = post(
        &tree,
        "/api/import/dry-run",
        dry_run_body(id, "import/bank.csv.rules"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["ok"], json!(true));

    // stdout: journal text, and nothing else.
    let entries = body["entries"].as_str().expect("entries is a string");
    assert!(entries.contains("2026-01-15 ACME PAYROLL"), "{entries}");
    assert!(entries.contains("assets:bank:checking"), "{entries}");
    assert!(
        !entries.contains("would import"),
        "the status line must NOT be in the entries: {entries}"
    );
    assert!(
        ledgeline_core::parse_journal(entries, "proposed").is_ok(),
        "the entries must be re-parseable journal text: {entries}"
    );

    // stderr: the status line, verbatim.
    let reported = body["status"].as_str().expect("status is a string");
    assert!(
        reported.contains("would import 3 new transactions"),
        "{reported}"
    );
    assert_eq!(body["count"], json!(3));

    // Nothing was staged into the user's tree, and no `.latest` was written:
    // a dry-run writes no state at all.
    assert_eq!(changed(&before, &tree.snapshot()), Vec::<String>::new());
}

/// A dry-run hledger refuses is a `200` carrying `ok: false` and hledger's own
/// stderr verbatim — it is genuinely good output, and paraphrasing it would lose
/// the `record:` echo that says which row broke. And it writes nothing.
#[tokio::test]
async fn a_failing_dry_run_surfaces_stderr_and_writes_nothing() {
    require_hledger!();
    let tree = Tree::with_rules();
    // A real rules file for a German bank export: right about everything a pure
    // check can see, and unable to read this statement's dates.
    std::fs::copy(
        fixtures_dir().join("import/match/wrong-dateformat.rules"),
        tree.path("import/bank.csv.rules"),
    )
    .expect("copy the mismatched rules fixture");
    let before = tree.snapshot();

    let (_, staged) = upload(&tree, "bank.csv", STATEMENT.as_bytes().to_vec()).await;
    let id = staged["stageId"].as_str().expect("a stageId");

    let (status, body) = post(
        &tree,
        "/api/import/dry-run",
        dry_run_body(id, "import/bank.csv.rules"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "a refusal is a value, not an error");
    assert_eq!(body["ok"], json!(false));
    let stderr = body["stderr"].as_str().expect("stderr is a string");
    assert!(
        !stderr.trim().is_empty(),
        "hledger's diagnostic must survive"
    );
    assert!(body["entries"].is_null(), "a failure carries no entries");
    assert_no_absolute_path(&tree, stderr, "a failing dry-run's stderr");

    assert_eq!(changed(&before, &tree.snapshot()), Vec::<String>::new());
}

/// `.latest.NAME` dedup silently drops back-dated rows. It is measured — the
/// same dry-run is repeated with no dedup state beside the CSV and the counts
/// are differenced — so nothing here has to know which column holds the date.
#[tokio::test]
async fn a_row_dropped_by_dedup_is_reported_rather_than_vanishing() {
    require_hledger!();
    let tree = Tree::with_rules();
    // hledger has already imported everything up to the 16th from a file of this
    // name, so the first two rows will be dropped without a word.
    std::fs::write(tree.path("import/.latest.bank.csv"), "2026-01-17\n").expect("write marker");

    let (_, staged) = upload(&tree, "bank.csv", STATEMENT.as_bytes().to_vec()).await;
    let id = staged["stageId"].as_str().expect("a stageId");

    let (status, body) = post(
        &tree,
        "/api/import/dry-run",
        dry_run_body(id, "import/bank.csv.rules"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["count"], json!(1), "only the 20th survives dedup");
    assert_eq!(
        body["skipped"],
        json!({"olderThan": "2026-01-17", "count": 2}),
        "the two dropped rows must be reported, not silently lost"
    );

    // With no dedup state there is nothing that could have been dropped.
    std::fs::remove_file(tree.path("import/.latest.bank.csv")).expect("remove marker");
    let (_, body) = post(
        &tree,
        "/api/import/dry-run",
        dry_run_body(id, "import/bank.csv.rules"),
    )
    .await;
    assert_eq!(body["count"], json!(3));
    assert_eq!(body["skipped"], json!(null));
}

/// A statement whose newest date carries **two** rows, so `.latest.NAME` is a
/// multi-line file rather than a single date.
const SAME_DAY_STATEMENT: &str = "Date,Description,Withdrawal,Deposit\n\
                                  01/15/2026,ACME PAYROLL,,3000.00\n\
                                  01/20/2026,LANDLORD LLC,1850.00,\n\
                                  01/20/2026,PEETS,3.25,\n\
                                  01/22/2026,STARBUCKS,6.45,\n";

/// **`.latest.NAME` holds one line per already-imported record on its date, and
/// the repeat COUNT decides which rows are new.**
///
/// This is the regression test for the whole class. `hledger import --catchup`
/// writes the newest date *repeated once per record sharing it* — verified
/// against hledger 1.52 — so a `.latest` this module truncates, drops or
/// rewrites does not merely lose precision: it re-proposes a row that is already
/// in the journal. One repeat and two repeats of the same date must therefore
/// produce different answers, and the file must reach the run directory byte for
/// byte.
#[tokio::test]
async fn the_repeat_count_in_latest_decides_which_rows_are_new() {
    require_hledger!();
    let tree = Tree::with_rules();
    let (_, staged) = upload(&tree, "bank.csv", SAME_DAY_STATEMENT.as_bytes().to_vec()).await;
    let id = staged["stageId"].as_str().expect("a stageId").to_string();

    // One record on the 20th consumed: LANDLORD is spent, PEETS and STARBUCKS
    // are not.
    std::fs::write(tree.path("import/.latest.bank.csv"), "2026-01-20\n").expect("marker");
    let (status, one) = post(
        &tree,
        "/api/import/dry-run",
        dry_run_body(&id, "import/bank.csv.rules"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{one}");
    assert_eq!(one["count"], json!(2), "one repeat consumes one row: {one}");
    assert_eq!(
        one["skipped"],
        json!({"olderThan": "2026-01-20", "count": 2})
    );

    // Both records on the 20th consumed: only STARBUCKS is new. A `.latest`
    // whose repeats were lost would answer 2 here and duplicate PEETS.
    std::fs::write(
        tree.path("import/.latest.bank.csv"),
        "2026-01-20\n2026-01-20\n",
    )
    .expect("marker");
    let (status, two) = post(
        &tree,
        "/api/import/dry-run",
        dry_run_body(&id, "import/bank.csv.rules"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{two}");
    assert_eq!(
        two["count"],
        json!(1),
        "two repeats consume two rows: {two}"
    );
    assert_eq!(
        two["skipped"],
        json!({"olderThan": "2026-01-20", "count": 3})
    );
    let entries = as_text(&two["entries"]);
    assert!(
        !entries.contains("PEETS"),
        "the second row on the newest date is already imported: {entries}"
    );
}

/// **Rules that start using `dedup record` don't import the statement again.**
///
/// The first import after the change still goes by the `.latest` that is there,
/// as hledger's does, then leaves a `.seen` naming every row and no `.latest`.
#[tokio::test]
async fn a_change_from_latest_to_dedup_record_imports_only_the_new_rows() {
    let tree = Tree::with_rules();
    let rules = tree.path("import/bank.csv.rules");
    let mut text = std::fs::read_to_string(&rules).expect("rules");
    text.push_str("\ndedup record\n");
    std::fs::write(&rules, text).expect("rules saved");
    let marker = tree.path("import/.latest.bank.csv");
    std::fs::write(&marker, "2026-01-20\n").expect("marker");

    let staged = |tree| upload(tree, "bank.csv", SAME_DAY_STATEMENT.as_bytes().to_vec());
    let (_, body) = staged(&tree).await;
    let id = body["stageId"].as_str().expect("a stageId").to_string();
    let request = dry_run_body(&id, "import/bank.csv.rules");
    let (status, preview) = post(&tree, "/api/import/dry-run", request.clone()).await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    assert_eq!(preview["count"], json!(2), "{preview}");
    assert!(marker.is_file(), "a preview changes no state");

    let mut commit = request;
    commit["writeAssertion"] = json!(false);
    let (status, response) = post(&tree, "/api/import/commit", commit).await;
    assert_eq!(status, StatusCode::OK, "{response}");
    assert_eq!(response["imported"], json!(2), "{response}");
    assert!(!marker.exists(), "nothing reads .latest any more");
    let seen = std::fs::read_to_string(tree.path("import/.seen.bank.csv")).expect(".seen");
    assert_eq!(seen.lines().count(), 4, "every row read: {seen}");

    let (_, body) = staged(&tree).await;
    let id = body["stageId"].as_str().expect("a stageId").to_string();
    let request = dry_run_body(&id, "import/bank.csv.rules");
    let (_, again) = post(&tree, "/api/import/dry-run", request).await;
    assert_eq!(again["count"], json!(0), "{again}");
}

/// **A line in the import state that hledger can't read stops the import**, as
/// it stops hledger's: passing it over would import its row again. The message
/// names the file and the line, and the file stays as it was.
#[tokio::test]
async fn a_broken_line_in_the_import_state_stops_the_import() {
    for (dedup, file, text, line) in [
        (
            "dedup record",
            ".seen.bank.csv",
            "2026-01-15 a1\nhello\n",
            "line 2",
        ),
        ("dedup date", ".latest.bank.csv", "2026-01-1\n", "line 1"),
    ] {
        let tree = Tree::with_rules();
        let rules = tree.path("import/bank.csv.rules");
        let mut rules_text = std::fs::read_to_string(&rules).expect("rules");
        rules_text.push_str(&format!("\n{dedup}\n"));
        std::fs::write(&rules, rules_text).expect("rules saved");
        std::fs::write(tree.path(&format!("import/{file}")), text).expect("state");
        let before = tree.snapshot();

        let (_, staged) = upload(&tree, "bank.csv", STATEMENT.as_bytes().to_vec()).await;
        let id = staged["stageId"].as_str().expect("a stageId").to_string();
        let request = dry_run_body(&id, "import/bank.csv.rules");
        let (status, body) = post(&tree, "/api/import/dry-run", request.clone()).await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        let message = as_text(&body);
        assert!(message.contains(file), "{message}");
        assert!(message.contains(line), "{message}");
        assert_no_absolute_path(&tree, &message, "a refused dry-run");

        let mut commit = request;
        commit["writeAssertion"] = json!(false);
        let (status, body) = post(&tree, "/api/import/commit", commit).await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert_eq!(
            changed(&before, &tree.snapshot()),
            Vec::<String>::new(),
            "nothing is written"
        );
    }
}

/// A statement whose **newest** date carries enough records that the `.latest`
/// hledger writes for it is over a kilobyte.
///
/// 95 same-day rows is not a stress test: it is one busy day on a business
/// account. hledger writes one 11-byte line per record, so the state file is
/// 1045 bytes — and the old 1024-byte cap in `stage.rs` dropped it silently.
fn a_busy_day(rows: usize) -> String {
    let busy: String = (0..rows)
        .map(|n| format!("01/20/2026,STARBUCKS,{}.45,\n", n + 1))
        .collect();
    format!("Date,Description,Withdrawal,Deposit\n01/15/2026,ACME PAYROLL,,3000.00\n{busy}")
}

/// **A `.latest` hledger itself wrote, re-read for the next import.**
///
/// The end-to-end shape of the bug the owner reported: commit a statement, let
/// hledger record its own dedup state, then drop the same statement again. The
/// second dry-run must find nothing new, and a statement with one extra row must
/// propose exactly that row. Both answered "everything is new" while `stage.rs`
/// refused to copy a state file larger than a kilobyte, which is what 94 records
/// sharing one date costs.
#[tokio::test]
async fn a_large_dedup_state_written_by_hledger_is_still_honoured() {
    require_hledger!();
    let tree = Tree::with_rules();
    let statement = a_busy_day(95);

    let (_, staged) = upload(&tree, "bank.csv", statement.as_bytes().to_vec()).await;
    let id = staged["stageId"].as_str().expect("a stageId").to_string();
    let mut request = dry_run_body(&id, "import/bank.csv.rules");
    request["writeAssertion"] = json!(false);
    let (status, response) = post(&tree, "/api/import/commit", request).await;
    assert_eq!(status, StatusCode::OK, "{response}");
    assert_eq!(response["imported"], json!(96), "{response}");

    // hledger's own state file, and it is over the old cap.
    let marker = std::fs::read_to_string(tree.path("import/.latest.bank.csv")).expect("marker");
    assert_eq!(marker.lines().count(), 95, "one line per same-date record");
    assert!(
        marker.len() > 1024,
        "the state file is {} bytes",
        marker.len()
    );

    // The same statement again. Every row is already in the journal.
    let (_, staged) = upload(&tree, "bank.csv", statement.as_bytes().to_vec()).await;
    let id = staged["stageId"].as_str().expect("a stageId").to_string();
    let (status, body) = post(
        &tree,
        "/api/import/dry-run",
        dry_run_body(&id, "import/bank.csv.rules"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["count"],
        json!(0),
        "every row is already imported: {}",
        as_text(&body["status"])
    );

    // And next month's download, which repeats the busy day and adds one row.
    let grown = format!("{statement}01/22/2026,PEETS,3.25,\n");
    let (_, staged) = upload(&tree, "bank.csv", grown.as_bytes().to_vec()).await;
    let id = staged["stageId"].as_str().expect("a stageId").to_string();
    let (status, body) = post(
        &tree,
        "/api/import/dry-run",
        dry_run_body(&id, "import/bank.csv.rules"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["count"], json!(1), "only the new row: {body}");
    assert!(as_text(&body["entries"]).contains("PEETS"), "{body}");
}

/// **Dedup state that is there and cannot be read stops the import.**
///
/// The failure it replaces was silent all the way down: the dry-run ran with no
/// `.latest` beside the CSV and called every row new, `skipped` had no marker to
/// report either, and the commit — which reads the real destination directory,
/// where the state file still is — imported what dedup left. hledger exits 0 at
/// every step, so the only thing that reached the user was a preview promising
/// rows the commit then did not write.
///
/// "There is no `.latest` at all" is emphatically **not** this case, and the
/// last leg of this test is that it stays quiet.
#[tokio::test]
async fn dedup_state_that_cannot_be_read_stops_the_import() {
    require_hledger!();
    let tree = Tree::with_rules();
    // Something that is not a regular file where the state file belongs.
    std::fs::create_dir(tree.path("import/.latest.bank.csv")).expect("not a regular file");
    let before = tree.snapshot();

    let (_, staged) = upload(&tree, "bank.csv", STATEMENT.as_bytes().to_vec()).await;
    let id = staged["stageId"].as_str().expect("a stageId").to_string();

    let (status, body) = post(
        &tree,
        "/api/import/dry-run",
        dry_run_body(&id, "import/bank.csv.rules"),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    let text = as_text(&body);
    assert!(text.contains(".latest.bank.csv"), "{text}");
    assert!(text.contains("not a regular file"), "{text}");
    assert!(text.contains("treat every row as new"), "{text}");
    assert_no_absolute_path(&tree, &text, "a refused dry-run");

    // And the commit refuses on its own terms, before anything is written.
    let mut request = dry_run_body(&id, "import/bank.csv.rules");
    request["writeAssertion"] = json!(false);
    let (status, response) = post(&tree, "/api/import/commit", request).await;
    assert_eq!(status, StatusCode::CONFLICT, "{response}");
    assert_eq!(
        changed(&before, &tree.snapshot()),
        Vec::<String>::new(),
        "a refused import writes nothing at all"
    );

    // With the obstruction gone the ordinary first import proceeds in silence:
    // no dedup state is not a problem to report.
    std::fs::remove_dir(tree.path("import/.latest.bank.csv")).expect("clear it");
    let (status, body) = post(
        &tree,
        "/api/import/dry-run",
        dry_run_body(&id, "import/bank.csv.rules"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["count"], json!(3), "{body}");
    assert_eq!(body["skipped"], json!(null), "nothing to report");
}

/// The reconciliation, computed by concatenation. A matching balance and a
/// mismatched one, so the difference is exercised in both directions.
#[tokio::test]
async fn the_statement_balance_is_reconciled_by_concatenation() {
    require_hledger!();
    let tree = Tree::with_rules();
    let (_, staged) = upload(&tree, "bank.csv", STATEMENT.as_bytes().to_vec()).await;
    let id = staged["stageId"].as_str().expect("a stageId");

    // $1000.00 + $3000.00 - $6.45 - $1850.00
    let mut body = dry_run_body(id, "import/bank.csv.rules");
    body["balance"] = json!("2143.55");
    body["balanceAccount"] = json!("assets:bank:checking");
    let (status, response) = post(&tree, "/api/import/dry-run", body.clone()).await;
    assert_eq!(status, StatusCode::OK, "{response}");
    assert_eq!(response["balance"]["computed"], json!("$2143.55"));
    assert_eq!(response["balance"]["matches"], json!(true));
    // ONE representation: the user typed `2143.55` and the reconciliation
    // reports all three amounts in the commodity hledger answered in, because
    // the two are shown side by side and `2143.55` beside `$2143.55` reads as a
    // mismatch when it is a match.
    assert_eq!(response["balance"]["statement"], json!("$2143.55"));
    assert_eq!(response["balance"]["difference"], json!("$0.00"));

    body["balance"] = json!("2000.00");
    let (_, response) = post(&tree, "/api/import/dry-run", body).await;
    assert_eq!(response["balance"]["matches"], json!(false));
    assert_eq!(response["balance"]["statement"], json!("$2000.00"));
    assert_eq!(response["balance"]["difference"], json!("$-143.55"));
}

// ===========================================================================
// commit
// ===========================================================================

/// **The headline acceptance criterion.** A commit writes the CSV and the
/// journal it was asked to, plus hledger's own dedup marker, and touches nothing
/// else on disk — proved by comparing the whole tree before and after.
#[tokio::test]
async fn a_commit_writes_one_csv_one_journal_and_nothing_else() {
    require_hledger!();
    let tree = Tree::with_rules();
    let before = tree.snapshot();

    let (_, staged) = upload(&tree, "bank.csv", STATEMENT.as_bytes().to_vec()).await;
    let id = staged["stageId"].as_str().expect("a stageId");

    let mut body = dry_run_body(id, "import/bank.csv.rules");
    body["writeAssertion"] = json!(false);
    let (status, response) = post(&tree, "/api/import/commit", body).await;
    assert_eq!(status, StatusCode::OK, "{response}");
    assert_eq!(response["csvWritten"], json!("import/bank.csv"));
    assert_eq!(response["journalWritten"], json!("main.journal"));
    assert_eq!(response["imported"], json!(3));
    assert_eq!(
        response["ordering"]["inOrder"],
        json!(true),
        "three ascending rows appended to a January opening are in order"
    );

    // Exactly three paths differ, and the third is hledger's dedup state — which
    // is the whole reason the CSV is written to its FINAL destination before the
    // import runs, so `.latest` lands next to the file hledger will consult next
    // time rather than in a temp directory about to be deleted.
    assert_eq!(
        changed(&before, &tree.snapshot()),
        vec![
            "import/.latest.bank.csv".to_string(),
            "import/bank.csv".to_string(),
            "main.journal".to_string(),
        ]
    );
    assert_eq!(
        std::fs::read_to_string(tree.path("import/.latest.bank.csv"))
            .expect("marker")
            .trim(),
        "2026-01-20",
        "the marker must sit beside the FINAL csv, keyed to its name"
    );

    // The bystanders are byte-identical, and the CSV is the converted statement.
    let after = tree.snapshot();
    assert_eq!(after["notes.txt"], before["notes.txt"]);
    assert_eq!(after["import/older.csv"], before["import/older.csv"]);
    assert_eq!(
        after["import/bank.csv.rules"],
        before["import/bank.csv.rules"]
    );
    assert_eq!(
        String::from_utf8_lossy(&after["import/bank.csv"]),
        STATEMENT
    );

    // The journal GREW; nothing that was in it was rewritten.
    let journal = String::from_utf8_lossy(&after["main.journal"]).into_owned();
    assert!(journal.starts_with(OPENING), "{journal}");
    assert!(journal.contains("2026-01-20 LANDLORD LLC"), "{journal}");
}

// ---------------------------------------------------------------------------
// `skip` — the rules file counts records in the DOWNLOAD, not in our CSV
// ---------------------------------------------------------------------------

/// The same three rows, as the bank actually ships them: a title line and an
/// account line above the header. Those two are what the user's `skip 3` counts,
/// and they are exactly what `convert` strips out from under it.
const PREAMBLE_STATEMENT: &str = "Acme Bank - transaction export\n\
                                  Account ending 7890, 2026-01-01 to 2026-01-31\n\
                                  Date,Description,Withdrawal,Deposit\n\
                                  01/15/2026,ACME PAYROLL,,3000.00\n\
                                  01/16/2026,STARBUCKS,6.45,\n\
                                  01/20/2026,LANDLORD LLC,1850.00,\n";

/// [`Tree::with_rules`], with the one number this section is about changed.
///
/// The rules file is the corpus's own correct one and stays correct — `skip 3`
/// is what its author would have written for [`PREAMBLE_STATEMENT`], because
/// hledger has no header concept and three records stand between the top of that
/// file and its first transaction.
fn preamble_tree() -> Tree {
    let tree = Tree::with_rules();
    let rules = std::fs::read_to_string(tree.path("import/bank.csv.rules"))
        .expect("read the rules file")
        .replace("skip 1", "skip 3");
    assert!(
        rules.contains("skip 3"),
        "the fixture must still carry the `skip` line this test rewrites"
    );
    std::fs::write(tree.path("import/bank.csv.rules"), rules).expect("write the rules file");
    tree
}

/// **The `skip` frame, end to end through the routes.** A statement with a
/// preamble, a rules file whose `skip` was written for that preamble, and every
/// number the screen shows equal to the number the download holds.
///
/// Left unaligned, the conversion moves the header to line 1 and the same
/// `skip 3` spends itself on the header and the first two transactions: one row
/// of three is imported, hledger exits **0**, and the count on screen is a wrong
/// answer presented as a right one. Nothing anywhere says so.
///
/// Three surfaces are asserted because the alignment has to reach all three
/// independently — the candidate card is scored against its own copy, the
/// dry-run against a materialised one, and the commit against the CSV written to
/// the user's own directory:
///
/// | Surface | Unaligned | Correct |
/// | --- | --- | --- |
/// | candidate `signals.txns` | 1 | 3 |
/// | dry-run `count` | 1 | 3 |
/// | commit `imported` | 1 | 3 |
#[tokio::test]
async fn a_rules_files_own_skip_still_counts_after_the_preamble_is_stripped() {
    require_hledger!();
    let tree = preamble_tree();

    let (status, staged) = upload(&tree, "bank.csv", PREAMBLE_STATEMENT.as_bytes().to_vec()).await;
    assert_eq!(status, StatusCode::OK, "{staged}");
    let id = staged["stageId"].as_str().expect("a stageId").to_string();

    // The preview is of the CANONICAL table — three rows, header extracted, no
    // padding — because the alignment belongs to the copy hledger reads and
    // must never reach the screen.
    assert_eq!(staged["preview"]["rowCount"], json!(3));
    assert_eq!(
        staged["preview"]["header"],
        json!(["Date", "Description", "Withdrawal", "Deposit"])
    );

    // Candidate scoring: each candidate is scored against a copy padded to ITS
    // own `skip`, so a correct rules file is not marked down for a frame
    // mismatch that is ours.
    let candidate = staged["candidates"]
        .as_array()
        .and_then(|list| list.first())
        .expect("the rules file must be offered as a candidate");
    assert_eq!(candidate["id"], json!("import/bank.csv.rules"));
    assert_eq!(
        candidate["signals"]["txns"],
        json!(3),
        "scoring must see the whole statement: {candidate}"
    );

    let (status, body) = post(
        &tree,
        "/api/import/dry-run",
        dry_run_body(&id, "import/bank.csv.rules"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["count"], json!(3), "{body}");
    let entries = body["entries"].as_str().expect("entries is a string");
    for payee in ["ACME PAYROLL", "STARBUCKS", "LANDLORD LLC"] {
        assert!(entries.contains(payee), "{payee} is missing from {entries}");
    }

    let mut request = dry_run_body(&id, "import/bank.csv.rules");
    request["writeAssertion"] = json!(false);
    let (status, response) = post(&tree, "/api/import/commit", request).await;
    assert_eq!(status, StatusCode::OK, "{response}");
    assert_eq!(response["imported"], json!(3), "{response}");

    let journal = std::fs::read_to_string(tree.path("main.journal")).expect("read the journal");
    for payee in ["ACME PAYROLL", "STARBUCKS", "LANDLORD LLC"] {
        assert!(journal.contains(payee), "{payee} is missing from {journal}");
    }

    // The CSV the user keeps carries the padding, and that is the point rather
    // than a leak: the two invocations above read THIS file (so hledger keys
    // `.latest` beside it), and so will the next import of it — from this screen
    // or from a terminal, with the same rules file and the same `skip 3`.
    let csv = std::fs::read_to_string(tree.path("import/bank.csv")).expect("read the written CSV");
    assert_eq!(
        csv,
        "\
,,,
,,,
Date,Description,Withdrawal,Deposit
01/15/2026,ACME PAYROLL,,3000.00
01/16/2026,STARBUCKS,6.45,
01/20/2026,LANDLORD LLC,1850.00,
"
    );
    assert_eq!(
        std::fs::read_to_string(tree.path("import/.latest.bank.csv"))
            .expect("marker")
            .trim(),
        "2026-01-20",
        "the dedup marker is still keyed to the file that was read"
    );
}

// ---------------------------------------------------------------------------
// Aliases — the preview and the write must agree
// ---------------------------------------------------------------------------

/// The alias corpus: a statement whose `Account` column holds bank-speak, and a
/// journal that declares the mapping for it.
///
/// `%account:cash` in the rules file is the point of the fixture — a PREFIX
/// alias has to rewrite the base and leave the `:cash` leaf alone, or every
/// account would need one alias per subaccount.
const ALIAS_STATEMENT: &str = "Date,Account,Description,Amount\n\
                               01/15/2026,PW Roth IRA - 3077,DIVIDEND REINVEST,120.00\n\
                               01/16/2026,PW Roth IRA - 3077,ADVISORY FEE,-18.75\n";

/// The account a bare import would produce, before any alias touches it.
const BANK_SPEAK: &str = "PW Roth IRA - 3077:cash";

/// The account the alias maps it to.
const MAPPED: &str = "assets:morganstanley:pw-roth-ira:cash";

/// A tree whose journal declares the alias, with the statement-account rules
/// file beside it.
fn alias_tree() -> Tree {
    let tree = Tree::bare();
    std::fs::write(
        tree.path("main.journal"),
        format!("alias PW Roth IRA - 3077 = assets:morganstanley:pw-roth-ira\n\n{OPENING}"),
    )
    .expect("write journal");
    std::fs::copy(
        fixtures_dir().join("import/match/statement-account.csv.rules"),
        tree.path("import/bank.csv.rules"),
    )
    .expect("copy the rules fixture");
    let state = open_journal(tree.path("main.journal")).expect("the scratch journal opens");
    Tree {
        dir: tree.dir,
        state,
    }
}

/// **The one that matters.** A journal `alias` is forwarded as `--alias`, and
/// the DRY RUN and the COMMIT produce the same account names.
///
/// A preview that disagreed with the write would be a lie told immediately
/// before the only irreversible step on this screen, and it is the exact failure
/// this whole feature could plausibly have: the two are separate hledger
/// invocations, so nothing but care keeps their arguments identical. (Care, and
/// the fact that `import_invocation` is one function with a `dry_run` flag —
/// but this asserts the behaviour rather than the implementation.)
///
/// It also pins the two hledger facts the design rests on, in one run: an alias
/// directive in the target journal does **not** reach the CSV by itself, and a
/// prefix alias leaves the `:cash` leaf intact.
#[tokio::test]
async fn a_dry_run_and_a_commit_agree_on_aliased_accounts() {
    require_hledger!();
    let tree = alias_tree();

    // The alias is advertised as in force before anything is dropped.
    let (_, capabilities) = get(&tree, "/api/import/capabilities").await;
    assert_eq!(capabilities["aliases"][0]["forwarded"], json!(true));
    assert_eq!(
        capabilities["aliases"][0]["replacement"],
        json!("assets:morganstanley:pw-roth-ira")
    );

    let (status, staged) = upload(&tree, "bank.csv", ALIAS_STATEMENT.as_bytes().to_vec()).await;
    assert_eq!(status, StatusCode::OK, "{staged}");
    let id = staged["stageId"].as_str().expect("a stageId").to_string();

    // The candidate sample already shows the MAPPED name, because `print` reads
    // the CSV and so gets the aliases too. A card advertising the bank's words
    // beside a preview showing ours would make the user guess which was true.
    let sample = staged["candidates"][0]["sample"].to_string();
    assert!(sample.contains(MAPPED), "{sample}");
    assert!(!sample.contains(BANK_SPEAK), "{sample}");

    // The dry run.
    let (status, preview) = post(
        &tree,
        "/api/import/dry-run",
        dry_run_body(&id, "import/bank.csv.rules"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    let entries = preview["entries"].as_str().expect("entries").to_string();
    assert!(entries.contains(MAPPED), "{entries}");
    assert!(
        !entries.contains(BANK_SPEAK),
        "the alias must have been applied: {entries}"
    );

    // …and it says so, measured rather than asserted: the same import run with
    // no `--alias` at all, diffed against this one.
    assert_eq!(preview["aliases"]["forwarded"], json!(1));
    assert_eq!(
        preview["aliases"]["renames"],
        json!([{"from": BANK_SPEAK, "to": MAPPED}]),
        "the rewrite must be visible BEFORE the user commits"
    );

    // The commit.
    let mut body = dry_run_body(&id, "import/bank.csv.rules");
    body["writeAssertion"] = json!(false);
    let (status, response) = post(&tree, "/api/import/commit", body).await;
    assert_eq!(status, StatusCode::OK, "{response}");
    assert_eq!(response["imported"], json!(2));

    // The proof: what was written is what was previewed.
    let journal = std::fs::read_to_string(tree.path("main.journal")).expect("journal");
    let written: Vec<&str> = journal
        .lines()
        .filter(|line| line.contains("PW Roth") || line.contains("morganstanley"))
        .collect();
    assert!(
        written.iter().any(|line| line.contains(MAPPED)),
        "the commit must write the MAPPED name: {journal}"
    );
    assert!(
        !journal.contains(&format!("    {BANK_SPEAK}")),
        "the commit must not write the bank's own words as an account: {journal}"
    );
    for line in entries.lines().filter(|line| line.contains(MAPPED)) {
        assert!(
            journal.contains(line.trim()),
            "the preview line {line:?} is not in the journal:\n{journal}"
        );
    }
    // And the prefix alias left the leaf alone, rather than swallowing it.
    assert!(journal.contains(":pw-roth-ira:cash"), "{journal}");
}

/// Without the forwarding this feature adds, the alias does nothing: hledger's
/// own `import` never applies a target journal's `alias` to the CSV it is
/// reading. Pinned directly, because the entire design rests on it and it is the
/// sort of thing a future hledger could change.
#[tokio::test]
async fn an_alias_directive_alone_does_not_reach_the_csv() {
    require_hledger!();
    let tree = alias_tree();
    let hledger = resolve_hledger();
    let output = hledger
        .invoke(["-f".as_ref(), tree.path("main.journal").as_os_str()])
        .args(["import", "--dry-run", "--rules"])
        .arg(tree.path("import/bank.csv.rules"))
        .arg({
            let csv = tree.path("import/bank.csv");
            std::fs::write(&csv, ALIAS_STATEMENT).expect("write csv");
            csv
        })
        .run()
        .expect("hledger runs");
    let proposed = output.stdout_lossy();
    assert!(
        proposed.contains(BANK_SPEAK),
        "hledger must still propose the UNMAPPED account, or this feature is unnecessary:\n\
         {proposed}"
    );
    assert!(!proposed.contains(MAPPED), "{proposed}");
}

/// An `end aliases` is a written instruction about where a mapping stops, and
/// `--alias` is global — so the alias is listed, and deliberately not used.
#[tokio::test]
async fn a_scoped_alias_is_not_forwarded_to_the_import() {
    require_hledger!();
    let tree = alias_tree();
    std::fs::write(
        tree.path("main.journal"),
        format!(
            "alias PW Roth IRA - 3077 = assets:morganstanley:pw-roth-ira\nend aliases\n\n{OPENING}"
        ),
    )
    .expect("write journal");
    let tree = Tree {
        state: open_journal(tree.path("main.journal")).expect("journal opens"),
        dir: tree.dir,
    };

    let (_, staged) = upload(&tree, "bank.csv", ALIAS_STATEMENT.as_bytes().to_vec()).await;
    let id = staged["stageId"].as_str().expect("a stageId").to_string();
    let (status, preview) = post(
        &tree,
        "/api/import/dry-run",
        dry_run_body(&id, "import/bank.csv.rules"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    let entries = preview["entries"].as_str().expect("entries");
    assert!(entries.contains(BANK_SPEAK), "{entries}");
    assert_eq!(
        preview["aliases"],
        json!(null),
        "no alias is in force, so there is nothing to report and no second run to make it with"
    );
}

/// A statement balance, when asked for, is written in the `hledger close
/// --assert` shape — and only after hledger itself has agreed it holds. A
/// balance that does not reconcile is refused rather than cemented into the
/// journal as a line every later `hledger check` would fail on.
#[tokio::test]
async fn a_requested_assertion_is_verified_before_it_is_written() {
    require_hledger!();
    let tree = Tree::with_rules();
    let (_, staged) = upload(&tree, "bank.csv", STATEMENT.as_bytes().to_vec()).await;
    let id = staged["stageId"].as_str().expect("a stageId");

    let mut body = dry_run_body(id, "import/bank.csv.rules");
    body["writeAssertion"] = json!(true);
    body["balance"] = json!("$2143.55");
    body["balanceAccount"] = json!("assets:bank:checking");
    let (status, response) = post(&tree, "/api/import/commit", body).await;
    assert_eq!(status, StatusCode::OK, "{response}");

    let journal = std::fs::read_to_string(tree.path("main.journal")).expect("journal");
    assert!(
        journal.contains(
            "2026-01-20 * Statement balance  ; assert:, reconciled:2026-01-20, statement:2143.55\n    \
             assets:bank:checking  $0.00  = $2143.55"
        ),
        "{journal}"
    );
    assert_checks(&tree, "an asserted journal");

    // A second import with a wrong balance is refused, and — because the
    // assertion is verified BEFORE the import is applied — nothing at all was
    // written, not even the CSV.
    let tree = Tree::with_rules();
    let before = tree.snapshot();
    let (_, staged) = upload(&tree, "bank.csv", STATEMENT.as_bytes().to_vec()).await;
    let id = staged["stageId"].as_str().expect("a stageId");
    let mut body = dry_run_body(id, "import/bank.csv.rules");
    body["writeAssertion"] = json!(true);
    body["balance"] = json!("$9999.99");
    body["balanceAccount"] = json!("assets:bank:checking");
    let (status, response) = post(&tree, "/api/import/commit", body).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{response}");
    let text = as_text(&response);
    assert!(text.contains("does not match"), "{text}");
    assert_no_absolute_path(&tree, &text, "a refused assertion");
    assert_eq!(
        changed(&before, &tree.snapshot()),
        Vec::<String>::new(),
        "a balance that does not hold refuses the WHOLE commit: no CSV, no import, no assertion"
    );
}

/// Refuse `account` in a dry run and an asserting commit alike, writing
/// nothing, and return what was said.
async fn refused_balance_account(tree: &Tree, account: &str) -> String {
    let before = tree.snapshot();
    let (_, staged) = upload(tree, "bank.csv", STATEMENT.as_bytes().to_vec()).await;
    let id = staged["stageId"].as_str().expect("a stageId");
    let mut body = dry_run_body(id, "import/bank.csv.rules");
    body["balance"] = json!("$2143.55");
    body["balanceAccount"] = json!(account);
    let (status, preview) = post(tree, "/api/import/dry-run", body.clone()).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{account}: {preview}");
    body["writeAssertion"] = json!(true);
    let (status, commit) = post(tree, "/api/import/commit", body).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{account}: {commit}");
    assert_eq!(as_text(&preview), as_text(&commit));
    assert_eq!(changed(&before, &tree.snapshot()), Vec::<String>::new());
    as_text(&commit)
}

/// The computed balance a dry run reports for `account`.
async fn computed_balance(tree: &Tree, account: &str) -> Value {
    let (_, staged) = upload(tree, "bank.csv", STATEMENT.as_bytes().to_vec()).await;
    let id = staged["stageId"].as_str().expect("a stageId");
    let mut body = dry_run_body(id, "import/bank.csv.rules");
    body["balance"] = json!("$1.00");
    body["balanceAccount"] = json!(account);
    let (status, response) = post(tree, "/api/import/dry-run", body).await;
    assert_eq!(status, StatusCode::OK, "{account}: {response}");
    response["balance"]["computed"].clone()
}

/// An account the books don't have is refused by name, not read as a zero
/// balance, on whichever engine answers.
async fn unknown_balance_accounts_are_refused(tree: &Tree) {
    let mut journal = std::fs::read_to_string(tree.path("main.journal")).expect("journal");
    journal.push_str(
        "\naccount assets:unused\n\n\
         2026-01-02 in\n    assets:spent  $5\n    equity:opening\n\n\
         2026-01-03 out\n    assets:spent  $-5\n    equity:opening\n",
    );
    std::fs::write(tree.path("main.journal"), journal).expect("journal");

    for (typed, hint) in [
        ("checking", "did you mean assets:bank:checking?"),
        ("Assets:Bank:Checking", "did you mean assets:bank:checking?"),
        ("assets:bank", "did you mean assets:bank:checking?"),
    ] {
        let said = refused_balance_account(tree, typed).await;
        assert!(
            said.contains(typed) && said.contains(hint),
            "{typed}: {said}"
        );
    }
    // Nothing like it, or more than one: no guess.
    for typed in ["assets:nowhere", "assets"] {
        let said = refused_balance_account(tree, typed).await;
        assert!(
            said.contains(typed) && !said.contains("did you mean"),
            "{said}"
        );
    }
    // Declared and never posted to, posted to and back at zero, and posted to
    // only by this import: all in the books.
    assert_eq!(
        computed_balance(tree, "assets:unused").await,
        json!("$0.00")
    );
    assert_eq!(computed_balance(tree, "assets:spent").await, json!("$0.00"));
    let added = computed_balance(tree, "income:salary").await;
    assert_eq!(added, json!("$-3000.00"));
}

#[tokio::test]
async fn an_unknown_statement_account_is_refused_by_name() {
    unknown_balance_accounts_are_refused(&Tree::with_rules()).await;
}

#[tokio::test]
async fn an_unknown_statement_account_is_refused_by_name_on_hledger() {
    require_hledger!();
    let config = TempDir::new().expect("config folder");
    prefer_hledger(config.path());
    let mut tree = Tree::with_rules();
    tree.state = tree.state.with_app_dirs(ledgeline::AppDirs {
        config_dir: Some(config.path().to_path_buf()),
        hledger_conf: ledgeline_core::hledger_conf::UserConfDirs::default(),
        ..ledgeline::AppDirs::from_env()
    });
    assert_eq!(
        ledgeline_core::import::ImportHost::engine_preference(&tree.state),
        ledgeline_core::import::engine::EnginePreference::Hledger
    );
    unknown_balance_accounts_are_refused(&tree).await;
}

/// **The regression for fact 4 arriving in our own output.**
///
/// The balance field's placeholder is `2945.05` and an OFX `LEDGERBAL` is a bare
/// decimal, so a statement balance with no currency symbol is the *normal* input,
/// not the exotic one. Written through verbatim it produces:
///
/// ```text
///     assets:bank:checking               0 = 2143.55
/// ```
///
/// which does not assert 2143.55 dollars. An amount with no commodity is an
/// amount in the **empty** commodity, so hledger computes 0 for it and the
/// assertion fails — first on the import that wrote it, and then on every
/// `hledger check` the user runs afterwards, in a file they did not write that
/// line into.
///
/// So the commodity is taken from the balance hledger itself computed for that
/// account, and this test asserts both halves: the written text carries it, and
/// `hledger check` over the resulting journal **passes**. The second half is the
/// one that cannot be faked — it is hledger's own verdict on our output.
#[tokio::test]
async fn a_bare_statement_balance_is_asserted_in_the_journals_own_commodity() {
    require_hledger!();
    let tree = Tree::with_rules();
    let (_, staged) = upload(&tree, "bank.csv", STATEMENT.as_bytes().to_vec()).await;
    let id = staged["stageId"].as_str().expect("a stageId");

    // No `$`, exactly as a user types it and exactly as OFX volunteers it.
    let mut body = dry_run_body(id, "import/bank.csv.rules");
    body["balance"] = json!("2143.55");
    body["balanceAccount"] = json!("assets:bank:checking");

    // The reconciliation reports ONE representation, so the number the screen
    // shows beside hledger's is comparable with it — and is the number that
    // ends up in the file.
    let (_, response) = post(&tree, "/api/import/dry-run", body.clone()).await;
    let balance = &response["balance"];
    assert_eq!(balance["statement"], json!("$2143.55"), "{balance}");
    assert_eq!(balance["computed"], json!("$2143.55"), "{balance}");
    assert_eq!(balance["matches"], json!(true), "{balance}");
    assert_eq!(balance["difference"], json!("$0.00"), "{balance}");

    body["writeAssertion"] = json!(true);
    let (status, response) = post(&tree, "/api/import/commit", body).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "a bare balance is the ordinary case and must not fail: {response}"
    );

    let journal = std::fs::read_to_string(tree.path("main.journal")).expect("journal");
    assert!(
        journal.contains("assets:bank:checking  $0.00  = $2143.55"),
        "the assertion must carry the journal's commodity on BOTH amounts: {journal}"
    );
    assert!(
        !journal.contains("= 2143.55"),
        "a bare asserted amount is the bug: {journal}"
    );

    // hledger's own verdict on what we wrote. Before the fix this failed with
    // `In commodity "" ... the asserted balance is: 2143.55 but the calculated
    // balance is: 0`.
    assert_checks(&tree, "a journal asserted from a bare balance");
}

/// `hledger -f JOURNAL check` over the scratch tree, asserting it passes.
fn assert_checks(tree: &Tree, what: &str) {
    let hledger = resolve_hledger();
    let journal = tree.path("main.journal");
    let output = hledger
        .invoke(["-f".as_ref(), journal.as_os_str()])
        .arg("check")
        .run()
        .expect("hledger runs");
    assert!(
        output.success(),
        "{what} must pass `hledger check`; hledger said:\n{}",
        output.stderr_lossy()
    );
}

// ===========================================================================
// The statement balance, by the rule the Reconcile page goes by
// ===========================================================================

/// [`OPENING`] marked as seen by the bank, and a check that isn't.
const WITH_A_CHECK: &str = "2026-01-01 * opening balances\n\
                            \x20   assets:bank:checking   $1000.00\n\
                            \x20   equity:opening\n\n\
                            2026-01-10 City Water\n\
                            \x20   expenses:water           $50.00\n\
                            \x20   assets:bank:checking    $-50.00\n";

/// [`Tree::with_rules`] over `journal`.
fn tree_of(journal: &str) -> Tree {
    let tree = Tree::with_rules();
    std::fs::write(tree.path("main.journal"), journal).expect("write the journal");
    Tree {
        state: open_journal(tree.path("main.journal")).expect("reopens"),
        dir: tree.dir,
    }
}

/// The body that imports [`STATEMENT`] with `balance` for checking.
async fn with_balance(tree: &Tree, balance: &str) -> Value {
    let (_, staged) = upload(tree, "bank.csv", STATEMENT.as_bytes().to_vec()).await;
    let id = staged["stageId"].as_str().expect("a stageId");
    let mut body = dry_run_body(id, "import/bank.csv.rules");
    body["balance"] = json!(balance);
    body["balanceAccount"] = json!("assets:bank:checking");
    body
}

/// What a dry run of `body` says of its balance.
async fn balance_of_dry_run(tree: &Tree, body: &Value) -> Value {
    let (status, response) = post(tree, "/api/import/dry-run", body.clone()).await;
    assert_eq!(status, StatusCode::OK, "{response}");
    response["balance"].clone()
}

/// Commit `body` with its balance recorded, and the journal it leaves.
async fn recorded(tree: &Tree, body: &Value) -> String {
    let mut body = body.clone();
    body["writeAssertion"] = json!(true);
    let (status, response) = post(tree, "/api/import/commit", body).await;
    assert_eq!(status, StatusCode::OK, "{response}");
    std::fs::read_to_string(tree.path("main.journal")).expect("the journal")
}

/// Both hledgers accept `journal`: `hledger1` too, when there is one.
fn both_accept(journal: &str, what: &str) {
    if std::env::var_os(IMPORT_CHECK).is_none() {
        return;
    }
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join("main.journal");
    std::fs::write(&path, journal).expect("write");
    for hledger in ["hledger", "hledger1"] {
        match std::process::Command::new(hledger)
            .args(["--no-conf", "-f"])
            .arg(&path)
            .arg("check")
            .output()
        {
            Ok(output) => assert!(
                output.status.success(),
                "{hledger}, {what}: {}\n{journal}",
                String::from_utf8_lossy(&output.stderr)
            ),
            Err(error) if hledger == "hledger1" => eprintln!("no hledger1 here: {error}"),
            Err(error) => panic!("{hledger}: {error}"),
        }
    }
}

/// A check the bank hasn't seen is in the books and not in the statement. The
/// balance still matches, the preview names the check, and what is written is
/// true in hledger both before and after the check clears.
#[tokio::test]
async fn an_uncashed_check_leaves_a_right_statement_right() {
    let tree = tree_of(WITH_A_CHECK);
    let body = with_balance(&tree, "2143.55").await;

    let balance = balance_of_dry_run(&tree, &body).await;
    assert_eq!(balance["matches"], json!(true), "{balance}");
    assert_eq!(balance["computed"], json!("$2143.55"), "{balance}");
    assert_eq!(balance["difference"], json!("$0.00"), "{balance}");
    assert_eq!(balance["date"], json!("2026-01-20"), "{balance}");
    let note = as_text(&balance["note"]);
    assert!(
        note.contains("“City Water” on Jan 10, 2026 hasn't reached the bank yet"),
        "{note}"
    );

    let journal = recorded(&tree, &body).await;
    assert!(
        journal.contains("assets:bank:checking    $-50.00  ; outstanding:2026-01-20"),
        "{journal}"
    );
    assert!(
        journal.contains(
            "2026-01-20 * Statement balance  ; assert:, reconciled:2026-01-20, statement:2143.55"
        ),
        "{journal}"
    );
    // The books' own balance, which is what hledger adds up to.
    assert!(journal.contains("= $2093.55"), "{journal}");
    both_accept(&journal, "with the check outstanding");

    // The bank pays it in February.
    let cleared = format!(
        "{}\n2026-02-28 * Statement balance  ; assert:, reconciled:2026-02-28, statement:2093.55\n    \
         assets:bank:checking  $0.00 = $2093.55\n",
        journal.replace("outstanding:2026-01-20", "reconciled:2026-02-28")
    );
    both_accept(&cleared, "with the check cleared");
    let read = ledgeline_core::parse_journal(&cleared, "main.journal").expect("parses");
    let checkpoints = ledgeline_core::reconcile::Checkpoints::find(&read);
    assert_eq!(checkpoints.all().len(), 2);
    for checkpoint in checkpoints.all() {
        assert_eq!(
            checkpoints.statement_total(&read, checkpoint).ok(),
            checkpoint.statement,
            "{checkpoint:?}"
        );
    }
}

/// An entry already tagged as waiting stays out of the balance by its tag.
#[tokio::test]
async fn an_entry_already_outstanding_stays_out_of_the_balance() {
    let tree = tree_of(&format!(
        "{}\n2026-01-12 * Statement balance  ; assert:, reconciled:2026-01-12, statement:1000.00\n    \
         assets:bank:checking  $0.00 = $950.00\n",
        WITH_A_CHECK.replace("$-50.00\n", "$-50.00  ; outstanding:2026-01-12\n")
    ));
    let body = with_balance(&tree, "2143.55").await;
    let balance = balance_of_dry_run(&tree, &body).await;
    assert_eq!(balance["matches"], json!(true), "{balance}");
    let journal = recorded(&tree, &body).await;
    assert!(journal.contains("; outstanding:2026-01-12"), "{journal}");
    assert!(journal.contains("statement:2143.55"), "{journal}");
    assert!(journal.contains("= $2093.55"), "{journal}");
    both_accept(&journal, "a second statement");
}

/// The balance is the account's on the statement's day. What the books hold
/// after it is no part of it, wherever in the file it is.
#[tokio::test]
async fn the_balance_is_reckoned_on_the_statements_own_day() {
    let later = "\n2026-01-28 * RENT\n    expenses:rent  $700.00\n    assets:bank:checking\n";
    let tree = tree_of(&format!("{OPENING}{later}"));
    let mut body = with_balance(&tree, "2143.55").await;
    // The newest day in the file, when nothing says otherwise.
    let balance = balance_of_dry_run(&tree, &body).await;
    assert_eq!(balance["date"], json!("2026-01-20"), "{balance}");
    assert_eq!(balance["matches"], json!(true), "{balance}");

    body["balanceDate"] = json!("2026-01-31");
    body["balance"] = json!("1443.55");
    let balance = balance_of_dry_run(&tree, &body).await;
    assert_eq!(balance["date"], json!("2026-01-31"), "{balance}");
    assert_eq!(balance["matches"], json!(true), "{balance}");
    let journal = recorded(&tree, &body).await;
    assert!(journal.contains("reconciled:2026-01-31"), "{journal}");
    both_accept(&journal, "dated by the statement");

    body["balanceDate"] = json!("the last day");
    let (status, response) = post(&tree, "/api/import/dry-run", body).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{response}");
}

/// The same file again finds its statement recorded, and adds nothing.
#[tokio::test]
async fn a_statement_is_recorded_once() {
    let tree = tree_of(OPENING);
    let body = with_balance(&tree, "2143.55").await;
    let once = recorded(&tree, &body).await;
    let body = with_balance(&tree, "2143.55").await;
    let balance = balance_of_dry_run(&tree, &body).await;
    assert_eq!(balance["matches"], json!(true), "{balance}");
    assert!(
        as_text(&balance["note"]).contains("already recorded"),
        "{balance}"
    );
    assert_eq!(recorded(&tree, &body).await, once);
}

/// Off by one entry that isn't marked either way: which it is can't be known,
/// so it isn't left out, and the preview asks about it by name.
#[tokio::test]
async fn an_unmarked_entry_is_asked_about_and_not_left_out() {
    let tree = tree_of(&WITH_A_CHECK.replace("2026-01-01 *", "2026-01-01"));
    let mut body = with_balance(&tree, "2143.55").await;
    let balance = balance_of_dry_run(&tree, &body).await;
    assert_eq!(balance["matches"], json!(false), "{balance}");
    assert_eq!(balance["difference"], json!("$50.00"), "{balance}");
    let note = as_text(&balance["note"]);
    assert!(
        note.contains(
            "Is “City Water” on January 10, 2026, for $-50.00, really on your statement?"
        ),
        "{note}"
    );

    let before = tree.snapshot();
    body["writeAssertion"] = json!(true);
    let (status, response) = post(&tree, "/api/import/commit", body).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{response}");
    assert_eq!(changed(&before, &tree.snapshot()), Vec::<String>::new());
}

/// Entered by hand and then imported is one payment twice, not one the bank
/// hasn't seen.
#[tokio::test]
async fn an_entry_the_statement_repeats_is_not_called_outstanding() {
    let twice = "\n2026-01-16 STARBUCKS\n    expenses:coffee  $6.45\n    assets:bank:checking\n";
    let tree = tree_of(&format!(
        "{}{twice}",
        OPENING.replace("2026-01-01 ", "2026-01-01 * ")
    ));
    let body = with_balance(&tree, "2143.55").await;
    let balance = balance_of_dry_run(&tree, &body).await;
    assert_eq!(balance["matches"], json!(false), "{balance}");
    assert!(
        as_text(&balance["note"]).contains("Was it entered twice?"),
        "{balance}"
    );
}

/// A month that is reconciled past the statement's day keeps its record.
#[tokio::test]
async fn a_statement_before_the_newest_one_is_checked_and_not_recorded() {
    let tree = tree_of(&format!(
        "{OPENING}\n2026-01-31 * Statement balance  ; assert:, reconciled:2026-01-31, \
         statement:2143.55\n    assets:bank:checking  $0.00  = $2143.55\n"
    ));
    let body = with_balance(&tree, "2143.55").await;
    let balance = balance_of_dry_run(&tree, &body).await;
    assert_eq!(balance["matches"], json!(true), "{balance}");
    assert!(
        as_text(&balance["note"]).contains("already reconciled through Jan 31, 2026"),
        "{balance}"
    );
    let journal = recorded(&tree, &body).await;
    assert_eq!(journal.matches("Statement balance").count(), 1, "{journal}");
    // It was off without them, so they are what was on it.
    assert!(!journal.contains("outstanding"), "{journal}");
    assert!(journal.contains("$0.00  = $2143.55\n"), "{journal}");
    both_accept(&journal, "a statement filled in behind another");
}

/// A subaccount's money is the bank's too, or it isn't: the balance is checked
/// with it, and then without. The name is an account's and never a pattern.
#[tokio::test]
async fn the_balance_is_tried_with_subaccounts_and_without() {
    let split = "2026-01-01 a\n    assets:bank:checking  $1000.00\n    equity:opening\n\n\
                 2026-01-02 b\n    assets:bank:checking:holiday  $300.00\n    equity:opening\n";
    for (typed, entry) in [
        ("2443.55", "$0.00  =* $2443.55"),
        ("2143.55", "$0.00  = $2143.55"),
    ] {
        let tree = tree_of(split);
        let body = with_balance(&tree, typed).await;
        let balance = balance_of_dry_run(&tree, &body).await;
        assert_eq!(balance["matches"], json!(true), "{typed}: {balance}");
        let journal = recorded(&tree, &body).await;
        assert!(journal.contains(entry), "{typed}: {journal}");
        both_accept(&journal, typed);
    }

    let odd = "assets:Co-op & Sons (#1) [a+b]";
    let tree = tree_of(&format!(
        "{OPENING}\n2026-01-03 c\n    {odd}  $7.00\n    equity:opening\n"
    ));
    let mut body = with_balance(&tree, "7.00").await;
    body["balanceAccount"] = json!(odd);
    let balance = balance_of_dry_run(&tree, &body).await;
    assert_eq!(balance["computed"], json!("$7.00"), "{balance}");
}

/// The books' figure and the amounts in the note are in one sign, on a card too.
#[tokio::test]
async fn a_cards_note_has_the_sign_of_the_figures_beside_it() {
    let tree = tree_of(&format!(
        "{OPENING}\n2026-01-02 Owed\n    liabilities:visa  $-100.00\n    equity:opening\n\n\
         2026-01-10 Bookshop\n    expenses:books  $20.00\n    liabilities:visa\n"
    ));
    let mut body = with_balance(&tree, "-100.00").await;
    body["balanceAccount"] = json!("liabilities:visa");
    let balance = balance_of_dry_run(&tree, &body).await;
    assert_eq!(balance["computed"], json!("$-120.00"), "{balance}");
    assert!(
        as_text(&balance["note"]).contains("“Bookshop” on January 10, 2026, for $-20.00,"),
        "{balance}"
    );
}

/// An account that only has subaccounts holds what they hold.
#[tokio::test]
async fn a_parent_account_holds_what_its_subaccounts_do() {
    let closed = format!(
        "{OPENING}\n2026-01-12 * Statement balance  ; assert:, reconciled:2026-01-12, \
         statement:1000.00\n    assets:bank:checking  $0.00 = $1000.00\n"
    );
    for (books, note) in [
        (OPENING, None),
        (
            closed.as_str(),
            Some("The balance can't be recorded: checking has statements of its own."),
        ),
    ] {
        let tree = tree_of(&format!("account assets:bank\n\n{books}"));
        for (typed, matches) in [("0.00", false), ("5.00", false), ("2143.55", true)] {
            let mut body = with_balance(&tree, typed).await;
            body["balanceAccount"] = json!("assets:bank");
            let balance = balance_of_dry_run(&tree, &body).await;
            assert_eq!(
                balance["computed"],
                json!("$2143.55"),
                "{typed}: {balance}\n{books}"
            );
            assert_eq!(balance["matches"], json!(matches), "{typed}: {balance}");
            if let (Some(note), true) = (note, matches) {
                assert_eq!(balance["note"], json!(note), "{balance}");
            }
        }
    }
}

/// An entry marked as waiting that the statement only adds up with is named
/// before it is recorded as on it.
#[tokio::test]
async fn a_waiting_entry_the_statement_includes_is_named() {
    let waiting = WITH_A_CHECK
        .replace("2026-01-10 City", "2026-01-10 * City")
        .replace("$-50.00\n", "$-50.00  ; outstanding:\n");
    let tree = tree_of(&format!(
        "{waiting}\n2026-01-05 * Statement balance  ; assert:, reconciled:2026-01-05, \
         statement:1000.00\n    assets:bank:checking  $0.00 = $1000.00\n"
    ));
    let body = with_balance(&tree, "2093.55").await;
    let balance = balance_of_dry_run(&tree, &body).await;
    assert_eq!(balance["matches"], json!(true), "{balance}");
    assert_eq!(
        balance["note"],
        json!(
            "“City Water” on Jan 10, 2026 is marked outstanding, but your statement only adds up \
             with it. Recording the balance marks it as on this statement."
        )
    );
    let journal = recorded(&tree, &body).await;
    assert!(journal.contains("; reconciled:2026-01-20"), "{journal}");
}

/// A mistyped year would close every month until then.
#[tokio::test]
async fn a_statement_of_a_day_to_come_is_refused() {
    let tree = tree_of(OPENING);
    let mut body = with_balance(&tree, "2143.55").await;
    body["balanceDate"] = json!("2062-01-20");
    let before = tree.snapshot();
    for route in ["/api/import/dry-run", "/api/import/commit"] {
        let mut body = body.clone();
        if route.ends_with("commit") {
            body["writeAssertion"] = json!(true);
        }
        let (status, response) = post(&tree, route, body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{response}");
        assert!(
            as_text(&response).contains("Jan 20, 2062 hasn't come yet"),
            "{response}"
        );
    }
    assert_eq!(changed(&before, &tree.snapshot()), Vec::<String>::new());
}

/// Nobody gave a day, so a row the bank dated ahead, or an entry scheduled in
/// the journal, says nothing about the statement's.
#[tokio::test]
async fn an_entry_dated_ahead_is_not_the_day_of_the_statement() {
    let scheduled = "\n2062-02-01 Rent\n    expenses:rent  $5.00\n    assets:bank:checking\n";
    let tree = tree_of(&format!("{OPENING}{scheduled}"));
    let ahead = format!("{STATEMENT}01/20/2062,SCHEDULED PAYMENT,9.00,\n");
    for (rows, date, balance) in [
        (ahead.as_str(), "2026-01-20", "2143.55"),
        (
            "Date,Description,Withdrawal,Deposit\n",
            "2026-01-01",
            "1000.00",
        ),
    ] {
        let (_, staged) = upload(&tree, "bank.csv", rows.as_bytes().to_vec()).await;
        let id = staged["stageId"].as_str().expect("a stageId");
        let mut body = dry_run_body(id, "import/bank.csv.rules");
        body["balance"] = json!(balance);
        body["balanceAccount"] = json!("assets:bank:checking");
        let found = balance_of_dry_run(&tree, &body).await;
        assert_eq!(found["date"], json!(date), "{found}");
        assert_eq!(found["matches"], json!(true), "{found}");
    }
}

/// An OFX statement says what day its balance is of.
#[tokio::test]
async fn an_ofx_statement_is_checked_on_its_own_day() {
    let tree = tree_of(OPENING);
    let ofx = std::fs::read(fixtures_dir().join("import/ofx/balances.ofx")).expect("fixture");
    let (_, staged) = upload(&tree, "statement.ofx", ofx).await;
    let id = staged["stageId"].as_str().expect("a stageId");
    let as_of = staged["statement"]["balanceAsOf"].clone();
    assert!(as_of.is_string(), "{staged}");
    std::fs::write(
        tree.path("import/statement.csv.rules"),
        "skip 1\nfields date, amount, description\ncurrency $\naccount1 assets:bank:checking\n",
    )
    .expect("write rules");
    let mut body = dry_run_body(id, "import/statement.csv.rules");
    body["balance"] = staged["statement"]["ledgerBalance"].clone();
    body["balanceAccount"] = json!("assets:bank:checking");
    let (_, response) = post(&tree, "/api/import/dry-run", body).await;
    assert_eq!(response["balance"]["date"], as_of, "{response}");
}

// ===========================================================================
// Split layouts — the file we WRITE is not the file we RECKON AGAINST
// ===========================================================================
//
// `fixtures/import/layouts/split-year-assert/` is `main.journal` including
// `2025/2025.journal` and then `2026/2026.journal`, where the 2026 file opens
// with a start-of-year assertion carrying 2025's closing balance. The tree
// passes `hledger check`; the 2026 file, read alone, cannot — the balance it
// asserts accumulates through a file hledger was never asked to open.
//
// Two bugs lived there, and the second is the worse one:
//
//  1. `hledger import -f 2026/2026.journal` aborted on that assertion, so the
//     import failed outright on a correct journal.
//  2. the balance verification reckoned against the TARGET, so it answered with
//     the fragment's balance and told a user whose statement was right that it
//     was wrong — a silent wrong answer, and one that also refused a correct
//     statement balance through the assertion pre-flight.

/// The checking balance of the committed tree, through the root.
/// `$1,000.00 - $100.00 - $5.00`.
const TREE_BALANCE: &str = "$895.00";

/// The same account in `2026/2026.journal` read **alone**: the start-of-year
/// assertion contributes `$0` and the coffee `$-5.00`. This is the number the
/// engine used to report, and every assertion below that names it is checking
/// that it does not any more.
const FRAGMENT_BALANCE: &str = "$-5.00";

/// [`TREE_BALANCE`] plus the statement (`+$3000.00 -$6.45 -$1850.00`).
const TREE_AFTER_IMPORT: &str = "$2,038.55";

/// [`FRAGMENT_BALANCE`] plus the same statement — the wrong answer, spelled out
/// so a test can assert we did not produce it. Equality with THIS is the bug.
const FRAGMENT_AFTER_IMPORT: &str = "$1,138.55";

/// The same statement reckoned against `2025/2025.journal` alone: `$900.00`
/// closing plus `$1143.55`.
///
/// This is the **silent** form of the same bug and the reason it is worse than
/// the aborted import. The 2025 fragment holds no assertion, so reading it alone
/// exits zero and answers a plausible number that is $5.00 off — nothing
/// anywhere says a file was missing. The 2026 fragment at least fails loudly.
const PRIOR_YEAR_AFTER_IMPORT: &str = "$2,043.55";

/// The two figures above are hledger's, not ours.
///
/// Pinning literals in the tests below is what makes them readable, and this is
/// what keeps the literals honest: it asks hledger for the same two balances by
/// the same two spellings the engine could use, and fails if either constant has
/// drifted. Without it a fixture edit could quietly make the right number and
/// the wrong number equal, and every assertion downstream would still pass while
/// proving nothing.
#[test]
fn the_two_balances_this_layout_produces_really_do_differ() {
    require_hledger!();
    let tree = Tree::split_year_assert();
    let hledger = resolve_hledger();
    let balance = |journal: PathBuf| {
        let output = hledger
            .invoke(["-f".as_ref(), journal.as_os_str()])
            .args(["balance", "assets:bank:checking", "--no-total", "--flat"])
            .args(["-O", "csv"])
            .run()
            .expect("hledger runs");
        assert!(output.success(), "hledger said:\n{}", output.stderr_lossy());
        balance_of(&output.stdout_lossy())
    };

    assert_eq!(
        balance(tree.path("main.journal")).as_deref(),
        Some(TREE_BALANCE)
    );
    // The fragment needs -I to be readable at all, which is the first bug in one
    // line: without it hledger refuses to compute anything for this file.
    let fragment = hledger
        .invoke([
            "--ignore-assertions".as_ref(),
            "-f".as_ref(),
            tree.path("2026/2026.journal").as_os_str(),
        ])
        .args(["balance", "assets:bank:checking", "--no-total", "--flat"])
        .args(["-O", "csv"])
        .run()
        .expect("hledger runs");
    assert_eq!(
        balance_of(&fragment.stdout_lossy()).as_deref(),
        Some(FRAGMENT_BALANCE)
    );
    assert_ne!(
        TREE_BALANCE, FRAGMENT_BALANCE,
        "if these are ever equal the fixture has stopped proving anything"
    );

    // And the silent pair: the prior-year fragment reads cleanly on its own and
    // answers a different, entirely plausible number. Exit zero both ways.
    assert_eq!(
        balance(tree.path("2025/2025.journal")).as_deref(),
        Some("$900.00"),
        "the 2025 fragment needs no -I and reports a well-formed balance — which \
         is exactly what makes reckoning against it dangerous"
    );
}

/// **Bug 1: the import must not abort on the target's own start-of-year
/// assertion.**
///
/// `hledger import -f 2026/2026.journal …` reads only that file, so the
/// assertion is evaluated with 2025 out of scope and fails. The tree is fine;
/// only the fragment is not, and `import_invocation` passes
/// `--ignore-assertions` for exactly that reason.
#[tokio::test]
async fn an_import_into_a_year_file_succeeds_despite_its_start_of_year_assertion() {
    require_hledger!();
    let tree = Tree::split_year_assert();
    assert_checks(&tree, "the committed fixture tree");

    let (_, staged) = upload(&tree, "bank.csv", STATEMENT.as_bytes().to_vec()).await;
    let id = staged["stageId"].as_str().expect("a stageId");
    let mut body = dry_run_body(id, "import/bank.csv.rules");
    body["journalId"] = json!("2026/2026.journal");

    let (status, response) = post(&tree, "/api/import/dry-run", body).await;
    assert_eq!(status, StatusCode::OK, "{response}");
    assert_eq!(
        response["ok"],
        json!(true),
        "the dry-run must not fail on an assertion the ROOT satisfies: {response}"
    );
    assert_eq!(response["count"], json!(3), "{response}");
    assert!(
        as_text(&response["entries"]).contains("ACME PAYROLL"),
        "{response}"
    );
}

/// **Bug 2: the reconciliation reports the TREE's balance, not the fragment's.**
///
/// Both numbers are pinned, in both directions: the tree's figure must be
/// reported *and* must be accepted as a match, and the fragment's figure must be
/// reported as a mismatch. Asserting only the first would pass if the two ever
/// coincided; asserting only the second would pass if we reported neither.
#[tokio::test]
async fn a_split_layout_reconciles_against_the_root_and_not_the_target() {
    require_hledger!();
    let tree = Tree::split_year_assert();
    let (_, staged) = upload(&tree, "bank.csv", STATEMENT.as_bytes().to_vec()).await;
    let id = staged["stageId"].as_str().expect("a stageId");

    let mut body = dry_run_body(id, "import/bank.csv.rules");
    body["journalId"] = json!("2026/2026.journal");
    body["balance"] = json!(TREE_AFTER_IMPORT);
    body["balanceAccount"] = json!("assets:bank:checking");

    let (status, response) = post(&tree, "/api/import/dry-run", body.clone()).await;
    assert_eq!(status, StatusCode::OK, "{response}");
    let balance = &response["balance"];
    assert_eq!(
        balance["computed"],
        json!(TREE_AFTER_IMPORT),
        "the computed balance must be the ROOT's answer: {response}"
    );
    assert_ne!(
        balance["computed"],
        json!(FRAGMENT_AFTER_IMPORT),
        "reading the target alone is the bug; that answer is {FRAGMENT_AFTER_IMPORT}"
    );
    assert_eq!(balance["matches"], json!(true), "{balance}");
    assert_eq!(balance["difference"], json!("$0.00"), "{balance}");

    // And the fragment's own figure — which a user reading the old output would
    // have been driven to type — is correctly reported as NOT matching.
    body["balance"] = json!(FRAGMENT_AFTER_IMPORT);
    let (_, response) = post(&tree, "/api/import/dry-run", body).await;
    assert_eq!(response["balance"]["matches"], json!(false), "{response}");
    assert_eq!(
        response["balance"]["computed"],
        json!(TREE_AFTER_IMPORT),
        "{response}"
    );
}

/// **The silent half of bug 2: a fragment with no assertion answers a plausible
/// wrong number, exit zero.**
///
/// Importing into the prior year is an ordinary thing to do — catching up a year
/// you fell behind on — and `2025/2025.journal` holds no balance assertion, so
/// nothing fails and nothing is logged. Read alone it answers
/// [`PRIOR_YEAR_AFTER_IMPORT`]; read through the root it answers
/// [`TREE_AFTER_IMPORT`]. Both are well-formed dollar amounts and they differ by
/// the $5.00 that lives in the other file.
///
/// This is the case that would never have been noticed, so it gets its own test
/// rather than sharing one with the loud case above.
#[tokio::test]
async fn a_target_with_no_assertion_still_reconciles_against_the_root() {
    require_hledger!();
    let tree = Tree::split_year_assert();
    let (_, staged) = upload(&tree, "bank.csv", STATEMENT.as_bytes().to_vec()).await;
    let id = staged["stageId"].as_str().expect("a stageId");

    let mut body = dry_run_body(id, "import/bank.csv.rules");
    body["journalId"] = json!("2025/2025.journal");
    body["balance"] = json!(TREE_AFTER_IMPORT);
    body["balanceAccount"] = json!("assets:bank:checking");

    let (status, response) = post(&tree, "/api/import/dry-run", body).await;
    assert_eq!(status, StatusCode::OK, "{response}");
    let balance = &response["balance"];
    assert_eq!(
        balance["computed"],
        json!(TREE_AFTER_IMPORT),
        "the whole tree, not the file being appended to: {response}"
    );
    assert_ne!(
        balance["computed"],
        json!(PRIOR_YEAR_AFTER_IMPORT),
        "{PRIOR_YEAR_AFTER_IMPORT} is what the target alone computes — a number with \
         no error beside it, which is why this bug outlived the loud one"
    );
    assert_eq!(balance["matches"], json!(true), "{balance}");
}

/// **A statement balance that matches the tree is written, not refused.**
///
/// The pre-flight put journal + proposed + assertion to `hledger check` with the
/// *target* as the journal, so the fragment's start-of-year assertion failed
/// first and a correct statement balance was refused with hledger's complaint
/// about a line the user never typed. Reading the root makes the check mean what
/// it says.
///
/// The last assertion is hledger's own verdict on the bytes we wrote, over the
/// whole tree — which is the only place the question was ever answerable.
#[tokio::test]
async fn a_correct_statement_balance_is_accepted_in_a_split_layout() {
    require_hledger!();
    let tree = Tree::split_year_assert();
    let before = tree.snapshot();
    let (_, staged) = upload(&tree, "bank.csv", STATEMENT.as_bytes().to_vec()).await;
    let id = staged["stageId"].as_str().expect("a stageId");

    let mut body = dry_run_body(id, "import/bank.csv.rules");
    body["journalId"] = json!("2026/2026.journal");
    body["balance"] = json!(TREE_AFTER_IMPORT);
    body["balanceAccount"] = json!("assets:bank:checking");
    body["writeAssertion"] = json!(true);

    let (status, response) = post(&tree, "/api/import/commit", body).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "a balance that matches the tree must be accepted: {response}"
    );
    assert_eq!(response["journalWritten"], json!("2026/2026.journal"));
    assert_eq!(response["imported"], json!(3), "{response}");
    assert_eq!(response["ordering"]["inOrder"], json!(true), "{response}");

    // Exactly the two files this import names, plus hledger's dedup marker.
    assert_eq!(
        changed(&before, &tree.snapshot()),
        vec![
            "2026/2026.journal".to_string(),
            "import/.latest.bank.csv".to_string(),
            "import/bank.csv".to_string(),
        ]
    );

    let year = std::fs::read_to_string(tree.path("2026/2026.journal")).expect("the year file");
    assert!(
        year.contains("assets:bank:checking          $0 = $900.00"),
        "the start-of-year assertion must be untouched: {year}"
    );
    assert!(
        year.contains(&format!(
            "assets:bank:checking  $0.00  = {}",
            TREE_AFTER_IMPORT.replace(',', "")
        )),
        "the new assertion must carry the TREE's balance: {year}"
    );
    assert!(
        !year.contains(FRAGMENT_AFTER_IMPORT),
        "the fragment's balance must never be written as an assertion: {year}"
    );
    assert_checks(&tree, "a split tree imported into and asserted");
}

/// Reading the root puts a **second** journal's absolute path into hledger's
/// stdin, so security layer 5 has to cover it too.
///
/// `concatenated` writes `include /abs/main.journal`, and hledger's diagnostics
/// then quote whichever file in that tree it tripped over — `2025/2025.journal`,
/// a file the request never named. A refused balance is the loudest way to make
/// it say so, so that is what this asks for.
#[tokio::test]
async fn a_refusal_in_a_split_layout_names_no_absolute_path() {
    require_hledger!();
    let tree = Tree::split_year_assert();
    let (_, staged) = upload(&tree, "bank.csv", STATEMENT.as_bytes().to_vec()).await;
    let id = staged["stageId"].as_str().expect("a stageId");

    let mut body = dry_run_body(id, "import/bank.csv.rules");
    body["journalId"] = json!("2026/2026.journal");
    body["balance"] = json!("$9999.99");
    body["balanceAccount"] = json!("assets:bank:checking");
    body["writeAssertion"] = json!(true);

    let (status, response) = post(&tree, "/api/import/commit", body).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{response}");
    let text = as_text(&response);
    assert!(text.contains("does not match"), "{text}");
    assert_no_absolute_path(&tree, &text, "a refused split-layout assertion");
}

/// Out-of-order dates are detected, and the offered re-sort preserves everything
/// outside the transactions it moves.
#[tokio::test]
async fn a_back_dated_import_is_detected_and_can_be_re_sorted() {
    require_hledger!();
    let tree = Tree::with_rules();
    // An opening entry dated AFTER everything in the statement, so appending the
    // statement puts the file out of order.
    std::fs::write(
        tree.path("main.journal"),
        "2026-06-01 later than the statement\n    \
         assets:bank:checking   $1000.00\n    equity:opening\n",
    )
    .expect("rewrite the journal");
    let tree = Tree {
        state: open_journal(tree.path("main.journal")).expect("reopens"),
        dir: tree.dir,
    };

    let (_, staged) = upload(&tree, "bank.csv", STATEMENT.as_bytes().to_vec()).await;
    let id = staged["stageId"].as_str().expect("a stageId");
    let mut body = dry_run_body(id, "import/bank.csv.rules");
    body["writeAssertion"] = json!(false);
    let (status, response) = post(&tree, "/api/import/commit", body).await;
    assert_eq!(status, StatusCode::OK, "{response}");
    assert_eq!(response["ordering"]["inOrder"], json!(false));
    let moves = response["ordering"]["moves"]
        .as_array()
        .expect("moves is an array");
    assert!(!moves.is_empty(), "{response}");
    assert!(moves[0]["date"].is_string() && moves[0]["fromLine"].is_number());

    let before_sort = std::fs::read_to_string(tree.path("main.journal")).expect("journal");
    let (status, response) = post(
        &tree,
        "/api/import/sort",
        json!({"journalId": "main.journal"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{response}");
    assert_eq!(response["moved"], json!(moves.len()));

    let sorted = std::fs::read_to_string(tree.path("main.journal")).expect("journal");
    assert!(sorted.starts_with("2026-01-15 ACME PAYROLL"), "{sorted}");
    // A permutation: every byte of every transaction survives, only the order
    // changed.
    assert_eq!(
        sorted.len(),
        before_sort.len(),
        "a sort moves bytes, it does not add or drop them"
    );
    // And it is now genuinely in order, so a second sort is a no-op.
    let (_, response) = post(
        &tree,
        "/api/import/sort",
        json!({"journalId": "main.journal"}),
    )
    .await;
    assert_eq!(response["moved"], json!(0));
}

/// `name`'s balance check, `date`'s statement, with `more` tags on it.
fn closed(date: &str, balance: &str, more: &str) -> String {
    format!(
        "\n{date} * Statement balance  ; assert:, reconciled:{date}, statement:{balance}{more}\n    \
         assets:bank:checking  $0.00 = ${balance}\n"
    )
}

/// The journal of `tree`, once every balance check in it passes in hledger and
/// every statement is what its entries come to.
fn sound(tree: &Tree) -> String {
    let path = tree.path("main.journal");
    let output = std::process::Command::new("hledger")
        .args(["--no-conf", "-f"])
        .arg(&path)
        .arg("check")
        .output()
        .expect("runs");
    let text = std::fs::read_to_string(&path).expect("journal");
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{said}\n{text}");
    let journal = ledgeline_core::parse_journal(&text, "main.journal").expect("parses");
    let checkpoints = ledgeline_core::reconcile::Checkpoints::find(&journal);
    let totals = checkpoints.statement_totals(&journal);
    for (checkpoint, total) in checkpoints.all().iter().zip(totals) {
        assert_eq!(checkpoint.statement, total, "{text}");
    }
    text
}

/// Entries for a month that is already reconciled weren't on its statement,
/// whoever recorded it. They are marked so, the balance check is corrected, and
/// there is nothing to ask.
#[tokio::test]
async fn a_statement_for_a_reconciled_month_leaves_its_balances_right() {
    require_hledger!();
    for (more, sorts) in [("", false), (", from-import:", false), ("", true)] {
        let tree = Tree::with_rules();
        let text = std::fs::read_to_string(tree.path("main.journal")).expect("journal");
        let text =
            text + &closed("2026-01-17", "1000.00", more) + &closed("2026-02-28", "1000.00", more);
        std::fs::write(tree.path("main.journal"), text).expect("rewrite the journal");
        let settings = format!("[ui]\nautoSortJournal = {sorts}\n");
        std::fs::write(tree.path("ledgeline.toml"), settings).expect("settings");
        let tree = Tree {
            state: open_journal(tree.path("main.journal")).expect("reopens"),
            dir: tree.dir,
        };

        let (_, staged) = upload(&tree, "bank.csv", STATEMENT.as_bytes().to_vec()).await;
        let id = staged["stageId"].as_str().expect("a stageId");
        let mut body = dry_run_body(id, "import/bank.csv.rules");
        body["writeAssertion"] = json!(false);
        let (status, response) = post(&tree, "/api/import/commit", body).await;
        assert_eq!(status, StatusCode::OK, "{response}");
        assert_eq!(response["imported"], json!(3));
        let text = sound(&tree);
        assert_eq!(text.matches("statement:1000.00").count(), 2, "{text}");
        assert_eq!(text.matches("; outstanding:2026-0").count(), 3, "{text}");
        assert!(!text.contains("= $1000.00"), "{text}");
    }
}

/// Rows from before the last statement are on this one, and recording it says
/// so.
#[tokio::test]
async fn a_statement_with_rows_from_before_the_last_one_is_recorded() {
    require_hledger!();
    let text = format!("{OPENING}{}", closed("2026-01-17", "1000.00", ""));
    let tree = tree_of(&text);
    let body = with_balance(&tree, "2143.55").await;
    let balance = balance_of_dry_run(&tree, &body).await;
    assert_eq!(balance["matches"], json!(true), "{balance}");
    assert_eq!(balance["note"], Value::Null, "{balance}");
    recorded(&tree, &body).await;
    let text = sound(&tree);
    assert_eq!(text.matches("reconciled:2026-01-20").count(), 3, "{text}");
    assert!(text.contains("statement:2143.55"), "{text}");
    assert!(text.contains("statement:1000.00"), "{text}");
}

/// An OFX file goes the same way as a CSV one.
#[tokio::test]
async fn an_ofx_statement_for_a_reconciled_month_leaves_its_balances_right() {
    require_hledger!();
    let tree = tree_of(&format!("{OPENING}{}", closed("2030-12-31", "1000.00", "")));
    let ofx = std::fs::read(fixtures_dir().join("import/ofx/balances.ofx")).expect("fixture");
    let (_, staged) = upload(&tree, "statement.ofx", ofx).await;
    let id = staged["stageId"].as_str().expect("a stageId");
    std::fs::write(
        tree.path("import/statement.csv.rules"),
        "skip 1\nfields date, amount, description\ncurrency $\naccount1 assets:bank:checking\n",
    )
    .expect("write rules");
    let mut body = dry_run_body(id, "import/statement.csv.rules");
    body["writeAssertion"] = json!(false);
    let (status, response) = post(&tree, "/api/import/commit", body).await;
    assert_eq!(status, StatusCode::OK, "{response}");
    let text = sound(&tree);
    let added = response["imported"].as_u64().expect("a count");
    assert!(added > 0, "{response}");
    let aside = text.matches("outstanding:2030-12-31").count();
    assert_eq!(u64::try_from(aside).expect("fits"), added, "{text}");
}

/// A balance written by hand is nobody's to correct: an import that would make
/// it wrong says which it is, and writes nothing.
#[tokio::test]
async fn a_statement_before_a_balance_written_by_hand_is_refused() {
    require_hledger!();
    let tree = tree_of(&format!(
        "{OPENING}\n2026-06-30 Half year\n    assets:bank:checking  $0.00 = $1000.00\n"
    ));
    let (_, staged) = upload(&tree, "bank.csv", STATEMENT.as_bytes().to_vec()).await;
    let id = staged["stageId"].as_str().expect("a stageId");
    let mut body = dry_run_body(id, "import/bank.csv.rules");
    body["writeAssertion"] = json!(false);
    let before = tree.snapshot();
    let (status, refused) = post(&tree, "/api/import/commit", body).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    let refused = as_text(&refused);
    assert!(
        refused.contains("Your journal says assets:bank:checking holds $1000.00 on Jun 30, 2026")
            && refused.contains("in main.journal, line "),
        "{refused}"
    );
    assert_eq!(changed(&before, &tree.snapshot()), Vec::<String>::new());
}

/// One with no amount changes with what comes before it, and as the entry's only
/// line it then doesn't balance: hledger would refuse to read the journal.
#[tokio::test]
async fn a_statement_before_a_balance_with_no_amount_is_refused() {
    require_hledger!();
    let alone = "\n2026-06-30 Half year\n    assets:bank:checking    = $1000.00\n";
    for before in [String::new(), closed("2026-02-28", "1000.00", "")] {
        let tree = tree_of(&format!("{OPENING}{alone}{before}"));
        let refused = refused_unchanged(&tree, STATEMENT).await;
        assert!(
            refused.contains(
                "Your journal says assets:bank:checking holds $1000.00 on Jun 30, 2026, and with \
                 these entries it would hold $2143.55, so nothing was imported."
            ) && refused.contains("in main.journal, line 6)"),
            "{refused}"
        );
    }
}

/// The refusal is the same, and as much help, in books with reconciled
/// statements.
#[tokio::test]
async fn a_refusal_in_reconciled_books_says_which_balance_is_in_the_way() {
    require_hledger!();
    let tree = tree_of(&format!(
        "{OPENING}\n2026-06-30 Half year\n    assets:bank:checking  $0.00 = $1000.00\n{}",
        closed("2026-02-28", "1000.00", "")
    ));
    let refused = refused_unchanged(&tree, STATEMENT).await;
    assert!(
        refused.contains("Your journal says assets:bank:checking holds $1000.00 on Jun 30, 2026")
            && refused.contains("so nothing was imported")
            && refused.contains("in main.journal, line 6)"),
        "{refused}"
    );
}

/// The bank's own running balance leaves out what the bank hasn't seen. It is
/// in the bank's file, so that is where the refusal points.
#[tokio::test]
async fn a_running_balance_the_books_do_not_hold_is_the_banks_not_the_journals() {
    require_hledger!();
    let running = "Date,Description,Withdrawal,Deposit,Balance\n\
                   01/15/2026,ACME PAYROLL,,3000.00,4000.00\n\
                   01/16/2026,STARBUCKS,6.45,,3993.55\n";
    let check = "\n2026-01-10 Check\n    assets:bank:checking  $-50.00{tag}\n    expenses:gifts\n";
    let statement = "\n2026-01-12 * Statement balance  ; assert:, reconciled:2026-01-12, \
                     statement:1000.00\n    assets:bank:checking  $0.00 = $950.00\n";
    for journal in [
        format!("{OPENING}{}", check.replace("{tag}", "")),
        format!(
            "{OPENING}{}{statement}",
            check.replace("{tag}", "  ; outstanding:2026-01-12")
        ),
    ] {
        let refused = refused_unchanged(&with_running_balance(&journal), running).await;
        assert!(
            refused.contains(
                "The bank's file says assets:bank:checking holds $4000.00 on Jan 15, 2026, and \
                 your journal would hold $3950.00, so nothing was imported."
            ) && refused.contains("the bank hasn't seen")
                && refused.contains("`balance`"),
            "{refused}"
        );
    }
    // One that is right goes in.
    let tree = with_running_balance(OPENING);
    let done = committed(&tree, running).await;
    assert_eq!(done["imported"], json!(2), "{done}");
    sound(&tree);
}

/// A statement that doesn't match is for a person to look at, and no reason to
/// refuse what the bank says.
#[tokio::test]
async fn a_statement_goes_in_before_one_that_does_not_match() {
    require_hledger!();
    let off = closed("2026-02-28", "1000.00", "").replace("statement:1000.00", "statement:990.00");
    let tree = tree_of(&format!("{OPENING}{off}"));
    let done = committed(&tree, STATEMENT).await;
    assert_eq!(done["imported"], json!(3), "{done}");
    let text = std::fs::read_to_string(tree.path("main.journal")).expect("journal");
    both_accept(&text, "a statement that is off");
    assert!(text.contains("statement:990.00\n"), "{text}");
    assert!(text.contains("= $2143.55\n"), "{text}");
    assert_eq!(text.matches("outstanding:2026-02-28").count(), 3, "{text}");
}

/// What an import does to a reconciled period is said before and after.
#[tokio::test]
async fn an_import_says_which_reconciled_periods_it_corrects() {
    require_hledger!();
    for (more, said) in [
        (
            "",
            "assets:bank:checking: this adds entries dated up to Jan 17, 2026, when you \
             reconciled this account. They are marked as not on that statement. Its balance stays \
             as you entered it, and the balance check of that day is corrected.",
        ),
        (
            ", from-import:",
            "assets:bank:checking: this adds entries dated up to Jan 17, 2026, which an earlier \
             import recorded as reconciled. They are marked as not on that statement, and the \
             balance check of that day is corrected.",
        ),
    ] {
        let tree = tree_of(&format!(
            "{OPENING}{}{}",
            closed("2026-01-17", "1000.00", more),
            closed("2026-02-28", "1000.00", more)
        ));
        let corrected = json!([
            {"account": "assets:bank:checking", "date": "2026-01-17", "message": said},
            {
                "account": "assets:bank:checking", "date": "2026-02-28",
                "message": said.replace("Jan 17", "Feb 28"),
            },
        ]);
        let (_, staged) = upload(&tree, "bank.csv", STATEMENT.as_bytes().to_vec()).await;
        let id = staged["stageId"].as_str().expect("a stageId");
        let body = dry_run_body(id, "import/bank.csv.rules");
        let (status, preview) = post(&tree, "/api/import/dry-run", body).await;
        assert_eq!(status, StatusCode::OK, "{preview}");
        assert_eq!(preview["corrected"], corrected, "{preview}");
        let done = committed(&tree, STATEMENT).await;
        assert_eq!(done["corrected"], corrected, "{done}");
    }
    let tree = tree_of(OPENING);
    let done = committed(&tree, STATEMENT).await;
    assert_eq!(done["corrected"], json!([]), "{done}");
}

/// A tree whose bank writes a running balance.
fn with_running_balance(journal: &str) -> Tree {
    let tree = tree_of(journal);
    let rules = std::fs::read_to_string(tree.path("import/bank.csv.rules")).expect("rules");
    let rules = rules.replace("amount-out, amount-in", "amount-out, amount-in, balance");
    std::fs::write(tree.path("import/bank.csv.rules"), rules).expect("write");
    tree
}

/// Rows of `STATEMENT`'s layout: a date, and what came in.
fn deposits(rows: &[(&str, &str)]) -> String {
    let rows = rows.iter();
    rows.fold(
        "Date,Description,Withdrawal,Deposit\n".to_string(),
        |text, (date, amount)| format!("{text}{date},DEPOSIT,,{amount}\n"),
    )
}

/// What an import of `statement` says it does to reconciled periods, which is
/// the same before and after.
async fn said_of_periods(tree: &Tree, statement: &str) -> Vec<String> {
    let (_, staged) = upload(tree, "bank.csv", statement.as_bytes().to_vec()).await;
    let id = staged["stageId"].as_str().expect("a stageId");
    let body = dry_run_body(id, "import/bank.csv.rules");
    let (status, preview) = post(tree, "/api/import/dry-run", body).await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    assert_eq!(preview["refused"], Value::Null, "{preview}");
    let done = committed(tree, statement).await;
    assert_eq!(done["corrected"], preview["corrected"]);
    let corrected = done["corrected"].as_array().expect("a list");
    corrected
        .iter()
        .map(|one| one["message"].as_str().expect("words").to_string())
        .collect()
}

/// Whatever separates its thousands, a balance can be corrected again and
/// again.
#[tokio::test]
async fn a_late_row_corrects_a_balance_written_with_any_digit_mark() {
    require_hledger!();
    for mark in ["'", "_", "\u{a0}"] {
        let tree = tree_of(&format!(
            "2026-01-01 open\n    assets:bank:checking  1{mark}000.00 CHF\n    equity:open\n\n\
             2026-01-31 * Statement balance  ; assert:, reconciled:2026-01-31, \
             statement:1000.00\n    assets:bank:checking  0.00 CHF = 1{mark}000.00 CHF\n"
        ));
        let rules = std::fs::read_to_string(tree.path("import/bank.csv.rules")).expect("rules");
        let rules = rules.replace("currency $", "currency CHF");
        std::fs::write(tree.path("import/bank.csv.rules"), rules).expect("write");
        committed(&tree, &deposits(&[("01/05/2026", "12.50")])).await;
        committed(&tree, &deposits(&[("01/06/2026", "1000.00")])).await;
        let text = sound(&tree);
        assert!(text.contains(&format!("2{mark}012.50 CHF\n")), "{text}");
        assert_eq!(text.matches("outstanding:2026-01-31").count(), 2, "{text}");
    }
}

/// An entry that converts money with equity lines adds up, and says nothing of
/// whether another does.
#[tokio::test]
async fn a_conversion_in_the_books_does_not_hide_an_entry_that_stops_adding_up() {
    require_hledger!();
    let conversion = "\n2026-01-02 Euros\n    assets:eur          100 EUR @@ $110.00\n    \
                      equity:conversion  -100 EUR\n    equity:conversion   $110.00\n    \
                      assets:cash        $-110.00\n";
    let alone = "\n2026-01-31 Month end\n    assets:bank:checking    = $1000.00\n";
    let tree = tree_of(&format!("{OPENING}{conversion}{alone}"));
    let refused = refused_unchanged(&tree, &deposits(&[("01/05/2026", "12.50")])).await;
    assert!(
        refused.contains("Your journal says assets:bank:checking holds $1000.00 on Jan 31, 2026"),
        "{refused}"
    );
}

/// A row of the statement's own day comes after its balance check. It is
/// marked, so that is said, of the statement it is marked with.
#[tokio::test]
async fn a_row_of_the_day_of_a_statement_is_said_to_wait() {
    require_hledger!();
    let started = "assets:bank:checking: this adds entries dated up to Jan 31, 2026, when you \
                   reconciled this account. They are marked as not on that statement. Its balance \
                   stays as you entered it";
    let row = deposits(&[("01/31/2026", "12.50")]);
    let january = closed("2026-01-31", "1000.00", "");
    let tree = tree_of(&format!("{OPENING}{january}"));
    assert_eq!(said_of_periods(&tree, &row).await, [format!("{started}.")]);
    sound(&tree);

    let february = closed("2026-02-28", "1000.00", "");
    let tree = tree_of(&format!("{OPENING}{january}{february}"));
    assert_eq!(
        said_of_periods(&tree, &row).await,
        [format!(
            "{started}, and the balance checks after it are corrected."
        )]
    );
    let text = sound(&tree);
    assert!(text.contains("outstanding:2026-01-31"), "{text}");
}

/// A balance check that fails already is for a person to look at: whatever else
/// an import corrects, it stays as they wrote it.
#[tokio::test]
async fn a_balance_check_that_fails_already_is_left_as_it_is() {
    require_hledger!();
    let savings = "\n2026-01-02 Save\n    assets:bank:savings  $500.00\n    equity:opening\n";
    let failing = closed("2026-02-28", "500.00", "")
        .replace("checking", "savings")
        .replace("= $500.00", "= $490.00");
    let january = closed("2026-01-31", "1000.00", "");
    let tree = tree_of(&format!("{OPENING}{savings}{january}{failing}"));
    let rules = std::fs::read_to_string(tree.path("import/bank.csv.rules")).expect("rules");
    let rules = format!("{rules}\nif DEPOSIT\n    account2 assets:bank:savings\n");
    std::fs::write(tree.path("import/bank.csv.rules"), rules).expect("write");
    committed(&tree, &deposits(&[("01/05/2026", "12.50")])).await;
    let text = std::fs::read_to_string(tree.path("main.journal")).expect("journal");
    assert!(text.contains("= $490.00\n"), "{text}");
    assert!(text.contains("= $1012.50\n"), "{text}");
    assert!(text.contains("outstanding:2026-01-31"), "{text}");
    assert!(text.contains("outstanding:2026-02-28"), "{text}");

    // On its own, too.
    let failing = closed("2026-01-31", "1000.00", "").replace("= $1000.00", "= $990.00");
    let tree = tree_of(&format!("{OPENING}{failing}"));
    committed(&tree, &deposits(&[("01/05/2026", "12.50")])).await;
    let text = std::fs::read_to_string(tree.path("main.journal")).expect("journal");
    assert!(text.contains("= $990.00\n"), "{text}");
    assert!(text.contains("outstanding:2026-01-31"), "{text}");
}

/// The rows that make a statement match were on it.
#[tokio::test]
async fn a_row_a_statement_was_missing_is_on_it() {
    require_hledger!();
    let missing = |more: &str| {
        closed("2026-01-31", "1000.00", more).replace("statement:1000.00", "statement:1050.00")
    };
    let february = closed("2026-02-28", "1000.00", "").replace("t:1000.00", "t:1050.00");
    for (books, said) in [
        (missing(""), "the balance check of that day is corrected."),
        (
            format!("{}{february}", missing("")),
            "the balance checks from that day on are corrected.",
        ),
    ] {
        let tree = tree_of(&format!("{OPENING}{books}"));
        // Two rows, and one that isn't for that statement.
        let rows = deposits(&[
            ("01/20/2026", "20.00"),
            ("01/21/2026", "30.00"),
            ("03/01/2026", "9.00"),
        ]);
        assert_eq!(
            said_of_periods(&tree, &rows).await,
            [format!(
                "assets:bank:checking: this adds the entries your statement of Jan 31, 2026 was \
                 missing, so it matches now, and {said}"
            )]
        );
        let text = sound(&tree);
        assert!(!text.contains("outstanding:"), "{text}");
    }
    // One that a later statement matches without isn't.
    let later = closed("2026-02-28", "1000.00", "");
    let tree = tree_of(&format!("{OPENING}{}{later}", missing("")));
    committed(&tree, &deposits(&[("01/20/2026", "50.00")])).await;
    let text = std::fs::read_to_string(tree.path("main.journal")).expect("journal");
    assert!(text.contains("outstanding:2026-01-31"), "{text}");
}

/// Its balance check can fail by then: the row was there when it was written,
/// and was taken out in another editor. With the row back it is what the
/// journal holds there, also when the row goes below the check of its own day.
#[tokio::test]
async fn a_row_that_comes_back_puts_a_failing_check_right() {
    require_hledger!();
    let january = closed("2026-01-31", "1050.00", "");
    let february = closed("2026-02-28", "1050.00", "");
    let late = "\n2026-01-12 Late\n    assets:bank:checking  $-10.00  ; outstanding:2026-01-31\n    \
                expenses:x\n";
    for (books, day, now) in [
        (format!("{OPENING}{january}"), "01/31/2026", "= $1000.00\n"),
        (
            format!("{OPENING}{january}{february}"),
            "01/31/2026",
            "= $1000.00\n",
        ),
        (
            format!("{OPENING}{late}{january}"),
            "01/20/2026",
            "= $1040.00\n",
        ),
    ] {
        let tree = tree_of(&books);
        let said = said_of_periods(&tree, &deposits(&[(day, "50.00")])).await;
        assert_eq!(
            said,
            [
                "assets:bank:checking: this adds the entries your statement of Jan 31, 2026 was \
              missing, so it matches now, and the balance check of that day is corrected."
            ]
        );
        let text = sound(&tree);
        assert!(text.contains(now), "{text}");
    }
}

/// Each statement that gets rows is named, and one that counts only tagged
/// entries isn't said to have had any marked.
#[tokio::test]
async fn each_statement_is_said_to_get_what_it_gets() {
    require_hledger!();
    let january = closed("2026-01-31", "1000.00", "");
    let february = closed("2026-02-28", "1000.00", "");
    let tree = tree_of(&format!("{OPENING}{january}{february}"));
    let rows = deposits(&[("01/05/2026", "12.50"), ("02/05/2026", "7.50")]);
    let said = said_of_periods(&tree, &rows).await;
    assert_eq!(said.len(), 2, "{said:?}");
    assert!(said[0].contains("dated up to Jan 31, 2026"), "{said:?}");
    assert!(said[1].contains("dated up to Feb 28, 2026"), "{said:?}");
    sound(&tree);

    let tree = tree_of(&format!("{OPENING}{january}{february}"));
    let said = said_of_periods(&tree, &deposits(&[("01/05/2026", "12.50")])).await;
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(
        said[0].ends_with("and the balance checks from that day on are corrected."),
        "{said:?}"
    );

    let only_tagged =
        closed("2026-01-31", "0.00", ", only-tagged:").replace("= $0.00", "= $1000.00");
    let tree = tree_of(&format!("{OPENING}{only_tagged}"));
    let said = said_of_periods(&tree, &deposits(&[("01/05/2026", "12.50")])).await;
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(
        said[0].contains("They don't count as on that statement, and the balance check"),
        "{said:?}"
    );
    assert!(!sound(&tree).contains("outstanding:"));
}

/// An account of two currencies has a statement in each.
#[tokio::test]
async fn a_statement_in_each_currency_is_named() {
    require_hledger!();
    let euros = "\n2026-01-02 Euros\n    assets:bank:checking  100.00 EUR\n    equity:opening\n";
    let closed = |amount: &str, zero: &str| {
        format!(
            "\n2026-01-31 * Statement balance  ; assert:, reconciled:2026-01-31, \
             statement:{}\n    assets:bank:checking  {zero} = {amount}\n",
            amount.trim_matches(|c: char| !c.is_ascii_digit())
        )
    };
    let tree = tree_of(&format!(
        "{OPENING}{euros}{}{}",
        closed("$1000.00", "$0.00"),
        closed("100.00 EUR", "0.00 EUR")
    ));
    let rules = std::fs::read_to_string(tree.path("import/bank.csv.rules")).expect("rules");
    let rules = format!(
        "{rules}\nif DEPOSIT\n    account2 assets:bank:checking\n    amount2 -5 EUR\n    account3 equity:opening\n"
    );
    std::fs::write(tree.path("import/bank.csv.rules"), rules).expect("write");
    let said = said_of_periods(&tree, &deposits(&[("01/05/2026", "12.50")])).await;
    assert_eq!(said.len(), 2, "{said:?}");
    assert!(
        said.iter()
            .any(|one| one.starts_with("assets:bank:checking ($): this adds")),
        "{said:?}"
    );
    assert!(
        said.iter()
            .any(|one| one.starts_with("assets:bank:checking (EUR): this adds")),
        "{said:?}"
    );
}

/// A balance with no amount gives its entry whatever makes it true. When that
/// entry is on a statement, a row before it can't go in.
#[tokio::test]
async fn a_row_that_would_change_an_entry_on_a_statement_says_which() {
    require_hledger!();
    let adjusted = "\n2026-01-20 Adjust\n    assets:bank:checking    = $990.00\n    \
                    expenses:adjust\n";
    let books = format!("{OPENING}{adjusted}{}", closed("2026-01-31", "990.00", ""));
    let tree = tree_of(&books);
    let refused = refused_unchanged(&tree, &deposits(&[("01/05/2026", "12.50")])).await;
    let line = books.lines().position(|line| line.contains("    = $990"));
    let expected = format!(
        "“DEPOSIT” on Jan 5, 2026 would change “Adjust” on Jan 20, 2026, which is on a statement \
         you have already reconciled, so nothing was imported. That entry gives a balance and no \
         amount for assets:bank:checking (main.journal, line {}). Write the amount there, \
         $-10.00, in place of the balance, then import again.",
        line.expect("there") + 1
    );
    assert!(refused.contains(&expected), "{refused}");
    // The entry that closes the statement keeps its balance.
    let alone = closed("2026-01-31", "1000.00", "").replace("  $0.00 = ", "    = ");
    let tree = tree_of(&format!("{OPENING}{alone}"));
    let refused = refused_unchanged(&tree, &deposits(&[("01/05/2026", "12.50")])).await;
    assert!(
        refused.contains("Write the amount there, $0.00, in front of the balance, then"),
        "{refused}"
    );
    // As it says.
    let text = books.replace("    = $990.00\n    expenses", "  $-10.00\n    expenses");
    std::fs::write(tree.path("main.journal"), text).expect("write");
    committed(&tree, &deposits(&[("01/05/2026", "12.50")])).await;
    sound(&tree);
}

/// A preview of what would be refused says so, and why.
#[tokio::test]
async fn a_dry_run_says_what_would_be_refused() {
    require_hledger!();
    let running = "Date,Description,Withdrawal,Deposit,Balance\n\
                   01/15/2026,ACME PAYROLL,,3000.00,900.00\n";
    let half = "\n2026-06-30 Half year\n    assets:bank:checking  $0.00 = $1000.00\n";
    for (tree, statement, why) in [
        (
            with_running_balance(OPENING),
            running,
            "The bank's file says assets:bank:checking holds $900.00 on Jan 15, 2026",
        ),
        (
            tree_of(&format!("{OPENING}{half}")),
            STATEMENT,
            "Your journal says assets:bank:checking holds $1000.00 on Jun 30, 2026",
        ),
    ] {
        let (_, staged) = upload(&tree, "bank.csv", statement.as_bytes().to_vec()).await;
        let id = staged["stageId"].as_str().expect("a stageId");
        let body = dry_run_body(id, "import/bank.csv.rules");
        let (status, preview) = post(&tree, "/api/import/dry-run", body).await;
        assert_eq!(status, StatusCode::OK, "{preview}");
        let refused = preview["refused"].as_str().expect("a reason").to_string();
        assert!(refused.contains(why), "{refused}");
        assert!(refused_unchanged(&tree, statement).await.contains(&refused));
    }
}

/// Import `statement` into `tree`.
async fn commit(tree: &Tree, statement: &str) -> (StatusCode, Value) {
    let (_, staged) = upload(tree, "bank.csv", statement.as_bytes().to_vec()).await;
    let id = staged["stageId"].as_str().expect("a stageId");
    let mut body = dry_run_body(id, "import/bank.csv.rules");
    body["writeAssertion"] = json!(false);
    post(tree, "/api/import/commit", body).await
}

async fn committed(tree: &Tree, statement: &str) -> Value {
    let (status, done) = commit(tree, statement).await;
    assert_eq!(status, StatusCode::OK, "{done}");
    done
}

/// Why `statement` is refused, which leaves every file as it was.
async fn refused_unchanged(tree: &Tree, statement: &str) -> String {
    let before = tree.snapshot();
    let (status, refused) = commit(tree, statement).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    assert_eq!(changed(&before, &tree.snapshot()), Vec::<String>::new());
    as_text(&refused)
}

/// With `autoSortJournal` on, the same back-dated import lands in date order
/// on its own, says how many rows the sort moved, and offers no re-sort.
#[tokio::test]
async fn with_auto_sort_a_back_dated_import_lands_in_date_order() {
    require_hledger!();
    let tree = Tree::with_rules();
    std::fs::write(
        tree.path("main.journal"),
        "2026-06-01 later than the statement\n    \
         assets:bank:checking   $1000.00\n    equity:opening\n",
    )
    .expect("rewrite the journal");
    std::fs::write(
        tree.path("ledgeline.toml"),
        "[ui]\nautoSortJournal = true\n",
    )
    .expect("turn the preference on");
    let tree = Tree {
        state: open_journal(tree.path("main.journal")).expect("reopens"),
        dir: tree.dir,
    };

    let (_, staged) = upload(&tree, "bank.csv", STATEMENT.as_bytes().to_vec()).await;
    let id = staged["stageId"].as_str().expect("a stageId");
    let mut body = dry_run_body(id, "import/bank.csv.rules");
    body["writeAssertion"] = json!(false);
    let (status, response) = post(&tree, "/api/import/commit", body).await;
    assert_eq!(status, StatusCode::OK, "{response}");
    assert_eq!(response["ordering"]["inOrder"], json!(true), "{response}");
    assert_eq!(response["ordering"]["moves"], json!([]), "{response}");
    let sorted = response["ordering"]["sorted"].as_u64().expect("a count");
    assert!(sorted > 0, "{response}");

    let journal = std::fs::read_to_string(tree.path("main.journal")).expect("journal");
    assert!(journal.starts_with("2026-01-15 ACME PAYROLL"), "{journal}");
    assert!(
        journal
            .trim_end()
            .lines()
            .rev()
            .find(|line| !line.starts_with(' '))
            .is_some_and(|header| header.starts_with("2026-06-01 later")),
        "the June entry is last now: {journal}"
    );
    let (_, response) = post(
        &tree,
        "/api/import/sort",
        json!({"journalId": "main.journal"}),
    )
    .await;
    assert_eq!(response["moved"], json!(0), "already in order");
}

/// A commit writes exactly the three files an import produces — the CSV, the
/// journal and hledger's dedup marker — and nothing else: a bystander file is
/// left byte-identical. Neither the dry-run nor the commit reports anything
/// about version control (the git safety net was removed), and a journal with
/// unrelated edits in it is imported into rather than refused.
#[tokio::test]
async fn a_successful_import_writes_only_what_it_should() {
    require_hledger!();
    let tree = Tree::with_rules();
    // Somebody's own edit in the journal, and an unrelated file beside it.
    std::fs::write(
        tree.path("main.journal"),
        format!("{OPENING}\n; a note of my own\n"),
    )
    .expect("edit the journal");
    std::fs::write(tree.path("notes.txt"), "work in progress\n").expect("a bystander");
    let tree = Tree {
        state: open_journal(tree.path("main.journal")).expect("reopens"),
        dir: tree.dir,
    };

    let (_, staged) = upload(&tree, "bank.csv", STATEMENT.as_bytes().to_vec()).await;
    let id = staged["stageId"].as_str().expect("a stageId");
    let (status, preview) = post(
        &tree,
        "/api/import/dry-run",
        dry_run_body(id, "import/bank.csv.rules"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    assert!(preview.get("blockedByGit").is_none(), "{preview}");

    let before = tree.snapshot();
    let mut body = dry_run_body(id, "import/bank.csv.rules");
    body["writeAssertion"] = json!(false);
    let (status, response) = post(&tree, "/api/import/commit", body).await;
    assert_eq!(status, StatusCode::OK, "{response}");
    assert_eq!(response["imported"], json!(3), "{response}");
    assert!(response.get("git").is_none(), "{response}");
    assert_eq!(
        changed(&before, &tree.snapshot()),
        ["import/.latest.bank.csv", "import/bank.csv", "main.journal"],
        "an import writes the CSV, the journal and the marker, and nothing else"
    );
    let journal = std::fs::read_to_string(tree.path("main.journal")).expect("journal");
    assert!(journal.contains("; a note of my own"), "{journal}");
}

// ===========================================================================
// hledger proposes; Ledgeline appends; hledger remembers
// ===========================================================================
//
// `hledger import` never writes a user's journal. `commit` runs
// `import --dry-run`, appends that stdout itself, and then runs
// `import --catchup` so hledger records `.latest` in its own format. Three
// properties have to hold, and each has a test below:
//
//   1. the preview IS the bytes that land;
//   2. `.latest` is still hledger's, so a second import finds nothing new;
//   3. the bytes are hledger's own append, byte for byte, for EVERY journal.
//
// What is deliberately NOT here is a fourth: re-printing the proposal in the
// tree's declared `commodity` style. Imported amounts keep hledger's own
// spelling — `$165.2` in books that write `$165.20` — because a `commodity`
// directive in scope changes how the entries *parse* and not merely how they
// print. It was built, it worked, and it was removed; `docs/development/imports-internals.md`
// § "Commodity style" has the transcript and the reasoning.

/// A statement whose amounts are written the way a bank writes them — one with
/// no decimals at all, one with a single decimal place.
const RAGGED_STATEMENT: &str = "Date,Description,Withdrawal,Deposit\n\
                                03/01/2026,GROCERY STORE,405,\n\
                                03/03/2026,ACME PAYROLL,,165.2\n";

/// The `fixtures/import/layouts/split-year/` tree, copied so it can be written
/// to, with the checking rules file beside it.
///
/// **The user's own shape**: `main.journal` includes an `accounts.journal` that
/// holds every `account` and `commodity` declaration, and the transactions live
/// in per-year files. The import target — `2026/2026.journal` — therefore
/// declares nothing at all, which is what makes it the demanding case for
/// everything below: the append lands in a fragment that carries none of the
/// tree's directives.
fn split_year() -> Tree {
    let dir = TempDir::new().expect("temp dir");
    copy_tree(
        &fixtures_dir().join("import/layouts/split-year"),
        dir.path(),
    );
    std::fs::create_dir(dir.path().join("import")).expect("import dir");
    std::fs::copy(
        fixtures_dir().join("import/match/checking.csv.rules"),
        dir.path().join("import/bank.csv.rules"),
    )
    .expect("copy the rules fixture");
    let state = open_journal(dir.path().join("main.journal")).expect("the journal opens");
    Tree { dir, state }
}

/// A dry-run body for the split-year tree's newest year file.
fn split_year_body(stage_id: &str) -> Value {
    let mut body = dry_run_body(stage_id, "import/bank.csv.rules");
    body["journalId"] = json!("2026/2026.journal");
    body
}

/// The same, plus the one field `commit` takes and `dry-run` refuses.
fn split_year_commit_body(stage_id: &str) -> Value {
    let mut body = split_year_body(stage_id);
    body["writeAssertion"] = json!(false);
    body
}

/// **A declared `commodity` style does NOT restyle the imported amounts, and
/// that is the decision rather than an oversight.**
///
/// A root declaring `commodity $1,000.00` in an included accounts file, and a
/// statement holding `405` and `165.2`: the journal ends up holding `$-405` and
/// `$165.2`, spelled the way hledger spelled them and not the way the rest of
/// the file is written.
///
/// It is not what a reader would guess, so it is asserted rather than left to
/// be discovered. Re-printing the proposal under the tree's directives *does*
/// produce `$165.20`, and was implemented and working — but a directive in
/// scope changes how the entries **parse**, and `EUR165.2` under
/// `commodity 1.000,00 EUR` re-reads as `1.652,00 EUR` with exit zero. Ten times
/// the money for a cosmetic gain. `docs/development/imports-internals.md` § "Commodity style" carries
/// the whole transcript; if this assertion is ever flipped, that is the section
/// to answer first.
#[tokio::test]
async fn imported_amounts_keep_hledgers_own_spelling_not_the_declared_style() {
    require_hledger!();
    let tree = split_year();
    assert_checks(&tree, "the committed fixture tree");

    // The declaration is real, and it is in a file the TARGET does not include —
    // the layout that made restyling look necessary in the first place.
    let declarations = std::fs::read_to_string(tree.path("accounts.journal")).expect("accounts");
    assert!(
        declarations.contains("commodity $1,000.00"),
        "{declarations}"
    );

    let (_, staged) = upload(&tree, "bank.csv", RAGGED_STATEMENT.as_bytes().to_vec()).await;
    let id = staged["stageId"].as_str().expect("a stageId");

    let (status, preview) = post(&tree, "/api/import/dry-run", split_year_body(id)).await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    let entries = as_text(&preview["entries"]);
    assert!(entries.contains("$-405"), "{entries}");
    assert!(entries.contains("$165.2"), "{entries}");

    let (status, response) = post(&tree, "/api/import/commit", split_year_commit_body(id)).await;
    assert_eq!(status, StatusCode::OK, "{response}");
    assert_eq!(response["imported"], json!(2), "{response}");

    let written = std::fs::read_to_string(tree.path("2026/2026.journal")).expect("target");
    assert!(
        written.contains("$-405\n"),
        "a withdrawal of `405` must keep hledger's own spelling: {written}"
    );
    assert!(
        written.contains("$165.2\n"),
        "a deposit of `165.2` must keep hledger's own spelling: {written}"
    );
    // And the journal is still a journal hledger accepts, with the entries
    // meaning what the statement said.
    assert_checks(&tree, "the tree after an import");
}

/// **The preview is the bytes.** The dry-run's `entries` and the region the
/// commit appended are the same text — not merely equivalent, the same.
///
/// Before the split, the preview was hledger's dry-run and the write was a
/// second, separate hledger invocation; the two agreed because they were given
/// the same arguments, which is an argument rather than a guarantee. Now the
/// commit appends exactly what the dry-run route returned, and nothing renders
/// the entries twice. Easy to satisfy — which is the point, and the reason it is
/// worth keeping even though no transformation stands between the two any more.
///
/// The separator is pinned too, because it is the one thing that is ours rather
/// than hledger's: a leading newline, then the entries with hledger's own
/// trailing blank line removed.
#[tokio::test]
async fn the_preview_is_the_bytes_that_are_appended() {
    require_hledger!();
    let tree = split_year();
    let (_, staged) = upload(&tree, "bank.csv", RAGGED_STATEMENT.as_bytes().to_vec()).await;
    let id = staged["stageId"].as_str().expect("a stageId");

    let (status, preview) = post(&tree, "/api/import/dry-run", split_year_body(id)).await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    let entries = as_text(&preview["entries"]);

    let before = std::fs::read_to_string(tree.path("2026/2026.journal")).expect("target");
    let (status, response) = post(&tree, "/api/import/commit", split_year_commit_body(id)).await;
    assert_eq!(status, StatusCode::OK, "{response}");
    let after = std::fs::read_to_string(tree.path("2026/2026.journal")).expect("target");

    assert!(
        after.starts_with(&before),
        "the journal must have grown and not been rewritten"
    );
    let appended = &after[before.len()..];
    assert_eq!(
        appended,
        format!("\n{}\n", entries.trim_end_matches('\n')),
        "the appended region must be the previewed text, with hledger's own separator"
    );
}

/// `.latest` is still hledger's, written by hledger, and it still de-duplicates.
///
/// The one thing giving up `hledger import`'s write could plausibly have cost.
/// `--catchup` records the state file without appending anything — verified
/// byte-identical to a writing import's, repeated same-date lines included — so
/// a second import of the same statement has nothing to propose.
#[tokio::test]
async fn a_second_import_of_the_same_statement_finds_nothing_new() {
    require_hledger!();
    let tree = split_year();
    let (_, staged) = upload(&tree, "bank.csv", RAGGED_STATEMENT.as_bytes().to_vec()).await;
    let id = staged["stageId"].as_str().expect("a stageId");

    let (status, response) = post(&tree, "/api/import/commit", split_year_commit_body(id)).await;
    assert_eq!(status, StatusCode::OK, "{response}");
    assert_eq!(response["imported"], json!(2), "{response}");
    assert_eq!(
        std::fs::read_to_string(tree.path("import/.latest.bank.csv"))
            .expect("hledger must have written the dedup marker")
            .trim(),
        "2026-03-03",
        "the marker must hold the newest imported date"
    );

    // A second run of the whole flow proposes nothing, and a second commit adds
    // nothing to the journal.
    let after_first = std::fs::read_to_string(tree.path("2026/2026.journal")).expect("target");
    let (_, staged) = upload(&tree, "bank.csv", RAGGED_STATEMENT.as_bytes().to_vec()).await;
    let id = staged["stageId"].as_str().expect("a stageId");
    let (status, second) = post(&tree, "/api/import/dry-run", split_year_body(id)).await;
    assert_eq!(status, StatusCode::OK, "{second}");
    assert_eq!(second["count"], json!(0), "{second}");
    assert_eq!(as_text(&second["entries"]).trim(), "", "{second}");

    let (status, response) = post(&tree, "/api/import/commit", split_year_commit_body(id)).await;
    assert_eq!(status, StatusCode::OK, "{response}");
    assert_eq!(response["imported"], json!(0), "{response}");
    assert_eq!(
        std::fs::read_to_string(tree.path("2026/2026.journal")).expect("target"),
        after_first,
        "an import with nothing to import must append nothing at all"
    );
}

/// **A `separator ;` rules file reads its statement.** Ledgeline stages
/// every statement as a comma-separated CSV, so the rules file's separator
/// describes the bank's file, not the staged one. hledger applied it to the
/// staged copy and read each row as one field; the engine sets it aside.
#[tokio::test]
async fn a_semicolon_separator_rules_file_reads_the_staged_statement() {
    let tree = Tree::bare();
    std::fs::write(
        tree.path("import/bank.csv.rules"),
        "separator ;\nskip 1\nfields date, description, amount\ncurrency $\n\
         account1 assets:bank:checking\naccount2 expenses:unknown\n",
    )
    .expect("write rules");
    let statement = "Date;Description;Amount\n2026-01-15;ACME, INC;-12.50\n2026-01-16;SHOP;-3.25\n";
    let (_, staged) = upload(&tree, "bank.csv", statement.as_bytes().to_vec()).await;
    let id = staged["stageId"].as_str().expect("a stageId");

    let (status, response) = post(
        &tree,
        "/api/import/dry-run",
        dry_run_body(id, "import/bank.csv.rules"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{response}");
    assert_eq!(response["count"], json!(2), "{response}");
    let entries = as_text(&response["entries"]);
    assert!(entries.contains("2026-01-15 ACME, INC"), "{entries}");
    assert!(entries.contains("$-12.50"), "{entries}");
    assert!(entries.contains("$-3.25"), "{entries}");
}

/// **A conversion is written with the cost hledger infers, unless the
/// `importExplicitCosts` setting is off.** A statement moving dollars into
/// euros makes entries balanced by two commodities. By default the dry run
/// (and so the commit) writes the cost (`@@`), grouped and marked as the
/// journal's `commodity` directives write each commodity; with the setting
/// off, the amounts alone.
#[tokio::test]
async fn an_imported_conversion_writes_its_cost_unless_the_setting_is_off() {
    let tree = Tree::bare();
    std::fs::write(
        tree.path("main.journal"),
        format!("commodity $1,000.00\ncommodity 1.000,00 EUR\n\n{OPENING}"),
    )
    .expect("rewrite the journal");
    std::fs::write(
        tree.path("import/bank.csv.rules"),
        "skip 1\nfields date, description, usd, eur\n\
         account1 assets:bank:checking\namount1 %usd\ncurrency1 $\n\
         account2 assets:bank:euro\namount2 %eur\ncurrency2 EUR\n",
    )
    .expect("write rules");
    let tree = Tree {
        state: open_journal(tree.path("main.journal")).expect("reopens"),
        dir: tree.dir,
    };
    let statement = "Date,Description,USD,EUR\n2026-01-15,Exchange,-1000.00,925.50\n";
    async fn dry_run(tree: &Tree, statement: &str) -> Value {
        let (_, staged) = upload(tree, "bank.csv", statement.as_bytes().to_vec()).await;
        let id = staged["stageId"].as_str().expect("a stageId");
        let (status, response) = post(
            tree,
            "/api/import/dry-run",
            dry_run_body(id, "import/bank.csv.rules"),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{response}");
        response
    }

    let response = dry_run(&tree, statement).await;
    let entries = as_text(&response["entries"]);
    assert!(entries.contains("$-1,000.00 @@ 925,50 EUR\n"), "{response}");

    std::fs::write(
        tree.path("ledgeline.toml"),
        "[ui]\nimportExplicitCosts = false\n",
    )
    .expect("turn the setting off");
    let tree = Tree {
        state: open_journal(tree.path("main.journal")).expect("reopens"),
        dir: tree.dir,
    };
    let response = dry_run(&tree, statement).await;
    let entries = as_text(&response["entries"]);
    assert!(entries.contains("$-1,000.00\n"), "{response}");
    assert!(!entries.contains('@'), "{response}");
}

/// **The entries Ledgeline appends are the entries `hledger import` appends.**
///
/// The same statement is imported into a copy of the same journal by
/// `hledger import` itself, and the two journals are compared by value under
/// the oracle's equivalence rule (same dates, accounts, amounts and signs;
/// spacing and spelling may differ). The native engine writes with core's
/// writer, so the text is not hledger's; what it means must be.
///
/// Note the amounts it pins: `$-405` and `$165.2`, the CSV's own spelling,
/// unpadded, which the writer keeps as hledger does.
#[tokio::test]
async fn the_appended_entries_are_hledgers_own_import() {
    require_hledger!();
    let tree = Tree::with_rules();
    let (_, staged) = upload(&tree, "bank.csv", RAGGED_STATEMENT.as_bytes().to_vec()).await;
    let id = staged["stageId"].as_str().expect("a stageId");

    let before = std::fs::read_to_string(tree.path("main.journal")).expect("journal");
    let mut body = dry_run_body(id, "import/bank.csv.rules");
    body["writeAssertion"] = json!(false);
    let (status, response) = post(&tree, "/api/import/commit", body).await;
    assert_eq!(status, StatusCode::OK, "{response}");
    let ours = std::fs::read_to_string(tree.path("main.journal")).expect("journal");

    // The oracle: a pristine copy of the same journal, imported into by hledger
    // itself, from a copy of the same CSV in a directory of its own so the two
    // runs cannot share a `.latest`.
    let oracle = TempDir::new().expect("temp dir");
    std::fs::write(oracle.path().join("main.journal"), &before).expect("write");
    std::fs::copy(tree.path("import/bank.csv"), oracle.path().join("bank.csv"))
        .expect("copy the written csv");
    std::fs::copy(
        tree.path("import/bank.csv.rules"),
        oracle.path().join("bank.csv.rules"),
    )
    .expect("copy the rules file");
    let hledger = resolve_hledger();
    let output = hledger
        .invoke([
            "--ignore-assertions".as_ref(),
            "-f".as_ref(),
            oracle.path().join("main.journal").as_os_str(),
        ])
        .arg("import")
        // The layout our import asks for: hledger 2's own default aligns
        // amounts at column 53, and we keep 1.x's.
        .args(hledger.hledger1_layout())
        .arg("--rules")
        .arg(oracle.path().join("bank.csv.rules"))
        .arg(oracle.path().join("bank.csv"))
        .run()
        .expect("hledger runs");
    assert!(output.success(), "{}", output.stderr_lossy());
    let theirs = std::fs::read_to_string(oracle.path().join("main.journal")).expect("journal");

    let canon = |text: &str| {
        ledgeline_core::oracle::from_journal(
            &ledgeline_core::parse_journal(text, "main.journal").expect("the journal parses"),
        )
    };
    let differences = ledgeline_core::oracle::compare(&canon(&theirs), &canon(&ours));
    assert!(
        differences.is_empty(),
        "our import must mean what hledger's does: {differences:?}\n--- ours ---\n{ours}\n--- hledger's ---\n{theirs}"
    );
    // The framing is hledger's: the old bytes untouched, a newline, the
    // entries, no trailing blank line.
    assert!(ours.starts_with(&before), "{ours}");
    assert!(ours[before.len()..].starts_with('\n'), "{ours}");
    assert!(!ours.ends_with("\n\n"), "{ours}");
    // And specifically: the CSV's own spelling survives, unpadded.
    assert!(ours.contains("$-405\n"), "{ours}");
    assert!(ours.contains("$165.2\n"), "{ours}");
}

/// **A failed catch-up undoes the import rather than leaving a duplicate
/// waiting to happen.**
///
/// The one new failure the append-it-ourselves shape introduces, and the reason
/// it is worth a stub: if `--catchup` fails after the append, the entries are in
/// the journal while `.latest` still points at the previous import — so the next
/// import of that statement proposes the same rows again, and three extra
/// transactions dated last month are exactly the kind of thing nobody notices.
///
/// A real hledger cannot be made to fail there on demand, so the binary is a
/// four-line shell script that proposes happily and refuses to catch up. What is
/// under test is entirely ours: the roll-back, and the error that names what
/// happened. Unix-only for the same reason: Windows runs no shell script.
#[cfg(unix)]
#[tokio::test]
async fn a_failed_catch_up_rolls_the_import_back() {
    let dir = TempDir::new().expect("temp dir");
    let stub = dir.path().join("hledger");
    std::fs::write(
        &stub,
        "#!/bin/sh\ncase \"$*\" in\n\
         *--version*) echo 'hledger 1.52, stub' ;;\n\
         *--catchup*) echo 'stub: the state file could not be written' >&2; exit 1 ;;\n\
         *--dry-run*) printf '2026-02-01 STUB\\n    assets:bank:checking  $-1.00\\n\
         \x20   expenses:unknown       $1.00\\n\\n'; \
         echo 'would import 1 new transactions from bank.csv:' >&2 ;;\n\
         esac\nexit 0\n",
    )
    .expect("write stub");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    }
    prefer_hledger(dir.path());
    run_child(
        "catch_up_rollback_child",
        &[
            ("LEDGELINE_HLEDGER", &stub),
            ("LEDGELINE_CONFIG_DIR", dir.path()),
            (CHILD_DIR_ENV, dir.path()),
        ],
    );
}

/// See [`a_failed_catch_up_rolls_the_import_back`].
#[cfg(unix)]
#[tokio::test]
#[ignore = "driven by a_failed_catch_up_rolls_the_import_back"]
async fn catch_up_rollback_child() {
    let tree = Tree::with_rules();
    let before = std::fs::read(tree.path("main.journal")).expect("journal");

    let (_, staged) = upload(&tree, "bank.csv", STATEMENT.as_bytes().to_vec()).await;
    let id = staged["stageId"].as_str().expect("a stageId");
    let mut body = dry_run_body(id, "import/bank.csv.rules");
    body["writeAssertion"] = json!(false);
    let (status, response) = post(&tree, "/api/import/commit", body).await;

    assert_eq!(
        status,
        StatusCode::INTERNAL_SERVER_ERROR,
        "a commit that could not record its dedup state must not report success: {response}"
    );
    let message = as_text(&response);
    assert!(
        message.contains("undone") && message.contains("main.journal"),
        "the error must say the import was undone, and name the file: {message}"
    );
    assert!(
        message.contains("the state file could not be written"),
        "hledger's own words must reach the user: {message}"
    );

    assert_eq!(
        std::fs::read(tree.path("main.journal")).expect("journal"),
        before,
        "the journal must be byte-identical to what it was before the commit"
    );
    // The CSV stays where it was written — the same thing a failed import has
    // always left behind, and the file the user asked to keep.
    assert!(tree.path("import/bank.csv").is_file());
}

/// A stub hledger that proposes one row, catches up happily — and, the first
/// time it is asked to preview an import into `main.journal`, runs `action`
/// against that journal (`$journal`) first. That is the window the commit used
/// to leave open: after it read `before`, during the hledger runs, before it
/// wrote `before + appended`. A shell script, so it and its tests are
/// Unix-only.
#[cfg(unix)]
fn meddling_stub(dir: &Path, action: &str) -> PathBuf {
    let stub = dir.join("hledger");
    std::fs::write(
        &stub,
        format!(
            "#!/bin/sh\njournal=''; prev=''\n\
             for arg in \"$@\"; do [ \"$prev\" = '-f' ] && journal=\"$arg\"; prev=\"$arg\"; done\n\
             case \"$*\" in\n\
             *--version*) echo 'hledger 1.52, stub' ;;\n\
             *--catchup*) ;;\n\
             *--dry-run*)\n\
             case \"$journal\" in */main.journal)\n\
             marker=\"$(dirname \"$journal\")/.stub-meddled\"\n\
             if [ ! -e \"$marker\" ]; then : > \"$marker\"; {action}; fi ;;\n\
             esac\n\
             printf '2026-02-01 STUB\\n    assets:bank:checking  $-1.00\\n\
             \x20   expenses:unknown       $1.00\\n\\n'\n\
             echo 'would import 1 new transactions from bank.csv:' >&2 ;;\n\
             esac\nexit 0\n"
        ),
    )
    .expect("write stub");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    }
    stub
}

/// **The lost update.** The user saves an edit to the journal while the commit's
/// hledger runs are in flight. The commit used to write `before + appended`
/// over it; now the journal write is pinned to the bytes `before` was, so it is
/// a `409` and the user's edit survives.
#[cfg(unix)]
#[tokio::test]
async fn an_edit_saved_during_the_import_is_not_overwritten() {
    let dir = TempDir::new().expect("temp dir");
    let stub = meddling_stub(
        dir.path(),
        "printf '; saved by the user mid-import\\n' >> \"$journal\"",
    );
    prefer_hledger(dir.path());
    run_child(
        "edit_during_import_child",
        &[
            ("LEDGELINE_HLEDGER", &stub),
            ("LEDGELINE_CONFIG_DIR", dir.path()),
            (CHILD_DIR_ENV, dir.path()),
        ],
    );
}

/// See [`an_edit_saved_during_the_import_is_not_overwritten`].
#[cfg(unix)]
#[tokio::test]
#[ignore = "driven by an_edit_saved_during_the_import_is_not_overwritten"]
async fn edit_during_import_child() {
    let tree = Tree::with_rules();
    let (_, staged) = upload(&tree, "bank.csv", STATEMENT.as_bytes().to_vec()).await;
    let id = staged["stageId"].as_str().expect("a stageId");
    let mut body = dry_run_body(id, "import/bank.csv.rules");
    body["writeAssertion"] = json!(false);
    let (status, response) = post(&tree, "/api/import/commit", body).await;

    assert_eq!(status, StatusCode::CONFLICT, "{response}");
    let journal = std::fs::read_to_string(tree.path("main.journal")).expect("journal");
    assert_eq!(
        journal,
        format!("{OPENING}; saved by the user mid-import\n"),
        "the user's edit survives and nothing was appended over it"
    );
}

/// **The TOCTOU itself.** A symlink to another file — with the journal's exact
/// bytes, so no content check can tell — is swapped in at the journal's path
/// during the hledger runs. The commit used to follow it and append the
/// statement (payees and all) to the link's target. Now it is a `409` and the
/// target is untouched.
#[cfg(unix)]
#[tokio::test]
async fn a_symlink_swapped_in_during_the_import_is_not_written_through() {
    let dir = TempDir::new().expect("temp dir");
    let stub = meddling_stub(
        dir.path(),
        "d=$(dirname \"$journal\"); cp \"$journal\" \"$d/victim.rc\"; \
         mv \"$journal\" \"$d/moved-aside.journal\"; ln -s \"$d/victim.rc\" \"$journal\"",
    );
    prefer_hledger(dir.path());
    run_child(
        "symlink_swap_during_import_child",
        &[
            ("LEDGELINE_HLEDGER", &stub),
            ("LEDGELINE_CONFIG_DIR", dir.path()),
            (CHILD_DIR_ENV, dir.path()),
        ],
    );
}

/// See [`a_symlink_swapped_in_during_the_import_is_not_written_through`].
#[cfg(unix)]
#[tokio::test]
#[ignore = "driven by a_symlink_swapped_in_during_the_import_is_not_written_through"]
async fn symlink_swap_during_import_child() {
    let tree = Tree::with_rules();
    let (_, staged) = upload(&tree, "bank.csv", STATEMENT.as_bytes().to_vec()).await;
    let id = staged["stageId"].as_str().expect("a stageId");
    let mut body = dry_run_body(id, "import/bank.csv.rules");
    body["writeAssertion"] = json!(false);
    let (status, response) = post(&tree, "/api/import/commit", body).await;

    assert_eq!(status, StatusCode::CONFLICT, "{response}");
    assert!(
        std::fs::symlink_metadata(tree.path("main.journal"))
            .expect("lstat")
            .file_type()
            .is_symlink(),
        "the stub really did swap the link in"
    );
    assert_eq!(
        std::fs::read_to_string(tree.path("victim.rc")).expect("victim"),
        OPENING,
        "the link's target is byte-identical: nothing was appended through it"
    );
}

// ===========================================================================
// save-csv — the no-rules-file path
// ===========================================================================

/// **"Even if no rules file applies, they can store the csv."** The converted
/// CSV is written, no journal is touched, and the response says so.
///
/// Hermetic: nothing on this path runs hledger, which is the point — a statement
/// no rules file fits is still worth keeping, and a user with no hledger at all
/// can still get the conversion out.
#[tokio::test]
async fn save_csv_writes_the_converted_file_and_nothing_else() {
    let tree = Tree::bare();
    let before = tree.snapshot();
    let (status, staged) = upload(&tree, "bank.csv", STATEMENT.as_bytes().to_vec()).await;
    assert_eq!(status, StatusCode::OK, "{staged}");
    let id = staged["stageId"].as_str().expect("a stageId");
    // No rules file exists in this tree, so this is the state the route is FOR.
    assert_eq!(staged["candidates"], json!([]), "{staged}");

    let (status, response) = post(
        &tree,
        "/api/import/save-csv",
        json!({"stageId": id, "csvPath": "import/bank.csv"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{response}");
    assert_eq!(response["csvWritten"], json!("import/bank.csv"));
    // No journal was touched, so the response does not pretend one was.
    assert!(response.get("journalWritten").is_none(), "{response}");
    assert!(response.get("imported").is_none(), "{response}");

    assert_eq!(
        changed(&before, &tree.snapshot()),
        vec!["import/bank.csv".to_string()],
        "exactly one file may appear, and it is the CSV"
    );
    assert_eq!(
        std::fs::read_to_string(tree.path("import/bank.csv")).expect("the csv"),
        STATEMENT,
        "the bytes written are the CONVERTED csv"
    );
    assert_no_absolute_path(&tree, &response.to_string(), "save-csv");
}

/// The same three handle rules a commit obeys: shape first, then confinement,
/// and a destination that is not a plain `.csv` inside the journal's directory
/// is refused without saying why in a way that could be probed.
#[tokio::test]
async fn save_csv_refuses_a_destination_outside_the_journal_directory() {
    let tree = Tree::bare();
    let (_, staged) = upload(&tree, "bank.csv", STATEMENT.as_bytes().to_vec()).await;
    let id = staged["stageId"].as_str().expect("a stageId");

    for csv_path in [
        "../escape.csv",
        "/etc/passwd.csv",
        "import/../../escape.csv",
        "main.journal",
        "import/bank.csv.rules",
    ] {
        let (status, response) = post(
            &tree,
            "/api/import/save-csv",
            json!({"stageId": id, "csvPath": csv_path}),
        )
        .await;
        assert!(
            status == StatusCode::BAD_REQUEST || status == StatusCode::NOT_FOUND,
            "{csv_path:?} must be refused, got {status} {response}"
        );
        assert_no_absolute_path(&tree, &as_text(&response), csv_path);
    }

    // An unknown stage is the same 404 every other route gives it.
    let (status, _) = post(
        &tree,
        "/api/import/save-csv",
        json!({"stageId": "0123456789abcdef0123456789abcdef", "csvPath": "import/bank.csv"}),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // And the body is closed: a `rulesId` here is a client that thinks this
    // route imports something.
    let (status, _) = post(
        &tree,
        "/api/import/save-csv",
        json!({"stageId": id, "csvPath": "import/bank.csv", "rulesId": "import/bank.csv.rules"}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

/// An existing CSV destination is overwritten with the converted upload, and it
/// is the only file written. Nothing is refused for having been edited, and the
/// response says nothing about version control.
#[tokio::test]
async fn save_csv_overwrites_the_destination_and_writes_nothing_else() {
    let tree = Tree::with_rules();
    std::fs::write(tree.path("import/bank.csv"), "an earlier, edited copy\n").expect("seed");

    let (_, staged) = upload(&tree, "bank.csv", STATEMENT.as_bytes().to_vec()).await;
    let id = staged["stageId"].as_str().expect("a stageId");
    let before = tree.snapshot();
    let (status, response) = post(
        &tree,
        "/api/import/save-csv",
        json!({"stageId": id, "csvPath": "import/bank.csv"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{response}");
    assert_eq!(response, json!({"csvWritten": "import/bank.csv"}));
    assert_eq!(changed(&before, &tree.snapshot()), ["import/bank.csv"]);
    let csv = std::fs::read_to_string(tree.path("import/bank.csv")).expect("csv");
    assert!(!csv.contains("an earlier, edited copy"), "{csv}");
}

// ===========================================================================
// Layer 5 — no absolute path in any response
// ===========================================================================

/// The rule the whole no-disclosure posture rests on, applied to every route
/// this module added. hledger puts absolute paths in its output;
/// the responses that carry that output must not.
#[tokio::test]
async fn no_import_response_body_contains_an_absolute_path() {
    let tree = Tree::with_rules();
    let mut bodies: Vec<(String, String)> = Vec::new();

    let (_, capabilities) = get(&tree, "/api/import/capabilities").await;
    bodies.push(("capabilities".to_string(), capabilities.to_string()));

    let (_, staged) = upload(&tree, "bank.csv", STATEMENT.as_bytes().to_vec()).await;
    bodies.push(("stage".to_string(), staged.to_string()));
    let id = staged["stageId"].as_str().expect("a stageId").to_string();

    for (name, response) in [
        (
            "stage/pdf",
            upload(&tree, "s.pdf", b"%PDF-1.7\n".to_vec()).await,
        ),
        (
            "dry-run",
            post(
                &tree,
                "/api/import/dry-run",
                dry_run_body(&id, "import/bank.csv.rules"),
            )
            .await,
        ),
        (
            "dry-run/unknown-rules",
            post(
                &tree,
                "/api/import/dry-run",
                dry_run_body(&id, "nope.rules"),
            )
            .await,
        ),
        (
            "save-csv",
            post(
                &tree,
                "/api/import/save-csv",
                json!({"stageId": &id, "csvPath": "import/saved.csv"}),
            )
            .await,
        ),
        (
            "save-csv/outside",
            post(
                &tree,
                "/api/import/save-csv",
                json!({"stageId": &id, "csvPath": "../escape.csv"}),
            )
            .await,
        ),
        (
            "sort",
            post(
                &tree,
                "/api/import/sort",
                json!({"journalId": "main.journal"}),
            )
            .await,
        ),
        (
            "sort/unknown",
            post(
                &tree,
                "/api/import/sort",
                json!({"journalId": "../escape.journal"}),
            )
            .await,
        ),
    ] {
        bodies.push((name.to_string(), response.1.to_string()));
    }

    if std::env::var_os(IMPORT_CHECK).is_some() {
        let mut body = dry_run_body(&id, "import/bank.csv.rules");
        body["writeAssertion"] = json!(false);
        let (_, committed) = post(&tree, "/api/import/commit", body).await;
        bodies.push(("commit".to_string(), committed.to_string()));
    }

    for (name, body) in bodies {
        assert_no_absolute_path(&tree, &body, &name);
    }
}

/// Assert `body` discloses neither the scratch tree nor the staging area.
///
/// Both spellings of each, because on macOS the temp directory canonicalizes
/// through a symlink (`/var/folders/…` vs `/private/var/folders/…`) and a
/// subprocess may report either.
fn assert_no_absolute_path(tree: &Tree, body: &str, what: &str) {
    let mut secrets = vec![
        tree.dir.path().to_path_buf(),
        std::env::temp_dir(),
        fixtures_dir(),
    ];
    let canonical: Vec<PathBuf> = secrets
        .iter()
        .filter_map(|p| p.canonicalize().ok())
        .collect();
    secrets.extend(canonical);
    for secret in secrets {
        let rendered = secret.to_string_lossy().into_owned();
        // A JSON body is escaped, so check the escaped spelling too.
        for spelling in [rendered.clone(), rendered.replace('/', "\\/")] {
            assert!(
                !body.contains(&spelling),
                "{what} discloses {spelling}:\n{body}"
            );
        }
    }
}

// ===========================================================================
// Test-process plumbing
// ===========================================================================

/// A resolved real hledger, for the tests that need one. Only ever called behind
/// [`require_hledger`].
fn resolve_hledger() -> Hledger {
    hledger::resolve(&Prefs::default(), &app_dirs::AppDirs::from_env()).unwrap_or_else(|error| {
        panic!("{IMPORT_CHECK} is set but no usable hledger was found: {error}")
    })
}

/// The scratch directory a parent handed this child.
fn child_dir() -> PathBuf {
    std::env::var_os(CHILD_DIR_ENV)
        .or_else(|| std::env::var_os("LEDGELINE_CONFIG_DIR"))
        .map(PathBuf::from)
        .expect("a child test must be given its scratch directory")
}

/// Send imports to hledger (the hidden `engine` preference) in the global
/// config folder `dir`.
fn prefer_hledger(dir: &Path) {
    std::fs::write(
        dir.join(ledgeline_core::ui_prefs::GLOBAL_FILE),
        "engine = \"hledger\"\n",
    )
    .expect("write ui-prefs.toml");
}

/// Re-execute this test binary, running exactly the `#[ignore]`d test named
/// `test_name` with `env` applied to the child alone.
///
/// The environment variables this suite drives — `$LEDGELINE_HLEDGER`,
/// `$LEDGELINE_CONFIG_DIR` — are process-global, and libtest runs tests on
/// threads of ONE process. `std::env::set_var` is `unsafe` in edition 2024
/// precisely because it is not thread-safe, and this codebase does not use
/// `unsafe`. A child gets a pristine, private environment and exercises the real
/// `std::env::var_os` path rather than a test-only seam around it. The same
/// mechanism, and the same reasoning, as `tests/prefs.rs`.
fn run_child(test_name: &str, env: &[(&str, &Path)]) {
    let exe = std::env::current_exe().expect("locate this test binary");
    let mut command = Command::new(exe);
    command.args([test_name, "--exact", "--ignored", "--test-threads=1"]);
    command.env_remove("LEDGELINE_CONFIG_DIR");
    command.env_remove("LEDGELINE_HLEDGER");
    command.env_remove(CHILD_DIR_ENV);
    for (key, value) in env {
        command.env(key, value);
    }
    let output = command
        .output()
        .expect("re-run this test binary as a child");
    assert!(
        output.status.success(),
        "child test `{test_name}` failed\n--- stdout ---\n{}\n--- stderr ---\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
}

// ---------------------------------------------------------------------------
// hledger.conf — the second home an alias can live in, and command-line parity
// ---------------------------------------------------------------------------

/// The `--alias` line a config file needs for [`ALIAS_STATEMENT`].
///
/// Note the shape: a regular expression with `.` where the bank's name has
/// spaces, because **hledger's config parser splits on whitespace and ignores
/// quotes** — both `--alias="…"` and `--alias='…'` are parse errors, verified.
/// `.` matches a space, so this is the only spelling that survives the file and
/// still matches. `hledger_conf::conf_argument` is what produces it.
const CONF_ALIAS: &str = "/^PW.Roth.IRA.-.3077($|:)/=assets:morganstanley:pw-roth-ira\\1";

/// `Tree::bare` plus the statement-account rules file, and no journal alias —
/// the baseline the config-file tests add to.
fn conf_tree(journal: &str) -> Tree {
    let tree = Tree::bare();
    std::fs::write(tree.path("main.journal"), journal).expect("write journal");
    std::fs::copy(
        fixtures_dir().join("import/match/statement-account.csv.rules"),
        tree.path("import/bank.csv.rules"),
    )
    .expect("copy the rules fixture");
    let state = open_journal(tree.path("main.journal")).expect("the scratch journal opens");
    Tree {
        dir: tree.dir,
        state,
    }
}

/// Stage [`ALIAS_STATEMENT`] and dry-run it, returning the preview.
async fn alias_preview(tree: &Tree) -> Value {
    let (status, staged) = upload(tree, "bank.csv", ALIAS_STATEMENT.as_bytes().to_vec()).await;
    assert_eq!(status, StatusCode::OK, "{staged}");
    let id = staged["stageId"].as_str().expect("a stageId").to_string();
    let (status, preview) = post(
        tree,
        "/api/import/dry-run",
        dry_run_body(&id, "import/bank.csv.rules"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    preview
}

/// **The divergence notice.** A journal alias reaches this import; nothing would
/// reach a command-line one; the dry run says so before anything is written.
///
/// The verdict is MEASURED — the engine repeats the import with exactly the
/// aliases a config file supplies (here, none) and diffs — so this asserts
/// hledger's own answer rather than a string comparison of alias spellings.
#[tokio::test]
async fn a_journal_only_alias_raises_the_command_line_divergence() {
    require_hledger!();
    let tree = alias_tree();
    let preview = alias_preview(&tree).await;

    let cli = &preview["aliases"]["cli"];
    assert_eq!(cli["matches"], json!(false), "{preview}");
    assert_eq!(
        cli["differences"],
        json!([{"from": BANK_SPEAK, "to": MAPPED}]),
        "the notice must name the accounts that would differ: {preview}"
    );
    // No config file at all, so nothing to report and everything to offer.
    assert_eq!(cli["confPath"], json!(null));
    assert_eq!(cli["writable"], json!(true));
    assert_eq!(
        cli["revision"],
        json!(""),
        "no file yet is the empty revision"
    );
    // The exact line the fix would write, shown BEFORE it is pressed: the
    // conversion widens what the pattern matches (a `.` matches any character,
    // and a regex alias is case-insensitive where a plain one is not).
    assert_eq!(cli["additions"], json!([CONF_ALIAS]), "{preview}");
    assert_eq!(cli["refusals"], json!([]));
}

/// A config file that already supplies the mapping makes the notice disappear —
/// and the alias reaches the import through the config rather than the journal.
#[tokio::test]
async fn a_config_declared_alias_is_forwarded_and_parity_holds() {
    require_hledger!();
    // No `alias` directive in the journal at all. Everything below comes from
    // the config file.
    let tree = conf_tree(OPENING);
    std::fs::write(tree.path("hledger.conf"), format!("--alias={CONF_ALIAS}\n"))
        .expect("write hledger.conf");

    let preview = alias_preview(&tree).await;
    let entries = preview["entries"].as_str().expect("entries");
    assert!(
        entries.contains(MAPPED) && !entries.contains(BANK_SPEAK),
        "the config's alias must reach the import: {entries}"
    );
    // Ledgeline applies exactly what a terminal would, so there is nothing to
    // warn about.
    assert_eq!(
        preview["aliases"]["cli"]["matches"],
        json!(true),
        "{preview}"
    );
    assert_eq!(preview["aliases"]["cli"]["confPath"], json!("hledger.conf"));
    assert_eq!(preview["aliases"]["cli"]["differences"], json!([]));
}

/// A config file whose `--alias` and a journal `alias` describe the same account
/// leaves the CONFIG's answer standing, because that is the answer a terminal
/// gives. Ledgeline agreeing with the command line is the whole point; agreeing
/// with it in the opposite direction would be a second divergence.
#[tokio::test]
async fn the_config_wins_where_it_and_the_journal_disagree() {
    require_hledger!();
    let tree = conf_tree(&format!(
        "alias PW Roth IRA - 3077 = assets:from:journal\n\n{OPENING}"
    ));
    std::fs::write(
        tree.path("hledger.conf"),
        "--alias=/^PW.Roth.IRA.-.3077($|:)/=assets:from:config\\1\n",
    )
    .expect("write hledger.conf");

    let preview = alias_preview(&tree).await;
    let entries = preview["entries"].as_str().expect("entries");
    assert!(entries.contains("assets:from:config"), "{entries}");
    assert!(!entries.contains("assets:from:journal"), "{entries}");
    assert_eq!(
        preview["aliases"]["cli"]["matches"],
        json!(true),
        "{preview}"
    );
}

/// A config file in force from ABOVE the journal's directory is read and
/// reported by a relative handle — never an absolute path, and never written to.
#[tokio::test]
async fn a_config_above_the_journal_directory_is_read_and_reported_relatively() {
    require_hledger!();
    let outer = TempDir::new().expect("temp dir");
    let books = outer.path().join("books");
    std::fs::create_dir(&books).expect("books dir");
    std::fs::write(books.join("main.journal"), OPENING).expect("journal");
    std::fs::create_dir(books.join("import")).expect("import dir");
    std::fs::copy(
        fixtures_dir().join("import/match/statement-account.csv.rules"),
        books.join("import/bank.csv.rules"),
    )
    .expect("copy the rules fixture");
    // One level up from the journal — exactly where hledger would find it.
    std::fs::write(
        outer.path().join("hledger.conf"),
        format!("--alias={CONF_ALIAS}\n"),
    )
    .expect("write hledger.conf");

    let state = open_journal(books.join("main.journal")).expect("opens");
    let tree = Tree { dir: outer, state };

    let preview = alias_preview(&tree).await;
    let cli = &preview["aliases"]["cli"];
    assert_eq!(cli["confPath"], json!("../hledger.conf"), "{preview}");
    assert_eq!(cli["confOutside"], json!(true));
    // Read, so the mapping applies and there is no divergence to report.
    assert_eq!(cli["matches"], json!(true), "{preview}");
    let body = preview.to_string();
    assert!(
        !body.contains(tree.dir.path().to_str().expect("utf-8")),
        "no absolute path may appear anywhere in a response: {body}"
    );
}

/// Post the one-click fix with the revision a preview reported, returning the
/// write's body.
async fn write_conf(tree: &Tree, preview: &Value) -> Value {
    let revision = preview["aliases"]["cli"]["revision"]
        .as_str()
        .expect("a revision");
    let (status, written) = post(
        tree,
        "/api/import/hledger-conf",
        json!({"revision": revision}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{written}");
    written
}

/// A config past `hledger_conf::MAX_CONF_ALIASES`: the import is given only the
/// first 200, so the line past the cap does not reach it and the divergence is
/// real — but the line IS in the file, so the fix must not offer to add it. The
/// preview lists exactly what the write then adds: nothing.
#[tokio::test]
async fn an_alias_past_the_forwarding_cap_is_not_offered_again() {
    require_hledger!();
    let tree = alias_tree();
    let fillers: String = (0..200)
        .map(|i| format!("--alias=filler{i}=elsewhere{i}\n"))
        .collect();
    std::fs::write(
        tree.path("hledger.conf"),
        format!("{fillers}--alias={CONF_ALIAS}\n"),
    )
    .expect("write hledger.conf");

    let preview = alias_preview(&tree).await;
    let cli = &preview["aliases"]["cli"];
    assert_eq!(cli["matches"], json!(false), "{preview}");
    assert_eq!(cli["confUnforwarded"], json!(1), "{preview}");
    assert_eq!(
        cli["additions"],
        json!([]),
        "a line already in the file is not missing, cap or no cap: {preview}"
    );

    let written = write_conf(&tree, &preview).await;
    assert_eq!(written["added"], cli["additions"], "{written}");
    assert_eq!(written["created"], json!(false));
}

/// A config in force from the PARENT directory already maps one alias, and the
/// journal declares a second. The fix writes `hledger.conf` beside the journal,
/// which shadows the parent's entirely — so that new file needs BOTH lines, and
/// the preview must list both, not just the one the parent lacks.
#[tokio::test]
async fn a_parent_config_does_not_shrink_what_the_fix_offers() {
    require_hledger!();
    let outer = TempDir::new().expect("temp dir");
    let books = outer.path().join("books");
    std::fs::create_dir_all(books.join("import")).expect("books dir");
    std::fs::write(
        books.join("main.journal"),
        format!(
            "alias PW Roth IRA - 3077 = assets:morganstanley:pw-roth-ira\n\
             alias income:dividends = income:investing:dividends\n\n{OPENING}"
        ),
    )
    .expect("journal");
    std::fs::copy(
        fixtures_dir().join("import/match/statement-account.csv.rules"),
        books.join("import/bank.csv.rules"),
    )
    .expect("copy the rules fixture");
    std::fs::write(
        outer.path().join("hledger.conf"),
        format!("--alias={CONF_ALIAS}\n"),
    )
    .expect("write the parent hledger.conf");
    let state = open_journal(books.join("main.journal")).expect("opens");
    let tree = Tree { dir: outer, state };

    let preview = alias_preview(&tree).await;
    let cli = &preview["aliases"]["cli"];
    assert_eq!(cli["confPath"], json!("../hledger.conf"), "{preview}");
    assert_eq!(cli["matches"], json!(false), "{preview}");
    assert_eq!(cli["revision"], json!(""), "no file beside the journal yet");
    let additions = cli["additions"].as_array().expect("additions");
    assert_eq!(additions.len(), 2, "{preview}");
    assert_eq!(additions[0], json!(CONF_ALIAS), "{preview}");

    let written = write_conf(&tree, &preview).await;
    assert_eq!(written["created"], json!(true), "{written}");
    assert_eq!(
        written["added"], cli["additions"],
        "the preview must list what the write adds: {written}"
    );
}

/// **The whole point, end to end.** The one-click fix writes a config file that
/// a REAL command-line `hledger import` then honours.
///
/// The last step deliberately uses `std::process::Command` with a working
/// directory rather than this crate's `Invocation`, because `Invocation` always
/// passes `--no-conf` and sets no working directory — which is correct for
/// Ledgeline and exactly wrong for simulating a person in a terminal. This is
/// the user typing `hledger import` in their books directory.
#[tokio::test]
async fn the_one_click_fix_writes_a_config_a_real_cli_import_honours() {
    require_hledger!();
    let tree = alias_tree();

    // 1. The divergence is reported.
    let preview = alias_preview(&tree).await;
    let cli = &preview["aliases"]["cli"];
    assert_eq!(cli["matches"], json!(false), "{preview}");
    let revision = cli["revision"].as_str().expect("a revision").to_string();

    // 2. The fix is applied. The body carries the revision and NOTHING else —
    //    what to write is recomputed by the engine from the journal's own alias
    //    directives, so this route is not a write-arbitrary-text primitive.
    let (status, written) = post(
        &tree,
        "/api/import/hledger-conf",
        json!({"revision": revision}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{written}");
    assert_eq!(written["confPath"], json!("hledger.conf"));
    assert_eq!(written["created"], json!(true));
    assert_eq!(written["added"], json!([CONF_ALIAS]));

    // 3. It landed beside the journal, and nowhere else.
    let conf = std::fs::read_to_string(tree.path("hledger.conf")).expect("hledger.conf");
    assert!(conf.contains(&format!("--alias={CONF_ALIAS}")), "{conf}");

    // 4. A REAL command-line import now maps the account. Run from the books
    //    directory with no flags of ours — hledger finds the config itself.
    std::fs::write(tree.path("import/bank.csv"), ALIAS_STATEMENT).expect("write csv");
    let output = Command::new(resolve_hledger().path())
        .current_dir(tree.dir.path())
        .args([
            "import",
            "--dry-run",
            "-f",
            "main.journal",
            "--rules",
            "import/bank.csv.rules",
            "import/bank.csv",
        ])
        .output()
        .expect("a command-line hledger runs");
    let proposed = String::from_utf8_lossy(&output.stdout);
    assert!(
        proposed.contains(MAPPED),
        "a command-line import must now produce the MAPPED account:\n{proposed}\n\
         stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!proposed.contains(BANK_SPEAK), "{proposed}");

    // 5. And the notice is gone, measured the same way it appeared.
    let preview = alias_preview(&tree).await;
    assert_eq!(
        preview["aliases"]["cli"]["matches"],
        json!(true),
        "{preview}"
    );
    assert_eq!(
        preview["aliases"]["cli"]["confPath"],
        json!("hledger.conf"),
        "{preview}"
    );
}

/// Pressing the button twice adds the alias once.
///
/// Idempotence is not cosmetic here: the comparison is made in the CONFIG file's
/// form (`/^PW.Roth…($|:)/=…\1`) rather than the command line's
/// (`PW Roth IRA - 3077=…`), and comparing the two spellings would append a
/// duplicate on every press.
#[tokio::test]
async fn installing_the_same_alias_twice_writes_it_once() {
    require_hledger!();
    let tree = alias_tree();
    let revision = alias_preview(&tree).await["aliases"]["cli"]["revision"]
        .as_str()
        .expect("a revision")
        .to_string();

    let (status, first) = post(
        &tree,
        "/api/import/hledger-conf",
        json!({"revision": revision}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{first}");
    let before = std::fs::read_to_string(tree.path("hledger.conf")).expect("conf");

    let (status, second) = post(
        &tree,
        "/api/import/hledger-conf",
        json!({"revision": first["revision"]}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{second}");
    assert_eq!(second["added"], json!([]), "nothing left to add");
    assert_eq!(
        std::fs::read_to_string(tree.path("hledger.conf")).expect("conf"),
        before,
        "a second press must not rewrite the file at all"
    );
}

/// A stale revision is a `409`, not a silent clobber — the same model the rules
/// and alias editors hold to. Hermetic: no hledger needed to prove a conflict.
#[tokio::test]
async fn a_stale_config_revision_is_a_conflict() {
    let tree = conf_tree(&format!(
        "alias PW Roth IRA - 3077 = assets:morganstanley:pw-roth-ira\n\n{OPENING}"
    ));
    std::fs::write(tree.path("hledger.conf"), "--depth 3\n").expect("write conf");

    let (status, body) = post(
        &tree,
        "/api/import/hledger-conf",
        json!({"revision": "not-the-revision"}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(
        std::fs::read_to_string(tree.path("hledger.conf")).expect("conf"),
        "--depth 3\n",
        "a refused write must change nothing"
    );
    // The message names the caller's own handle and no path of ours.
    let text = as_text(&body);
    assert!(text.contains("hledger.conf"), "{text}");
    assert!(
        !text.contains(tree.dir.path().to_str().expect("utf-8")),
        "{text}"
    );
}

/// A file that exists cannot be written with the empty revision, which is the
/// revision of "there was nothing here". Without this, a client that read the
/// screen before somebody created a config would silently overwrite it.
#[tokio::test]
async fn the_empty_revision_does_not_authorise_overwriting_a_file_that_appeared() {
    let tree = conf_tree(&format!(
        "alias PW Roth IRA - 3077 = assets:morganstanley:pw-roth-ira\n\n{OPENING}"
    ));
    std::fs::write(tree.path("hledger.conf"), "--depth 3\n").expect("write conf");
    let (status, body) = post(&tree, "/api/import/hledger-conf", json!({"revision": ""})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
}

/// A symlink at `hledger.conf` is refused outright rather than followed.
///
/// The write target is the one thing about this route that is fixed rather than
/// client-supplied, so the interesting attack is on the file system rather than
/// on the request: a symlink pointing at `~/.bashrc` would otherwise turn "add
/// an alias" into "append to an arbitrary file".
#[cfg(unix)]
#[tokio::test]
async fn a_symlinked_config_is_refused_rather_than_followed() {
    let tree = conf_tree(&format!(
        "alias PW Roth IRA - 3077 = assets:morganstanley:pw-roth-ira\n\n{OPENING}"
    ));
    let elsewhere = tree.path("notes.txt");
    std::fs::write(&elsewhere, "do not touch me\n").expect("write bystander");
    std::os::unix::fs::symlink(&elsewhere, tree.path("hledger.conf")).expect("symlink");

    let (status, body) = post(&tree, "/api/import/hledger-conf", json!({"revision": ""})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        std::fs::read_to_string(&elsewhere).expect("bystander"),
        "do not touch me\n",
        "the symlink's target must be untouched"
    );
}

/// An alias already in the config past the forwarding cap is still IN the file,
/// so the write does not append it a second time. Hermetic: the write route
/// runs no hledger.
#[tokio::test]
async fn an_alias_past_the_forwarding_cap_is_not_appended_again() {
    let tree = conf_tree(&format!(
        "alias PW Roth IRA - 3077 = assets:morganstanley:pw-roth-ira\n\n{OPENING}"
    ));
    let filler: String = (0..ledgeline_core::hledger_conf::MAX_CONF_ALIASES)
        .map(|n| format!("--alias=filler{n}=expenses:filler{n}\n"))
        .collect();
    let text = format!("{filler}--alias={CONF_ALIAS}\n");
    std::fs::write(tree.path("hledger.conf"), &text).expect("write conf");
    let revision = ledgeline_core::Fingerprint::of_bytes(text.as_bytes()).token();

    let (status, body) = post(
        &tree,
        "/api/import/hledger-conf",
        json!({"revision": revision}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["added"], json!([]), "{body}");
    assert_eq!(
        std::fs::read_to_string(tree.path("hledger.conf")).expect("conf"),
        text
    );
}

/// A config past `MAX_CONF_BYTES` is never read whole — and, being a file that
/// is there, never replaced as if it were absent.
#[tokio::test]
async fn an_oversized_config_is_neither_read_nor_written() {
    let tree = conf_tree(&format!(
        "alias PW Roth IRA - 3077 = assets:morganstanley:pw-roth-ira\n\n{OPENING}"
    ));
    let cap = usize::try_from(ledgeline_core::hledger_conf::MAX_CONF_BYTES).expect("fits");
    let text = format!("# {}\n", "x".repeat(cap));
    std::fs::write(tree.path("hledger.conf"), &text).expect("write conf");

    let (status, body) = post(&tree, "/api/import/hledger-conf", json!({"revision": ""})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(as_text(&body).contains("KiB"), "{body}");
    assert_eq!(
        std::fs::read_to_string(tree.path("hledger.conf")).expect("conf"),
        text
    );
}

/// hledger refuses a config that isn't UTF-8, so the alias fix must not write
/// one back with each bad byte replaced.
#[tokio::test]
async fn a_config_that_is_not_utf8_is_not_written() {
    let tree = conf_tree(&format!(
        "alias PW Roth IRA - 3077 = assets:morganstanley:pw-roth-ira\n\n{OPENING}"
    ));
    let latin1 = b"# caf\xe9\n--alias=a=b\n";
    std::fs::write(tree.path("hledger.conf"), latin1).expect("write conf");

    let (status, body) = post(&tree, "/api/import/hledger-conf", json!({"revision": ""})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(as_text(&body).contains("UTF-8"), "{body}");
    assert_eq!(
        std::fs::read(tree.path("hledger.conf")).expect("conf"),
        latin1
    );
}

/// An import beside one stops, as `hledger import` does, rather than post to
/// accounts the file's aliases would have renamed.
#[tokio::test]
async fn an_import_stops_at_a_config_that_is_not_utf8() {
    require_hledger!();
    let tree = alias_tree();
    std::fs::write(
        tree.path("hledger.conf"),
        [
            b"# caf\xe9\n--alias=".as_slice(),
            CONF_ALIAS.as_bytes(),
            b"\n",
        ]
        .concat(),
    )
    .expect("write conf");
    let (status, staged) = upload(&tree, "bank.csv", ALIAS_STATEMENT.as_bytes().to_vec()).await;
    assert_eq!(status, StatusCode::OK, "{staged}");
    let id = staged["stageId"].as_str().expect("a stageId");
    let (status, body) = post(
        &tree,
        "/api/import/dry-run",
        dry_run_body(id, "import/bank.csv.rules"),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let message = as_text(&body);
    assert!(
        message.contains("hledger.conf") && message.contains("UTF-8"),
        "{message}"
    );
}

/// The config write's blast radius is exactly one file.
#[tokio::test]
async fn installing_aliases_writes_one_file_and_nothing_else() {
    require_hledger!();
    let tree = alias_tree();
    std::fs::write(tree.path("notes.txt"), "do not touch me\n").expect("bystander");
    let revision = alias_preview(&tree).await["aliases"]["cli"]["revision"]
        .as_str()
        .expect("a revision")
        .to_string();

    let before = tree.snapshot();
    let (status, body) = post(
        &tree,
        "/api/import/hledger-conf",
        json!({"revision": revision}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        changed(&before, &tree.snapshot()),
        vec!["hledger.conf".to_string()],
        "installing an alias must touch the config file and nothing else"
    );
}

/// A config file whose first word replaces the command breaks every hledger the
/// user runs — and does not touch ours, because every invocation passes
/// `--no-conf`.
///
/// This is the hostile-config case as a test: the same file that rewrites a
/// terminal's `hledger import` into `balance import …` is sitting beside the
/// journal while Ledgeline imports through it successfully.
#[tokio::test]
async fn a_hijacking_config_breaks_the_terminal_and_not_this_engine() {
    require_hledger!();
    let tree = alias_tree();
    // Verified against hledger 1.52: a first word that does not begin with a
    // dash is taken as the command, overriding the one on the command line.
    std::fs::write(tree.path("hledger.conf"), "balance\n").expect("write conf");

    // A real command line is broken by it.
    std::fs::write(tree.path("import/bank.csv"), ALIAS_STATEMENT).expect("write csv");
    let output = Command::new(resolve_hledger().path())
        .current_dir(tree.dir.path())
        .args([
            "import",
            "--dry-run",
            "-f",
            "main.journal",
            "--rules",
            "import/bank.csv.rules",
            "import/bank.csv",
        ])
        .output()
        .expect("hledger runs");
    assert!(
        !output.status.success(),
        "the hostile config must break a plain command line, or this test proves nothing"
    );

    // Ours is not.
    let preview = alias_preview(&tree).await;
    let entries = preview["entries"].as_str().expect("entries");
    assert!(entries.contains(MAPPED), "{preview}");
    // And the screen says why the terminal is broken, rather than leaving the
    // user to discover it.
    assert_eq!(
        preview["aliases"]["cli"]["confHijackedBy"],
        json!("balance"),
        "{preview}"
    );
}

/// hledger reads the books to import into them, and would run the command of
/// a rules file they include. Ledgeline refused that file, so the import stays
/// on its own engine even when hledger is asked for.
#[tokio::test]
async fn books_with_a_command_in_included_rules_are_never_given_to_hledger() {
    require_hledger!();
    let tree = Tree::with_rules();
    let canary = tree.path("the-command-ran");
    std::fs::write(
        tree.path("included.rules"),
        format!(
            "source | touch '{}'; echo 2026-01-01,x,1\nfields date, description, amount\n",
            canary.display()
        ),
    )
    .expect("write rules");
    std::fs::write(
        tree.path("main.journal"),
        format!("{OPENING}\ninclude included.rules\n"),
    )
    .expect("write journal");
    let config = TempDir::new().expect("temp dir");
    std::fs::write(
        config.path().join(ledgeline_core::ui_prefs::GLOBAL_FILE),
        "engine = \"hledger\"\n",
    )
    .expect("write ui-prefs.toml");
    let tree = Tree {
        state: AppState::from_journal_path(tree.path("main.journal"))
            .expect("the books open")
            .with_app_dirs(ledgeline::AppDirs {
                config_dir: Some(config.path().to_path_buf()),
                hledger_conf: ledgeline_core::hledger_conf::UserConfDirs::default(),
                ..ledgeline::AppDirs::from_env()
            }),
        dir: tree.dir,
    };
    let (status, staged) = upload(&tree, "bank.csv", STATEMENT.as_bytes().to_vec()).await;
    assert_eq!(status, StatusCode::OK, "{staged}");
    let id = staged["stageId"].as_str().expect("a stageId");
    for uri in ["/api/import/dry-run", "/api/import/commit"] {
        let (status, body) = post(&tree, uri, dry_run_body(id, "import/bank.csv.rules")).await;
        assert_eq!(status, StatusCode::OK, "{uri}: {body}");
        assert!(!canary.exists(), "{uri} ran the command");
    }
    let written = std::fs::read_to_string(tree.path("main.journal")).expect("read");
    assert!(written.contains("ACME PAYROLL"), "{written}");
}

// ===========================================================================
// Re-import matching by row id
// ===========================================================================

/// The scenario tree: `fixtures/import/reimport/pending-then-cleared/`'s rules
/// file beside an opening journal, with the two OFX downloads to hand.
///
/// `rules` selects which of the two sibling rules files is installed — the one
/// that names a row id, or the control that does not. Both are installed under
/// the SAME name, so every request below is otherwise identical and the only
/// variable in these tests is the one line that differs between them.
fn reimport_tree(rules: &str) -> Tree {
    let tree = Tree::bare();
    std::fs::copy(
        fixtures_dir().join(format!("import/reimport/pending-then-cleared/{rules}")),
        tree.path("import/bank.csv.rules"),
    )
    .expect("copy the rules fixture");
    tree
}

/// One of the scenario's two OFX downloads, as bytes to drop on the screen.
fn statement(name: &str) -> Vec<u8> {
    std::fs::read(fixtures_dir().join(format!("import/reimport/pending-then-cleared/{name}")))
        .expect("the committed statement is readable")
}

/// Upload `name` and commit it to `import/bank.csv` / `main.journal`.
async fn import_statement(tree: &Tree, name: &str) -> Value {
    let (status, staged) = upload(tree, name, statement(name)).await;
    assert_eq!(status, StatusCode::OK, "{staged}");
    let id = staged["stageId"].as_str().expect("a stageId").to_string();
    let mut body = dry_run_body(&id, "import/bank.csv.rules");
    body["writeAssertion"] = json!(false);
    let (status, response) = post(tree, "/api/import/commit", body).await;
    assert_eq!(status, StatusCode::OK, "{response}");
    response
}

/// Upload `name` and preview it, without writing anything.
async fn preview_statement(tree: &Tree, name: &str) -> Value {
    let (status, staged) = upload(tree, name, statement(name)).await;
    assert_eq!(status, StatusCode::OK, "{staged}");
    let id = staged["stageId"].as_str().expect("a stageId").to_string();
    let (status, response) = post(
        tree,
        "/api/import/dry-run",
        dry_run_body(&id, "import/bank.csv.rules"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{response}");
    response
}

/// **The regression test for the pending/settled bug**, end to end.
///
/// > a row that was **pending when imported and later settled** with a different
/// > date or amount sits before `.latest` and is never re-imported, so the
/// > journal silently keeps the pending version … the dry-run's "N rows skipped"
/// > count cannot distinguish "already imported identically" from "already
/// > imported differently".
///
/// The whole of that, in one run: a statement is imported, one of its rows is
/// corrected by hand afterwards, and the same statement is re-downloaded with a
/// hold now settled and one genuinely new row. All three rows are dated at or
/// before the first import's `.latest` except the new one, so hledger's own
/// proposal contains exactly one of them — which is why classifying that
/// proposal would see none of this.
///
/// Three claims, one per row:
///
/// * the settled hold's status is **synced**, and nothing else about it moves;
/// * the hand-edited amount **survives untouched** and is reported as
///   `conflicting` rather than overwritten — the case the repository's owner
///   asked for by name;
/// * the new row **imports normally**, exactly once.
#[tokio::test]
async fn a_redownload_syncs_a_settled_hold_and_never_clobbers_a_hand_edit() {
    require_hledger!();
    let tree = reimport_tree("bank.csv.rules");

    // Import one. Both rows land, the hold marked pending by the rules file.
    let first = import_statement(&tree, "first.ofx").await;
    assert_eq!(first["imported"], json!(2), "{first}");
    assert_eq!(
        first["idMatches"]["new"],
        json!(2),
        "a first import is all new: {first}"
    );
    let journal = std::fs::read_to_string(tree.path("main.journal")).expect("journal");
    assert!(
        journal.contains("2026-01-05 ! COFFEE SHOP  ; id:FIT0001"),
        "the hold arrives pending, carrying its id:\n{journal}"
    );
    assert!(
        journal.contains("2026-01-06 * GROCERY MART  ; id:FIT0002"),
        "{journal}"
    );

    // The user corrects GROCERY MART by hand, in their editor, afterwards.
    let edited = journal
        .replace("-32.10", "-35.60")
        .replace(" 32.10", " 35.60");
    assert_ne!(
        edited, journal,
        "the hand-edit must actually change something"
    );
    std::fs::write(tree.path("main.journal"), &edited).expect("hand-edit the journal");
    // What the file watcher does in the running app; there is none in a test.
    tree.state.reopen_editor();

    // The preview of the re-download. NOTHING is written by it.
    let before = tree.snapshot();
    let preview = preview_statement(&tree, "redownload.ofx").await;
    assert_eq!(
        changed(&before, &tree.snapshot()),
        Vec::<String>::new(),
        "a dry-run writes nothing, id matching or no"
    );

    let matches = &preview["idMatches"];
    assert_eq!(matches["new"], json!(1), "{preview}");
    assert_eq!(
        matches["unchanged"],
        json!(0),
        "the hand-edited row is not unchanged: {preview}"
    );
    assert_eq!(
        matches["statusChanged"],
        json!([{"id": "FIT0001", "from": "pending", "to": "cleared", "applied": false}]),
        "a settled hold, and `applied: false` because this is a preview: {preview}"
    );
    assert_eq!(matches["statusChangedTotal"], json!(1));
    assert_eq!(
        matches["conflicting"][0]["id"],
        json!("FIT0002"),
        "{preview}"
    );
    assert_eq!(
        matches["conflicting"][0]["diffs"][0],
        json!({"field": "posting 1 amount", "existing": "-35.60", "incoming": "-32.10"}),
        "the user's own figure on the left, the bank's on the right: {preview}"
    );
    assert_eq!(matches["conflictingTotal"], json!(1));
    // The conflict names the journal transaction holding the id, so the
    // screen can show it whole or open it.
    let index = matches["conflicting"][0]["index"]
        .as_u64()
        .unwrap_or_else(|| panic!("a conflict carries its index: {preview}"));
    let (status, held) = get(&tree, &format!("/api/transactions/{index}")).await;
    assert_eq!(status, StatusCode::OK, "{held}");
    assert!(held.to_string().contains("FIT0002"), "{held}");

    // The preview IS the bytes: only the new row is proposed, and the two the
    // journal already holds are gone from it.
    let entries = preview["entries"].as_str().expect("entries");
    assert_eq!(preview["count"], json!(1), "{preview}");
    assert!(entries.contains("ACME PAYROLL"), "{entries}");
    assert!(!entries.contains("COFFEE SHOP"), "{entries}");
    assert!(!entries.contains("GROCERY MART"), "{entries}");

    // The commit.
    let commit = import_statement(&tree, "redownload.ofx").await;
    assert_eq!(commit["imported"], json!(1), "{commit}");
    assert_eq!(
        commit["idMatches"]["statusChanged"],
        json!([{"id": "FIT0001", "from": "pending", "to": "cleared", "applied": true}]),
        "on a commit the flip is written: {commit}"
    );

    let after = std::fs::read_to_string(tree.path("main.journal")).expect("journal");
    // 1. The hold settled, and ONLY its marker moved.
    assert!(
        after.contains("2026-01-05 * COFFEE SHOP  ; id:FIT0001"),
        "the settled hold must be synced:\n{after}"
    );
    assert_eq!(
        after.matches("id:FIT0001").count(),
        1,
        "…and synced, not re-imported alongside itself:\n{after}"
    );
    assert_eq!(
        edited.replacen("2026-01-05 ! COFFEE SHOP", "2026-01-05 * COFFEE SHOP", 1),
        after
            .split("\n2026-01-08")
            .next()
            .expect("the appended row is last")
            .to_string(),
        "one character changed in the pre-existing text, and no other byte"
    );

    // 2. The hand-edit survived.
    assert!(
        after.contains("-35.60"),
        "the user's correction must survive:\n{after}"
    );
    assert!(
        !after.contains("-32.10"),
        "and must not have been reverted to the bank's figure:\n{after}"
    );

    // 3. The new row landed, once.
    assert_eq!(after.matches("ACME PAYROLL").count(), 1, "{after}");
    assert_eq!(after.matches("id:FIT0002").count(), 1, "{after}");
}

/// The postings a rule adds under `--auto` are not in the file, so a row
/// matched by id is compared without them: still a status change, written.
#[tokio::test]
async fn a_redownload_matches_the_written_postings_with_auto_on() {
    let tree = reimport_tree("bank.csv.rules");
    import_statement(&tree, "first.ofx").await;
    let journal = std::fs::read_to_string(tree.path("main.journal")).expect("journal");
    std::fs::write(
        tree.path("main.journal"),
        format!("{journal}\n= assets:bank:checking\n    (budget:spent)  *-1\n"),
    )
    .expect("add a rule");
    std::fs::write(tree.path("hledger.conf"), "--auto\n").expect("write hledger.conf");
    tree.state.reopen_editor();
    let (status, rules) = get(&tree, "/api/auto-rules").await;
    assert_eq!(status, StatusCode::OK, "{rules}");
    assert_ne!(
        rules["rules"][0]["generated"],
        json!(0),
        "the rule fires: {rules}"
    );

    let preview = preview_statement(&tree, "redownload.ofx").await;
    let matches = &preview["idMatches"];
    assert_eq!(matches["conflictingTotal"], json!(0), "{preview}");
    assert_eq!(matches["unchanged"], json!(1), "{preview}");
    assert_eq!(
        matches["statusChanged"],
        json!([{"id": "FIT0001", "from": "pending", "to": "cleared", "applied": false}]),
        "{preview}"
    );

    import_statement(&tree, "redownload.ofx").await;
    let after = std::fs::read_to_string(tree.path("main.journal")).expect("journal");
    assert!(
        after.contains("2026-01-05 * COFFEE SHOP  ; id:FIT0001"),
        "{after}"
    );
}

/// **The opt-in invariant**, and the single most important property of this
/// phase: a rules file that names no row id gets the import it always got.
///
/// The same two statements, the same tree, the same requests — only the one
/// `comment id:%fitid` line is missing from the rules file. `idMatches` must be
/// **`null` and not an empty object** (there being no id to match on and nothing
/// having matched are different answers), and the pipeline must behave exactly
/// as it did before this feature existed: the settled hold is NOT synced, and the
/// re-download imports only what `.latest` lets through.
///
/// The byte-level half of the claim is structural rather than asserted here: a
/// `null` means `reconcile_ids` returned `None`, so the proposal is passed on as
/// the same `String` hledger produced, never through `retain_new` at all. That
/// `retain_new` itself hands back the borrowed input when nothing matches is
/// pinned separately, in `reimport`'s own unit tests.
#[tokio::test]
async fn a_rules_file_with_no_id_is_left_exactly_as_it_was() {
    require_hledger!();
    let tree = reimport_tree("no-id.csv.rules");

    let first = import_statement(&tree, "first.ofx").await;
    assert_eq!(first["imported"], json!(2), "{first}");
    assert_eq!(
        first["idMatches"],
        Value::Null,
        "no id in the rules file means no report at all, not an empty one: {first}"
    );

    let before = std::fs::read_to_string(tree.path("main.journal")).expect("journal");
    assert!(
        before.contains("2026-01-05 ! COFFEE SHOP"),
        "the hold arrives pending: {before}"
    );
    assert!(
        !before.contains("id:"),
        "and carries no tag, because nothing asked for one: {before}"
    );

    let preview = preview_statement(&tree, "redownload.ofx").await;
    assert_eq!(preview["idMatches"], Value::Null, "{preview}");
    assert_eq!(
        preview["count"],
        json!(1),
        "hledger's own date dedup, unchanged: {preview}"
    );

    let commit = import_statement(&tree, "redownload.ofx").await;
    assert_eq!(commit["idMatches"], Value::Null, "{commit}");
    assert_eq!(commit["imported"], json!(1), "{commit}");

    let after = std::fs::read_to_string(tree.path("main.journal")).expect("journal");
    assert!(
        after.starts_with(&before),
        "the import appends and never rewrites:\n{after}"
    );
    assert!(
        after.contains("2026-01-05 ! COFFEE SHOP"),
        "THE point: with no id declared, the settled hold stays pending — this is \
         today's behaviour, and it must not have changed:\n{after}"
    );
    assert!(after.contains("ACME PAYROLL"), "{after}");
}

/// A status flip is a journal write, so it lands in the file the import was
/// already writing and touches nothing else on disk.
///
/// The blast radius is the same three paths a commit has always written — the
/// CSV, the journal, and hledger's dedup marker — because the flip is confined
/// to the file this import was already writing to. A fourth path here would mean
/// the sync had reached a file this request never named.
#[tokio::test]
async fn a_status_sync_writes_only_the_import_s_own_target() {
    require_hledger!();
    let tree = reimport_tree("bank.csv.rules");
    import_statement(&tree, "first.ofx").await;

    let before = tree.snapshot();
    let commit = import_statement(&tree, "redownload.ofx").await;
    assert_eq!(commit["idMatches"]["statusChangedTotal"], json!(1));
    assert_eq!(
        changed(&before, &tree.snapshot()),
        vec![
            "import/.latest.bank.csv".to_string(),
            "import/bank.csv".to_string(),
            "main.journal".to_string(),
        ],
        "a status sync adds no path to a commit's blast radius"
    );
}

/// Rules that learn to read more of a statement give the rest to the entries it
/// was imported as before, once, and leave what the user wrote.
#[tokio::test]
async fn filling_in_adds_what_the_rules_read_now_to_the_entries_held() {
    require_hledger!();
    let tree = reimport_tree("bank.csv.rules");
    import_statement(&tree, "first.ofx").await;
    let journal = std::fs::read_to_string(tree.path("main.journal")).expect("journal");
    let mine = journal
        .replace("COFFEE SHOP  ;", "Coffee with Ann  ;")
        .replace("GROCERY MART  ;", "GROCERY MART  ; for the party,");
    std::fs::write(tree.path("main.journal"), &mine).expect("write");
    let rules = tree.path("import/bank.csv.rules");
    let text = std::fs::read_to_string(&rules).expect("rules");
    let more = text.replace(
        "comment id:%fitid",
        "comment read %fitid, id:%fitid\ncode %fitid",
    );
    assert_ne!(more, text);
    std::fs::write(&rules, more).expect("write");
    tree.state.reopen_editor();

    let fill = |answer: &Value| {
        let fill = &answer["idMatches"]["fill"];
        ["entries", "notes", "checkNumbers", "kept"].map(|key| fill[key].as_u64().unwrap_or(99))
    };
    let preview = preview_statement(&tree, "first.ofx").await;
    assert_eq!(fill(&preview), [2, 1, 2, 1], "{preview}");
    assert_eq!(
        preview["idMatches"]["fill"]["list"][1]["added"],
        json!([{"kind": "check-number", "text": "FIT0002", "account": null}])
    );
    // Not without being asked.
    import_statement(&tree, "first.ofx").await;
    assert_eq!(
        std::fs::read_to_string(tree.path("main.journal")).expect("journal"),
        mine
    );

    let (_, staged) = upload(&tree, "first.ofx", statement("first.ofx")).await;
    let id = staged["stageId"].as_str().expect("a stageId").to_string();
    let mut body = dry_run_body(&id, "import/bank.csv.rules");
    body["fillDetails"] = json!(true);
    let (status, commit) = post(&tree, "/api/import/commit", body).await;
    assert_eq!(status, StatusCode::OK, "{commit}");
    assert_eq!(fill(&commit), [2, 1, 2, 1], "{commit}");
    let filled = std::fs::read_to_string(tree.path("main.journal")).expect("journal");
    assert_eq!(
        filled,
        mine.replace(
            "Coffee with Ann  ; id:",
            "(FIT0001) Coffee with Ann  ; read FIT0001, id:"
        )
        .replace("GROCERY MART", "(FIT0002) GROCERY MART")
    );
    let preview = preview_statement(&tree, "first.ofx").await;
    assert_eq!(fill(&preview), [0, 0, 0, 1], "{preview}");
}

/// Re-importing the identical statement is a no-op that says so.
///
/// Without an id this is only true because `.latest` happens to cover it; with
/// one it is true by identity, which is what makes it reportable. `unchanged`
/// counting every row is the "already imported identically" answer the skipped
/// count alone could not give.
#[tokio::test]
async fn re_importing_the_same_statement_reports_every_row_unchanged() {
    require_hledger!();
    let tree = reimport_tree("bank.csv.rules");
    import_statement(&tree, "first.ofx").await;

    let preview = preview_statement(&tree, "first.ofx").await;
    assert_eq!(
        preview["idMatches"],
        json!({
            "new": 0,
            "unchanged": 2,
            "statusChanged": [],
            "statusChangedTotal": 0,
            "conflicting": [],
            "conflictingTotal": 0,
            "fill": {
                "entries": 0,
                "notes": 0,
                "checkNumbers": 0,
                "classes": 0,
                "tags": 0,
                "kept": 0,
                "notEditable": 0,
                "list": [],
            },
        }),
        "the whole statement is already in the journal, and identically: {preview}"
    );
    assert_eq!(preview["count"], json!(0), "{preview}");
    assert_eq!(
        preview["entries"].as_str().expect("entries").trim(),
        "",
        "nothing left to propose: {preview}"
    );
    // `.latest` hides both rows too, but the journal holds them by id: they
    // are `unchanged` above, and NOT also "rows missing from this import".
    assert_eq!(
        preview["skipped"],
        Value::Null,
        "rows the journal holds are not counted twice: {preview}"
    );
    assert_eq!(preview["idMatchingUnavailable"], Value::Null);
    assert_eq!(preview["reviewUnavailable"], Value::Null);
}

/// The same statement, imported to a **different destination**, does not
/// duplicate what the journal already holds.
///
/// hledger's dedup state is keyed to the CSV's own file name, so a statement
/// saved under a new name has no `.latest` and is proposed in full — every row,
/// including the ones already in the journal. Today that silently doubles them.
/// It is not an exotic case: a `bank-2026.csv` beside last year's `bank.csv`, a
/// marker lost to a `git revert`, or a statement re-saved from the download
/// folder all reach it.
///
/// This is the path where the *filter* does the work rather than `.latest` — the
/// only test in this file where `reimport::retain_new` actually removes anything
/// from hledger's proposal — so it is what proves the classification is wired to
/// what gets appended and not merely to what gets reported.
#[tokio::test]
async fn the_same_statement_under_a_new_name_is_not_imported_twice() {
    require_hledger!();
    let tree = reimport_tree("bank.csv.rules");
    import_statement(&tree, "first.ofx").await;

    // A second destination, with no dedup state of its own. hledger will propose
    // all three rows; two of them are already in the journal.
    let (_, staged) = upload(&tree, "redownload.ofx", statement("redownload.ofx")).await;
    let id = staged["stageId"].as_str().expect("a stageId").to_string();
    let mut body = dry_run_body(&id, "import/bank.csv.rules");
    body["csvPath"] = json!("import/bank-2026.csv");

    let (status, preview) = post(&tree, "/api/import/dry-run", body.clone()).await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    assert_eq!(
        preview["skipped"],
        Value::Null,
        "there is no dedup state here at all, which is the premise: {preview}"
    );
    assert_eq!(
        preview["idMatches"]["unchanged"],
        json!(1),
        "GROCERY MART is already in the journal, untouched: {preview}"
    );
    assert_eq!(preview["idMatches"]["statusChangedTotal"], json!(1));
    assert_eq!(
        preview["count"],
        json!(1),
        "and only the genuinely new row is left to import: {preview}"
    );

    body["writeAssertion"] = json!(false);
    let (status, commit) = post(&tree, "/api/import/commit", body).await;
    assert_eq!(status, StatusCode::OK, "{commit}");
    assert_eq!(commit["imported"], json!(1), "{commit}");

    let after = std::fs::read_to_string(tree.path("main.journal")).expect("journal");
    for id in ["FIT0001", "FIT0002", "FIT0003"] {
        assert_eq!(
            after.matches(&format!("id:{id}")).count(),
            1,
            "{id} must appear exactly once:\n{after}"
        );
    }
    assert!(
        after.contains("2026-01-05 * COFFEE SHOP"),
        "and the hold still settled:\n{after}"
    );
}

/// A QFX download with no rules file yet: draft one, save it, import. The
/// check number is the code, the memo is beside the name, a row with neither
/// is clean, and the same file again matches every row by its id, whatever
/// the memo says.
#[tokio::test]
async fn a_first_qfx_import_keeps_check_numbers_and_memos() {
    let tree = Tree::bare();
    let row = |day: u8, rest: &str| {
        format!(
            "<STMTTRN><TRNTYPE>DEBIT<DTPOSTED>2026010{day}<TRNAMT>-4.50<FITID>F{day}{rest}</STMTTRN>\n"
        )
    };
    let qfx = format!(
        "OFXHEADER:100\nDATA:OFXSGML\nVERSION:102\nENCODING:UTF-8\n\n\
         <OFX><BANKMSGSRSV1><STMTTRNRS><STMTRS><CURDEF>USD\n\
         <BANKACCTFROM><ACCTID>1234<ACCTTYPE>CHECKING</BANKACCTFROM>\n\
         <BANKTRANLIST>\n{}{}{}</BANKTRANLIST></STMTRS></STMTTRNRS></BANKMSGSRSV1></OFX>\n",
        row(5, "<CHECKNUM>1041<NAME>CHECK 1041"),
        row(
            6,
            "<NAME>(K.17)HARBOR MARKET<MEMO>A, id:F7, 8841: PIER [12/31]"
        ),
        row(7, "<NAME>PIER 9"),
    )
    .into_bytes();

    let (status, staged) = upload(&tree, "bank.qfx", qfx.clone()).await;
    assert_eq!(status, StatusCode::OK, "{staged}");
    let rules_id = "import/bank.csv.rules";
    let request = json!({
        "stageId": staged["stageId"], "id": rules_id, "account1": "assets:bank:checking",
    });
    let (status, draft) = post(&tree, "/api/rules-create", request).await;
    assert_eq!(status, StatusCode::OK, "{draft}");
    let mut items = draft["doc"]["items"].clone();
    for item in items.as_array_mut().expect("items") {
        let item = item.as_object_mut().expect("an item");
        for key in ["id", "line", "lines", "layout"] {
            item.remove(key);
        }
    }
    let save = json!({"revision": "", "items": items, "delete": []});
    let (status, saved) = put(&tree, &format!("/api/rules/{rules_id}"), save).await;
    assert_eq!(status, StatusCode::OK, "{saved}");

    let mut commit = dry_run_body(staged["stageId"].as_str().expect("a stageId"), rules_id);
    commit["writeAssertion"] = json!(false);
    let (status, done) = post(&tree, "/api/import/commit", commit).await;
    assert_eq!(status, StatusCode::OK, "{done}");
    assert_eq!(done["imported"], json!(3), "{done}");
    let journal = std::fs::read_to_string(tree.path("main.journal")).expect("journal");
    for header in [
        "2026-01-05 (1041) CHECK 1041  ; id:F5\n",
        "2026-01-06 () (K.17)HARBOR MARKET  ; id:F6, A, id :F7, 8841: PIER [12/31]\n",
        "2026-01-07 PIER 9  ; id:F7\n",
    ] {
        assert!(journal.contains(header), "{header}\n{journal}");
    }

    // Under another name, so only the ids can recognise the rows.
    let (_, staged) = upload(&tree, "again.qfx", qfx).await;
    let mut again = dry_run_body(staged["stageId"].as_str().expect("a stageId"), rules_id);
    again["csvPath"] = json!("import/again.csv");
    let (status, preview) = post(&tree, "/api/import/dry-run", again).await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    assert_eq!(preview["idMatches"]["unchanged"], json!(3), "{preview}");
    assert_eq!(preview["count"], json!(0), "{preview}");
}

/// A status sync **never** reaches outside the file the import writes to.
///
/// The id index spans the whole journal tree, and it has to — a row already
/// imported into an `include`d file is still a row this statement must not
/// import again, and here it is correctly kept out. But the *write* is a
/// different question with a different answer: `journalId` is the only file
/// this request writes, so syncing a status into a sibling file would write
/// somewhere the request had no permission for.
///
/// So the match is reported, with `applied: false`, and the sibling file comes
/// out byte-identical.
#[tokio::test]
async fn a_status_sync_outside_the_target_is_reported_and_not_written() {
    require_hledger!();
    let tree = reimport_tree("bank.csv.rules");
    // The pending row lives in an INCLUDED file; the import writes the root.
    std::fs::write(
        tree.path("extra.journal"),
        "2026-01-05 ! COFFEE SHOP  ; id:FIT0001\n    assets:bank:checking           -4.50\n    \
         expenses:unknown                4.50\n",
    )
    .expect("write the included file");
    std::fs::write(
        tree.path("main.journal"),
        format!("include extra.journal\n\n{OPENING}"),
    )
    .expect("write the root journal");
    let tree = Tree {
        state: open_journal(tree.path("main.journal")).expect("the scratch journal opens"),
        dir: tree.dir,
    };
    let sibling = std::fs::read(tree.path("extra.journal")).expect("read the included file");

    let commit = import_statement(&tree, "redownload.ofx").await;
    assert_eq!(
        commit["idMatches"]["statusChanged"],
        json!([{"id": "FIT0001", "from": "pending", "to": "cleared", "applied": false}]),
        "matched, reported, and NOT written: {commit}"
    );
    assert_eq!(
        commit["imported"],
        json!(2),
        "the matched row is still kept out of the import — the index spans the whole \
         tree even though the write does not: {commit}"
    );

    assert_eq!(
        std::fs::read(tree.path("extra.journal")).expect("read the included file"),
        sibling,
        "the file this import was not asked to write is untouched"
    );
    let root = std::fs::read_to_string(tree.path("main.journal")).expect("journal");
    assert!(!root.contains("id:FIT0001"), "no duplicate landed:\n{root}");
    assert!(root.contains("id:FIT0002"), "{root}");
    assert!(root.contains("id:FIT0003"), "{root}");
}

// ===========================================================================
// Import review: overrides, journal edits, the rule preview,
// raw records
// ===========================================================================

/// [`STATEMENT`] plus a row no rule in `match/checking.csv.rules` categorises.
const REVIEW_STATEMENT: &str = "Date,Description,Withdrawal,Deposit\n\
                                01/15/2026,ACME PAYROLL,,3000.00\n\
                                01/16/2026,STARBUCKS,6.45,\n\
                                01/18/2026,CORNER HARDWARE 4412,42.17,\n\
                                01/20/2026,LANDLORD LLC,1850.00,\n";

/// Stage `statement` into `tree` and dry-run it with the tree's rules file.
async fn review_dry_run(tree: &Tree, statement: &str) -> (String, Value) {
    let (status, staged) = upload(tree, "bank.csv", statement.as_bytes().to_vec()).await;
    assert_eq!(status, StatusCode::OK, "{staged}");
    let id = staged["stageId"].as_str().expect("a stageId").to_string();
    let (status, dry) = post(
        tree,
        "/api/import/dry-run",
        dry_run_body(&id, "import/bank.csv.rules"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{dry}");
    assert_eq!(dry["ok"], json!(true), "{dry}");
    (id, dry)
}

/// The staged transaction whose description contains `needle`.
fn staged_txn<'a>(dry: &'a Value, needle: &str) -> &'a Value {
    dry["txns"]
        .as_array()
        .expect("txns")
        .iter()
        .find(|txn| {
            txn["description"]
                .as_str()
                .is_some_and(|d| d.contains(needle))
        })
        .unwrap_or_else(|| panic!("no staged {needle} in {dry}"))
}

/// A review save on the hardware row: recategorise its unknown leg and stamp
/// it reviewed.
fn hardware_override(dry: &Value) -> Value {
    let txn = staged_txn(dry, "CORNER HARDWARE");
    json!({
        "ordinal": txn["ordinal"],
        "fingerprint": txn["fingerprint"],
        "ops": [
            {"op": "setPostingAccount", "posting": 1, "account": "expenses:home:hardware"},
            {"op": "setTxnTag", "name": "reviewed", "value": "2026-10-31"},
        ],
    })
}

/// The dry run's staged rows: one per proposed transaction, in order, each in
/// the review queue's shape, with the raw CSV record beside it.
#[tokio::test]
async fn a_dry_run_lists_every_staged_transaction_with_its_raw_record() {
    require_hledger!();
    let tree = Tree::with_rules();
    let (_, dry) = review_dry_run(&tree, REVIEW_STATEMENT).await;

    let txns = dry["txns"].as_array().expect("txns");
    assert_eq!(txns.len(), 4);
    for (at, txn) in txns.iter().enumerate() {
        assert_eq!(txn["ordinal"], json!(at));
        assert_eq!(txn["index"], json!(at + 1));
        assert_eq!(txn["overridden"], json!(false));
        assert!(
            txn["fingerprint"].as_str().is_some_and(|f| !f.is_empty()),
            "{txn}"
        );
        assert!(txn["suggestions"].is_array(), "{txn}");
    }
    let hardware = staged_txn(&dry, "CORNER HARDWARE");
    assert_eq!(hardware["unknown"], json!(true));
    assert_eq!(hardware["reviewed"], json!(false));
    assert_eq!(hardware["key"], json!("corner hardware"));
    assert_eq!(staged_txn(&dry, "ACME")["unknown"], json!(false));

    let records = &dry["records"];
    assert_eq!(records["aligned"], json!(true), "{records}");
    assert_eq!(
        records["header"],
        json!(["Date", "Description", "Withdrawal", "Deposit"])
    );
    assert_eq!(
        records["fields"],
        json!(["date", "description", "amount-out", "amount-in"])
    );
    let rows = records["rows"].as_array().expect("rows");
    assert_eq!(rows.len(), 4);
    for (row, txn) in rows.iter().zip(txns) {
        assert_eq!(
            row[1], txn["description"],
            "record and transaction disagree"
        );
    }
    assert_eq!(
        rows[2],
        json!(["01/18/2026", "CORNER HARDWARE 4412", "42.17", ""])
    );
    assert_eq!(dry["overrides"], json!(0));
    assert_eq!(dry["cliNote"], Value::Null);
}

/// An override changes the bytes the commit appends, and the dry run's
/// `entries` with that override are exactly those bytes.
#[tokio::test]
async fn an_override_changes_the_appended_bytes_and_the_preview_is_those_bytes() {
    require_hledger!();
    let tree = Tree::with_rules();
    let (id, dry) = review_dry_run(&tree, REVIEW_STATEMENT).await;
    let generated = staged_txn(&dry, "CORNER HARDWARE")["fingerprint"].clone();

    let mut body = dry_run_body(&id, "import/bank.csv.rules");
    body["overrides"] = json!([hardware_override(&dry)]);
    let (status, reviewed) = post(&tree, "/api/import/dry-run", body.clone()).await;
    assert_eq!(status, StatusCode::OK, "{reviewed}");
    let entries = reviewed["entries"].as_str().expect("entries");
    assert!(
        entries.contains("CORNER HARDWARE 4412  ; reviewed:2026-10-31"),
        "{entries}"
    );
    assert!(entries.contains("expenses:home:hardware"), "{entries}");
    assert!(!entries.contains("expenses:unknown"), "{entries}");
    // Everything else is hledger's own text, untouched.
    let before = dry["entries"].as_str().expect("entries");
    assert!(entries.contains("2026-01-16 STARBUCKS\n"), "{entries}");
    assert_eq!(entries.lines().count(), before.lines().count());
    assert_eq!(reviewed["overrides"], json!(1));
    assert_eq!(reviewed["cliNote"], json!("plus 1 reviewed edit"));
    let hardware = staged_txn(&reviewed, "CORNER HARDWARE");
    assert_eq!(hardware["overridden"], json!(true));
    assert_eq!(hardware["unknown"], json!(false));
    assert_eq!(hardware["reviewed"], json!(true));
    // The override key stays the GENERATED text's.
    assert_eq!(hardware["fingerprint"], generated);

    body["writeAssertion"] = json!(false);
    let (status, commit) = post(&tree, "/api/import/commit", body).await;
    assert_eq!(status, StatusCode::OK, "{commit}");
    assert_eq!(commit["imported"], json!(4));
    assert_eq!(commit["overrides"], json!(1));
    assert_eq!(commit["journalEdited"], json!(0));
    let journal = std::fs::read_to_string(tree.path("main.journal")).expect("read journal");
    assert_eq!(
        journal,
        format!("{OPENING}\n{}\n", entries.trim_end_matches('\n')),
        "the bytes appended are the bytes previewed"
    );
}

/// A stale fingerprint is a `409` naming the transaction — from the dry run
/// and from the commit — and the commit writes nothing at all, not even the
/// CSV.
#[tokio::test]
async fn a_stale_override_is_a_conflict_and_writes_nothing() {
    require_hledger!();
    let tree = Tree::with_rules();
    let (id, dry) = review_dry_run(&tree, REVIEW_STATEMENT).await;
    let before = tree.snapshot();

    let mut stale = hardware_override(&dry);
    stale["fingerprint"] = staged_txn(&dry, "STARBUCKS")["fingerprint"].clone();
    let mut body = dry_run_body(&id, "import/bank.csv.rules");
    body["overrides"] = json!([stale]);
    let (status, response) = post(&tree, "/api/import/dry-run", body.clone()).await;
    assert_eq!(status, StatusCode::CONFLICT, "{response}");
    assert!(
        as_text(&response).contains("staged transaction 2"),
        "{response}"
    );

    body["writeAssertion"] = json!(false);
    let (status, response) = post(&tree, "/api/import/commit", body).await;
    assert_eq!(status, StatusCode::CONFLICT, "{response}");
    assert!(as_text(&response).contains("CORNER HARDWARE"), "{response}");
    assert_eq!(changed(&before, &tree.snapshot()), Vec::<String>::new());

    // An ordinal past the end is stale too: the proposal holds fewer now.
    let mut gone = hardware_override(&dry);
    gone["ordinal"] = json!(9);
    let mut body = dry_run_body(&id, "import/bank.csv.rules");
    body["overrides"] = json!([gone]);
    let (status, _) = post(&tree, "/api/import/dry-run", body).await;
    assert_eq!(status, StatusCode::CONFLICT);
}

/// The fingerprint of the one journal transaction this tree starts with
/// (the opening balances), from the review queue.
async fn opening_fingerprint(tree: &Tree) -> (u64, String) {
    let (status, queue) = get(
        tree,
        "/api/review/queue?kind=recents&today=2026-12-31&maxDays=0",
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{queue}");
    let opening = queue["items"]
        .as_array()
        .expect("items")
        .iter()
        .find(|item| item["description"] == json!("opening balances"))
        .unwrap_or_else(|| panic!("no opening balances in {queue}"));
    (
        opening["index"].as_u64().expect("index"),
        opening["fingerprint"]
            .as_str()
            .expect("fingerprint")
            .to_string(),
    )
}

/// `journalEdits` and the append land together, in ONE write: after the
/// commit the journal carries both, and the files on disk that changed are
/// exactly the import's own three.
#[tokio::test]
async fn journal_edits_and_the_append_land_together() {
    require_hledger!();
    let tree = Tree::with_rules();
    let (id, dry) = review_dry_run(&tree, REVIEW_STATEMENT).await;
    let (index, fingerprint) = opening_fingerprint(&tree).await;
    let before = tree.snapshot();

    let mut body = dry_run_body(&id, "import/bank.csv.rules");
    body["writeAssertion"] = json!(false);
    body["overrides"] = json!([hardware_override(&dry)]);
    body["journalEdits"] = json!([{
        "index": index,
        "fingerprint": fingerprint,
        "ops": [{"op": "setTxnTag", "name": "reviewed", "value": "2026-10-31"}],
    }]);
    let (status, commit) = post(&tree, "/api/import/commit", body).await;
    assert_eq!(status, StatusCode::OK, "{commit}");
    assert_eq!(commit["journalEdited"], json!(1));
    assert_eq!(commit["imported"], json!(4), "{commit}");
    assert!(commit.get("git").is_none(), "{commit}");

    let journal = std::fs::read_to_string(tree.path("main.journal")).expect("read journal");
    assert!(
        journal.starts_with("2026-01-01 opening balances  ; reviewed:2026-10-31\n"),
        "{journal}"
    );
    assert!(
        journal.contains("CORNER HARDWARE 4412  ; reviewed:2026-10-31"),
        "{journal}"
    );
    assert_eq!(
        changed(&before, &tree.snapshot()),
        ["import/.latest.bank.csv", "import/bank.csv", "main.journal"],
        "the edits and the append land in the journal; nothing else is written"
    );

    // The editor saw both: the edited opening has left Recents, and the
    // imported rows are there to edit.
    let (status, queue) = get(
        &tree,
        "/api/review/queue?kind=recents&today=2026-12-31&maxDays=0",
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{queue}");
    assert_eq!(queue["total"], json!(3), "{queue}");
}

/// An edit to an entry that is on a reconciled statement is asked about as the
/// rows of the file are, before anything is written.
#[tokio::test]
async fn journal_edits_that_change_a_reconciled_month_are_asked_about_first() {
    let tree = tree_of(&format!(
        "{OPENING}\n2026-01-12 * Statement balance  ; assert:, reconciled:2026-01-12, \
         statement:1000.00\n    assets:bank:checking  $0.00 = $1000.00\n"
    ));
    let (id, _) = review_dry_run(&tree, REVIEW_STATEMENT).await;
    // It is reconciled, so the review queue doesn't have it.
    let (_, item) = get(&tree, "/api/review/item/1").await;
    let (index, fingerprint) = (1, item["item"]["fingerprint"].clone());
    let mut body = dry_run_body(&id, "import/bank.csv.rules");
    body["writeAssertion"] = json!(false);
    let edit = |op: Value| json!([{"index": index, "fingerprint": fingerprint, "ops": [op]}]);
    body["journalEdits"] = edit(json!({"op": "setDate", "date": "2026-01-14"}));
    let before = tree.snapshot();
    let (status, question) = post(&tree, "/api/import/commit", body.clone()).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{question}");
    assert!(
        as_text(&question).contains("already reconciled: checking through Jan 12, 2026"),
        "{question}"
    );
    assert_eq!(changed(&before, &tree.snapshot()), Vec::<String>::new());

    // Told to, the books are kept right. The statement stays as the bank said
    // it, for a person to put right.
    body["intoReconciled"] = json!(true);
    let (status, response) = post(&tree, "/api/import/commit", body).await;
    assert_eq!(status, StatusCode::OK, "{response}");
    let text = std::fs::read_to_string(tree.path("main.journal")).expect("journal");
    assert!(text.contains("statement:1000.00\n"), "{text}");
    let journal = ledgeline_core::parse_journal(&text, "main.journal").expect("parses");
    let failing = ledgeline_core::assertions::check_balance_assertions(&journal);
    assert_eq!(failing, Ok(Vec::new()), "{text}");

    // One that leaves the statement right is not asked about.
    let tree = tree_of(&format!(
        "{OPENING}\n2026-01-12 * Statement balance  ; assert:, reconciled:2026-01-12, \
         statement:1000.00\n    assets:bank:checking  $0.00 = $1000.00\n"
    ));
    let (id, _) = review_dry_run(&tree, REVIEW_STATEMENT).await;
    let mut body = dry_run_body(&id, "import/bank.csv.rules");
    body["writeAssertion"] = json!(false);
    body["journalEdits"] = edit(json!({"op": "setTxnTag", "name": "reviewed", "value": "x"}));
    let (status, response) = post(&tree, "/api/import/commit", body).await;
    assert_eq!(status, StatusCode::OK, "{response}");
}

/// The edits are asked about. The rows of the file are not: they can't have
/// been on a statement.
#[tokio::test]
async fn only_the_statement_an_edit_changes_is_asked_about() {
    let closed = |account: &str, date: &str, balance: &str| {
        format!(
            "\n{date} * Statement balance  ; assert:, reconciled:{date}, statement:{balance}\n    \
             {account}  $0.00 = ${balance}\n"
        )
    };
    let tree = tree_of(&format!(
        "{OPENING}\n2026-01-05 Bistro\n    expenses:food  $20.00\n    liabilities:visa\n{}{}",
        closed("liabilities:visa", "2026-01-12", "-20.00"),
        closed("assets:bank:checking", "2026-01-31", "1000.00"),
    ));
    let (id, _) = review_dry_run(&tree, REVIEW_STATEMENT).await;
    let (_, item) = get(&tree, "/api/review/item/2").await;
    let mut body = dry_run_body(&id, "import/bank.csv.rules");
    body["writeAssertion"] = json!(false);
    body["journalEdits"] = json!([{
        "index": 2, "fingerprint": item["item"]["fingerprint"],
        "ops": [{"op": "setDate", "date": "2026-01-14"}],
    }]);
    let before = tree.snapshot();
    let (status, question) = post(&tree, "/api/import/commit", body.clone()).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{question}");
    let question = as_text(&question);
    assert!(
        question.contains("already reconciled: visa through Jan 12, 2026, and it won't match"),
        "{question}"
    );
    assert_eq!(changed(&before, &tree.snapshot()), Vec::<String>::new());

    body["intoReconciled"] = json!(true);
    let (status, response) = post(&tree, "/api/import/commit", body).await;
    assert_eq!(status, StatusCode::OK, "{response}");
    let text = std::fs::read_to_string(tree.path("main.journal")).expect("journal");
    let journal = ledgeline_core::parse_journal(&text, "main.journal").expect("parses");
    let failing = ledgeline_core::assertions::check_balance_assertions(&journal);
    assert_eq!(failing, Ok(Vec::new()), "{text}");
    assert!(text.contains("outstanding:2026-01-31"), "{text}");
}

/// An import that fails puts its edits back, and there is nothing of it to
/// undo: undoing what was done before still works.
#[cfg(unix)]
#[tokio::test]
async fn a_failed_import_leaves_the_earlier_changes_to_undo() {
    use std::os::unix::fs::PermissionsExt as _;
    let tree = Tree::with_rules();
    std::fs::create_dir(tree.path("old")).expect("folder");
    std::fs::write(
        tree.path("old/2025.journal"),
        OPENING.replace("2026", "2025"),
    )
    .expect("write");
    std::fs::write(tree.path("main.journal"), "include old/2025.journal\n").expect("write");
    let tree = Tree {
        state: open_journal(tree.path("main.journal")).expect("reopens"),
        dir: tree.dir,
    };
    let (index, fingerprint) = opening_fingerprint(&tree).await;
    let named = |fingerprint: &str, to: &str| {
        json!([{
            "index": index,
            "fingerprint": fingerprint,
            "ops": [{"op": "setTxnTag", "name": "note", "value": to}],
        }])
    };
    let body = json!({"edits": named(&fingerprint, "mine")});
    let (status, edited) = post(&tree, "/api/transactions/batch", body).await;
    assert_eq!(status, StatusCode::OK, "{edited}");
    let mine = std::fs::read(tree.path("old/2025.journal")).expect("read");

    let (id, _) = review_dry_run(&tree, REVIEW_STATEMENT).await;
    let (_, fingerprint) = opening_fingerprint(&tree).await;
    let mut body = dry_run_body(&id, "import/bank.csv.rules");
    body["writeAssertion"] = json!(false);
    body["journalEdits"] = named(&fingerprint, "the import's");
    // The edits' file can be written, and the one the rows go to can't.
    let folder = |mode| {
        std::fs::set_permissions(tree.dir.path(), std::fs::Permissions::from_mode(mode))
            .expect("chmod");
    };
    folder(0o555);
    let (status, response) = post(&tree, "/api/import/commit", body).await;
    folder(0o755);
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{response}");
    assert!(as_text(&response).contains("were undone too"), "{response}");
    assert_eq!(
        std::fs::read(tree.path("old/2025.journal")).expect("read"),
        mine
    );

    let (_, waiting) = get(&tree, "/api/edit/undo").await;
    let changes = waiting["changes"].as_array().expect("changes");
    assert_eq!(changes.len(), 1, "{waiting}");
    let undo = json!({"id": changes[0]["id"]});
    let (status, response) = post(&tree, "/api/edit/undo", undo).await;
    assert_eq!(status, StatusCode::OK, "{response}");
    assert_eq!(
        std::fs::read_to_string(tree.path("old/2025.journal")).expect("read"),
        OPENING.replace("2026", "2025")
    );
}

/// A cancelled import writes nothing: reviewing (dry runs with overrides, rule
/// previews) touches no file, and a commit refused for a stale journal edit
/// leaves every file — the CSV included — as it was.
#[tokio::test]
async fn a_cancelled_or_refused_import_writes_nothing() {
    require_hledger!();
    let tree = Tree::with_rules();
    let before = tree.snapshot();
    let (id, dry) = review_dry_run(&tree, REVIEW_STATEMENT).await;
    let mut body = dry_run_body(&id, "import/bank.csv.rules");
    body["overrides"] = json!([hardware_override(&dry)]);
    let (status, _) = post(&tree, "/api/import/dry-run", body.clone()).await;
    assert_eq!(status, StatusCode::OK);
    let mut preview = dry_run_body(&id, "import/bank.csv.rules");
    preview["rule"] = json!({
        "matchers": [{"field": "description", "pattern": "corner hardware"}],
        "assignments": [{"field": "account2", "value": "expenses:home:hardware"}],
    });
    let (status, _) = post(&tree, "/api/import/rule-preview", preview).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(changed(&before, &tree.snapshot()), Vec::<String>::new());

    let (index, _) = opening_fingerprint(&tree).await;
    body["writeAssertion"] = json!(false);
    body["journalEdits"] = json!([{
        "index": index,
        "fingerprint": "not-the-fingerprint",
        "ops": [{"op": "setTxnTag", "name": "reviewed", "value": "2026-10-31"}],
    }]);
    let (status, response) = post(&tree, "/api/import/commit", body).await;
    assert_eq!(status, StatusCode::CONFLICT, "{response}");
    assert_eq!(changed(&before, &tree.snapshot()), Vec::<String>::new());
}

/// The new fields are explicit: anything else is still refused.
#[tokio::test]
async fn review_fields_are_explicit_and_typos_are_still_refused() {
    let tree = Tree::bare();
    let mut body = dry_run_body("0123456789abcdef0123456789abcdef", "import/bank.csv.rules");
    body["overide"] = json!([]);
    let (status, _) = post(&tree, "/api/import/dry-run", body).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    // `journalEdits` belongs to the commit, not the dry run.
    let mut body = dry_run_body("0123456789abcdef0123456789abcdef", "import/bank.csv.rules");
    body["journalEdits"] = json!([]);
    let (status, _) = post(&tree, "/api/import/dry-run", body).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let mut body = dry_run_body("0123456789abcdef0123456789abcdef", "import/bank.csv.rules");
    body["overrides"] = json!([{"ordinal": 0, "fingerprint": "x", "ops": [], "extra": 1}]);
    let (status, _) = post(&tree, "/api/import/dry-run", body).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

/// The live check's counts on `fixtures/rules/simple/checking.csv.rules`.
#[tokio::test]
async fn rule_preview_counts_on_the_simple_checking_rules() {
    require_hledger!();
    let tree = Tree::bare();
    std::fs::copy(
        fixtures_dir().join("rules/simple/checking.csv.rules"),
        tree.path("import/bank.csv.rules"),
    )
    .expect("copy the rules fixture");
    let statement =
        std::fs::read_to_string(fixtures_dir().join("rules/simple/checking.csv")).expect("csv");
    let (id, dry) = review_dry_run(&tree, &statement).await;
    assert_eq!(dry["count"], json!(5));
    let before = tree.snapshot();

    let preview = |rule: Value| {
        let mut body = dry_run_body(&id, "import/bank.csv.rules");
        body["rule"] = rule;
        body
    };
    // The one unknown row.
    let (status, hardware) = post(
        &tree,
        "/api/import/rule-preview",
        preview(json!({
            "matchers": [{"pattern": "HARDWARE"}],
            "assignments": [{"field": "account2", "value": "expenses:home:supplies"}],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{hardware}");
    assert_eq!(hardware["ok"], json!(true), "{hardware}");
    assert_eq!(
        (
            &hardware["matched"],
            &hardware["total"],
            &hardware["alreadyCategorised"],
            &hardware["changedTotal"]
        ),
        (&json!(1), &json!(5), &json!(0), &json!(1))
    );
    let change = &hardware["changed"][0];
    assert_eq!(change["ordinal"], json!(4));
    assert!(
        change["before"]
            .as_str()
            .is_some_and(|t| t.contains("expenses:unknown")),
        "{change}"
    );
    assert!(
        change["after"]
            .as_str()
            .is_some_and(|t| t.contains("expenses:home:supplies")),
        "{change}"
    );

    // Two rows another rule already put there: matched, already categorised,
    // and nothing changes.
    let (status, coffee) = post(
        &tree,
        "/api/import/rule-preview",
        preview(json!({
            "matchers": [{"field": "description", "pattern": "starbucks|peets"}],
            "assignments": [{"field": "account2", "value": "expenses:food:coffee"}],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{coffee}");
    assert_eq!(
        (
            &coffee["matched"],
            &coffee["alreadyCategorised"],
            &coffee["changedTotal"]
        ),
        (&json!(2), &json!(2), &json!(0))
    );
    assert_eq!(coffee["changed"], json!([]));

    // A pattern the rules model refuses is a 400; one hledger refuses is its
    // own words, as a dry run's are.
    let (status, _) = post(
        &tree,
        "/api/import/rule-preview",
        preview(json!({"matchers": [{"pattern": "(x"}], "assignments": [{"field": "account2", "value": "a"}]})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, refused) = post(
        &tree,
        "/api/import/rule-preview",
        preview(json!({"matchers": [{"pattern": "[x"}], "assignments": [{"field": "account2", "value": "a"}]})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{refused}");
    assert_eq!(refused["ok"], json!(false), "{refused}");
    assert!(
        !as_text(&refused).contains(&tree.dir.path().to_string_lossy().to_string()),
        "{refused}"
    );

    // A preview writes nothing the user owns.
    assert_eq!(changed(&before, &tree.snapshot()), Vec::<String>::new());
}

/// Record alignment: ordinal N is record N after the rules file's own `skip`,
/// in file order even when the file is newest first.
#[tokio::test]
async fn records_line_up_through_a_skipped_preamble_and_a_newest_first_file() {
    require_hledger!();
    // `skip 3` written for the bank's preamble, which the conversion stripped.
    let tree = preamble_tree();
    let (_, dry) = review_dry_run(&tree, PREAMBLE_STATEMENT).await;
    assert_eq!(dry["records"]["aligned"], json!(true), "{}", dry["records"]);
    let rows = dry["records"]["rows"].as_array().expect("rows");
    let descriptions: Vec<&Value> = rows.iter().map(|row| &row[1]).collect();
    assert_eq!(
        descriptions,
        [
            &json!("ACME PAYROLL"),
            &json!("STARBUCKS"),
            &json!("LANDLORD LLC")
        ]
    );

    // Newest first: hledger proposes oldest first, and each still gets its own
    // record.
    let tree = Tree::with_rules();
    let newest_first = "Date,Description,Withdrawal,Deposit\n\
                        01/20/2026,LANDLORD LLC,1850.00,\n\
                        01/18/2026,CORNER HARDWARE 4412,42.17,\n\
                        01/16/2026,STARBUCKS,6.45,\n\
                        01/15/2026,ACME PAYROLL,,3000.00\n";
    let (_, dry) = review_dry_run(&tree, newest_first).await;
    assert_eq!(dry["records"]["aligned"], json!(true), "{}", dry["records"]);
    let txns = dry["txns"].as_array().expect("txns");
    assert_eq!(txns[0]["description"], json!("ACME PAYROLL"));
    for (row, txn) in dry["records"]["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .zip(txns)
    {
        assert_eq!(row[1], txn["description"]);
    }
}

/// A `skip` rule that drops a row no longer breaks the alignment: hledger 2
/// reports each transaction's physical CSV line, so the surviving records are
/// still named, and the dropped one is counted as `skippedByRules`.
#[tokio::test]
async fn a_skip_rule_keeps_the_alignment_and_counts_the_dropped_row() {
    require_hledger!();
    let tree = Tree::with_rules();
    let mut rules = std::fs::read_to_string(tree.path("import/bank.csv.rules")).expect("rules");
    rules.push_str("\nif STARBUCKS\n    skip\n");
    std::fs::write(tree.path("import/bank.csv.rules"), rules).expect("write rules");
    let (_, dry) = review_dry_run(&tree, REVIEW_STATEMENT).await;
    assert_eq!(dry["count"], json!(3));
    let txns = dry["txns"].as_array().expect("txns");
    assert_eq!(txns.len(), 3);
    assert_eq!(dry["records"]["skippedByRules"], json!(1));
    assert_eq!(
        dry["records"]["header"],
        json!(["Date", "Description", "Withdrawal", "Deposit"])
    );
    // hledger 1.52 numbers transactions 1..N, which cannot say which record
    // was dropped: there the honest answer is still no alignment.
    if dry["records"]["aligned"] == json!(true) {
        let rows = dry["records"]["rows"].as_array().expect("rows");
        assert_eq!(rows.len(), 3);
        for (row, txn) in rows.iter().zip(txns) {
            assert_eq!(row[1], txn["description"]);
            assert_ne!(row[1], json!("STARBUCKS"));
        }
    } else {
        assert_eq!(dry["records"]["rows"], json!([]));
    }
}

/// A rules file edited during the import ("Remember as a rule") is what
/// the commit imports with — the rule saved a moment ago applies to the rows
/// appended now. The commit itself writes only the import's own three files;
/// the rules file was written by its own save.
#[tokio::test]
async fn a_rules_file_edited_during_the_import_applies_to_its_commit() {
    require_hledger!();
    let tree = Tree::with_rules();
    let (id, _) = review_dry_run(&tree, REVIEW_STATEMENT).await;

    // "Remember as a rule": the ordinary rules save, during the import.
    let (status, doc) = get(&tree, "/api/rules/import/bank.csv.rules").await;
    assert_eq!(status, StatusCode::OK, "{doc}");
    let mut items: Vec<Value> = doc["items"]
        .as_array()
        .expect("items")
        .iter()
        .map(|item| json!({"kind": "keep", "id": item["id"]}))
        .collect();
    items.push(json!({
        "kind": "ifBlock",
        "groups": [{"matchers": [{"pattern": "CORNER HARDWARE"}]}],
        "assignments": [{"field": "account2", "value": "expenses:home:hardware"}],
    }));
    let (status, saved) = put(
        &tree,
        "/api/rules/import/bank.csv.rules",
        json!({"revision": doc["revision"], "items": items}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{saved}");

    let before = tree.snapshot();
    let mut body = dry_run_body(&id, "import/bank.csv.rules");
    body["writeAssertion"] = json!(false);
    let (status, commit) = post(&tree, "/api/import/commit", body).await;
    assert_eq!(status, StatusCode::OK, "{commit}");
    assert!(commit.get("git").is_none(), "{commit}");
    let journal = std::fs::read_to_string(tree.path("main.journal")).expect("journal");
    assert!(
        journal.contains("expenses:home:hardware"),
        "the new rule applied: {journal}"
    );
    assert_eq!(
        changed(&before, &tree.snapshot()),
        ["import/.latest.bank.csv", "import/bank.csv", "main.journal"],
    );
}

// ===========================================================================
// A rules file edited while an import is open
// ===========================================================================

/// The `account2` the dry-run in `body` gave the STARBUCKS row.
fn starbucks_account(body: &Value) -> String {
    let entries = as_text(&body["entries"]);
    let block = entries
        .split("\n\n")
        .find(|block| block.contains("STARBUCKS"))
        .unwrap_or_else(|| panic!("no STARBUCKS transaction in {entries}"));
    block
        .lines()
        .skip(1)
        .map(str::trim)
        .find(|line| !line.starts_with("assets:bank:checking"))
        .and_then(|line| line.split_whitespace().next())
        .unwrap_or_else(|| panic!("no counter-posting in {block}"))
        .to_string()
}

/// Rewrite `relative` in the tree, swapping `from` for `to`, and fail loudly if
/// the text was not there to swap.
fn edit_file(tree: &Tree, relative: &str, from: &str, to: &str) {
    let path = tree.path(relative);
    let text = std::fs::read_to_string(&path).expect("read the file to edit");
    assert!(text.contains(from), "{relative} has no {from:?}: {text}");
    std::fs::write(&path, text.replace(from, to)).expect("write the edit");
}

/// An edit made to the rules file behind the import's back — another editor,
/// not the Edit Rules tab — is in the very next dry-run of the SAME staged
/// upload. Nothing between the two may hold on to the rules as they were.
#[tokio::test]
async fn a_rules_file_edited_between_two_dry_runs_is_read_again() {
    require_hledger!();
    let tree = Tree::with_rules();
    let (_, staged) = upload(&tree, "bank.csv", STATEMENT.as_bytes().to_vec()).await;
    let id = staged["stageId"].as_str().expect("a stageId");
    let body = dry_run_body(id, "import/bank.csv.rules");

    let (status, first) = post(&tree, "/api/import/dry-run", body.clone()).await;
    assert_eq!(status, StatusCode::OK, "{first}");
    assert_eq!(starbucks_account(&first), "expenses:food:coffee");

    edit_file(
        &tree,
        "import/bank.csv.rules",
        "account2 expenses:food:coffee",
        "account2 expenses:food:treats",
    );

    let (status, second) = post(&tree, "/api/import/dry-run", body).await;
    assert_eq!(status, StatusCode::OK, "{second}");
    assert_eq!(starbucks_account(&second), "expenses:food:treats");
}

/// The same through a rules file the chosen one `include`s: the included file
/// is in play too, and an edit to it changes the next dry-run.
#[tokio::test]
async fn an_included_rules_file_edited_between_two_dry_runs_is_read_again() {
    require_hledger!();
    let tree = Tree::with_rules();
    let rules = std::fs::read_to_string(tree.path("import/bank.csv.rules")).expect("rules");
    // Move the coffee rule into a shared file the bank's rules include.
    let (head, coffee) = rules
        .split_once("if\nCOFFEE")
        .expect("the fixture's coffee rule");
    let (coffee, tail) = coffee
        .split_once("\n\nif LANDLORD")
        .expect("the rule after the coffee rule");
    std::fs::write(
        tree.path("import/shared.rules"),
        format!("if\nCOFFEE{coffee}\n"),
    )
    .expect("write the shared rules");
    std::fs::write(
        tree.path("import/bank.csv.rules"),
        format!("{head}include shared.rules\n\nif LANDLORD{tail}"),
    )
    .expect("rewrite the bank rules");

    let (_, staged) = upload(&tree, "bank.csv", STATEMENT.as_bytes().to_vec()).await;
    let id = staged["stageId"].as_str().expect("a stageId");
    let body = dry_run_body(id, "import/bank.csv.rules");
    let (status, first) = post(&tree, "/api/import/dry-run", body.clone()).await;
    assert_eq!(status, StatusCode::OK, "{first}");
    assert_eq!(starbucks_account(&first), "expenses:food:coffee", "{first}");

    edit_file(
        &tree,
        "import/shared.rules",
        "account2 expenses:food:coffee",
        "account2 expenses:food:treats",
    );

    let (status, second) = post(&tree, "/api/import/dry-run", body).await;
    assert_eq!(status, StatusCode::OK, "{second}");
    assert_eq!(starbucks_account(&second), "expenses:food:treats");
}

/// Uploading the very same bytes again after a rules edit is a new staging
/// that reads the rules as they are now: the candidate card's sample and the
/// dry-run both show the edit. Nothing is keyed on the CSV's content alone.
#[tokio::test]
async fn re_uploading_identical_bytes_after_a_rules_edit_sees_the_edit() {
    require_hledger!();
    let tree = Tree::with_rules();
    let (_, first) = upload(&tree, "bank.csv", STATEMENT.as_bytes().to_vec()).await;
    let first_id = first["stageId"].as_str().expect("a stageId").to_string();

    edit_file(
        &tree,
        "import/bank.csv.rules",
        "account2 expenses:food:coffee",
        "account2 expenses:food:treats",
    );

    let (status, second) = upload(&tree, "bank.csv", STATEMENT.as_bytes().to_vec()).await;
    assert_eq!(status, StatusCode::OK, "{second}");
    let second_id = second["stageId"].as_str().expect("a stageId");
    assert_ne!(first_id, second_id, "each upload is its own staging");
    let sample = second["candidates"][0]["sample"].to_string();
    assert!(!sample.contains("expenses:food:coffee"), "{sample}");

    let (status, preview) = post(
        &tree,
        "/api/import/dry-run",
        dry_run_body(second_id, "import/bank.csv.rules"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    assert_eq!(starbucks_account(&preview), "expenses:food:treats");
}

/// `rules-revision` answers the token the dry run carried until a rules file
/// in play changes — the chosen one or one it includes — and a different one
/// after. An unrelated rules file moves nothing, and a stage no dry run has
/// read a rules file for answers `null`.
#[tokio::test]
async fn the_rules_revision_moves_only_when_a_rules_file_in_play_changes() {
    require_hledger!();
    let tree = Tree::with_rules();
    edit_file(
        &tree,
        "import/bank.csv.rules",
        "if LANDLORD LLC",
        "include shared.rules\n\nif LANDLORD LLC",
    );
    std::fs::write(tree.path("import/shared.rules"), "; shared\n").expect("shared rules");
    std::fs::write(tree.path("import/other.csv.rules"), "skip 1\n").expect("other rules");

    let (_, staged) = upload(&tree, "bank.csv", STATEMENT.as_bytes().to_vec()).await;
    let id = staged["stageId"].as_str().expect("a stageId");
    let ask = json!({"stageId": id, "rulesId": "import/bank.csv.rules"});

    let (status, before) = post(&tree, "/api/import/rules-revision", ask.clone()).await;
    assert_eq!(status, StatusCode::OK, "{before}");
    assert_eq!(before["rulesRevision"], Value::Null, "no dry run yet");

    let (status, run) = post(
        &tree,
        "/api/import/dry-run",
        dry_run_body(id, "import/bank.csv.rules"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{run}");
    let carried = run["rulesRevision"]
        .as_str()
        .expect("a rulesRevision")
        .to_string();

    let now = |tree: &Tree| {
        let ask = ask.clone();
        let router = tree.router();
        async move {
            let request = Request::builder()
                .method("POST")
                .uri("/api/import/rules-revision")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(serde_json::to_vec(&ask).expect("serialize")))
                .expect("request builds");
            let (_, text) = send(router, request).await;
            json_or_text(&text)["rulesRevision"]
                .as_str()
                .expect("a revision")
                .to_string()
        }
    };
    assert_eq!(now(&tree).await, carried, "nothing changed");

    std::fs::write(tree.path("import/other.csv.rules"), "skip 2\n").expect("other rules");
    assert_eq!(now(&tree).await, carried, "a rules file not in play");

    std::fs::write(
        tree.path("import/shared.rules"),
        "if STARBUCKS\n    account2 expenses:food:treats\n",
    )
    .expect("shared rules");
    let edited = now(&tree).await;
    assert_ne!(edited, carried, "an included rules file is in play");

    let (_, rerun) = post(
        &tree,
        "/api/import/dry-run",
        dry_run_body(id, "import/bank.csv.rules"),
    )
    .await;
    assert_eq!(rerun["rulesRevision"].as_str(), Some(edited.as_str()));

    // Asked about a rules file this stage's dry run did not read: no answer.
    let (_, other) = post(
        &tree,
        "/api/import/rules-revision",
        json!({"stageId": id, "rulesId": "import/other.csv.rules"}),
    )
    .await;
    assert_eq!(other["rulesRevision"], Value::Null);
}

// ===========================================================================
// The candidate cards, ranked again when a rules file under them changes
// ===========================================================================

/// What `rules-revision` answers for the cards of stage `id` right now.
async fn cards_revision_now(tree: &Tree, id: &str) -> String {
    let (status, body) = post(tree, "/api/import/rules-revision", json!({"stageId": id})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["rulesRevision"],
        Value::Null,
        "no rules file asked about"
    );
    body["candidatesRevision"]
        .as_str()
        .unwrap_or_else(|| panic!("a candidatesRevision in {body}"))
        .to_string()
}

/// The card for `rules_id` in a `candidates` list.
fn card<'a>(candidates: &'a Value, rules_id: &str) -> &'a Value {
    candidates
        .as_array()
        .and_then(|cards| cards.iter().find(|card| card["id"] == rules_id))
        .unwrap_or_else(|| panic!("no card for {rules_id} in {candidates}"))
}

/// A staged upload of [`STATEMENT`], its stage id and the revision its cards
/// were ranked under.
async fn staged_cards(tree: &Tree) -> (Value, String, String) {
    let (status, staged) = upload(tree, "bank.csv", STATEMENT.as_bytes().to_vec()).await;
    assert_eq!(status, StatusCode::OK, "{staged}");
    let id = staged["stageId"].as_str().expect("a stageId").to_string();
    let revision = staged["candidatesRevision"]
        .as_str()
        .unwrap_or_else(|| panic!("a candidatesRevision in {staged}"))
        .to_string();
    (staged, id, revision)
}

/// An edit to a card's rules file moves the cards' revision, and ranking again
/// shows the edit in that card's sample. The new revision is the one the cheap
/// check now answers, so the screen settles.
#[tokio::test]
async fn the_candidate_cards_follow_an_edited_rules_file() {
    require_hledger!();
    let tree = Tree::with_rules();
    let (staged, id, revision) = staged_cards(&tree).await;
    let sample = card(&staged["candidates"], "import/bank.csv.rules")["sample"].to_string();
    assert!(sample.contains("expenses:food:coffee"), "{sample}");
    assert_eq!(
        cards_revision_now(&tree, &id).await,
        revision,
        "nothing changed"
    );

    edit_file(
        &tree,
        "import/bank.csv.rules",
        "account2 expenses:food:coffee",
        "account2 expenses:food:treats",
    );
    let moved = cards_revision_now(&tree, &id).await;
    assert_ne!(moved, revision, "a card's rules file changed");

    let (status, ranked) = post(
        &tree,
        "/api/import/candidates",
        json!({"stageId": id, "since": revision}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{ranked}");
    let sample = card(&ranked["candidates"], "import/bank.csv.rules")["sample"].to_string();
    assert!(sample.contains("expenses:food:treats"), "{sample}");
    assert!(!sample.contains("expenses:food:coffee"), "{sample}");
    assert_eq!(ranked["candidatesRevision"].as_str(), Some(moved.as_str()));
    assert_eq!(cards_revision_now(&tree, &id).await, moved, "settled");
}

/// The same through a rules file a card's file `include`s.
#[tokio::test]
async fn the_candidate_cards_follow_an_edited_included_rules_file() {
    require_hledger!();
    let tree = Tree::with_rules();
    edit_file(
        &tree,
        "import/bank.csv.rules",
        "if\nCOFFEE\nSTARBUCKS\nPEETS\n    account2 expenses:food:coffee\n",
        "include shared.rules\n",
    );
    std::fs::write(
        tree.path("import/shared.rules"),
        "if STARBUCKS\n    account2 expenses:food:coffee\n",
    )
    .expect("shared rules");
    let (staged, id, revision) = staged_cards(&tree).await;
    let sample = card(&staged["candidates"], "import/bank.csv.rules")["sample"].to_string();
    assert!(sample.contains("expenses:food:coffee"), "{sample}");

    edit_file(
        &tree,
        "import/shared.rules",
        "expenses:food:coffee",
        "expenses:food:treats",
    );
    assert_ne!(cards_revision_now(&tree, &id).await, revision);

    let (status, ranked) = post(
        &tree,
        "/api/import/candidates",
        json!({"stageId": id, "since": revision}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{ranked}");
    let sample = card(&ranked["candidates"], "import/bank.csv.rules")["sample"].to_string();
    assert!(sample.contains("expenses:food:treats"), "{sample}");
}

/// A `since` that is still current ranks nothing: `candidates` is `null` and
/// the revision comes back as it was. A file that is not a rules file, or a
/// write of the same bytes, moves nothing.
#[tokio::test]
async fn an_unchanged_candidates_revision_ranks_nothing() {
    require_hledger!();
    let tree = Tree::with_rules();
    let (_, id, revision) = staged_cards(&tree).await;

    std::fs::write(tree.path("notes.txt"), "still not a rules file\n").expect("bystander");
    let rules = std::fs::read(tree.path("import/bank.csv.rules")).expect("rules");
    std::fs::write(tree.path("import/bank.csv.rules"), rules).expect("same bytes");
    assert_eq!(cards_revision_now(&tree, &id).await, revision);

    let (status, answer) = post(
        &tree,
        "/api/import/candidates",
        json!({"stageId": id, "since": revision}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["candidates"], Value::Null, "{answer}");
    assert_eq!(
        answer["candidatesRevision"].as_str(),
        Some(revision.as_str())
    );

    // No `since` (the header's Refresh): ranked regardless, same answer.
    let (status, forced) = post(&tree, "/api/import/candidates", json!({"stageId": id})).await;
    assert_eq!(status, StatusCode::OK, "{forced}");
    card(&forced["candidates"], "import/bank.csv.rules");
    assert_eq!(
        forced["candidatesRevision"].as_str(),
        Some(revision.as_str())
    );
}

/// A rules file made while the screen is open moves the revision, and ranking
/// again offers it as a card. One deleted takes its card with it.
#[tokio::test]
async fn a_rules_file_made_after_staging_becomes_a_card() {
    require_hledger!();
    let tree = Tree::with_rules();
    let (staged, id, revision) = staged_cards(&tree).await;
    assert_eq!(staged["candidates"].as_array().map(Vec::len), Some(1));

    let rules = std::fs::read_to_string(tree.path("import/bank.csv.rules")).expect("rules");
    std::fs::write(
        tree.path("import/fresh.csv.rules"),
        rules.replace("expenses:food:coffee", "expenses:food:fresh"),
    )
    .expect("a new rules file");
    let moved = cards_revision_now(&tree, &id).await;
    assert_ne!(moved, revision, "a rules file appeared");

    let (status, ranked) = post(
        &tree,
        "/api/import/candidates",
        json!({"stageId": id, "since": revision}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{ranked}");
    let sample = card(&ranked["candidates"], "import/fresh.csv.rules")["sample"].to_string();
    assert!(sample.contains("expenses:food:fresh"), "{sample}");
    card(&ranked["candidates"], "import/bank.csv.rules");

    std::fs::remove_file(tree.path("import/fresh.csv.rules")).expect("delete it");
    let after = ranked["candidatesRevision"].as_str().expect("a revision");
    assert_ne!(
        cards_revision_now(&tree, &id).await,
        after,
        "a card's file went"
    );
    let (_, ranked) = post(&tree, "/api/import/candidates", json!({"stageId": id})).await;
    assert_eq!(
        ranked["candidates"].as_array().map(Vec::len),
        Some(1),
        "{ranked}"
    );
}

/// A stage id this server is not holding is refused by both routes, whatever
/// its shape; nothing is ranked for it.
#[tokio::test]
async fn the_candidates_routes_refuse_a_stage_they_do_not_hold() {
    let tree = Tree::bare();
    for stage_id in ["not-a-stage", "00000000000000000000000000000000"] {
        let (status, body) = post(
            &tree,
            "/api/import/candidates",
            json!({"stageId": stage_id}),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{stage_id}: {body}");
        let (status, body) = post(
            &tree,
            "/api/import/rules-revision",
            json!({"stageId": stage_id}),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{stage_id}: {body}");
    }
    let (status, body) = post(
        &tree,
        "/api/import/candidates",
        json!({"stageId": "00000000000000000000000000000000", "extra": 1}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "unknown fields: {body}");
}

/// With no rules files at all there are no cards, but the revision is still
/// answered and still settles, so a poll has nothing to chase.
#[tokio::test]
async fn a_stage_with_no_cards_still_has_a_settled_revision() {
    let tree = Tree::bare();
    let (_, id, revision) = staged_cards(&tree).await;
    assert_eq!(cards_revision_now(&tree, &id).await, revision);
}

// ---------------------------------------------------------------------------
// Apple receipt emails
// ---------------------------------------------------------------------------

/// One of the receipt importer's own synthetic fixtures (invented orders, no
/// real mail).
fn apple_fixture(relative: &str) -> Vec<u8> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../ledgeline-apple-email-import/tests/fixtures")
        .join(relative);
    std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// Messages as one mbox, the way the SPA joins several dropped `.eml`.
fn apple_mbox(messages: &[&str]) -> Vec<u8> {
    let mut mbox = Vec::new();
    for message in messages {
        mbox.extend_from_slice(b"From ledgeline Thu Jan  1 00:00:00 1970\n");
        mbox.extend_from_slice(&apple_fixture(message));
        mbox.extend_from_slice(b"\n");
    }
    mbox
}

/// The receipt importer's header, as the stage's preview reports it.
fn apple_columns() -> Value {
    json!(ledgeline_apple_email_import::csv::COLUMNS)
}

#[tokio::test]
async fn an_apple_receipt_email_stages_as_the_receipt_csv() {
    let tree = Tree::bare();
    let (status, staged) = upload(
        &tree,
        "Your receipt from Apple..eml",
        apple_fixture("good/itemized-mixed.eml"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{staged}");
    assert_eq!(staged["format"], json!("csv"), "{staged}");
    assert_eq!(staged["preview"]["header"], apple_columns(), "{staged}");
    assert!(
        staged["preview"]["rowCount"].as_u64().unwrap_or(0) >= 1,
        "{staged}"
    );
    // Named for the rules file that ships with the importer, so a first
    // import and a matched one save the CSV under the same name.
    assert_eq!(
        staged["defaults"]["csvPath"],
        json!("apple-receipts.csv"),
        "{staged}"
    );
}

#[tokio::test]
async fn several_receipts_in_one_mbox_become_one_csv() {
    let tree = Tree::bare();
    let (_, one) = upload(&tree, "a.eml", apple_fixture("good/itemized-mixed.eml")).await;
    let (_, other) = upload(&tree, "b.eml", apple_fixture("good/renewal-annual.eml")).await;
    let (status, both) = upload(
        &tree,
        "apple-receipts.mbox",
        apple_mbox(&["good/itemized-mixed.eml", "good/renewal-annual.eml"]),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{both}");
    assert_eq!(both["preview"]["header"], apple_columns(), "{both}");
    let rows = |v: &Value| v["preview"]["rowCount"].as_u64().expect("rowCount");
    assert_eq!(rows(&both), rows(&one) + rows(&other), "{both}");
}

#[tokio::test]
async fn email_that_is_not_an_apple_receipt_is_refused_by_name() {
    let tree = Tree::bare();
    let (status, body) = upload(&tree, "news.eml", apple_fixture("other/marketing.eml")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(as_text(&body).contains("isn't an Apple receipt"), "{body}");
}

#[tokio::test]
async fn a_lone_receipt_that_does_not_add_up_is_refused() {
    let tree = Tree::bare();
    let (status, body) = upload(
        &tree,
        "receipt.eml",
        apple_fixture("bad/itemized-total-mismatch.eml"),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(
        as_text(&body).contains("could not be read, so nothing was imported"),
        "{body}"
    );
}

#[tokio::test]
async fn a_mailbox_of_only_rejected_receipts_is_refused_naming_each() {
    let tree = Tree::bare();
    let (status, body) = upload(
        &tree,
        "receipts.mbox",
        apple_mbox(&[
            "bad/itemized-total-mismatch.eml",
            "bad/renewal-items-not-subtotal.eml",
            "other/marketing.eml",
        ]),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let text = as_text(&body);
    assert!(
        text.contains("2 Apple receipts could not be read, so nothing was imported"),
        "{body}"
    );
}

#[tokio::test]
async fn a_mixed_mailbox_imports_the_good_receipt_and_names_what_it_skipped() {
    let tree = Tree::bare();
    let (_, good) = upload(&tree, "a.eml", apple_fixture("good/itemized-mixed.eml")).await;
    assert!(
        good["notes"].as_array().is_some_and(Vec::is_empty),
        "a clean receipt has nothing to say: {good}"
    );
    let (status, mixed) = upload(
        &tree,
        "receipts.mbox",
        apple_mbox(&[
            "good/itemized-mixed.eml",
            "bad/itemized-total-mismatch.eml",
            "other/marketing.eml",
        ]),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{mixed}");
    assert_eq!(mixed["preview"]["header"], apple_columns(), "{mixed}");
    // Rows from the good receipt only.
    assert_eq!(
        mixed["preview"]["rowCount"], good["preview"]["rowCount"],
        "{mixed}"
    );
    assert_eq!(mixed["preview"]["rows"], good["preview"]["rows"], "{mixed}");

    let notes = mixed["notes"].as_array().expect("notes");
    assert_eq!(notes.len(), 1, "{mixed}");
    let note = &notes[0];
    assert_eq!(note["kind"], json!("receiptsSkipped"), "{note}");
    assert_eq!(note["notReceipts"], json!(1), "{note}");
    assert_eq!(note["more"], json!(0), "{note}");
    let receipts = note["receipts"].as_array().expect("receipts");
    assert_eq!(receipts.len(), 1, "{note}");
    let label = receipts[0]["label"].as_str().expect("label");
    // "<date> <order id>": the receipt's layout parsed, only its sums did not.
    assert!(
        label.split_once(' ').is_some_and(|(date, order)| {
            date.len() == 10 && date.as_bytes()[4] == b'-' && !order.is_empty()
        }),
        "{note}"
    );
    assert!(
        receipts[0]["reason"]
            .as_str()
            .is_some_and(|reason| reason.contains("is not the total")),
        "{note}"
    );
}

#[tokio::test]
async fn the_bundled_apple_rules_file_is_the_candidate_for_a_receipt() {
    require_hledger!();
    let tree = Tree::with_rules();
    std::fs::write(
        tree.path("import/apple-receipts.csv.rules"),
        ledgeline_apple_email_import::EXAMPLE_RULES,
    )
    .expect("write the apple rules");
    let (status, staged) = upload(
        &tree,
        "receipt.eml",
        apple_fixture("good/itemized-mixed.eml"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{staged}");
    let candidates = staged["candidates"].as_array().expect("candidates");
    assert_eq!(
        candidates.first().map(|c| &c["id"]),
        Some(&json!("import/apple-receipts.csv.rules")),
        "{staged}"
    );
    assert_eq!(
        staged["defaults"]["csvPath"],
        json!("import/apple-receipts.csv"),
        "{staged}"
    );
}
