//! `GET`/`POST /api/edit/undo`: every route that edits the journal answers
//! with a change to undo, undoing it puts the files back byte for byte, and
//! nothing is ever written over a file something else has changed.

mod common;

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt;
use ledgeline::{AppState, router_with_state};
use serde_json::{Value, json};
use std::path::PathBuf;
use tempfile::TempDir;
use tower::ServiceExt;

const MAIN: &str = "\
account assets:checking     ; type: C
account assets:savings      ; type: C
account expenses:groceries  ; type: X
account transfers           ; clearing:
commodity $1,000.00
alias Food = expenses:groceries
alias Checking = assets:checking

include cards/visa.journal

2026-12-01 * Corner Shop | weekly
    expenses:groceries   $12.50
    assets:checking

2026-12-03 * TO SAVINGS
    assets:checking     $-500.00
    transfers:bank       $500.00

2026-12-05 * FROM CHECKING
    assets:savings       $500.00
    transfers:bank      $-500.00
";

/// CRLF, no line ending at the end: what an editor on Windows leaves.
const VISA: &str = "2026-12-02 Blue Café\r\n    expenses:unknown     $4.50\r\n    liabilities:visa";

const QIF: &str = "!Account\nNChecking\nTBank\n^\n!Type:Bank\n\
    D12/6'26\nT-4.50\nPHARBOR MARKET\nLFood\n^\n\
    D12/7'26\nT-5.50\nPPIER 9\nLFood\n^\n";

struct Books {
    dir: TempDir,
    state: AppState,
}

impl Books {
    fn open() -> Self {
        Self::with(MAIN)
    }

    fn with(main: &str) -> Self {
        common::use_built_workbook_worker();
        let dir = TempDir::new().expect("temp dir");
        std::fs::create_dir(dir.path().join("cards")).expect("folder");
        std::fs::write(dir.path().join("main.journal"), main).expect("write");
        std::fs::write(dir.path().join("cards/visa.journal"), VISA).expect("write");
        let state =
            AppState::from_journal_path(dir.path().join("main.journal")).expect("the books open");
        Self { dir, state }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn files(&self) -> [Vec<u8>; 2] {
        ["main.journal", "cards/visa.journal"]
            .map(|name| std::fs::read(self.path(name)).expect("readable"))
    }

    async fn send(&self, method: &str, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
        let uri = common::as_read(&self.state, method, uri).await;
        let request = Request::builder()
            .method(method)
            .uri(uri)
            .header(header::CONTENT_TYPE, "application/json")
            .body(body.map_or_else(Body::empty, |body| Body::from(body.to_string())))
            .expect("request builds");
        answer(&self.state, request).await
    }

    async fn ok(&self, method: &str, uri: &str, body: Option<Value>) -> Value {
        let (status, answer) = self.send(method, uri, body).await;
        assert!(status.is_success(), "{method} {uri}: {status} {answer}");
        answer
    }

    async fn undo(&self, id: &Value) -> (StatusCode, Value) {
        self.send("POST", "/api/edit/undo", Some(json!({ "id": id })))
            .await
    }

    async fn waiting(&self) -> Vec<Value> {
        self.ok("GET", "/api/edit/undo", None).await["changes"]
            .as_array()
            .expect("changes")
            .clone()
    }

    /// The index of the entry `description` names.
    async fn index(&self, description: &str) -> u64 {
        self.ok("GET", "/transactions", None)
            .await
            .as_array()
            .expect("transactions")
            .iter()
            .find(|txn| txn["tdescription"] == description)
            .unwrap_or_else(|| panic!("no {description}"))["tindex"]
            .as_u64()
            .expect("index")
    }

    async fn edit(&self, description: &str, ops: Value) -> Value {
        let index = self.index(description).await;
        let item = self
            .ok("GET", &format!("/api/review/item/{index}"), None)
            .await;
        json!({ "index": index, "fingerprint": item["item"]["fingerprint"], "ops": ops })
    }

    /// Import a QIF file, and answer what the import wrote.
    async fn import(&self, qif: &'static str) -> Value {
        self.import_as(qif, &json!({})).await
    }

    /// [`Self::import`], with `mapping` saying what each of its names is.
    async fn import_as(&self, qif: &'static str, mapping: &Value) -> Value {
        let upload = Request::builder()
            .method("POST")
            .uri("/api/import/stage")
            .header("x-ledgeline-filename", "bank.qif")
            .header(header::CONTENT_TYPE, "application/octet-stream")
            .body(Body::from(qif))
            .expect("request builds");
        let (status, stage) = answer(&self.state, upload).await;
        assert_eq!(status, StatusCode::OK, "{stage}");
        let commit = json!({ "stageId": stage["stageId"], "mapping": mapping });
        self.ok("POST", "/api/import/qb-journal/commit", Some(commit))
            .await
    }

    /// Undo the last change, which must be `what`, and check the files are
    /// `before` again.
    async fn undoes(&self, what: &str, before: &[Vec<u8>; 2]) -> Value {
        let last = self.waiting().await.first().expect("a change").clone();
        assert_eq!(last["what"], what);
        assert_ne!(&self.files(), before, "{what}: something was written");
        let (status, undone) = self.undo(&last["id"]).await;
        assert_eq!(status, StatusCode::OK, "{what}: {undone}");
        assert_eq!(undone["what"], what);
        assert_eq!(&self.files(), before, "{what}: undone");
        undone
    }
}

async fn answer(state: &AppState, request: Request<Body>) -> (StatusCode, Value) {
    let response = router_with_state(state.clone())
        .oneshot(request)
        .await
        .expect("router responds");
    let status = response.status();
    let body = response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes();
    let text = String::from_utf8_lossy(&body).into_owned();
    (
        status,
        serde_json::from_str(&text).unwrap_or(Value::String(text)),
    )
}

fn entry(date: &str, description: &str) -> Value {
    json!({
        "date": date,
        "description": description,
        "postings": [
            { "account": "expenses:groceries",
              "amount": { "commodity": "$", "quantity": { "mantissa": "700", "places": 2 } } },
            { "account": "assets:checking" }
        ]
    })
}

#[tokio::test]
async fn adding_deleting_and_replacing_are_undone() {
    let books = Books::open();
    let before = books.files();

    let added = books
        .ok(
            "POST",
            "/api/transactions",
            Some(entry("2026-12-02", "Bakery | rolls")),
        )
        .await;
    assert_eq!(added["undo"]["what"], "Added Bakery");
    let undone = books.undoes("Added Bakery", &before).await;
    assert_eq!(undone.get("index"), None, "nothing came back to show");

    let index = books.index("Corner Shop | weekly").await;
    let deleted = books
        .ok("DELETE", &format!("/api/transactions/{index}"), None)
        .await;
    assert_eq!(deleted["undo"]["what"], "Deleted Corner Shop");
    let undone = books.undoes("Deleted Corner Shop", &before).await;
    assert_eq!(undone["index"], index, "the entry that came back");

    let replaced = books
        .ok(
            "PUT",
            &format!("/api/transactions/{index}"),
            Some(entry("2026-12-01", "Corner Shop")),
        )
        .await;
    assert_eq!(replaced["undo"]["what"], "Edited Corner Shop");
    books.undoes("Edited Corner Shop", &before).await;
}

#[tokio::test]
async fn small_edits_say_what_they_did_and_are_undone() {
    let books = Books::open();
    let before = books.files();
    let index = books.index("Blue Café").await;
    let uri = format!("/api/transactions/{index}");
    for (patch, what) in [
        (
            json!({ "description": "Blue Bottle" }),
            "Renamed to Blue Bottle",
        ),
        (json!({ "description": "" }), "Name removed"),
        (
            json!({ "postings": [{ "index": 0, "account": "expenses:food:Coffee" }] }),
            "Category changed to Coffee",
        ),
        (
            json!({ "postings": [{ "index": 1, "account": "liabilities:amex" }] }),
            "Account changed to amex",
        ),
        (
            json!({ "description": "Blue Bottle",
                    "postings": [{ "index": 0, "account": "expenses:Coffee" }] }),
            "Renamed to Blue Bottle, category changed to Coffee",
        ),
        (json!({ "status": "cleared" }), "Marked cleared"),
    ] {
        let answer = books.ok("PATCH", &uri, Some(patch)).await;
        assert_eq!(answer["undo"]["what"], what);
        let undone = books.undoes(what, &before).await;
        assert_eq!(undone["index"], index);
    }
    let nothing = books.ok("PATCH", &uri, Some(json!({}))).await;
    assert_eq!(
        nothing.get("undo"),
        None,
        "nothing written, nothing to undo"
    );
    let same = json!({ "description": "Blue Café" });
    let nothing = books.ok("PATCH", &uri, Some(same)).await;
    assert_eq!(nothing.get("undo"), None);
    assert_eq!(books.waiting().await, Vec::<Value>::new());
}

#[tokio::test]
async fn a_batch_across_files_is_one_change() {
    let books = Books::open();
    let before = books.files();
    let rename = json!([{ "op": "setDescription", "description": "Shop" }]);
    let edits = json!([
        books.edit("Corner Shop | weekly", rename.clone()).await,
        books.edit("Blue Café", rename).await,
    ]);
    let body = Some(json!({ "edits": edits }));
    let answer = books.ok("POST", "/api/transactions/batch", body).await;
    assert_eq!(answer["undo"]["what"], "2 transactions changed");
    books.undoes("2 transactions changed", &before).await;

    for (ops, what) in [
        (
            json!([{ "op": "setPostingAccount", "posting": 0, "account": "expenses:Coffee" },
                   { "op": "setTxnTag", "name": "payee-key", "value": "blue café" }]),
            "Category changed to Coffee",
        ),
        (
            json!([{ "op": "setTxnTag", "name": "reviewed", "value": "2026-12-30" }]),
            "Marked reviewed",
        ),
    ] {
        let body = json!({ "edits": [books.edit("Blue Café", ops).await] });
        books
            .ok("POST", "/api/transactions/batch", Some(body))
            .await;
        books.undoes(what, &before).await;
    }
}

#[tokio::test]
async fn transfer_links_are_undone_one_by_one_or_all_at_once() {
    let books = Books::open();
    let before = books.files();
    let listed = books.ok("GET", "/api/matches?today=2026-12-31", None).await;
    let half = |half: &Value| {
        json!({ "index": half["index"], "posting": half["posting"],
                "fingerprint": half["fingerprint"] })
    };
    let proposal = &listed["proposals"][0];
    let pair = json!({ "a": half(&proposal["a"]), "b": half(&proposal["b"]) });
    for (route, body, what) in [
        ("link", pair.clone(), "Transfer linked"),
        ("reject", pair.clone(), "Marked not a match"),
        ("link-all", json!({ "pairs": [pair] }), "Transfer linked"),
    ] {
        let answer = books
            .ok("POST", &format!("/api/matches/{route}"), Some(body))
            .await;
        assert_eq!(answer["undo"]["what"], what);
        books.undoes(what, &before).await;
    }
}

/// Six hundred links are written in more than one save; one undo takes them
/// all back.
#[tokio::test]
async fn a_change_written_in_several_saves_is_one_undo() {
    let mut main = MAIN.to_string();
    for k in 1..=600_u32 {
        let date = format!("{}-{:02}-01", 2026 + k / 12, k % 12 + 1);
        main.push_str(&format!(
            "\n{date} Out {k}\n    assets:checking  $-{k}.50\n    transfers:bank    ${k}.50\n\
             \n{date} In {k}\n    assets:savings    ${k}.50\n    transfers:bank   $-{k}.50\n"
        ));
    }
    let books = Books::with(&main);
    let before = books.files();
    let half = |half: &Value| {
        json!({ "index": half["index"], "posting": half["posting"],
                "fingerprint": half["fingerprint"] })
    };
    let listed = books.ok("GET", "/api/matches?today=2026-12-31", None).await;
    let pairs: Vec<Value> = listed["proposals"]
        .as_array()
        .expect("proposals")
        .iter()
        .map(|pair| json!({ "a": half(&pair["a"]), "b": half(&pair["b"]) }))
        .collect();
    assert!(pairs.len() > 500, "{} pairs", pairs.len());
    let what = format!("{} transfers linked", pairs.len());
    books
        .ok(
            "POST",
            "/api/matches/link-all",
            Some(json!({ "pairs": pairs })),
        )
        .await;
    books.undoes(&what, &before).await;
    assert_eq!(books.waiting().await, Vec::<Value>::new());
}

#[tokio::test]
async fn the_other_writes_to_the_journal_are_undone() {
    let books = Books::open();
    let before = books.files();

    let track = json!({ "commodity": "VTI", "method": "fifo" });
    books.ok("POST", "/api/lots/track", Some(track)).await;
    books.undoes("Lots tracked for VTI", &before).await;

    let index = books.index("Blue Café").await;
    let item = books
        .ok("GET", &format!("/api/review/item/{index}"), None)
        .await;
    let generation = &item["generation"];
    let hide = json!({ "tindex": index, "rule": "uncategorized", "generation": generation });
    books
        .ok("POST", "/api/diagnostics/ignore", Some(hide))
        .await;
    books.undoes("Problems hidden on Blue Café", &before).await;

    let mut rename = json!({ "from": "expenses:groceries", "to": "expenses:food" });
    let preview = books
        .ok("POST", "/api/accounts/rename", Some(rename.clone()))
        .await;
    rename["apply"] = json!(true);
    rename["base"] = preview["base"].clone();
    books.ok("POST", "/api/accounts/rename", Some(rename)).await;
    books
        .undoes(
            "Account expenses:groceries renamed to expenses:food",
            &before,
        )
        .await;
}

#[tokio::test]
async fn an_import_written_as_journal_entries_is_undone_whole() {
    let books = Books::open();
    let before = books.files();
    let result = books.import(QIF).await;
    assert_eq!(result["imported"], 2);
    books.undoes("2 transactions imported", &before).await;
}

/// Two paychecks are written over the transfers in them, and one more of those
/// is taken out.
#[tokio::test]
async fn an_import_that_joins_transfers_is_undone_whole() {
    let books = Books::with(&format!("alias Savings = assets:savings\n{MAIN}"));
    let savings = "!Account\nNSavings\nTBank\n^\n!Type:Bank\n\
        D12/6'26\nT100.00\nPIn\nL[Checking]\n^\n\
        D12/6'26\nT50.00\nPIn\nL[Checking]\n^\n\
        D12/7'26\nT100.00\nPIn\nL[Checking]\n^\n";
    books.import(savings).await;
    let before = books.files();
    let checking = "!Account\nNChecking\nTBank\n^\n!Type:Bank\n\
        D12/6'26\nT850.00\nPPay\nS[Savings]\n$-100.00\nS[Savings]\n$-50.00\nSFood\n$1000.00\n^\n\
        D12/7'26\nT900.00\nPPay\nS[Savings]\n$-100.00\nSFood\n$1000.00\n^\n";
    let result = books.import(checking).await;
    assert_eq!(result["imported"], 2, "{result}");
    let text = String::from_utf8(books.files()[0].clone()).expect("text");
    assert!(!text.contains("2026-12-06 In"), "{text}");
    books.undoes("2 transactions imported", &before).await;
}

/// What the mapping screen said about the names is remembered in the same save,
/// so one undo takes that back too.
#[tokio::test]
async fn an_imports_new_accounts_and_names_are_undone_with_it() {
    let books = Books::open();
    let before = books.files();
    let mapping = json!({
        "Checking": { "account": "assets:everyday" },
        "Pets": { "account": "expenses:animals" },
    });
    let result = books
        .import_as(
            "!Account\nNChecking\nTBank\n^\n!Type:Bank\nD12/6'26\nT-4.50\nPHARBOR MARKET\nLPets\n^\n",
            &mapping,
        )
        .await;
    assert_eq!(result["imported"], 1, "{result}");
    let text = String::from_utf8(books.files()[0].clone()).expect("text");
    let declared = text
        .lines()
        .find(|line| line.starts_with("account expenses:animals"))
        .unwrap_or_else(|| panic!("not declared: {text}"));
    assert!(declared.contains("original: Pets"), "{declared}");
    books.undoes("1 transaction imported", &before).await;
}

/// An import into several files, each of which it also puts in date order, is
/// one change: undoing it takes the entries out and the old order back.
#[tokio::test]
async fn an_import_that_sorts_the_files_it_touches_is_undone_whole() {
    let main = format!(
        "{MAIN}\n2026-12-04 By hand, out of order\n    expenses:groceries   $2.00\n    \
         assets:checking\n"
    );
    let mut books = Books::with(&main);
    // Last year's file, out of order too, with Windows line endings.
    std::fs::write(
        books.path("cards/visa.journal"),
        "2025-06-09 Later\r\n    expenses:groceries  $4.50\r\n    assets:checking\r\n\r\n\
         2025-06-02 Sooner\r\n    expenses:groceries  $1.50\r\n    assets:checking",
    )
    .expect("write");
    std::fs::write(
        books.path("ledgeline.toml"),
        "[ui]\nautoSortJournal = true\n",
    )
    .expect("write");
    books.state =
        AppState::from_journal_path(books.path("main.journal")).expect("the books open again");
    let before = books.files();

    let qif = "!Account\nNChecking\nTBank\n^\n!Type:Bank\n\
        D6/5'25\nT-4.50\nCX\nPHARBOR MARKET\nLFood\n^\n\
        D12/6'26\nT-5.50\nPPIER 9\nLFood\n^\n";
    let result = books.import(qif).await;
    assert_eq!(result["imported"], 2, "{result}");
    assert!(
        result["ordering"]["sorted"].as_u64() > Some(1),
        "both files are sorted: {result}"
    );
    let after = books.files();
    assert_ne!(after[0], before[0], "the main file is written");
    assert_ne!(after[1], before[1], "last year's file is written");
    let dates = |text: &[u8]| -> Vec<String> {
        String::from_utf8_lossy(text)
            .lines()
            .filter(|line| line.starts_with("20"))
            .map(|line| line[..10].to_string())
            .collect()
    };
    for text in &after {
        assert!(dates(text).is_sorted(), "{}", String::from_utf8_lossy(text));
    }
    books.undoes("2 transactions imported", &before).await;
}

#[tokio::test]
async fn an_outside_change_is_refused_and_kept() {
    let books = Books::open();
    let index = books.index("Corner Shop | weekly").await;
    let uri = format!("/api/transactions/{index}");
    for name in ["One", "Two"] {
        books
            .ok("PATCH", &uri, Some(json!({ "description": name })))
            .await;
    }
    let visa = format!("/api/transactions/{}", books.index("Blue Café").await);
    books
        .ok("PATCH", &visa, Some(json!({ "description": "Three" })))
        .await;

    let mut theirs = std::fs::read(books.path("main.journal")).expect("readable");
    theirs.extend_from_slice(b"\n; theirs\n");
    std::fs::write(books.path("main.journal"), &theirs).expect("their save");

    let waiting = books.waiting().await;
    let (status, refused) = books.undo(&waiting[1]["id"]).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(
        refused,
        "main.journal has changed since, so this can no longer be undone"
    );
    assert_eq!(books.files()[0], theirs, "their file is untouched");
    // The change before it can't be reached either; the one to the other file
    // still can.
    let left = books.waiting().await;
    assert_eq!(left.len(), 1);
    assert_eq!(left[0]["what"], "Renamed to Three");
    assert_eq!(books.undo(&left[0]["id"]).await.0, StatusCode::OK);
}

/// Another program saving the very same text changes nothing worth refusing,
/// though the file is a different one.
#[tokio::test]
async fn the_same_text_saved_by_something_else_is_still_undone() {
    let books = Books::open();
    let before = books.files();
    let index = books.index("Corner Shop | weekly").await;
    let patch = json!({ "description": "One" });
    books
        .ok("PATCH", &format!("/api/transactions/{index}"), Some(patch))
        .await;
    let copy = books.path("copy");
    std::fs::copy(books.path("main.journal"), &copy).expect("copy");
    std::fs::rename(&copy, books.path("main.journal")).expect("rename");
    books.undoes("Renamed to One", &before).await;
}

#[tokio::test]
async fn only_the_last_twenty_are_kept_and_they_walk_back_in_order() {
    let books = Books::open();
    let index = books.index("Corner Shop | weekly").await;
    let uri = format!("/api/transactions/{index}");
    let mut states = vec![books.files()];
    for k in 1..=25 {
        let patch = json!({ "description": format!("Shop {k}") });
        books.ok("PATCH", &uri, Some(patch)).await;
        states.push(books.files());
    }
    let waiting = books.waiting().await;
    assert_eq!(waiting.len(), 20);
    assert_eq!(waiting[0]["what"], "Renamed to Shop 25");
    assert_eq!(waiting[19]["what"], "Renamed to Shop 6");

    // An older one has to wait for the ones made on top of it.
    let (status, refused) = books.undo(&waiting[3]["id"]).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(
        refused,
        "undo the later change to the same file first: Renamed to Shop 25"
    );

    let mut next = waiting[0].clone();
    for back in 1..=20 {
        let (status, undone) = books.undo(&next["id"]).await;
        assert_eq!(status, StatusCode::OK, "{undone}");
        assert_eq!(books.files(), states[25 - back]);
        next = undone["next"].clone();
    }
    assert_eq!(next, Value::Null, "nothing left to undo");
    assert_eq!(books.waiting().await, Vec::<Value>::new());
}

#[tokio::test]
async fn an_undone_change_and_one_never_made_are_not_found() {
    let books = Books::open();
    let index = books.index("Corner Shop | weekly").await;
    let deleted = books
        .ok("DELETE", &format!("/api/transactions/{index}"), None)
        .await;
    let id = &deleted["undo"]["id"];
    assert_eq!(books.undo(id).await.0, StatusCode::OK);
    assert_eq!(books.undo(id).await.0, StatusCode::NOT_FOUND);
    assert_eq!(books.undo(&json!(1)).await.0, StatusCode::NOT_FOUND);
    assert_eq!(books.undo(&json!("x")).await.0, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn a_change_to_other_books_is_not_there_to_undo() {
    let (books, other) = (Books::open(), Books::open());
    let index = books.index("Corner Shop | weekly").await;
    let deleted = books
        .ok("DELETE", &format!("/api/transactions/{index}"), None)
        .await;
    let after = books.files();
    books
        .state
        .rebind_editor(other.path("main.journal"))
        .expect("opens the other books");
    assert_eq!(books.waiting().await, Vec::<Value>::new());
    let (status, _) = books.undo(&deleted["undo"]["id"]).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(books.files(), after);
}

#[tokio::test]
async fn books_that_cannot_be_edited_have_nothing_to_undo() {
    let journal = ledgeline_core::parse_journal(VISA, "visa.journal").expect("parses");
    let state = AppState::from_journal(&journal);
    for (method, body) in [("GET", ""), ("POST", "{\"id\":1}")] {
        let request = Request::builder()
            .method(method)
            .uri("/api/edit/undo")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body))
            .expect("request builds");
        assert_eq!(answer(&state, request).await.0, StatusCode::NOT_IMPLEMENTED);
    }
}

/// A linked file is written through to where it really is, and stays a link.
#[cfg(unix)]
#[tokio::test]
async fn a_linked_file_is_undone_through_the_link() {
    let books = Books::open();
    let real = books.path("cards/real.journal");
    std::fs::rename(books.path("cards/visa.journal"), &real).expect("move");
    std::os::unix::fs::symlink("real.journal", books.path("cards/visa.journal")).expect("link");
    books.state.reopen_editor().expect("bound").expect("reads");
    let before = books.files();
    let index = books.index("Blue Café").await;
    let patch = json!({ "description": "Blue Bottle" });
    books
        .ok("PATCH", &format!("/api/transactions/{index}"), Some(patch))
        .await;
    books.undoes("Renamed to Blue Bottle", &before).await;
    let link = std::fs::symlink_metadata(books.path("cards/visa.journal")).expect("there");
    assert!(link.file_type().is_symlink());
}
