//! The editor's routes, driven in-process over a scratch copy of the
//! `books` fixture (its own harness, so `tests.rs` stays as it is).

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

use super::super::folder::Target;
use super::super::mbr::MbrGate;
use super::super::{AppState, router_with_gate};

const TOKEN: &str = "reporter-editor-test-token";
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

struct Harness {
    _dir: tempfile::TempDir,
    root: PathBuf,
    router: Router,
    state: AppState,
}

fn harness() -> Harness {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().join("books");
    copy_dir(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/books"),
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
        _dir: dir,
        router,
        state,
    }
}

async fn call(
    router: &Router,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, format!("127.0.0.1:{PORT}"))
        .header(header::AUTHORIZATION, format!("Bearer {TOKEN}"));
    let request = match body {
        Some(body) => {
            builder = builder.header(header::CONTENT_TYPE, "application/json");
            builder.body(Body::from(body.to_string())).expect("request")
        }
        None => builder.body(Body::empty()).expect("request"),
    };
    let response = router.clone().oneshot(request).await.expect("response");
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

async fn source_of(h: &Harness, path: &str) -> Value {
    let (status, body) = call(
        &h.router,
        "GET",
        &format!("/api/editor/report?path={path}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body
}

#[tokio::test(flavor = "multi_thread")]
async fn saving_a_block_is_revision_checked_and_cleans_up_its_args_file() {
    let h = harness();
    let report = source_of(&h, "reports/money.md").await;
    let block = &report["blocks"][1];
    assert!(
        block["body"]
            .as_str()
            .unwrap()
            .contains("@../shared/spending.args")
    );
    let id = block["id"].as_str().unwrap();
    let save = |revision: &str| json!({"path": "reports/money.md", "id": id, "body": "bal expenses -M -T\n\nBar\n  stacked\n", "revision": revision});
    let (status, _) = call(&h.router, "PUT", "/api/editor/block", Some(save("stale"))).await;
    assert_eq!(status, StatusCode::CONFLICT);
    let (status, saved) = call(
        &h.router,
        "PUT",
        "/api/editor/block",
        Some(save(report["revision"].as_str().unwrap())),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    assert_eq!(saved["argsRemoved"], json!(["shared/spending.args"]));
    assert!(!h.root.join("shared/spending.args").exists());
    let text = std::fs::read_to_string(h.root.join("reports/money.md")).unwrap();
    assert!(text.contains("bal expenses -M -T\n\nBar\n  stacked\n```"));
    assert_ne!(saved["id"], json!(id));
}

#[tokio::test(flavor = "multi_thread")]
async fn add_move_and_delete() {
    let h = harness();
    let report = source_of(&h, "reports/health.md").await;
    let first = report["blocks"][0]["id"].as_str().unwrap().to_string();
    let (status, added) = call(
        &h.router,
        "POST",
        "/api/editor/block",
        Some(json!({"path": "reports/health.md", "after": first, "body": "bal fitness -W", "revision": report["revision"]})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{added}");
    let report = source_of(&h, "reports/health.md").await;
    // The dashboard got a section of its own for it.
    assert_eq!(report["blocks"][1]["body"], json!("bal fitness -W\n"));
    assert_eq!(report["sections"], json!(4));
    let new_id = added["id"].as_str().unwrap().to_string();
    let (status, moved) = call(
        &h.router,
        "POST",
        "/api/editor/block/move",
        Some(json!({"path": "reports/health.md", "id": new_id, "direction": "up", "revision": report["revision"]})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{moved}");
    let report = source_of(&h, "reports/health.md").await;
    assert_eq!(report["blocks"][0]["body"], json!("bal fitness -W\n"));
    let (status, _) = call(
        &h.router,
        "POST",
        "/api/editor/block/delete",
        Some(json!({"path": "reports/health.md", "id": new_id, "revision": report["revision"]})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let report = source_of(&h, "reports/health.md").await;
    assert_eq!(report["sections"], json!(3));
    assert_eq!(report["blocks"].as_array().unwrap().len(), 5);
}

#[tokio::test(flavor = "multi_thread")]
async fn new_reports_from_presets_the_gallery_and_duplicates() {
    let h = harness();
    let (status, options) = call(&h.router, "GET", "/api/editor/new", None).await;
    assert_eq!(status, StatusCode::OK, "{options}");
    assert_eq!(options["journal"], json!("all.journal"));
    assert!(
        options["starters"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["id"] == "money")
    );
    assert!(!options["trackers"].as_array().unwrap().is_empty());
    let (status, made) = call(
        &h.router,
        "POST",
        "/api/editor/new",
        Some(json!({"kind": "preset", "id": "kpi-row", "title": "Weekly numbers", "folder": "reports"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{made}");
    assert_eq!(made["path"], json!("reports/weekly-numbers.md"));
    let text = std::fs::read_to_string(h.root.join("reports/weekly-numbers.md")).unwrap();
    assert!(text.contains("journal: ../all.journal\n"), "{text}");
    assert!(text.contains("grid-template:"));
    let (status, made) = call(
        &h.router,
        "POST",
        "/api/editor/new",
        Some(json!({"kind": "gallery", "id": "spending", "folder": "reports"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{made}");
    let text = std::fs::read_to_string(h.root.join("reports/spending.md")).unwrap();
    assert!(text.contains("journal: ../all.journal\n"));
    let (status, copy) = call(
        &h.router,
        "POST",
        "/api/editor/duplicate",
        Some(json!({"path": "reports/health.md"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(copy["path"], json!("reports/health-copy.md"));
    let (status, _) = call(
        &h.router,
        "POST",
        "/api/editor/new",
        Some(json!({"kind": "preset", "id": "document", "folder": "../out"})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test(flavor = "multi_thread")]
async fn inspect_and_build_use_the_validator() {
    let h = harness();
    let (status, read) = call(
        &h.router,
        "POST",
        "/api/editor/inspect",
        Some(json!({"path": "reports/money.md", "body": "bal @../shared/spending.args -T\n\nBar\n  stacked\n"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(read["form"]["accounts"], json!(["expenses"]));
    assert_eq!(
        read["form"]["argsFiles"],
        json!(["../shared/spending.args"])
    );
    assert_eq!(read["displays"][0]["type"], json!("Bar"));
    let (_, built) = call(
        &h.router,
        "POST",
        "/api/editor/source",
        Some(json!({"form": {"command": "register", "budget": true}})),
    )
    .await;
    assert_eq!(built["source"], json!("reg --budget"));
    assert_eq!(
        built["error"],
        json!("`--budget` doesn't apply to `register`")
    );
    let (status, schema) = call(&h.router, "GET", "/api/editor/schema", None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(schema["kinds"].as_array().unwrap().len() >= 11);
}

#[tokio::test(flavor = "multi_thread")]
async fn previews_render_the_unsaved_body() {
    if std::env::var("LEDGELINE_HLEDGER").map_or(true, |v| v.is_empty()) {
        return;
    }
    let h = harness();
    let report = source_of(&h, "reports/health.md").await;
    let id = report["blocks"][0]["id"].as_str().unwrap();
    let (status, block) = call(
        &h.router,
        "POST",
        "/api/editor/preview",
        Some(json!({"path": "reports/health.md", "id": id, "body": "bal fitness:run -M -b 2026-09 -e 2026-12\n\nBar\n"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{block}");
    assert_eq!(block["error"], Value::Null, "{block}");
    assert!(block["svg"].as_str().unwrap().contains("<svg"));
    let (status, thumbs) = call(
        &h.router,
        "POST",
        "/api/editor/thumbnails",
        Some(json!({"path": "reports/health.md", "id": id, "body": "bal fitness:run -M -b 2026-09 -e 2026-12\n"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        thumbs["kinds"]
            .as_array()
            .unwrap()
            .iter()
            .any(|k| k["kind"] == "Bar" && k["svg"].is_string())
    );
    // The file is unchanged.
    assert_eq!(
        source_of(&h, "reports/health.md").await["text"],
        report["text"]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn pivots_offer_fields_and_the_books_tags() {
    let h = harness();
    let (status, pivots) = call(
        &h.router,
        "GET",
        "/api/editor/pivots?path=reports/health.md",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        pivots["fields"]
            .as_array()
            .unwrap()
            .contains(&json!("payee"))
    );
    assert!(
        pivots["tags"].as_array().unwrap().contains(&json!("type")),
        "{pivots}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn refreshing_snapshots_embeds_every_block() {
    if std::env::var("LEDGELINE_HLEDGER").map_or(true, |v| v.is_empty()) {
        return;
    }
    let h = harness();
    let (status, done) = call(
        &h.router,
        "POST",
        "/api/editor/snapshots",
        Some(json!({"path": "reports/health.md"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{done}");
    assert_eq!(done["changed"], json!(true));
    let text = std::fs::read_to_string(h.root.join("reports/health.md")).unwrap();
    assert_eq!(text.matches("<!-- ledgeline-report:begin").count(), 5);
    // A block saved now keeps a snapshot: its region is rewritten.
    let report = source_of(&h, "reports/health.md").await;
    let id = report["blocks"][0]["id"].as_str().unwrap();
    let (status, saved) = call(
        &h.router,
        "PUT",
        "/api/editor/block",
        Some(json!({"path": "reports/health.md", "id": id, "body": "bal fitness:run -M -b 2026-10 -e 2026-12\n\nValue\n", "revision": report["revision"]})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    assert_eq!(saved["snapshot"], Value::Null, "{saved}");
    let text = std::fs::read_to_string(h.root.join("reports/health.md")).unwrap();
    let new_id = saved["id"].as_str().unwrap();
    assert!(text.contains(&format!("<!-- ledgeline-report:begin {new_id} -->")));
    assert!(!text.contains(&format!("begin {id} -->")));
    assert_eq!(text.matches("<!-- ledgeline-report:begin").count(), 5);
}

// Plan 58 D1: a write the editor makes reaches the page at once: MBR is
// brought up to date and `changed` goes out from the route itself, not only
// when the watcher (not running here) settles a burst.
#[tokio::test(flavor = "multi_thread")]
async fn an_editor_write_announces_itself() {
    let h = harness();
    let mut changes = h.state.folder().expect("open").subscribe();
    let report = source_of(&h, "reports/health.md").await;
    let (status, added) = call(
        &h.router,
        "POST",
        "/api/editor/block",
        Some(json!({"path": "reports/health.md", "body": "bal fitness -W", "revision": report["revision"]})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{added}");
    let changed = changes.try_recv().expect("a change event, sent by the route");
    assert_eq!(changed.paths, vec!["reports/health.md".to_string()]);
    // MBR serves the new text already: the page has the new fence.
    let (status, source) = call(&h.router, "GET", "/api/editor/report?path=reports/health.md", None).await;
    assert_eq!(status, StatusCode::OK);
    let fences = source["blocks"].as_array().map_or(0, Vec::len);
    let page = page_html(&h, "/reports/health/").await;
    assert_eq!(
        page.matches("data-mbr-claimed=\"ledgeline-report\"").count(),
        fences,
        "MBR's page has every block"
    );
}

/// An MBR page, as the frame asks for it (with the token).
async fn page_html(h: &Harness, uri: &str) -> String {
    let request = Request::builder()
        .uri(uri)
        .header(header::HOST, format!("127.0.0.1:{PORT}"))
        .header(header::AUTHORIZATION, format!("Bearer {TOKEN}"))
        .body(Body::empty())
        .expect("request");
    let response = h.router.clone().oneshot(request).await.expect("response");
    let bytes = response.into_body().collect().await.expect("body").to_bytes();
    String::from_utf8_lossy(&bytes).into_owned()
}
