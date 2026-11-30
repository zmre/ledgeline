//! The sample books (plan 51): written for two different days, read back
//! the way the app reads them, and checked against the story [`INVOICES`]
//! tells.

use super::*;
use invoicer_core::doc::Status;
use invoicer_core::views::{self, dashboard};
use std::collections::BTreeMap;
use std::path::PathBuf;

/// Two days far apart: late in a month, and early in one (a new year, so
/// the time entries span two months and the story crosses a year end). The
/// second is long past, so a date taken from the clock instead of `today`
/// would show up as one after it.
const DAYS: [&str; 2] = ["2026-11-29", "2025-01-04"];

fn written(today: &str) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("temp dir");
    let folder = dir.path().join("Sample");
    let main = write_sample_books(&folder, today).expect("writes");
    assert_eq!(main, MAIN_FILE);
    (dir, folder)
}

fn open(folder: &Path) -> Session {
    let vault: Arc<dyn Vault> = Arc::new(LocalVault::new(folder));
    Session::open(vault, VaultPath::new(MAIN_FILE).expect("path")).expect("the books open")
}

/// Every file under `folder`, relative, with its bytes.
fn tree(folder: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        for entry in std::fs::read_dir(dir).expect("reads") {
            let path = entry.expect("entry").path();
            if path.is_dir() {
                walk(root, &path, out);
            } else {
                let name = path.strip_prefix(root).expect("inside");
                out.insert(
                    name.to_string_lossy().into_owned(),
                    std::fs::read(&path).expect("reads"),
                );
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(folder, folder, &mut out);
    out
}

fn day(today: &str, offset: i64) -> String {
    Clock::parse(today).expect("a date").day(offset)
}

#[test]
fn the_books_read_with_no_problems() {
    for today in DAYS {
        let (_dir, folder) = written(today);
        let session = open(&folder);
        assert_eq!(session.basis(), invoicer_core::books::Basis::Accrual);
        let report = views::check(&session);
        assert!(
            report.problems.is_empty(),
            "{today}: {:#?}",
            report.problems
        );
        assert_eq!((report.documents, report.customers), (8, 4), "{today}");
        // The journal parses as Ledgeline reads it, and is Ledgeline's
        // sample (moved to this month) with the business after it.
        let journal = std::fs::read_to_string(folder.join(MAIN_FILE)).expect("journal");
        ledgeline_core::parse::parse_journal(&journal, MAIN_FILE).expect("parses");
        let shifted = date_shift::shift_into_month_of(SAMPLE_JOURNAL, today);
        let household: Vec<&str> = shifted.lines().filter(|l| !l.trim().is_empty()).collect();
        let mut lines = journal.lines().filter(|l| !l.trim().is_empty());
        for line in &household {
            assert!(
                lines.any(|l| l == *line),
                "{today}: the sample's line {line:?} is missing or out of order"
            );
        }
    }
}

#[test]
fn the_dashboard_tells_the_story() {
    for today in DAYS {
        let (_dir, folder) = written(today);
        let session = open(&folder);
        let options = dashboard::DashboardOptions::of(session.settings());
        let board = serde_json::to_value(dashboard::dashboard_for(&session, today, &options))
            .expect("serializes");
        let dollars = &board["commodities"][0];
        assert_eq!(board["basis"], "accrual", "{today}");
        assert_eq!(board["invoices"], 8, "{today}");
        // Open: 1005 overdue ($830), 1006 part paid ($1,570 of $3,570) and
        // 1007 ($340), not yet due.
        assert_eq!(
            dollars["outstanding"]["text"], "$2,740.00",
            "{today}: {dollars:#}"
        );
        assert_eq!(dollars["outstanding"]["count"], 3, "{today}");
        assert_eq!(dollars["overdue"]["text"], "$830.00", "{today}");
        assert_eq!(dollars["overdue"]["count"], 1, "{today}");
        assert_eq!(dollars["not_due"]["text"], "$1,910.00", "{today}");
        assert_eq!(dollars["oldest_overdue"]["number"], "1005", "{today}");
        assert_eq!(dollars["oldest_overdue"]["days_past_due"], 25, "{today}");
        // Paid in full: 1001 in 9 days, 1002 in 7, 1004 in 12.
        assert_eq!(board["average_days_to_pay"]["invoices"], 3, "{today}");
        assert_eq!(board["drafts"]["count"], 1, "{today}");
        // The last 30 days: only 1006's part payment.
        let paid = &board["paid"]["commodities"][0];
        assert_eq!(
            (paid["text"].clone(), paid["count"].clone()),
            ("$2,000.00".into(), 1.into())
        );
    }
}

#[test]
fn each_invoice_ends_where_the_story_says() {
    let today = DAYS[0];
    let (_dir, folder) = written(today);
    let session = open(&folder);
    // The status, and the `paid:` mirror as the reconciler wrote it.
    let state = |number: &str| {
        let doc = session.find(number).expect("found");
        let text = std::fs::read_to_string(folder.join(doc.path.as_str())).expect("reads");
        let paid = text
            .lines()
            .find_map(|line| line.strip_prefix("paid: "))
            .unwrap_or_default()
            .to_string();
        (doc.header.status, paid)
    };
    let paid = |offset| day(today, offset);
    assert_eq!(state("1001"), (Some(Status::Sent), paid(-101)));
    assert_eq!(state("1002"), (Some(Status::Sent), paid(-73)));
    assert_eq!(state("1003").0, Some(Status::Void));
    assert_eq!(state("1004"), (Some(Status::Sent), paid(-50)));
    assert_eq!(state("1005"), (Some(Status::Sent), "no".to_string()));
    assert_eq!(
        state("1006"),
        (Some(Status::Sent), format!("partial {} $2,000", paid(-6)))
    );
    assert_eq!(state("1007"), (Some(Status::Sent), "no".to_string()));
    assert_eq!(state("1008").0, Some(Status::Draft));
}

#[test]
fn nothing_is_dated_after_today_and_nothing_is_due_past_its_terms() {
    for today in DAYS {
        let (_dir, folder) = written(today);
        let latest_due = day(today, 30);
        let session = open(&folder);
        let invoices: Vec<_> = session.index().docs().collect();
        assert_eq!(invoices.len(), 8, "{today}");
        for doc in invoices {
            let header = &doc.header;
            let date = header.date.clone().expect("dated");
            assert!(date.as_str() <= today, "{today}: {} dated {date}", doc.path);
            for (what, value) in [
                ("sent_date", header.sent_date.clone()),
                ("void_date", header.void_date.clone()),
            ] {
                if let Some(value) = value {
                    assert!(
                        value.as_str() <= today,
                        "{today}: {} {what} {value}",
                        doc.path
                    );
                }
            }
            let due = header.due_date.clone().expect("a due date");
            assert!(due <= latest_due, "{today}: {} due {due}", doc.path);
        }
        // The business's transactions (and every time entry) too.
        for txn in &session.journal().transactions {
            let business = txn
                .postings
                .iter()
                .any(|p| p.account.0 == RECEIVABLE || p.account.0.starts_with("income:consulting"));
            if business {
                assert!(txn.date.as_str() <= today, "{today}: {}", txn.description);
            }
        }
        // And no file at all holds a date past the latest due date: nothing
        // came from the clock. (The journal's comment lines are Ledgeline's
        // sample's notes about itself, which name its dates as authored.)
        for (file, bytes) in tree(&folder) {
            let text: String = String::from_utf8_lossy(&bytes)
                .lines()
                .filter(|line| file != MAIN_FILE || !line.trim_start().starts_with(';'))
                .collect::<Vec<_>>()
                .join("\n");
            let late: Vec<&str> = (0..text.len().saturating_sub(9))
                .filter_map(|at| text.get(at..at + 10))
                .filter(|d| Clock::parse(d).is_ok() && *d > latest_due.as_str())
                .collect();
            assert!(late.is_empty(), "{today}: {file}: {late:?}");
        }
        let time = tree(&folder.join("time"));
        assert!(!time.is_empty(), "{today}: time entries");
        for (file, bytes) in time {
            for line in String::from_utf8(bytes).expect("text").lines() {
                if let Some(date) = line.get(..10).filter(|d| Clock::parse(d).is_ok()) {
                    assert!(date <= today, "{today}: {file}: {line}");
                }
            }
        }
    }
}

#[test]
fn the_same_day_writes_the_same_bytes() {
    for today in DAYS {
        let (_a, first) = written(today);
        let (_b, second) = written(today);
        assert_eq!(tree(&first), tree(&second), "{today}");
    }
    let (_a, first) = written(DAYS[0]);
    let (_b, second) = written(DAYS[1]);
    assert_ne!(tree(&first), tree(&second), "another day moves the dates");
}

#[test]
fn a_rewrite_replaces_the_old_sample_and_leaves_the_rest() {
    let (dir, folder) = written(DAYS[0]);
    // What a session in the sample left behind: an invoice of its own, an
    // edited customer, a file of the user's beside the books.
    std::fs::write(
        folder.join("invoices/2026-11-30 Extra Invoice 1009.md"),
        "x",
    )
    .expect("w");
    std::fs::write(folder.join("customers/Maya Patel.md"), "edited").expect("w");
    std::fs::write(folder.join("notes.txt"), "mine").expect("w");
    write_sample_books(&folder, DAYS[1]).expect("rewrites");
    let (_fresh_dir, fresh) = written(DAYS[1]);
    let mut rewritten = tree(&folder);
    assert_eq!(rewritten.remove("notes.txt").as_deref(), Some(&b"mine"[..]));
    assert_eq!(rewritten, tree(&fresh), "nothing stale is left");
    drop(dir);
}

#[test]
fn a_folder_with_other_books_is_refused_and_untouched() {
    let dir = tempfile::tempdir().expect("temp dir");
    let folder = dir.path();
    std::fs::write(folder.join(MAIN_FILE), "; my real books\n").expect("w");
    std::fs::create_dir(folder.join("invoices")).expect("mkdir");
    std::fs::write(folder.join("invoices/1.md"), "mine").expect("w");
    let before = tree(folder);
    assert!(matches!(
        write_sample_books(folder, DAYS[0]),
        Err(SampleError::NotASample)
    ));
    assert_eq!(tree(folder), before);
    // Unrelated files alone are no books: the sample is written beside them.
    let other = tempfile::tempdir().expect("temp dir");
    std::fs::write(other.path().join("notes.txt"), "mine").expect("w");
    write_sample_books(other.path(), DAYS[0]).expect("writes");
    assert!(other.path().join(MARKER).is_file());
}

#[test]
fn a_day_that_is_not_a_date_is_refused() {
    let dir = tempfile::tempdir().expect("temp dir");
    for bad in ["", "today", "2026-13-01", "2026-11-1", "2026-11-29T00:00"] {
        assert!(
            matches!(
                write_sample_books(dir.path(), bad),
                Err(SampleError::BadDate(_))
            ),
            "{bad:?}"
        );
    }
    assert_eq!(std::fs::read_dir(dir.path()).expect("reads").count(), 0);
}

#[test]
fn money_is_written_in_the_samples_style() {
    assert_eq!(money(275_000), "$2,750.00");
    assert_eq!(money(95_000), "$950.00");
    assert_eq!(money(123_456_789), "$1,234,567.89");
    assert_eq!(money(5), "$0.05");
}
