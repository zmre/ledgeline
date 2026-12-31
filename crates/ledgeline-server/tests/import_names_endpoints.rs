//! What a whole-book import writes on accounts, in the same save as its
//! entries: declarations with the source's own descriptions, and an
//! `original:` tag for each name the next import must know again.
//!
//! hledger reads the results when `LEDGELINE_HLEDGER_IMPORT_CHECK` is set.

mod common;

use axum::body::Body;
use axum::http::{HeaderName, Request, StatusCode, header};
use common::fixtures_dir;
use http_body_util::BodyExt;
use ledgeline::{AppState, router_with_state};
use serde_json::{Map, Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

const FILENAME: &str = "x-ledgeline-filename";
const COMMIT: &str = "/api/import/qb-journal/commit";

struct Tree {
    dir: TempDir,
    state: AppState,
}

impl Tree {
    fn new(files: &[(&str, &str)]) -> Self {
        common::use_built_workbook_worker();
        let dir = TempDir::new().expect("temp dir");
        for (name, text) in files {
            std::fs::write(dir.path().join(name), text).expect("write");
        }
        let state = AppState::from_journal_path(dir.path().join(files[0].0)).expect("opens");
        Self { dir, state }
    }

    fn router(&self) -> axum::Router {
        router_with_state(self.state.clone())
    }

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.dir.path().join(name)).expect("readable")
    }

    /// Every file in the folder, by name.
    fn all(&self) -> Vec<(String, String)> {
        let mut files: Vec<(String, String)> = std::fs::read_dir(self.dir.path())
            .expect("a folder")
            .map(|entry| {
                let name = entry.expect("an entry").file_name();
                let name = name.to_string_lossy().into_owned();
                let text = self.read(&name);
                (name, text)
            })
            .collect();
        files.sort();
        files
    }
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

async fn stage(tree: &Tree, name: &str, bytes: Vec<u8>) -> String {
    let (status, body) = upload(tree, name, bytes).await;
    assert_eq!(status, StatusCode::OK, "{name}: {body}");
    body["stageId"].as_str().expect("stageId").to_string()
}

async fn preview(tree: &Tree, stage_id: &str) -> Value {
    let (status, body) = get(tree, &format!("/api/import/qb-journal/{stage_id}")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body
}

fn mapping(answers: &[(&str, &str)]) -> Value {
    let answers: Map<String, Value> = answers
        .iter()
        .map(|(name, account)| ((*name).to_string(), json!({ "account": account })))
        .collect();
    Value::Object(answers)
}

async fn commit(tree: &Tree, stage_id: &str, mapping: Value) -> (StatusCode, Value) {
    let body = json!({ "stageId": stage_id, "mapping": mapping });
    with_json(tree, "POST", COMMIT, body).await
}

async fn committed(tree: &Tree, stage_id: &str, mapping: Value) -> Value {
    let (status, result) = commit(tree, stage_id, mapping).await;
    assert_eq!(status, StatusCode::OK, "{result}");
    result
}

/// What hledger, and hledger 1 when there is one, prints about `tree`'s
/// journal. Empty when neither is asked.
fn hledger_says(tree: &Tree, args: &[&str]) -> Vec<String> {
    if std::env::var_os("LEDGELINE_HLEDGER_IMPORT_CHECK").is_none() {
        return Vec::new();
    }
    ["hledger", "hledger1"]
        .into_iter()
        .filter_map(|hledger| {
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
                "{hledger}: {stderr}\n{:?}",
                tree.all()
            );
            Some(String::from_utf8_lossy(&output.stdout).into_owned())
        })
        .collect()
}

fn hledger_accepts(tree: &Tree) {
    hledger_says(tree, &["check"]);
}

fn unmapped(preview: &Value) -> Vec<&str> {
    let names = preview["unmappedAccounts"].as_array().expect("unmapped");
    names.iter().filter_map(Value::as_str).collect()
}

fn qif(records: &str) -> Vec<u8> {
    format!(
        "!Account\nNChecking\nDJoint account\nTBank\n^\n!Type:Cat\nNFood\nDGroceries; and snacks\nE\n^\n\
         NMeals, Travel\nE\n^\nNMeals Travel\nE\n^\n!Account\nNChecking\nTBank\n^\n!Type:Bank\n{records}"
    )
    .into_bytes()
}

fn record(date: &str, amount: &str, payee: &str, to: &str) -> String {
    format!("D{date}\nT{amount}\nP{payee}\nL{to}\n^\n")
}

const MAIN: &str = "include accounts.journal\n\n\
                    2025-12-01 opening\n    assets:cash  $1.00\n    equity:opening\n";
const ACCOUNTS: &str =
    "account assets:cash  ; type: C\naccount equity:opening\naccount expenses:food\n";

#[tokio::test]
async fn one_save_declares_remembers_and_records() {
    let tree = Tree::new(&[("main.journal", MAIN), ("accounts.journal", ACCOUNTS)]);
    let file = qif(&record("1/5/26", "-3.00", "Harbor Cafe", "Food"));
    let stage_id = stage(&tree, "books.qif", file.clone()).await;
    let answers = mapping(&[("Checking", "assets:bank:joint"), ("Food", "expenses:food")]);
    let result = committed(&tree, &stage_id, answers).await;
    assert_eq!(result["imported"], 1, "{result}");
    assert_eq!(result["notRemembered"], json!([]), "{result}");
    assert_eq!(
        result["declared"],
        json!({
            "declared": ["assets:bank:joint"],
            "tagged": ["expenses:food"],
            "skipped": [],
            "files": ["accounts.journal"],
        }),
        "{result}"
    );
    assert_eq!(
        tree.read("accounts.journal"),
        "account assets:cash  ; type: C\naccount equity:opening\n\
         account expenses:food  ; Groceries, and snacks, original: Food\n\
         account assets:bank:joint  ; Joint account, type: C, original: Checking\n"
    );
    assert!(tree.read("main.journal").contains("    assets:bank:joint"));
    hledger_accepts(&tree);
    for accounts in hledger_says(&tree, &["accounts", "tag:original=^Checking$"]) {
        assert_eq!(accounts, "assets:bank:joint\n");
    }

    // The same file again asks nothing and writes nothing.
    let before = tree.all();
    let again = stage(&tree, "books.qif", file).await;
    let body = preview(&tree, &again).await;
    assert!(unmapped(&body).is_empty(), "{body}");
    assert_eq!(body["idMatches"]["unchanged"], 1, "{body}");
    let result = committed(&tree, &again, json!({})).await;
    assert_eq!(result["imported"], 0, "{result}");
    assert_eq!(tree.all(), before);
}

#[tokio::test]
async fn names_that_differ_only_by_a_comma_stay_apart() {
    let tree = Tree::new(&[("main.journal", MAIN), ("accounts.journal", ACCOUNTS)]);
    let file = qif(&[
        record("1/5/26", "-3.00", "Harbor Cafe", "Meals, Travel"),
        record("1/6/26", "-4.00", "Night Train", "Meals Travel"),
    ]
    .concat());
    let stage_id = stage(&tree, "books.qif", file.clone()).await;
    let answers = mapping(&[
        ("Checking", "assets:bank:joint"),
        ("Meals, Travel", "expenses:away"),
        ("Meals Travel", "expenses:commute"),
    ]);
    committed(&tree, &stage_id, answers).await;
    let text = tree.read("accounts.journal");
    assert!(
        text.contains("account expenses:away  ; type: X, original: Meals%2C Travel\n"),
        "{text}"
    );
    assert!(
        text.contains("account expenses:commute  ; type: X, original: Meals Travel\n"),
        "{text}"
    );
    for (tag, account) in [
        ("tag:original=^Meals%2C Travel$", "expenses:away\n"),
        ("tag:original=^Meals Travel$", "expenses:commute\n"),
    ] {
        for accounts in hledger_says(&tree, &["accounts", tag]) {
            assert_eq!(accounts, account, "{tag}");
        }
    }
    for (account, total) in [("expenses:away", "$3.00"), ("expenses:commute", "$4.00")] {
        for said in hledger_says(&tree, &["bal", "-N", "--format", "%(total)", account]) {
            assert_eq!(said.trim(), total, "{account}");
        }
    }

    let again = stage(&tree, "books.qif", file).await;
    let body = preview(&tree, &again).await;
    assert!(unmapped(&body).is_empty(), "{body}");
    assert_eq!(body["idMatches"]["unchanged"], 2, "{body}");
    assert_eq!(body["idMatches"]["conflicting"], json!([]), "{body}");
}

#[tokio::test]
async fn a_name_with_a_comma_is_written_without_it_when_nothing_clashes() {
    let tree = Tree::new(&[("main.journal", MAIN), ("accounts.journal", ACCOUNTS)]);
    let file = qif(&record("1/5/26", "-3.00", "Harbor Cafe", "Meals, Travel"));
    let stage_id = stage(&tree, "books.qif", file.clone()).await;
    let answers = mapping(&[
        ("Checking", "assets:bank:joint"),
        ("Meals, Travel", "expenses:away"),
    ]);
    committed(&tree, &stage_id, answers).await;
    let text = tree.read("accounts.journal");
    assert!(
        text.contains("account expenses:away  ; type: X, original: Meals Travel\n"),
        "{text}"
    );
    let again = stage(&tree, "books.qif", file).await;
    assert!(unmapped(&preview(&tree, &again).await).is_empty());
}

#[tokio::test]
async fn every_source_remembers_its_names() {
    let files = [
        "qif/banktivity.qif",
        "qif/multi-account.qif",
        "qif/quicken-mac.qmtf",
        "single-entry/monarch.csv",
        "single-entry/copilot.csv",
        "single-entry/ynab-register.csv",
        "grouped-csv/xero-journal.csv",
        "grouped-csv/gnucash-multiline.csv",
        "grouped-csv/hledger-print.csv",
        "qb-journal/simple.xlsx",
    ];
    for path in files {
        let tree = Tree::new(&[(
            "main.journal",
            "commodity $1,000.00\n\n2025-12-01 opening\n    assets:cash  $1.00\n    equity:opening\n",
        )]);
        let name = path.rsplit('/').next().expect("a name");
        let bytes = std::fs::read(fixtures_dir().join("import").join(path)).expect("the fixture");
        let stage_id = stage(&tree, name, bytes.clone()).await;
        let uri = format!("/api/import/qb-journal/{stage_id}?mode=rename");
        let (status, body) = get(&tree, &uri).await;
        assert_eq!(status, StatusCode::OK, "{path}: {body}");
        let names = unmapped(&body);
        assert!(!names.is_empty(), "{path}: {body}");
        // Never the source's own name, so that each needs a tag.
        let answers: Map<String, Value> = names
            .iter()
            .map(|name| {
                let suggested = body["suggestedAccounts"][*name].as_str();
                let account = format!("{}:mine", suggested.unwrap_or("equity:other"));
                ((*name).to_string(), json!({ "account": account }))
            })
            .collect();
        let count = answers.len();
        let request = json!({ "stageId": stage_id, "mode": "rename", "mapping": answers });
        let (status, result) = with_json(&tree, "POST", COMMIT, request).await;
        assert_eq!(status, StatusCode::OK, "{path}: {result}");
        assert_eq!(result["notRemembered"], json!([]), "{path}: {result}");
        let text = tree.read("main.journal");
        assert!(text.contains("original: "), "{path}: {text}");
        assert!(!text.contains("alias "), "{path}: {text}");
        hledger_accepts(&tree);

        let again = stage(&tree, name, bytes).await;
        let uri = format!("/api/import/qb-journal/{again}?mode=rename");
        let (_, body) = get(&tree, &uri).await;
        assert!(unmapped(&body).is_empty(), "{path} ({count}): {body}");
        assert_eq!(body["idMatches"]["new"], 0, "{path}: {body}");
        assert_eq!(
            body["idMatches"]["conflicting"],
            json!([]),
            "{path}: {body}"
        );
    }
}

#[tokio::test]
async fn a_failure_leaves_every_file_as_it_was() {
    let tree = Tree::new(&[("main.journal", MAIN), ("accounts.journal", ACCOUNTS)]);
    let file = qif(&record("1/5/26", "-3.00", "Harbor Cafe", "Food"));
    let stage_id = stage(&tree, "books.qif", file).await;
    let answers = mapping(&[("Checking", "assets:bank:joint"), ("Food", "expenses:food")]);

    // A name with no answer.
    let before = tree.all();
    let one = mapping(&[("Checking", "assets:bank:joint")]);
    let (status, body) = commit(&tree, &stage_id, one).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(tree.all(), before);

    // Another program writes either file in between.
    for name in ["main.journal", "accounts.journal"] {
        let changed = format!("{}; a note\n", tree.read(name));
        std::fs::write(tree.dir.path().join(name), &changed).expect("write");
        let before = tree.all();
        let (status, body) = commit(&tree, &stage_id, answers.clone()).await;
        assert_eq!(status, StatusCode::CONFLICT, "{name}: {body}");
        assert_eq!(tree.all(), before, "{name}");
    }

    committed(&tree, &stage_id, answers).await;
    assert!(tree.read("accounts.journal").contains("original: Checking"));
    hledger_accepts(&tree);
}

#[tokio::test]
async fn aliases_from_an_earlier_import_keep_working_unchanged() {
    let main = format!("alias Checking = assets:bank:joint\nalias Food = expenses:food\n{MAIN}");
    let tree = Tree::new(&[("main.journal", &main), ("accounts.journal", ACCOUNTS)]);
    let file = qif(&record("1/5/26", "-3.00", "Harbor Cafe", "Food"));
    let stage_id = stage(&tree, "books.qif", file).await;
    assert!(unmapped(&preview(&tree, &stage_id).await).is_empty());
    let result = committed(&tree, &stage_id, json!({})).await;
    assert_eq!(result["imported"], 1, "{result}");
    assert_eq!(result["declared"]["declared"], json!([]), "{result}");
    assert_eq!(result["declared"]["tagged"], json!([]), "{result}");
    assert_eq!(tree.read("accounts.journal"), ACCOUNTS);
    assert!(tree.read("main.journal").starts_with(&main));
    hledger_accepts(&tree);
}

#[tokio::test]
async fn answers_that_cannot_be_written_are_refused() {
    let tree = Tree::new(&[("main.journal", MAIN), ("accounts.journal", ACCOUNTS)]);
    let file = qif(&record("1/5/26", "-3.00", "Harbor Cafe", "Food"));
    let stage_id = stage(&tree, "books.qif", file).await;
    let before = tree.all();
    for (answers, says) in [
        (
            json!({"Rent": {"account": "expenses:rent"}}),
            "is not a name in this",
        ),
        (
            json!({"Food": {"account": "expenses:food  ; x"}}),
            "can't be written as an account name",
        ),
        (
            json!({"Food": {"account": ""}}),
            "can't be written as an account name",
        ),
        (
            json!({"Food": {"account": "expenses:food", "type": "Q"}}),
            "is not an account type",
        ),
    ] {
        let (status, body) = commit(&tree, &stage_id, answers.clone()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{answers}: {body}");
        assert!(
            body.as_str().is_some_and(|text| text.contains(says)),
            "{answers}: {body}"
        );
        assert_eq!(tree.all(), before);
    }
}

#[tokio::test]
async fn an_alias_in_an_included_file_stops_at_its_end() {
    // The parent has an account of its own called Food.
    let main = "include names.journal\n\n\
                2025-12-01 own\n    Food  $1.00\n    equity:opening\n";
    let names = "alias Food = expenses:food\nalias Checking = assets:bank:joint\n\n\
                 2025-11-01 inside\n    Food  $2.00\n    equity:opening\n";
    let tree = Tree::new(&[("main.journal", main), ("names.journal", names)]);
    for accounts in hledger_says(&tree, &["accounts", "ood"]) {
        assert_eq!(accounts, "Food\nexpenses:food\n");
    }
    let file = qif(&record("1/5/26", "-3.00", "Harbor Cafe", "Food"));
    let stage_id = stage(&tree, "books.qif", file).await;
    committed(&tree, &stage_id, json!({})).await;
    // The entries are written under the final names, so where the alias stops
    // makes no difference to them, nor they to the parent's own account.
    for (account, total) in [("^Food$", "$1.00"), ("^expenses:food$", "$5.00")] {
        for said in hledger_says(&tree, &["bal", "-N", "--format", "%(total)", account]) {
            assert_eq!(said.trim(), total, "{account}: {:?}", tree.all());
        }
    }
}

/// Everything hledger prints about the entries of `tree`'s journal.
fn entries_as_hledger_reads_them(tree: &Tree) -> Vec<String> {
    hledger_says(tree, &["print", "-x"])
}

#[tokio::test]
async fn the_journal_reads_the_same_after_its_aliases_move_onto_the_accounts() {
    // An import made this; `Shop` is the user's own shorthand, and bank lines
    // are filed under `Dining`.
    let main = "include accounts.journal\n\
                alias Checking = assets:bank:joint\n\
                alias Food = expenses:food\n\
                alias Shop = expenses:shop\n\
                alias Dining = expenses:dining\n\n\
                2025-12-01 opening\n    assets:cash  $1.00\n    equity:opening\n\n\
                2025-12-02 own\n    Shop  $1.00\n    assets:cash\n";
    let rules = "fields date, amount, description\naccount1 assets:bank:joint\naccount2 Dining\n";
    let tree = Tree::new(&[
        ("main.journal", main),
        ("accounts.journal", ACCOUNTS),
        ("bank.csv.rules", rules),
    ]);
    let file = qif(&record("1/5/26", "-3.00", "Harbor Cafe", "Food"));
    let stage_id = stage(&tree, "books.qif", file.clone()).await;
    committed(&tree, &stage_id, json!({})).await;
    let read = entries_as_hledger_reads_them(&tree);
    let before = tree.all();

    // Asking changes nothing.
    let uri = "/api/import/original-names";
    let (status, plan) = get(&tree, uri).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    assert_eq!(
        plan["moved"],
        json!([
            {"name": "Checking", "account": "assets:bank:joint", "journalId": "main.journal", "line": 2},
            {"name": "Food", "account": "expenses:food", "journalId": "main.journal", "line": 3},
        ])
    );
    let kept: Vec<(&str, &str)> = plan["kept"]
        .as_array()
        .expect("kept")
        .iter()
        .filter_map(|alias| Some((alias["name"].as_str()?, alias["reason"].as_str()?)))
        .collect();
    assert_eq!(kept, [("Dining", "rules"), ("Shop", "entries")], "{plan}");
    assert_eq!(plan["declared"], json!(["assets:bank:joint"]));
    assert_eq!(plan["tagged"], json!(["expenses:food"]));
    assert_eq!(tree.all(), before);

    let (status, done) = with_json(&tree, "POST", uri, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{done}");
    assert_eq!(done, plan);
    let text = tree.read("main.journal");
    assert!(
        text.starts_with(
            "include accounts.journal\nalias Shop = expenses:shop\nalias Dining = expenses:dining\n\n"
        ),
        "{text}"
    );
    let accounts = tree.read("accounts.journal");
    assert!(
        accounts.contains("account expenses:food  ; original: Food\n"),
        "{accounts}"
    );
    assert!(accounts.contains("original: Checking"), "{accounts}");
    assert_eq!(entries_as_hledger_reads_them(&tree), read);

    // The file is still known, and there is nothing left to move.
    let again = stage(&tree, "books.qif", file).await;
    let body = preview(&tree, &again).await;
    assert!(unmapped(&body).is_empty(), "{body}");
    assert_eq!(body["idMatches"]["unchanged"], 1, "{body}");
    let after = tree.all();
    let (status, done) = with_json(&tree, "POST", uri, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{done}");
    assert_eq!(done["moved"], json!([]));
    assert_eq!(tree.all(), after);
}

#[tokio::test]
async fn a_failed_alias_move_leaves_every_file_as_it_was() {
    let main = format!("alias Food = expenses:food\n{MAIN}");
    let tree = Tree::new(&[("main.journal", &main), ("accounts.journal", ACCOUNTS)]);
    let changed = format!("{ACCOUNTS}; a note\n");
    std::fs::write(tree.dir.path().join("accounts.journal"), changed).expect("write");
    let before = tree.all();
    let uri = "/api/import/original-names";
    let (status, body) = with_json(&tree, "POST", uri, json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(tree.all(), before);
}

/// Take out of `body` what differs with the journal's text: which reading of it
/// this is, and the tags a posting has from its account.
fn forget_text(body: &mut Value) {
    match body {
        Value::Object(fields) => {
            for name in ["generation", "fingerprint"] {
                fields.remove(name);
            }
            fields.values_mut().for_each(forget_text);
        }
        Value::Array(items) => {
            items.retain(|item| item[0] != "original");
            items.iter_mut().for_each(forget_text);
        }
        _ => {}
    }
}

/// The tags are the import's own notes. Review, matching, the breakdowns and
/// the tags offered while typing say the same with them and without.
#[tokio::test]
async fn name_tags_change_nothing_outside_the_import() {
    let book = "\
account assets:checking        ; type: C, original: Everyday%2C Joint
account assets:savings         ; type: C, original: Rainy Day
account expenses:groceries     ; type: X, original: Food, original: Food:Market
account expenses:unknown       ; type: X, original: Misc

2026-05-02 * Corner Shop
    expenses:groceries      $12.50
    assets:checking

2026-05-03 Corner Shop
    expenses:unknown         $8.25
    assets:checking

2026-05-04 To savings
    assets:checking       $-500.00
    expenses:unknown       $500.00

2026-05-05 From checking
    assets:savings         $500.00
    expenses:unknown      $-500.00
";
    let bare: String = book
        .lines()
        .map(|line| line.split(", original:").next().unwrap_or(line))
        .flat_map(|line| [line, "\n"])
        .collect();
    let (tagged, plain) = (
        Tree::new(&[("main.journal", book)]),
        Tree::new(&[("main.journal", &bare)]),
    );
    for uri in [
        "/api/review/queue?kind=unknowns&today=2026-05-31",
        "/api/review/queue?kind=recents&today=2026-05-31",
        "/api/matches?today=2026-05-31",
        "/api/journal/summary",
        "/api/insights?start=2026-05-01&end=2026-05-31",
        "/api/tags",
    ] {
        let ((status, mut with), (_, mut without)) =
            (get(&tagged, uri).await, get(&plain, uri).await);
        assert_eq!(status, StatusCode::OK, "{uri}: {with}");
        for body in [&mut with, &mut without] {
            forget_text(body);
        }
        assert_eq!(with, without, "{uri}");
    }
}
