//! Apple receipt emails dropped on the Imports screen.
//!
//! A `.eml` (one message) or an mbox (Mail.app's "Export Mailbox…", or several
//! `.eml` the SPA joined into one) is turned into the line-item CSV of
//! `ledgeline-apple-email-import` before staging, so the rest of the import is
//! the ordinary CSV flow: the CSV is staged, the rules files are ranked against
//! its header, and a rules file with the importer's `fields` line wins.
//!
//! Imports what it can: a receipt that does not add up, or an email that is
//! not a receipt at all, is left out and named in a [`Skipped`] note on the
//! staged upload, so the clearing account is never short without the user
//! being told why. Only an upload with nothing importable is refused.

use std::fmt;
use std::path::Path;

use serde::Serialize;

use ledgeline_apple_email_import::csv::{self as receipt_csv, COLUMNS};
use ledgeline_apple_email_import::source::{RawMessage, mbox};
use ledgeline_apple_email_import::{Outcome, Rejected, process};

/// The name a converted upload is staged under: the CSV the bundled
/// `apple-receipts.csv.rules` describes.
pub(crate) const UPLOAD_NAME: &str = "apple-receipts.csv";

/// The extensions the Imports screen accepts as email, for the capabilities
/// list the SPA's file picker is built from.
pub(crate) const EXTENSIONS: [&str; 2] = ["eml", "mbox"];

/// How many rejected receipts a refusal or a [`Skipped`] note names before it
/// says "and N more".
const NAMED_REJECTIONS: usize = 5;

/// A converted upload: the receipts CSV, and what was left out of it.
#[derive(Debug)]
pub(crate) struct Converted {
    pub csv: Vec<u8>,
    /// `None` when every email was a receipt that was read.
    pub skipped: Option<Skipped>,
}

/// What an upload left out: receipts that were rejected (the first
/// [`NAMED_REJECTIONS`] by name, the rest counted in `more`) and emails that
/// were not Apple receipts at all.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Skipped {
    pub receipts: Vec<SkippedReceipt>,
    pub more: usize,
    pub not_receipts: usize,
}

/// One rejected receipt: `2026-10-18 MABC123XYZ` (or the email's name when
/// not even the date and order id could be read), and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct SkippedReceipt {
    pub label: String,
    pub reason: String,
}

impl From<&Rejected> for SkippedReceipt {
    fn from(rejected: &Rejected) -> Self {
        Self {
            label: rejected.label(),
            reason: rejected.error.to_string(),
        }
    }
}

/// "2026-10-18 MABC123XYZ wasn't imported: …", the warning a watched folder
/// gives for it.
impl fmt::Display for SkippedReceipt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} wasn't imported: {}", self.label, self.reason)
    }
}

/// Is this upload email, by its name: `*.eml`, `*.mbox`, or a file called
/// `mbox` (what Mail.app puts inside an exported `Name.mbox` folder).
///
/// By name only. Sniffing a leading `From ` would claim a CSV whose header
/// happens to start "From Account".
pub(crate) fn is_mail(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower == "mbox"
        || EXTENSIONS
            .iter()
            .any(|ext| lower.ends_with(&format!(".{ext}")))
}

/// The receipts in `bytes` (one message, or an mbox) as the importer's CSV,
/// with the emails it left out.
///
/// # Errors
/// A sentence for the user, only when nothing at all can be imported: the
/// mailbox could not be split, there was no Apple receipt, every receipt was
/// rejected, or every item was free.
pub(crate) fn receipts_csv(name: &str, bytes: &[u8]) -> Result<Converted, String> {
    let messages = if mbox::looks_like_mbox(bytes) {
        mbox::split(Path::new(name), bytes).map_err(|error| error.to_string())?
    } else {
        vec![RawMessage {
            origin: name.to_string(),
            bytes: bytes.to_vec(),
        }]
    };
    let count = messages.len();
    let outcome = process(messages);
    refuse_unless_any_read(&outcome, count)?;

    let rows = receipt_csv::rows(outcome.accepted.iter().map(|a| &a.receipt), false);
    if rows.is_empty() {
        // Free items alone, with the rejected receipts the bigger news.
        return Err(if outcome.rejected.is_empty() {
            "every item on these Apple receipts was free, so there is nothing to import".to_string()
        } else {
            rejected_message(&outcome.rejected)
        });
    }
    let mut csv = Vec::new();
    receipt_csv::write(&rows, &mut csv).map_err(|error| error.to_string())?;
    Ok(Converted {
        csv,
        skipped: skipped(&outcome),
    })
}

/// What `outcome` left out, or `None` when it left out nothing worth saying.
/// Duplicates (the same order twice in one drop) are not news: the order
/// itself is imported.
fn skipped(outcome: &Outcome) -> Option<Skipped> {
    if outcome.rejected.is_empty() && outcome.ignored == 0 {
        return None;
    }
    Some(Skipped {
        receipts: outcome
            .rejected
            .iter()
            .take(NAMED_REJECTIONS)
            .map(SkippedReceipt::from)
            .collect(),
        more: outcome.rejected.len().saturating_sub(NAMED_REJECTIONS),
        not_receipts: outcome.ignored,
    })
}

/// `Err` unless at least one receipt was read.
fn refuse_unless_any_read(outcome: &Outcome, count: usize) -> Result<(), String> {
    if !outcome.accepted.is_empty() {
        return Ok(());
    }
    if !outcome.rejected.is_empty() {
        return Err(rejected_message(&outcome.rejected));
    }
    Err(if count == 1 {
        "this email isn't an Apple receipt. Ledgeline reads Apple's \
         \"Your receipt from Apple.\" emails; other email can't be imported."
            .to_string()
    } else {
        format!(
            "none of these {count} emails is an Apple receipt. Ledgeline reads Apple's \
             \"Your receipt from Apple.\" emails; other email can't be imported."
        )
    })
}

/// "2 Apple receipts could not be read, so nothing was imported: …".
fn rejected_message(rejected: &[Rejected]) -> String {
    let named = rejected
        .iter()
        .take(NAMED_REJECTIONS)
        .map(|r| format!("{} ({})", r.label(), r.error))
        .collect::<Vec<_>>()
        .join("; ");
    let more = rejected.len().saturating_sub(NAMED_REJECTIONS);
    let more = if more > 0 {
        format!("; and {more} more")
    } else {
        String::new()
    };
    let noun = if rejected.len() == 1 {
        "1 Apple receipt".to_string()
    } else {
        format!("{} Apple receipts", rejected.len())
    };
    format!("{noun} could not be read, so nothing was imported: {named}{more}")
}

/// The importer's bundled rules as a new-file draft: its directives,
/// assignments and `if` blocks without the comments and blank lines.
///
/// A drafted file is saved item by item as typed bodies, and a comment run
/// has no typed body to be saved as, so the commentary stays in the
/// importer's own copy (and its README).
pub(crate) fn starter_rules() -> String {
    ledgeline_apple_email_import::EXAMPLE_RULES
        .lines()
        .filter(|line| {
            let trimmed = line.trim_start();
            !trimmed.is_empty() && !trimmed.starts_with('#')
        })
        .map(|line| format!("{line}\n"))
        .collect()
}

/// Is this the importer's CSV header, column for column?
pub(crate) fn is_receipts_header(header: &[String]) -> bool {
    header.iter().map(String::as_str).eq(COLUMNS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mail_is_recognised_by_name_only() {
        assert!(is_mail("Your receipt from Apple..eml"));
        assert!(is_mail("RECEIPT.EML"));
        assert!(is_mail("Apple.mbox"));
        assert!(is_mail("mbox"));
        assert!(!is_mail("statement.csv"));
        assert!(!is_mail("eml"));
        assert!(!is_mail("notes.emlx"));
    }

    #[test]
    fn other_email_is_refused_by_name() {
        let message =
            b"From: friend@example.com\r\nSubject: hi\r\nContent-Type: text/plain\r\n\r\nhello\r\n";
        let error = receipts_csv("hi.eml", message).expect_err("not a receipt");
        assert!(error.contains("isn't an Apple receipt"), "{error}");
    }

    #[test]
    fn a_mailbox_without_receipts_is_refused_with_its_count() {
        let mbox = b"From a@example.com Sat Jan  3 01:05:34 1996\nSubject: one\n\nbody\n\nFrom b@example.com Sat Jan  3 01:05:34 1996\nSubject: two\n\nbody two\n";
        let error = receipts_csv("x.mbox", mbox).expect_err("no receipts");
        assert!(error.contains("none of these 2 emails"), "{error}");
    }

    #[test]
    fn a_skipped_note_names_the_first_few_and_counts_the_rest() {
        use ledgeline_apple_email_import::error::ReceiptError;
        let rejected = (0..NAMED_REJECTIONS + 2)
            .map(|n| Rejected {
                message: RawMessage {
                    origin: format!("{n}.eml"),
                    bytes: Vec::new(),
                },
                receipt: None,
                error: ReceiptError::NoItems,
            })
            .collect();
        let outcome = Outcome {
            rejected,
            ignored: 3,
            ..Outcome::default()
        };
        let note = skipped(&outcome).expect("a note");
        assert_eq!(note.receipts.len(), NAMED_REJECTIONS);
        assert_eq!(note.more, 2);
        assert_eq!(note.not_receipts, 3);
        assert_eq!(
            note.receipts[0].to_string(),
            "0.eml wasn't imported: no line items"
        );
        assert!(skipped(&Outcome::default()).is_none());
    }

    #[test]
    fn the_starter_rules_are_all_items_a_draft_can_save() {
        use ledgeline_core::rules::{ItemKind, RulesDoc};
        let doc = RulesDoc::parse(&starter_rules());
        assert!(!doc.items().is_empty());
        for item in doc.items() {
            assert!(
                !matches!(item.kind, ItemKind::Trivia | ItemKind::Opaque(_)),
                "line {}: {:?}",
                item.line,
                item.kind
            );
        }
    }

    #[test]
    fn the_header_must_match_column_for_column() {
        let header: Vec<String> = COLUMNS.iter().map(ToString::to_string).collect();
        assert!(is_receipts_header(&header));
        assert!(!is_receipts_header(&header[1..]));
        assert!(!is_receipts_header(&["date".to_string()]));
    }
}
