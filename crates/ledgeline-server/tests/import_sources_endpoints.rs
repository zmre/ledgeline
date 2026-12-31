//! What a mapping screen asks about a staged whole-book export: its names with
//! the answers so far, examples of one, the entries and the problems a page at
//! a time, and the same file read again.

mod common;

use axum::body::Body;
use axum::http::request::Builder;
use axum::http::{HeaderName, Request, StatusCode, header};
use common::fixtures_dir;
use http_body_util::BodyExt;
use ledgeline::{AppState, router_with_state};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

const FILENAME: &str = "x-ledgeline-filename";
const COMMIT: &str = "/api/import/qb-journal/commit";

const JOURNAL: &str = "account assets:cash  ; type: C\n\
                       account expenses:food\n\
                       account expenses:unknown\n\n\
                       2025-12-01 opening\n    assets:cash  $1.00\n    equity:opening\n\n\
                       2025-12-02 Harbor Cafe\n    expenses:food  $1.00\n    assets:cash\n";

/// A file to upload: its name and its bytes.
type File = (&'static str, Vec<u8>);

struct Tree {
    dir: TempDir,
    state: AppState,
}

impl Tree {
    fn new(journal: &str) -> Self {
        common::use_built_workbook_worker();
        let dir = TempDir::new().expect("temp dir");
        let main = dir.path().join("main.journal");
        std::fs::write(&main, journal).expect("write");
        let state = AppState::from_journal_path(main).expect("opens");
        Self { dir, state }
    }

    fn journal(&self) -> String {
        std::fs::read_to_string(self.dir.path().join("main.journal")).expect("readable")
    }

    async fn send(&self, request: Builder, body: Vec<u8>) -> (StatusCode, Value) {
        let request = request.body(Body::from(body)).expect("request builds");
        let response = router_with_state(self.state.clone())
            .oneshot(request)
            .await
            .expect("router responds");
        let status = response.status();
        let body = response.into_body().collect().await.expect("a body");
        let text = String::from_utf8_lossy(&body.to_bytes()).into_owned();
        let value = serde_json::from_str(&text).unwrap_or(Value::String(text));
        (status, value)
    }

    async fn get(&self, uri: &str) -> (StatusCode, Value) {
        self.send(Request::get(uri), Vec::new()).await
    }

    async fn post(&self, uri: &str, body: Value) -> (StatusCode, Value) {
        let body = serde_json::to_vec(&body).expect("serialize");
        let request = Request::post(uri).header(header::CONTENT_TYPE, "application/json");
        self.send(request, body).await
    }

    async fn upload(&self, request: Builder, (name, file): File) -> (StatusCode, Value) {
        let request = request
            .header(HeaderName::from_static(FILENAME), name)
            .header(header::CONTENT_TYPE, "application/octet-stream");
        self.send(request, file).await
    }

    async fn stage(&self, file: File) -> Stage<'_> {
        let request = Request::post("/api/import/stage");
        let (status, body) = self.upload(request, file).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        Stage {
            tree: self,
            id: body["stageId"].as_str().expect("stageId").to_string(),
        }
    }
}

/// One staged file.
struct Stage<'a> {
    tree: &'a Tree,
    id: String,
}

impl Stage<'_> {
    fn uri(&self, rest: &str) -> String {
        format!("/api/import/qb-journal/{}{rest}", self.id)
    }

    async fn preview(&self) -> Value {
        let (status, body) = self.tree.get(&self.uri("")).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    }

    async fn answered(&self, mapping: &Value) -> Value {
        let request = json!({ "mapping": mapping });
        let (status, body) = self.tree.post(&self.uri("/preview"), request).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    }

    async fn entries(&self, request: Value) -> Value {
        let (status, body) = self.tree.post(&self.uri("/entries"), request).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    }

    async fn reread(&self, file: File) -> (StatusCode, Value) {
        self.tree.upload(Request::put(self.uri("")), file).await
    }
}

fn source<'a>(preview: &'a Value, name: &str) -> &'a Value {
    let sources = preview["sources"].as_array().expect("sources");
    let found = sources.iter().find(|source| source["name"] == name);
    found.unwrap_or_else(|| panic!("no {name} in {preview}"))
}

fn fixture(name: &'static str) -> File {
    let path = fixtures_dir().join("import/qb-journal").join(name);
    (name, std::fs::read(path).expect("the fixture"))
}

fn qif(records: &str) -> File {
    let text = format!(
        "!Account\nNChecking\nDJoint account\nTBank\n^\n!Type:Cat\nNFood\nDGroceries\nE\n^\n\
         NGifts\nE\n^\n!Account\nNChecking\nTBank\n^\n!Type:Bank\n{records}"
    );
    ("books.qif", text.into_bytes())
}

fn record(date: &str, amount: &str, payee: &str, rest: &str) -> String {
    format!("D{date}\nT{amount}\nP{payee}\n{rest}\n^\n")
}

/// Six entries: four for food, one gift, and one that moves money to an
/// account the file doesn't hold.
fn books() -> File {
    qif(&[
        record("1/5/26", "-3.00", "Harbor Cafe", "LFood"),
        record(
            "1/6/26",
            "-41.50",
            "Green Grocer",
            "N101\nMweekly shop\nLFood",
        ),
        record("1/7/26", "-4.00", "Harbor Cafe", "LFood"),
        record("1/8/26", "2.00", "Green Grocer", "Mrefund\nLFood"),
        record("1/9/26", "-20.00", "Kite Shop", "LGifts"),
        record("1/10/26", "-100.00", "To savings", "L[Old Savings]"),
    ]
    .concat())
}

fn answers() -> Value {
    json!({
        "Checking": { "account": "assets:bank:joint" },
        "Food": { "account": "expenses:food" },
        "Gifts": { "account": "expenses:unknown" },
        "Old Savings": { "account": "assets:bank:old", "kind": "bank" },
    })
}

#[tokio::test]
async fn a_preview_describes_every_name_and_holds_no_entries() {
    let tree = Tree::new(JOURNAL);
    let stage = tree.stage(books()).await;
    let preview = stage.preview().await;
    assert!(preview.get("txns").is_none(), "{preview}");
    assert_eq!(preview["review"], Value::Null, "{preview}");
    assert_eq!(
        source(&preview, "Food"),
        &json!({
            "name": "Food",
            "role": "category",
            "kind": "expense",
            "group": "sure",
            "check": null,
            "description": "Groceries",
            "entries": 4,
            "firstDate": "2026-01-05",
            "lastDate": "2026-01-08",
            "total": "46.50",
            "account": "expenses:food",
            "answeredBy": null,
            "statement": null,
        })
    );
    let checking = source(&preview, "Checking");
    assert_eq!(checking["group"], "accounts", "{checking}");
    assert_eq!(checking["entries"], 6, "{checking}");
    let savings = source(&preview, "Old Savings");
    assert_eq!(savings["group"], "check", "{savings}");
    assert_eq!(savings["check"]["reason"], "not-in-file", "{savings}");
}

#[tokio::test]
async fn a_preview_takes_the_answers_so_far() {
    let tree = Tree::new(JOURNAL);
    let stage = tree.stage(books()).await;
    // A kind without an account changes the suggestion and leaves the name to
    // ask about.
    let preview = stage
        .answered(&json!({ "Old Savings": { "kind": "credit-card" } }))
        .await;
    let savings = source(&preview, "Old Savings");
    assert_eq!(savings["kind"], "credit-card", "{savings}");
    assert_eq!(savings["check"], Value::Null, "{savings}");
    assert_eq!(savings["answeredBy"], Value::Null, "{savings}");
    assert!(
        savings["account"]
            .as_str()
            .is_some_and(|name| name.starts_with("liabilities")),
        "{savings}"
    );
    let unmapped = preview["unmappedAccounts"].as_array().expect("unmapped");
    assert_eq!(unmapped.len(), 4, "{preview}");

    let preview = stage.answered(&answers()).await;
    assert_eq!(preview["unmappedAccounts"], json!([]), "{preview}");
    assert_eq!(preview["idMatches"]["new"], 6, "{preview}");
    assert_eq!(preview["review"], json!({ "all": 6, "unknown": 1 }));
    let gifts = source(&preview, "Gifts");
    assert_eq!(gifts["account"], "expenses:unknown", "{gifts}");
    assert_eq!(gifts["answeredBy"], "chosen", "{gifts}");

    // Nothing was kept or written: the plain preview is as it was.
    assert_eq!(stage.preview().await["review"], Value::Null);
    assert_eq!(tree.journal(), JOURNAL);
}

#[tokio::test]
async fn an_answer_must_name_something_in_the_file_and_a_commit_an_account() {
    let tree = Tree::new(JOURNAL);
    let stage = tree.stage(books()).await;
    for mapping in [
        json!({ "Nowhere": { "account": "assets:x" } }),
        json!({ "Food": {} }),
    ] {
        let request = json!({ "mapping": mapping });
        let (status, body) = tree.post(&stage.uri("/preview"), request).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    }
    let mut mapping = answers();
    mapping["Gifts"] = json!({ "kind": "expense" });
    let request = json!({ "stageId": stage.id, "mapping": mapping });
    let (status, body) = tree.post(COMMIT, request).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(
        body.as_str()
            .is_some_and(|said| said.contains("say which account \"Gifts\" is")),
        "{body}"
    );
    assert_eq!(tree.journal(), JOURNAL);
}

#[tokio::test]
async fn entries_come_a_page_at_a_time() {
    let tree = Tree::new(JOURNAL);
    let stage = tree.stage(books()).await;
    let all = stage.entries(json!({ "mapping": answers() })).await;
    assert_eq!(all["total"], 6, "{all}");
    let rows = all["entries"].as_array().expect("entries");
    let indexes: Vec<&Value> = rows.iter().map(|row| &row["index"]).collect();
    assert_eq!(indexes, [1, 2, 3, 4, 5, 6], "{all}");

    // A page is that part of the whole list, row for row.
    let mut paged: Vec<Value> = Vec::new();
    for offset in [0, 4, 8] {
        let request = json!({ "mapping": answers(), "offset": offset, "limit": 4 });
        let page = stage.entries(request).await;
        assert_eq!(page["total"], 6, "{page}");
        paged.extend(page["entries"].as_array().expect("entries").iter().cloned());
    }
    assert_eq!(&paged, rows);

    let request = json!({ "mapping": answers(), "show": "unknown" });
    let unknown = stage.entries(request).await;
    assert_eq!(unknown["total"], 1, "{unknown}");
    assert_eq!(unknown["entries"][0], rows[4]);

    let ids = [&rows[1]["id"], &rows[5]["id"]];
    let request = json!({ "mapping": answers(), "ids": ids });
    let chosen = stage.entries(request).await;
    assert_eq!(chosen["total"], 2, "{chosen}");
    assert_eq!(chosen["entries"], json!([rows[1], rows[5]]));
}

#[tokio::test]
async fn entries_need_every_name_answered_and_a_sensible_page() {
    let tree = Tree::new(JOURNAL);
    let stage = tree.stage(books()).await;
    for request in [
        json!({}),
        json!({ "mapping": answers(), "limit": 0 }),
        json!({ "mapping": answers(), "limit": 1001 }),
        json!({ "mapping": answers(), "show": "some" }),
    ] {
        let (status, body) = tree.post(&stage.uri("/entries"), request).await;
        assert!(status.is_client_error(), "{status}: {body}");
    }
}

/// An edit to an entry from a page is held against the same entry when the
/// file is recorded.
#[tokio::test]
async fn an_entry_from_a_page_can_be_edited_in_the_commit() {
    let tree = Tree::new(JOURNAL);
    let stage = tree.stage(books()).await;
    let request = json!({ "mapping": answers(), "offset": 4, "limit": 1 });
    let page = stage.entries(request).await;
    let row = &page["entries"][0];
    let postings = row["postings"].as_array().expect("postings");
    let posting = postings
        .iter()
        .position(|posting| posting["account"] == "expenses:unknown")
        .expect("the unknown one");
    let request = json!({
        "stageId": stage.id,
        "mapping": answers(),
        "overrides": [{
            "id": row["id"],
            "fingerprint": row["fingerprint"],
            "ops": [{ "op": "setPostingAccount", "posting": posting, "account": "expenses:food" }],
        }],
    });
    let (status, body) = tree.post(COMMIT, request).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["overrides"], 1, "{body}");
    let text = tree.journal();
    let kite = text.split("Kite Shop").nth(1).expect("written");
    let kite = kite.split("\n\n").next().expect("an entry");
    assert!(kite.contains("expenses:food"), "{text}");
}

#[tokio::test]
async fn examples_show_what_a_name_is_for() {
    let tree = Tree::new(JOURNAL);
    let stage = tree.stage(books()).await;
    let (status, body) = tree.get(&stage.uri("/examples?name=Food")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["name"], "Food");
    let examples = body["examples"].as_array().expect("examples");
    assert_eq!(examples.len(), 4, "{body}");
    assert_eq!(
        examples[2],
        json!({
            "date": "2026-01-06",
            "payee": "Green Grocer",
            "memo": "weekly shop",
            "number": "101",
            "amount": "41.50",
            "others": ["Checking"],
        })
    );
    assert_eq!(examples[3]["memo"], Value::Null, "{body}");
    let dates: Vec<&str> = examples
        .iter()
        .filter_map(|row| row["date"].as_str())
        .collect();
    assert_eq!(
        dates,
        ["2026-01-08", "2026-01-07", "2026-01-06", "2026-01-05"]
    );
    let (status, body) = tree.get(&stage.uri("/examples?name=Nowhere")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
}

#[tokio::test]
async fn problems_come_a_page_at_a_time() {
    let tree = Tree::new(JOURNAL);
    let bad: String = (0..205)
        .map(|n| record("1/5/26", "nothing", &format!("Bad {n}"), "LFood"))
        .collect();
    let good = record("1/6/26", "-1.00", "Harbor Cafe", "LFood");
    let stage = tree.stage(qif(&format!("{good}{bad}"))).await;
    let preview = stage.preview().await;
    assert_eq!(preview["problemCount"], 205, "{preview}");
    let first = preview["problems"].as_array().expect("problems");
    assert_eq!(first.len(), 200);
    let (status, rest) = tree.get(&stage.uri("/problems?offset=200")).await;
    assert_eq!(status, StatusCode::OK, "{rest}");
    assert_eq!(rest["problemCount"], 205);
    assert_eq!(rest["problems"].as_array().map(Vec::len), Some(5));
    let (_, page) = tree.get(&stage.uri("/problems?offset=199&limit=2")).await;
    assert_eq!(page["problems"][0], first[199]);
    assert_eq!(page["problems"][1], rest["problems"][0]);
}

#[tokio::test]
async fn a_corrected_file_takes_the_place_of_the_first() {
    let tree = Tree::new(JOURNAL);
    let bad = record("1/5/26", "nothing", "Harbor Cafe", "LFood");
    let stage = tree
        .stage(qif(&format!(
            "{bad}{}",
            record("1/6/26", "-1.00", "Kite Shop", "LGifts")
        )))
        .await;
    assert_eq!(stage.preview().await["problemCount"], 1);

    let (status, body) = stage.reread(books()).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({
            "stageId": stage.id,
            "format": "qif",
            "transactionCount": 6,
            "problemCount": 0,
        })
    );
    let preview = stage.answered(&answers()).await;
    assert_eq!(preview["problemCount"], 0, "{preview}");
    assert_eq!(preview["idMatches"]["new"], 6, "{preview}");
    let request = json!({ "stageId": stage.id, "mapping": answers() });
    let (status, body) = tree.post(COMMIT, request).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["imported"], 6, "{body}");
}

#[tokio::test]
async fn a_file_that_can_t_take_its_place_leaves_the_first() {
    let tree = Tree::new(JOURNAL);
    let stage = tree.stage(books()).await;
    let before = stage.preview().await;
    let csv = b"Date,Description,Amount\n2026-01-05,Harbor Cafe,-3.00\n";
    for file in [
        fixture("simple.xlsx"),
        ("books.csv", csv.to_vec()),
        ("books.qif", Vec::new()),
        fixture("mismatched-total.xlsx"),
    ] {
        let (status, body) = stage.reread(file).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(stage.preview().await, before);
    }
    let missing = "/api/import/qb-journal/0123456789abcdef0123456789abcdef";
    let (status, _) = tree.upload(Request::put(missing), books()).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

/// An Account List given with the first file is still there for the second.
#[tokio::test]
async fn an_account_list_outlives_a_reread() {
    let tree = Tree::new(JOURNAL);
    let stage = tree.stage(fixture("simple.xlsx")).await;
    let request = Request::post(stage.uri("/account-list"));
    let (status, body) = tree.upload(request, fixture("account-list.csv")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let before = stage.preview().await;
    assert_ne!(before["accountList"], Value::Null, "{before}");
    let (status, body) = stage.reread(fixture("simple.xlsx")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(stage.preview().await, before);
}

// ---------------------------------------------------------------------------
// Taking the suggestions, and fixing records
// ---------------------------------------------------------------------------

impl Stage<'_> {
    async fn asked(&self, request: Value) -> Value {
        let (status, body) = self.tree.post(&self.uri("/preview"), request).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    }

    async fn commit(&self, mut request: Value) -> Value {
        request["stageId"] = json!(self.id);
        let (status, body) = self.tree.post(COMMIT, request).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    }
}

#[tokio::test]
async fn a_preview_can_say_what_importing_now_would_do() {
    let tree = Tree::new(JOURNAL);
    let stage = tree.stage(books()).await;
    let preview = stage.asked(json!({ "suggested": true })).await;
    assert_eq!(preview["unmappedAccounts"], json!([]), "{preview}");
    assert_eq!(preview["idMatches"]["new"], 6, "{preview}");
    assert_eq!(preview["arrival"]["notes"]["inBooks"], 2, "{preview}");
    // What is only suggested is still said to be, and still asked about.
    let savings = source(&preview, "Old Savings");
    assert_eq!(savings["answeredBy"], Value::Null, "{savings}");
    assert_eq!(savings["group"], "check", "{savings}");
    // An answer goes before the suggestion.
    let answer = json!({ "Gifts": { "account": "expenses:unknown" } });
    let preview = stage
        .asked(json!({ "suggested": true, "mapping": answer }))
        .await;
    assert_eq!(preview["review"], json!({ "all": 6, "unknown": 1 }));
    assert_eq!(tree.journal(), JOURNAL);
}

#[tokio::test]
async fn an_account_says_its_last_statement() {
    let file = "!Account\nNChecking\nTBank\n/1/31/26\n$1,250.5\n^\n!Type:Bank\n\
                D1/5/26\nT-3\nLFood\n^\n";
    let tree = Tree::new(JOURNAL);
    let preview = tree.stage(("books.qif", file.into())).await.preview().await;
    assert_eq!(
        source(&preview, "Checking")["statement"],
        json!({ "date": "2026-01-31", "balance": "$1250.50" })
    );
}

const UNREADABLE: &str = "T-41.10\nPHardware\nMhinges\nLFood\n^\n\
                          D1/14/26\nT1O.00\nPKiosk\nLFood\n^\n";

#[tokio::test]
async fn a_fix_brings_a_record_in_without_changing_the_file() {
    let tree = Tree::new(JOURNAL);
    let good = record("1/13/26", "-5", "Harbor Cafe", "LFood");
    let stage = tree.stage(qif(&format!("{good}{UNREADABLE}"))).await;
    let preview = stage.asked(json!({ "suggested": true })).await;
    let id = |at: usize| preview["problems"][at]["id"].clone();
    assert_eq!(preview["problems"][0]["fix"], "date", "{preview}");
    assert_eq!(preview["problems"][1]["fix"], "amount", "{preview}");
    assert_eq!(preview["arrival"]["notes"]["skipped"], 1, "{preview}");

    let date = json!({ "id": id(0), "date": "2026-01-14" });
    let fixed = stage
        .asked(json!({ "suggested": true, "fixes": [date] }))
        .await;
    assert_eq!(fixed["problemCount"], 1, "{fixed}");
    assert_eq!(fixed["problems"][0]["id"], id(1), "the other keeps its id");
    assert_eq!(fixed["idMatches"]["new"], 2, "{fixed}");
    assert_eq!(fixed["arrival"]["notes"]["inBooks"], 1, "{fixed}");

    // The file is exported again: its lines have moved, and one record has
    // been put right in it.
    let more = record("1/2/26", "-1", "Harbor Cafe", "LFood");
    let again = format!("{more}{good}{}", UNREADABLE.replace("1O.00", "10.00"));
    let (status, body) = stage.reread(qif(&again)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let fixes = json!([date, { "id": id(1), "amount": "-10" }]);
    let fixed = stage
        .asked(json!({ "suggested": true, "fixes": fixes }))
        .await;
    assert_eq!(fixed["problemCount"], 0, "{fixed}");
    assert_eq!(fixed["idMatches"]["new"], 4, "{fixed}");

    let mapping = json!({
        "Checking": { "account": "assets:bank:joint" },
        "Food": { "account": "expenses:food" },
    });
    let request = json!({ "mapping": mapping, "fixes": fixes, "show": "all" });
    assert_eq!(stage.entries(request).await["total"], 4);
    let done = stage
        .commit(json!({ "mapping": mapping, "fixes": fixes }))
        .await;
    assert_eq!(done["imported"], 4, "{done}");
    assert_eq!(done["arrival"]["missingTotal"], 0, "{done}");
    let journal = tree.journal();
    assert!(journal.contains("2026-01-14 Hardware"), "{journal}");
    assert!(journal.contains("; hinges"), "{journal}");
}

#[tokio::test]
async fn a_fix_has_to_make_sense() {
    let tree = Tree::new(JOURNAL);
    let stage = tree.stage(qif(UNREADABLE)).await;
    let id = stage.preview().await["problems"][0]["id"].clone();
    for (fix, said) in [
        (json!({ "id": id }), "needs a date"),
        (json!({ "id": id, "date": "1/14/26" }), "is not a date"),
        (json!({ "id": id, "date": "2026-02-30" }), "is not a date"),
        (json!({ "id": id, "amount": "ten" }), "is not an amount"),
    ] {
        let request = json!({ "fixes": [fix] });
        let (status, body) = tree.post(&stage.uri("/preview"), request).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert!(
            body.as_str().is_some_and(|body| body.contains(said)),
            "{body}"
        );
    }
    // One for a record that isn't a problem any more does nothing.
    let gone = json!([{ "id": "0000-1", "date": "2026-01-14" }]);
    let preview = stage.asked(json!({ "fixes": gone })).await;
    assert_eq!(preview["problemCount"], 2, "{preview}");
}
