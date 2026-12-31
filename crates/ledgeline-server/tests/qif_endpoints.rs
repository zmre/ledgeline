//! QIF uploads through `POST /api/import/stage` and the whole-book routes
//! `/api/import/qb-journal/*`: the same stage, preview,
//! mapping and commit the QuickBooks Journal import uses, with the source
//! reported as QIF.
//!
//! Hermetic: nothing here shells out to hledger.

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
    let (status, result) = with_json(
        &tree,
        "POST",
        "/api/import/qb-journal/commit",
        json!({"stageId": stage_id, "updateChanged": true}),
    )
    .await;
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
         the entries are marked and no balance check is added. This adds entries from before Jan \
         12, 2026, so the balance an earlier import wrote for that day is corrected to include \
         them."
    );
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
            "This adds entries from before Jan 31, 2026, when you last reconciled this account. \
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
    let before = tree.journal_text();
    for file in files {
        let stage_id = stage_text(tree, file).await;
        let shown = preview(tree, &stage_id).await;
        assert_eq!(shown["idMatches"]["new"], 0, "{shown}\n{before}");
        assert_eq!(
            shown["idMatches"]["conflicting"],
            json!([]),
            "{shown}\n{before}"
        );
        assert_eq!(shown["similar"], 0, "{shown}");
        let body = json!({"stageId": stage_id, "updateChanged": true});
        let (status, said) = with_json(tree, "POST", "/api/import/qb-journal/commit", body).await;
        assert_eq!(status, StatusCode::OK, "{said}");
        assert_eq!(tree.journal_text(), before);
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

    // Two transfers that are one line of the split are as reconciled as they were.
    let twice = registers(&[(
        "Checking",
        "D1/5/26\nT800.00\nPAcme Payroll\nS[Savings]\n$-100.00\nS[Savings]\n$-100.00\nSSalary\n\
         $1000.00\n^\n",
    )]);
    let both = registers(&[("Savings", &into_savings("X").repeat(2))]);
    let tree = Tree::with_journal(RECONCILE_ALIASES);
    import_all(&tree, &[&both, &twice]).await;
    let text = tree.journal_text();
    assert!(text.contains("$200.00\n"), "{text}");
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

/// A file per account, in any order, comes to what one file of them all does.
#[tokio::test]
async fn a_file_per_account_comes_to_what_one_file_does() {
    const NAMES: [&str; 3] = ["Checking", "Savings", "Broker"];
    let journal = format!("alias Broker = assets:broker\n{RECONCILE_ALIASES}");
    let mut seed = 7_u32;
    let mut random = move |below: u32| {
        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        (seed >> 16) % below
    };
    for run in 0..JOIN_RUNS {
        let mut records = [String::new(), String::new(), String::new()];
        for _ in 0..=random(4) {
            let day = 5 + random(2);
            let amount = 50 * (1 + random(2));
            let from = random(3) as usize;
            let to = (from + 1 + random(2) as usize) % 3;
            let third = 3 - from - to;
            let mark = if random(2) == 0 { "X" } else { "" };
            let (at, other) = (NAMES[from], NAMES[to]);
            let split = match random(3) {
                0 => format!("L[{other}]\n"),
                1 => format!("S[{other}]\n$-{amount}\nSFood\n$-5\n"),
                _ => format!("S[{other}]\n$-{amount}\nS[{}]\n$-50\n", NAMES[third]),
            };
            let total = match split.matches('S').count() - split.matches("[S").count() {
                0 => amount,
                _ if split.contains("Food") => amount + 5,
                _ => amount + 50,
            };
            records[from] += &format!("D1/{day}/26\nT-{total}\nC{mark}\nP{at} pays\n{split}^\n");
            // The other side is missing now and then.
            if random(5) > 0 {
                records[to] += &record(
                    &format!("1/{day}/26"),
                    &amount.to_string(),
                    mark,
                    "Arrives",
                    &format!("[{at}]"),
                );
            }
            if split.contains("$-50\n") && split.matches("$-").count() == 2 && random(5) > 0 {
                records[third] += &record(
                    &format!("1/{day}/26"),
                    "50",
                    mark,
                    "Arrives",
                    &format!("[{at}]"),
                );
            }
        }
        let parts: Vec<(&str, &str)> = NAMES
            .into_iter()
            .zip(records.iter().map(String::as_str))
            .filter(|(_, records)| !records.is_empty())
            .collect();
        let accounts = [
            "assets:bank:checking",
            "assets:bank:savings",
            "assets:broker",
        ];
        let whole = registers(&parts);
        let once = Tree::with_journal(&journal);
        import_all(&once, &[&whole]).await;
        let files: Vec<String> = parts.iter().map(|part| registers(&[*part])).collect();
        let mut files: Vec<&str> = files.iter().map(String::as_str).collect();
        let turn = random(3) as usize % files.len();
        files.rotate_left(turn);
        if random(2) == 0 {
            files.reverse();
        }
        let tree = Tree::with_journal(&journal);
        import_all(&tree, &files).await;
        for account in accounts {
            assert_eq!(
                held_in(&tree, account),
                held_in(&once, account),
                "{run} {account}\n{}\n{}\n{files:#?}",
                once.journal_text(),
                tree.journal_text()
            );
        }
        assert_all_there(&tree, &files).await;
    }
}

const JOIN_RUNS: usize = 30;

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
