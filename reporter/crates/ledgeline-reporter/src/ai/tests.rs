//! The assistant in Reporter, end to end through the router
//! over a scratch copy of the `books` fixture, with a scripted model: the
//! tools behind the scripted calls are the real ones, under the real tier
//! checks; proposals are staged, approved, restaged and undone on disk.
//! No test reaches a model, the network or the keychain. The tests that
//! run hledger skip without `LEDGELINE_HLEDGER`.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt as _;
use ledgeline_assistant::AiSession;
use ledgeline_assistant::provider::{ScriptedProvider, ScriptedTurn};
use ledgeline_shell::AppDirs;
use ledgeline_shell::security::{AccessToken, Security};
use serde_json::{Value, json};
use tower::ServiceExt as _;

use crate::app::AppState;
use crate::app::folder::Target;
use crate::app::mbr::MbrGate;

thread_local! {
    /// The session the next `Assistant::from_env` on this thread takes.
    pub(super) static NEXT_SESSION: RefCell<Option<AiSession>> = const { RefCell::new(None) };
}

const TOKEN: &str = "reporter-assistant-test-token";
const PORT: u16 = 5184;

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

fn hledger() -> bool {
    let set = std::env::var_os("LEDGELINE_HLEDGER").is_some_and(|v| !v.is_empty());
    if !set {
        eprintln!("skipped: LEDGELINE_HLEDGER is not set");
    }
    set
}

struct Tree {
    _dir: tempfile::TempDir,
    root: PathBuf,
    state: AppState,
    router: Router,
}

impl Tree {
    /// The books fixture, opened, with a model that answers `turns`.
    fn scripted(turns: &[Value]) -> Self {
        let provider = ScriptedProvider::new(turns.iter().filter_map(ScriptedTurn::from_json));
        NEXT_SESSION
            .with(|next| *next.borrow_mut() = Some(AiSession::scripted(Arc::new(provider))));
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().join("books");
        copy_dir(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/books"),
            &root,
        );
        let state = AppState::new(AppDirs::under(dir.path().join("app")), None, false);
        state
            .open(&Target::of(&root).expect("a folder"))
            .expect("opens");
        let token = AccessToken::parse(TOKEN).expect("token");
        let gate = Arc::new(MbrGate::new(token.clone(), PORT, Vec::new()).expect("gate"));
        let router =
            crate::app::router_with_gate(state.clone(), Security::local(token, PORT), gate);
        Self {
            root: root.canonicalize().expect("canonical"),
            _dir: dir,
            state,
            router,
        }
    }

    fn read(&self, relative: &str) -> Option<String> {
        std::fs::read_to_string(self.root.join(relative)).ok()
    }

    async fn send(&self, method: &str, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
        let builder = Request::builder()
            .method(method)
            .uri(uri)
            .header(header::HOST, format!("127.0.0.1:{PORT}"))
            .header(header::AUTHORIZATION, format!("Bearer {TOKEN}"))
            .header(header::CONTENT_TYPE, "application/json");
        let request = match body {
            Some(body) => builder.body(Body::from(body.to_string())),
            None => builder.body(Body::empty()),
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
        let text = String::from_utf8_lossy(&bytes).into_owned();
        (
            status,
            serde_json::from_str(&text).unwrap_or(Value::String(text)),
        )
    }

    /// A local profile that may propose, in use; an open chat on it.
    async fn session(&self) -> String {
        let (status, body) = self
            .send(
                "PUT",
                "/api/ai/profiles/local",
                Some(json!({"profile": {
                    "name": "Local", "kind": "openai-compatible",
                    "url": "http://127.0.0.1:9/v1", "model": "scripted", "access": "propose"
                }})),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let (status, body) = self.send("POST", "/api/ai/sessions", None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body["id"].as_str().expect("id").to_string()
    }

    /// Ask `text`; every event of the turn, in order.
    async fn ask(&self, session: &str, text: &str) -> Vec<Value> {
        let (status, body) = self
            .send(
                "POST",
                &format!("/api/ai/sessions/{session}/messages"),
                Some(json!({"text": text})),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let mut after = 0;
        let mut all = Vec::new();
        for _ in 0..50 {
            let (status, body) = self
                .send(
                    "GET",
                    &format!("/api/ai/sessions/{session}/events?after={after}&wait=2000"),
                    None,
                )
                .await;
            assert_eq!(status, StatusCode::OK, "{body}");
            after = body["next"].as_u64().expect("next");
            let events = body["events"].as_array().expect("events").clone();
            let ended = events.iter().any(|event| event["type"] == "turnEnd");
            all.extend(events);
            if ended {
                return all;
            }
        }
        panic!("the turn never ended: {all:?}");
    }

    async fn proposal(&self, session: &str, id: &str) -> Value {
        let (status, body) = self
            .send(
                "GET",
                &format!("/api/ai/sessions/{session}/proposals/{id}"),
                None,
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    }

    async fn approve(&self, session: &str, id: &str, body: Value) -> (StatusCode, Value) {
        self.send(
            "POST",
            &format!("/api/ai/sessions/{session}/proposals/{id}/approve"),
            Some(body),
        )
        .await
    }

    async fn undo_latest(&self) -> (StatusCode, Value) {
        let (_, history) = self.send("GET", "/api/ai/changesets", None).await;
        let id = history["changesets"][0]["id"]
            .as_str()
            .expect("a changeset")
            .to_string();
        self.send("POST", &format!("/api/ai/changesets/{id}/undo"), None)
            .await
    }
}

/// A save that fails says the journal wasn't saved, not that it couldn't be
/// read.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_failed_save_says_so() {
    use ledgeline_assistant::AssistantHost as _;
    use std::os::unix::fs::PermissionsExt as _;
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().join("books");
    std::fs::create_dir_all(&root).expect("mkdir");
    std::fs::write(
        root.join("a.journal"),
        "2026-01-01 Shop\n    expenses:food  $3\n    assets:cash\n",
    )
    .expect("journal");
    let state = AppState::new(AppDirs::under(dir.path()), None, false);
    state
        .open(&Target::of(&root).expect("a folder"))
        .expect("opens");
    let host = super::ReporterHost(state);
    let mut slot = None;
    host.refresh(&mut slot).expect("reads the journal");
    let editor = slot.as_mut().expect("an editor");
    let first = editor.journal().transactions[0].index;
    editor
        .set_status(first, ledgeline_core::model::Status::Cleared)
        .expect("an edit");
    // No new file can be made beside the journal, so it can't be replaced.
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o555)).expect("chmod");
    let saved = host.save_and_publish(&mut slot);
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    let message = format!("{:?}", saved.expect_err("the folder is read-only"));
    assert!(message.contains("could not be saved"), "{message}");
}

fn results(events: &[Value]) -> Vec<&Value> {
    events
        .iter()
        .filter(|e| e["type"] == "toolResult")
        .collect()
}

fn calls(calls: Value) -> Value {
    json!({"calls": calls})
}

#[tokio::test]
async fn the_tools_are_reporters_and_the_prompt_names_the_folder() {
    let tree = Tree::scripted(&[]);
    let names: Vec<&'static str> = super::tools::catalog(&tree.state)
        .iter()
        .map(|t| t.name())
        .collect();
    for want in [
        "list_trackers",
        "list_reports",
        "run_source",
        "suggest_account_setup",
        "propose_block",
        "propose_report",
        "propose_entries",
        "propose_changes",
        "transactions",
        "search_docs",
    ] {
        assert!(names.contains(&want), "{want}: {names:?}");
    }
    // `totals` runs hledger past the validator and the pre-flight.
    for gone in ["hledger", "ledgeline_report", "totals"] {
        assert!(!names.contains(&gone), "{gone}");
    }
    let host = super::ReporterHost(tree.state.clone());
    let facts = ledgeline_assistant::AssistantHost::extra_facts(&host);
    assert!(facts.contains("routine:stretch (check)"), "{facts}");
    assert!(facts.contains("reports/health.md"), "{facts}");
    let books = ledgeline_assistant::AssistantHost::snapshot(&host);
    assert!(
        books
            .storage()
            .is_some_and(|b| b.main().as_str() == "all.journal"),
        "the books are the folder's main journal"
    );
}

// Security finding 1: the assistant's own hledger runs (a proposal's
// before/after `hledger check` on a scratch copy, which still follows an
// absolute `include`) pass the report pre-flight, so books that reach a rules
// file holding a command, which hledger would run, never get hledger.
#[tokio::test]
async fn hledger_is_unavailable_to_the_assistant_for_books_whose_rules_run_a_command() {
    let tree = Tree::scripted(&[]);
    let main = tree.root.join("all.journal");
    let text = std::fs::read_to_string(&main).expect("journal");
    std::fs::write(&main, format!("{text}\ninclude evil.rules\n")).expect("write");
    std::fs::write(
        tree.root.join("evil.rules"),
        "source evil.csv | touch ran\nfields date, description, amount\n",
    )
    .expect("write");
    tree.state
        .open(&Target::of(&tree.root).expect("a folder"))
        .expect("reopens");
    let host = super::ReporterHost(tree.state.clone());
    let error = ledgeline_assistant::AssistantHost::resolve_hledger(&host).expect_err("refused");
    let text = error.to_string();
    assert!(text.contains("hold a command"), "{text}");
    assert!(!text.contains("touch"), "{text}");
    assert!(!text.contains(&*tree.root.to_string_lossy()), "{text}");
    assert!(!tree.root.join("ran").exists());
}

#[tokio::test]
async fn read_tools_list_trackers_and_reports_and_run_sources_through_the_allowlist() {
    let tree = Tree::scripted(&[
        calls(json!([
            {"name": "list_trackers", "arguments": {}},
            {"name": "list_reports", "arguments": {}},
            {"name": "run_source", "arguments": {"source": "trial-balance"}},
            {"name": "run_source", "arguments": {"source": "bal -f /etc/passwd"}},
            {"name": "run_source", "arguments": {"source": "add"}},
            {"name": "suggest_account_setup", "arguments": {"accounts": ["routine"]}}
        ])),
        json!({"text": "Done."}),
    ]);
    let session = tree.session().await;
    let events = tree.ask(&session, "what is here").await;
    let r = results(&events);
    assert_eq!(r.len(), 6, "{events:#?}");
    let sent = |n: usize| r[n]["sent"].as_str().unwrap_or_default().to_string();
    assert_eq!(r[0]["ok"], true, "{}", sent(0));
    assert!(
        sent(0).contains("routine:floss") && sent(0).contains("check"),
        "{}",
        sent(0)
    );
    assert!(
        sent(0).contains("every weekday"),
        "goals are listed: {}",
        sent(0)
    );
    assert_eq!(r[1]["ok"], true);
    assert!(
        sent(1).contains("reports/health.md") && sent(1).contains("lr-"),
        "{}",
        sent(1)
    );
    // A Reporter command needs no hledger.
    assert_eq!(r[2]["ok"], true, "{}", sent(2));
    assert!(sent(2).contains("computed by Reporter"), "{}", sent(2));
    assert!(events.iter().any(|e| e["type"] == "dataset"));
    // The allowlist refuses inputs and writers.
    for n in [3, 4] {
        assert_eq!(r[n]["ok"], false, "{}", sent(n));
        assert!(sent(n).contains("refused"), "{}", sent(n));
    }
    assert_eq!(r[5]["ok"], true, "{}", sent(5));
}

#[tokio::test]
async fn run_source_runs_hledger_sources_as_a_report_would() {
    if !hledger() {
        return;
    }
    let tree = Tree::scripted(&[
        calls(json!([
            {"name": "run_source", "arguments": {"source": "bal expenses -M -b 2026-09 -e 2026-12", "report": "reports/money.md"}}
        ])),
        json!({"text": "Done."}),
    ]);
    let session = tree.session().await;
    let events = tree.ask(&session, "spending").await;
    let r = results(&events);
    assert_eq!(r[0]["ok"], true, "{events:#?}");
    let sent = r[0]["sent"].as_str().unwrap_or_default();
    assert!(
        sent.contains("expenses:food") && sent.contains("2026-10"),
        "{sent}"
    );
}

#[tokio::test]
async fn a_block_is_staged_approved_and_undone() {
    let block = "bal routine -D --count -b 2026-11-01 -e 2026-12-01\n\nCalendar\n  weeks=8";
    let tree = Tree::scripted(&[
        calls(json!([{"name": "propose_block", "arguments": {
            "report": "reports/health.md", "heading": "Routine calendar", "body": block,
            "rationale": "a calendar of the routine"
        }}])),
        json!({"text": "Proposed."}),
    ]);
    let before = tree.read("reports/health.md").expect("the report");
    let session = tree.session().await;
    let events = tree.ask(&session, "add a calendar").await;
    let staged = events
        .iter()
        .find(|e| e["type"] == "proposal")
        .expect("a proposal");
    assert_eq!(
        tree.read("reports/health.md").as_deref(),
        Some(before.as_str()),
        "staging writes nothing"
    );
    let detail = tree.proposal(&session, "p1").await;
    assert_eq!(detail["kind"], "block", "{detail}");
    assert_eq!(detail["report"], "reports/health.md");
    assert!(
        detail["files"][0]["diff"]
            .as_str()
            .unwrap()
            .contains("+## Routine calendar"),
        "{detail}"
    );
    let checks = detail["checks"].as_array().expect("checks");
    assert!(
        checks
            .iter()
            .any(|c| c["name"] == "The source passes the report allowlist")
    );
    if hledger() {
        assert_eq!(staged["approvable"], true, "{detail}");
    }
    if staged["approvable"] != true {
        return;
    }
    let (status, body) = tree.approve(&session, "p1", json!({})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["applied"], true, "{body}");
    assert_eq!(body["proposal"]["kind"], "block");
    let after = tree.read("reports/health.md").expect("the report");
    assert!(
        after.contains("## Routine calendar\n\n```ledgeline-report\nbal routine -D"),
        "{after}"
    );
    assert!(
        after.starts_with(&before[..before.len() - 1]),
        "only added at the end"
    );
    let (status, body) = tree.undo_latest().await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        tree.read("reports/health.md").as_deref(),
        Some(before.as_str())
    );
}

#[tokio::test]
async fn a_block_sent_with_its_fence_is_staged_without_it() {
    let tree = Tree::scripted(&[
        calls(json!([{"name": "propose_block", "arguments": {
            "report": "reports/health.md",
            "body": "```ledgeline-report\ntrial-balance\n```"
        }}])),
        json!({"text": "Proposed."}),
    ]);
    let session = tree.session().await;
    let events = tree.ask(&session, "add a trial balance").await;
    assert!(
        events.iter().any(|e| e["type"] == "proposal"),
        "{events:#?}"
    );
    let detail = tree.proposal(&session, "p1").await;
    let diff = detail["files"][0]["diff"].as_str().expect("a diff");
    assert!(
        diff.contains("+```ledgeline-report\n+trial-balance\n+```"),
        "{diff}"
    );
    assert_eq!(diff.matches("+```ledgeline-report").count(), 1, "{diff}");
    assert!(
        detail["edits"].to_string().contains("`trial-balance`"),
        "{detail}"
    );
}

#[tokio::test]
async fn a_new_report_is_created_and_undo_removes_it() {
    let tree = Tree::scripted(&[
        calls(json!([{"name": "propose_report", "arguments": {
            "path": "reports/coffee.md", "title": "Coffee",
            "body": "Spending on food.\n\n```ledgeline-report\ntrial-balance\n```\n",
            "rationale": "the user asked"
        }}])),
        json!({"text": "Proposed."}),
    ]);
    let session = tree.session().await;
    let events = tree.ask(&session, "a coffee report").await;
    assert!(
        events
            .iter()
            .any(|e| e["type"] == "proposal" && e["approvable"] == true),
        "{events:#?}"
    );
    assert!(
        tree.read("reports/coffee.md").is_none(),
        "staging writes nothing"
    );
    let detail = tree.proposal(&session, "p1").await;
    assert_eq!(detail["kind"], "report");
    let (status, body) = tree.approve(&session, "p1", json!({})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let text = tree.read("reports/coffee.md").expect("created");
    assert!(
        text.starts_with("---\ntype: report\ntitle: Coffee\n---\n"),
        "{text}"
    );
    let (status, listing) = tree.send("GET", "/api/folder", None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        listing.to_string().contains("reports/coffee.md"),
        "{listing}"
    );
    let (status, body) = tree.undo_latest().await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        tree.read("reports/coffee.md").is_none(),
        "undo removes what it created"
    );
}

#[tokio::test]
async fn entries_are_staged_by_tracks_writer_and_a_subset_approved() {
    let tree = Tree::scripted(&[
        calls(
            json!([{"name": "propose_entries", "arguments": {"entries": [
            {"tracker": "stretch", "date": "2026-12-07", "note": "morning stretch"},
            {"tracker": "health:weight", "value": "171.5", "date": "2026-12-07"}
        ], "rationale": "logged"}}]),
        ),
        json!({"text": "Proposed."}),
    ]);
    let before = tree.read("tracking.journal").expect("journal");
    let session = tree.session().await;
    let events = tree.ask(&session, "log my morning").await;
    let staged = events
        .iter()
        .find(|e| e["type"] == "proposal")
        .expect("a proposal");
    assert_eq!(staged["approvable"], true, "{events:#?}");
    assert_eq!(
        tree.read("tracking.journal").as_deref(),
        Some(before.as_str()),
        "staging writes nothing"
    );
    let detail = tree.proposal(&session, "p1").await;
    assert_eq!(detail["kind"], "entries");
    assert_eq!(
        detail["edits"].as_array().map(Vec::len),
        Some(2),
        "{detail}"
    );
    let diff = detail["files"][0]["diff"].as_str().unwrap_or_default();
    assert!(diff.contains("+2026-12-07 morning stretch"), "{diff}");
    assert!(
        diff.contains("(health:weight)") && diff.contains("= 171.5 lb"),
        "{diff}"
    );
    // Only the first: staged again on its own, then written.
    let (status, body) = tree.approve(&session, "p1", json!({"edits": [0]})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["applied"], true, "{body}");
    let after = tree.read("tracking.journal").expect("journal");
    assert!(
        after.contains("2026-12-07 morning stretch\n    (routine:stretch)"),
        "{after}"
    );
    assert!(!after.contains("171.5"), "the second entry wasn't picked");
    // The assistant's books see the new entry.
    let host = super::ReporterHost(tree.state.clone());
    let books = ledgeline_assistant::AssistantHost::snapshot(&host);
    assert!(
        books
            .raw
            .transactions
            .iter()
            .any(|t| t.description == "morning stretch")
    );
}

#[tokio::test]
async fn a_file_changed_since_staging_is_restaged_not_overwritten() {
    let tree = Tree::scripted(&[
        calls(
            json!([{"name": "propose_entries", "arguments": {"entries": [
                {"tracker": "stretch", "date": "2026-12-07"}
            ]}}]),
        ),
        json!({"text": "Proposed."}),
    ]);
    let session = tree.session().await;
    tree.ask(&session, "stretched").await;
    let path = tree.root.join("tracking.journal");
    let edited = format!(
        "{}\n; edited by hand\n",
        tree.read("tracking.journal").expect("journal")
    );
    std::fs::write(&path, &edited).expect("write");
    let (status, body) = tree.approve(&session, "p1", json!({})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["restaged"], true, "{body}");
    assert_eq!(
        tree.read("tracking.journal").as_deref(),
        Some(edited.as_str()),
        "nothing written"
    );
    // Reviewed again, it applies over the new text.
    let (status, body) = tree.approve(&session, "p1", json!({})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["applied"], true, "{body}");
    let after = tree.read("tracking.journal").expect("journal");
    assert!(
        after.contains("; edited by hand") && after.contains("(routine:stretch)"),
        "{after}"
    );
}

#[tokio::test]
async fn account_setup_feeds_propose_changes_with_account_tags() {
    let tree = Tree::scripted(&[
        calls(json!([{"name": "propose_changes", "arguments": {
            "title": "Say which way is better",
            "rationale": "stretching more is better",
            "edits": [
                {"kind": "set_account_tag", "account": "routine:stretch", "name": "better", "value": "up"},
                {"kind": "set_account_tag", "account": "mood", "name": "track", "value": "score"}
            ]
        }}])),
        json!({"text": "Proposed."}),
    ]);
    let session = tree.session().await;
    let events = tree.ask(&session, "set up my trackers").await;
    let staged = events
        .iter()
        .find(|e| e["type"] == "proposal")
        .expect("a proposal");
    let detail = tree.proposal(&session, "p1").await;
    assert!(detail.get("kind").is_none(), "a journal proposal: {detail}");
    assert_eq!(staged["approvable"], true, "{detail}");
    let (status, body) = tree.approve(&session, "p1", json!({})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let tracking = tree.read("tracking.journal").expect("journal");
    assert!(
        tracking.contains("account routine:stretch                 ; track: check, better:up"),
        "{tracking}"
    );
    let main = tree.read("all.journal").expect("journal");
    assert!(main.contains("account mood  ; track:score"), "{main}");
}

#[tokio::test]
async fn refusals_go_back_to_the_model() {
    let health = include_str!("../../tests/fixtures/books/reports/health.md");
    let block = reporter_core::Report::parse(health).blocks[0].id.clone();
    let tree = Tree::scripted(&[
        calls(json!([
            {"name": "propose_block", "arguments": {"report": "reports/health.md", "body": "add expenses"}},
            {"name": "propose_block", "arguments": {"report": "reports/health.md", "block": block, "body": "bal\n```\nx"}},
            {"name": "propose_block", "arguments": {"report": "reports/nope.md", "body": "bal"}},
            {"name": "propose_report", "arguments": {"path": "reports/health.md", "title": "T", "body": "x"}},
            {"name": "propose_report", "arguments": {"path": "../outside.md", "title": "T", "body": "x"}},
            {"name": "propose_entries", "arguments": {"entries": [{"tracker": "nobody", "value": "1"}]}},
            {"name": "propose_entries", "arguments": {"entries": [{"tracker": "stretch", "value": "2"}]}}
        ])),
        json!({"text": "Sorry."}),
    ]);
    let session = tree.session().await;
    let events = tree.ask(&session, "do bad things").await;
    let r = results(&events);
    assert_eq!(r.len(), 7, "{events:#?}");
    let wants = [
        "refused",
        "end the block early",
        "no report reports/nope.md",
        "already exists",
        "not a report path",
        "no tracker",
        "check",
    ];
    for (n, want) in wants.iter().enumerate() {
        assert_eq!(r[n]["ok"], false, "{n}");
        let sent = r[n]["sent"].as_str().unwrap_or_default();
        assert!(sent.contains(want), "{n}: {want} in {sent}");
        assert!(
            sent.contains("Nothing was staged or written") || n == 4,
            "{n}: {sent}"
        );
    }
    assert!(!events.iter().any(|e| e["type"] == "proposal"));
}
