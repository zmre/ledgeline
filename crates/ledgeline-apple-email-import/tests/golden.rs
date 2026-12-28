//! End to end: the synthetic fixtures → CSV → `hledger print` with the
//! shipped rules file, against goldens in `tests/golden/`.
//!
//! hledger is `$LEDGELINE_HLEDGER`, else `hledger` on PATH; the hledger half
//! is skipped (with a note) when neither runs. `UPDATE_GOLDEN=1` rewrites the
//! goldens.

mod common;

use std::path::{Path, PathBuf};
use std::process::Command;

use common::{fixture, hledger, rules_file};

fn golden(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("golden")
        .join(name)
}

fn check_golden(name: &str, actual: &str) {
    let path = golden(name);
    if std::env::var_os("UPDATE_GOLDEN").is_some() {
        std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        std::fs::write(&path, actual).expect("write golden");
        return;
    }
    let expected = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("{}: {e} (run with UPDATE_GOLDEN=1)", path.display()));
    assert_eq!(
        actual,
        expected,
        "{} differs (UPDATE_GOLDEN=1 to accept)",
        path.display()
    );
}

/// The CLI's CSV for the good fixtures, as hledger would read it.
fn csv_for_fixtures() -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_ledgeline-apple-email-import"))
        .arg("parse")
        .arg(fixture("good"))
        .arg(fixture("other"))
        .output()
        .expect("runs");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).expect("utf-8")
}

#[test]
fn the_csv_matches_its_golden() {
    check_golden("apple-receipts.csv", &csv_for_fixtures());
}

#[test]
fn hledger_reads_it_with_the_example_rules() {
    let Some(hledger) = hledger() else {
        eprintln!("skipped: no hledger (set LEDGELINE_HLEDGER or put hledger on PATH)");
        return;
    };
    let dir = tempfile::tempdir().expect("tempdir");
    let csv = dir.path().join("apple.csv");
    std::fs::write(&csv, csv_for_fixtures()).expect("write csv");
    let run = |args: &[&str]| {
        let out = Command::new(&hledger)
            .arg("-f")
            .arg(&csv)
            .arg("--rules")
            .arg(rules_file())
            .args(args)
            .env("LANG", "C.UTF-8")
            .env("LC_ALL", "C.UTF-8")
            .output()
            .expect("hledger runs");
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        // hledger on Windows ends lines with CRLF; the golden is LF.
        String::from_utf8(out.stdout)
            .expect("utf-8")
            .replace("\r\n", "\n")
    };

    let journal = run(&["print"]);
    check_golden("apple-receipts.journal", &journal);

    // The order tag is on each item's clearing posting, carrying the id, so
    // a receipt's items sum to its total there.
    let clearing_lines: Vec<&str> = journal
        .lines()
        .filter(|line| line.trim_start().starts_with("assets:clearing:apple"))
        .collect();
    assert_eq!(clearing_lines.len(), 16);
    assert!(
        clearing_lines
            .iter()
            .all(|line| line.contains("; order:MZZ")),
        "{journal}"
    );
    assert!(
        journal
            .lines()
            .filter(|line| line.contains("order:"))
            .all(|line| line.trim_start().starts_with("assets:clearing:apple")),
        "order: only on clearing postings"
    );
    let order_total = run(&[
        "bal",
        "assets:clearing:apple",
        "tag:order=MZZ0000001",
        "-N",
        "--flat",
    ]);
    assert!(order_total.contains("$-29.95"), "{order_total}");
    let books = run(&["bal", "-N", "--flat", "assets:clearing"]);
    assert!(books.contains("$-251.84"), "{books}");
    // Codes are the order ids.
    let codes = run(&["print", "code:MZZ0000002"]);
    assert_eq!(codes.matches("(MZZ0000002)").count(), 3, "{codes}");
}

/// Dollars stay `$`, whichever dollar they are; any other currency is
/// written with its code, so euros never count as dollars.
#[test]
fn the_example_rules_write_other_currencies_with_their_code() {
    let Some(hledger) = hledger() else {
        eprintln!("skipped: no hledger (set LEDGELINE_HLEDGER or put hledger on PATH)");
        return;
    };
    let dir = tempfile::tempdir().expect("tempdir");
    let csv = dir.path().join("apple.csv");
    let fixtures = csv_for_fixtures();
    for (code, expense, clearing) in [
        ("USD", "$21.99", "$-21.99"),
        ("CAD", "$21.99", "$-21.99"),
        ("TWD", "$21.99", "$-21.99"),
        ("EUR", "EUR 21.99", "EUR -21.99"),
        ("GBP", "GBP 21.99", "GBP -21.99"),
        ("MXN", "MXN 21.99", "MXN -21.99"),
    ] {
        std::fs::write(&csv, fixtures.replace(",USD,", &format!(",{code},"))).expect("write csv");
        let out = Command::new(&hledger)
            .arg("-n")
            .arg("-f")
            .arg(&csv)
            .arg("--rules")
            .arg(rules_file())
            .args(["print", "code:MZZ0000016"])
            .env("LANG", "C.UTF-8")
            .env("LC_ALL", "C.UTF-8")
            .output()
            .expect("hledger runs");
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let journal = String::from_utf8(out.stdout).expect("utf-8");
        let amounts: Vec<&str> = journal
            .lines()
            .filter_map(|line| line.trim_start().split_once("  "))
            .filter(|(account, _)| account.contains(':'))
            .map(|(_, rest)| rest.split(';').next().unwrap_or_default().trim())
            .collect();
        assert_eq!(amounts, [expense, clearing], "{code}: {journal}");
    }
}
