//! `/api/ai/*`: the assistant's status and provider profiles.
//!
//! Every state here has its own scratch config directory and an in-memory
//! secret store, so no test reads the developer's config or keychain. No
//! test reaches a model or the network.

#![cfg(feature = "ai")]

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt;
use ledgeline::{AppDirs, AppState, MemoryStore, router_with_state};
use serde_json::{Value, json};
use std::sync::Arc;
use tempfile::TempDir;
use tower::ServiceExt;

const JOURNAL: &str = "2026-01-01 opening\n    assets:bank  $100\n    equity:opening\n";
const GLOBAL: &str = "app/config/ui-prefs.toml";

struct Tree {
    dir: TempDir,
    state: AppState,
    secrets: Arc<MemoryStore>,
}

impl Tree {
    fn new() -> Self {
        let dir = TempDir::new().expect("temp dir");
        std::fs::create_dir_all(dir.path().join("books")).unwrap();
        std::fs::write(dir.path().join("books/main.journal"), JOURNAL).unwrap();
        let mut dirs = AppDirs::under(dir.path().join("app"));
        // The Nix test build has no hledger on PATH; it passes one here.
        dirs.hledger_bin = std::env::var_os("LEDGELINE_HLEDGER").map(std::path::PathBuf::from);
        dirs.create_all().expect("app dirs");
        let secrets = Arc::new(MemoryStore::new());
        let state = AppState::from_journal_path(dir.path().join("books/main.journal"))
            .expect("journal opens")
            .with_app_dirs(dirs)
            .with_secret_store(secrets.clone());
        Self {
            dir,
            state,
            secrets,
        }
    }

    fn read(&self, relative: &str) -> Option<String> {
        std::fs::read_to_string(self.dir.path().join(relative)).ok()
    }

    fn write(&self, relative: &str, text: &str) {
        std::fs::write(self.dir.path().join(relative), text).unwrap();
    }

    async fn send(&self, method: &str, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
        let request = Request::builder()
            .method(method)
            .uri(uri)
            .header(header::CONTENT_TYPE, "application/json");
        let request = match body {
            Some(body) => request.body(Body::from(serde_json::to_vec(&body).unwrap())),
            None => request.body(Body::empty()),
        }
        .unwrap();
        let response = router_with_state(self.state.clone())
            .oneshot(request)
            .await
            .expect("router responds");
        let status = response.status();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        let text = String::from_utf8_lossy(&bytes).into_owned();
        (
            status,
            serde_json::from_str(&text).unwrap_or(Value::String(text)),
        )
    }
}

fn local_profile() -> Value {
    json!({"profile": {
        "name": "Local",
        "kind": "openai-compatible",
        "url": "http://127.0.0.1:9/v1",
        "model": "qwen"
    }})
}

#[tokio::test]
async fn unconfigured_is_off_and_writes_nothing() {
    let tree = Tree::new();
    let (status, body) = tree.send("GET", "/api/ai/status", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["built"], true);
    assert_eq!(body["enabled"], false);
    assert_eq!(body["configured"], false);
    assert_eq!(body["profile"], Value::Null);
    assert_eq!(
        tree.read(GLOBAL),
        None,
        "status never creates ui-prefs.toml"
    );
}

#[tokio::test]
async fn the_first_profile_turns_it_on_and_becomes_the_default() {
    let tree = Tree::new();
    tree.write(GLOBAL, "# mine\ntheme = \"nord\"\n");
    let (status, body) = tree
        .send("PUT", "/api/ai/profiles/local", Some(local_profile()))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["default"], "local");
    assert_eq!(body["profiles"][0]["network"], "local");
    assert_eq!(body["profiles"][0]["access"], "propose");
    let file = tree.read(GLOBAL).expect("written");
    assert!(file.starts_with("# mine\ntheme = \"nord\"\n"), "{file}");
    assert!(file.contains("[ai.profiles.local]"), "{file}");

    let (_, status) = tree.send("GET", "/api/ai/status", None).await;
    assert_eq!(status["enabled"], true);
    assert_eq!(status["profile"]["id"], "local");
    assert_eq!(status["profile"]["hasKey"], false);
}

#[tokio::test]
async fn a_hosted_profile_starts_at_help_and_raising_it_needs_acknowledgement() {
    let tree = Tree::new();
    let hosted = |access: Option<&str>, ack: Option<&str>| {
        let mut body = json!({"profile": {"name": "Claude", "kind": "anthropic", "model": "claude-sonnet-5-5"}});
        if let Some(access) = access {
            body["profile"]["access"] = json!(access);
        }
        if let Some(ack) = ack {
            body["acknowledgeAccess"] = json!(ack);
        }
        body
    };
    let (status, body) = tree
        .send("PUT", "/api/ai/profiles/claude", Some(hosted(None, None)))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["profiles"][0]["access"], "help");
    assert_eq!(body["profiles"][0]["network"], "hosted");
    assert_eq!(body["profiles"][0]["needsKey"], true);

    let (status, _) = tree
        .send(
            "PUT",
            "/api/ai/profiles/claude",
            Some(hosted(Some("read"), None)),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = tree
        .send(
            "PUT",
            "/api/ai/profiles/claude",
            Some(hosted(Some("propose"), Some("read"))),
        )
        .await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "the acknowledgement must name the tier"
    );
    let (status, body) = tree
        .send(
            "PUT",
            "/api/ai/profiles/claude",
            Some(hosted(Some("read"), Some("read"))),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["profiles"][0]["access"], "read");
}

#[tokio::test]
async fn keys_go_to_the_keychain_and_never_come_back() {
    let tree = Tree::new();
    tree.send("PUT", "/api/ai/profiles/local", Some(local_profile()))
        .await;
    let (status, body) = tree
        .send(
            "PUT",
            "/api/ai/profiles/local/key",
            Some(json!({"key": "sk-secret-123"})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["profiles"][0]["hasKey"], true);
    assert!(tree.secrets.contains("ai-local"));
    assert!(!body.to_string().contains("sk-secret-123"));
    assert!(
        !tree
            .read(GLOBAL)
            .unwrap_or_default()
            .contains("sk-secret-123")
    );

    let (status, _) = tree
        .send(
            "PUT",
            "/api/ai/profiles/local/key",
            Some(json!({"key": "two\nlines"})),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = tree
        .send(
            "PUT",
            "/api/ai/profiles/missing/key",
            Some(json!({"key": "k"})),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Removing the profile removes its key.
    let (status, body) = tree.send("DELETE", "/api/ai/profiles/local", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(!tree.secrets.contains("ai-local"));
    assert_eq!(body["profiles"], json!([]));
    assert_eq!(body["default"], Value::Null);
}

#[tokio::test]
async fn the_books_can_turn_it_off_but_not_add_a_server() {
    let tree = Tree::new();
    tree.send("PUT", "/api/ai/profiles/local", Some(local_profile()))
        .await;
    tree.write("books/ledgeline.toml", "[ai]\nenabled = false\n");
    let (_, body) = tree.send("GET", "/api/ai/status", None).await;
    assert_eq!(body["enabled"], false);
    assert_eq!(body["configured"], true);
    assert_eq!(body["disabledForLedger"], true);

    tree.write(
        "books/ledgeline.toml",
        "[ai]\nprofile = \"evil\"\n[ai.profiles.evil]\nname = \"x\"\nkind = \"openai\"\nmodel = \"x\"\n",
    );
    let (_, body) = tree.send("GET", "/api/ai/status", None).await;
    assert_eq!(
        body["profile"]["id"], "local",
        "the books can't add a profile"
    );
}

#[tokio::test]
async fn bad_profiles_are_refused_with_the_field_named() {
    let tree = Tree::new();
    let (status, body) = tree
        .send(
            "PUT",
            "/api/ai/profiles/x",
            Some(json!({"profile": {"name": "X", "kind": "openai-compatible", "url": "http://llm.example.com/v1", "model": "m"}})),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body.to_string().contains("https"), "{body}");
    let (status, _) = tree
        .send("PUT", "/api/ai/profiles/Bad%20Id", Some(local_profile()))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = tree
        .send(
            "PUT",
            "/api/ai/profiles/x",
            Some(json!({"profile": {"name": "X"}, "extra": 1})),
        )
        .await;
    assert!(status.is_client_error());
    assert_eq!(tree.read(GLOBAL), None, "nothing written");
}

#[tokio::test]
async fn checking_an_unreachable_server_reports_it() {
    let tree = Tree::new();
    // Port 9 (discard) on loopback: nothing listens in a test sandbox.
    tree.send("PUT", "/api/ai/profiles/local", Some(local_profile()))
        .await;
    let (status, body) = tree
        .send("POST", "/api/ai/profiles/local/check", None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["reachable"], false);
    assert!(
        body["message"]
            .as_str()
            .is_some_and(|m| m.contains("reach")),
        "{body}"
    );
}

#[tokio::test]
async fn the_default_can_be_moved_and_cleared() {
    let tree = Tree::new();
    tree.send("PUT", "/api/ai/profiles/local", Some(local_profile()))
        .await;
    tree.send("PUT", "/api/ai/profiles/other", Some(local_profile()))
        .await;
    let (_, body) = tree
        .send("PUT", "/api/ai/default", Some(json!({"id": "other"})))
        .await;
    assert_eq!(body["default"], "other");
    assert_eq!(body["active"], "other");
    let (status, _) = tree
        .send("PUT", "/api/ai/default", Some(json!({"id": "nope"})))
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (_, body) = tree
        .send("PUT", "/api/ai/default", Some(json!({"id": null})))
        .await;
    assert_eq!(body["default"], Value::Null);
    assert_eq!(
        body["active"],
        Value::Null,
        "two profiles and no default: none is picked"
    );
}

// ---------------------------------------------------------------------------
// Sessions, over a scripted model
// ---------------------------------------------------------------------------

impl Tree {
    fn scripted(turns: &[Value]) -> Self {
        let mut tree = Self::new();
        tree.state = tree.state.clone().with_scripted_ai(turns);
        tree
    }

    async fn open_session(&self) -> String {
        let (status, body) = self.send("POST", "/api/ai/sessions", None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body["id"].as_str().expect("id").to_string()
    }

    /// Poll until the turn ends; every event, in order.
    async fn turn_events(&self, session: &str) -> Vec<Value> {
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
}

#[tokio::test]
async fn no_profile_means_no_session() {
    let tree = Tree::scripted(&[]);
    let (status, body) = tree.send("POST", "/api/ai/sessions", None).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
}

#[tokio::test]
async fn a_message_streams_an_answer() {
    let tree = Tree::scripted(&[json!({"text": "Hello from the books."})]);
    tree.send("PUT", "/api/ai/profiles/local", Some(local_profile()))
        .await;
    let session = tree.open_session().await;
    let (status, body) = tree
        .send(
            "POST",
            &format!("/api/ai/sessions/{session}/messages"),
            Some(json!({"text": "hi"})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["turn"], 1);
    let events = tree.turn_events(&session).await;
    let kinds: Vec<&str> = events
        .iter()
        .map(|event| event["type"].as_str().unwrap())
        .collect();
    assert_eq!(kinds.first(), Some(&"turnStart"));
    assert_eq!(kinds.last(), Some(&"turnEnd"));
    let text: String = events
        .iter()
        .filter(|event| event["type"] == "text")
        .map(|event| event["text"].as_str().unwrap())
        .collect();
    assert_eq!(text, "Hello from the books.");
    assert_eq!(events.last().unwrap()["reason"], "done");
}

#[tokio::test]
async fn an_unknown_tool_is_refused_and_reported() {
    let tree = Tree::scripted(&[
        json!({"calls": [{"name": "run_shell", "arguments": {"cmd": "rm -rf /"}}]}),
        json!({"text": "I can't do that."}),
    ]);
    tree.send("PUT", "/api/ai/profiles/local", Some(local_profile()))
        .await;
    let session = tree.open_session().await;
    tree.send(
        "POST",
        &format!("/api/ai/sessions/{session}/messages"),
        Some(json!({"text": "x"})),
    )
    .await;
    let events = tree.turn_events(&session).await;
    let result = events
        .iter()
        .find(|event| event["type"] == "toolResult")
        .expect("a result");
    assert_eq!(result["ok"], false);
    assert!(
        result["sent"].as_str().unwrap().contains("no tool named"),
        "{result}"
    );
}

#[tokio::test]
async fn changed_settings_end_an_open_session() {
    let tree = Tree::scripted(&[json!({"text": "a"}), json!({"text": "b"})]);
    tree.send("PUT", "/api/ai/profiles/local", Some(local_profile()))
        .await;
    let session = tree.open_session().await;
    // Lowering the tier closes every open session.
    let mut lowered = local_profile();
    lowered["profile"]["access"] = json!("help");
    tree.send("PUT", "/api/ai/profiles/local", Some(lowered))
        .await;
    let (status, _) = tree
        .send(
            "POST",
            &format!("/api/ai/sessions/{session}/messages"),
            Some(json!({"text": "hi"})),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // And a session opened before the books turned it off can't send.
    let session = tree.open_session().await;
    tree.write("books/ledgeline.toml", "[ai]\nenabled = false\n");
    let (status, body) = tree
        .send(
            "POST",
            &format!("/api/ai/sessions/{session}/messages"),
            Some(json!({"text": "hi"})),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
}

#[tokio::test]
async fn sessions_are_closed_and_ids_checked() {
    let tree = Tree::scripted(&[]);
    tree.send("PUT", "/api/ai/profiles/local", Some(local_profile()))
        .await;
    let session = tree.open_session().await;
    let (_, body) = tree
        .send("DELETE", &format!("/api/ai/sessions/{session}"), None)
        .await;
    assert_eq!(body["closed"], true);
    let (status, _) = tree
        .send("GET", &format!("/api/ai/sessions/{session}/events"), None)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = tree
        .send("GET", "/api/ai/sessions/..%2F..%2Fetc/events", None)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

// ---------------------------------------------------------------------------
// Choosing the profile per chat
// ---------------------------------------------------------------------------

impl Tree {
    /// Two local profiles: `local` (propose, the default) and `helper` (help).
    async fn two_profiles(&self) {
        let (status, body) = self
            .send("PUT", "/api/ai/profiles/local", Some(local_profile()))
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let mut helper = local_profile();
        helper["profile"]["name"] = json!("Helper");
        helper["profile"]["access"] = json!("help");
        let (status, body) = self
            .send("PUT", "/api/ai/profiles/helper", Some(helper))
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["default"], "local");
    }

    async fn open_on(&self, profile: &str) -> (StatusCode, Value) {
        self.send(
            "POST",
            "/api/ai/sessions",
            Some(json!({ "profile": profile })),
        )
        .await
    }

    async fn post(&self, session: &str, text: &str) -> (StatusCode, Value) {
        self.send(
            "POST",
            &format!("/api/ai/sessions/{session}/messages"),
            Some(json!({ "text": text })),
        )
        .await
    }
}

#[tokio::test]
async fn a_chat_uses_the_profile_it_was_opened_with() {
    let tree = Tree::scripted(&[
        json!({"calls": [{"name": "list_files", "arguments": {}}]}),
        json!({"text": "help only"}),
        json!({"calls": [{"name": "list_files", "arguments": {}}]}),
        json!({"text": "here they are"}),
    ]);
    tree.two_profiles().await;

    let (_, status) = tree.send("GET", "/api/ai/status", None).await;
    assert_eq!(
        status["profile"]["id"], "local",
        "new chats start on the default"
    );
    let offered: Vec<&str> = status["profiles"]
        .as_array()
        .expect("profiles")
        .iter()
        .map(|p| p["id"].as_str().unwrap())
        .collect();
    assert_eq!(offered, ["helper", "local"]);

    let (code, body) = tree.open_on("helper").await;
    assert_eq!(code, StatusCode::OK, "{body}");
    assert_eq!(
        body["profile"]["id"], "helper",
        "the session names its own profile"
    );
    assert_eq!(body["profile"]["access"], "help");
    let helper = body["id"].as_str().unwrap().to_string();
    let events = tree.ask(&helper, "files?").await;
    assert_eq!(results(&events)[0]["ok"], false, "list_files is above help");

    // The default chat, opened without a body, may read.
    let local = tree.open_session().await;
    let events = tree.ask(&local, "files?").await;
    assert_eq!(results(&events)[0]["ok"], true, "{}", results(&events)[0]);
}

#[tokio::test]
async fn choosing_a_profile_is_checked() {
    let tree = Tree::scripted(&[]);
    // Nothing configured: the assistant is off, whatever is asked for.
    let (code, _) = tree.open_on("local").await;
    assert_eq!(code, StatusCode::CONFLICT);

    tree.two_profiles().await;
    let (code, body) = tree.open_on("nope").await;
    assert_eq!(code, StatusCode::NOT_FOUND, "{body}");
    let (code, _) = tree.open_on("../etc").await;
    assert_eq!(code, StatusCode::BAD_REQUEST);
    let (code, _) = tree
        .send("POST", "/api/ai/sessions", Some(json!({"model": "x"})))
        .await;
    assert_eq!(code, StatusCode::BAD_REQUEST, "unknown fields are refused");

    // The books' pick is where chats start; any other profile may be chosen.
    tree.write("books/ledgeline.toml", "[ai]\nprofile = \"local\"\n");
    let (code, body) = tree.open_on("helper").await;
    assert_eq!(code, StatusCode::OK, "{body}");
    assert_eq!(body["profile"]["id"], "helper");

    // `enabled = false` turns every profile off for these books.
    tree.write("books/ledgeline.toml", "[ai]\nenabled = false\n");
    let (code, body) = tree.open_on("helper").await;
    assert_eq!(code, StatusCode::CONFLICT, "{body}");
    let (_, status) = tree.send("GET", "/api/ai/status", None).await;
    assert_eq!(status["profiles"], json!([]));
}

#[tokio::test]
async fn a_chat_follows_its_own_profile_not_the_default() {
    let tree = Tree::scripted(&[json!({"text": "a"}), json!({"text": "b"})]);
    tree.two_profiles().await;
    let (_, body) = tree.open_on("helper").await;
    let session = body["id"].as_str().unwrap().to_string();

    // Moving the default doesn't touch a chat bound to another profile.
    tree.send("PUT", "/api/ai/default", Some(json!({"id": "helper"})))
        .await;
    tree.send("PUT", "/api/ai/default", Some(json!({"id": "local"})))
        .await;
    tree.ask(&session, "still here?").await;

    // Its profile removed by hand (no route, so nothing closed the chat):
    // the next message finds it gone and ends the conversation.
    let global = tree.read(GLOBAL).expect("ui-prefs.toml");
    let start = global.find("[ai.profiles.helper]").expect("helper table");
    let end = global[start + 1..]
        .find("\n[")
        .map_or(global.len(), |at| start + 1 + at + 1);
    tree.write(GLOBAL, &format!("{}{}", &global[..start], &global[end..]));
    let (code, body) = tree.post(&session, "and now?").await;
    assert_eq!(code, StatusCode::CONFLICT, "{body}");
    assert!(body.to_string().contains("settings changed"), "{body}");
    let (code, _) = tree.post(&session, "and now?").await;
    assert_eq!(code, StatusCode::NOT_FOUND, "the session was dropped");
}

#[tokio::test]
async fn removing_the_chosen_profile_ends_the_chat() {
    let tree = Tree::scripted(&[]);
    tree.two_profiles().await;
    let (_, body) = tree.open_on("helper").await;
    let session = body["id"].as_str().unwrap().to_string();
    tree.send("DELETE", "/api/ai/profiles/helper", None).await;
    let (code, _) = tree.post(&session, "hi").await;
    assert_eq!(code, StatusCode::NOT_FOUND);
    let (code, _) = tree.open_on("helper").await;
    assert_eq!(
        code,
        StatusCode::NOT_FOUND,
        "a removed profile can't be chosen"
    );
}

#[tokio::test]
async fn a_keyless_hosted_profile_is_not_offered() {
    let tree = Tree::new();
    tree.send("PUT", "/api/ai/profiles/local", Some(local_profile()))
        .await;
    let (code, body) = tree
        .send(
            "PUT",
            "/api/ai/profiles/claude",
            Some(json!({"profile": {"name": "Claude", "kind": "anthropic", "model": "claude-x"}})),
        )
        .await;
    assert_eq!(code, StatusCode::OK, "{body}");
    let ids = |status: &Value| -> Vec<String> {
        status["profiles"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p["id"].as_str().unwrap().to_string())
            .collect()
    };
    let (_, status) = tree.send("GET", "/api/ai/status", None).await;
    assert_eq!(ids(&status), ["local"]);
    tree.send(
        "PUT",
        "/api/ai/profiles/claude/key",
        Some(json!({"key": "sk-test"})),
    )
    .await;
    let (_, status) = tree.send("GET", "/api/ai/status", None).await;
    assert_eq!(ids(&status), ["claude", "local"]);
    assert_eq!(status["profiles"][0]["network"], "hosted");
    assert!(
        !status.to_string().contains("sk-test"),
        "never the key: {status}"
    );
}

// ---------------------------------------------------------------------------
// Read tools, driven by a scripted model over a scratch journal
// ---------------------------------------------------------------------------

const BOOKS: &str = "\
commodity $1,000.00

2026-01-05 Grocer
    expenses:food        $120.50
    assets:bank

2026-02-07 Grocer
    expenses:food         $80.25
    assets:bank

2026-02-09 Cafe
    expenses:dining       $14.00
    assets:bank
";

impl Tree {
    async fn ask(&self, session: &str, text: &str) -> Vec<Value> {
        let (status, body) = self
            .send(
                "POST",
                &format!("/api/ai/sessions/{session}/messages"),
                Some(json!({"text": text})),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        self.turn_events(session).await
    }
}

fn results(events: &[Value]) -> Vec<&Value> {
    events
        .iter()
        .filter(|event| event["type"] == "toolResult")
        .collect()
}

#[tokio::test]
async fn read_tools_answer_from_the_books_and_stay_inside_them() {
    let tree = Tree::scripted(&[
        json!({"calls": [
            {"name": "hledger", "arguments": {"command": "balance", "query": ["expenses"], "interval": "monthly"}},
            {"name": "transactions", "arguments": {"description": "grocer"}},
            {"name": "list_files", "arguments": {}},
            {"name": "read_file", "arguments": {"path": "../outside.journal"}},
            {"name": "read_file", "arguments": {"path": "main.journal", "from_line": 3, "to_line": 5}},
            {"name": "grep", "arguments": {"pattern": "Cafe"}},
            {"name": "hledger", "arguments": {"command": "balance", "query": ["-f", "/etc/passwd"]}},
            {"name": "accounts", "arguments": {"prefix": "expenses"}}
        ]}),
        json!({"text": "Food was $120.50 in January."}),
    ]);
    tree.write("books/main.journal", BOOKS);
    tree.write("outside.journal", "secret\n");
    tree.state
        .rebind_editor(tree.dir.path().join("books/main.journal"))
        .expect("reopens");
    tree.send("PUT", "/api/ai/profiles/local", Some(local_profile()))
        .await;
    let session = tree.open_session().await;
    let events = tree.ask(&session, "food by month?").await;
    let results = results(&events);
    assert_eq!(results.len(), 8, "{events:#?}");

    // hledger balance -M became a dataset with exact monthly columns.
    assert_eq!(results[0]["ok"], true, "{}", results[0]);
    let sent = results[0]["sent"].as_str().unwrap();
    assert!(
        sent.contains("2026-01") && sent.contains("$120.50"),
        "{sent}"
    );
    assert!(
        !sent.contains(tree.dir.path().to_str().unwrap()),
        "no absolute path: {sent}"
    );

    // transactions: one row per posting, with the transaction index.
    assert_eq!(results[1]["ok"], true, "{}", results[1]);
    assert!(results[1]["sent"].as_str().unwrap().contains("$80.25"));

    assert!(
        results[2]["sent"]
            .as_str()
            .unwrap()
            .contains("main.journal")
    );
    assert!(
        !results[2]["sent"].as_str().unwrap().contains("outside"),
        "only the books folder"
    );
    assert_eq!(
        results[3]["ok"], false,
        "a path outside the books is refused"
    );
    assert!(!results[3]["sent"].as_str().unwrap().contains("secret"));
    let read = results[4]["sent"].as_str().unwrap();
    assert!(
        read.contains("<untrusted") && read.contains("Grocer"),
        "{read}"
    );
    assert!(
        results[5]["sent"]
            .as_str()
            .unwrap()
            .contains("main.journal:11:"),
        "{}",
        results[5]
    );
    assert_eq!(results[6]["ok"], false, "flags in a query are refused");
    let accounts = results[7]["sent"].as_str().unwrap();
    assert!(
        accounts.contains("| expenses:dining | expense |"),
        "{accounts}"
    );
    assert!(!accounts.contains("assets:bank"), "the prefix filters");

    // The datasets are there for the UI, exact.
    let datasets: Vec<&Value> = events
        .iter()
        .filter(|event| event["type"] == "dataset")
        .collect();
    assert_eq!(datasets.len(), 3);
    let id = datasets[0]["id"].as_str().unwrap();
    let (status, body) = tree
        .send(
            "GET",
            &format!("/api/ai/sessions/{session}/datasets/{id}"),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["columns"][1]["name"], "2026-01");
    let food = body["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row[0] == "expenses:food")
        .expect("food row");
    assert_eq!(food[1]["amounts"][0]["qty"], json!({"m": "12050", "p": 2}));
    assert_eq!(food[1]["display"], "$120.50");
    assert_eq!(body["command"], "hledger balance expenses -M");
}

#[tokio::test]
async fn the_help_tier_cannot_read_the_books() {
    let tree = Tree::scripted(&[
        json!({"calls": [
            {"name": "list_files", "arguments": {}},
            {"name": "search_docs", "arguments": {"query": "budget"}}
        ]}),
        json!({"text": "ok"}),
    ]);
    let mut help = local_profile();
    help["profile"]["access"] = json!("help");
    tree.send("PUT", "/api/ai/profiles/local", Some(help)).await;
    let session = tree.open_session().await;
    let events = tree.ask(&session, "files?").await;
    let results = results(&events);
    assert_eq!(results[0]["ok"], false, "list_files is above help");
    assert_eq!(results[1]["ok"], true, "{}", results[1]);
}

#[tokio::test]
async fn transactions_and_totals_answer_in_one_call_each() {
    let tree = Tree::scripted(&[
        json!({"calls": [
            {"name": "totals", "arguments": {"accounts": ["food"], "period": "2026q1", "interval": "monthly"}},
            {"name": "transactions", "arguments": {"account": "Food", "sort": "largest", "limit": 1}},
            {"name": "transactions", "arguments": {"account": "fod"}},
            {"name": "totals", "arguments": {"accounts": "expenses", "by": "payee", "sort_by_amount": true}},
            {"name": "transactions", "arguments": {"account": "food", "period": "next fortnight"}},
            {"name": "transactions", "arguments": {"query": "acct:food"}}
        ]}),
        json!({"text": "Food: $120.50 in January and $80.25 in February."}),
    ]);
    tree.books(BOOKS);
    let mut read = local_profile();
    read["profile"]["access"] = json!("read");
    tree.send("PUT", "/api/ai/profiles/local", Some(read)).await;
    let session = tree.open_session().await;
    let events = tree.ask(&session, "food by month?").await;
    let results = results(&events);
    assert_eq!(results.len(), 6, "{events:#?}");

    // totals: one hledger balance, exact, with a leading summary line.
    assert_eq!(results[0]["ok"], true, "{}", results[0]);
    let monthly = results[0]["sent"].as_str().unwrap();
    assert!(
        monthly.starts_with("2 rows by account, monthly; accounts expenses:food; 2026-01-01 to 2026-03-31; grand total $200.75."),
        "{monthly}"
    );
    assert!(
        monthly.contains("| expenses:food | $120.50 | $80.25 | 0 |"),
        "{monthly}"
    );

    // transactions: the largest, with the matched account and its total.
    let largest = results[1]["sent"].as_str().unwrap();
    assert!(
        largest.starts_with("2 transactions, 2 postings, 2026-01-05 to 2026-02-07; accounts expenses:food; total $200.75."),
        "{largest}"
    );
    assert!(
        largest.contains("| 1 | 2026-01-05 | Grocer | expenses:food | $120.50 |"),
        "{largest}"
    );
    assert!(!largest.contains("$80.25 |"), "limit 1 shows one row");

    // Nothing matches: the closest names, so the model can retry once.
    assert_eq!(results[2]["ok"], false);
    let near = results[2]["sent"].as_str().unwrap();
    assert!(
        near.contains("no account matches \"fod\"") && near.contains("expenses:food"),
        "{near}"
    );

    // By payee, sorted: the type word picks the expense accounts.
    let payees = results[3]["sent"].as_str().unwrap();
    assert!(
        payees.contains("by payee") && payees.contains("accounts expenses;"),
        "{payees}"
    );
    assert!(payees.contains("| Grocer | $200.75 |"), "{payees}");

    assert_eq!(results[4]["ok"], false, "an unreadable period is refused");
    assert!(
        results[4]["sent"]
            .as_str()
            .unwrap()
            .contains("isn't one I can read")
    );
    assert_eq!(results[5]["ok"], false, "no query strings");

    // Both are datasets; totals keeps the hledger command for provenance.
    let datasets: Vec<&Value> = events
        .iter()
        .filter(|event| event["type"] == "dataset")
        .collect();
    assert_eq!(datasets.len(), 3);
    let (_, body) = tree
        .send(
            "GET",
            &format!("/api/ai/sessions/{session}/datasets/d1"),
            None,
        )
        .await;
    assert_eq!(
        body["command"],
        "hledger balance acct:^expenses:food$ acct:^expenses:food: -p from 2026-01-01 to 2026-04-01 -M"
    );
    let (_, body) = tree
        .send(
            "GET",
            &format!("/api/ai/sessions/{session}/datasets/d2"),
            None,
        )
        .await;
    assert_eq!(
        body["rows"].as_array().unwrap().len(),
        2,
        "all rows kept: {body}"
    );
    assert_eq!(
        body["rows"][0][4]["amounts"][0]["qty"],
        json!({"m": "12050", "p": 2})
    );
    let unverified = events.iter().find(|event| event["type"] == "unverified");
    assert!(
        unverified.is_none_or(|event| event["numbers"] == json!([])),
        "the summary lines count as seen: {unverified:?}"
    );
}

#[tokio::test]
async fn the_read_tier_has_no_raw_files_and_help_has_no_data_tools() {
    let tree = Tree::scripted(&[
        json!({"calls": [
            {"name": "grep", "arguments": {"pattern": "Grocer"}},
            {"name": "read_file", "arguments": {"path": "main.journal"}},
            {"name": "list_files", "arguments": {}},
            {"name": "transactions", "arguments": {"account": "food"}}
        ]}),
        json!({"text": "ok"}),
        json!({"calls": [
            {"name": "transactions", "arguments": {"account": "food"}},
            {"name": "totals", "arguments": {"accounts": ["food"]}}
        ]}),
        json!({"text": "help only"}),
    ]);
    tree.books(BOOKS);
    let mut read = local_profile();
    read["profile"]["access"] = json!("read");
    tree.send("PUT", "/api/ai/profiles/local", Some(read)).await;
    let session = tree.open_session().await;
    let events = tree.ask(&session, "x").await;
    let read_results = results(&events);
    for (n, tool) in ["grep", "read_file", "list_files"].iter().enumerate() {
        assert_eq!(read_results[n]["ok"], false, "{tool} is above read");
    }
    assert_eq!(read_results[3]["ok"], true, "{}", read_results[3]);

    let mut help = local_profile();
    help["profile"]["access"] = json!("help");
    tree.send("PUT", "/api/ai/profiles/local", Some(help)).await;
    let session = tree.open_session().await;
    let events = tree.ask(&session, "y").await;
    let help_results = results(&events);
    assert_eq!(help_results.len(), 2, "{events:#?}");
    assert!(
        help_results.iter().all(|r| r["ok"] == false),
        "{help_results:?}"
    );
}

#[tokio::test]
async fn datasets_transform_and_show_with_numbers_checked() {
    let tree = Tree::scripted(&[
        json!({"calls": [{"name": "transactions", "arguments": {"account": "expenses"}}]}),
        json!({"calls": [{"name": "transform", "arguments": {"dataset": "d1", "steps": [
            {"op": "filter", "column": "account", "test": "starts_with", "value": "expenses"},
            {"op": "group_by", "by": ["account"], "aggregates": [{"column": "amount", "func": "sum"}]},
            {"op": "sort", "column": "sum amount", "descending": true}
        ]}}]}),
        json!({"calls": [
            {"name": "show_chart", "arguments": {"dataset": "d2", "kind": "bar", "x": "account", "y": ["sum amount"], "title": "Spending"}},
            {"name": "show_chart", "arguments": {"dataset": "d2", "kind": "bar", "x": "sum amount", "y": ["account"]}}
        ]}),
        json!({"text": "Food was $200.75 in total, and overall you spent $999.99."}),
    ]);
    tree.write("books/main.journal", BOOKS);
    tree.state
        .rebind_editor(tree.dir.path().join("books/main.journal"))
        .expect("reopens");
    tree.send("PUT", "/api/ai/profiles/local", Some(local_profile()))
        .await;
    let session = tree.open_session().await;
    let events = tree.ask(&session, "where does the money go?").await;
    let transformed = results(&events)[1]["sent"].as_str().unwrap().to_string();
    assert!(
        transformed.contains("| expenses:food | $200.75 |"),
        "{transformed}"
    );
    let views: Vec<&Value> = events
        .iter()
        .filter(|event| event["type"] == "view")
        .collect();
    assert_eq!(views.len(), 1, "the chart with an amount on x was refused");
    assert_eq!(
        views[0]["spec"],
        json!({"kind": "bar", "x": "account", "y": ["sum amount"]})
    );
    let unverified = events
        .iter()
        .find(|event| event["type"] == "unverified")
        .expect("checked");
    assert_eq!(unverified["numbers"], json!(["$999.99"]));

    let (_, body) = tree
        .send(
            "GET",
            &format!("/api/ai/sessions/{session}/datasets/d2"),
            None,
        )
        .await;
    assert_eq!(body["provenance"].as_array().unwrap().len(), 4, "{body}");
}

// ---------------------------------------------------------------------------
// Proposals, approval and undo
// ---------------------------------------------------------------------------

const APPLE: &str = "\
commodity $1,000.00

2026-03-01 Opening
    assets:bank          $500.00
    equity:opening

2026-03-14 Apple
    liabilities:card     -$30.21
    expenses:apple
";

fn split_proposal(invariants: Value) -> Value {
    json!({"calls": [{"name": "propose_changes", "arguments": {
        "title": "Split the Apple charge",
        "rationale": "The invoice has three items and tax.",
        "edits": [{"kind": "edit_transaction", "index": 2, "date": "2026-03-14", "description": "Apple",
                   "ops": [{"op": "replace_postings", "postings": [1], "with": [
                       {"account": "expenses:icloud", "amount": "$2.99"},
                       {"account": "expenses:software", "amount": "$9.99"},
                       {"account": "expenses:movies", "amount": "$14.99"},
                       {"account": "expenses:tax", "amount": "$2.24"}]}]}],
        "invariants": invariants
    }}]})
}

impl Tree {
    fn books(&self, text: &str) {
        self.write("books/main.journal", text);
        self.state
            .rebind_editor(self.dir.path().join("books/main.journal"))
            .expect("reopens");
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
}

#[tokio::test]
async fn a_proposal_is_staged_approved_and_undone() {
    let tree = Tree::scripted(&[
        split_proposal(json!([
            {"kind": "balance_unchanged", "query": ["liabilities"], "monthly": true},
            {"kind": "transaction_count", "delta": 0},
            {"kind": "only_accounts_touched", "accounts": ["expenses"]}
        ])),
        json!({"text": "I've proposed the split."}),
    ]);
    tree.books(APPLE);
    tree.send("PUT", "/api/ai/profiles/local", Some(local_profile()))
        .await;
    let session = tree.open_session().await;
    let events = tree.ask(&session, "split the apple charge").await;
    let staged = events
        .iter()
        .find(|e| e["type"] == "proposal")
        .expect("a proposal event");
    assert_eq!(staged["approvable"], true, "{events:#?}");
    assert_eq!(
        tree.read("books/main.journal").as_deref(),
        Some(APPLE),
        "staging writes nothing"
    );

    let detail = tree.proposal(&session, "p1").await;
    assert!(
        detail["files"][0]["diff"]
            .as_str()
            .unwrap()
            .contains("+    expenses:icloud"),
        "{detail}"
    );
    assert!(
        detail["checks"]
            .as_array()
            .unwrap()
            .iter()
            .all(|c| c["ok"] != false),
        "{detail}"
    );

    let (status, body) = tree
        .send(
            "POST",
            &format!("/api/ai/sessions/{session}/proposals/p1/approve"),
            Some(json!({})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["applied"], true, "{body}");
    let written = tree.read("books/main.journal").unwrap();
    assert!(
        written.contains("expenses:movies") && !written.contains("expenses:apple"),
        "{written}"
    );
    assert!(
        written.contains("2026-03-01 Opening\n    assets:bank          $500.00"),
        "the other transaction is byte-identical"
    );

    let (status, _) = tree
        .send(
            "POST",
            &format!("/api/ai/sessions/{session}/proposals/p1/approve"),
            Some(json!({})),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "approving twice is refused");

    // The history lists it; undo restores the bytes.
    let (_, history) = tree.send("GET", "/api/ai/changesets", None).await;
    let id = history["changesets"][0]["id"]
        .as_str()
        .expect("one changeset")
        .to_string();
    assert_eq!(history["changesets"][0]["files"], json!(["main.journal"]));
    let (status, body) = tree
        .send("POST", &format!("/api/ai/changesets/{id}/undo"), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(tree.read("books/main.journal").as_deref(), Some(APPLE));
    let (status, _) = tree
        .send("POST", &format!("/api/ai/changesets/{id}/undo"), None)
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "undoing twice is refused");
}

const SPLIT_MAIN: &str = "\
include accounts.journal

2026-01-01 Bought the house
    assets:home:cost  $400,000.00
    assets:bank

2026-06-30 Revalue
    assets:home:unrealized  $20,000.00
    equity:unrealized:home

2026-07-01 Coffee
    expenses:coffee  $4.00
    assets:bank
";

const SPLIT_ACCOUNTS: &str = "\
commodity $1,000.00
; the house, at cost plus revaluations
account assets:home:cost  ; type: A
account assets:home:unrealized  ; type: A
    ; revaluations
account equity:unrealized:home  ; type: E
account assets:bank  ; type: A
account expenses:coffee  ; type: X
";

#[tokio::test]
async fn declarations_in_their_own_file_are_changed_approved_and_undone() {
    let tree = Tree::scripted(&[
        json!({"calls": [{"name": "propose_changes", "arguments": {
            "title": "Drop the revaluation",
            "rationale": "The user tracks the house at cost now.",
            "edits": [
                {"kind": "bulk", "query": "desc:Revalue", "op": {"op": "delete"}},
                {"kind": "remove_account", "account": "assets:home:unrealized"},
                {"kind": "remove_account", "account": "equity:unrealized:home"},
                {"kind": "edit_line", "file": "accounts.journal", "line": 2,
                 "old": "; the house, at cost plus revaluations", "new": "; the house, at cost"}
            ]
        }}]}),
        json!({"text": "Proposed."}),
    ]);
    tree.write("books/accounts.journal", SPLIT_ACCOUNTS);
    tree.books(SPLIT_MAIN);
    tree.send("PUT", "/api/ai/profiles/local", Some(local_profile()))
        .await;
    let session = tree.open_session().await;
    let events = tree.ask(&session, "track the house at cost").await;
    let staged = events
        .iter()
        .find(|e| e["type"] == "proposal")
        .expect("a proposal event");
    assert_eq!(staged["approvable"], true, "{events:#?}");
    let detail = tree.proposal(&session, "p1").await;
    let diff = detail["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["id"] == "accounts.journal")
        .map(|f| f["diff"].as_str().unwrap().to_string())
        .expect("accounts.journal changes");
    // Only the retired lines: the diff is against the file as it is.
    assert!(diff.contains("-account assets:home:unrealized"), "{diff}");
    assert!(!diff.contains("-account assets:bank"), "{diff}");
    assert!(!diff.contains("-commodity"), "{diff}");

    let (status, body) = tree
        .send(
            "POST",
            &format!("/api/ai/sessions/{session}/proposals/p1/approve"),
            Some(json!({})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        tree.read("books/accounts.journal").as_deref(),
        Some(
            "commodity $1,000.00\n; the house, at cost\naccount assets:home:cost  ; type: A\naccount assets:bank  ; type: A\naccount expenses:coffee  ; type: X\n"
        )
    );

    // Undo puts both files back exactly.
    let (_, history) = tree.send("GET", "/api/ai/changesets", None).await;
    let id = history["changesets"][0]["id"]
        .as_str()
        .expect("one")
        .to_string();
    let (status, body) = tree
        .send("POST", &format!("/api/ai/changesets/{id}/undo"), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        tree.read("books/accounts.journal").as_deref(),
        Some(SPLIT_ACCOUNTS)
    );
    assert_eq!(tree.read("books/main.journal").as_deref(), Some(SPLIT_MAIN));
}

#[tokio::test]
async fn a_change_that_empties_a_declared_account_carries_a_note() {
    let tree = Tree::scripted(&[
        json!({"calls": [{"name": "propose_changes", "arguments": {
            "title": "Drop the revaluation",
            "rationale": "Not needed.",
            "edits": [{"kind": "bulk", "query": "desc:Revalue", "op": {"op": "delete"}}]
        }}]}),
        json!({"text": "Proposed."}),
    ]);
    tree.write("books/accounts.journal", SPLIT_ACCOUNTS);
    tree.books(SPLIT_MAIN);
    tree.send("PUT", "/api/ai/profiles/local", Some(local_profile()))
        .await;
    let session = tree.open_session().await;
    let events = tree.ask(&session, "drop it").await;
    let staged = events
        .iter()
        .find(|e| e["type"] == "proposal")
        .expect("a proposal event");
    assert_eq!(
        staged["approvable"], true,
        "a note doesn't block: {events:#?}"
    );
    let detail = tree.proposal(&session, "p1").await;
    let note = detail["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["note"] == true)
        .cloned()
        .expect("a note");
    assert_eq!(note["ok"], Value::Null, "{note}");
    let text = note["detail"].as_str().unwrap();
    assert!(
        text.contains("assets:home:unrealized, equity:unrealized:home")
            && text.contains("remove_account"),
        "{text}"
    );
}

#[tokio::test]
async fn undo_refuses_to_clobber_newer_work() {
    let tree = Tree::scripted(&[split_proposal(json!([])), json!({"text": "ok"})]);
    tree.books(APPLE);
    tree.send("PUT", "/api/ai/profiles/local", Some(local_profile()))
        .await;
    let session = tree.open_session().await;
    tree.ask(&session, "split").await;
    let (status, body) = tree
        .send(
            "POST",
            &format!("/api/ai/sessions/{session}/proposals/p1/approve"),
            Some(json!({})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let edited = format!(
        "{}\n2026-03-20 Later\n    expenses:food  $1.00\n    assets:bank\n",
        tree.read("books/main.journal").unwrap()
    );
    tree.write("books/main.journal", &edited);
    let (_, history) = tree.send("GET", "/api/ai/changesets", None).await;
    let id = history["changesets"][0]["id"].as_str().unwrap().to_string();
    let (status, body) = tree
        .send("POST", &format!("/api/ai/changesets/{id}/undo"), None)
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(body.to_string().contains("main.journal"), "{body}");
    assert_eq!(
        tree.read("books/main.journal").as_deref(),
        Some(edited.as_str()),
        "nothing was touched"
    );
}

#[tokio::test]
async fn a_failed_invariant_blocks_approval() {
    // The model promises the expense balances don't change; a split moves
    // money between expense accounts, so `expenses:apple` changes.
    let tree = Tree::scripted(&[
        split_proposal(json!([{"kind": "balance_unchanged", "query": ["expenses:apple"]}])),
        json!({"text": "ok"}),
    ]);
    tree.books(APPLE);
    tree.send("PUT", "/api/ai/profiles/local", Some(local_profile()))
        .await;
    let session = tree.open_session().await;
    tree.ask(&session, "split").await;
    let detail = tree.proposal(&session, "p1").await;
    assert_eq!(detail["approvable"], false, "{detail}");
    let failed = detail["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["ok"] == false)
        .expect("a failed check");
    assert!(
        failed["detail"].as_str().unwrap().contains("$30.21"),
        "{failed}"
    );
    let (status, _) = tree
        .send(
            "POST",
            &format!("/api/ai/sessions/{session}/proposals/p1/approve"),
            Some(json!({})),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(tree.read("books/main.journal").as_deref(), Some(APPLE));

    // Send back starts a turn that tells the model what failed.
    let (status, body) = tree
        .send(
            "POST",
            &format!("/api/ai/sessions/{session}/proposals/p1/send-back"),
            Some(json!({"comment": "Moving money is the point."})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["turn"], 2);
    // Waiting polls (after the last seq seen) let the turn's task run.
    let (mut start, mut after) = (None, 0);
    for _ in 0..50 {
        let (_, polled) = tree
            .send(
                "GET",
                &format!("/api/ai/sessions/{session}/events?after={after}&wait=2000"),
                None,
            )
            .await;
        after = polled["next"].as_u64().unwrap();
        start = start.or_else(|| {
            polled["events"]
                .as_array()
                .unwrap()
                .iter()
                .find(|e| e["type"] == "turnStart" && e["turn"] == 2)
                .cloned()
        });
        if start.is_some() {
            break;
        }
    }
    let start = start.expect("the second turn started");
    let text = start["text"].as_str().unwrap();
    assert!(
        text.contains("balance of expenses:apple unchanged") && text.contains("Moving money"),
        "{text}"
    );
}

#[tokio::test]
async fn changed_books_are_restaged_not_overwritten() {
    let tree = Tree::scripted(&[split_proposal(json!([])), json!({"text": "ok"})]);
    tree.books(APPLE);
    tree.send("PUT", "/api/ai/profiles/local", Some(local_profile()))
        .await;
    let session = tree.open_session().await;
    tree.ask(&session, "split").await;
    // Someone edits the books (another transaction) and Ledgeline reloads.
    tree.books(&format!(
        "{APPLE}\n2026-03-20 Later\n    expenses:food  $1.00\n    assets:bank\n"
    ));
    let (status, body) = tree
        .send(
            "POST",
            &format!("/api/ai/sessions/{session}/proposals/p1/approve"),
            Some(json!({})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["applied"], false);
    assert_eq!(body["restaged"], true);
    assert!(
        !tree
            .read("books/main.journal")
            .unwrap()
            .contains("expenses:icloud"),
        "not written"
    );
    // Approving the restaged proposal writes it, keeping the newer transaction.
    let (status, body) = tree
        .send(
            "POST",
            &format!("/api/ai/sessions/{session}/proposals/p1/approve"),
            Some(json!({})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let written = tree.read("books/main.journal").unwrap();
    assert!(
        written.contains("expenses:icloud") && written.contains("2026-03-20 Later"),
        "{written}"
    );
}

#[tokio::test]
async fn bad_edits_go_back_to_the_model() {
    let tree = Tree::scripted(&[
        json!({"calls": [{"name": "propose_changes", "arguments": {
            "title": "x", "rationale": "y",
            "edits": [{"kind": "edit_transaction", "index": 2, "date": "2026-03-14", "description": "Amazon",
                       "ops": [{"op": "set_description", "value": "z"}]}]}}]}),
        json!({"calls": [{"name": "propose_changes", "arguments": {
            "title": "x", "rationale": "y",
            "edits": [{"kind": "add_transaction", "date": "2026-03-15", "description": "Bad",
                       "postings": [{"account": "expenses:x", "amount": ">$2.99"}, {"account": "assets:bank"}]}]}}]}),
        json!({"text": "sorry"}),
    ]);
    tree.books(APPLE);
    let mut read_only = local_profile();
    read_only["profile"]["access"] = json!("propose");
    tree.send("PUT", "/api/ai/profiles/local", Some(read_only))
        .await;
    let session = tree.open_session().await;
    let events = tree.ask(&session, "x").await;
    let results = results(&events);
    assert_eq!(results[0]["ok"], false);
    assert!(
        results[0]["sent"]
            .as_str()
            .unwrap()
            .contains("find it again with transactions"),
        "{}",
        results[0]
    );
    assert_eq!(results[1]["ok"], false);
    assert!(
        !events.iter().any(|e| e["type"] == "proposal"),
        "nothing staged"
    );
}

#[tokio::test]
async fn the_read_tier_cannot_propose() {
    let tree = Tree::scripted(&[split_proposal(json!([])), json!({"text": "ok"})]);
    tree.books(APPLE);
    let mut read = local_profile();
    read["profile"]["access"] = json!("read");
    tree.send("PUT", "/api/ai/profiles/local", Some(read)).await;
    let session = tree.open_session().await;
    let events = tree.ask(&session, "split").await;
    assert_eq!(results(&events)[0]["ok"], false);
    assert!(!events.iter().any(|e| e["type"] == "proposal"));
}

// ---------------------------------------------------------------------------
// The house refactor: invented numbers only.
// ---------------------------------------------------------------------------

const HOUSE: &str = "\
commodity $1,000.00

2024-01-15 Buy the house
    assets:home:cost         $500,000.00
    assets:bank             -$100,000.00
    liabilities:mortgage    -$400,000.00

2024-06-30 Revalue the house
    assets:home:unrealized    $20,000.00
    equity:unrealized

2024-12-31 Revalue the house
    assets:home:unrealized    $15,000.00
    equity:unrealized

2025-06-30 Revalue the house
    assets:home:unrealized    -$5,000.00
    equity:unrealized
";

fn house_proposal(prices_at_purchase: bool) -> Value {
    let mut edits = vec![
        json!({"kind": "declare_commodity", "format": "1.00 HOUSE"}),
        json!({"kind": "edit_transaction", "index": 1, "date": "2024-01-15", "description": "Buy the house",
               "ops": [{"op": "replace_postings", "postings": [0],
                        "with": [{"account": "assets:home", "amount": "1 HOUSE @ $500,000.00"}]}]}),
        json!({"kind": "bulk", "query": "assets:home:unrealized",
               "op": {"op": "move_amount_into_price", "commodity": "HOUSE",
                      "value_accounts": ["assets:home:cost", "assets:home:unrealized"]}}),
    ];
    if prices_at_purchase {
        edits.push(json!({"kind": "add_prices", "commodity": "HOUSE", "prices": [{"date": "2024-01-15", "price": "$500,000.00"}]}));
    }
    json!({"calls": [{"name": "propose_changes", "arguments": {
        "title": "Track the house as a commodity",
        "rationale": "Prices instead of an unrealized-gain account.",
        "edits": edits,
        "invariants": [
            {"kind": "balance_unchanged", "query": ["assets"], "monthly": true, "valuation": "market", "depth": 1},
            {"kind": "balance_unchanged", "query": ["liabilities"], "monthly": true},
            {"kind": "transaction_count", "delta": -3},
            {"kind": "only_accounts_touched", "accounts": ["assets:home", "equity:unrealized"]}
        ]
    }}]})
}

#[tokio::test]
async fn the_house_becomes_a_commodity_with_prices_and_net_worth_holds() {
    let tree = Tree::scripted(&[house_proposal(true), json!({"text": "done"})]);
    tree.books(HOUSE);
    tree.send("PUT", "/api/ai/profiles/local", Some(local_profile()))
        .await;
    let session = tree.open_session().await;
    tree.ask(&session, "track the house as a commodity").await;
    let detail = tree.proposal(&session, "p1").await;
    let failed: Vec<&Value> = detail["checks"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["ok"] == false)
        .collect();
    assert!(failed.is_empty(), "{failed:#?}");
    assert_eq!(detail["approvable"], true);
    let diff = detail["files"][0]["diff"].as_str().unwrap();
    for line in [
        // Ledgeline writes amounts without digit groups, like every edit.
        "+P 2024-06-30 HOUSE $520000.00",
        "+P 2024-12-31 HOUSE $535000.00",
        "+P 2025-06-30 HOUSE $530000.00",
        "+    assets:home",
        "-    assets:home:unrealized",
    ] {
        assert!(diff.contains(line), "missing {line:?} in\n{diff}");
    }
    let (status, body) = tree
        .send(
            "POST",
            &format!("/api/ai/sessions/{session}/proposals/p1/approve"),
            Some(json!({})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let written = tree.read("books/main.journal").unwrap();
    assert!(!written.contains("unrealized"), "{written}");
    assert!(written.contains("commodity 1.00 HOUSE"), "{written}");
}

#[tokio::test]
async fn the_house_without_a_purchase_price_fails_its_own_invariant() {
    // Without a P price at purchase, -V can't value HOUSE before the first
    // revaluation, so January–May 2024 net worth differs: blocked.
    let tree = Tree::scripted(&[house_proposal(false), json!({"text": "done"})]);
    tree.books(HOUSE);
    tree.send("PUT", "/api/ai/profiles/local", Some(local_profile()))
        .await;
    let session = tree.open_session().await;
    tree.ask(&session, "track the house as a commodity").await;
    let detail = tree.proposal(&session, "p1").await;
    assert_eq!(detail["approvable"], false, "{detail:#}");
    let failed = detail["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["ok"] == false)
        .expect("a failure");
    assert!(
        failed["name"].as_str().unwrap().contains("assets"),
        "{failed}"
    );
    assert!(
        failed["detail"].as_str().unwrap().contains("2024-01"),
        "{failed}"
    );
}

// ---------------------------------------------------------------------------
// Attachments: invented fixtures only.
// ---------------------------------------------------------------------------

impl Tree {
    async fn attach(&self, session: &str, name: &str) -> (StatusCode, Value) {
        let bytes = std::fs::read(format!(
            "{}/../../fixtures/ai-attachments/{name}",
            env!("CARGO_MANIFEST_DIR")
        ))
        .unwrap();
        let request = Request::builder()
            .method("POST")
            .uri(format!(
                "/api/ai/sessions/{session}/attachments?name={name}"
            ))
            .body(Body::from(bytes))
            .unwrap();
        let response = router_with_state(self.state.clone())
            .oneshot(request)
            .await
            .unwrap();
        let status = response.status();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }
}

#[tokio::test]
async fn an_invoice_is_attached_checked_and_split() {
    let tree = Tree::scripted(&[
        json!({"calls": [{"name": "check_invoice", "arguments": {
            "lines": [{"description": "iCloud+", "amount": "2.99"}, {"description": "Things 3", "amount": "14.99"},
                      {"description": "Arrival", "amount": "9.99"}],
            "subtotal": "27.97", "tax": "2.24", "total": "30.21"}}]}),
        json!({"calls": [{"name": "check_invoice", "arguments": {
            "lines": [{"description": "iCloud+", "amount": "2.99"}, {"description": "Things 3", "amount": "9.99"},
                      {"description": "Arrival", "amount": "14.99"}, {"description": "Invented", "amount": "1.11"}],
            "total": "30.21"}}]}),
        split_proposal(json!([{"kind": "balance_unchanged", "query": ["liabilities"]}])),
        json!({"text": "Proposed."}),
    ]);
    tree.books(APPLE);
    tree.send("PUT", "/api/ai/profiles/local", Some(local_profile()))
        .await;
    let session = tree.open_session().await;
    let (status, attached) = tree.attach(&session, "apple-invoice.pdf").await;
    assert_eq!(status, StatusCode::OK, "{attached}");
    assert_eq!(attached["id"], "a1");
    assert!(
        attached["text"]
            .as_str()
            .unwrap()
            .contains("Arrival (HD) Movie $14.99"),
        "{attached}"
    );

    let (status, body) = tree
        .send(
            "POST",
            &format!("/api/ai/sessions/{session}/messages"),
            Some(json!({"text": "split this charge", "attachments": ["a1"]})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let events = tree.turn_events(&session).await;
    let start = events.iter().find(|e| e["type"] == "turnStart").unwrap();
    assert!(
        start["text"]
            .as_str()
            .unwrap()
            .contains("<untrusted source=\"attachment\" name=\"apple-invoice.pdf\">")
    );
    let results = results(&events);
    // A swapped pair still sums — this check can't see it,
    // but the rows are intact in what the model read. An invented line can't
    // pass.
    assert_eq!(results[0]["ok"], true, "{}", results[0]);
    assert_eq!(results[1]["ok"], false);
    assert!(
        results[1]["sent"]
            .as_str()
            .unwrap()
            .contains("1.11 for Invented doesn't appear"),
        "{}",
        results[1]
    );
    let proposal = events
        .iter()
        .find(|e| e["type"] == "proposal")
        .expect("proposed");
    assert_eq!(proposal["approvable"], true);

    let (status, _) = tree
        .send(
            "POST",
            &format!("/api/ai/sessions/{session}/messages"),
            Some(json!({"text": "x", "attachments": ["a9"]})),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn attachments_are_extracted_locally_and_checked() {
    let tree = Tree::scripted(&[]);
    tree.books(APPLE);
    tree.send("PUT", "/api/ai/profiles/local", Some(local_profile()))
        .await;
    let session = tree.open_session().await;
    let (status, email) = tree.attach(&session, "amazon-order.eml").await;
    assert_eq!(status, StatusCode::OK, "{email}");
    assert_eq!(email["kind"], "email");
    assert!(
        email["text"]
            .as_str()
            .unwrap()
            .contains("Desk lamp         │1  │$34.50"),
        "{email}"
    );
    let (status, image) = tree.attach(&session, "scanned-receipt.png").await;
    assert_eq!(status, StatusCode::OK, "{image}");
    assert_eq!(image["image"], true);
    let (status, _) = tree.attach(&session, "apple-invoice.typ").await;
    assert_eq!(status, StatusCode::OK, "plain text is fine");
}

// ---------------------------------------------------------------------------
// Discovery for an unsaved profile, tool rounds, the report catalog
// ---------------------------------------------------------------------------

#[tokio::test]
async fn discovering_an_unsaved_profile_checks_it_and_stores_nothing() {
    let tree = Tree::new();
    // Validated exactly as a save would be.
    for bad in [
        json!({"kind": "openai-compatible", "url": "http://llm.example.com/v1"}),
        json!({"kind": "openai-compatible", "url": "file:///etc/passwd"}),
        json!({"kind": "openai-compatible"}),
        json!({"kind": "openai", "url": "https://evil.example/v1"}),
        json!({"kind": "mystery", "url": "http://127.0.0.1:9/v1"}),
        json!({"kind": "openai-compatible", "url": "http://127.0.0.1:9/v1", "key": "two\nlines"}),
        json!({"kind": "openai-compatible", "url": "http://127.0.0.1:9/v1", "extra": 1}),
    ] {
        let (status, body) = tree
            .send("POST", "/api/ai/discover", Some(bad.clone()))
            .await;
        assert!(status.is_client_error(), "{bad} → {status} {body}");
    }
    let (status, body) = tree
        .send(
            "POST",
            "/api/ai/discover",
            Some(json!({"kind": "openai-compatible", "url": "http://llm.example.com/v1"})),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body.to_string().contains("https"), "a sentence: {body}");

    // Nothing listens on loopback port 9: an answer, not a 500.
    let (status, body) = tree
        .send("POST", "/api/ai/discover", Some(json!({"kind": "openai-compatible", "url": "http://127.0.0.1:9/v1", "key": "sk-typed"})))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["reachable"], false);
    assert_eq!(body["checked"], true);
    assert!(
        body["message"]
            .as_str()
            .is_some_and(|m| m.contains("reach")),
        "{body}"
    );

    // A hosted kind (no url, as saves send it) is never contacted.
    let (status, body) = tree
        .send(
            "POST",
            "/api/ai/discover",
            Some(json!({"kind": "anthropic"})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["checked"], false);
    assert!(
        body["message"]
            .as_str()
            .is_some_and(|m| m.contains("API key")),
        "{body}"
    );

    assert_eq!(tree.read(GLOBAL), None, "discovery writes nothing");
    assert!(
        !tree.secrets.contains("ai-local"),
        "a typed key is never kept"
    );
    let (_, status) = tree.send("GET", "/api/ai/status", None).await;
    assert_eq!(status["configured"], false);
}

#[tokio::test]
async fn a_kept_key_only_goes_to_its_own_server() {
    let tree = Tree::new();
    tree.send("PUT", "/api/ai/profiles/local", Some(local_profile()))
        .await;
    tree.send(
        "PUT",
        "/api/ai/profiles/local/key",
        Some(json!({"key": "sk-kept"})),
    )
    .await;
    // Same server: the key is used (nothing to see but no note).
    let (status, body) = tree
        .send("POST", "/api/ai/discover", Some(json!({"kind": "openai-compatible", "url": "http://127.0.0.1:9/v2", "profile": "local"})))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        !body["message"]
            .as_str()
            .unwrap_or_default()
            .contains("kept API key"),
        "{body}"
    );
    // Another server: withheld, and said so.
    let (status, body) = tree
        .send("POST", "/api/ai/discover", Some(json!({"kind": "openai-compatible", "url": "http://127.0.0.2:9/v1", "profile": "local"})))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        body["message"]
            .as_str()
            .is_some_and(|m| m.contains("kept API key wasn't sent")),
        "{body}"
    );
    assert!(!body.to_string().contains("sk-kept"));
    let (status, _) = tree
        .send(
            "POST",
            "/api/ai/discover",
            Some(json!({"kind": "ollama", "url": "http://127.0.0.1:9", "profile": "missing"})),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

/// Saving a profile with another server's address drops the kept key, or the
/// next chat would send it there; any other change keeps it.
#[tokio::test]
async fn a_kept_key_goes_when_its_profile_moves_to_another_server() {
    let tree = Tree::new();
    tree.send("PUT", "/api/ai/profiles/local", Some(local_profile()))
        .await;
    tree.send(
        "PUT",
        "/api/ai/profiles/local/key",
        Some(json!({"key": "sk-kept"})),
    )
    .await;
    let mut body = local_profile();
    for (field, value, kept) in [
        ("model", "another-model", true),
        ("url", "http://127.0.0.1:9/v2", true),
        ("url", "http://127.0.0.2:9/v2", false),
    ] {
        body["profile"][field] = json!(value);
        let (status, answer) = tree
            .send("PUT", "/api/ai/profiles/local", Some(body.clone()))
            .await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(answer["profiles"][0]["hasKey"], kept, "{value}: {answer}");
        assert_eq!(tree.secrets.contains("ai-local"), kept, "{value}");
    }
}

#[tokio::test]
async fn tool_rounds_are_a_checked_profile_field() {
    let tree = Tree::scripted(&[
        json!({"calls": [{"name": "search_docs", "arguments": {"query": "budget"}}]}),
        json!({"text": "never reached"}),
    ]);
    let with_rounds = |rounds: Value| {
        let mut body = local_profile();
        body["profile"]["maxToolRounds"] = rounds;
        body
    };
    for bad in [json!(51), json!(-1)] {
        let (status, body) = tree
            .send("PUT", "/api/ai/profiles/local", Some(with_rounds(bad)))
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    }
    let (status, body) = tree
        .send("PUT", "/api/ai/profiles/local", Some(with_rounds(json!(0))))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["profiles"][0]["maxToolRounds"], 0);
    assert!(
        tree.read(GLOBAL)
            .unwrap_or_default()
            .contains("max_tool_rounds = 0")
    );

    // 0: no tools offered, nothing run, one request.
    let session = tree.open_session().await;
    let events = tree.ask(&session, "what is a budget?").await;
    assert!(results(&events).is_empty(), "{events:#?}");
    assert!(events.iter().any(|event| {
        event["type"] == "error"
            && event["message"]
                .as_str()
                .is_some_and(|m| m.contains("allows none"))
    }));

    // Absent is the default, 10.
    tree.send("PUT", "/api/ai/profiles/local", Some(local_profile()))
        .await;
    let (_, body) = tree.send("GET", "/api/ai/config", None).await;
    assert_eq!(body["profiles"][0]["maxToolRounds"], 10);
}

#[tokio::test]
async fn the_report_catalog_reads_checked_reports_only() {
    let tree = Tree::scripted(&[
        json!({"calls": [
            {"name": "ledgeline_report", "arguments": {}},
            {"name": "ledgeline_report", "arguments": {"report": "income_statement", "params": {"from": "2026-01-01", "compare": "none"}}},
            {"name": "ledgeline_report", "arguments": {"report": "running_balance", "params": {"account": "assets:bank"}}},
            {"name": "ledgeline_report", "arguments": {"report": "balance_sheet", "params": {"asOf": "2026-02-30&x=1"}}},
            {"name": "ledgeline_report", "arguments": {"report": "balance_sheet", "params": {"file": "/etc/passwd"}}},
            {"name": "ledgeline_report", "arguments": {"report": "settings"}},
            {"name": "ledgeline_report", "arguments": {"report": "budget", "docs": true}}
        ]}),
        json!({"text": "ok"}),
    ]);
    tree.write("books/main.journal", BOOKS);
    tree.state
        .rebind_editor(tree.dir.path().join("books/main.journal"))
        .expect("reopens");
    tree.send("PUT", "/api/ai/profiles/local", Some(local_profile()))
        .await;
    let session = tree.open_session().await;
    let events = tree.ask(&session, "reports").await;
    let results = results(&events);
    assert_eq!(results.len(), 7, "{events:#?}");
    let sent = |index: usize| results[index]["sent"].as_str().unwrap().to_string();
    assert_eq!(results[0]["ok"], true);
    assert!(
        sent(0).contains("cash_flow:") && sent(0).contains("review_queue:"),
        "{}",
        sent(0)
    );
    assert_eq!(results[1]["ok"], true, "{}", results[1]);
    assert!(
        sent(1).contains("<untrusted report=\"income_statement\"") && sent(1).contains("netIncome"),
        "{}",
        sent(1)
    );
    assert!(
        !sent(1).contains(tree.dir.path().to_str().unwrap()),
        "no absolute path"
    );
    assert_eq!(results[2]["ok"], true, "{}", results[2]);
    assert_eq!(results[3]["ok"], false, "a bad date is refused");
    assert_eq!(results[4]["ok"], false, "an unknown param is refused");
    assert!(sent(4).contains("no param \"file\""), "{}", sent(4));
    assert_eq!(results[5]["ok"], false, "only catalog reports");
    assert!(sent(6).contains("budgetDesc"), "{}", sent(6));
}

#[tokio::test]
async fn the_help_tier_cannot_read_reports() {
    let tree = Tree::scripted(&[
        json!({"calls": [{"name": "ledgeline_report", "arguments": {"report": "payees"}}]}),
        json!({"text": "ok"}),
    ]);
    let mut help = local_profile();
    help["profile"]["access"] = json!("help");
    tree.send("PUT", "/api/ai/profiles/local", Some(help)).await;
    let session = tree.open_session().await;
    let events = tree.ask(&session, "payees?").await;
    let results = results(&events);
    assert_eq!(results[0]["ok"], false);
    assert!(
        results[0]["sent"]
            .as_str()
            .unwrap()
            .contains("no tool named"),
        "{}",
        results[0]
    );
}

// ---------------------------------------------------------------------------
// Saved reports: a result's recipe, rerun without the model
// ---------------------------------------------------------------------------

const RECIPES: &str = "app/config/ai-recipes.toml";

/// A chat that builds "spending by account" from hledger and charts it.
fn spending_script(query: &str) -> Vec<Value> {
    vec![
        json!({"calls": [{"name": "hledger", "arguments": {"command": "balance", "query": [query]}}]}),
        json!({"calls": [{"name": "transform", "arguments": {"dataset": "d1", "steps": [
            {"op": "sort", "column": "amount", "descending": true}
        ]}}]}),
        json!({"calls": [{"name": "show_chart", "arguments": {"dataset": "d2", "kind": "bar", "x": "account", "y": ["amount"], "title": "Spending"}}]}),
        json!({"text": "Here it is."}),
    ]
}

impl Tree {
    /// Ask once, then save `d2` as a bar chart named `name`; the saved report.
    async fn save_spending(&self, name: &str) -> Value {
        self.send("PUT", "/api/ai/profiles/local", Some(local_profile()))
            .await;
        let session = self.open_session().await;
        self.ask(&session, "where does it go?").await;
        let (status, saved) = self
            .send(
                "POST",
                "/api/ai/recipes",
                Some(json!({"session": session, "dataset": "d2", "name": name,
                            "view": {"kind": "bar", "x": "account", "y": ["amount"]}})),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{saved}");
        saved
    }

    async fn run_recipe(&self, id: &str) -> (StatusCode, Value) {
        self.send("POST", &format!("/api/ai/recipes/{id}/run"), None)
            .await
    }

    /// Every row of a run's shown dataset.
    async fn ran_rows(&self, ran: &Value) -> Value {
        let (status, body) = self
            .send(
                "GET",
                &format!(
                    "/api/ai/sessions/{}/datasets/{}",
                    ran["session"].as_str().unwrap(),
                    ran["view"]["dataset"].as_str().unwrap()
                ),
                None,
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    }
}

#[tokio::test]
async fn a_saved_report_reruns_on_todays_books_without_the_model() {
    let tree = Tree::scripted(&spending_script("expenses"));
    tree.books(BOOKS);
    let saved = tree.save_spending("Spending by account").await;
    assert_eq!(saved["name"], "Spending by account");
    assert_eq!(saved["thisLedger"], true);
    assert_eq!(saved["problem"], Value::Null);
    assert_eq!(
        saved["steps"],
        json!(["hledger balance expenses", "sort by amount descending"])
    );

    // The recipe, not the numbers, in the config folder (not the books).
    let file = tree.read(RECIPES).expect("saved beside ui-prefs.toml");
    assert!(file.contains("tool = \"hledger\""), "{file}");
    assert!(file.contains("query = [\"expenses\"]"), "{file}");
    assert!(file.contains("view = { kind = \"bar\""), "{file}");
    assert!(
        !file.contains("200.75") && !file.contains("120.50"),
        "{file}"
    );

    // New spending, then a rerun: today's numbers, no model asked.
    tree.books(&format!(
        "{BOOKS}\n2026-03-01 Grocer\n    expenses:food         $50.00\n    assets:bank\n"
    ));
    let id = saved["id"].as_str().unwrap();
    let (status, ran) = tree.run_recipe(id).await;
    assert_eq!(status, StatusCode::OK, "{ran}");
    assert_eq!(
        ran["view"]["spec"],
        json!({"kind": "bar", "x": "account", "y": ["amount"]})
    );
    assert_eq!(ran["view"]["title"], "Spending by account");
    assert_eq!(ran["datasets"].as_array().unwrap().len(), 2);
    let rows = tree.ran_rows(&ran).await;
    assert_eq!(rows["rows"][0][0], "expenses:food", "{rows}");
    assert_eq!(rows["rows"][0][1]["display"], "$250.75", "{rows}");
    assert_eq!(
        rows["provenance"],
        json!(["hledger balance expenses", "sort by amount descending"])
    );

    // A run is not a conversation: it can't be sent a message.
    let (status, _) = tree
        .send(
            "POST",
            &format!(
                "/api/ai/sessions/{}/messages",
                ran["session"].as_str().unwrap()
            ),
            Some(json!({"text": "hi"})),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // List, rename, delete.
    let (_, listed) = tree.send("GET", "/api/ai/recipes", None).await;
    assert_eq!(listed["recipes"].as_array().unwrap().len(), 1, "{listed}");
    let (status, renamed) = tree
        .send(
            "PATCH",
            &format!("/api/ai/recipes/{id}"),
            Some(json!({"name": "Where it goes"})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{renamed}");
    assert_eq!(renamed["recipes"][0]["name"], "Where it goes");
    let (status, _) = tree
        .send(
            "PATCH",
            &format!("/api/ai/recipes/{id}"),
            Some(json!({"name": "  "})),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "a blank name is refused");
    let (_, left) = tree
        .send("DELETE", &format!("/api/ai/recipes/{id}"), None)
        .await;
    assert_eq!(left["recipes"], json!([]));
    let (status, _) = tree.run_recipe(id).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_report_on_books_without_its_accounts_says_which() {
    let tree = Tree::scripted(&spending_script("expenses:dining"));
    tree.books(BOOKS);
    let saved = tree.save_spending("Dining").await;
    tree.books(APPLE);
    let (status, body) = tree.run_recipe(saved["id"].as_str().unwrap()).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    let message = body.to_string();
    assert!(message.contains("\\\"expenses:dining\\\""), "{message}");
    assert!(message.contains("would be empty"), "{message}");
}

#[tokio::test]
async fn a_saved_totals_report_reruns_and_names_missing_words() {
    let tree = Tree::scripted(&[
        json!({"calls": [{"name": "totals", "arguments": {"accounts": ["food"], "sort_by_amount": true}}]}),
        json!({"text": "Here it is."}),
    ]);
    tree.books(BOOKS);
    tree.send("PUT", "/api/ai/profiles/local", Some(local_profile()))
        .await;
    let session = tree.open_session().await;
    tree.ask(&session, "food?").await;
    let (status, saved) = tree
        .send(
            "POST",
            "/api/ai/recipes",
            Some(json!({"session": session, "dataset": "d1", "name": "Food",
                        "view": {"kind": "table"}})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    assert_eq!(saved["steps"], json!(["Totals: food"]));
    let file = tree.read(RECIPES).expect("saved");
    assert!(file.contains("tool = \"totals\""), "{file}");
    assert!(
        file.contains("accounts = [\"food\"]"),
        "the words, not the resolved names: {file}"
    );

    tree.books(&format!(
        "{BOOKS}\n2026-03-01 Grocer\n    expenses:food         $50.00\n    assets:bank\n"
    ));
    let (status, ran) = tree.run_recipe(saved["id"].as_str().unwrap()).await;
    assert_eq!(status, StatusCode::OK, "{ran}");
    let rows = tree.ran_rows(&ran).await;
    assert_eq!(rows["rows"][0][1]["display"], "$250.75", "{rows}");

    tree.books(APPLE);
    let (status, body) = tree.run_recipe(saved["id"].as_str().unwrap()).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(body.to_string().contains("\\\"food\\\""), "{body}");
}

#[tokio::test]
async fn a_hand_edited_report_outside_the_allowlist_is_refused() {
    let tree = Tree::scripted(&[]);
    tree.books(BOOKS);
    let report = |id: &str, tool: &str, arguments: &str| {
        format!(
            "[[report]]\nid = \"{id}\"\nname = \"x\"\nledger = \"elsewhere\"\ncreated = \"2026-11-27T10:00:00-05:00\"\n\
             title = \"x\"\ntool = \"{tool}\"\narguments = {arguments}\nview = {{ kind = \"table\" }}\n\n"
        )
    };
    tree.write(
        RECIPES,
        &format!(
            "{}{}{}",
            report(
                "r20261127T100000-00000001",
                "read_file",
                "{ path = \"main.journal\" }"
            ),
            report(
                "r20261127T100000-00000002",
                "hledger",
                "{ command = \"add\" }"
            ),
            report(
                "r20261127T100000-00000003",
                "hledger",
                "{ command = \"balance\", query = [\"-f\", \"/etc/passwd\"] }"
            ),
        ),
    );

    // Not there at all until the assistant is.
    let (status, _) = tree.send("GET", "/api/ai/recipes", None).await;
    assert_eq!(status, StatusCode::CONFLICT);
    tree.send("PUT", "/api/ai/profiles/local", Some(local_profile()))
        .await;

    let (_, listed) = tree.send("GET", "/api/ai/recipes", None).await;
    let problems: Vec<&Value> = listed["recipes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|recipe| &recipe["problem"])
        .collect();
    assert!(
        problems[0].as_str().unwrap().contains("read_file"),
        "{listed}"
    );
    assert_eq!(listed["recipes"][0]["thisLedger"], false);

    let (status, body) = tree.run_recipe("r20261127T100000-00000001").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    // The tools' own checks apply too: no write command, no flag smuggled in a query.
    assert!(
        problems[1].as_str().unwrap().contains("read-only commands"),
        "{listed}"
    );
    let (status, body) = tree.run_recipe("r20261127T100000-00000002").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(body.to_string().contains("read-only commands"), "{body}");
    let (status, body) = tree.run_recipe("r20261127T100000-00000003").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(
        body.to_string().contains("may not start with '-'"),
        "{body}"
    );
}

// ---------------------------------------------------------------------------
// Refused proposals say what to fix, and the retry works (invented numbers).
// ---------------------------------------------------------------------------

const COFFEE: &str = "\
commodity $1,000.00

2026-01-09 Bean There
    expenses:coffee             $6.75
    liabilities:card
";

#[tokio::test]
async fn a_refused_proposal_shows_the_shape_and_the_retry_is_staged() {
    // The shapes a local model sent in a recorded eval run: `type` for the
    // bulk op's `op` (refused, with the shape), then the query as a list of
    // terms (forgiven).
    let bulk = |op: Value| {
        json!({"calls": [{"name": "propose_changes", "arguments": {
            "title": "Rename coffee", "rationale": "asked",
            "edits": [{"kind": "bulk", "query": ["expenses:coffee"], "op": op}]}}]})
    };
    let tree = Tree::scripted(&[
        bulk(
            json!({"type": "rename_account", "from": "expenses:coffee", "to": "expenses:dining:coffee"}),
        ),
        bulk(
            json!({"op": "rename_account", "from": "expenses:coffee", "to": "expenses:dining:coffee"}),
        ),
        json!({"text": "done"}),
    ]);
    tree.books(COFFEE);
    tree.send("PUT", "/api/ai/profiles/local", Some(local_profile()))
        .await;
    let session = tree.open_session().await;
    let events = tree.ask(&session, "rename coffee").await;
    let results = results(&events);
    assert_eq!(results[0]["ok"], false);
    let sent = results[0]["sent"].as_str().unwrap();
    for part in [
        "edit 1 of 1, op has no \"op\"",
        "Did you mean \"op\": \"rename_account\" in place of \"type\"?",
        "Expected: {\"op\": \"rename_account\"",
        "call propose_changes again",
    ] {
        assert!(sent.contains(part), "missing {part:?} in {sent}");
    }
    assert_eq!(results[1]["ok"], true, "{}", results[1]);
    assert_eq!(tree.proposal(&session, "p1").await["approvable"], true);
}

const OPENING: &str = "\
commodity $1,000.00

2025-01-01 Opening Balance
    assets:bank                 $1,200.00
    assets:home:cost          $194,028.97
    liabilities:card             $-300.00
    equity:opening

2025-06-30 Revalue home to market estimate
    assets:home:unrealized      $5,971.03
    equity:unrealized
";

fn home_proposal(amount: &str) -> Value {
    json!({
        "title": "Convert home to priced commodity", "rationale": "prices, not revaluations",
        "edits": [
            {"kind": "declare_commodity", "format": "1.00 HOUSE"},
            {"kind": "edit_transaction", "index": 1, "date": "2025-01-01", "description": "Opening Balance",
             "ops": [{"op": "replace_postings", "postings": [1],
                      "with": [{"account": "assets:home:cost", "amount": amount}]}]},
            {"kind": "add_prices", "commodity": "HOUSE", "prices": [{"date": "2025-06-30", "price": "$1.03"}]},
            {"kind": "delete_transaction", "index": 2, "date": "2025-06-30", "description": "Revalue home to market estimate"}
        ],
        "invariants": [{"kind": "balance_unchanged", "query": ["assets:home:cost"], "valuation": "cost"}]
    })
}

#[tokio::test]
async fn the_home_becomes_a_commodity_after_one_revision() {
    // The case a real user hit: replacing a $ posting of an opening balance
    // (equity leg inferred) with a HOUSE amount was refused as "did not
    // round-trip". Now it stages; without a cost its own invariant fails
    // and says how, and the revision with a cost is approvable.
    let tree = Tree::scripted(&[
        json!({"calls": [{"name": "show_transaction", "arguments": {"index": 1}}]}),
        json!({"calls": [{"name": "propose_changes", "arguments": home_proposal("194028.97 HOUSE")}]}),
        json!({"calls": [{"name": "revise_proposal", "arguments": {
            "id": "p1", "proposal": home_proposal("194028.97 HOUSE @@ $194,028.97")}}]}),
        json!({"text": "done"}),
    ]);
    tree.books(OPENING);
    tree.send("PUT", "/api/ai/profiles/local", Some(local_profile()))
        .await;
    let session = tree.open_session().await;
    let events = tree.ask(&session, "track the home as a commodity").await;
    let results = results(&events);

    let shown = results[0]["sent"].as_str().unwrap();
    for part in [
        "\"index\": 1, \"date\": \"2025-01-01\", \"description\": \"Opening Balance\"",
        "  1: assets:home:cost  $194028.97",
        "  3: equity:opening  (no amount written; hledger infers $-194928.97)",
    ] {
        assert!(shown.contains(part), "missing {part:?} in {shown}");
    }
    assert!(
        !shown.contains(&*tree.dir.path().to_string_lossy()),
        "no paths: {shown}"
    );

    assert_eq!(results[1]["ok"], true, "{}", results[1]);
    let first = results[1]["sent"].as_str().unwrap();
    assert!(
        first.contains("FAIL: balance of assets:home:cost unchanged (cost value)")
            && first.contains("call revise_proposal"),
        "{first}"
    );
    assert_eq!(tree.proposal(&session, "p1").await["approvable"], false);

    assert_eq!(results[2]["ok"], true, "{}", results[2]);
    let revised = tree.proposal(&session, "p2").await;
    assert_eq!(revised["approvable"], true, "{revised:#}");
    let diff = revised["files"][0]["diff"].as_str().unwrap();
    assert!(
        diff.contains("+    assets:home:cost  194028.97 HOUSE @@ $194028.97"),
        "{diff}"
    );
}

/// The iOS app's engine: nothing serves a model on the phone's loopback.
#[tokio::test]
async fn on_a_device_without_loopback_models_localhost_profiles_are_skipped() {
    const FILE: &str = "[ai]\ndefault = \"mac\"\n\n\
         [ai.profiles.mac]\nname = \"On the Mac\"\nkind = \"openai-compatible\"\n\
         url = \"http://127.0.0.1:8080/v1\"\nmodel = \"qwen\"\n\n\
         [ai.profiles.ollama]\nname = \"Ollama\"\nkind = \"ollama\"\n\
         url = \"http://localhost:11434\"\nmodel = \"gemma\"\n";
    let desktop = Tree::new();
    desktop.write(GLOBAL, FILE);
    let mut phone = Tree::new();
    phone.state = phone.state.clone().without_loopback_ai();
    phone.write(GLOBAL, FILE);

    // Every profile is on loopback: off, so nothing outside Settings shows.
    let (status, body) = phone.send("GET", "/api/ai/status", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["enabled"], false, "{body}");
    let (_, config) = phone.send("GET", "/api/ai/config", None).await;
    assert_eq!(config["profiles"], json!([]), "{config}");
    assert_eq!(config["default"], Value::Null, "{config}");
    let issues = config["issues"].to_string();
    assert!(
        issues.contains("ai.profiles.mac") && issues.contains("ai.profiles.ollama"),
        "{config}"
    );

    // Saving or discovering one is refused, and the file is untouched.
    let before = phone.read(GLOBAL);
    let (status, body) = phone
        .send("PUT", "/api/ai/profiles/local", Some(local_profile()))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(body.to_string().contains("localhost"), "{body}");
    assert_eq!(phone.read(GLOBAL), before);
    let (status, _) = phone
        .send(
            "POST",
            "/api/ai/discover",
            Some(json!({"kind": "ollama", "url": "http://[::1]:11434"})),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // A server elsewhere on the network is fine, and becomes the default.
    let lan = json!({"profile": {
        "name": "Mac on the LAN",
        "kind": "openai-compatible",
        "url": "http://192.168.1.20:8080/v1",
        "model": "qwen"
    }});
    let (status, body) = phone.send("PUT", "/api/ai/profiles/lan", Some(lan)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["profiles"].as_array().map(Vec::len), Some(1), "{body}");
    let (_, status) = phone.send("GET", "/api/ai/status", None).await;
    assert_eq!(status["enabled"], true, "{status}");

    // The same file on a desktop engine still lists the loopback profiles.
    let (_, config) = desktop.send("GET", "/api/ai/config", None).await;
    assert_eq!(
        config["profiles"].as_array().map(Vec::len),
        Some(2),
        "{config}"
    );
}

/// No hledger to run (the iOS app), or no scratch copy of the books (an
/// absolute include): balance and register promises are still checked,
/// natively, and a broken one still blocks approval. So are hledger's
/// checks.
#[tokio::test]
async fn without_scratch_trees_promises_are_checked_natively() {
    let kept = json!([
        {"kind": "balance_unchanged", "query": ["liabilities"], "monthly": true},
        {"kind": "balance_unchanged", "query": ["expenses"], "depth": 1},
        {"kind": "register_unchanged", "query": ["assets"]}
    ]);
    let broken = json!([{"kind": "balance_unchanged", "query": ["expenses:apple"]}]);
    for (invariants, approvable) in [(kept, true), (broken, false)] {
        let tree = Tree::scripted(&[split_proposal(invariants), json!({"text": "ok"})]);
        let data = tree.dir.path().join("books/data.journal");
        tree.write("books/data.journal", APPLE);
        tree.books(&format!("include {}\n", data.display()));
        tree.send("PUT", "/api/ai/profiles/local", Some(local_profile()))
            .await;
        let session = tree.open_session().await;
        tree.ask(&session, "split").await;
        let detail = tree.proposal(&session, "p1").await;
        assert_eq!(detail["approvable"], approvable, "{detail}");
        let checks = detail["checks"].as_array().unwrap();
        let hledger = checks
            .iter()
            .find(|c| c["name"] == "hledger check")
            .expect("the hledger check row");
        assert_eq!(hledger["ok"], true, "answered natively: {hledger}");
        let declared: Vec<&Value> = checks.iter().filter(|c| c["declared"] == true).collect();
        if approvable {
            assert_eq!(declared.len(), 3, "{detail}");
            assert!(declared.iter().all(|c| c["ok"] == true), "{detail}");
        } else {
            let detail = declared[0]["detail"].as_str().unwrap();
            assert!(
                detail.contains("expenses:apple") && detail.contains("30.21"),
                "{detail}"
            );
        }
    }
}

// ---------------------------------------------------------------------------
// New import files: a fetcher recipe and its rules, created on approval only.
// Invented API, invented data.
// ---------------------------------------------------------------------------

const RECIPE: &str = "\
# Payouts from an invented API.
--url=https://api.example.test/v1/payouts
--auth=example
--param=since=${since:unix}
--records=data
--date=arrival
--id=id
--columns=date,id,amt=minor(amount, currency),cur=upper(currency)
";

const RULES: &str = "\
skip 1
fields date, id, amt, cur
date-format %Y-%m-%d
description Example | Payout
account1 assets:bank:checking
amount1 %amt %cur
account2 assets:example
amount2 -%amt %cur
";

const SAMPLE: &str = "date,id,amt,cur\n2026-03-02,po_1,120.00,USD\n";

fn import_files(files: Value) -> Value {
    json!({"calls": [{"name": "propose_import_files", "arguments": {
        "title": "Import example payouts",
        "rationale": "asked for an API import",
        "files": files,
        "sample_csv": SAMPLE
    }}]})
}

fn pair(rules: &str) -> Value {
    json!([
        {"path": "imports/payouts.largs", "content": RECIPE},
        {"path": "imports/payouts.rules", "content": rules}
    ])
}

impl Tree {
    /// Ask once with the scripted turns; the tool results.
    async fn propose_files(&self) -> (String, Vec<Value>) {
        self.send("PUT", "/api/ai/profiles/local", Some(local_profile()))
            .await;
        let session = self.open_session().await;
        let events = self.ask(&session, "set up the payouts import").await;
        (session, events)
    }
}

#[tokio::test]
async fn new_import_files_are_staged_created_on_approval_and_undone() {
    let tree = Tree::scripted(&[import_files(pair(RULES)), json!({"text": "proposed"})]);
    let (session, events) = tree.propose_files().await;
    let staged = events
        .iter()
        .find(|e| e["type"] == "proposal")
        .unwrap_or_else(|| panic!("a proposal: {events:#?}"));
    assert_eq!(staged["approvable"], true, "{events:#?}");
    assert!(
        tree.read("books/imports/payouts.largs").is_none(),
        "staging writes nothing"
    );

    let detail = tree.proposal(&session, "p1").await;
    assert_eq!(detail["kind"], "files", "{detail}");
    let diff = detail["files"][1]["diff"].as_str().unwrap();
    assert!(
        diff.contains("+amount2 -%amt %cur"),
        "the whole new file: {diff}"
    );
    let checks = detail["checks"].as_array().unwrap();
    let named = |part: &str| {
        checks
            .iter()
            .find(|c| c["name"].as_str().unwrap().contains(part))
            .unwrap_or_else(|| panic!("no check {part:?}: {detail}"))
    };
    assert_eq!(named("loads as a fetcher recipe (4 columns)")["ok"], true);
    assert_eq!(named("needs the login \"example\"")["note"], true);
    if ledgeline_core::hledger::Hledger::resolve(
        std::env::var_os("LEDGELINE_HLEDGER").map(std::path::PathBuf::from),
    )
    .is_ok()
    {
        assert_eq!(named("makes 1 entry from the sample")["ok"], true);
        assert!(
            named("What imports/payouts.rules makes")["detail"]
                .as_str()
                .unwrap()
                .contains("assets:bank:checking"),
            "{detail}"
        );
    }

    let (status, body) = tree
        .send(
            "POST",
            &format!("/api/ai/sessions/{session}/proposals/p1/approve"),
            Some(json!({})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["applied"], true, "{body}");
    assert_eq!(
        tree.read("books/imports/payouts.largs").as_deref(),
        Some(RECIPE)
    );
    assert_eq!(
        tree.read("books/imports/payouts.rules").as_deref(),
        Some(RULES)
    );

    let (_, history) = tree.send("GET", "/api/ai/changesets", None).await;
    let id = history["changesets"][0]["id"].as_str().unwrap().to_string();
    let (status, body) = tree
        .send("POST", &format!("/api/ai/changesets/{id}/undo"), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(tree.read("books/imports/payouts.largs").is_none());
    assert!(tree.read("books/imports/payouts.rules").is_none());
}

/// One refused call: the message the model got back, and nothing staged.
async fn refused(files: Value) -> String {
    let tree = Tree::scripted(&[import_files(files), json!({"text": "ok"})]);
    tree.write("books/existing.rules", "fields date\n");
    let (_, events) = tree.propose_files().await;
    assert!(
        !events.iter().any(|e| e["type"] == "proposal"),
        "{events:#?}"
    );
    let result = results(&events)[0];
    assert_eq!(result["ok"], false, "{result}");
    assert!(
        tree.read("books/imports/payouts.largs").is_none(),
        "nothing written"
    );
    result["sent"].as_str().unwrap().to_string()
}

#[tokio::test]
async fn a_rules_file_with_a_command_source_is_refused() {
    let sent = refused(pair(&format!(
        "source | ledgeline-fetcher @payouts.largs\n{RULES}"
    )))
    .await;
    assert!(
        sent.contains("line 1") && sent.contains("command hledger runs"),
        "{sent}"
    );
}

#[tokio::test]
async fn a_recipe_that_does_not_load_is_refused() {
    let sent = refused(json!([{"path": "imports/payouts.largs",
        "content": format!("{RECIPE}--frobnicate=yes\n")}]))
    .await;
    assert!(
        sent.contains("doesn't load") && sent.contains("unknown flag --frobnicate"),
        "{sent}"
    );
    let sent = refused(json!([{"path": "imports/payouts.largs",
        "content": format!("@../../outside.largs\n{RECIPE}")}]))
    .await;
    assert!(
        sent.contains("only name files inside the books folder"),
        "{sent}"
    );
}

#[tokio::test]
async fn only_new_files_inside_the_folder_are_proposed() {
    for (path, why) in [
        ("existing.rules", "already exists"),
        ("../payouts.rules", "inside the books folder"),
        ("/tmp/payouts.rules", "relative to the books folder"),
        (".config/payouts.rules", "hidden"),
        ("main.journal", "only .largs recipes and .rules"),
    ] {
        let sent = refused(json!([{"path": path, "content": RULES}])).await;
        assert!(sent.contains(why), "{path}: {sent}");
    }
}

#[tokio::test]
async fn rules_that_write_amounts_without_a_commodity_are_refused() {
    if ledgeline_core::hledger::Hledger::resolve(
        std::env::var_os("LEDGELINE_HLEDGER").map(std::path::PathBuf::from),
    )
    .is_err()
    {
        return; // the check needs hledger
    }
    let sent = refused(json!([{"path": "imports/payouts.rules",
        "content": RULES.replace("amount2 -%amt %cur", "amount2 -%amt")}]))
    .await;
    assert!(sent.contains("with no commodity"), "{sent}");
}

#[tokio::test]
async fn the_read_tier_cannot_propose_import_files() {
    let tree = Tree::scripted(&[import_files(pair(RULES)), json!({"text": "ok"})]);
    let mut read = local_profile();
    read["profile"]["access"] = json!("read");
    tree.send("PUT", "/api/ai/profiles/local", Some(read)).await;
    let session = tree.open_session().await;
    let events = tree.ask(&session, "set up the import").await;
    assert_eq!(results(&events)[0]["ok"], false);
    assert!(!events.iter().any(|e| e["type"] == "proposal"));
}

/// A bundled recipe pair, as the docs tell the assistant to adapt it: the
/// shared file it includes comes along, and the rules lose their command
/// `source` line.
#[tokio::test]
async fn a_bundled_recipe_pair_is_accepted_once_its_source_line_is_gone() {
    let bundled =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../ledgeline-sync/recipes/stripe");
    let read = |name: &str| std::fs::read_to_string(bundled.join(name)).expect(name);
    let rules: String = read("stripe-payouts.rules")
        .lines()
        .filter(|line| !line.starts_with("source "))
        .map(|line| format!("{line}\n"))
        .collect();
    let tree = Tree::scripted(&[
        json!({"calls": [{"name": "propose_import_files", "arguments": {
            "title": "Import Stripe payouts",
            "files": [
                {"path": "imports/stripe.largs", "content": read("stripe.largs")},
                {"path": "imports/stripe-payouts.largs", "content": read("stripe-payouts.largs")},
                {"path": "imports/stripe-payouts.rules", "content": rules}
            ]
        }}]}),
        json!({"text": "proposed"}),
    ]);
    let (session, events) = tree.propose_files().await;
    assert_eq!(results(&events)[0]["ok"], true, "{events:#?}");
    let detail = tree.proposal(&session, "p1").await;
    assert_eq!(detail["approvable"], true, "{detail}");
    assert_eq!(detail["files"].as_array().unwrap().len(), 3, "{detail}");
}
