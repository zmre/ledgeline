//! Logging an entry: one writer per kind, in the file the
//! tracker lives in, date-ordered, verified by re-parse and written only over
//! the bytes that were read.
//!
//! | Kind | Journal file | Timedot | Timeclock |
//! | --- | --- | --- | --- |
//! | `sum` | `(fitness:run)  3.1 mi` | — | — |
//! | `level` | `(body:weight)  = 181.0 lb` (balance assignment) | — | — |
//! | `check` | `(habits:meditate)  1` | `habits:meditate  1h` | — |
//! | `duration` | `(projects:writing)  0.75` (in its unit) | `projects:writing  45m` | `i`/`o` for a start–end |
//! | `score` | `(mood)  4 pts` (within `scale:`) | — | — |
//! | `money` | `expenses:coffee  $4.50` and the `from:` leg, elided | — | — |
//!
//! Tags go on the tracked posting's (or timedot line's) comment; the note is
//! the transaction's description (a timedot line's comment, a timeclock
//! session's description).
//!
//! **Which file** ([`target`]): the `file:` tag (relative to the file that
//! declares it, like `include`; it must be one of the journal's files), else
//! the file holding the tracker's latest posting, else the file declaring the
//! account, else the main journal. A candidate that can't hold the entry (a
//! level in a timedot file, a plain duration in a timeclock file) is skipped;
//! a `file:` tag that can't is an error.
//!
//! **Outside the folder.** A user's own entry writes through a link to a
//! file outside ([`Outside::WriteThrough`]); an automatic one never does
//! ([`Outside::Refuse`]).

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use ledgeline_core::Dec;
use ledgeline_core::edit::{JournalEditor, format_transaction, render_amount};
use ledgeline_core::model::{
    Amount, AmountStyle, Commodity, CommoditySide, Journal, Status, Transaction,
};
use ledgeline_core::parse::{JournalStyles, parse_journal_in, parse_journal_under};
use ledgeline_core::time::TimeQty;
use ledgeline_core::time::book::{WeekdayStyle, Words};
use ledgeline_core::time::timeclock::Moment;
use ledgeline_core::time::write::{self as time_write, DayStyle};
use ledgeline_core::time::{TagNames, TimeFormat};
use ledgeline_core::vault::{Revision, Vault, VaultPath};

use super::model::{Kind, Tracker, Trackers, posting_date};
use super::number::Marks;
use super::quick::{minutes_per_unit, not_the_unit};
use super::{TrackError, check_account, check_date, check_tags};
use crate::render::dates::Day;

/// Nanoseconds in a second and a minute, for [`TimeQty::from_dec`].
const NANOS_PER_SECOND: i128 = 1_000_000_000;
const NANOS_PER_MINUTE: i128 = 60 * NANOS_PER_SECOND;

/// Seconds in a day.
const DAY_SECONDS: u32 = 86_400;

/// What an entry records.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    /// A number in the tracker's unit (hours for a duration with none).
    Number(Dec),
    /// Done (a check): `1`.
    Check,
    /// A duration as a start and end time, seconds after midnight; an end
    /// before the start runs past midnight.
    Span {
        /// Start, seconds after midnight.
        start: u32,
        /// End, seconds after midnight.
        end: u32,
    },
}

/// One entry to log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogRequest {
    /// The tracker: its account, or any name [`Trackers::find`] takes.
    pub tracker: String,
    /// The value.
    pub value: Value,
    /// ISO `YYYY-MM-DD`.
    pub date: String,
    /// Tags for the entry, in order.
    pub tags: Vec<(String, String)>,
    /// A note (may be empty).
    pub note: String,
}

/// Whether an entry may be written into a file outside the folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Outside {
    /// A user's own entry: written through a link out, as Ledgeline does.
    #[default]
    WriteThrough,
    /// An automatic entry: refused ([`TrackError::Outside`]).
    Refuse,
}

/// How [`log`] writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LogOptions {
    /// Re-sort the journal file written into by date afterwards (the
    /// `autoSortJournal` setting; the host reads it). Never applied to a file
    /// outside the folder.
    pub auto_sort: bool,
    /// Files outside the folder.
    pub outside: Outside,
}

/// The format of the file an entry goes into.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    /// An hledger journal.
    Journal,
    /// A timedot file.
    Timedot,
    /// A timeclock file.
    Timeclock,
}

impl Format {
    pub(crate) fn of(path: &VaultPath) -> Self {
        match TimeFormat::of_path(path.as_str()) {
            Some(TimeFormat::Timedot) => Self::Timedot,
            Some(TimeFormat::Timeclock) => Self::Timeclock,
            None => Self::Journal,
        }
    }
}

/// Why an entry goes where it does (the order in the [module docs](self)).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// The tracker's `file:` tag.
    FileTag,
    /// The file holding its latest posting.
    LatestPosting,
    /// The file declaring the account.
    Declaration,
    /// The main journal.
    Main,
    /// The file of the template the entry was made from.
    Template,
}

impl Why {
    /// What it says after "in FILE, ".
    #[must_use]
    pub fn phrase(self) -> &'static str {
        match self {
            Self::FileTag => "its file: tag",
            Self::LatestPosting => "its latest entry",
            Self::Declaration => "its account directive",
            Self::Main => "the main journal",
            Self::Template => "its template",
        }
    }
}

/// Where an entry goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    /// The file.
    pub file: VaultPath,
    /// Its format.
    pub format: Format,
    /// Why this file.
    pub why: Why,
}

/// What [`log`] wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Logged {
    /// The tracker's account.
    pub account: String,
    /// The file written.
    pub target: Target,
    /// The entry's lines as written.
    pub text: String,
    /// Transactions the date sort moved (with [`LogOptions::auto_sort`]).
    pub moved: usize,
    /// The entry's commodity when no `commodity` directive declares it:
    /// written all the same (hledger takes it), for the caller to offer
    /// [`declare_commodity`](super::declare_commodity).
    pub undeclared_commodity: Option<String>,
    /// The target file as this write read it and as it left it, with the
    /// revision of what it wrote: what an undo restores and checks against.
    /// Taken from the write itself, so an edit made outside between a
    /// caller's own read and the write is never mistaken for "before".
    pub write: FileWrite,
}

/// The bytes one write replaced and wrote, for undo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileWrite {
    /// The file's bytes as the write read them (the revision it checked).
    pub before: Vec<u8>,
    /// The bytes it wrote.
    pub after: Vec<u8>,
    /// The revision of `after` as written.
    pub revision: Revision,
}

/// Log `request` into the journal whose main file is `main` in `vault`:
/// parse, pick the tracker and its file, write the entry its kind writes,
/// verify it reads back, and write only over the bytes that were parsed.
///
/// # Errors
/// [`TrackError::Unknown`]/[`TrackError::Ambiguous`] for the tracker;
/// [`TrackError::Invalid`] for a value, date, tag or note that can't be
/// written; [`TrackError::Outside`]; [`TrackError::Changed`] when a file
/// changed on disk; [`TrackError::Journal`], [`TrackError::Edit`],
/// [`TrackError::Time`] or [`TrackError::Write`] otherwise. Nothing is
/// written on any error.
pub fn log(
    vault: Arc<dyn Vault>,
    main: &VaultPath,
    request: &LogRequest,
    options: &LogOptions,
) -> Result<Logged, TrackError> {
    let mut editor = JournalEditor::open_in(Arc::clone(&vault), main.clone())?;
    let trackers = Trackers::read(editor.journal());
    let tracker = trackers.find(&request.tracker)?.clone();
    check_request(&tracker, request)?;
    let target = target(&editor, &tracker, &request.value)?;
    if options.outside == Outside::Refuse && editor.is_outside_folder(&target.file) {
        return Err(TrackError::Outside(target.file.to_string()));
    }
    match target.format {
        Format::Journal => {
            let txn = entry_transaction(editor.journal(), &tracker, request)?;
            let undeclared_commodity =
                super::commodity::missing_in_editor(&mut editor, tracker.unit.as_deref());
            let (text, moved, write) = write_transaction(&mut editor, &txn, &target.file, options)?;
            Ok(Logged {
                account: tracker.account,
                target,
                text,
                moved,
                undeclared_commodity,
                write,
            })
        }
        Format::Timedot | Format::Timeclock => {
            let old = editor.source_text(&target.file)?;
            let revision = editor
                .file_revision(&target.file)
                .cloned()
                .ok_or(TrackError::Changed)?;
            let new = time_entry(&old, target.format, &tracker, request)?;
            verify_time_entry(
                &*vault,
                main,
                editor.journal(),
                &target.file,
                &new,
                &tracker,
                request,
            )?;
            let written = vault
                .replace(&target.file, new.as_bytes(), &revision)
                .map_err(|error| TrackError::writing(&target.file, &error))?;
            Ok(Logged {
                account: tracker.account,
                text: added_lines(&old, &new),
                target,
                moved: 0,
                undeclared_commodity: None,
                write: FileWrite {
                    before: old.into_bytes(),
                    after: new.into_bytes(),
                    revision: written,
                },
            })
        }
    }
}

/// Add `txn` to `file` (date-ordered within it), sort the file when asked,
/// and save over the revisions read: the one write path for every
/// journal-file entry, a tracker's or a money line's. Answers the entry's
/// text, the transactions the sort moved, and the file's bytes before and
/// after (the editor's own read and write).
pub(crate) fn write_transaction(
    editor: &mut JournalEditor,
    txn: &Transaction,
    file: &VaultPath,
    options: &LogOptions,
) -> Result<(String, usize, FileWrite), TrackError> {
    let before = editor.source_text(file)?;
    editor.add_transaction_to(txn, file)?;
    let moved = if options.auto_sort {
        editor.sort_sources(std::slice::from_ref(file))?
    } else {
        0
    };
    editor.save()?;
    let after = editor.file_text(file).ok_or(TrackError::Changed)?;
    let revision = editor
        .file_revision(file)
        .cloned()
        .ok_or(TrackError::Changed)?;
    Ok((
        format_transaction(txn),
        moved,
        FileWrite {
            before: before.into_bytes(),
            after: after.into_bytes(),
            revision,
        },
    ))
}

/// A money entry to write ([`super::money::MoneyLog`], read).
pub type MoneyRequest = super::money::MoneyLog;

/// Log a money line's entry: `to  AMOUNT` and the `from` leg elided, in the
/// file [`money_target`] picks, through the same writer as a tracker's entry
/// (date-ordered, `auto_sort`, revision-checked, [`Outside`] honoured).
/// No commodity question follows: a currency is the books' business, not a
/// tracker's unit.
///
/// # Errors
/// As [`log`]; [`TrackError::Invalid`] for a bad date, tag or note, or an
/// entry that doesn't read back as one transaction.
pub fn log_money(
    vault: Arc<dyn Vault>,
    main: &VaultPath,
    request: &MoneyRequest,
    options: &LogOptions,
) -> Result<Logged, TrackError> {
    let mut editor = JournalEditor::open_in(vault, main.clone())?;
    let target = money_target(&editor, request);
    if options.outside == Outside::Refuse && editor.is_outside_folder(&target.file) {
        return Err(TrackError::Outside(target.file.to_string()));
    }
    let txn = money_transaction(editor.journal(), request)?;
    let (text, moved, write) = write_transaction(&mut editor, &txn, &target.file, options)?;
    Ok(Logged {
        account: request.to.clone(),
        target,
        text,
        moved,
        undeclared_commodity: None,
        write,
    })
}

/// The journal file a money entry goes into: the one holding the `to`
/// account's latest posting, else its declaration, else the `from`
/// account's latest posting, else the main journal. Time files never hold
/// one.
#[must_use]
pub fn money_target(editor: &JournalEditor, request: &MoneyRequest) -> Target {
    let journal = editor.journal();
    let declaration = |account: &str| {
        journal
            .accounts
            .iter()
            .find(|d| d.name.0 == account)
            .map(|d| d.source_file.as_path())
    };
    [
        (
            latest_posting_file(journal, &request.to),
            Why::LatestPosting,
        ),
        (declaration(&request.to), Why::Declaration),
        (
            latest_posting_file(journal, &request.from),
            Why::LatestPosting,
        ),
    ]
    .into_iter()
    .filter_map(|(key, why)| Some((editor.source_path(key?)?, why)))
    .chain(std::iter::once((editor.main().clone(), Why::Main)))
    .map(|(file, why)| Target {
        format: Format::of(&file),
        file,
        why,
    })
    .find(|target| target.format == Format::Journal)
    .unwrap_or_else(|| Target {
        file: editor.main().clone(),
        format: Format::Journal,
        why: Why::Main,
    })
}

/// The transaction a money entry writes, read back through the parser with
/// `journal`'s styles (the amount styled as the books write that
/// commodity), so the preview is exactly what the file will say.
///
/// # Errors
/// [`TrackError::Invalid`] for a bad date, tag or note, or text that doesn't
/// read back as one balanced transaction.
pub fn money_transaction(
    journal: &Journal,
    request: &MoneyRequest,
) -> Result<Transaction, TrackError> {
    check_date(&request.date)?;
    check_tags(&request.tags)?;
    check_note(&request.note)?;
    for account in [&request.to, &request.from] {
        check_account(account).map_err(|why| TrackError::Invalid(format!("`{account}` {why}")))?;
    }
    let amount = render_amount(&amount_in(
        journal,
        Some(&request.commodity),
        request.amount,
    ));
    let header = match request.note.trim() {
        "" => request.date.clone(),
        note => format!("{} {note}", request.date),
    };
    let text = format!(
        "{header}\n    {}  {amount}{}\n    {}\n",
        request.to,
        tag_comment(&request.tags),
        request.from
    );
    let txn = read_back_noted(journal, &text, &request.note)?;
    let accounts = txn.postings.iter().map(|p| p.account.0.as_str());
    if !accounts.eq([request.to.as_str(), request.from.as_str()]) {
        return Err(TrackError::Invalid(format!(
            "`{}` and `{}` would not read back as the entry's accounts; nothing was written",
            request.to, request.from
        )));
    }
    Ok(txn)
}

fn check_note(note: &str) -> Result<(), TrackError> {
    if note.contains(';') || note.chars().any(char::is_control) {
        return Err(TrackError::Invalid(
            "a note can't hold `;` or a line break".to_string(),
        ));
    }
    Ok(())
}

/// [`read_back_one`], refused unless the header reads back as `note` (and
/// no status or code): a note like `! call mum` or `(5k) race` would else be
/// written as a status or a code.
fn read_back_noted(journal: &Journal, text: &str, note: &str) -> Result<Transaction, TrackError> {
    let txn = read_back_one(journal, text)?;
    if txn.description != note.trim() || txn.status != Status::Unmarked || !txn.code.is_empty() {
        return Err(TrackError::Invalid(format!(
            "the note `{}` would not read back as typed (a leading `*`, `!` or `(…)` is a \
             status or code); nothing was written",
            note.trim()
        )));
    }
    Ok(txn)
}

/// `text` parsed with `journal`'s styles as exactly one transaction, its
/// elided legs written elided again.
pub(crate) fn read_back_one(journal: &Journal, text: &str) -> Result<Transaction, TrackError> {
    let parsed = parse_journal_under(text, "entry.journal", &JournalStyles::of(journal))
        .map_err(|error| TrackError::Invalid(format!("the entry would not read: {error}")))?;
    match <[Transaction; 1]>::try_from(parsed.transactions) {
        Ok([mut txn]) => {
            // The parse filled the elided legs in (the money leg's balance, a
            // level's assigned amount); the editor writes a posting with no
            // amounts as elided, which is what the entry says.
            for posting in txn.postings.iter_mut().filter(|p| p.elided) {
                posting.amounts.clear();
            }
            Ok(txn)
        }
        Err(_) => Err(TrackError::Invalid(
            "the entry would not read back as one transaction".to_string(),
        )),
    }
}

/// Check `request` against `tracker`'s kind before anything is planned.
fn check_request(tracker: &Tracker, request: &LogRequest) -> Result<(), TrackError> {
    check_date(&request.date)?;
    check_tags(&request.tags)?;
    check_note(&request.note)?;
    let kind = tracker.kind;
    match (&request.value, kind) {
        (Value::Span { .. }, Kind::Duration) if minutes_per_unit(tracker).is_none() => {
            Err(not_the_unit(tracker, "a start and end time"))
        }
        (Value::Check, Kind::Check) | (Value::Span { .. }, Kind::Duration) => Ok(()),
        (Value::Check | Value::Span { .. }, _) => Err(TrackError::Invalid(format!(
            "{} is a {kind} tracker; give it a number",
            tracker.account
        ))),
        (Value::Number(n), Kind::Check) if *n != Dec::new(1, 0) => Err(TrackError::Invalid(
            format!("{} is a check; it is logged as done (1)", tracker.account),
        )),
        (Value::Number(n), Kind::Score) => match tracker.scale {
            Some(scale) if !scale.contains(*n) => Err(TrackError::Invalid(format!(
                "{} scores from {} to {}",
                tracker.account,
                plain(scale.min),
                plain(scale.max)
            ))),
            _ => Ok(()),
        },
        (Value::Number(n), Kind::Money | Kind::Duration | Kind::Sum) if n.is_zero() => Err(
            TrackError::Invalid(format!("a {kind} entry of 0 records nothing")),
        ),
        (Value::Number(_), _) => Ok(()),
    }
}

/// The file `tracker`'s entry of `value` goes into (see the [module
/// docs](self) for the order).
///
/// # Errors
/// [`TrackError::Invalid`] for a `file:` tag that isn't one of the
/// journal's files or can't hold the entry, or when no file can.
pub fn target(
    editor: &JournalEditor,
    tracker: &Tracker,
    value: &Value,
) -> Result<Target, TrackError> {
    let fits = |format: Format| match format {
        Format::Journal => true,
        Format::Timedot => {
            matches!(tracker.kind, Kind::Duration | Kind::Check)
                && !matches!(value, Value::Span { .. })
        }
        Format::Timeclock => tracker.kind == Kind::Duration && matches!(value, Value::Span { .. }),
    };
    target_fitting(
        editor,
        tracker,
        &fits,
        &format!("this {} entry", tracker.kind),
    )
}

/// [`target`], for an entry `what` that only files of a format `fits` can
/// hold (a full entry: journal files only).
pub(crate) fn target_fitting(
    editor: &JournalEditor,
    tracker: &Tracker,
    fits: &dyn Fn(Format) -> bool,
    what: &str,
) -> Result<Target, TrackError> {
    let journal = editor.journal();
    let declaration = journal
        .accounts
        .iter()
        .find(|d| d.name.0 == tracker.account);
    if let Some(file) = &tracker.file {
        // The directive carrying the tag: the account's own, else the
        // nearest ancestor's (an inherited `file:`).
        let carrier = ledgeline_core::model::AccountName(tracker.account.clone())
            .self_and_ancestors()
            .into_iter()
            .find_map(|name| {
                journal
                    .accounts
                    .iter()
                    .find(|d| d.name.0 == name && d.tags.iter().any(|(t, _)| t == "file"))
            });
        let base = carrier
            .and_then(|d| editor.source_path(&d.source_file))
            .and_then(|path| path.parent())
            .unwrap_or_else(|| editor.main().parent().unwrap_or_default());
        let path = base.join(file).map_err(|error| {
            TrackError::Invalid(format!("{}'s `file: {file}`: {error}", tracker.account))
        })?;
        if !editor
            .source_fingerprints()
            .any(|(source, _)| *source == path)
        {
            return Err(TrackError::Invalid(format!(
                "{}'s `file: {file}` is not one of the journal's files; include it first",
                tracker.account
            )));
        }
        let format = Format::of(&path);
        if !fits(format) {
            return Err(TrackError::Invalid(format!(
                "{}'s `file: {file}` can't hold {what}",
                tracker.account
            )));
        }
        return Ok(Target {
            file: path,
            format,
            why: Why::FileTag,
        });
    }
    let latest = latest_posting_file(journal, &tracker.account);
    [
        (latest, Why::LatestPosting),
        (
            declaration.map(|d| d.source_file.as_path()),
            Why::Declaration,
        ),
    ]
    .into_iter()
    .filter_map(|(key, why)| Some((editor.source_path(key?)?, why)))
    .chain(std::iter::once((editor.main().clone(), Why::Main)))
    .map(|(file, why)| Target {
        format: Format::of(&file),
        file,
        why,
    })
    .find(|target| fits(target.format))
    .ok_or_else(|| TrackError::Invalid(format!("no file of the journal can hold {what}")))
}

/// The source file of `account`'s latest posting (ties: the later in
/// file order), journal or time file. Not a CSV file the journal includes:
/// nothing can be written there.
pub(crate) fn latest_posting_file<'a>(journal: &'a Journal, account: &str) -> Option<&'a Path> {
    journal
        .transactions
        .iter()
        .chain(&journal.time_transactions)
        .filter(|txn| !journal.is_from_csv(txn))
        .flat_map(|txn| {
            txn.postings
                .iter()
                .filter(|p| p.generated.is_none() && p.account.0 == account)
                .map(move |p| (posting_date(txn, p), txn.source_file.as_path()))
        })
        .fold(
            None,
            |best: Option<(&str, &Path)>, (date, file)| match best {
                Some((at, _)) if at > date => best,
                _ => Some((date, file)),
            },
        )
        .map(|(_, file)| file)
}

/// The transaction a journal-file entry writes, read back through the
/// parser with `journal`'s styles so it is exactly what the file will say.
///
/// # Errors
/// [`TrackError::Invalid`] when a money tracker has no `from:` or unit, or
/// the entry doesn't read back as one transaction.
pub fn entry_transaction(
    journal: &Journal,
    tracker: &Tracker,
    request: &LogRequest,
) -> Result<Transaction, TrackError> {
    let account = &tracker.account;
    let one = Dec::new(1, 0);
    let quantity = match request.value {
        Value::Number(n) => n,
        Value::Check => one,
        Value::Span { start, end } => {
            let unit_minutes = minutes_per_unit(tracker)
                .ok_or_else(|| not_the_unit(tracker, "a start and end time"))?;
            in_units(span_seconds(start, end)?, unit_minutes)?
        }
    };
    let unit = tracker.unit.clone();
    let amount = render_amount(&amount_in(journal, unit.as_deref(), quantity));
    let comment = tag_comment(&request.tags);
    let header = match request.note.trim() {
        "" => request.date.clone(),
        note => format!("{} {note}", request.date),
    };
    let body = match tracker.kind {
        Kind::Level => format!("    ({account})  = {amount}{comment}\n"),
        Kind::Money => {
            let from = tracker.from.as_deref().ok_or_else(|| {
                TrackError::Invalid(format!(
                    "{account} is a money tracker with no `from:` tag to take the other leg from"
                ))
            })?;
            if unit.is_none() {
                return Err(TrackError::Invalid(format!(
                    "{account} has no `unit:` (its currency) and no posting to read one from"
                )));
            }
            format!("    {account}  {amount}{comment}\n    {from}\n")
        }
        _ => format!("    ({account})  {amount}{comment}\n"),
    };
    let text = format!("{header}\n{body}");
    read_back_noted(journal, &text, &request.note)
}

/// `  ; a:1, b:2` or nothing.
pub(crate) fn tag_comment(tags: &[(String, String)]) -> String {
    if tags.is_empty() {
        return String::new();
    }
    let joined = tags
        .iter()
        .map(|(name, value)| format!("{name}:{value}"))
        .collect::<Vec<_>>()
        .join(", ");
    format!("  ; {joined}")
}

/// `quantity` of `unit` (none: a bare number), styled as `journal` writes
/// that commodity (its declared style, else the style of an amount already
/// in it, else a symbol on the left and a word on the right) and with the
/// decimal mark it is read with ([`super::number`]), with the places as given.
pub(crate) fn amount_in(journal: &Journal, unit: Option<&str>, quantity: Dec) -> Amount {
    let commodity = Commodity(unit.unwrap_or_default().to_string());
    let style = JournalStyles::of(journal)
        .declared_style(&commodity)
        .cloned()
        .or_else(|| seen_style(journal, &commodity))
        .unwrap_or_else(|| AmountStyle {
            side: if is_symbol(&commodity.0) {
                CommoditySide::Left
            } else {
                CommoditySide::Right
            },
            spaced: !commodity.0.is_empty() && !is_symbol(&commodity.0),
            decimal_mark: None,
            digit_groups: None,
            precision: quantity.places,
        });
    Amount {
        commodity_as_written: None,
        commodity,
        quantity,
        style: AmountStyle {
            precision: quantity.places,
            // Not always the style's: a commodity written only in whole
            // numbers has a point, and `2.5 km` reads as 25 under
            // `decimal-mark ,`.
            decimal_mark: Some(Marks::of(journal).of_commodity(unit).char()),
            ..style
        },
        cost: None,
        lot: None,
    }
}

/// The style of the first amount in `commodity` the journal holds.
fn seen_style(journal: &Journal, commodity: &Commodity) -> Option<AmountStyle> {
    if commodity.0.is_empty() {
        return None;
    }
    journal
        .transactions
        .iter()
        .flat_map(|t| &t.postings)
        .flat_map(|p| &p.amounts)
        .find(|a| a.commodity == *commodity)
        .map(|a| a.style.clone())
}

/// A currency-like symbol (`$`, `€`): one character, not a letter or digit.
fn is_symbol(commodity: &str) -> bool {
    let mut chars = commodity.chars();
    matches!((chars.next(), chars.next()), (Some(c), None) if !c.is_alphanumeric())
}

/// The seconds from `start` to `end` (past midnight when `end` is earlier).
fn span_seconds(start: u32, end: u32) -> Result<u32, TrackError> {
    if start >= DAY_SECONDS || end >= DAY_SECONDS || start == end {
        return Err(TrackError::Invalid(
            "a start and end are times of day, and differ".to_string(),
        ));
    }
    Ok(if end > start {
        end - start
    } else {
        end + DAY_SECONDS - start
    })
}

fn too_long() -> TrackError {
    TrackError::Invalid("that duration is too long".to_string())
}

/// `seconds` in a unit of `unit_minutes` minutes.
fn in_units(seconds: u32, unit_minutes: i128) -> Result<Dec, TrackError> {
    let (number, _) = Dec::new(i128::from(seconds), 0)
        .div(Dec::new(60 * unit_minutes, 0), 6)
        .map_err(|_| too_long())?;
    Ok(number.normalized())
}

/// The exact time `number` of `tracker`'s unit is. A number of hours read
/// from minutes was rounded (`10m` is 0.166667), so one within a hundredth of
/// a second of a whole second is that second.
fn time_quantity(tracker: &Tracker, number: Dec) -> Result<TimeQty, TrackError> {
    let unit_minutes = minutes_per_unit(tracker).unwrap_or(60);
    to_the_second(number, unit_minutes).ok_or_else(too_long)
}

/// `number` units of `unit_minutes` minutes, or the whole second it is
/// within a hundredth of.
fn to_the_second(number: Dec, unit_minutes: i128) -> Option<TimeQty> {
    let exact = TimeQty::from_dec(number, unit_minutes * NANOS_PER_MINUTE)?;
    let seconds = (exact.nanos() + NANOS_PER_SECOND / 2).div_euclid(NANOS_PER_SECOND);
    if (exact.nanos() - seconds * NANOS_PER_SECOND).abs() > NANOS_PER_SECOND / 100 {
        return Some(exact);
    }
    TimeQty::from_dec(Dec::new(seconds, 0), NANOS_PER_SECOND)
}

/// The `hours` a time file holds, in `tracker`'s unit of time; none when it
/// isn't a duration with one.
pub(super) fn hours_in_unit(tracker: &Tracker, hours: Dec) -> Option<Dec> {
    tracker
        .unit
        .as_deref()
        .filter(|_| tracker.kind == Kind::Duration)?;
    match minutes_per_unit(tracker)? {
        60 => Some(hours),
        // The parser rounds hours (`20m` is 0.3333333333).
        _ => to_the_second(hours, 60).map(TimeQty::minutes),
    }
}

/// The time file's new text with the entry added.
fn time_entry(
    old: &str,
    format: Format,
    tracker: &Tracker,
    request: &LogRequest,
) -> Result<String, TrackError> {
    let account = &tracker.account;
    match (format, &request.value) {
        (Format::Timeclock, Value::Span { start, end }) => {
            let start_at = Moment::new(request.date.clone(), *start);
            let end_date = if end > start {
                request.date.clone()
            } else {
                Day::parse(&request.date)
                    .map(|d| d.plus(1).iso())
                    .unwrap_or_default()
            };
            let clocked_in =
                time_write::clock_in(old, &start_at, account, &request.note, &request.tags)?;
            Ok(time_write::clock_out(
                &clocked_in,
                &Moment::new(end_date, *end),
                account,
            )?)
        }
        (Format::Timedot, value) => {
            let one_hour = Dec::new(3600, 0);
            let seconds = |n: Dec| TimeQty::from_dec(n, NANOS_PER_SECOND).ok_or_else(too_long);
            let quantity = match value {
                Value::Number(n) => time_quantity(tracker, *n)?,
                Value::Check => seconds(one_hour)?,
                Value::Span { start, end } => {
                    seconds(Dec::new(i128::from(span_seconds(*start, *end)?), 0))?
                }
            };
            let names = TagNames::default();
            let words = Words::default();
            let style = DayStyle {
                tags: &names,
                words: &words,
                weekday: WeekdayStyle::None,
                person: None,
            };
            Ok(time_write::insert_entry(
                old,
                &request.date,
                account,
                quantity,
                &request.note,
                &request.tags,
                &style,
            )?)
        }
        _ => Err(TrackError::Invalid(
            "that entry can't go in this time file".to_string(),
        )),
    }
}

/// Re-parse the whole journal with `file` as `new` and require the
/// tracker's hours on the entry's date to have grown by exactly the entry
/// since `before`.
fn verify_time_entry(
    vault: &dyn Vault,
    main: &VaultPath,
    before: &Journal,
    file: &VaultPath,
    new: &str,
    tracker: &Tracker,
    request: &LogRequest,
) -> Result<(), TrackError> {
    let hours_on = |journal: &Journal| -> Dec {
        journal
            .time_transactions
            .iter()
            .filter(|t| t.date == request.date)
            .flat_map(|t| &t.postings)
            .filter(|p| p.account.0 == tracker.account)
            .flat_map(|p| &p.amounts)
            .fold(Dec::zero(), |sum, a| sum.add(a.quantity).unwrap_or(sum))
    };
    let overrides = HashMap::from([(file.clone(), new.to_string())]);
    let after = parse_journal_in(vault, main, &overrides)
        .map_err(|e| TrackError::Journal(e.to_string()))?;
    let expected = match request.value {
        Value::Number(n) => time_quantity(tracker, n)?.hours(),
        Value::Check => Dec::new(1, 0),
        Value::Span { start, end } => {
            // A session past midnight puts only its first part on the date.
            let first = span_seconds(start, end)?.min(DAY_SECONDS - start);
            in_units(first, 60)?
        }
    };
    let grown = hours_on(&after.journal)
        .sub(hours_on(before))
        .map_err(|_| too_long())?;
    // Within a second's worth of hours: timeclock keeps seconds exactly,
    // a timedot quantity is exact.
    let tolerance = Dec::new(3, 4);
    let difference = grown
        .sub(expected)
        .and_then(Dec::abs)
        .unwrap_or(Dec::new(1, 0));
    if difference > tolerance {
        return Err(TrackError::Invalid(
            "the time file would not read back with the entry; nothing was written".to_string(),
        ));
    }
    Ok(())
}

/// The lines of `new` that `old` doesn't have (the entry as written), blank
/// separators left out.
fn added_lines(old: &str, new: &str) -> String {
    let mut remaining: Vec<&str> = old.lines().collect();
    new.lines()
        .filter(|line| !line.trim().is_empty())
        .filter(|line| match remaining.iter().position(|old| old == line) {
            Some(at) => {
                remaining.remove(at);
                false
            }
            None => true,
        })
        .map(|line| format!("{line}\n"))
        .collect()
}

/// A plain decimal, `.` mark.
pub(crate) fn plain(value: Dec) -> String {
    ledgeline_core::edit::render_dec(value, '.')
}
