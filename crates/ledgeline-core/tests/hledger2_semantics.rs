//! hledger 2.0 semantics that `print -O json` cannot show (plan 55 WP4): the
//! corpus fixtures under `fixtures/corpus/hledger2/` hold what it can, against
//! hledger 2's own goldens. Each expectation here was checked against hledger
//! 2.0 on the same text (`accounts --declared`, `print --forecast`,
//! `print --auto`), 2026-12-04.

use ledgeline_core::model::{AutoAmount, FindingKind, Journal};
use ledgeline_core::parse_journal;

fn journal(text: &str) -> Journal {
    parse_journal(text, "t.journal").expect("parses")
}

fn accounts(journal: &Journal) -> Vec<&str> {
    journal
        .accounts
        .iter()
        .map(|decl| decl.name.as_str())
        .collect()
}

#[test]
fn aliases_rename_account_directives_and_periodic_and_auto_postings() {
    let j = journal(concat!(
        "alias q = Q\n",
        "alias m = n\n",
        "account assets:q  ; alias: qq\n",
        "account qq:declared\n",
        "~ monthly from 2026-01 to 2026-02\n    qq  1\n    q\n",
        "= desc:x\n    m  1\n    (auto)  -1\n",
    ));
    // `accounts --declared`: assets:q, assets:q:declared.
    assert_eq!(accounts(&j), ["assets:q", "assets:q:declared"]);
    let periodic: Vec<&str> = j.periodic_transactions[0]
        .postings
        .iter()
        .map(|p| p.account.as_str())
        .collect();
    assert_eq!(periodic, ["assets:q", "Q"]);
    let rule = &j.auto_rules[0].postings;
    assert_eq!(rule[0].account, "n");
    assert!(matches!(rule[0].amount, AutoAmount::Fixed(_)));
    // The rule's QUERY is not aliased: it matches the aliased names.
    assert_eq!(j.auto_rules[0].query.raw(), "desc:x");
}

#[test]
fn an_account_tag_alias_names_the_account_as_written_inside_apply_account() {
    // hledger 2.0 prints `p:x` inside the block and `x` after it.
    let j = journal(concat!(
        "apply account p\n",
        "account x  ; alias: y\n",
        "2026-01-01 inside\n    y  $1\n    x\n",
        "end apply account\n",
        "2026-01-02 after\n    y  $1\n    p:x\n",
    ));
    assert_eq!(accounts(&j), ["p:x"]);
    let names = |at: usize| -> Vec<&str> {
        j.transactions[at]
            .postings
            .iter()
            .map(|p| p.account.as_str())
            .collect()
    };
    assert_eq!(names(0), ["p:x", "p:x"]);
    assert_eq!(names(1), ["x", "p:x"]);
}

#[test]
fn a_tag_alias_applies_only_after_its_directive() {
    let j = journal(concat!(
        "2026-01-01 before\n    chk  $1\n    b\n",
        "account assets:checking  ; alias: chk\n",
        "2026-01-02 after\n    chk  $1\n    b\n",
    ));
    assert_eq!(j.transactions[0].postings[0].account.as_str(), "chk");
    assert_eq!(
        j.transactions[1].postings[0].account.as_str(),
        "assets:checking"
    );
}

#[test]
fn an_unreadable_alias_regex_is_a_finding_not_a_failure() {
    // hledger 2 refuses the journal; Ledgeline opens it, says why, and
    // applies the aliases it can.
    let j = journal(concat!(
        "alias /[/ = x\n",
        "alias a = b\n",
        "alias /^(c)$/ = \\3\n",
        "2026-01-01 t\n    a  1\n    c  -1\n",
    ));
    let strict: Vec<(u32, &str)> = j
        .findings
        .iter()
        .filter(|finding| finding.kind == FindingKind::Strict)
        .map(|finding| (finding.line, finding.message.as_str()))
        .collect();
    assert_eq!(strict.len(), 2, "{strict:?}");
    assert_eq!(strict[0].0, 1);
    assert!(strict[1].1.contains("backreference"), "{strict:?}");
    assert_eq!(strict[1].0, 6, "the posting's line");
    let names: Vec<&str> = j.transactions[0]
        .postings
        .iter()
        .map(|p| p.account.as_str())
        .collect();
    assert_eq!(names, ["b", "c"]);
    // Every alias directive is still recorded, for import forwarding.
    assert_eq!(j.aliases.len(), 3);
}
