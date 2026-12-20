//! `ledgeline-apple-email-import`: Apple's "Your receipt from Apple." emails
//! → a CSV with one row per line item, for hledger CSV rules that book each
//! item against a clearing account the card's `APPLE.COM/BILL` charge pays
//! into.
//!
//! Parsing is deterministic and checks its own arithmetic: a receipt whose
//! items don't add up to its subtotal, or whose subtotal plus tax isn't its
//! total, is rejected rather than written.
//!
//! Features: `imap` (the IMAP source, its accounts file and the keychain) and
//! `cli` (the command-line tool), both on by default. With neither, the crate
//! is parsing and the CSV only: [`source::RawMessage`] in, [`process`], then
//! [`csv::rows`] and [`csv::write`].

#[cfg(feature = "imap")]
pub mod config;
pub mod csv;
pub mod error;
pub mod parse;
pub mod receipt;
#[cfg(feature = "imap")]
pub mod secrets;
pub mod source;
pub mod tax;

use std::collections::HashSet;

/// `examples/apple-receipts.csv.rules`: hledger CSV rules for [`csv::write`]'s
/// output, a starting point for an app to offer when it has none of its own.
pub const EXAMPLE_RULES: &str = include_str!("../examples/apple-receipts.csv.rules");

use crate::error::ReceiptError;
use crate::receipt::{OrderId, Receipt, Symbols};
use crate::source::RawMessage;

/// A receipt that parsed and passed its checks.
#[derive(Debug, Clone)]
pub struct Accepted {
    pub message: RawMessage,
    pub receipt: Receipt,
}

/// A receipt email that was not turned into rows, and why.
#[derive(Debug, Clone)]
pub struct Rejected {
    pub message: RawMessage,
    /// What could be read of it: date and order id, when the layout parsed.
    pub receipt: Option<Receipt>,
    pub error: ReceiptError,
}

impl Rejected {
    /// `2026-10-18 MABC123XYZ` when known, else the origin.
    #[must_use]
    pub fn label(&self) -> String {
        self.receipt.as_ref().map_or_else(
            || self.message.origin.clone(),
            |r| format!("{} {}", r.date, r.order_id),
        )
    }
}

/// What a batch of emails came to.
#[derive(Debug, Clone, Default)]
pub struct Outcome {
    pub accepted: Vec<Accepted>,
    pub rejected: Vec<Rejected>,
    /// Emails that aren't receipts (other Apple mail): skipped silently.
    pub ignored: usize,
    /// Receipts already seen earlier in the batch (same order id): skipped.
    pub duplicates: usize,
    /// Accepted receipts whose `$` or `¥` was read only by the default (USD,
    /// JPY): no storefront currency was given and the receipt named no
    /// storefront ([`Receipt::currency_is_assumed`]). Worth telling the user.
    pub assumed_currency: usize,
}

/// `<date>-<order id>.eml`, the name a saved receipt gets.
#[must_use]
pub fn eml_name(receipt: &Receipt) -> String {
    format!("{}-{}.eml", receipt.date, receipt.order_id)
}

enum Classified {
    Receipt(Receipt),
    Rejected(Option<Receipt>, ReceiptError),
    Ignored,
}

fn classify(message: &RawMessage, symbols: &Symbols) -> Classified {
    match parse::parse_email_in(&message.bytes, symbols) {
        Ok(None) => Classified::Ignored,
        Ok(Some(receipt)) => match receipt.check() {
            Ok(()) => Classified::Receipt(receipt),
            Err(error) => Classified::Rejected(Some(receipt), error),
        },
        Err(error) => Classified::Rejected(None, error),
    }
}

/// Parse and check every message. The first copy of an order wins.
#[must_use]
pub fn process(messages: Vec<RawMessage>) -> Outcome {
    process_in(messages, &Symbols::default())
}

/// [`process`], reading currency symbols as `symbols` says: one Apple
/// account's storefront.
#[must_use]
pub fn process_in(messages: Vec<RawMessage>, symbols: &Symbols) -> Outcome {
    let (outcome, _) = messages.into_iter().fold(
        (Outcome::default(), HashSet::<OrderId>::new()),
        |(mut outcome, mut seen), message| {
            match classify(&message, symbols) {
                Classified::Ignored => outcome.ignored += 1,
                Classified::Receipt(receipt) if !seen.insert(receipt.order_id.clone()) => {
                    outcome.duplicates += 1;
                }
                Classified::Receipt(receipt) => {
                    if receipt.currency_is_assumed(symbols) {
                        outcome.assumed_currency += 1;
                    }
                    outcome.accepted.push(Accepted { message, receipt });
                }
                Classified::Rejected(receipt, error) => outcome.rejected.push(Rejected {
                    message,
                    receipt,
                    error,
                }),
            }
            (outcome, seen)
        },
    );
    outcome
}
