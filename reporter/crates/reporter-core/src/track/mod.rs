//! The Track area's core: trackers read from `account`
//! directive tags or inferred from how an account is used, the entry each
//! kind writes, the tag index, goals as hledger budgets, and the quick-log
//! parser. Pure Rust over `ledgeline_core`, iOS-safe: files are read and
//! written only through a [`Vault`](ledgeline_core::vault::Vault), and
//! nothing here has a clock (callers pass today's date).
//!
//! ```text
//! account directives ─┐
//! postings ───────────┴─▶ Trackers::read ──▶ Tracker { kind, unit, source, … }
//!                                              │
//! "3.1 run type:trail yesterday" ─quick::parse─┤
//!                                              ▼
//!                       log(vault, main, LogRequest) ──▶ JournalEditor (journal files)
//!                                                     └─▶ time::write (timedot/timeclock)
//! ```
//!
//! | Module | What it does |
//! | --- | --- |
//! | [`model`] | [`Tracker`], [`Kind`], [`Trackers::read`] (declared, inherited, inferred) |
//! | [`entry`] | [`log`]: one entry per kind, in the right file, verified and revision-checked |
//! | [`commodity`] | [`missing_commodity`], [`declare_commodity`]: a unit's `commodity` directive, never added silently |
//! | [`declare`] | [`save_as_tracker`]: the `track:` tag on the account directive |
//! | [`tags`] | [`TagIndex`]: tag names and values per account, by recency then frequency |
//! | [`goals`] | [`goals`](goals::goals) and [`set_goal`]: `~` budget lines through core's `periodic` |
//! | [`quick`] | [`quick::parse`]: `3.1 run type:trail yesterday` |
//! | [`number`] | a typed number, by the decimal mark the books write |
//! | [`money`] | [`money::parse`]: `cash $5 coffee`, a balanced two-posting entry ([`log_money`]) |
//! | [`summary`] | [`summary::card`]: a Today card (period value, goal, streak, seven days); [`summary::recent`] entries |
//! | [`glance`] | [`glance::glance`]: that card as words and positions, for a native widget |
//! | [`report`] | [`report::report_text`]: the tracker detail's blocks as a `type: report` file |
//! | [`full`] | [`log_full`]: a full entry, several rows in one transaction |
//! | [`template`] | [`Templates::read`]: transactions tagged `template:NAME`; [`mark_template`] |

pub mod commodity;
pub mod declare;
pub mod entry;
pub mod full;
pub mod glance;
pub mod goals;
pub mod model;
pub mod money;
pub mod number;
pub mod quick;
pub mod report;
pub mod summary;
pub mod tags;
pub mod template;

use ledgeline_core::edit::EditError;
use ledgeline_core::time::TimeError;
use ledgeline_core::vault::{VaultError, VaultPath};

use crate::render::dates::Day;

pub use commodity::{
    CommodityDeclared, declare_commodity, declared_commodities, missing_commodity,
};
pub use declare::save_as_tracker;
pub use entry::{
    FileWrite, Format, LogOptions, LogRequest, Logged, Outside, Value, log, log_money,
};
pub use full::{
    EntryAccount, FullEntry, Row, entry_accounts, entry_commodities, log_full, plan_full,
};
pub use goals::{Goal, GoalPeriod, GoalWritten, Goals, set_goal};
pub use model::{Evidence, Kind, Scale, Source, Tracker, Trackers, Usage};
pub use quick::QuickLog;
pub use tags::{AccountTags, TagIndex, TagName, TagValue};
pub use template::{EntryAt, Template, TemplateRow, Templates, mark_template};

/// Why a tracker read, entry or goal edit didn't happen. Nothing was written
/// when one of these is returned.
#[derive(Debug, thiserror::Error)]
pub enum TrackError {
    /// No tracker answers to the name.
    #[error("no tracker is called `{0}`")]
    Unknown(String),
    /// More than one tracker answers to the name.
    #[error("`{name}` could be {}; use more of the account name", .candidates.join(", "))]
    Ambiguous {
        /// What was asked for.
        name: String,
        /// The trackers it matches.
        candidates: Vec<String>,
    },
    /// The request can't be written as asked (a value out of scale, a tag
    /// value with a comma, a money tracker without `from:`).
    #[error("{0}")]
    Invalid(String),
    /// The entry's file is outside the folder and the caller refuses to
    /// write through (an automatic write).
    #[error("{0} is outside the folder; automatic entries are never written there")]
    Outside(String),
    /// A file changed on disk since it was read.
    #[error("the journal changed on disk since it was read; try again")]
    Changed,
    /// The journal doesn't parse (before or, for a time file, after the edit).
    #[error("the journal could not be read: {0}")]
    Journal(String),
    /// The journal editor refused the edit.
    #[error("{0}")]
    Edit(EditError),
    /// The time-file writer refused the edit.
    #[error("{0}")]
    Time(TimeError),
    /// Writing failed.
    #[error("could not write {path}: {message}")]
    Write {
        /// The file.
        path: String,
        /// What went wrong.
        message: String,
    },
}

impl TrackError {
    /// Why `path` couldn't be written.
    pub(crate) fn writing(path: &VaultPath, error: &VaultError) -> Self {
        match error {
            VaultError::Changed { .. } => Self::Changed,
            other => Self::Write {
                path: path.to_string(),
                message: std::io::Error::from(other.kind()).to_string(),
            },
        }
    }
}

impl From<EditError> for TrackError {
    fn from(error: EditError) -> Self {
        match error {
            EditError::ExternalChange => Self::Changed,
            other => Self::Edit(other),
        }
    }
}

impl From<TimeError> for TrackError {
    fn from(error: TimeError) -> Self {
        match error {
            TimeError::ExternalChange(_) => Self::Changed,
            other => Self::Time(other),
        }
    }
}

/// `name: value` pairs a user typed as entry tags, checked so each reads
/// back as itself (no `,`/`;`, no line break, a real tag name).
pub(crate) fn check_tags(tags: &[(String, String)]) -> Result<(), TrackError> {
    for (name, value) in tags {
        if !ledgeline_core::time::is_tag_name(name) {
            return Err(TrackError::Invalid(format!("`{name}` is not a tag name")));
        }
        ledgeline_core::time::accounts::check_tag_value(value)
            .map_err(|_| TrackError::Invalid(tag_value_message(name, value)))?;
    }
    Ok(())
}

/// A date as entries write it.
pub(crate) fn check_date(date: &str) -> Result<(), TrackError> {
    if Day::parse(date).is_none() || date.len() != 10 {
        return Err(TrackError::Invalid(format!(
            "`{date}` is not a date (YYYY-MM-DD)"
        )));
    }
    Ok(())
}

/// Why `account` can't be written as a posting's account, if it can't. A
/// bracket inside a name is fine (`assets:cash (joint)`); in front of it, it
/// would make the posting virtual.
pub(crate) fn check_account(account: &str) -> Result<(), &'static str> {
    if account.trim().is_empty() {
        return Err("is not an account; name one");
    }
    if account != account.trim()
        || account.contains("  ")
        || account.contains(';')
        || account.starts_with(['(', '['])
        || account.chars().any(char::is_control)
    {
        return Err("can't be written as an account name");
    }
    if account.chars().count() > full::MAX_TEXT_CHARS {
        return Err("is too long for an account name");
    }
    Ok(())
}

fn tag_value_message(name: &str, value: &str) -> String {
    format!("`{name}:{value}` can't be written: a tag value can't hold `,`, `;` or a line break")
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod full_tests;
