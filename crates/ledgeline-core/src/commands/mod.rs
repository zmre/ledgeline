//! hledger's report commands, computed from parsed journals with no hledger
//! process: what Reporter runs on a phone, and what the desktop runs first.
//!
//! A command takes the journal files as each was parsed on its own (one per
//! `-f`), and [`ReportOptions`] from [`crate::report_options`], and answers
//! in the shapes of [`crate::hledger::json`], the same values hledger's
//! `-O json` decodes to, so a caller builds the same table from either.
//!
//! | Command | Answer |
//! | --- | --- |
//! | `print` ([`print`]) | `Vec<`[`json::Transaction`](crate::hledger::json::Transaction)`>` |
//!
//! Every command reads the journal through [`load`], hledger's reading step.
//!
//! # Refuse, don't guess
//!
//! What a command can't compute exactly is a [`CommandError::Unsupported`]
//! naming the flag, term or construct, never an approximate answer. The
//! desktop then asks hledger instead; a phone shows the reason.

pub mod load;
pub mod print;
#[cfg(test)]
mod tests;

use thiserror::Error;

use crate::report_options::OptionsError;

pub use load::load;
pub use print::print;

/// Why a command has no answer.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum CommandError {
    /// hledger computes it, but this engine doesn't (yet). The text names
    /// what, to show the user and to group pending work by.
    #[error("not supported by the native engine yet: {0}")]
    Unsupported(String),
    /// hledger would refuse it too: a journal it can't read (a failed
    /// balance assertion, a lot sale with no lots), or options it rejects.
    #[error("{0}")]
    Invalid(String),
}

impl CommandError {
    /// What isn't supported, for an [`Self::Unsupported`].
    #[must_use]
    pub fn unsupported(&self) -> Option<&str> {
        match self {
            Self::Unsupported(what) => Some(what),
            Self::Invalid(_) => None,
        }
    }
}

impl From<OptionsError> for CommandError {
    fn from(error: OptionsError) -> Self {
        match error {
            OptionsError::Unsupported(what) => Self::Unsupported(what),
            OptionsError::Invalid(message) => Self::Invalid(message),
        }
    }
}
