//! Whole-book imports: every source format that becomes the multi-posting
//! [`QbJournal`] shape the QuickBooks pipeline writes.
//!
//! [`detect_and_parse`] is the one place an upload is asked "is this a book
//! export, and which?". It tries each format in turn and answers `None` for
//! anything else, which then goes on to the ordinary statement pipeline
//! (`convert` and a CSV rules file). Each detector is conservative for that
//! reason: a bank CSV mistaken for a book export would lose the user the rules
//! flow they needed.
//!
//! Order matters only where two detectors could both claim a file, and none
//! can today: QuickBooks needs a workbook, QIF needs a `!Type:`-style header,
//! and each CSV preset needs a header column the others (and bank
//! statements) lack.

use crate::grouped_csv::{self, GroupedCsvError};
use crate::qb_journal::{self, ImportSource, QbJournal, QbJournalError};
use crate::qif::{self, QifError};
use crate::single_entry;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Why a file that was recognised as a book export could not be read.
#[derive(Debug, Clone, PartialEq, Eq, Error, Serialize, Deserialize)]
pub enum BookImportError {
    #[error("{0}")]
    QuickBooks(#[from] QbJournalError),
    #[error("{0}")]
    Qif(#[from] QifError),
    /// A posting-row (`grouped_csv`) or single-entry (`single_entry`) CSV preset.
    #[error("{0}")]
    Csv(#[from] GroupedCsvError),
}

/// Recognise and parse a book export with the QuickBooks reader run in this
/// process. See [`detect_and_parse_with`].
#[must_use]
pub fn detect_and_parse(name: &str, bytes: &[u8]) -> Option<Result<QbJournal, BookImportError>> {
    detect_and_parse_with(name, bytes, |bytes| {
        qb_journal::detect(bytes).then(|| qb_journal::parse(bytes))
    })
}

/// Recognise and parse a book export, or `None` when `bytes` are not one.
///
/// `quickbooks` answers the QuickBooks question: `None` when the bytes are not
/// a QuickBooks Journal report, else its parse. It is a parameter because
/// the server runs that reader (which opens workbooks with `calamine`) in a
/// resource-limited child process; [`detect_and_parse`] runs it in-process.
///
/// `Some(Err(..))` means the file is unmistakably that format but damaged, or
/// named `.qif` without being QIF. The user is owed that refusal by name rather
/// than a fall-through to the CSV rules screen.
pub fn detect_and_parse_with(
    name: &str,
    bytes: &[u8],
    quickbooks: impl FnOnce(&[u8]) -> Option<Result<QbJournal, QbJournalError>>,
) -> Option<Result<QbJournal, BookImportError>> {
    if let Some(parsed) = quickbooks(bytes) {
        return Some(parsed.map_err(BookImportError::from));
    }
    if qif::has_qif_extension(name) || qif::sniff(bytes) {
        return Some(
            crate::qif_import::parse_and_import(name, bytes).map_err(BookImportError::from),
        );
    }
    // CSV presets. Each detector needs a column no bank statement has, so a
    // CSV no preset claims falls through to `None` and the rules pipeline.
    if let Some(preset) = grouped_csv::detect_preset(name, bytes) {
        return Some(
            grouped_csv::parse_preset(preset, bytes)
                .map(|parsed| parsed.journal)
                .map_err(BookImportError::from),
        );
    }
    if let Some(preset) = single_entry::detect_preset(name, bytes) {
        return Some(
            single_entry::parse_preset(preset, bytes)
                .map(|parsed| parsed.journal)
                .map_err(BookImportError::from),
        );
    }
    None
}

/// Extensions only a book importer reads, which the statement pipeline's
/// format list (`convert::SourceFormat::ALL`) does not include. Published with
/// that list so the file picker offers them.
pub const EXTRA_EXTENSIONS: [&str; 2] = qif::EXTENSIONS;

impl ImportSource {
    /// Whether these exports say which lines are reconciled, apart from which
    /// are cleared.
    #[must_use]
    pub const fn marks_reconciled(self) -> bool {
        matches!(self, Self::Qif | Self::GnuCash | Self::Ynab)
    }

    /// Whether `id` can be one of this source's: an entry with it is one that
    /// an earlier import wrote. A journal printed as CSV has the ids of the
    /// journal it was, and those can be any. QuickBooks counts a company's
    /// transactions, so one of its ids is a short number. A bank's reference can
    /// be all digits too, but it is a long one, or starts with a zero.
    #[must_use]
    pub fn can_have_made(self, id: &str) -> bool {
        match self {
            Self::QuickBooks => {
                (1..=7).contains(&id.len())
                    && !id.starts_with('0')
                    && id.bytes().all(|byte| byte.is_ascii_digit())
            }
            Self::HledgerCsv => true,
            _ => id
                .strip_prefix(crate::grouped_csv::prefix_of(self))
                .is_some_and(|rest| rest.starts_with('-')),
        }
    }

    /// The app or format name a person recognises, for labels and messages.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::QuickBooks => "QuickBooks",
            Self::Qif => "QIF",
            Self::Xero => "Xero",
            Self::GnuCash => "GnuCash",
            Self::HledgerCsv => "hledger CSV",
            Self::Ynab => "YNAB",
            Self::Monarch => "Monarch",
            Self::Copilot => "Copilot",
        }
    }

    /// The `format` a stage response reports for this source. QuickBooks keeps
    /// the `quickbooks-journal` it has always had.
    #[must_use]
    pub fn stage_format(self) -> &'static str {
        match self {
            Self::QuickBooks => "quickbooks-journal",
            Self::Qif => "qif",
            Self::Xero => "xero",
            Self::GnuCash => "gnucash",
            Self::HledgerCsv => "hledger-csv",
            Self::Ynab => "ynab",
            Self::Monarch => "monarch",
            Self::Copilot => "copilot",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn not_quickbooks(_: &[u8]) -> Option<Result<QbJournal, QbJournalError>> {
        None
    }

    #[test]
    fn an_id_says_which_source_can_have_made_it() {
        use ImportSource::{GnuCash, HledgerCsv, Qif, QuickBooks, Ynab};
        let made_by = |id: &str| -> Vec<ImportSource> {
            [QuickBooks, Qif, GnuCash, Ynab]
                .into_iter()
                .filter(|source| source.can_have_made(id))
                .collect()
        };
        assert_eq!(made_by("612"), [QuickBooks]);
        // A bank's reference number, not a Trans #.
        assert_eq!(made_by("20260105000123"), []);
        assert_eq!(made_by("000612"), []);
        assert_eq!(made_by("qif-36df0b8a146cb0a4"), [Qif]);
        assert_eq!(made_by("gnucash-ab12"), [GnuCash]);
        assert_eq!(made_by("ynab-0011-0"), [Ynab]);
        assert_eq!(made_by("TRN-20260105"), []);
        assert_eq!(made_by("qifty"), []);
        assert!(HledgerCsv.can_have_made("anything"));
    }

    #[test]
    fn a_qif_file_is_recognised_by_content_or_extension() {
        let qif = b"!Type:Bank\nD1/5/26\nT-1\nLFood\n^\n";
        let parsed = detect_and_parse_with("export.txt", qif, not_quickbooks)
            .expect("recognised by content")
            .expect("parses");
        assert_eq!(parsed.source, ImportSource::Qif);
        assert!(detect_and_parse_with("export.qmtf", qif, not_quickbooks).is_some());
    }

    #[test]
    fn a_qif_named_file_that_is_not_qif_is_refused_by_name() {
        let answer = detect_and_parse_with("x.qif", b"Date,Amount\n", not_quickbooks);
        assert_eq!(answer, Some(Err(BookImportError::Qif(QifError::NotQif))));
    }

    #[test]
    fn an_ordinary_csv_is_not_a_book_export() {
        let csv = b"Date,Description,Amount\n2026-01-05,Coffee,-3.00\n";
        assert_eq!(detect_and_parse_with("bank.csv", csv, not_quickbooks), None);
        assert_eq!(detect_and_parse("bank.csv", csv), None);
    }

    #[test]
    fn every_csv_preset_is_recognised_and_tagged_with_its_source() {
        let cases: [(&str, &[u8], ImportSource); 6] = [
            (
                "x.csv",
                include_bytes!("../../../fixtures/import/grouped-csv/hledger-print.csv"),
                ImportSource::HledgerCsv,
            ),
            (
                "x.csv",
                include_bytes!("../../../fixtures/import/grouped-csv/xero-journal.csv"),
                ImportSource::Xero,
            ),
            (
                "x.csv",
                include_bytes!("../../../fixtures/import/grouped-csv/gnucash-multiline.csv"),
                ImportSource::GnuCash,
            ),
            (
                "x.csv",
                include_bytes!("../../../fixtures/import/single-entry/ynab-register.csv"),
                ImportSource::Ynab,
            ),
            (
                "x.csv",
                include_bytes!("../../../fixtures/import/single-entry/monarch.csv"),
                ImportSource::Monarch,
            ),
            (
                "x.csv",
                include_bytes!("../../../fixtures/import/single-entry/copilot.csv"),
                ImportSource::Copilot,
            ),
        ];
        for (name, bytes, source) in cases {
            let parsed = detect_and_parse_with(name, bytes, not_quickbooks)
                .unwrap_or_else(|| panic!("{source:?} not recognised"))
                .unwrap_or_else(|error| panic!("{source:?} refused: {error}"));
            assert_eq!(parsed.source, source);
            assert!(!parsed.transactions.is_empty());
        }
    }

    #[test]
    fn a_damaged_csv_preset_is_refused_rather_than_sent_to_the_rules_screen() {
        let bytes = include_bytes!("../../../fixtures/import/grouped-csv/xero-unbalanced.csv");
        assert!(matches!(
            detect_and_parse_with("x.csv", bytes, not_quickbooks),
            Some(Err(BookImportError::Csv(_)))
        ));
    }

    #[test]
    fn quickbooks_is_asked_first() {
        let answer = detect_and_parse_with("x.qif", b"!Type:Bank\n", |_| {
            Some(Err(QbJournalError::Unreadable))
        });
        assert_eq!(
            answer,
            Some(Err(BookImportError::QuickBooks(QbJournalError::Unreadable)))
        );
    }

    #[test]
    fn every_source_has_a_label_and_a_distinct_stage_format() {
        let all = [
            ImportSource::QuickBooks,
            ImportSource::Qif,
            ImportSource::Xero,
            ImportSource::GnuCash,
            ImportSource::HledgerCsv,
            ImportSource::Ynab,
            ImportSource::Monarch,
            ImportSource::Copilot,
        ];
        let formats: std::collections::HashSet<_> =
            all.iter().map(|source| source.stage_format()).collect();
        assert_eq!(formats.len(), all.len());
        assert!(all.iter().all(|source| !source.label().is_empty()));
    }
}
