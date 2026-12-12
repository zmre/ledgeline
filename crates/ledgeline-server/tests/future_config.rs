//! Settings over configuration written by a NEWER build: every GET the
//! Settings screen makes still answers, and none of them is a `500`.
//!
//! The files are generated here rather than kept under `fixtures/`, because
//! `ledgeline.toml` is git-ignored there. Every value is invented.

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt;
use ledgeline::{AppDirs, AppState, router_with_state};
use tempfile::TempDir;
use tower::ServiceExt;

const JOURNAL: &str = "\
account assets:bank   ; type: C
account equity:opening  ; type: E

2026-01-01 opening
    assets:bank  $100
    equity:opening
";

/// `ui-prefs.toml` from the future: unknown keys and tables, a theme and a
/// choice this build does not know, a known key with the wrong type.
const UI_PREFS: &str = "\
theme = \"aurora-2031\"
checkForUpdates = \"weekly\"
uiScale = \"large\"
matchWindow = [1, 2]
autoSortJournal = \"sometimes\"
hologramMode = true

[futureFeature]
enabled = true
nested = { deep = \"value\" }

[columns]
date = \"yes\"
sparkline = true
";

/// `prefs.toml` with keys from the future beside the one this build owns.
const PREFS: &str = "\
someFutureSetting = \"on\"
[futureTable]
x = 1
";

/// The books' own `ledgeline.toml`: future keys in every table the app reads,
/// a wrong type in each, and a table it has never heard of.
const LEDGER_TOML: &str = "\
title = \"Future books\"

[ui]
theme = \"aurora-2031\"
uiScale = { big = true }
futureUiKey = 1

[sync]
schedule = \"hourly-ish\"
futureSyncKey = true
links = \"not a table\"

[books]
basis = \"quantum\"
closedThrough = 20260101
futureBooksKey = [1]

[time]
rounding = \"whenever\"
futureTimeKey = {}

[ai]
enabled = \"maybe\"
profile = 7
futureAiKey = \"x\"

[holograms]
enabled = true
";

struct Tree {
    _dir: TempDir,
    state: AppState,
}

impl Tree {
    fn new() -> Self {
        let dir = TempDir::new().expect("temp dir");
        let books = dir.path().join("books");
        std::fs::create_dir_all(&books).expect("books dir");
        std::fs::write(books.join("main.journal"), JOURNAL).expect("journal");
        std::fs::write(books.join("ledgeline.toml"), LEDGER_TOML).expect("ledgeline.toml");
        let mut dirs = AppDirs::under(dir.path().join("app"));
        dirs.hledger_bin = std::env::var_os("LEDGELINE_HLEDGER").map(std::path::PathBuf::from);
        dirs.create_all().expect("app dirs");
        let config = dir.path().join("app/config");
        std::fs::write(config.join("ui-prefs.toml"), UI_PREFS).expect("ui-prefs.toml");
        std::fs::write(config.join("prefs.toml"), PREFS).expect("prefs.toml");
        let state = AppState::from_journal_path(books.join("main.journal"))
            .expect("journal opens")
            .with_app_dirs(dirs);
        Self { _dir: dir, state }
    }

    async fn get(&self, uri: &str) -> (StatusCode, String) {
        let request = Request::builder()
            .uri(uri)
            .header(header::ACCEPT, "application/json")
            .body(Body::empty())
            .expect("request builds");
        let response = router_with_state(self.state.clone())
            .oneshot(request)
            .await
            .expect("router responds");
        let status = response.status();
        let body = response
            .into_body()
            .collect()
            .await
            .expect("body collects")
            .to_bytes();
        (status, String::from_utf8_lossy(&body).into_owned())
    }
}

/// The GETs the Settings tabs make on open.
const SETTINGS_GETS: &[&str] = &[
    "/api/ui-prefs",
    "/api/prefs",
    "/api/app",
    "/api/accounts",
    "/api/aliases",
    "/api/hledger-conf",
    "/api/auto-rules",
    "/api/projections",
    "/api/prices/status",
    "/api/sync/status",
    "/api/ai/status",
    "/api/ai/config",
    "/api/ai/recipes",
    "/api/accrual",
    "/api/update",
];

#[tokio::test]
async fn every_settings_get_answers_over_a_future_config() {
    let tree = Tree::new();
    let mut failures = Vec::new();
    for uri in SETTINGS_GETS {
        let (status, body) = tree.get(uri).await;
        // A 409 is a refusal the panel shows (the assistant switched off by
        // an unusable `[ai] enabled`); a 404/405 would mean the list is stale.
        if status.is_server_error()
            || status == StatusCode::NOT_FOUND
            || status == StatusCode::METHOD_NOT_ALLOWED
        {
            failures.push(format!("GET {uri} -> {status}: {body}"));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

#[tokio::test]
async fn ui_prefs_fall_back_per_key_and_report_issues() {
    let tree = Tree::new();
    let (status, body) = tree.get("/api/ui-prefs").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let answer: serde_json::Value = serde_json::from_str(&body).expect("JSON");
    assert_eq!(answer["prefs"]["theme"], "default", "{answer}");
    assert_eq!(answer["prefs"]["uiScale"], 100, "{answer}");
    assert!(
        answer["prefs"].get("hologramMode").is_none(),
        "unknown keys are not passed on: {answer}"
    );
    let issues = answer["issues"].as_array().expect("issues list");
    assert!(!issues.is_empty(), "the unusable values are reported");
}
