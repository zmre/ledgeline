//! Full entry: one transaction of several rows, for what a
//! single quick-log posting can't say (a book's `1 book` and `540 min`, a
//! lifting session's reps, volume and working weight).
//!
//! ```journal
//! 2026-12-08 Lift  ; session:A
//!     (fitness:lift:squat:reps)        15 rep
//!     (fitness:lift:squat:volume)    3375 lb  ; 3×5
//!     (fitness:lift:squat:weight)    = 225 lb
//! ```
//!
//! - **Rows** are virtual `(account)` postings unless made real. A **level**
//!   row writes a balance assignment (`= 225 lb`), as a `level` tracker
//!   does; it is always virtual (its amount comes from the running balance,
//!   so real rows beside it could not be checked).
//! - **Real rows** must balance, or exactly one of them has no amount (hledger
//!   fills it in). [`check_rows`] says which, in words, before anything is
//!   written.
//! - **The header** is the date, the description, and a comment holding the
//!   note's free text then the tags (`; felt strong, session:A`). A note
//!   can't hold `:` (hledger would read a tag there).
//! - **Which file** ([`full_target`]): the template's own file when the entry
//!   was made from one, else the first row's account by the tracker file
//!   rules ([`entry::target`](super::entry::target)), else, for an account
//!   that isn't a tracker, its latest posting's file, its declaration's, the
//!   main journal. Only journal files hold a full entry.
//!
//! The entry goes through the same writer as a quick entry: date-ordered,
//! `autoSortJournal` honoured, verified by re-parse and written only over the
//! bytes that were read.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ledgeline_core::Dec;
use ledgeline_core::edit::{JournalEditor, render_amount};
use ledgeline_core::model::{Journal, PostingType, Transaction};
use ledgeline_core::vault::{Vault, VaultPath};
use ledgeline_core::wire::account_tag_map;

use super::entry::{
    Format, LogOptions, Logged, Outside, Target, Why, amount_in, latest_posting_file, plain,
    read_back_one, target_fitting, write_transaction,
};
use super::model::{Trackers, effective_tags, posting_date};
use super::{TrackError, check_tags};
use crate::render::dates::Day;

/// The most rows one entry holds.
pub const MAX_ROWS: usize = 40;

/// The longest description, note or row comment, in characters.
pub const MAX_TEXT_CHARS: usize = 200;

/// The longest commodity, in characters.
pub const MAX_COMMODITY_CHARS: usize = 64;

/// One row of a full entry: a posting.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Row {
    /// The account, in full.
    pub account: String,
    /// The amount; `None` only on the one real row left to balance.
    pub amount: Option<Dec>,
    /// The commodity (`lb`, `$`); `None` for a bare number.
    pub commodity: Option<String>,
    /// A balance assignment (`= 225 lb`): the account's level, not a change.
    pub level: bool,
    /// A real posting (`account`), not a virtual one (`(account)`).
    pub real: bool,
    /// The posting's comment (`3×5`); may be empty.
    pub comment: String,
}

/// A full entry to log.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FullEntry {
    /// ISO `YYYY-MM-DD`.
    pub date: String,
    /// The description (may be empty).
    pub description: String,
    /// The transaction's tags, in order.
    pub tags: Vec<(String, String)>,
    /// The comment's free text (may be empty).
    pub note: String,
    /// The postings, in order.
    pub rows: Vec<Row>,
    /// Save it as a template by this name (`template:NAME`).
    pub save_as: Option<String>,
}

/// Check `rows` before anything is planned: each row's own limits, then
/// the real rows' balance.
///
/// # Errors
/// [`TrackError::Invalid`] saying which row and why, in words the logger
/// shows as they are.
pub fn check_rows(rows: &[Row]) -> Result<(), TrackError> {
    if rows.is_empty() {
        return Err(TrackError::Invalid(
            "an entry needs at least one row".to_string(),
        ));
    }
    if rows.len() > MAX_ROWS {
        return Err(TrackError::Invalid(format!(
            "an entry holds at most {MAX_ROWS} rows"
        )));
    }
    for (at, row) in rows.iter().enumerate() {
        let n = at + 1;
        check_account(&row.account)
            .map_err(|why| TrackError::Invalid(format!("row {n}: `{}` {why}", row.account)))?;
        if let Some(commodity) = &row.commodity {
            check_commodity(commodity)
                .map_err(|why| TrackError::Invalid(format!("row {n}: the commodity {why}")))?;
        }
        check_text(&row.comment, "a row's comment")
            .map_err(|why| TrackError::Invalid(format!("row {n}: {why}")))?;
        match (row.level, row.real, row.amount) {
            (true, true, _) => {
                return Err(TrackError::Invalid(format!(
                    "row {n} ({}): a level row is virtual; its amount comes from the \
                     running balance, so the real rows couldn't be checked",
                    row.account
                )));
            }
            (true, false, None) => {
                return Err(TrackError::Invalid(format!(
                    "row {n} ({}): a level needs the reading (`= 225 lb`)",
                    row.account
                )));
            }
            (false, false, None) => {
                return Err(TrackError::Invalid(format!(
                    "row {n} ({}): a virtual row needs an amount",
                    row.account
                )));
            }
            (false, false, Some(amount)) if amount.is_zero() => {
                return Err(TrackError::Invalid(format!(
                    "row {n} ({}): an amount of 0 records nothing",
                    row.account
                )));
            }
            _ => {}
        }
    }
    check_balance(rows)
}

/// The real rows balance: none, every commodity's sum zero, or exactly one
/// left without an amount (hledger fills it in).
fn check_balance(rows: &[Row]) -> Result<(), TrackError> {
    let real: Vec<&Row> = rows.iter().filter(|r| r.real).collect();
    let open = real.iter().filter(|r| r.amount.is_none()).count();
    match open {
        0 => {}
        1 if real.len() > 1 => return Ok(()),
        1 => {
            return Err(TrackError::Invalid(
                "the one real row has no amount and nothing to balance against; \
                 give it an amount, or add the other side"
                    .to_string(),
            ));
        }
        _ => {
            return Err(TrackError::Invalid(format!(
                "{open} real rows have no amount; only one can be left empty, to balance the others"
            )));
        }
    }
    if real.is_empty() {
        return Ok(());
    }
    let mut sums: BTreeMap<&str, Dec> = BTreeMap::new();
    for row in &real {
        let amount = row.amount.unwrap_or_else(Dec::zero);
        let commodity = row.commodity.as_deref().unwrap_or_default();
        let sum = sums.entry(commodity).or_insert_with(Dec::zero);
        *sum = sum
            .add(amount)
            .map_err(|_| TrackError::Invalid("the real rows' amounts are too large".to_string()))?;
    }
    let off: Vec<String> = sums
        .into_iter()
        .filter(|(_, sum)| !sum.is_zero())
        .map(|(commodity, sum)| match commodity {
            "" => plain(sum),
            c => format!("{} {c}", plain(sum)),
        })
        .collect();
    if off.is_empty() {
        return Ok(());
    }
    Err(TrackError::Invalid(format!(
        "the real rows don't balance: they add up to {}; leave one real row's amount \
         empty to balance it, or make the rows virtual",
        off.join(" and ")
    )))
}

/// Why `account` can't be written as a posting's account, if it can't.
fn check_account(account: &str) -> Result<(), &'static str> {
    if account.trim().is_empty() {
        return Err("is not an account; give each row an account");
    }
    if account != account.trim()
        || account.contains("  ")
        || account.contains(['\t', ';', '(', ')', '[', ']'])
        || account.chars().any(char::is_control)
    {
        return Err("can't be written as an account name");
    }
    if account.chars().count() > MAX_TEXT_CHARS {
        return Err("is too long for an account name");
    }
    Ok(())
}

/// Why `commodity` can't be written, if it can't.
fn check_commodity(commodity: &str) -> Result<(), String> {
    if commodity.chars().count() > MAX_COMMODITY_CHARS {
        return Err(format!("is longer than {MAX_COMMODITY_CHARS} characters"));
    }
    if commodity.contains(['"', ';', '=', '@', '{', '}'])
        || commodity.chars().any(char::is_control)
        || commodity != commodity.trim()
    {
        return Err(format!("`{commodity}` can't be written as a commodity"));
    }
    Ok(())
}

/// Why `text` (a description, note or comment) can't be written, if it
/// can't: no `;` (a comment would start), no line break or control
/// character, bounded.
fn check_text(text: &str, what: &str) -> Result<(), String> {
    if text.contains([';', '\n', '\r']) || text.chars().any(char::is_control) {
        return Err(format!("{what} can't hold `;` or a line break"));
    }
    if text.chars().count() > MAX_TEXT_CHARS {
        return Err(format!("{what} is longer than {MAX_TEXT_CHARS} characters"));
    }
    Ok(())
}

/// A comment's free text: [`check_text`], and no `:` (hledger would read the
/// word before it as a tag's name).
fn check_comment(text: &str, what: &str) -> Result<(), String> {
    check_text(text, what)?;
    if text.contains(':') {
        return Err(format!(
            "{what} can't hold `:` (hledger would read a tag there); make it a tag instead"
        ));
    }
    Ok(())
}

/// The transaction `entry` writes, read back through the parser with
/// `journal`'s styles (each amount styled as the books write its
/// commodity), and checked to say exactly what was asked.
///
/// # Errors
/// [`TrackError::Invalid`] for a bad date, description, note, tag, row or
/// balance (see [`check_rows`]), or text that doesn't read back as asked.
pub fn full_transaction(journal: &Journal, entry: &FullEntry) -> Result<Transaction, TrackError> {
    if Day::parse(&entry.date).is_none() || entry.date.len() != 10 {
        return Err(TrackError::Invalid(format!(
            "`{}` is not a date (YYYY-MM-DD)",
            entry.date
        )));
    }
    let description = entry.description.trim();
    check_text(description, "a description").map_err(TrackError::Invalid)?;
    let note = entry.note.trim();
    check_comment(note, "a note").map_err(TrackError::Invalid)?;
    let mut tags = entry.tags.clone();
    if let Some(name) = &entry.save_as {
        let name = super::template::check_name(name)?;
        tags.retain(|(n, _)| n != super::template::TEMPLATE_TAG);
        tags.push((super::template::TEMPLATE_TAG.to_string(), name));
    }
    check_tags(&tags)?;
    for row in &entry.rows {
        check_comment(row.comment.trim(), "a row's comment").map_err(TrackError::Invalid)?;
    }
    check_rows(&entry.rows)?;

    let mut text = entry.date.clone();
    if !description.is_empty() {
        text.push(' ');
        text.push_str(description);
    }
    let comment: Vec<String> = std::iter::once(note.to_string())
        .filter(|n| !n.is_empty())
        .chain(tags.iter().map(|(n, v)| format!("{n}:{v}")))
        .collect();
    if !comment.is_empty() {
        text.push_str("  ; ");
        text.push_str(&comment.join(", "));
    }
    text.push('\n');
    for row in &entry.rows {
        let account = if row.real {
            row.account.clone()
        } else {
            format!("({})", row.account)
        };
        let amount = row
            .amount
            .map(|q| render_amount(&amount_in(journal, row.commodity.as_deref(), q)));
        let line = match (row.level, amount) {
            (true, Some(amount)) => format!("    {account}  = {amount}"),
            (_, Some(amount)) => format!("    {account}  {amount}"),
            (_, None) => format!("    {account}"),
        };
        text.push_str(&line);
        match row.comment.trim() {
            "" => {}
            comment => {
                text.push_str("  ; ");
                text.push_str(comment);
            }
        }
        text.push('\n');
    }
    let txn = read_back_one(journal, &text)?;
    says_what_was_asked(&txn, entry, description, &tags)?;
    Ok(txn)
}

/// Whether the read-back `txn` is the entry asked for: a description that
/// starts like a status or code, or an account the parser reads otherwise,
/// is refused rather than written as something else.
fn says_what_was_asked(
    txn: &Transaction,
    entry: &FullEntry,
    description: &str,
    tags: &[(String, String)],
) -> Result<(), TrackError> {
    let differs = |what: &str| {
        Err(TrackError::Invalid(format!(
            "the entry would not read back as typed ({what}); nothing was written"
        )))
    };
    if txn.description != description {
        return differs("the description");
    }
    if tags.iter().any(|(n, v)| {
        !txn.tags
            .iter()
            .any(|(tn, tv)| tn == n && tv.trim() == v.trim())
    }) {
        return differs("the tags");
    }
    if txn.postings.len() != entry.rows.len() {
        return differs("the rows");
    }
    for (posting, row) in txn.postings.iter().zip(&entry.rows) {
        let ptype = if row.real {
            PostingType::Regular
        } else {
            PostingType::Virtual
        };
        if posting.account.0 != row.account || posting.ptype != ptype {
            return differs(&format!("the account {}", row.account));
        }
        let read = if row.level {
            posting.balance_assertion.as_ref().map(|b| &b.amount)
        } else {
            posting.amounts.first()
        };
        if let Some(asked) = row.amount {
            let commodity = row.commodity.as_deref().unwrap_or_default();
            if read.is_none_or(|a| a.quantity != asked || a.commodity.0 != commodity) {
                return differs(&format!("the amount of {}", row.account));
            }
        }
    }
    Ok(())
}

/// The journal file a full entry goes into (see the [module docs](self)):
/// `template`'s file when given and one of the journal's, else the first
/// row's account's.
///
/// # Errors
/// [`TrackError::Invalid`] for a first row's `file:` tag that isn't a
/// journal file of the books.
pub fn full_target(
    editor: &JournalEditor,
    entry: &FullEntry,
    template: Option<&std::path::Path>,
) -> Result<Target, TrackError> {
    if let Some(file) = template.and_then(|key| editor.source_path(key))
        && Format::of(&file) == Format::Journal
    {
        return Ok(Target {
            file,
            format: Format::Journal,
            why: Why::Template,
        });
    }
    let journal = editor.journal();
    let account = entry
        .rows
        .first()
        .map(|r| r.account.as_str())
        .unwrap_or_default();
    let trackers = Trackers::read(journal);
    if let Some(tracker) = trackers.get(account) {
        let journal_only = |format: Format| format == Format::Journal;
        return target_fitting(editor, tracker, &journal_only, "a full entry");
    }
    let declaration = journal
        .accounts
        .iter()
        .find(|d| d.name.0 == account)
        .map(|d| d.source_file.as_path());
    Ok([
        (latest_posting_file(journal, account), Why::LatestPosting),
        (declaration, Why::Declaration),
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
    }))
}

/// What [`log_full`] would write, and where, without writing: the logger's
/// preview. `template` names the template the entry was made from; a
/// `save_as` name must not be a template already.
///
/// # Errors
/// As [`full_transaction`] and [`full_target`]; [`TrackError::Invalid`] for
/// a template name already taken.
pub fn plan_full(
    editor: &JournalEditor,
    entry: &FullEntry,
    template: Option<&str>,
) -> Result<(Target, Transaction), TrackError> {
    let templates = super::template::Templates::read(editor.journal());
    if let Some(name) = &entry.save_as {
        super::template::check_free(&templates, &super::template::check_name(name)?)?;
    }
    let txn = full_transaction(editor.journal(), entry)?;
    let from = template.and_then(|name| templates.get(name));
    let target = full_target(editor, entry, from.map(|t| t.file.as_path()))?;
    Ok((target, txn))
}

/// Log `entry` into the journal whose main file is `main` in `vault`: one
/// transaction, in the file [`full_target`] picks (`template`: the name of
/// the template it was made from), through the quick entry's writer.
///
/// # Errors
/// As [`plan_full`]; [`TrackError::Outside`], [`TrackError::Changed`],
/// [`TrackError::Edit`] or [`TrackError::Write`] as [`log`](super::log).
/// Nothing is written on any error.
pub fn log_full(
    vault: Arc<dyn Vault>,
    main: &VaultPath,
    entry: &FullEntry,
    template: Option<&str>,
    options: &LogOptions,
) -> Result<Logged, TrackError> {
    let mut editor = JournalEditor::open_in(vault, main.clone())?;
    let (target, txn) = plan_full(&editor, entry, template)?;
    if options.outside == Outside::Refuse && editor.is_outside_folder(&target.file) {
        return Err(TrackError::Outside(target.file.to_string()));
    }
    let (text, moved, write) = write_transaction(&mut editor, &txn, &target.file, options)?;
    Ok(Logged {
        write,
        account: entry
            .rows
            .first()
            .map(|r| r.account.clone())
            .unwrap_or_default(),
        target,
        text,
        moved,
        undeclared_commodity: None,
    })
}

/// An account full entry offers, and the commodity a new row in it starts
/// with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntryAccount {
    /// The account, in full.
    pub account: String,
    /// Its `unit:` tag (its own or inherited), else its latest posting's
    /// commodity; `None` for a bare number.
    pub unit: Option<String>,
}

/// The most accounts [`entry_accounts`] lists.
pub const MAX_ACCOUNTS: usize = 5000;

/// Every account `journal` declares or posts to (journal files; generated
/// postings left out), sorted, with its starting commodity.
#[must_use]
pub fn entry_accounts(journal: &Journal) -> Vec<EntryAccount> {
    let mut latest: BTreeMap<&str, Option<(&str, &str)>> = BTreeMap::new();
    for declaration in &journal.accounts {
        latest.entry(declaration.name.0.as_str()).or_insert(None);
    }
    for txn in &journal.transactions {
        for posting in txn.postings.iter().filter(|p| p.generated.is_none()) {
            let date = posting_date(txn, posting);
            let commodity = posting
                .amounts
                .first()
                .map(|a| a.commodity.0.as_str())
                .or_else(|| {
                    posting
                        .balance_assertion
                        .as_ref()
                        .map(|b| b.amount.commodity.0.as_str())
                });
            let slot = latest.entry(posting.account.0.as_str()).or_insert(None);
            if let Some(commodity) = commodity
                && slot.is_none_or(|(at, _)| at <= date)
            {
                *slot = Some((date, commodity));
            }
        }
    }
    let tag_map = account_tag_map(&journal.accounts);
    latest
        .into_iter()
        .take(MAX_ACCOUNTS)
        .map(|(account, seen)| {
            let tagged = effective_tags(account, &tag_map)
                .remove("unit")
                .map(|(value, _)| value)
                .filter(|v| !v.is_empty());
            let unit = tagged
                .or_else(|| seen.map(|(_, c)| c.to_string()))
                .filter(|c| !c.is_empty());
            EntryAccount {
                account: account.to_string(),
                unit,
            }
        })
        .collect()
}

/// The commodities `journal` posts in or declares, the most used first;
/// generated postings are left out, as from [`entry_accounts`].
#[must_use]
pub fn entry_commodities(journal: &Journal, declared: &BTreeSet<String>) -> Vec<String> {
    let mut used: BTreeMap<&str, usize> = declared.iter().map(|c| (c.as_str(), 0)).collect();
    let postings = journal.transactions.iter().flat_map(|t| &t.postings);
    for posting in postings.filter(|p| p.generated.is_none()) {
        // An assignment has its amount worked out already: count it once.
        let assertion = posting.balance_assertion.as_ref().map(|b| &b.amount);
        let assertion = assertion.filter(|_| posting.amounts.is_empty());
        for amount in posting.amounts.iter().chain(assertion) {
            *used.entry(amount.commodity.0.as_str()).or_default() += 1;
        }
    }
    let mut names: Vec<(&str, usize)> = used.into_iter().filter(|(c, _)| !c.is_empty()).collect();
    names.sort_by_key(|&(_, count)| std::cmp::Reverse(count));
    names.into_iter().map(|(c, _)| c.to_string()).collect()
}
