//! hledger 2 `assert` rules, checked as diagnostics (plan 55 WP4), against
//! hledger 2.0's own verdicts.
//!
//! `fixtures/assert-rules/capture.sh` ran `hledger check` on `book.journal`
//! with each rule of `rules.txt` appended, and kept hledger's message (or
//! `PASS`) in `expected/NN.txt`. Each rule here must reach the same verdict
//! with the same words.

mod common;

use common::fixtures_dir;
use ledgeline_core::assert_rules::{AssertOutcome, check_assert_rules};
use ledgeline_core::parse_journal;
use ledgeline_core::wire;

/// A date no rule's verdict depends on: the goldens hold no relative dates.
const TODAY: &str = "2026-12-04";

fn dir() -> std::path::PathBuf {
    fixtures_dir().join("assert-rules")
}

/// `book.journal` with `rule` appended, parsed.
fn with_rule(rule: &str) -> ledgeline_core::Journal {
    let book = std::fs::read_to_string(dir().join("book.journal")).expect("book");
    let text = format!("{book}{rule}\n");
    parse_journal(&text, &dir().join("book.journal").to_string_lossy()).expect("parses")
}

#[test]
fn every_rule_reaches_hledger_2s_verdict_in_its_words() {
    let rules = std::fs::read_to_string(dir().join("rules.txt")).expect("rules");
    let rules: Vec<&str> = rules.split("\n---\n").map(str::trim_end).collect();
    assert!(rules.len() >= 20, "the rules file lost rules");
    for (at, rule) in rules.iter().enumerate() {
        let golden = std::fs::read_to_string(dir().join(format!("expected/{:02}.txt", at + 1)))
            .expect("golden");
        let checks = check_assert_rules(&with_rule(rule), TODAY);
        let ours = match checks.as_slice() {
            [] => "PASS".to_string(),
            [check] => {
                assert_eq!(check.outcome, AssertOutcome::Failed, "{rule}");
                // The message quotes the rule first, as hledger does above it.
                let (quoted, detail) = check.message.split_once("\n\n").expect("two parts");
                assert_eq!(quoted, rule.lines().next().unwrap_or_default(), "{rule}");
                detail.to_string()
            }
            more => panic!("{rule}: {} checks", more.len()),
        };
        assert_eq!(ours, golden.trim_end(), "rule {}: {rule}", at + 1);
    }
}

#[test]
fn a_failed_rule_is_an_error_diagnostic_at_its_line() {
    let journal = with_rule("assert some  desc:bonus");
    let diagnostics = wire::journal_to_diagnostics_value(&journal).expect("serializes");
    let found: Vec<&serde_json::Value> = diagnostics["diagnostics"]
        .as_array()
        .expect("array")
        .iter()
        .filter(|d| d["rule"] == "assert-rule")
        .collect();
    assert_eq!(found.len(), 1, "{diagnostics}");
    assert_eq!(found[0]["severity"], "error");
    let message = found[0]["message"].as_str().expect("message");
    assert!(
        message
            .contains("book.journal:22: assert some  desc:bonus\n\nThis assert directive failed"),
        "{message}"
    );
    assert!(found[0].get("txnIndex").is_none());
    assert!(wire::DIAGNOSTIC_RULES.contains(&"assert-rule"));
}

#[test]
fn a_rule_ledgeline_cannot_check_is_a_warning_never_a_guess() {
    for (rule, why) in [
        ("assert none  any:'assets amt:<0'", "`any:` terms"),
        ("assert none  depth:assets=1 balance:<0", "`depth:assets=1`"),
        ("assert none  not:balance:<0", "a negated `balance:` term"),
        (
            "assert none every 2 weeks  assets",
            "the period `every 2 weeks`",
        ),
        (
            "assert some  assets:checking date:'-7 days..'",
            "the date term",
        ),
    ] {
        let checks = check_assert_rules(&with_rule(rule), TODAY);
        assert_eq!(checks.len(), 1, "{rule}");
        assert_eq!(checks[0].outcome, AssertOutcome::Unchecked, "{rule}");
        assert!(
            checks[0].message.contains(why),
            "{rule}: {}",
            checks[0].message
        );
        let diagnostics = wire::journal_to_assert_diagnostics(&with_rule(rule), TODAY);
        assert_eq!(diagnostics.len(), 1);
    }
}

#[test]
fn relative_periods_resolve_against_today() {
    // `to this month` is exclusive: on 2026-03-15 it means January and
    // February, and the salary is missing only in February.
    let journal = with_rule("assert some monthly to this month  income:salary");
    let checks = check_assert_rules(&journal, "2026-03-15");
    assert_eq!(checks.len(), 1);
    assert!(
        checks[0]
            .message
            .ends_with("failed in 1 of 2 periods: 2026-02.\nNo postings matched in that period."),
        "{}",
        checks[0].message
    );
    // By 2026-02-10 only January is past, and it had a salary.
    assert!(check_assert_rules(&journal, "2026-02-10").is_empty());
}

#[test]
fn every_rule_is_checked_and_reported_not_only_the_first() {
    let journal = with_rule("assert some  desc:bonus\nassert none  expenses:food amt:>1000");
    let rules: Vec<usize> = check_assert_rules(&journal, TODAY)
        .iter()
        .map(|check| check.rule)
        .collect();
    assert_eq!(rules, [0, 1]);
}
