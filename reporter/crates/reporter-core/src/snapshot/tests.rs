use std::fs;
use std::path::Path;

use ledgeline_core::Dec;
use ledgeline_core::model::{AmountStyle, CommoditySide};
use ledgeline_core::vault::VaultPath;
use proptest::prelude::*;

use super::*;
use crate::render::{RenderContext, ThemeMode, render_block};
use crate::report::strip_snapshots;
use crate::root::ReportRoot;
use crate::table::{Cell, Column, Mixed, Quantity, Row, Show, Styles, TableKind};

const NOW: &str = "2026-12-07T10:00:00-07:00";

fn now() -> String {
    NOW.to_string()
}

fn money() -> DataTable {
    let mut styles = Styles::default();
    styles.learn(
        "$",
        &AmountStyle {
            side: CommoditySide::Left,
            spaced: false,
            decimal_mark: Some('.'),
            digit_groups: None,
            precision: 2,
        },
    );
    let cell = |cents: i128| {
        Cell::amount(Mixed::new([Quantity {
            commodity: "$".to_string(),
            value: Dec::new(cents, 2),
        }]))
    };
    DataTable {
        kind: TableKind::Balance,
        title: None,
        row_header: "Account".to_string(),
        fields: Vec::new(),
        columns: vec![Column {
            label: "Amount".to_string(),
            period: None,
            unsummed: false,
        }],
        rows: ["blue", "red"]
            .iter()
            .zip([12_000, 3_050])
            .map(|(name, cents)| Row {
                name: (*name).to_string(),
                label: (*name).to_string(),
                depth: None,
                section: None,
                fields: Vec::new(),
                detail: None,
                cells: vec![cell(cents)],
                total: None,
                average: None,
            })
            .collect(),
        sections: Vec::new(),
        totals: None,
        show: Show::default(),
        styles,
        converted: None,
    }
}

/// Every block in `report` rendered over the same table.
fn outcomes(report: &Report) -> BTreeMap<String, Outcome> {
    let table = money();
    report
        .blocks
        .iter()
        .map(|block| {
            let mut ctx = RenderContext {
                theme: ThemeMode::Snapshot,
                today: Some("2026-12-07".to_string()),
                ..RenderContext::new(block.id.clone())
            };
            ctx.templates.insert(
                "blocks/kpi.html".to_string(),
                Ok("{% for r in rows %}<p class=\"lr-kpi\">{{ r.label }}: {{ r.total.value | format_amount }}</p>\n\n{% endfor %}".to_string()),
            );
            let outcome = if block.body_text.contains("fail") {
                Outcome::Failed("hledger: bad\n\n  | <script> *here*".to_string())
            } else {
                Outcome::rendered(render_block(&block.body, &table, &ctx), table.clone())
            };
            (block.id.clone(), outcome)
        })
        .collect()
}

fn request(images: SnapshotImages) -> Request<'static> {
    Request {
        images,
        report_stem: "money report",
        now: &now,
    }
}

fn run(text: &str, images: SnapshotImages) -> Embedded {
    let report = Report::parse(text);
    embed(&report, &outcomes(&report), &request(images)).expect("embeds")
}

const DOC: &str = "\
---
type: report
title: Money
---

Intro.

```ledgeline-report
bal expenses --pivot color

Pie
```

Between.

```ledgeline-report
bal expenses
```

```ledgeline-report
bal fail
```

```ledgeline-report
bal expenses

Template file=blocks/kpi.html
```

The end.
";

#[test]
fn the_format_as_written() {
    let out = run(DOC, SnapshotImages::Inline);
    assert!(out.changed);
    let text = &out.text;
    assert!(
        text.contains("title: Money\nmodified: 2026-12-07T10:00:00-07:00\n---\n"),
        "{text}"
    );
    let report = Report::parse(text);
    let [pie, table, failed, template] = report.blocks.as_slice() else {
        panic!("{:?}", report.blocks);
    };
    // The chart: image first, then the table as data; directly after the fence.
    let region = &text[report.snapshot(&pie.id).unwrap().span.clone()];
    assert!(text[..report.snapshot(&pie.id).unwrap().span.start].ends_with("Pie\n```\n"));
    let expected_start = format!("<!-- ledgeline-report:begin {0} -->\n![", pie.id);
    assert!(region.starts_with(&expected_start), "{region}");
    assert!(region.contains(&format!("][{}]\n\n<!-- ledgeline-report:data -->\n| Account | Amount |\n| --- | ---: |\n| blue | $120.00 |\n| red | $30.50 |\n\n<!-- /ledgeline-report:data -->\n<!-- ledgeline-report:end {0} -->\n", pie.id)), "{region}");
    // The table: no data markers.
    let region = &text[report.snapshot(&table.id).unwrap().span.clone()];
    assert_eq!(
        region,
        format!(
            "<!-- ledgeline-report:begin {0} -->\n| Account | Amount |\n| --- | ---: |\n| blue | $120.00 |\n| red | $30.50 |\n\n<!-- ledgeline-report:end {0} -->\n",
            table.id
        )
    );
    // The error: a caution callout, its text escaped.
    let region = &text[report.snapshot(&failed.id).unwrap().span.clone()];
    assert!(region.contains("\n> [!CAUTION]\n> hledger: bad\n>\n>   \\| \\<script\\> \\*here\\*\n<!-- ledgeline-report:end"), "{region}");
    // The template: its HTML inline, one HTML block, then the table as data.
    let region = &text[report.snapshot(&template.id).unwrap().span.clone()];
    assert!(region.contains("-->\n<div class=\"lr-template\">\n<p class=\"lr-kpi\">blue: $120.00</p>\n<p class=\"lr-kpi\">red: $30.50</p>\n</div>\n\n<!-- ledgeline-report:data -->\n"), "{region}");
    // One images region at the end, a data URI for the one chart.
    let images = report.snapshots.images().unwrap();
    assert_eq!(images.span.end, text.len());
    let defs = &text[images.inner.clone()];
    assert!(
        defs.starts_with(&format!("[{}]: data:image/svg+xml;base64,PHN2Zy", pie.id)),
        "{defs}"
    );
    assert_eq!(defs.lines().count(), 1);
    assert!(text.contains("The end.\n<!-- ledgeline-report:images -->\n"));
    assert!(out.files.is_empty() && out.referenced.is_empty());
    // Reading it back finds the same four blocks, nothing from the regions.
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
    assert_eq!(Report::parse(DOC).blocks.len(), 4);
}

#[test]
fn a_second_run_changes_nothing_and_stripping_gives_the_source_back() {
    for mode in [SnapshotImages::Inline, SnapshotImages::Files] {
        let first = run(DOC, mode);
        let second = run(&first.text, mode);
        assert!(!second.changed);
        assert_eq!(second.text, first.text);
        let without_modified = first.text.replace(&format!("modified: {NOW}\n"), "");
        assert_eq!(strip_snapshots(&without_modified), DOC);
    }
}

#[test]
fn modified_is_replaced_in_place_and_only_when_the_body_changes() {
    let doc = DOC.replace("title: Money\n", "modified: 2020-01-01\ntitle: Money\n");
    let out = run(&doc, SnapshotImages::Inline);
    assert!(
        out.text
            .contains("---\ntype: report\nmodified: 2026-12-07T10:00:00-07:00\ntitle: Money\n---")
    );
    let later = Report::parse(&out.text);
    let again = embed(
        &later,
        &outcomes(&later),
        &Request {
            now: &|| "2030-01-01T00:00:00Z".to_string(),
            ..request(SnapshotImages::Inline)
        },
    )
    .unwrap();
    assert!(!again.changed);
    assert!(again.text.contains(NOW));
}

#[test]
fn crlf_reports_get_crlf_regions() {
    let doc = DOC.replace('\n', "\r\n");
    let out = run(&doc, SnapshotImages::Inline);
    assert!(
        !out.text.replace("\r\n", "").contains('\n'),
        "a bare LF slipped in"
    );
    assert!(
        out.text
            .contains("modified: 2026-12-07T10:00:00-07:00\r\n---\r\n")
    );
    assert!(!run(&out.text, SnapshotImages::Inline).changed);
    let stripped = strip_snapshots(&out.text).replace(&format!("modified: {NOW}\r\n"), "");
    assert_eq!(stripped, doc);
}

#[test]
fn moved_regions_are_replaced_where_they_are_and_dead_ones_removed() {
    let first = run(DOC, SnapshotImages::Inline).text;
    let report = Report::parse(&first);
    let table_id = report.blocks[1].id.clone();
    let span = report.snapshot(&table_id).unwrap().span.clone();
    let region = first[span.clone()].replace("$120.00", "$1.00");
    // Move the (stale) table region to after "Intro." and add a dead region.
    let mut moved = first.clone();
    moved.replace_range(span, "");
    let moved = moved.replacen("Intro.\n", &format!("Intro.\n{region}<!-- ledgeline-report:begin lr-dead0000 -->\ngone\n<!-- ledgeline-report:end lr-dead0000 -->\n"), 1);
    let out = run(&moved, SnapshotImages::Inline);
    assert!(out.changed);
    assert!(!out.text.contains("lr-dead0000") && !out.text.contains("gone"));
    let after = Report::parse(&out.text);
    let at = after.snapshot(&table_id).unwrap().span.start;
    assert!(
        out.text[..at].ends_with("Intro.\n"),
        "replaced where it was moved to"
    );
    assert!(out.text[after.snapshot(&table_id).unwrap().span.clone()].contains("$120.00"));
}

#[test]
fn removing_every_chart_removes_the_images_region_and_duplicates_go() {
    let first = run(DOC, SnapshotImages::Inline).text;
    let no_pie = first.replacen("\nPie\n", "\n", 1);
    let out = run(&no_pie, SnapshotImages::Inline);
    assert!(
        !out.text.contains("ledgeline-report:images"),
        "{}",
        out.text
    );
    // The pie block now has a new id; its old region is gone too.
    assert_eq!(Report::parse(&out.text).snapshots.regions.len(), 4);
    let report = Report::parse(&out.text);
    let dup = report.snapshot(&report.blocks[1].id).unwrap().span.clone();
    let doubled = format!("{}{}", out.text, &out.text[dup]);
    let fixed = run(&doubled, SnapshotImages::Inline);
    assert_eq!(fixed.text, out.text);
}

#[test]
fn malformed_markers_stop_everything() {
    let doc = format!("{DOC}\n<!-- ledgeline-report:begin lr-1 -->\nkeep me\n");
    let report = Report::parse(&doc);
    let error = embed(
        &report,
        &outcomes(&report),
        &request(SnapshotImages::Inline),
    )
    .unwrap_err();
    assert!(error.to_string().contains("no end marker"), "{error}");
}

#[test]
fn nested_unterminated_and_unrun_blocks_are_left_alone() {
    let doc = "---\ntype: report\n---\n\n- item\n\n  ```ledgeline-report\n  bal x\n  ```\n\n```ledgeline-report\nbal open\n";
    let out = run(doc, SnapshotImages::Inline);
    assert!(!out.changed);
    assert_eq!(out.text, doc);
    assert_eq!(out.warnings.len(), 2, "{:?}", out.warnings);
    assert!(out.warnings[0].message.contains("inside a list or quote"));
    assert!(out.warnings[1].message.contains("never closed"));
    // A block with no outcome keeps its region and its image definition.
    let first = run(DOC, SnapshotImages::Files).text;
    let report = Report::parse(&first);
    let mut some = outcomes(&report);
    let pie = report.blocks[0].id.clone();
    some.remove(&pie);
    let out = embed(&report, &some, &request(SnapshotImages::Inline)).unwrap();
    assert!(!out.changed, "{}", out.text);
    assert!(out.referenced.contains(&pie), "its file is still linked");
}

#[test]
fn oversized_charts_embed_the_table_only() {
    let report = Report::parse(DOC);
    let mut all = outcomes(&report);
    let pie = report.blocks[0].id.clone();
    if let Some(Outcome::Rendered(done)) = all.get_mut(&pie) {
        done.render.svg = Some(format!("<svg>{}</svg>", "x".repeat(MAX_SVG_BYTES)));
    }
    let out = embed(&report, &all, &request(SnapshotImages::Inline)).unwrap();
    assert!(!out.text.contains("ledgeline-report:images"));
    assert!(!out.text.contains(&format!("][{pie}]")));
    assert!(
        out.warnings[0]
            .message
            .contains("over the snapshot limit of 200 KB"),
        "{:?}",
        out.warnings
    );
}

#[test]
fn files_mode_links_are_encoded_relative_paths() {
    let out = run(DOC, SnapshotImages::Files);
    let pie = Report::parse(DOC).blocks[0].id.clone();
    assert!(
        out.text
            .contains(&format!("[{pie}]: money%20report.snapshots/{pie}.svg\n")),
        "{}",
        out.text
    );
    assert!(out.files[&pie].starts_with("<svg"));
    assert!(out.files[&pie].ends_with("</svg>\n"));
    assert_eq!(out.referenced, BTreeSet::from([pie]));
    assert_eq!(
        file_link("Q1 (draft) ü", "lr-1"),
        "Q1%20%28draft%29%20%C3%BC.snapshots/lr-1.svg"
    );
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(96))]

    /// Any arrangement of prose, blocks and stray rules: embedding is
    /// idempotent and stripping gives the source back.
    #[test]
    fn embedding_is_idempotent_and_strips_back(
        parts in prop::collection::vec(prop_oneof![
            "[a-zA-Z ,.]{0,30}".prop_map(|s| format!("{s}\n")),
            Just("\n".to_string()),
            Just("---\n".to_string()),
            Just("# Heading\n".to_string()),
            Just("> quote\n".to_string()),
            Just("| a | b |\n| - | - |\n| 1 | 2 |\n".to_string()),
            Just("```ledgeline-report\nbal expenses\n\nPie\n```\n".to_string()),
            Just("```ledgeline-report\nbal expenses\n```\n".to_string()),
            Just("```ledgeline-report\nbal fail\n```\n".to_string()),
            Just("~~~ledgeline-report\nbal expenses -M\n\nBar\n~~~\n".to_string()),
            Just("```text\n<!-- ledgeline-report:begin lr-x -->\n```\n".to_string()),
        ], 0..10),
        files in any::<bool>(),
    ) {
        let doc = format!("---\ntype: report\n---\n\n{}", parts.concat());
        let mode = if files { SnapshotImages::Files } else { SnapshotImages::Inline };
        let first = run(&doc, mode);
        let second = run(&first.text, mode);
        prop_assert!(!second.changed, "{}", first.text);
        prop_assert_eq!(&second.text, &first.text);
        let back = first.text.replacen(&format!("modified: {NOW}\n"), "", 1);
        prop_assert_eq!(strip_snapshots(&back).into_owned(), doc.clone());
        prop_assert_eq!(Report::parse(&first.text).blocks.len(), Report::parse(&doc).blocks.len());
    }
}

// ---- the store, on a real folder ----

fn root_with(files: &[(&str, &str)]) -> (tempfile::TempDir, ReportRoot) {
    let dir = tempfile::tempdir().unwrap();
    for (path, text) in files {
        let path = dir.path().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    let canonical = fs::canonicalize(dir.path()).unwrap();
    (dir, ReportRoot::local(&canonical))
}

fn vp(path: &str) -> VaultPath {
    VaultPath::new(path).unwrap()
}

/// Read, embed and write one report, as the CLI does.
fn update(root: &ReportRoot, path: &str, dry: bool) -> Result<Changes, StoreError> {
    let path = vp(path);
    let (bytes, revision) = root.vault().read_pinned(&path, None).unwrap();
    let report = Report::parse(&String::from_utf8(bytes).unwrap());
    let images = resolve_images(&report, root, None);
    let stem = store::report_stem(&path).unwrap();
    let embedded = embed(
        &report,
        &outcomes(&report),
        &Request {
            images,
            report_stem: &stem,
            now: &now,
        },
    )
    .unwrap();
    let mut changes = Changes::default();
    write(root, &path, &revision, &embedded, dry, &mut changes).map(|()| changes)
}

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .map(|d| {
            d.map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

const FILES_DOC: &str = "\
---
type: report
snapshot-images: files
---

```ledgeline-report
bal expenses

Pie
```

```ledgeline-report
bal expenses -M

Bar
```
";

#[test]
fn files_mode_writes_only_changed_files_and_cleans_up() {
    let (dir, root) = root_with(&[
        ("reports/money.md", FILES_DOC),
        ("reports/money.snapshots/notes.txt", "mine"),
        ("reports/money.snapshots/lr-stale000.svg", "<svg/>"),
    ]);
    let folder = dir.path().join("reports/money.snapshots");
    let changes = update(&root, "reports/money.md", false).unwrap();
    assert!(changes.report);
    assert_eq!(changes.written.len(), 2);
    assert_eq!(
        changes.removed,
        vec![vp("reports/money.snapshots/lr-stale000.svg")]
    );
    let report = Report::parse(&fs::read_to_string(dir.path().join("reports/money.md")).unwrap());
    let (pie, bar) = (report.blocks[0].id.clone(), report.blocks[1].id.clone());
    let mut expected = vec![
        format!("{bar}.svg"),
        format!("{pie}.svg"),
        "notes.txt".to_string(),
    ];
    expected.sort();
    assert_eq!(names(&folder), expected);

    // Nothing changed: nothing written, not even the SVGs.
    let mtime = fs::metadata(folder.join(format!("{pie}.svg")))
        .unwrap()
        .modified()
        .unwrap();
    let again = update(&root, "reports/money.md", false).unwrap();
    assert!(again.is_empty(), "{again:?}");
    assert_eq!(
        fs::metadata(folder.join(format!("{pie}.svg")))
            .unwrap()
            .modified()
            .unwrap(),
        mtime
    );
    assert!(update(&root, "reports/money.md", true).unwrap().is_empty());

    // Removing a block deletes its SVG on the next update.
    let text = fs::read_to_string(dir.path().join("reports/money.md")).unwrap();
    let fence = "```ledgeline-report\nbal expenses -M\n\nBar\n```\n";
    fs::write(
        dir.path().join("reports/money.md"),
        text.replacen(fence, "", 1),
    )
    .unwrap();
    let changes = update(&root, "reports/money.md", false).unwrap();
    assert_eq!(
        changes.removed,
        vec![vp(&format!("reports/money.snapshots/{bar}.svg"))]
    );
    assert_eq!(names(&folder).len(), 2);

    // Switching to inline empties the folder of SVGs; the other file stays,
    // so the folder does too.
    let text = fs::read_to_string(dir.path().join("reports/money.md")).unwrap();
    fs::write(
        dir.path().join("reports/money.md"),
        text.replace("snapshot-images: files\n", ""),
    )
    .unwrap();
    let changes = update(&root, "reports/money.md", false).unwrap();
    assert!(changes.report);
    assert_eq!(changes.folder_removed, None);
    assert_eq!(names(&folder), vec!["notes.txt"]);
    assert!(
        fs::read_to_string(dir.path().join("reports/money.md"))
            .unwrap()
            .contains("data:image/svg+xml;base64,")
    );

    // Without the other file the next switch back and forth removes the folder.
    fs::remove_file(folder.join("notes.txt")).unwrap();
    let changes = update(&root, "reports/money.md", false).unwrap();
    assert_eq!(changes.folder_removed, Some(vp("reports/money.snapshots")));
    assert!(!folder.exists());
}

#[test]
fn the_ledgeline_toml_setting_picks_files_mode() {
    let doc = FILES_DOC.replace("snapshot-images: files\n", "");
    let (dir, root) = root_with(&[
        ("r.md", &doc),
        (
            "ledgeline.toml",
            "[reporter]\nsnapshot-images = \"files\"\n",
        ),
    ]);
    update(&root, "r.md", false).unwrap();
    assert_eq!(names(&dir.path().join("r.snapshots")).len(), 2);
    assert_eq!(
        fs::read_to_string(dir.path().join("ledgeline.toml")).unwrap(),
        "[reporter]\nsnapshot-images = \"files\"\n"
    );
}

// The precedence: frontmatter, then a hand-made `ledgeline.toml`, then the
// app's global preference (the `fallback`), then `inline`.
#[test]
fn image_mode_precedence_ends_with_the_preference() {
    let bare = FILES_DOC.replace("snapshot-images: files\n", "");
    let (_dir, plain) = root_with(&[("r.md", &bare)]);
    let report = Report::parse(&bare);
    assert_eq!(
        resolve_images(&report, &plain, None),
        SnapshotImages::Inline
    );
    assert_eq!(
        resolve_images(&report, &plain, Some(SnapshotImages::Files)),
        SnapshotImages::Files
    );
    let (_dir, inline_toml) = root_with(&[
        ("r.md", &bare),
        (
            "ledgeline.toml",
            "[reporter]\nsnapshot-images = \"inline\"\n",
        ),
    ]);
    assert_eq!(
        resolve_images(&report, &inline_toml, Some(SnapshotImages::Files)),
        SnapshotImages::Inline,
        "the folder's setting beats the preference"
    );
    let files = Report::parse(FILES_DOC);
    assert_eq!(
        resolve_images(&files, &inline_toml, Some(SnapshotImages::Inline)),
        SnapshotImages::Files,
        "the frontmatter beats both"
    );
}

#[test]
fn a_concurrent_edit_wins() {
    let (dir, root) = root_with(&[("r.md", FILES_DOC)]);
    let path = vp("r.md");
    let (bytes, revision) = root.vault().read_pinned(&path, None).unwrap();
    let report = Report::parse(&String::from_utf8(bytes).unwrap());
    let embedded = embed(
        &report,
        &outcomes(&report),
        &Request {
            images: SnapshotImages::Files,
            report_stem: "r",
            now: &now,
        },
    )
    .unwrap();
    fs::write(
        dir.path().join("r.md"),
        format!("{FILES_DOC}\nTyped meanwhile.\n"),
    )
    .unwrap();
    let mut changes = Changes::default();
    let error = write(&root, &path, &revision, &embedded, false, &mut changes).unwrap_err();
    assert_eq!(error, StoreError::Changed("r.md".to_string()));
    assert!(error.to_string().contains("changed on disk"), "{error}");
    // The images went first, and the caller is told so.
    assert!(!changes.report);
    assert_eq!(changes.written.len(), 2);
    assert!(
        fs::read_to_string(dir.path().join("r.md"))
            .unwrap()
            .ends_with("Typed meanwhile.\n")
    );
}

#[test]
fn orphans_are_listed_and_pruned_only_on_request() {
    let (dir, root) = root_with(&[("reports/money.md", FILES_DOC)]);
    update(&root, "reports/money.md", false).unwrap();
    assert_eq!(orphan_folders(&root).0, Vec::<VaultPath>::new());
    fs::rename(
        dir.path().join("reports/money.md"),
        dir.path().join("reports/cash.md"),
    )
    .unwrap();
    fs::write(dir.path().join("reports/money.snapshots/keep.txt"), "mine").unwrap();
    let (orphans, truncated) = orphan_folders(&root);
    assert_eq!(orphans, vec![vp("reports/money.snapshots")]);
    assert!(!truncated);
    // An update of the renamed report never touches the old folder.
    update(&root, "reports/cash.md", false).unwrap();
    assert_eq!(names(&dir.path().join("reports/money.snapshots")).len(), 3);
    let prune = |folder: &VaultPath, dry: bool| {
        let mut changes = Changes::default();
        prune_folder(&root, folder, dry, &mut changes).map(|()| changes)
    };
    let dry = prune(&orphans[0], true).unwrap();
    assert_eq!(dry.removed.len(), 2);
    assert_eq!(names(&dir.path().join("reports/money.snapshots")).len(), 3);
    let done = prune(&orphans[0], false).unwrap();
    assert_eq!(done.removed.len(), 2);
    assert_eq!(done.folder_removed, None, "keep.txt stays");
    assert_eq!(
        names(&dir.path().join("reports/money.snapshots")),
        vec!["keep.txt"]
    );
    assert!(orphan_folders(&root).0.is_empty());
    assert!(prune(&vp("reports"), false).is_err());
}

#[cfg(unix)]
#[test]
fn links_are_never_written_through_or_cleaned() {
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("lr-aaaa0000.svg"), "theirs").unwrap();
    let (dir, root) = root_with(&[("r.md", FILES_DOC)]);
    std::os::unix::fs::symlink(outside.path(), dir.path().join("r.snapshots")).unwrap();
    let error = update(&root, "r.md", false).unwrap_err();
    assert!(
        matches!(error, StoreError::Refused(_) | StoreError::InTheWay { .. }),
        "{error:?}"
    );
    assert_eq!(names(outside.path()), vec!["lr-aaaa0000.svg"]);
    assert_eq!(
        fs::read_to_string(dir.path().join("r.md")).unwrap(),
        FILES_DOC
    );
    // Inline mode still cleans "its" folder: a link is not its folder.
    fs::write(
        dir.path().join("r.md"),
        FILES_DOC.replace("snapshot-images: files\n", ""),
    )
    .unwrap();
    update(&root, "r.md", false).unwrap();
    assert_eq!(names(outside.path()), vec!["lr-aaaa0000.svg"]);
    // A link named like a snapshot file inside a real folder is left alone.
    fs::remove_file(dir.path().join("r.snapshots")).unwrap();
    fs::create_dir(dir.path().join("r.snapshots")).unwrap();
    std::os::unix::fs::symlink(
        outside.path().join("lr-aaaa0000.svg"),
        dir.path().join("r.snapshots/lr-bbbb0000.svg"),
    )
    .unwrap();
    let changes = update(&root, "r.md", false).unwrap();
    assert!(changes.removed.is_empty());
    assert!(dir.path().join("r.snapshots/lr-bbbb0000.svg").is_symlink());
}

#[test]
fn snapshot_file_names() {
    assert_eq!(
        store::snapshot_file_id("lr-3f2a91c0.svg"),
        Some("lr-3f2a91c0")
    );
    assert_eq!(store::snapshot_file_id("lr-kpi-2.svg"), Some("lr-kpi-2"));
    for name in [
        "lr-.svg",
        "lr-A.svg",
        "x.svg",
        "lr-1.svg.bak",
        "lr-1.png",
        "lr-a b.svg",
    ] {
        assert_eq!(store::snapshot_file_id(name), None, "{name}");
    }
    assert_eq!(store::report_stem(&vp("a/b.c.md")).as_deref(), Some("b.c"));
    assert_eq!(snapshots_folder(&vp("a/b.md")), Some(vp("a/b.snapshots")));
    assert_eq!(snapshots_folder(&vp("b.md")), Some(vp("b.snapshots")));
}

/// Decisions 2026-12-09 (item 2): what a snapshot write changes is never an
/// editor conflict, and a whole-text draft over the old file keeps the
/// user's change and takes the new snapshots.
#[test]
fn a_snapshot_write_is_not_an_editor_conflict() {
    use crate::edit::rebase::{differs_only_in_snapshots, rebase_text};
    for images in [SnapshotImages::Inline, SnapshotImages::Files] {
        let first = run(DOC, images).text;
        assert!(differs_only_in_snapshots(DOC, &first));
        let draft = DOC.replace("Between.", "Between, edited.");
        let rebased = rebase_text(DOC, &draft, &first).expect("only snapshots changed");
        assert_eq!(rebased, first.replace("Between.", "Between, edited."));
        // The block edited instead: a real change, not rebased here.
        assert!(!differs_only_in_snapshots(
            DOC,
            &first.replace("Pie", "Bar")
        ));
    }
}
