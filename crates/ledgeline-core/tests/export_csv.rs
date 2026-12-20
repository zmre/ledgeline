//! Posting-row CSV export against hledger 2.0's own
//! `print --auto -O csv`.
//!
//! Byte compatibility with hledger is the contract: the grouped-CSV importer
//! reads this format whether hledger or Ledgeline wrote it.
//!
//! * **Hermetic** — the goldens under `fixtures/export/csv/` were captured from
//!   `hledger 2.0 --no-conf print --auto -O csv` over the named fixtures
//!   (2026-12-04; first captured from 1.52 on 2026-11-12, and identical but
//!   for 2.0's `debit`-before-`credit` order) and are compared byte for byte
//!   in a plain `cargo test`.
//! * **hledger-backed** — with `LEDGELINE_HLEDGER_EXPORT_CHECK=1`
//!   (`just hledger-checks`) EVERY `*.journal` under `fixtures/` that hledger
//!   accepts is exported both ways and compared byte for byte, so a new
//!   fixture exercising a new corner is checked without anyone writing a test.

mod common;

use common::fixtures_dir;
use ledgeline_core::export::{csv::export_csv, load_journal};
use std::path::{Path, PathBuf};
use std::process::Command;

const OPT_IN: &str = "LEDGELINE_HLEDGER_EXPORT_CHECK";

/// Fixture journal (relative to `fixtures/`) → golden CSV (relative to
/// `fixtures/export/csv/`).
const GOLDENS: [(&str, &str); 6] = [
    ("export/csv-edge-cases.journal", "csv-edge-cases.csv"),
    ("sample.journal", "sample.csv"),
    ("account-types/non-english.journal", "non-english.csv"),
    ("export/splits-transfers.journal", "splits-transfers.csv"),
    ("export/multi-currency.journal", "multi-currency.csv"),
    ("export/holding.journal", "holding.csv"),
];

fn ours(journal: &Path) -> String {
    export_csv(&load_journal(journal).expect("fixture parses")).text
}

#[test]
fn matches_the_hledger_goldens() {
    let fixtures = fixtures_dir();
    for (journal, golden) in GOLDENS {
        let expected = std::fs::read_to_string(fixtures.join("export/csv").join(golden))
            .expect("golden readable");
        let actual = ours(&fixtures.join(journal));
        assert_eq!(actual, expected, "{journal} differs from {golden}");
    }
}

#[test]
fn counts_transactions_and_rows() {
    let export = export_csv(&load_journal(&fixtures_dir().join("sample.journal")).expect("parses"));
    assert_eq!(export.rows, export.text.lines().count() - 1);
    assert!(export.transactions > 0 && export.rows >= 2 * export.transactions);
}

/// Every `*.journal` under `dir`, sorted.
fn journals(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            // `oracle/` is the oracle's test corpus (hledger's own test
            // journals among it, some failing on purpose), not books, and
            // `native-check/` probes `hledger check` failures on purpose.
            if path.is_dir()
                && !path.ends_with("fixtures/oracle")
                && !path.ends_with("fixtures/native-check")
            {
                stack.push(path);
            } else if path.extension().is_some_and(|ext| ext == "journal") {
                found.push(path);
            }
        }
    }
    found.sort();
    found
}

/// Fixtures (relative to `fixtures/`) whose export is KNOWN to differ from
/// hledger's, each with the reason. Every entry is a gap to close, not a
/// difference to keep; delete the entry when it closes.
const KNOWN_DIVERGENCES: [(&str, &str); 11] = [
    (
        "crypto/crypto.journal",
        "18-decimal ETH quantities: `Dec::parse` keeps at most MAX_PARSE_PLACES (10) \
         fractional digits and the style precision follows them, while hledger keeps \
         all 18 (verified on 1.52 and 2.0 for posting amounts)",
    ),
    // The hledger 2 corpus fixtures that `tests/corpus.rs` lists in
    // `DIVERGENCES_2`, for the same reasons.
    (
        "corpus/hledger2/include-csv.journal",
        "decision: Ledgeline does not convert an included CSV",
    ),
    // Lot fixtures `tests/lots_corpus.rs` lists in `DIVERGENCES`,
    // for the same reasons.
    (
        "corpus/hledger2/lots/lots-acquire-09.journal",
        "hledger bug: a colon in a lot label hides the lot subaccount",
    ),
    (
        "corpus/hledger2/lots/lots-acquire-35.journal",
        "pre-existing: balance assignments are not resolved",
    ),
    (
        "corpus/hledger2/lots/lots-dispose-35.journal",
        "pre-existing: balance assignments are not resolved",
    ),
    (
        "corpus/hledger2/lots/lots-errors-13.journal",
        "pre-existing: balance assignments are not resolved",
    ),
    (
        "corpus/hledger2/lots/lots-transfer-30.journal",
        "pre-existing: balance assignments are not resolved",
    ),
    (
        "corpus/hledger2/lots/lots-dispose-65.journal",
        "pre-existing: equity conversion postings are not modelled",
    ),
    (
        "corpus/hledger2/lots/lots-dispose-66.journal",
        "pre-existing: equity conversion postings are not modelled",
    ),
    // Undeclared commodities: each amount keeps its own written style, while
    // hledger settles one style per commodity.
    (
        "import/written-style/undeclared-left-then-grouped/target.journal",
        "an undeclared commodity's decimal mark: hledger takes it from the first \
         amount with digit groups (`1.000,00 EUR` makes `EUR10.00` print as `EUR10,00`)",
    ),
    (
        "import/written-style/undeclared-space-groups/target.journal",
        "hledger shows an undeclared amount grouped with spaces with `.` as its \
         decimal mark (`1 000,00 kr` prints `1 000.00 kr`, on 1.52 too); display \
         only, and likely an hledger bug",
    ),
];

/// `corpus/hledger2/` holds syntax and meanings that only hledger 2 has:
/// hledger 1.x rejects some and reads the rest differently, and
/// Ledgeline reads them as hledger 2 does. They are compared only against
/// hledger 2.
const HLEDGER2_ONLY: &str = "corpus/hledger2/";

/// Whether the `hledger` on PATH is 1.x.
fn hledger_is_1x() -> bool {
    Command::new("hledger")
        .arg("--version")
        .output()
        .is_ok_and(|out| String::from_utf8_lossy(&out.stdout).starts_with("hledger 1."))
}

/// `print -O csv` as hledger 2.0 lays it out. hledger 1.52 wrote
/// `"credit","debit"` (the values move with their names, so a debit is still
/// the positive side); Ledgeline's export follows 2.0, and its
/// importer reads both because it finds columns by name.
fn in_hledger_2_column_order(csv_text: &str) -> String {
    let mut reader = csv::ReaderBuilder::new()
        .has_headers(false)
        .from_reader(csv_text.as_bytes());
    let records: Vec<csv::StringRecord> = reader
        .records()
        .collect::<Result<_, _>>()
        .expect("hledger writes valid CSV");
    let Some(header) = records.first() else {
        return csv_text.to_string();
    };
    let at = |name: &str| header.iter().position(|field| field == name);
    let (Some(debit), Some(credit)) = (at("debit"), at("credit")) else {
        return csv_text.to_string();
    };
    if debit < credit {
        return csv_text.to_string();
    }
    let mut writer = csv::WriterBuilder::new()
        .quote_style(csv::QuoteStyle::Always)
        .terminator(csv::Terminator::Any(b'\n'))
        .from_writer(Vec::new());
    for record in &records {
        let mut fields: Vec<&str> = record.iter().collect();
        fields.swap(debit, credit);
        writer.write_record(&fields).expect("write to memory");
    }
    String::from_utf8(writer.into_inner().expect("flush to memory")).expect("UTF-8 in, UTF-8 out")
}

#[test]
fn every_fixture_matches_hledger_print_csv() {
    if std::env::var_os(OPT_IN).is_none() {
        eprintln!("skipping: set {OPT_IN}=1 (or run `just hledger-checks`)");
        return;
    }
    let mut compared = 0;
    let mut failures = Vec::new();
    let skip_hledger2_only = hledger_is_1x();
    for journal in journals(&fixtures_dir()) {
        let file = journal.to_string_lossy().to_string();
        let output = Command::new("hledger")
            .args(["-f", &file, "--no-conf", "print", "--auto", "-O", "csv"])
            .output()
            .expect("hledger runs");
        if !output.status.success() {
            // Deliberately broken fixtures (parse-error cases) — hledger
            // refuses them, so there is nothing to compare against.
            continue;
        }
        let Ok(parsed) = load_journal(&journal) else {
            continue;
        };
        // Time entries are hours, not money: Ledgeline never merges them into
        // the transactions it exports (`Journal::time_transactions`), while
        // `print` lists them. Nothing to compare.
        if !parsed.time_transactions.is_empty() {
            continue;
        }
        let relative = journal
            .strip_prefix(fixtures_dir())
            .map(|path| path.to_string_lossy().replace('\\', "/"))
            .unwrap_or_default();
        if KNOWN_DIVERGENCES
            .iter()
            .any(|(known, _)| *known == relative)
            || (skip_hledger2_only
                && (relative.starts_with(HLEDGER2_ONLY)
                    // A lot book anywhere (fixtures/lots-e2e/): hledger 1.x
                    // tracks no lots, so infers no gain legs.
                    || ledgeline_core::lots::uses_lots(&parsed)))
        {
            continue;
        }
        let theirs = in_hledger_2_column_order(&String::from_utf8_lossy(&output.stdout));
        let ours = export_csv(&parsed).text;
        compared += 1;
        if ours != theirs {
            let first = ours
                .lines()
                .zip(theirs.lines())
                .find(|(a, b)| a != b)
                .map(|(a, b)| format!("\n  ours:   {a}\n  hledger: {b}"))
                .unwrap_or_else(|| {
                    format!(
                        " (line counts {} vs {})",
                        ours.lines().count(),
                        theirs.lines().count()
                    )
                });
            failures.push(format!("{file}:{first}"));
        }
    }
    assert!(compared > 0, "no fixture compared");
    assert!(
        failures.is_empty(),
        "{} of {compared} fixtures differ from hledger:\n{}",
        failures.len(),
        failures.join("\n")
    );
}
