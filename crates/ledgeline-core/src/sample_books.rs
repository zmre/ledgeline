//! The **sample books**: one folder that both Ledgeline ("Try with sample
//! data", the iOS sample ledger) and Ledgeline Invoicer (its sample books)
//! open, so a change to the sample shows in both apps.
//!
//! **What it is.** Ledgeline's sample household ([`crate::SAMPLE_JOURNAL`])
//! with Juniper Studio, its side business, beside it: customers, invoices
//! in every state, a catalog, templates, time tracking, a contractor's bill,
//! a recognition schedule and a saved projection scenario. The files are
//! checked in under `src/sample_books/`, written by Ledgeline Invoicer's
//! generator (`ledgeline_invoicer::sample`, through the invoicer's own code
//! paths) as of [`REFERENCE_DATE`]. Regenerate them with `just
//! sample-books`; a test in the invoicer crate fails when they drift from
//! what the generator writes.
//!
//! **Moving through time.** Every file is moved by the same whole number of
//! months, the months from [`REFERENCE_DATE`] to today, so the newest
//! entries fall in the current month and every offset between two dates in
//! the books stays a whole number of months. Whole months, as
//! [`date_shift`] moves the journal: a rent on the 1st stays on the 1st, and
//! a day past the end of the target month is clamped. [`shift_file`] knows
//! each format the generator writes:
//!
//! - journals (`.journal`): [`date_shift::shift_months`], plus the dates in
//!   a recognition schedule's heading comment (`; ── Harbor Dental · rc1005
//!   · 2026-05-09 …`);
//! - timedot files: the same, with each date line's weekday and the header's
//!   month (`# Time — riley — June 2026`) rewritten to match;
//! - markdown (invoices, customers): every `YYYY-MM-DD`, in the frontmatter
//!   (`date:`, `due_date:`, `sent_date:`, `paid: partial 2026-06-27 $2,000`,
//!   a PO's `expires:`) and the text;
//! - every path: a leading `YYYY-MM-DD` (invoice files) or a `YYYY-MM`
//!   (`time/2026-06.timedot`).
//!
//! Templates, the settings file and anything else are written as they are.
//!
//! **Writing** ([`write`]): only into an empty folder or over an earlier
//! sample, which carries the [`MARKER`]. Only the entries the sample writes,
//! or the apps may write while it is open ([`OWNED`]), are removed first;
//! anything else in the folder is left. A folder holding any of them
//! without the marker is refused, so real books are never wiped.

use std::path::Path;

use crate::date_shift;
use crate::parse::is_iso_date;
use crate::reports::periods::{add_months, months_between};
use crate::time::book::Words;

#[path = "sample_books_manifest.rs"]
mod manifest;

/// The day the checked-in files were generated as of: the household's
/// newest transaction, so the books read as of one day.
pub const REFERENCE_DATE: &str = "2026-07-03";

/// The main journal, relative to the folder: what both apps open.
pub const MAIN_FILE: &str = "books.journal";

/// The file that says a folder holds the sample: its presence is what
/// allows a rewrite to remove the [`OWNED`] entries.
pub const MARKER: &str = ".ledgeline-sample";

/// The marker an earlier Invoicer sample (0.4) wrote.
const INVOICER_MARKER: &str = ".invoicer-sample";

/// The files an earlier Ledgeline sample wrote, with no marker: its journal
/// and its projection scenario. A folder holding only these is an earlier
/// Ledgeline sample and is replaced.
const LEDGELINE_LEGACY: [&str; 2] = ["sample.journal", crate::SAMPLE_PROJECTION_FILE];

/// Every top-level entry the sample writes, or the apps may write inside it
/// while it is open (the invoicer's undo records, a recognition file, the
/// time book): what a rewrite removes first. Nothing else is ever deleted.
pub const OWNED: [&str; 14] = [
    MARKER,
    INVOICER_MARKER,
    MAIN_FILE,
    "sample.journal",
    crate::SAMPLE_PROJECTION_FILE,
    "ledgeline.toml",
    "company",
    "customers",
    "invoices",
    "time",
    "time.journal",
    "time-accounts.journal",
    "recognition.journal",
    ".ledgeline-invoicer",
];

/// Why the sample wasn't written. The messages never carry a path.
#[derive(Debug)]
pub enum SampleError {
    /// `today` isn't a `YYYY-MM-DD` date.
    BadDate(String),
    /// The folder holds books that aren't the sample's (no [`MARKER`]).
    NotASample,
    /// A step failed: what, and why.
    Failed(String),
}

impl std::fmt::Display for SampleError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::BadDate(text) => write!(f, "{text:?} is not a date (YYYY-MM-DD)"),
            Self::NotASample => f.write_str(
                "the folder holds books that are not the sample's; the sample is written \
                 only into an empty folder or over an earlier sample",
            ),
            Self::Failed(message) => write!(f, "the sample books could not be written: {message}"),
        }
    }
}

impl std::error::Error for SampleError {}

/// The checked-in files, as of [`REFERENCE_DATE`]: `(path, text)`, the path
/// relative to the folder with `/` separators. The [`MARKER`] isn't one.
#[must_use]
pub fn authored() -> &'static [(&'static str, &'static str)] {
    manifest::FILES
}

/// The whole months from [`REFERENCE_DATE`] to `today` (`YYYY-MM-DD`), or
/// `None` when `today` isn't a date.
#[must_use]
pub fn months_until(today: &str) -> Option<i64> {
    (today.len() == 10 && is_iso_date(today)).then(|| months_between(REFERENCE_DATE, today))
}

/// Every file moved by `months`: `(path, text)`, paths moved too.
#[must_use]
pub fn shifted(months: i64) -> Vec<(String, String)> {
    authored()
        .iter()
        .map(|(path, text)| (shift_path(path, months), shift_file(path, text, months)))
        .collect()
}

/// Every file as of `today`: [`shifted`] by [`months_until`].
///
/// # Errors
/// [`SampleError::BadDate`].
pub fn files_for(today: &str) -> Result<Vec<(String, String)>, SampleError> {
    months_until(today)
        .map(shifted)
        .ok_or_else(|| SampleError::BadDate(today.to_string()))
}

/// Write the sample books into `folder` (created when missing) as of
/// `today` (`YYYY-MM-DD`), replacing an earlier sample there. Returns the
/// main journal, relative to `folder` ([`MAIN_FILE`]).
///
/// # Errors
/// [`SampleError::BadDate`]; [`SampleError::NotASample`] for a folder with
/// books in it that aren't the sample's (nothing is touched);
/// [`SampleError::Failed`] when a write fails (the folder may then hold a
/// partial sample, which the next call replaces).
pub fn write(folder: &Path, today: &str) -> Result<&'static str, SampleError> {
    let files = files_for(today)?;
    prepare(folder)?;
    let failed = |error: std::io::Error| SampleError::Failed(error.kind().to_string());
    std::fs::write(folder.join(MARKER), MARKER_TEXT).map_err(failed)?;
    for (path, text) in &files {
        let target = path
            .split('/')
            .fold(folder.to_path_buf(), |dir, part| dir.join(part));
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(failed)?;
        }
        std::fs::write(&target, text).map_err(failed)?;
    }
    Ok(MAIN_FILE)
}

/// What the [`MARKER`] file says.
pub const MARKER_TEXT: &str =
    "Ledgeline's sample books, shared with Ledgeline Invoicer: rewritten on every open.\n";

/// Make `folder` ready for a sample: created when missing, and an earlier
/// sample's [`OWNED`] entries removed. A folder that holds any of them
/// without the [`MARKER`] (or an earlier version's) is refused before
/// anything is touched, unless all it holds of them is an earlier
/// Ledgeline sample's two files.
///
/// # Errors
/// [`SampleError::NotASample`], or [`SampleError::Failed`] when the folder
/// can't be read or cleared.
pub fn prepare(folder: &Path) -> Result<(), SampleError> {
    let failed = |error: std::io::Error| SampleError::Failed(error.kind().to_string());
    std::fs::create_dir_all(folder).map_err(failed)?;
    let present: Vec<&str> = OWNED
        .iter()
        .copied()
        .filter(|name| folder.join(name).symlink_metadata().is_ok())
        .collect();
    if present.is_empty() {
        return Ok(());
    }
    let marked = [MARKER, INVOICER_MARKER]
        .iter()
        .any(|marker| folder.join(marker).is_file());
    let legacy = present.iter().all(|name| LEDGELINE_LEGACY.contains(name));
    if !marked && !legacy {
        return Err(SampleError::NotASample);
    }
    // The markers last, so an interrupted clear is still a sample's folder.
    for name in present.iter().rev() {
        let path = folder.join(name);
        let meta = path.symlink_metadata().map_err(failed)?;
        // A symlink is removed as a link, never followed.
        let removed = if meta.is_dir() {
            std::fs::remove_dir_all(&path)
        } else {
            std::fs::remove_file(&path)
        };
        removed.map_err(failed)?;
    }
    Ok(())
}

/// `text`, the file at `path`, moved by `months` (see the module doc).
#[must_use]
pub fn shift_file(path: &str, text: &str, months: i64) -> String {
    if months == 0 {
        return text.to_string();
    }
    match path.rsplit_once('.').map(|(_, ext)| ext) {
        Some("journal") => shift_journal(text, months),
        Some("timedot") => shift_timedot(text, months),
        Some("md") => shift_dates(text, months, false),
        _ => text.to_string(),
    }
}

/// `path` with its dates moved: each `YYYY-MM-DD`, and each `YYYY-MM` that
/// isn't the start of one.
#[must_use]
pub fn shift_path(path: &str, months: i64) -> String {
    if months == 0 {
        return path.to_string();
    }
    shift_dates(path, months, true)
}

/// A journal: [`date_shift::shift_months`], then the dates in a recognition
/// schedule's heading (`; ── <customer> · <id> · <date> …`), which is a free
/// comment to the journal shifter.
fn shift_journal(text: &str, months: i64) -> String {
    let shifted = date_shift::shift_months(text, months);
    map_lines(&shifted, |line| {
        line.starts_with("; \u{2500}\u{2500} ")
            .then(|| shift_dates(line, months, false))
    })
}

/// A timedot file: the journal shifter moves its date lines; each date
/// line's weekday and the header's `<Month> <YYYY>` are then rewritten for
/// the new dates.
fn shift_timedot(text: &str, months: i64) -> String {
    let words = Words::default();
    let shifted = date_shift::shift_months(text, months);
    map_lines(&shifted, |line| {
        if line.starts_with("# ") {
            return shift_month_heading(line, months, &words);
        }
        let date = line.get(..10).filter(|d| is_iso_date(d))?;
        let rest = &line[10..];
        let old = words.weekdays.iter().find(|day| {
            rest.strip_prefix(' ')
                .is_some_and(|r| r.starts_with(day.as_str()))
        })?;
        Some(format!(
            "{date} {}{}",
            words.weekday(date),
            &rest[1 + old.len()..]
        ))
    })
}

/// A timedot header ending `<Month> <YYYY>`, with that month moved.
fn shift_month_heading(line: &str, months: i64, words: &Words) -> Option<String> {
    let (head, year) = line.rsplit_once(' ')?;
    let (head, month) = head.rsplit_once(' ')?;
    let index = words.months.iter().position(|m| m == month)?;
    let year: i64 = year.parse().ok().filter(|_| year.len() == 4)?;
    let first = format!("{year:04}-{:02}-01", index + 1);
    let moved = add_months(&first, months);
    Some(format!("{head} {} {}", words.month(&moved), &moved[..4]))
}

/// `text` with `edit` applied to each line it returns `Some` for; line
/// endings kept.
fn map_lines(text: &str, edit: impl Fn(&str) -> Option<String>) -> String {
    text.split_inclusive('\n')
        .map(|line| {
            let (body, end) = line
                .strip_suffix('\n')
                .map_or((line, ""), |body| (body, "\n"));
            edit(body).map_or_else(|| line.to_string(), |new| format!("{new}{end}"))
        })
        .collect()
}

/// `text` with every full date (`YYYY-MM-DD`, a valid one, not inside a
/// longer run of digits) moved by `months`; with `year_months`, each
/// `YYYY-MM` not followed by `-DD` too.
fn shift_dates(text: &str, months: i64, year_months: bool) -> String {
    let bytes = text.as_bytes();
    let digit = |at: usize| bytes.get(at).is_some_and(u8::is_ascii_digit);
    let digits = |from: usize, n: usize| (from..from + n).all(digit);
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    let mut copied = 0;
    while at < bytes.len() {
        let starts =
            !(at > 0 && digit(at - 1)) && digits(at, 4) && bytes.get(at + 4) == Some(&b'-');
        let year_month = starts && digits(at + 5, 2) && !digit(at + 7);
        let full = year_month
            && bytes.get(at + 7) == Some(&b'-')
            && digits(at + 8, 2)
            && !digit(at + 10)
            && is_iso_date(&text[at..at + 10]);
        let replacement = if full {
            Some((10, add_months(&text[at..at + 10], months)))
        } else if year_month && year_months && bytes.get(at + 7) != Some(&b'-') {
            let first = format!("{}-01", &text[at..at + 7]);
            is_iso_date(&first).then(|| (7, add_months(&first, months)[..7].to_string()))
        } else {
            None
        };
        match replacement {
            Some((len, new)) => {
                out.push_str(&text[copied..at]);
                out.push_str(&new);
                at += len;
                copied = at;
            }
            None => at += 1,
        }
    }
    out.push_str(&text[copied..]);
    out
}

#[cfg(test)]
#[path = "sample_books_tests.rs"]
mod tests;
