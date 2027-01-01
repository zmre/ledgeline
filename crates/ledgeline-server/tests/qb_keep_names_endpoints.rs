//! The QuickBooks import's two naming modes and QuickBooks' Account List,
//! over HTTP: `GET /api/import/qb-journal/{stageId}?mode=`, the
//! `…/{stageId}/account-list` upload, `POST /api/import/qb-journal/declare`,
//! and a commit in each mode.
//!
//! Fixtures: `simple.xlsx` (four accounts), `odd-names.xlsx` (names that
//! can't be written as they are) and `account-list.xlsx`/`.csv` (the invented
//! chart that types them), all in `fixtures/import/qb-journal/`. Hermetic: the
//! workbook worker is this crate's own binary, and nothing shells out to
//! hledger.

mod common;

use axum::body::Body;
use axum::http::{HeaderName, Request, StatusCode, header};
use common::fixtures_dir;
use http_body_util::BodyExt;
use ledgeline::{AppState, router_with_state};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

const FILENAME: &str = "x-ledgeline-filename";

/// A ledger with no transactions yet: the default mode is keep.
const NEW_LEDGER: &str = "; a new ledger\n";

/// A ledger with a transaction and no aliases: the default mode is rename.
const OPENING: &str = "2026-01-01 opening balances\n\
                       \x20   assets:bank:checking   $1000.00\n\
                       \x20   equity:opening\n";

struct Tree {
    dir: TempDir,
    state: AppState,
}

impl Tree {
    fn with_journal(text: &str) -> Self {
        common::use_built_workbook_worker();
        let dir = TempDir::new().expect("temp dir");
        std::fs::write(dir.path().join("main.journal"), text).expect("write journal");
        let state = AppState::from_journal_path(dir.path().join("main.journal"))
            .expect("the scratch journal opens");
        Self { dir, state }
    }

    fn journal_text(&self) -> String {
        std::fs::read_to_string(self.dir.path().join("main.journal")).expect("journal readable")
    }

    async fn send(&self, request: Request<Body>) -> (StatusCode, Value) {
        let response = router_with_state(self.state.clone())
            .oneshot(request)
            .await
            .expect("router responds");
        let status = response.status();
        let body = response
            .into_body()
            .collect()
            .await
            .expect("body collects")
            .to_bytes();
        let text = String::from_utf8_lossy(&body).into_owned();
        (
            status,
            serde_json::from_str(&text).unwrap_or(Value::String(text)),
        )
    }

    async fn get(&self, uri: &str) -> (StatusCode, Value) {
        self.send(
            Request::builder()
                .uri(uri)
                .body(Body::empty())
                .expect("request builds"),
        )
        .await
    }

    async fn post(&self, uri: &str, body: Value) -> (StatusCode, Value) {
        self.send(
            Request::builder()
                .method("POST")
                .uri(uri)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(serde_json::to_vec(&body).expect("serialize")))
                .expect("request builds"),
        )
        .await
    }

    async fn upload(&self, uri: &str, name: &str, bytes: Vec<u8>) -> (StatusCode, Value) {
        self.send(
            Request::builder()
                .method("POST")
                .uri(uri)
                .header(HeaderName::from_static(FILENAME), name)
                .header(header::CONTENT_TYPE, "application/octet-stream")
                .body(Body::from(bytes))
                .expect("request builds"),
        )
        .await
    }

    /// Stage `fixture`, returning its stage id.
    async fn stage(&self, fixture: &str) -> String {
        let (status, body) = self
            .upload("/api/import/stage", fixture, qb_fixture(fixture))
            .await;
        assert_eq!(status, StatusCode::OK, "{fixture}: {body}");
        body["stageId"].as_str().expect("stageId").to_string()
    }

    /// Hold `account-list.xlsx` with `stage`.
    async fn give_list(&self, stage: &str, fixture: &str) {
        let (status, body) = self
            .upload(
                &format!("/api/import/qb-journal/{stage}/account-list"),
                fixture,
                qb_fixture(fixture),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["accounts"], 49, "{body}");
    }

    async fn preview(&self, stage: &str, mode: Option<&str>) -> Value {
        let uri = match mode {
            Some(mode) => format!("/api/import/qb-journal/{stage}?mode={mode}"),
            None => format!("/api/import/qb-journal/{stage}"),
        };
        let (status, body) = self.get(&uri).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    }

    /// Declare every pending keep-mode account with the type the preview
    /// suggests (or `fallback` when nothing suggests one).
    async fn declare_suggested(&self, stage: &str, fallback: &str) -> Value {
        let preview = self.preview(stage, Some("keep")).await;
        let accounts: Vec<Value> = preview["keep"]["accounts"]
            .as_array()
            .expect("keep accounts")
            .iter()
            .map(|account| {
                json!({
                    "source": account["source"],
                    "type": account["type"].as_str().unwrap_or(fallback),
                })
            })
            .collect();
        let (status, body) = self
            .post(
                "/api/import/qb-journal/declare",
                json!({ "stageId": stage, "mode": "keep", "accounts": accounts }),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    }

    async fn commit(&self, stage: &str, mode: &str) -> (StatusCode, Value) {
        self.post(
            "/api/import/qb-journal/commit",
            json!({ "stageId": stage, "mode": mode }),
        )
        .await
    }
}

fn qb_fixture(name: &str) -> Vec<u8> {
    let path = fixtures_dir().join("import/qb-journal").join(name);
    std::fs::read(&path).unwrap_or_else(|error| panic!("fixture {name} should read: {error}"))
}

fn strings(value: &Value) -> Vec<String> {
    value
        .as_array()
        .unwrap_or_else(|| panic!("an array: {value}"))
        .iter()
        .map(|item| item.as_str().expect("a string").to_string())
        .collect()
}

/// The declaration line for `account`, if the text has one.
fn declaration<'a>(text: &'a str, account: &str) -> Vec<&'a str> {
    let wanted = format!("account {account}");
    text.lines()
        .filter(|line| {
            line.strip_prefix(&wanted)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with("  "))
        })
        .collect()
}

// ===========================================================================
// The default mode
// ===========================================================================

#[tokio::test]
async fn a_new_ledger_defaults_to_keeping_quickbooks_names() {
    let tree = Tree::with_journal(NEW_LEDGER);
    let stage = tree.stage("simple.xlsx").await;
    let preview = tree.preview(&stage, None).await;
    assert_eq!(preview["mode"], "keep", "{preview}");
    assert_eq!(preview["defaultMode"], "keep");
    assert_eq!(preview["canKeep"], true);
    let names: Vec<String> = preview["keep"]["accounts"]
        .as_array()
        .expect("accounts")
        .iter()
        .map(|account| account["name"].as_str().expect("name").to_string())
        .collect();
    for name in [
        "Riverbank BUSINESS CHECKING (0002)",
        "3000 Member Equity",
        "2005 Northbank Credit Card",
        "6000 Sales and Marketing",
        "6000 Sales and Marketing:6001 Sales & Marketing Tools",
    ] {
        assert!(names.contains(&name.to_string()), "{name}: {names:?}");
    }
    // Without a list, the number suggests a type, then the sign.
    let equity = preview["keep"]["accounts"]
        .as_array()
        .expect("accounts")
        .iter()
        .find(|account| account["name"] == "3000 Member Equity")
        .expect("listed");
    assert_eq!(equity["type"], "E");
    assert_eq!(equity["typeSource"], "number");
    // Every account, parents included, still waits for a person to confirm
    // its type.
    assert_eq!(
        strings(&preview["unmappedAccounts"]).len(),
        preview["keep"]["accounts"]
            .as_array()
            .expect("accounts")
            .len()
    );
}

#[tokio::test]
async fn a_ledger_with_transactions_defaults_to_renaming_and_the_mode_switches() {
    let tree = Tree::with_journal(OPENING);
    let stage = tree.stage("simple.xlsx").await;
    let preview = tree.preview(&stage, None).await;
    assert_eq!(preview["mode"], "rename", "{preview}");
    assert_eq!(preview["defaultMode"], "rename");
    assert!(preview["keep"].is_null());
    assert_eq!(strings(&preview["unmappedAccounts"]).len(), 4);

    let kept = tree.preview(&stage, Some("keep")).await;
    assert_eq!(kept["mode"], "keep");
    assert_eq!(kept["defaultMode"], "rename");
    assert!(kept["keep"]["accounts"].as_array().is_some());

    let (status, body) = tree
        .get(&format!("/api/import/qb-journal/{stage}?mode=sideways"))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
}

// ===========================================================================
// Keep mode
// ===========================================================================

#[tokio::test]
async fn keep_mode_refuses_to_commit_until_every_account_is_declared() {
    let tree = Tree::with_journal(NEW_LEDGER);
    let stage = tree.stage("simple.xlsx").await;
    let before = tree.journal_text();
    let (status, body) = tree.commit(&stage, "keep").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(
        body.as_str()
            .unwrap_or_default()
            .contains("aren't declared"),
        "{body}"
    );
    assert_eq!(
        tree.journal_text(),
        before,
        "a refused commit writes nothing"
    );
}

#[tokio::test]
async fn keep_mode_with_the_list_declares_typed_accounts_and_writes_quickbooks_names() {
    let tree = Tree::with_journal(NEW_LEDGER);
    let stage = tree.stage("simple.xlsx").await;
    tree.give_list(&stage, "account-list.xlsx").await;

    let preview = tree.preview(&stage, None).await;
    assert_eq!(preview["accountList"]["fileName"], "account-list.xlsx");
    assert_eq!(preview["accountList"]["accounts"], 49);
    assert!(
        strings(&preview["accountList"]["missing"]).is_empty(),
        "{preview}"
    );
    assert!(
        strings(&preview["accountList"]["unused"]).contains(&"1310 Prepaid Insurance".to_string())
    );
    for account in preview["keep"]["accounts"].as_array().expect("accounts") {
        assert_eq!(account["typeSource"], "list", "{account}");
    }

    let declared = tree.declare_suggested(&stage, "A").await;
    assert_eq!(strings(&declared["declared"]).len(), 5, "{declared}");

    let text = tree.journal_text();
    assert_eq!(
        declaration(&text, "Riverbank BUSINESS CHECKING (0002)"),
        ["account Riverbank BUSINESS CHECKING (0002)  ; type: C"],
        "{text}"
    );
    assert_eq!(
        declaration(&text, "3000 Member Equity"),
        ["account 3000 Member Equity  ; type: E"],
        "{text}"
    );
    assert_eq!(
        declaration(&text, "2005 Northbank Credit Card").len(),
        1,
        "{text}"
    );
    assert!(
        declaration(&text, "2005 Northbank Credit Card")[0].contains("type: L"),
        "{text}"
    );
    // The child inherits its parent's type and role, so its declaration
    // repeats neither.
    assert_eq!(
        declaration(&text, "6000 Sales and Marketing"),
        ["account 6000 Sales and Marketing  ; type: X, kpi: sales-marketing"],
        "{text}"
    );
    assert_eq!(
        declaration(
            &text,
            "6000 Sales and Marketing:6001 Sales & Marketing Tools"
        ),
        ["account 6000 Sales and Marketing:6001 Sales & Marketing Tools"],
        "{text}"
    );
    assert!(
        !text.contains("alias"),
        "keep mode writes no aliases: {text}"
    );

    let after = tree.preview(&stage, None).await;
    assert!(
        after["keep"]["accounts"]
            .as_array()
            .expect("accounts")
            .is_empty(),
        "{after}"
    );
    assert!(strings(&after["unmappedAccounts"]).is_empty());

    let (status, body) = tree.commit(&stage, "keep").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["imported"], 2, "{body}");
    let text = tree.journal_text();
    assert!(
        text.contains("    6000 Sales and Marketing:6001 Sales & Marketing Tools"),
        "{text}"
    );
    assert!(
        text.contains("    Riverbank BUSINESS CHECKING (0002)"),
        "{text}"
    );

    // Re-importing the same export is stable: nothing new, nothing declared
    // twice, nothing pending.
    let again = tree.stage("simple.xlsx").await;
    let preview = tree.preview(&again, None).await;
    assert_eq!(preview["mode"], "keep", "the journal remembers the mode");
    assert!(
        preview["keep"]["accounts"]
            .as_array()
            .expect("accounts")
            .is_empty()
    );
    let (status, body) = tree.commit(&again, "keep").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["imported"], 0, "{body}");
    let after = tree.journal_text();
    assert_eq!(after, text, "a re-import writes nothing");
    assert_eq!(declaration(&after, "3000 Member Equity").len(), 1);
}

#[tokio::test]
async fn keep_mode_writes_names_that_need_changing_safely_and_lists_them() {
    let tree = Tree::with_journal(NEW_LEDGER);
    let stage = tree.stage("odd-names.xlsx").await;
    let preview = tree.preview(&stage, None).await;
    let sanitized: Vec<(String, String)> = preview["keep"]["sanitized"]
        .as_array()
        .expect("sanitized")
        .iter()
        .map(|pair| {
            (
                pair["from"].as_str().expect("from").to_string(),
                pair["to"].as_str().expect("to").to_string(),
            )
        })
        .collect();
    assert!(
        sanitized.contains(&(
            "6100 G&A:6130 Bank #Fees; wire".to_string(),
            "6100 G&A:6130 Bank No.Fees, wire".to_string()
        )),
        "{sanitized:?}"
    );
    assert!(
        sanitized.contains(&(
            "(Legacy) Petty Cash".to_string(),
            "Legacy Petty Cash".to_string()
        )),
        "{sanitized:?}"
    );
    assert_eq!(sanitized.len(), 2, "the checking account's name is fine");

    tree.declare_suggested(&stage, "A").await;
    let (status, body) = tree.commit(&stage, "keep").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["imported"], 2, "{body}");
    let text = tree.journal_text();
    assert!(
        text.contains("    6100 G&A:6130 Bank No.Fees, wire"),
        "{text}"
    );
    assert!(text.contains("    Legacy Petty Cash"), "{text}");
    // What the export called them is kept on the declarations, and nowhere
    // else: neither spelling is an account's name.
    let petty_cash = declaration(&text, "Legacy Petty Cash");
    assert_eq!(petty_cash.len(), 1, "{text}");
    assert!(
        petty_cash[0].contains("original: (Legacy) Petty Cash"),
        "{text}"
    );
    let fees = declaration(&text, "6100 G&A:6130 Bank No.Fees, wire");
    assert_eq!(fees.len(), 1, "{text}");
    assert!(
        fees[0].contains("original: 6100 G&A:6130 Bank #Fees wire"),
        "{text}"
    );
    for odd in ["(Legacy)", "#"] {
        assert!(
            text.lines()
                .filter(|line| line.contains(odd))
                .all(|line| line.starts_with("account ")
                    && line
                        .split("  ;")
                        .next()
                        .is_some_and(|name| !name.contains(odd))),
            "{text}"
        );
    }

    // Stable on a second run: the same names, nothing pending, nothing new.
    let again = tree.stage("odd-names.xlsx").await;
    let preview = tree.preview(&again, None).await;
    assert!(
        strings(&preview["unmappedAccounts"]).is_empty(),
        "{preview}"
    );
    let (status, body) = tree.commit(&again, "keep").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["imported"], 0, "{body}");
}

#[tokio::test]
async fn keep_mode_never_redeclares_and_adds_the_lists_missing_tags_only_where_types_agree() {
    let tree = Tree::with_journal(
        "account Riverbank BUSINESS CHECKING (0002)\n\
         account 3000 Member Equity  ; type: L\n\
         \n\
         2026-01-01 opening balances\n\
         \x20   Riverbank BUSINESS CHECKING (0002)   $1000.00\n\
         \x20   3000 Member Equity\n",
    );
    let stage = tree.stage("simple.xlsx").await;
    tree.give_list(&stage, "account-list.xlsx").await;
    let preview = tree.preview(&stage, None).await;
    assert_eq!(
        preview["mode"], "keep",
        "the journal already posts to QuickBooks names"
    );
    let declared = preview["keep"]["declared"].as_array().expect("declared");
    let riverbank = declared
        .iter()
        .find(|account| account["name"] == "Riverbank BUSINESS CHECKING (0002)")
        .expect("the list adds a type");
    assert_eq!(riverbank["addTags"][0]["name"], "type", "{riverbank}");
    assert_eq!(riverbank["addTags"][0]["value"], "C");
    let equity = declared
        .iter()
        .find(|account| account["name"] == "3000 Member Equity")
        .expect("the list disagrees");
    assert!(equity["differs"].is_string(), "{equity}");

    let answer = tree.declare_suggested(&stage, "A").await;
    assert!(
        strings(&answer["tagged"]).contains(&"Riverbank BUSINESS CHECKING (0002)".to_string()),
        "{answer}"
    );
    assert!(
        answer["skipped"]
            .as_array()
            .expect("skipped")
            .iter()
            .any(|skip| skip["account"] == "3000 Member Equity"),
        "{answer}"
    );
    let text = tree.journal_text();
    // Added the way Settings → Accounts adds a tag to a bare declaration.
    assert_eq!(
        declaration(&text, "Riverbank BUSINESS CHECKING (0002)"),
        ["account Riverbank BUSINESS CHECKING (0002)  ; type:C"],
        "{text}"
    );
    assert_eq!(
        declaration(&text, "3000 Member Equity"),
        ["account 3000 Member Equity  ; type: L"],
        "a declared type is never changed: {text}"
    );
}

/// The screen writes nothing before Import, so the types and the list's tags
/// go in with the entries.
#[tokio::test]
async fn a_commit_declares_the_kept_accounts_and_adds_the_lists_tags_itself() {
    let tree = Tree::with_journal(
        "account Riverbank BUSINESS CHECKING (0002)\n\
         \n\
         2026-01-01 opening balances\n\
         \x20   Riverbank BUSINESS CHECKING (0002)   $1000.00\n\
         \x20   3000 Member Equity\n",
    );
    let stage = tree.stage("simple.xlsx").await;
    tree.give_list(&stage, "account-list.xlsx").await;
    let preview = tree.preview(&stage, None).await;
    let accounts = preview["keep"]["accounts"].as_array().expect("accounts");
    let mapping: serde_json::Map<String, Value> = accounts
        .iter()
        .map(|account| {
            let answer = json!({ "account": account["name"], "type": account["type"] });
            (
                account["source"].as_str().expect("source").to_string(),
                answer,
            )
        })
        .collect();
    let (status, body) = tree
        .post(
            "/api/import/qb-journal/commit",
            json!({ "stageId": stage, "mode": "keep", "mapping": mapping }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let text = tree.journal_text();
    assert_eq!(
        declaration(&text, "Riverbank BUSINESS CHECKING (0002)"),
        ["account Riverbank BUSINESS CHECKING (0002)  ; type:C"],
        "{text}"
    );
    let equity = declaration(&text, "3000 Member Equity");
    assert!(equity[0].contains("type:"), "{equity:?}");
}

#[tokio::test]
async fn a_declare_for_an_account_no_longer_pending_is_a_conflict() {
    let tree = Tree::with_journal(NEW_LEDGER);
    let stage = tree.stage("simple.xlsx").await;
    tree.declare_suggested(&stage, "A").await;
    let (status, body) = tree
        .post(
            "/api/import/qb-journal/declare",
            json!({
                "stageId": stage,
                "mode": "keep",
                "accounts": [{ "source": "3000 Member Equity", "type": "E" }],
            }),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    let (status, body) = tree
        .post(
            "/api/import/qb-journal/declare",
            json!({
                "stageId": stage,
                "mode": "keep",
                "accounts": [{ "source": "3000 Member Equity", "type": "Q" }],
            }),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
}

// ===========================================================================
// Rename mode
// ===========================================================================

#[tokio::test]
async fn rename_mode_shows_the_lists_type_for_each_unmapped_account() {
    let tree = Tree::with_journal(OPENING);
    let stage = tree.stage("simple.xlsx").await;
    tree.give_list(&stage, "account-list.csv").await;
    let preview = tree.preview(&stage, None).await;
    assert_eq!(preview["mode"], "rename");
    let types = &preview["listTypes"];
    assert_eq!(types["Riverbank BUSINESS CHECKING (0002)"]["type"], "C");
    assert_eq!(types["3000 Member Equity"]["type"], "E");
    assert_eq!(types["2005 Northbank Credit Card"]["type"], "L");
    assert_eq!(
        types["6000 Sales and Marketing:6001 Sales & Marketing Tools"]["type"], "X",
        "{types}"
    );
}

#[tokio::test]
async fn rename_mode_declares_new_targets_from_the_list_and_leaves_declared_ones_alone() {
    let tree = Tree::with_journal(&format!(
        "account assets:bank:checking  ; type: C\n\
         alias Riverbank BUSINESS CHECKING (0002) = assets:bank:checking\n\
         alias 3000 Member Equity = equity:members\n\
         alias 2005 Northbank Credit Card = liabilities:card\n\
         alias 6000 Sales and Marketing = expenses:marketing\n\
         \n{OPENING}"
    ));
    let stage = tree.stage("simple.xlsx").await;

    // Without a list there is nothing to declare from.
    let (status, body) = tree
        .post(
            "/api/import/qb-journal/declare",
            json!({ "stageId": stage, "mode": "rename", "accounts": [] }),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    tree.give_list(&stage, "account-list.xlsx").await;
    let (status, body) = tree
        .post(
            "/api/import/qb-journal/declare",
            json!({
                "stageId": stage,
                "mode": "rename",
                "accounts": [
                    { "source": "Riverbank BUSINESS CHECKING (0002)" },
                    { "source": "3000 Member Equity" },
                    { "source": "2005 Northbank Credit Card" },
                    { "source": "6000 Sales and Marketing:6001 Sales & Marketing Tools" },
                ],
            }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let declared = strings(&body["declared"]);
    assert!(
        !declared.contains(&"assets:bank:checking".to_string()),
        "{body}"
    );
    let text = tree.journal_text();
    assert_eq!(
        declaration(&text, "assets:bank:checking"),
        ["account assets:bank:checking  ; type: C"],
        "{text}"
    );
    assert_eq!(
        declaration(&text, "equity:members"),
        ["account equity:members  ; type: E"],
        "{text}"
    );
    assert_eq!(declaration(&text, "liabilities:card").len(), 1, "{text}");
    assert_eq!(
        declaration(&text, "expenses:marketing:6001 Sales & Marketing Tools").len(),
        1,
        "{text}"
    );

    let (status, body) = tree.commit(&stage, "rename").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["imported"], 2, "{body}");

    // A second declare finds nothing new to write.
    let (status, body) = tree
        .post(
            "/api/import/qb-journal/declare",
            json!({
                "stageId": stage,
                "mode": "rename",
                "accounts": [{ "source": "3000 Member Equity" }],
            }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(strings(&body["declared"]).is_empty(), "{body}");
    assert_eq!(declaration(&tree.journal_text(), "equity:members").len(), 1);
}

// ===========================================================================
// The Account List upload
// ===========================================================================

#[tokio::test]
async fn an_account_list_can_be_replaced_removed_and_refused() {
    let tree = Tree::with_journal(NEW_LEDGER);
    let stage = tree.stage("simple.xlsx").await;
    let uri = format!("/api/import/qb-journal/{stage}/account-list");

    let (status, body) = tree
        .upload(&uri, "notes.csv", b"Date,Amount\n2026-01-01,5\n".to_vec())
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    tree.give_list(&stage, "account-list.xlsx").await;
    assert!(!tree.preview(&stage, None).await["accountList"].is_null());

    let (status, body) = tree
        .send(
            Request::builder()
                .method("DELETE")
                .uri(&uri)
                .body(Body::empty())
                .expect("request builds"),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(tree.preview(&stage, None).await["accountList"].is_null());

    let (status, body) = tree
        .upload(
            "/api/import/qb-journal/0123456789abcdef0123456789abcdef/account-list",
            "account-list.xlsx",
            qb_fixture("account-list.xlsx"),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
}
