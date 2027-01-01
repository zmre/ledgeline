//! The `/api/import/qb-journal/*` HTTP surface, plus the
//! QuickBooks Journal branch of `POST /api/import/stage`.
//!
//! Hermetic throughout: nothing here shells out to hledger (this pipeline
//! never does — see `qb_journal_api`'s module docs), so every test in this
//! file runs in a plain `cargo test`. The `LEDGELINE_HLEDGER_QBJOURNAL_CHECK`
//! opt-in suite that proves the *written* journal is one `hledger check`/
//! `hledger print` accept lives in `qb_journal_hledger_check.rs`.

mod common;

use axum::body::Body;
use axum::http::{HeaderName, Request, StatusCode, header};
use common::fixtures_dir;
use http_body_util::BodyExt;
use ledgeline::{AccessToken, AppState, Security, router_with_security, router_with_state};
use serde_json::{Value, json};
use std::path::PathBuf;
use tempfile::TempDir;
use tower::ServiceExt;

/// The upload header carrying the dropped file's name.
const FILENAME: &str = "x-ledgeline-filename";

/// A throwaway journal directory plus the [`AppState`] bound to it.
struct Tree {
    dir: TempDir,
    state: AppState,
}

/// The opening balance every scratch journal starts from, so it is a valid,
/// balanced journal before any import touches it.
const OPENING: &str = "2026-01-01 opening balances\n\
                       \x20   assets:bank:checking   $1000.00\n\
                       \x20   equity:opening\n";

/// A scratch journal for `ledgeline-export.xlsx`'s recognition entry (plan
/// 37): its accounts are declared with their types and `kpi:` roles, and every
/// QuickBooks account the export names is aliased to one of them. Classified
/// by the DECLARATIONS: `income:subs` is revenue and `liabilities:unearned`
/// deferred revenue though neither name says so, and `costs` is an expense.
const CUSTOMER_TARGET: &str = "account income:subs  ; type: R\n\
     account revenue:salary  ; type: R\n\
     account liabilities:unearned  ; type: L, kpi: deferred-revenue\n\
     account liabilities:visa  ; type: L\n\
     account assets:bank:checking  ; type: C\n\
     account assets:invest  ; type: A\n\
     account costs  ; type: X\n\
     account equity:opening  ; type: E\n\
     alias revenue:subscriptions = income:subs\n\
     alias income:salary = revenue:salary\n\
     alias liabilities:deferred-revenue = liabilities:unearned\n\
     alias liabilities:card = liabilities:visa\n\
     alias assets:checking = assets:bank:checking\n\
     alias assets:brokerage = assets:invest\n\
     alias expenses = costs\n\
     2026-01-01 opening balances\n\
     \x20   assets:bank:checking   $1000.00\n\
     \x20   equity:opening\n";

impl Tree {
    fn bare() -> Self {
        common::use_built_workbook_worker();
        let dir = TempDir::new().expect("temp dir");
        std::fs::write(dir.path().join("main.journal"), OPENING).expect("write journal");
        let state = AppState::from_journal_path(dir.path().join("main.journal"))
            .expect("the scratch journal opens");
        Self { dir, state }
    }

    fn with_journal(text: &str) -> Self {
        common::use_built_workbook_worker();
        let dir = TempDir::new().expect("temp dir");
        std::fs::write(dir.path().join("main.journal"), text).expect("write journal");
        let state = AppState::from_journal_path(dir.path().join("main.journal"))
            .expect("the scratch journal opens");
        Self { dir, state }
    }

    fn router(&self) -> axum::Router {
        router_with_state(self.state.clone())
    }

    fn journal_text(&self) -> String {
        std::fs::read_to_string(self.dir.path().join("main.journal")).expect("journal readable")
    }
}

fn qb_fixture(name: &str) -> Vec<u8> {
    let path: PathBuf = fixtures_dir().join("import/qb-journal").join(name);
    std::fs::read(&path).unwrap_or_else(|error| panic!("fixture {name} should read: {error}"))
}

// ---------------------------------------------------------------------------
// HTTP helpers (mirrors import_endpoints.rs's own, which cannot be shared
// across an integration test binary boundary)
// ---------------------------------------------------------------------------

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

fn json_or_text(body: &str) -> Value {
    serde_json::from_str(body).unwrap_or_else(|_| Value::String(body.to_string()))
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

async fn upload(tree: &Tree, name: &str, bytes: Vec<u8>) -> (StatusCode, Value) {
    let request = Request::builder()
        .method("POST")
        .uri("/api/import/stage")
        .header(HeaderName::from_static(FILENAME), name)
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .body(Body::from(bytes))
        .expect("request builds");
    let (status, text) = send(tree.router(), request).await;
    (status, json_or_text(&text))
}

/// Stage `fixture` and return its `stageId`.
async fn staged(tree: &Tree, fixture: &str) -> String {
    let (status, body) = upload(tree, fixture, qb_fixture(fixture)).await;
    assert_eq!(status, StatusCode::OK, "{fixture}: {body}");
    body["stageId"]
        .as_str()
        .unwrap_or_else(|| panic!("{fixture}: no stageId in {body}"))
        .to_string()
}

/// Add a plain alias mapping every account `preview` reports as unmapped to a
/// synthetic `assets:qb:N` account, through the *existing* alias-editing
/// route (`PUT /api/aliases/{*journalId}`) — the "narrow alias
/// exception" reuses this path rather than growing a second one.
async fn map_every_unmapped_account(tree: &Tree, stage_id: &str) {
    let (status, preview) = get(tree, &format!("/api/import/qb-journal/{stage_id}")).await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    let unmapped: Vec<String> = preview["unmappedAccounts"]
        .as_array()
        .expect("unmappedAccounts array")
        .iter()
        .map(|value| value.as_str().expect("string").to_string())
        .collect();
    if unmapped.is_empty() {
        return;
    }

    let (status, aliases) = get(tree, "/api/aliases").await;
    assert_eq!(status, StatusCode::OK, "{aliases}");
    let root = &aliases["files"][0];
    let journal_id = root["journalId"].as_str().expect("journalId");
    let revision = root["revision"].as_str().expect("revision");

    let edits: Vec<Value> = unmapped
        .iter()
        .enumerate()
        .map(|(index, account)| {
            json!({
                "kind": "append",
                "pattern": account,
                "replacement": format!("assets:qb:{index}"),
                "regex": false,
            })
        })
        .collect();
    let (status, response) = put(
        tree,
        &format!("/api/aliases/{journal_id}"),
        json!({ "revision": revision, "edits": edits }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{response}");
}

// ===========================================================================
// The token guard
// ===========================================================================

#[tokio::test]
async fn every_qb_journal_route_requires_the_token() {
    const PORT: u16 = 5099;
    const HOST: &str = "127.0.0.1:5099";
    let tree = Tree::bare();
    let token = AccessToken::parse("integration-test-token").expect("well-formed token");

    let probe = |method: &'static str, uri: String, auth: Option<&'static str>| {
        let state = tree.state.clone();
        let security = Security::local(token.clone(), PORT);
        async move {
            let mut builder = Request::builder()
                .method(method)
                .uri(uri)
                .header(HeaderName::from_static("host"), HOST);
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
        (
            "GET",
            "/api/import/qb-journal/0123456789abcdef0123456789abcdef".to_string(),
        ),
        ("POST", "/api/import/qb-journal/commit".to_string()),
        ("POST", "/api/import/qb-journal/declare".to_string()),
        (
            "POST",
            "/api/import/qb-journal/0123456789abcdef0123456789abcdef/account-list".to_string(),
        ),
        (
            "DELETE",
            "/api/import/qb-journal/0123456789abcdef0123456789abcdef/account-list".to_string(),
        ),
        (
            "PUT",
            "/api/import/qb-journal/0123456789abcdef0123456789abcdef".to_string(),
        ),
        (
            "POST",
            "/api/import/qb-journal/0123456789abcdef0123456789abcdef/preview".to_string(),
        ),
        (
            "POST",
            "/api/import/qb-journal/0123456789abcdef0123456789abcdef/entries".to_string(),
        ),
        (
            "GET",
            "/api/import/qb-journal/0123456789abcdef0123456789abcdef/examples?name=x".to_string(),
        ),
        (
            "GET",
            "/api/import/qb-journal/0123456789abcdef0123456789abcdef/problems".to_string(),
        ),
    ] {
        assert_eq!(
            probe(method, uri.clone(), None).await,
            StatusCode::UNAUTHORIZED,
            "{method} {uri} without a token must be 401"
        );
        assert_eq!(
            probe(method, uri.clone(), Some("Bearer wrong-token-entirely")).await,
            StatusCode::UNAUTHORIZED,
            "{method} {uri} with a wrong token must be 401"
        );
        assert_ne!(
            probe(method, uri.clone(), Some("Bearer integration-test-token")).await,
            StatusCode::UNAUTHORIZED,
            "{method} {uri} with the token must get past the guard"
        );
    }
}

// ===========================================================================
// stage — detection and refusal
// ===========================================================================

#[tokio::test]
async fn a_quickbooks_journal_upload_is_detected_and_diverted() {
    let tree = Tree::bare();
    let (status, body) = upload(&tree, "simple.xlsx", qb_fixture("simple.xlsx")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["format"], "quickbooks-journal");
    assert!(body["stageId"].as_str().is_some_and(|id| !id.is_empty()));
    // The ordinary CSV/candidate machinery has nothing to say about this
    // upload: it never ran.
    assert_eq!(body["candidates"], json!([]));
}

#[tokio::test]
async fn an_ordinary_csv_still_takes_the_csv_path() {
    let tree = Tree::bare();
    let csv = b"Date,Description,Amount\n2026-01-05,GROCERY STORE,-54.20\n".to_vec();
    let (status, body) = upload(&tree, "bank.csv", csv).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["format"], "csv");
}

#[tokio::test]
async fn a_damaged_export_is_refused_by_name_rather_than_staged() {
    let tree = Tree::bare();
    let (status, body) = upload(
        &tree,
        "mismatched-total.xlsx",
        qb_fixture("mismatched-total.xlsx"),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let message = body.as_str().unwrap_or_default();
    assert!(
        message.contains("sums to") && message.contains("total row says"),
        "{message}"
    );
}

// ===========================================================================
// preview
// ===========================================================================

#[tokio::test]
async fn preview_of_an_unknown_stage_is_a_404() {
    let tree = Tree::bare();
    let (status, body) = get(
        &tree,
        "/api/import/qb-journal/0123456789abcdef0123456789abcdef",
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
}

#[tokio::test]
async fn preview_reports_every_account_unmapped_with_no_aliases_declared() {
    let tree = Tree::bare();
    let id = staged(&tree, "simple.xlsx").await;
    let (status, preview) = get(&tree, &format!("/api/import/qb-journal/{id}")).await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    assert_eq!(preview["transactionCount"], 2);
    assert_eq!(preview["postingCount"], 4);
    assert_eq!(preview["idMatches"], Value::Null);
    let unmapped: Vec<&str> = preview["unmappedAccounts"]
        .as_array()
        .expect("array")
        .iter()
        .map(|v| v.as_str().expect("string"))
        .collect();
    assert!(unmapped.contains(&"Riverbank BUSINESS CHECKING (0002)"));
    assert!(unmapped.contains(&"3000 Member Equity"));
    assert!(unmapped.contains(&"2005 Northbank Credit Card"));
    assert!(
        unmapped.contains(&"6000 Sales and Marketing:6001 Sales & Marketing Tools"),
        "{unmapped:?}"
    );
}

#[tokio::test]
async fn preview_reports_id_matches_once_every_account_is_mapped() {
    let tree = Tree::bare();
    let id = staged(&tree, "simple.xlsx").await;
    map_every_unmapped_account(&tree, &id).await;

    let (status, preview) = get(&tree, &format!("/api/import/qb-journal/{id}")).await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    assert_eq!(preview["unmappedAccounts"], json!([]));
    assert_eq!(preview["idMatches"]["new"], 2);
    assert_eq!(preview["idMatches"]["unchanged"], 0);
    assert_eq!(preview["idMatches"]["conflictingTotal"], 0);
}

// ===========================================================================
// commit — refusal
// ===========================================================================

#[tokio::test]
async fn commit_refuses_and_names_every_unmapped_account() {
    let tree = Tree::bare();
    let id = staged(&tree, "simple.xlsx").await;
    let before = tree.journal_text();

    let (status, body) = post(
        &tree,
        "/api/import/qb-journal/commit",
        json!({ "stageId": id }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let message = body.as_str().unwrap_or_default();
    assert!(
        message.contains("Riverbank BUSINESS CHECKING (0002)"),
        "{message}"
    );
    assert!(message.contains("3000 Member Equity"), "{message}");
    assert_eq!(tree.journal_text(), before, "nothing was written");
}

#[tokio::test]
async fn commit_of_an_unknown_stage_is_a_404() {
    let tree = Tree::bare();
    let (status, body) = post(
        &tree,
        "/api/import/qb-journal/commit",
        json!({ "stageId": "0123456789abcdef0123456789abcdef" }),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
}

// ===========================================================================
// commit — write, dedup, conflict
// ===========================================================================

#[tokio::test]
async fn commit_writes_every_transaction_tagged_with_its_quickbooks_id() {
    let tree = Tree::bare();
    let id = staged(&tree, "simple.xlsx").await;
    map_every_unmapped_account(&tree, &id).await;

    let (status, body) = post(
        &tree,
        "/api/import/qb-journal/commit",
        json!({ "stageId": id }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["imported"], 2);
    assert_eq!(body["idMatches"]["new"], 2);

    let text = tree.journal_text();
    assert!(text.contains("id: 441"), "{text}");
    assert!(text.contains("id: 33"), "{text}");
    // The deposit's own sign check, carried all the way to the written file.
    assert!(text.contains("74999.71"), "{text}");
    // The scratch journal writes `$1000.00` in its opening balance but never
    // declares a `D` directive, which is the ordinary shape of a real
    // journal. An import that only consults `default_commodity` would write
    // these amounts with NO commodity symbol at all.
    assert!(
        text.contains("$74999.71") || text.contains("74999.71 $"),
        "an amount imported into a $-denominated journal must keep the $ sign: {text}"
    );
}

/// QuickBooks says nothing about reconciling, but its entries can be from before
/// a day the user reconciled here.
#[tokio::test]
async fn entries_from_before_a_reconciled_day_leave_its_statement_as_it_was() {
    let tree = Tree::with_journal(&format!(
        "{OPENING}\n2035-12-31 * Statement balance  ; assert:, reconciled:2035-12-31, \
         statement:0.00\n    assets:qb:0  $0.00 = $0.00\n"
    ));
    let id = staged(&tree, "simple.xlsx").await;
    map_every_unmapped_account(&tree, &id).await;
    let (status, preview) = get(&tree, &format!("/api/import/qb-journal/{id}")).await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    assert_eq!(
        preview["reconciled"][0]["corrects"], "2035-12-31",
        "{preview}"
    );
    let commit = json!({ "stageId": id });
    let (status, body) = post(&tree, "/api/import/qb-journal/commit", commit).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let text = tree.journal_text();
    let journal = ledgeline_core::parse_journal(&text, "main.journal").expect("parses");
    let failing = ledgeline_core::assertions::check_balance_assertions(&journal).expect("adds up");
    assert_eq!(failing, [], "{text}");
    assert!(text.contains("outstanding:2035-12-31"), "{text}");
    assert!(text.contains("statement:0.00\n"), "{text}");
    assert!(!text.contains("= $0.00"), "{text}");
}

/// Reported against a real, much larger export: a payee name containing a
/// `;` reached `JournalEditor::add_transaction`'s round-trip guard as an
/// unnamed `EditError::RoundTripMismatch`, because `parse::split_comment` is
/// a plain `line.find(';')` and silently truncates a written description at
/// the first one. The commit must succeed, with the semicolon replaced
/// rather than the transaction refused.
#[tokio::test]
async fn a_semicolon_in_a_payee_name_is_replaced_rather_than_refused() {
    let tree = Tree::bare();
    let id = staged(&tree, "semicolon-in-payee.xlsx").await;
    map_every_unmapped_account(&tree, &id).await;

    let (status, body) = post(
        &tree,
        "/api/import/qb-journal/commit",
        json!({ "stageId": id }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["imported"], 1, "{body}");

    let text = tree.journal_text();
    assert!(text.contains("id: 8801"), "{text}");
    assert!(
        text.contains("Smith, Jones LLP"),
        "the semicolon is replaced, not dropped, and the rest of the name survives: {text}"
    );
    assert!(
        !text.contains("Smith; Jones LLP"),
        "the raw semicolon must never reach the written file: {text}"
    );
}

/// Reported against a real export: group `913`, a payroll Journal Entry
/// QuickBooks split across eight rows touching only four distinct accounts,
/// two of the repeats at `$0.00`. Merging removes both the visual repetition
/// and the "more than one zero-amount posting" fragility a downstream
/// hledger-based formatter turned into an outright `hledger check` failure
/// on the reporter's real file (blanking an explicit `0.00` down to an
/// elided amount, twice in the same transaction).
#[tokio::test]
async fn repeated_same_account_postings_merge_and_the_zero_rows_disappear() {
    let tree = Tree::bare();
    let id = staged(&tree, "repeated-account.xlsx").await;
    map_every_unmapped_account(&tree, &id).await;

    let (status, body) = post(
        &tree,
        "/api/import/qb-journal/commit",
        json!({ "stageId": id }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["imported"], 1, "{body}");

    let text = tree.journal_text();
    assert!(text.contains("id: 913"), "{text}");
    // Every repeated account collapses to exactly one POSTING line —
    // `map_every_unmapped_account` names the first-seen unmapped accounts
    // `assets:qb:0`.. in order: the checking account, then Wages & Salaries,
    // Benefits, Payroll Tax. Matched with its posting indentation so the
    // count is not also picking up the `alias … = assets:qb:N` declaration
    // line the same string legitimately appears on once.
    assert_eq!(
        text.matches("    assets:qb:1").count(),
        1,
        "Wages & Salaries (two rows) merges to one posting: {text}"
    );
    assert_eq!(
        text.matches("    assets:qb:2").count(),
        1,
        "Benefits (three rows, one of them $0.00) merges to one posting: {text}"
    );
    assert_eq!(
        text.matches("    assets:qb:3").count(),
        1,
        "Payroll Tax (two rows, one of them $0.00) merges to one posting: {text}"
    );
    // The merged sums land in the file, ungrouped, matching how every other
    // written amount in this pipeline renders.
    assert!(
        text.contains("28003.82"),
        "Wages & Salaries: 27099.39 + 904.43: {text}"
    );
    assert!(
        text.contains("6221.53"),
        "Benefits: 6087.02 + 0.00 + 134.51: {text}"
    );
    assert!(
        text.contains("2167.95"),
        "Payroll Tax: 2167.95 + 0.00, unchanged by the merge: {text}"
    );
    // No explicit zero-amount posting survives — every zero row's account had
    // a nonzero sibling to merge into. This is the property that matters:
    // nothing here is one stray external reformat away from hledger's
    // "more than one real posting with no amount" refusal. Matched as
    // "$0.00" (the exact shape a zero POSTING renders as in this
    // $-denominated journal), not bare "0.00" — the scratch journal's own
    // opening balance is `$1000.00`, which contains "0.00" as a harmless
    // substring of a wholly unrelated, nonzero amount.
    assert!(
        !text.contains("$0.00"),
        "the merge must absorb every zero row, leaving none behind: {text}"
    );
}

/// The "re-downloading is safe" property: a WIDER export that re-contains an already-imported transaction
/// alongside a new one commits only the new one, with no duplication.
///
/// `overlap.xlsx` carries group `441` byte-for-byte identical to the one
/// `simple.xlsx` also carries under that id, and group `6`, an id neither
/// `simple.xlsx` nor `default-columns.xlsx` ever uses.
#[tokio::test]
async fn a_wider_re_download_imports_only_the_new_group_and_leaves_the_overlap_alone() {
    let tree = Tree::bare();
    let id = staged(&tree, "simple.xlsx").await;
    map_every_unmapped_account(&tree, &id).await;
    let (status, first) = post(
        &tree,
        "/api/import/qb-journal/commit",
        json!({ "stageId": id }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{first}");
    assert_eq!(first["imported"], 2);

    let wider = staged(&tree, "overlap.xlsx").await;
    map_every_unmapped_account(&tree, &wider).await;
    let (status, second) = post(
        &tree,
        "/api/import/qb-journal/commit",
        json!({ "stageId": wider }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{second}");
    assert_eq!(second["imported"], 1, "only group 6 is new: {second}");
    assert_eq!(second["idMatches"]["new"], 1);
    assert_eq!(second["idMatches"]["unchanged"], 1);
    assert_eq!(second["idMatches"]["conflictingTotal"], 0);

    let text = tree.journal_text();
    assert!(text.contains("id: 6"), "{text}");
    assert_eq!(
        text.matches("id: 441").count(),
        1,
        "the overlapping group must appear exactly once, not duplicated: {text}"
    );
}

/// A bank's reference number can be all digits, as a Trans # is, but it is
/// longer.
#[tokio::test]
async fn an_entry_with_a_banks_digits_for_its_id_can_be_the_same() {
    let tree = Tree::bare();
    let id = staged(&tree, "simple.xlsx").await;
    map_every_unmapped_account(&tree, &id).await;
    let commit = json!({ "stageId": id });
    let (status, body) = post(&tree, "/api/import/qb-journal/commit", commit).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let imported = tree.journal_text();

    let similar = async |before: &str| {
        let text = imported.replace("id: ", &format!("id: {before}"));
        let tree = Tree::with_journal(&text);
        let id = staged(&tree, "simple.xlsx").await;
        let (status, preview) = get(&tree, &format!("/api/import/qb-journal/{id}")).await;
        assert_eq!(status, StatusCode::OK, "{preview}");
        assert_eq!(preview["idMatches"]["new"], 2, "{preview}\n{text}");
        preview["similar"].clone()
    };
    assert_eq!(similar("20260105000").await, 2);
    // Another Trans #, so another transaction.
    assert_eq!(similar("9").await, 0);
}

#[tokio::test]
async fn a_second_commit_of_the_same_export_imports_nothing_new() {
    let tree = Tree::bare();
    let id = staged(&tree, "simple.xlsx").await;
    map_every_unmapped_account(&tree, &id).await;

    let (status, first) = post(
        &tree,
        "/api/import/qb-journal/commit",
        json!({ "stageId": id }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{first}");
    let after_first = tree.journal_text();

    // The same stage, committed again — the "re-downloading is safe" property.
    let (status, second) = post(
        &tree,
        "/api/import/qb-journal/commit",
        json!({ "stageId": id }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{second}");
    assert_eq!(second["imported"], 0);
    assert_eq!(second["idMatches"]["new"], 0);
    assert_eq!(second["idMatches"]["unchanged"], 2);
    assert_eq!(
        tree.journal_text(),
        after_first,
        "a re-commit of an unchanged export must not touch the file"
    );
}

#[tokio::test]
async fn a_hand_edited_transaction_is_reported_conflicting_and_never_overwritten() {
    let tree = Tree::bare();
    let id = staged(&tree, "simple.xlsx").await;
    map_every_unmapped_account(&tree, &id).await;

    let (status, first) = post(
        &tree,
        "/api/import/qb-journal/commit",
        json!({ "stageId": id }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{first}");

    // Hand-edit the deposit's amount directly in the file, simulating a user
    // correction made after the import landed.
    let edited = tree.journal_text().replace("74999.71", "70000.00");
    assert_ne!(edited, tree.journal_text(), "the replacement must have hit");
    std::fs::write(tree.dir.path().join("main.journal"), &edited).expect("hand-edit");
    // The editor's own external-change guard would otherwise refuse the next
    // write as stale; re-bind it to the file exactly as the desktop's
    // File→Open action (and the live-reload watcher) would.
    tree.state
        .rebind_editor(tree.dir.path().join("main.journal"))
        .expect("rebind after the external edit");

    let (status, second) = post(
        &tree,
        "/api/import/qb-journal/commit",
        json!({ "stageId": id }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{second}");
    assert_eq!(second["imported"], 0, "a conflict must never be written");
    assert_eq!(second["idMatches"]["unchanged"], 1);
    assert_eq!(second["idMatches"]["conflictingTotal"], 1);
    assert_eq!(second["idMatches"]["conflicting"][0]["id"], "441");

    assert!(
        tree.journal_text().contains("70000.00"),
        "the hand-edit must survive the commit"
    );
    assert!(
        !tree.journal_text().contains("74999.71"),
        "the conflicting row must not have been silently restored either"
    );
}

/// Under `--auto`, the posting a rule adds is not in the file, so what was
/// imported before is still unchanged.
#[tokio::test]
async fn an_imported_transaction_is_unchanged_with_a_rule_applied_to_it() {
    let tree = Tree::bare();
    let id = staged(&tree, "simple.xlsx").await;
    map_every_unmapped_account(&tree, &id).await;
    let commit = || {
        post(
            &tree,
            "/api/import/qb-journal/commit",
            json!({ "stageId": id }),
        )
    };
    let (status, first) = commit().await;
    assert_eq!(status, StatusCode::OK, "{first}");

    std::fs::write(
        tree.dir.path().join("main.journal"),
        format!("{}\n= desc:.\n    (budget:all)  *1\n", tree.journal_text()),
    )
    .expect("add a rule");
    std::fs::write(tree.dir.path().join("hledger.conf"), "--auto\n").expect("conf");
    tree.state
        .rebind_editor(tree.dir.path().join("main.journal"))
        .expect("rebind after the external edit");
    let (_, rules) = get(&tree, "/api/auto-rules").await;
    assert_ne!(rules["rules"][0]["generated"], 0, "the rule fires: {rules}");

    let (status, preview) = get(&tree, &format!("/api/import/qb-journal/{id}")).await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    let (status, second) = commit().await;
    assert_eq!(status, StatusCode::OK, "{second}");
    for answer in [preview, second] {
        assert_eq!(answer["idMatches"]["unchanged"], 2, "{answer}");
        assert_eq!(answer["idMatches"]["conflictingTotal"], 0, "{answer}");
    }
}

/// The opt-in half of the policy above: with `updateChanged`, a transaction
/// QuickBooks now shows differently is replaced in place with the export's
/// version. Its status and header comment are not something QuickBooks
/// exports, so they survive the replacement.
#[tokio::test]
async fn update_changed_replaces_a_changed_transaction_and_keeps_its_status_and_note() {
    let tree = Tree::bare();
    let id = staged(&tree, "simple.xlsx").await;
    map_every_unmapped_account(&tree, &id).await;

    let (status, first) = post(
        &tree,
        "/api/import/qb-journal/commit",
        json!({ "stageId": id }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{first}");

    // The journal's copy differs from the export (an older amount), and was
    // since marked cleared with a note beside its id.
    let edited = tree.journal_text().replace("74999.71", "70000.00").replace(
        "Ridgeline Partners, LP  ; id: 441",
        "* Ridgeline Partners, LP  ; id: 441, checked",
    );
    assert!(edited.contains("; id: 441, checked"), "{edited}");
    std::fs::write(tree.dir.path().join("main.journal"), &edited).expect("hand-edit");
    tree.state
        .rebind_editor(tree.dir.path().join("main.journal"))
        .expect("rebind after the external edit");

    let (status, second) = post(
        &tree,
        "/api/import/qb-journal/commit",
        json!({ "stageId": id, "updateChanged": true }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{second}");
    assert_eq!(second["imported"], 0);
    assert_eq!(second["updated"], 1, "{second}");
    assert_eq!(second["idMatches"]["conflictingTotal"], 1);

    let text = tree.journal_text();
    assert!(
        text.contains("74999.71"),
        "the export's amount is back: {text}"
    );
    assert!(!text.contains("70000.00"), "{text}");
    assert!(
        text.contains("* Ridgeline Partners, LP  ; id: 441, checked"),
        "status and note survive: {text}"
    );
    assert_eq!(
        text.matches("id: 441").count(),
        1,
        "replaced, not duplicated"
    );

    // Only the status now differs, which an update keeps, so a second run
    // has nothing to replace.
    let (status, third) = post(
        &tree,
        "/api/import/qb-journal/commit",
        json!({ "stageId": id, "updateChanged": true }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{third}");
    assert_eq!(third["updated"], 0, "{third}");
    assert_eq!(tree.journal_text(), text);
}

/// Import `simple.xlsx`, then hand-edit both of its transactions so each
/// conflicts with the export: the deposit (`441`) and the card charge (`33`).
async fn two_conflicts(tree: &Tree) -> String {
    let id = staged(tree, "simple.xlsx").await;
    map_every_unmapped_account(tree, &id).await;
    let (status, first) = post(
        tree,
        "/api/import/qb-journal/commit",
        json!({ "stageId": id }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{first}");
    let edited = tree
        .journal_text()
        .replace("74999.71", "70000.00")
        .replace("79.99", "80.00");
    assert!(edited.contains("80.00"), "{edited}");
    std::fs::write(tree.dir.path().join("main.journal"), &edited).expect("hand-edit");
    tree.state
        .rebind_editor(tree.dir.path().join("main.journal"))
        .expect("rebind after the external edit");
    id
}

/// Each conflict names the journal transaction it disagrees with, so the
/// panel can list it as a row, show it whole, and open it.
#[tokio::test]
async fn a_conflict_carries_the_journal_transactions_index_date_and_description() {
    let tree = Tree::bare();
    let id = two_conflicts(&tree).await;

    let (status, preview) = get(&tree, &format!("/api/import/qb-journal/{id}")).await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    let conflicts = preview["idMatches"]["conflicting"]
        .as_array()
        .expect("conflicting array");
    assert_eq!(conflicts.len(), 2, "{preview}");
    let deposit = conflicts
        .iter()
        .find(|conflict| conflict["id"] == "441")
        .expect("441 conflicts");
    assert!(
        deposit["index"].as_u64().is_some_and(|index| index > 1),
        "{deposit}"
    );
    assert_eq!(
        deposit["description"], "Ridgeline Partners, LP",
        "{deposit}"
    );
    assert!(
        deposit["date"]
            .as_str()
            .is_some_and(|date| date.len() == 10),
        "{deposit}"
    );
    assert_eq!(deposit["updatable"], true, "{deposit}");

    // The index is the one the journal holds the id on.
    let (status, txn) = get(&tree, &format!("/api/transactions/{}", deposit["index"])).await;
    assert_eq!(status, StatusCode::OK, "{txn}");
    assert!(txn.to_string().contains("441"), "{txn}");
}

/// The per-row choice: only the ids named in `updateIds` are replaced, and
/// the result says which.
#[tokio::test]
async fn update_ids_replaces_only_the_named_conflicts() {
    let tree = Tree::bare();
    let id = two_conflicts(&tree).await;

    let (status, body) = post(
        &tree,
        "/api/import/qb-journal/commit",
        json!({ "stageId": id, "updateIds": ["441"] }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["updated"], 1, "{body}");
    assert_eq!(body["updatedIds"], json!(["441"]), "{body}");
    let text = tree.journal_text();
    assert!(
        text.contains("74999.71"),
        "the chosen row took the export's: {text}"
    );
    assert!(
        text.contains("80.00"),
        "the other kept the hand-edit: {text}"
    );
    assert!(!text.contains("79.99"), "{text}");
}

#[tokio::test]
async fn an_empty_update_ids_replaces_nothing() {
    let tree = Tree::bare();
    let id = two_conflicts(&tree).await;
    let before = tree.journal_text();
    let (status, body) = post(
        &tree,
        "/api/import/qb-journal/commit",
        json!({ "stageId": id, "updateIds": [] }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["updated"], 0, "{body}");
    assert_eq!(body["updatedIds"], json!([]), "{body}");
    assert_eq!(tree.journal_text(), before);
}

#[tokio::test]
async fn update_ids_and_update_changed_together_are_refused() {
    let tree = Tree::bare();
    let id = two_conflicts(&tree).await;
    let before = tree.journal_text();
    let (status, body) = post(
        &tree,
        "/api/import/qb-journal/commit",
        json!({ "stageId": id, "updateChanged": true, "updateIds": ["441"] }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(body.to_string().contains("not both"), "{body}");
    assert_eq!(tree.journal_text(), before, "nothing written");
}

#[tokio::test]
async fn update_ids_naming_an_id_outside_the_export_is_refused() {
    let tree = Tree::bare();
    let id = two_conflicts(&tree).await;
    let before = tree.journal_text();
    let (status, body) = post(
        &tree,
        "/api/import/qb-journal/commit",
        json!({ "stageId": id, "updateIds": ["441", "9999"] }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(body.to_string().contains("9999"), "{body}");
    assert_eq!(tree.journal_text(), before, "nothing written");
}

/// A choice made on a preview the journal has since moved past: the id is
/// in the export but no longer differs, so the commit asks for a fresh
/// preview rather than guessing.
#[tokio::test]
async fn update_ids_naming_a_row_that_no_longer_conflicts_is_a_stale_conflict() {
    let tree = Tree::bare();
    let id = staged(&tree, "simple.xlsx").await;
    map_every_unmapped_account(&tree, &id).await;
    let (status, first) = post(
        &tree,
        "/api/import/qb-journal/commit",
        json!({ "stageId": id }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{first}");
    let (status, body) = post(
        &tree,
        "/api/import/qb-journal/commit",
        json!({ "stageId": id, "updateIds": ["441"] }),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
}

/// A conflict an update would not change (only the cleared status differs,
/// which a replacement keeps) is reported as not updatable.
#[tokio::test]
async fn a_status_only_difference_is_not_updatable() {
    let tree = Tree::bare();
    let id = staged(&tree, "simple.xlsx").await;
    map_every_unmapped_account(&tree, &id).await;
    let (status, first) = post(
        &tree,
        "/api/import/qb-journal/commit",
        json!({ "stageId": id }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{first}");
    let edited = tree.journal_text().replace(
        "Ridgeline Partners, LP  ; id: 441",
        "* Ridgeline Partners, LP  ; id: 441",
    );
    std::fs::write(tree.dir.path().join("main.journal"), &edited).expect("hand-edit");
    tree.state
        .rebind_editor(tree.dir.path().join("main.journal"))
        .expect("rebind after the external edit");

    let (status, preview) = get(&tree, &format!("/api/import/qb-journal/{id}")).await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    assert_eq!(preview["idMatches"]["conflictingTotal"], 1, "{preview}");
    assert_eq!(
        preview["idMatches"]["conflicting"][0]["updatable"], false,
        "{preview}"
    );
}

#[tokio::test]
async fn update_changed_defaults_to_off() {
    let tree = Tree::bare();
    let id = staged(&tree, "simple.xlsx").await;
    map_every_unmapped_account(&tree, &id).await;
    let (status, first) = post(
        &tree,
        "/api/import/qb-journal/commit",
        json!({ "stageId": id }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{first}");
    assert_eq!(first["updated"], 0);
}

// ===========================================================================
// ordering
// ===========================================================================

#[tokio::test]
async fn commit_reports_ordering_for_the_file_it_wrote_into() {
    let tree = Tree::bare();
    let id = staged(&tree, "simple.xlsx").await;
    map_every_unmapped_account(&tree, &id).await;

    let (status, body) = post(
        &tree,
        "/api/import/qb-journal/commit",
        json!({ "stageId": id }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["ordering"]["inOrder"], true);
    let files = body["ordering"]["files"].as_array().expect("files array");
    assert_eq!(files.len(), 1, "only main.journal was touched");
    assert_eq!(files[0]["journalId"], "main.journal");
    assert_eq!(body["ordering"]["sorted"], 0);
}

/// With `autoSortJournal` on, a file the import wrote into ends up in date
/// order even when it was out of order before: the date-ordered placement
/// alone cannot fix that.
#[tokio::test]
async fn with_auto_sort_the_touched_file_ends_up_in_date_order() {
    common::use_built_workbook_worker();
    let dir = TempDir::new().expect("temp dir");
    std::fs::write(
        dir.path().join("main.journal"),
        format!(
            "{OPENING}\n2026-12-31 year end\n    assets:bank:checking   $5.00\n    \
             equity:opening\n\n2026-01-02 back-dated by hand\n    \
             assets:bank:checking   $1.00\n    equity:opening\n"
        ),
    )
    .expect("write journal");
    std::fs::write(
        dir.path().join("ledgeline.toml"),
        "[ui]\nautoSortJournal = true\n",
    )
    .expect("turn the preference on");
    let state = AppState::from_journal_path(dir.path().join("main.journal")).expect("opens");
    let tree = Tree { dir, state };
    let id = staged(&tree, "simple.xlsx").await;
    map_every_unmapped_account(&tree, &id).await;

    let (status, body) = post(
        &tree,
        "/api/import/qb-journal/commit",
        json!({ "stageId": id }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["ordering"]["inOrder"], true, "{body}");
    assert!(body["ordering"]["sorted"].as_u64() > Some(0), "{body}");
    let text = tree.journal_text();
    let headers: Vec<&str> = text
        .lines()
        .filter(|line| line.starts_with("20"))
        .map(|line| &line[..10])
        .collect();
    let mut in_order = headers.clone();
    in_order.sort_unstable();
    assert_eq!(headers, in_order, "{text}");
}

// ===========================================================================
// Import review: staged txns, overrides by Trans #, journal edits
// ===========================================================================

/// Map every unmapped account of `stage_id`: QuickBooks' own "Uncategorized
/// Expense" to `expenses:unknown` (the case the import review exists for),
/// everything else to a synthetic `assets:qb:N`.
async fn map_with_an_unknown(tree: &Tree, stage_id: &str) {
    let (_, preview) = get(tree, &format!("/api/import/qb-journal/{stage_id}")).await;
    let (_, aliases) = get(tree, "/api/aliases").await;
    let root = &aliases["files"][0];
    let edits: Vec<Value> = preview["unmappedAccounts"]
        .as_array()
        .expect("unmappedAccounts")
        .iter()
        .enumerate()
        .map(|(index, account)| {
            let account = account.as_str().expect("string");
            let replacement = if account.contains("Uncategorized") {
                "expenses:unknown".to_string()
            } else {
                format!("assets:qb:{index}")
            };
            json!({"kind": "append", "pattern": account, "replacement": replacement, "regex": false})
        })
        .collect();
    let (status, response) = put(
        tree,
        &format!(
            "/api/aliases/{}",
            root["journalId"].as_str().expect("journalId")
        ),
        json!({"revision": root["revision"], "edits": edits}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{response}");
}

/// The stage and its entries: every built transaction, keyed by Trans #, the
/// aliased-to-unknown one marked unknown.
async fn uncategorized_entries(tree: &Tree) -> (String, Value) {
    let id = staged(tree, "uncategorized.xlsx").await;
    let uri = format!("/api/import/qb-journal/{id}/entries");
    let (status, body) = post(tree, &uri, json!({})).await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "nothing is built while accounts are unmapped: {body}"
    );
    map_with_an_unknown(tree, &id).await;
    let (status, entries) = post(tree, &uri, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{entries}");
    (id, entries)
}

fn qb_txn<'a>(listed: &'a Value, id: &str) -> &'a Value {
    listed["entries"]
        .as_array()
        .expect("entries")
        .iter()
        .find(|txn| txn["id"] == json!(id))
        .unwrap_or_else(|| panic!("no Trans # {id} in {listed}"))
}

#[tokio::test]
async fn every_built_transaction_is_listed_for_review() {
    let tree = Tree::bare();
    let (stage_id, entries) = uncategorized_entries(&tree).await;
    assert_eq!(entries["total"], json!(2));
    let (_, preview) = get(&tree, &format!("/api/import/qb-journal/{stage_id}")).await;
    assert_eq!(preview["review"], json!({"all": 2, "unknown": 1}));
    let unknown = qb_txn(&entries, "77");
    assert_eq!(unknown["unknown"], json!(true));
    assert_eq!(unknown["classification"], json!("new"));
    // The Name, which is what the description is built from.
    assert_eq!(unknown["key"], json!("corner hardware"));
    assert!(unknown.get("ordinal").is_none(), "{unknown}");
    assert!(
        unknown["fingerprint"]
            .as_str()
            .is_some_and(|f| !f.is_empty())
    );
    assert_eq!(qb_txn(&entries, "78")["unknown"], json!(false));
}

/// An override keyed by Trans # recategorises the aliased-to-unknown
/// transaction; the other is written as built.
#[tokio::test]
async fn an_override_keyed_by_trans_number_recategorises_an_unknown() {
    let tree = Tree::bare();
    let (id, entries) = uncategorized_entries(&tree).await;
    let unknown = qb_txn(&entries, "77");
    // Which written posting is the unknown one.
    let posting = unknown["postings"]
        .as_array()
        .expect("postings")
        .iter()
        .position(|posting| posting["account"] == json!("expenses:unknown"))
        .expect("an unknown posting");
    let (status, body) = post(
        &tree,
        "/api/import/qb-journal/commit",
        json!({
            "stageId": id,
            "overrides": [{
                "id": "77",
                "fingerprint": unknown["fingerprint"],
                "ops": [
                    {"op": "setPostingAccount", "posting": posting, "account": "expenses:home:hardware"},
                    {"op": "setTxnTag", "name": "reviewed", "value": "2026-10-31"},
                ],
            }],
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["imported"], json!(2));
    assert_eq!(body["overrides"], json!(1));
    let text = tree.journal_text();
    assert!(text.contains("expenses:home:hardware  $42.17"), "{text}");
    // Only the alias line still names the unknown account.
    assert_eq!(text.matches("expenses:unknown").count(), 1, "{text}");
    assert!(text.contains("reviewed:2026-10-31"), "{text}");
    assert!(text.contains("id: 77") && text.contains("id: 78"), "{text}");
}

#[tokio::test]
async fn a_stale_quickbooks_override_is_a_conflict_and_writes_nothing() {
    let tree = Tree::bare();
    let (id, entries) = uncategorized_entries(&tree).await;
    let before = tree.journal_text();
    let (status, body) = post(
        &tree,
        "/api/import/qb-journal/commit",
        json!({
            "stageId": id,
            "overrides": [{
                "id": "77",
                "fingerprint": qb_txn(&entries, "78")["fingerprint"],
                "ops": [{"op": "setDescription", "description": "Corner Hardware"}],
            }],
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(
        body.as_str()
            .is_some_and(|text| text.contains("QuickBooks transaction 77")),
        "{body}"
    );
    assert_eq!(tree.journal_text(), before);

    // An id this commit does not write cannot carry an edit.
    let (status, body) = post(
        &tree,
        "/api/import/qb-journal/commit",
        json!({
            "stageId": id,
            "overrides": [{"id": "999", "fingerprint": "x", "ops": [{"op": "setDescription", "description": "y"}]}],
        }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(tree.journal_text(), before);
}

/// For QuickBooks, edits to existing transactions land in the same save
/// as the import, or not at all.
#[tokio::test]
async fn quickbooks_journal_edits_land_with_the_import() {
    let tree = Tree::bare();
    let (id, _) = uncategorized_entries(&tree).await;
    let (_, queue) = get(
        &tree,
        "/api/review/queue?kind=recents&today=2026-12-31&maxDays=0",
    )
    .await;
    let opening = &queue["items"][0];
    assert_eq!(opening["description"], json!("opening balances"), "{queue}");

    // A stale one refuses the whole commit.
    let before = tree.journal_text();
    let edit = |fingerprint: &Value| {
        json!({
            "stageId": id,
            "journalEdits": [{
                "index": opening["index"],
                "fingerprint": fingerprint,
                "ops": [{"op": "setTxnTag", "name": "reviewed", "value": "2026-10-31"}],
            }],
        })
    };
    let (status, _) = post(
        &tree,
        "/api/import/qb-journal/commit",
        edit(&json!("stale")),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(tree.journal_text(), before);

    let (status, body) = post(
        &tree,
        "/api/import/qb-journal/commit",
        edit(&opening["fingerprint"]),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["imported"], json!(2));
    assert_eq!(body["journalEdited"], json!(1));
    let text = tree.journal_text();
    assert!(
        text.contains("opening balances  ; reviewed:2026-10-31"),
        "{text}"
    );
    assert!(text.contains("id: 77"), "{text}");
}

// ===========================================================================
// Per-line Name -> customer:
// ===========================================================================

/// The posting line of `text` that starts (after indentation) with `account`
/// and carries `amount`.
fn posting_line<'a>(text: &'a str, account: &str, amount: &str) -> &'a str {
    text.lines()
        .find(|line| line.trim_start().starts_with(account) && line.contains(amount))
        .unwrap_or_else(|| panic!("no {account} {amount} line in:\n{text}"))
}

#[tokio::test]
async fn a_line_name_becomes_customer_only_on_revenue_deferred_and_receivable_lines() {
    let tree = Tree::with_journal(CUSTOMER_TARGET);
    let id = staged(&tree, "ledgeline-export.xlsx").await;
    let (status, body) = post(
        &tree,
        "/api/import/qb-journal/commit",
        json!({ "stageId": id }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["imported"], 4, "{body}");
    let text = tree.journal_text();

    // Revenue and deferred-revenue lines: each line's own Name, and the two
    // customers' lines to one account stay separate postings.
    for (account, amount, customer) in [
        ("liabilities:unearned", "$1000 ", "Initech"),
        ("income:subs", "$-1000 ", "Initech"),
        ("liabilities:unearned", "$500 ", "Globex Ltd."),
        ("income:subs", "$-500 ", "Globex Ltd."),
    ] {
        let line = posting_line(&text, account, amount);
        assert!(
            line.contains(&format!("customer: {customer}")),
            "{account} {amount}: {line}"
        );
    }
    // An expense line and a cash line: the vendor's Name is left alone.
    for (account, amount) in [("costs:hosting", "$20"), ("assets:bank:checking", "$-20")] {
        let line = posting_line(&text, account, amount);
        assert!(!line.contains("customer:"), "{line}");
    }
    // The paycheck: its revenue line takes the Name, its expense lines do not.
    assert!(
        posting_line(&text, "revenue:salary", "$-5000").contains("customer: Acme payroll"),
        "{text}"
    );
    assert!(
        !posting_line(&text, "costs:taxes:federal", "$900").contains("customer:"),
        "{text}"
    );
    // A Customer column value wins over the Name, on any line.
    let groceries = posting_line(&text, "costs:food", "$87.2");
    assert!(groceries.contains("customer: Self"), "{groceries}");
    assert!(!groceries.contains("Grocery store"), "{groceries}");
}

/// Ledgeline's own xlsx export marks a group with the transaction's `id:`
/// (a bank sync's, say) when it has one, and the importer writes the marker
/// back as `id:`: so the books the export came from already hold that
/// transaction, and importing the file there finds it instead of adding a
/// second copy.
#[tokio::test]
async fn ledgeline_own_export_finds_a_synced_transaction_by_its_id() {
    let journal = format!(
        "{CUSTOMER_TARGET}\n2026-03-28 Grocery store  ; id: simplefin-ACT-9f3\n\
         \x20   costs:food   $87.20  ; customer: Self\n\
         \x20   liabilities:visa\n"
    );
    let tree = Tree::with_journal(&journal);
    let id = staged(&tree, "ledgeline-export.xlsx").await;
    let (status, body) = post(
        &tree,
        "/api/import/qb-journal/commit",
        json!({ "stageId": id }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["idMatches"]["new"], 3, "{body}");
    assert_eq!(body["imported"], 3, "{body}");
    let text = tree.journal_text();
    assert_eq!(text.matches("id: simplefin-ACT-9f3").count(), 1, "{text}");
}

#[tokio::test]
async fn with_no_revenue_declared_the_target_journal_gets_no_customer_tags() {
    // The same export into the ordinary scratch journal, every account mapped
    // to `assets:qb:N` — none of which is revenue, deferred or a receivable.
    let tree = Tree::bare();
    let id = staged(&tree, "ledgeline-export.xlsx").await;
    map_every_unmapped_account(&tree, &id).await;
    let (status, body) = post(
        &tree,
        "/api/import/qb-journal/commit",
        json!({ "stageId": id }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let text = tree.journal_text();
    assert!(!text.contains("customer: Initech"), "{text}");
    assert!(!text.contains("customer: Acme payroll"), "{text}");
    assert!(
        text.contains("customer: Self"),
        "the column still wins: {text}"
    );
}

/// Re-importing an export committed BEFORE per-line Names became `customer:`:
/// that version merged the two customers' same-account lines into
/// one posting and wrote no `customer:`. The journal's copy now differs from
/// what the export builds, so the entry is reported as changed, and
/// `updateChanged` replaces it once with the per-customer lines (2 postings to
/// each account instead of 1). That is the intended, documented behaviour.
#[tokio::test]
async fn reimporting_an_export_written_before_per_line_customers_updates_it_once() {
    let tree = Tree::with_journal(CUSTOMER_TARGET);
    let id = staged(&tree, "ledgeline-export.xlsx").await;
    let (status, first) = post(
        &tree,
        "/api/import/qb-journal/commit",
        json!({ "stageId": id }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{first}");

    // Rewrite the file as the older version wrote it: no derived `customer:`
    // tags, and the two customers' lines to one account merged.
    let old: Vec<String> = tree
        .journal_text()
        .lines()
        .filter(|line| !line.contains("customer: Globex Ltd."))
        .map(|line| {
            let indent = &line[..line.len() - line.trim_start().len()];
            if line.contains("customer: Initech") {
                let account = line.split_whitespace().next().expect("account");
                let amount = if account == "income:subs" {
                    "$-1500"
                } else {
                    "$1500"
                };
                format!("{indent}{account}  {amount}")
            } else if line.contains("customer: Acme payroll") {
                line.split("  ;").next().expect("posting").to_string()
            } else {
                line.to_string()
            }
        })
        .collect();
    let old = old.join("\n") + "\n";
    assert!(!old.contains("customer: Initech") && old.contains("income:subs  $-1500"));
    std::fs::write(tree.dir.path().join("main.journal"), &old).expect("rewrite");
    tree.state
        .rebind_editor(tree.dir.path().join("main.journal"))
        .expect("rebind after the external edit");

    let (status, second) = post(
        &tree,
        "/api/import/qb-journal/commit",
        json!({ "stageId": id, "updateChanged": true }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{second}");
    assert_eq!(second["imported"], 0, "{second}");
    // Only the recognition entry: 4 postings in the journal, 6 from the
    // export. A tag-only difference (the paycheck's salary line) is not a
    // change, so that entry keeps its old comment.
    assert_eq!(second["updated"], 1, "{second}");
    assert_eq!(
        second["idMatches"]["conflicting"][0]["diffs"][0]["field"],
        "postings"
    );
    assert_eq!(
        second["idMatches"]["conflicting"][0]["diffs"][0]["existing"],
        "4"
    );
    assert_eq!(
        second["idMatches"]["conflicting"][0]["diffs"][0]["incoming"],
        "6"
    );
    let text = tree.journal_text();
    let subs_postings = text
        .lines()
        .filter(|line| line.trim_start().starts_with("income:subs") && line.starts_with(' '))
        .count();
    assert_eq!(subs_postings, 2, "{text}");
    assert!(text.contains("customer: Globex Ltd."), "{text}");

    // Once updated, a further re-import changes nothing.
    let (status, third) = post(
        &tree,
        "/api/import/qb-journal/commit",
        json!({ "stageId": id, "updateChanged": true }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{third}");
    assert_eq!(third["updated"], 0, "{third}");
    assert_eq!(tree.journal_text(), text);
}
