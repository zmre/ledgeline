//! A bare number with one ambiguous mark (`1,135`) reads as hledger reads it
//! (GitHub #162).
//!
//! * Under a symbol-less `commodity 1,000.00` (or `D 1,000.00`) the directive
//!   declares the EMPTY commodity's style, `.` decimal mark included, so `1,135`
//!   is 1135 and the transaction balances. Ledgeline used to declare a
//!   commodity NAMED `1,000.00` instead, read `1,135` as 1.135, and report a
//!   false "Unbalanced" problem.
//! * With no directive, hledger itself reads `1,135` as 1.135 and refuses the
//!   transaction as unbalanced; so does Ledgeline.
//!
//! Two layers, as in `export_csv.rs`:
//!
//! * **plain** — hledger 2.0's readings, captured 2026-12-05 with
//!   `hledger -f <journal> bal` and `check -s`, compared in a plain `cargo test`;
//! * **hledger-backed** — with `LEDGELINE_HLEDGER_BARE_CHECK=1`
//!   (`just hledger-checks`), each journal goes through `hledger bal -O csv`
//!   and must agree with Ledgeline's own balances and balance check.

mod common;

use common::fixtures_dir;
use ledgeline_core::model::Commodity;
use ledgeline_core::parse::check_transaction_balances;
use ledgeline_core::{Dec, Journal, parse_journal};
use std::collections::BTreeMap;
use std::process::Command;

const OPT_IN: &str = "LEDGELINE_HLEDGER_BARE_CHECK";

const POSTINGS: &str = "\
account assets:bank
account income:a:b
account income:a:c
account income:a:d

2026-08-03 foo, bar
    assets:bank        1,135
    income:a:b          -880
    income:a:c           -55
    income:a:d          -200
";

fn declared() -> String {
    std::fs::read_to_string(
        fixtures_dir()
            .join("bare-numbers")
            .join("ambiguous-mark.journal"),
    )
    .expect("fixture readable")
}

/// The same book under `D 1,000.00` instead of the `commodity` directive.
fn default_directive() -> String {
    format!("D 1,000.00\n\n{POSTINGS}")
}

fn parsed(text: &str) -> Journal {
    parse_journal(text, "bare.journal").expect("parses")
}

/// Each posting's single amount, as `(account, commodity, quantity)`.
fn amounts(journal: &Journal) -> Vec<(String, String, Dec)> {
    journal.transactions[0]
        .postings
        .iter()
        .map(|posting| {
            let amount = &posting.amounts[0];
            (
                posting.account.0.clone(),
                amount.commodity.0.clone(),
                amount.quantity,
            )
        })
        .collect()
}

/// Whether the journal has an unbalanced transaction: the check behind the
/// Problems panel's "Unbalanced" (`rule: "unbalanced"`).
fn unbalanced(journal: &Journal) -> bool {
    !check_transaction_balances(journal)
        .expect("the check runs")
        .is_empty()
}

#[test]
fn a_symbol_less_declaration_makes_the_mark_a_thousands_separator() {
    for (name, text) in [("commodity", declared()), ("D", default_directive())] {
        let journal = parsed(&text);
        let bank = &amounts(&journal)[0];
        assert_eq!((bank.1.as_str(), bank.2), ("", Dec::new(1135, 0)), "{name}");
        assert!(!unbalanced(&journal), "{name}: hledger's `check -s` passes");
    }
    let journal = parsed(&declared());
    let declared: Vec<&Commodity> = journal.commodity_styles.iter().map(|(c, _)| c).collect();
    assert_eq!(declared, [&Commodity(String::new())]);
}

#[test]
fn with_no_declaration_the_mark_is_a_decimal_mark_as_in_hledger() {
    let journal = parsed(POSTINGS);
    assert_eq!(amounts(&journal)[0].2, Dec::new(1135, 3));
    assert!(
        unbalanced(&journal),
        "hledger: `The real postings' sum should be 0 but is -1133,865`"
    );
}

/// A bare number under `D` reads its decimal mark in the same order as any
/// other amount: the commodity's declared mark, then `decimal-mark`, then the
/// literal. A `D` specimen with no mark of its own (which hledger refuses, and
/// Ledgeline reads on) used to force `.`, turning `1,50` into 150.
#[test]
fn a_bare_number_under_d_takes_the_decimal_mark_directive_when_d_has_none() {
    let bare = |head: &str| {
        let text = format!("{head}\n\n2026-08-03 x\n    expenses:food    1,50\n    assets:bank\n");
        amounts(&parsed(&text))[0].2
    };
    assert_eq!(bare("decimal-mark ,\nD 1000 EUR"), Dec::new(150, 2));
    // With nothing declared, the literal's own lone mark decides, as for an
    // undeclared commodity.
    assert_eq!(bare("D 1000 EUR"), Dec::new(150, 2));
    // A later `commodity` directive outranks the `D` specimen's mark.
    assert_eq!(
        bare("D 1000.00 EUR\ncommodity 1.000,00 EUR"),
        Dec::new(150, 2)
    );
    // The specimen's own mark still applies when nothing outranks it
    // (hledger reads `1,50` under `D 1,000.00 EUR` as 150 too).
    assert_eq!(bare("D 1,000.00 EUR"), Dec::new(150, 0));
}

/// hledger's `bal -O csv` balances, `{account: quantity}`, or `None` when
/// hledger refuses the journal.
fn hledger_balances(text: &str) -> Option<BTreeMap<String, Dec>> {
    let dir = std::env::temp_dir().join("ledgeline-bare-number-parsing");
    std::fs::create_dir_all(&dir).expect("temp dir");
    let path = dir.join(format!("{}-{}.journal", std::process::id(), text.len()));
    std::fs::write(&path, text).expect("journal written");
    let output = Command::new("hledger")
        .args(["--no-conf", "-f"])
        .arg(&path)
        .args(["bal", "-N", "-O", "csv", "--layout", "bare"])
        .output()
        .expect("hledger runs");
    std::fs::remove_file(&path).ok();
    if !output.status.success() {
        return None;
    }
    let csv = String::from_utf8(output.stdout).expect("utf-8");
    Some(
        csv.lines()
            .skip(1)
            .map(|line| {
                let cells: Vec<&str> = line.split(',').map(|cell| cell.trim_matches('"')).collect();
                let quantity = Dec::parse(&cells[2].replace(',', ""), '.').expect("a number");
                (cells[0].to_string(), quantity.normalized())
            })
            .collect(),
    )
}

#[test]
fn hledger_reads_these_journals_as_ledgeline_does() {
    if std::env::var_os(OPT_IN).is_none() {
        eprintln!("skipping: set {OPT_IN}=1 (or run `just hledger-checks`)");
        return;
    }
    for (name, text) in [
        ("commodity", declared()),
        ("D", default_directive()),
        ("none", POSTINGS.to_string()),
    ] {
        let journal = parsed(&text);
        match hledger_balances(&text) {
            None => assert!(
                unbalanced(&journal),
                "{name}: hledger refuses it, so must we"
            ),
            Some(theirs) => {
                assert!(!unbalanced(&journal), "{name}: hledger accepts it");
                let ours: BTreeMap<String, Dec> = amounts(&journal)
                    .into_iter()
                    .map(|(account, _, quantity)| (account, quantity.normalized()))
                    .collect();
                assert_eq!(ours, theirs, "{name}");
            }
        }
    }
}
