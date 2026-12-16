//! Costs inferred from amounts ([`ledgeline_core::implied_costs`]) against
//! hledger, through committed goldens in `fixtures/implied-costs/golden/`
//! (`scripts/gen-implied-costs-goldens.sh`).
//!
//! - The served journal ([`pipeline::processed_journal`]) of each fixture
//!   matches hledger's `print -O json` of it: the same costs on the same
//!   postings, `@` or `@@`, signs and amounts.
//! - Written out ([`implied_costs::make_costs_explicit`], then the editor's
//!   writer), `conversions.journal` becomes `explicit.journal`, and hledger
//!   reads that back with exactly the numbers it infers for the original.
//! - Only the two-commodity shapes hledger infers a cost for balance.
//!
//! `LEDGELINE_HLEDGER_ORACLE_CHECK=1` also runs hledger (`$LEDGELINE_HLEDGER`,
//! else `hledger` on `PATH`): on every fixture against its golden, and on a
//! freshly written explicit form against hledger's inference. With
//! `LEDGELINE_WRITE_GOLDENS=1` the explicit-form test rewrites
//! `explicit.journal` instead of comparing it (then rerun the script).

mod common;

use ledgeline_core::edit::format_transaction;
use ledgeline_core::export::load_journal;
use ledgeline_core::implied_costs;
use ledgeline_core::model::{Journal, PostingType};
use ledgeline_core::oracle::{
    self, CanonTransaction, Difference, Tolerance, compare, compare_with,
};
use ledgeline_core::parse::{check_transaction_balances, parse_journal};
use ledgeline_core::pipeline;
use std::path::{Path, PathBuf};
use std::process::Command;

const OPT_IN: &str = "LEDGELINE_HLEDGER_ORACLE_CHECK";

/// The served fixtures: file, `--auto`, golden.
const SERVED: [(&str, bool, &str); 3] = [
    ("conversions.journal", false, "conversions.json"),
    ("auto.journal", true, "auto.json"),
    ("lots.journal", false, "lots.json"),
];

/// What `explicit.journal` starts with: its provenance and the directives
/// the transactions need to read with the original's styles.
const EXPLICIT_HEADER: &str = "; conversions.journal with the costs hledger infers written out, by \
                               crates/ledgeline-core/tests/implied_costs.rs.\n\ncommodity \
                               $1,000.00\ncommodity 1,000.00 EUR\n\n";

fn dir() -> PathBuf {
    common::fixtures_dir().join("implied-costs")
}

fn raw(name: &str) -> Journal {
    load_journal(&dir().join(name)).expect("the fixture parses")
}

fn golden(name: &str) -> Vec<CanonTransaction> {
    let path = dir().join("golden").join(name);
    let text = std::fs::read_to_string(&path).expect("the golden exists");
    oracle::from_hledger_print(&text).expect("the golden decodes")
}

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

/// `conversions.journal` with its inferred costs written out.
fn explicit_text() -> String {
    let journal = raw("conversions.journal");
    let txns: Vec<String> = journal
        .transactions
        .iter()
        .map(|txn| {
            let mut explicit = implied_costs::make_costs_explicit(txn);
            // A leg the file leaves blank stays blank (an assignment keeps
            // only its assertion).
            for posting in explicit.postings.iter_mut().filter(|p| p.elided) {
                posting.amounts.clear();
            }
            format_transaction(&explicit)
        })
        .collect();
    format!("{EXPLICIT_HEADER}{}", txns.join("\n"))
}

#[test]
fn the_served_journal_matches_hledger() {
    for (name, auto, json) in SERVED {
        let served = pipeline::processed_journal(&raw(name), auto);
        report(
            name,
            &compare(&golden(json), &oracle::from_journal(&served)),
        );
    }
}

#[test]
fn the_served_journal_marks_every_cost_it_inferred() {
    let raw = raw("conversions.journal");
    let served = pipeline::processed_journal(&raw, false);
    for (written, read) in raw.transactions.iter().zip(&served.transactions) {
        for (w, r) in written.postings.iter().zip(&read.postings) {
            for (wa, ra) in w.amounts.iter().zip(&r.amounts) {
                match (wa.cost.as_deref(), ra.cost.as_deref()) {
                    (None, Some(cost)) => assert!(cost.inferred, "{}", read.description),
                    (Some(cost), Some(same)) if cost == same => {
                        assert!(!same.inferred, "{}", read.description);
                    }
                    // A written cost hledger replaces (a cancelling pair).
                    (Some(_), Some(cost)) => assert!(cost.inferred, "{}", read.description),
                    (_, None) => {}
                }
            }
        }
    }
}

#[test]
fn the_writer_writes_the_explicit_form() {
    let text = explicit_text();
    let path = dir().join("explicit.journal");
    if std::env::var_os("LEDGELINE_WRITE_GOLDENS").is_some() {
        std::fs::write(&path, &text).expect("writes explicit.journal");
        return;
    }
    let committed = std::fs::read_to_string(&path).expect("explicit.journal exists");
    assert_eq!(text, committed, "rerun with LEDGELINE_WRITE_GOLDENS=1");
}

#[test]
fn hledger_reads_the_explicit_form_as_it_infers_the_implicit_one() {
    // hledger's own two answers, exactly equal.
    report(
        "hledger: explicit.journal against conversions.journal",
        &compare_with(
            &golden("conversions.json"),
            &golden("explicit.json"),
            Tolerance::Exact,
        ),
    );
    // And the explicit form reads the same in core, with no inference left.
    let explicit = raw("explicit.journal");
    assert_eq!(implied_costs::apply_journal(&explicit), explicit);
    report(
        "core: explicit.journal",
        &compare(&golden("explicit.json"), &oracle::from_journal(&explicit)),
    );
}

#[test]
fn reports_value_a_conversion_at_its_inferred_cost() {
    let raw = raw("conversions.journal");
    let served = pipeline::processed_journal(&raw, false);
    // `-B`: the euros count as the dollars they bought, as hledger's `bal -B`.
    let eur = &served.transactions[0].postings[0].amounts[0];
    let (commodity, quantity) = eur.at_cost_basis().expect("no overflow");
    assert_eq!(
        (commodity.0.as_str(), quantity),
        ("$", ledgeline_core::Dec::new(-100, 0))
    );
    // A price inferred from it, as `hledger prices --infer-market-prices`
    // shows: `P 2026-01-01 EUR $1.11111111`.
    let prices =
        ledgeline_core::reports::infer_market_prices(&served.transactions).expect("no overflow");
    assert!(
        prices.iter().any(|price| price.date == "2026-01-01"
            && price.commodity.0 == "EUR"
            && price.price.commodity.0 == "$"),
        "{prices:?}"
    );
    // The hledger-web `/transactions` JSON carries the cost as hledger's does.
    let wire = serde_json::to_value(ledgeline_core::wire::journal_to_transactions(&served))
        .expect("serializes");
    let hledger: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(dir().join("golden/conversions.json")).expect("golden"),
    )
    .expect("decodes");
    let acost = |json: &serde_json::Value| {
        let cost = &json[0]["tpostings"][0]["pamount"][0]["acost"];
        (
            cost["tag"].clone(),
            cost["contents"]["acommodity"].clone(),
            cost["contents"]["aquantity"]["decimalMantissa"].clone(),
            cost["contents"]["aquantity"]["decimalPlaces"].clone(),
        )
    };
    assert_eq!(acost(&wire), acost(&hledger));
    // The journal view shows what the file writes, as `hledger print` does.
    assert!(eur.shown_cost().is_none());
    assert!(eur.written_cost().is_none());
    assert_eq!(
        format_transaction(&served.transactions[0]),
        format_transaction(&raw.transactions[0])
    );
}

#[test]
fn only_a_conversion_hledger_infers_balances() {
    let unbalanced = |text: &str| {
        let journal = parse_journal(text, "b.journal").expect("parses");
        check_transaction_balances(&journal)
            .expect("no overflow")
            .iter()
            .map(|failure| failure.group)
            .collect::<Vec<_>>()
    };
    for text in [
        "2026-01-01\n    a  -90 EUR\n    b  $100\n",
        "2026-01-01\n    a  10 AAPL\n    b  20 AAPL\n    c  $-3000\n",
        "2026-01-01\n    a  $1\n    b  $-1\n    [c]  -90 EUR\n    [d]  $100\n",
    ] {
        assert_eq!(unbalanced(text), [], "{text}");
    }
    // Two sums of the same sign: hledger reports the entry unbalanced.
    assert_eq!(
        unbalanced("2026-02-08\n    a  90 EUR\n    b  $100\n    c  -1 EUR\n    d  $-1\n"),
        [PostingType::Regular]
    );
    // Two beside a priced amount that does not cancel: likewise.
    assert_eq!(
        unbalanced("2026-02-07\n    a  10 AAPL @ $5\n    b  -50 EUR\n    c  $-50\n    d  $100\n"),
        [PostingType::Regular]
    );
    // Every fixture here balances.
    for (name, _, _) in SERVED {
        assert!(
            check_transaction_balances(&raw(name))
                .expect("no overflow")
                .is_empty(),
            "{name}"
        );
    }
}

// ---------------------------------------------------------------------------
// The live check
// ---------------------------------------------------------------------------

fn hledger_binary() -> PathBuf {
    std::env::var_os("LEDGELINE_HLEDGER")
        .filter(|v| !v.is_empty())
        .map_or_else(|| PathBuf::from("hledger"), PathBuf::from)
}

/// hledger's `print -O json` of `file`, scrubbed environment, `--no-conf`.
fn live_print(file: &Path, auto: bool) -> Vec<CanonTransaction> {
    let mut command = Command::new(hledger_binary());
    command.env_clear().arg("--no-conf");
    for var in ["PATH", "HOME", "TMPDIR", "SYSTEMROOT"] {
        if let Some(value) = std::env::var_os(var) {
            command.env(var, value);
        }
    }
    command.env("LC_ALL", "C.UTF-8").env("LANG", "C.UTF-8");
    if auto {
        command.arg("--auto");
    }
    let output = command
        .arg("-f")
        .arg(file)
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
fn live_hledger_matches_the_goldens_and_reads_the_explicit_form_back() {
    if std::env::var_os(OPT_IN).is_none() {
        eprintln!("skipped: set {OPT_IN}=1 to run hledger");
        return;
    }
    for (name, auto, json) in
        SERVED
            .iter()
            .copied()
            .chain([("explicit.journal", false, "explicit.json")])
    {
        report(
            &format!("live {name}"),
            &compare_with(
                &golden(json),
                &live_print(&dir().join(name), auto),
                Tolerance::Exact,
            ),
        );
    }
    let scratch = tempfile::tempdir().expect("tempdir");
    let written = scratch.path().join("explicit.journal");
    std::fs::write(&written, explicit_text()).expect("writes");
    report(
        "live: the written explicit form against hledger's inference",
        &compare_with(
            &live_print(&dir().join("conversions.journal"), false),
            &live_print(&written, false),
            Tolerance::Exact,
        ),
    );
}
