use super::*;

/// The text of each section.
fn sections(text: &str) -> Vec<String> {
    Report::parse(text)
        .sections
        .iter()
        .map(|s| text[s.span.clone()].to_string())
        .collect()
}

const PLAN_EXAMPLE: &str = "\
---
type: report
title: Health
journal: [../fitness.journal, ../habits.timedot]
grid-template: '\"kpi kpi kpi\" \"runs runs weight\" / 1fr 1fr 1fr'
modified: 2026-12-06T09:12:00-07:00
---

Prose works anywhere in the report.

## Miles this month
```ledgeline-report
bal fitness:run -M -b \"this month\"

Value
  goal=60
```

---

```ledgeline-report
bal fitness:run -W -b \"12 weeks ago\" --budget

ActualVsGoal

Streak
  of=goal
```
";

#[test]
fn the_plan_example() {
    let report = Report::parse(PLAN_EXAMPLE);
    assert!(report.is_report());
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
    assert_eq!(
        report.frontmatter.journals,
        ["../fitness.journal", "../habits.timedot"]
    );
    assert_eq!(report.sections.len(), 2);
    assert_eq!(report.blocks.len(), 2);
    let [first, second] = &report.blocks[..] else {
        panic!()
    };
    assert_eq!((first.ordinal, first.section, first.line), (0, 0, 12));
    assert_eq!((second.ordinal, second.section), (1, 1));
    assert_eq!(
        first.body_text,
        "bal fitness:run -M -b \"this month\"\n\nValue\n  goal=60\n"
    );
    assert_eq!(&PLAN_EXAMPLE[first.body_span.clone()], first.body_text);
    assert!(PLAN_EXAMPLE[first.fence.clone()].starts_with("```ledgeline-report\n"));
    assert!(PLAN_EXAMPLE[first.fence.clone()].ends_with("```"));
    assert!(first.id.starts_with("lr-") && first.id.len() == 11);
    assert_ne!(first.id, second.id);
    assert_eq!(report.block(&second.id).map(|b| b.ordinal), Some(1));
    assert_eq!(second.body.displays.len(), 2);
    assert!(first.body.data_spec(&crate::NoArgsFiles).is_ok());
    // The section text excludes the rule line.
    assert!(sections(PLAN_EXAMPLE)[1].starts_with("\n```ledgeline-report"));
}

#[test]
fn setext_heading_is_not_a_break() {
    assert_eq!(sections("Title\n---\n\ntext\n").len(), 1);
    assert_eq!(
        sections("Title\n\n---\n\ntext\n"),
        ["Title\n\n", "\ntext\n"]
    );
}

#[test]
fn rules_inside_containers_do_not_split() {
    for text in [
        "- item\n\n  ---\n\n- more\n",
        "> quote\n>\n> ---\n>\n> more\n",
        "```\n---\n```\n",
        "~~~~\n---\n~~~~\n",
        "    ---\n",
        "<div>\n\n---\n\n</div>\n",
    ] {
        let found = sections(text);
        let expected = if text.starts_with("<div>") { 2 } else { 1 };
        assert_eq!(found.len(), expected, "{text:?} → {found:?}");
    }
    // Other thematic-break spellings split like `---`.
    assert_eq!(sections("a\n\n***\n\nb\n\n___\n\nc\n").len(), 3);
}

#[test]
fn attributed_rules() {
    let text = "intro\n\n--- {area=kpi}\n\nkpis\n\n--- {#x .wide}\n\nmore\n";
    let report = Report::parse(text);
    let attrs: Vec<Option<&str>> = report.sections.iter().map(|s| s.attrs.as_deref()).collect();
    assert_eq!(attrs, [None, Some("{area=kpi}"), Some("{#x .wide}")]);
    assert_eq!(
        &text[report.sections[1].rule.clone().unwrap()],
        "--- {area=kpi}\n"
    );
    assert_eq!(&text[report.sections[1].span.clone()], "\nkpis\n\n");
    // Not attributed rules: two spaces, four dashes, under text, markup inside,
    // or inside a list.
    for text in [
        "a\n\n---  {x}\n",
        "a\n\n---- {x}\n",
        "a\n--- {x}\n",
        "a\n\n--- {x} tail\n",
        "a\n\n--- {[x](y)}\n",
        "- a\n\n  --- {x}\n",
    ] {
        assert_eq!(sections(text).len(), 1, "{text:?}");
    }
}

#[test]
fn a_leading_attributed_rule_styles_the_first_section() {
    let text = "---\ntype: report\n---\n\n--- {area=hero}\n\nhero\n\n--- {area=side}\n\nside\n";
    let report = Report::parse(text);
    assert_eq!(report.sections.len(), 2);
    assert_eq!(report.sections[0].attrs.as_deref(), Some("{area=hero}"));
    assert_eq!(report.sections[1].attrs.as_deref(), Some("{area=side}"));
    // After content it opens a new section, as in MBR.
    let report = Report::parse("x\n\n--- {area=a}\n");
    assert_eq!(report.sections.len(), 2);
    assert_eq!(report.sections[0].attrs, None);
    // A plain rule first still splits (an empty first section).
    let report = Report::parse("---\n\nx\n");
    assert_eq!(report.sections.len(), 2);
}

#[test]
fn no_frontmatter() {
    let text = "# Title\n\n```ledgeline-report\nbal\n```\n";
    let report = Report::parse(text);
    assert!(!report.is_report());
    assert_eq!(report.frontmatter.located, None);
    assert_eq!(report.blocks.len(), 1);
    assert_eq!(report.sections[0].span, 0..text.len());
}

#[test]
fn a_frontmatter_lookalike_later_is_just_a_rule() {
    let text = "intro\n\n---\ntype: report\n---\n";
    let report = Report::parse(text);
    assert!(!report.is_report());
    // `type: report` under the second `---` is a setext heading's text.
    assert_eq!(report.sections.len(), 2);
}

#[test]
fn crlf_files() {
    let text = "---\r\ntype: report\r\n---\r\n\r\nintro\r\n\r\n---\r\n\r\n```ledgeline-report\r\nbal -M\r\n\r\nValue\r\n  goal=60\r\n```\r\n";
    let report = Report::parse(text);
    assert!(report.is_report());
    assert_eq!(report.sections.len(), 2);
    assert_eq!(&text[report.sections[1].rule.clone().unwrap()], "---\r\n");
    let block = &report.blocks[0];
    assert_eq!(block.section, 1);
    assert_eq!(block.body.source, "bal -M");
    assert_eq!(block.body.displays[0].option("goal"), Some("60"));
    assert!(block.body.warnings.is_empty());
    // The same block with LF line endings has the same id.
    let lf = Report::parse(&text.replace("\r\n", "\n"));
    assert_eq!(lf.blocks[0].id, block.id);
}

#[test]
fn bom() {
    let text = "\u{feff}---\ntype: report\n---\n```ledgeline-report\nbal\n```\n";
    let report = Report::parse(text);
    assert!(report.is_report());
    assert_eq!(report.blocks.len(), 1);
    let text = "\u{feff}```ledgeline-report\nbal\n```\n";
    let report = Report::parse(text);
    assert_eq!(report.blocks.len(), 1);
    assert_eq!(report.sections[0].span.start, 3);
}

#[test]
fn fence_forms() {
    let text = "~~~ledgeline-report\nbal -M\n~~~\n\n`````ledgeline-report\nreg\n`````\n\n``` ledgeline-report \nprint\n```\n";
    let report = Report::parse(text);
    let sources: Vec<&str> = report
        .blocks
        .iter()
        .map(|b| b.body.source.as_str())
        .collect();
    assert_eq!(sources, ["bal -M", "reg", "print"]);
    // Only exactly that info string.
    for text in [
        "```ledgeline\nbal\n```\n",
        "```ledgeline-report extra\nbal\n```\n",
        "```Ledgeline-Report\nbal\n```\n",
        "    ledgeline-report\n",
    ] {
        assert!(Report::parse(text).blocks.is_empty(), "{text:?}");
    }
}

#[test]
fn empty_and_unterminated_fences() {
    let text = "```ledgeline-report\n```\n";
    let report = Report::parse(text);
    let block = &report.blocks[0];
    assert_eq!(block.body_text, "");
    assert_eq!(block.body_span, 20..20);
    assert_eq!(block.fence, 0..23);
    assert!(block.body.data_spec(&crate::NoArgsFiles).is_err());
    // An unterminated fence runs to the end of the file, as CommonMark has it.
    let text = "```ledgeline-report\nbal\n\nmore\n";
    let report = Report::parse(text);
    assert_eq!(report.blocks[0].body_text, "bal\n\nmore\n");
    assert_eq!(report.blocks[0].fence.end, text.len());
}

#[test]
fn nested_fences() {
    // A block shown inside a longer fence is an example, not a block.
    let text = "````markdown\n```ledgeline-report\nbal\n```\n````\n";
    assert!(Report::parse(text).blocks.is_empty());
    // A block inside a quote or list is found, marked nested; its text has
    // no `> ` prefixes, its span does.
    let text = "> ```ledgeline-report\n> bal -M\n> ```\n";
    let report = Report::parse(text);
    let block = &report.blocks[0];
    assert!(block.nested);
    assert_eq!(block.body_text, "bal -M\n");
    assert_eq!(&text[block.body_span.clone()], "bal -M\n");
    let text = "- item\n\n  ```ledgeline-report\n  bal\n  ```\n";
    let report = Report::parse(text);
    assert!(report.blocks[0].nested);
    assert_eq!(report.blocks[0].body_text, "bal\n");
}

#[test]
fn identical_blocks_get_ordinal_suffixes() {
    let block = "```ledgeline-report\nbal -M\n```\n\n";
    let text = format!("{block}{block}text\n\n{block}");
    let report = Report::parse(&text);
    let base = &report.blocks[0].id;
    let ids: Vec<&str> = report.blocks.iter().map(|b| b.id.as_str()).collect();
    assert_eq!(
        ids,
        [base.clone(), format!("{base}-2"), format!("{base}-3")]
    );
    assert!(report.warnings.is_empty());
}

#[test]
fn explicit_ids_pin_and_collide() {
    let text = "```ledgeline-report\nbal\n\nValue id=miles\n```\n\n```ledgeline-report\nreg\n\nTable\n  id=miles\n```\n\n```ledgeline-report\nbal -M\n```\n";
    let report = Report::parse(text);
    let ids: Vec<&str> = report.blocks.iter().map(|b| b.id.as_str()).collect();
    assert_eq!(&ids[..2], ["lr-miles", "lr-miles-2"]);
    assert_eq!(report.warnings.len(), 1, "{:?}", report.warnings);
    // A hash that collides with a suffixed explicit id moves on.
    let bal = "```ledgeline-report\nbal\n```\n\n";
    let hashed = Report::parse(bal).blocks[0].id.clone();
    let text = format!("```ledgeline-report\nreg\n\nTable id={hashed}-2\n```\n\n{bal}{bal}");
    let report = Report::parse(&text);
    let ids: Vec<&str> = report.blocks.iter().map(|b| b.id.as_str()).collect();
    assert_eq!(
        ids,
        [format!("{hashed}-2"), hashed.clone(), format!("{hashed}-3")]
    );
}

#[test]
fn snapshots_are_found_and_linked_by_id() {
    let text = "```ledgeline-report\nbal\n\nTable id=x\n```\n\n<!-- ledgeline-report:begin lr-x -->\n| a |\n<!-- ledgeline-report:end lr-x -->\n\n<!-- ledgeline-report:begin lr-y -->\n";
    let report = Report::parse(text);
    let region = report.snapshot("lr-x").expect("region");
    assert_eq!(&text[region.inner.clone()], "| a |\n");
    assert_eq!(report.warnings.len(), 1);
    assert_eq!(report.warnings[0].line, Some(11));
    // The snapshot text isn't a block and doesn't split sections.
    assert_eq!(report.blocks.len(), 1);
    assert_eq!(report.sections.len(), 1);
}

#[test]
fn fences_and_rules_inside_regions_are_not_source() {
    let text = "a\n\n```ledgeline-report\nbal\n```\n<!-- ledgeline-report:begin lr-1 -->\n```ledgeline-report\nbal x\n```\n\n---\n\n--- {area=z}\n<!-- ledgeline-report:end lr-1 -->\n\n---\n\nb\n";
    let report = Report::parse(text);
    assert_eq!(report.blocks.len(), 1, "{:?}", report.blocks);
    assert_eq!(report.blocks[0].body_text, "bal\n");
    assert_eq!(report.sections.len(), 2, "only the rule outside splits");
    assert_eq!(report.sections[1].attrs, None);
}

#[test]
fn line_span_covers_line_ends() {
    let text = "ab\r\ncd\nef";
    assert_eq!(line_span(text, 0), 0..4);
    assert_eq!(line_span(text, 5), 4..7);
    assert_eq!(line_span(text, 8), 7..9);
}
