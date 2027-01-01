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
async fn saving_a_block_is_revision_checked_and_reports_its_unused_args_file() {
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
    // Reported, never deleted by the save.
    assert_eq!(saved["unused"], json!(["shared/spending.args"]));
    assert!(h.root.join("shared/spending.args").exists());
    let text = std::fs::read_to_string(h.root.join("reports/money.md")).unwrap();
    assert!(text.contains("bal expenses -M -T\n\nBar\n  stacked\n```"));
    assert_ne!(saved["id"], json!(id));
    // The notice's Delete: refused for anything but an args file, then done.
    for bad in ["reports/money.md", "../outside.args"] {
        let (status, _) = call(
            &h.router,
            "POST",
            "/api/editor/args/delete",
            Some(json!({"path": bad})),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}");
    }
    let (status, removed) = call(
        &h.router,
        "POST",
        "/api/editor/args/delete",
        Some(json!({"path": "shared/spending.args"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{removed}");
    assert_eq!(removed["removed"], json!("shared/spending.args"));
    assert!(!h.root.join("shared/spending.args").exists());
    // Gone now: a second Delete says so.
    let (status, _) = call(
        &h.router,
        "POST",
        "/api/editor/args/delete",
        Some(json!({"path": "shared/spending.args"})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
}

#[tokio::test(flavor = "multi_thread")]
async fn deleting_args_a_report_still_names_is_refused() {
    let h = harness();
    let (status, body) = call(
        &h.router,
        "POST",
        "/api/editor/args/delete",
        Some(json!({"path": "shared/spending.args"})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(h.root.join("shared/spending.args").exists());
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
    let mut changes = h.state.folder().expect("open").subscribe();
    let (status, copy) = call(
        &h.router,
        "POST",
        "/api/editor/duplicate",
        Some(json!({"path": "reports/health.md"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(copy["path"], json!("reports/health-copy.md"));
    // Announced at once, as a new report is.
    assert_eq!(
        changes.try_recv().expect("announced").paths,
        ["reports/health-copy.md"]
    );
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
async fn ready_made_blocks_fit_the_reports_books() {
    let h = harness();
    write_file(
        &h,
        "spend.journal",
        "account expenses:food  ; original: Groceries\n\n\
         2026-01-01 Shop  ; trip:rome, reconciled:2026-01-31\n    expenses:food  $3\n    assets:cash\n",
    );
    write_file(
        &h,
        "spend.md",
        "---\ntype: report\njournal: spend.journal\n---\n\n```ledgeline-report\nbal\n```\n",
    );
    let get = |uri: &'static str| {
        let router = h.router.clone();
        async move { call(&router, "GET", uri, None).await }
    };
    let (status, ready) = get("/api/editor/ready?path=spend.md").await;
    assert_eq!(status, StatusCode::OK, "{ready}");
    let ids: Vec<&str> = ready["blocks"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|b| b["id"].as_str())
        .collect();
    assert_eq!(
        ids,
        [
            "top-payees",
            "top-categories",
            "biggest-transactions",
            "spending-by-tag"
        ]
    );
    assert_eq!(ready["tags"].as_array().unwrap().len(), 1, "{ready}");
    assert_eq!(ready["tags"][0]["name"], "trip");
    // The builder's own list leaves the app's tags out too.
    let (_, pivots) = get("/api/editor/pivots?path=spend.md").await;
    assert_eq!(pivots["tags"], json!(["trip"]));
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

// A write the editor makes reaches the page at once: MBR is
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
    let changed = changes
        .try_recv()
        .expect("a change event, sent by the route");
    assert_eq!(changed.paths, vec!["reports/health.md".to_string()]);
    // MBR serves the new text already: the page has the new fence.
    let (status, source) = call(
        &h.router,
        "GET",
        "/api/editor/report?path=reports/health.md",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let fences = source["blocks"].as_array().map_or(0, Vec::len);
    let page = page_html(&h, "/reports/health/").await;
    assert_eq!(
        page.matches("data-mbr-claimed=\"ledgeline-report\"")
            .count(),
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
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes();
    String::from_utf8_lossy(&bytes).into_owned()
}

// ---- authoring ----------------------------------------------------------------

fn write_file(h: &Harness, path: &str, text: &str) {
    let file = h.root.join(path);
    std::fs::create_dir_all(file.parent().expect("parent")).expect("mkdir");
    std::fs::write(file, text).expect("write");
}

#[tokio::test(flavor = "multi_thread")]
async fn journals_are_offered_and_written_relative_to_the_report() {
    let h = harness();
    let (status, list) = call(
        &h.router,
        "GET",
        "/api/editor/journals?path=reports/health.md",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(list["main"], json!(["all.journal"]));
    assert!(
        list["journals"]
            .as_array()
            .unwrap()
            .contains(&json!("all.journal"))
    );
    assert_eq!(list["entries"], json!([]));
    let report = source_of(&h, "reports/health.md").await;
    let (status, saved) = call(
        &h.router,
        "PUT",
        "/api/editor/journals",
        Some(json!({"path": "reports/health.md", "journals": ["all.journal", "habits.timedot"], "revision": report["revision"]})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    let text = std::fs::read_to_string(h.root.join("reports/health.md")).unwrap();
    assert!(
        text.contains("journal: [../all.journal, ../habits.timedot]\n"),
        "{text}"
    );
    // Not a journal of this folder: refused, nothing written.
    let report = source_of(&h, "reports/health.md").await;
    for bad in ["../outside.journal", "reports/money.md", "missing.journal"] {
        let (status, _) = call(
            &h.router,
            "PUT",
            "/api/editor/journals",
            Some(json!({"path": "reports/health.md", "journals": [bad], "revision": report["revision"]})),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}");
    }
    assert_eq!(
        std::fs::read_to_string(h.root.join("reports/health.md")).unwrap(),
        text
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_root_based_journal_is_flagged_and_made_relative() {
    let h = harness();
    write_file(
        &h,
        "reports/deep/r.md",
        "---\ntype: report\njournal: /all.journal\n---\n\n```ledgeline-report\nbal\n```\n",
    );
    let (status, info) = call(&h.router, "GET", "/api/report?path=reports/deep/r.md", None).await;
    assert_eq!(status, StatusCode::OK, "{info}");
    assert_eq!(info["rootJournals"], json!(["/all.journal"]));
    let report = source_of(&h, "reports/deep/r.md").await;
    let (status, saved) = call(
        &h.router,
        "POST",
        "/api/editor/journals/relative",
        Some(json!({"path": "reports/deep/r.md", "revision": report["revision"]})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    let text = std::fs::read_to_string(h.root.join("reports/deep/r.md")).unwrap();
    assert!(text.contains("journal: ../../all.journal\n"), "{text}");
    let (_, info) = call(&h.router, "GET", "/api/report?path=reports/deep/r.md", None).await;
    assert_eq!(info["rootJournals"], json!([]));
}

// No journal is a state, not a wall of errors.
#[tokio::test(flavor = "multi_thread")]
async fn a_report_without_a_journal_says_so_once() {
    let h = harness();
    // In this order: opening the folder reads its journals in the background,
    // and without `ledgeline.toml` that lists and caches them. `other.journal`
    // has to be there by then, or the folder seems to have only one.
    write_file(&h, "other.journal", "");
    std::fs::remove_file(h.root.join("ledgeline.toml")).expect("rm");
    write_file(
        &h,
        "reports/none.md",
        "---\ntype: report\n---\n\n```ledgeline-report\nbal\n```\n\n```ledgeline-report\nreg\n```\n",
    );
    let (status, info) = call(&h.router, "GET", "/api/report?path=reports/none.md", None).await;
    assert_eq!(status, StatusCode::OK, "{info}");
    assert_eq!(info["noJournal"], json!(true));
    assert_eq!(info["problems"], json!([]), "no list of every journal");
    let (status, rendered) = call(
        &h.router,
        "POST",
        "/api/blocks/render-all",
        Some(json!({"path": "reports/none.md"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{rendered}");
    assert_eq!(rendered["problems"], json!([]));
    for block in rendered["blocks"].as_array().unwrap() {
        assert_eq!(block["needs"], json!("journal"));
        assert!(
            !block["error"].as_str().unwrap().contains("all.journal"),
            "{block}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn rename_moves_the_report_and_keeps_its_journal() {
    let h = harness();
    let mut changes = h.state.folder().expect("open").subscribe();
    let report = source_of(&h, "reports/money.md").await;
    let (status, moved) = call(
        &h.router,
        "POST",
        "/api/editor/rename",
        Some(json!({"path": "reports/money.md", "to": "archive/2026/autumn.md", "revision": report["revision"]})),
    )
    .await;
    // money.md reads @../shared/spending.args: the move rewrites it (and
    // the journal) so both still name the same files.
    assert_eq!(status, StatusCode::OK, "{moved}");
    let text = std::fs::read_to_string(h.root.join("archive/2026/autumn.md")).unwrap();
    assert!(
        text.contains("bal @../../shared/spending.args -T\n"),
        "{text}"
    );
    assert!(text.contains("journal: ../../all.journal\n"), "{text}");
    let rewritten = moved["rewritten"].as_array().expect("rewritten");
    assert!(
        rewritten
            .iter()
            .any(|r| r.as_str().is_some_and(|r| r.contains("spending.args"))),
        "{moved}"
    );
    let (status, source) = call(
        &h.router,
        "GET",
        "/api/editor/report?path=archive/2026/autumn.md",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{source}");
    // The moved report's revision is the one the answer gave.
    assert_eq!(source["revision"], moved["revision"], "{source}");
    let report = source_of(&h, "reports/health.md").await;
    let (status, moved) = call(
        &h.router,
        "POST",
        "/api/editor/rename",
        Some(json!({"path": "reports/health.md", "to": "archive/2026/health.md", "revision": report["revision"]})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{moved}");
    assert_eq!(moved["path"], json!("archive/2026/health.md"));
    assert!(!h.root.join("reports/health.md").exists());
    assert!(h.root.join("archive/2026/health.md").exists());
    let mut announced = Vec::new();
    while let Ok(changed) = changes.try_recv() {
        announced.extend(changed.paths);
    }
    assert!(
        announced.contains(&"reports/health.md".to_string()),
        "{announced:?}"
    );
    assert!(
        announced.contains(&"archive/2026/health.md".to_string()),
        "{announced:?}"
    );
    // A stale revision moves nothing.
    let (status, _) = call(
        &h.router,
        "POST",
        "/api/editor/rename",
        Some(json!({"path": "archive/2026/health.md", "to": "x.md", "revision": "stale"})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
}

#[tokio::test(flavor = "multi_thread")]
async fn folders_books_and_new_reports_with_chosen_journals() {
    let h = harness();
    write_file(&h, "node_modules/x/a.md", "x");
    let (status, folders) = call(&h.router, "GET", "/api/editor/folders", None).await;
    assert_eq!(status, StatusCode::OK, "{folders}");
    assert_eq!(folders["folders"], json!(["", "reports", "shared"]));
    let (status, books) = call(
        &h.router,
        "GET",
        "/api/editor/books?path=reports/money.md",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{books}");
    let accounts = books["accounts"].as_array().unwrap();
    assert!(accounts.iter().any(|a| a["name"] == "expenses"), "{books}");
    assert!(
        !books["commodities"].as_array().unwrap().is_empty(),
        "{books}"
    );
    assert!(!books["trackers"].as_array().unwrap().is_empty(), "{books}");
    let (status, made) = call(
        &h.router,
        "POST",
        "/api/editor/new",
        Some(json!({"kind": "preset", "id": "document", "title": "Quarter", "folder": "reports/q4", "journals": ["all.journal", "habits.timedot"], "name": "the-quarter"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{made}");
    assert_eq!(made["path"], json!("reports/q4/the-quarter.md"));
    let text = std::fs::read_to_string(h.root.join("reports/q4/the-quarter.md")).unwrap();
    assert!(
        text.contains("journal: [../../all.journal, ../../habits.timedot]\n"),
        "{text}"
    );
    // No journals ticked: none written (the folder's fallbacks apply).
    let (_, made) = call(
        &h.router,
        "POST",
        "/api/editor/new",
        Some(json!({"kind": "preset", "id": "document", "title": "Bare", "folder": "reports", "journals": []})),
    )
    .await;
    let text = std::fs::read_to_string(h.root.join(made["path"].as_str().unwrap())).unwrap();
    assert!(!text.contains("journal:"), "{text}");
}

#[tokio::test(flavor = "multi_thread")]
async fn entries_run_print_for_hledger_blocks_only() {
    let h = harness();
    write_file(
        &h,
        "reports/e.md",
        "---\ntype: report\njournal: ../all.journal\n---\n\n```ledgeline-report\naging receivable\n```\n\n```ledgeline-report\nbal expenses -M -b 2026-09 -e 2026-12\n```\n",
    );
    let report = source_of(&h, "reports/e.md").await;
    let native = report["blocks"][0]["id"].clone();
    let (status, answer) = call(
        &h.router,
        "POST",
        "/api/blocks/entries",
        Some(json!({"path": "reports/e.md", "id": native})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
    assert!(
        answer["error"]
            .as_str()
            .unwrap()
            .contains("computed by Reporter")
    );
    if std::env::var("LEDGELINE_HLEDGER").map_or(true, |v| v.is_empty()) {
        eprintln!("skipped the hledger half: LEDGELINE_HLEDGER is not set");
        return;
    }
    let id = report["blocks"][1]["id"].clone();
    let (status, answer) = call(
        &h.router,
        "POST",
        "/api/blocks/entries",
        Some(json!({"path": "reports/e.md", "id": id})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(
        answer["source"],
        json!("print --begin=2026-09 --end=2026-12 expenses")
    );
    assert!(
        !answer["grid"]["rows"].as_array().unwrap().is_empty(),
        "{answer}"
    );
}

// What the guided builder's Commodity step writes passes the
// validator (one commodity: `cur:` with the symbol regex-escaped; convert: -X).
#[tokio::test(flavor = "multi_thread")]
async fn the_builders_commodity_terms_validate() {
    let h = harness();
    let (status, built) = call(
        &h.router,
        "POST",
        "/api/editor/source",
        Some(json!({"form": {"command": "balance", "accounts": ["expenses"], "filters": ["cur:\\$"], "interval": "monthly"}})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{built}");
    assert_eq!(built["error"], Value::Null, "{built}");
    assert!(
        built["source"].as_str().unwrap().contains("cur:"),
        "{built}"
    );
    let (_, built) = call(
        &h.router,
        "POST",
        "/api/editor/source",
        Some(json!({"form": {"command": "balance", "accounts": ["expenses"], "valuation": "exchange", "valuationArg": "EUR"}})),
    )
    .await;
    assert_eq!(built["error"], Value::Null, "{built}");
    assert!(built["source"].as_str().unwrap().contains("EUR"), "{built}");
}

// `snapshots: auto` writes after the data changes, once per
// window, only when the results changed, and never for other modes.
#[cfg(feature = "server")]
#[tokio::test(flavor = "multi_thread")]
async fn auto_snapshots_follow_the_data() {
    use super::super::auto_snapshots::{AUTO_INTERVAL, Decision, affected, after_change};
    use ledgeline_core::vault::VaultPath;
    let h = harness();
    // A native command, so no hledger is needed.
    let block = "```ledgeline-report\nbalances receivable --by customer\n```\n";
    write_file(
        &h,
        "reports/auto.md",
        &format!(
            "---\ntype: report\ntitle: Auto\njournal: ../all.journal\nsnapshots: auto\n---\n\n{block}"
        ),
    );
    write_file(
        &h,
        "reports/manual.md",
        &format!(
            "---\ntype: report\ntitle: Manual\njournal: ../all.journal\nsnapshots: on-save\n---\n\n{block}"
        ),
    );
    let folder = h.state.folder().expect("open");
    let journal = h.root.join("money.journal");
    let unrelated = h.root.join("notes.txt");
    assert_eq!(
        affected(&folder, std::slice::from_ref(&journal), None),
        [VaultPath::new("reports/auto.md").unwrap()]
    );
    // The pref makes reports that don't say auto too; `on-save` still isn't.
    let with_pref = affected(&folder, std::slice::from_ref(&journal), Some("auto"));
    assert!(
        with_pref.contains(&VaultPath::new("reports/health.md").unwrap()),
        "{with_pref:?}"
    );
    assert!(!with_pref.contains(&VaultPath::new("reports/manual.md").unwrap()));
    // A file no report reads, or a report's own markdown, changes nothing.
    assert!(affected(&folder, &[unrelated], None).is_empty());
    assert!(affected(&folder, &[h.root.join("reports/health.md")], None).is_empty());

    let ctx = h.state.auto_context();
    let runtime = tokio::runtime::Handle::current();
    after_change(&runtime, &folder, &ctx, std::slice::from_ref(&journal));
    let path = h.root.join("reports/auto.md");
    let mut text = String::new();
    for _ in 0..100 {
        text = std::fs::read_to_string(&path).unwrap();
        if text.contains("ledgeline-report:begin") {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(text.contains("ledgeline-report:begin"), "{text}");
    assert!(
        !std::fs::read_to_string(h.root.join("reports/manual.md"))
            .unwrap()
            .contains("ledgeline-report:begin")
    );
    // Wait for the write to be released, then: inside the window, the next
    // change is queued for its end, not written now. Waiting with `claim` would
    // count as a change during the write, which queues another.
    let auto = VaultPath::new("reports/auto.md").unwrap();
    for _ in 0..100 {
        if !folder.auto_snapshots().is_busy(&auto) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let decision = folder
        .auto_snapshots()
        .claim(&auto, std::time::Instant::now(), AUTO_INTERVAL);
    assert!(matches!(decision, Decision::Later(_)), "{decision:?}");
    folder.auto_snapshots().release(&auto, None);
}

// Review fix 7: the watch set holds the real folder of every source that
// really lives outside the books (a symlinked journal's target, and what it
// includes), and a change reported at the target reaches the reports that
// read it through the link.
#[cfg(all(unix, feature = "server"))]
#[tokio::test(flavor = "multi_thread")]
async fn linked_and_outside_sources_are_watched_and_matched_by_real_path() {
    use super::super::auto_snapshots::affected;
    use ledgeline_core::vault::VaultPath;
    let h = harness();
    let outside = h.root.parent().expect("parent").join("elsewhere");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(
        outside.join("extra.journal"),
        "2026-01-03 extra\n    expenses:extra  $2\n    assets:cash\n",
    )
    .unwrap();
    std::fs::write(
        outside.join("real.journal"),
        "2026-01-02 linked\n    expenses:linked  $1\n    assets:cash\n",
    )
    .unwrap();
    std::os::unix::fs::symlink(outside.join("real.journal"), h.root.join("linked.journal"))
        .unwrap();
    write_file(
        &h,
        "linking.journal",
        "include linked.journal\ninclude ../elsewhere/extra.journal\n",
    );
    write_file(
        &h,
        "reports/linked.md",
        "---\ntype: report\ntitle: Linked\njournal: ../linking.journal\nsnapshots: auto\n---\n\n```ledgeline-report\nbalances receivable --by customer\n```\n",
    );
    let folder = h.state.folder().expect("open");
    folder
        .inputs(&[VaultPath::new("linking.journal").unwrap()])
        .expect("an include through a link out, and one by ../, are read");
    let outside = outside.canonicalize().unwrap();
    let watched = folder.outside_sources();
    for name in ["real.journal", "extra.journal"] {
        assert!(watched.contains(&outside.join(name)), "{name}: {watched:?}");
    }
    assert!(
        watched.iter().all(|p| !p.starts_with(&h.root)),
        "inside files are the recursive watch's: {watched:?}"
    );
    let report = VaultPath::new("reports/linked.md").unwrap();
    for name in ["real.journal", "extra.journal"] {
        assert!(
            affected(&folder, &[outside.join(name)], None).contains(&report),
            "a change at {name}"
        );
    }
}

/// What a snapshot write does to `path` on disk: a region after block
/// `ordinal`'s closing fence, the images region, `modified:` (decisions
/// 2026-12-09, item 2).
fn snapshot_write(root: &Path, path: &str, ordinal: usize, marker: &str) {
    let file = root.join(path);
    let text = std::fs::read_to_string(&file).unwrap();
    let report = reporter_core::Report::parse(&text);
    let block = &report.blocks[ordinal];
    let id = &block.id;
    let after = reporter_core::report::line_span(&text, block.fence.end - 1).end;
    let mut out = text.clone();
    out.insert_str(
        after,
        &format!(
            "<!-- ledgeline-report:begin {id} -->\n![{marker}][{id}]\n<!-- ledgeline-report:end {id} -->\n"
        ),
    );
    if !out.ends_with('\n') {
        out.push('\n');
    }
    out.push_str(&format!(
        "<!-- ledgeline-report:images -->\n[{id}]: data:image/svg+xml;base64,{marker}\n<!-- /ledgeline-report:images -->\n"
    ));
    let out = out.replacen("---\n", "---\nmodified: 2026-12-09T10:00\n", 1);
    assert!(
        reporter_core::edit::rebase::differs_only_in_snapshots(&text, &out),
        "the simulated write must be snapshot-only"
    );
    std::fs::write(&file, out).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_block_save_after_a_snapshot_write_is_rebased_not_refused() {
    let h = harness();
    let report = source_of(&h, "reports/money.md").await;
    let revision = report["revision"].as_str().unwrap().to_string();
    let first = report["blocks"][0]["id"].as_str().unwrap().to_string();
    let edited = report["blocks"][1]["id"].as_str().unwrap().to_string();
    // An auto snapshot lands for the first block while the second is open.
    snapshot_write(&h.root, "reports/money.md", 0, "first-snapshot");
    let (status, saved) = call(
        &h.router,
        "PUT",
        "/api/editor/block",
        Some(json!({"path": "reports/money.md", "id": edited, "body": "bal expenses -M -T\n", "revision": revision})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    let text = std::fs::read_to_string(h.root.join("reports/money.md")).unwrap();
    assert!(text.contains("bal expenses -M -T\n```"), "{text}");
    // The snapshot write's parts stay.
    assert!(text.contains(&format!("<!-- ledgeline-report:begin {first} -->")));
    assert!(text.contains("base64,first-snapshot"));
    assert!(text.contains("modified: 2026-12-09T10:00"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_source_save_after_a_snapshot_write_keeps_the_new_snapshot() {
    let h = harness();
    let report = source_of(&h, "reports/money.md").await;
    let revision = report["revision"].as_str().unwrap().to_string();
    let original = report["text"].as_str().unwrap().to_string();
    snapshot_write(&h.root, "reports/money.md", 0, "fresh");
    let draft = format!("{original}\nA new closing line.\n");
    let (status, saved) = call(
        &h.router,
        "PUT",
        "/api/editor/report",
        Some(json!({"path": "reports/money.md", "text": draft, "revision": revision})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    let text = std::fs::read_to_string(h.root.join("reports/money.md")).unwrap();
    assert!(text.contains("A new closing line."), "{text}");
    assert!(text.contains("![fresh]"), "{text}");
    assert!(text.contains("base64,fresh"), "{text}");
    assert!(text.contains("modified: 2026-12-09T10:00"), "{text}");
}

#[tokio::test(flavor = "multi_thread")]
async fn any_other_change_on_disk_is_still_a_conflict() {
    let h = harness();
    let report = source_of(&h, "reports/money.md").await;
    let revision = report["revision"].as_str().unwrap().to_string();
    let edited = report["blocks"][1]["id"].as_str().unwrap().to_string();
    let file = h.root.join("reports/money.md");
    let text = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, format!("{text}\nWritten elsewhere.\n")).unwrap();
    let (status, _) = call(
        &h.router,
        "PUT",
        "/api/editor/block",
        Some(json!({"path": "reports/money.md", "id": edited, "body": "bal x\n", "revision": revision})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    let (status, _) = call(
        &h.router,
        "PUT",
        "/api/editor/report",
        Some(json!({"path": "reports/money.md", "text": text, "revision": revision})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    // A token the server never handed out: a conflict too.
    snapshot_write(&h.root, "reports/money.md", 0, "x");
    let (status, _) = call(
        &h.router,
        "PUT",
        "/api/editor/block",
        Some(json!({"path": "reports/money.md", "id": edited, "body": "bal x\n", "revision": "1-0000000000000000"})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert!(
        std::fs::read_to_string(&file)
            .unwrap()
            .contains("Written elsewhere.")
    );
}

// A folder of receipts with more files than the list has room for still
// shows the folders beside them.
#[tokio::test(flavor = "multi_thread")]
async fn a_folder_full_of_files_still_lists_its_subfolders() {
    let h = harness();
    for n in 0..600 {
        write_file(&h, &format!("receipts/{n:03}.txt"), "");
    }
    let years: Vec<String> = (2001..2041).map(|y| format!("receipts/{y}")).collect();
    for year in &years {
        std::fs::create_dir_all(h.root.join(year)).unwrap();
    }
    let (_, body) = call(&h.router, "GET", "/api/editor/folders", None).await;
    let folders = body["folders"].as_array().unwrap();
    let missing: Vec<&String> = years
        .iter()
        .filter(|year| !folders.contains(&json!(year)))
        .collect();
    assert!(missing.is_empty(), "{missing:?}");
}

// Match payments by is shared with Ledgeline and the Invoicer: a change made
// there while the folder is open counts from the next render.
#[tokio::test(flavor = "multi_thread")]
async fn a_changed_payment_matching_setting_counts_at_once() {
    use ledgeline_core::accrual::receivables::Matching;
    use ledgeline_core::vault::VaultPath;
    let h = harness();
    let folder = h.state.folder().expect("open");
    let journals = [VaultPath::new("all.journal").unwrap()];
    let before = folder.inputs(&journals).expect("a pre-flight");
    assert_eq!(before.aging_match(), Ok(Matching::Tagged));
    let file = h
        .state
        .app_dirs()
        .config_file(ledgeline_core::ui_prefs::GLOBAL_FILE)
        .expect("a config dir");
    std::fs::create_dir_all(file.parent().expect("a parent")).unwrap();
    std::fs::write(&file, "receivableMatching = \"fifo\"\n").unwrap();
    let after = folder.inputs(&journals).expect("a pre-flight");
    assert_eq!(after.aging_match(), Ok(Matching::Fifo));
    let again = folder.inputs(&journals).expect("a pre-flight");
    assert!(Arc::ptr_eq(&after, &again), "parsed again only on a change");
}

// The builder and New report read every journal of the report, not only the
// first: whichever order they are named in, both journals' trackers and tags
// are offered.
#[tokio::test(flavor = "multi_thread")]
async fn every_journal_of_a_report_offers_its_trackers_and_tags() {
    let h = harness();
    write_file(
        &h,
        "two/spend.journal",
        "2026-01-01 Shop  ; trip:rome\n    expenses:food  $3\n    assets:cash\n",
    );
    write_file(
        &h,
        "two/fit.journal",
        "account fit:run  ; track: sum, unit: mi\n\n2026-01-01 run  ; route:hill\n    (fit:run)  3 mi\n",
    );
    for (name, journals) in [
        ("a", "[two/spend.journal, two/fit.journal]"),
        ("b", "[two/fit.journal, two/spend.journal]"),
    ] {
        write_file(
            &h,
            &format!("{name}.md"),
            &format!(
                "---\ntype: report\njournal: {journals}\n---\n\n```ledgeline-report\nbal\n```\n"
            ),
        );
        let get = |route: &str| {
            let (router, uri) = (h.router.clone(), format!("{route}?path={name}.md"));
            async move { call(&router, "GET", &uri, None).await.1 }
        };
        let trackers = get("/api/editor/trackers").await;
        assert_eq!(
            trackers[0]["account"],
            json!("fit:run"),
            "{name}: {trackers}"
        );
        let tags = get("/api/editor/pivots").await["tags"].clone();
        for tag in ["trip", "route"] {
            assert!(
                tags.as_array().unwrap().contains(&json!(tag)),
                "{name}: {tags}"
            );
        }
        let new = get("/api/editor/new").await;
        let starters: Vec<&str> = new["starters"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|s| s["id"].as_str())
            .collect();
        assert!(starters.contains(&"money"), "{name}: {starters:?}");
        assert!(starters.contains(&"trackers"), "{name}: {starters:?}");
    }
    let (status, made) = call(
        &h.router,
        "POST",
        "/api/editor/new",
        Some(json!({"kind": "starter", "id": "trackers", "title": "Mine",
            "journals": ["two/spend.journal", "two/fit.journal"]})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{made}");
    let text = std::fs::read_to_string(h.root.join(made["path"].as_str().unwrap())).unwrap();
    assert!(text.contains("fit:run"), "{text}");
}

/// A report whose blocks need no hledger, saved as `reports/native.md`.
fn native_report(h: &Harness) {
    write_file(
        h,
        "reports/native.md",
        "---\ntype: report\njournal: ../all.journal\n---\n\n```ledgeline-report\nbalances receivable --by customer\n```\n",
    );
}

// Refresh snapshots tells the page only when it wrote something.
#[tokio::test(flavor = "multi_thread")]
async fn a_refresh_that_changes_nothing_is_not_announced() {
    let h = harness();
    native_report(&h);
    let refresh = || {
        let router = h.router.clone();
        async move {
            let body = json!({"path": "reports/native.md"});
            call(&router, "POST", "/api/editor/snapshots", Some(body)).await
        }
    };
    assert_eq!(refresh().await.1["changed"], json!(true));
    // Past the watcher's own news of that write.
    tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
    let mut changes = h.state.folder().expect("open").subscribe();
    assert_eq!(refresh().await.1["changed"], json!(false));
    assert!(changes.try_recv().is_err(), "nothing changed, nothing said");
}

// The report changed on disk while its snapshots were made: the same answer
// as any other editor route gives.
#[test]
fn a_snapshot_write_overtaken_by_an_edit_is_a_conflict() {
    use axum::response::IntoResponse as _;
    use reporter_core::edit::store::StoreError as EditStoreError;
    use reporter_core::snapshot::store::StoreError;

    use super::EmbedFailure;
    let status = |failure: EmbedFailure| super::embed_error(failure).into_response().status();
    let path = "reports/a.md".to_string();
    assert_eq!(
        status(EmbedFailure::Write(StoreError::Changed(path.clone()))),
        StatusCode::CONFLICT
    );
    assert_eq!(
        status(EmbedFailure::Open(EditStoreError::Changed(path))),
        StatusCode::CONFLICT
    );
}

/// `path`, once `done` says it holds what is waited for.
#[cfg(feature = "server")]
async fn text_once(path: &Path, done: impl Fn(&str) -> bool) -> String {
    let mut text = String::new();
    for _ in 0..200 {
        text = std::fs::read_to_string(path).unwrap();
        if done(&text) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    text
}

// The watcher tells the page nothing new about an entry logged here, but the
// reports that write their snapshots themselves still hear of it.
#[cfg(feature = "server")]
#[tokio::test(flavor = "multi_thread")]
async fn an_entry_logged_here_still_updates_automatic_snapshots() {
    let h = harness();
    // The copies the harness made, told to the watcher before the report is
    // there to answer them.
    tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
    let books = std::fs::read_to_string(h.root.join("money.journal")).unwrap();
    write_file(
        &h,
        "money.journal",
        &format!("account time:focus  ; track:duration\n\n{books}"),
    );
    tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
    write_file(
        &h,
        "reports/auto.md",
        "---\ntype: report\ntitle: Auto\njournal: ../money.journal\nsnapshots: auto\n---\n\n\
         ```ledgeline-report\nbalances receivable --by customer\n```\n",
    );
    tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
    let report = h.root.join("reports/auto.md");
    let written = |text: &str| text.contains("ledgeline-report:begin");
    assert!(!written(&std::fs::read_to_string(&report).unwrap()));
    let (status, body) = call(
        &h.router,
        "POST",
        "/api/track/quick",
        Some(json!({"line": "focus 1h", "today": "2026-12-07", "log": true, "journal": "money.journal"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let text = text_once(&report, written).await;
    assert!(written(&text), "{text}");
}

// The folders outside the books are watched from when the journals have been
// read, after the folder is open.
#[cfg(feature = "server")]
#[tokio::test(flavor = "multi_thread")]
async fn a_file_outside_the_folder_is_followed_once_it_is_open() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (books, outside) = (dir.path().join("books"), dir.path().join("elsewhere"));
    std::fs::create_dir(&books).unwrap();
    std::fs::create_dir(&outside).unwrap();
    let extra = outside.join("extra.journal");
    let entry = "2026-01-03 extra\n    expenses:extra  $2\n    assets:cash\n";
    std::fs::write(&extra, entry).unwrap();
    std::fs::write(
        books.join("main.journal"),
        "include ../elsewhere/extra.journal\n",
    )
    .unwrap();
    std::fs::write(
        books.join("r.md"),
        "---\ntype: report\njournal: main.journal\n---\n\n```ledgeline-report\nbal\n```\n",
    )
    .unwrap();
    let state = AppState::new(AppDirs::under(dir.path()), None, false);
    let folder = state
        .open(&Target::of(&books).expect("a folder"))
        .expect("opens");
    let mut events = folder.subscribe();
    // Written again and again: when the watch starts isn't announced.
    let mut heard = false;
    for n in 0..60 {
        std::fs::write(&extra, format!("{entry}; {n}\n")).unwrap();
        let wait = std::time::Duration::from_millis(500);
        while let Ok(Ok(event)) = tokio::time::timeout(wait, events.recv()).await {
            heard |= event.paths.iter().any(|path| path == "extra.journal");
        }
        if heard {
            break;
        }
    }
    assert!(heard, "an edit outside the folder is never heard of");
}
