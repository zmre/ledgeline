use proptest::prelude::*;

use super::create::{
    Found, GALLERY, Preset, duplicate_text, file_name_for, gallery_copy, preset_text, starter_text,
    starters, tracker_blocks,
};
use super::*;
use crate::grammar::{NoArgsFiles, normalise};
use crate::report::Report;

const DOC: &str = "---
type: report
title: T
---

# T

Intro.

```ledgeline-report
bal expenses

Pie
```

Between.

```ledgeline-report
bal income -M
```

---

```ledgeline-report
reg assets
```
";

fn bodies(text: &str) -> Vec<String> {
    Report::parse(text)
        .blocks
        .iter()
        .map(|b| normalise(&b.body_text))
        .collect()
}

fn id_of(text: &str, n: usize) -> String {
    Report::parse(text).blocks[n].id.clone()
}

#[test]
fn rewrite_changes_only_the_body() {
    let id = id_of(DOC, 1);
    let out = rewrite_block(DOC, &id, "bal income -Q\n\nBar\n").unwrap();
    assert_eq!(
        out,
        DOC.replace(
            "```ledgeline-report\nbal income -M\n```",
            "```ledgeline-report\nbal income -Q\n\nBar\n```"
        )
    );
    // A fenced body is unwrapped; CRLF files keep CRLF.
    let crlf = DOC.replace('\n', "\r\n");
    let out = rewrite_block(&crlf, &id, "```ledgeline-report\nbal x\n```").unwrap();
    assert!(out.contains("```ledgeline-report\r\nbal x\r\n```"));
    assert!(!out.contains("bal x\n```"));
}

#[test]
fn rewrite_refuses_what_it_cant_do() {
    let id = id_of(DOC, 0);
    assert_eq!(
        rewrite_block(DOC, "lr-nope", "bal"),
        Err(EditError::NoBlock("lr-nope".into()))
    );
    assert_eq!(rewrite_block(DOC, &id, "  \n"), Err(EditError::EmptyBody));
    assert!(matches!(
        rewrite_block(DOC, &id, "bal\n```\nx"),
        Err(EditError::FenceInBody(_))
    ));
    let nested = "---\ntype: report\n---\n\n> ```ledgeline-report\n> bal\n> ```\n";
    let nid = id_of(nested, 0);
    assert_eq!(
        rewrite_block(nested, &nid, "bal x"),
        Err(EditError::Nested(nid))
    );
    let open = "---\ntype: report\n---\n\n```ledgeline-report\nbal\n";
    let oid = id_of(open, 0);
    assert_eq!(
        rewrite_block(open, &oid, "bal x"),
        Err(EditError::Unclosed(oid))
    );
}

#[test]
fn rewrite_drops_the_old_snapshot_and_its_image() {
    let id = id_of(DOC, 0);
    let with_snapshot = DOC.replace(
        "Pie\n```\n",
        &format!(
            "Pie\n```\n<!-- ledgeline-report:begin {id} -->\n![x][{id}]\n<!-- ledgeline-report:end {id} -->\n"
        ),
    ) + &format!(
        "\n<!-- ledgeline-report:images -->\n[{id}]: x.snapshots/{id}.svg\n<!-- /ledgeline-report:images -->\n"
    );
    let report = Report::parse(&with_snapshot);
    assert!(report.snapshot(&id).is_some());
    let edited = rewrite_block_edit(&with_snapshot, &id, "bal expenses -M\n\nPie\n").unwrap();
    assert!(!edited.text.contains("ledgeline-report:begin"));
    assert!(!edited.text.contains("ledgeline-report:images"));
    assert_ne!(edited.id.as_deref(), Some(id.as_str()));
    // An id pinned with `id=` keeps its snapshot.
    let pinned = with_snapshot.replace("Pie\n```", &format!("Pie\n  id={}\n```", &id[3..]));
    let edited = rewrite_block_edit(
        &pinned,
        &id,
        &format!("bal expenses -Y\n\nPie\n  id={}\n", &id[3..]),
    )
    .unwrap();
    assert_eq!(edited.id.as_deref(), Some(id.as_str()));
    assert!(edited.text.contains("ledgeline-report:begin"));
}

#[test]
fn insert_inline_and_as_a_section() {
    let first = id_of(DOC, 0);
    let edited = insert_block(DOC, Some(&first), "bal new", Placement::Auto).unwrap();
    assert_eq!(bodies(&edited.text)[1], "bal new");
    assert_eq!(edited.id, Some(id_of(&edited.text, 1)));
    assert_eq!(Report::parse(&edited.text).sections.len(), 2);
    // The last block is alone in its section: a new one gets its own.
    let last = id_of(DOC, 2);
    let edited = insert_block(DOC, Some(&last), "bal new", Placement::Auto).unwrap();
    let report = Report::parse(&edited.text);
    assert_eq!(report.sections.len(), 3);
    assert!(
        edited
            .text
            .ends_with("```\n\n---\n\n```ledgeline-report\nbal new\n```\n")
    );
    // At the end, into an empty report.
    let empty = "---\ntype: report\n---\n";
    let edited = insert_block(empty, None, "bal", Placement::Auto).unwrap();
    assert_eq!(
        edited.text,
        "---\ntype: report\n---\n```ledgeline-report\nbal\n```\n"
    );
    // A body with a fence line gets a longer fence.
    let edited = insert_block(empty, None, "bal\n\nTemplate\n  x=```", Placement::Inline).unwrap();
    assert_eq!(bodies(&edited.text), ["bal\n\nTemplate\n  x=```"]);
}

#[test]
fn insert_with_a_heading_goes_where_a_block_would() {
    let first = id_of(DOC, 0);
    let edited = insert_block_under(
        DOC,
        Some(&first),
        Some(" Coffee "),
        "bal expenses:coffee -M",
        Placement::Auto,
    )
    .unwrap();
    assert!(
        edited
            .text
            .contains("\n\n## Coffee\n\n```ledgeline-report\nbal expenses:coffee -M\n```\n"),
        "{}",
        edited.text
    );
    assert_eq!(edited.id, Some(id_of(&edited.text, 1)));
    // A dashboard with CRLF line ends and embedded images: a section of its
    // own, before the images, in the report's line ends.
    let dash = "---\ntype: report\ngrid-template: '\"a b\" / 1fr 1fr'\n---\n\n```ledgeline-report\nbal a\n```\n\n<!-- ledgeline-report:images -->\n[lr-0000abcd]: x.snapshots/lr-0000abcd.svg\n<!-- /ledgeline-report:images -->\n"
        .replace('\n', "\r\n");
    let edited = insert_block_under(&dash, None, Some("B"), "bal b", Placement::Auto).unwrap();
    assert!(
        edited.text.contains(
            "---\r\n\r\n## B\r\n\r\n```ledgeline-report\r\nbal b\r\n```\r\n\r\n<!-- ledgeline-report:images -->"
        ),
        "{}",
        edited.text
    );
    assert_eq!(
        edited.text.matches('\n').count(),
        edited.text.matches("\r\n").count()
    );
    // Blank is none; two lines is refused.
    let plain = insert_block(DOC, Some(&first), "bal b", Placement::Auto).unwrap();
    let blank = insert_block_under(DOC, Some(&first), Some("  "), "bal b", Placement::Auto);
    assert_eq!(blank.unwrap(), plain);
    assert_eq!(
        insert_block_under(DOC, None, Some("a\nb"), "bal b", Placement::Auto),
        Err(EditError::Heading)
    );
}

#[test]
fn delete_removes_the_block_and_an_empty_section() {
    let id = id_of(DOC, 1);
    let edited = delete_block(DOC, &id).unwrap();
    assert_eq!(
        edited.text,
        DOC.replace("```ledgeline-report\nbal income -M\n```\n\n", "")
    );
    let last = id_of(DOC, 2);
    let edited = delete_block(DOC, &last).unwrap();
    assert_eq!(Report::parse(&edited.text).sections.len(), 1);
    assert_eq!(bodies(&edited.text).len(), 2);
    // The first section, alone: the next one's attributes lead.
    let dash = "---\ntype: report\n---\n\n```ledgeline-report\nbal a\n```\n\n--- {area=x}\n\n```ledgeline-report\nbal b\n```\n";
    let edited = delete_block(dash, &id_of(dash, 0)).unwrap();
    let report = Report::parse(&edited.text);
    assert_eq!(report.sections.len(), 1);
    assert_eq!(report.sections[0].attrs.as_deref(), Some("{area=x}"));
}

#[test]
fn move_within_across_and_with_sections() {
    let a = id_of(DOC, 0);
    let b = id_of(DOC, 1);
    let c = id_of(DOC, 2);
    // Within the section.
    let edited = move_block(DOC, &a, Direction::Down).unwrap();
    assert_eq!(
        bodies(&edited.text),
        ["bal income -M", "bal expenses\n\nPie", "reg assets"]
    );
    assert_eq!(edited.id, Some(a.clone()));
    // Shared section, at its edge: into the next section; order unchanged.
    let edited = move_block(DOC, &b, Direction::Down).unwrap();
    let report = Report::parse(&edited.text);
    assert_eq!(report.blocks[1].section, 1);
    assert_eq!(bodies(&edited.text), bodies(DOC));
    // Alone: the section moves.
    let edited = move_block(DOC, &c, Direction::Up).unwrap();
    assert_eq!(
        bodies(&edited.text),
        ["reg assets", "bal expenses\n\nPie", "bal income -M"]
    );
    assert_eq!(edited.id, Some(c.clone()));
    assert_eq!(
        move_block(DOC, &a, Direction::Up),
        Err(EditError::AtEdge("first"))
    );
    assert_eq!(
        move_block(DOC, &c, Direction::Down),
        Err(EditError::AtEdge("last"))
    );
}

#[test]
fn sections_move_with_their_attributes() {
    let dash = "---\ntype: report\ngrid-template: '\"a b\" / 1fr 1fr'\n---\n\n```ledgeline-report\nbal a\n```\n\n--- {area=b}\n\n```ledgeline-report\nbal b\n```\n";
    let edited = move_section(dash, 1, 0).unwrap();
    let report = Report::parse(&edited.text);
    assert_eq!(report.sections[0].attrs.as_deref(), Some("{area=b}"));
    assert_eq!(report.sections[1].attrs, None);
    assert_eq!(bodies(&edited.text), ["bal b", "bal a"]);
    // And back.
    let back = move_section(&edited.text, 1, 0).unwrap();
    assert_eq!(bodies(&back.text), ["bal a", "bal b"]);
    assert_eq!(
        Report::parse(&back.text).sections[1].attrs.as_deref(),
        Some("{area=b}")
    );
    assert_eq!(move_section(dash, 2, 0), Err(EditError::NoSection(2)));
}

#[test]
fn presets_and_starters_parse_and_validate() {
    let found = Found {
        expenses: Some("expenses".into()),
        income: Some("income".into()),
        money: true,
        trackers: Vec::new(),
        repos: vec!["github:o:r".into()],
    };
    for preset in Preset::ALL {
        for found in [&found, &Found::default()] {
            let text = preset_text(preset, "My report", Some("../all.journal"), found);
            let report = Report::parse(&text);
            assert!(report.is_report(), "{preset:?}");
            assert!(
                report.warnings.is_empty(),
                "{preset:?}: {:?}",
                report.warnings
            );
            assert!(!report.blocks.is_empty());
            for block in &report.blocks {
                assert!(
                    block.body.warnings.is_empty(),
                    "{preset:?}: {:?}",
                    block.body.warnings
                );
                block
                    .body
                    .data_spec(&NoArgsFiles)
                    .unwrap_or_else(|e| panic!("{preset:?}: {e}"));
            }
            if let Some(grid) = preset.grid_template() {
                assert_eq!(report.frontmatter.grid_template.as_deref(), Some(grid));
                let areas = grid.split('/').next().unwrap().replace('"', " ");
                let distinct: std::collections::BTreeSet<&str> = areas.split_whitespace().collect();
                assert_eq!(report.sections.len(), distinct.len(), "{preset:?}");
            }
        }
    }
    for starter in starters(&found) {
        let text = starter_text(starter.id, None, &found).unwrap();
        for block in &Report::parse(&text).blocks {
            block.body.data_spec(&NoArgsFiles).unwrap();
        }
    }
}

fn found_in(journal: &str) -> Found {
    Found::read(&ledgeline_core::parse_journal(journal, "x.journal").expect("parses"))
}

#[test]
fn the_money_tiles_read_every_spending_and_earning_account() {
    // Two top-level accounts of each type: the first by name isn't all.
    let two = found_in(
        "account cogs  ; type: X\naccount expenses  ; type: X\naccount consulting  ; type: R\naccount income  ; type: R\n\n2026-12-01 a\n    cogs  $100\n    expenses:food  $40\n    consulting  $-90\n    income:pay  $-60\n    assets:bank\n",
    );
    assert_eq!(two.expenses.as_deref(), Some("type:X"));
    assert_eq!(two.income.as_deref(), Some("type:R"));
    let text = preset_text(Preset::TwoColumns, "T", None, &two);
    assert!(
        text.contains("bal type:X -M -b \"this month\"\n\nValue\n  title=\"Spent this month\""),
        "{text}"
    );
    assert!(text.contains("bal type:R -M -b \"this month\" --invert"));
    assert!(
        starter_text("money", None, &two)
            .unwrap()
            .contains("bal type:X -b \"this year\" --depth=2")
    );
    for block in &Report::parse(&text).blocks {
        block.body.data_spec(&NoArgsFiles).unwrap();
    }
    // One of each keeps its name, which says more.
    let one =
        found_in("2026-12-01 a\n    expenses:food  $40\n    income:pay  $-60\n    assets:bank\n");
    assert_eq!(one.expenses.as_deref(), Some("expenses"));
    assert_eq!(one.income.as_deref(), Some("income"));
}

#[test]
fn a_trackers_block_reads_that_account_only() {
    let found = found_in(
        "account fitness:run  ; track: sum\naccount fitness:running  ; track: sum\naccount mood  ; track: score\n\n2026-12-01 a\n    (fitness:run)  3 mi\n    (fitness:running)  9 mi\n    (mood)  4\n",
    );
    let body = |account: &str| {
        tracker_blocks(&found)
            .into_iter()
            .find(|b| b.account == account)
            .unwrap()
            .body
    };
    assert!(
        body("fitness:run").starts_with("bal '^fitness:run(:|$)' -W -b \"12 weeks ago\"\n"),
        "{}",
        body("fitness:run")
    );
    // A register's line is a running total; a score is each day's.
    assert!(
        body("mood").starts_with("bal '^mood(:|$)' -D -b \"12 weeks ago\"\n\nLine\n"),
        "{}",
        body("mood")
    );
    let tiles = preset_text(Preset::KpiRow, "T", None, &found);
    assert!(
        tiles.contains("bal '^fitness:run(:|$)' -M -b \"this month\"\n\nValue\n"),
        "{tiles}"
    );
    // A score is averaged over the days that have one, never added up.
    assert!(
        tiles.contains(
            "bal '^mood(:|$)' -D -b \"30 days ago\"\n\nAverage\n  title=\"Mood, last 30 days\"\n  skip-empty=yes\n"
        ),
        "{tiles}"
    );
    for block in &Report::parse(&tiles).blocks {
        assert!(block.body.warnings.is_empty());
        block.body.data_spec(&NoArgsFiles).unwrap();
    }
}

#[test]
fn gallery_samples_validate_and_copy() {
    for sample in GALLERY {
        let report = Report::parse(sample.text);
        assert!(report.is_report(), "{}", sample.id);
        assert!(
            report.warnings.is_empty(),
            "{}: {:?}",
            sample.id,
            report.warnings
        );
        for block in &report.blocks {
            assert!(
                block.body.warnings.is_empty(),
                "{}: {:?}",
                sample.id,
                block.body.warnings
            );
            block
                .body
                .data_spec(&NoArgsFiles)
                .unwrap_or_else(|e| panic!("{}: {e}", sample.id));
        }
        let copy = gallery_copy(sample, Some("../books/main.journal")).unwrap();
        assert_eq!(
            Report::parse(&copy).frontmatter.journals,
            ["../books/main.journal"]
        );
        let copy = gallery_copy(sample, None).unwrap();
        assert!(Report::parse(&copy).frontmatter.journals.is_empty());
        assert_eq!(bodies(&copy), bodies(sample.text));
    }
}

#[test]
fn duplicates_and_names() {
    let dup = duplicate_text(DOC, "T (copy)").unwrap();
    assert!(dup.contains("title: T (copy)\n"));
    assert_eq!(bodies(&dup), bodies(DOC));
    assert_eq!(file_name_for("Money: 2026 / Q1"), "money-2026-q1.md");
    assert_eq!(file_name_for("!!"), "report.md");
}

// ---------------------------------------------------------------------------
// Property tests: every writer round-trips through the parser.
// ---------------------------------------------------------------------------

fn arb_body() -> impl Strategy<Value = String> {
    (
        prop::sample::select(vec!["bal", "reg", "is", "bs", "print", "aging receivable"]),
        prop::collection::vec("[a-z]{1,6}(:[a-z]{1,5})?", 0..3),
        prop::option::of(prop::sample::select(vec![
            "Bar",
            "Pie",
            "Line\n  area",
            "Value goal=3",
        ])),
    )
        .prop_map(|(cmd, terms, display)| {
            let mut body = format!("{cmd} {}", terms.join(" "));
            body = body.trim_end().to_string();
            if let Some(display) = display {
                body.push_str("\n\n");
                body.push_str(display);
            }
            body
        })
}

#[derive(Debug, Clone)]
enum Piece {
    Prose(String),
    Block(String),
    Rule(Option<String>),
}

fn arb_doc() -> impl Strategy<Value = (String, bool)> {
    let piece = prop_oneof![
        "[A-Z][a-z]{0,8}( [a-z]{1,6}){0,4}\\.".prop_map(Piece::Prose),
        arb_body().prop_map(Piece::Block),
        arb_body().prop_map(Piece::Block),
        prop::option::of("[a-z]{1,4}")
            .prop_map(|a| Piece::Rule(a.map(|a| format!("{{area={a}}}")))),
    ];
    (prop::collection::vec(piece, 1..10), any::<bool>()).prop_map(|(pieces, crlf)| {
        let mut text = String::from("---\ntype: report\ntitle: P\n---\n\n");
        for piece in pieces {
            match piece {
                Piece::Prose(p) => text.push_str(&format!("{p}\n\n")),
                Piece::Block(b) => text.push_str(&format!("```ledgeline-report\n{b}\n```\n\n")),
                Piece::Rule(None) => text.push_str("---\n\n"),
                Piece::Rule(Some(a)) => text.push_str(&format!("--- {a}\n\n")),
            }
        }
        let text = if crlf {
            text.replace('\n', "\r\n")
        } else {
            text
        };
        (text, crlf)
    })
}

fn has_empty_section(text: &str) -> bool {
    let report = Report::parse(text);
    report.sections.iter().any(|s| {
        let start = s
            .rule
            .as_ref()
            .map_or(s.span.start, |r| r.end.max(s.span.start));
        text[start.min(s.span.end)..s.span.end].trim().is_empty()
    })
}

/// The text outside every block's fence, frontmatter included (what an
/// edit of one block must leave alone).
fn eol_ok(text: &str, crlf: bool) -> bool {
    if crlf {
        !text.replace("\r\n", "").contains('\n')
    } else {
        !text.contains('\r')
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(200))]

    #[test]
    fn rewrite_round_trips((doc, crlf) in arb_doc(), pick in any::<prop::sample::Index>(), body in arb_body()) {
        let report = Report::parse(&doc);
        prop_assume!(!report.blocks.is_empty());
        let n = pick.index(report.blocks.len());
        let edited = rewrite_block_edit(&doc, &report.blocks[n].id, &body).unwrap();
        let mut expected = bodies(&doc);
        expected[n] = normalise(&body);
        prop_assert_eq!(bodies(&edited.text), expected);
        prop_assert_eq!(Report::parse(&edited.text).sections.len(), report.sections.len());
        prop_assert!(eol_ok(&edited.text, crlf));
        // Only the body's bytes changed.
        let block = &report.blocks[n];
        let start = crate::report::line_span(&doc, block.fence.start).end;
        prop_assert!(edited.text.starts_with(&doc[..start]));
        let close = crate::report::line_span(&doc, block.fence.end - 1).start;
        prop_assert!(edited.text.ends_with(&doc[close..]));
        // Rewriting back gives the original.
        let back = rewrite_block(&edited.text, edited.id.as_deref().unwrap(), &block.body_text).unwrap();
        prop_assert_eq!(back, doc);
    }

    #[test]
    fn insert_then_delete_is_identity_on_blocks((doc, crlf) in arb_doc(), pick in any::<prop::sample::Index>(), body in arb_body(), section in any::<bool>()) {
        let report = Report::parse(&doc);
        let after = (!report.blocks.is_empty()).then(|| report.blocks[pick.index(report.blocks.len())].id.clone());
        let placement = if section { Placement::Section } else { Placement::Inline };
        let inserted = insert_block(&doc, after.as_deref(), &body, placement).unwrap();
        prop_assert!(eol_ok(&inserted.text, crlf));
        prop_assert_eq!(bodies(&inserted.text).len(), report.blocks.len() + 1);
        let deleted = delete_block(&inserted.text, inserted.id.as_deref().unwrap()).unwrap();
        prop_assert_eq!(bodies(&deleted.text), bodies(&doc));
    }

    #[test]
    fn moves_keep_every_block((doc, _crlf) in arb_doc(), pick in any::<prop::sample::Index>(), up in any::<bool>()) {
        let report = Report::parse(&doc);
        prop_assume!(!report.blocks.is_empty());
        let block = &report.blocks[pick.index(report.blocks.len())];
        let direction = if up { Direction::Up } else { Direction::Down };
        match move_block(&doc, &block.id, direction) {
            Ok(edited) => {
                let mut got = bodies(&edited.text);
                let mut want = bodies(&doc);
                got.sort();
                want.sort();
                prop_assert_eq!(got, want);
                prop_assert_eq!(Report::parse(&edited.text).sections.len(), report.sections.len());
            }
            Err(EditError::AtEdge(_)) => {}
            // An empty section before an attributed rule can't keep its
            // place (the rule would lead); the writer refuses.
            Err(EditError::Verify(_)) if has_empty_section(&doc) => {}
            Err(other) => prop_assert!(false, "{other}"),
        }
    }

    #[test]
    fn section_moves_are_reversible((doc, _crlf) in arb_doc(), from in any::<prop::sample::Index>(), to in any::<prop::sample::Index>()) {
        let report = Report::parse(&doc);
        let n = report.sections.len();
        let (from, to) = (from.index(n), to.index(n));
        let moved = match move_section(&doc, from, to) {
            Err(EditError::Verify(_)) if has_empty_section(&doc) => return Ok(()),
            other => other.unwrap(),
        };
        let back = move_section(&moved.text, to, from).unwrap();
        prop_assert_eq!(bodies(&back.text), bodies(&doc));
        let attrs = |t: &str| Report::parse(t).sections.iter().map(|s| s.attrs.clone()).collect::<Vec<_>>();
        prop_assert_eq!(attrs(&back.text), attrs(&doc));
    }
}

#[test]
fn source_forms_round_trip_through_bodies() {
    let read = source::read("bal expenses -M", &NoArgsFiles);
    let built = source::build(&read.form.unwrap());
    assert_eq!(built.source, "bal expenses -M");
    let body = format!("{}\n\nPie\n", built.source);
    let id = id_of(DOC, 0);
    let out = rewrite_block(DOC, &id, &body).unwrap();
    assert!(out.contains("bal expenses -M\n\nPie\n```"));
}

mod files {
    use std::fs;

    use ledgeline_core::vault::VaultPath;

    use super::super::store::{self, Outside, StoreError};
    use super::*;
    use crate::root::ReportRoot;

    const REPORT: &str = "---\ntype: report\n---\n\n```ledgeline-report\nbal @spending.args\n```\n\n```ledgeline-report\nbal @/shared/kept.args\n```\n";

    fn scratch() -> (tempfile::TempDir, ReportRoot, VaultPath) {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("reports")).unwrap();
        fs::create_dir_all(dir.path().join("shared")).unwrap();
        fs::write(dir.path().join("reports/r.md"), REPORT).unwrap();
        fs::write(dir.path().join("reports/spending.args"), "expenses\n-M\n").unwrap();
        fs::write(dir.path().join("shared/kept.args"), "income\n").unwrap();
        // Another file names kept.args, so it stays.
        fs::write(
            dir.path().join("justfile"),
            "report:\n  hledger bal @shared/kept.args\n",
        )
        .unwrap();
        let root = ReportRoot::local(dir.path());
        (dir, root, VaultPath::new("reports/r.md").unwrap())
    }

    #[test]
    fn a_block_that_stops_using_an_args_file_reports_it_unused_and_keeps_it() {
        let (dir, root, path) = scratch();
        let opened = store::open(&root, &path).unwrap();
        let ids: Vec<String> = Report::parse(&opened.text)
            .blocks
            .iter()
            .map(|b| b.id.clone())
            .collect();
        let saved = store::save_block(
            &root,
            &path,
            &opened,
            &ids[0],
            "bal expenses -M",
            Outside::WriteThrough,
        )
        .unwrap();
        assert_eq!(
            saved.args_unused,
            [VaultPath::new("reports/spending.args").unwrap()]
        );
        // Never deleted by the save.
        assert!(dir.path().join("reports/spending.args").exists());
        // The second block's file is named in the justfile: still used.
        let opened = store::open(&root, &path).unwrap();
        let saved = store::save_block(
            &root,
            &path,
            &opened,
            &ids[1],
            "bal income",
            Outside::WriteThrough,
        )
        .unwrap();
        assert!(saved.args_unused.is_empty());
        assert!(dir.path().join("shared/kept.args").exists());
    }

    #[test]
    fn deleting_a_block_never_deletes_its_args_file() {
        let (dir, root, path) = scratch();
        let opened = store::open(&root, &path).unwrap();
        let id = Report::parse(&opened.text).blocks[0].id.clone();
        let edited = super::super::delete_block(&opened.text, &id).unwrap();
        let saved = store::save(&root, &path, &opened, &edited, Outside::WriteThrough).unwrap();
        assert_eq!(
            saved.args_unused,
            [VaultPath::new("reports/spending.args").unwrap()]
        );
        assert!(dir.path().join("reports/spending.args").exists());
    }

    #[test]
    fn remove_unused_args_deletes_only_an_unnamed_args_file_in_the_folder() {
        let (dir, root, path) = scratch();
        // Still named by the report: kept, with the reason.
        let error = store::remove_unused_args(&root, "reports/spending.args").unwrap_err();
        assert!(
            matches!(&error, StoreError::InUse(_, why) if why.contains("reports/r.md")),
            "{error}"
        );
        assert!(dir.path().join("reports/spending.args").exists());
        // Named by the justfile: kept.
        let error = store::remove_unused_args(&root, "shared/kept.args").unwrap_err();
        assert!(
            matches!(&error, StoreError::InUse(_, why) if why.contains("justfile")),
            "{error}"
        );
        // Not an args file, or out of the folder: refused.
        for bad in ["reports/r.md", "../x.args", "/etc/passwd", "~/x.args"] {
            let error = store::remove_unused_args(&root, bad).unwrap_err();
            assert!(matches!(error, StoreError::BadPath(..)), "{bad}: {error}");
        }
        assert!(dir.path().join("reports/r.md").exists());
        // Once the report stops naming it, it goes.
        let opened = store::open(&root, &path).unwrap();
        let id = Report::parse(&opened.text).blocks[0].id.clone();
        store::save_block(&root, &path, &opened, &id, "bal x", Outside::WriteThrough).unwrap();
        let removed = store::remove_unused_args(&root, "reports/spending.args").unwrap();
        assert_eq!(removed.as_str(), "reports/spending.args");
        assert!(!dir.path().join("reports/spending.args").exists());
        // A second delete: gone.
        let error = store::remove_unused_args(&root, "reports/spending.args").unwrap_err();
        assert!(matches!(error, StoreError::InUse(..)), "{error}");
    }

    #[cfg(unix)]
    #[test]
    fn remove_unused_args_never_follows_a_link() {
        let (dir, root, _) = scratch();
        let outside = tempfile::tempdir().unwrap();
        fs::write(outside.path().join("o.args"), "x\n").unwrap();
        std::os::unix::fs::symlink(outside.path(), dir.path().join("linked")).unwrap();
        std::os::unix::fs::symlink(
            outside.path().join("o.args"),
            dir.path().join("reports/link.args"),
        )
        .unwrap();
        for path in ["linked/o.args", "reports/link.args"] {
            assert!(store::remove_unused_args(&root, path).is_err(), "{path}");
        }
        assert!(outside.path().join("o.args").exists());
    }

    #[test]
    fn an_args_file_another_report_uses_stays() {
        let (dir, root, path) = scratch();
        fs::write(
            dir.path().join("reports/other.md"),
            "---\ntype: report\n---\n\n```ledgeline-report\nbal @spending.args -T\n```\n",
        )
        .unwrap();
        let opened = store::open(&root, &path).unwrap();
        let id = Report::parse(&opened.text).blocks[0].id.clone();
        let saved =
            store::save_block(&root, &path, &opened, &id, "bal x", Outside::WriteThrough).unwrap();
        assert!(saved.args_unused.is_empty());
        assert!(dir.path().join("reports/spending.args").exists());
    }

    #[test]
    fn a_concurrent_edit_wins() {
        let (dir, root, path) = scratch();
        let opened = store::open(&root, &path).unwrap();
        fs::write(dir.path().join("reports/r.md"), format!("{REPORT}\nmore\n")).unwrap();
        let id = Report::parse(&opened.text).blocks[0].id.clone();
        let error = store::save_block(&root, &path, &opened, &id, "bal x", Outside::WriteThrough)
            .unwrap_err();
        assert!(matches!(error, StoreError::Changed(_)), "{error}");
        assert!(dir.path().join("reports/spending.args").exists());
    }

    #[test]
    fn snapshot_files_the_edit_unlinks_go() {
        let (dir, root, path) = scratch();
        let text = REPORT.to_string();
        let id = Report::parse(&text).blocks[0].id.clone();
        let with = text.replacen(
            "args\n```\n",
            &format!("args\n```\n<!-- ledgeline-report:begin {id} -->\n![x][{id}]\n<!-- ledgeline-report:end {id} -->\n"),
            1,
        ) + &format!("\n<!-- ledgeline-report:images -->\n[{id}]: r.snapshots/{id}.svg\n<!-- /ledgeline-report:images -->\n");
        fs::write(dir.path().join("reports/r.md"), &with).unwrap();
        fs::create_dir_all(dir.path().join("reports/r.snapshots")).unwrap();
        fs::write(
            dir.path().join(format!("reports/r.snapshots/{id}.svg")),
            "<svg/>",
        )
        .unwrap();
        let opened = store::open(&root, &path).unwrap();
        let saved =
            store::save_block(&root, &path, &opened, &id, "bal x", Outside::WriteThrough).unwrap();
        assert_eq!(saved.snapshots_removed.len(), 1);
        assert!(!dir.path().join("reports/r.snapshots").exists());
    }

    #[test]
    fn create_and_duplicate_never_overwrite() {
        let (dir, root, path) = scratch();
        let reports = VaultPath::new("reports").unwrap();
        let (made, _) = store::create(&root, &reports, "r.md", "---\ntype: report\n---\n").unwrap();
        assert_eq!(made.as_str(), "reports/r-2.md");
        let (copy, _) = store::duplicate(&root, &path).unwrap();
        assert_eq!(copy.as_str(), "reports/r-copy.md");
        let text = fs::read_to_string(dir.path().join("reports/r-copy.md")).unwrap();
        assert!(text.contains("title: r (copy)"));
        assert!(store::create(&root, &reports, "../x.md", "").is_err());
        let (nested, _) =
            store::create(&root, &VaultPath::new("new/dir").unwrap(), "a.md", "x").unwrap();
        assert_eq!(nested.as_str(), "new/dir/a.md");
    }
}

// Rename/move a report, all or nothing.
mod rename {
    use std::fs;

    use ledgeline_core::vault::VaultPath;

    use super::super::store::{self, StoreError};
    use crate::report::Frontmatter;
    use crate::root::ReportRoot;

    const REPORT: &str = "---\ntype: report\ntitle: H\njournal: ../all.journal\n---\n\n```ledgeline-report\nbal expenses\n```\n";

    fn scratch(text: &str) -> (tempfile::TempDir, ReportRoot, VaultPath) {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("reports")).unwrap();
        fs::write(dir.path().join("all.journal"), "").unwrap();
        fs::write(dir.path().join("reports/h.md"), text).unwrap();
        let root = ReportRoot::local(dir.path());
        (dir, root, VaultPath::new("reports/h.md").unwrap())
    }

    fn vp(p: &str) -> VaultPath {
        VaultPath::new(p).unwrap()
    }

    #[test]
    fn a_move_keeps_the_journal_resolving() {
        let (dir, root, path) = scratch(REPORT);
        let opened = store::open(&root, &path).unwrap();
        let moved = store::rename(&root, &path, &opened, &vp("deep/er/health.md")).unwrap();
        assert_eq!(moved.path, vp("deep/er/health.md"));
        assert!(!dir.path().join("reports/h.md").exists());
        let text = fs::read_to_string(dir.path().join("deep/er/health.md")).unwrap();
        assert!(text.contains("journal: ../../all.journal\n"), "{text}");
        let fm = Frontmatter::parse(&text, &mut Vec::new());
        let journals = root.resolve_journals(&moved.path, &fm).unwrap();
        assert_eq!(journals.paths, [vp("all.journal")]);
    }

    #[test]
    fn a_rename_in_place_changes_only_the_name() {
        let (dir, root, path) = scratch(REPORT);
        let opened = store::open(&root, &path).unwrap();
        store::rename(&root, &path, &opened, &vp("reports/health.md")).unwrap();
        assert_eq!(
            fs::read_to_string(dir.path().join("reports/health.md")).unwrap(),
            REPORT
        );
    }

    #[test]
    fn nothing_changes_when_it_cant_move() {
        let (dir, root, path) = scratch(REPORT);
        fs::write(dir.path().join("reports/taken.md"), "x").unwrap();
        let opened = store::open(&root, &path).unwrap();
        let err = store::rename(&root, &path, &opened, &vp("reports/taken.md")).unwrap_err();
        assert!(matches!(err, StoreError::Exists(_)), "{err}");
        assert_eq!(
            fs::read_to_string(dir.path().join("reports/taken.md")).unwrap(),
            "x"
        );
        // Changed on disk since it was read: refused, nothing created.
        fs::write(dir.path().join("reports/h.md"), format!("{REPORT}\nmore\n")).unwrap();
        let err = store::rename(&root, &path, &opened, &vp("reports/new.md")).unwrap_err();
        assert!(matches!(err, StoreError::Changed(_)), "{err}");
        assert!(!dir.path().join("reports/new.md").exists());
        assert!(dir.path().join("reports/h.md").exists());
        for bad in [
            "reports/.hidden.md",
            "reports/x.txt",
            ".git/x.md",
            "reports/h.md",
        ] {
            let opened = store::open(&root, &path).unwrap();
            assert!(
                store::rename(&root, &path, &opened, &vp(bad)).is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn a_case_only_rename_works_on_any_disk() {
        let (dir, root, path) = scratch(REPORT);
        let opened = store::open(&root, &path).unwrap();
        let moved = store::rename(&root, &path, &opened, &vp("reports/H.md")).unwrap();
        assert_eq!(moved.path, vp("reports/H.md"));
        // The name on disk is the new one, whether or not the disk ignores
        // case, and no temporary file is left.
        let mut names: Vec<String> = fs::read_dir(dir.path().join("reports"))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(names, ["H.md"]);
        assert_eq!(
            fs::read_to_string(dir.path().join("reports/H.md")).unwrap(),
            REPORT
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_report_is_refused() {
        let (dir, root, _) = scratch(REPORT);
        fs::write(dir.path().join("real.md"), REPORT).unwrap();
        std::os::unix::fs::symlink("../real.md", dir.path().join("reports/link.md")).unwrap();
        let path = vp("reports/link.md");
        // The local vault never reads through a link; a vault that did would
        // hand rename the target's text.
        assert!(store::open(&root, &path).is_err());
        let opened = store::Opened {
            text: REPORT.to_string(),
            revision: ledgeline_core::vault::Revision::of_bytes(REPORT.as_bytes()),
        };
        let err = store::rename(&root, &path, &opened, &vp("reports/renamed.md")).unwrap_err();
        assert!(err.to_string().contains("points to"), "{err}");
        assert!(!dir.path().join("reports/renamed.md").exists());
        assert!(
            fs::symlink_metadata(dir.path().join("reports/link.md"))
                .unwrap()
                .file_type()
                .is_symlink()
        );
    }

    // Report-relative args and template paths are rewritten, not refused.
    #[test]
    fn report_relative_args_and_templates_move_with_it() {
        let text = "---\ntype: report\n---\n\nSee [x](x.md).\n\n```ledgeline-report\nbal @x.args\n\nTemplate\n  file=t.html\n```\n";
        let (dir, root, path) = scratch(text);
        let opened = store::open(&root, &path).unwrap();
        let moved = store::rename(&root, &path, &opened, &vp("other/h.md")).unwrap();
        let written = fs::read_to_string(dir.path().join("other/h.md")).unwrap();
        assert!(written.contains("bal @../reports/x.args\n"), "{written}");
        assert!(written.contains("  file=../reports/t.html\n"), "{written}");
        assert!(written.contains("[x](../reports/x.md)"), "{written}");
        assert!(moved.blocks_changed);
        assert_eq!(moved.rewritten.len(), 3, "{:?}", moved.rewritten);
        // A rename in the same folder changes only the name.
        let opened = store::open(&root, &moved.path).unwrap();
        let again = store::rename(&root, &moved.path, &opened, &vp("other/h2.md")).unwrap();
        assert!(again.rewritten.is_empty() && !again.blocks_changed);
        assert_eq!(
            fs::read_to_string(dir.path().join("other/h2.md")).unwrap(),
            written
        );
    }
}

// What the guided builder offers.
#[test]
fn the_builder_reads_accounts_with_parents_and_commodities_by_use() {
    let text = "account expenses  ; type: X\n\n2026-01-01 a\n    expenses:food  $5\n    assets:cash\n\n2026-01-02 b\n    expenses:food  $3\n    expenses:fuel  2 EUR\n    assets:cash\n";
    let journal = ledgeline_core::parse::parse_journal(text, "books.journal").expect("parses");
    let books = super::create::Books::read(&journal);
    let names: Vec<&str> = books.accounts.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "assets",
            "assets:cash",
            "expenses",
            "expenses:food",
            "expenses:fuel"
        ]
    );
    let food = books
        .accounts
        .iter()
        .find(|a| a.name == "expenses:food")
        .unwrap();
    assert_eq!((food.kind, food.postings), (Some("expense"), 2));
    assert_eq!(books.commodities, ["$", "EUR"]);
}
