//! [`ImportError`]: a failed import step as a class of failure plus the
//! sentence the user reads.
//!
//! The classes are the ones every host already answers with, one for one:
//! Ledgeline's server maps each onto its HTTP status (`AppError`), and bank
//! sync's runner uses this very type as its `SyncError`. So a host converts
//! without re-deciding anything, and the sentence comes through unchanged.

use crate::EditError;
use crate::rules::RulesError;

/// A failed import step. `Display` is the sentence, verbatim.
///
/// The variants are named for the CONDITION, not a status code; a host derives
/// its own status from them in exactly one place.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ImportError {
    /// The request asked something that can't be answered. (`400`)
    #[error("{0}")]
    BadRequest(String),
    /// What it names doesn't exist. (`404`)
    #[error("{0}")]
    NotFound(String),
    /// The books changed under it: re-read and retry. (`409`)
    #[error("{0}")]
    Conflict(String),
    /// It would add to a statement that is already reconciled, and the person
    /// hasn't said to. (`422`)
    #[error("{0}")]
    IntoReconciled(String),
    /// Writing (or a tool it needs) isn't available here. (`501`)
    #[error("{0}")]
    EditingDisabled(String),
    /// Not now: shutting down, or a tool is missing. (`503`)
    #[error("{0}")]
    Unavailable(String),
    /// A file it needs isn't downloaded to this device yet. (`503`, retry)
    #[error("{0}")]
    NotDownloaded(String),
    /// Something that can't fail for realistic data did. (`500`)
    #[error("{0}")]
    Internal(String),
}

impl ImportError {
    /// The same failure class with a different sentence: how a caller adds
    /// context without re-deciding the class.
    #[must_use]
    pub fn with_message(self, message: String) -> Self {
        match self {
            Self::BadRequest(_) => Self::BadRequest(message),
            Self::NotFound(_) => Self::NotFound(message),
            Self::Conflict(_) => Self::Conflict(message),
            Self::IntoReconciled(_) => Self::IntoReconciled(message),
            Self::EditingDisabled(_) => Self::EditingDisabled(message),
            Self::Unavailable(_) => Self::Unavailable(message),
            Self::NotDownloaded(_) => Self::NotDownloaded(message),
            Self::Internal(_) => Self::Internal(message),
        }
    }

    /// `otherwise`, unless `error` is a not-downloaded file: then the
    /// [`ImportError::NotDownloaded`] that tells the client to retry.
    #[must_use]
    pub fn unless_not_downloaded(error: &std::io::Error, otherwise: Self) -> Self {
        if error.kind() == std::io::ErrorKind::WouldBlock {
            Self::NotDownloaded(format!(
                "{otherwise}. The file is not downloaded to this device yet; its download was \
                 requested, so try again shortly."
            ))
        } else {
            otherwise
        }
    }
}

/// The refusal when no editor is bound (the books were opened from a parsed
/// journal with no backing file, or the editor was unbound after a failure it
/// could not recover from).
///
/// One sentence for every write surface: Ledgeline's web client matches on it
/// (a `501` becomes the setup modal's message), and its error-surface tests pin
/// it.
#[must_use]
pub fn editing_disabled() -> ImportError {
    ImportError::EditingDisabled(
        "editing is not enabled: this server was started without a journal file bound to an editor"
            .to_string(),
    )
}

/// How many lines of an external tool's stderr an error message carries.
pub const TOOL_OUTPUT_LINES: usize = 15;

/// The last [`TOOL_OUTPUT_LINES`] lines of `stderr` (hledger's own message is
/// at the end; a long parse error or a stack of warnings before it would
/// otherwise make the sentence too long to show), with a note saying how many
/// lines were left out.
#[must_use]
pub fn tool_output_tail(stderr: &str) -> String {
    let lines: Vec<&str> = stderr.trim_end().lines().collect();
    if lines.len() <= TOOL_OUTPUT_LINES {
        return lines.join("\n");
    }
    let omitted = lines.len() - TOOL_OUTPUT_LINES;
    format!(
        "… ({omitted} earlier line{} omitted)\n{}",
        if omitted == 1 { "" } else { "s" },
        lines[omitted..].join("\n")
    )
}

/// The `EditError` table.
///
/// A [`ImportError::Conflict`] is the one the client must act on: it means the
/// file changed under us and the edit did NOT land.
impl From<EditError> for ImportError {
    fn from(error: EditError) -> Self {
        let message = error.to_string();
        match error {
            EditError::ExternalChange => Self::Conflict(message),
            EditError::Unbalanced(_)
            | EditError::Unsupported(_)
            | EditError::ParseInvalidAfterEdit(_)
            | EditError::RoundTripMismatch(_)
            | EditError::LineRefused { .. }
            // A refusal the user can read and act on, never a fault: an
            // automatic write would have reached a shared file outside the
            // books (#157).
            | EditError::OutsideFolder { .. }
            | EditError::CheckpointRefused { .. }
            | EditError::FromCsv { .. } => Self::BadRequest(message),
            EditError::TransactionNotFound(_) | EditError::PostingNotFound { .. } => {
                Self::NotFound(message)
            }
            EditError::Io(ref io) if io.kind() == std::io::ErrorKind::WouldBlock => {
                Self::NotDownloaded(message)
            }
            EditError::Io(_)
            // Half-landed and named: the message lists the files that hold
            // the new text, which is the one thing the user must be told.
            | EditError::PartiallySaved { .. }
            | EditError::Parse(_)
            | EditError::Decimal(_)
            | EditError::Internal(_) => Self::Internal(message),
            // Reached only if a `BulkTransaction` escapes unwrapped: the batch
            // paths destructure it (to recover the attributable index) before
            // any conversion, so this arm exists for exhaustiveness. A
            // `BulkTransaction` is exactly its wrapped failure, attributed to
            // one input transaction, so it gets the SAME class, with THIS
            // variant's own message (which names the batch position).
            EditError::BulkTransaction { source, .. } => Self::from(*source).with_message(message),
        }
    }
}

/// The `RulesError` table, mirroring [`From<EditError>`] above.
///
/// Every variant but one is the client's fault: a stale item id, a duplicated
/// or omitted one, a construct the edit policy will not rewrite, a value this
/// engine will not write, an arrangement in which two constructs would re-parse
/// as one. The exception is `RoundTripMismatch`, which stays
/// [`ImportError::Internal`]: what remains behind it is genuinely ours (the
/// rendered text did not match what the plan renders, or the re-parse did not
/// tile), since callers verify [`RulesDoc::apply`]'s own output.
///
/// There is deliberately no conflict row: `RulesError` never observes the
/// filesystem, so optimistic-concurrency conflicts are raised by the layer
/// that read the bytes.
///
/// [`RulesDoc::apply`]: crate::rules::RulesDoc::apply
impl From<RulesError> for ImportError {
    fn from(error: RulesError) -> Self {
        let message = error.to_string();
        match error {
            RulesError::UnknownItem(_)
            | RulesError::DuplicateItem(_)
            | RulesError::MissingItems(_)
            | RulesError::NotEditable { .. }
            | RulesError::Invalid(_)
            | RulesError::BomMustLeadDocument
            | RulesError::WouldMergeConstructs(_) => Self::BadRequest(message),
            RulesError::RoundTripMismatch => Self::Internal(message),
        }
    }
}

impl From<crate::location::NoLocalPath> for ImportError {
    fn from(refusal: crate::location::NoLocalPath) -> Self {
        Self::BadRequest(refusal.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_output_keeps_the_last_lines_and_counts_the_rest() {
        assert_eq!(tool_output_tail("one\ntwo\n"), "one\ntwo");
        let long: String = (1..=20).map(|n| format!("line {n}\n")).collect();
        let tail = tool_output_tail(&long);
        assert!(
            tail.starts_with("… (5 earlier lines omitted)\nline 6\n"),
            "{tail}"
        );
        assert!(tail.ends_with("line 20"), "{tail}");
        assert_eq!(tail.lines().count(), TOOL_OUTPUT_LINES + 1);
    }

    #[test]
    fn with_message_keeps_the_class() {
        let cases = [
            ImportError::BadRequest(String::new()),
            ImportError::NotFound(String::new()),
            ImportError::Conflict(String::new()),
            ImportError::EditingDisabled(String::new()),
            ImportError::Unavailable(String::new()),
            ImportError::NotDownloaded(String::new()),
            ImportError::Internal(String::new()),
        ];
        for error in cases {
            let renamed = error.clone().with_message("new".into());
            assert_eq!(
                std::mem::discriminant(&renamed),
                std::mem::discriminant(&error)
            );
            assert_eq!(renamed.to_string(), "new");
        }
    }

    #[test]
    fn a_not_downloaded_file_asks_for_a_retry() {
        let offline = std::io::Error::from(std::io::ErrorKind::WouldBlock);
        let error = ImportError::unless_not_downloaded(
            &offline,
            ImportError::Internal("the journal could not be read".into()),
        );
        assert!(matches!(error, ImportError::NotDownloaded(_)), "{error:?}");
        let other = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
        let error = ImportError::unless_not_downloaded(
            &other,
            ImportError::Internal("the journal could not be read".into()),
        );
        assert_eq!(
            error,
            ImportError::Internal("the journal could not be read".into())
        );
    }
}
