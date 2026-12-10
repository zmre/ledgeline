//! The sample books (plan 51): generated for two different days, read back
//! the way the app reads them, and checked against the story [`INVOICES`]
//! tells; the checked-in copy both apps open checked against the generator;
//! and that copy moved through time, checked to tell the same story.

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
    let main = generate_sample_books(&folder, today).expect("writes");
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
        // 1005's care plan is earned monthly from its date: two months due.
        assert_eq!(
            board["recognition"]["due"], 2,
            "{today}: {}",
            board["recognition"]
        );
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
        // sample's notes about itself, which name its dates as authored. The
        // projection scenario is the future by design, and a recognition
        // schedule's renewal date is its start plus its term.)
        for (file, bytes) in tree(&folder) {
            if file == SAMPLE_PROJECTION_FILE {
                continue;
            }
            let text: String = String::from_utf8_lossy(&bytes)
                .lines()
                .filter(|line| file != MAIN_FILE || !line.trim_start().starts_with(';'))
                .map(|line| line.split(", renewal-date:").next().unwrap_or(line))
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
    generate_sample_books(&folder, DAYS[1]).expect("rewrites");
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
        generate_sample_books(folder, DAYS[0]),
        Err(SampleError::NotASample)
    ));
    assert_eq!(tree(folder), before);
    // Unrelated files alone are no books: the sample is written beside them.
    let other = tempfile::tempdir().expect("temp dir");
    std::fs::write(other.path().join("notes.txt"), "mine").expect("w");
    generate_sample_books(other.path(), DAYS[0]).expect("writes");
    assert!(other.path().join(MARKER).is_file());
}

#[test]
fn a_day_that_is_not_a_date_is_refused() {
    let dir = tempfile::tempdir().expect("temp dir");
    for bad in ["", "today", "2026-13-01", "2026-11-1", "2026-11-29T00:00"] {
        assert!(
            matches!(
                generate_sample_books(dir.path(), bad),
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

#[test]
fn the_contractor_the_purchase_order_and_the_templates_are_there() {
    use invoicer_core::time::TimeBooks;
    use invoicer_core::time::pay::{self, PayLines, PayRequest};
    let today = DAYS[0];
    let (_dir, folder) = written(today);
    let session = open(&folder);
    // Riley's bill is booked to the payable, and the time it paid is tagged.
    let journal = std::fs::read_to_string(folder.join(MAIN_FILE)).expect("journal");
    let bill = format!(
        "{} {CONTRACTOR_NOTE} | RC-0142  ; reference: RC-0142, due: {}",
        day(today, -4),
        day(today, 11)
    );
    assert!(journal.contains(&bill), "{journal}");
    assert!(journal.contains("liabilities:accounts payable  $-300.00"));
    let riley = tree(&folder.join("time/riley"));
    let lines: Vec<String> = riley
        .values()
        .flat_map(|bytes| {
            String::from_utf8_lossy(bytes)
                .lines()
                .map(str::to_string)
                .collect::<Vec<_>>()
        })
        .filter(|line| line.starts_with("    "))
        .collect();
    assert_eq!(lines.len(), 3, "{lines:?}");
    assert_eq!(
        lines.iter().filter(|l| l.contains("bill: RC-0142")).count(),
        2
    );
    // The rest waits on To pay.
    let books = TimeBooks::open(session.shared_vault(), session.main().clone()).expect("time");
    let book = books.load().expect("loads").expect("a time book");
    let to_pay = pay::preview(
        &book,
        session.index(),
        session.journal(),
        &PayRequest {
            person: CONTRACTOR.to_string(),
            from: None,
            to: None,
            entries: None,
            lines: PayLines::Account,
            note: None,
            create_note: None,
            rate: None,
            expense_account: None,
            payable_account: None,
            terms: None,
            save_to_note: false,
            date: None,
            reference: None,
            preview: true,
        },
        today,
    )
    .expect("previews");
    assert_eq!(to_pay.entries.len(), 1, "{to_pay:#?}");
    assert_eq!(to_pay.amount.as_deref(), Some("$90.00"));
    assert!(
        to_pay.ready,
        "the note has what a bill needs: {:?}",
        to_pay.needs
    );
    // Northwind's purchase order, with its attachment; Maya's own template.
    let northwind =
        std::fs::read_to_string(folder.join("customers/Northwind Traders.md")).expect("note");
    assert!(northwind.contains("reference: PO 4471"), "{northwind}");
    assert!(
        northwind.contains(&format!("expires: {}", day(today, 30))),
        "{northwind}"
    );
    assert!(folder.join(PO_FILE).is_file());
    let maya = std::fs::read_to_string(folder.join("customers/Maya Patel.md")).expect("note");
    assert!(
        maya.contains("invoice_template: /invoices/tpl/modern.html"),
        "{maya}"
    );
    let reissue = session.find("1004").expect("found");
    let text = std::fs::read_to_string(folder.join(reissue.path.as_str())).expect("reads");
    assert!(
        text.contains("template: /invoices/tpl/modern.html"),
        "{text}"
    );
    assert!(folder.join("invoices/tpl/classic.html").is_file());
    // The saved projection scenario, moved as Ledgeline's sample moves it.
    assert_eq!(
        std::fs::read_to_string(folder.join(SAMPLE_PROJECTION_FILE)).expect("scenario"),
        date_shift::shift_alongside(SAMPLE_JOURNAL, SAMPLE_PROJECTION, today)
    );
}

/// The checked-in sample books are exactly what the generator writes as of
/// their reference date.
#[test]
fn the_checked_in_sample_books_are_the_generators() {
    let (_dir, folder) = written(REFERENCE_DATE);
    let generated = embeddable(&folder).expect("reads");
    let checked_in: Vec<(String, String)> = sample_books::authored()
        .iter()
        .map(|(path, text)| ((*path).to_string(), (*text).to_string()))
        .collect();
    let names =
        |files: &[(String, String)]| files.iter().map(|(p, _)| p.clone()).collect::<Vec<_>>();
    assert_eq!(
        names(&checked_in),
        names(&generated),
        "the sample books' files changed: run `just sample-books`"
    );
    for ((path, text), (_, wanted)) in checked_in.iter().zip(&generated) {
        assert!(
            text == wanted,
            "crates/ledgeline-core/src/sample_books/{path} is out of date: run `just sample-books`"
        );
    }
    // Written as of their own date, the files are the checked-in ones.
    assert_eq!(
        sample_books::files_for(REFERENCE_DATE).expect("a date"),
        checked_in
    );
}

/// Each invoice's state as the list and Home show it: status, open,
/// overdue, and how much is paid (`no`, `partial`, `paid`).
fn invoice_states(folder: &Path, today: &str) -> Vec<(String, String, bool, bool, &'static str)> {
    let session = open(folder);
    let problems = views::document_problems(&session);
    let mut states: Vec<_> = views::list(
        session.index(),
        Some(session.book_states()),
        &problems,
        &views::ListQuery::default(),
        today,
    )
    .into_iter()
    .map(|entry| {
        let text = std::fs::read_to_string(folder.join(entry.path.as_str())).expect("reads");
        let paid = text
            .lines()
            .find_map(|l| l.strip_prefix("paid: "))
            .unwrap_or("no");
        let paid = match paid {
            "no" => "no",
            p if p.starts_with("partial") => "partial",
            _ => "paid",
        };
        (
            entry
                .header
                .number
                .as_ref()
                .map(ToString::to_string)
                .unwrap_or_default(),
            format!("{:?}", entry.header.status),
            entry.open,
            entry.overdue,
            paid,
        )
    })
    .collect();
    states.sort();
    states
}

/// Moved by whole months to any month, the sample tells the same story:
/// every invoice in the same state, and Home's counts the same. The months
/// include a move that clamps the 30th and 31st into February, one into a
/// leap February, one across a year and one back in time.
#[test]
fn moved_through_time_the_invoices_keep_their_states() {
    use ledgeline_core::reports::periods::add_months;
    let as_authored = {
        let dir = tempfile::tempdir().expect("temp dir");
        sample_books::write(dir.path(), REFERENCE_DATE).expect("writes");
        (
            invoice_states(dir.path(), REFERENCE_DATE),
            home(dir.path(), REFERENCE_DATE),
        )
    };
    assert_eq!(as_authored.0.len(), 8);
    for months in [7, 10, 19, -5, 30] {
        let today = add_months(REFERENCE_DATE, months);
        let dir = tempfile::tempdir().expect("temp dir");
        sample_books::write(dir.path(), &today).expect("writes");
        let session = open(dir.path());
        assert!(views::check(&session).problems.is_empty(), "{today}");
        assert_eq!(invoice_states(dir.path(), &today), as_authored.0, "{today}");
        assert_eq!(home(dir.path(), &today), as_authored.1, "{today}");
    }
}

/// Home's counts: open, overdue, not due, drafts, paid in full, paid in the
/// last 30 days, recognition due.
fn home(folder: &Path, today: &str) -> Vec<serde_json::Value> {
    let session = open(folder);
    let options = dashboard::DashboardOptions::of(session.settings());
    let board =
        serde_json::to_value(dashboard::dashboard_for(&session, today, &options)).expect("json");
    let dollars = &board["commodities"][0];
    vec![
        dollars["outstanding"]["text"].clone(),
        dollars["outstanding"]["count"].clone(),
        dollars["overdue"]["count"].clone(),
        dollars["not_due"]["text"].clone(),
        board["drafts"]["count"].clone(),
        board["average_days_to_pay"]["invoices"].clone(),
        board["paid"]["commodities"][0]["count"].clone(),
        board["recognition"]["due"].clone(),
    ]
}

/// Home's Recognition due on the checked-in sample counts what Ledgeline's
/// **Post through ‹today›** would post: every open entry dated on or before
/// `today`. The same days as Ledgeline's own check
/// (`crates/ledgeline-server/tests/sample_recognition.rs`), which compares
/// its `/api/accrual` with this count.
#[test]
fn home_counts_the_recognition_ledgeline_would_post() {
    let dir = tempfile::tempdir().expect("temp dir");
    sample_books::write(dir.path(), REFERENCE_DATE).expect("writes");
    let session = open(dir.path());
    let options = dashboard::DashboardOptions::of(session.settings());
    let loaded = ledgeline_core::accrual::ops::Books::open(&dir.path().join(MAIN_FILE))
        .expect("books")
        .load()
        .expect("loads");
    for (today, expected) in [
        (REFERENCE_DATE, 2),
        ("2026-07-08", 2),
        ("2026-07-09", 3),
        ("2026-07-31", 3),
        ("2026-08-01", 3),
        ("2026-05-08", 0),
    ] {
        let board = dashboard::dashboard_for(&session, today, &options);
        let recognition = board
            .recognition
            .expect("the sample has a recognition file");
        let set = loaded.due(today);
        assert_eq!(
            (recognition.due, recognition.closed),
            (set.through(today).len(), set.closed.len()),
            "{today}"
        );
        assert_eq!(recognition.due, expected, "{today}");
    }
}
