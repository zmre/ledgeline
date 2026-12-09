use std::collections::HashMap;

use super::*;
use crate::spec::{DataSpec, HledgerCommand, SpecError};

/// Args files from a map, by normalised path.
struct Files(HashMap<&'static str, &'static str>);

impl ArgsResolver for Files {
    fn read_args(&self, path: &ArgsPath) -> Result<String, String> {
        self.0
            .get(path.as_str())
            .map(|s| (*s).to_string())
            .ok_or_else(|| "not found".to_string())
    }
}

fn files(pairs: &[(&'static str, &'static str)]) -> Files {
    Files(pairs.iter().copied().collect())
}

#[test]
fn the_plan_example() {
    let body =
        "bal fitness:run -W -b \"12 weeks ago\" --budget\n\nActualVsGoal\n\nStreak\n  of=goal\n";
    let parsed = BlockBody::parse(body);
    assert!(parsed.warnings.is_empty(), "{:?}", parsed.warnings);
    assert_eq!(parsed.source_line, 1);
    let names: Vec<&str> = parsed
        .displays
        .iter()
        .map(|d| d.type_name.as_str())
        .collect();
    assert_eq!(names, ["ActualVsGoal", "Streak"]);
    assert_eq!(parsed.displays[1].option("of"), Some("goal"));
    assert_eq!(parsed.displays[1].line, 5);
    let spec = parsed.data_spec(&NoArgsFiles).expect("valid");
    let DataSpec::Hledger(h) = spec else { panic!() };
    assert_eq!(h.command, HledgerCommand::Balance);
    assert_eq!(h.query, ["fitness:run"]);
}

#[test]
fn source_lines_join_and_comments_drop() {
    let body = "\n\n# what this shows\nbal expenses\n  # indented comment\n  -M --depth 2\n\nTable";
    let parsed = BlockBody::parse(body);
    assert_eq!(parsed.source, "bal expenses\n  -M --depth 2");
    assert_eq!(parsed.source_line, 3);
    assert_eq!(
        parsed.words(&NoArgsFiles).unwrap(),
        ["bal", "expenses", "-M", "--depth", "2"]
    );
    // A `#` that starts a word mid-line comments the rest of that line only.
    let parsed = BlockBody::parse("bal expenses #note -M\n-Y");
    assert_eq!(
        parsed.words(&NoArgsFiles).unwrap(),
        ["bal", "expenses", "-Y"]
    );
    let parsed = BlockBody::parse("bal '#tag' tag:#x");
    assert_eq!(
        parsed.words(&NoArgsFiles).unwrap(),
        ["bal", "#tag", "tag:#x"]
    );
}

#[test]
fn unbalanced_quotes_are_an_error() {
    let parsed = BlockBody::parse("bal -b \"this month\n");
    assert_eq!(parsed.data_spec(&NoArgsFiles), Err(SourceError::Unbalanced));
    let parsed = BlockBody::parse("bal 'x");
    assert_eq!(parsed.data_spec(&NoArgsFiles), Err(SourceError::Unbalanced));
}

#[test]
fn empty_and_display_only_bodies() {
    let parsed = BlockBody::parse("");
    assert_eq!(parsed.source_line, 0);
    assert_eq!(
        parsed.data_spec(&NoArgsFiles),
        Err(SourceError::Spec(SpecError::Empty))
    );
    let parsed = BlockBody::parse("\n\n\n");
    assert!(parsed.displays.is_empty());
}

#[test]
fn crlf_bodies() {
    let parsed = BlockBody::parse("bal -M\r\n\r\nValue\r\n  goal=60\r\n");
    assert!(parsed.warnings.is_empty(), "{:?}", parsed.warnings);
    assert_eq!(parsed.source, "bal -M");
    assert_eq!(parsed.displays[0].option("goal"), Some("60"));
}

#[test]
fn display_blocks_are_lenient() {
    let body = "bal\n\nbar\n  stacked HORIZONTAL=yes\n  goal-line=-5 title=\"Miles run\"\nVALUE goal=60\n\nPie\n  donut legend=Right";
    let parsed = BlockBody::parse(body);
    assert!(parsed.warnings.is_empty(), "{:?}", parsed.warnings);
    let bar = &parsed.displays[0];
    assert_eq!(bar.kind.map(|k| k.name), Some("Bar"));
    assert_eq!(bar.option("stacked"), Some("yes"));
    assert_eq!(bar.option("horizontal"), Some("yes"));
    assert_eq!(bar.option("title"), Some("Miles run"));
    assert_eq!(parsed.displays[1].kind.map(|k| k.name), Some("Value"));
    assert_eq!(parsed.displays[1].option("goal"), Some("60"));
    assert_eq!(parsed.displays[2].option("legend"), Some("Right"));
}

#[test]
fn unknowns_are_warnings() {
    let body = "bal\n\nSparkline\n  width=3\n\nBar\n  donut wobbly=1 goal-line=lots stacked=perhaps\n  title=a title=b\n\n  orphan=1\ngoal=3\nPie 'x\nTemplate file=blocks/kpi.html anything=goes";
    let parsed = BlockBody::parse(body);
    let messages: Vec<String> = parsed.warnings.iter().map(ToString::to_string).collect();
    let expect = [
        "line 3: unknown display type `Sparkline`",
        "line 7: Bar has no option `donut`",
        "line 7: Bar has no option `wobbly`",
        "line 7: `goal-line=lots` on Bar: expected a number",
        "line 7: `stacked=perhaps` on Bar: expected yes or no",
        "line 8: `title` is given twice",
        // An indented line after a blank line still belongs to the last type.
        "line 10: Bar has no option `orphan`",
        "line 11: `goal=3` looks like an option",
        "line 12: unbalanced quote",
    ];
    for (want, got) in expect.iter().zip(&messages) {
        assert!(
            got.starts_with(want),
            "want {want:?}, got {got:?}\nall: {messages:#?}"
        );
    }
    assert_eq!(messages.len(), expect.len(), "{messages:#?}");
    // The unknown type is kept (it shows as a table), its options unchecked.
    assert_eq!(parsed.displays[0].kind, None);
    assert_eq!(parsed.displays[0].option("width"), Some("3"));
    // Template blocks take any option.
    let template = parsed.displays.last().unwrap();
    assert_eq!(template.option("anything"), Some("goes"));
}

#[test]
fn options_before_a_type_are_ignored() {
    let parsed = BlockBody::parse("bal\n\n  goal=1\nValue");
    assert_eq!(parsed.warnings.len(), 1);
    assert!(parsed.displays[0].options.is_empty());
}

#[test]
fn explicit_ids() {
    assert_eq!(
        BlockBody::parse("bal\n\nTable\n  id=miles")
            .explicit_id
            .as_deref(),
        Some("lr-miles")
    );
    assert_eq!(
        BlockBody::parse("bal\n\nValue\n  id=lr-x1\nBar id=lr-x1")
            .explicit_id
            .as_deref(),
        Some("lr-x1")
    );
    let parsed = BlockBody::parse("bal\n\nValue id=one\nBar id=two");
    assert_eq!(parsed.explicit_id.as_deref(), Some("lr-one"));
    assert_eq!(parsed.warnings.len(), 1);
    for bad in [
        "",
        "Miles",
        "a b",
        "a_b",
        "-a",
        "a-",
        "a--b",
        "../x",
        "<x>",
        &"a".repeat(49),
    ] {
        assert!(validate_id(bad).is_err(), "{bad:?}");
    }
    let parsed = BlockBody::parse("bal\n\nValue id=Bad!");
    assert_eq!(parsed.explicit_id, None);
    assert_eq!(parsed.warnings.len(), 1);
}

#[test]
fn hashed_ids_follow_the_normalised_text() {
    let a = hashed_id(&normalise("bal -M\n\nValue\n  goal=60\n"));
    let b = hashed_id(&normalise(
        "\n\nbal -M   \r\n\r\n\r\nValue\r\n  goal=60\r\n\n\n",
    ));
    let c = hashed_id(&normalise("bal -W\n\nValue\n  goal=60\n"));
    assert_eq!(a, b);
    assert_ne!(a, c);
    assert_eq!(a.len(), 11);
    assert!(a.starts_with("lr-"));
    assert!(
        a[3..]
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    );
    // The empty body has an id too.
    assert_eq!(hashed_id(""), "lr-e3b0c442");
}

#[test]
fn args_paths() {
    let at_root = |raw| ArgsPath::resolve(raw, "");
    assert_eq!(
        at_root("shared/spending.args").unwrap().as_str(),
        "shared/spending.args"
    );
    assert_eq!(at_root("./a/../b/x.args").unwrap().as_str(), "b/x.args");
    assert_eq!(at_root("a\\x.args").unwrap().as_str(), "a/x.args");
    assert_eq!(at_root("/x.args").unwrap().as_str(), "x.args");
    for bad in [
        "//server/x.args",
        "\\\\server\\x.args",
        "C:x.args",
        "c:\\x.args",
        "~/x.args",
        "../x.args",
        "/../x.args",
        "a/../../x.args",
        "a\\..\\..\\x.args",
        "x.journal",
        "x.args/",
        ".args",
        "",
        "a\nb.args",
    ] {
        assert!(at_root(bad).is_err(), "{bad:?}");
    }
}

#[test]
fn args_paths_are_relative_to_the_report() {
    let in_reports = |raw| ArgsPath::resolve(raw, "reports/health");
    assert_eq!(
        in_reports("x.args").unwrap().as_str(),
        "reports/health/x.args"
    );
    assert_eq!(
        in_reports("../../shared/x.args").unwrap().as_str(),
        "shared/x.args"
    );
    assert_eq!(
        in_reports("/shared/x.args").unwrap().as_str(),
        "shared/x.args"
    );
    assert!(in_reports("../../../x.args").is_err());
}

#[test]
fn a_resolver_supplies_the_report_folder() {
    struct InReports(Files);
    impl ArgsResolver for InReports {
        fn report_dir(&self) -> &str {
            "reports"
        }
        fn read_args(&self, path: &ArgsPath) -> Result<String, String> {
            self.0.read_args(path)
        }
    }
    let resolver = InReports(files(&[("reports/spend.args", "expenses\n-M\n")]));
    let words = BlockBody::parse("bal @spend.args\n")
        .words(&resolver)
        .unwrap();
    assert_eq!(words, ["bal", "expenses", "-M"]);
}

#[test]
fn args_files_expand_one_argument_per_line() {
    let resolver = files(&[
        (
            "shared/spending.args",
            "# spending\nexpenses\n\n  -M  \r\n--begin=this month\ndesc:a b\n",
        ),
        ("nested.args", "-M\n@shared/spending.args\n"),
        ("evil.args", "-f\n/etc/passwd\n"),
    ]);
    let parsed = BlockBody::parse("bal @shared/spending.args not:food");
    assert_eq!(
        parsed.words(&resolver).unwrap(),
        [
            "bal",
            "expenses",
            "-M",
            "--begin=this month",
            "desc:a b",
            "not:food"
        ]
    );
    let spec = parsed.data_spec(&resolver).unwrap();
    assert_eq!(spec.query(), ["expenses", "desc:a b", "not:food"]);

    let nested = BlockBody::parse("bal @nested.args").data_spec(&resolver);
    assert!(
        matches!(nested, Err(SourceError::Args(ArgsError::Nested(_)))),
        "{nested:?}"
    );
    let missing = BlockBody::parse("bal @nope.args").data_spec(&resolver);
    assert!(matches!(
        missing,
        Err(SourceError::Args(ArgsError::Read { .. }))
    ));
    let escape = BlockBody::parse("bal @../../x.args").data_spec(&resolver);
    assert!(matches!(
        escape,
        Err(SourceError::Args(ArgsError::BadPath { .. }))
    ));
    // Expanded words are validated like any others.
    let evil = BlockBody::parse("bal @evil.args").data_spec(&resolver);
    assert!(
        matches!(evil, Err(SourceError::Spec(SpecError::RefusedFlag { .. }))),
        "{evil:?}"
    );
    // Every `@` word is expanded, as hledger would, even in a value position.
    let value = BlockBody::parse("bal -p @x.journal").data_spec(&resolver);
    assert!(matches!(
        value,
        Err(SourceError::Args(ArgsError::BadPath { .. }))
    ));
    let none = BlockBody::parse("bal @shared/spending.args").data_spec(&NoArgsFiles);
    assert!(matches!(
        none,
        Err(SourceError::Args(ArgsError::Read { .. }))
    ));
}

#[test]
fn args_file_limits() {
    let big: &'static str = Box::leak("x\n".repeat(MAX_ARGS_FILE_BYTES).into_boxed_str());
    let many: &'static str = Box::leak("x\n".repeat(MAX_WORDS + 1).into_boxed_str());
    let resolver = files(&[("big.args", big), ("many.args", many)]);
    assert!(matches!(
        BlockBody::parse("bal @big.args").words(&resolver),
        Err(SourceError::Args(ArgsError::TooBig(_)))
    ));
    assert!(matches!(
        BlockBody::parse("bal @many.args").words(&resolver),
        Err(SourceError::Args(ArgsError::TooManyWords))
    ));
}
