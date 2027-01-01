//! QIF uploads through `POST /api/import/stage` and the whole-book routes
//! `/api/import/qb-journal/*`: the same stage, preview,
//! mapping and commit the QuickBooks Journal import uses, with the source
//! reported as QIF.
//!
//! Hermetic: nothing here shells out to hledger.

mod common;

#[path = "qif_endpoints/balances.rs"]
mod balances;
#[path = "qif_endpoints/later.rs"]
mod later;
#[path = "qif_endpoints/mine.rs"]
mod mine;
#[path = "qif_endpoints/pieces.rs"]
mod pieces;
#[path = "qif_endpoints/signs.rs"]
mod signs;
#[path = "qif_endpoints/typed.rs"]
mod typed;

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use axum::body::Body;
use axum::http::{HeaderName, Request, StatusCode, header};
use common::fixtures_dir;
use http_body_util::BodyExt;
use ledgeline::{AppState, router_with_state};
use ledgeline_core::vault::{Entry, MemVault, Revision, Vault, VaultError, VaultPath};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

const FILENAME: &str = "x-ledgeline-filename";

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

    fn bare() -> Self {
        Self::with_journal(OPENING)
    }

    fn router(&self) -> axum::Router {
        router_with_state(self.state.clone())
    }

    fn journal_text(&self) -> String {
        std::fs::read_to_string(self.dir.path().join("main.journal")).expect("journal readable")
    }
}

fn qif_fixture(name: &str) -> Vec<u8> {
    std::fs::read(fixtures_dir().join("import/qif").join(name))
        .unwrap_or_else(|error| panic!("fixture {name} should read: {error}"))
}

async fn send(router: axum::Router, request: Request<Body>) -> (StatusCode, Value) {
    let response = router.oneshot(request).await.expect("router responds");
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

async fn get(tree: &Tree, uri: &str) -> (StatusCode, Value) {
    let request = Request::builder()
        .method("GET")
        .uri(uri)
        .body(Body::empty())
        .expect("request builds");
    send(tree.router(), request).await
}

async fn with_json(tree: &Tree, method: &str, uri: &str, body: Value) -> (StatusCode, Value) {
    let request = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(serde_json::to_vec(&body).expect("serialize")))
        .expect("request builds");
    send(tree.router(), request).await
}

async fn upload(tree: &Tree, name: &str, bytes: Vec<u8>) -> (StatusCode, Value) {
    let request = Request::builder()
        .method("POST")
        .uri("/api/import/stage")
        .header(HeaderName::from_static(FILENAME), name)
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .body(Body::from(bytes))
        .expect("request builds");
    send(tree.router(), request).await
}

async fn staged(tree: &Tree, fixture: &str) -> String {
    let (status, body) = upload(tree, fixture, qif_fixture(fixture)).await;
    assert_eq!(status, StatusCode::OK, "{fixture}: {body}");
    assert_eq!(body["format"], "qif", "{body}");
    body["stageId"].as_str().expect("stageId").to_string()
}

async fn preview(tree: &Tree, stage_id: &str) -> Value {
    let (status, body) = get(tree, &format!("/api/import/qb-journal/{stage_id}")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body
}

/// Map each source name to the journal account given, through the existing
/// alias route.
async fn map(tree: &Tree, mappings: &[(&str, &str)]) {
    let (status, aliases) = get(tree, "/api/aliases").await;
    assert_eq!(status, StatusCode::OK, "{aliases}");
    let root = &aliases["files"][0];
    let edits: Vec<Value> = mappings
        .iter()
        .map(|(pattern, replacement)| {
            json!({"kind": "append", "pattern": pattern, "replacement": replacement, "regex": false})
        })
        .collect();
    let (status, response) = with_json(
        tree,
        "PUT",
        &format!("/api/aliases/{}", root["journalId"].as_str().expect("id")),
        json!({"revision": root["revision"], "edits": edits}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{response}");
}

const BANKTIVITY_MAPPING: [(&str, &str); 8] = [
    ("Joint Checking", "assets:bank:checking"),
    ("High Yield Savings", "assets:bank:savings"),
    ("Rewards Card", "liabilities:card"),
    ("Equity:Opening Balances", "equity:opening"),
    ("Paycheck", "revenue:salary"),
    ("Utilities", "expenses:utilities"),
    ("Groceries", "expenses:groceries"),
    ("Interest Income", "revenue:interest"),
];

#[tokio::test]
async fn capabilities_offer_qif_and_qmtf() {
    let tree = Tree::bare();
    let (status, body) = get(&tree, "/api/import/capabilities").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let formats: Vec<&str> = body["formats"]
        .as_array()
        .expect("formats")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(
        formats.windows(2).any(|pair| pair == ["qif", "qmtf"]),
        "{formats:?}"
    );
}

#[tokio::test]
async fn a_qif_upload_previews_with_its_source_and_source_names() {
    let tree = Tree::bare();
    let stage_id = staged(&tree, "banktivity.qif").await;
    let body = preview(&tree, &stage_id).await;
    assert_eq!(body["source"], "qif");
    assert_eq!(body["sourceLabel"], "QIF");
    assert_eq!(body["transactionCount"], 10, "mirrored transfers collapse");
    assert_eq!(body["dateFormat"]["ambiguous"], false);
    let unmapped: Vec<&str> = body["unmappedAccounts"]
        .as_array()
        .expect("unmapped")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert_eq!(
        unmapped,
        vec![
            "Joint Checking",
            "Equity:Opening Balances",
            "Paycheck",
            "High Yield Savings",
            "Utilities:Electric",
            "Utilities:Internet",
            "Rewards Card",
            "Groceries",
            "Interest Income",
        ]
    );
    assert!(body["idMatches"].is_null());
}

#[tokio::test]
async fn a_qmtf_upload_is_staged_as_qif() {
    let tree = Tree::bare();
    staged(&tree, "quicken-mac.qmtf").await;
}

#[tokio::test]
async fn a_qif_named_file_that_is_not_qif_is_refused_by_name() {
    let tree = Tree::bare();
    let (status, body) = upload(&tree, "export.qif", b"Date,Amount\n1/5/26,1\n".to_vec()).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(
        body.as_str()
            .is_some_and(|text| text.contains("no QIF header")),
        "{body}"
    );
}

#[tokio::test]
async fn an_unmapped_commit_names_qif_accounts() {
    let tree = Tree::bare();
    let stage_id = staged(&tree, "banktivity.qif").await;
    let (status, body) = with_json(
        &tree,
        "POST",
        "/api/import/qb-journal/commit",
        json!({"stageId": stage_id}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(
        body.as_str()
            .is_some_and(|text| text.contains("these QIF accounts have no matching alias")),
        "{body}"
    );
}

#[tokio::test]
async fn a_mapped_qif_commits_once_and_reimports_as_unchanged() {
    let tree = Tree::bare();
    map(&tree, &BANKTIVITY_MAPPING).await;
    let stage_id = staged(&tree, "banktivity.qif").await;
    let body = preview(&tree, &stage_id).await;
    assert_eq!(body["unmappedAccounts"], json!([]), "{body}");
    assert_eq!(body["idMatches"]["new"], 10);

    let (status, result) = with_json(
        &tree,
        "POST",
        "/api/import/qb-journal/commit",
        json!({"stageId": stage_id}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{result}");
    assert_eq!(result["imported"], 10);

    let journal = tree.journal_text();
    assert!(journal.contains("; id: qif-"), "{journal}");
    assert!(
        journal.contains("2026-01-01 * Opening Balance"),
        "cleared status is written: {journal}"
    );
    assert!(
        journal.contains("expenses:utilities:Electric"),
        "a parent mapping covers the sub-category: {journal}"
    );
    assert!(journal.contains("class: Personal"), "{journal}");
    assert_eq!(
        journal.matches("Transfer from checking").count(),
        0,
        "the mirrored copy is not written: {journal}"
    );

    // The same file again: every id is already in the journal.
    let again = staged(&tree, "banktivity.qif").await;
    let body = preview(&tree, &again).await;
    assert_eq!(body["idMatches"]["new"], 0, "{body}");
    assert_eq!(body["idMatches"]["unchanged"], 10, "{body}");
}

/// Import pressed twice, or in two windows: each is prepared against the
/// journal as it was, and the later ones find the entries there when they come
/// to write.
#[tokio::test]
async fn imports_made_at_once_write_each_entry_once() {
    let tree = Tree::bare();
    map(&tree, &BANKTIVITY_MAPPING).await;
    let stage_id = staged(&tree, "banktivity.qif").await;
    let all = tokio::join!(
        commit(&tree, &stage_id),
        commit(&tree, &stage_id),
        commit(&tree, &stage_id),
        commit(&tree, &stage_id),
    );
    let imported: Vec<u64> = [all.0, all.1, all.2, all.3]
        .iter()
        .map(|body| body["imported"].as_u64().expect("a count"))
        .collect();
    assert_eq!(imported.iter().sum::<u64>(), 10, "{imported:?}");
    assert_eq!(tree.journal_text().matches("id: qif-").count(), 10);
}

#[tokio::test]
async fn a_check_number_becomes_the_transaction_code() {
    let tree = Tree::bare();
    map(
        &tree,
        &[
            ("Checking", "assets:bank:checking"),
            ("Equity:Opening Balances", "equity:opening"),
            ("Food", "expenses:food"),
            ("Household", "expenses:household"),
            ("Salary", "revenue:salary"),
            ("Taxes", "expenses:taxes"),
            ("Dining", "expenses:dining"),
        ],
    )
    .await;
    let stage_id = staged(&tree, "splits.qif").await;
    let (status, result) = with_json(
        &tree,
        "POST",
        "/api/import/qb-journal/commit",
        json!({"stageId": stage_id}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{result}");
    let journal = tree.journal_text();
    assert!(
        journal.contains("2026-01-05 * (1041) Harbor Market"),
        "{journal}"
    );
    assert!(journal.contains("Produce and pantry"), "{journal}");
}

#[tokio::test]
async fn the_preview_suggests_a_journal_account_for_every_unmapped_qif_account() {
    let tree = Tree::with_journal("account expenses:utilities:electric\n");
    let stage_id = staged(&tree, "banktivity.qif").await;
    let body = preview(&tree, &stage_id).await;
    let suggested = &body["suggestedAccounts"];
    // An existing account with the same last segment wins.
    assert_eq!(
        suggested["Utilities:Electric"], "expenses:utilities:electric",
        "{body}"
    );
    // Otherwise a name under the root the export's kind implies.
    assert_eq!(
        suggested["Equity:Opening Balances"],
        "equity:opening balances"
    );
    assert_eq!(suggested["Interest Income"], "income:Interest Income");
    assert_eq!(suggested["Groceries"], "expenses:Groceries");
    for account in body["unmappedAccounts"].as_array().expect("unmapped") {
        let account = account.as_str().expect("a name");
        assert!(
            suggested[account].is_string(),
            "no suggestion for {account}: {body}"
        );
    }
}

/// Map every unmapped account to the engine's own suggestion, as a user who
/// accepts them all would.
async fn accept_suggestions(tree: &Tree, stage_id: &str) {
    let body = preview(tree, stage_id).await;
    let suggested = body["suggestedAccounts"].as_object().expect("suggestions");
    let mappings: Vec<(String, String)> = body["unmappedAccounts"]
        .as_array()
        .expect("unmapped")
        .iter()
        .map(|account| {
            let account = account.as_str().expect("a name").to_string();
            let target = suggested[&account]
                .as_str()
                .expect("a suggestion")
                .to_string();
            (account, target)
        })
        .collect();
    let borrowed: Vec<(&str, &str)> = mappings
        .iter()
        .map(|(from, to)| (from.as_str(), to.as_str()))
        .collect();
    map(tree, &borrowed).await;
}

#[tokio::test]
async fn investment_records_are_written_as_shares_at_their_price() {
    let tree = Tree::bare();
    let stage_id = staged(&tree, "investment.qif").await;
    accept_suggestions(&tree, &stage_id).await;
    let body = preview(&tree, &stage_id).await;
    assert_eq!(body["unmappedAccounts"], json!([]), "{body}");

    let (status, result) = with_json(
        &tree,
        "POST",
        "/api/import/qb-journal/commit",
        json!({"stageId": stage_id}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{result}");

    let journal = tree.journal_text();
    // Buy 40 at $50.00 with a $4.95 commission; a sale at the sale price.
    assert!(
        journal.contains("40 \"ACME Index Fund\" @ $50.00"),
        "{journal}"
    );
    assert!(journal.contains("$4.95"), "{journal}");
    assert!(
        journal.contains("-10 \"ACME Index Fund\" @ $55.00"),
        "{journal}"
    );
    // A reinvested dividend buys shares too.
    assert!(
        journal.contains("0.25 \"ACME Index Fund\" @ $52.00"),
        "{journal}"
    );

    // What was written reads back as exactly what would be written again.
    let again = staged(&tree, "investment.qif").await;
    let body = preview(&tree, &again).await;
    assert_eq!(body["idMatches"]["new"], 0, "{body}");
    assert_eq!(body["idMatches"]["conflicting"], json!([]), "{body}");

    if std::env::var_os("LEDGELINE_HLEDGER_IMPORT_CHECK").is_some() {
        let path = tree.dir.path().join("main.journal");
        let output = std::process::Command::new("hledger")
            .args(["--no-conf", "-f"])
            .arg(&path)
            .args(["bal", "--flat", "--no-total", "-N", "Securities|ACME"])
            .output()
            .expect("hledger runs");
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        // 40 bought, 0.25 reinvested, 10 sold.
        assert!(stdout.contains("30.25 \"ACME Index Fund\""), "{stdout}");
    }
}

/// A brokerage's shares aren't what a bank account holds.
#[tokio::test]
async fn a_bank_account_is_in_money_after_a_brokerages_file() {
    let tree = Tree::with_journal(
        "alias Checking = assets:bank:checking\nalias Broker = assets:broker\n\
         alias Food = expenses:food\nalias Broker:ACME = assets:broker:ACME\n",
    );
    let trade = |action: &str| format!("D1/5/26\nN{action}\nYACME\nI10.00\nQ7\nT70.00\n^\n");
    let broker = format!(
        "!Account\nNBroker\nTInvst\n^\n!Type:Invst\n{}{}",
        trade("Buy"),
        trade("Sell")
    );
    let journal = tree.journal_text();
    std::fs::write(
        tree.dir.path().join("main.journal"),
        format!("{journal}\n2025-01-01 Cash\n    assets:broker  $1.00\n    equity:opening\n"),
    )
    .expect("written");
    let tree = Tree::with_journal(&tree.journal_text());
    let checking = registers(&[("Checking", &record("1/6/26", "-7.00", "", "Lunch", "Food"))]);
    import_all(&tree, &[&broker, &checking]).await;
    let text = tree.journal_text();
    assert!(text.contains("7 ACME @ $10.00"), "{text}");
    assert!(text.contains("assets:bank:checking  $-7.00"), "{text}");
}

/// Payees, memos and categories that mean something in a journal, as a bank's
/// export writes them.
const AWKWARD: &str = "!Account\nNChecking\nTBank\n^\n!Type:Bank\n\
    D1/5'26\nT-4.50\nP(K.17)HARBOR MARKET\nM[12/31]\nLFood:\n^\n\
    D1/6'26\nT-5.50\nP(K.18 HARBOR MARKET\nM8841: HARBOR\nLFood:{x}\n^\n\
    D1/7'26\nT-6.50\nP* PIER 9\nMdate: Friday\nLPets  and garden\n^\n\
    D1/8'26\nT-7.50\nP!PIER 9\nMitem [2/30]\nLTax; state\n^\n";

#[tokio::test]
async fn text_that_means_something_in_a_journal_is_only_text() {
    let tree = Tree::bare();
    let (status, stage) = upload(&tree, "awkward.qif", AWKWARD.into()).await;
    assert_eq!(status, StatusCode::OK, "{stage}");
    let stage_id = stage["stageId"].as_str().expect("stageId");
    // Every category can be mapped by the name the preview asks about.
    let body = preview(&tree, stage_id).await;
    assert_eq!(
        body["unmappedAccounts"],
        json!([
            "Checking",
            "Food:",
            "Food:{x}",
            "Pets  and garden",
            "Tax, state"
        ]),
        "{body}"
    );
    map(
        &tree,
        &[
            ("Checking", "assets:bank:checking"),
            ("Food", "expenses:food"),
            ("Pets  and garden", "expenses:pets"),
            ("Tax, state", "expenses:tax"),
        ],
    )
    .await;
    let commit = json!({"stageId": stage_id, "mode": "rename"});
    let (status, result) = with_json(&tree, "POST", "/api/import/qb-journal/commit", commit).await;
    assert_eq!(status, StatusCode::OK, "{result}");

    let text = tree.journal_text();
    let read = ledgeline_core::parse_journal(&text, "main.journal").expect("parses");
    assert!(read.findings.is_empty(), "{:?}\n{text}", read.findings);
    let entries: Vec<_> = read.transactions[1..]
        .iter()
        .map(|txn| {
            let category = txn
                .postings
                .iter()
                .find(|posting| posting.account.0.starts_with("expenses"))
                .expect("a category posting");
            assert_eq!(txn.code, "", "{text}");
            for posting in &txn.postings {
                assert_eq!((&posting.date, posting.tags.len()), (&None, 0), "{text}");
            }
            let [(name, _)] = &txn.tags[..] else {
                panic!("one tag: {:?}\n{text}", txn.tags);
            };
            assert_eq!(name, "id", "{text}");
            let note = txn.comment.split(", id: ").next().unwrap_or_default();
            (
                txn.description.as_str(),
                category.account.0.as_str(),
                note.to_string(),
            )
        })
        .collect();
    let wrote = |payee, account, memo: &str| (payee, account, memo.to_string());
    assert_eq!(
        entries,
        [
            wrote("(K.17)HARBOR MARKET", "expenses:food", "[ 12/31]"),
            wrote("(K.18 HARBOR MARKET", "expenses:food:x", "8841 : HARBOR"),
            wrote("* PIER 9", "expenses:pets", "date : Friday"),
            wrote("!PIER 9", "expenses:tax", "item [ 2/30]"),
        ],
        "{text}"
    );

    // The same file again: the untouched text still matches what was written.
    let (_, stage) = upload(&tree, "awkward.qif", AWKWARD.into()).await;
    let body = preview(&tree, stage["stageId"].as_str().expect("stageId")).await;
    assert_eq!(body["idMatches"]["unchanged"], 4, "{body}");

    if std::env::var_os("LEDGELINE_HLEDGER_IMPORT_CHECK").is_some() {
        let output = std::process::Command::new("hledger")
            .args(["--no-conf", "-f"])
            .arg(tree.dir.path().join("main.journal"))
            .arg("check")
            .output()
            .expect("hledger runs");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{stderr}\n{text}");
    }
}

async fn commit(tree: &Tree, stage_id: &str) -> Value {
    let body = json!({"stageId": stage_id});
    let (status, result) = with_json(tree, "POST", "/api/import/qb-journal/commit", body).await;
    assert_eq!(status, StatusCode::OK, "{result}");
    result
}

async fn stage_text(tree: &Tree, text: &str) -> String {
    let (status, stage) = upload(tree, "books.qif", text.into()).await;
    assert_eq!(status, StatusCode::OK, "{stage}");
    stage["stageId"].as_str().expect("stageId").to_string()
}

/// Ask hledger, when the environment says it is there: 2, and 1 when there is
/// one.
fn hledger_accepts(tree: &Tree) {
    for hledger in HLEDGERS {
        hledger_says(tree, hledger, &["check"]);
    }
}

const HLEDGERS: [&str; 2] = ["hledger", "hledger1"];

/// What `hledger` prints about `tree`'s journal, or `None` when it isn't asked.
fn hledger_says(tree: &Tree, hledger: &str, args: &[&str]) -> Option<String> {
    std::env::var_os("LEDGELINE_HLEDGER_IMPORT_CHECK")?;
    let run = std::process::Command::new(hledger)
        .args(["-n", "-f"])
        .arg(tree.dir.path().join("main.journal"))
        .args(args)
        .output();
    let output = match run {
        Ok(output) => output,
        Err(error) if hledger == "hledger1" => {
            eprintln!("no hledger1 here: {error}");
            return None;
        }
        Err(error) => panic!("{hledger} runs: {error}"),
    };
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "{hledger}: {stderr}\n{}",
        tree.journal_text()
    );
    Some(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// What `hledger bal ARGS` totals, when hledger is asked.
fn assert_hledger_totals(tree: &Tree, args: &[&str], total: &str) {
    let args: Vec<&str> = ["bal", "-N", "--format", "%(total)"]
        .into_iter()
        .chain(args.iter().copied())
        .collect();
    for hledger in HLEDGERS {
        if let Some(said) = hledger_says(tree, hledger, &args) {
            assert_eq!(said.trim(), total, "{hledger} {args:?}");
        }
    }
}

const BAD_RECORDS: &str = "!Account\nNChecking\nTBank\n^\n!Type:Bank\n\
    D1/13/26\nT-5\nPHarbor Cafe\nLFood\n^\n\
    T-41.10\nPHardware\nLHome\n^\n\
    D13/32/19\nT-12\nPBookshop\nLFood\n^\n\
    D1/14/26\nT1O.00\nPKiosk\nLFood\n^\n\
    D1/15/26\nT-6\nPHarbor Cafe\nLFood\n^\n";

#[tokio::test]
async fn records_that_cannot_be_read_are_listed_and_the_rest_imported() {
    let tree =
        Tree::with_journal("alias Checking = assets:bank:checking\nalias Food = expenses:food\n");
    let stage_id = stage_text(&tree, BAD_RECORDS).await;
    let body = preview(&tree, &stage_id).await;
    let id = |at: usize| body["problems"][at]["id"].clone();
    let problems = json!([
        {
            "id": id(0),
            "line": 11,
            "account": "Checking",
            "text": "T-41.10\nPHardware\nLHome",
            "reason": "no date",
            "fix": "date",
            "amount": "-41.10",
            "reconciled": false,
        },
        {
            "id": id(1),
            "line": 15,
            "account": "Checking",
            "text": "D13/32/19\nT-12\nPBookshop\nLFood",
            "reason": "\"13/32/19\" isn't a date",
            "fix": "date",
            "amount": "-12",
            "reconciled": false,
        },
        {
            "id": id(2),
            "line": 21,
            "account": "Checking",
            "text": "D1/14/26\nT1O.00\nPKiosk\nLFood",
            "reason": "\"1O.00\" isn't an amount",
            "fix": "amount",
            "amount": null,
            "reconciled": false,
        },
    ]);
    assert_eq!(body["problems"], problems);
    assert_eq!(body["problemCount"], 3);
    // `Home` is only in a record that isn't imported, so nobody is asked.
    assert_eq!(body["unmappedAccounts"], json!([]));
    assert_eq!(body["idMatches"]["new"], 2);

    let result = commit(&tree, &stage_id).await;
    assert_eq!(result["imported"], 2);
    assert_eq!(
        (&result["problems"], &result["problemCount"]),
        (&problems, &json!(3))
    );
    assert_eq!(tree.journal_text().matches("Harbor Cafe").count(), 2);
}

#[tokio::test]
async fn a_long_list_of_problems_is_cut_and_still_counted() {
    let tree = Tree::with_journal("alias Checking = assets:bank:checking\n");
    let text = format!(
        "!Account\nNChecking\nTBank\n^\n!Type:Bank\n{}",
        "T1\n^\n".repeat(250)
    );
    let stage_id = stage_text(&tree, &text).await;
    let body = preview(&tree, &stage_id).await;
    assert_eq!(body["problemCount"], 250);
    assert_eq!(body["problems"].as_array().map(Vec::len), Some(200));
    assert_eq!(body["transactionCount"], 0);
}

/// Invented books with everything an earlier version read less of: marks on
/// the two sides of a transfer, notes and a number on its other copy, a
/// correction, two tags, and `?` as both a category and an account.
const BOOKS: &str = r#"!Type:Tag
NAnn
^
NLake
^
!Account
NChecking
TBank
^
!Type:Bank
D1/1/26
T1000
CX
POpening Balance
L[Checking]
^
D1/13/26
T-5
CX
PHarbor Cafe
MLunch
mwith Ann
LFood/Ann:Lake
^
D1/14/26
T-6
PCorner Shop
L?
^
D1/15/26
T-20
PRent share
MHalf
L[?]
^
D1/16/26
T-7
PAdjustment
L[Checking]
^
D1/20/26
T-50
CX
N12
PTo savings
MRoof
L[Savings]
^
D1/21/26
T-100
C*
PMonthly
SFood
$-40
S[Savings]
$-30
S[Savings]
$-30
^
!Account
NSavings
TBank
^
!Type:Bank
D1/20/26
T50
PFrom checking
MRoof fund
N88
L[Checking]
^
D1/21/26
T30
CX
PMonthly
L[Checking]
^
"#;

/// What version 0.5.1 wrote for [`BOOKS`].
const IMPORTED_BY_0_5_1: &str = r#"alias Checking = assets:bank:checking
alias Savings = assets:bank:savings
alias Equity:Opening Balances = equity:opening
alias Food = expenses:food
alias ? = assets:old

2026-01-01 opening balances
    assets:cash   $1000.00
    equity:opening

2026-01-01 * Opening Balance  ; id: qif-1e30fb4bfdffb358
    assets:bank:checking  $1000
    equity:opening        $-1000

2026-01-13 * Harbor Cafe  ; id: qif-e8493871fc7c78bf
    assets:bank:checking  $-5  ; Lunch
    expenses:food         $5  ; class: Ann:Lake

2026-01-14 Corner Shop  ; id: qif-72d92ecd680a7e67
    assets:bank:checking  $-6
    assets:old            $6

2026-01-15 Rent share  ; id: qif-9b28475f27611c2d
    assets:bank:checking  $-20  ; Half
    assets:old            $20

2026-01-16 Adjustment  ; id: qif-e7e199d0357de6be
    assets:bank:checking  $-7
    equity:opening        $7

2026-01-20 * (12) To savings  ; id: qif-42d7a0da2a5cea0f
    assets:bank:checking  $-50  ; Roof
    assets:bank:savings   $50

2026-01-21 * Monthly  ; id: qif-fc9e12428a099514
    assets:bank:checking  $-100
    expenses:food         $40
    assets:bank:savings   $60
"#;

const BOOKS_ALIASES: &str = "alias Checking = assets:bank:checking\n\
    alias Savings = assets:bank:savings\n\
    alias Equity:Opening Balances = equity:opening\n\
    alias Equity:Balance Adjustments = equity:adjustments\n\
    alias Food = expenses:food\n\
    alias ? (category) = expenses:uncategorized\n\
    alias ? = assets:old\n\n";

#[tokio::test]
async fn each_line_is_written_with_its_own_mark_and_every_note() {
    let tree = Tree::with_journal(&format!("{BOOKS_ALIASES}{OPENING}"));
    let stage_id = stage_text(&tree, BOOKS).await;
    let result = commit(&tree, &stage_id).await;
    assert_eq!(result["imported"], 7, "{result}");
    let text = tree.journal_text();
    // The journal has an entry of its own in the account, so what the file says
    // is reconciled is tagged, and only that.
    for entry in [
        // Both sides cleared.
        "2026-01-01 * Opening Balance  ; id: qif-1e30fb4bfdffb358\n\
         \x20   assets:bank:checking  $1000  ; reconciled:2026-01-20\n\
         \x20   equity:opening        $-1000\n",
        "2026-01-13 * Harbor Cafe  ; Lunch / with Ann, id: qif-e8493871fc7c78bf\n\
         \x20   assets:bank:checking  $-5  ; reconciled:2026-01-20\n\
         \x20   expenses:food         $5  ; class: Ann, class: Lake\n",
        "2026-01-14 Corner Shop  ; id: qif-72d92ecd680a7e67\n\
         \x20   assets:bank:checking    $-6\n\
         \x20   expenses:uncategorized  $6\n",
        "2026-01-15 Rent share  ; Half, id: qif-9b28475f27611c2d\n\
         \x20   assets:bank:checking  $-20\n\
         \x20   assets:old            $20\n",
        "2026-01-16 Adjustment  ; id: qif-e7e199d0357de6be\n\
         \x20   assets:bank:checking  $-7\n\
         \x20   equity:adjustments    $7\n",
        // Only one side is, so the mark is on its line.
        "2026-01-20 (12) To savings  ; Roof, id: qif-42d7a0da2a5cea0f\n\
         \x20   * assets:bank:checking  $-50  ; reconciled:2026-01-20\n\
         \x20   assets:bank:savings     $50  ; Roof fund / No. 88\n",
        // Two lines to savings: one is reconciled there, the other is unknown.
        "2026-01-21 * Monthly  ; id: qif-fc9e12428a099514\n\
         \x20   assets:bank:checking  $-100\n\
         \x20   expenses:food         $40\n\
         \x20   assets:bank:savings   $30  ; reconciled:2026-01-21\n\
         \x20   assets:bank:savings   $30\n",
    ] {
        assert!(text.contains(entry), "{entry}\nis not in\n{text}");
    }
    hledger_accepts(&tree);

    let again = stage_text(&tree, BOOKS).await;
    let body = preview(&tree, &again).await;
    assert_eq!(body["idMatches"]["unchanged"], 7, "{body}");
}

#[tokio::test]
async fn books_an_earlier_version_imported_have_nothing_to_change() {
    let tree = Tree::with_journal(IMPORTED_BY_0_5_1);
    let stage_id = stage_text(&tree, BOOKS).await;
    let body = preview(&tree, &stage_id).await;
    // Not even a question about the names that are new since.
    assert_eq!(body["unmappedAccounts"], json!([]), "{body}");
    assert_eq!(
        (&body["idMatches"]["unchanged"], &body["idMatches"]["new"]),
        (&json!(7), &json!(0)),
        "{body}"
    );
    commit(&tree, &stage_id).await;
    assert_eq!(tree.journal_text(), IMPORTED_BY_0_5_1);

    // A new correction is asked about, and the old one still isn't moved.
    let later = BOOKS.replacen(
        "!Account\nNSavings",
        "D2/16/26\nT-3\nPAdjustment\nL[Checking]\n^\n!Account\nNSavings",
        1,
    );
    let stage_id = stage_text(&tree, &later).await;
    let body = preview(&tree, &stage_id).await;
    assert_eq!(
        body["unmappedAccounts"],
        json!(["Equity:Balance Adjustments"])
    );
    map(
        &tree,
        &[("Equity:Balance Adjustments", "equity:adjustments")],
    )
    .await;
    let body = preview(&tree, &stage_id).await;
    assert_eq!(
        (&body["idMatches"]["unchanged"], &body["idMatches"]["new"]),
        (&json!(7), &json!(1)),
        "{body}"
    );
}

#[tokio::test]
async fn marks_made_since_the_import_are_no_conflict_and_survive_an_update() {
    let tree = Tree::with_journal(&format!("{BOOKS_ALIASES}{OPENING}"));
    let stage_id = stage_text(&tree, BOOKS).await;
    commit(&tree, &stage_id).await;
    // The user clears one entry and one line of another, and moves a third to
    // an account of their own.
    let marked = tree
        .journal_text()
        .replace("2026-01-14 Corner", "2026-01-14 * Corner")
        .replace(
            "    assets:old            $20",
            "    ! assets:old            $20",
        )
        .replace("equity:adjustments    $7", "expenses:lost         $7");
    let tree = Tree::with_journal(&marked);
    let stage_id = stage_text(&tree, BOOKS).await;
    let body = preview(&tree, &stage_id).await;
    assert_eq!(body["idMatches"]["unchanged"], 6, "{body}");
    let conflict = &body["idMatches"]["conflicting"][0];
    assert_eq!(conflict["description"], "Adjustment", "{body}");
    assert_eq!(conflict["diffs"].as_array().map(Vec::len), Some(1));

    // An update of a marked entry whose amounts changed keeps its marks.
    let marked = tree
        .journal_text()
        .replace("$20", "$21")
        .replace("$-20", "$-21");
    let tree = Tree::with_journal(&marked);
    let stage_id = stage_text(&tree, BOOKS).await;
    let (status, result) = with_json(
        &tree,
        "POST",
        "/api/import/qb-journal/commit",
        json!({"stageId": stage_id, "updateChanged": true}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{result}");
    assert_eq!(result["updated"], 2, "{result}");
    let text = tree.journal_text();
    assert!(text.contains("! assets:old"), "{text}");
    assert!(text.contains("Rent share  ; Half, id:"), "{text}");
    assert!(text.contains("2026-01-14 * Corner"), "{text}");
}

#[tokio::test]
async fn an_update_adds_the_note_and_the_number_the_entry_never_had() {
    let changed = IMPORTED_BY_0_5_1
        .replace("$-20  ; Half", "$-21")
        .replace("$20\n", "$21\n")
        .replace("(12) To savings  ; id:", "To savings  ; mine, id:")
        .replace("$-50  ; Roof", "$-51")
        .replace("$50\n", "$51\n");
    let tree = Tree::with_journal(&changed);
    let stage_id = stage_text(&tree, BOOKS).await;
    let commit = json!({"stageId": stage_id, "updateChanged": true});
    let (status, result) = with_json(&tree, "POST", "/api/import/qb-journal/commit", commit).await;
    assert_eq!(status, StatusCode::OK, "{result}");
    assert_eq!(result["updated"], 2, "{result}");
    let text = tree.journal_text();
    assert!(text.contains("Rent share  ; Half, id: qif-"), "{text}");
    // A note of the user's own stays.
    assert!(text.contains("(12) To savings  ; mine, id: qif-"), "{text}");
}

async fn fill(tree: &Tree, stage_id: &str) -> Value {
    let request = json!({"stageId": stage_id, "fillDetails": true});
    let (status, body) = with_json(tree, "POST", "/api/import/qb-journal/commit", request).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body
}

#[tokio::test]
async fn filling_in_adds_what_is_missing_and_changes_nothing_else() {
    // Since the import: a payee, a category, a note and a number of the user's
    // own.
    let held = format!("alias ? (category) = expenses:uncategorized\n{IMPORTED_BY_0_5_1}")
        .replace("Harbor Cafe  ;", "Lunch out  ;")
        .replace(
            "assets:bank:checking  $-5  ; Lunch",
            "assets:bank:checking  $-5",
        )
        .replace("assets:old            $6", "expenses:gifts        $6")
        .replace("(12) To savings  ;", "(99) To savings  ; mine,");
    let tree = Tree::with_journal(&held);
    let stage_id = stage_text(&tree, BOOKS).await;

    let body = preview(&tree, &stage_id).await;
    let counts = |fill: &Value| {
        [
            "entries",
            "notes",
            "checkNumbers",
            "classes",
            "marked",
            "kept",
        ]
        .map(|key| fill[key].as_u64().unwrap_or(u64::MAX))
    };
    assert_eq!(counts(&body["fill"]), [2, 2, 0, 0, 3, 1], "{body}");
    let uri = format!("/api/import/qb-journal/{stage_id}/details");
    let (status, list) = with_json(&tree, "POST", &uri, json!({})).await;
    assert_eq!((status, &list["total"]), (StatusCode::OK, &json!(2)));
    assert_eq!(list["entries"][0]["description"], "Lunch out");
    assert_eq!(
        list["entries"][0]["added"],
        json!([{"kind": "note", "text": "Lunch / with Ann", "account": null}])
    );
    let (_, list) = with_json(&tree, "POST", &uri, json!({"kept": true})).await;
    assert_eq!(list["entries"][0]["description"], "To savings", "{list}");
    assert_eq!(tree.journal_text(), held);

    let result = fill(&tree, &stage_id).await;
    assert_eq!(counts(&result["filled"]), [2, 2, 0, 0, 3, 1], "{result}");
    assert_eq!(
        (&result["imported"], &result["updated"]),
        (&json!(0), &json!(0))
    );
    let text = tree.journal_text();
    for entry in [
        "2026-01-13 * Lunch out  ; Lunch / with Ann, id: qif-e8493871fc7c78bf\n\
         \x20   assets:bank:checking  $-5\n\
         \x20   expenses:food         $5  ; class: Ann:Lake\n",
        "2026-01-14 Corner Shop  ; id: qif-72d92ecd680a7e67\n\
         \x20   assets:bank:checking  $-6  ; outstanding:2026-01-20\n\
         \x20   expenses:gifts        $6\n",
        "2026-01-20 * (99) To savings  ; mine, id: qif-42d7a0da2a5cea0f\n\
         \x20   assets:bank:checking  $-50  ; Roof\n\
         \x20   assets:bank:savings   $50  ; Roof fund / No. 88\n",
        "2026-01-20 * Statement balance  ; assert:, reconciled:2026-01-20, statement:945.00, from-import:\n\
         \x20   assets:bank:checking  $0.00  = $912.00\n",
    ] {
        assert!(text.contains(entry), "{entry}\nis not in\n{text}");
    }
    hledger_accepts(&tree);

    // Once is enough.
    let again = stage_text(&tree, BOOKS).await;
    let body = preview(&tree, &again).await;
    assert_eq!(counts(&body["fill"]), [0, 0, 0, 0, 0, 1], "{body}");
    fill(&tree, &again).await;
    assert_eq!(tree.journal_text(), text);
}

#[cfg(unix)]
#[tokio::test]
async fn filling_in_leaves_a_file_outside_the_folder_alone() {
    let (main, shared) = IMPORTED_BY_0_5_1
        .split_once("2026-01-15")
        .expect("is there");
    let shared = format!("2026-01-15{shared}");
    let main = format!("include shared.journal\n\n{main}");
    let (tree, outside) = tree_with_a_shared_file(&main, &shared);
    let stage_id = stage_text(&tree, BOOKS).await;
    let result = fill(&tree, &stage_id).await;
    assert_eq!(result["filled"]["entries"], 1, "{result}");
    assert_eq!(result["filled"]["notEditable"], 1, "{result}");
    let linked = outside.path().join("shared.journal");
    assert_eq!(std::fs::read_to_string(linked).expect("read"), shared);
    hledger_accepts(&tree);
}

/// Two accounts, one with a `/` in its name.
const JOINT: &str = "!Account\nNChecking\nTBank\n^\n!Type:Bank\n\
    D1/5/26\nT-20\nPTo joint\nL[Joint A/B]/Lake\n^\n\
    D1/6/26\nT-30\nPMonthly\nSFood\n$-10\nS[Joint A/B]\n$-20\n^\n\
    !Account\nNJoint A/B\nTBank\n^\n!Type:Bank\n\
    D1/1/26\nT100\nPOpening Balance\nL[Joint A/B]\n^\n\
    D1/6/26\nT20\nPMonthly\nL[Checking]\n^\n";

/// What version 0.5.1 wrote for [`JOINT`], which it took for a transfer to
/// `[Joint A` with the class `B]`.
const JOINT_BY_0_5_1: &str = r#"alias Checking = assets:bank:checking
alias [Joint A = assets:bank:other
alias Food = expenses:food
alias Joint A/B = assets:bank:joint

2026-01-01 Opening Balance  ; id: qif-0f283d6c7523bfd6
    assets:bank:joint  $100
    assets:bank:other  $-100

2026-01-05 To joint  ; id: qif-f5a0f9ea6a549a61
    assets:bank:checking  $-20
    assets:bank:other     $20  ; class: B]/Lake

2026-01-06 Monthly  ; id: qif-495ad98606130a51
    assets:bank:checking  $-30
    expenses:food         $10
    assets:bank:other     $20  ; class: B]

2026-01-06 Monthly  ; id: qif-88dce9e867ff4215
    assets:bank:joint     $20
    assets:bank:checking  $-20
"#;

#[tokio::test]
async fn books_with_an_account_name_an_earlier_version_cut_at_its_slash() {
    let tree = Tree::with_journal(JOINT_BY_0_5_1);
    let stage_id = stage_text(&tree, JOINT).await;
    let body = preview(&tree, &stage_id).await;
    assert_eq!(body["unmappedAccounts"], json!([]), "{body}");
    assert_eq!(body["idMatches"]["unchanged"], 3, "{body}");
    commit(&tree, &stage_id).await;
    assert_eq!(tree.journal_text(), JOINT_BY_0_5_1);

    // Only one account exported, and only the name as it was once read has an
    // alias: new entries go where it says too.
    let alias = JOINT_BY_0_5_1.replace("alias Joint A/B = assets:bank:joint\n", "");
    let tree = Tree::with_journal(&alias);
    let checking = JOINT.split("!Account\nNJoint").next().expect("a register");
    let later = format!("{checking}D2/5/26\nT-40\nPTo joint\nL[Joint A/B]\n^\n");
    let stage_id = stage_text(&tree, &later).await;
    let body = preview(&tree, &stage_id).await;
    assert_eq!(body["unmappedAccounts"], json!([]), "{body}");
    assert_eq!(body["idMatches"]["new"], 1, "{body}");
    commit(&tree, &stage_id).await;
    assert!(
        tree.journal_text().contains("assets:bank:other     $40\n"),
        "{}",
        tree.journal_text()
    );
}

// ---------------------------------------------------------------------------
// Reconciled marks
// ---------------------------------------------------------------------------

/// The export of an account per name, each with its records.
fn registers(accounts: &[(&str, &str)]) -> String {
    accounts
        .iter()
        .map(|(name, records)| format!("!Account\nN{name}\nTBank\n^\n!Type:Bank\n{records}"))
        .collect()
}

fn record(date: &str, amount: &str, mark: &str, payee: &str, to: &str) -> String {
    format!("D{date}\nT{amount}\nC{mark}\nP{payee}\nL{to}\n^\n")
}

/// The journal's entries, without the ids: a hash says nothing here.
fn entries(tree: &Tree) -> String {
    let text = tree.journal_text();
    let (_, entries) = text
        .split_once("\n\n")
        .expect("the directives, then entries");
    entries
        .lines()
        .map(|line| line.split("  ; id: ").next().unwrap_or(line))
        .map(|line| format!("{line}\n"))
        .collect()
}

const RECONCILE_ALIASES: &str = "commodity $1000.00\n\
    alias Checking = assets:bank:checking\n\
    alias Savings = assets:bank:savings\n\
    alias Salary = income:salary\n\
    alias Food = expenses:food\n\n";

/// All of checking but the groceries is reconciled; only the interest is in
/// savings.
fn mostly_reconciled() -> String {
    registers(&[
        (
            "Checking",
            &[
                record("1/5/26", "1000.00", "X", "Paycheck", "Salary"),
                record("1/8/26", "-40.00", "", "Groceries", "Food"),
                record("1/12/26", "-200.00", "X", "To savings", "[Savings]"),
            ]
            .concat(),
        ),
        (
            "Savings",
            &[
                record("1/12/26", "200.00", "", "To savings", "[Checking]"),
                record("1/25/26", "1.00", "R", "Interest", "Salary"),
            ]
            .concat(),
        ),
    ])
}

#[tokio::test]
async fn a_reconciled_account_is_closed_with_its_statement_balance() {
    let tree = Tree::with_journal(RECONCILE_ALIASES);
    let stage_id = stage_text(&tree, &mostly_reconciled()).await;
    let body = preview(&tree, &stage_id).await;
    let reconciled = json!([
        {
            "account": "assets:bank:checking",
            "sources": ["Checking"],
            "through": "2026-01-12",
            "balance": "$800.00",
            "checkpoint": true,
            "recorded": 2,
            "unrecorded": 0,
            "corrects": null,
            "message": "Checking: reconciled in the QIF file through Jan 12, 2026, balance \
                        $800.00. Does that match your last statement?",
        },
        {
            "account": "assets:bank:savings",
            "sources": ["Savings"],
            "through": "2026-01-25",
            "balance": "$1.00",
            "checkpoint": true,
            "recorded": 1,
            "unrecorded": 0,
            "corrects": null,
            "message": "Savings: reconciled in the QIF file through Jan 25, 2026, balance \
                        $1.00. Does that match your last statement?",
        },
    ]);
    assert_eq!(body["reconciled"], reconciled);
    assert_eq!(body["reconciledNotes"], json!([]));

    let result = commit(&tree, &stage_id).await;
    assert_eq!(result["imported"], 4, "{result}");
    assert_eq!(result["reconciled"], reconciled);
    assert_eq!(
        entries(&tree),
        "2026-01-05 * Paycheck\n\
         \x20   assets:bank:checking  $1000.00\n\
         \x20   income:salary         $-1000.00\n\n\
         2026-01-08 Groceries\n\
         \x20   assets:bank:checking  $-40.00  ; outstanding:2026-01-12\n\
         \x20   expenses:food         $40.00\n\n\
         2026-01-12 To savings\n\
         \x20   * assets:bank:checking  $-200.00\n\
         \x20   assets:bank:savings     $200.00  ; outstanding:2026-01-25\n\n\
         2026-01-12 * Statement balance  ; assert:, reconciled:2026-01-12, statement:800.00, from-import:\n\
         \x20   assets:bank:checking  $0.00  = $760.00\n\n\
         2026-01-25 * Interest\n\
         \x20   assets:bank:savings  $1.00\n\
         \x20   income:salary        $-1.00\n\n\
         2026-01-25 * Statement balance  ; assert:, reconciled:2026-01-25, statement:1.00, from-import:\n\
         \x20   assets:bank:savings  $0.00  = $201.00\n"
    );
    hledger_accepts(&tree);
    let outstanding = "not:tag:outstanding";
    assert_hledger_totals(
        &tree,
        &["assets:bank:checking", outstanding, "-e", "2026-01-13"],
        "$800.00",
    );
    assert_hledger_totals(
        &tree,
        &["assets:bank:savings", outstanding, "-e", "2026-01-26"],
        "$1.00",
    );
}

/// Only the paycheck was ever reconciled.
fn hardly_reconciled() -> String {
    registers(&[(
        "Checking",
        &[
            record("1/8/26", "-40.00", "", "Groceries", "Food"),
            record("1/12/26", "-10.00", "*", "Cafe", "Food"),
            record("1/31/26", "1000.00", "X", "Paycheck", "Salary"),
        ]
        .concat(),
    )])
}

#[tokio::test]
async fn an_account_hardly_ever_reconciled_tags_what_is() {
    let tree = Tree::with_journal(RECONCILE_ALIASES);
    let stage_id = stage_text(&tree, &hardly_reconciled()).await;
    commit(&tree, &stage_id).await;
    assert_eq!(
        entries(&tree),
        "2026-01-08 Groceries\n\
         \x20   assets:bank:checking  $-40.00\n\
         \x20   expenses:food         $40.00\n\n\
         2026-01-12 * Cafe\n\
         \x20   assets:bank:checking  $-10.00\n\
         \x20   expenses:food         $10.00\n\n\
         2026-01-31 * Paycheck\n\
         \x20   assets:bank:checking  $1000.00  ; reconciled:2026-01-31\n\
         \x20   income:salary         $-1000.00\n\n\
         2026-01-31 * Statement balance  ; assert:, reconciled:2026-01-31, statement:1000.00, \
         only-tagged:, from-import:\n\
         \x20   assets:bank:checking  $0.00  = $950.00\n"
    );
    hledger_accepts(&tree);
    assert_hledger_totals(
        &tree,
        &["assets:bank:checking", "tag:reconciled", "-e", "2026-02-01"],
        "$1000.00",
    );

    // February: the groceries clear, and everything new is reconciled.
    let february = hardly_reconciled().replace("T-40.00\nC\n", "T-40.00\nCX\n")
        + &record("2/28/26", "5.00", "X", "Refund", "Food");
    let stage_id = stage_text(&tree, &february).await;
    let result = commit(&tree, &stage_id).await;
    assert_eq!(result["reconciled"][0]["balance"], "$965.00", "{result}");
    let text = tree.journal_text();
    assert!(
        text.contains("$-40.00  ; reconciled:2026-02-28\n"),
        "{text}"
    );
    assert!(text.contains("statement:965.00, from-import:\n"), "{text}");
    hledger_accepts(&tree);
}

#[tokio::test]
async fn importing_again_keeps_what_was_reconciled_since() {
    let tree = Tree::with_journal(RECONCILE_ALIASES);
    let file = mostly_reconciled();
    let stage_id = stage_text(&tree, &file).await;
    commit(&tree, &stage_id).await;
    let once = tree.journal_text();
    let stage_id = stage_text(&tree, &file).await;
    let body = preview(&tree, &stage_id).await;
    assert_eq!(body["idMatches"]["unchanged"], 4, "{body}");
    assert_eq!(body["reconciled"], json!([]), "{body}");
    commit(&tree, &stage_id).await;
    assert_eq!(tree.journal_text(), once);

    // The user reconciles February in Ledgeline: the groceries cleared.
    let finished = format!(
        "{}\n2026-02-28 * Statement balance  ; assert:, reconciled:2026-02-28, statement:760.00\n    \
         assets:bank:checking  $0.00 = $760.00\n",
        once.replace("outstanding:2026-01-12", "reconciled:2026-02-28")
            .replace("2026-01-08 Groceries", "2026-01-08 * Groceries")
    );
    let tree = Tree::with_journal(&finished);
    let stage_id = stage_text(&tree, &file).await;
    let body = preview(&tree, &stage_id).await;
    assert_eq!(body["idMatches"]["unchanged"], 4, "{body}");
    assert_eq!(body["idMatches"]["conflicting"], json!([]), "{body}");
    commit(&tree, &stage_id).await;
    assert_eq!(tree.journal_text(), finished);

    // Updating an entry from the file keeps its mark. What a statement had with
    // another amount isn't known to be on it any more, and that is said.
    let tree = Tree::with_journal(
        &finished
            .replace("$40.00", "$41.00")
            .replace("$-40.00", "$-41.00"),
    );
    let stage_id = stage_text(&tree, &file).await;
    let uri = "/api/import/qb-journal/commit";
    let mut request = json!({"stageId": stage_id, "updateChanged": true});
    let (status, question) = with_json(&tree, "POST", uri, request.clone()).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{question}");
    // The balance check failed before, and passes with the file's amount.
    assert_eq!(
        question,
        "This changes entries in a period you have already reconciled: checking through Feb 28, \
         2026, and it won't match its statement until you have put it right."
    );
    request["intoReconciled"] = json!(true);
    let (status, result) = with_json(&tree, "POST", uri, request).await;
    assert_eq!(status, StatusCode::OK, "{result}");
    assert_eq!(
        tree.journal_text(),
        finished.replace("  ; reconciled:2026-02-28", "  ; outstanding:2026-02-28")
    );
    assert_eq!(
        result["reconciledNotes"],
        json!([
            "1 line is no longer marked reconciled: the file has another amount for it. \
             It is in Jan 8, 2026 Groceries."
        ]),
        "{result}"
    );
}

/// The offer is about what the journal has; what is recorded is all of it.
#[tokio::test]
async fn a_preview_of_filling_in_counts_what_the_import_then_writes() {
    let tree = Tree::with_journal(RECONCILE_ALIASES);
    let paycheck = record("1/5/26", "1000.00", "", "Paycheck", "Salary");
    let stage_id = stage_text(&tree, &registers(&[("Checking", &paycheck)])).await;
    commit(&tree, &stage_id).await;

    // Since then the paycheck was reconciled, and so was a new entry.
    let records = [
        record("1/5/26", "1000.00", "X", "Paycheck", "Salary"),
        record("1/8/26", "-40.00", "X", "Groceries", "Food"),
    ];
    let stage_id = stage_text(&tree, &registers(&[("Checking", &records.concat())])).await;
    let shown = preview(&tree, &stage_id).await;
    assert_eq!(shown["fill"]["marked"], 1, "{shown}");
    let account = shown["fill"]["reconciled"][0].clone();
    assert_eq!(account["recorded"], 2, "{shown}");
    assert_eq!(account["through"], "2026-01-08", "{shown}");
    assert_eq!(account["balance"], "$960.00", "{shown}");

    let result = fill(&tree, &stage_id).await;
    assert_eq!(result["filled"]["marked"], 1, "{result}");
    assert_eq!(result["reconciled"][0], account, "{result}");
    hledger_accepts(&tree);
}

#[tokio::test]
async fn two_accounts_mapped_to_one_are_marked_without_a_balance_check() {
    let tree = Tree::with_journal(
        &RECONCILE_ALIASES.replace("assets:bank:savings", "assets:bank:checking"),
    );
    let stage_id = stage_text(&tree, &mostly_reconciled()).await;
    let body = preview(&tree, &stage_id).await;
    let account = &body["reconciled"][0];
    assert_eq!(account["sources"], json!(["Checking", "Savings"]), "{body}");
    assert_eq!(account["checkpoint"], false, "{body}");
    assert_eq!(
        account["message"],
        "Checking and Savings: reconciled in the QIF file through Jan 25, 2026, balance $801.00. \
         Does that match your last statement? They are one account in the journal \
         (assets:bank:checking), so the reconciled entries are marked and no balance check is \
         added."
    );
    commit(&tree, &stage_id).await;
    let text = tree.journal_text();
    assert!(!text.contains("Statement balance"), "{text}");
    assert!(!text.contains("outstanding:"), "{text}");
    assert_eq!(text.matches("reconciled:2026-01-25").count(), 3, "{text}");
    hledger_accepts(&tree);
}

#[tokio::test]
async fn a_reconciled_record_that_cannot_be_read_is_missing_from_the_balance() {
    let tree = Tree::with_journal(RECONCILE_ALIASES);
    let file = mostly_reconciled().replacen("T1000.00\n", "T1O00.00\n", 1);
    let stage_id = stage_text(&tree, &file).await;
    let body = preview(&tree, &stage_id).await;
    let checking = &body["reconciled"][0];
    assert_eq!(checking["balance"], "$-200.00", "{body}");
    assert_eq!(
        checking["message"],
        "Checking: reconciled in the QIF file through Jan 12, 2026, balance $-200.00. Does that \
         match your last statement? The balance leaves out 1 reconciled record that can't be read."
    );
    commit(&tree, &stage_id).await;
    let text = tree.journal_text();
    assert!(text.contains("statement:-200.00, from-import:\n"), "{text}");
    hledger_accepts(&tree);
}

#[tokio::test]
async fn an_opening_balance_nobody_reconciled_and_a_partial_export_show_their_figure() {
    // The bank's statement says $1,300: $500 was there before the first record.
    let opening = record("1/1/26", "500.00", "", "Opening Balance", "[Checking]");
    let file = mostly_reconciled().replacen("!Type:Bank\n", &format!("!Type:Bank\n{opening}"), 1);
    let aliases = format!("alias Equity:Opening Balances = equity:opening\n{RECONCILE_ALIASES}");
    let tree = Tree::with_journal(&aliases);
    let stage_id = stage_text(&tree, &file).await;
    let body = preview(&tree, &stage_id).await;
    assert_eq!(body["reconciled"][0]["balance"], "$800.00", "{body}");
    commit(&tree, &stage_id).await;
    let text = tree.journal_text();
    assert!(text.contains("= $1260.00\n"), "{text}");
    hledger_accepts(&tree);

    // A file that starts part-way, into books that hold what came before.
    let before = "2025-12-01 before\n    assets:bank:checking  $300.00\n    equity:opening\n";
    let tree = Tree::with_journal(&format!("{RECONCILE_ALIASES}{before}"));
    let stage_id = stage_text(&tree, &mostly_reconciled()).await;
    let body = preview(&tree, &stage_id).await;
    assert_eq!(body["reconciled"][0]["balance"], "$800.00", "{body}");
    commit(&tree, &stage_id).await;
    let text = tree.journal_text();
    assert!(text.contains(before), "never changed: {text}");
    assert!(
        text.contains("statement:800.00, only-tagged:, from-import:\n"),
        "{text}"
    );
    assert!(text.contains("= $1060.00\n"), "{text}");
    hledger_accepts(&tree);
}

#[tokio::test]
async fn investment_marks_go_on_shares_and_cash_and_the_rest_is_listed() {
    let file = "!Type:Security\nNACME Fund\nSACME\n^\n!Account\nNBrokerage\nTInvst\n^\n\
        !Type:Invst\nD1/5/26\nNXIn\nT500\nCX\nLSalary\n^\n\
        D1/6/26\nNBuy\nYACME Fund\nI10\nQ4\nT40\nCX\n^\n\
        D1/7/26\nNDivX\nYACME Fund\nT3\nCX\nL[Checking]\n$3\n^\n";
    let aliases = "alias Brokerage = assets:broker\n\
        alias Brokerage:ACME Fund = assets:broker:acme\n\
        alias Investment Income:Dividends = income:dividends\n";
    let tree = Tree::with_journal(&format!("{aliases}{RECONCILE_ALIASES}"));
    let stage_id = stage_text(&tree, file).await;
    let body = preview(&tree, &stage_id).await;
    let messages: Vec<&str> = body["reconciled"]
        .as_array()
        .expect("accounts")
        .iter()
        .map(|account| account["message"].as_str().expect("a message"))
        .collect();
    assert_eq!(
        messages,
        [
            "Brokerage: reconciled in the QIF file through Jan 6, 2026, balance $460.00. Does \
             that match your last statement?",
            "Brokerage:ACME Fund: 1 line is reconciled in the QIF file through Jan 6, 2026. \
             Shares are marked but have no balance check.",
        ],
        "{body}"
    );
    assert_eq!(
        body["reconciledNotes"],
        json!([
            "Brokerage: 1 record is reconciled but moved nothing in this account, so there is no \
             line to mark. It is: line 24, Jan 7, 2026."
        ])
    );
    commit(&tree, &stage_id).await;
    let text = tree.journal_text();
    assert!(
        text.contains("4 ACME @ $10.00  ; reconciled:2026-01-06\n"),
        "{text}"
    );
    assert!(text.contains("2026-01-07 * DivX"), "{text}");
    hledger_accepts(&tree);
}

/// A journal in a folder with the other files it reads.
fn split_tree(main: &str, others: &[(&str, &str)]) -> Tree {
    split_tree_in(TempDir::new().expect("temp dir"), main, others)
}

/// [`split_tree`] in a folder that already holds something.
fn split_tree_in(dir: TempDir, main: &str, others: &[(&str, &str)]) -> Tree {
    common::use_built_workbook_worker();
    std::fs::write(dir.path().join("main.journal"), main).expect("write");
    for (name, text) in others {
        std::fs::write(dir.path().join(name), text).expect("write");
    }
    let state = AppState::from_journal_path(dir.path().join("main.journal")).expect("opens");
    Tree { dir, state }
}

#[tokio::test]
async fn an_account_whose_check_has_no_place_to_go_keeps_its_tags() {
    // The account's last posting by then is made from CSV data, which nothing
    // can be written into.
    let tree = split_tree(
        &format!(
            "{RECONCILE_ALIASES}2026-03-01 later\n    expenses:food  $1.00\n    equity:opening\n\n\
             include bank.csv\n"
        ),
        &[
            ("bank.csv", "2026-01-12,-7.00,Later that day\n"),
            (
                "bank.csv.rules",
                "fields date, amount, description\naccount1 assets:bank:checking\ncurrency $\n",
            ),
        ],
    );
    let stage_id = stage_text(&tree, &mostly_reconciled()).await;
    let result = commit(&tree, &stage_id).await;
    assert_eq!(result["imported"], 4, "{result}");
    let (checking, savings) = (&result["reconciled"][0], &result["reconciled"][1]);
    assert_eq!(checking["checkpoint"], false, "{result}");
    assert_eq!(checking["recorded"], 2, "{result}");
    assert_eq!(savings["checkpoint"], true, "{result}");
    assert_eq!(
        checking["message"],
        "Checking: reconciled in the QIF file through Jan 12, 2026, balance $800.00. Does that \
         match your last statement? A balance check for that day can't be shown to pass, so the \
         reconciled entries are marked and none is added."
    );
    let text = tree.journal_text();
    assert_eq!(text.matches("Statement balance").count(), 1, "{text}");
    assert_eq!(text.matches("reconciled:2026-01-12").count(), 2, "{text}");
}

#[tokio::test]
async fn a_failed_import_leaves_every_file_as_it_was() {
    // One file per year: the export lands in both.
    let old = "2025-12-30 old\n    assets:bank:checking  $1.00\n    equity:opening\n";
    let new = "2026-01-02 new\n    assets:bank:checking  $1.00\n    equity:opening\n";
    let main = format!("{RECONCILE_ALIASES}include 2025.journal\ninclude 2026.journal\n");
    let tree = split_tree(&main, &[("2025.journal", old), ("2026.journal", new)]);
    let earlier = record("12/31/25", "-3.00", "X", "Late one", "Food");
    let file = mostly_reconciled().replacen("!Type:Bank\n", &format!("!Type:Bank\n{earlier}"), 1);
    let stage_id = stage_text(&tree, &file).await;

    // Another program writes one of them in between.
    let changed = format!("{new}; a note\n");
    std::fs::write(tree.dir.path().join("2026.journal"), &changed).expect("write");
    let request = json!({ "stageId": stage_id });
    let (status, _) = with_json(
        &tree,
        "POST",
        "/api/import/qb-journal/commit",
        request.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    let read = |name: &str| std::fs::read_to_string(tree.dir.path().join(name)).expect("read");
    assert_eq!(read("main.journal"), main);
    assert_eq!(read("2025.journal"), old);
    assert_eq!(read("2026.journal"), changed);

    // And then it goes through, in both.
    let (status, result) = with_json(&tree, "POST", "/api/import/qb-journal/commit", request).await;
    assert_eq!(status, StatusCode::OK, "{result}");
    assert!(read("2025.journal").contains("Late one"));
    assert!(read("2026.journal").contains("Statement balance"));
    hledger_accepts(&tree);
}

#[tokio::test]
async fn a_balance_check_passes_after_the_journal_is_sorted() {
    let unsorted = "2026-03-01 year end\n    assets:bank:checking  $5.00\n    equity:opening\n\n\
        2026-01-02 by hand\n    assets:bank:checking  $1.00\n    equity:opening\n";
    let tree = split_tree(
        &format!("{RECONCILE_ALIASES}{unsorted}"),
        &[("ledgeline.toml", "[ui]\nautoSortJournal = true\n")],
    );
    let stage_id = stage_text(&tree, &mostly_reconciled()).await;
    let result = commit(&tree, &stage_id).await;
    assert_ne!(result["ordering"]["sorted"], 0, "{result}");
    assert_eq!(result["ordering"]["inOrder"], true, "{result}");
    let text = tree.journal_text();
    assert_eq!(text.matches("Statement balance").count(), 2, "{text}");
    assert!(text.trim_end().ends_with("equity:opening"), "{text}");
    hledger_accepts(&tree);
}

#[tokio::test]
async fn entries_added_before_a_day_an_import_closed_correct_its_balance() {
    let tree = Tree::with_journal(RECONCILE_ALIASES);
    let stage_id = stage_text(&tree, &mostly_reconciled()).await;
    commit(&tree, &stage_id).await;
    let earlier = registers(&[(
        "Checking",
        &record("6/1/25", "30.00", "X", "Old deposit", "Salary"),
    )]);
    let stage_id = stage_text(&tree, &earlier).await;
    let body = preview(&tree, &stage_id).await;
    let account = &body["reconciled"][0];
    assert_eq!(account["corrects"], "2026-01-12", "{body}");
    assert_eq!(
        account["message"],
        "Checking: reconciled in the QIF file through Jun 1, 2025, balance $30.00. Does that \
         match your last statement? The journal is reconciled through Jan 12, 2026 already, so \
         the entries are marked and no balance check is added. This adds entries dated up to Jan \
         12, 2026, so the balance an earlier import wrote for that day is corrected to include \
         them."
    );
    // An import worked that balance out, so there is nothing to ask.
    commit(&tree, &stage_id).await;
    let text = tree.journal_text();
    assert!(text.contains("$30.00  ; reconciled:2025-06-01\n"), "{text}");
    assert!(text.contains("statement:830.00, from-import:\n"), "{text}");
    assert!(text.contains("$0.00  = $790.00\n"), "{text}");
    hledger_accepts(&tree);
}

/// `tree`'s journal, once its balance checks are known to pass here and in
/// hledger, and each statement to be what its tags add up to.
fn sound(tree: &Tree) -> ledgeline_core::Journal {
    let text = tree.journal_text();
    let journal = ledgeline_core::parse_journal(&text, "main.journal").expect("parses");
    let failing = ledgeline_core::assertions::check_balance_assertions(&journal).expect("adds up");
    assert_eq!(failing, [], "{text}");
    // hledger takes one of two days, so a line has one.
    let days = |line: &str| line.matches(" date:").count() + line.matches(";date:").count();
    assert!(text.lines().all(|line| days(line) < 2), "two days\n{text}");
    let checkpoints = ledgeline_core::reconcile::Checkpoints::find(&journal);
    for checkpoint in checkpoints.all() {
        assert_eq!(
            Some(
                checkpoints
                    .statement_total(&journal, checkpoint)
                    .expect("adds up")
            ),
            checkpoint.statement,
            "{checkpoint:?}\n{text}"
        );
    }
    hledger_accepts(tree);
    journal
}

/// The one thing an import asks about: it takes the file's version of an entry
/// that was on a statement a person reconciled.
#[tokio::test]
async fn an_update_to_an_entry_on_a_persons_statement_is_asked_about() {
    let tree = Tree::with_journal(RECONCILE_ALIASES);
    let stage_id = stage_text(&tree, &mostly_reconciled()).await;
    commit(&tree, &stage_id).await;
    let theirs = tree
        .journal_text()
        .replace(", from-import:", "")
        .replace("1000.00\n", "990.00\n")
        .replace("1000.00  ;", "990.00  ;")
        .replace("statement:800.00", "statement:790.00")
        .replace("$0.00  = $760.00", "$0.00  = $750.00")
        .replace("commodity $990.00", "commodity $1000.00");
    let tree = Tree::with_journal(&theirs);
    sound(&tree);

    let stage_id = stage_text(&tree, &mostly_reconciled()).await;
    let uri = "/api/import/qb-journal/commit";
    let mut request = json!({"stageId": stage_id, "updateChanged": true});
    let (status, question) = with_json(&tree, "POST", uri, request.clone()).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{question}");
    assert_eq!(
        question,
        "This changes entries in a period you have already reconciled: checking through Jan 12, \
         2026, and it won't match its statement until you have put it right."
    );
    assert_eq!(tree.journal_text(), theirs, "asking writes nothing");

    request["intoReconciled"] = json!(true);
    let (status, result) = with_json(&tree, "POST", uri, request).await;
    assert_eq!(status, StatusCode::OK, "{result}");
    let text = tree.journal_text();
    assert!(
        text.contains("statement:790.00\n    assets:bank:checking  $0.00  = $760.00\n"),
        "{text}"
    );
    hledger_accepts(&tree);
}

async fn session(tree: &Tree, account: &str, date: &str) -> Value {
    let uri =
        format!("/api/reconcile/session?account={account}&commodity=$&date={date}&reopen={date}");
    let (status, session) = with_json(tree, "GET", &uri, Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{session}");
    session
}

/// The Reconcile page can redo or take back a statement an import wrote. Done
/// by a person it is theirs: no later import works its figure out again.
#[tokio::test]
async fn an_imported_statement_can_be_done_again_and_taken_back() {
    let tree = Tree::with_journal(RECONCILE_ALIASES);
    let stage_id = stage_text(&tree, &mostly_reconciled()).await;
    commit(&tree, &stage_id).await;
    sound(&tree);

    let again = session(&tree, "assets:bank:checking", "2026-01-12").await;
    let cents = |cents: &str| json!({"mantissa": cents, "places": 2});
    assert_eq!(again["statement"], cents("80000"), "{again}");
    let rows = again["rows"].as_array().expect("rows");
    let ticked: Vec<&Value> = rows.iter().filter(|row| row["ticked"] == true).collect();
    assert_eq!(ticked.len(), 2, "{again}");
    // The bank has the groceries after all.
    let mut request = json!({
        "account": again["account"],
        "commodity": again["commodity"],
        "date": again["date"],
        "revision": again["revision"],
        "statement": cents("76000"),
        "ticked": rows.iter().map(|row| &row["id"]).collect::<Vec<_>>(),
        "reopen": again["date"],
    });
    let finish = "/api/reconcile/finish";
    let (status, done) = with_json(&tree, "POST", finish, request.clone()).await;
    assert_eq!(status, StatusCode::OK, "{done}");
    sound(&tree);
    let text = tree.journal_text();
    assert!(
        text.contains("reconciled:2026-01-12, statement:760.00\n"),
        "{text}"
    );

    let earlier = registers(&[(
        "Checking",
        &record("6/1/25", "30.00", "X", "Old deposit", "Salary"),
    )]);
    let stage_id = stage_text(&tree, &earlier).await;
    commit(&tree, &stage_id).await;
    sound(&tree);
    let text = tree.journal_text();
    assert!(
        text.contains(
            "reconciled:2026-01-12, statement:760.00\n    assets:bank:checking  $0.00  = $790.00\n"
        ),
        "{text}"
    );

    // Taken back, whoever's it is.
    for (account, date) in [
        ("assets:bank:checking", "2026-01-12"),
        ("assets:bank:savings", "2026-01-25"),
    ] {
        request = json!({"account": account, "commodity": "$", "date": date});
        let remove = "/api/reconcile/remove";
        let (status, removed) = with_json(&tree, "POST", remove, request).await;
        assert_eq!(status, StatusCode::OK, "{removed}");
        sound(&tree);
    }
    let text = tree.journal_text();
    assert!(!text.contains("Statement balance"), "{text}");
    assert!(!text.contains("from-import"), "{text}");
}

/// People save a file per account, or per year, and import them in any order.
#[tokio::test]
async fn files_import_in_any_order_and_every_balance_check_still_passes() {
    let split = "D3/4/25\nT-60.00\nCX\nPCard and savings\nS[Savings]\n$-45.00\nSFood\n$-15.00\n^\n";
    let split_back =
        "D2/3/25\nT25.00\nCX\nPFrom two places\nS[Checking]\n$20.00\nSSalary\n$5.00\n^\n";
    let files = [
        // Checking, this year and last year.
        registers(&[(
            "Checking",
            &[
                record("1/5/26", "500.00", "X", "Paycheck", "Salary"),
                record("1/9/26", "-7.00", "", "Not cleared", "Food"),
                record("1/20/26", "-20.00", "X", "Groceries", "Food"),
            ]
            .concat(),
        )]),
        registers(&[(
            "Checking",
            &[
                record("2/1/25", "-5.00", "X", "Cafe", "Food"),
                split.to_string(),
                record("3/9/25", "-3.00", "", "Lost check", "Food"),
            ]
            .concat(),
        )]),
        // Savings, with a split and a transfer into checking, both ways.
        registers(&[(
            "Savings",
            &[
                split_back.to_string(),
                record("5/1/25", "-11.00", "X", "To checking", "[Checking]"),
                record("1/25/26", "1.00", "R", "Interest", "Salary"),
            ]
            .concat(),
        )]),
        // Both, for the year before.
        registers(&[
            (
                "Checking",
                &record("6/1/24", "-9.00", "X", "To savings", "[Savings]"),
            ),
            (
                "Savings",
                &record("6/1/24", "9.00", "X", "To savings", "[Checking]"),
            ),
        ]),
    ];
    let orders = [
        [0, 1, 2, 3],
        [0, 2, 3, 1],
        [2, 0, 1, 3],
        [2, 1, 3, 0],
        [3, 0, 2, 1],
        [1, 3, 0, 2],
    ];
    let mut ended = Vec::new();
    for order in orders {
        let tree = Tree::with_journal(RECONCILE_ALIASES);
        for file in order {
            let stage_id = stage_text(&tree, &files[file]).await;
            commit(&tree, &stage_id).await;
            sound(&tree);
        }
        // And again: nothing is added, and nothing moves.
        let before = tree.journal_text();
        for file in order {
            let stage_id = stage_text(&tree, &files[file]).await;
            commit(&tree, &stage_id).await;
        }
        assert_eq!(tree.journal_text(), before, "{order:?}");
        let journal = sound(&tree);
        let checking = journal
            .transactions
            .iter()
            .flat_map(|txn| &txn.postings)
            .filter(|posting| posting.account.0 == "assets:bank:checking")
            .flat_map(|posting| &posting.amounts)
            .try_fold(ledgeline_core::Dec::zero(), |sum, a| sum.add(a.quantity))
            .expect("adds up");
        ended.push(checking);
    }
    assert!(ended.windows(2).all(|two| two[0] == two[1]), "{ended:?}");
}

/// A person took the balance from the bank's statement: it isn't Ledgeline's to
/// change, and the entries weren't on it.
#[tokio::test]
async fn entries_added_before_a_day_a_person_reconciled_are_not_on_that_statement() {
    let by_hand = "2026-01-05 * Pay\n    assets:bank:checking  $500.00\n    income:salary\n\n\
        2026-01-31 * Statement balance  ; assert:, reconciled:2026-01-31, statement:500.00\n    \
        assets:bank:checking  $0.00 = $500.00\n";
    let tree = Tree::with_journal(&format!("{RECONCILE_ALIASES}{by_hand}"));
    let earlier = registers(&[(
        "Checking",
        &record("6/1/25", "30.00", "X", "Old deposit", "Salary"),
    )]);
    let stage_id = stage_text(&tree, &earlier).await;
    let body = preview(&tree, &stage_id).await;
    let said = body["reconciled"][0]["message"].as_str().expect("said");
    assert!(
        said.ends_with(
            "This adds entries dated up to Jan 31, 2026, when you reconciled this account. \
             They are marked as not on that statement. Its balance stays as you entered it, and \
             the balance check of that day is corrected."
        ),
        "{said}"
    );
    commit(&tree, &stage_id).await;
    let text = tree.journal_text();
    assert!(text.contains("$30.00  ; reconciled:2026-02-01\n"), "{text}");
    assert!(text.contains("statement:500.00\n"), "{text}");
    assert!(text.contains("= $530.00\n"), "{text}");
    sound(&tree);
}

#[tokio::test]
async fn an_import_that_a_balance_in_the_journal_rules_out_writes_nothing() {
    let by_hand = "2026-01-05 * Pay\n    assets:bank:checking  $500.00 = $500.00\n    \
        income:salary\n";
    let tree = Tree::with_journal(&format!("{RECONCILE_ALIASES}{by_hand}"));
    let before = tree.journal_text();
    let earlier = registers(&[(
        "Checking",
        &record("6/1/25", "30.00", "", "Old deposit", "Salary"),
    )]);
    let stage_id = stage_text(&tree, &earlier).await;
    let body = json!({"stageId": stage_id});
    let (status, said) = with_json(&tree, "POST", "/api/import/qb-journal/commit", body).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{said}");
    assert!(
        said.to_string().contains(
            "Your journal says assets:bank:checking holds $500.00 on Jan 5, 2026, and with these \
             entries it would hold $530.00, so nothing was imported."
        ),
        "{said}"
    );
    assert_eq!(tree.journal_text(), before);
}

/// The same is said of a balance with no amount, whose entry stops adding up.
#[tokio::test]
async fn an_import_before_a_balance_with_no_amount_says_which_it_is() {
    let by_hand = "2026-01-01 Open\n    assets:bank:checking  $500.00\n    equity:opening\n\n\
        2026-01-31 Month end\n    assets:bank:checking    = $500.00\n";
    let tree = Tree::with_journal(&format!("{RECONCILE_ALIASES}{by_hand}"));
    let before = tree.journal_text();
    let late = registers(&[(
        "Checking",
        &record("1/5/26", "30.00", "", "Late deposit", "Salary"),
    )]);
    let stage_id = stage_text(&tree, &late).await;
    let shown = preview(&tree, &stage_id).await;
    let body = json!({"stageId": stage_id});
    let (status, said) = with_json(&tree, "POST", "/api/import/qb-journal/commit", body).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{said}");
    let line = before.lines().position(|line| line.contains("    = $500"));
    let line = line.expect("there") + 1;
    let expected = format!(
        "Your journal says assets:bank:checking holds $500.00 on Jan 31, 2026, and with these \
         entries it would hold $530.00, so nothing was imported. Correct or remove that balance \
         (the amount after = in main.journal, line {line})"
    );
    assert!(said.to_string().contains(&expected), "{said}");
    assert_eq!(tree.journal_text(), before);
    // The preview says so before anything is tried.
    let refused = shown["refused"].as_str().expect("refused");
    assert!(refused.contains(&expected), "{refused}");
}

/// What an import of one late checking record says of checking, and the journal
/// afterwards.
async fn late_record(journal: &str, date: &str, amount: &str) -> (String, String) {
    let tree = Tree::with_journal(&format!("{RECONCILE_ALIASES}{journal}"));
    let late = registers(&[("Checking", &record(date, amount, "", "Late", "Salary"))]);
    let stage_id = stage_text(&tree, &late).await;
    let body = preview(&tree, &stage_id).await;
    let said = body["reconciled"][0]["message"].as_str().expect("said");
    assert_eq!(body["refused"], Value::Null);
    commit(&tree, &stage_id).await;
    hledger_accepts(&tree);
    (said.to_string(), tree.journal_text())
}

/// A record of the statement's own day comes after its balance check, and is
/// marked with that statement, whatever comes later.
#[tokio::test]
async fn a_record_of_the_day_of_a_statement_is_said_to_wait() {
    let open = "2026-01-01 Open\n    assets:bank:checking  $500.00\n    equity:opening\n";
    let closed = |date: &str| {
        format!(
            "\n{date} * Statement balance  ; assert:, reconciled:{date}, statement:500.00\n    \
             assets:bank:checking  $0.00 = $500.00\n"
        )
    };
    let january = closed("2026-01-31");
    let started = "This adds entries dated up to Jan 31, 2026, when you reconciled this \
                   account. They are marked as not on that statement. Its balance stays as you \
                   entered it";
    let (said, text) = late_record(&format!("{open}{january}"), "1/31/26", "30.00").await;
    assert!(
        said.to_lowercase()
            .ends_with(&format!("{started}.").to_lowercase()),
        "{said}"
    );
    assert!(text.contains("outstanding:2026-01-31"), "{text}");
    let both = format!("{open}{january}{}", closed("2026-02-28"));
    let (said, text) = late_record(&both, "1/31/26", "30.00").await;
    let ends = format!("{started}, and the balance checks after it are corrected.");
    assert!(
        said.to_lowercase().ends_with(&ends.to_lowercase()),
        "{said}"
    );
    assert!(text.contains("outstanding:2026-01-31"), "{text}");
}

/// The record that makes a statement match was on it.
#[tokio::test]
async fn a_record_a_statement_was_missing_is_on_it() {
    let books = "2026-01-01 Open\n    assets:bank:checking  $500.00\n    equity:opening\n\n\
        2026-01-31 * Statement balance  ; assert:, reconciled:2026-01-31, statement:530.00\n    \
        assets:bank:checking  $0.00 = $500.00\n";
    let (said, text) = late_record(books, "1/20/26", "30.00").await;
    assert!(
        said.ends_with(
            "this adds the entries your statement of Jan 31, 2026 was missing, so it matches now, \
             and the balance check of that day is corrected."
        ),
        "{said}"
    );
    assert!(!text.contains("outstanding:"), "{text}");
    assert!(text.contains("= $530.00\n"), "{text}");
}

/// The same when the balance check failed: the record was there when it was
/// written, and was taken out in another editor.
#[tokio::test]
async fn a_record_that_comes_back_puts_a_failing_check_right() {
    let january = closed_at("2026-01-31", "530.00", "= $530.00");
    let february = closed_at("2026-02-28", "530.00", "= $530.00");
    let late = "\n2026-01-12 Late\n    assets:bank:checking  $-10.00  ; outstanding:2026-01-31\n    \
                expenses:food\n";
    for (books, day, now) in [
        (january.clone(), "1/31/26", "= $500.00\n"),
        (format!("{january}{february}"), "1/31/26", "= $500.00\n"),
        (format!("{late}{january}"), "1/20/26", "= $520.00\n"),
    ] {
        let (said, text) = late_record(&format!("{CLOSED_AT_500}{books}"), day, "30.00").await;
        assert!(
            said.ends_with(
                "this adds the entries your statement of Jan 31, 2026 was missing, so it matches \
                 now, and the balance check of that day is corrected."
            ),
            "{said}"
        );
        assert!(text.contains(now), "{text}");
        sound(&Tree::with_journal(&text));
    }
}

const CLOSED_AT_500: &str = "2026-01-01 Open\n    assets:bank:checking  $500.00\n    \
    equity:opening\n";

fn closed_at(date: &str, statement: &str, asserted: &str) -> String {
    format!(
        "\n{date} * Statement balance  ; assert:, reconciled:{date}, statement:{statement}\n    \
         assets:bank:checking  $0.00 {asserted}\n"
    )
}

/// It moves the balance check of a later statement that is off for another
/// reason, which isn't a change to ask about.
#[tokio::test]
async fn a_missing_record_goes_in_whatever_a_later_statement_lacks() {
    let january = closed_at("2026-01-31", "530.00", "= $500.00");
    let february = closed_at("2026-02-28", "550.00", "= $500.00");
    let books = format!("{CLOSED_AT_500}{january}{february}");
    let (said, text) = late_record(&books, "1/20/26", "30.00").await;
    assert!(
        said.ends_with(
            "this adds the entries your statement of Jan 31, 2026 was missing, so it matches now, \
             and the balance checks from that day on are corrected."
        ),
        "{said}"
    );
    assert!(!text.contains("outstanding:"), "{text}");
    assert_eq!(text.matches("= $530.00\n").count(), 2, "{text}");
}

/// A statement that takes in subaccounts is judged with the entries of them all.
#[tokio::test]
async fn records_of_two_accounts_complete_the_statement_of_both() {
    let books = |statement: &str| {
        format!(
            "alias Sub = assets:bank:checking:sub\n\n{CLOSED_AT_500}\
             \n2026-01-01 Sub\n    assets:bank:checking:sub  $0.00\n    equity:opening\n{}",
            closed_at("2026-01-31", statement, "=* $500.00")
        )
    };
    let two = |first: &str, second: &str| {
        registers(&[
            ("Checking", &record("1/20/26", first, "", "One", "Salary")),
            ("Sub", &record("1/21/26", second, "", "Two", "Salary")),
        ])
    };
    for (first, second, complete) in [("30.00", "20.00", true), ("50.00", "50.00", false)] {
        let tree = Tree::with_journal(&format!("{RECONCILE_ALIASES}{}", books("550.00")));
        let stage_id = stage_text(&tree, &two(first, second)).await;
        commit(&tree, &stage_id).await;
        hledger_accepts(&tree);
        let text = tree.journal_text();
        assert_eq!(text.contains("outstanding:"), !complete, "{text}");
    }
}

/// A check that fails already isn't said to be corrected, and each statement
/// that gets entries is named.
#[tokio::test]
async fn each_statement_is_said_to_get_what_it_gets() {
    let failing = closed_at("2026-01-31", "500.00", "= $490.00");
    let tree = Tree::with_journal(&format!("{RECONCILE_ALIASES}{CLOSED_AT_500}{failing}"));
    let late = registers(&[("Checking", &record("1/5/26", "30.00", "", "Late", "Salary"))]);
    let stage_id = stage_text(&tree, &late).await;
    let body = preview(&tree, &stage_id).await;
    let said = body["reconciled"][0]["message"].as_str().expect("said");
    assert!(
        said.contains("not on that statement") && !said.contains("corrected"),
        "{said}"
    );
    // hledger refused the journal before, so there is nothing to ask about.
    commit(&tree, &stage_id).await;
    let text = tree.journal_text();
    assert!(text.contains("= $490.00\n"), "{text}");
    assert!(text.contains("outstanding:2026-01-31"), "{text}");

    let both = [("2026-01-31", "500.00"), ("2026-02-28", "500.00")]
        .map(|(date, statement)| closed_at(date, statement, "= $500.00"))
        .concat();
    let tree = Tree::with_journal(&format!("{RECONCILE_ALIASES}{CLOSED_AT_500}{both}"));
    let rows = [("1/5/26", "30.00"), ("2/5/26", "20.00")]
        .map(|(date, amount)| record(date, amount, "", "Late", "Salary"))
        .concat();
    let stage_id = stage_text(&tree, &registers(&[("Checking", &rows)])).await;
    let body = preview(&tree, &stage_id).await;
    let said = body["reconciled"][0]["message"].as_str().expect("said");
    for date in ["Jan 31, 2026", "Feb 28, 2026"] {
        assert!(said.contains(&format!("dated up to {date}")), "{said}");
    }
    commit(&tree, &stage_id).await;
    hledger_accepts(&tree);
}

/// A journal that includes `shared.journal`, a link to a file in another folder,
/// and that folder.
#[cfg(unix)]
fn tree_with_a_shared_file(main: &str, shared: &str) -> (Tree, TempDir) {
    // A plain name: a link into a hidden folder isn't read at all.
    let outside = tempfile::Builder::new()
        .prefix("shared-books")
        .tempdir()
        .expect("temp dir");
    let linked = outside.path().join("shared.journal");
    std::fs::write(&linked, shared).expect("write");
    let dir = TempDir::new().expect("temp dir");
    std::os::unix::fs::symlink(&linked, dir.path().join("shared.journal")).expect("link");
    (split_tree_in(dir, main, &[]), outside)
}

#[cfg(unix)]
const SHARED: &str = "2026-01-10 theirs\n    assets:bank:checking  $-7.00\n    equity:opening\n";

#[cfg(unix)]
fn assert_shared_is_unchanged(tree: &Tree, outside: &TempDir) {
    let linked = outside.path().join("shared.journal");
    assert_eq!(std::fs::read_to_string(linked).expect("read"), SHARED);
    let link = std::fs::symlink_metadata(tree.dir.path().join("shared.journal"));
    assert!(link.expect("the link is there").is_symlink());
}

#[cfg(unix)]
#[tokio::test]
async fn a_file_outside_the_folder_never_gets_a_balance_check() {
    // Every new entry goes beside one of the journal's own, before the include.
    // So checking's last entry by January 12 is the shared file's, and the only
    // place for a check of that day is in that file.
    let ours = "2026-01-01 opening\n    assets:bank:savings  $1.00\n    equity:opening\n\n\
        2026-01-12 ours\n    expenses:food  $1.00\n    equity:opening\n";
    let main = format!("{RECONCILE_ALIASES}{ours}\ninclude shared.journal\n");
    let (tree, outside) = tree_with_a_shared_file(&main, SHARED);
    let stage_id = stage_text(&tree, &mostly_reconciled()).await;
    let result = commit(&tree, &stage_id).await;
    assert_eq!(result["imported"], 4, "{result}");
    let (checking, savings) = (&result["reconciled"][0], &result["reconciled"][1]);
    assert_eq!(checking["checkpoint"], false, "{result}");
    assert_eq!(checking["recorded"], 2, "{result}");
    assert_eq!(savings["checkpoint"], true, "{result}");
    assert_eq!(
        checking["message"],
        "Checking: reconciled in the QIF file through Jan 12, 2026, balance $800.00. Does that \
         match your last statement? A balance check for that day can't be shown to pass, so the \
         reconciled entries are marked and none is added."
    );
    assert_shared_is_unchanged(&tree, &outside);
    let text = tree.journal_text();
    assert_eq!(text.matches("reconciled:2026-01-12").count(), 2, "{text}");
    assert_eq!(text.matches("Statement balance").count(), 1, "{text}");
    assert!(text.contains("statement:1.00"), "{text}");
    assert!(text.ends_with("\ninclude shared.journal\n"), "{text}");
    hledger_accepts(&tree);
}

#[cfg(unix)]
#[tokio::test]
async fn a_balance_check_counts_what_a_file_outside_the_folder_holds() {
    let later = "2026-03-01 later\n    expenses:food  $1.00\n    equity:opening\n";
    let main = format!("{RECONCILE_ALIASES}{later}\ninclude shared.journal\n");
    let (tree, outside) = tree_with_a_shared_file(&main, SHARED);
    let stage_id = stage_text(&tree, &mostly_reconciled()).await;
    let result = commit(&tree, &stage_id).await;
    assert_eq!(result["imported"], 4, "{result}");
    assert_eq!(result["reconciled"][0]["checkpoint"], true, "{result}");
    assert_shared_is_unchanged(&tree, &outside);
    // The new entries can't go beside theirs, so they and the check come after
    // it, and the check includes the $-7.00.
    let text = tree.journal_text();
    assert!(
        text.contains(
            "2026-01-12 * Statement balance  ; assert:, reconciled:2026-01-12, \
             statement:800.00, only-tagged:, from-import:\n\
             \x20   assets:bank:checking  $0.00  = $753.00\n"
        ),
        "{text}"
    );
    hledger_accepts(&tree);
}

/// Stage another app's export under `name`.
async fn stage_as(tree: &Tree, name: &str, text: &str) -> String {
    let (status, stage) = upload(tree, name, text.into()).await;
    assert_eq!(status, StatusCode::OK, "{stage}");
    stage["stageId"].as_str().expect("stageId").to_string()
}

#[tokio::test]
async fn ynab_and_gnucash_marks_are_recorded_the_same_way() {
    let ynab = "\"Account\",\"Flag\",\"Date\",\"Payee\",\"Category Group/Category\",\
        \"Category Group\",\"Category\",\"Memo\",\"Outflow\",\"Inflow\",\"Cleared\"\n\
        \"Checking\",\"\",\"01/14/2026\",\"Corner Shop\",\"Food\",\"\",\"Food\",\"\",\"$4.00\",\
        \"$0.00\",\"Cleared\"\n\
        \"Checking\",\"\",\"01/15/2026\",\"Acme Payroll\",\"Salary\",\"\",\"Salary\",\"\",\"$0.00\",\
        \"$2,500.00\",\"Reconciled\"\n";
    let tree = Tree::with_journal(RECONCILE_ALIASES);
    let stage_id = stage_as(&tree, "register.csv", ynab).await;
    let result = commit(&tree, &stage_id).await;
    assert_eq!(result["reconciled"][0]["balance"], "$2500.00", "{result}");
    assert_eq!(
        entries(&tree),
        "2026-01-14 * Corner Shop\n\
         \x20   assets:bank:checking  $-4.00  ; outstanding:2026-01-15\n\
         \x20   expenses:food         $4.00\n\n\
         2026-01-15 * Acme Payroll\n\
         \x20   assets:bank:checking  $2500.00\n\
         \x20   income:salary         $-2500.00\n\n\
         2026-01-15 * Statement balance  ; assert:, reconciled:2026-01-15, statement:2500.00, from-import:\n\
         \x20   assets:bank:checking  $0.00  = $2496.00\n"
    );
    hledger_accepts(&tree);

    let gnucash =
        std::fs::read_to_string(fixtures_dir().join("import/grouped-csv/gnucash-multiline.csv"))
            .expect("fixture");
    let tree = Tree::with_journal(
        "commodity $1000.00\n\
         alias Assets:Current Assets:Checking Account = assets:bank:checking\n",
    );
    let stage_id = stage_as(&tree, "gnucash.csv", &gnucash).await;
    let body = preview(&tree, &stage_id).await;
    let names: Vec<(&str, &str)> = body["unmappedAccounts"]
        .as_array()
        .expect("unmappedAccounts")
        .iter()
        .map(|name| name.as_str().expect("name"))
        .map(|name| (name, "expenses:rest"))
        .collect();
    map(&tree, &names).await;
    let result = commit(&tree, &stage_id).await;
    let checking = &result["reconciled"][0];
    assert_eq!(checking["account"], "assets:bank:checking", "{result}");
    assert_eq!(checking["through"], "2026-01-05", "{result}");
    assert_eq!(checking["balance"], "$-84.12", "{result}");
    assert_eq!(checking["checkpoint"], true, "{result}");
    assert_eq!(
        entries(&tree),
        "2026-01-05 * (101) Corner Grocer\n\
         \x20   expenses:rest         $84.12  ; organic produce\n\
         \x20   assets:bank:checking  $-84.12\n\n\
         2026-01-05 * Statement balance  ; assert:, reconciled:2026-01-05, statement:-84.12, from-import:\n\
         \x20   assets:bank:checking  $0.00  = $-84.12\n\n\
         2026-01-15 * Acme Payroll\n\
         \x20   assets:bank:checking  $3104.55\n\
         \x20   expenses:rest         $-3104.55\n\n\
         2026-01-20 Transfer to savings\n\
         \x20   expenses:rest         $500.00\n\
         \x20   assets:bank:checking  $-500.00\n"
    );
    hledger_accepts(&tree);
}

/// Every pair of the list, as a commit takes them.
async fn same_as(tree: &Tree, stage_id: &str) -> Value {
    let uri = format!("/api/import/qb-journal/{stage_id}/similar");
    let (_, list) = with_json(tree, "POST", &uri, json!({})).await;
    let pairs = list["entries"].as_array().expect("a list").iter();
    pairs
        .map(|pair| json!({"id": pair["id"], "index": pair["existing"]["index"]}))
        .collect()
}

/// Books kept by hand before the export: groceries typed with a payee of the
/// person's own, a check the bank dated two days later, and one that only
/// happened once.
const TYPED: &str = "2025-02-07 Corner Market  ; milk\n    assets:bank:checking  $-42.10\n    \
    expenses:groceries\n\n2025-02-12 Garden Shop\n    assets:bank:checking  $-30.00\n    \
    expenses:garden\n\n2025-02-20 Barber\n    assets:bank:checking  $-18.00\n    \
    expenses:hair\n\n";

#[tokio::test]
async fn entries_typed_before_the_export_are_listed_and_get_its_ids() {
    let tree = Tree::with_journal(&format!("{RECONCILE_ALIASES}{TYPED}"));
    let text = registers(&[(
        "Checking",
        &[
            record("2/7'25", "-42.10", "X", "MARKET 0042", "Food"),
            record("2/10'25", "-30.00", "", "Garden Shop", "Food"),
            record("2/21'25", "-55.00", "", "Bookstore", "Food"),
        ]
        .concat(),
    )]);
    let stage_id = stage_text(&tree, &text).await;
    let shown = preview(&tree, &stage_id).await;
    assert_eq!(shown["similar"], 2, "{shown}");
    let uri = format!("/api/import/qb-journal/{stage_id}/similar");
    let (status, list) = with_json(&tree, "POST", &uri, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(list["total"], 2, "{list}");
    let garden = &list["entries"][1];
    assert_eq!(garden["same"], json!(["payee", "amount"]), "{list}");
    assert_eq!(
        garden["existing"],
        json!({"index": 2, "date": "2025-02-12", "description": "Garden Shop", "amount": "$-30.00"})
    );
    // What is left out is counted as that, not as being in the books.
    let transactions = &shown["arrival"]["transactions"];
    assert_eq!(
        [&transactions["inBooks"], &transactions["matched"]],
        [1, 2],
        "{shown}"
    );
    // What will be written is only what is added.
    let uri = format!("/api/import/qb-journal/{stage_id}/entries");
    let (_, added) = with_json(&tree, "POST", &uri, json!({"show": "added"})).await;
    assert_eq!(added["total"], 1, "{added}");

    // Another pair was made for other books.
    let send = |body: Value| with_json(&tree, "POST", "/api/import/qb-journal/commit", body);
    let grocer_id = &list["entries"][0]["id"];
    for wrong in [
        json!({"id": grocer_id, "index": 2}),
        json!({"id": "qif-0000000000000000", "index": 1}),
    ] {
        let stale = send(json!({"stageId": stage_id, "same": [wrong]})).await;
        assert_eq!(stale.0, StatusCode::CONFLICT, "{}", stale.1);
    }

    // The groceries are the same; the garden shop, which isn't named, was a
    // second visit.
    let same = json!([{"id": grocer_id, "index": 1}]);
    let (status, result) =
        send(json!({"stageId": stage_id, "same": same, "fillDetails": true})).await;
    assert_eq!(status, StatusCode::OK, "{result}");
    assert_eq!([&result["imported"], &result["same"]], [2, 1], "{result}");
    let left_out = &result["leftOut"][0];
    assert_eq!(left_out["description"], "MARKET 0042", "{result}");
    assert_eq!(left_out["existing"]["description"], "Corner Market");
    let transactions = &result["arrival"]["transactions"];
    assert_eq!(
        [&transactions["inBooks"], &transactions["matched"]],
        [2, 1],
        "{result}"
    );
    assert_eq!(result["arrival"]["missingTotal"], 0, "{result}");
    let written = tree.journal_text();
    assert!(
        written.contains("2025-02-07 Corner Market  ; milk, id:qif-"),
        "{written}"
    );
    assert!(!written.contains("MARKET 0042"), "{written}");
    assert_eq!(written.matches("Garden Shop").count(), 2, "{written}");
    assert!(
        written.contains("reconciled:2025-02-07"),
        "what the file says is reconciled reaches the typed entry: {written}"
    );
    hledger_accepts(&tree);

    // Known from now on.
    let again = stage_text(&tree, &text).await;
    let shown = preview(&tree, &again).await;
    assert_eq!(shown["idMatches"]["new"], 0, "{shown}");
    assert_eq!(shown["similar"], 0, "{shown}");
}

#[tokio::test]
async fn an_entry_that_is_the_same_gets_the_files_note_beside_its_id() {
    let tree = Tree::with_journal(&format!("{RECONCILE_ALIASES}{TYPED}"));
    let shop = "D2/12'25\nT-30.00\nN88\nPGarden Shop\nMSeeds, and a rake\nLFood\n^\n";
    let stage_id = stage_text(&tree, &registers(&[("Checking", shop)])).await;
    let same = same_as(&tree, &stage_id).await;
    let request = json!({"stageId": stage_id, "same": same, "fillDetails": true});
    let (status, result) = with_json(&tree, "POST", "/api/import/qb-journal/commit", request).await;
    assert_eq!(status, StatusCode::OK, "{result}");
    let text = tree.journal_text();
    assert!(
        text.contains("2025-02-12 (88) Garden Shop  ; Seeds, and a rake, id:qif-"),
        "{text}"
    );
    hledger_accepts(&tree);
}

/// Each part of a record is corrected by itself, and it is read once all are.
#[tokio::test]
async fn a_record_with_two_faults_is_listed_until_both_are_corrected() {
    let tree = Tree::with_journal(RECONCILE_ALIASES);
    let bad = "Dsomeday\nTmuch\nPGarden Shop\nLFood\n^\n";
    let stage_id = stage_text(&tree, &registers(&[("Checking", bad)])).await;
    let first = preview(&tree, &stage_id).await["problems"][0].clone();
    let uri = format!("/api/import/qb-journal/{stage_id}/preview");
    let mut fix = json!({"id": first["id"], "date": "2025-02-12"});
    let (_, shown) = with_json(&tree, "POST", &uri, json!({"fixes": [fix]})).await;
    let second = &shown["problems"][0];
    assert_eq!([&first["fix"], &second["fix"]], ["date", "amount"]);
    assert_eq!(first["id"], second["id"]);
    fix["amount"] = json!("-12.50");
    let (_, shown) = with_json(&tree, "POST", &uri, json!({"fixes": [fix]})).await;
    assert_eq!(shown["problemCount"], 0, "{shown}");
}

#[tokio::test]
async fn an_entry_that_looks_the_same_and_was_reviewed_is_added() {
    let tree = Tree::with_journal(&format!("{RECONCILE_ALIASES}{TYPED}"));
    let text = registers(&[(
        "Checking",
        &record("2/7'25", "-42.10", "", "MARKET 0042", "Food"),
    )]);
    let stage_id = stage_text(&tree, &text).await;
    let uri = format!("/api/import/qb-journal/{stage_id}/entries");
    let (_, page) = with_json(&tree, "POST", &uri, json!({"show": "all"})).await;
    let entry = &page["entries"][0];
    let payee = json!([{"op": "setDescription", "description": "Corner Market, again"}]);
    let request = json!({
        "stageId": stage_id,
        "same": same_as(&tree, &stage_id).await,
        "overrides": [{
            "id": entry["id"],
            "fingerprint": entry["fingerprint"],
            "ops": payee,
        }],
    });
    let (status, result) = with_json(&tree, "POST", "/api/import/qb-journal/commit", request).await;
    assert_eq!(status, StatusCode::OK, "{result} {page}");
    assert_eq!([&result["imported"], &result["same"]], [1, 0], "{result}");
    assert!(tree.journal_text().contains("Corner Market, again"));
}

#[tokio::test]
async fn entries_that_look_the_same_are_added_unless_it_is_said_that_they_are() {
    let tree = Tree::with_journal(&format!("{RECONCILE_ALIASES}{TYPED}"));
    let text = registers(&[(
        "Checking",
        &record("2/7'25", "-42.10", "", "MARKET 0042", "Food"),
    )]);
    let stage_id = stage_text(&tree, &text).await;
    let result = commit(&tree, &stage_id).await;
    assert_eq!([&result["imported"], &result["same"]], [1, 0], "{result}");
}

/// What the bank's own file wrote has the bank's id.
#[tokio::test]
async fn an_entry_from_the_bank_is_the_same_and_keeps_its_own_id() {
    let bank = TYPED.replace("Garden Shop\n", "POS GARDEN 42  ; id:FIT-881\n");
    let tree = Tree::with_journal(&format!("{RECONCILE_ALIASES}{bank}"));
    let records = [record("2/12'25", "-30.00", "", "Garden Shop", "Food")];
    assert_eq!(alike(&tree, &records).await, (json!(1), json!(1)));
    let stage_id = stage_text(&tree, &registers(&[("Checking", &records.concat())])).await;
    let request = json!({"stageId": stage_id, "same": same_as(&tree, &stage_id).await});
    let (_, result) = with_json(&tree, "POST", "/api/import/qb-journal/commit", request).await;
    assert_eq!([&result["imported"], &result["same"]], [0, 1], "{result}");
    let text = tree.journal_text();
    assert!(text.contains("; id:FIT-881, id:qif-"), "{text}");
}

/// The same import can change the entry it knows another by.
#[tokio::test]
async fn an_entry_changed_in_the_review_still_gets_the_id() {
    let tree = Tree::with_journal(&format!("{RECONCILE_ALIASES}{TYPED}"));
    let records = [record("2/12'25", "-30.00", "", "Garden Shop", "Food")];
    let stage_id = stage_text(&tree, &registers(&[("Checking", &records.concat())])).await;
    let (_, item) = get(&tree, "/api/review/item/2?today=2025-03-01").await;
    let fingerprint = item["item"]["fingerprint"].clone();
    let request = json!({
        "stageId": stage_id,
        "same": same_as(&tree, &stage_id).await,
        "journalEdits": [{
            "index": 2,
            "fingerprint": fingerprint,
            "ops": [{"op": "setDescription", "description": "Garden Shop, seeds"}],
        }],
    });
    let (status, result) = with_json(&tree, "POST", "/api/import/qb-journal/commit", request).await;
    assert_eq!(status, StatusCode::OK, "{result}");
    let text = tree.journal_text();
    assert!(text.contains("Garden Shop, seeds  ; id:qif-"), "{text}");
}

/// How many of `records` look like an entry of `tree`, and how many are new.
async fn alike(tree: &Tree, records: &[String]) -> (Value, Value) {
    let stage_id = stage_text(tree, &registers(&[("Checking", &records.concat())])).await;
    let shown = preview(tree, &stage_id).await;
    (shown["similar"].clone(), shown["idMatches"]["new"].clone())
}

/// Someone who exports each month: what January's file wrote is no copy of
/// what February's holds, however alike the two are.
#[tokio::test]
async fn what_an_earlier_file_of_the_same_app_wrote_is_never_the_same() {
    let tree = Tree::with_journal(RECONCILE_ALIASES);
    let coffee = |date: String| record(&date, "-4.50", "", "Coffee Hut", "Food");
    let mut january: Vec<String> = (27..=31).map(|day| coffee(format!("1/{day}'25"))).collect();
    january.push(record("1/30'25", "-60.00", "", "City Water", "Food"));
    assert_eq!(alike(&tree, &january).await, (json!(0), json!(6)));
    let stage_id = stage_text(&tree, &registers(&[("Checking", &january.concat())])).await;
    commit(&tree, &stage_id).await;
    let once = tree.journal_text();

    let mut february: Vec<String> = (1..=5).map(|day| coffee(format!("2/{day}'25"))).collect();
    february.push(record("2/1'25", "-60.00", "", "City Water", "Food"));
    assert_eq!(alike(&tree, &february).await, (json!(0), json!(6)));
    let stage_id = stage_text(&tree, &registers(&[("Checking", &february.concat())])).await;
    let result = commit(&tree, &stage_id).await;
    assert_eq!(result["imported"], 6, "{result}");
    assert!(tree.journal_text().starts_with(once.trim_end()));
}

#[tokio::test]
async fn one_typed_entry_is_one_purchase_and_only_of_its_own_amount() {
    let tree = Tree::with_journal(&format!("{RECONCILE_ALIASES}{TYPED}"));
    let shop = |date: &str, amount: &str| record(date, amount, "", "Garden Shop", "Food");
    // Two of the same on one day, and one of them typed.
    let twice = [shop("2/12'25", "-30.00"), shop("2/12'25", "-30.00")];
    assert_eq!(alike(&tree, &twice).await, (json!(1), json!(2)));
    // Another amount is another purchase, or a mistake to look at.
    let dearer = [shop("2/12'25", "-300.00")];
    assert_eq!(alike(&tree, &dearer).await, (json!(0), json!(1)));
    // The file begins after what was typed, so that isn't in it.
    let later = [shop("2/14'25", "-30.00"), shop("3/14'25", "-30.00")];
    assert_eq!(alike(&tree, &later).await, (json!(0), json!(2)));
}

#[cfg(unix)]
#[tokio::test]
async fn an_entry_in_a_file_that_is_not_changed_is_never_the_same() {
    let main = format!("{RECONCILE_ALIASES}\ninclude shared.journal\n");
    let (tree, outside) = tree_with_a_shared_file(&main, TYPED);
    let records = [record("2/12'25", "-30.00", "", "Garden Shop", "Food")];
    assert_eq!(alike(&tree, &records).await, (json!(0), json!(1)));
    drop(outside);
}

// ---------------------------------------------------------------------------
// A transfer whose two sides are in two files
// ---------------------------------------------------------------------------

/// Import each of `files` in turn, and look at the books after each.
async fn import_all(tree: &Tree, files: &[&str]) -> Vec<Value> {
    let mut results = Vec::new();
    for file in files {
        let stage_id = stage_text(tree, file).await;
        results.push(commit(tree, &stage_id).await);
        sound(tree);
    }
    results
}

/// What `account` holds in `tree`'s journal, as `$` cents.
fn held_in(tree: &Tree, account: &str) -> String {
    let journal = sound(tree);
    let postings = journal.transactions.iter().flat_map(|txn| &txn.postings);
    postings
        .filter(|posting| posting.account.0 == account)
        .flat_map(|posting| &posting.amounts)
        .try_fold(ledgeline_core::Dec::zero(), |sum, a| sum.add(a.quantity))
        .expect("adds up")
        .normalized()
        .plain()
}

/// Nothing in `files` is new to `tree`, or differs from what it has, even when
/// each is brought up to date from the file.
async fn assert_all_there(tree: &Tree, files: &[&str]) {
    for file in files {
        let stage_id = stage_text(tree, file).await;
        let shown = preview(tree, &stage_id).await;
        assert_eq!(
            shown["idMatches"]["conflicting"],
            json!([]),
            "{shown}\n{}",
            tree.journal_text()
        );
    }
    assert_nothing_new(tree, files, true).await;
}

/// How many entries of `file` are new to `tree`.
async fn new_in(tree: &Tree, file: &str) -> u64 {
    let stage_id = stage_text(tree, file).await;
    let shown = preview(tree, &stage_id).await;
    shown["idMatches"]["new"].as_u64().expect("a number")
}

/// Nothing in `files` is new to `tree`. With `is_updated` what somebody changed is
/// brought up to date from the file.
async fn assert_nothing_new(tree: &Tree, files: &[&str], is_updated: bool) {
    let before = tree.journal_text();
    for file in files {
        let stage_id = stage_text(tree, file).await;
        let shown = preview(tree, &stage_id).await;
        assert_eq!(shown["idMatches"]["new"], 0, "{shown}\n{before}");
        assert_eq!(shown["similar"], 0, "{shown}");
        let body = json!({"stageId": stage_id, "updateChanged": is_updated});
        let (status, said) = with_json(tree, "POST", "/api/import/qb-journal/commit", body).await;
        assert_eq!(status, StatusCode::OK, "{said}");
        let after = tree.journal_text();
        let is_other = |(was, now): &(&str, &str)| was != now;
        let other = before.lines().zip(after.lines()).find(is_other);
        assert_eq!(
            (other, before.len()),
            (None, after.len()),
            "{file}\n{before}\nafter:\n{after}"
        );
    }
}

/// A paycheck that puts some of itself in savings.
fn split_paycheck(mark: &str) -> String {
    format!(
        "D1/5/26\nT900.00\nC{mark}\nPAcme Payroll\nS[Savings]\nESet aside\n$-100.00\nSSalary\n\
         $1000.00\n^\n"
    )
}

fn into_savings(mark: &str) -> String {
    record("1/5/26", "100.00", mark, "From checking", "[Checking]")
}

#[tokio::test]
async fn a_split_transfer_from_two_files_is_written_once() {
    let checking = registers(&[("Checking", &split_paycheck(""))]);
    let savings = registers(&[("Savings", &into_savings(""))]);
    for files in [[&*checking, &*savings], [&*savings, &*checking]] {
        let tree = Tree::with_journal(RECONCILE_ALIASES);
        let results = import_all(&tree, &files).await;
        let text = tree.journal_text();
        assert_eq!(held_in(&tree, "assets:bank:savings"), "100", "{text}");
        assert_eq!(held_in(&tree, "assets:bank:checking"), "900", "{text}");
        assert_eq!(held_in(&tree, "income:salary"), "-1000", "{text}");
        assert_eq!(text.matches("2026-01-05").count(), 1, "{text}");
        assert_eq!(
            text.matches("id: qif-").count() + text.matches("id:qif-").count(),
            2
        );
        assert!(text.contains("2026-01-05 Acme Payroll"), "{text}");
        assert!(text.contains("Set aside"), "{text}");
        for result in &results {
            assert_eq!(result["updated"], 0, "{result}");
            assert_eq!(result["same"], 0, "{result}");
        }
        assert_all_there(&tree, &files).await;
    }
}

/// In one file they are joined too: importing one side's file afterwards adds
/// nothing.
#[tokio::test]
async fn one_side_of_a_transfer_joined_in_one_file_is_known_in_another() {
    let both = registers(&[
        ("Checking", &split_paycheck("")),
        ("Savings", &into_savings("")),
    ]);
    let savings = registers(&[("Savings", &into_savings(""))]);
    let tree = Tree::with_journal(RECONCILE_ALIASES);
    import_all(&tree, &[&both, &savings]).await;
    assert_eq!(held_in(&tree, "assets:bank:savings"), "100");
    assert_all_there(&tree, &[&both, &savings]).await;
}

#[tokio::test]
async fn each_of_two_equal_transfers_on_a_day_is_joined_once() {
    // One in a paycheck, one by itself.
    let checking = registers(&[(
        "Checking",
        &[
            split_paycheck(""),
            record("1/5/26", "-100.00", "", "To savings", "[Savings]"),
        ]
        .concat(),
    )]);
    let savings = registers(&[("Savings", &into_savings("").repeat(2))]);
    // Two lines of one paycheck, which say the same.
    let twice = registers(&[(
        "Checking",
        "D1/5/26\nT800.00\nPAcme Payroll\nS[Savings]\n$-100.00\nS[Savings]\n$-100.00\nSSalary\n\
         $1000.00\n^\n",
    )]);
    for checking in [&*checking, &*twice] {
        for files in [[checking, &*savings], [&*savings, checking]] {
            let tree = Tree::with_journal(RECONCILE_ALIASES);
            import_all(&tree, &files).await;
            let text = tree.journal_text();
            assert_eq!(held_in(&tree, "assets:bank:savings"), "200", "{text}");
            assert_eq!(held_in(&tree, "assets:bank:checking"), "800", "{text}");
            assert_all_there(&tree, &files).await;
        }
    }
}

#[tokio::test]
async fn a_second_transfer_of_the_same_amount_is_added() {
    let checking = registers(&[("Checking", &split_paycheck(""))]);
    // Its other side isn't in the checking file, and one is of another day.
    let savings = registers(&[(
        "Savings",
        &[
            into_savings("").repeat(2),
            record("1/6/26", "100.00", "", "From checking", "[Checking]"),
            record("1/5/26", "100.00", "", "Interest", "Salary"),
        ]
        .concat(),
    )]);
    for files in [[&*checking, &*savings], [&*savings, &*checking]] {
        let tree = Tree::with_journal(RECONCILE_ALIASES);
        import_all(&tree, &files).await;
        let text = tree.journal_text();
        assert_eq!(held_in(&tree, "assets:bank:savings"), "400", "{text}");
        assert_eq!(held_in(&tree, "assets:bank:checking"), "700", "{text}");
        assert_all_there(&tree, &files).await;
    }
}

#[tokio::test]
async fn a_split_into_two_accounts_is_joined_with_a_file_of_each() {
    let checking = registers(&[(
        "Checking",
        "D1/5/26\nT700.00\nPAcme Payroll\nS[Savings]\n$-100.00\nS[Broker]\n$-200.00\nSSalary\n\
         $1000.00\n^\n",
    )]);
    let savings = registers(&[("Savings", &into_savings(""))]);
    let broker = registers(&[(
        "Broker",
        &record("1/5/26", "200.00", "", "Contribution", "[Checking]"),
    )]);
    let journal = format!("alias Broker = assets:broker\n{RECONCILE_ALIASES}");
    for files in [
        [&*checking, &*savings, &*broker],
        [&*savings, &*broker, &*checking],
        [&*savings, &*checking, &*broker],
    ] {
        let tree = Tree::with_journal(&journal);
        import_all(&tree, &files).await;
        let text = tree.journal_text();
        assert_eq!(held_in(&tree, "assets:bank:savings"), "100", "{text}");
        assert_eq!(held_in(&tree, "assets:broker"), "200", "{text}");
        assert_eq!(held_in(&tree, "assets:bank:checking"), "700", "{text}");
        assert_eq!(text.matches("2026-01-05").count(), 1, "{text}");
        assert_all_there(&tree, &files).await;
    }
}

/// The side that was imported first may be reconciled, marked or annotated by
/// then, and the rest of its account's statement with it.
#[tokio::test]
async fn a_joined_transfer_keeps_what_was_said_of_the_side_that_was_there() {
    let checking = registers(&[(
        "Checking",
        &[
            split_paycheck("X"),
            record("1/9/26", "-7.00", "", "Not cleared", "Food"),
        ]
        .concat(),
    )]);
    let savings = registers(&[(
        "Savings",
        &[
            into_savings("X").replace("^", "MRainy day\n^"),
            record("1/8/26", "1.00", "", "Interest", "Salary"),
            record("1/9/26", "2.00", "X", "Interest", "Salary"),
        ]
        .concat(),
    )]);
    let tree = Tree::with_journal(RECONCILE_ALIASES);
    import_all(&tree, &[&savings, &checking]).await;
    let text = tree.journal_text();
    assert!(text.contains("Rainy day"), "{text}");
    assert!(text.contains("statement:102.00"), "{text}");
    assert!(text.contains("statement:900.00"), "{text}");
    assert!(text.contains("2026-01-05 * Acme Payroll"), "{text}");
    assert_all_there(&tree, &[&savings, &checking]).await;

    // Two transfers of one split are as reconciled as they were.
    let twice = registers(&[(
        "Checking",
        "D1/5/26\nT800.00\nPAcme Payroll\nS[Savings]\n$-100.00\nS[Savings]\n$-100.00\nSSalary\n\
         $1000.00\n^\n",
    )]);
    let both = registers(&[("Savings", &into_savings("X").repeat(2))]);
    let tree = Tree::with_journal(RECONCILE_ALIASES);
    import_all(&tree, &[&both, &twice]).await;
    let text = tree.journal_text();
    assert_eq!(text.matches("$100.00").count(), 2, "{text}");
    assert!(text.contains("statement:200.00"), "{text}");
    assert_all_there(&tree, &[&both, &twice]).await;

    // One is reconciled and the other isn't.
    let checking = checking.replacen("CX", "C", 1);
    let tree = Tree::with_journal(RECONCILE_ALIASES);
    import_all(&tree, &[&savings, &checking]).await;
    let text = tree.journal_text();
    assert!(text.contains("2026-01-05 Acme Payroll"), "{text}");
    assert!(text.contains("* assets:bank:savings"), "{text}");
    assert!(text.contains("statement:102.00"), "{text}");
    assert_all_there(&tree, &[&savings, &checking]).await;
}

/// A joined entry can be changed in the review as any other new one can.
#[tokio::test]
async fn a_joined_transfer_is_shown_whole_in_the_review() {
    let tree = Tree::with_journal(RECONCILE_ALIASES);
    let savings = registers(&[("Savings", &into_savings(""))]);
    import_all(&tree, &[&savings]).await;
    let stage_id = stage_text(&tree, &registers(&[("Checking", &split_paycheck(""))])).await;
    let shown = preview(&tree, &stage_id).await;
    assert_eq!(shown["idMatches"]["new"], 1, "{shown}");
    assert_eq!(shown["similar"], 0, "{shown}");
    let result = commit(&tree, &stage_id).await;
    assert_eq!(result["imported"], 1, "{result}");
    assert_eq!(result["updatedIds"], json!([]), "{result}");
    assert_eq!(held_in(&tree, "assets:bank:savings"), "100");
}

/// A transfer with an account that has a slash in its name has an id of its own
/// in each register.
#[tokio::test]
async fn a_transfer_with_a_slash_in_a_name_is_joined_too() {
    let journal = format!("alias Joint A/B = assets:joint\n{RECONCILE_ALIASES}");
    let transfer = |to: &str, amount: &str| record("1/5/26", amount, "", "Moved", to);
    let joint = registers(&[("Joint A/B", &transfer("[Savings]", "-100.00").repeat(2))]);
    let savings = registers(&[("Savings", &transfer("[Joint A/B]", "100.00").repeat(3))]);
    for files in [[&*joint, &*savings], [&*savings, &*joint]] {
        let tree = Tree::with_journal(&journal);
        import_all(&tree, &files).await;
        assert_eq!(held_in(&tree, "assets:joint"), "-300");
        assert_all_there(&tree, &files).await;
    }
}

/// The records of an investment account.
fn broker(records: &str) -> String {
    format!("!Account\nNBroker\nTInvst\n^\n!Type:Invst\n{records}")
}

/// Import each of `orders`' files into books of their own, and look at what
/// each of `totals` comes to, as one file of them all has it.
async fn assert_comes_to(aliases: &str, orders: &[&[&str]], totals: &[(&str, &str)]) {
    let journal = format!("{aliases}{RECONCILE_ALIASES}");
    for files in orders {
        let tree = Tree::with_journal(&journal);
        import_all(&tree, files).await;
        for (account, total) in totals {
            let text = tree.journal_text();
            assert_eq!(held_in(&tree, account), *total, "{account}\n{text}");
        }
        assert_all_there(&tree, files).await;
    }
}

const CHECKING: &str = "assets:bank:checking";
const SAVINGS: &str = "assets:bank:savings";

/// Two accounts of the file that are one in the journal: a transfer names the
/// one it is with.
#[tokio::test]
async fn a_transfer_of_another_account_mapped_to_the_same_one_is_not_the_other_side() {
    let old = registers(&[(
        "Old Checking",
        &record("1/5/26", "-100.00", "", "To savings", "[Savings]"),
    )]);
    let paycheck = registers(&[("Checking", &split_paycheck(""))]);
    assert_comes_to(
        "alias Old Checking = assets:bank:checking\n",
        &[&[&old, &paycheck], &[&paycheck, &old]],
        &[(SAVINGS, "200"), (CHECKING, "800")],
    )
    .await;
}

/// The file has the split, and the transfer that is in it.
#[tokio::test]
async fn a_split_that_has_its_other_side_in_the_file_takes_no_second_one() {
    let paycheck = registers(&[("Checking", &split_paycheck(""))]);
    let all = registers(&[
        ("Savings", &into_savings("").repeat(2)),
        (
            "Checking",
            &[
                split_paycheck(""),
                record("1/5/26", "-100.00", "", "To savings", "[Savings]"),
            ]
            .concat(),
        ),
    ]);
    let tree = Tree::with_journal(RECONCILE_ALIASES);
    import_all(&tree, &[&paycheck]).await;
    let stage_id = stage_text(&tree, &all).await;
    let shown = preview(&tree, &stage_id).await;
    assert_eq!(shown["idMatches"]["new"], 1, "{shown}");
    commit(&tree, &stage_id).await;
    assert_eq!(held_in(&tree, SAVINGS), "200", "{}", tree.journal_text());
    assert_eq!(held_in(&tree, CHECKING), "800", "{}", tree.journal_text());
    assert_all_there(&tree, &[&paycheck, &all]).await;
}

#[tokio::test]
async fn a_transfer_with_a_parent_account_is_not_one_with_its_child() {
    let savings = registers(&[(
        "Savings",
        "D1/5/26\nT-51.00\nPCard payment\nS[Card]\n$-50.00\nSFood\n$-1.00\n^\n",
    )]);
    let card = registers(&[("Card", &record("1/5/26", "50.00", "", "Payment", "[Bank]"))]);
    assert_comes_to(
        "alias Bank = assets:bank\nalias Card = liabilities:card\n",
        &[&[&savings, &card], &[&card, &savings]],
        &[
            ("assets:bank", "-50"),
            ("liabilities:card", "100"),
            (SAVINGS, "-51"),
        ],
    )
    .await;
    let house = registers(&[("House", &record("1/5/26", "-100.00", "", "Dinner", "Food"))]);
    let grown = registers(&[(
        "House",
        &[
            record("1/5/26", "-100.00", "", "Dinner", "Food"),
            record("1/5/26", "-100.00", "", "Back", "[Savings]"),
        ]
        .concat(),
    )]);
    let house_account = "assets:bank:savings:house";
    assert_comes_to(
        &format!("alias House = {house_account}\n"),
        &[&[&house, &grown]],
        &[
            (house_account, "-200"),
            (SAVINGS, "100"),
            ("expenses:food", "100"),
        ],
    )
    .await;
}

/// `lines` of a paycheck into savings.
fn paycheck_into_savings(total: &str, lines: &[&str]) -> String {
    let lines: String = lines
        .iter()
        .map(|amount| format!("S[Savings]\n$-{amount}\n"))
        .collect();
    format!("D1/5/26\nT{total}\nPAcme Payroll\n{lines}SSalary\n$1000.00\n^\n")
}

/// Two lines of a split for one account that say nothing else.
#[tokio::test]
async fn each_line_of_a_split_meets_its_own_other_side() {
    let paycheck = registers(&[(
        "Checking",
        &paycheck_into_savings("850.00", &["100.00", "50.00"]),
    )]);
    let savings = registers(&[(
        "Savings",
        &[
            into_savings(""),
            record("1/5/26", "50.00", "", "From checking", "[Checking]"),
        ]
        .concat(),
    )]);
    let all = format!("{paycheck}{savings}");
    let totals = [(SAVINGS, "150"), (CHECKING, "850")];
    assert_comes_to(
        "",
        &[
            &[&paycheck, &savings],
            &[&savings, &paycheck],
            &[&savings, &paycheck, &all],
        ],
        &totals,
    )
    .await;

    // Earlier versions added them up.
    let tree = Tree::with_journal(RECONCILE_ALIASES);
    import_all(&tree, &[&paycheck]).await;
    let text = tree.journal_text();
    let two = ["$100.00", "$50.00"].map(|amount| format!("    {SAVINGS}   {amount}"));
    let lines = || {
        text.lines()
            .filter(|line| !two.iter().any(|two| line == two))
    };
    assert_eq!(lines().count() + 2, text.lines().count(), "{text}");
    let summed: String = lines()
        .map(|line| match line.contains("$-1000") {
            true => format!("    {SAVINGS}  $150.00\n{line}\n"),
            false => format!("{line}\n"),
        })
        .collect();
    for files in [
        vec![&*savings],
        vec![&*all],
        vec![&*paycheck, &*savings, &*all],
    ] {
        let tree = Tree::with_journal(&summed);
        import_all(&tree, &files).await;
        for (account, total) in totals {
            let text = tree.journal_text();
            assert_eq!(held_in(&tree, account), total, "{account}\n{text}");
        }
        assert_all_there(&tree, &files).await;
        assert_all_there(&tree, &[&paycheck]).await;
    }
}

/// The money of a sale or a dividend can go straight to another account.
#[tokio::test]
async fn what_an_investment_pays_into_another_account_is_joined() {
    let sale = "D1/5/26\nNSellX\nYACME\nI10.00\nQ7\nT70.00\nL[Checking]\n$70.00\n^\n";
    let dividend = "D1/5/26\nNDivX\nYACME\nT70.00\nL[Checking]\n$70.00\n^\n";
    let bought = "D1/2/26\nNBuyX\nYACME\nI10.00\nQ9\nT90.00\nL[Checking]\n$90.00\n^\n";
    let checking = registers(&[(
        "Checking",
        &[
            record("1/2/26", "-90.00", "", "To broker", "[Broker]"),
            record("1/5/26", "70.00", "", "From broker", "[Broker]"),
        ]
        .concat(),
    )]);
    for paid in [sale, dividend] {
        let broker = broker(&format!("{bought}{paid}"));
        assert_comes_to(
            "alias Broker = assets:broker\nalias Investment Income = income:investments\n",
            &[&[&broker, &checking], &[&checking, &broker]],
            &[(CHECKING, "-20"), ("assets:broker", "0")],
        )
        .await;
    }
}

/// A date on the line that was there stays on it.
#[tokio::test]
async fn a_joined_transfer_keeps_the_date_of_the_line_that_was_there() {
    let tree = Tree::with_journal(RECONCILE_ALIASES);
    let savings = registers(&[("Savings", &into_savings(""))]);
    import_all(&tree, &[&savings]).await;
    let text = tree.journal_text();
    let line = format!("    {SAVINGS}   $100.00\n");
    assert!(text.contains(&line), "{text}");
    let dated = format!("    {SAVINGS}   $100.00  ; date:2026-01-07\n");
    let tree = Tree::with_journal(&text.replace(&line, &dated));
    let checking = registers(&[("Checking", &split_paycheck(""))]);
    import_all(&tree, &[&checking]).await;
    let journal = sound(&tree);
    let entry = &journal.transactions[0];
    assert_eq!(entry.postings.len(), 3, "{}", tree.journal_text());
    let dates: Vec<Option<&str>> = entry.postings.iter().map(|p| p.date.as_deref()).collect();
    assert_eq!(dates, [None, Some("2026-01-07"), None]);
    assert_all_there(&tree, &[&savings, &checking]).await;
}

/// Lines that add up to a transfer are not its other side.
#[tokio::test]
async fn two_transfers_are_not_the_other_side_of_one_of_their_sum() {
    let checking = registers(&[(
        "Checking",
        &record("1/5/26", "-200.00", "", "To savings", "[Savings]"),
    )]);
    let savings = registers(&[("Savings", &into_savings("").repeat(2))]);
    assert_comes_to(
        "",
        &[&[&checking, &savings], &[&savings, &checking]],
        &[(SAVINGS, "400"), (CHECKING, "-400")],
    )
    .await;
}

/// Import `file`, saying that every listed pair is the same.
async fn import_as_listed(tree: &Tree, file: &str) -> Value {
    let stage_id = stage_text(tree, file).await;
    let request = json!({"stageId": stage_id, "same": same_as(tree, &stage_id).await});
    let (status, result) = with_json(tree, "POST", "/api/import/qb-journal/commit", request).await;
    assert_eq!(status, StatusCode::OK, "{result}");
    sound(tree);
    result
}

/// Two equal transfers of a day, one on a statement of savings and one not yet.
#[tokio::test]
async fn one_of_two_equal_transfers_is_reconciled() {
    let checking = registers(&[(
        "Checking",
        &paycheck_into_savings("800.00", &["100.00", "100.00"]).replace("PAcme", "CX\nPAcme"),
    )]);
    let savings = registers(&[("Savings", &[into_savings("X"), into_savings("")].concat())]);
    for files in [[&*savings, &*checking], [&*checking, &*savings]] {
        let tree = Tree::with_journal(RECONCILE_ALIASES);
        import_all(&tree, &files).await;
        let text = tree.journal_text();
        assert_eq!(held_in(&tree, SAVINGS), "200", "{text}");
        assert!(text.contains("statement:100.00"), "{text}");
        assert!(text.contains("statement:800.00"), "{text}");
        assert!(!text.contains("statement:0.00"), "{text}");
        assert_all_there(&tree, &files).await;
    }
}

/// What the other side's register says of a transfer is kept whichever file is
/// first.
#[tokio::test]
async fn a_joined_transfer_has_the_note_and_the_number_of_both_sides() {
    let savings = registers(&[(
        "Savings",
        &into_savings("").replace('^', "N1042\nMRainy day\n^"),
    )]);
    let checking = registers(&[("Checking", &split_paycheck(""))]);
    for files in [[&*checking, &*savings], [&*savings, &*checking]] {
        let tree = Tree::with_journal(RECONCILE_ALIASES);
        let results = import_all(&tree, &files).await;
        let text = tree.journal_text();
        for said in ["Set aside", "Rainy day", "No. 1042"] {
            assert_eq!(text.matches(said).count(), 1, "{said}\n{text}");
        }
        for result in results {
            assert_eq!(result["arrival"]["missingTotal"], 0, "{result}");
        }
        assert_all_there(&tree, &files).await;
        for file in files {
            let stage_id = stage_text(&tree, file).await;
            fill(&tree, &stage_id).await;
            assert_eq!(tree.journal_text(), text);
        }
    }
}

/// Two transfers of one entry are both filled in.
#[tokio::test]
async fn filling_in_writes_the_note_of_each_transfer_of_an_entry() {
    let noted = |note: &str| into_savings("").replace('^', &format!("M{note}\n^"));
    let bare = registers(&[("Savings", &into_savings("").repeat(2))]);
    let savings = registers(&[("Savings", &[noted("House"), noted("Car")].concat())]);
    let paycheck = paycheck_into_savings("800.00", &["100.00", "100.00"]);
    let noted_lines = paycheck
        .replacen("$-100", "Ethe roof\n$-100", 1)
        .replace("S[Savings]\n$-100", "S[Savings]\nEthe car\n$-100");
    for paycheck in [paycheck, noted_lines] {
        let tree = Tree::with_journal(RECONCILE_ALIASES);
        import_all(&tree, &[&registers(&[("Checking", &paycheck)]), &bare]).await;
        assert!(!tree.journal_text().contains("House"));
        let stage_id = stage_text(&tree, &savings).await;
        let result = fill(&tree, &stage_id).await;
        let text = tree.journal_text();
        let (added, kept) = (&result["filled"]["notes"], &result["filled"]["kept"]);
        let written = ["House", "Car"].iter().filter(|note| text.contains(**note));
        assert_eq!(*added, json!(written.count()), "{result}\n{text}");
        assert_eq!(
            added.as_u64().zip(kept.as_u64()).map(|(a, k)| a + k),
            Some(2),
            "{result}"
        );
        let stage_id = stage_text(&tree, &savings).await;
        let again = fill(&tree, &stage_id).await;
        assert_eq!(again["filled"]["notes"], 0, "{again}");
        assert_eq!(tree.journal_text(), text);
    }
}

/// A paycheck somebody typed is one entry however many files have a part of it.
#[tokio::test]
async fn a_typed_paycheck_is_listed_for_each_of_its_lines() {
    let typed = |date: &str| {
        format!(
            "{RECONCILE_ALIASES}{date} Acme Payroll\n    {CHECKING}  $900.00\n    \
             {SAVINGS}  $100.00\n    income:salary  $-1000.00\n"
        )
    };
    let savings = registers(&[("Savings", &into_savings(""))]);
    let checking = registers(&[("Checking", &split_paycheck(""))]);
    let opened = record("1/2/26", "0.00", "", "Opened", "Food");
    let opened = registers(&[("Checking", &format!("{opened}{}", split_paycheck("")))]);
    for (date, files) in [
        ("2026-01-05", [&*savings, &*checking]),
        ("2026-01-05", [&*checking, &*savings]),
        // The bank dated it two days later.
        ("2026-01-03", [&*opened, &*savings]),
    ] {
        let tree = Tree::with_journal(&typed(date));
        for file in files {
            import_as_listed(&tree, file).await;
        }
        let text = tree.journal_text();
        assert_eq!(text.matches("Acme Payroll").count(), 1, "{text}");
        assert_eq!(held_in(&tree, SAVINGS), "100", "{date}\n{text}");
        assert_eq!(held_in(&tree, CHECKING), "900", "{date}\n{text}");
        if date == "2026-01-05" {
            assert_all_there(&tree, &files).await;
        }
    }
}

/// Commit `stage_id` with `more` in the request.
async fn commit_with(tree: &Tree, stage_id: &str, more: &[(&str, Value)]) -> (StatusCode, Value) {
    let mut request = json!({"stageId": stage_id});
    for (name, value) in more {
        request[*name] = value.clone();
    }
    with_json(tree, "POST", "/api/import/qb-journal/commit", request).await
}

/// Import `file`, and give what `tree` has already what it is missing of it.
async fn import_and_fill(tree: &Tree, file: &str) -> Value {
    let stage_id = stage_text(tree, file).await;
    let (status, result) = commit_with(tree, &stage_id, &[("fillDetails", json!(true))]).await;
    assert_eq!(status, StatusCode::OK, "{result}");
    sound(tree);
    result
}

/// A paycheck somebody typed, and savings' side of it that a file brought in.
/// The file's paycheck is joined with that side, and is the typed one too.
#[tokio::test]
async fn a_typed_paycheck_is_listed_when_its_transfer_is_there_already() {
    let checking = registers(&[("Checking", &split_paycheck(""))]);
    let net = format!(
        "2026-01-05 Acme Payroll  ; January\n    {CHECKING}  $900.00  ; by post\n    \
         income:wages  ; new rate\n\n"
    );
    let whole = format!(
        "2026-01-05 Acme Payroll  ; January\n    {CHECKING}  $900.00  ; by post\n    \
         {SAVINGS}  $100.00\n    income:wages  ; new rate\n\n"
    );
    for (typed, is_first, both) in [
        (&net, true, "100"),
        (&net, false, "100"),
        (&whole, false, "200"),
    ] {
        // What is typed after a statement is on it.
        let mark = if typed == &whole { "" } else { "X" };
        let savings = registers(&[("Savings", &into_savings(mark))]);
        let tree = if is_first {
            let tree = Tree::with_journal(&format!("{RECONCILE_ALIASES}{typed}"));
            import_all(&tree, &[&savings]).await;
            tree
        } else {
            let tree = Tree::with_journal(RECONCILE_ALIASES);
            import_all(&tree, &[&savings]).await;
            Tree::with_journal(&format!("{}\n{typed}", tree.journal_text()))
        };
        let books = tree.journal_text();
        let stage_id = stage_text(&tree, &checking).await;
        let shown = preview(&tree, &stage_id).await;
        assert_eq!(shown["similar"], 1, "{shown}\n{books}");
        assert_eq!(shown["arrival"]["missingTotal"], 0, "{shown}");
        let same = same_as(&tree, &stage_id).await;

        // It is another paycheck: the file's has the transfer in it.
        let other = Tree::with_journal(&books);
        let stage = stage_text(&other, &checking).await;
        let result = commit(&other, &stage).await;
        assert_eq!(result["imported"], 1, "{result}");
        let text = other.journal_text();
        assert_eq!(held_in(&other, CHECKING), "1800", "{text}");
        assert_eq!(held_in(&other, SAVINGS), both, "{text}");
        assert_all_there(&other, &[&savings, &checking]).await;

        // It is the same: the one they typed is what stays, with the transfer.
        let (status, result) = commit_with(&tree, &stage_id, &[("same", same)]).await;
        assert_eq!(status, StatusCode::OK, "{result}");
        assert_eq!([&result["imported"], &result["same"]], [0, 1], "{result}");
        assert_eq!(result["arrival"]["missingTotal"], 0, "{result}");
        let text = tree.journal_text();
        assert_eq!(held_in(&tree, CHECKING), "900", "{text}");
        assert_eq!(held_in(&tree, SAVINGS), "100", "{text}");
        assert_eq!(held_in(&tree, "income:wages"), "-1000", "{text}");
        let statements = usize::from(!mark.is_empty());
        let entries = text.matches("\n2026-01-05").count();
        assert_eq!(entries, 1 + statements, "{text}");
        let said = ["January", "by post", "new rate", "From checking"];
        let statement = (!mark.is_empty()).then_some("statement:100.00");
        for said in said.into_iter().chain(statement) {
            assert_eq!(text.matches(said).count(), 1, "{said}\n{text}");
        }
        // What they typed is under another account than the file has.
        assert_nothing_new(&tree, &[&savings, &checking], false).await;
    }
}

/// The answer gives the same books when the paycheck's file is the first.
#[tokio::test]
async fn a_typed_paycheck_gets_the_transfer_it_has_no_line_for() {
    let savings = registers(&[("Savings", &into_savings(""))]);
    let checking = registers(&[("Checking", &split_paycheck(""))]);
    let typed = format!(
        "{RECONCILE_ALIASES}2026-01-05 Acme Payroll  ; January\n    {CHECKING}  $900.00\n    \
         income:wages\n"
    );
    let tree = Tree::with_journal(&typed);
    let result = import_as_listed(&tree, &checking).await;
    assert_eq!([&result["imported"], &result["same"]], [0, 1], "{result}");
    import_as_listed(&tree, &savings).await;
    let text = tree.journal_text();
    assert_eq!(held_in(&tree, CHECKING), "900", "{text}");
    assert_eq!(held_in(&tree, SAVINGS), "100", "{text}");
    assert_eq!(held_in(&tree, "income:wages"), "-1000", "{text}");
    assert_nothing_new(&tree, &[&savings, &checking], false).await;
}

/// Edits of a review are made in the same save, before anything is joined.
#[tokio::test]
async fn an_edit_that_moves_the_line_a_transfer_goes_on_stops_the_import() {
    let savings = registers(&[("Savings", &into_savings(""))]);
    let checking = registers(&[("Checking", &split_paycheck(""))]);
    let line = |account: &str, dollars: i64| {
        json!({"account": account, "amount": {
            "commodity": "$",
            "quantity": {"mantissa": (dollars * 100).to_string(), "places": 2},
        }})
    };
    let replace = |postings: Value| {
        json!({"op": "replace", "transaction": {
            "date": "2026-01-05", "description": "Acme Payroll", "postings": postings,
        }})
    };
    let moved = json!({"op": "setPostingAccount", "posting": 1, "account": "expenses:food"});
    let fewer = replace(json!([line(CHECKING, 900), line("income:salary", -900)]));
    let more = replace(json!([
        line(CHECKING, 900),
        line(SAVINGS, 90),
        line("expenses:food", 10),
        line("income:salary", -1000)
    ]));
    let named = json!({"op": "setDescription", "description": "Acme, January"});

    let tree = Tree::with_journal(RECONCILE_ALIASES);
    import_all(&tree, &[&checking]).await;
    let books = tree.journal_text();
    for (op, is_moved) in [
        (&moved, true),
        (&fewer, true),
        (&more, true),
        (&named, false),
    ] {
        // The transfer is new, and then it is there and only its details are
        // filled in.
        for is_new in [true, false] {
            let tree = Tree::with_journal(&books);
            if !is_new {
                import_all(&tree, &[&savings]).await;
            }
            let before = tree.journal_text();
            let stage_id = stage_text(&tree, &savings).await;
            let (_, item) = get(&tree, "/api/review/item/1?today=2026-01-31").await;
            let edit = json!([{
                "index": 1, "fingerprint": item["item"]["fingerprint"], "ops": [op],
            }]);
            let more = [("journalEdits", edit), ("fillDetails", json!(true))];
            let (status, result) = commit_with(&tree, &stage_id, &more).await;
            if is_new && is_moved {
                assert_eq!(status, StatusCode::CONFLICT, "{op}: {result}");
                assert!(result.to_string().contains("undo"), "{result}");
                assert_eq!(tree.journal_text(), before);
                continue;
            }
            assert_eq!(status, StatusCode::OK, "{op}: {result}");
            if !is_moved {
                assert_eq!(held_in(&tree, SAVINGS), "100", "{}", tree.journal_text());
                assert_all_there(&tree, &[&savings]).await;
            }
        }
    }
}

/// The same edit to an entry that is said to be the same as a new one.
#[tokio::test]
async fn an_edit_to_the_line_of_an_entry_that_is_the_same_stops_the_import() {
    let typed = format!(
        "{RECONCILE_ALIASES}2026-01-05 Market\n    {CHECKING}  $-7.00\n    expenses:food\n"
    );
    let file = registers(&[("Checking", &record("1/5/26", "-7.00", "", "Market", "Food"))]);
    let tree = Tree::with_journal(&typed);
    let stage_id = stage_text(&tree, &file).await;
    let same = same_as(&tree, &stage_id).await;
    let (_, item) = get(&tree, "/api/review/item/1?today=2026-01-31").await;
    let edit = json!([{
        "index": 1,
        "fingerprint": item["item"]["fingerprint"],
        "ops": [{"op": "setPostingAccount", "posting": 0, "account": "assets:cash"}],
    }]);
    let (status, result) =
        commit_with(&tree, &stage_id, &[("same", same), ("journalEdits", edit)]).await;
    assert_eq!(status, StatusCode::CONFLICT, "{result}");
    assert_eq!(tree.journal_text(), typed);
}

/// A split of one line is a record of its register. A split of the other account
/// that is written over it has its id too, and isn't that record.
#[tokio::test]
async fn a_file_with_a_split_of_one_line_imports_again_without_a_change() {
    let set_aside = "D1/5/26\nT100.00\nPSet aside\nS[Checking]\n$100.00\n^\n";
    let moved = record("1/5/26", "50.00", "", "From checking", "[Checking]");
    let savings = registers(&[("Savings", &format!("{set_aside}{moved}"))]);
    let paycheck = paycheck_into_savings("850.00", &["100.00", "50.00"]);
    let checking = registers(&[("Checking", &paycheck)]);
    for files in [[&*savings, &*checking], [&*checking, &*savings]] {
        let tree = Tree::with_journal(RECONCILE_ALIASES);
        import_all(&tree, &files).await;
        assert_all_there(&tree, &files).await;
        import_all(&tree, &files).await;
        let text = tree.journal_text();
        assert_eq!(held_in(&tree, CHECKING), "850", "{text}");
        assert_eq!(held_in(&tree, SAVINGS), "150", "{text}");
    }
}

/// What a person wrote about the side that was there isn't lost with it.
#[tokio::test]
async fn a_joined_transfer_keeps_what_a_person_wrote() {
    let savings = registers(&[(
        "Savings",
        &[
            into_savings(""),
            record("1/5/26", "50.00", "", "From checking", "[Checking]"),
        ]
        .concat(),
    )]);
    let checking = registers(&[(
        "Checking",
        &paycheck_into_savings("850.00", &["100.00", "50.00"]),
    )]);
    let tree = Tree::with_journal(RECONCILE_ALIASES);
    import_all(&tree, &[&savings]).await;
    let text = tree.journal_text();
    let second = text.rfind("2026-01-05").expect("two entries");
    let (first, second) = text.split_at(second);
    let edited = format!(
        "{}; ask about this one\n{}",
        first.replace(
            "2026-01-05 From checking",
            "; for the roof\n2026-01-05 Roof fund"
        ),
        second.replace("From checking", "Car, new or old"),
    );
    let tree = Tree::with_journal(&edited);
    import_all(&tree, &[&checking]).await;
    let text = tree.journal_text();
    assert_eq!(text.matches("2026-01-05").count(), 1, "{text}");
    for said in [
        "for the roof",
        "Roof fund",
        "ask about this one",
        "Car",
        "new or old",
    ] {
        assert_eq!(text.matches(said).count(), 1, "{said}\n{text}");
    }
    assert_all_there(&tree, &[&savings, &checking]).await;
}

/// Where the person has changed what says which record an entry is, both are
/// written and the pair is listed.
#[tokio::test]
async fn a_transfer_that_may_be_the_other_side_is_listed_and_written() {
    let savings = registers(&[("Savings", &into_savings(""))]);
    let checking = registers(&[("Checking", &split_paycheck(""))]);
    // One whose id still says what it is, is joined whatever day it has now.
    for (first, second) in [(&checking, &savings), (&savings, &checking)] {
        let tree = Tree::with_journal(RECONCILE_ALIASES);
        import_all(&tree, &[first]).await;
        let edited = tree.journal_text().replace("2026-01-05", "2026-01-06");
        let tree = Tree::with_journal(&edited);
        import_all(&tree, &[second]).await;
        assert_eq!(held_in(&tree, SAVINGS), "100", "{}", tree.journal_text());
        assert_nothing_new(&tree, &[first, second], false).await;
    }
    let part = ("$100.00\n", "$60.00\n    assets:bank:savings:car  $40.00\n");
    let fee = ("$100.00", "$99.00\n    expenses:fees  $1.00");
    let moved = (SAVINGS, "assets:bank:savings:car");
    let envelope = ("$100.00\n", "$100.00\n    (budget:car)  $100.00\n");
    for (first, second, (was, now), is_joined) in [
        (&checking, &savings, ("Acme Payroll", "Work"), true),
        (
            &checking,
            &savings,
            ("$100.00", "$99.00\n    expenses:fees  $1.00"),
            true,
        ),
        (&savings, &checking, part, false),
        (&savings, &checking, fee, false),
        (&savings, &checking, moved, false),
        (&savings, &checking, envelope, false),
    ] {
        let tree = Tree::with_journal(RECONCILE_ALIASES);
        import_all(&tree, &[first]).await;
        let text = tree.journal_text();
        let at = text.find("2026-01-05").expect("an entry");
        let edited = format!("{}{}", &text[..at], text[at..].replacen(was, now, 1));
        assert_ne!(edited, text);
        let replaces = first == &savings;
        let savings_held = held_in(&Tree::with_journal(&edited), SAVINGS);
        let savings_held: i64 = savings_held.parse().expect("dollars");

        let tree = Tree::with_journal(&edited);
        let stage_id = stage_text(&tree, second).await;
        let shown = preview(&tree, &stage_id).await;
        assert_eq!(shown["similar"], 1, "{shown}");
        assert_eq!(shown["arrival"]["transactions"]["matched"], 0, "{shown}");
        let uri = format!("/api/import/qb-journal/{stage_id}/similar");
        let (_, list) = with_json(&tree, "POST", &uri, json!({})).await;
        assert_eq!(list["entries"][0]["same"], json!(["transfer"]), "{list}");
        assert_eq!(list["entries"][0]["replaces"], replaces, "{list}");
        assert_eq!(list["entries"][0]["leftOut"], false, "{list}");
        let same = same_as(&tree, &stage_id).await;
        let result = commit(&tree, &stage_id).await;
        assert_eq!(result["imported"], 1, "{result}");
        let both = (savings_held + 100).to_string();
        assert_eq!(held_in(&tree, SAVINGS), both, "{}", tree.journal_text());
        assert_nothing_new(&tree, &[first, second], false).await;

        let tree = Tree::with_journal(&edited);
        if !is_joined {
            let stage_id = stage_text(&tree, second).await;
            let (status, result) = commit_with(&tree, &stage_id, &[("same", same)]).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{result}");
            assert!(result.to_string().contains("changed its lines"), "{result}");
            assert_eq!(tree.journal_text(), edited);
            continue;
        }
        let result = import_as_listed(&tree, second).await;
        assert_eq!(result["same"], 1, "{result}");
        assert_eq!(result["imported"], u32::from(replaces), "{result}");
        let text = tree.journal_text();
        assert_eq!(held_in(&tree, SAVINGS), savings_held.to_string(), "{text}");
        assert_eq!(held_in(&tree, CHECKING), "900", "{text}");
        assert_nothing_new(&tree, &[first, second], false).await;
    }
}

/// The entries of `file` that are listed as probably the same.
async fn listed_in(tree: &Tree, file: &str) -> Vec<Value> {
    let stage_id = stage_text(tree, file).await;
    let uri = format!("/api/import/qb-journal/{stage_id}/similar");
    let (_, list) = with_json(tree, "POST", &uri, json!({})).await;
    list["entries"].as_array().expect("a list").clone()
}

/// Of two deposits of the same amount, the one from the paycheck's account is
/// listed, not the one from another that the paycheck pays into too.
#[tokio::test]
async fn only_a_transfer_from_the_account_of_the_entry_may_be_in_it() {
    let paycheck = "D1/5/26\nT700.00\nPAcme Payroll\nS[Savings]\n$-200.00\nS[Broker]\n\
                    $-100.00\nSSalary\n$1000.00\n^\n";
    let checking = registers(&[("Checking", paycheck)]);
    let savings = registers(&[(
        "Savings",
        &[
            record("1/3/26", "200.00", "", "From broker", "[Broker]"),
            record("1/5/26", "200.00", "", "From checking", "[Checking]"),
        ]
        .concat(),
    )]);
    let tree = Tree::with_journal(&format!(
        "alias Broker = assets:broker\n{RECONCILE_ALIASES}"
    ));
    import_all(&tree, &[&checking]).await;
    let edited = tree
        .journal_text()
        .replace("2026-01-05 Acme Payroll", "2026-01-06 Work");
    let tree = Tree::with_journal(&edited);
    let list = listed_in(&tree, &savings).await;
    assert_eq!(list.len(), 1, "{list:?}");
    assert_eq!(list[0]["description"], "From checking");
    let result = import_as_listed(&tree, &savings).await;
    assert_eq!([&result["imported"], &result["same"]], [1, 1], "{result}");
    let text = tree.journal_text();
    assert_eq!(held_in(&tree, CHECKING), "700", "{text}");
    assert_eq!(held_in(&tree, SAVINGS), "400", "{text}");
    assert_eq!(held_in(&tree, "assets:broker"), "-100", "{text}");
    assert_nothing_new(&tree, &[&checking, &savings], false).await;
}

/// A transfer that was joined with its other side is no other one's as well, though
/// a person gave it a fee and has a line more than a transfer has.
#[tokio::test]
async fn a_transfer_that_has_both_sides_is_not_offered_to_another() {
    let out = record("1/5/26", "-200.00", "", "Moved", "[Checking]");
    let savings = registers(&[("Savings", &out)]);
    let into = record("1/5/26", "200.00", "", "Moved", "[Savings]");
    let tree = Tree::with_journal(RECONCILE_ALIASES);
    import_all(&tree, &[&savings]).await;
    let edited = tree
        .journal_text()
        .replace("$-200.00", "$-201.00\n    expenses:fees  $1.00");
    let tree = Tree::with_journal(&edited);
    let twice = registers(&[("Checking", &into.repeat(2))]);
    assert_eq!(listed_in(&tree, &twice).await, Vec::<Value>::new());
    let stage_id = stage_text(&tree, &twice).await;
    assert_eq!(commit(&tree, &stage_id).await["imported"], 1);
    assert_eq!(held_in(&tree, CHECKING), "400", "{}", tree.journal_text());
    assert_nothing_new(&tree, &[&savings, &twice], false).await;
}

/// The line of a paycheck's own account has another amount than the transfer's
/// had, so what is said of that one's day or balance has no place on it.
#[tokio::test]
async fn a_line_with_a_date_or_a_balance_check_is_never_moved_to_a_split() {
    let savings = registers(&[("Savings", &into_savings(""))]);
    let checking = registers(&[("Checking", &split_paycheck(""))]);
    for more in ["  ; date:2026-01-08", "  = $-100.00"] {
        let tree = Tree::with_journal(RECONCILE_ALIASES);
        import_all(&tree, &[&savings]).await;
        let line = format!("{CHECKING}  $-100.00");
        let edited = tree.journal_text().replace(&line, &format!("{line}{more}"));
        assert!(edited.contains(more), "{edited}");
        let tree = Tree::with_journal(&edited);
        let stage_id = stage_text(&tree, &checking).await;
        let same = same_as(&tree, &stage_id).await;
        assert_eq!(same.as_array().map(Vec::len), Some(1), "{more}: {same}");
        let (status, result) = commit_with(&tree, &stage_id, &[("same", same)]).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{more}: {result}");
        assert_eq!(tree.journal_text(), edited);
        // It is written, and what the person said stays where it is.
        let stage_id = stage_text(&tree, &checking).await;
        assert_eq!(commit(&tree, &stage_id).await["imported"], 1);
        let text = tree.journal_text();
        assert!(text.contains(&format!("{line}{more}")), "{text}");
        assert_nothing_new(&tree, &[&savings, &checking], false).await;
    }
}

/// A transfer somebody typed is no reason to leave a whole paycheck out.
#[tokio::test]
async fn a_typed_transfer_of_a_paycheck_is_listed_and_the_paycheck_added() {
    let typed = format!(
        "{RECONCILE_ALIASES}2026-01-05 To savings\n    {SAVINGS}  $100.00\n    {CHECKING}\n"
    );
    let checking = registers(&[("Checking", &split_paycheck(""))]);
    let tree = Tree::with_journal(&typed);
    let list = listed_in(&tree, &checking).await;
    assert_eq!(list.len(), 1, "{list:?}");
    assert_eq!(list[0]["leftOut"], false, "{list:?}");
    let shown = preview(&tree, &stage_text(&tree, &checking).await).await;
    assert_eq!(shown["arrival"]["missingTotal"], 0, "{shown}");
    let result = import_as_listed(&tree, &checking).await;
    assert_eq!(result["same"], 1, "{result}");
    let text = tree.journal_text();
    assert_eq!(held_in(&tree, CHECKING), "900", "{text}");
    assert_eq!(held_in(&tree, SAVINGS), "100", "{text}");
    assert_all_there(&tree, &[&checking]).await;

    let tree = Tree::with_journal(&typed);
    assert_eq!(import_all(&tree, &[&checking]).await[0]["imported"], 1);
    assert_eq!(held_in(&tree, CHECKING), "800", "{}", tree.journal_text());
    assert_all_there(&tree, &[&checking]).await;
}

/// One line of an entry is one transfer: of two that may be it, the person can
/// say so of one.
#[tokio::test]
async fn two_new_transfers_are_never_the_same_line() {
    let savings = registers(&[("Savings", &into_savings("").repeat(2))]);
    let checking = registers(&[("Checking", &split_paycheck(""))]);
    let tree = Tree::with_journal(RECONCILE_ALIASES);
    import_all(&tree, &[&checking]).await;
    let edited = tree.journal_text().replace("Acme Payroll", "Work");
    let tree = Tree::with_journal(&edited);
    let stage_id = stage_text(&tree, &savings).await;
    let same = same_as(&tree, &stage_id).await;
    assert_eq!(same.as_array().map(Vec::len), Some(2), "{same}");
    let (status, result) = commit_with(&tree, &stage_id, &[("same", same.clone())]).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{result}");
    assert_eq!(tree.journal_text(), edited);
    let one = json!([same[0]]);
    let (status, result) = commit_with(&tree, &stage_id, &[("same", one)]).await;
    assert_eq!(status, StatusCode::OK, "{result}");
    assert_eq!([&result["imported"], &result["same"]], [1, 1], "{result}");
    assert_eq!(held_in(&tree, SAVINGS), "200", "{}", tree.journal_text());
    assert_all_there(&tree, &[&savings]).await;
}

/// A person can put the lines of a split in any order.
#[tokio::test]
async fn a_split_whose_lines_were_put_in_another_order_is_joined() {
    let savings = registers(&[("Savings", &into_savings(""))]);
    let checking = registers(&[("Checking", &split_paycheck(""))]);
    let tree = Tree::with_journal(RECONCILE_ALIASES);
    import_all(&tree, &[&checking]).await;
    let text = tree.journal_text();
    let own = text
        .lines()
        .find(|line| line.contains(CHECKING) && line.starts_with(' '));
    let own = format!("{}\n", own.expect("its own line"));
    let edited = format!("{}\n{own}", text.replacen(&own, "", 1).trim_end());
    let tree = Tree::with_journal(&edited);
    import_all(&tree, &[&savings]).await;
    assert_eq!(held_in(&tree, SAVINGS), "100", "{}", tree.journal_text());
    assert_nothing_new(&tree, &[&savings, &checking], false).await;
}

/// A transfer to a name with a slash has another id in each register, and it is
/// there whichever of them was read.
#[tokio::test]
async fn a_transfer_with_a_slash_in_a_name_is_not_missing() {
    let journal =
        format!("commodity $1000.00\nalias Checking = {CHECKING}\nalias Joint A/B = {SAVINGS}\n\n");
    let side = |amount: &str, memo: &str, other: &str| {
        format!("D1/5/26\nT{amount}\nPMoved\nM{memo}\nL[{other}]\n^\n")
    };
    let checking = registers(&[("Checking", &side("-300.00", "out", "Joint A/B"))]);
    let joint = registers(&[("Joint A/B", &side("300.00", "in", "Checking"))]);
    for files in [[&checking, &joint], [&joint, &checking]] {
        let tree = Tree::with_journal(&journal);
        for file in files {
            let stage_id = stage_text(&tree, file).await;
            let shown = preview(&tree, &stage_id).await;
            assert_eq!(shown["arrival"]["missingTotal"], 0, "{shown}");
            let result = commit(&tree, &stage_id).await;
            assert_eq!(result["arrival"]["missingTotal"], 0, "{result}");
        }
        assert_eq!(held_in(&tree, SAVINGS), "300", "{}", tree.journal_text());
        assert_all_there(&tree, &[&checking, &joint]).await;
    }
}

/// A paycheck whose lines for one account an earlier version wrote as one has one
/// transfer only, and its file has changed nothing.
#[tokio::test]
async fn an_entry_an_earlier_version_wrote_as_one_line_is_not_changed() {
    let paycheck = "D1/5/26\nT850.00\nPAcme\nS[Savings]\n$-100.00\nSInterest\n$-50.00\nSSalary\n\
                    $1000.00\n^\n";
    let file = registers(&[("Checking", paycheck)]);
    let aliases = format!("alias Interest = {SAVINGS}\n{RECONCILE_ALIASES}");
    let tree = Tree::with_journal(&aliases);
    import_all(&tree, &[&file]).await;
    let text = tree.journal_text();
    let head = text.lines().find(|line| line.starts_with("2026-"));
    let older = format!(
        "{aliases}{}\n    {CHECKING}  $850.00\n    {SAVINGS}  $150.00\n    income:salary  \
         $-1000.00\n",
        head.expect("the entry")
    );
    assert_all_there(&Tree::with_journal(&older), &[&file]).await;
}

/// A mark that is there stays, whichever of two equal transfers the file says it
/// of.
#[tokio::test]
async fn a_repeated_import_never_changes_the_mark_of_a_joined_transfer() {
    let paycheck = |total: &str, lines: &[&str], mark: &str| {
        paycheck_into_savings(total, lines).replace("PAcme", &format!("C{mark}\nPAcme"))
    };
    for (first, second) in [("X", ""), ("", "X"), ("X", "c"), ("c", "X")] {
        let checking = registers(&[(
            "Checking",
            &[
                paycheck("900.00", &["100.00"], first),
                paycheck("900.00", &["100.00"], second),
            ]
            .concat(),
        )]);
        let savings = registers(&[(
            "Savings",
            &[into_savings(second), into_savings(first)].concat(),
        )]);
        for files in [[&*checking, &*savings], [&*savings, &*checking]] {
            let tree = Tree::with_journal(RECONCILE_ALIASES);
            import_all(&tree, &files).await;
            assert_eq!(held_in(&tree, SAVINGS), "200", "{}", tree.journal_text());
            assert_all_there(&tree, &files).await;
            assert_all_there(&tree, &[files[1], files[0]]).await;
        }
    }
}

/// The class and the payee that one side has are there once it is joined, or
/// `--strict` would refuse the file.
#[tokio::test]
async fn a_joined_transfer_has_the_class_of_both_sides() {
    let checking = registers(&[(
        "Checking",
        &split_paycheck("").replace("S[Savings]", "S[Savings]/House"),
    )]);
    let savings = registers(&[(
        "Savings",
        &into_savings("").replace("L[Checking]", "L[Checking]/Roof, new"),
    )]);
    for files in [[&*checking, &*savings], [&*savings, &*checking]] {
        let tree = Tree::with_journal(RECONCILE_ALIASES);
        for result in import_all(&tree, &files).await {
            assert_eq!(result["arrival"]["missingTotal"], 0, "{result}");
        }
        let text = tree.journal_text();
        for class in ["class: House", "class: Roof new"] {
            assert_eq!(text.matches(class).count(), 1, "{class}\n{text}");
        }
        assert_all_there(&tree, &files).await;
    }
}

/// Books that count how often a folder of theirs is listed, as each reading of a
/// journal does that includes `*.journal`.
#[derive(Debug)]
struct Counting(MemVault, AtomicUsize);

impl Vault for Counting {
    fn root(&self) -> &Path {
        self.0.root()
    }
    fn stat(&self, path: &VaultPath) -> Result<Option<Entry>, VaultError> {
        self.0.stat(path)
    }
    fn list_dir(&self, dir: &VaultPath, cap: Option<usize>) -> Result<Vec<Entry>, VaultError> {
        self.1.fetch_add(1, Ordering::Relaxed);
        self.0.list_dir(dir, cap)
    }
    fn canonicalize(&self, path: &VaultPath) -> Result<VaultPath, VaultError> {
        self.0.canonicalize(path)
    }
    fn read_prefix(&self, path: &VaultPath, max_len: u64) -> Result<Vec<u8>, VaultError> {
        self.0.read_prefix(path, max_len)
    }
    fn read_pinned(
        &self,
        path: &VaultPath,
        cap: Option<u64>,
    ) -> Result<(Vec<u8>, Revision), VaultError> {
        self.0.read_pinned(path, cap)
    }
    fn replace(
        &self,
        path: &VaultPath,
        bytes: &[u8],
        expected: &Revision,
    ) -> Result<Revision, VaultError> {
        self.0.replace(path, bytes, expected)
    }
    fn write_atomic(&self, path: &VaultPath, bytes: &[u8]) -> Result<Revision, VaultError> {
        self.0.write_atomic(path, bytes)
    }
    fn create_new(&self, path: &VaultPath, bytes: &[u8]) -> Result<Revision, VaultError> {
        self.0.create_new(path, bytes)
    }
    fn create_dir_all(&self, path: &VaultPath) -> Result<(), VaultError> {
        self.0.create_dir_all(path)
    }
    fn remove_file(&self, path: &VaultPath) -> Result<(), VaultError> {
        self.0.remove_file(path)
    }
}

/// The journal is read as often for many joined transfers as for two: a read
/// for each is most of a minute in books of thirty thousand entries.
#[tokio::test]
async fn joining_many_transfers_reads_the_journal_as_often_as_joining_two() {
    let mut reads = Vec::new();
    for count in [2, 25] {
        let (mut savings, mut paychecks) = (String::new(), String::new());
        for day in 1..=count {
            savings += &record(
                &format!("1/{day}/26"),
                "100.00",
                "",
                "From checking",
                "[Checking]",
            );
            // Two lines to savings, so an entry is taken out as well.
            savings += &record(
                &format!("1/{day}/26"),
                "50.00",
                "",
                "From checking",
                "[Checking]",
            );
            paychecks += &format!(
                "D1/{day}/26\nT850.00\nPAcme {day}\nS[Savings]\n$-100.00\nS[Savings]\n$-50.00\n\
                 SSalary\n$1000.00\n^\n"
            );
        }
        let main = VaultPath::new("main.journal").expect("a vault path");
        let books = MemVault::new()
            .with_file(
                "main.journal",
                format!("{RECONCILE_ALIASES}include o*.journal\n"),
            )
            .with_file(
                "old.journal",
                "2025-12-01 Shop\n    expenses:food  $1.00\n    assets:cash\n",
            );
        // New entries go after the others.
        let written = VaultPath::new("old.journal").expect("a vault path");
        let vault = Arc::new(Counting(books, AtomicUsize::new(0)));
        let shared: Arc<dyn Vault> = Arc::clone(&vault) as Arc<dyn Vault>;
        let tree = Tree {
            dir: TempDir::new().expect("temp dir"),
            state: AppState::from_vault(shared, main).expect("the books open"),
        };
        let stage_id = stage_text(&tree, &registers(&[("Savings", &savings)])).await;
        commit(&tree, &stage_id).await;
        let stage_id = stage_text(&tree, &registers(&[("Checking", &paychecks)])).await;
        let before = vault.1.load(Ordering::Relaxed);
        let result = commit(&tree, &stage_id).await;
        reads.push(vault.1.load(Ordering::Relaxed) - before);
        assert_eq!(result["imported"], count, "{result}");
        let (bytes, _) = vault
            .read_pinned(&written, None)
            .expect("the journal reads");
        let text = String::from_utf8(bytes).expect("text");
        // All of them were joined.
        assert_eq!(text.matches("\n2026-").count(), count, "{text}");
    }
    assert!(reads[0] > 0, "{reads:?}");
    assert_eq!(reads[0], reads[1]);
}

/// A currency whose sign Ledgeline doesn't know, and that has been spent in
/// another.
#[tokio::test]
async fn a_currency_with_a_cost_is_still_the_journals_money() {
    let books = "2025-12-01 Shop\n    expenses:food  R20.00\n    assets:bank:checking  R-20.00\n\n\
        2025-12-02 Dollars\n    assets:bank:checking  R-180.00 @@ $10.00\n    \
        assets:usd  $10.00\n\n";
    let aliases = RECONCILE_ALIASES.replace("commodity $1000.00\n", "");
    let tree = Tree::with_journal(&format!("{aliases}{books}"));
    let checking = registers(&[("Checking", &record("1/5/26", "-7.00", "", "Market", "Food"))]);
    import_all(&tree, &[&checking]).await;
    let text = tree.journal_text();
    assert!(text.contains("assets:bank:checking  R-7.00"), "{text}");
}

/// Numbers that are the same each time for one seed.
struct Random(u64);

impl Random {
    fn below(&mut self, limit: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 % limit as u64).expect("small")
    }

    fn one_in(&mut self, count: usize) -> bool {
        self.below(count) == 0
    }
}

/// What the export calls each account of the random books, and the journal's.
/// Two are one account there, and one is under another.
const RANDOM_ACCOUNTS: [(&str, &str); 7] = [
    ("Checking", CHECKING),
    ("Old Checking", CHECKING),
    ("Savings", SAVINGS),
    ("Bank", "assets:bank"),
    ("Card", "liabilities:card"),
    ("Broker", "assets:broker"),
    // A `/` ends the name of a category, and is part of an account's.
    ("Joint A/B", "assets:joint"),
];

const RANDOM_PAYEES: [&str; 5] = ["Moved", "Moved", "Acme Payroll", "Shop", ""];

/// `date`, or some days after it when that `can_be`.
fn later(random: &mut Random, date: &str, can_be: bool) -> String {
    if !can_be || random.one_in(2) {
        return date.to_string();
    }
    let day: Option<usize> = date.split('/').nth(1).and_then(|day| day.parse().ok());
    format!("1/{}/26", day.expect("a day") + 1 + random.below(9))
}

/// Books of three accounts, as each one's register has them.
struct RandomBooks {
    accounts: [(&'static str, &'static str); 3],
    records: [String; 3],
    /// A person dates lines as they go. Otherwise there are balance checks, and
    /// those can't stand for it.
    dates: bool,
    /// Money can take some days, so the two sides of a transfer have other dates.
    late: bool,
    /// Every transfer has both its sides.
    whole: bool,
    /// What each account comes to.
    totals: [i64; 3],
}

impl RandomBooks {
    /// Few days, amounts and payees, so that much of it is alike.
    fn of(random: &mut Random, whole: Option<bool>) -> Self {
        let mut left = RANDOM_ACCOUNTS.to_vec();
        let mut books = Self {
            accounts: std::array::from_fn(|_| left.remove(random.below(left.len()))),
            records: Default::default(),
            dates: random.one_in(2),
            late: random.one_in(3),
            whole: whole.unwrap_or_else(|| !random.one_in(3)),
            totals: [0; 3],
        };
        let noted = random.one_in(2);
        if random.one_in(4) {
            let own = random.below(3);
            if books.accounts[own].0 != "Broker" {
                let name = format!("[{}]", books.accounts[own].0);
                books.records[own] += &record("1/1/26", "50", "", "Opening Balance", &name);
                books.totals[own] += 50;
            }
        }
        for _ in 0..=random.below(5) {
            books.add(random, noted);
        }
        books
    }

    /// Reconciled, cleared or neither.
    fn mark(&self, random: &mut Random) -> &'static str {
        match random.below(6) {
            0 | 1 if !self.dates => "X",
            2 => "*",
            _ => "",
        }
    }

    fn add(&mut self, random: &mut Random, noted: bool) {
        let date = format!("1/{}/26", 5 + random.below(2));
        let own = random.below(3);
        let amount = |random: &mut Random| {
            let amount = 50 * (1 + random.below(3) as i64);
            if random.one_in(3) { -amount } else { amount }
        };
        let mark = self.mark(random);
        let other = (own + 1 + random.below(2)) % 3;
        let name = self.accounts[other].0;
        let is_broker = self.accounts[own].0 == "Broker";
        let moved = amount(random);
        match random.below(if is_broker { 3 } else { 5 }) {
            0 if is_broker => {
                let paid = moved.abs();
                let (what, paid) = match random.below(3) {
                    0 => (format!("NSellX\nYACME\nI10.00\nQ{}\n", paid / 10), paid),
                    1 => (format!("NBuyX\nYACME\nI10.00\nQ{}\n", paid / 10), -paid),
                    _ => ("NDivX\nYACME\n".to_string(), paid),
                };
                let total = paid.abs();
                self.records[own] +=
                    &format!("D{date}\n{what}T{total}.00\nL[{name}]\n${total}.00\n^\n");
                self.receive(random, own, other, &date, paid, true);
            }
            0 => {
                // Now and then twice in one day, or to somewhere with no register.
                let to = if random.one_in(4) {
                    "[Elsewhere]"
                } else {
                    "Food"
                };
                for _ in 0..=random.below(2) {
                    self.records[own] += &record(&date, &moved.to_string(), mark, "Shop", to);
                    self.totals[own] += moved;
                }
            }
            1 | 2 => {
                let is_one = self.write_plain(random, own, other, &date, -moved, true);
                self.totals[own] -= moved;
                self.receive(random, own, other, &date, moved, !is_one);
            }
            _ => {
                let lines: Vec<(usize, i64)> = (0..=random.below(3))
                    .map(|_| ((own + 1 + random.below(2)) % 3, amount(random)))
                    .collect();
                let moved = lines.iter().map(|(_, amount)| amount).sum::<i64>();
                // All of a paycheck can go elsewhere.
                let salary = if moved > 0 && random.one_in(4) {
                    moved
                } else {
                    1000
                };
                let total = salary - moved;
                let class = if random.one_in(4) { "/Lake" } else { "" };
                let payee = RANDOM_PAYEES[random.below(RANDOM_PAYEES.len())];
                let text: String = lines
                    .iter()
                    .enumerate()
                    .map(|(at, (to, amount))| {
                        let note = if noted {
                            format!("Epart {at}\n")
                        } else {
                            String::new()
                        };
                        let name = self.accounts[*to].0;
                        format!("S[{name}]{class}\n{note}${}.00\n", -amount)
                    })
                    .collect();
                self.records[own] += &format!(
                    "D{date}\nT{total}.00\nC{mark}\nP{payee}\n{text}SSalary\n${salary}.00\n^\n"
                );
                self.totals[own] += total;
                for (to, amount) in lines {
                    self.receive(random, own, to, &date, amount, true);
                }
            }
        }
    }

    /// `amount` comes to `to`, whose register says so, mostly.
    fn receive(
        &mut self,
        random: &mut Random,
        from: usize,
        to: usize,
        date: &str,
        amount: i64,
        may_split: bool,
    ) {
        self.totals[to] += amount;
        let date = &later(random, date, self.late);
        if self.whole || !random.one_in(4) {
            self.write_plain(random, to, from, date, amount, may_split);
        }
    }

    /// Write one side of a transfer. It can be a split of one line, and says so,
    /// when the other side isn't.
    fn write_plain(
        &mut self,
        random: &mut Random,
        own: usize,
        other: usize,
        date: &str,
        amount: i64,
        may_split: bool,
    ) -> bool {
        let mark = self.mark(random);
        let other = self.accounts[other].0;
        if self.accounts[own].0 == "Broker" {
            let (what, amount) = (if amount < 0 { "XOut" } else { "XIn" }, amount.abs());
            self.records[own] +=
                &format!("D{date}\nN{what}\nT{amount}.00\nL[{other}]\n${amount}.00\n^\n");
            return false;
        }
        let payee = RANDOM_PAYEES[random.below(RANDOM_PAYEES.len())];
        let number = match random.one_in(4) {
            true => format!("N{}\n", 1001 + random.below(3)),
            false => String::new(),
        };
        let is_split = may_split && random.one_in(3);
        let to = match is_split {
            true => format!("S[{other}]\n${amount}.00\n"),
            false => format!("L[{other}]\n"),
        };
        self.records[own] += &format!("D{date}\nT{amount}.00\nC{mark}\n{number}P{payee}\n{to}^\n");
        is_split
    }

    fn file(&self, accounts: &[usize]) -> String {
        let accounts = accounts.iter().filter(|at| !self.records[**at].is_empty());
        accounts
            .map(|&at| match self.accounts[at].0 {
                "Broker" => broker(&self.records[at]),
                name => registers(&[(name, &self.records[at])]),
            })
            .collect()
    }

    /// What each account comes to. Two that are one in the journal have one total.
    fn all_totals(&self) -> [i64; 3] {
        self.accounts.map(|(_, account)| {
            let same = (0..3).filter(|at| self.accounts[*at].1 == account);
            same.map(|at| self.totals[at]).sum()
        })
    }

    fn held_in(&self, tree: &Tree) -> [i64; 3] {
        self.accounts
            .map(|(_, account)| held_in(tree, account).parse().expect("whole dollars"))
    }
}

/// Give one of `tree`'s lines a date of its own, as a person would.
fn with_a_date(tree: Tree, random: &mut Random) -> Tree {
    let text = tree.journal_text();
    let plain = |line: &&str| line.starts_with("    ") && line.contains('$') && !line.contains(';');
    let lines = text.lines().filter(plain).count();
    if lines == 0 {
        return tree;
    }
    let at = random.below(lines);
    let mut seen = 0;
    let dated: String = text
        .lines()
        .map(|line| {
            seen += usize::from(plain(&line));
            match plain(&line) && seen == at + 1 {
                true => format!("{line}  ; date:2026-01-08\n"),
                false => format!("{line}\n"),
            }
        })
        .collect();
    Tree::with_journal(&dated)
}

/// Import `file`, and return what each transfer that is listed for the person
/// adds if it is one that the journal had: to its account, and to the other.
async fn import_and_list(tree: &Tree, file: &str) -> Vec<[(String, i64); 2]> {
    let stage_id = stage_text(tree, file).await;
    let uri = format!("/api/import/qb-journal/{stage_id}/similar");
    let (_, list) = with_json(tree, "POST", &uri, json!({})).await;
    let before = sound(tree);
    commit(tree, &stage_id).await;
    let journal = sound(tree);
    let pairs = list["entries"].as_array().expect("a list").iter();
    pairs
        .map(|pair| {
            assert_eq!(
                pair["same"],
                json!(["transfer"]),
                "nothing is typed: {pair}"
            );
            let text = |field: &str| pair[field].as_str().expect("text").to_string();
            let (id, account) = (text("id"), text("account"));
            let amount = text("amount").replace('$', "");
            let amount: i64 = amount.trim_end_matches(".00").parse().expect("dollars");
            let index = pair["existing"]["index"].as_u64().expect("an index");
            let was = &before.transactions[usize::try_from(index).expect("small") - 1];
            // One of the two is only the transfer, and says who the other is.
            let is_plain = |txn: &&ledgeline_core::model::Transaction| {
                let mut lines = txn.postings.iter().map(|line| line.account.0.as_str());
                txn.postings.len() == 2
                    && lines.all(|line| RANDOM_ACCOUNTS.iter().any(|(_, account)| *account == line))
            };
            let has_id = |txn: &&ledgeline_core::model::Transaction| {
                ledgeline_core::reimport::ids_of(txn, "id").contains(&id.as_str())
            };
            let new = journal.transactions.iter().filter(has_id);
            // Or else a split, which starts with its own register's line.
            let entry = new
                .clone()
                .chain([was])
                .find(is_plain)
                .or(new.clone().next())
                .unwrap_or_else(|| panic!("not there: {pair}\n{file}\n{}", tree.journal_text()));
            let mut others = entry.postings.iter().map(|line| &line.account.0);
            let other = others.find(|other| **other != account).unwrap_or(&account);
            [(account.clone(), amount), (other.clone(), -amount)]
        })
        .collect()
}

impl RandomBooks {
    /// Whether two accounts each have a record with more to it than a transfer to the
    /// other.
    fn has_splits_both_ways(&self) -> bool {
        let has_one = |from: usize, to: usize| {
            let to = self.accounts[to].0;
            let is_split = |record: &str| {
                let is_trade = ["NBuyX", "NSellX", "NDivX"]
                    .iter()
                    .any(|a| record.contains(a));
                record.contains(&format!("S[{to}]"))
                    || (is_trade && record.contains(&format!("L[{to}]")))
            };
            self.records[from].split("^\n").any(is_split)
        };
        [(0, 1), (0, 2), (1, 2)]
            .iter()
            .any(|&(a, b)| has_one(a, b) && has_one(b, a))
    }
}

/// Whether some of `listed` add up to `extra`, in each account.
fn is_explained(books: &RandomBooks, extra: [i64; 3], listed: &[[(String, i64); 2]]) -> bool {
    assert!(listed.len() < 16, "too many to try");
    (0..1_u32 << listed.len()).any(|chosen| {
        let chosen = listed
            .iter()
            .enumerate()
            .filter(|(at, _)| chosen & (1 << at) != 0);
        let effects: Vec<&(String, i64)> = chosen.flat_map(|(_, pair)| pair).collect();
        let sums = books.accounts.map(|(_, account)| {
            let of = effects.iter().filter(|(other, _)| other == account);
            of.map(|(_, amount)| amount).sum::<i64>()
        });
        sums == extra
    })
}

/// What `tree` has in `account` and `account:part`, in the entries with a line there
/// from the `first` day to the `last`.
fn held_between(tree: &Tree, account: &str, first: &str, last: &str) -> f64 {
    let journal = sound(tree);
    let part = format!("{account}:part");
    let entries = journal.transactions.iter().map(|txn| {
        let lines = txn.postings.iter();
        let lines = lines.filter(|line| line.account.0 == account || line.account.0 == part);
        let lines: Vec<_> = lines.collect();
        let is_then = lines.iter().any(|line| {
            let date = line.date.as_deref().unwrap_or(&txn.date);
            (first..=last).contains(&date)
        });
        let amounts = lines.iter().flat_map(|line| &line.amounts);
        let amounts = amounts.filter(|_| is_then);
        amounts.map(|a| a.quantity.floating_point()).sum::<f64>()
    });
    entries.sum()
}

/// Where an account of `tree` doesn't have what the lines of its register in `file`,
/// which was imported, add up to, the import says so. What is dated before those or
/// after them is of a time the file says nothing about.
async fn assert_differences_are_said(tree: &Tree, file: &str) {
    let shown = preview(tree, &stage_text(tree, file).await).await;
    for sum in shown["arrival"]["balances"].as_array().expect("sums") {
        let names = sum["names"].as_array().expect("names");
        let registers = file.split("!Account\nN").filter(|register| {
            let name = register.lines().next();
            names.iter().any(|known| known.as_str() == name)
        });
        let lines: Vec<&str> = registers.flat_map(str::lines).collect();
        let days = lines.iter().filter_map(|line| line.strip_prefix('D'));
        let days: Vec<String> = days
            .map(|day| {
                let mut parts = day
                    .split('/')
                    .map(|part| part.parse::<u32>().expect("a day"));
                let [month, day, year] = std::array::from_fn(|_| parts.next().expect("a part"));
                format!("{}-{month:02}-{day:02}", 2000 + year % 100)
            })
            .collect();
        let (first, last) = (days.iter().min(), days.iter().max());
        let (first, last) = first.zip(last).expect("a record");
        let totals = lines
            .iter()
            .filter_map(|line| line.strip_prefix('T')?.parse::<f64>().ok());
        let total = format!("{:.2}", totals.sum::<f64>());
        let account = sum["account"].as_str().expect("an account");
        let held = |account: &str| held_in(tree, account).parse::<f64>().expect("dollars");
        let held = held(account) + held(&format!("{account}:part"));
        let then = held_between(tree, account, first, last);
        assert!(
            [held, then]
                .map(|held| format!("{held:.2}"))
                .contains(&total)
                || sum["difference"] != Value::Null,
            "{held} and {total}, but {sum}\n{file}\n{}",
            tree.journal_text()
        );
    }
}

/// Import one file of random books, whose transfers have both sides, on any days.
/// Each account comes to what its registers add up to, and the import says so. Two
/// halves that come late on one day, each of a split, are taken for each other, as all
/// that is of one day is. Then the splits' lines are left, and that is said.
async fn books_in_one_file(seed: u64) {
    let mut random = Random(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let books = RandomBooks::of(&mut random, Some(true));
    let tree = Tree::with_journal(&journal_for(&books));
    let file = books.file(&[0, 1, 2]);
    let result = commit(&tree, &stage_text(&tree, &file).await).await;
    let said = || format!("seed {seed}\n{file}\n{}", tree.journal_text());
    let sums = result["arrival"]["balances"].as_array().expect("sums");
    let totals = books.held_in(&tree).into_iter().zip(books.all_totals());
    for ((held, total), (_, account)) in totals.zip(books.accounts) {
        assert!(held == total || books.late, "{account}: {}", said());
        for sum in sums.iter().filter(|sum| sum["account"] == account) {
            let is_same = sum["difference"] == Value::Null;
            assert_eq!(held == total, is_same, "{sum}\n{}", said());
        }
    }
    assert_all_there(&tree, &[&file]).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 6)]
async fn one_file_comes_to_what_its_registers_do() {
    for_seeds("LEDGELINE_FILE", FILE_RUNS, books_in_one_file).await;
}

/// Set `LEDGELINE_FILE_RUNS` for more: 3000 take a minute.
const FILE_RUNS: u64 = 60;

/// Run `one` for as many seeds as the variable `{name}_RUNS` says, or `usual`, from
/// the one that `{name}_FIRST` says on.
async fn for_seeds<F: Future<Output = ()> + Send + 'static>(
    name: &str,
    usual: u64,
    one: impl Fn(u64) -> F,
) {
    let number = |name: String, usual: u64| {
        let number = std::env::var(name).ok();
        number.map_or(usual, |number| number.parse().expect("a number"))
    };
    let first = number(format!("{name}_FIRST"), 1);
    let mut seeds = first..first + number(format!("{name}_RUNS"), usual);
    let mut running = tokio::task::JoinSet::new();
    loop {
        while running.len() < 6
            && let Some(seed) = seeds.next()
        {
            let run = tokio::spawn(one(seed));
            running.spawn(async move { (seed, run.await) });
        }
        let Some(done) = running.join_next().await else {
            break;
        };
        let (seed, done) = done.expect("a result");
        assert!(done.is_ok(), "seed {seed} fails");
    }
}

/// A journal with a name for each of `books`' accounts.
fn journal_for(books: &RandomBooks) -> String {
    let names = books.accounts;
    let names = names.map(|(name, account)| format!("alias {name} = {account}\n"));
    format!(
        "commodity $1000.00\nalias Salary = income:salary\nalias Food = expenses:food\n\
         alias Investment Income = income:investments\nalias Elsewhere = assets:elsewhere\n\
         alias Equity:Opening Balances = equity:opening\n{}\n",
        names.concat()
    )
}

/// Import the books of `seed` in every order.
async fn books_from_every_order(seed: u64) {
    let mut random = Random(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let books = RandomBooks::of(&mut random, None);
    let journal = journal_for(&books);
    let whole = books.file(&[0, 1, 2]);
    let once = Tree::with_journal(&journal);
    import_all(&once, &[&whole]).await;
    let wanted = books.held_in(&once);
    // Two that are one account in the journal have one total there.
    let is_one =
        |at: usize| (0..3).filter(move |&other| books.accounts[other].1 == books.accounts[at].1);
    let is_shared = (0..3).any(|at| is_one(at).count() > 1);
    // What one file can take for another transfer is in `books_in_one_file`.
    if books.whole && wanted != books.all_totals() {
        let said = || format!("seed {seed}\n{whole}\n{}", once.journal_text());
        assert!(books.late, "{}", said());
        for at in (0..3).filter(|_| !is_shared) {
            if !books.records[at].is_empty() && books.accounts[at].0 != "Broker" {
                assert_differences_are_said(&once, &books.file(&[at])).await;
            }
        }
    }
    for order in [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ] {
        let files = order.map(|at| books.file(&[at]));
        let mut files: Vec<&str> = files
            .iter()
            .map(String::as_str)
            .filter(|f| !f.is_empty())
            .collect();
        let mut tree = Tree::with_journal(&journal);
        let mut listed = Vec::new();
        // Now and then someone exports all of it after an account or two.
        let all = books.file(&order);
        if random.one_in(3) {
            files.insert(1 + random.below(files.len()), &all);
        }
        for (at, file) in files.iter().enumerate() {
            listed.extend(import_and_list(&tree, file).await);
            // One that was imported has nothing new, whatever came after it. In a
            // shared account a transfer can be there twice, and then one file can
            // have a mark for both.
            let earlier = files[random.below(at + 1)];
            if is_shared {
                assert_eq!(new_in(&tree, earlier).await, 0, "seed {seed}: {earlier}");
            } else {
                assert_all_there(&tree, &[earlier]).await;
            }
            if books.dates && random.one_in(2) {
                tree = with_a_date(tree, &mut random);
            }
        }
        // Where nobody changed anything, every account is one in the journal and no
        // side is missing, each transfer is known for what it is.
        assert!(
            books.dates || books.late || is_shared || !books.whole || listed.is_empty(),
            "seed {seed} {order:?}: {listed:?}"
        );
        let held = books.held_in(&tree);
        let extra = std::array::from_fn(|at| held[at] - wanted[at]);
        // Two halves of other days, in two files, can each go with something else than
        // the other. Then the accounts themselves say so. A person who gives a line
        // another day can put it outside those of the file, and an account that is two
        // of the export's has more than one register says.
        for at in (0..3).filter(|_| !books.dates && !is_shared) {
            let has_register = !books.records[at].is_empty();
            if books.whole && has_register && books.accounts[at].0 != "Broker" {
                assert_differences_are_said(&tree, &books.file(&[at])).await;
            }
        }
        if !books.late && !is_explained(&books, extra, &listed) {
            // In one file, two splits of a day get a half each of a plain transfer between
            // them. From two files that stays one, and the accounts say what is left.
            assert!(
                books.has_splits_both_ways(),
                "seed {seed} {order:?}: {extra:?} too much, and {listed:?} listed\n{files:#?}\n{}\n{}",
                once.journal_text(),
                tree.journal_text()
            );
            for at in (0..3).filter(|_| !is_shared) {
                if !books.records[at].is_empty() && books.accounts[at].0 != "Broker" {
                    assert_differences_are_said(&tree, &books.file(&[at])).await;
                }
            }
        }
        // All of it again, in one file.
        import_and_list(&tree, &all).await;
        assert_eq!(
            books.held_in(&tree),
            held,
            "seed {seed} {order:?}\n{}",
            tree.journal_text()
        );
        for file in files.iter().chain([&all.as_str()]) {
            if is_shared {
                assert_eq!(new_in(&tree, file).await, 0, "seed {seed}: {file}");
            } else {
                assert_all_there(&tree, &[file]).await;
            }
        }
    }
}

/// A file per account, in any order, comes to what one file of them all does. If
/// it doesn't, the person was shown the transfers that are there twice.
#[tokio::test(flavor = "multi_thread", worker_threads = 6)]
async fn a_file_per_account_comes_to_what_one_file_does() {
    for_seeds("LEDGELINE_JOIN", JOIN_RUNS, books_from_every_order).await;
}

/// Set `LEDGELINE_JOIN_RUNS` for more: 3000 take six minutes. They start with the
/// seed `LEDGELINE_JOIN_FIRST`.
const JOIN_RUNS: u64 = 25;

/// Entries typed by hand, or that other transfers are, aren't the other side.
#[tokio::test]
async fn only_what_an_import_wrote_is_the_other_side_of_a_transfer() {
    let typed = "2026-01-05 Pay\n    assets:bank:checking  $900.00\n    \
        assets:bank:savings  $100.00\n    income:salary  $-1000.00\n";
    let tree = Tree::with_journal(&format!("{RECONCILE_ALIASES}{typed}"));
    let savings = registers(&[("Savings", &into_savings(""))]);
    let results = import_all(&tree, &[&savings]).await;
    assert_eq!(results[0]["imported"], 1, "{results:?}");
}

// ---------------------------------------------------------------------------

/// The statement had the old amount, and the file doesn't say the new one is on
/// it.
#[tokio::test]
async fn a_line_an_update_changes_is_off_the_statement_it_was_on() {
    let tree = Tree::with_journal(RECONCILE_ALIASES);
    let file = |amount: &str, mark: &str| {
        registers(&[(
            "Checking",
            &[
                record("1/5/26", "100.00", "X", "Paycheck", "Salary"),
                record("1/6/26", amount, mark, "Refund", "Food"),
            ]
            .concat(),
        )])
    };
    import_all(&tree, &[&file("5.00", "X")]).await;
    let text = tree.journal_text();
    assert!(text.contains("statement:105.00"), "{text}");
    // The same entry, with another amount in the journal than in the file.
    std::fs::write(
        tree.dir.path().join("main.journal"),
        text.replace("$5.00", "$15.00")
            .replace("$-5.00", "$-15.00")
            .replace("105.00", "115.00"),
    )
    .expect("written");
    let tree = Tree::with_journal(&tree.journal_text());
    let stage_id = stage_text(&tree, &file("5.00", "")).await;
    let body = json!({"stageId": stage_id, "updateChanged": true});
    let (status, result) = with_json(&tree, "POST", "/api/import/qb-journal/commit", body).await;
    assert_eq!(status, StatusCode::OK, "{result}");
    assert_eq!(result["updated"], 1, "{result}");
    let text = tree.journal_text();
    assert!(
        text.contains("assets:bank:checking  $5.00  ; outstanding:2026-01-06"),
        "{text}"
    );
    assert_eq!(
        result["reconciledNotes"],
        json!([
            "1 line is no longer marked reconciled: the file has another amount for it. \
             It is in Jan 6, 2026 Refund."
        ]),
        "{result}"
    );
    sound(&tree);
}

/// Books with two transfers to savings that a file wrote, and `more`.
async fn with_two_transfers(more: &str) -> Tree {
    let savings: String = ["100.00", "50.00"]
        .map(|amount| record("1/5/26", amount, "", "From checking", "[Checking]"))
        .concat();
    let tree = Tree::with_journal(&format!("{RECONCILE_ALIASES}{CLOSED_AT_500}"));
    import_all(&tree, &[&registers(&[("Savings", &savings)])]).await;
    Tree::with_journal(&format!("{}\n{more}", tree.journal_text()))
}

/// The paycheck that both of those are in: it is written over one, and the
/// other goes.
fn paycheck_of_both(more: &str) -> String {
    let paycheck = paycheck_into_savings("850.00", &["100.00", "50.00"]);
    registers(&[("Checking", &format!("{paycheck}{more}"))])
}

fn closed_savings(statement: &str, asserted: &str) -> String {
    closed_at("2026-01-31", statement, asserted).replace("checking", "savings")
}

/// What a split is written over was on a statement, and stays on it.
#[tokio::test]
async fn transfers_a_split_replaces_stay_on_a_persons_statement() {
    let tree = with_two_transfers(&closed_savings("150.00", "= $150.00")).await;
    let result = commit(&tree, &stage_text(&tree, &paycheck_of_both("")).await).await;
    assert_eq!(result["reconciledNotes"], json!([]), "{result}");
    sound(&tree);
    let text = tree.journal_text();
    assert_eq!(text.matches("2026-01-05").count(), 1, "{text}");
    assert!(!text.contains("outstanding:"), "{text}");
    assert!(
        text.contains("statement:150.00\n    assets:bank:savings  $0.00 = $150.00\n"),
        "{text}"
    );

    // One had not been on it, and still isn't.
    let waiting = with_two_transfers(&closed_savings("100.00", "= $150.00")).await;
    let text = waiting.journal_text();
    let text = text.replacen("$50.00\n", "$50.00  ; outstanding:2026-01-31\n", 1);
    assert!(text.contains("outstanding:"), "{text}");
    let tree = Tree::with_journal(&text);
    sound(&tree);
    commit(&tree, &stage_text(&tree, &paycheck_of_both("")).await).await;
    sound(&tree);
    let text = tree.journal_text();
    assert_eq!(text.matches("outstanding:2026-01-31").count(), 1, "{text}");
    assert_eq!(text.matches("2026-01-05").count(), 1, "{text}");
}

/// Nothing of an import that replaces one entry, takes out another and adds a
/// third is kept when it is asked about.
#[tokio::test]
async fn an_import_that_joins_and_adds_is_all_or_nothing() {
    let late = record("1/7/26", "-20.00", "", "Late", "Food");
    let tree = with_two_transfers(&closed_at("2026-01-31", "350.00", "= $350.00")).await;
    sound(&tree);
    let before = tree.journal_text();
    let mut request = json!({"stageId": stage_text(&tree, &paycheck_of_both(&late)).await});
    let uri = "/api/import/qb-journal/commit";
    let (status, question) = with_json(&tree, "POST", uri, request.clone()).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{question}");
    assert_eq!(tree.journal_text(), before);

    request["intoReconciled"] = json!(true);
    let (status, result) = with_json(&tree, "POST", uri, request).await;
    assert_eq!(status, StatusCode::OK, "{result}");
    hledger_accepts(&tree);
    let text = tree.journal_text();
    assert_eq!(text.matches("2026-01-05").count(), 1, "{text}");
    // 500 + 850 - 20. Neither the paycheck nor the late one is on the statement.
    assert!(
        text.contains("statement:350.00\n    assets:bank:checking  $0.00 = $1330.00\n"),
        "{text}"
    );
    assert_eq!(text.matches("outstanding:2026-01-31").count(), 2, "{text}");
}

/// The line that is named is where it is now, whatever the import would take
/// out above it.
#[tokio::test]
async fn an_import_that_joins_says_which_balance_is_in_the_way() {
    for balance in [
        "2026-01-31 Month end\n    assets:bank:checking    = $350.00\n",
        "2026-01-31 Month end\n    assets:bank:checking  $0.00  = $350.00\n",
    ] {
        let tree = with_two_transfers(balance).await;
        let before = tree.journal_text();
        let request = json!({"stageId": stage_text(&tree, &paycheck_of_both("")).await});
        let uri = "/api/import/qb-journal/commit";
        let (status, said) = with_json(&tree, "POST", uri, request).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{said}");
        let line = before.lines().position(|line| line.contains("= $350"));
        let line = line.expect("there") + 1;
        let expected = format!(
            "Your journal says assets:bank:checking holds $350.00 on Jan 31, 2026, and with \
             these entries it would hold $1350.00, so nothing was imported. Correct or remove \
             that balance (the amount after = in main.journal, line {line})"
        );
        assert!(said.to_string().contains(&expected), "{said}");
        assert_eq!(tree.journal_text(), before);
    }
}

/// Joining changes nothing in savings, so a balance there isn't in the way.
#[tokio::test]
async fn an_import_that_joins_keeps_a_balance_with_no_amount() {
    let books = "2026-01-31 Month end\n    assets:bank:savings    = $150.00\n";
    let tree = with_two_transfers(books).await;
    commit(&tree, &stage_text(&tree, &paycheck_of_both("")).await).await;
    sound(&tree);
    let text = tree.journal_text();
    assert_eq!(text.matches("2026-01-05").count(), 1, "{text}");
    assert!(text.contains(books), "{text}");
}
