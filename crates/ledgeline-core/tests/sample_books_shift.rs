//! The sample books moved through time still show what they were written to
//! show. Every file moves by the same whole number of months, so what the
//! household demonstrates must come out the same in any month: the
//! Subscriptions insight finds the same payees with the same cadence and
//! amounts, and every month keeps its rent and its salary. (The invoices'
//! states are checked the same way in the invoicer crate, which can read
//! them: `moved_through_time_the_invoices_keep_their_states`.)
//!
//! The moves include ones that clamp the 30th and 31st into February (11
//! months moves March into February; 8 moves June into the next February;
//! 19 lands July in a leap February), one across a year end, and one back in
//! time.

use std::collections::BTreeMap;

use ledgeline_core::Journal;
use ledgeline_core::reports::periods::add_months;
use ledgeline_core::reports::subscriptions::{SubscriptionOpts, detect_subscriptions};
use ledgeline_core::sample_books::{self, MAIN_FILE, REFERENCE_DATE};

const MOVES: [i64; 6] = [7, 8, 11, 19, -5, 30];

fn journal(months: i64) -> Journal {
    let files = sample_books::shifted(months);
    let (_, text) = files
        .iter()
        .find(|(path, _)| path == MAIN_FILE)
        .expect("the main journal");
    ledgeline_core::parse_journal(text, MAIN_FILE).expect("parses")
}

/// `(payee, cadence, typical amount, occurrences)` of every detected
/// subscription, as of the sample's own today moved by `months`.
fn subscriptions(months: i64) -> Vec<(String, String, String, usize)> {
    let as_of = add_months(REFERENCE_DATE, months);
    let report = detect_subscriptions(
        &journal(months),
        &SubscriptionOpts {
            as_of: &as_of,
            ..SubscriptionOpts::default()
        },
    )
    .expect("subscriptions");
    report
        .monthly
        .iter()
        .chain(&report.annual)
        .map(|s| {
            (
                s.payee.clone(),
                format!("{:?}", s.cadence),
                format!("{:?}", s.typical_amount),
                s.occurrences,
            )
        })
        .collect()
}

#[test]
fn the_subscriptions_insight_finds_the_same_charges() {
    let authored = subscriptions(0);
    let payees: Vec<&str> = authored.iter().map(|s| s.0.as_str()).collect();
    for wanted in ["Netflix", "Spotify", "Apple", "Amazon"] {
        assert!(payees.contains(&wanted), "{wanted} in {authored:#?}");
    }
    for months in MOVES {
        assert_eq!(subscriptions(months), authored, "moved {months} months");
    }
}

/// The month index (`year * 12 + month`) of an ISO date.
fn month_index(date: &str) -> i64 {
    let year: i64 = date[..4].parse().expect("year");
    let month: i64 = date[5..7].parse().expect("month");
    year * 12 + month
}

/// How many transactions touch `account` in each month, keyed by the
/// month's offset from the reference month (so two moves compare directly).
fn per_month(journal: &Journal, account: &str, months: i64) -> BTreeMap<i64, usize> {
    let base = month_index(REFERENCE_DATE) + months;
    let mut counts = BTreeMap::new();
    for txn in &journal.transactions {
        if txn.postings.iter().any(|p| p.account.as_str() == account) {
            *counts.entry(month_index(&txn.date) - base).or_insert(0) += 1;
        }
    }
    counts
}

#[test]
fn every_month_keeps_its_rent_and_its_salary() {
    let authored = journal(0);
    let rent = per_month(&authored, "expenses:housing:rent", 0);
    let salary = per_month(&authored, "income:salary", 0);
    assert!(
        rent.len() >= 12 && salary.len() >= 12,
        "{rent:?} {salary:?}"
    );
    for months in MOVES {
        let moved = journal(months);
        assert_eq!(
            per_month(&moved, "expenses:housing:rent", months),
            rent,
            "{months}"
        );
        assert_eq!(
            per_month(&moved, "income:salary", months),
            salary,
            "{months}"
        );
    }
}

#[test]
fn every_file_moves_by_the_same_months() {
    // The invoice files' names, their `document:` tags in the journal and
    // their dates all move together: each booked invoice still names a file
    // the sample holds.
    for months in MOVES {
        let files = sample_books::shifted(months);
        let paths: Vec<&str> = files.iter().map(|(path, _)| path.as_str()).collect();
        let journal = journal(months);
        let documents: Vec<String> = journal
            .transactions
            .iter()
            .flat_map(|txn| &txn.tags)
            .filter(|(name, _)| name == "document")
            .map(|(_, value)| value.trim().to_string())
            .collect();
        assert_eq!(documents.len(), 7, "{months}: {documents:?}");
        for document in &documents {
            assert!(paths.contains(&document.as_str()), "{months}: {document}");
        }
        // Today's draft is dated today.
        let today = add_months(REFERENCE_DATE, months);
        assert!(
            paths
                .iter()
                .any(|p| p.starts_with(&format!("invoices/{today} "))),
            "{months}: {paths:?}"
        );
    }
}
