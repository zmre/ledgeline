//! Time tracking routes, in process over a copy of
//! `invoicer/fixtures/time` (clock 2026-11-26), and setup over the accrual
//! fixture, which has none.

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use serde_json::{Value, json};

use ledgeline_shell::AppDirs;

use super::tests::{
    App, HOST, TOKEN, app_on, app_on_browser_prefs, app_on_config, authed, json_of, post_json,
};

const NOW: &str = "2026-11-26T14:05:12";

fn time_app() -> App {
    app_on("time", None)
}

fn with_body(method: &str, path: &str, body: &Value) -> Request<Body> {
    Request::builder()
        .method(method)
        .uri(path)
        .header(header::HOST, HOST)
        .header(header::AUTHORIZATION, format!("Bearer {TOKEN}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .expect("request")
}

fn delete(path: &str) -> Request<Body> {
    Request::delete(path)
        .header(header::HOST, HOST)
        .header(header::AUTHORIZATION, format!("Bearer {TOKEN}"))
        .body(Body::empty())
        .expect("request")
}

fn root(app: &App) -> std::path::PathBuf {
    app.books.vault().root().to_path_buf()
}

fn read(app: &App, relative: &str) -> String {
    std::fs::read_to_string(root(app).join(relative)).expect("reads")
}

async fn ok(app: &App, request: Request<Body>) -> Value {
    let (status, body) = json_of(app, request).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body
}

#[tokio::test(flavor = "multi_thread")]
async fn the_routes_need_the_token() {
    let app = time_app();
    let request = Request::get("/api/time/state")
        .header(header::HOST, HOST)
        .body(Body::empty())
        .expect("request");
    let (status, _) = json_of(&app, request).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test(flavor = "multi_thread")]
async fn setup_on_books_with_no_time() {
    let app = app_on("accrual", None);
    let state = ok(&app, authed(&format!("/api/time/state?now={NOW}"))).await;
    assert_eq!(state["configured"], false);
    assert_eq!(state["setup"]["file"], "time.journal");
    let (status, body) = json_of(&app, authed("/api/time/entries")).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["code"], "not-set-up");
    let dry = ok(
        &app,
        post_json(
            "/api/time/setup",
            &json!({"person": "pat", "dry_run": true, "today": "2026-11-26"}),
        ),
    )
    .await;
    assert_eq!(dry["written"], false);
    let paths: Vec<&str> = dry["files"]
        .as_array()
        .expect("files")
        .iter()
        .map(|f| f["path"].as_str().expect("path"))
        .collect();
    assert_eq!(
        paths,
        [
            "time.journal",
            "time-accounts.journal",
            "time/pat/2026-11.timedot"
        ]
    );
    assert!(!root(&app).join("time.journal").exists());
    let done = ok(
        &app,
        post_json(
            "/api/time/setup",
            &json!({"person": "pat", "today": "2026-11-26"}),
        ),
    )
    .await;
    assert_eq!(done["written"], true);
    assert!(read(&app, "time-accounts.journal").contains("account clients:contoso"));
    let state = ok(&app, authed(&format!("/api/time/state?now={NOW}"))).await;
    assert_eq!(state["configured"], true);
    assert_eq!(state["person"], "pat", "saved to ui-prefs");
    let (status, again) = json_of(
        &app,
        post_json("/api/time/setup", &json!({"today": "2026-11-26"})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{again}");
    assert_eq!(again["code"], "exists");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_tracker_toggles_adjusts_notes_and_stops() {
    let app = time_app();
    // The person is the tracker's: save it first.
    let (status, _, body) = super::tests::send(
        &app.router,
        with_body(
            "PATCH",
            "/api/ui-prefs",
            &json!({"time": {"person": "pat"}}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let state = ok(&app, authed(&format!("/api/time/state?now={NOW}"))).await;
    assert_eq!(state["configured"], true);
    assert_eq!(state["slots"].as_array().map(Vec::len), Some(10));
    assert_eq!(state["slots"][1]["account"], "clients:acme:advisory");
    assert_eq!(state["today_total"]["text"], "1h 15m");
    // An empty slot says so: 0, before anything was chosen there.
    let (status, empty) = json_of(
        &app,
        post_json("/api/time/toggle", &json!({"slot": 0, "now": NOW})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{empty}");
    // Slot 2 starts.
    let started = ok(
        &app,
        post_json("/api/time/toggle", &json!({"slot": 2, "now": NOW})),
    )
    .await;
    assert_eq!(started["done"]["started"], "clients:acme:advisory");
    assert_eq!(
        started["state"]["running"]["account"],
        "clients:acme:advisory"
    );
    assert_eq!(started["state"]["running"]["slot"], 2);
    assert!(
        read(&app, "time/pat/2026-11.timedot")
            .contains("running clients:acme:advisory  since 14:05:12")
    );
    // `+10` moves the running start back.
    let adjusted = ok(
        &app,
        post_json(
            "/api/time/adjust",
            &json!({"slot": 2, "minutes": 10, "now": "2026-11-26T14:06:00"}),
        ),
    )
    .await;
    assert_eq!(adjusted["done"]["since"], "2026-11-26T13:55:12");
    // A note with a tag is refused, naming it, with a rewrite.
    let (status, refused) = json_of(
        &app,
        post_json(
            "/api/time/note",
            &json!({"slot": 2, "note": "call re: K-1", "now": NOW}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(refused["code"], "note-tag");
    assert_eq!(refused["offending"], "re:");
    assert_eq!(refused["suggestion"], "call re K-1");
    ok(
        &app,
        post_json(
            "/api/time/note",
            &json!({"slot": 2, "note": "call about the K-1", "now": NOW}),
        ),
    )
    .await;
    // Other…: an account outside the slots starts and becomes slot 0.
    let other = ok(
        &app,
        post_json(
            "/api/time/toggle",
            &json!({"account": "internal:sales", "now": "2026-11-26T14:55:12"}),
        ),
    )
    .await;
    assert_eq!(other["done"]["stopped"]["days"][0][1], 60);
    assert_eq!(other["done"]["started"], "internal:sales");
    let zero = &other["state"]["slots"][9];
    assert_eq!(zero["key"], 0);
    assert_eq!(zero["account"], "internal:sales", "{other}");
    // Slot 0 is kept per ledger in ui-prefs.toml; the person for everyone.
    let prefs = std::fs::read_to_string(
        root(&app)
            .parent()
            .expect("parent")
            .join("config/config/ui-prefs.toml"),
    )
    .expect("ui-prefs.toml");
    assert!(prefs.contains("[ledgers."), "{prefs}");
    assert!(prefs.contains("other = \"internal:sales\""), "{prefs}");
    assert!(prefs.contains("[time]\nperson = \"pat\""), "{prefs}");
    let text = read(&app, "time/pat/2026-11.timedot");
    assert!(
        text.contains("clients:acme:advisory             2h  ; call about the K-1"),
        "{text}"
    );
    // Stop; the resume hint is what stopped.
    let stopped = ok(
        &app,
        post_json("/api/time/stop", &json!({"now": "2026-11-26T15:25:12"})),
    )
    .await;
    assert_eq!(stopped["done"]["stopped"]["days"][0][1], 30);
    assert_eq!(stopped["state"]["running"], Value::Null);
    assert_eq!(stopped["state"]["last"]["account"], "internal:sales");
    // Slot 0 remembers it, and as the latest used it is the first recent
    // too (slot 1, an empty pin here): a digit away.
    assert_eq!(stopped["state"]["last"]["slot"], 1);
    // Started late: snap back to this app's last stop today.
    ok(
        &app,
        post_json(
            "/api/time/toggle",
            &json!({"slot": 2, "now": "2026-11-26T15:40:00"}),
        ),
    )
    .await;
    let snapped = ok(
        &app,
        post_json("/api/time/snap", &json!({"now": "2026-11-26T15:41:00"})),
    )
    .await;
    assert_eq!(snapped["done"]["since"], "2026-11-26T15:25:12");
    let stopped = ok(
        &app,
        post_json("/api/time/stop", &json!({"now": "2026-11-26T16:00:00"})),
    )
    .await;
    assert_eq!(stopped["done"]["stopped"]["days"][0][1], 35);
    let (status, nothing) = json_of(&app, post_json("/api/time/stop", &json!({"now": NOW}))).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(nothing["code"], "conflict");
}

#[tokio::test(flavor = "multi_thread")]
async fn entries_list_edit_and_refuse_locked_lines() {
    let app = time_app();
    let list = ok(
        &app,
        authed("/api/time/entries?customer=Acme%20Corp&billed=invoiced"),
    )
    .await;
    let entries = list["entries"].as_array().expect("entries");
    assert_eq!(entries.len(), 2);
    assert_eq!(list["total"]["text"], "5h");
    let locked = entries[0]["id"].as_str().expect("id").to_string();
    assert!(
        entries[0]["locked"]
            .as_str()
            .is_some_and(|r| r.contains("101"))
    );
    let (status, refused) = json_of(
        &app,
        with_body(
            "PUT",
            "/api/time/entries",
            &json!({"id": locked, "duration": "4h"}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(refused["code"], "locked");
    let added = ok(
        &app,
        post_json(
            "/api/time/entries",
            &json!({"date": "2026-11-27", "account": "internal:admin", "duration": "1h30", "person": "pat"}),
        ),
    )
    .await;
    assert_eq!(added["done"], "time/pat/2026-11.timedot");
    let list = ok(
        &app,
        authed("/api/time/entries?from=2026-11-27&to=2026-11-27"),
    )
    .await;
    let id = list["entries"][0]["id"].as_str().expect("id").to_string();
    ok(
        &app,
        with_body(
            "PUT",
            "/api/time/entries",
            &json!({"id": id, "note": "expense reports"}),
        ),
    )
    .await;
    assert!(read(&app, "time/pat/2026-11.timedot").contains("90m  ; expense reports"));
    let bulk = ok(
        &app,
        post_json(
            "/api/time/entries/bulk",
            &json!({"ids": [id], "op": "person", "person": "sam"}),
        ),
    )
    .await;
    assert_eq!(bulk["done"], 1);
    ok(
        &app,
        delete(&format!("/api/time/entries?id={}", id.replace('@', "%40"))),
    )
    .await;
    assert!(!read(&app, "time/pat/2026-11.timedot").contains("expense reports"));
    let (status, bad) = json_of(
        &app,
        post_json(
            "/api/time/entries",
            &json!({"date": "2026-11-27", "account": "internal:admin", "duration": "soon"}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}");
}

#[tokio::test(flavor = "multi_thread")]
async fn accounts_summary_and_unbilled() {
    let app = time_app();
    let view = ok(&app, authed("/api/time/accounts?month=2026-11")).await;
    let tax = view["accounts"]
        .as_array()
        .expect("rows")
        .iter()
        .find(|r| r["account"] == "clients:acme:tax-return")
        .expect("row")
        .clone();
    assert_eq!(tax["customer"]["from"], "clients:acme");
    assert_eq!(tax["customer"]["inherited"], true);
    assert_eq!(view["undeclared"], json!(["internal:training"]));
    ok(
        &app,
        post_json(
            "/api/time/accounts/set-tag",
            &json!({"account": "clients:initech", "tag": "item", "value": "ARCH"}),
        ),
    )
    .await;
    assert!(read(&app, "time-accounts.journal").contains("customer: Initech Inc, item: ARCH"));
    let preview = ok(
        &app,
        post_json(
            "/api/time/accounts/rename",
            &json!({"from": "internal:admin", "to": "internal:office"}),
        ),
    )
    .await;
    assert_eq!(preview["done"]["applied"], false);
    assert!(read(&app, "time/pat/2026-11.timedot").contains("internal:admin"));
    ok(
        &app,
        post_json(
            "/api/time/accounts/archive",
            &json!({"account": "internal:training"}),
        ),
    )
    .await;
    assert!(read(&app, "time-accounts.journal").contains("account internal:training"));
    let (status, bad) = json_of(
        &app,
        post_json(
            "/api/time/accounts/set-tag",
            &json!({"account": "internal", "tag": "color", "value": "red"}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}");

    let summary = ok(
        &app,
        authed(
            "/api/time/summary?group=customer,billable&from=2026-11-01&to=2026-11-30&series=week",
        ),
    )
    .await;
    assert!(summary["rows"].as_array().is_some_and(|r| !r.is_empty()));
    assert_eq!(summary["buckets"][0], "2026-W45");
    assert_eq!(summary["file"], "time.journal");
    let notes = ok(
        &app,
        authed("/api/time/summary?group=note&from=2026-11-01&to=2026-11-30"),
    )
    .await;
    assert!(
        notes["rows"]
            .as_array()
            .is_some_and(|rows| rows.iter().any(|r| r["key"][0] == "email"))
    );
    // Entries' billing state and search narrow a summary too.
    let searched = ok(
        &app,
        authed("/api/time/summary?from=2026-11-01&to=2026-11-30&q=email&billed=unbilled"),
    )
    .await;
    assert_eq!(searched["rows"][0]["entries"], 2);
    let tree = ok(&app, authed("/api/time/summary?view=tree")).await;
    assert_eq!(tree["tree"][0]["account"], "clients");
    let (status, _) = json_of(&app, authed("/api/time/summary?group=colour")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let unbilled = ok(&app, authed("/api/time/unbilled?today=2026-11-26")).await;
    let acme = unbilled["customers"]
        .as_array()
        .expect("customers")
        .iter()
        .find(|c| c["customer"] == "Acme Corp")
        .expect("acme")
        .clone();
    assert_eq!(acme["periods"][0]["from"], "2026-10-01");
    assert_eq!(unbilled["needs_customer"][0]["account"], "clients:orphan");
    let unpaid = ok(&app, authed("/api/time/unpaid?today=2026-11-26")).await;
    assert_eq!(unpaid.as_array().map(Vec::len), Some(2));
}

#[tokio::test(flavor = "multi_thread")]
async fn bill_preview_create_then_delete_the_draft_releases_its_time() {
    let app = time_app();
    let request = json!({
        "customer": "Acme Corp",
        "from": "2026-11-01",
        "to": "2026-11-30",
        "group": "account-person",
        "today": "2026-11-26",
    });
    let mut preview_request = request.clone();
    preview_request["preview"] = json!(true);
    let preview = ok(&app, post_json("/api/time/bill", &preview_request)).await;
    assert_eq!(preview["ready"], true, "{preview}");
    assert_eq!(preview["amount"], "$1,390.00");
    assert_eq!(preview["customer"]["rounding"]["increment"], 6);
    assert!(
        !root(&app)
            .join("invoices/2026-11-26 Acme Corp Invoice 102.md")
            .exists()
    );
    let created = ok(&app, post_json("/api/time/bill", &request)).await;
    assert_eq!(created["number"], "102");
    assert_eq!(created["tagged"].as_array().map(Vec::len), Some(6));
    let invoice = ok(&app, authed("/api/invoices/102")).await;
    assert_eq!(invoice["status"], "draft");
    assert!(read(&app, "time/pat/2026-11.timedot").contains("invoice: 102"));
    // Again: nothing unbilled is left for the period.
    let (status, again) = json_of(&app, post_json("/api/time/bill", &request)).await;
    assert_eq!(status, StatusCode::CONFLICT, "{again}");
    // Releasing by hand while the draft exists is refused: its rows and
    // the unbilled time would bill the same hours twice.
    let (status, refused) = json_of(
        &app,
        post_json("/api/time/release", &json!({"invoice": "102"})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["code"], "invoice-exists");
    assert!(read(&app, "time/pat/2026-11.timedot").contains("invoice: 102"));
    // So is a sent invoice's; void it instead.
    let (status, sent) = json_of(
        &app,
        post_json(
            "/api/time/release",
            &json!({"invoice": "101", "how": "nobill"}),
        ),
    )
    .await;
    assert_eq!(
        (status, sent["code"].clone()),
        (StatusCode::CONFLICT, json!("invoice-exists"))
    );
    let (status, neither) = json_of(&app, post_json("/api/time/release", &json!({}))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{neither}");
    // Delete the draft: its time is released.
    let deleted = ok(&app, delete("/api/invoices/102")).await;
    assert_eq!(deleted["time"]["released"], 6);
    assert!(!read(&app, "time/pat/2026-11.timedot").contains("invoice: 102"));
    let (status, sent) = json_of(&app, delete("/api/invoices/101")).await;
    assert_eq!(status, StatusCode::CONFLICT, "{sent}");
    assert_eq!(sent["code"], "status");
}

#[tokio::test(flavor = "multi_thread")]
async fn void_can_write_the_time_off() {
    let app = time_app();
    let voided = ok(
        &app,
        post_json(
            "/api/invoices/101/void",
            &json!({"date": "2026-11-26", "today": "2026-11-26", "time": "nobill"}),
        ),
    )
    .await;
    assert_eq!(voided["time"]["released"], 2, "{voided}");
    let text = read(&app, "time/pat/2026-10.timedot");
    assert!(
        text.contains("first pass, nobill: invoice 101 void"),
        "{text}"
    );
    assert!(!text.contains("invoice: 101"), "{text}");
    // Void, 101's time may be released by hand (nothing is left to take).
    let again = ok(
        &app,
        post_json("/api/time/release", &json!({"invoice": "101"})),
    )
    .await;
    assert_eq!(again["done"], 0, "{again}");
}

#[tokio::test(flavor = "multi_thread")]
async fn pay_lists_what_it_needs_then_books_the_bill() {
    let app = time_app();
    let needs = ok(
        &app,
        post_json(
            "/api/time/pay",
            &json!({"person": "riley", "today": "2026-11-26"}),
        ),
    )
    .await;
    assert_eq!(needs["ready"], false);
    let fields: Vec<&str> = needs["needs"]
        .as_array()
        .expect("needs")
        .iter()
        .map(|n| n["field"].as_str().expect("field"))
        .collect();
    assert_eq!(fields, ["rate", "expense_account"]);
    let booked = ok(
        &app,
        post_json(
            "/api/time/pay",
            &json!({
                "person": "riley",
                "rate": "$60",
                "expense_account": "expenses:contractors",
                "today": "2026-11-26",
            }),
        ),
    )
    .await;
    assert_eq!(booked["amount"], "$180.00");
    assert_eq!(
        booked["saved_to_note"],
        json!(["pay_rate", "expense_account"])
    );
    assert!(read(&app, "books.journal").contains("Riley Chen | riley timesheet 2026-11"));
    assert!(read(&app, "time/riley/2026-11.timedot").contains("bill: riley timesheet 2026-11"));
    let entries = ok(&app, authed("/api/time/entries?person=riley")).await;
    assert!(
        entries["entries"][0]["locked"]
            .as_str()
            .is_some_and(|why| why.contains("release the bill")),
        "a booked bill locks it: {entries}"
    );
    assert!(!root(&app).join("recognition.journal").exists());

    // Unlock it: the bill is voided in the books, its lines written off.
    let unlocked = ok(
        &app,
        post_json(
            "/api/time/release",
            &json!({"bill": "riley timesheet 2026-11", "how": "nobill", "today": "2026-11-26"}),
        ),
    )
    .await;
    assert_eq!(unlocked["voided"], true, "{unlocked}");
    assert_eq!(unlocked["how"], "nobill");
    assert!(read(&app, "books.journal").contains("Riley Chen | riley timesheet 2026-11 (void)"));
    let text = read(&app, "time/riley/2026-11.timedot");
    assert!(!text.contains("bill: riley"), "{text}");
    assert!(
        text.contains("nobill: bill riley timesheet 2026-11 void"),
        "{text}"
    );
    let entries = ok(&app, authed("/api/time/entries?person=riley")).await;
    assert!(entries["entries"][0]["locked"].is_null(), "{entries}");
    assert!(!root(&app).join("recognition.journal").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn an_outside_edit_reaches_the_state_and_the_change_events() {
    let app = time_app();
    let before = ok(&app, authed(&format!("/api/time/state?now={NOW}"))).await;
    assert_eq!(before["person"], Value::Null);
    let mut events = app.books.subscribe();
    let file = root(&app).join("time/pat/2026-11.timedot");
    let text = std::fs::read_to_string(&file).expect("reads").replace(
        "internal:admin                   15m\n",
        "internal:admin                   45m\n",
    );
    std::fs::write(&file, text).expect("write");
    app.books.apply_changes(&[file]);
    let changed = events.try_recv().expect("an event");
    assert_eq!(changed.paths, ["time/pat/2026-11.timedot"]);
    let entries = ok(
        &app,
        authed("/api/time/entries?from=2026-11-26&to=2026-11-26&person=pat"),
    )
    .await;
    assert_eq!(entries["total"]["text"], "1h 45m", "the cache was dropped");
}

/// Ledgeline Timer (another process) starts a timer: the real watcher
/// sends the change event the SPA refreshes its tracker on, and the state
/// shows it running, within the watcher's debounce.
#[cfg(feature = "server")]
#[tokio::test(flavor = "multi_thread")]
async fn another_apps_tracker_write_reaches_the_watcher_and_the_state() {
    use invoicer_core::time::last_stop::LastStops;
    use invoicer_core::time::tracking::{Target, Tracking};
    use invoicer_core::time::{TimeBooks, TimePrefs, parse_moment};
    use ledgeline_core::vault::{LocalVault, Vault};
    use std::sync::Arc;

    let app = time_app();
    let mut events = app.books.subscribe();
    let _watcher = super::watch::spawn(Arc::clone(&app.books)).expect("watching");
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let (vault, main) = LocalVault::for_journal(&root(&app).join("books.journal")).expect("vault");
    let vault: Arc<dyn Vault> = Arc::new(vault);
    let time = TimeBooks::open(vault, main).expect("time");
    let prefs = TimePrefs {
        person: Some("pat".to_string()),
        ..TimePrefs::default()
    };
    let stops = LastStops::in_memory();
    let started = std::time::Instant::now();
    Tracking {
        books: &time,
        book: None,
        prefs: &prefs,
        stops: &stops,
    }
    .start(
        &Target::Account("clients:acme:tax-return".to_string()),
        &parse_moment("2026-11-26T14:00:00").expect("moment"),
    )
    .expect("the Timer's start");
    let changed = tokio::time::timeout(std::time::Duration::from_secs(20), events.recv())
        .await
        .expect("an event in time")
        .expect("an event");
    eprintln!(
        "the change event came {:?} after the write",
        started.elapsed()
    );
    assert!(
        changed
            .paths
            .iter()
            .any(|path| path == "time/pat/2026-11.timedot"),
        "{:?}",
        changed.paths
    );
    // What the SPA reads next (pat being the person it tracks as).
    let (status, _, body) = super::tests::send(
        &app.router,
        with_body(
            "PATCH",
            "/api/ui-prefs",
            &json!({"time": {"person": "pat"}}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let state = ok(&app, authed(&format!("/api/time/state?now={NOW}"))).await;
    assert_eq!(state["running"]["account"], "clients:acme:tax-return");
    assert_eq!(state["running"]["banked_today"]["seconds"], 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn browser_storage_keeps_the_trackers_prefs_for_the_process() {
    // The e2e harness's mode: nothing is written, yet the time routes must
    // see the person and pins the SPA saved.
    let app = app_on_browser_prefs("time");
    let pins = json!(["clients:globex:audit", "clients:acme:advisory"]);
    let (status, _, body) = super::tests::send(
        &app.router,
        with_body(
            "PATCH",
            "/api/ui-prefs",
            &json!({"theme": "github", "time": {"person": "pat", "pinned": pins, "step": 10}}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let state = ok(&app, authed(&format!("/api/time/state?now={NOW}"))).await;
    assert_eq!(state["person"], "pat");
    assert_eq!(state["pinned"], pins);
    assert_eq!(state["step"], 10);
    assert_eq!(state["slots"][0]["account"], "clients:globex:audit");
    assert_eq!(state["slots"][0]["kind"], "pinned");
    assert_eq!(state["slots"][1]["account"], "clients:acme:advisory");
    // Slot 0 through Other… is remembered the same way.
    ok(
        &app,
        post_json(
            "/api/time/toggle",
            &json!({"account": "internal:sales", "now": NOW}),
        ),
    )
    .await;
    let state = ok(&app, authed(&format!("/api/time/state?now={NOW}"))).await;
    assert_eq!(state["slots"][9]["account"], "internal:sales");
    // View state stays the browser's, and no settings file was written.
    let prefs = ok(&app, authed("/api/ui-prefs")).await;
    assert_eq!(prefs["storage"], "browser");
    assert_ne!(prefs["prefs"]["theme"], "github");
    assert!(
        !root(&app)
            .parent()
            .expect("parent")
            .join("config/config/ui-prefs.toml")
            .exists()
    );
}

/// The pins and slot 0 the app shows for `app`'s books.
async fn shown_pins(app: &App) -> (Value, Value) {
    let state = ok(app, authed(&format!("/api/time/state?now={NOW}"))).await;
    assert_eq!(state["slots"][9]["key"], 0);
    (
        state["pinned"].clone(),
        state["slots"][9]["account"].clone(),
    )
}

/// The pins and slot 0 the `time` command line reads for `app`'s books.
fn command_line_pins(app: &App, app_dirs: &AppDirs) -> (Value, Value) {
    let prefs = crate::time_cli::time_prefs(app_dirs, &app.books.session());
    (json!(prefs.pinned), json!(prefs.other))
}

#[tokio::test(flavor = "multi_thread")]
async fn pins_and_slot_0_are_each_books_own_in_the_app_and_the_command_line() {
    // Two copies of the books over one config folder; the app and the
    // command line agree on what each shows before anything is saved.
    let config = tempfile::tempdir().expect("tempdir");
    let app_dirs = AppDirs::under(config.path());
    let a = app_on_config("time", app_dirs.clone());
    let b = app_on_config("time", app_dirs.clone());
    let fresh = shown_pins(&b).await;
    assert_eq!(shown_pins(&a).await, fresh);
    assert_eq!(command_line_pins(&a, &app_dirs), fresh);
    assert_eq!(command_line_pins(&b, &app_dirs), fresh);

    // A pin changed in one set of books (as Track saves it) is theirs only.
    let (status, _, body) = super::tests::send(
        &a.router,
        with_body(
            "PATCH",
            "/api/ui-prefs",
            &json!({"time": {"pinned": ["clients:acme:advisory", "internal:admin"]}}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let a_now = (
        json!(["clients:acme:advisory", "internal:admin"]),
        fresh.1.clone(),
    );
    assert_eq!(shown_pins(&a).await, a_now);
    assert_eq!(command_line_pins(&a, &app_dirs), a_now);
    assert_eq!(shown_pins(&b).await, fresh, "the other books keep theirs");
    assert_eq!(command_line_pins(&b, &app_dirs), fresh);

    // Slot 0 chosen from the command line in the other books is theirs only.
    crate::time_cli::save_time_prefs(
        &app_dirs,
        &b.books.session(),
        json!({"other": "clients:acme:tax-return"}),
    )
    .expect("saves");
    let b_now = (fresh.0.clone(), json!("clients:acme:tax-return"));
    assert_eq!(shown_pins(&b).await, b_now);
    assert_eq!(command_line_pins(&b, &app_dirs), b_now);
    assert_eq!(shown_pins(&a).await, a_now);

    // Each books' own sit under their main journal, the key both sides
    // use; nothing goes to the top of `[time]`.
    let file = app_dirs
        .config_file("ui-prefs.toml")
        .expect("a config folder");
    let saved: toml::Table =
        toml::from_str(&std::fs::read_to_string(&file).expect("reads")).expect("TOML");
    let top = saved.get("time");
    assert_eq!(top.and_then(|t| t.get("pinned")), None, "{saved}");
    assert_eq!(top.and_then(|t| t.get("other")), None, "{saved}");
    let own = |app: &App| {
        let key = invoicer_core::prefs::ledger_id(&**app.books.vault(), app.books.main());
        saved["ledgers"][key.as_str()]["time"].clone()
    };
    assert_eq!(
        own(&a)
            .get("pinned")
            .and_then(toml::Value::as_array)
            .map(Vec::len),
        Some(2)
    );
    assert_eq!(
        own(&a).get("other"),
        None,
        "nothing written for slot 0 in a"
    );
    assert_eq!(
        own(&b).get("other").and_then(toml::Value::as_str),
        Some("clients:acme:tax-return")
    );
    assert_eq!(
        own(&b).get("pinned"),
        None,
        "nothing written for the pins in b"
    );
}
