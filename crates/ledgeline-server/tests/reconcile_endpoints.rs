//! `/api/reconcile/*`: a statement from the first look to the finished entry,
//! what it refuses, and the way back. Files are read as they are on disk, and
//! with `LEDGELINE_HLEDGER_IMPORT_CHECK=1` every finished journal is given to
//! `hledger` and `hledger1`.

mod common;

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt;
use ledgeline::{AppDirs, AppState, router_with_state};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use tempfile::TempDir;
use tower::ServiceExt;

const CHECKING: &str = "assets:bank:checking";
const VISA: &str = "liabilities:visa";

const MAIN: &str = "\
account assets:bank:checking   ; type: C
account liabilities:visa       ; type: L
account expenses:food          ; type: X
commodity $1,000.00

include cards/visa.journal

2026-03-01 * Pay
    assets:bank:checking        $1000.00
    income:pay

2026-03-10 Corner Shop  ; id:b1
    expenses:food                 $42.12
    assets:bank:checking

2026-03-12 * (1007) Landlord
    expenses:rent                $300.00
    assets:bank:checking        $-300.00  ; first half

2026-03-20 Bookshop
    expenses:books                 $7.00
    assets:bank:checking

2026-04-02 Cafe
    expenses:food                  $4.00
    assets:bank:checking
";

const CARD: &str = "\
2026-03-05 Bistro
    expenses:food                 $54.12
    liabilities:visa

2026-03-15 Tailor
    expenses:clothes              $31.00
    liabilities:visa
";

struct Books {
    dir: TempDir,
    state: AppState,
}

impl Books {
    fn open() -> Self {
        Self::with(MAIN, &[])
    }

    fn with(main: &str, more: &[(&str, &str)]) -> Self {
        let dir = TempDir::new().expect("temp dir");
        std::fs::create_dir(dir.path().join("cards")).expect("folder");
        for (name, text) in [("main.journal", main), ("cards/visa.journal", CARD)]
            .iter()
            .chain(more)
        {
            std::fs::write(dir.path().join(name), text).expect("write");
        }
        let state = Self::state(dir.path());
        Self { dir, state }
    }

    /// Nothing of this machine's own is read: settings and the device's id are
    /// in the folder too.
    fn state(dir: &Path) -> AppState {
        let dirs = AppDirs::under(dir.join("app"));
        dirs.create_all().expect("app dirs");
        AppState::from_journal_path(dir.join("main.journal"))
            .expect("the books open")
            .with_app_dirs(dirs)
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn text(&self) -> String {
        std::fs::read_to_string(self.path("main.journal")).expect("readable")
    }

    fn files(&self) -> [String; 2] {
        ["main.journal", "cards/visa.journal"]
            .map(|name| std::fs::read_to_string(self.path(name)).expect("readable"))
    }

    /// The hidden files beside the journal.
    fn drafts(&self) -> Vec<PathBuf> {
        std::fs::read_dir(self.dir.path())
            .expect("lists")
            .map(|entry| entry.expect("entry").path())
            .filter(|path| {
                path.file_name()
                    .is_some_and(|name| name.to_string_lossy().starts_with(".ledgeline-reconcile-"))
            })
            .collect()
    }

    async fn send(&self, method: &str, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
        send(&self.state, method, uri, body).await
    }

    async fn ok(&self, method: &str, uri: &str, body: Option<Value>) -> Value {
        let (status, answer) = self.send(method, uri, body).await;
        assert!(status.is_success(), "{method} {uri}: {status} {answer}");
        answer
    }

    async fn refused(&self, method: &str, uri: &str, body: Option<Value>) -> (StatusCode, String) {
        let before = self.files();
        let (status, answer) = self.send(method, uri, body).await;
        assert!(
            status.is_client_error(),
            "{method} {uri}: {status} {answer}"
        );
        assert_eq!(self.files(), before, "a refusal writes nothing");
        let words = answer.as_str().unwrap_or_default().to_string();
        assert!(
            !words.contains(&*self.dir.path().to_string_lossy()),
            "{words}"
        );
        (status, words)
    }

    async fn session(&self, account: &str, date: &str, more: &str) -> Value {
        let uri = format!("/api/reconcile/session?account={account}&commodity=$&date={date}{more}");
        self.ok("GET", &uri, None).await
    }

    /// The request that ticks `names` against `statement` cents.
    async fn ticking(&self, account: &str, date: &str, statement: i64, names: &[&str]) -> Value {
        let session = self.session(account, date, "").await;
        ticking(&session, statement, |row| {
            names.contains(&row["description"].as_str().unwrap_or_default())
        })
    }

    async fn finish(&self, request: &Value) -> Value {
        let done = self
            .ok("POST", "/api/reconcile/finish", Some(request.clone()))
            .await;
        self.hledger_accepts();
        done
    }

    async fn undo(&self, undo: &Value) {
        self.ok("POST", "/api/edit/undo", Some(json!({ "id": undo["id"] })))
            .await;
    }

    /// The entry `description` names, as an edit addresses it.
    async fn entry(&self, description: &str) -> Value {
        let index = self
            .ok("GET", "/transactions", None)
            .await
            .as_array()
            .expect("transactions")
            .iter()
            .find(|txn| txn["tdescription"] == description)
            .unwrap_or_else(|| panic!("no {description}"))["tindex"]
            .clone();
        let item = self
            .ok("GET", &format!("/api/review/item/{index}"), None)
            .await;
        json!({ "index": index, "fingerprint": item["item"]["fingerprint"] })
    }

    fn hledger_accepts(&self) {
        if std::env::var_os("LEDGELINE_HLEDGER_IMPORT_CHECK").is_none() {
            return;
        }
        for hledger in ["hledger", "hledger1"] {
            let output = match std::process::Command::new(hledger)
                .args(["-n", "-f"])
                .arg(self.path("main.journal"))
                .arg("check")
                .output()
            {
                Ok(output) => output,
                Err(error) if hledger == "hledger1" => {
                    eprintln!("no hledger1 here: {error}");
                    continue;
                }
                Err(error) => panic!("{hledger} runs: {error}"),
            };
            assert!(
                output.status.success(),
                "{hledger}: {}\n{}",
                String::from_utf8_lossy(&output.stderr),
                self.text()
            );
        }
    }
}

async fn send(
    state: &AppState,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let request = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::CONTENT_TYPE, "application/json")
        .body(body.map_or_else(Body::empty, |body| Body::from(body.to_string())))
        .expect("request builds");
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

fn cents(cents: i64) -> Value {
    json!({ "mantissa": cents.to_string(), "places": 2 })
}

fn rows(session: &Value) -> &Vec<Value> {
    session["rows"].as_array().expect("rows")
}

fn ticking(session: &Value, statement: i64, ticked: impl Fn(&Value) -> bool) -> Value {
    let ids: Vec<&Value> = rows(session)
        .iter()
        .filter(|row| ticked(row))
        .map(|row| &row["id"])
        .collect();
    json!({
        "account": session["account"],
        "commodity": session["commodity"],
        "date": session["date"],
        "statement": cents(statement),
        "ticked": ids,
        "revision": session["revision"],
    })
}

/// `request` with `key` set to `value`.
fn with(mut request: Value, key: &str, value: Value) -> Value {
    request[key] = value;
    request
}

/// March, with the rent check still out: $957.88 less $7.00.
const MARCH: [&str; 3] = ["Pay", "Corner Shop", "Bookshop"];
const MARCH_CENTS: i64 = 95_088;

#[tokio::test]
async fn a_statement_from_first_look_to_finished_and_back() {
    let books = Books::open();
    let start = books.files();
    let listed = books
        .ok("GET", "/api/reconcile/accounts?today=2026-04-03", None)
        .await;
    assert_eq!(listed["suggestedDate"], "2026-03-31");
    assert_eq!(listed["canFinish"], true);
    let accounts = listed["accounts"].as_array().expect("accounts");
    assert_eq!(accounts.len(), 2, "{listed}");
    assert_eq!(
        accounts[0],
        json!({
            "account": CHECKING, "commodity": "$", "kind": "bank", "owed": false,
            "reconciled": null, "changed": false, "entriesSince": 5,
            "balance": cents(64_688), "lastEntry": "2026-04-02", "draft": null,
        })
    );
    assert_eq!(
        (&accounts[1]["kind"], &accounts[1]["owed"]),
        (&json!("card"), &json!(true))
    );

    let session = books.session(CHECKING, "2026-03-31", "").await;
    assert_eq!(session["previous"], Value::Null);
    assert_eq!(session["statement"], Value::Null);
    let shop = &rows(&session)[1];
    assert_eq!(
        (
            &shop["description"],
            &shop["posting"],
            &shop["others"],
            &shop["quantity"]
        ),
        (
            &json!("Corner Shop"),
            &json!(1),
            &json!(["expenses:food"]),
            &cents(-4_212)
        )
    );
    assert_eq!(
        (
            &shop["group"],
            &shop["status"],
            &shop["fromBank"],
            &shop["ticked"]
        ),
        (
            &json!("current"),
            &json!("unmarked"),
            &json!(true),
            &json!(false)
        )
    );
    assert_eq!(rows(&session)[2]["code"], "1007");
    assert_eq!(rows(&session)[4]["group"], "after");

    let request = ticking(&session, MARCH_CENTS, |row| {
        MARCH.contains(&row["description"].as_str().expect("text"))
    });
    let done = books.finish(&request).await;
    assert_eq!(
        (&done["ticked"], &done["marked"], &done["outstanding"]),
        (&json!(3), &json!(2), &json!(1))
    );
    assert_eq!(done["statement"], cents(MARCH_CENTS));
    assert_eq!(
        done["undo"]["what"],
        "Reconciled checking through Mar 31, 2026"
    );
    let text = books.text();
    assert!(
        text.contains("$-300.00  ; first half, outstanding:2026-03-31"),
        "{text}"
    );
    assert!(text.contains("statement:950.88"), "{text}");
    let closing = books
        .ok("GET", &format!("/api/transactions/{}", done["index"]), None)
        .await;
    assert!(
        closing.to_string().contains("Statement balance"),
        "{closing}"
    );

    // The next one starts there, with the check waiting.
    let next = books.session(CHECKING, "2026-04-30", "").await;
    assert_eq!(next["opening"], cents(MARCH_CENTS));
    assert_eq!(next["previous"]["statement"], cents(MARCH_CENTS));
    assert_eq!(rows(&next)[0]["group"], "waiting");
    let listed = books
        .ok("GET", "/api/reconcile/accounts?today=2026-04-03", None)
        .await;
    let reconciled = listed["accounts"]
        .as_array()
        .expect("accounts")
        .iter()
        .find(|one| one["account"] == CHECKING)
        .expect("listed")["reconciled"]
        .clone();
    assert_eq!(
        reconciled,
        json!({
            "date": "2026-03-31", "statement": cents(MARCH_CENTS), "state": "matches",
            "off": null, "index": done["index"],
        })
    );

    books.undo(&done["undo"]).await;
    assert_eq!(books.files(), start, "one undo takes it all back");
}

/// What is owed is typed as a positive number and is negative in the books.
#[tokio::test]
async fn a_card_s_statement_says_what_is_owed() {
    let books = Books::open();
    let request = books
        .ticking(VISA, "2026-03-31", 8_512, &["Bistro", "Tailor"])
        .await;
    let done = books.finish(&request).await;
    assert_eq!(done["statement"], cents(8_512));
    let text = books.files()[1].clone();
    assert!(text.contains("statement:-85.12"), "{text}");
    let next = books.session(VISA, "2026-04-30", "").await;
    assert_eq!(next["owed"], true);
    assert_eq!(next["previous"]["statement"], cents(8_512));
    assert_eq!(next["opening"], cents(-8_512));

    let wrong = books.ticking(VISA, "2026-04-30", -8_512, &[]).await;
    let explained = books
        .ok("POST", "/api/reconcile/explain", Some(wrong))
        .await;
    assert_eq!(explained["explanations"][0]["kind"], "statementSign");
    assert_eq!(
        explained["explanations"][0]["fix"],
        json!({ "type": "statement", "statement": cents(8_512) })
    );
}

#[tokio::test]
async fn nothing_is_finished_on_the_page_s_word() {
    let books = Books::open();
    let good = books
        .ticking(CHECKING, "2026-03-31", MARCH_CENTS, &MARCH)
        .await;
    let finish = |request: Value| books.refused("POST", "/api/reconcile/finish", Some(request));

    let (status, words) = finish(with(good.clone(), "statement", cents(MARCH_CENTS - 1))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(words.contains("$0.01 apart"), "{words}");
    let (status, _) = finish(with(good.clone(), "statement", Value::Null)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = finish(with(good.clone(), "revision", json!("older"))).await;
    assert_eq!(status, StatusCode::CONFLICT);
    let (status, _) = finish(with(good.clone(), "ticked", json!(["nobody"]))).await;
    assert_eq!(status, StatusCode::CONFLICT);
    let (status, _) = finish(with(good.clone(), "account", json!("assets:bank:chequing"))).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Pressed twice: the second finds it done.
    let once = books.finish(&good).await;
    let after = books.text();
    let (status, words) = finish(good).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert!(
        words.contains("already reconciled through Mar 31, 2026"),
        "{words}"
    );
    assert_eq!(books.text(), after);
    assert_eq!(once["ticked"], 3);
}

#[tokio::test]
async fn two_presses_at_once_write_one_statement() {
    let books = Books::open();
    let request = books
        .ticking(CHECKING, "2026-03-31", MARCH_CENTS, &MARCH)
        .await;
    let press = || books.send("POST", "/api/reconcile/finish", Some(request.clone()));
    let ((one, _), (two, _)) = tokio::join!(press(), press());
    let mut both = [one, two];
    both.sort();
    assert_eq!(both, [StatusCode::OK, StatusCode::CONFLICT]);
    assert_eq!(books.text().matches("Statement balance").count(), 1);
    books.hledger_accepts();
}

/// Saved by another program since the page read it.
#[tokio::test]
async fn a_file_that_changed_is_never_written_over() {
    let books = Books::open();
    let request = books
        .ticking(CHECKING, "2026-03-31", MARCH_CENTS, &MARCH)
        .await;
    let edited = MAIN.replace("$42.12", "$41.12");
    std::fs::write(books.path("main.journal"), &edited).expect("another program");
    let (status, _) = books
        .refused("POST", "/api/reconcile/finish", Some(request.clone()))
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(books.text(), edited);
    // Read again, it is told from what it was.
    let (status, _) = books
        .refused("POST", "/api/reconcile/finish", Some(request))
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
}

/// Choosing a category for an entry on the page is not a reason to start over.
#[tokio::test]
async fn an_edit_that_changes_nothing_on_the_statement_is_no_conflict() {
    let books = Books::open();
    let request = books
        .ticking(CHECKING, "2026-03-31", MARCH_CENTS, &MARCH)
        .await;
    let mut edit = books.entry("Bookshop").await;
    edit["ops"] = json!([{ "op": "setPostingAccount", "posting": 0, "account": "expenses:gifts" }]);
    books
        .ok(
            "POST",
            "/api/transactions/batch",
            Some(json!({ "edits": [edit] })),
        )
        .await;
    books.finish(&request).await;
}

#[tokio::test]
async fn ticks_are_kept_until_it_is_finished() {
    let books = Books::open();
    let draft = |request: &Value| {
        let mut draft = request.clone();
        draft.as_object_mut().expect("object").remove("revision");
        draft
    };
    let request = books
        .ticking(CHECKING, "2026-03-31", MARCH_CENTS, &MARCH)
        .await;
    let before = books.files();
    let saved = books
        .ok("PUT", "/api/reconcile/draft", Some(draft(&request)))
        .await;
    assert_eq!(saved, json!({ "ticked": 3 }));
    assert_eq!(books.files(), before, "the journal says nothing yet");
    assert_eq!(books.drafts().len(), 1);
    let listed = books
        .ok("GET", "/api/reconcile/accounts?today=2026-04-03", None)
        .await;
    assert_eq!(
        listed["accounts"][0]["draft"],
        json!({ "date": "2026-03-31", "ticked": 3 })
    );

    // Closed and opened again, with one of them corrected elsewhere.
    let edited = MAIN.replace("$42.12", "$41.12");
    std::fs::write(books.path("main.journal"), edited).expect("another program");
    let books = Books {
        state: Books::state(books.dir.path()),
        dir: books.dir,
    };
    let session = books.session(CHECKING, "2026-03-31", "").await;
    let kept = &session["draft"];
    assert_eq!(kept["statement"], cents(MARCH_CENTS));
    assert_eq!(kept["ticked"].as_array().map(Vec::len), Some(2));
    assert_eq!(kept["lost"].as_array().map(Vec::len), Some(1));
    assert_eq!(kept["lost"][0]["description"], "Corner Shop");
    assert_eq!(kept["lost"][0]["quantity"], cents(-4_212));

    // Sent again it stays lost; left out it is forgotten.
    let mut again = draft(&request);
    books
        .ok("PUT", "/api/reconcile/draft", Some(again.clone()))
        .await;
    let session = books.session(CHECKING, "2026-03-31", "").await;
    assert_eq!(session["draft"]["lost"].as_array().map(Vec::len), Some(1));
    again["ticked"] = session["draft"]["ticked"].clone();
    books.ok("PUT", "/api/reconcile/draft", Some(again)).await;
    let session = books.session(CHECKING, "2026-03-31", "").await;
    assert_eq!(session["draft"]["lost"], json!([]));

    let request = books
        .ticking(CHECKING, "2026-03-31", MARCH_CENTS + 100, &MARCH)
        .await;
    books.finish(&request).await;
    assert!(books.drafts().is_empty(), "nothing left to keep");
}

/// Two alike are ticked, one is deleted elsewhere, and the other is unticked.
/// It stays unticked, and the one that went is still named.
#[tokio::test]
async fn an_entry_that_was_unticked_does_not_come_back_ticked() {
    let twin = "2026-03-25 Baker\n    expenses:food  $4.00\n    assets:bank:checking\n\n";
    let books = Books::with(&format!("{MAIN}\n{twin}{twin}"), &[]);
    let both = books
        .ticking(CHECKING, "2026-03-31", MARCH_CENTS, &["Pay", "Baker"])
        .await;
    books
        .ok("PUT", "/api/reconcile/draft", Some(both.clone()))
        .await;
    std::fs::write(books.path("main.journal"), format!("{MAIN}\n{twin}")).expect("deleted");
    let books = Books {
        state: Books::state(books.dir.path()),
        dir: books.dir,
    };
    let session = books.session(CHECKING, "2026-03-31", "").await;
    assert_eq!(
        session["draft"]["ticked"].as_array().map(Vec::len),
        Some(2),
        "{session}"
    );
    let lost = session["draft"]["lost"][0]["id"].clone();
    let one = books
        .ticking(CHECKING, "2026-03-31", MARCH_CENTS, &["Pay"])
        .await;
    let saved = books
        .ok(
            "PUT",
            "/api/reconcile/draft",
            Some(with(one.clone(), "lost", json!([lost]))),
        )
        .await;
    assert_eq!(saved, json!({ "ticked": 1 }));
    let session = books.session(CHECKING, "2026-03-31", "").await;
    assert_eq!(session["draft"]["ticked"], one["ticked"]);
    assert_eq!(session["draft"]["lost"][0]["id"], lost);
}

/// March done over while April is half done: neither costs the other its ticks.
#[tokio::test]
async fn a_statement_done_again_and_the_next_one_are_both_kept() {
    let books = Books::open();
    let march = books
        .ticking(CHECKING, "2026-03-31", MARCH_CENTS, &MARCH)
        .await;
    books.finish(&march).await;
    let april = books
        .ticking(CHECKING, "2026-04-30", 1, &["Landlord"])
        .await;
    let again = books
        .session(CHECKING, "2026-03-31", "&reopen=2026-03-31")
        .await;
    let again = with(
        ticking(&again, MARCH_CENTS, |row| row["ticked"] == true),
        "reopen",
        json!("2026-03-31"),
    );
    let keep = async |request: &Value| {
        books
            .ok("PUT", "/api/reconcile/draft", Some(request.clone()))
            .await
    };
    let kept = async |date: &str, more: &str| {
        let draft = books.session(CHECKING, date, more).await["draft"].clone();
        (draft["date"].clone(), draft["reopen"].clone())
    };
    keep(&april).await;
    keep(&again).await;
    let next = (json!("2026-04-30"), Value::Null);
    let over = (json!("2026-03-31"), json!("2026-03-31"));
    assert_eq!(kept("2026-04-30", "").await, next);
    assert_eq!(kept("2026-03-31", "&reopen=2026-03-31").await, over);

    // Each is thrown away, or finished, by itself.
    let uri = format!("/api/reconcile/draft?account={CHECKING}&commodity=$&reopen=2026-03-31");
    assert_eq!(
        books.ok("DELETE", &uri, None).await,
        json!({ "removed": true })
    );
    assert_eq!(kept("2026-03-31", "&reopen=2026-03-31").await, next);
    keep(&again).await;
    books.finish(&again).await;
    assert_eq!(kept("2026-04-30", "").await, next);
    keep(&again).await;

    // Once April is done there is nothing left that March could be done again for.
    let session = books.session(CHECKING, "2026-04-30", "").await;
    let all = ticking(&session, 0, |_| true);
    let explained = books
        .ok("POST", "/api/reconcile/explain", Some(all.clone()))
        .await;
    let off: i64 = explained["difference"]["mantissa"]
        .as_str()
        .expect("text")
        .parse()
        .expect("cents");
    books.finish(&with(all, "statement", cents(-off))).await;
    assert!(books.drafts().is_empty(), "nothing left to keep");
}

/// The ticks were made for one day: finishing another one with them would
/// write a balance down for a statement that never said it.
#[tokio::test]
async fn finishing_a_day_the_ticks_were_not_made_for_is_refused() {
    let books = Books::open();
    let request = books
        .ticking(CHECKING, "2026-03-31", MARCH_CENTS, &MARCH)
        .await;
    let (status, _) = books
        .refused(
            "POST",
            "/api/reconcile/finish",
            Some(with(request, "date", json!("2026-03-30"))),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
}

/// A sync program or a virus scanner can hold the file. That is not the same
/// as there being nothing in it.
#[cfg(unix)]
#[tokio::test]
async fn ticks_that_cannot_be_read_are_not_saved_over() {
    use std::os::unix::fs::PermissionsExt as _;
    let books = Books::open();
    let request = books
        .ticking(CHECKING, "2026-03-31", MARCH_CENTS, &MARCH)
        .await;
    books
        .ok("PUT", "/api/reconcile/draft", Some(request.clone()))
        .await;
    let file = books.drafts().remove(0);
    let kept = std::fs::read(&file).expect("readable");
    let allow = |mode| {
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(mode)).expect("allowed");
    };
    allow(0o000);
    let session = format!("/api/reconcile/session?account={CHECKING}&commodity=$&date=2026-03-31");
    for (method, uri, body) in [
        ("GET", session.as_str(), None),
        ("GET", "/api/reconcile/accounts", None),
        (
            "PUT",
            "/api/reconcile/draft",
            Some(with(request, "ticked", json!([]))),
        ),
    ] {
        let (status, words) = books.send(method, uri, body).await;
        assert_eq!(
            status,
            StatusCode::INTERNAL_SERVER_ERROR,
            "{method} {uri}: {words}"
        );
        let name = file.file_name().expect("a name").to_string_lossy();
        assert!(
            words
                .as_str()
                .is_some_and(|words| words.contains(&*name) && words.contains("only the ticks")),
            "{words}"
        );
    }
    allow(0o600);
    assert_eq!(std::fs::read(&file).expect("readable"), kept);
}

#[tokio::test]
async fn a_draft_can_be_thrown_away_and_a_damaged_file_is_no_draft() {
    let books = Books::open();
    let request = books
        .ticking(CHECKING, "2026-03-31", MARCH_CENTS, &MARCH)
        .await;
    books
        .ok("PUT", "/api/reconcile/draft", Some(request.clone()))
        .await;
    let file = books.drafts().remove(0);
    std::fs::write(&file, "ticked = [[[").expect("damaged");
    let session = books.session(CHECKING, "2026-03-31", "").await;
    assert_eq!(session["draft"], Value::Null);

    books.ok("PUT", "/api/reconcile/draft", Some(request)).await;
    let uri = format!("/api/reconcile/draft?account={CHECKING}&commodity=$");
    assert_eq!(
        books.ok("DELETE", &uri, None).await,
        json!({ "removed": true })
    );
    assert_eq!(
        books.ok("DELETE", &uri, None).await,
        json!({ "removed": false })
    );
    assert!(books.drafts().is_empty());
}

#[tokio::test]
async fn a_difference_is_explained_with_what_to_press() {
    let books = Books::open();
    let mut request = books
        .ticking(CHECKING, "2026-03-31", MARCH_CENTS, &["Pay", "Corner Shop"])
        .await;
    for (today, day) in [
        ("2027-01-02", "“Bookshop” on March 20, 2026"),
        ("2026-04-03", "“Bookshop” on March 20,"),
    ] {
        request["today"] = json!(today);
        let explained = books
            .ok("POST", "/api/reconcile/explain", Some(request.clone()))
            .await;
        let message = explained["explanations"][0]["message"].as_str();
        assert!(message.is_some_and(|m| m.contains(day)), "{explained}");
    }
    let explained = books
        .ok("POST", "/api/reconcile/explain", Some(request.clone()))
        .await;
    assert_eq!(explained["difference"], cents(-700));
    let idea = &explained["explanations"][0];
    let bookshop = books.entry("Bookshop").await;
    assert_eq!(
        (&idea["kind"], &idea["fact"]),
        (&json!("unticked"), &json!(false))
    );
    assert_eq!(idea["fix"]["type"], "tick");
    assert_eq!(idea["entries"][0]["index"], bookshop["index"]);
    assert_eq!(idea["entries"][0]["fingerprint"], bookshop["fingerprint"]);
    assert_eq!(explained["revision"], request["revision"]);

    let mut fixed = request;
    fixed["ticked"]
        .as_array_mut()
        .expect("ids")
        .push(idea["fix"]["ids"][0].clone());
    let explained = books
        .ok("POST", "/api/reconcile/explain", Some(fixed.clone()))
        .await;
    assert_eq!(explained["explanations"], json!([]));
    books.finish(&fixed).await;
}

/// `request` with "Balance adjustment" ticked as well, against the books as
/// they are now.
async fn with_the_adjustment(books: &Books, request: &Value) -> Value {
    let account = request["account"].as_str().expect("an account");
    let session = books.session(account, "2026-03-31", "").await;
    let ticked = request["ticked"].as_array().expect("ids");
    let mut again = ticking(&session, 0, |row| {
        ticked.contains(&row["id"]) || row["description"] == "Balance adjustment"
    });
    again["statement"] = request["statement"].clone();
    again
}

#[tokio::test]
async fn a_difference_is_written_off_in_one_step_and_taken_back_in_one() {
    // What is owed on the card is typed as a positive number.
    for (account, names, statement, line) in [
        (
            CHECKING,
            &MARCH[..],
            MARCH_CENTS + 1_234,
            "assets:bank:checking        $12.34",
        ),
        (
            VISA,
            &["Bistro", "Tailor"][..],
            8_512 + 1_234,
            "liabilities:visa            $-12.34",
        ),
    ] {
        let books = Books::open();
        let start = books.files();
        let session = books.session(account, "2026-03-31", "").await;
        assert_eq!(session["adjustAgainst"], "equity:balance adjustments");
        let request = books.ticking(account, "2026-03-31", statement, names).await;
        let body = with(request.clone(), "against", session["adjustAgainst"].clone());
        let done = books
            .ok("POST", "/api/reconcile/adjust", Some(body.clone()))
            .await;
        books.hledger_accepts();
        assert_eq!(done["undo"]["what"], "Added Balance adjustment");
        let text = books.files().concat();
        assert!(
            text.contains(&format!("2026-03-31 * Balance adjustment\n    {line}\n")),
            "{text}"
        );

        // What it was worked out from is no longer so.
        let (status, _) = books
            .refused("POST", "/api/reconcile/adjust", Some(body))
            .await;
        assert_eq!(status, StatusCode::CONFLICT);

        let finished = books
            .finish(&with_the_adjustment(&books, &request).await)
            .await;
        books.undo(&finished["undo"]).await;
        books.undo(&done["undo"]).await;
        assert_eq!(books.files(), start);
    }
}

#[tokio::test]
async fn an_adjustment_that_would_break_the_books_says_why() {
    let checked = "\n2026-04-01 Checked by hand\n    assets:bank:checking    $0.00 = $650.88\n    \
                   equity:opening\n";
    let books = Books::with(&format!("{MAIN}{checked}"), &[]);
    let request = books
        .ticking(CHECKING, "2026-03-31", MARCH_CENTS + 1_234, &MARCH)
        .await;
    let adjust = |against: &str| with(request.clone(), "against", json!(against));
    let (status, why) = books
        .refused(
            "POST",
            "/api/reconcile/adjust",
            Some(adjust("equity:balance adjustments")),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(
        why.contains("checking on Apr 1, 2026 would no longer be right"),
        "{why}"
    );
    let (_, why) = books
        .refused("POST", "/api/reconcile/adjust", Some(adjust(CHECKING)))
        .await;
    assert!(why.contains("choose another one"), "{why}");
}

#[tokio::test]
async fn the_newest_statement_can_be_removed_or_done_again() {
    let books = Books::open();
    let request = with(
        books
            .ticking(CHECKING, "2026-03-31", MARCH_CENTS, &MARCH)
            .await,
        "markCleared",
        json!(false),
    );
    let start = books.files();
    books.finish(&request).await;
    let finished = books.files();

    let again = books
        .session(CHECKING, "2026-03-31", "&reopen=2026-03-31")
        .await;
    assert_eq!(again["statement"], cents(MARCH_CENTS));
    assert_eq!(books.files(), finished, "looking writes nothing");
    let ticked: Vec<&Value> = rows(&again)
        .iter()
        .filter(|row| row["ticked"] == true)
        .map(|row| &row["description"])
        .collect();
    assert_eq!(ticked, MARCH);
    // The bank did cash the check.
    let redo = with(
        ticking(&again, MARCH_CENTS - 30_000, |row| {
            row["group"] == "current"
        }),
        "reopen",
        json!("2026-03-31"),
    );
    let done = books.finish(&redo).await;
    assert_eq!(
        (&done["ticked"], &done["outstanding"]),
        (&json!(4), &json!(0))
    );
    assert_eq!(books.text().matches("Statement balance").count(), 1);
    books.undo(&done["undo"]).await;
    assert_eq!(books.files(), finished);

    let named = json!({ "account": CHECKING, "commodity": "$", "date": "2026-02-28" });
    let (status, _) = books
        .refused("POST", "/api/reconcile/remove", Some(named.clone()))
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let removed = books
        .ok(
            "POST",
            "/api/reconcile/remove",
            Some(with(named, "date", json!("2026-03-31"))),
        )
        .await;
    assert_eq!(
        removed["undo"]["what"],
        "Removed the reconciliation of checking through Mar 31, 2026"
    );
    assert_eq!(books.files(), start);
    books.undo(&removed["undo"]).await;
    assert_eq!(books.files(), finished);
}

fn forgotten(date: &str) -> Value {
    json!({
        "date": date,
        "description": "Pier 9",
        "postings": [
            { "account": "expenses:food",
              "amount": { "commodity": "$", "quantity": cents(900) } },
            { "account": CHECKING },
        ],
    })
}

/// A receipt from March, found in April.
#[tokio::test]
async fn a_late_entry_is_asked_about_and_set_aside() {
    let books = Books::open();
    let request = books
        .ticking(CHECKING, "2026-03-31", MARCH_CENTS, &MARCH)
        .await;
    books.finish(&request).await;
    let finished = books.files();

    let add = json!({ "change": { "add": forgotten("2026-03-15") } });
    let checked = books
        .ok("POST", "/api/reconcile/check", Some(add.clone()))
        .await;
    assert_eq!(
        checked,
        json!({
            "affected": [{
                "account": CHECKING, "commodity": "$", "date": "2026-03-31",
                "statementOff": cents(-900), "bookOff": cents(-900), "removed": false,
                "newest": true,
            }],
            "canSetAside": true,
            "why": null,
        })
    );
    assert_eq!(books.files(), finished, "asking writes nothing");
    let later = json!({ "change": { "add": forgotten("2026-04-15") } });
    let checked = books.ok("POST", "/api/reconcile/check", Some(later)).await;
    assert_eq!(checked["affected"], json!([]));

    let absorbed = books.ok("POST", "/api/reconcile/absorb", Some(add)).await;
    books.hledger_accepts();
    assert_eq!(absorbed["undo"]["what"], "Added Pier 9");
    assert_eq!(books.entry("Pier 9").await["index"], absorbed["index"]);
    let text = books.text();
    assert!(text.contains("outstanding:2026-03-31\n\n"), "{text}");
    assert!(
        text.contains("statement:950.88"),
        "the statement's own figure stays"
    );
    let next = books.session(CHECKING, "2026-04-30", "").await;
    assert_eq!(next["opening"], cents(MARCH_CENTS));
    let waiting: Vec<&Value> = rows(&next)
        .iter()
        .filter(|row| row["group"] == "waiting")
        .map(|row| &row["description"])
        .collect();
    assert_eq!(waiting, ["Landlord", "Pier 9"]);
    books.undo(&absorbed["undo"]).await;
    assert_eq!(books.files(), finished);
}

#[tokio::test]
async fn a_change_to_what_was_on_the_statement_is_refused_with_the_reason() {
    let books = Books::open();
    let request = books
        .ticking(CHECKING, "2026-03-31", MARCH_CENTS, &MARCH)
        .await;
    books.finish(&request).await;
    let bookshop = books.entry("Bookshop").await;
    let closing = books.entry("Statement balance").await;
    let tag = |name: &str, value: &str| {
        json!({ "edits": [{
            "index": closing["index"], "fingerprint": closing["fingerprint"],
            "ops": [{ "op": "setTxnTag", "name": name, "value": value }],
        }] })
    };
    let mut replaced = forgotten("2026-03-20");
    replaced["description"] = json!("Bookshop");
    let changes = [
        tag("statement", "999.00"),
        json!({ "delete": bookshop }),
        json!({ "replace": {
            "index": bookshop["index"], "fingerprint": bookshop["fingerprint"],
            "transaction": replaced,
        } }),
        json!({ "edits": [{
            "index": bookshop["index"], "fingerprint": bookshop["fingerprint"],
            "ops": [{ "op": "setDate", "date": "2026-04-20" }],
        }] }),
    ];
    for change in changes {
        let body = json!({ "change": change });
        let checked = books
            .ok("POST", "/api/reconcile/check", Some(body.clone()))
            .await;
        assert_eq!(
            checked["affected"].as_array().map(Vec::len),
            Some(1),
            "{checked}"
        );
        assert_eq!(checked["canSetAside"], false);
        assert!(
            checked["why"].as_str().is_some_and(|why| why.len() > 20),
            "{checked}"
        );
        let (status, _) = books
            .refused("POST", "/api/reconcile/absorb", Some(body))
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }
    // What changes no amount is saved as usual.
    let rename = json!({ "change": { "edits": [{
        "index": bookshop["index"], "fingerprint": bookshop["fingerprint"],
        "ops": [{ "op": "setDescription", "description": "Bookshop | gift" }],
    }] } });
    let checked = books
        .ok("POST", "/api/reconcile/check", Some(rename.clone()))
        .await;
    assert_eq!(checked["affected"], json!([]));
    let checked = books
        .ok(
            "POST",
            "/api/reconcile/check",
            Some(json!({ "change": tag("trip", "coast") })),
        )
        .await;
    assert_eq!(checked["affected"], json!([]));
    let done = books
        .ok("POST", "/api/reconcile/absorb", Some(rename.clone()))
        .await;
    assert_eq!(done["index"], bookshop["index"]);
    // Its text is another now.
    let (status, _) = books
        .refused("POST", "/api/reconcile/absorb", Some(rename))
        .await;
    assert_eq!(status, StatusCode::CONFLICT);

    for body in [
        json!({}),
        json!({ "entries": [] }),
        json!({ "change": { "edits": [] } }),
    ] {
        let (status, _) = books
            .refused("POST", "/api/reconcile/absorb", Some(body))
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }
}

/// Added in another program, which hledger then refused.
#[tokio::test]
async fn an_entry_that_broke_a_period_is_named_and_set_aside() {
    let books = Books::open();
    let request = books
        .ticking(CHECKING, "2026-03-31", MARCH_CENTS, &MARCH)
        .await;
    books.finish(&request).await;
    let broken = books.text().replacen(
        "2026-03-20",
        "2026-03-15 Pier 9\n    expenses:food   $9.00\n    assets:bank:checking\n\n2026-03-20",
        1,
    );
    std::fs::write(books.path("main.journal"), &broken).expect("another program");
    let books = Books {
        state: Books::state(books.dir.path()),
        dir: books.dir,
    };
    let changed = books.ok("GET", "/api/reconcile/changed", None).await;
    let period = &changed["periods"][0];
    assert_eq!(changed["periods"].as_array().map(Vec::len), Some(1));
    assert_eq!(
        (&period["off"], &period["statement"]),
        (&cents(-900), &cents(MARCH_CENTS))
    );
    let likely = &period["likely"][0];
    assert_eq!(
        (
            &likely["description"],
            &likely["quantity"],
            &likely["uncleared"],
            &likely["whole"]
        ),
        (&json!("Pier 9"), &cents(-900), &json!(true), &json!(true))
    );
    let other = format!("/api/reconcile/changed?account={VISA}&commodity=$");
    assert_eq!(books.ok("GET", &other, None).await["periods"], json!([]));

    let entries = json!({ "entries": [{
        "index": likely["index"], "fingerprint": likely["fingerprint"],
    }] });
    let checked = books
        .ok("POST", "/api/reconcile/check", Some(entries.clone()))
        .await;
    assert_eq!(
        (&checked["canSetAside"], &checked["why"]),
        (&json!(true), &Value::Null)
    );
    let done = books
        .ok("POST", "/api/reconcile/absorb", Some(entries))
        .await;
    books.hledger_accepts();
    assert_eq!(done["undo"]["what"], "Set aside Pier 9");
    let changed = books.ok("GET", "/api/reconcile/changed", None).await;
    assert_eq!(changed["periods"], json!([]));

    // An innocent one is not.
    let pay = books.entry("Pay").await;
    let (status, words) = books
        .refused(
            "POST",
            "/api/reconcile/absorb",
            Some(json!({ "entries": [pay] })),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(words.contains("none of these"), "{words}");
    books.undo(&done["undo"]).await;
    assert_eq!(books.text(), broken);

    // Taking out what broke it is putting it right, so nobody is asked. Taking
    // out anything else is still a change.
    for (name, reached) in [("Pier 9", 0), ("Pay", 1)] {
        let delete = json!({ "change": { "delete": books.entry(name).await } });
        let checked = books.ok("POST", "/api/reconcile/check", Some(delete)).await;
        let affected = checked["affected"].as_array().map(Vec::len);
        assert_eq!(affected, Some(reached), "{name}: {checked}");
    }
}

/// The flag every row carries, and the queue that leaves such rows out, agree,
/// before and after an edit.
#[tokio::test]
async fn rows_say_what_is_reconciled() {
    let books = Books::open();
    let request = books
        .ticking(CHECKING, "2026-03-31", MARCH_CENTS, &MARCH)
        .await;
    books.finish(&request).await;
    let rows = books
        .ok("GET", "/api/journal/rows?offset=0&limit=50", None)
        .await;
    let marked: Vec<(&str, bool)> = rows["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .map(|row| {
            (
                row["description"].as_str().expect("a name"),
                row["reconciled"].as_bool().expect("a flag"),
            )
        })
        .collect();
    assert_eq!(
        marked,
        [
            ("Cafe", false),
            ("Statement balance", true),
            ("Bookshop", true),
            ("Tailor", false),
            ("Landlord", false),
            ("Corner Shop", true),
            ("Bistro", false),
            ("Pay", true),
        ]
    );
    let recents = "/api/review/queue?kind=recents&today=2026-04-03";
    let queue = books.ok("GET", recents, None).await;
    assert_eq!(queue["total"], 4, "{queue}");

    let shop = books.entry("Corner Shop").await;
    let edit = json!({ "edits": [{
        "index": shop["index"], "fingerprint": shop["fingerprint"],
        "ops": [{ "op": "setDescription", "description": "Corner Shop Ltd" }],
    }] });
    let edited = books
        .ok("POST", "/api/transactions/batch", Some(edit))
        .await;
    assert_eq!(edited["edited"][0]["reconciled"], true, "{edited}");
}

/// Files kept in date order: the entry that closes a period is where hledger
/// still finds its balance, and a late one goes to its day.
#[tokio::test]
async fn with_files_kept_in_order_it_all_still_passes() {
    let late = "\n2026-03-08 Late\n    expenses:food    $1.00\n    assets:bank:checking\n";
    let books = Books::with(
        &format!("{MAIN}{late}"),
        &[("ledgeline.toml", "[ui]\nautoSortJournal = true\n")],
    );
    let names = ["Pay", "Corner Shop", "Bookshop", "Late"];
    let info = books.ok("GET", "/api/journal", None).await;
    assert!(info.get("reconciled").is_none(), "nothing yet: {info}");
    let request = books
        .ticking(CHECKING, "2026-03-31", MARCH_CENTS - 100, &names)
        .await;
    books.finish(&request).await;
    assert_eq!(
        books.ok("GET", "/api/journal", None).await["reconciled"],
        true
    );
    // A new date sorts the file; the closing entry's balance has to survive.
    let mut edit = books.entry("Cafe").await;
    edit["ops"] = json!([{ "op": "setDate", "date": "2026-03-02" }]);
    let body = json!({ "change": { "edits": [edit] } });
    let checked = books
        .ok("POST", "/api/reconcile/check", Some(body.clone()))
        .await;
    assert_eq!(checked["canSetAside"], true, "{checked}");
    let done = books.ok("POST", "/api/reconcile/absorb", Some(body)).await;
    books.hledger_accepts();
    assert_eq!(books.entry("Cafe").await["index"], done["index"]);
    // Read back as a batch's entries are, where the sort put them.
    assert_eq!(done["edited"][0]["index"], done["index"], "{done}");
    assert_eq!(done["edited"][0]["description"], "Cafe");
    let text = books.text();
    assert!(
        text.find("Late") < text.find("Corner Shop"),
        "sorted:\n{text}"
    );
}

/// With `--auto` on, positions count the postings the file writes.
#[tokio::test]
async fn with_rules_that_add_postings_the_lines_tagged_are_the_file_s() {
    let rule = "= expenses:food\n    (budget:food)  $-1.00\n\n";
    let books = Books::with(&format!("{rule}{MAIN}"), &[("hledger.conf", "--auto\n")]);
    let names = ["Pay", "Bookshop", "Landlord"];
    let request = books
        .ticking(CHECKING, "2026-03-31", 100_000 - 700 - 30_000, &names)
        .await;
    let done = books.finish(&request).await;
    let text = books.text();
    assert!(
        text.contains("assets:bank:checking  ; outstanding:2026-03-31"),
        "the shop's own line:\n{text}"
    );
    books.undo(&done["undo"]).await;
    assert_eq!(books.text(), format!("{rule}{MAIN}"));
}

/// A journal opened for reading only can be looked at.
#[tokio::test]
async fn without_an_editor_it_can_be_ticked_but_not_finished() {
    let journal = ledgeline_core::parse_journal(CARD, "card.journal").expect("parses");
    let dir = TempDir::new().expect("temp dir");
    let state = AppState::from_journal(&journal).with_app_dirs(AppDirs::under(dir.path()));
    let (_, listed) = send(&state, "GET", "/api/reconcile/accounts", None).await;
    assert_eq!(listed["canFinish"], false);
    let uri = "/api/reconcile/session?account=liabilities:visa&commodity=$&date=2026-03-31";
    let (status, session) = send(&state, "GET", uri, None).await;
    assert_eq!(status, StatusCode::OK, "{session}");
    assert_eq!(rows(&session)[0]["locked"], "readOnly");
    assert_eq!(rows(&session)[0]["fingerprint"], Value::Null);
    let request = ticking(&session, 8_512, |_| true);
    let (status, explained) = send(
        &state,
        "POST",
        "/api/reconcile/explain",
        Some(request.clone()),
    )
    .await;
    assert_eq!(
        (status, &explained["difference"]["mantissa"]),
        (StatusCode::OK, &json!("0"))
    );
    for (method, uri) in [
        ("PUT", "/api/reconcile/draft"),
        ("POST", "/api/reconcile/finish"),
    ] {
        let (status, words) = send(&state, method, uri, Some(request.clone())).await;
        assert_eq!(status, StatusCode::NOT_IMPLEMENTED, "{uri}: {words}");
    }
}

#[tokio::test]
async fn a_bad_question_is_answered_as_one() {
    let books = Books::open();
    let session = |rest: &str| format!("/api/reconcile/session?commodity=$&{rest}");
    for (uri, wanted) in [
        (
            session(&format!("account={CHECKING}&date=soon")),
            StatusCode::BAD_REQUEST,
        ),
        (
            session("account=assets:nowhere&date=2026-03-31"),
            StatusCode::NOT_FOUND,
        ),
        (
            session(&format!(
                "account={CHECKING}&date=2026-03-31&reopen=2026-02-28"
            )),
            StatusCode::NOT_FOUND,
        ),
        (session("date=2026-03-31"), StatusCode::BAD_REQUEST),
        (
            "/api/reconcile/accounts?today=soon".to_string(),
            StatusCode::BAD_REQUEST,
        ),
    ] {
        let (status, _) = books.refused("GET", &uri, None).await;
        assert_eq!(status, wanted, "{uri}");
    }
}

/// A mistyped year would close every month until then.
#[tokio::test]
async fn a_statement_of_a_day_to_come_is_refused() {
    let books = Books::open();
    let uri =
        |date: &str| format!("/api/reconcile/session?account={CHECKING}&commodity=$&date={date}");
    let (status, said) = books.refused("GET", &uri("2062-03-31"), None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{said}");
    assert_eq!(
        said,
        "Mar 31, 2062 hasn't come yet, so no statement can end on it. Check the year"
    );
    // Where it is already tomorrow, tomorrow's statement can be out.
    let day = |days: i64| {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("after 1970");
        let today = i64::try_from(now.as_secs() / 86_400).expect("fits");
        ledgeline_core::reports::periods::add_days("1970-01-01", today + days)
    };
    books.ok("GET", &uri(&day(1)), None).await;
    books.refused("GET", &uri(&day(3)), None).await;
    // A page that says what day it is there is held to it, and never believed
    // about one that it isn't anywhere.
    let on = |date: &str, today: &str| format!("{}&today={today}", uri(date));
    books.refused("GET", &on(&day(0), &day(-1)), None).await;
    books.ok("GET", &on(&day(0), &day(0)), None).await;
    books.refused("GET", &on(&day(3), &day(9)), None).await;

    // Nor is one finished, whatever page asks.
    let mut request = books
        .ticking(CHECKING, "2026-03-31", 0, &["Corner Shop"])
        .await;
    request["date"] = json!("2062-03-31");
    let (_, said) = books
        .refused("POST", "/api/reconcile/finish", Some(request))
        .await;
    assert!(said.contains("hasn't come yet"), "{said}");

    // Reconciled through a day that is the latest anywhere, the day after it
    // still opens: that is where the last one is taken back. It can't be
    // finished yet.
    let newest = day(1);
    let request = books
        .ticking(
            CHECKING,
            &newest,
            95_088 - 400,
            &["Pay", "Corner Shop", "Bookshop", "Cafe"],
        )
        .await;
    books.finish(&request).await;
    let next = books
        .session(CHECKING, &day(2), &format!("&today={}", day(0)))
        .await;
    assert_eq!(next["previous"]["date"], json!(newest));
    let request = ticking(&next, 0, |_| false);
    let (_, said) = books
        .refused("POST", "/api/reconcile/finish", Some(request))
        .await;
    assert!(said.contains("hasn't come yet"), "{said}");
    books.refused("GET", &uri(&day(3)), None).await;
    let last = json!({ "account": CHECKING, "commodity": "$", "date": newest });
    books.ok("POST", "/api/reconcile/remove", Some(last)).await;
}
