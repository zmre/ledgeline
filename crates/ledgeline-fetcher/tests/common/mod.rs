//! Shared by the GitHub recipe suites: a clock that only moves when the
//! client waits, the recipe folder, and running hledger on a CSV.

#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{DateTime, TimeDelta, Utc};
use futures::future::BoxFuture;
use ledgeline_fetcher::http::Clock;

/// Time only moves when the client sleeps (pacing, retries).
pub struct FakeClock {
    now: Mutex<DateTime<Utc>>,
}

impl FakeClock {
    pub fn at(rfc3339: &str) -> Arc<Self> {
        Arc::new(Self {
            now: Mutex::new(
                DateTime::parse_from_rfc3339(rfc3339)
                    .expect("time")
                    .with_timezone(&Utc),
            ),
        })
    }

    pub fn advance(&self, by: TimeDelta) {
        *self.now.lock().expect("lock") += by;
    }
}

impl Clock for FakeClock {
    fn now(&self) -> DateTime<Utc> {
        *self.now.lock().expect("lock")
    }

    fn sleep(&self, duration: Duration) -> BoxFuture<'static, ()> {
        self.advance(TimeDelta::from_std(duration).expect("delta"));
        Box::pin(async {})
    }
}

pub fn crate_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

pub fn recipe_dir() -> PathBuf {
    crate_dir().join("recipes/github")
}

/// The installed hledger, if any (`LEDGELINE_HLEDGER`, else `hledger`).
pub fn hledger() -> Option<String> {
    let bin = std::env::var("LEDGELINE_HLEDGER").unwrap_or_else(|_| "hledger".to_string());
    std::process::Command::new(&bin)
        .arg("--version")
        .stdin(Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|_| bin)
}

/// `hledger print` of `csv` read with `rules`. `-f csv:FILE --rules RULES`
/// reads FILE and ignores the rules' `source` line.
///
/// Also asserts that every posting has an amount the rules file wrote out
/// and every amount a commodity, what Ledgeline's import screen counts as
/// fatal when it scores a rules file. hledger's JSON fills in an amount it
/// inferred, so a missing one shows only in the printed text, where hledger
/// leaves it out.
pub async fn hledger_print(bin: &str, csv: &[u8], rules: &Path) -> String {
    let data = tempfile::tempdir().expect("tempdir");
    let csv_file = data.path().join("data.csv");
    tokio::fs::write(&csv_file, csv).await.expect("write csv");
    let json = print(bin, &csv_file, rules, &["-O", "json"]).await;
    assert_every_amount_has_commodity(&json, rules);
    let text = print(bin, &csv_file, rules, &[]).await;
    assert_no_amountless_posting(&text, rules);
    text
}

async fn print(bin: &str, csv_file: &Path, rules: &Path, extra: &[&str]) -> String {
    let printed = tokio::time::timeout(
        Duration::from_secs(60),
        tokio::process::Command::new(bin)
            .arg("-f")
            .arg(format!("csv:{}", csv_file.display()))
            .arg("--rules")
            .arg(rules)
            .arg("print")
            .args(extra)
            // The shipped rules hold UTF-8 (→, —); the nix sandbox's locale
            // is ASCII, and hledger reads files in the locale's encoding.
            .env("LANG", "C.UTF-8")
            .env("LC_ALL", "C.UTF-8")
            .stdin(Stdio::null())
            .output(),
    )
    .await
    .expect("hledger timed out")
    .expect("hledger runs");
    assert!(
        printed.status.success(),
        "{}",
        String::from_utf8_lossy(&printed.stderr)
    );
    String::from_utf8_lossy(&printed.stdout).into_owned()
}

/// Every posting line in `hledger print` text has an amount after the
/// account (two spaces or more apart); a comment line has no posting.
fn assert_no_amountless_posting(text: &str, rules: &Path) {
    for line in text.lines().filter(|l| l.starts_with([' ', '\t'])) {
        let posting = line.split(';').next().unwrap_or_default().trim();
        assert!(
            posting.is_empty() || posting.contains("  "),
            "{}: amountless posting `{posting}`",
            rules.display()
        );
    }
}

/// Every posting in `hledger print -O json` output has an amount, and every
/// amount a commodity.
fn assert_every_amount_has_commodity(json: &str, rules: &Path) {
    let txns: serde_json::Value = serde_json::from_str(json).expect("hledger json");
    let txns = txns.as_array().expect("a list of transactions");
    for txn in txns {
        let postings = txn["tpostings"].as_array().expect("tpostings");
        for posting in postings {
            let amounts = posting["pamount"].as_array().expect("pamount");
            assert!(
                !amounts.is_empty(),
                "{}: amountless posting to {} in {}",
                rules.display(),
                posting["paccount"],
                txn["tdescription"]
            );
            for amount in amounts {
                assert!(
                    amount["acommodity"].as_str().is_some_and(|c| !c.is_empty()),
                    "{}: amount without a commodity on {} in {}",
                    rules.display(),
                    posting["paccount"],
                    txn["tdescription"]
                );
            }
        }
    }
}

/// Whitespace runs collapsed, so column alignment doesn't matter.
pub fn normalized(text: &str) -> String {
    text.lines()
        .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string()
}
