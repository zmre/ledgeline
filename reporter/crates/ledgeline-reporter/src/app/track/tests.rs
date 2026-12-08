//! Track's and the accounts editor's routes, driven in-process over a
//! scratch copy of the `track` fixture (invented books).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt as _;
use ledgeline_shell::AppDirs;
use ledgeline_shell::security::{AccessToken, Security};
use serde_json::{Value, json};
use tower::ServiceExt as _;

use crate::app::folder::Target;
use crate::app::mbr::MbrGate;
use crate::app::{AppState, router_with_gate};

const TOKEN: &str = "reporter-track-test-token";
const PORT: u16 = 5184;
/// A Monday: this week runs 2026-12-07 to 2026-12-13.
const TODAY: &str = "2026-12-07";

fn copy_dir(src: &Path, dest: &Path) {
    std::fs::create_dir_all(dest).expect("mkdir");
    for entry in std::fs::read_dir(src).expect("read_dir") {
        let entry = entry.expect("entry");
        let target = dest.join(entry.file_name());
        if entry.file_type().expect("type").is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), &target).expect("copy");
        }
    }
}

struct Harness {
    _dir: tempfile::TempDir,
    root: PathBuf,
    /// The app's config folder (`ui-prefs.toml`).
    config: PathBuf,
    state: AppState,
    router: Router,
}

fn harness() -> Harness {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().join("track");
    copy_dir(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/track"),
        &root,
    );
    let state = AppState::new(AppDirs::under(dir.path()), None, false);
    state
        .open(&Target::of(&root).expect("a folder"))
        .expect("opens");
    let token = AccessToken::parse(TOKEN).expect("token");
    let gate = Arc::new(MbrGate::new(token.clone(), PORT, Vec::new()).expect("gate"));
    let router = router_with_gate(state.clone(), Security::local(token, PORT), gate);
    Harness {
        root: root.canonicalize().expect("canonical"),
        config: dir.path().join("config"),
        _dir: dir,
        state,
        router,
    }
}

impl Harness {
    async fn call(&self, method: &str, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
        let mut builder = Request::builder()
            .method(method)
            .uri(uri)
            .header(header::HOST, format!("127.0.0.1:{PORT}"))
            .header(header::AUTHORIZATION, format!("Bearer {TOKEN}"));
        let request = match body {
            Some(body) => builder
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body.to_string())),
            None => {
                builder = builder.header(header::ACCEPT, "application/json");
                builder.body(Body::empty())
            }
        }
        .expect("request");
        let response = self
            .router
            .clone()
            .oneshot(request)
            .await
            .expect("response");
        let status = response.status();
        let bytes = response
            .into_body()
            .collect()
            .await
            .expect("body")
            .to_bytes();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    fn read(&self, file: &str) -> String {
        std::fs::read_to_string(self.root.join(file)).expect("read")
    }

    async fn tracker(&self, account: &str) -> Value {
        let (status, body) = self
            .call("GET", &format!("/api/track?today={TODAY}"), None)
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body["trackers"]
            .as_array()
            .expect("trackers")
            .iter()
            .find(|t| t["account"] == account)
            .cloned()
            .unwrap_or_else(|| panic!("no {account} in {body}"))
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_list_carries_cards_goals_and_chips() {
    let h = harness();
    let (status, body) = h
        .call("GET", &format!("/api/track?today={TODAY}"), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["journals"], json!(["main.journal"]));
    let accounts: Vec<&str> = body["trackers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["account"].as_str().unwrap())
        .collect();
    // Coffee has a real posting and no `track:` tag: money, not shown.
    assert_eq!(
        accounts,
        ["body:weight", "fitness:run", "habits:floss", "mood"]
    );
    let run = h.tracker("fitness:run").await;
    assert_eq!(run["card"]["span"], "week");
    assert_eq!(run["card"]["goal"], "20");
    assert_eq!(run["card"]["value"], Value::Null);
    assert_eq!(run["goals"][0]["period"], "weekly");
    assert_eq!(run["chips"][0]["name"], "type");
    assert_eq!(run["chips"][0]["values"], json!(["trail", "road"]));
    assert_eq!(run["card"]["days"].as_array().unwrap().len(), 7);
    let weight = h.tracker("body:weight").await;
    assert_eq!(weight["card"]["value"], "180.2");
    assert_eq!(weight["target"]["value"], "175");
    // Bad input is a 400.
    let (status, _) = h.call("GET", "/api/track?today=yesterday", None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_check_off_logs_and_undo_takes_it_out() {
    let h = harness();
    let before = h.read("log.journal");
    let (status, logged) = h
        .call(
            "POST",
            "/api/track/log",
            Some(json!({"tracker": "habits:floss", "date": "today", "today": TODAY})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{logged}");
    assert_eq!(logged["file"], "log.journal");
    assert!(
        h.read("log.journal")
            .contains("2026-12-07\n    (habits:floss)")
    );
    assert_eq!(h.tracker("habits:floss").await["card"]["done"], true);

    let (status, body) = h
        .call(
            "POST",
            "/api/track/undo",
            Some(json!({"undo": logged["undo"]})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(h.read("log.journal"), before);
    // Once is all.
    let (status, _) = h
        .call(
            "POST",
            "/api/track/undo",
            Some(json!({"undo": logged["undo"]})),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test(flavor = "multi_thread")]
async fn undo_refuses_when_the_file_changed_since() {
    let h = harness();
    let (_, logged) = h
        .call(
            "POST",
            "/api/track/log",
            Some(json!({"tracker": "run", "value": "3.1", "tags": [{"name": "type", "value": "trail"}], "note": "hill loop", "today": TODAY})),
        )
        .await;
    assert!(
        logged["text"].as_str().unwrap().contains("3.1 mi"),
        "{logged}"
    );
    let path = h.root.join("log.journal");
    let mut text = std::fs::read_to_string(&path).unwrap();
    text.push_str("\n; edited by hand\n");
    std::fs::write(&path, &text).unwrap();
    let (status, body) = h
        .call(
            "POST",
            "/api/track/undo",
            Some(json!({"undo": logged["undo"]})),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(h.read("log.journal"), text);
}

#[tokio::test(flavor = "multi_thread")]
async fn quick_log_previews_refuses_a_stray_unit_and_logs() {
    let h = harness();
    let (status, body) = h
        .call(
            "POST",
            "/api/track/quick",
            Some(json!({"line": "3.1 run type:trail yesterday ; hills", "today": TODAY})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["preview"]["tracker"], "fitness:run");
    assert_eq!(body["preview"]["value"], "3.1 mi");
    assert_eq!(body["preview"]["date"], "2026-12-06");
    assert_eq!(body["preview"]["note"], "hills");
    assert!(body.get("logged").is_none());

    let (status, body) = h
        .call(
            "POST",
            "/api/track/quick",
            Some(json!({"line": "run 12 km", "today": TODAY})),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(body["error"].as_str().unwrap().contains("mi"), "{body}");

    let (status, body) = h
        .call(
            "POST",
            "/api/track/quick",
            Some(json!({"line": "mood 5", "today": TODAY, "log": true})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["logged"]["undo"].is_string());
    assert!(h.read("log.journal").contains("(mood)  5 pts"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_second_goal_period_stacks_with_a_warning() {
    let h = harness();
    let (status, body) = h
        .call(
            "PUT",
            "/api/track/goal",
            Some(json!({"tracker": "fitness:run", "period": "monthly", "amount": "80"})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        body["warning"]
            .as_str()
            .unwrap()
            .contains("hledger adds them"),
        "{body}"
    );
    let run = h.tracker("fitness:run").await;
    assert_eq!(run["goals"].as_array().unwrap().len(), 2);
    assert!(run["goalWarning"].is_string());
    // Removing it takes the warning away.
    let (status, body) = h
        .call(
            "PUT",
            "/api/track/goal",
            Some(json!({"tracker": "fitness:run", "period": "monthly", "amount": null})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["warning"], Value::Null);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_tracker_reports_its_undeclared_unit_then_declares_it() {
    let h = harness();
    let (status, body) = h
        .call(
            "POST",
            "/api/track/new",
            Some(json!({"account": "fitness:bike", "kind": "sum", "unit": "km", "goal": {"period": "weekly", "amount": "50"}})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["missingCommodity"], "km");
    assert!(body["goal"]["file"].is_string(), "{body}");
    assert!(
        h.read("main.journal")
            .contains("account fitness:bike  ; track:sum, unit:km")
    );
    let (status, body) = h
        .call(
            "POST",
            "/api/track/commodity",
            Some(json!({"unit": "km", "near": "fitness:bike"})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(h.read("main.journal").contains("commodity 1.0 km"));
    assert_eq!(
        h.tracker("fitness:bike").await["missingCommodity"],
        Value::Null
    );
    // The same account again is refused.
    let (status, _) = h
        .call(
            "POST",
            "/api/track/new",
            Some(json!({"account": "fitness:bike", "kind": "sum"})),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
}

#[tokio::test(flavor = "multi_thread")]
async fn save_as_report_writes_a_new_file_and_never_overwrites() {
    let h = harness();
    let (status, body) = h.call("GET", "/api/track/folders", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["folders"], json!(["", "reports"]));
    let save = json!({"tracker": "fitness:run", "interval": "W", "folder": "reports"});
    let (status, first) = h
        .call("POST", "/api/track/save-report", Some(save.clone()))
        .await;
    assert_eq!(status, StatusCode::OK, "{first}");
    assert_eq!(first["path"], "reports/fitness-run.md");
    let text = h.read("reports/fitness-run.md");
    assert!(text.starts_with("---\ntype: report\n"), "{text}");
    // Plan 58 B: relative to the report, so it works from any folder opened.
    assert!(text.contains("journal: ../main.journal"), "{text}");
    let (_, second) = h.call("POST", "/api/track/save-report", Some(save)).await;
    assert_eq!(second["path"], "reports/fitness-run-2.md");
    assert_eq!(h.read("reports/fitness-run.md"), text);
    let (status, _) = h
        .call(
            "POST",
            "/api/track/save-report",
            Some(json!({"tracker": "run", "folder": "../out"})),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_detail_lists_entries_and_the_report_text() {
    let h = harness();
    let (status, body) = h
        .call(
            "GET",
            &format!("/api/track/detail?tracker=fitness:run&interval=M&today={TODAY}"),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["interval"], "M");
    assert_eq!(body["entries"][0]["date"], "2026-12-02");
    assert_eq!(body["entries"][0]["file"], "log.journal");
    assert_eq!(body["blocks"].as_array().unwrap().len(), 5);
    assert_eq!(body["blocks"][0]["title"], "Summary");
    assert!(
        body["report"]
            .as_str()
            .unwrap()
            .contains("-M -b \"12 months ago\"")
    );
    assert_eq!(body["name"], "fitness-run");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_accounts_editor_lists_and_saves_a_tag() {
    let h = harness();
    let (status, listing) = h
        .call("GET", &format!("/api/accounts?today={TODAY}"), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{listing}");
    assert_eq!(listing["journal"], "main.journal");
    let file = &listing["files"][0];
    assert_eq!(file["journalId"], "main.journal");
    let coffee = file["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["name"] == "expenses:coffee")
        .unwrap();
    let (status, saved) = h
        .call(
            "PUT",
            "/api/accounts/main.journal",
            Some(json!({
                "revision": file["revision"],
                "edits": [{"kind": "replace", "index": coffee["index"], "tags": [{"name": "type", "value": "X"}, {"name": "kpi", "value": "treat"}], "note": ""}],
            })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    assert!(
        h.read("main.journal")
            .contains("account expenses:coffee    ; type: X, kpi: treat")
            || h.read("main.journal")
                .contains("account expenses:coffee  ; type: X, kpi: treat"),
        "{}",
        h.read("main.journal")
    );
    // The old revision is stale now.
    let (status, _) = h
        .call(
            "PUT",
            "/api/accounts/main.journal",
            Some(json!({"revision": file["revision"], "edits": []})),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    let (status, _) = h
        .call("GET", "/api/accounts?journal=other.journal", None)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

// ---------------------------------------------------------------------------
// Plan 58 C: money lines, favourites, the date chip, live announcements
// ---------------------------------------------------------------------------

async fn quick(h: &Harness, body: Value) -> (StatusCode, Value) {
    let mut body = body;
    body["today"] = json!(TODAY);
    h.call("POST", "/api/track/quick", Some(body)).await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_money_line_previews_the_entry_then_writes_it_and_undo_takes_it_out() {
    let h = harness();
    let before = h.read("log.journal");
    let (status, read) = quick(&h, json!({"line": "cash $5 coffee ; latte"})).await;
    assert_eq!(status, StatusCode::OK, "{read}");
    let preview = &read["preview"];
    assert_eq!(preview["type"], "money");
    assert_eq!(preview["to"], "expenses:coffee");
    assert_eq!(preview["from"], "assets:cash");
    assert_eq!(preview["amount"], "$5");
    assert_eq!(
        preview["text"],
        "2026-12-07 latte\n    expenses:coffee  $5\n    assets:cash\n"
    );
    assert_eq!(h.read("log.journal"), before, "a preview writes nothing");

    let (status, done) = quick(&h, json!({"line": "cash $5 coffee ; latte", "log": true})).await;
    assert_eq!(status, StatusCode::OK, "{done}");
    // The coffee's latest posting is in log.journal.
    assert_eq!(done["logged"]["file"], "log.journal");
    assert!(
        h.read("log.journal")
            .contains("2026-12-07 latte\n    expenses:coffee  $5\n    assets:cash\n")
    );
    let (status, body) = h
        .call(
            "POST",
            "/api/track/undo",
            Some(json!({"undo": done["logged"]["undo"]})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(h.read("log.journal"), before);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_ambiguous_money_word_asks_and_refuses_to_log() {
    let h = harness();
    // `c` starts both cash and coffee.
    let (status, read) = quick(&h, json!({"line": "c $5 coffee"})).await;
    assert_eq!(status, StatusCode::OK, "{read}");
    assert_eq!(read["ask"]["word"], "c");
    assert_eq!(
        read["ask"]["candidates"],
        json!(["assets:cash", "expenses:coffee"])
    );
    let (status, body) = quick(&h, json!({"line": "c $5 coffee", "log": true})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    // A line that isn't money keeps the tracker's word.
    let (status, body) = quick(&h, json!({"line": "swim 3"})).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    let (status, body) = quick(&h, json!({"line": "cash $5 zebra"})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(body.to_string().contains("zebra"), "{body}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_date_chip_is_the_default_and_the_line_wins() {
    let h = harness();
    let (_, read) = quick(&h, json!({"line": "floss", "date": "yesterday"})).await;
    assert_eq!(read["preview"]["date"], "2026-12-06", "{read}");
    let (_, read) = quick(&h, json!({"line": "floss 12-03", "date": "yesterday"})).await;
    assert_eq!(read["preview"]["date"], "2026-12-03", "{read}");
    let (_, read) = quick(&h, json!({"line": "cash $5 coffee", "date": "mon"})).await;
    assert_eq!(read["preview"]["date"], "2026-12-07", "{read}");
    let (status, _) = quick(&h, json!({"line": "floss", "date": "someday"})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test(flavor = "multi_thread")]
async fn favourites_are_saved_per_folder_in_the_global_file_and_make_the_slots() {
    let h = harness();
    let (status, body) = h.call("GET", "/api/track/favourites", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    // Nothing pinned: the recents, latest first, from slot 6.
    let keys = |body: &Value| -> Vec<(u64, String)> {
        body["slots"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| {
                (
                    s["key"].as_u64().unwrap(),
                    s["account"].as_str().unwrap().to_string(),
                )
            })
            .collect()
    };
    assert_eq!(
        keys(&body),
        [
            (6, "body:weight".to_string()),
            (7, "habits:floss".to_string()),
            (8, "mood".to_string()),
            (9, "fitness:run".to_string()),
        ]
    );

    let pinned = json!([
        {"account": "fitness:run", "commodity": "mi"},
        {"account": "expenses:coffee", "from": "assets:cash", "commodity": "$"},
        {"account": "gone:away"},
    ]);
    let (status, body) = h
        .call(
            "PUT",
            "/api/track/favourites",
            Some(json!({"pinned": pinned})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let slots = body["slots"].as_array().unwrap();
    assert_eq!(slots[0]["key"], 1);
    assert_eq!(slots[0]["trackerKind"], "sum");
    assert_eq!(slots[0]["journal"], "main.journal");
    assert_eq!(slots[1]["from"], "assets:cash");
    assert_eq!(slots[1]["journal"], "main.journal");
    assert_eq!(slots[1]["missing"], false);
    assert_eq!(slots[2]["missing"], true);
    // A pinned tracker leaves the recents.
    assert!(
        !slots[3..].iter().any(|s| s["account"] == "fitness:run"),
        "{body}"
    );

    // Saved in the app's ui-prefs.toml, keyed by the folder; never in the folder.
    let global = std::fs::read_to_string(h.config.join("ui-prefs.toml")).expect("global file");
    assert!(global.contains("[ledgers."), "{global}");
    assert!(global.contains("account = \"expenses:coffee\""), "{global}");
    assert!(!h.root.join("ledgeline.toml").exists());

    // A bad favourite is a 400 and changes nothing.
    let (status, _) = h
        .call(
            "PUT",
            "/api/track/favourites",
            Some(json!({"pinned": [{"account": ""}]})),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (_, body) = h.call("GET", "/api/track/favourites", None).await;
    assert_eq!(body["slots"][0]["account"], "fitness:run");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_picked_favourite_fixes_the_tracker_or_the_money_pair() {
    let h = harness();
    let (_, read) = quick(
        &h,
        json!({"line": "2.5", "pick": {"account": "fitness:run", "commodity": "mi"}}),
    )
    .await;
    assert_eq!(read["preview"]["tracker"], "fitness:run", "{read}");
    assert_eq!(read["preview"]["value"], "2.5 mi");
    let (_, read) = quick(&h, json!({"line": "", "pick": {"account": "habits:floss"}})).await;
    assert_eq!(read["preview"]["tracker"], "habits:floss", "{read}");
    let (status, read) = quick(
        &h,
        json!({"line": "4.25", "pick": {"account": "expenses:coffee", "from": "assets:cash", "commodity": "$"}, "log": true}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{read}");
    assert_eq!(read["preview"]["amount"], "$4.25");
    assert!(
        h.read("log.journal")
            .contains("    expenses:coffee  $4.25\n    assets:cash\n")
    );
    // A picked tracker refuses words it doesn't take.
    let (status, _) = quick(
        &h,
        json!({"line": "2.5 floss", "pick": {"account": "fitness:run"}}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_write_is_announced_at_once() {
    let h = harness();
    let mut changes = h.state.folder().expect("open").subscribe();
    let (status, body) = h
        .call(
            "POST",
            "/api/track/log",
            Some(json!({"tracker": "habits:floss", "today": TODAY})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    // Sent before the answer: no waiting on the watcher's quiet period.
    let changed = changes.try_recv().expect("announced");
    assert_eq!(changed.paths, ["log.journal"]);
    let (status, _) = quick(&h, json!({"line": "cash $5 coffee", "log": true})).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        changes.try_recv().expect("announced").paths,
        ["log.journal"]
    );
}
