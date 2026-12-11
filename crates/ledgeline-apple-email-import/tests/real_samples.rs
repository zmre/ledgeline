//! Every real Apple email in the repo's gitignored `tmp-example-emails/`, when
//! that folder exists (it is private and never committed; elsewhere this
//! test passes as skipped).
//!
//! It asserts that every "Your receipt from Apple." parses and passes the
//! subtotal/total checks, and that the other Apple mail is ignored. Failures
//! and output report **counts and error kinds only**, never a receipt's
//! contents.

use std::path::Path;

use ledgeline_apple_email_import::error::ReceiptError;
use ledgeline_apple_email_import::process;
use ledgeline_apple_email_import::source::dir::read_inputs;

/// How many receipts the folder held when this was written.
const RECEIPTS: usize = 29;

/// The variant name only: no values from the email.
fn kind(error: &ReceiptError) -> &'static str {
    match error {
        ReceiptError::NotMime => "NotMime",
        ReceiptError::NoHtml => "NoHtml",
        ReceiptError::UnknownLayout => "UnknownLayout",
        ReceiptError::Missing(_) => "Missing",
        ReceiptError::Bad { .. } => "Bad",
        ReceiptError::Unsupported(_) => "Unsupported",
        ReceiptError::NoItems => "NoItems",
        ReceiptError::ItemsNotSubtotal { .. } => "ItemsNotSubtotal",
        ReceiptError::TotalMismatch { .. } => "TotalMismatch",
    }
}

#[test]
fn every_real_receipt_parses_and_adds_up() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tmp-example-emails");
    if !dir.is_dir() {
        eprintln!("skipped: no tmp-example-emails/ (private, local only)");
        return;
    }
    let messages = read_inputs(&[dir]).expect("readable");
    let total = messages.len();
    let outcome = process(messages);
    let mut kinds: Vec<&str> = outcome.rejected.iter().map(|r| kind(&r.error)).collect();
    kinds.sort_unstable();
    eprintln!(
        "real samples: {total} emails, {} receipts accepted, {} rejected {kinds:?}, {} duplicates, {} ignored",
        outcome.accepted.len(),
        outcome.rejected.len(),
        outcome.duplicates,
        outcome.ignored,
    );
    assert!(outcome.rejected.is_empty(), "rejected kinds: {kinds:?}");
    assert_eq!(outcome.accepted.len() + outcome.duplicates, RECEIPTS);
    assert_eq!(outcome.ignored, total - RECEIPTS);
    // Checks passed on every accepted one (process only accepts on Ok).
    assert!(outcome.accepted.iter().all(|a| a.receipt.check().is_ok()));
}
