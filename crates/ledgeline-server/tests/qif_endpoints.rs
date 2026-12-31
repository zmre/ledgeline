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
            let comments: String = txn.postings.iter().map(|p| p.comment.as_str()).collect();
            (
                txn.description.as_str(),
                category.account.0.as_str(),
                comments.trim_end().to_string(),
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

/// Ask hledger, when the environment says it is there.
fn hledger_accepts(tree: &Tree) {
    if std::env::var_os("LEDGELINE_HLEDGER_IMPORT_CHECK").is_some() {
        let output = std::process::Command::new("hledger")
            .args(["--no-conf", "-f"])
            .arg(tree.dir.path().join("main.journal"))
            .arg("check")
            .output()
            .expect("hledger runs");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{stderr}\n{}", tree.journal_text());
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
    let problems = json!([
        {
            "line": 11,
            "account": "Checking",
            "text": "T-41.10\nPHardware\nLHome",
            "reason": "no date",
        },
        {
            "line": 15,
            "account": "Checking",
            "text": "D13/32/19\nT-12\nPBookshop\nLFood",
            "reason": "\"13/32/19\" isn't a date",
        },
        {
            "line": 21,
            "account": "Checking",
            "text": "D1/14/26\nT1O.00\nPKiosk\nLFood",
            "reason": "\"1O.00\" isn't an amount",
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
    for entry in [
        // Both sides cleared.
        "2026-01-01 * Opening Balance  ; id: qif-1e30fb4bfdffb358\n\
         \x20   assets:bank:checking  $1000\n\
         \x20   equity:opening        $-1000\n",
        "2026-01-13 * Harbor Cafe  ; id: qif-e8493871fc7c78bf\n\
         \x20   assets:bank:checking  $-5  ; Lunch / with Ann\n\
         \x20   expenses:food         $5  ; class: Ann, class: Lake\n",
        "2026-01-14 Corner Shop  ; id: qif-72d92ecd680a7e67\n\
         \x20   assets:bank:checking    $-6\n\
         \x20   expenses:uncategorized  $6\n",
        "2026-01-15 Rent share  ; id: qif-9b28475f27611c2d\n\
         \x20   assets:bank:checking  $-20  ; Half\n\
         \x20   assets:old            $20\n",
        "2026-01-16 Adjustment  ; id: qif-e7e199d0357de6be\n\
         \x20   assets:bank:checking  $-7\n\
         \x20   equity:adjustments    $7\n",
        // Only one side is, so the mark is on its line.
        "2026-01-20 (12) To savings  ; id: qif-42d7a0da2a5cea0f\n\
         \x20   * assets:bank:checking  $-50  ; Roof\n\
         \x20   assets:bank:savings     $50  ; Roof fund / No. 88\n",
        // Two lines to savings: one is reconciled there, the other is unknown.
        "2026-01-21 * Monthly  ; id: qif-fc9e12428a099514\n\
         \x20   assets:bank:checking  $-100\n\
         \x20   expenses:food         $40\n\
         \x20   assets:bank:savings   $30\n\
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
    assert!(text.contains("$-20  ; Half"), "{text}");
    assert!(text.contains("2026-01-14 * Corner"), "{text}");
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
