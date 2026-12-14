//! The binary: exit codes, `-o`, `--rejects`, `--allow-partial`,
//! `--keep-free`, and refusing a config it can't use.

mod common;

use std::process::{Command, Output};

use common::fixture;

fn run(args: &[&std::ffi::OsStr]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_ledgeline-apple-email-import"))
        .args(args)
        .output()
        .expect("runs")
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).to_string()
}

#[test]
fn a_reject_exits_2_writes_nothing_and_saves_the_email() {
    let dir = tempfile::tempdir().expect("tempdir");
    let csv = dir.path().join("apple.csv");
    let rejects = dir.path().join("rejects");
    let out = run(&[
        "parse".as_ref(),
        fixture("good").as_os_str(),
        fixture("bad").as_os_str(),
        "-o".as_ref(),
        csv.as_os_str(),
        "--rejects".as_ref(),
        rejects.as_os_str(),
    ]);
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(!csv.exists(), "no partial CSV without --allow-partial");
    let mut saved: Vec<String> = std::fs::read_dir(&rejects)
        .expect("rejects dir")
        .map(|e| e.expect("entry").file_name().to_string_lossy().to_string())
        .collect();
    saved.sort();
    assert_eq!(saved.len(), 3, "{saved:?}");
    assert!(
        saved.contains(&"2026-11-05-MZZ0000004.eml".to_string()),
        "{saved:?}"
    );
    assert!(
        saved.contains(&"2026-11-07-MZZ0000006.eml".to_string()),
        "{saved:?}"
    );
    // Not parsed far enough for an order id: named after the file.
    assert!(
        saved.contains(&"itemized-store-credit.eml".to_string()),
        "{saved:?}"
    );
    let err = stderr(&out);
    assert!(
        err.contains(
            "rejected 2026-11-05 MZZ0000004: subtotal 2.99 + tax 0.12 is not the total 3.50"
        ),
        "{err}"
    );
    assert!(err.contains("3 rejected"), "{err}");
}

#[test]
fn allow_partial_writes_the_good_rows_and_exits_0() {
    let dir = tempfile::tempdir().expect("tempdir");
    let csv = dir.path().join("apple.csv");
    let out = run(&[
        "parse".as_ref(),
        fixture("good").as_os_str(),
        fixture("bad").as_os_str(),
        "--allow-partial".as_ref(),
        "-o".as_ref(),
        csv.as_os_str(),
    ]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    let text = std::fs::read_to_string(&csv).expect("csv");
    assert_eq!(text.lines().count(), 1 + 16);
    assert!(!text.contains("MZZ0000004"));
    assert!(out.stdout.is_empty(), "-o means nothing on stdout");
}

#[test]
fn keep_free_keeps_zero_dollar_items() {
    let file = fixture("good/itemized-free-item.eml");
    let dropped = run(&["parse".as_ref(), file.as_os_str()]);
    let kept = run(&["parse".as_ref(), file.as_os_str(), "--keep-free".as_ref()]);
    assert_eq!(String::from_utf8_lossy(&dropped.stdout).lines().count(), 2);
    let kept = String::from_utf8_lossy(&kept.stdout).to_string();
    assert_eq!(kept.lines().count(), 3);
    assert!(kept.contains("Free Gift"));
}

#[test]
fn fetch_needs_a_configured_account() {
    let dir = tempfile::tempdir().expect("tempdir");
    let config = dir.path().join("apple-email-import.toml");
    std::fs::write(
        &config,
        "[accounts.proton]\nhost = \"127.0.0.1\"\nport = 1143\nsecurity = \"starttls\"\nusername = \"pat@example.com\"\n",
    )
    .expect("write");
    let out = run(&[
        "--config".as_ref(),
        config.as_os_str(),
        "fetch".as_ref(),
        "--account".as_ref(),
        "gmail".as_ref(),
    ]);
    assert_eq!(out.status.code(), Some(1));
    assert!(
        stderr(&out).contains("no account \"gmail\""),
        "{}",
        stderr(&out)
    );

    let missing = dir.path().join("nope.toml");
    let out = run(&[
        "--config".as_ref(),
        missing.as_os_str(),
        "auth".as_ref(),
        "set".as_ref(),
        "proton".as_ref(),
    ]);
    assert_eq!(out.status.code(), Some(1));
}

/// The currency column of every row in `csv`.
fn currencies(csv: &str) -> Vec<String> {
    let mut lines = csv.lines();
    let header: Vec<&str> = lines.next().expect("header").split(',').collect();
    let at = header
        .iter()
        .position(|name| *name == "currency")
        .expect("a currency column");
    lines
        .map(|line| line.split(',').nth(at).expect("the column").to_string())
        .collect()
}

#[test]
fn currency_says_what_a_dollar_sign_means() {
    let dir = tempfile::tempdir().expect("tempdir");
    let csv = dir.path().join("apple.csv");
    let good = fixture("good/renewal-annual.eml");
    let out = run(&[
        "parse".as_ref(),
        good.as_os_str(),
        "-o".as_ref(),
        csv.as_os_str(),
    ]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    let text = std::fs::read_to_string(&csv).expect("csv");
    assert!(currencies(&text).iter().all(|c| c == "USD"), "{text}");

    let out = run(&[
        "parse".as_ref(),
        good.as_os_str(),
        "--currency".as_ref(),
        "CAD".as_ref(),
        "-o".as_ref(),
        csv.as_os_str(),
    ]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    let text = std::fs::read_to_string(&csv).expect("csv");
    let found = currencies(&text);
    assert!(
        !found.is_empty() && found.iter().all(|c| c == "CAD"),
        "{text}"
    );
}

#[test]
fn a_currency_that_is_not_a_code_is_refused() {
    let out = run(&[
        "parse".as_ref(),
        fixture("good").as_os_str(),
        "--currency".as_ref(),
        "cad".as_ref(),
    ]);
    assert_eq!(out.status.code(), Some(2), "clap's usage error");
    assert!(
        stderr(&out).contains("three capital letters"),
        "{}",
        stderr(&out)
    );
}
