//! The hledger journal export ([`ledgeline_core::export::journal`]) round
//! trip: what it writes, Ledgeline reads back as the same transactions —
//! and, opt-in with `LEDGELINE_HLEDGER_EXPORT_CHECK=1` (`just hledger-checks`),
//! real hledger accepts it and balances it the same way.
//!
//! `fixtures/export/hledger-export/` is synthetic: an alias, `apply account`,
//! an include, an `=` rule, elided amounts, a cost, virtual postings, a
//! posting date, a balance assertion and a balance assignment, and typed
//! account directives; plus a file written with a decimal comma.

mod common;

use common::fixtures_dir;
use ledgeline_core::auto::apply_journal;
use ledgeline_core::export::journal::{JournalExport, hledger_journal};
use ledgeline_core::export::load_journal;
use ledgeline_core::model::{Journal, Transaction};
use ledgeline_core::parse_journal;
use ledgeline_core::reports::{account_decls, declared_types};
use std::path::{Path, PathBuf};
use std::process::Command;

fn fixture(name: &str) -> PathBuf {
    fixtures_dir().join("export/hledger-export").join(name)
}

/// The journal as the app holds it: includes followed, `=` rules applied.
fn load(name: &str) -> Journal {
    apply_journal(&load_journal(&fixture(name)).expect("fixture parses"))
}

fn all(journal: &Journal) -> Vec<u32> {
    (0..u32::try_from(journal.transactions.len()).expect("small")).collect()
}

fn export(journal: &Journal, positions: &[u32], filters: Vec<String>) -> String {
    hledger_journal(
        journal,
        positions,
        &JournalExport {
            title: Some("Fixture books"),
            exported_on: "2026-12-11",
            filters,
        },
    )
}

/// A transaction as the round trip must keep it: header fields, then each
/// written (not generated) posting's account, type, amounts and assertion.
fn shape(txn: &Transaction) -> String {
    let mut out = format!(
        "{} {:?} ({}) {} ;{}",
        txn.date,
        txn.status,
        txn.code,
        txn.description,
        txn.comment.trim()
    );
    for posting in txn
        .postings
        .iter()
        .filter(|posting| posting.generated.is_none())
    {
        let amounts: Vec<String> = posting
            .amounts
            .iter()
            .map(|amount| {
                let cost = amount.cost.as_deref().map_or(String::new(), |cost| {
                    format!(
                        " @{:?} {:?} {}",
                        cost.kind,
                        cost.amount.quantity.normalized(),
                        cost.amount.commodity.0
                    )
                });
                format!(
                    "{:?} {}{cost}",
                    amount.quantity.normalized(),
                    amount.commodity.0
                )
            })
            .collect();
        out.push_str(&format!(
            "\n  {:?} {} [{}] date={:?} assert={} ;{}",
            posting.ptype,
            posting.account.0,
            amounts.join(", "),
            posting.date,
            posting.balance_assertion.is_some(),
            posting.comment.trim()
        ));
    }
    out
}

fn shapes(journal: &Journal) -> Vec<String> {
    let mut txns: Vec<&Transaction> = journal.transactions.iter().collect();
    txns.sort_by(|a, b| a.date.cmp(&b.date));
    txns.into_iter().map(shape).collect()
}

#[test]
fn a_whole_export_reads_back_as_the_same_transactions() {
    let journal = load("main.journal");
    let text = export(&journal, &all(&journal), Vec::new());
    let back = parse_journal(&text, "export.journal").expect("the export parses");
    assert_eq!(shapes(&back), shapes(&journal), "\n{text}");
}

#[test]
fn names_are_canonical_and_nothing_generated_is_written() {
    let journal = load("main.journal");
    let text = export(&journal, &all(&journal), Vec::new());
    // The alias and `apply account` are resolved; neither directive is needed.
    assert!(text.contains("    assets:bank:checking"), "{text}");
    assert!(!text.contains("chk"), "{text}");
    assert!(text.contains("business:assets:receivable"), "{text}");
    assert!(!text.contains("\napply account"), "{text}");
    assert!(!text.contains("\nalias"), "{text}");
    // The `=` rule's posting is left out, and so is the rule.
    assert!(!text.contains("budget:food"), "{text}");
    // The elided legs stay blank; the computed cost is not frozen in.
    assert!(text.contains("    assets:bank:checking\n"), "{text}");
    assert!(!text.contains("-31.50"), "{text}");
    // The balance assignment stays one.
    assert!(text.contains("assets:bank:checking  = $2250.00"), "{text}");
}

#[test]
fn the_header_says_what_was_exported() {
    let journal = load("main.journal");
    let text = export(&journal, &all(&journal), Vec::new());
    assert!(text.starts_with(
        "; Exported from Ledgeline (Fixture books) on 2026-12-11\n; Every transaction in the journal: 7 transactions.\n"
    ));
    let filtered = export(
        &journal,
        &[0, 1],
        vec!["Dates: 2026-01-01 to 2026-01-03".into()],
    );
    assert!(
        filtered.contains("; 2 transactions matching:\n;   Dates: 2026-01-01 to 2026-01-03\n"),
        "{filtered}"
    );
}

#[test]
fn directives_carry_commodity_styles_and_account_types() {
    let journal = load("main.journal");
    let text = export(&journal, &all(&journal), Vec::new());
    assert!(text.contains("\ncommodity $1,000.00\n"), "{text}");
    // ACME is undeclared: its report style, ending in its decimal mark so
    // hledger cannot read `1,000` as one and a decimal.
    assert!(text.contains("\ncommodity 1,000. ACME\n"), "{text}");
    assert!(text.contains("\naccount assets  ; type: A\n"), "{text}");
    assert!(
        text.contains("\naccount assets:bank:checking  ; type: C, note: everyday account\n"),
        "{text}"
    );
    // Declarations nothing exported posts under are left out: `income` and
    // `liabilities` here, since `apply account` moved the invoice under
    // `business:`. Every one written keeps its type.
    let back = declared_types(&account_decls(
        &parse_journal(&text, "export.journal").expect("parses"),
    ));
    let original = declared_types(&account_decls(&journal));
    assert_eq!(
        back.keys().collect::<Vec<_>>(),
        ["assets", "assets:bank:checking", "equity", "expenses"]
    );
    for (account, kind) in &back {
        assert_eq!(original.get(account), Some(kind), "{account}");
    }
}

#[test]
fn a_filtered_export_drops_assertions_and_writes_assignments_out() {
    let journal = load("main.journal");
    let positions: Vec<u32> = journal
        .transactions
        .iter()
        .enumerate()
        .filter(|(_, txn)| txn.date.as_str() >= "2026-01-20")
        .map(|(at, _)| u32::try_from(at).expect("small"))
        .collect();
    let text = export(&journal, &positions, vec!["Dates: 2026-01-20 to …".into()]);
    assert!(!text.contains("= $"), "{text}");
    // The assignment's computed -$34.30 is written; the fee leg stays elided.
    assert!(text.contains("assets:bank:checking  $-34.30"), "{text}");
    let back = parse_journal(&text, "export.journal").expect("a partial export still parses");
    assert_eq!(back.transactions.len(), 3);
}

#[test]
fn a_decimal_comma_journal_reads_back_alike() {
    let journal = load("comma.journal");
    let text = export(&journal, &all(&journal), Vec::new());
    assert!(text.contains("\ndecimal-mark ,\n"), "{text}");
    assert!(text.contains("\ncommodity 1.000,00 EUR\n"), "{text}");
    let back = parse_journal(&text, "export.journal").expect("parses");
    assert_eq!(shapes(&back), shapes(&journal), "\n{text}");
}

#[test]
fn transactions_are_in_print_order_whatever_the_positions_order() {
    let journal = load("main.journal");
    let mut positions = all(&journal);
    positions.reverse();
    positions.push(0);
    assert_eq!(
        export(&journal, &positions, Vec::new()),
        export(&journal, &all(&journal), Vec::new())
    );
}

// ---------------------------------------------------------------------------
// Opt-in: does real hledger read the export as the same books?
// ---------------------------------------------------------------------------

const OPT_IN: &str = "LEDGELINE_HLEDGER_EXPORT_CHECK";

fn hledger(file: &Path, args: &[&str]) -> String {
    let binary = std::env::var_os("LEDGELINE_HLEDGER").unwrap_or_else(|| "hledger".into());
    let output = Command::new(binary)
        .arg("--no-conf")
        .arg("-f")
        .arg(file)
        .args(args)
        .output()
        .expect("hledger runs");
    assert!(
        output.status.success(),
        "hledger {args:?} on {}: {}",
        file.display(),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).replace("\r\n", "\n")
}

#[test]
fn hledger_balances_the_export_like_the_original() {
    if std::env::var_os(OPT_IN).is_none() {
        eprintln!("skipped; set {OPT_IN}=1 to run it");
        return;
    }
    let scratch =
        std::env::temp_dir().join(format!("ledgeline-export-journal-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&scratch);
    std::fs::create_dir_all(&scratch).expect("scratch dir");
    for name in ["main.journal", "comma.journal"] {
        let journal = load(name);
        let path = scratch.join(name);
        std::fs::write(&path, export(&journal, &all(&journal), Vec::new())).expect("write");
        // Assertions included: the whole export must pass hledger's checks.
        hledger(&path, &["check"]);
        // Without --auto on both sides: the export carries no rules.
        for report in [&["bal", "-N", "--flat"][..], &["reg", "-w", "200"][..]] {
            assert_eq!(
                hledger(&path, report),
                hledger(&fixture(name), report),
                "{name}: hledger {report:?}"
            );
        }
    }
    let _ = std::fs::remove_dir_all(&scratch);
}
