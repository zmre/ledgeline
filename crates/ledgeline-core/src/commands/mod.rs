//! hledger's report commands, computed from parsed journals with no hledger
//! process: what Reporter runs on a phone, and what the desktop runs first.
//!
//! A report takes the journal files as each was parsed on its own (one per
//! `-f`), and [`ReportOptions`] from [`crate::report_options`], and answers
//! in the shapes of [`crate::hledger::json`], the same values hledger's
//! `-O json` decodes to, so a caller builds the same table from either.
//!
//! | Command | Answer |
//! | --- | --- |
//! | `print` ([`print`]) | `Vec<`[`json::Transaction`](crate::hledger::json::Transaction)`>` |
//! | `balance` ([`balance`]), no interval | [`json::BalanceReport`](crate::hledger::json::BalanceReport) |
//! | `balance` with an interval | [`json::PeriodicReport`](crate::hledger::json::PeriodicReport) |
//! | `register` ([`register`]) | `Vec<`[`json::RegisterRow`](crate::hledger::json::RegisterRow)`>` |
//! | `aregister` ([`aregister`]) | `Vec<`[`json::AregisterRow`](crate::hledger::json::AregisterRow)`>` |
//! | `balance --budget`, with an interval or not | [`json::BudgetReport`](crate::hledger::json::BudgetReport) |
//! | `balancesheet`, `balancesheetequity`, `incomestatement`, `cashflow` ([`compound`]) | [`json::CompoundReport`](crate::hledger::json::CompoundReport) |
//!
//! Every command reads the journal through [`load`], hledger's reading step.
//! [`run`] does both; [`Loads`] keeps what was read for the next report.
//!
//! # Refuse, don't guess
//!
//! What a command can't compute exactly is a [`CommandError::Unsupported`]
//! naming the flag, term or construct, never an approximate answer. The
//! desktop then asks hledger instead; a phone shows the reason.

pub mod aregister;
pub mod balance;
pub mod compound;
mod cost;
mod equity;
pub mod load;
pub mod print;
pub mod register;
#[cfg(test)]
mod tests;
mod value;

use thiserror::Error;

use crate::hledger::json;
use crate::model::Journal;
use crate::report_options::{Command, OptionsError, ReportOptions};

pub use aregister::aregister;
pub use balance::balance;
pub use compound::compound;
pub use load::{LoadOptions, Loads, load};
pub use print::print;
pub use register::register;

/// A command's answer, in the shape hledger's `-O json` decodes to.
#[derive(Debug, Clone, PartialEq)]
pub enum Answer {
    /// `print`.
    Transactions(Vec<json::Transaction>),
    /// `balance` with no interval.
    Balance(json::BalanceReport),
    /// `balance` with an interval.
    PeriodicBalance(json::PeriodicReport),
    /// `register`.
    Register(Vec<json::RegisterRow>),
    /// `aregister`.
    Aregister(Vec<json::AregisterRow>),
    /// `balance --budget`, with an interval or not.
    Budget(json::BudgetReport),
    /// `balancesheet`, `balancesheetequity`, `incomestatement`, `cashflow`.
    Compound(json::CompoundReport),
}

/// The command `options` name, over `files` (one per `-f`, in order).
///
/// # Errors
/// As [`supports`], then as the command.
pub fn run(files: &[&Journal], options: &ReportOptions) -> Result<Answer, CommandError> {
    supports(options)?;
    let journal = load(files, &LoadOptions::of(options))?;
    answer(&journal, options)
}

/// [`run`] over the `journal` those files were read as ([`load`]).
fn answer(journal: &Journal, options: &ReportOptions) -> Result<Answer, CommandError> {
    match options.command {
        Command::Print => print(journal, options).map(Answer::Transactions),
        Command::Balance => balance(journal, options),
        Command::Register => register(journal, options).map(Answer::Register),
        Command::Aregister => aregister(journal, options).map(Answer::Aregister),
        Command::BalanceSheet
        | Command::BalanceSheetEquity
        | Command::IncomeStatement
        | Command::Cashflow => compound(journal, options),
    }
}

/// Whether this engine computes the command and options, whatever the
/// journal: what a caller with no hledger asks before deciding it needs
/// one. A journal can still be refused when it is read (a CSV include).
///
/// # Errors
/// [`CommandError::Unsupported`] naming the command or option.
pub fn supports(options: &ReportOptions) -> Result<(), CommandError> {
    match options.command {
        Command::Print => print::refuse_options(options),
        Command::Balance => balance::refuse_options(options),
        Command::Register => register::refuse_options(options),
        Command::Aregister => aregister::refuse_options(options),
        Command::BalanceSheet
        | Command::BalanceSheetEquity
        | Command::IncomeStatement
        | Command::Cashflow => compound::refuse_options(options),
    }
}

fn unsupported_command(command: Command) -> CommandError {
    CommandError::Unsupported(format!("the `{}` command", command.name()))
}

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

/// `command` over the journal `files` are read as for `options`.
#[cfg(test)]
pub(crate) fn over<T>(
    command: impl Fn(&Journal, &ReportOptions) -> Result<T, CommandError>,
    files: &[&Journal],
    options: &ReportOptions,
) -> Result<T, CommandError> {
    command(&*load(files, &LoadOptions::of(options))?, options)
}
