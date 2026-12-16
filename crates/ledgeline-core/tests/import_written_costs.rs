//! An imported entry balanced by two commodities, as the native import
//! writes it ([`engine::render_entries`]): with the conversion cost hledger
//! infers written out (`importExplicitCosts`, the default) or without it.
//! Either form, appended to a journal, reads back with the numbers hledger
//! reads from the statement itself.
//!
//! Always on: core's read of each written form against core's read of the
//! statement (which `tests/oracle_import.rs` holds to hledger's).
//! `LEDGELINE_HLEDGER_ORACLE_CHECK=1` also runs hledger (`$LEDGELINE_HLEDGER`,
//! else `hledger` on `PATH`): its `print -O json` of each written journal
//! against its own read of the statement, exactly, and core's read against
//! both.

use ledgeline_core::import::engine::{self, ImpliedCosts, WriteStyle};
use ledgeline_core::oracle::{
    self, CanonTransaction, Difference, Tolerance, compare, compare_with,
};
use ledgeline_core::parse::parse_journal;
use ledgeline_core::rules::exec;
use ledgeline_core::{implied_costs, pipeline};
use std::path::{Path, PathBuf};
use std::process::Command;

const OPT_IN: &str = "LEDGELINE_HLEDGER_ORACLE_CHECK";

/// The journal the entries are appended to: its styles group both
/// commodities, with a decimal comma for euros.
const TARGET: &str = "commodity $1,000.00\ncommodity 1.000,00 EUR\n\n";

/// One statement: its rules and its rows.
struct Case {
    name: &'static str,
    rules: &'static str,
    csv: &'static str,
    /// What the explicit form writes on its first entry.
    cost: &'static str,
}

const CASES: [Case; 2] = [
    // One posting in the first commodity: a total cost, `@@`.
    Case {
        name: "total",
        rules: "fields date, description, usd, eur\n\
                account1 assets:usd\namount1 %usd\ncurrency1 $\n\
                account2 assets:eur\namount2 %eur\ncurrency2 EUR\n",
        csv: "2026-02-01,Exchange,-1000.00,925.50\n\
              2026-02-02,Again,-2500,2300\n\
              2026-02-03,Back,1234.56,-1100.00\n",
        cost: "$-1,000.00 @@ 925,50 EUR",
    },
    // Two postings in it: a unit cost, `@`.
    Case {
        name: "unit",
        rules: "fields date, description, card, cash, eur\n\
                account1 assets:card\namount1 %card\ncurrency1 $\n\
                account2 assets:cash\namount2 %cash\ncurrency2 $\n\
                account3 assets:eur\namount3 %eur\ncurrency3 EUR\n",
        csv: "2026-03-01,Split,-600.00,-400.00,925.50\n\
              2026-03-02,Split again,-1500,-500,1800\n",
        cost: "$-600.00 @ 0,9255 EUR",
    },
];

fn report(what: &str, diffs: &[Difference]) {
    assert!(
        diffs.is_empty(),
        "{what}: {} difference(s)\n{}",
        diffs.len(),
        diffs
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n")
    );
}

/// The case's statement and rules, in `dir`.
fn write_case(dir: &Path, case: &Case) -> (PathBuf, PathBuf) {
    let csv = dir.join(format!("{}.csv", case.name));
    let rules = dir.join(format!("{}.csv.rules", case.name));
    std::fs::write(&csv, case.csv).expect("writes the csv");
    std::fs::write(&rules, case.rules).expect("writes the rules");
    (csv, rules)
}

/// The journal `TARGET` with the case's entries appended, written `costs`'s
/// way.
fn written(csv: &Path, rules: &Path, costs: ImpliedCosts) -> String {
    let conversion = exec::convert_file(csv, rules).expect("converts");
    let target = parse_journal(TARGET, "target.journal").expect("parses");
    format!(
        "{TARGET}{}",
        engine::render_entries(
            &conversion.journal.transactions,
            &WriteStyle::of(&target),
            costs,
        )
    )
}

/// Core's read of a journal text, as Ledgeline serves it.
fn core_read(text: &str) -> Vec<CanonTransaction> {
    let raw = parse_journal(text, "written.journal").expect("the written journal parses");
    oracle::from_journal(&pipeline::processed_journal(&raw, false))
}

#[test]
fn both_forms_read_back_as_the_statement() {
    let scratch = tempfile::tempdir().expect("tempdir");
    for case in &CASES {
        let (csv, rules) = write_case(scratch.path(), case);
        let statement = oracle::from_journal(&implied_costs::apply_journal(
            &exec::convert_file(&csv, &rules).expect("converts").journal,
        ));
        let explicit = written(&csv, &rules, ImpliedCosts::Explicit);
        let implicit = written(&csv, &rules, ImpliedCosts::Implicit);
        assert!(explicit.contains(case.cost), "{}: {explicit}", case.name);
        assert!(!implicit.contains('@'), "{}: {implicit}", case.name);
        // The explicit form leaves nothing to infer.
        let raw = parse_journal(&explicit, "explicit.journal").expect("parses");
        assert_eq!(implied_costs::apply_journal(&raw), raw, "{}", case.name);
        report(
            &format!("{}: core, explicit", case.name),
            &compare(&statement, &core_read(&explicit)),
        );
        report(
            &format!("{}: core, implicit", case.name),
            &compare(&statement, &core_read(&implicit)),
        );
    }
}

fn hledger_binary() -> PathBuf {
    std::env::var_os("LEDGELINE_HLEDGER")
        .filter(|v| !v.is_empty())
        .map_or_else(|| PathBuf::from("hledger"), PathBuf::from)
}

/// hledger's `print -O json` of `file` (read with `rules` when given),
/// scrubbed environment, `--no-conf`.
fn live_print(file: &Path, rules: Option<&Path>) -> Vec<CanonTransaction> {
    let mut command = Command::new(hledger_binary());
    command.env_clear().arg("--no-conf");
    for var in ["PATH", "HOME", "TMPDIR", "SYSTEMROOT"] {
        if let Some(value) = std::env::var_os(var) {
            command.env(var, value);
        }
    }
    command.env("LC_ALL", "C.UTF-8").env("LANG", "C.UTF-8");
    command.arg("-f").arg(file);
    if let Some(rules) = rules {
        command.arg("--rules").arg(rules);
    }
    let output = command
        .args(["print", "-O", "json"])
        .output()
        .expect("hledger runs");
    assert!(
        output.status.success(),
        "hledger refused {}: {}",
        file.display(),
        String::from_utf8_lossy(&output.stderr)
    );
    oracle::from_hledger_print(&String::from_utf8_lossy(&output.stdout)).expect("decodes")
}

#[test]
fn live_hledger_reads_both_forms_as_its_import_of_the_statement() {
    if std::env::var_os(OPT_IN).is_none() {
        eprintln!("skipped: set {OPT_IN}=1 to run hledger");
        return;
    }
    let scratch = tempfile::tempdir().expect("tempdir");
    for case in &CASES {
        let (csv, rules) = write_case(scratch.path(), case);
        let statement = live_print(&csv, Some(&rules));
        for (form, costs) in [
            ("explicit", ImpliedCosts::Explicit),
            ("implicit", ImpliedCosts::Implicit),
        ] {
            let text = written(&csv, &rules, costs);
            let journal = scratch.path().join(format!("{}-{form}.journal", case.name));
            std::fs::write(&journal, &text).expect("writes the journal");
            report(
                &format!("{}: hledger, {form}", case.name),
                &compare_with(&statement, &live_print(&journal, None), Tolerance::Exact),
            );
            report(
                &format!("{}: core against hledger, {form}", case.name),
                &compare(&statement, &core_read(&text)),
            );
        }
    }
}
