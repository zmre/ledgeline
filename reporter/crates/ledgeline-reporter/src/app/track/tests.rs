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
    harness_over(|root| {
        copy_dir(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/track"),
            root,
        );
    })
}

/// Two sets of books in one folder, both tracking `time:admin`.
fn two_books() -> Harness {
    harness_over(|root| {
        std::fs::create_dir(root).expect("mkdir");
        let write = |name: &str, text: &str| std::fs::write(root.join(name), text).expect("write");
        write(
            "business.journal",
            "account time:admin  ; track:duration\naccount time:sales  ; track:duration\n\n\
             2026-12-01 invoices\n    (time:admin)  1.5 h\n\n2026-12-02 calls\n    (time:sales)  1 h\n",
        );
        write(
            "personal.journal",
            "account time:admin  ; track:duration\naccount habits:floss  ; track:check\n\n\
             2026-12-03 taxes\n    (time:admin)  0.5 h\n",
        );
    })
}

fn harness_over(fill: impl FnOnce(&Path)) -> Harness {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().join("track");
    fill(&root);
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

impl Harness {
    /// Log `value` for the run tracker and answer its undo token.
    async fn log_run(&self, value: &str) -> Value {
        let (status, logged) = self
            .call(
                "POST",
                "/api/track/log",
                Some(json!({"tracker": "run", "value": value, "today": TODAY})),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{logged}");
        logged["undo"].clone()
    }

    async fn undo(&self, token: &Value) -> (StatusCode, Value) {
        self.call("POST", "/api/track/undo", Some(json!({"undo": token})))
            .await
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn entries_undo_one_after_another() {
    let h = harness();
    let before = h.read("log.journal");
    let first = h.log_run("3").await;
    let between = h.read("log.journal");
    let second = h.log_run("4").await;
    let (status, body) = h.undo(&second).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(h.read("log.journal"), between);
    // The first undo replaced the file: the one before it still applies.
    let (status, body) = h.undo(&first).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(h.read("log.journal"), before);
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn an_undo_that_could_not_write_can_be_tried_again() {
    use std::os::unix::fs::PermissionsExt as _;
    let h = harness();
    let before = h.read("log.journal");
    let token = h.log_run("3").await;
    let mode = |mode| {
        std::fs::set_permissions(&h.root, std::fs::Permissions::from_mode(mode)).expect("chmod");
    };
    mode(0o555);
    let (status, body) = h.undo(&token).await;
    mode(0o755);
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{body}");
    let (status, body) = h.undo(&token).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(h.read("log.journal"), before);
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
    let mut changes = h.state.folder().expect("open").subscribe();
    let (status, first) = h
        .call("POST", "/api/track/save-report", Some(save.clone()))
        .await;
    assert_eq!(status, StatusCode::OK, "{first}");
    assert_eq!(first["path"], "reports/fitness-run.md");
    assert_eq!(
        changes.try_recv().expect("announced").paths,
        ["reports/fitness-run.md"]
    );
    let text = h.read("reports/fitness-run.md");
    assert!(text.starts_with("---\ntype: report\n"), "{text}");
    // Relative to the report, so it works from any folder opened.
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
async fn the_detail_measures_a_quarterly_goal_by_the_quarter() {
    // The blocks read the real clock.
    let today = crate::app::blocks::local_today();
    let h = harness_over(|root| {
        std::fs::create_dir_all(root).expect("mkdir");
        let text = format!(
            "commodity 1.0 mi\naccount run  ; track: sum, unit: mi\n\n\
             ~ quarterly\n    (run)  300 mi\n\n{today}\n    (run)  40 mi\n"
        );
        std::fs::write(root.join("main.journal"), text).expect("write");
    });
    let (status, body) = h
        .call("GET", "/api/track/detail?tracker=run&interval=M", None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let goal = body["blocks"]
        .as_array()
        .expect("blocks")
        .iter()
        .find(|b| b["title"] == "Goal")
        .expect("a goal block")
        .to_string();
    assert!(goal.contains("40.0 mi of 300.0 mi"), "{goal}");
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

/// By week the Summary is the last 7 days, not the week so far (just today
/// on a Monday). hledger reads the real clock, not `today=`, so this only
/// checks that the block renders under its title. Pinned with hledger's
/// `--today 2026-12-07`, the fixture's last 7 days read 6.5 mi where the
/// `-W` week read 0.
#[tokio::test(flavor = "multi_thread")]
async fn the_week_summary_is_the_last_seven_days() {
    let h = harness();
    let (status, body) = h
        .call(
            "GET",
            &format!("/api/track/detail?tracker=fitness:run&interval=W&today={TODAY}"),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let summary = &body["blocks"][0];
    assert_eq!(summary["title"], "Summary");
    assert!(summary["error"].is_null(), "{summary}");
    let svg = summary["svg"].as_str().expect("an svg");
    assert!(svg.contains("<title id=\"lr-"), "{svg}");
    assert!(svg.contains(">Last 7 days</title>"), "{svg}");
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
// Money lines, favourites, the date chip, live announcements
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
async fn a_line_two_journals_can_take_asks_which() {
    let h = two_books();
    let line = |journal: Option<&str>, log: bool| json!({"line": "1h admin", "journal": journal, "log": log});
    let (status, read) = quick(&h, line(None, false)).await;
    assert_eq!(status, StatusCode::OK, "{read}");
    assert_eq!(
        read,
        json!({"which": [
            {"journal": "business.journal", "name": "business"},
            {"journal": "personal.journal", "name": "personal"},
        ]})
    );
    // Never written to a guess.
    let before = (h.read("business.journal"), h.read("personal.journal"));
    let (status, body) = quick(&h, line(None, true)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(body.to_string().contains("business or personal"), "{body}");
    assert_eq!(
        before,
        (h.read("business.journal"), h.read("personal.journal"))
    );

    let (_, read) = quick(&h, line(Some("personal.journal"), false)).await;
    assert_eq!(read["preview"]["journal"], "personal.journal", "{read}");
    assert_eq!(read["preview"]["place"], "personal");
    let (status, done) = quick(&h, line(Some("personal.journal"), true)).await;
    assert_eq!(status, StatusCode::OK, "{done}");
    assert_eq!(done["logged"]["file"], "personal.journal");
    assert_eq!(before.0, h.read("business.journal"));

    // One journal's own needs no answer, whatever was answered before.
    for (text, journal) in [
        ("1h sales", "business.journal"),
        ("floss", "personal.journal"),
    ] {
        let (_, read) = quick(&h, json!({"line": text, "journal": "gone.journal"})).await;
        assert_eq!(read["preview"]["journal"], journal, "{read}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_favourite_is_logged_in_its_own_journal() {
    let h = two_books();
    let (_, body) = h.call("GET", "/api/track/favourites", None).await;
    let seen = |body: &Value| -> Vec<(u64, String, String, Value)> {
        let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
        body["slots"]
            .as_array()
            .expect("slots")
            .iter()
            .map(|s| {
                (
                    s["key"].as_u64().unwrap(),
                    text(&s["account"]),
                    text(&s["journal"]),
                    s["place"].clone(),
                )
            })
            .collect()
    };
    let slot = |key, account: &str, journal: &str, place: Value| {
        (key, account.to_string(), journal.to_string(), place)
    };
    // Two recents of one account: each is its own.
    assert_eq!(
        seen(&body),
        [
            slot(6, "time:admin", "personal.journal", json!("personal")),
            slot(7, "time:sales", "business.journal", Value::Null),
            slot(8, "time:admin", "business.journal", json!("business")),
        ]
    );
    let pinned = json!({"pinned": [
        {"account": "time:admin", "journal": "personal.journal"},
        // Its journal was renamed: the first with the account.
        {"account": "time:sales", "journal": "work-2025.journal"},
    ]});
    let (status, body) = h.call("PUT", "/api/track/favourites", Some(pinned)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        seen(&body),
        [
            slot(1, "time:admin", "personal.journal", json!("personal")),
            slot(2, "time:sales", "business.journal", Value::Null),
            slot(6, "time:admin", "business.journal", json!("business")),
        ]
    );

    // Still there but no longer tracking it: gone, never another journal's.
    let pinned = json!({"pinned": [{"account": "time:sales", "journal": "personal.journal"}]});
    let (_, body) = h.call("PUT", "/api/track/favourites", Some(pinned)).await;
    assert_eq!(body["slots"][0]["missing"], true, "{body}");
    assert_eq!(body["slots"][0]["journal"], "personal.journal");

    let pick = |journal: &str| json!({"line": "45m", "log": true, "pick": {"account": "time:admin", "journal": journal}});
    for journal in ["personal.journal", "business.journal"] {
        let (status, done) = quick(&h, pick(journal)).await;
        assert_eq!(status, StatusCode::OK, "{done}");
        assert_eq!(done["logged"]["file"], journal);
    }
    let (status, body) = quick(&h, pick("gone.journal")).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_tracker_says_its_journal_only_beside_its_twin() {
    let h = two_books();
    let (_, body) = h
        .call("GET", &format!("/api/track?today={TODAY}"), None)
        .await;
    let places: Vec<(&str, &Value)> = body["trackers"]
        .as_array()
        .expect("trackers")
        .iter()
        .map(|t| (t["account"].as_str().unwrap(), &t["place"]))
        .collect();
    assert_eq!(places.len(), 4, "{places:?}");
    for (account, place) in places {
        assert_eq!(
            place.is_null(),
            account != "time:admin",
            "{account}: {place}"
        );
    }
}

#[test]
fn journals_are_named_by_what_tells_them_apart() {
    let names = |paths: &[&str]| -> Vec<String> {
        let journals: Vec<_> = paths
            .iter()
            .map(|p| ledgeline_core::vault::VaultPath::new(p).expect("a path"))
            .collect();
        let places = super::Places::new(&journals);
        paths
            .iter()
            .map(|p| places.of(p).expect("one of them").to_string())
            .collect()
    };
    assert_eq!(
        names(&["business.journal", "me/home.j"]),
        ["business", "home"]
    );
    assert_eq!(
        names(&["2025/work.journal", "2026/work.journal"]),
        ["2025/work", "2026/work"]
    );
    assert_eq!(
        names(&["a.journal", "a.timedot"]),
        ["a.journal", "a.timedot"]
    );
    assert_eq!(
        names(&["work.journal", "2026/work.journal"]),
        ["work.journal", "2026/work"]
    );
}

/// A list or a preview reuses the parse until a file changes, wherever the
/// file is and whether or not a watcher has said so.
#[tokio::test(flavor = "multi_thread")]
async fn reads_share_a_parse_and_see_an_edit_at_once() {
    use super::{ReadBooks, read_books};
    let h = harness_over(|root| {
        std::fs::create_dir_all(root).expect("mkdir");
        let write = |name: &str, text: &str| std::fs::write(root.join(name), text).expect("write");
        write(
            "main.journal",
            "account run  ; track: sum\n\ninclude ../outside.journal\n",
        );
        write("../outside.journal", &format!("{TODAY}\n    (run)  3\n"));
    });
    let folder = h.state.folder().expect("open");
    let journal = ledgeline_core::vault::VaultPath::new("main.journal").expect("a path");
    let shared = || match read_books(&folder, &journal).expect("reads") {
        ReadBooks::Shared(inputs, _) => inputs,
        ReadBooks::Own(_) => panic!("parsed again"),
    };
    assert!(Arc::ptr_eq(&shared(), &shared()));
    assert_eq!(h.tracker("run").await["card"]["value"], "3");

    std::fs::write(
        h.root.join("../outside.journal"),
        format!("{TODAY}\n    (run)  5\n"),
    )
    .expect("write");
    assert_eq!(h.tracker("run").await["card"]["value"], "5");
    let (status, body) = quick(&h, json!({"line": "2 run"})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_trackers_goal_is_announced_too() {
    let h = harness_over(|root| {
        std::fs::create_dir_all(root).expect("mkdir");
        let write = |name: &str, text: &str| std::fs::write(root.join(name), text).expect("write");
        write(
            "main.journal",
            "account run  ; track: sum\n\ninclude goals.journal\n",
        );
        write("goals.journal", "~ weekly\n    (run)  20\n");
    });
    let mut changes = h.state.folder().expect("open").subscribe();
    let (status, body) = h
        .call(
            "POST",
            "/api/track/new",
            Some(json!({"account": "bike", "kind": "sum", "goal": {"period": "weekly", "amount": "50"}})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["goal"]["file"], "goals.journal");
    let announced = [(); 2].map(|()| changes.try_recv().map(|c| c.paths.clone()).ok());
    assert_eq!(
        announced,
        [
            Some(vec!["main.journal".to_string()]),
            Some(vec!["goals.journal".to_string()])
        ]
    );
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

// ---------------------------------------------------------------------------
// Full entry and templates
// ---------------------------------------------------------------------------

fn book(log: bool) -> Value {
    json!({
        "date": "today",
        "description": "The Left Hand of Darkness",
        "tags": [{"name": "author", "value": "Le Guin"}, {"name": "format", "value": "audio"}],
        "rows": [
            {"account": "reading:books", "amount": "1", "commodity": "book"},
            {"account": "reading:minutes", "amount": "540", "commodity": "min"},
        ],
        "today": TODAY,
        "log": log,
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn a_full_entry_previews_writes_and_undoes_like_a_quick_one() {
    let h = harness();
    let before = h.read("main.journal");
    let (status, read) = h.call("POST", "/api/track/entry", Some(book(false))).await;
    assert_eq!(status, StatusCode::OK, "{read}");
    assert_eq!(read["preview"]["file"], "main.journal");
    assert_eq!(
        read["preview"]["text"],
        "2026-12-07 The Left Hand of Darkness  ; author:Le Guin, format:audio\n    \
         (reading:books)    1 book\n    (reading:minutes)  540 min\n"
    );
    assert_eq!(h.read("main.journal"), before, "a preview writes nothing");

    let (status, written) = h.call("POST", "/api/track/entry", Some(book(true))).await;
    assert_eq!(status, StatusCode::OK, "{written}");
    let undo = written["logged"]["undo"]
        .as_str()
        .expect("undoable")
        .to_string();
    assert!(
        h.read("main.journal")
            .contains("(reading:minutes)  540 min")
    );
    // The new account is a tracker now (inferred), with its card.
    assert_eq!(h.tracker("reading:books").await["kind"], "check");

    let (status, _) = h
        .call("POST", "/api/track/undo", Some(json!({"undo": undo})))
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(h.read("main.journal"), before);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_comma_that_could_be_a_decimal_mark_is_refused() {
    let h = harness();
    let before = (h.read("main.journal"), h.read("log.journal"));
    let mut entry = book(true);
    entry["rows"][1]["amount"] = json!("4,50");
    let goal = json!({"tracker": "fitness:run", "period": "weekly", "amount": "2,5"});
    for (method, uri, body, instead) in [
        ("POST", "/api/track/entry", entry, "write 4.50"),
        ("PUT", "/api/track/goal", goal, "write 2.5"),
    ] {
        let (status, body) = h.call(method, uri, Some(body)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{uri}: {body}");
        let error = body["error"].as_str().expect("a reason");
        assert!(error.contains(instead), "{uri}: {error}");
    }
    assert_eq!((h.read("main.journal"), h.read("log.journal")), before);
    // A comma that groups thousands is unambiguous.
    let mut entry = book(true);
    entry["rows"][1]["amount"] = json!("1,540");
    let (status, body) = h.call("POST", "/api/track/entry", Some(entry)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        body["logged"]["text"]
            .as_str()
            .is_some_and(|text| text.contains("1540 min")),
        "{body}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn books_that_write_a_comma_take_one_in_every_form() {
    let h = harness_over(|root| {
        std::fs::create_dir(root).expect("mkdir");
        std::fs::write(
            root.join("main.journal"),
            "commodity 1.000,00 €\n\naccount bike  ; track: sum, unit: km\n\
             account expenses:kaffee  ; type: X\naccount assets:bar  ; type: C\n",
        )
        .expect("write");
    });
    let post = async |uri: &str, method: &str, body: Value| {
        let (status, answer) = h.call(method, uri, Some(body)).await;
        assert_eq!(status, StatusCode::OK, "{uri}: {answer}");
        answer
    };
    let line = |line: &str| json!({"line": line, "today": TODAY, "log": true});
    // The logger's line, a card's own field, and an iPhone's point.
    post("/api/track/quick", "POST", line("bike 3,1")).await;
    post(
        "/api/track/log",
        "POST",
        json!({"tracker": "bike", "value": "2,25", "today": TODAY}),
    )
    .await;
    post("/api/track/quick", "POST", line("bike 1.5")).await;
    let kaffee = post("/api/track/quick", "POST", line("bar 4,50 € kaffee")).await;
    assert_eq!(kaffee["preview"]["amount"], "4,50 €");
    post(
        "/api/track/entry",
        "POST",
        json!({
            "rows": [
                {"account": "bike", "amount": "0,75", "commodity": "km"},
                {"account": "expenses:kaffee", "amount": "1.234,50", "commodity": "€", "real": true},
                {"account": "assets:bar", "real": true},
            ],
            "today": TODAY,
            "log": true,
        }),
    )
    .await;
    let goal = json!({"tracker": "bike", "period": "weekly", "amount": "7,5"});
    post("/api/track/goal", "PUT", goal).await;
    post(
        "/api/track/new",
        "POST",
        json!({
            "account": "swim", "kind": "sum", "unit": "km",
            "goal": {"period": "weekly", "amount": "1,5"},
        }),
    )
    .await;

    let books = h.read("main.journal");
    for written in [
        "    (bike)  3,1 km\n",
        "    (bike)  2,25 km\n",
        "    (bike)  1,5 km\n",
        "    expenses:kaffee  4,50 €\n",
        "    (bike)           0,75 km\n    expenses:kaffee  1234,50 €\n",
        "    (bike)  7,5 km\n",
        "    (swim)  1,5 km\n",
    ] {
        assert!(books.contains(written), "{written:?} in {books}");
    }
    let card = h.tracker("bike").await["card"].clone();
    assert_eq!(
        (&card["value"], &card["goal"]),
        (&json!("7.60"), &json!("7.5"))
    );
    assert_eq!(card["done"], true);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unbalanced_real_entry_is_refused_with_the_reason() {
    let h = harness();
    let before = h.read("log.journal");
    let entry = json!({
        "description": "Bookshop",
        "rows": [
            {"account": "expenses:coffee", "amount": "18", "commodity": "$", "real": true},
            {"account": "assets:cash", "amount": "-15", "commodity": "$", "real": true},
        ],
        "today": TODAY,
        "log": true,
    });
    let (status, body) = h.call("POST", "/api/track/entry", Some(entry)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let error = body.to_string();
    assert!(
        error.contains("don't balance: they add up to 3 $"),
        "{error}"
    );
    let (status, body) = h
        .call(
            "POST",
            "/api/track/entry",
            Some(json!({"rows": [{"account": "reading:books", "amount": "x"}], "today": TODAY})),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(
        body.to_string().contains("row 1: `x` is not a number"),
        "{body}"
    );
    assert_eq!(h.read("log.journal"), before);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_saved_template_is_listed_pinned_and_writes_to_its_file() {
    let h = harness();
    let lift = json!({
        "date": "2026-12-06",
        "description": "Lift",
        "tags": [{"name": "session", "value": "A"}],
        "rows": [
            {"account": "fitness:lift:squat:reps", "amount": "15", "commodity": "rep"},
            {"account": "fitness:lift:squat:weight", "amount": "225", "commodity": "lb", "level": true},
        ],
        "saveAs": "Lift",
        "today": TODAY,
        "log": true,
    });
    let (status, body) = h.call("POST", "/api/track/entry", Some(lift.clone())).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        h.read("main.journal")
            .contains("2026-12-06 Lift  ; session:A, template:Lift\n")
    );
    // The name is taken now.
    let (status, body) = h.call("POST", "/api/track/entry", Some(lift)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body.to_string().contains("already called `Lift`"), "{body}");

    let (status, body) = h.call("GET", "/api/track/templates", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let template = &body["templates"][0];
    assert_eq!(template["name"], "Lift");
    assert_eq!(template["file"], "main.journal");
    assert_eq!(template["tags"], json!([{"name": "session", "value": "A"}]));
    assert_eq!(template["rows"][1]["level"], true);
    assert_eq!(template["rows"][1]["amount"], "225");
    assert_eq!(template["lastUsed"], Value::Null);
    let weight = body["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["account"] == "body:weight")
        .cloned()
        .expect("accounts");
    assert_eq!(weight["unit"], "lb");
    assert_eq!(body["commodities"][0]["journal"], "main.journal");
    let names = body["commodities"][0]["names"].as_array().unwrap();
    assert!(names.contains(&json!("lb")), "{names:?}");

    // Pinned by name; a slot says which journal has it.
    let (status, body) = h
        .call(
            "PUT",
            "/api/track/favourites",
            Some(json!({"pinned": [{"template": "Lift"}, {"template": "Gone"}]})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["slots"][0]["template"], "Lift");
    assert_eq!(body["slots"][0]["journal"], "main.journal");
    assert_eq!(body["slots"][1]["missing"], true);
    let global = std::fs::read_to_string(h.config.join("ui-prefs.toml")).expect("global file");
    assert!(global.contains("template = \"Lift\""), "{global}");

    // Used: the entry goes to the template's file, without the tag, and an
    // unpinned template shows in the recents.
    let next = json!({
        "date": "2026-12-08",
        "description": "Lift",
        "tags": [{"name": "session", "value": "B"}],
        "rows": [
            {"account": "fitness:lift:squat:reps", "amount": "15", "commodity": "rep"},
            {"account": "fitness:lift:squat:weight", "amount": "230", "commodity": "lb", "level": true},
        ],
        "template": "Lift",
        "today": TODAY,
        "log": true,
    });
    let (status, body) = h.call("POST", "/api/track/entry", Some(next)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["logged"]["why"], "its template");
    assert!(
        !body["logged"]["text"]
            .as_str()
            .unwrap()
            .contains("template:")
    );
    let (_, body) = h
        .call("PUT", "/api/track/favourites", Some(json!({"pinned": []})))
        .await;
    assert_eq!(body["slots"][0]["template"], "Lift", "{body}");
    assert_eq!(body["slots"][0]["kind"], "recent");
}

#[tokio::test(flavor = "multi_thread")]
async fn use_as_template_tags_the_listed_entry_only() {
    let h = harness();
    let before = h.read("log.journal");
    let (status, detail) = h
        .call(
            "GET",
            &format!("/api/track/detail?tracker=fitness:run&interval=W&today={TODAY}"),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{detail}");
    let entry = detail["entries"][0].clone();
    assert_eq!(entry["date"], "2026-12-02");
    let mark = |date: &str| {
        json!({
            "file": entry["file"],
            "line": entry["line"],
            "date": date,
            "name": "Run",
        })
    };
    // A stale listing (the date no longer matches) is a conflict.
    let (status, _) = h
        .call("POST", "/api/track/template", Some(mark("2026-12-01")))
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    let (status, body) = h
        .call("POST", "/api/track/template", Some(mark("2026-12-02")))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        h.read("log.journal"),
        before.replace(
            "2026-12-02 run  ; type:trail\n",
            "2026-12-02 run  ; type:trail, template:Run\n"
        )
    );
}

// A hand-made `[reporter] journals` narrows what Track and
// Metrics read; an entry it can't use goes to the Problems drawer.
#[tokio::test(flavor = "multi_thread")]
async fn reporter_journals_narrow_track_and_bad_entries_are_problems() {
    let h = harness();
    let toml =
        "[reporter]\njournals = [\"log.journal\", \"missing.journal\", \"../out.journal\"]\n";
    std::fs::write(h.root.join("ledgeline.toml"), toml).expect("write");
    // There, but outside the folder.
    std::fs::write(
        h.root.parent().expect("parent").join("out.journal"),
        "2026-12-01 x\n    (a)  1\n",
    )
    .expect("write");
    let (status, body) = h
        .call("GET", &format!("/api/track?today={TODAY}"), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["journals"], json!(["log.journal"]));
    let warnings: Vec<&str> = body["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(
        warnings.iter().any(|w| w.contains("missing.journal")),
        "{warnings:?}"
    );
    assert!(
        warnings
            .iter()
            .any(|w| w.contains("../out.journal") && w.contains("outside the folder")),
        "{warnings:?}"
    );
    // Read only: the file is as written.
    assert_eq!(h.read("ledgeline.toml"), toml);

    // Nothing usable: Track reads the usual journals, and says why.
    std::fs::write(
        h.root.join("ledgeline.toml"),
        "[reporter]\njournals = [\"gone.journal\"]\n",
    )
    .expect("write");
    let (status, body) = h
        .call("GET", &format!("/api/track?today={TODAY}"), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["journals"], json!(["main.journal"]));
    assert!(
        body["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w.as_str().is_some_and(|w| w.contains("usual journals"))),
        "{body}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_journal_added_after_the_folder_opened_is_read_once_it_changes() {
    // A folder opened with no journal yet kept answering "none was found"
    // after one was written: the folder's journals were worked out once.
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().join("books");
    std::fs::create_dir_all(&root).expect("mkdir");
    std::fs::write(root.join("notes.md"), "# Notes\n").expect("write");
    let state = AppState::new(AppDirs::under(dir.path()), None, false);
    state
        .open(&Target::of(&root).expect("a folder"))
        .expect("opens");
    let token = AccessToken::parse(TOKEN).expect("token");
    let gate = Arc::new(MbrGate::new(token.clone(), PORT, Vec::new()).expect("gate"));
    let h = Harness {
        root: root.canonicalize().expect("canonical"),
        config: dir.path().join("config"),
        router: router_with_gate(state.clone(), Security::local(token, PORT), gate),
        state,
        _dir: dir,
    };
    let uri = format!("/api/track?today={TODAY}");
    let (status, body) = h.call("GET", &uri, None).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");

    let journal = h.root.join("main.journal");
    std::fs::write(
        &journal,
        "2026-12-01 Lunch\n    expenses:food  $10\n    assets:checking\n",
    )
    .expect("write");
    let folder = crate::app::api::open_folder(&h.state).expect("open");
    folder.apply_changes(&[journal]).await;

    let (status, body) = h.call("GET", &uri, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["journals"], json!(["main.journal"]));
}
