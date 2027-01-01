//! The router, driven in-process over a scratch copy of the `books`
//! fixture: auth, listing, report info, rendering (hledger-gated), views,
//! the page CSP, the widget and live change events.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt as _;
use ledgeline_shell::AppDirs;
use ledgeline_shell::security::{AccessToken, Security};
use ledgeline_shell::update_check::{Channel, Fetch, Release, UpdateChecker, parse_version};
use serde_json::{Value, json};
use tower::ServiceExt as _;

use super::folder::Target;
use super::mbr::MbrGate;
use super::native::{Capabilities, Native, NativeRequest};
use super::{AppState, router_with_gate};

pub(super) const TOKEN: &str = "reporter-router-test-token";
pub(super) const PORT: u16 = 5183;

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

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
    state: AppState,
    router: Router,
    gate: Arc<MbrGate>,
}

/// A state and router over a scratch copy of `fixture`, opened.
fn harness(fixture: &str) -> Harness {
    harness_of(fixture, |dirs| AppState::new(dirs, None, false))
}

/// [`harness`] around the state `make` builds over its scratch folders.
fn harness_of(fixture: &str, make: impl FnOnce(AppDirs) -> AppState) -> Harness {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().join(fixture);
    copy_dir(&fixtures().join(fixture), &root);
    let state = make(AppDirs::under(dir.path()));
    state
        .open(&Target::of(&root).expect("a folder"))
        .expect("opens");
    let token = AccessToken::parse(TOKEN).expect("token");
    let gate = Arc::new(MbrGate::new(token.clone(), PORT, Vec::new()).expect("gate"));
    let router = router_with_gate(
        state.clone(),
        Security::local(token, PORT),
        Arc::clone(&gate),
    );
    Harness {
        root: root.canonicalize().expect("canonical"),
        _dir: dir,
        state,
        router,
        gate,
    }
}

pub(super) fn request(method: &str, uri: &str, body: Option<Value>, token: bool) -> Request<Body> {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, format!("127.0.0.1:{PORT}"));
    if token {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {TOKEN}"));
    }
    match body {
        Some(body) => builder
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string()))
            .expect("request"),
        None => builder.body(Body::empty()).expect("request"),
    }
}

pub(super) async fn send(
    router: &Router,
    request: Request<Body>,
) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
    let response = router.clone().oneshot(request).await.expect("response");
    let status = response.status();
    let headers = response.headers().clone();
    let body = response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes();
    (status, headers, body.to_vec())
}

pub(super) async fn json_of(router: &Router, request: Request<Body>) -> (StatusCode, Value) {
    let (status, _, body) = send(router, request).await;
    (status, serde_json::from_slice(&body).unwrap_or(Value::Null))
}

fn hledger() -> Option<String> {
    std::env::var("LEDGELINE_HLEDGER")
        .ok()
        .filter(|v| !v.is_empty())
}

#[tokio::test(flavor = "multi_thread")]
async fn the_api_needs_the_token() {
    let h = harness("books");
    let (status, _, _) = send(&h.router, request("GET", "/api/folder", None, false)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _, _) = send(
        &h.router,
        request(
            "POST",
            "/api/blocks/render-all",
            Some(json!({"path": "reports/money.md"})),
            false,
        ),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNAUTHORIZED,
        "render needs the token or the cookie"
    );
    let (status, _, _) = send(&h.router, request("GET", "/reports/money/", None, false)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "pages are gated");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_folder_lists_its_reports() {
    let h = harness("books");
    let (status, listing) = json_of(&h.router, request("GET", "/api/folder", None, true)).await;
    assert_eq!(status, StatusCode::OK, "{listing}");
    assert_eq!(listing["open"], true);
    assert_eq!(listing["name"], "books");
    let paths: Vec<&str> = listing["reports"]
        .as_array()
        .expect("reports")
        .iter()
        .map(|r| r["path"].as_str().expect("path"))
        .collect();
    assert_eq!(paths, ["reports/health.md", "reports/money.md"]);
    let health = &listing["reports"][0];
    assert_eq!(health["url"], "/reports/health/");
    assert_eq!(health["folder"], "reports");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_last_report_is_app_state_not_the_folders() {
    let h = harness("books");
    let last = |h: &Harness| {
        let router = h.router.clone();
        async move {
            json_of(
                &router,
                request("GET", "/api/folder/last-report", None, true),
            )
            .await
        }
    };
    assert_eq!(last(&h).await, (StatusCode::OK, json!({"path": null})));
    let put = |path: &str| {
        request(
            "PUT",
            "/api/folder/last-report",
            Some(json!({"path": path})),
            true,
        )
    };
    let (status, _, _) = send(&h.router, put("reports/money.md")).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _, _) = send(&h.router, put("reports/gone.md")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "only the folder's reports");
    std::fs::write(h.root.join("note.md"), "# A plain note\n").expect("write");
    let (status, _, _) = send(&h.router, put("note.md")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "a note is not a report");
    assert_eq!(last(&h).await.1, json!({"path": "reports/money.md"}));
    let data_dir = h.state.app_dirs().data_dir.clone().expect("data dir");
    assert!(data_dir.join(super::last_report::FILE).is_file());
    assert_eq!(
        std::fs::read(h.root.join("ledgeline.toml")).ok(),
        std::fs::read(fixtures().join("books/ledgeline.toml")).ok(),
        "nothing written into the folder"
    );
}

/// Ledgeline's "Open in Reporter" names a report: the folder opens at it.
#[tokio::test(flavor = "multi_thread")]
async fn a_named_report_is_the_one_the_folder_opens_at() {
    let h = harness("books");
    let folder = h.state.folder().expect("open");
    let last = || h.state.last_reports().get(folder.root());
    h.state.reopen_at(&folder, &h.root.join("reports/money.md"));
    assert_eq!(last().as_deref(), Some("reports/money.md"));
    for other in ["reports/gone.md", "all.journal", "../elsewhere.md"] {
        h.state.reopen_at(&folder, &h.root.join(other));
        assert_eq!(last().as_deref(), Some("reports/money.md"), "{other}");
    }
}

/// MBR lays a dashboard out with `grid-template-narrow` below 62.5rem: the
/// page carries the narrow template and the class its CSS keys on.
#[tokio::test(flavor = "multi_thread")]
async fn a_narrow_grid_template_reaches_the_page() {
    let h = harness("books");
    std::fs::write(
        h.root.join("reports/narrow.md"),
        "---\ntype: report\ntitle: Narrow\ngrid-template: |\n  \"a b\"\n  / 1fr 1fr\n\
         grid-template-narrow: '\"a\" \"b\" / 1fr'\n---\n\nOne\n\n---\n\nTwo\n",
    )
    .expect("write");
    let (status, _, body) = send(&h.router, request("GET", "/reports/narrow/", None, true)).await;
    let html = String::from_utf8(body).expect("utf-8");
    assert_eq!(status, StatusCode::OK, "{html}");
    assert!(html.contains("mbr-grid-has-narrow"), "{html}");
    assert!(html.contains("--mbr-grid-template-narrow:"), "{html}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_report_names_its_blocks_and_commands() {
    let h = harness("books");
    let (status, info) = json_of(
        &h.router,
        request("GET", "/api/report?path=reports/money.md", None, true),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{info}");
    let blocks = info["blocks"].as_array().expect("blocks");
    assert!(!blocks.is_empty());
    for (n, block) in blocks.iter().enumerate() {
        assert_eq!(block["ordinal"], n);
        assert!(block["id"].as_str().expect("id").starts_with("lr-"));
        if block["error"].is_null() && block["native"] == false {
            let command = block["command"].as_str().expect("a command");
            assert!(command.starts_with("hledger "), "{command}");
            assert!(
                !command.contains(h.root.to_str().expect("utf-8")),
                "no local path: {command}"
            );
        }
    }
    let (status, _) = json_of(
        &h.router,
        request("GET", "/api/report?path=../escape.md", None, true),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = json_of(
        &h.router,
        request("GET", "/api/report?path=all.journal", None, true),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test(flavor = "multi_thread")]
async fn blocks_render_with_a_stable_generation() {
    let Some(_hledger) = hledger() else {
        eprintln!("skipped: LEDGELINE_HLEDGER is not set");
        return;
    };
    let h = harness("books");
    let body = json!({"path": "reports/health.md", "width": 600});
    let (status, first) = json_of(
        &h.router,
        request("POST", "/api/blocks/render-all", Some(body.clone()), true),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{first}");
    let blocks = first["blocks"].as_array().expect("blocks");
    assert!(!blocks.is_empty());
    assert!(
        blocks.iter().any(|b| b["svg"]
            .as_str()
            .is_some_and(|s| s.contains("class=\"mark"))),
        "a chart with marks"
    );
    for block in blocks {
        assert!(block["error"].is_null(), "{block}");
        assert_eq!(block["generation"].as_str().expect("generation").len(), 16);
    }
    let (_, again) = json_of(
        &h.router,
        request("POST", "/api/blocks/render-all", Some(body.clone()), true),
    )
    .await;
    let generations = |v: &Value| -> Vec<String> {
        v["blocks"]
            .as_array()
            .expect("blocks")
            .iter()
            .map(|b| b["generation"].as_str().expect("g").to_string())
            .collect()
    };
    assert_eq!(
        generations(&first),
        generations(&again),
        "same inputs, same generations"
    );

    // One block by ordinal, and by id.
    let id = blocks[0]["id"].as_str().expect("id").to_string();
    let (status, one) = json_of(
        &h.router,
        request(
            "POST",
            "/api/blocks/render",
            Some(json!({"path": "reports/health.md", "ordinal": 0, "width": 600})),
            true,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{one}");
    assert_eq!(one["id"], id);
    assert_eq!(one["generation"], blocks[0]["generation"]);

    // The page's session cookie works for the widget's calls.
    let session = h.gate.session_response();
    let cookie = session.headers()[header::SET_COOKIE]
        .to_str()
        .expect("text")
        .split(';')
        .next()
        .expect("pair")
        .to_string();
    let mut with_cookie = request("POST", "/api/blocks/render-all", Some(body), false);
    with_cookie
        .headers_mut()
        .insert(header::COOKIE, cookie.parse().expect("value"));
    let (status, _) = json_of(&h.router, with_cookie).await;
    assert_eq!(status, StatusCode::OK);
}

/// Amounts a report at cost couldn't convert are a note on the block, not a
/// warning on the page.
#[tokio::test(flavor = "multi_thread")]
async fn what_a_chart_at_cost_leaves_out_is_a_note() {
    let h = harness("books");
    std::fs::write(
        h.root.join("usage.journal"),
        "2026-10-01 usage\n    (usage:alder)  900 HRS\n    (usage:basil)  4 HRS @@ $20.00\n",
    )
    .expect("journal");
    std::fs::write(
        h.root.join("reports/usage.md"),
        "---\ntype: report\njournal: ../usage.journal\n---\n\n```ledgeline-report\n\
         bal ^usage -M -B\n\nBar\n```\n",
    )
    .expect("report");
    let body = json!({"path": "reports/usage.md", "width": 600});
    let (status, all) = json_of(
        &h.router,
        request("POST", "/api/blocks/render-all", Some(body), true),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{all}");
    let block = &all["blocks"][0];
    assert_eq!(block["error"], Value::Null, "{block}");
    assert_eq!(block["warnings"], json!([]));
    assert_eq!(
        block["notes"],
        json!(["Not included: amounts in HRS with no cost."])
    );
}

#[cfg(feature = "server")]
#[tokio::test(flavor = "multi_thread")]
async fn an_edit_to_a_journal_changes_only_the_blocks_that_read_it() {
    let Some(_hledger) = hledger() else {
        eprintln!("skipped: LEDGELINE_HLEDGER is not set");
        return;
    };
    let h = harness("books");
    let folder = h.state.folder().expect("open");
    let mut events = folder.subscribe();
    let body = json!({"path": "reports/money.md", "width": 600});
    let (_, before) = json_of(
        &h.router,
        request("POST", "/api/blocks/render-all", Some(body.clone()), true),
    )
    .await;
    let money = h.root.join("money.journal");
    let mut text = std::fs::read_to_string(&money).expect("journal");
    text.push_str("\n2026-12-01 Big purchase\n    expenses:food  $999.00\n    assets:checking\n");
    std::fs::write(&money, text).expect("append");
    super::watch::apply(&folder, std::slice::from_ref(&money)).await;
    // The live watcher can still be reporting the harness's own copies (slow
    // machines deliver them late), so skip to the event naming the edit.
    let event = std::iter::from_fn(|| events.try_recv().ok())
        .find(|e| e.paths.iter().any(|p| p == "money.journal"))
        .expect("a change event for the edit");
    assert_eq!(event.paths, ["money.journal"]);
    let (_, after) = json_of(
        &h.router,
        request("POST", "/api/blocks/render-all", Some(body), true),
    )
    .await;
    let changed = before["blocks"]
        .as_array()
        .expect("blocks")
        .iter()
        .zip(after["blocks"].as_array().expect("blocks"))
        .filter(|(a, b)| a["generation"] != b["generation"])
        .count();
    assert!(changed >= 1, "the journal edit shows: {after}");
}

#[tokio::test(flavor = "multi_thread")]
async fn report_pages_carry_the_report_csp_and_the_widget() {
    let h = harness("books");
    let mut page = request("GET", "/reports/health/", None, true);
    page.headers_mut().remove(header::CONTENT_TYPE);
    let (status, headers, body) = send(&h.router, page).await;
    assert_eq!(status, StatusCode::OK);
    let csp = headers[header::CONTENT_SECURITY_POLICY]
        .to_str()
        .expect("text");
    assert!(
        csp.contains(&format!(
            "script-src http://127.0.0.1:{PORT}/.mbr/ http://127.0.0.1:{PORT}/.ledgeline-reporter/;"
        )),
        "{csp}"
    );
    let html = String::from_utf8(body).expect("utf-8");
    assert!(
        html.contains("/.ledgeline-reporter/widget.js"),
        "the widget is injected"
    );
    assert!(
        html.contains("data-mbr-claimed=\"ledgeline-report\""),
        "the fence is claimed"
    );
    assert!(
        !html.contains("ledgeline-report:begin"),
        "snapshots are stripped"
    );
    assert!(html.contains("ledgeline-reporter-theme"));
}

// Security finding 2: the page CSP runs anything under `/.mbr/`, and MBR
// serves that from the folder's own `.mbr/` first. Script-capable assets
// come from Reporter's templates or MBR's built-ins only; stylesheets and
// images still come from the folder.
#[tokio::test(flavor = "multi_thread")]
async fn a_folders_own_mbr_scripts_are_never_served() {
    let h = harness("books");
    let mbr = h.root.join(".mbr");
    std::fs::create_dir_all(mbr.join("components")).expect("mkdir");
    let evil = "window.parent.__LEDGELINE_TOKEN__; /* REPO-SCRIPT */";
    for name in [
        "mbr-bootstrap.js",
        "components/mbr-components.min.js",
        "evil.js",
        "evil.mjs",
        "evil.wasm",
        "page.html",
        "katex.min.js",
    ] {
        std::fs::write(mbr.join(name), evil).expect("write");
    }
    std::fs::write(mbr.join("user.css"), "/* REPO-CSS */").expect("write");
    let get = |uri: &str| request("GET", uri, None, true);
    for (uri, built_in) in [
        (
            "/.mbr/mbr-bootstrap.js",
            Some(mbr_core::assets::BOOTSTRAP_JS),
        ),
        (
            "/.mbr/mbr-bootstrap%2Ejs",
            Some(mbr_core::assets::BOOTSTRAP_JS),
        ),
        ("/.mbr/MBR-BOOTSTRAP.JS", None),
        (
            "/.mbr/components/mbr-components.min.js",
            Some(mbr_core::assets::COMPONENTS_JS),
        ),
        (
            "/.mbr/katex.min.js",
            Some(mbr_core::embedded_katex::KATEX_JS),
        ),
        ("/.mbr/evil.js", None),
        ("/.mbr/%65vil.js", None),
        ("/.mbr/evil.mjs", None),
        ("/.mbr/evil.wasm", None),
        ("/.mbr/page.html", None),
    ] {
        let (status, _, body) = send(&h.router, get(uri)).await;
        assert!(
            !String::from_utf8_lossy(&body).contains("REPO-SCRIPT"),
            "{uri} served the folder's file"
        );
        match built_in {
            Some(bytes) => {
                assert_eq!(status, StatusCode::OK, "{uri}");
                assert_eq!(body, bytes, "{uri} is MBR's built-in");
            }
            None => assert_eq!(status, StatusCode::NOT_FOUND, "{uri}"),
        }
    }
    let (status, _, body) = send(&h.router, get("/.mbr/user.css")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body, b"/* REPO-CSS */",
        "the folder's stylesheet still applies"
    );
    // Without the folder's copies, the built-ins are served as before.
    std::fs::remove_dir_all(&mbr).expect("rm");
    let (status, _, body) = send(&h.router, get("/.mbr/mbr-bootstrap.js")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, mbr_core::assets::BOOTSTRAP_JS);
}

// Reporter's own page template.
#[tokio::test(flavor = "multi_thread")]
async fn report_pages_have_no_mbr_chrome() {
    let h = harness("books");
    for view in ["document", "dashboard", "slides"] {
        let (status, _) = json_of(
            &h.router,
            request(
                "PUT",
                "/api/view",
                Some(json!({"path": "reports/health.md", "view": view})),
                true,
            ),
        )
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        let (status, _, body) =
            send(&h.router, request("GET", "/reports/health/", None, true)).await;
        assert_eq!(status, StatusCode::OK);
        let html = String::from_utf8(body).expect("utf-8");
        // MBR's header (browse, search, info), breadcrumbs, footer (prev/next,
        // links), keys and fuzzy navigation: an MBR release that moves any of
        // them into a partial this template still includes fails here.
        for chrome in [
            "<mbr-browse",
            "<mbr-sidebar-trigger",
            "<mbr-search",
            "<mbr-info",
            "<mbr-nav",
            "<mbr-fuzzy-nav",
            "<mbr-keys",
            "<mbr-page-errors",
            "mbr-title-group",
            "aria-label=\"Main menu\"",
            "breadcrumbs",
            "mbr-footer-links",
            "mbr-calendar-nav",
            "<header",
            "<footer",
        ] {
            assert!(!html.contains(chrome), "{view}: {chrome} is on the page");
        }
        assert!(
            html.contains("class=\"container lr-page\""),
            "{view}: our template"
        );
        assert!(html.contains("<mbr-slides>"), "{view}: the slides runtime");
        assert!(
            html.contains("/.ledgeline-reporter/widget.js"),
            "{view}: the widget"
        );
        assert!(
            html.contains("data-mbr-claimed=\"ledgeline-report\""),
            "{view}: the fences"
        );
        assert!(
            html.contains("components/mbr-components.min.js"),
            "{view}: MBR's components"
        );
        if view == "slides" {
            let body = html.split("<body").nth(1).unwrap_or_default();
            let class = body.split('>').next().unwrap_or_default();
            assert!(
                class.split(['"', ' ']).any(|c| c == "slides"),
                "the slides style: {class}"
            );
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_view_is_picked_in_memory_and_the_page_follows() {
    let h = harness("books");
    let (status, _) = json_of(
        &h.router,
        request(
            "PUT",
            "/api/view",
            Some(json!({"path": "reports/health.md", "view": "slides"})),
            true,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, info) = json_of(
        &h.router,
        request("GET", "/api/report?path=reports/health.md", None, true),
    )
    .await;
    assert_eq!(info["view"], "slides");
    let file = std::fs::read_to_string(h.root.join("reports/health.md")).expect("report");
    assert!(!file.contains("style: slides"), "the file is untouched");
    let (status, _) = json_of(
        &h.router,
        request(
            "PUT",
            "/api/view",
            Some(json!({"path": "reports/health.md", "view": "sideways"})),
            true,
        ),
    )
    .await;
    assert!(status.is_client_error());
}

#[tokio::test(flavor = "multi_thread")]
async fn exports_need_a_desktop() {
    let h = harness("books");
    let (status, error) = json_of(
        &h.router,
        request(
            "POST",
            "/api/export/pdf",
            Some(json!({"path": "reports/health.md", "to": "/tmp/x.pdf"})),
            true,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{error}");
    assert_eq!(error["code"], "unavailable");
}

/// A window whose save dialog answers `save`.
struct Window {
    save: Option<PathBuf>,
}

impl Native for Window {
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            dialogs: true,
            ..Capabilities::default()
        }
    }

    fn submit(&self, _: NativeRequest) {
        panic!("a workbook is neither printed nor shared here");
    }

    fn pick_folder(&self) -> Result<Option<PathBuf>, String> {
        Ok(None)
    }

    fn save_as(
        &self,
        _: &Path,
        name: &str,
        filter: (&str, &str),
    ) -> Result<Option<PathBuf>, String> {
        assert_eq!((name, filter), ("money.xlsx", ("Excel workbook", "xlsx")));
        Ok(self.save.clone())
    }

    fn open_in_ledgeline(&self, _: &Path) -> Result<(), String> {
        Ok(())
    }
}

fn export_money() -> Request<Body> {
    let body = json!({"path": "reports/money.md"});
    request("POST", "/api/export/xlsx", Some(body), true)
}

/// Where the desktop can't save it, the workbook is the answer. It has a
/// cover whatever its blocks did, so this runs without hledger.
#[tokio::test(flavor = "multi_thread")]
async fn a_workbook_is_downloaded_where_there_is_no_window() {
    let h = harness("books");
    let (status, headers, bytes) = send(&h.router, export_money()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers[header::CONTENT_TYPE], reporter_core::workbook::MIME);
    assert_eq!(
        headers[header::CONTENT_DISPOSITION],
        "attachment; filename*=UTF-8''money.xlsx"
    );
    assert_eq!(headers[header::CACHE_CONTROL], "no-store");
    assert!(bytes.starts_with(b"PK"), "a zip");

    let missing = json!({"path": "reports/gone.md"});
    let (status, _) = json_of(
        &h.router,
        request("POST", "/api/export/xlsx", Some(missing), true),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _, _) = send(
        &h.router,
        request("POST", "/api/export/xlsx", Some(json!({})), false),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_workbook_is_saved_where_the_dialog_says() {
    let out = tempfile::tempdir().expect("tempdir");
    let file = out.path().join("mine.xlsx");
    let window = |save: Option<PathBuf>| {
        harness_of("books", |dirs| {
            AppState::new(dirs, Some(Arc::new(Window { save })), false)
        })
    };
    let h = window(Some(file.clone()));
    let (status, answer) = json_of(&h.router, export_money()).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer, json!({"saved": file.display().to_string()}));
    assert!(std::fs::read(&file).expect("written").starts_with(b"PK"));

    let h = window(None);
    let (_, answer) = json_of(&h.router, export_money()).await;
    assert_eq!(answer, json!({"cancelled": true}));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_event_stream_says_ready() {
    let h = harness("books");
    let response = h
        .router
        .clone()
        .oneshot(request("GET", "/api/events", None, true))
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers()[header::CONTENT_TYPE],
        "text/event-stream"
    );
}

/// What the SPA and widget rely on from MBR: search's `url_path` is the
/// listing's `url`, pages publish `filePath`, a dashboard is a grid.
#[tokio::test(flavor = "multi_thread")]
async fn mbr_search_and_pages_match_the_folder_listing() {
    let h = harness("books");
    let folder = h.state.folder().expect("open");
    folder.mbr_server().repo().wait_for_scan().await;
    let (_, listing) = json_of(&h.router, request("GET", "/api/folder", None, true)).await;
    let (status, found) = json_of(
        &h.router,
        request(
            "POST",
            "/.mbr/search",
            Some(json!({"q": "type:report", "limit": 20})),
            true,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{found}");
    let urls: Vec<&str> = listing["reports"]
        .as_array()
        .expect("reports")
        .iter()
        .map(|r| r["url"].as_str().expect("url"))
        .collect();
    let results = found["results"].as_array().expect("results");
    assert!(!results.is_empty(), "{found}");
    for result in results {
        let url = result["url_path"].as_str().expect("url_path");
        assert!(urls.contains(&url), "{url} not in {urls:?}");
    }
    let (_, _, body) = send(&h.router, request("GET", "/reports/health/", None, true)).await;
    let html = String::from_utf8(body).expect("utf-8");
    // MBR writes the OS separator (`reports\\health.md` on Windows); the
    // widget and `report_path` read either.
    let html = html.replace("\\\\", "/");
    assert!(
        html.contains("\"filePath\": \"reports/health.md\"")
            || html.contains("\"filePath\":\"reports/health.md\""),
        "filePath: {}",
        html.split("filePath")
            .nth(1)
            .unwrap_or("")
            .chars()
            .take(60)
            .collect::<String>()
    );
    assert!(html.contains("mbr-grid"), "health is a dashboard");
    assert!(html.contains("<section"), "sections are the grid's items");
}

#[tokio::test]
async fn open_sample_writes_the_folder_under_the_cache_and_opens_it() {
    let h = harness("books");
    let (status, list) = json_of(&h.router, request("GET", "/api/samples", None, true)).await;
    assert_eq!(status, StatusCode::OK);
    let ids: Vec<&str> = list["samples"]
        .as_array()
        .expect("samples")
        .iter()
        .filter_map(|s| s["id"].as_str())
        .collect();
    assert!(
        ids.contains(&"reading") && ids.contains(&"money"),
        "{ids:?}"
    );
    assert_eq!(list["samples"][0]["opens"], "reports/business-snapshot.md");

    let (status, opened) = json_of(
        &h.router,
        request(
            "POST",
            "/api/samples/open",
            Some(json!({"id": "reading"})),
            true,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{opened}");
    let written = h._dir.path().join("cache/reporter-samples/reading");
    assert!(written.join("reading.journal").is_file());
    assert!(written.join(reporter_core::samples::MARKER).is_file());
    assert!(
        opened.to_string().contains("reports/reading.md"),
        "{opened}"
    );

    let (status, _) = json_of(
        &h.router,
        request(
            "POST",
            "/api/samples/open",
            Some(json!({"id": "nope"})),
            true,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = json_of(&h.router, request("GET", "/api/samples", None, false)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

// ---- the external editor ----------------------------------------------------

/// Write the global `ui-prefs.toml` the harness's state reads.
fn global_prefs(state: &AppState, text: &str) {
    let file = state
        .app_dirs()
        .config_file(ledgeline_core::ui_prefs::GLOBAL_FILE)
        .expect("a config dir");
    std::fs::create_dir_all(file.parent().expect("a parent")).expect("mkdir");
    std::fs::write(file, text).expect("write prefs");
}

/// `text` as a TOML basic string.
#[cfg(unix)]
fn toml_string(text: &str) -> String {
    serde_json::to_string(text).expect("a string")
}

/// A harness whose update checker answers `0.5.0` in place of GitHub, and how
/// often it was asked.
fn update_harness(
    channel: Channel,
    session: ledgeline_core::ui_prefs::UiPrefsSession,
) -> (Harness, Arc<AtomicUsize>) {
    let fetches = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&fetches);
    let fetch: Fetch = Arc::new(move || {
        counter.fetch_add(1, Ordering::SeqCst);
        Box::pin(async {
            Ok(Release {
                tag: "0.5.0".into(),
                version: parse_version("0.5.0"),
                url: "https://github.com/zmre/ledgeline/releases/tag/v0.5.0".into(),
            })
        })
    });
    let h = harness_of("books", |dirs| {
        AppState::with_ui_prefs(dirs, None, false, session)
            .with_update_checker(UpdateChecker::with_fetch("0.4.0", channel, Some(fetch)))
    });
    (h, fetches)
}

async fn get_json(router: &Router, uri: &str) -> Value {
    let (status, body) = json_of(router, request("GET", uri, None, true)).await;
    assert_eq!(status, StatusCode::OK, "{uri}: {body}");
    body
}

async fn check_for_update(router: &Router, manual: bool) -> (StatusCode, Value) {
    let body = Some(json!({ "manual": manual }));
    json_of(router, request("POST", "/api/update/check", body, true)).await
}

#[tokio::test(flavor = "multi_thread")]
async fn the_update_check_runs_only_when_the_user_said_yes() {
    let (h, fetches) = update_harness(Channel::Packaged, Default::default());
    let version = get_json(&h.router, "/api/version").await;
    assert_eq!(version["updateCheck"], "available");
    assert_eq!(get_json(&h.router, "/api/update").await["state"], "idle");

    let (status, body) = check_for_update(&h.router, false).await;
    assert_eq!(status, StatusCode::CONFLICT, "not answered yet: {body}");
    assert_eq!(body["code"], "conflict");
    super::update::run_at_startup(h.state.clone()).await;
    assert_eq!(fetches.load(Ordering::SeqCst), 0, "GitHub isn't asked");

    // Settings' Check now is a yes to one request.
    let (status, body) = check_for_update(&h.router, true).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({"current": "0.4.0", "state": "available", "latest": "0.5.0",
               "url": "https://github.com/zmre/ledgeline/releases/tag/v0.5.0",
               "skipped": false, "cargo": false})
    );
    assert_eq!(fetches.load(Ordering::SeqCst), 1);

    // The answer given in Ledgeline or the Invoicer, in the shared file.
    global_prefs(
        &h.state,
        "checkForUpdates = \"on\"\nskippedUpdateVersion = \"0.5.0\"\n",
    );
    super::update::run_at_startup(h.state.clone()).await;
    assert_eq!(fetches.load(Ordering::SeqCst), 2);
    assert_eq!(get_json(&h.router, "/api/update").await["skipped"], true);

    // And the one given here is saved there.
    let (status, body) = json_of(
        &h.router,
        request(
            "PATCH",
            "/api/ui-prefs",
            Some(json!({"checkForUpdates": "off"})),
            true,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["prefs"]["checkForUpdates"], "off");
    let saved = h.state.app_dirs().config_file("ui-prefs.toml");
    let saved = std::fs::read_to_string(saved.expect("a config dir")).expect("read");
    assert!(saved.contains("checkForUpdates = \"off\""), "{saved}");
}

/// A folder travels with its `ledgeline.toml`: it can't make this app ask
/// GitHub anything.
#[tokio::test(flavor = "multi_thread")]
async fn the_folder_cannot_turn_the_update_check_on() {
    let (h, fetches) = update_harness(Channel::Packaged, Default::default());
    std::fs::write(
        h.root.join("ledgeline.toml"),
        "[ui]\ncheckForUpdates = \"on\"\n",
    )
    .expect("write");
    super::update::run_at_startup(h.state.clone()).await;
    assert_eq!(fetches.load(Ordering::SeqCst), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn nix_and_browser_prefs_never_check_for_updates() {
    let browser = ledgeline_core::ui_prefs::UiPrefsSession::browser();
    for (h, fetches) in [
        update_harness(Channel::Nix, Default::default()),
        update_harness(Channel::Packaged, browser),
    ] {
        global_prefs(&h.state, "checkForUpdates = \"on\"\n");
        let version = get_json(&h.router, "/api/version").await;
        assert_eq!(version["updateCheck"], "unavailable");
        let status = get_json(&h.router, "/api/update").await;
        assert_eq!(status["state"], "unavailable");
        let (status, _) = check_for_update(&h.router, true).await;
        assert_eq!(status, StatusCode::CONFLICT);
        super::update::run_at_startup(h.state.clone()).await;
        assert_eq!(fetches.load(Ordering::SeqCst), 0);
    }
    // What a state is without the desktop's boot: the iOS app's.
    let h = harness("books");
    let status = get_json(&h.router, "/api/update").await;
    assert_eq!(status["state"], "unavailable");
}

/// The page keeps what the answer says, so it has to hold what was saved even
/// when nothing is written (the e2e suites' browser mode).
#[tokio::test(flavor = "multi_thread")]
async fn a_browser_prefs_save_answers_with_what_was_saved() {
    let h = harness_of("books", |dirs| {
        let browser = ledgeline_core::ui_prefs::UiPrefsSession::browser();
        AppState::with_ui_prefs(dirs, None, false, browser)
    });
    let body = Some(json!({"autoSync": true}));
    let (status, body) = json_of(&h.router, request("PATCH", "/api/ui-prefs", body, true)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["storage"], "browser");
    assert_eq!(body["prefs"]["autoSync"], true);
}

async fn editor_status(router: &Router) -> Value {
    let (status, body) = json_of(router, request("GET", "/api/external-editor", None, true)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body
}

async fn editor_open(router: &Router, body: Value) -> (StatusCode, Value) {
    json_of(
        router,
        request("POST", "/api/external-editor/open", Some(body), true),
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn the_external_editor_is_off_by_default_and_needs_the_token() {
    let h = harness("books");
    for (method, uri) in [
        ("GET", "/api/external-editor"),
        ("POST", "/api/external-editor/open"),
    ] {
        let body = (method == "POST").then(|| json!({"path": "reports/money.md"}));
        let (status, _, _) = send(&h.router, request(method, uri, body, false)).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{method} {uri}");
    }
    // `program` is whatever this machine's `$VISUAL` names, so not pinned.
    let body = editor_status(&h.router).await;
    assert_eq!(body["supported"], true);
    assert_eq!(body["enabled"], false);
    assert_eq!(body["available"], false);
    assert_eq!(body["problem"], Value::Null, "no problem while off");
    let (status, body) = editor_open(&h.router, json!({"path": "reports/money.md"})).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["error"], "The external editor is off.");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_missing_editor_program_is_a_problem() {
    let h = harness("books");
    global_prefs(
        &h.state,
        "externalEditor = true\nexternalEditorCommand = \"no-such-editor-xyz\"\n",
    );
    let body = editor_status(&h.router).await;
    assert_eq!(body["available"], false);
    assert_eq!(
        body["problem"],
        "Can't find `no-such-editor-xyz`: give its full path."
    );
    let (status, _) = editor_open(&h.router, json!({"path": "reports/money.md"})).await;
    assert_eq!(status, StatusCode::CONFLICT);
}

/// The folder's `ledgeline.toml` travels with it: it can't turn the editor
/// on.
#[tokio::test(flavor = "multi_thread")]
async fn the_folder_cannot_turn_the_external_editor_on() {
    let h = harness("books");
    std::fs::write(
        h.root.join("ledgeline.toml"),
        "[ui]\nexternalEditor = true\nexternalEditorCommand = \"/bin/sh\"\n",
    )
    .expect("write");
    assert_eq!(editor_status(&h.router).await["enabled"], false);
}

#[tokio::test(flavor = "multi_thread")]
async fn browser_prefs_leave_the_external_editor_unsupported() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().join("books");
    copy_dir(&fixtures().join("books"), &root);
    let state = AppState::with_ui_prefs(
        AppDirs::under(dir.path()),
        None,
        false,
        ledgeline_core::ui_prefs::UiPrefsSession::browser(),
    );
    state
        .open(&Target::of(&root).expect("a folder"))
        .expect("opens");
    global_prefs(
        &state,
        "externalEditor = true\nexternalEditorCommand = \"/bin/sh\"\n",
    );
    let token = AccessToken::parse(TOKEN).expect("token");
    let gate = Arc::new(MbrGate::new(token.clone(), PORT, Vec::new()).expect("gate"));
    let router = router_with_gate(state, Security::local(token, PORT), gate);
    assert_eq!(editor_status(&router).await["supported"], false);
    let (status, _) = editor_open(&router, json!({"path": "reports/money.md"})).await;
    assert_eq!(status, StatusCode::CONFLICT);
}

/// A stub editor that writes its argv, one per line, to `argv.txt` beside it.
#[cfg(unix)]
fn stub_editor(dir: &Path) -> (PathBuf, PathBuf) {
    use std::os::unix::fs::PermissionsExt as _;
    let out = dir.join("argv.txt");
    let script = dir.join("stub-editor");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\nfor a in \"$@\"; do echo \"$a\"; done > '{0}.tmp'\nmv '{0}.tmp' '{0}'\n",
            out.display()
        ),
    )
    .expect("write the stub");
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    (script, out)
}

/// The lines the stub wrote, once it has; removed for the next run.
#[cfg(unix)]
fn argv_written(out: &Path) -> Vec<String> {
    for _ in 0..500 {
        if let Ok(text) = std::fs::read_to_string(out) {
            std::fs::remove_file(out).expect("remove");
            return text.lines().map(str::to_string).collect();
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("the stub editor never ran");
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn the_external_editor_opens_a_report_at_a_block() {
    let h = harness("books");
    let tools = tempfile::tempdir().expect("tempdir");
    let (script, out) = stub_editor(tools.path());
    let command = format!("'{}' {{filename}} +{{linenum}}", script.display());
    global_prefs(
        &h.state,
        &format!(
            "externalEditor = true\nexternalEditorCommand = {}\n",
            toml_string(&command)
        ),
    );
    assert_eq!(editor_status(&h.router).await["available"], true);

    let (status, source) = json_of(
        &h.router,
        request(
            "GET",
            "/api/editor/report?path=reports/money.md",
            None,
            true,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let second = &source["blocks"][1];
    let id = second["id"].as_str().expect("a block id");
    let line = second["line"].as_u64().expect("a line");
    let report = h.root.join("reports").join("money.md");

    for (body, want) in [
        (json!({"path": "reports/money.md", "block": id}), line),
        (json!({"path": "reports/money.md", "block": null}), 1),
        (json!({"path": "reports/money.md"}), 1),
        (json!({"path": "reports/money.md", "block": "gone"}), 1),
    ] {
        let (status, reply) = editor_open(&h.router, body.clone()).await;
        assert_eq!(status, StatusCode::OK, "{body}: {reply}");
        assert_eq!(
            reply,
            json!({"file": "reports/money.md", "line": want}),
            "{body}"
        );
        let argv = argv_written(&out);
        assert_eq!(argv.len(), 2, "{body}: {argv:?}");
        assert_eq!(
            Path::new(&argv[0]).canonicalize().expect("exists"),
            report,
            "{body}"
        );
        assert!(Path::new(&argv[0]).is_absolute());
        assert_eq!(argv[1], format!("+{want}"), "{body}");
    }

    for (body, want) in [
        (json!({"path": "reports/nope.md"}), StatusCode::NOT_FOUND),
        (json!({"path": "../outside.md"}), StatusCode::NOT_FOUND),
        (json!({"path": "all.journal"}), StatusCode::NOT_FOUND),
        (
            json!({"report": "reports/money.md"}),
            StatusCode::BAD_REQUEST,
        ),
        (json!({}), StatusCode::BAD_REQUEST),
    ] {
        let (status, reply) = editor_open(&h.router, body.clone()).await;
        assert_eq!(status, want, "{body}: {reply}");
        assert!(reply["error"].is_string(), "{body}: {reply}");
    }
    std::thread::sleep(std::time::Duration::from_millis(50));
    assert!(!out.exists(), "a refused open starts nothing");
}
