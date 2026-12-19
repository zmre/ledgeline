//! The layout editor's routes, in-process over a scratch copy of the
//! `books` fixture, and the core's templates held to mbr-core's own MD1
//! check (the grammar the core mirrors).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt as _;
use ledgeline_shell::AppDirs;
use ledgeline_shell::security::{AccessToken, Security};
use reporter_core::Report;
use reporter_core::layout::{
    self, Area, Gap, GridLayout, Length, Milli, Track, explicit_areas, gap_text, to_template,
};
use serde_json::{Value, json};
use tower::ServiceExt as _;

use super::super::folder::Target;
use super::super::mbr::MbrGate;
use super::super::{AppState, router_with_gate};

const TOKEN: &str = "reporter-layout-test-token";
const PORT: u16 = 5185;
const HEALTH: &str = "reports/health.md";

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
    let router = router_with_gate(state, Security::local(token, PORT), gate);
    Harness {
        root: root.canonicalize().expect("canonical"),
        _dir: dir,
        router,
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
    let value = serde_json::from_slice(&bytes)
        .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned()));
    (status, value)
}

async fn read(h: &Harness) -> Value {
    let (status, body) = call(
        &h.router,
        "GET",
        &format!("/api/editor/layout?path={HEALTH}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body
}

/// What MBR (mbr-core itself) gives each section of `text`.
fn mbr_section_areas(text: &str) -> Vec<Option<String>> {
    let report = Report::parse(text);
    let template = report
        .frontmatter
        .grid_template
        .clone()
        .expect("a template");
    let grid = mbr_core::grid::GridLayout::new(&template, None).expect("MD1 accepts it");
    let explicit: HashMap<usize, String> = report
        .sections
        .iter()
        .enumerate()
        .filter_map(|(i, s)| layout::apply::section_area(s).map(|a| (i, a)))
        .collect();
    let areas = grid.section_areas(&explicit);
    let mut next = 0;
    (0..report.sections.len())
        .map(|i| {
            areas
                .area_for(i, &mut next)
                .filter(|a| *a != layout::AUTO)
                .map(str::to_string)
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn reads_the_layout_and_the_sections() {
    let h = harness();
    let body = read(&h).await;
    assert_eq!(
        body["template"],
        r#""runs weight" "habits habits" / 1fr 1fr"#
    );
    assert_eq!(body["compact"], body["template"]);
    assert_eq!(body["undrawable"], Value::Null);
    assert_eq!(body["layout"]["columns"], json!(["1fr", "1fr"]));
    assert_eq!(body["layout"]["areas"][2]["name"], "habits");
    assert_eq!(body["layout"]["areas"][2]["columns"], 2);
    let areas: Vec<&str> = body["sections"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["area"].as_str().unwrap_or("-"))
        .collect();
    assert_eq!(areas, ["runs", "weight", "habits"]);
    assert_eq!(body["sections"][0]["source"], "command");
    assert_eq!(
        body["sections"][0]["title"],
        "bal fitness:run -M -b 2026-09 -e 2026-12"
    );
    assert_eq!(body["sections"][1]["title"], "reg body:weight");
    assert!(body["revision"].is_string());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_template_route_compacts_and_refuses_bad_layouts() {
    let h = harness();
    let columns = vec!["1fr"; 12];
    let rows = vec!["auto"; 12];
    let layout = json!({
        "columns": columns, "rows": rows, "gap": "1rem",
        "areas": [
            {"name": "left", "row": 0, "column": 0, "rows": 2, "columns": 3},
            {"name": "main", "row": 0, "column": 3, "rows": 2, "columns": 6},
            {"name": "right", "row": 0, "column": 9, "rows": 2, "columns": 3},
        ],
    });
    let (status, body) = call(
        &h.router,
        "POST",
        "/api/editor/layout/template",
        Some(json!({"layout": layout})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["template"], r#""left main right" / 1fr 2fr 1fr"#);
    assert_eq!(body["gap"], "1rem");
    let overlapping = json!({"columns": ["1fr", "1fr"], "rows": ["auto"], "areas": [
        {"name": "a", "row": 0, "column": 0, "rows": 1, "columns": 2},
        {"name": "b", "row": 0, "column": 1, "rows": 1, "columns": 1},
    ]});
    let (status, body) = call(
        &h.router,
        "POST",
        "/api/editor/layout/template",
        Some(json!({"layout": overlapping})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body.to_string().contains("overlap"), "{body}");
}

#[tokio::test(flavor = "multi_thread")]
async fn saving_is_revision_checked_and_writes_only_the_attributes_needed() {
    let h = harness();
    let before = read(&h).await;
    let layout = json!({
        "columns": ["1fr", "1fr", "1fr"], "rows": ["auto", "auto"], "gap": "1rem",
        "areas": [
            {"name": "head", "row": 0, "column": 0, "rows": 1, "columns": 3},
            {"name": "left", "row": 1, "column": 0, "rows": 1, "columns": 2},
            {"name": "right", "row": 1, "column": 2, "rows": 1, "columns": 1},
        ],
    });
    let save = |revision: &Value, sections: Value| json!({"path": HEALTH, "revision": revision, "layout": layout, "sections": sections});
    let (status, _) = call(
        &h.router,
        "PUT",
        "/api/editor/layout",
        Some(save(&json!("stale"), json!(["head", "left", "right"]))),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    // Weight on top, runs on the left, habits on the right.
    let wanted = json!(["left", "head", "right"]);
    let (status, saved) = call(
        &h.router,
        "PUT",
        "/api/editor/layout",
        Some(save(&before["revision"], wanted)),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    let text = std::fs::read_to_string(h.root.join(HEALTH)).unwrap();
    assert!(
        text.contains(
            "grid-template: |\n  \"head head\"\n  \"left right\"\n  / 2fr 1fr\ngrid-gap: 1rem\n"
        ),
        "{text}"
    );
    assert_eq!(
        mbr_section_areas(&text),
        [
            Some("left".into()),
            Some("head".into()),
            Some("right".into())
        ]
    );
    // Only one section needed naming.
    assert_eq!(text.matches("{area=").count(), 1, "{text}");
    // The blocks are where they were.
    let blocks = |t: &str| {
        Report::parse(t)
            .blocks
            .iter()
            .map(|b| (b.section, b.body_text.clone()))
            .collect::<Vec<_>>()
    };
    let original = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/books")
            .join(HEALTH),
    )
    .unwrap();
    assert_eq!(blocks(&text), blocks(&original));
    // A wrong section count is refused with a reason.
    let after = read(&h).await;
    let (status, body) = call(
        &h.router,
        "PUT",
        "/api/editor/layout",
        Some(save(&after["revision"], json!(["head"]))),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body.to_string().contains("3 sections"), "{body}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_raw_fallback_is_held_to_md1() {
    let h = harness();
    let before = read(&h).await;
    let raw = |revision: &Value, template: &str| json!({"path": HEALTH, "revision": revision, "raw": {"template": template, "gap": "1rem 2rem"}});
    let (status, body) = call(
        &h.router,
        "PUT",
        "/api/editor/layout",
        Some(raw(&before["revision"], "\"a\"; background: url(x)")),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body.to_string().contains("may not contain"), "{body}");
    let (status, body) = call(
        &h.router,
        "PUT",
        "/api/editor/layout",
        Some(raw(
            &before["revision"],
            "\"runs weight\" \"habits habits\" / repeat(2, 1fr)",
        )),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let after = read(&h).await;
    assert_eq!(after["layout"], Value::Null);
    assert!(after["undrawable"].as_str().unwrap().contains("repeat()"));
    assert_eq!(after["gap"], "1rem 2rem");
    // Neither both nor neither.
    let (status, _) = call(
        &h.router,
        "PUT",
        "/api/editor/layout",
        Some(json!({"path": HEALTH, "revision": after["revision"]})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

/// Decisions 2026-12-09 (item 2): a snapshot write after the editor read
/// the layout doesn't make its save fail; a real change still does.
#[tokio::test(flavor = "multi_thread")]
async fn a_layout_save_after_a_snapshot_write_is_rebased() {
    let h = harness();
    let before = read(&h).await;
    let file = h.root.join(HEALTH);
    let text = std::fs::read_to_string(&file).unwrap();
    let id = Report::parse(&text).blocks[0].id.clone();
    let snapshotted = format!(
        "{text}{}<!-- ledgeline-report:images -->\n[{id}]: data:image/svg+xml;base64,AAA\n<!-- /ledgeline-report:images -->\n",
        if text.ends_with('\n') { "" } else { "\n" }
    );
    std::fs::write(&file, &snapshotted).unwrap();
    let raw = |revision: &Value| json!({"path": HEALTH, "revision": revision, "raw": {"template": "\"a b\"", "gap": "1rem"}});
    let (status, body) = call(
        &h.router,
        "PUT",
        "/api/editor/layout",
        Some(raw(&before["revision"])),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let written = std::fs::read_to_string(&file).unwrap();
    assert!(written.contains("base64,AAA"), "{written}");
    assert!(written.contains("grid-template: '\"a b\"'"), "{written}");
    // An outside edit to the prose: a conflict.
    std::fs::write(&file, format!("{written}\nMore.\n")).unwrap();
    let after = body["revision"].clone();
    let (status, _) = call(&h.router, "PUT", "/api/editor/layout", Some(raw(&after))).await;
    assert_eq!(status, StatusCode::CONFLICT);
}

fn track(kind: usize) -> Track {
    match kind {
        0 => Track::FR,
        1 => Track::Auto,
        2 => Track::Px(Milli(120_000)),
        _ => Track::Rem(Milli(1250)),
    }
}

/// Deterministic layouts: a small LCG drives track kinds and rectangles.
fn layouts() -> Vec<GridLayout> {
    let mut seed: u64 = 0x5eed_1a40;
    let mut next = |n: usize| {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        usize::try_from((seed >> 33) % n as u64).unwrap_or(0)
    };
    let mut out = Vec::new();
    for _ in 0..400 {
        let (columns, rows) = (1 + next(12), 1 + next(12));
        let column_tracks: Vec<Track> = (0..columns).map(|_| track(next(4))).collect();
        let row_tracks: Vec<Track> = (0..rows).map(|_| track(next(4))).collect();
        let mut areas: Vec<Area> = Vec::new();
        for i in 0..next(8) {
            let (row, column) = (next(rows), next(columns));
            let candidate = Area {
                name: format!("area-{i}"),
                row,
                column,
                rows: 1 + next(rows - row),
                columns: 1 + next(columns - column),
            };
            let free = areas.iter().all(|a| {
                a.row >= candidate.row + candidate.rows
                    || candidate.row >= a.row + a.rows
                    || a.column >= candidate.column + candidate.columns
                    || candidate.column >= a.column + a.columns
            });
            if free {
                areas.push(candidate);
            }
        }
        let gap = (next(2) == 0).then_some(Gap {
            row: Length::Rem(Milli(1000)),
            column: Length::Px(Milli(8000)),
        });
        out.push(GridLayout::new(column_tracks, row_tracks, areas, gap).expect("valid"));
    }
    out
}

#[test]
fn every_template_the_editor_writes_passes_mbrs_own_check() {
    for layout in layouts() {
        let template = to_template(&layout);
        let gap = layout.gap().map(gap_text);
        let grid = mbr_core::grid::GridLayout::new(&template, gap.as_deref())
            .unwrap_or_else(|e| panic!("{template}: {e}"));
        assert_eq!(grid.areas(), layout.area_names().as_slice(), "{template}");
        // And MBR's section order agrees with the assignment's.
        let names = layout.area_names();
        let wanted: Vec<Option<String>> = names.iter().rev().cloned().map(Some).collect();
        let explicit = explicit_areas(&names, &wanted).expect("assignable");
        let claimed: HashMap<usize, String> = explicit
            .iter()
            .enumerate()
            .filter_map(|(i, a)| a.clone().map(|a| (i, a)))
            .collect();
        let areas = grid.section_areas(&claimed);
        let mut cursor = 0;
        let got: Vec<Option<String>> = (0..wanted.len())
            .map(|i| areas.area_for(i, &mut cursor).map(str::to_string))
            .collect();
        assert_eq!(got, wanted, "{template}");
    }
}

#[test]
fn the_md1_mirror_agrees_with_mbr() {
    for value in [
        "\"a b\" \"c c\"",
        "'head head' 'side main' / 1fr 3fr",
        "\"a a .\" 200px \"b c c\" minmax(10rem, 1fr) / repeat(3, 1fr)",
        "[top] \"a\" auto [bottom] / [left] 50% [right]",
        "auto 1fr / repeat(auto-fit, minmax(12rem, 1fr))",
        "none",
        "",
        "\"a\"; background: red",
        "url(x.png)",
        "image(\"x\")",
        "\"a\" } body { color: red",
        "\"a\" \\3b",
        "\"a\" !important",
        "\"a\" /* hi */",
        "\"a<b\"",
        "\"a\" 1fr)",
        "repeat(2, 1fr",
        "\"a b",
        "\"a; b\"",
        "\"a\" [x [y]]",
        "minmax(\"a\", 1fr)",
    ] {
        assert_eq!(
            layout::check_md1("grid-template", value, true).is_ok(),
            mbr_core::grid::GridLayout::new(value, None).is_ok(),
            "{value:?}"
        );
    }
    for gap in [
        "1rem",
        "1rem calc(2% + 4px)",
        "\"x\"",
        "1rem; color: red",
        "",
    ] {
        assert_eq!(
            layout::check_md1("grid-gap", gap, false).is_ok(),
            mbr_core::grid::GridLayout::new("\"a\"", Some(gap)).is_ok(),
            "{gap:?}"
        );
    }
}
